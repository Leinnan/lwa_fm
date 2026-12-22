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
use std::{
    path::{Path, PathBuf},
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

/// Where the history is kept: beside the core's state, once the app has
/// said ([`keep_beside`]). Tests say nothing and never touch the real one.
static FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keeps the history beside the core's `state` file, where the core's
/// handlers keep theirs. Called once, at start, before anything is opened.
pub fn keep_beside(state: Option<&Path>) {
    if let Some(state) = state {
        let _ = FILE.set(state.with_file_name("open_history.json"));
    }
}

/// The history, shared with the core's handlers (the same file is the
/// same history).
static HISTORY: LazyLock<Arc<OpenHistory>> = LazyLock::new(|| {
    let file = FILE.get().cloned();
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

/// Where the context counts the changes this app made to the history, so
/// views can tell their order may be stale.
fn generation_id() -> egui::Id {
    egui::Id::unique("dirfleet_open_history_generation")
}

fn changed(ctx: &egui::Context) {
    ctx.data_mut(|data| *data.get_temp_mut_or_default::<u64>(generation_id()) += 1);
}

/// The history itself, as the core's handlers read it.
#[cfg(test)]
pub fn history() -> Arc<OpenHistory> {
    Arc::clone(&HISTORY)
}

pub fn generation(ctx: &egui::Context) -> u64 {
    ctx.data(|data| data.get_temp::<u64>(generation_id()).unwrap_or(0))
        .wrapping_add(HISTORY.version())
}

/// Syscall-free check for whether any of `paths` has an open history record.
#[must_use]
pub fn has_any(paths: &[PathBuf]) -> bool {
    HISTORY.has_any(paths)
}

/// Notes that the user opened `path`, when it is a file and `tracking`
/// (the core's "Remember opened files" setting).
pub fn opened(ctx: &egui::Context, path: &Path, tracking: bool) {
    if tracking && path.is_file() {
        record(ctx, path);
    }
}

/// Notes that `path` was just opened.
pub fn record(ctx: &egui::Context, path: &Path) {
    HISTORY.record(&[path.to_path_buf()]);
    changed(ctx);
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
pub fn forget<'a>(ctx: &egui::Context, paths: impl IntoIterator<Item = &'a Path>) -> bool {
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| HISTORY.get(path).is_some())
        .map(Path::to_path_buf)
        .collect();
    if paths.is_empty() {
        return false;
    }
    HISTORY.forget(&paths);
    changed(ctx);
    true
}

/// Moves the record of `from` (a file, or every file below a folder) to `to`.
#[cfg(test)]
pub fn rename(ctx: &egui::Context, from: &Path, to: &Path) {
    HISTORY.rename(&[(from.to_path_buf(), to.to_path_buf())]);
    changed(ctx);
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
        let ctx = egui::Context::default();
        let path = Path::new("/shared_history/report.pdf");
        record(&ctx, path);
        record(&ctx, path);
        assert_eq!(get(path).map(|record| record.count), Some(2));
        let listing = dirfleet_core::listing::Listing::from_entries(&[
            crate::data::files::DirEntry::test_new("/shared_history/report.pdf"),
            crate::data::files::DirEntry::test_new("/shared_history/other.pdf"),
        ]);
        let keys = dirfleet_effects::sort::OpeningHistory::keys(&**HISTORY, &listing);
        let counts: Vec<u32> = keys.iter().map(|(count, _)| *count).collect();
        assert_eq!(counts, [2, 0]);
        assert!(forget(&ctx, [path]));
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
        let ctx = egui::Context::default();
        record(&ctx, Path::new("/rename_src/sub/x.txt"));
        rename(&ctx, Path::new("/rename_src"), Path::new("/rename_dst"));
        assert!(get(Path::new("/rename_src/sub/x.txt")).is_none());
        assert_eq!(
            get(Path::new("/rename_dst/sub/x.txt")).map(|record| record.count),
            Some(1)
        );
        assert!(forget(&ctx, [Path::new("/rename_dst/sub/x.txt")]));
    }
}
