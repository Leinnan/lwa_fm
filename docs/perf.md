# Performance baselines

Run in release mode (fixtures are created once in the temp dir and reused):

```
cargo test --release perf_ -- --ignored --nocapture --test-threads=1
```

`LWA_PERF_N` overrides the flat-directory size for `perf_listing_pipeline`.
Windows 11, NTFS SSD. "Before" = after Phase 0 build settings only.

| Measurement | n | Before | After |
|---|---|---|---|
| `read_directory` depth 5 (deep search) | 39.8k | 672 ms | **7.7 ms** |
| Persistent cache hit (sled get + decode) | 20k | 0.61 ms ¹ | **0.27 ms** |
| Uncached read_dir + build | 20k | 12.9 ms | 15.5 ms ² |
| Sort Name / Size / Modified | 20k | 0.55 / 0.50 / 0.71 ms | **0.13 / 0.03 / 0.32 ms** |
| Filter, ASCII query | 20k | 6.0 ms | **0.19 ms** |
| Filter, Unicode query | 20k | 16.0 ms | **0.16 ms** |
| Rows materialised / borrowed (all) | 20k | 0.31 ms | **0.05 ms** |
| List frame, nothing selected | 100k | 0.34 ms | 0.34 ms |
| List frame, all selected | 100k | 4.7 ms | **0.51 ms** |
| Icons frame, all selected | 100k | 4.4 ms | **0.32 ms** |
| JPEG thumbnail, 12 MP → 160 px | 1 | 44 ms | **23 ms** |

¹ Previously the copy out of the in-memory cache alone; a hit is now an `Arc` clone.
² Within noise of the old path; this read also builds the collation keys that
are persisted with the cache entry.

## Decisions taken from measurements

- **Persistent cache kept on sled.** A hit (0.27 ms) is ~60× faster than a cold
  read; sled's own get adds ~13 µs, so replacing it (redb/rkyv) would not be
  measurable.
- **Windows Shell thumbnails only for video posters.** For images a cache-miss
  probe costs ~7 ms and a cold generation ~90 ms, versus 23 ms for the
  DCT-scaled decoder; for video it replaces an ffmpeg process. The quick
  workers only read the Shell's cache (~7 ms); generation runs on the video
  worker with a 3 s timeout, and its result is cached by us.
- **List rows use 64 px thumbnails.** Rows draw icons at most 24 points tall;
  they previously decoded up to 360 px (about 0.5 MB of texture per image at
  ExtraLarge), now 64 px (16 KB). Decode time is unchanged (DCT-scaled decode
  still ~23 ms for a 12 MP JPEG after adding EXIF orientation).
- **Cached thumbnails keep transparency.** The cache format follows the
  pixels: fully opaque thumbnails are JPEG, anything with alpha is PNG.
- **List view kept on egui_taffy; asset keys kept as strings.** The 100k-entry
  frame is ~0.3 ms, so a hand-painted rewrite (which changes pixels and
  snapshots) or integer keys would save microseconds.
- **Asset scheduler heap kept.** The queue is capped at 512 jobs, so its O(n)
  rebuilds are microseconds.

## Native enumeration and watcher pass

Directory reads on Windows go through `src/fs_enum.rs`: one
`NtQueryDirectoryFile` call fills a reused 64 KiB buffer with
`FILE_ID_EXTD_DIR_INFORMATION` records, and names are decoded straight into
the listing arena. `std::fs::read_dir` remains the fallback (and the only path
off Windows). Same machine and fixtures as above.

| Measurement | n | Before | After |
|---|---|---|---|
| Enumerate only (count entries) | 20k | 9.0 ms (std) | **3.7 ms** |
| Uncached read_dir + build | 20k | 15.5 ms | **8.3 ms** |
| `read_directory` depth 5, app pool | 39.8k | 26.9 ms (2 threads) | **10.1 ms** (8 threads) |
| `read_directory` depth 5, global pool | 39.8k | 7.7 ms | 7.3 ms |

The deep-walk rows on the app pool are both measured on the new reader; the
only difference is the pool size. Earlier "deep search" numbers ran on the
global rayon pool, which the app does not use for walks.

## Decisions taken in this pass

- **Bulk NT enumeration, not the MFT.** File Pilot's speed comes from plain
  Win32/NT enumeration, multithreaded walks and caching; reading the `$MFT` and
  tailing the USN journal (what Everything does) needs administrator rights and
  only works on NTFS. It stays a possible opt-in index for drive-wide search.
- **Attributes are kept** (`EntryFlags` on every row, plus the file id).
  "Hidden" now follows Explorer: the hidden or system attribute, as well as the
  existing `.`/`$` name rule. With hidden files off, deep searches skip
  `AppData`, `ProgramData`, `$RECYCLE.BIN` and similar. The cache format
  version was bumped, so old records are re-read once.
- **Walk pool sized to the machine** (`available_parallelism`, clamped to
  2..8) instead of a fixed 2 threads. It stays separate from the global rayon
  pool, which the UI thread uses for sorting and filtering.
- **No second walk on the UI thread.** Directory symlinks to watch come from
  the background walk's own loop-protection set instead of a `walkdir` sweep
  run on every refresh of a deep single-root search.
- **Watcher events are surgical on Windows.** notify's Windows backend reports
  creates, deletes and modifications as `Any` and sets no rename tracker;
  these used to be dropped (creates, deletes) or turned into full folder
  re-reads (every write). They now map to row edits, untracked renames pair by
  adjacency, and each path's metadata is read once on the watcher thread
  instead of up to three times on the UI thread.

## Kept listings (the core's reads)

The core's listing pipeline, which the Mac and Windows apps and most egui tabs
use, read a folder from the disk on every visit and after every change the
watcher saw. `dirfleet_effects::listing_cache` now keeps listings in memory
for the run (128 MB at most, least recently used out first):

- **A folder gone to** shows from what was kept while the folder's
  modification time is the same. Its watcher then starts and the folder is read
  once from the disk, which corrects what that time cannot show (a file written
  to in place). A folder read again and found unchanged gives back the listing
  already shown, and the core then leaves the rows and the selection alone.
- **A change the watcher saw** is patched into the kept listing on the
  watcher's thread (each changed entry's state read once), and the read that
  follows is answered from it. A rename the system does not report in halves,
  more than 128 changes in a burst, lost events and anything outside the folder
  forget the listing instead, and the folder is read as before.
- **Refresh** always reads the disk.

Measured with `browsing_a_100k_folder` in `crates/dirfleet_ffi/tests/latency.rs`
(`cargo test --release -p dirfleet_ffi --test latency browsing -- --ignored --nocapture`),
macOS, APFS, a flat folder of 100,000 files, five runs of each, alternating,
on a machine that was not idle: a run's single outlier (up to 2 s) is left
out. "Before" is the same build with `DIRFLEET_LISTING_CACHE=none`, which
keeps nothing.

| Measurement | Before | Now |
|---|---|---|
| Open the folder, first visit: rows after / folders read | 234–308 ms / 2 | 223–254 ms / 2 |
| Leave and come back: rows after / folders read | 228–255 ms / 2 | **3–9 ms** / **1** |
| A file appears: rows after / folders read | 387–399 ms / 1 | **159–178 ms** ¹ / **0** |
| A file goes: rows after / folders read | 388–403 ms / 1 | **166–177 ms** ¹ / **0** |
| Type five letters, each waited for | 20–25 ms | 19–26 ms |
| Search a tree of 100,000 files (200 folders) | 102–135 ms | 100–116 ms |
| A listing comes back unchanged, 100k rows selected ² | 10.1 ms | **31 µs** |

¹ 150 ms of it is the watcher waiting for the burst to settle.
² `an_unchanged_listing_with_everything_selected`: the core's work on the
thread that delivers the listing, with the core locked.

### Decisions taken from these measurements

- **No memo of the sorted order, and no narrowing of a search as it is
  typed.** A keystroke costs about 4 ms at 100,000 entries, sort and filter
  together, off the UI thread.
- **Partial results of a deep search stay as they are.** The whole search of
  100,000 files takes about 110 ms.
- **In memory only, behind `ListingCache`.** A store that outlives the run (the
  egui app's sled cache, or another) is a second implementation of that trait,
  to be measured against this one with the same test.
- **`can_extract` is found once per selection.** It built a path for every
  selected row on every view: `view()` with 100,000 rows selected had gone from
  the 75 µs recorded in `crux-migration/perf.md` to 13–15 ms. It is about
  140 µs again (`view_and_events_with_everything_selected`).

## Kept hashes (scans for duplicates)

A scan for duplicates read every candidate file each time. The hashes it
works out are kept now (`dirfleet_effects::hash_cache`, one file beside the
thumbnails), each with what its file was when it was read, so a second scan
reads only what changed. A file modified in the last three seconds is hashed
but its hash is not kept: it may still change within the same tick of its
clock.

Measured with `hashes_kept_in_a_plain_map` in
`crates/dirfleet_effects/tests/hash_cache_perf.rs`, 20,000 files of 16 KiB:

| Measurement | Before | Now |
|---|---|---|
| First scan's hashing | 190–280 ms | 236–282 ms |
| Scan again | 190–280 ms | **1.6–4.2 ms** |
| Scan again after a restart | 190–280 ms | **1.3–5.0 ms**, after 2–3 ms to load |
| 200 files changed, scan again | 190–280 ms | **6–10 ms** |
| Kept on disk | — | 2.8 MB (142 B a file) |

These files are small and were in the system's cache; a scan of large files,
or from a cold disk, saves in proportion to what it no longer reads.
`docs/ajika-spike.md` has the same measurement of an ajika database in the
map's place, and why the map stayed.
