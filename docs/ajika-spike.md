# Spike: ajika for kept computations

Goal: find out whether [ajika](https://github.com/rust-glancer/ajika), a
persistent incremental query library (0.2.1), earns a place in DirFleet, by
trying it where its model fits best and measuring it against the plainest
thing that does the same job.

## Why not browsing and searching

Looked at first, and ruled out before any code:

- **Nothing is recomputed that costs anything.** Sorting 20,000 entries takes
  0.03–0.32 ms and filtering them 0.19 ms; a keystroke on 100,000 entries is
  about 4 ms, sort and filter together (`docs/perf.md`). What was slow in the
  listing pipeline was reading folders again, and that is fixed by keeping the
  listings (`dirfleet_effects::listing_cache`).
- **There is no graph of computations.** A listing gives an order, an order
  gives rows: one layer. Making the order reads the clock, the open history
  and the tags, so it is not a pure function of the listing either.
- **It cannot live in the core.** A database is used through `&mut`, runs
  synchronously and reads and writes files; the core does none of the three
  (`crates/dirfleet_core/clippy.toml`).
- **A listing as an input is read from the disk to be checked**, and a kept
  answer is decoded to be compared. An in-memory cache would still stand in
  front.

## What was built

The hashes a scan for duplicates works out are the best fit there is: costly
to make (every candidate file is read), worth keeping between runs, and keyed
by a file with a stamp that is free (its size, time and id, from the walk).

| Piece | Where |
| --- | --- |
| The seam: `HashCache`, `Candidate`, `Job`, `read_digest` | `crates/dirfleet_effects/src/hash_cache.rs` |
| `NoCache` (every file read each time) and `PlainHashCache` (a map by path, one bincode file) | same file |
| `AjikaHashCache`: an input per file (`FileStat`), two queries (`head_hash`, `whole_hash`), behind the `ajika-cache` feature | `crates/dirfleet_effects/src/hash_cache_ajika.rs` |
| One contract test all three stores pass, and the measurements | `hash_cache.rs`, `crates/dirfleet_effects/tests/hash_cache_perf.rs` |

The ajika store lives on the branch `ajika-spike` only.

## Results (macOS, Apple silicon, release build)

20,000 files of 16 KiB, no two alike, hashed whole. Three runs; the ranges are
all of them. "ajika" is its default configuration; a second one (writes
deferred to `idle`, no compression, inputs left supplied between scans) came
out the same within noise.

| Measurement | No cache | Plain map | ajika |
| --- | --- | --- | --- |
| First scan | 190–280 ms ¹ | 236–282 ms | 517–788 ms |
| Scan again, same run | 190–280 ms | **1.6–4.2 ms** | 367–464 ms |
| Kept on disk | — | **2.8 MB** (142 B a file) | 34 MB (1,700 B a file) |
| Open again | — | 2.1–3.1 ms | 8.1–9.9 ms |
| Scan again after opening | — | **1.3–5.0 ms** | 308–338 ms |
| 200 files changed, scan again | — | **6.0–10.5 ms** | 419–477 ms |

¹ With the files already in the system's cache; 450–460 ms the first time.

The proposed gate, and how ajika did:

| Gate | Asked | Got |
| --- | --- | --- |
| First scan | at most 1.05× the plain map | 2–3× |
| Scan again | at most 25 µs a file, nothing run | 18–23 µs a file, nothing run: met |
| After opening again | at most 25 µs a file, nothing run | 15–17 µs a file, nothing run: met |
| 200 files changed | exactly those read | exactly those read: met |
| Disk | at most 512 B a record | 1,700 B |
| A damaged index, a damaged lock file, a second owner | no panic, right hashes | no panic, right hashes: met |
| Builds under the workspace's lints (`unsafe_code = "deny"`, pedantic, nursery) | no allows | none needed: met |

Not run, since the verdict did not need them: whether a query registered
through `inventory` survives linking into the Swift app's static library, and
the size ajika adds to a release build.

## Verdict: no

ajika is correct here and pleasant to write against: the store is about as
long as the plain one, it rebuilt itself from a damaged index without a
panic, and it re-read exactly the files that changed. But asking it for
20,000 kept answers takes 0.3–0.4 s, which is **slower than hashing the
files again** from the system's cache and about 200 times slower than the
map, and it keeps 12 times as much on disk. The 25 µs gates it met were set
too loosely: they were written before there was anything to compare with.

The plan's rule was that a tie is a no, since speed could not be ajika's
argument against a map and brevity was not either. This was not a tie.

Where ajika would be the right tool is a deep graph of costly, mostly
unchanging computations whose answers should not all sit in memory: its own
description. DirFleet has no such graph today. A drive-wide search index
with per-folder derived data would be one; if that is ever built, this
measurement is the place to start from, not a reason to rule ajika out again.

## Kept

- `HashCache` and `PlainHashCache`: a scan for duplicates no longer reads
  again what it read before.
- The contract test and `hash_cache_perf.rs`, for the next store that wants
  measuring.

## Findings

1. **The API fit without friction.** `Services::is_cancelled` carried the
   scan's stop flag, `Db::parallel_map` its parallelism, and `check_cancelled`
   after a read kept a stopped read from being stored as an answer.
2. **A query cannot borrow from its caller.** Services are `'static`, so the
   scan's counters had to become `Arc`s (`Job`). Progress reporting during a
   read has to go through them.
3. **A file that can't be read is kept as having no hash** until its stamp
   changes, since an error fails the whole operation.
4. **Inputs are never evicted.** A long-lived owner has to forget what it
   supplied (`forget_all`), which makes every scan check every answer again;
   leaving them supplied did not make scans faster.
5. **Adding the dependency moves `lz4_flex` and `zstd` forward for every
   build**, feature on or off, since the lockfile is shared.
