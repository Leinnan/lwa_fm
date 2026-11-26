//! The hashes a scan for duplicates works out, kept between scans.
//!
//! A scan reads every file that shares its size with another. Kept with what
//! the file was when it was read (its size, when it was modified and its id),
//! a hash answers the next scan without the file being read again.
//! [`HashCache`] is where they are kept, so stores can be measured against
//! each other (`tests/hash_cache_perf.rs`, and `docs/ajika-spike.md` for the
//! one that was).
//!
//! A kept hash is trusted while the file's stamp is the same. A file written
//! to again within the same tick of its file system's clock, to the same
//! size, would keep its stamp: so a hash is only kept of a file that was
//! last modified a while before it was read ([`SETTLED`]). What still gets
//! past is a tool that changes a file and puts its old time back.
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rayon::prelude::*;

use crate::access_time::PreserveAccessTime;

/// A BLAKE3 of a file, or of its opening bytes.
pub type Digest = [u8; 32];

/// Files are first told apart by this many of their opening bytes.
pub const HEAD: u64 = 64 * 1024;
/// Files are read in pieces of this size, so stopping stays quick.
const CHUNK: u64 = 1024 * 1024;
/// The kept hashes' file is rewritten when this many are kept at most.
const KEPT_AT_MOST: usize = 2_000_000;
/// A file modified less than this long ago may still be changing within the
/// same tick of its clock (FAT's is two seconds): its hash is not kept.
pub const SETTLED: Duration = Duration::from_secs(3);

/// What a file was when it was read: a hash made of it holds while this does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, bincode::Encode, bincode::Decode)]
pub struct Stamp {
    pub size: u64,
    /// Nanoseconds since the Unix epoch.
    pub modified: u128,
    /// The file's id on its volume, 0 when unknown.
    pub file_id: u64,
}

/// A file a scan wants hashed.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: String,
    pub stamp: Stamp,
}

/// What the reads of one scan share: its stopping, and counts for its
/// progress.
#[derive(Clone, Debug, Default)]
pub struct Job {
    pub cancel: Arc<AtomicBool>,
    /// Bytes read from the disk so far.
    pub read: Arc<AtomicU64>,
    /// Bytes dealt with so far, read or answered by a kept hash: how far
    /// the scan is.
    pub done: Arc<AtomicU64>,
    /// Files that could not be read.
    pub unread: Arc<AtomicU32>,
}

impl Job {
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// The BLAKE3 of the first `limit` bytes of the file at `path`, read without
/// counting as opening it. `None` when `job` was stopped, or the file could
/// not be read: it is then counted as unread.
#[must_use]
pub fn read_digest(path: &Path, size: u64, limit: u64, job: &Job) -> Option<Digest> {
    let read = || -> io::Result<Option<Digest>> {
        let _accessed = PreserveAccessTime::new(path);
        let mut file = File::open(path)?.take(limit);
        let mut hasher = blake3::Hasher::new();
        let piece = limit.min(CHUNK).min(size.max(1));
        let mut buffer = vec![0; usize::try_from(piece).unwrap_or(usize::MAX)];
        loop {
            if job.stopped() {
                return Ok(None);
            }
            let read = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            hasher.update(&buffer[..read]);
            job.read.fetch_add(read as u64, Ordering::Relaxed);
            job.done.fetch_add(read as u64, Ordering::Relaxed);
        }
        Ok(Some(*hasher.finalize().as_bytes()))
    };
    read().unwrap_or_else(|_| {
        job.unread.fetch_add(1, Ordering::Relaxed);
        None
    })
}

/// Where hashes are kept between scans.
pub trait HashCache: Send + Sync {
    /// The hash of the first `limit` bytes of each of `files`, in their
    /// order: kept ones as they are, the rest read now. `None` for a file
    /// that could not be read, and for every file left when `job` stopped.
    fn digests(&self, files: &[Candidate], limit: u64, job: &Job) -> Vec<Option<Digest>>;

    /// A scan ended: a good time to write what is kept.
    fn idle(&self) {}
}

/// Keeps nothing: every file is read each time.
pub struct NoCache;

impl HashCache for NoCache {
    fn digests(&self, files: &[Candidate], limit: u64, job: &Job) -> Vec<Option<Digest>> {
        files
            .par_iter()
            .map(|file| read_digest(Path::new(&file.path), file.stamp.size, limit, job))
            .collect()
    }
}

/// A file's kept hashes: of its opening bytes and of all of it.
#[derive(Clone, Copy, bincode::Encode, bincode::Decode)]
struct Kept {
    stamp: Stamp,
    head: Option<Digest>,
    whole: Option<Digest>,
}

impl Kept {
    const fn digest(&self, limit: u64) -> Option<Digest> {
        if limit == u64::MAX {
            self.whole
        } else {
            self.head
        }
    }
}

/// The version of the kept hashes' file; another one is not read.
const FORMAT: u32 = 1;

/// Hashes in a map by path, written to one file when a scan ends.
pub struct PlainHashCache {
    file: Option<PathBuf>,
    kept: Mutex<HashMap<String, Kept>>,
    changed: AtomicBool,
}

impl PlainHashCache {
    /// The hashes kept in `file`, or none when it holds none that can be
    /// read; with no file, they are kept for this run only.
    #[must_use]
    pub fn open(file: Option<PathBuf>) -> Self {
        let kept = file
            .as_deref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| {
                let ((format, head, kept), _): ((u32, u64, HashMap<String, Kept>), _) =
                    bincode::decode_from_slice(&bytes, bincode::config::standard()).ok()?;
                (format == FORMAT && head == HEAD).then_some(kept)
            })
            .unwrap_or_default();
        Self {
            file,
            kept: Mutex::new(kept),
            changed: AtomicBool::new(false),
        }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, HashMap<String, Kept>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HashCache for PlainHashCache {
    fn digests(&self, files: &[Candidate], limit: u64, job: &Job) -> Vec<Option<Digest>> {
        // Files modified before this have settled: their hashes are kept.
        let settled = SystemTime::now()
            .checked_sub(SETTLED)
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        let mut digests: Vec<Option<Digest>> = {
            let kept = self.kept();
            files
                .iter()
                .map(|file| {
                    let digest = kept
                        .get(&file.path)
                        .filter(|kept| kept.stamp == file.stamp)
                        .and_then(|kept| kept.digest(limit))?;
                    job.done
                        .fetch_add(file.stamp.size.min(limit), Ordering::Relaxed);
                    Some(digest)
                })
                .collect()
        };
        let missing: Vec<usize> = (0..files.len())
            .filter(|&index| digests[index].is_none())
            .collect();
        if missing.is_empty() {
            return digests;
        }
        let read: Vec<(usize, Option<Digest>)> = missing
            .par_iter()
            .map(|&index| {
                let file = &files[index];
                let digest = read_digest(Path::new(&file.path), file.stamp.size, limit, job);
                (index, digest)
            })
            .collect();
        let mut kept = self.kept();
        for (index, digest) in read {
            let Some(digest) = digest else {
                continue;
            };
            digests[index] = Some(digest);
            let file = &files[index];
            if file.stamp.modified >= settled {
                continue;
            }
            let entry = kept.entry(file.path.clone()).or_insert(Kept {
                stamp: file.stamp,
                head: None,
                whole: None,
            });
            if entry.stamp != file.stamp {
                *entry = Kept {
                    stamp: file.stamp,
                    head: None,
                    whole: None,
                };
            }
            if limit == u64::MAX {
                entry.whole = Some(digest);
            } else {
                entry.head = Some(digest);
            }
        }
        drop(kept);
        self.changed.store(true, Ordering::Relaxed);
        digests
    }

    fn idle(&self) {
        let Some(file) = &self.file else {
            return;
        };
        if !self.changed.swap(false, Ordering::Relaxed) {
            return;
        }
        let bytes = {
            let mut kept = self.kept();
            // Too many to be worth their file: start over.
            if kept.len() > KEPT_AT_MOST {
                kept.clear();
            }
            bincode::encode_to_vec((FORMAT, HEAD, &*kept), bincode::config::standard())
        };
        let written = bytes
            .map_err(|error| io::Error::other(error.to_string()))
            .and_then(|bytes| crate::storage::write_atomically(file, &bytes));
        if let Err(error) = written {
            log::warn!("kept hashes not written to {}: {error}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file at `path` as a scan would find it, were it written a while
    /// ago: its time is put back, so its hash is kept.
    fn candidate(path: &Path) -> Candidate {
        let old = SystemTime::now() - Duration::from_secs(60);
        File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(old))
            .expect("set the time");
        let meta = std::fs::metadata(path).expect("metadata");
        let modified = meta
            .modified()
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        Candidate {
            path: path.to_string_lossy().into_owned(),
            stamp: Stamp {
                size: meta.len(),
                modified,
                file_id: 0,
            },
        }
    }

    /// What every store must do, whether it keeps hashes or not.
    fn hashes_what_is_there(cache: &dyn HashCache) {
        let dir = tempfile::tempdir().expect("temp dir");
        let (a, b) = (dir.path().join("a.bin"), dir.path().join("b.bin"));
        std::fs::write(&a, b"same").expect("write");
        std::fs::write(&b, b"same").expect("write");
        let job = Job::default();
        let files = [candidate(&a), candidate(&b)];
        let whole = cache.digests(&files, u64::MAX, &job);
        assert_eq!(whole[0], Some(*blake3::hash(b"same").as_bytes()));
        assert_eq!(whole[0], whole[1]);
        assert_eq!(cache.digests(&files, u64::MAX, &job), whole);

        // A file written to again is hashed again.
        std::fs::write(&b, b"other, and longer").expect("write");
        let changed = [candidate(&a), candidate(&b)];
        let again = cache.digests(&changed, u64::MAX, &job);
        assert_eq!(again[0], whole[0]);
        assert_eq!(
            again[1],
            Some(*blake3::hash(b"other, and longer").as_bytes())
        );

        // One that can't be read has no hash and is counted.
        let missing = Candidate {
            path: dir.path().join("gone").to_string_lossy().into_owned(),
            stamp: files[0].stamp,
        };
        assert_eq!(cache.digests(&[missing], HEAD, &job), [None]);
        assert_eq!(job.unread.load(Ordering::Relaxed), 1);

        // Stopped: nothing more is read.
        job.cancel.store(true, Ordering::Relaxed);
        std::fs::write(&a, b"new").expect("write");
        assert_eq!(cache.digests(&[candidate(&a)], u64::MAX, &job), [None]);
    }

    #[test]
    fn every_store_hashes_what_is_there() {
        hashes_what_is_there(&NoCache);
        hashes_what_is_there(&PlainHashCache::open(None));
    }

    #[test]
    fn kept_hashes_answer_without_reading_and_come_back_from_their_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("a.bin");
        std::fs::write(&file, vec![7; 100_000]).expect("write");
        let kept_in = dir.path().join("kept").join("hashes.bin");
        let files = [candidate(&file)];

        let cache = PlainHashCache::open(Some(kept_in.clone()));
        let job = Job::default();
        let head = cache.digests(&files, HEAD, &job);
        let whole = cache.digests(&files, u64::MAX, &job);
        assert_ne!(head, whole, "the opening bytes are not the whole file");
        let read = job.read.load(Ordering::Relaxed);
        assert_eq!(read, HEAD + 100_000);
        assert_eq!(cache.digests(&files, u64::MAX, &job), whole);
        assert_eq!(job.read.load(Ordering::Relaxed), read, "nothing was read");
        cache.idle();

        let reopened = PlainHashCache::open(Some(kept_in.clone()));
        let job = Job::default();
        assert_eq!(reopened.digests(&files, HEAD, &job), head);
        assert_eq!(reopened.digests(&files, u64::MAX, &job), whole);
        assert_eq!(job.read.load(Ordering::Relaxed), 0);

        assert_eq!(
            job.done.load(Ordering::Relaxed),
            HEAD + 100_000,
            "what kept hashes answered counts as done"
        );

        // A file that can't be read is no cache: everything is read again.
        std::fs::write(&kept_in, b"not hashes").expect("write");
        let damaged = PlainHashCache::open(Some(kept_in));
        assert_eq!(damaged.digests(&files, u64::MAX, &job), whole);
        assert_eq!(job.read.load(Ordering::Relaxed), 100_000);
    }

    #[test]
    fn a_file_just_written_is_hashed_but_its_hash_is_not_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("a.bin");
        std::fs::write(&file, b"still changing").expect("write");
        let meta = std::fs::metadata(&file).expect("metadata");
        let fresh = Candidate {
            path: file.to_string_lossy().into_owned(),
            stamp: Stamp {
                size: meta.len(),
                modified: meta
                    .modified()
                    .ok()
                    .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |since| since.as_nanos()),
                file_id: 0,
            },
        };
        let cache = PlainHashCache::open(None);
        let job = Job::default();
        let first = cache.digests(std::slice::from_ref(&fresh), u64::MAX, &job);
        assert_eq!(first, [Some(*blake3::hash(b"still changing").as_bytes())]);
        let read = job.read.load(Ordering::Relaxed);
        assert_eq!(cache.digests(&[fresh], u64::MAX, &job), first);
        assert_eq!(
            job.read.load(Ordering::Relaxed),
            read * 2,
            "read again: within one tick of the clock it could have changed"
        );
    }
}
