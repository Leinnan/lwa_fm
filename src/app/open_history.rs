//! Files opened from the app: when they were last opened and how often.
//!
//! The filesystem's last access time misses opens made within an hour of the
//! previous access (NTFS only writes it once per hour) and cached listings keep
//! the old value, so "Date opened" combines it with this history.
//!
//! The records are the shared layer's (`dirfleet_effects::open_history`),
//! kept as `open_history.json` beside the core's state: the core sorts by
//! "Times opened" and "Date opened" with the same history egui records into
//! and draws from. What older versions kept in egui's own database is taken
//! in once, the first time that file is made.
use crate::data::{files::EntryRef, time::TimestampSeconds};
use bincode::{Decode, Encode};
use dirfleet_effects::open_history::{OpenHistory, OpenRecord as Kept};
use foldhash::{HashMap, HashMapExt};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    sync::{Arc, LazyLock},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Encode, Decode)]
pub struct OpenRecord {
    pub last_opened: TimestampSeconds,
    pub count: u32,
}

impl From<Kept> for OpenRecord {
    fn from(kept: Kept) -> Self {
        Self {
            last_opened: TimestampSeconds::from_unix(kept.last_opened),
            count: kept.count,
        }
    }
}

impl From<OpenRecord> for Kept {
    fn from(record: OpenRecord) -> Self {
        Self {
            last_opened: *record.last_opened,
            count: record.count,
        }
    }
}

/// The records older versions kept in egui's own database.
fn legacy_records(tree: &sled::Tree) -> Vec<(PathBuf, Kept)> {
    tree.iter()
        .filter_map(Result::ok)
        .filter_map(|(key, value)| {
            let path = PathBuf::from(std::str::from_utf8(&key).ok()?);
            let (record, _): (OpenRecord, _) =
                bincode::decode_from_slice(&value, bincode::config::standard()).ok()?;
            Some((path, record.into()))
        })
        .collect()
}

/// The history, shared with the core's handlers (the same file is the
/// same history).
static HISTORY: LazyLock<Arc<OpenHistory>> = LazyLock::new(|| {
    // Tests set no state file: they never touch the real history.
    let file = crate::app::core_state_file().map(|state| state.with_file_name("open_history.json"));
    let fresh = file.as_ref().is_some_and(|file| !file.exists());
    let history = OpenHistory::shared(file);
    #[cfg(not(test))]
    if fresh && let Ok(tree) = crate::app::database::SLED_DIRS.open_tree("open_history") {
        history.import(legacy_records(&tree));
    }
    #[cfg(test)]
    let _ = fresh;
    history
});

/// Bumped on every change, so views can tell their order may be stale.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn changed() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

static TRACKING: AtomicBool = AtomicBool::new(true);

/// Turns recording on or off (the "Remember opened files" setting).
pub fn set_tracking(enabled: bool) {
    TRACKING.store(enabled, Ordering::Relaxed);
}

/// Notes that the user opened `path`, when it is a file and recording is on.
pub fn opened(path: &Path) {
    if TRACKING.load(Ordering::Relaxed) && path.is_file() {
        record(path);
    }
}

/// Notes that `path` was just opened.
pub fn record(path: &Path) {
    HISTORY.record(&[path.to_path_buf()]);
    changed();
}

#[must_use]
pub fn get(path: &Path) -> Option<OpenRecord> {
    HISTORY.get(path).map(OpenRecord::from)
}

/// The record of a listed entry; cheap, and cheaper still when the history
/// is empty.
#[must_use]
pub fn of_entry(entry: &EntryRef<'_>) -> Option<OpenRecord> {
    HISTORY
        .record_in(Path::new(entry.dir.as_ref()), entry.file_name)
        .map(OpenRecord::from)
}

/// Forgets `paths`; returns whether any had a record.
pub fn forget<'a>(paths: impl IntoIterator<Item = &'a Path>) -> bool {
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| HISTORY.get(path).is_some())
        .map(Path::to_path_buf)
        .collect();
    if paths.is_empty() {
        return false;
    }
    HISTORY.forget(&paths);
    changed();
    true
}

/// Moves the record of `from` (a file, or every file below a folder) to `to`.
pub fn rename(from: &Path, to: &Path) {
    HISTORY.rename(&[(from.to_path_buf(), to.to_path_buf())]);
    changed();
}

pub fn clear() {
    HISTORY.clear();
    changed();
}

#[must_use]
pub fn is_empty() -> bool {
    HISTORY.is_empty()
}

/// The records of every file in `dir`, by name; `None` when there are none.
/// Lets a whole listing be looked up with one lock and one path lookup.
#[must_use]
pub fn records_in(dir: &Path) -> Option<HashMap<String, OpenRecord>> {
    let records = HISTORY.records_in(dir)?;
    let mut by_name = HashMap::with_capacity(records.len());
    by_name.extend(
        records
            .into_iter()
            .map(|(name, record)| (name, OpenRecord::from(record))),
    );
    Some(by_name)
}

/// "Date opened": the later of the app's record and the filesystem's last
/// access time.
#[must_use]
pub fn last_opened(record: Option<OpenRecord>, accessed: TimestampSeconds) -> TimestampSeconds {
    record.map_or(accessed, |record| record.last_opened.max(accessed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: u64) -> TimestampSeconds {
        TimestampSeconds::from(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
    }

    #[test]
    fn older_records_come_in_from_egui_s_own_database() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let tree = db.open_tree("open_history").expect("tree");
        let record = OpenRecord {
            last_opened: ts(70),
            count: 3,
        };
        let bytes = bincode::encode_to_vec(record, bincode::config::standard()).expect("encodes");
        tree.insert("/old/a.txt", bytes).expect("inserts");
        let records = legacy_records(&tree);
        assert_eq!(
            records,
            [(
                PathBuf::from("/old/a.txt"),
                Kept {
                    last_opened: 70,
                    count: 3
                }
            )]
        );
        let history = OpenHistory::shared(None);
        history.import(records);
        assert_eq!(
            history.get(Path::new("/old/a.txt")).map(OpenRecord::from),
            Some(record)
        );
    }

    #[test]
    fn egui_s_records_are_the_ones_the_core_sorts_by() {
        let path = Path::new("/shared_history/report.pdf");
        record(path);
        record(path);
        assert_eq!(get(path).map(|record| record.count), Some(2));
        let listing = dirfleet_core::listing::Listing::from_entries(&[
            crate::data::files::DirEntry::test_new("/shared_history/report.pdf"),
            crate::data::files::DirEntry::test_new("/shared_history/other.pdf"),
        ]);
        let keys = dirfleet_effects::sort::OpeningHistory::keys(&**HISTORY, &listing);
        let counts: Vec<u32> = keys.iter().map(|(count, _)| *count).collect();
        assert_eq!(counts, [2, 0]);
        assert!(forget([path]));
    }

    #[test]
    fn date_opened_is_the_later_of_record_and_access_time() {
        let record = OpenRecord {
            last_opened: ts(50),
            count: 1,
        };
        assert_eq!(last_opened(Some(record), ts(40)), ts(50));
        assert_eq!(last_opened(Some(record), ts(60)), ts(60));
        assert_eq!(last_opened(None, ts(40)), ts(40));
    }

    #[test]
    fn renaming_a_folder_moves_the_records_below_it() {
        record(Path::new("/rename_src/sub/x.txt"));
        rename(Path::new("/rename_src"), Path::new("/rename_dst"));
        assert!(get(Path::new("/rename_src/sub/x.txt")).is_none());
        assert_eq!(
            get(Path::new("/rename_dst/sub/x.txt")).map(|record| record.count),
            Some(1)
        );
        assert!(forget([Path::new("/rename_dst/sub/x.txt")]));
    }
}
