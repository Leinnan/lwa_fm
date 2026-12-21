//! Video frames chosen as thumbnails, as egui's `thumbnail_choice`.
//!
//! They are kept as JSON beside the app's state, by path as the core names
//! it. A choice holds
//! for the version of the file (revision and size) it was made for, so a
//! changed file gets its default thumbnail back.
//!
//! There is one store per file in a process ([`ThumbnailChoices::shared`]),
//! and the media service draws posters from the one installed last.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Once, PoisonError, RwLock, Weak};
use std::time::Duration;

use dirfleet_core::app::{ChosenFrame, ThumbnailChoiceOp, ThumbnailChoices as Listed};

#[derive(Default)]
pub struct ThumbnailChoices {
    by_path: RwLock<BTreeMap<String, ChosenFrame>>,
    file: Option<PathBuf>,
    /// Whether `file` did not exist yet when the choices were loaded, so
    /// choices an earlier build kept elsewhere may be brought in.
    fresh: bool,
}

/// The choices the media service draws from.
static INSTALLED: RwLock<Option<Arc<ThumbnailChoices>>> = RwLock::new(None);

/// The stores kept in files, one per file.
static SHARED: Mutex<Vec<(PathBuf, Weak<ThumbnailChoices>)>> = Mutex::new(Vec::new());

/// The store of a run that keeps nothing in files: one for the process, as
/// every part of such a run (the tests) means the same choices.
static UNKEPT: LazyLock<Arc<ThumbnailChoices>> =
    LazyLock::new(|| Arc::new(ThumbnailChoices::load(None)));

/// Whether two paths name the same file. On Windows `/` and `\\` are both
/// separators, and a core path and a shell path may each use either.
fn same_path(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.replace('\\', "/") == b.replace('\\', "/")
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// The key in `by_path` for `path`, as paths saved earlier may use other
/// separators.
fn find_key(by_path: &BTreeMap<String, ChosenFrame>, path: &str) -> Option<String> {
    if by_path.contains_key(path) {
        return Some(path.to_owned());
    }
    by_path.keys().find(|key| same_path(key, path)).cloned()
}

/// Stores `frame` for `path`, keeping the key's spelling when it is there.
fn insert_choice(
    by_path: &mut BTreeMap<String, ChosenFrame>,
    path: &str,
    frame: ChosenFrame,
) -> bool {
    let key = find_key(by_path, path).unwrap_or_else(|| path.to_owned());
    by_path.insert(key, frame) != Some(frame)
}

impl ThumbnailChoices {
    /// The choices kept in `file`, or none kept when there is no file.
    pub fn load(file: Option<PathBuf>) -> Self {
        let bytes = file.as_deref().and_then(|file| std::fs::read(file).ok());
        let fresh = file.is_some() && bytes.is_none();
        let by_path = bytes
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            by_path: RwLock::new(by_path),
            file,
            fresh,
        }
    }

    /// The choices kept in `file`, shared with everyone else in the process
    /// who asks for that file (or for none).
    pub fn shared(file: Option<PathBuf>) -> Arc<Self> {
        let Some(path) = file else {
            return Arc::clone(&UNKEPT);
        };
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|(_, choices)| choices.strong_count() > 0);
        if let Some(choices) = shared
            .iter()
            .find(|(kept, _)| *kept == path)
            .and_then(|(_, choices)| choices.upgrade())
        {
            return choices;
        }
        let choices = Arc::new(Self::load(Some(path.clone())));
        shared.push((path, Arc::downgrade(&choices)));
        choices
    }

    /// The choices posters are drawn from, once handlers installed some.
    pub fn installed() -> Option<Arc<Self>> {
        INSTALLED
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Makes these the choices posters are drawn from.
    pub fn install(self: &Arc<Self>) {
        static HOOK: Once = Once::new();
        HOOK.call_once(|| {
            crate::media::set_chosen_frames(|path, revision, size| {
                Self::installed()?.get(path, revision, size)
            });
        });
        *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(self));
    }

    /// Whether the file did not exist when these choices were loaded.
    pub const fn is_fresh(&self) -> bool {
        self.fresh
    }

    /// Brings in choices an earlier build kept, where none was made here.
    pub fn import(&self, choices: impl IntoIterator<Item = (String, ChosenFrame)>) {
        let mut by_path = self.by_path.write().unwrap_or_else(PoisonError::into_inner);
        let before = by_path.len();
        for (path, chosen) in choices {
            by_path.entry(path).or_insert(chosen);
        }
        if by_path.len() != before {
            self.save(&by_path);
        }
    }

    /// Whether a frame was chosen for `path`, for any version of it.
    pub fn has(&self, path: &Path) -> bool {
        let by_path = self.by_path.read().unwrap_or_else(PoisonError::into_inner);
        find_key(&by_path, path.to_string_lossy().as_ref()).is_some()
    }

    /// The frame chosen for `path`, while the file is still the version
    /// (`revision`, `size`) it was chosen for.
    pub fn get(&self, path: &Path, revision: u128, size: u64) -> Option<Duration> {
        let by_path = self.by_path.read().unwrap_or_else(PoisonError::into_inner);
        let path = path.to_string_lossy();
        find_key(&by_path, &path)
            .and_then(|key| by_path.get(&key))
            .filter(|chosen| (chosen.revision, chosen.size) == (revision, size))
            .map(|chosen| Duration::from_millis(chosen.at_ms))
    }

    fn save(&self, by_path: &BTreeMap<String, ChosenFrame>) {
        let Some(file) = &self.file else {
            return;
        };
        match serde_json::to_vec(by_path) {
            Ok(bytes) => {
                if let Err(error) = crate::storage::write_atomically(file, &bytes) {
                    log::warn!("thumbnail choices not saved: {error}");
                }
            }
            Err(error) => log::warn!("thumbnail choices not saved: {error}"),
        }
    }

    /// Forgets choices that can never hold again, on a thread of its own
    /// (a folder on a slow share can take long to answer): those for a file
    /// that changed since, or that is gone from a folder that is still there.
    /// A file whose folder can't be reached (an unplugged drive) keeps its
    /// choice.
    pub fn prune_in_background(self: &Arc<Self>) {
        let choices = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("dirfleet_choice_prune".into())
            .spawn(move || choices.prune());
        if let Err(error) = spawned {
            log::debug!("thumbnail choices not pruned: {error}");
        }
    }

    #[allow(
        clippy::needless_collect,
        reason = "copied out so the disk is read without holding the lock"
    )]
    fn prune(&self) {
        let listed: Vec<(String, ChosenFrame)> = self
            .by_path
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(path, chosen)| (path.clone(), *chosen))
            .collect();
        let stale: Vec<(String, ChosenFrame)> = listed
            .into_iter()
            .filter(|(path, chosen)| !choice_holds(Path::new(path), chosen.revision, chosen.size))
            .collect();
        if stale.is_empty() {
            return;
        }
        let mut by_path = self.by_path.write().unwrap_or_else(PoisonError::into_inner);
        let mut removed = false;
        for (path, chosen) in stale {
            // Only if nobody chose again meanwhile.
            if by_path.get(&path) == Some(&chosen) {
                by_path.remove(&path);
                removed = true;
            }
        }
        let kept = removed.then(|| by_path.clone());
        drop(by_path);
        if let Some(kept) = kept {
            self.save(&kept);
        }
    }

    /// Does `op`, and says what the choices are now.
    pub fn apply(&self, op: &ThumbnailChoiceOp) -> Listed {
        let mut by_path = self.by_path.write().unwrap_or_else(PoisonError::into_inner);
        let changed = match op {
            ThumbnailChoiceOp::Load => false,
            ThumbnailChoiceOp::Set { path, frame } => match frame {
                Some(frame) => insert_choice(&mut by_path, path, *frame),
                None => find_key(&by_path, path).is_some_and(|key| by_path.remove(&key).is_some()),
            },
            ThumbnailChoiceOp::Rename(pairs) => {
                let mut changed = false;
                for (from, to) in pairs {
                    let from_path = Path::new(from);
                    let moved: Vec<String> = by_path
                        .keys()
                        .filter(|path| Path::new(path).starts_with(from_path))
                        .cloned()
                        .collect();
                    for old in moved {
                        let Some(chosen) = by_path.remove(&old) else {
                            continue;
                        };
                        let rest = Path::new(&old)
                            .strip_prefix(from_path)
                            .unwrap_or_else(|_| Path::new(""));
                        let new = if rest.as_os_str().is_empty() {
                            PathBuf::from(to)
                        } else {
                            Path::new(to).join(rest)
                        };
                        by_path.insert(new.to_string_lossy().into_owned(), chosen);
                        changed = true;
                    }
                }
                changed
            }
            ThumbnailChoiceOp::Clear => {
                let had = !by_path.is_empty();
                by_path.clear();
                had
            }
        };
        if changed {
            self.save(&by_path);
        }
        Listed(
            by_path
                .iter()
                .map(|(path, chosen)| (path.clone(), *chosen))
                .collect(),
        )
    }
}

/// Whether a choice made for the version (`revision`, `size`) of the file at
/// `path` may still hold.
///
/// It does while the file is that version, or can't be reached (its folder
/// is gone too, as on an unplugged drive). It reads the disk.
pub fn choice_holds(path: &Path, revision: u128, size: u64) -> bool {
    std::fs::metadata(path).map_or_else(
        // Gone, unless its folder can't be reached either.
        |_| !path.parent().is_some_and(Path::is_dir),
        |metadata| {
            let current = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |age| age.as_nanos());
            (current, metadata.len()) == (revision, size)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(at_ms: u64) -> ChosenFrame {
        ChosenFrame {
            at_ms,
            revision: 7,
            size: 100,
        }
    }

    #[test]
    fn a_choice_holds_for_its_version_survives_a_reload_and_follows_renames() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("thumbnail_choices.json");
        let choices = ThumbnailChoices::load(Some(file.clone()));
        let set = |path: &str, at| ThumbnailChoiceOp::Set {
            path: path.into(),
            frame: Some(frame(at)),
        };
        let _ = choices.apply(&set("/v/sub/a.mp4", 4_500));
        let _ = choices.apply(&set("/v/b.mp4", 1_000));
        let at = |choices: &ThumbnailChoices, path: &str, revision| {
            choices.get(Path::new(path), revision, 100)
        };
        assert_eq!(
            at(&choices, "/v/sub/a.mp4", 7),
            Some(Duration::from_millis(4_500))
        );
        assert_eq!(at(&choices, "/v/sub/a.mp4", 8), None, "the file changed");

        let reloaded = ThumbnailChoices::load(Some(file.clone()));
        let listed = reloaded.apply(&ThumbnailChoiceOp::Rename(vec![(
            "/v/sub".into(),
            "/w/moved".into(),
        )]));
        // What moved is named in the platform's separators below its folder.
        let moved = Path::new("/w/moved").join("a.mp4");
        assert_eq!(
            listed
                .0
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["/v/b.mp4", moved.to_string_lossy().as_ref()]
        );
        let _ = reloaded.apply(&ThumbnailChoiceOp::Set {
            path: "/v/b.mp4".into(),
            frame: None,
        });
        let again = ThumbnailChoices::load(Some(file));
        assert_eq!(again.apply(&ThumbnailChoiceOp::Load).0.len(), 1);
        assert_eq!(again.apply(&ThumbnailChoiceOp::Clear).0, Vec::new());
    }

    #[test]
    fn choices_that_can_never_hold_again_are_forgotten() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("thumbnail_choices.json");
        let current = dir.path().join("current.mp4");
        std::fs::write(&current, [0; 100]).expect("video");
        let metadata = std::fs::metadata(&current).expect("metadata");
        let revision = metadata
            .modified()
            .expect("modified")
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_nanos();
        let choices = ThumbnailChoices::load(Some(file.clone()));
        let set = |path: &Path, revision| ThumbnailChoiceOp::Set {
            path: path.to_string_lossy().into_owned(),
            frame: Some(ChosenFrame {
                at_ms: 1,
                revision,
                size: 100,
            }),
        };
        let _ = choices.apply(&set(&current, revision));
        let _ = choices.apply(&set(&current.with_file_name("changed.mp4"), 1));
        std::fs::write(current.with_file_name("changed.mp4"), [0; 100]).expect("changed");
        let _ = choices.apply(&set(&dir.path().join("gone.mp4"), revision));
        let unplugged = dir.path().join("no such drive").join("away.mp4");
        let _ = choices.apply(&set(&unplugged, revision));
        choices.prune();
        let kept: Vec<String> = ThumbnailChoices::load(Some(file))
            .apply(&ThumbnailChoiceOp::Load)
            .0
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let name = |path: &Path| path.to_string_lossy().into_owned();
        assert_eq!(kept, [name(&current), name(&unplugged)]);
    }
}
