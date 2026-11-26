//! What keeping the hashes of a scan for duplicates saves: 20,000 files
//! hashed with no store and with the plain one. Another store is measured by
//! adding its `stages` (as the ajika spike did, `docs/ajika-spike.md`).
//!
//! `cargo test --release -p dirfleet_effects --test hash_cache_perf -- --ignored --nocapture --test-threads=1`
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dirfleet_effects::hash_cache::{
    Candidate, Digest, HashCache, Job, NoCache, PlainHashCache, Stamp,
};

const FILES: usize = 20_000;
const SIZE: usize = 16 * 1024;
const CHANGED: usize = 200;

/// The files, made once in the temp folder: each `SIZE` bytes, no two alike.
fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lwa_fm_perf_hashes_{FILES}x{SIZE}"));
    if !dir.join(".complete").exists() {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create fixture");
        let mut bytes = vec![0u8; SIZE];
        for index in 0..FILES {
            bytes[..8].copy_from_slice(&(index as u64).to_le_bytes());
            std::fs::write(dir.join(format!("file_{index:05}.bin")), &bytes).expect("write");
        }
        std::fs::write(dir.join(".complete"), b"").expect("mark fixture");
        // Hashes of files just written are not kept: let these settle.
        std::thread::sleep(dirfleet_effects::hash_cache::SETTLED + Duration::from_secs(1));
    }
    dir
}

fn candidates(dir: &Path) -> Vec<Candidate> {
    (0..FILES)
        .map(|index| {
            let path = dir.join(format!("file_{index:05}.bin"));
            let meta = std::fs::metadata(&path).expect("metadata");
            let modified = meta
                .modified()
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            Candidate {
                path: path.to_string_lossy().into_owned(),
                stamp: Stamp {
                    size: meta.len(),
                    modified,
                    file_id: 0,
                },
            }
        })
        .collect()
}

fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path).map_or(0, |entries| {
            entries.flatten().map(|entry| size_of(&entry.path())).sum()
        })
    } else {
        meta.len()
    }
}

struct Run {
    took: Duration,
    read: u64,
    digests: Vec<Option<Digest>>,
}

fn scan(cache: &dyn HashCache, files: &[Candidate]) -> Run {
    let job = Job::default();
    let started = Instant::now();
    let digests = cache.digests(files, u64::MAX, &job);
    cache.idle();
    Run {
        took: started.elapsed(),
        read: job.read.load(Ordering::Relaxed),
        digests,
    }
}

fn line(store: &str, stage: &str, run: &Run) {
    eprintln!(
        "hashes {store:<6} {stage:<28} {:>12?}  {:>8.2} µs/file  read {:>6} files' worth",
        run.took,
        run.took.as_secs_f64() * 1e6 / FILES as f64,
        run.read / SIZE as u64,
    );
}

/// Every stage for one store; `open` makes it again from what it kept.
fn stages(
    store: &str,
    kept: &Path,
    open: &dyn Fn() -> Box<dyn HashCache>,
    expected: &[Option<Digest>],
) {
    let dir = fixture();
    let files = candidates(&dir);

    let cache = open();
    let cold = scan(&*cache, &files);
    line(store, "cold", &cold);
    assert_eq!(cold.digests, expected);
    assert_eq!(cold.read, (FILES * SIZE) as u64);

    let warm = scan(&*cache, &files);
    line(store, "again, same run", &warm);
    assert_eq!(warm.digests, expected);
    assert_eq!(warm.read, 0, "nothing is read again");
    drop(cache);
    eprintln!(
        "hashes {store:<6} {:<28} {:>12} bytes, {} per file",
        "kept on disk",
        size_of(kept),
        size_of(kept) / FILES as u64
    );

    let started = Instant::now();
    let cache = open();
    let opened = started.elapsed();
    let reopened = scan(&*cache, &files);
    eprintln!("hashes {store:<6} {:<28} {opened:>12?}", "opened again");
    line(store, "again, after opening", &reopened);
    assert_eq!(reopened.digests, expected);
    assert_eq!(reopened.read, 0, "nothing is read after opening again");

    // Some files are written again (the same bytes, a new time).
    let mut touched = files;
    for file in touched.iter_mut().take(CHANGED) {
        file.stamp.modified += 1;
    }
    let changed = scan(&*cache, &touched);
    line(store, "200 files changed", &changed);
    assert_eq!(changed.digests, expected);
    assert_eq!(changed.read, (CHANGED * SIZE) as u64, "only they are read");
}

#[test]
#[ignore = "measurement; run explicitly in release"]
fn hashes_kept_in_a_plain_map() {
    let dir = fixture();
    let files = candidates(&dir);
    let none = scan(&NoCache, &files);
    line("none", "cold", &none);
    let expected = none.digests;
    let again = scan(&NoCache, &files);
    line("none", "again", &again);

    let kept = tempfile::tempdir().expect("temp dir");
    let plain = kept.path().join("hashes.bin");
    stages(
        "plain",
        &plain,
        &|| Box::new(PlainHashCache::open(Some(plain.clone()))),
        &expected,
    );
}
