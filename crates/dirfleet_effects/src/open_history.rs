//! Files opened from the app: when each was last opened and how often.
//!
//! As egui's open history: the file system's access time misses opens and
//! goes stale in cached listings, so "Date opened" combines the two. Kept as
//! JSON beside the app's state.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::SystemTime;

use dirfleet_core::listing::Listing;
use serde::{Deserialize, Serialize};

use crate::paths::{canonical_form, normalize_path, normalized_key, normalized_name};
use crate::sort::OpeningHistory;

/// The oldest records are dropped beyond this many files.
const MAX_RECORDS: usize = 10_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRecord {
    /// Unix time.
    pub last_opened: u32,
    pub count: u32,
}

#[derive(Debug, Clone)]
struct StoredEntry {
    /// Path in its display spelling, preserved when saving to JSON.
    path: PathBuf,
    record: OpenRecord,
}

type ByDir = HashMap<String, HashMap<String, StoredEntry>>;

enum WriteMsg {
    Dirty,
    Flush(Sender<()>),
}

struct Writer {
    tx: Mutex<Sender<WriteMsg>>,
    handle: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Records grouped by normalized folder and file name, so a listing looks
/// its folder up once and then each entry by name without filesystem calls.
pub struct OpenHistory {
    by_dir: Arc<RwLock<ByDir>>,
    version: AtomicU64,
    file: Option<PathBuf>,
    writer: OnceLock<Writer>,
    /// The tags kept beside the history: whoever orders a listing has
    /// both at hand.
    tags: RwLock<Option<Arc<crate::tags::TagStore>>>,
}

impl Default for OpenHistory {
    fn default() -> Self {
        Self {
            by_dir: Arc::default(),
            version: AtomicU64::new(0),
            file: None,
            writer: OnceLock::new(),
            tags: RwLock::new(None),
        }
    }
}

/// The histories kept in files, one for each file, so every user of a file
/// (the core's handlers, and the egui app's own views) sees the same records.
static SHARED: Mutex<Vec<(PathBuf, std::sync::Weak<OpenHistory>)>> = Mutex::new(Vec::new());

/// Syscall-free split into `(normalized_dir_key, normalized_name_key, display_path)`.
fn split_lexical(path: &Path) -> Option<(String, String, PathBuf)> {
    let path = canonical_form(path);
    let name = path.file_name()?.to_string_lossy();
    let parent = path.parent()?;
    let dir_key = normalized_key(&parent.to_string_lossy());
    let name_key = normalized_name(&name);
    Some((dir_key, name_key, path))
}

/// Split resolving symlinks on the parent folder when it exists, so paths
/// opened through a symlinked parent match listings of the real folder.
fn split_resolved(path: &Path) -> Option<(String, String, PathBuf)> {
    let path = canonical_form(path);
    let name = path.file_name()?.to_owned();
    let parent = normalize_path(path.parent()?);
    let resolved = parent.join(&name);
    let dir_key = normalized_key(&parent.to_string_lossy());
    let name_key = normalized_name(&name.to_string_lossy());
    Some((dir_key, name_key, resolved))
}

fn dir_key_lexical(dir: &Path) -> String {
    normalized_key(&dir.to_string_lossy())
}

fn now() -> u32 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|since| u32::try_from(since.as_secs()).ok())
        .unwrap_or_else(|| {
            if SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .is_ok()
            {
                u32::MAX
            } else {
                0
            }
        })
}

fn snapshot(by_dir: &ByDir) -> HashMap<PathBuf, OpenRecord> {
    by_dir
        .values()
        .flat_map(|names| names.values().map(|entry| (entry.path.clone(), entry.record)))
        .collect()
}

fn write_snapshot(file: &Path, by_dir: &RwLock<ByDir>) {
    let flat = {
        let guard = by_dir.read().unwrap_or_else(PoisonError::into_inner);
        snapshot(&guard)
    };
    match serde_json::to_vec(&flat) {
        Ok(bytes) => {
            if let Err(error) = crate::storage::write_atomically(file, &bytes) {
                log::warn!("open history not saved: {error}");
            }
        }
        Err(error) => log::warn!("open history not saved: {error}"),
    }
}

fn backup_corrupt(file: &Path) {
    let mut name = file
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_else(|| std::ffi::OsString::from("open_history.json"));
    name.push(".corrupt");
    let backup = file.with_file_name(name);
    if !backup.exists()
        && let Err(error) = std::fs::rename(file, &backup)
    {
        log::warn!(
            "could not back up corrupt open history {}: {error}",
            file.display()
        );
    }
}

impl OpenHistory {
    /// The history kept in `file`, or none kept when there is no file.
    /// Does not issue `canonicalize` syscalls at load time.
    pub fn load(file: Option<PathBuf>) -> Self {
        let records: HashMap<PathBuf, OpenRecord> = file
            .as_deref()
            .and_then(|file| match std::fs::read(file) {
                Ok(bytes) => match serde_json::from_slice(&bytes) {
                    Ok(parsed) => Some(parsed),
                    Err(error) => {
                        log::warn!(
                            "open history at {} could not be parsed ({error}); backing up",
                            file.display()
                        );
                        backup_corrupt(file);
                        None
                    }
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    log::warn!("open history at {} could not be read: {error}", file.display());
                    None
                }
            })
            .unwrap_or_default();
        let mut by_dir: ByDir = HashMap::new();
        for (path, record) in records {
            if let Some((dir_key, name_key, clean_path)) = split_lexical(&path) {
                let entry = by_dir
                    .entry(dir_key)
                    .or_default()
                    .entry(name_key)
                    .or_insert_with(|| StoredEntry {
                        path: clean_path,
                        record,
                    });
                // If duplicate spellings collapsed into one key, keep the
                // more recent / higher count.
                if record.last_opened > entry.record.last_opened {
                    entry.record.last_opened = record.last_opened;
                }
                if record.count > entry.record.count {
                    entry.record.count = record.count;
                }
            }
        }
        Self {
            by_dir: Arc::new(RwLock::new(by_dir)),
            version: AtomicU64::new(0),
            file,
            writer: OnceLock::new(),
            tags: RwLock::new(None),
        }
    }

    /// The history kept in `file`, shared with everyone else who asks for
    /// that file while it is held; a history of its own without a file.
    pub fn shared(file: Option<PathBuf>) -> Arc<Self> {
        let Some(path) = file else {
            return Arc::new(Self::load(None));
        };
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, history)| history.strong_count() > 0);
        if let Some(history) = shared
            .iter()
            .find(|(kept, _)| *kept == path)
            .and_then(|(_, history)| history.upgrade())
        {
            return history;
        }
        let history = Arc::new(Self::load(Some(path.clone())));
        shared.push((path, Arc::downgrade(&history)));
        history
    }

    /// Keeps the tags beside the history; the latest given count.
    pub fn attach_tags(&self, tags: Arc<crate::tags::TagStore>) {
        *self.tags.write().unwrap_or_else(PoisonError::into_inner) = Some(tags);
    }

    /// Monotonic counter incremented on every mutation.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    /// The record of `name` in `dir` (as listings name folders), with no
    /// file system call: cheap enough for every row drawn.
    pub fn record_in(&self, dir: &Path, name: &str) -> Option<OpenRecord> {
        let by_dir = self.by_dir.read().unwrap_or_else(PoisonError::into_inner);
        if by_dir.is_empty() {
            return None;
        }
        by_dir
            .get(&dir_key_lexical(dir))?
            .get(&normalized_name(name))
            .map(|entry| entry.record)
    }

    /// The records of every file in `dir` (as listings name folders), keyed
    /// by each entry's display name; `None` when there are none.
    pub fn records_in(&self, dir: &Path) -> Option<HashMap<String, OpenRecord>> {
        let by_dir = self.by_dir.read().unwrap_or_else(PoisonError::into_inner);
        if by_dir.is_empty() {
            return None;
        }
        let names = by_dir.get(&dir_key_lexical(dir))?;
        Some(
            names
                .values()
                .filter_map(|entry| {
                    let file_name = entry.path.file_name()?.to_string_lossy().into_owned();
                    Some((file_name, entry.record))
                })
                .collect(),
        )
    }

    /// Syscall-free check for whether any of `paths` currently has a record.
    pub fn has_any(&self, paths: &[PathBuf]) -> bool {
        let by_dir = self.by_dir.read().unwrap_or_else(PoisonError::into_inner);
        if by_dir.is_empty() {
            return false;
        }
        paths.iter().any(|path| {
            split_lexical(path).is_some_and(|(dir_key, name_key, _)| {
                by_dir
                    .get(&dir_key)
                    .is_some_and(|names| names.contains_key(&name_key))
            })
        })
    }

    /// Takes in records kept elsewhere before (the egui app's own history),
    /// leaving alone the files already recorded here.
    pub fn import(&self, records: Vec<(PathBuf, OpenRecord)>) {
        if records.is_empty() {
            return;
        }
        self.change(|by_dir| {
            let mut changed = false;
            for (path, record) in records {
                if let Some((dir_key, name_key, clean_path)) = split_lexical(&path) {
                    let entry = by_dir.entry(dir_key).or_default().entry(name_key);
                    if matches!(entry, std::collections::hash_map::Entry::Vacant(_)) {
                        entry.or_insert(StoredEntry {
                            path: clean_path,
                            record,
                        });
                        changed = true;
                    }
                }
            }
            if changed {
                trim(by_dir);
            }
            changed
        });
    }

    /// Syscall-free lookup of `path`.
    pub fn get(&self, path: &Path) -> Option<OpenRecord> {
        let (dir_key, name_key, _) = split_lexical(path)?;
        let by_dir = self.by_dir.read().unwrap_or_else(PoisonError::into_inner);
        by_dir
            .get(&dir_key)?
            .get(&name_key)
            .map(|entry| entry.record)
    }

    /// Counts one more open of each path, now (clamped so clock rollbacks
    /// never decrease `last_opened`).
    pub fn record(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let now = now();
        self.change(|by_dir| {
            let mut changed = false;
            for (dir_key, name_key, resolved_path) in paths.iter().filter_map(|p| split_resolved(p))
            {
                let entry = by_dir
                    .entry(dir_key)
                    .or_default()
                    .entry(name_key)
                    .or_insert_with(|| StoredEntry {
                        path: resolved_path,
                        record: OpenRecord::default(),
                    });
                entry.record.count = entry.record.count.saturating_add(1);
                entry.record.last_opened = entry.record.last_opened.max(now);
                changed = true;
            }
            if changed {
                trim(by_dir);
            }
            changed
        });
    }

    pub fn forget(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.change(|by_dir| {
            let mut changed = false;
            for (dir_key, name_key, _) in paths.iter().filter_map(|p| split_resolved(p)) {
                if let Some(names) = by_dir.get_mut(&dir_key)
                    && names.remove(&name_key).is_some()
                {
                    changed = true;
                    if names.is_empty() {
                        by_dir.remove(&dir_key);
                    }
                }
            }
            changed
        });
    }

    /// Moves the records of each `from` (a file, or every file below a
    /// folder) to `to`. Performed in two phases so swaps (`a ↔ b`), chains
    /// (`a → b → c`), and replacing moves never corrupt each other.
    pub fn rename(&self, pairs: &[(PathBuf, PathBuf)]) {
        if pairs.is_empty() {
            return;
        }
        struct Rule {
            from_norm: PathBuf,
            to_display: PathBuf,
            to_norm: PathBuf,
        }
        let rules: Vec<Rule> = pairs
            .iter()
            .filter(|(from, to)| from != to)
            .map(|(from, to)| {
                let from_resolved = split_resolved(from)
                    .map_or_else(|| canonical_form(from), |(_, _, p)| p);
                let to_resolved = split_resolved(to)
                    .map_or_else(|| canonical_form(to), |(_, _, p)| p);
                Rule {
                    from_norm: PathBuf::from(normalized_key(&from_resolved.to_string_lossy())),
                    to_display: to_resolved.clone(),
                    to_norm: PathBuf::from(normalized_key(&to_resolved.to_string_lossy())),
                }
            })
            .filter(|rule| rule.from_norm != rule.to_norm || rule.to_display != rule.from_norm)
            .collect();
        if rules.is_empty() {
            return;
        }
        self.change(|by_dir| {
            // Phase 1: find every record matched by any rule (longest prefix wins)
            // and collect targets to clear (including replaced destinations).
            let mut remove_keys: Vec<(String, String)> = Vec::new();
            let mut moved: Vec<(String, String, StoredEntry)> = Vec::new();
            for (dir_key, names) in by_dir.iter() {
                for (name_key, entry) in names {
                    let entry_norm =
                        PathBuf::from(normalized_key(&entry.path.to_string_lossy()));
                    let best = rules
                        .iter()
                        .filter(|rule| entry_norm.starts_with(&rule.from_norm))
                        .max_by_key(|rule| rule.from_norm.as_os_str().len());
                    if let Some(rule) = best {
                        let Ok(rest) = entry_norm.strip_prefix(&rule.from_norm) else {
                            continue;
                        };
                        let new_path = if rest.as_os_str().is_empty() {
                            rule.to_display.clone()
                        } else {
                            // Preserve the relative suffix's display casing from entry.path.
                            let depth = rule.from_norm.components().count();
                            let suffix: PathBuf = entry.path.components().skip(depth).collect();
                            rule.to_display.join(suffix)
                        };
                        remove_keys.push((dir_key.clone(), name_key.clone()));
                        if let Some((new_dir, new_name, clean_path)) = split_lexical(&new_path) {
                            moved.push((
                                new_dir,
                                new_name,
                                StoredEntry {
                                    path: clean_path,
                                    record: entry.record,
                                },
                            ));
                        }
                    }
                }
            }
            // Clear stale records at destination paths (e.g., move replacing
            // an existing file drops the replaced file's history even when the
            // source had no record).
            let mut replaced_removed = false;
            for rule in &rules {
                if let Some((to_dir, to_name, _)) = split_lexical(&rule.to_display)
                    && let Some(names) = by_dir.get_mut(&to_dir)
                    && names.remove(&to_name).is_some()
                {
                    replaced_removed = true;
                    if names.is_empty() {
                        by_dir.remove(&to_dir);
                    }
                }
            }
            if remove_keys.is_empty() && !replaced_removed {
                return false;
            }
            // Phase 2: remove all sources, then insert all moved records.
            for (dir_key, name_key) in remove_keys {
                if let Some(names) = by_dir.get_mut(&dir_key) {
                    names.remove(&name_key);
                    if names.is_empty() {
                        by_dir.remove(&dir_key);
                    }
                }
            }
            for (new_dir, new_name, entry) in moved {
                by_dir
                    .entry(new_dir)
                    .or_default()
                    .insert(new_name, entry);
            }
            true
        });
    }

    pub fn clear(&self) {
        self.change(|by_dir| {
            if by_dir.is_empty() {
                return false;
            }
            by_dir.clear();
            true
        });
    }

    fn writer(&self) -> Option<&Writer> {
        let file = self.file.clone()?;
        Some(self.writer.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<WriteMsg>();
            let by_dir = Arc::clone(&self.by_dir);
            let handle = std::thread::Builder::new()
                .name("dirfleet_history_writer".into())
                .spawn(move || {
                    while let Ok(msg) = rx.recv() {
                        let mut flushes = Vec::new();
                        if let WriteMsg::Flush(done) = msg {
                            flushes.push(done);
                        }
                        // Coalesce any queued dirty/flush signals so bursts write once.
                        while let Ok(next) = rx.try_recv() {
                            if let WriteMsg::Flush(done) = next {
                                flushes.push(done);
                            }
                        }
                        write_snapshot(&file, &by_dir);
                        for done in flushes {
                            let _ = done.send(());
                        }
                    }
                })
                .ok();
            Writer {
                tx: Mutex::new(tx),
                handle: Mutex::new(handle),
            }
        }))
    }

    /// Waits for all queued writes to finish persisting to disk.
    pub fn flush(&self) {
        let Some(writer) = self.writer.get() else {
            return;
        };
        let (done_tx, done_rx) = mpsc::channel();
        if writer
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(WriteMsg::Flush(done_tx))
            .is_ok()
        {
            let _ = done_rx.recv();
        }
    }

    fn change(&self, edit: impl FnOnce(&mut ByDir) -> bool) {
        let changed = {
            let mut by_dir = self.by_dir.write().unwrap_or_else(PoisonError::into_inner);
            let changed = edit(&mut by_dir);
            if changed {
                self.version.fetch_add(1, Ordering::Relaxed);
            }
            changed
        };
        if !changed {
            return;
        }
        if let Some(writer) = self.writer() {
            let _ = writer
                .tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .send(WriteMsg::Dirty);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_dir
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
    }
}

impl Drop for OpenHistory {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            let handle = writer
                .handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            // Drop the sender so the writer exits after flushing the final snapshot.
            drop(writer);
            if let Some(handle) = handle {
                let _ = handle.join();
            }
        }
    }
}

/// Drops the least recently opened records beyond [`MAX_RECORDS`], and a
/// tenth more so this runs rarely.
fn trim(by_dir: &mut ByDir) {
    let len: usize = by_dir.values().map(HashMap::len).sum();
    if len <= MAX_RECORDS {
        return;
    }
    let mut all: Vec<(u32, String, String)> = by_dir
        .iter()
        .flat_map(|(dir, names)| {
            names
                .iter()
                .map(|(name, entry)| (entry.record.last_opened, dir.clone(), name.clone()))
        })
        .collect();
    let drop_count = (len - MAX_RECORDS + MAX_RECORDS / 10).min(all.len());
    if drop_count > 0 && drop_count < all.len() {
        all.select_nth_unstable_by_key(drop_count, |(last_opened, _, _)| *last_opened);
    }
    for (_, dir, name) in all.into_iter().take(drop_count) {
        if let Some(names) = by_dir.get_mut(&dir) {
            names.remove(&name);
        }
    }
    by_dir.retain(|_, names| !names.is_empty());
}

impl OpeningHistory for OpenHistory {
    fn tags(&self) -> Option<Arc<crate::tags::TagStore>> {
        self.tags
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `(times opened, last opened)` for each entry; last opened is the later
    /// of the recorded open and the file system's access time.
    fn keys(&self, listing: &Listing) -> Vec<(u32, u32)> {
        // The listing's folders' records, copied so the lock is held briefly.
        let folders: Vec<Option<HashMap<String, OpenRecord>>> = {
            let by_dir = self.by_dir.read().unwrap_or_else(PoisonError::into_inner);
            if by_dir.is_empty() {
                Vec::new()
            } else {
                listing
                    .dirs()
                    .iter()
                    .map(|dir| {
                        by_dir
                            .get(&normalized_key(dir.as_ref()))
                            .map(|names| {
                                names
                                    .iter()
                                    .map(|(k, entry)| (k.clone(), entry.record))
                                    .collect()
                            })
                    })
                    .collect()
            }
        };
        (0..listing.len())
            .map(|index| {
                let accessed = *listing.meta(index).accessed_at;
                let record = folders
                    .get(listing.dir_index(index))
                    .and_then(Option::as_ref)
                    .and_then(|names| names.get(&normalized_name(listing.name(index))));
                record.map_or((0, accessed), |record| {
                    (record.count, record.last_opened.max(accessed))
                })
            })
            .collect()
    }
}

impl OpenHistory {
    /// Each entry's open keys, or none when nothing was ever opened (the
    /// core then falls back to access times).
    pub fn keys_if_any(&self, listing: &Listing) -> Vec<(u32, u32)> {
        if self.is_empty() {
            Vec::new()
        } else {
            self.keys(listing)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_file_s_history_is_shared_and_takes_in_older_records() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("open_history.json");
        let doc = dir.path().join("a.txt");
        let first = OpenHistory::shared(Some(file.clone()));
        let second = OpenHistory::shared(Some(file));
        assert!(Arc::ptr_eq(&first, &second));
        first.record(std::slice::from_ref(&doc));
        assert_eq!(second.get(&doc).map(|r| r.count), Some(1));
        let older = OpenRecord {
            last_opened: 7,
            count: 9,
        };
        let other = dir.path().join("b.txt");
        second.import(vec![(doc.clone(), older), (other.clone(), older)]);
        assert_eq!(
            first.get(&doc).map(|r| r.count),
            Some(1),
            "what is here stays"
        );
        assert_eq!(first.get(&other), Some(older), "what was not here comes in");
        // By the folder as listings of it name it: symlinks resolved.
        let resolved = dir.path().canonicalize().expect("resolves");
        assert!(first.records_in(&resolved).is_some());
        assert_eq!(first.record_in(&resolved, "b.txt"), Some(older));
        let alone = OpenHistory::shared(None);
        assert!(alone.is_empty(), "no file: a history of its own");
    }

    #[test]
    fn opens_are_counted_kept_and_forgotten() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("open_history.json");
        let doc = dir.path().join("a.txt");
        let history = OpenHistory::load(Some(file.clone()));
        history.record(std::slice::from_ref(&doc));
        history.record(std::slice::from_ref(&doc));
        assert_eq!(history.get(&doc).map(|r| r.count), Some(2));
        history.flush();

        let again = OpenHistory::load(Some(file));
        assert_eq!(again.get(&doc).map(|r| r.count), Some(2));
        again.forget(std::slice::from_ref(&doc));
        assert_eq!(again.get(&doc), None);
    }

    #[test]
    fn swaps_and_chains_preserve_every_record() {
        let dir = tempfile::tempdir().expect("temp dir");
        let history = OpenHistory::load(None);
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        let c = dir.path().join("c.txt");
        history.record(std::slice::from_ref(&a));
        history.record(std::slice::from_ref(&b));
        history.record(std::slice::from_ref(&b));
        history.record(std::slice::from_ref(&c));
        history.record(std::slice::from_ref(&c));
        history.record(std::slice::from_ref(&c));

        // Swap a <-> b.
        history.rename(&[(a.clone(), b.clone()), (b.clone(), a.clone())]);
        assert_eq!(history.get(&a).map(|r| r.count), Some(2));
        assert_eq!(history.get(&b).map(|r| r.count), Some(1));

        // Chain a -> b -> c (old a becomes b, old b becomes c, old c is replaced).
        history.rename(&[(a.clone(), b.clone()), (b.clone(), c.clone())]);
        assert_eq!(history.get(&a), None);
        assert_eq!(history.get(&b).map(|r| r.count), Some(2));
        assert_eq!(history.get(&c).map(|r| r.count), Some(1));
    }

    #[test]
    fn replacing_target_drops_old_record_even_when_source_has_none() {
        let dir = tempfile::tempdir().expect("temp dir");
        let history = OpenHistory::load(None);
        let src = dir.path().join("src.txt");
        let dst = dir.path().join("dst.txt");
        history.record(std::slice::from_ref(&dst));
        assert_eq!(history.get(&dst).map(|r| r.count), Some(1));
        history.rename(&[(src, dst.clone())]);
        assert_eq!(history.get(&dst), None);
    }

    #[test]
    fn corrupt_json_is_backed_up_instead_of_silently_overwritten() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("open_history.json");
        std::fs::write(&file, b"{not valid json").expect("write corrupt");
        let history = OpenHistory::load(Some(file.clone()));
        assert!(history.is_empty());
        assert!(dir.path().join("open_history.json.corrupt").exists());
        assert!(!file.exists());
    }

    #[test]
    fn last_opened_never_moves_backwards() {
        let history = OpenHistory::load(None);
        let doc = PathBuf::from("/monotonic/a.txt");
        let future = OpenRecord {
            last_opened: u32::MAX - 10,
            count: 5,
        };
        history.import(vec![(doc.clone(), future)]);
        history.record(std::slice::from_ref(&doc));
        let updated = history.get(&doc).expect("record");
        assert_eq!(updated.count, 6);
        assert_eq!(updated.last_opened, u32::MAX - 10);
    }

    #[test]
    fn rename_does_not_match_sibling_prefix() {
        let history = OpenHistory::load(None);
        let foo = PathBuf::from("/prefix/foo");
        let foobar = PathBuf::from("/prefix/foobar");
        let nested = PathBuf::from("/prefix/foo/a.txt");
        history.record(&[foobar.clone(), nested.clone()]);
        history.rename(&[(foo, PathBuf::from("/prefix/bar"))]);
        assert_eq!(history.get(&foobar).map(|r| r.count), Some(1));
        assert_eq!(history.get(&nested), None);
        assert_eq!(
            history.get(Path::new("/prefix/bar/a.txt")).map(|r| r.count),
            Some(1)
        );
    }
}
