//! Folders' listings kept between reads, so a folder gone back to shows at
//! once and a change the watcher saw is patched in rather than read again.
//!
//! [`Listings`] holds the rules every cache shares; [`ListingCache`] is only
//! where the listings are kept, so another store (on disk, say) can be
//! measured against [`MemoryCache`].
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::UNIX_EPOCH;

use dirfleet_core::listing::{Listing, ListingChange};
use lru::LruCache;

use crate::fs_changes::ResolvedChange;
use crate::listing_io::read_entries;

/// Listings kept in memory take at most this much.
const MEMORY_BUDGET_BYTES: usize = 128 * 1024 * 1024;
/// Folders whose change counts are remembered at most.
const EPOCHS_KEPT: usize = 4096;

/// A folder's listing, and the folder's modification time when it was made.
#[derive(Clone)]
pub struct Cached {
    pub listing: Arc<Listing>,
    /// Nanoseconds since the Unix epoch.
    pub dir_mtime: u128,
}

/// Where listings are kept, by folder. Keys are opaque bytes.
pub trait ListingCache: Send {
    fn get(&mut self, dir: &[u8]) -> Option<Cached>;
    fn put(&mut self, dir: Vec<u8>, cached: Cached);
    fn remove(&mut self, dir: &[u8]);
}

/// Keeps nothing: every folder is read each time.
pub struct NoCache;

impl ListingCache for NoCache {
    fn get(&mut self, _dir: &[u8]) -> Option<Cached> {
        None
    }

    fn put(&mut self, _dir: Vec<u8>, _cached: Cached) {}

    fn remove(&mut self, _dir: &[u8]) {}
}

/// The most recently used listings, up to a number of bytes. A listing a
/// tab shows is the same `Arc`, so it is not held twice.
pub struct MemoryCache {
    entries: LruCache<Vec<u8>, (Cached, usize)>,
    bytes: usize,
    budget: usize,
}

impl Default for MemoryCache {
    fn default() -> Self {
        Self::with_budget(MEMORY_BUDGET_BYTES)
    }
}

impl MemoryCache {
    #[must_use]
    pub fn with_budget(budget: usize) -> Self {
        Self {
            entries: LruCache::unbounded(),
            bytes: 0,
            budget,
        }
    }
}

impl ListingCache for MemoryCache {
    fn get(&mut self, dir: &[u8]) -> Option<Cached> {
        self.entries.get(dir).map(|(cached, _)| cached.clone())
    }

    fn put(&mut self, dir: Vec<u8>, cached: Cached) {
        let bytes = cached.listing.approx_bytes();
        if let Some((_, previous)) = self.entries.put(dir, (cached, bytes)) {
            self.bytes = self.bytes.saturating_sub(previous);
        }
        self.bytes += bytes;
        while self.bytes > self.budget {
            let Some((_, (_, evicted))) = self.entries.pop_lru() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(evicted);
        }
    }

    fn remove(&mut self, dir: &[u8]) {
        if let Some((_, bytes)) = self.entries.pop(dir) {
            self.bytes = self.bytes.saturating_sub(bytes);
        }
    }
}

struct State {
    cache: Box<dyn ListingCache>,
    /// A number per folder that changes whenever a watcher's change is
    /// applied or the folder is forgotten: a read that began before then
    /// may hold older entries and is not kept.
    epochs: HashMap<Vec<u8>, u64>,
    /// The last number given out; never reused, so forgetting the map
    /// cannot make an old read look current.
    last_epoch: u64,
}

impl State {
    fn epoch(&self, dir: &[u8]) -> u64 {
        self.epochs.get(dir).copied().unwrap_or_default()
    }

    fn bump(&mut self, dir: &[u8]) -> u64 {
        if self.epochs.len() >= EPOCHS_KEPT {
            self.epochs.clear();
        }
        self.last_epoch += 1;
        self.epochs.insert(dir.to_vec(), self.last_epoch);
        self.last_epoch
    }
}

/// Folders' listings: read from the disk, kept, and patched with what
/// watchers see.
pub struct Listings {
    state: Mutex<State>,
}

impl Default for Listings {
    /// Kept in memory, unless `DIRFLEET_LISTING_CACHE=none` asks for every
    /// folder to be read each time (to measure what the cache saves).
    fn default() -> Self {
        match std::env::var("DIRFLEET_LISTING_CACHE").as_deref() {
            Ok("none") => Self::new(NoCache),
            _ => Self::new(MemoryCache::default()),
        }
    }
}

impl Listings {
    pub fn new(cache: impl ListingCache + 'static) -> Self {
        Self {
            state: Mutex::new(State {
                cache: Box::new(cache),
                epochs: HashMap::new(),
                last_epoch: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The listing of `dir`, or `None` when it can't be read.
    ///
    /// Unless `fresh`, a kept listing answers while the folder's
    /// modification time is the one it was made at. That time does not
    /// change when a file in the folder is written to, so only ask without
    /// `fresh` when a fresh read follows (a folder just gone to, whose
    /// watcher reads it again once it runs) or when the folder's watcher
    /// keeps the listing patched.
    ///
    /// A fresh read always reads the folder. When nothing in it changed,
    /// the listing already kept is returned, so its holders can tell by
    /// identity.
    #[must_use]
    pub fn read(&self, dir: &Path, fresh: bool) -> Option<Arc<Listing>> {
        let key = cache_key(dir);
        // Read before the folder is, so a change during the read leaves a
        // time that no longer matches rather than one that wrongly does.
        let mtime = dir_mtime(dir);
        let (held, epoch) = {
            let mut state = self.lock();
            (state.cache.get(&key), state.epoch(&key))
        };
        if !fresh
            && let (Some(mtime), Some(held)) = (mtime, &held)
            && held.dir_mtime == mtime
            && contents_readable(dir)
        {
            return Some(Arc::clone(&held.listing));
        }
        let Some(read) = read_entries(dir) else {
            self.lock().cache.remove(&key);
            return None;
        };
        let listing = match held {
            Some(held) if held.listing.same_entries(&read) => held.listing,
            _ => {
                // On this background thread, in parallel for a large folder.
                let _ = read.sort_keys();
                Arc::new(read)
            }
        };
        if let Some(dir_mtime) = mtime {
            let mut state = self.lock();
            if state.epoch(&key) == epoch {
                state.cache.put(
                    key,
                    Cached {
                        listing: Arc::clone(&listing),
                        dir_mtime,
                    },
                );
            }
        }
        Some(listing)
    }

    /// Patches the kept listing of `dir` with what its watcher saw, so the
    /// next read needs no disk. The changes' metadata is already read.
    pub fn apply(&self, dir: &Path, changes: &[ResolvedChange]) {
        let key = cache_key(dir);
        let (held, epoch) = {
            let mut state = self.lock();
            let epoch = state.bump(&key);
            (state.cache.get(&key), epoch)
        };
        let Some(held) = held else {
            return;
        };
        let edits: Vec<ListingChange<'_>> = changes
            .iter()
            .filter_map(ResolvedChange::listing_change)
            .collect();
        let listing = held
            .listing
            .with_changes(&edits)
            .map_or(held.listing, Arc::new);
        // Adding or removing an entry changed the folder's time.
        let mtime = dir_mtime(dir);
        let mut state = self.lock();
        // Another watcher of the folder got there meanwhile: its patch stands.
        if state.epoch(&key) != epoch {
            return;
        }
        match mtime {
            Some(dir_mtime) => state.cache.put(key, Cached { listing, dir_mtime }),
            None => state.cache.remove(&key),
        }
    }

    /// Forgets the listing of `dir`: the next read is from the disk.
    pub fn invalidate(&self, dir: &Path) {
        let key = cache_key(dir);
        let mut state = self.lock();
        let _ = state.bump(&key);
        state.cache.remove(&key);
    }
}

/// All callers pass paths as the core names folders.
fn cache_key(dir: &Path) -> Vec<u8> {
    #[cfg(windows)]
    {
        // Windows paths are case-insensitive: "C:\Foo" and "c:\foo" are one
        // folder.
        dir.to_string_lossy().to_ascii_lowercase().into_bytes()
    }
    #[cfg(not(windows))]
    {
        dir.as_os_str().as_encoded_bytes().to_vec()
    }
}

fn dir_mtime(dir: &Path) -> Option<u128> {
    let modified = std::fs::metadata(dir).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|since| since.as_nanos())
}

/// A folder's metadata stays readable after macOS takes away access to its
/// contents, so a kept listing is only served while the contents can still
/// be opened. (Opening is also what makes macOS ask for access the first
/// time.)
#[cfg_attr(
    not(target_os = "macos"),
    allow(clippy::missing_const_for_fn, reason = "only macOS takes access away")
)]
fn contents_readable(dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        std::fs::read_dir(dir).is_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_changes::ResolvedChange;

    fn names(listing: &Listing) -> Vec<String> {
        let mut names: Vec<String> = listing.iter().map(|e| e.file_name.to_owned()).collect();
        names.sort();
        names
    }

    fn folder(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for file in files {
            std::fs::write(dir.path().join(file), b"x").expect("write");
        }
        dir
    }

    /// What every cache must do, whether it keeps listings or not.
    fn reads_what_is_there(listings: &Listings) {
        let dir = folder(&["a.txt", "b.txt"]);
        let first = listings.read(dir.path(), false).expect("read");
        assert_eq!(names(&first), ["a.txt", "b.txt"]);

        // A file written to in place leaves the folder's time alone: a
        // fresh read still sees it.
        std::fs::write(dir.path().join("a.txt"), b"longer").expect("write");
        let fresh = listings.read(dir.path(), true).expect("read");
        let a = fresh.position("a.txt").expect("a");
        assert_eq!(fresh.meta(a).size, 6);

        // A new entry changes the folder's time: any read sees it. (Not at
        // once after the last change: some file systems keep coarse times.)
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(dir.path().join("c.txt"), b"x").expect("write");
        let grown = listings.read(dir.path(), false).expect("read");
        assert_eq!(names(&grown), ["a.txt", "b.txt", "c.txt"]);

        // What the watcher saw is in the next read, forgotten or patched.
        std::fs::remove_file(dir.path().join("b.txt")).expect("remove");
        listings.apply(
            dir.path(),
            &[ResolvedChange::from_disk(dir.path().join("b.txt"), true)],
        );
        let patched = listings.read(dir.path(), false).expect("read");
        assert_eq!(names(&patched), ["a.txt", "c.txt"]);

        listings.invalidate(dir.path());
        let again = listings.read(dir.path(), false).expect("read");
        assert_eq!(names(&again), ["a.txt", "c.txt"]);

        let gone = dir.path().join("not here");
        assert!(listings.read(&gone, false).is_none());
        assert!(listings.read(&gone, true).is_none());
    }

    #[test]
    fn every_cache_reads_what_is_there() {
        reads_what_is_there(&Listings::new(NoCache));
        reads_what_is_there(&Listings::new(MemoryCache::default()));
        // A budget too small to keep anything.
        reads_what_is_there(&Listings::new(MemoryCache::with_budget(0)));
    }

    #[test]
    fn a_kept_listing_answers_until_the_folder_changes() {
        let dir = folder(&["a.txt"]);
        let listings = Listings::new(MemoryCache::default());
        let first = listings.read(dir.path(), false).expect("read");
        let again = listings.read(dir.path(), false).expect("read");
        assert!(Arc::ptr_eq(&first, &again), "served without a new listing");

        // Read again from the disk and found the same: still that listing.
        let fresh = listings.read(dir.path(), true).expect("read");
        assert!(Arc::ptr_eq(&first, &fresh));

        std::fs::write(dir.path().join("a.txt"), b"longer").expect("write");
        let changed = listings.read(dir.path(), true).expect("read");
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_eq!(changed.meta(0).size, 6);
        // ... which is the one kept from then on.
        let kept = listings.read(dir.path(), false).expect("read");
        assert!(Arc::ptr_eq(&changed, &kept));
    }

    #[test]
    fn a_patched_listing_equals_the_folder_read_again() {
        let dir = folder(&["a.txt", "b.txt"]);
        std::fs::create_dir(dir.path().join("sub")).expect("create");
        let listings = Listings::new(MemoryCache::default());
        let _ = listings.read(dir.path(), false).expect("read");

        // Written to in place, and a folder touched: rows change, none move.
        std::fs::write(dir.path().join("b.txt"), b"longer").expect("write");
        std::fs::write(dir.path().join("sub/inner.txt"), b"x").expect("write");
        listings.apply(
            dir.path(),
            &[
                ResolvedChange::from_disk(dir.path().join("b.txt"), false),
                ResolvedChange::from_disk(dir.path().join("sub"), false),
            ],
        );
        let patched = listings.read(dir.path(), false).expect("read");
        let b = patched.position("b.txt").expect("b");
        assert_eq!(patched.meta(b).size, 6);
        let fresh = listings.read(dir.path(), true).expect("read");
        assert!(
            Arc::ptr_eq(&patched, &fresh),
            "the patch left nothing for a read to correct"
        );
    }

    #[test]
    fn a_read_overtaken_by_a_change_is_not_kept() {
        let dir = folder(&["a.txt"]);
        let listings = Listings::new(MemoryCache::default());
        let key = cache_key(dir.path());
        let before = listings.lock().epoch(&key);
        listings.invalidate(dir.path());
        assert_ne!(listings.lock().epoch(&key), before);

        // Forgetting the counts never brings an old number back.
        let (last, next) = {
            let mut state = listings.lock();
            let last = state.bump(&key);
            state.epochs.clear();
            (last, state.bump(&key))
        };
        assert!(next > last);
    }

    #[test]
    fn the_cache_stays_within_its_budget() {
        let small = Arc::new(Listing::from_entries(&[
            dirfleet_core::listing::DirEntry::test_new("/a/one.txt"),
        ]));
        let size = small.approx_bytes();
        let mut cache = MemoryCache::with_budget(size * 2);
        for dir in [b"a", b"b", b"c"] {
            cache.put(
                dir.to_vec(),
                Cached {
                    listing: Arc::clone(&small),
                    dir_mtime: 1,
                },
            );
        }
        assert!(cache.get(b"a").is_none(), "the oldest went");
        assert!(cache.get(b"b").is_some() && cache.get(b"c").is_some());
        cache.remove(b"b");
        assert_eq!(cache.bytes, size);
    }
}
