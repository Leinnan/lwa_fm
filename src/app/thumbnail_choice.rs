//! Video frames the user picked as a file's thumbnail instead of the default
//! first overview moment.
//!
//! They are the effects' thumbnail choices (`thumbnail_choices.json` beside
//! the core's state), which the media service draws posters from. Earlier
//! builds kept them in egui's sled database; [`import_once`] brings those in.
//!
//! A choice is tied to the file's revision and size: once the file changes,
//! its frames may show something else, so the default thumbnail returns.
use crate::helper::canonical_form;
use dirfleet_core::app::{ChosenFrame, ThumbnailChoiceOp};
use dirfleet_effects::thumbnail_choices::ThumbnailChoices;
use std::path::Path;
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;

/// The choices the core's handlers installed. A run without handlers yet
/// (none in the app; some tests) uses the process's unkept store, as
/// handlers without a state file do.
fn store() -> Arc<ThumbnailChoices> {
    ThumbnailChoices::installed().unwrap_or_else(|| ThumbnailChoices::shared(None))
}

fn key(path: &Path) -> String {
    canonical_form(path).to_string_lossy().into_owned()
}

/// The source position of the frame chosen for `path`, while the file still
/// has the `revision` and `size` it had when the frame was chosen.
#[cfg(test)]
#[must_use]
pub fn get(path: &Path, revision: u128, size: u64) -> Option<Duration> {
    store().get(&canonical_form(path), revision, size)
}

/// Whether `path` has a choice, current or not.
#[must_use]
pub fn has(path: &Path) -> bool {
    store().has(&canonical_form(path))
}

#[cfg(test)]
pub fn set(path: &Path, revision: u128, size: u64, timestamp: Duration) {
    store().apply(&ThumbnailChoiceOp::Set {
        path: key(path),
        frame: Some(ChosenFrame {
            at_ms: u64::try_from(timestamp.as_millis()).unwrap_or(u64::MAX),
            revision,
            size,
        }),
    });
}

/// Forgets the choice for `path`; returns whether there was one.
#[cfg(test)]
pub fn clear(path: &Path) -> bool {
    let store = store();
    let had = store.has(&canonical_form(path));
    store.apply(&ThumbnailChoiceOp::Set {
        path: key(path),
        frame: None,
    });
    had
}

/// Moves the choice of `from` (a file, or every file below a folder) to `to`.
pub fn rename(from: &Path, to: &Path) {
    store().apply(&ThumbnailChoiceOp::Rename(vec![(key(from), key(to))]));
}

/// Brings in the choices earlier builds kept in egui's sled database, the
/// first time the effects' file is made. The sled tree is left as it was.
#[cfg(not(test))]
pub fn import_once() {
    let store = store();
    if !store.is_fresh() {
        return;
    }
    let Ok(tree) = crate::app::database::SLED_DIRS.open_tree("thumbnail_choice") else {
        return;
    };
    store.import(sled_choices(&tree));
}

#[derive(bincode::Decode)]
struct SledChoice {
    timestamp_ms: u64,
    revision: u128,
    size: u64,
}

/// The choices in egui's old sled tree: path bytes to a bincode record.
fn sled_choices(tree: &sled::Tree) -> Vec<(String, ChosenFrame)> {
    tree.iter()
        .filter_map(Result::ok)
        .filter_map(|(key, value)| {
            let path = std::str::from_utf8(&key).ok()?.to_owned();
            let (choice, _): (SledChoice, _) =
                bincode::decode_from_slice(&value, bincode::config::standard()).ok()?;
            Some((
                path,
                ChosenFrame {
                    at_ms: choice.timestamp_ms,
                    revision: choice.revision,
                    size: choice.size,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(bincode::Encode)]
    struct OldChoice {
        timestamp_ms: u64,
        revision: u128,
        size: u64,
    }

    #[test]
    fn public_api_sets_follows_renames_and_clears() {
        let path = Path::new("/choice_api/clip.mp4");
        set(path, 3, 4, Duration::from_millis(250));
        assert!(has(path));
        assert_eq!(get(path, 3, 4), Some(Duration::from_millis(250)));
        assert_eq!(get(path, 4, 4), None, "a changed file has no choice");
        rename(Path::new("/choice_api"), Path::new("/choice_moved"));
        let moved = Path::new("/choice_moved/clip.mp4");
        assert!(!has(path));
        assert!(clear(moved));
        assert!(!clear(moved));
        assert_eq!(get(moved, 3, 4), None);
    }

    #[test]
    fn choices_kept_in_sled_come_into_a_new_file_once() {
        let folder = std::env::temp_dir().join(format!("lwa_choices_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        let db = sled::Config::new().temporary(true).open().expect("db");
        let tree = db.open_tree("thumbnail_choice").expect("tree");
        let record = OldChoice {
            timestamp_ms: 1_500,
            revision: 7,
            size: 9,
        };
        let bytes = bincode::encode_to_vec(record, bincode::config::standard()).expect("encode");
        tree.insert("/videos/a.mp4", bytes).expect("insert");

        let file = folder.join("thumbnail_choices.json");
        let store = ThumbnailChoices::load(Some(file.clone()));
        assert!(store.is_fresh());
        store.import(sled_choices(&tree));
        assert_eq!(
            store.get(Path::new("/videos/a.mp4"), 7, 9),
            Some(Duration::from_millis(1_500))
        );
        let reloaded = ThumbnailChoices::load(Some(file));
        assert!(!reloaded.is_fresh(), "the file is there now");
        assert!(reloaded.has(Path::new("/videos/a.mp4")));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
