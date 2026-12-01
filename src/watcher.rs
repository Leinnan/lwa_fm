use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
// How events become changes to listings is shared with the core's watcher.
pub use dirfleet_effects::fs_changes::{ChangeBatch, ChangeKind, ResolvedChange};
use dirfleet_effects::fs_changes::{
    FileSystemChanges, RenamePairing, changes_of, collapse_large_parent_bursts, resolve,
};
use notify::{Event, EventKind, RecursiveMode, Watcher};

use crate::helper::normalize_path;
use crate::toast;

/// Context used by watcher threads to wake the UI when events arrive, so the
/// app does not need to poll on a timer while directories are watched.
static REPAINT_CTX: LazyLock<Mutex<Option<egui::Context>>> = LazyLock::new(|| Mutex::new(None));

pub fn set_repaint_context(ctx: &egui::Context) {
    if let Ok(mut repaint) = REPAINT_CTX.lock() {
        *repaint = Some(ctx.clone());
    }
}

pub fn request_repaint() {
    if let Ok(repaint) = REPAINT_CTX.lock()
        && let Some(ctx) = repaint.as_ref()
    {
        ctx.request_repaint();
    }
}

/// Live updates for every watched root through one shared OS watcher, one
/// event-processing thread and one control thread. Previously each root had
/// its own watcher plus two threads, so a favourites search with N roots cost
/// 3N threads.
#[derive(Default)]
pub struct DirectoryWatchers {
    roots: HashMap<PathBuf, usize>,
    shared: Option<SharedWatcher>,
    /// The last check found the watcher overflowed: what changed is unknown.
    overflowed: AtomicBool,
}

impl std::fmt::Debug for DirectoryWatchers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectoryWatchers")
            .field("roots", &self.roots)
            .finish_non_exhaustive()
    }
}

enum WatchCommand {
    Watch(PathBuf, RecursiveMode),
    Unwatch(PathBuf),
}

struct SharedWatcher {
    control: mpsc::Sender<WatchCommand>,
    events: Receiver<ChangeBatch>,
    failures: Receiver<(PathBuf, String)>,
    rescan_detected: Arc<AtomicBool>,
}

impl SharedWatcher {
    fn new() -> Result<Self> {
        let (event_tx, events) = mpsc::channel();
        let (internal_tx, internal_rx) = mpsc::channel::<notify::Result<Event>>();
        let watcher = notify::recommended_watcher(move |res| {
            if let Err(e) = internal_tx.send(res) {
                eprintln!("Failed to send file system event: {e}");
            }
        })
        .context("Failed to create file system watcher")?;

        let rescan_detected = Arc::new(AtomicBool::new(false));
        let rescan_flag = Arc::clone(&rescan_detected);
        thread::spawn(move || process_events(&internal_rx, &event_tx, &rescan_flag));

        // `watch` opens a directory handle, which can block (network drives),
        // so it never runs on the UI thread. One thread keeps watch/unwatch
        // in request order.
        let (control, control_rx) = mpsc::channel::<WatchCommand>();
        let (failure_tx, failures) = mpsc::channel();
        thread::spawn(move || {
            let mut watcher = watcher;
            for command in control_rx {
                match command {
                    WatchCommand::Watch(path, mode) => {
                        #[cfg(feature = "profiling")]
                        puffin::profile_scope!("lwa_fm::dir_handling::watch_directory");
                        if let Err(err) = watcher.watch(&path, mode) {
                            _ = failure_tx.send((path, format!("watch setup failed: {err:#}")));
                            request_repaint();
                        }
                    }
                    WatchCommand::Unwatch(path) => {
                        let _ = watcher.unwatch(&path);
                    }
                }
            }
        });

        Ok(Self {
            control,
            events,
            failures,
            rescan_detected,
        })
    }
}

/// Coalesce raw notify events into ~50 ms batches, then resolve each path's
/// metadata here, off the UI thread.
fn process_events(
    internal_rx: &Receiver<notify::Result<Event>>,
    event_tx: &mpsc::Sender<ChangeBatch>,
    rescan_flag: &AtomicBool,
) {
    let mut pending_renames = RenamePairing::default();
    while let Ok(first) = internal_rx.recv() {
        let deadline = Instant::now() + Duration::from_millis(50);
        let mut changes = FileSystemChanges::default();
        let mut disconnected = false;
        let mut next = Some(first);

        loop {
            if let Some(result) = next.take() {
                match result {
                    Ok(event) if event.kind == EventKind::Other => {
                        log::warn!(
                            "File system watcher overflow detected for {:?}, scheduling full refresh",
                            event.paths
                        );
                        rescan_flag.store(true, Ordering::SeqCst);
                    }
                    Ok(event) => {
                        changes.extend(changes_of(event, &mut pending_renames));
                    }
                    Err(error) => {
                        toast!(Error, "File system error: {error}");
                    }
                }
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match internal_rx.recv_timeout(remaining) {
                Ok(result) => next = Some(result),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        collapse_large_parent_bursts(&mut changes, 128);
        let batch = resolve(changes);
        let delivered = !batch.is_empty();
        if delivered && let Err(err) = event_tx.send(batch) {
            eprintln!("Failed to send processed file system event: {err}");
            break;
        }
        if delivered || rescan_flag.load(Ordering::SeqCst) {
            request_repaint();
        }
        if disconnected {
            break;
        }
    }
}

impl DirectoryWatchers {
    /// Whether the last check found the watcher overflowed, so that any file
    /// below the watched roots may have changed in a way nobody reported.
    pub fn overflowed(&self) -> bool {
        self.overflowed.load(Ordering::Relaxed)
    }

    fn shared(&mut self) -> Option<&SharedWatcher> {
        if self.shared.is_none() {
            match SharedWatcher::new() {
                Ok(shared) => self.shared = Some(shared),
                Err(err) => {
                    log::warn!("File system watcher unavailable: {err:#}");
                    toast!(Warning, "Live updates unavailable");
                    return None;
                }
            }
        }
        self.shared.as_ref()
    }

    pub fn stop(&mut self, path: &Path) {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!("lwa_fm::DirectoryWatchers::stop");
        // `start` keys roots by their normalized path.
        let path = if self.roots.contains_key(path) {
            path.to_path_buf()
        } else {
            normalize_path(path)
        };
        let Some(ref_count) = self.roots.get_mut(&path) else {
            return;
        };
        if *ref_count > 1 {
            *ref_count -= 1;
            return;
        }
        self.roots.remove(&path);
        if let Some(shared) = &self.shared {
            _ = shared.control.send(WatchCommand::Unwatch(path));
        }
    }

    /// How many folders are watched, for tests.
    #[cfg(test)]
    pub fn watched_roots(&self) -> usize {
        self.roots.len()
    }

    /// Stop every watch on or below `mount` whatever its reference count,
    /// so no watch handle keeps a drive that is being ejected busy.
    pub fn stop_under(&mut self, mount: &Path) {
        let roots: Vec<PathBuf> = self
            .roots
            .keys()
            .filter(|root| crate::drives::is_under(root, mount))
            .cloned()
            .collect();
        for root in roots {
            self.roots.remove(&root);
            if let Some(shared) = &self.shared {
                _ = shared.control.send(WatchCommand::Unwatch(root));
            }
        }
    }

    pub fn stop_many(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            self.stop(&path);
        }
    }

    pub fn start(&mut self, path: &Path, mode: RecursiveMode) {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!("lwa_fm::DirectoryWatchers::start");
        let path = normalize_path(path);
        if let Some(ref_count) = self.roots.get_mut(&path) {
            *ref_count += 1;
            return;
        }
        let Some(shared) = self.shared() else {
            return;
        };
        _ = shared.control.send(WatchCommand::Watch(path.clone(), mode));
        self.roots.insert(path, 1);
    }

    pub fn start_many(&mut self, paths: impl IntoIterator<Item = (PathBuf, RecursiveMode)>) {
        for (path, mode) in paths {
            self.start(&path, mode);
        }
    }

    /// Report roots whose watch could not be set up.
    pub fn check_for_new_watchers(&mut self) {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!("lwa_fm::DirectoryWatchers::check_for_new_watchers");
        let Some(shared) = &self.shared else {
            return;
        };
        let failed: Vec<(PathBuf, String)> = shared.failures.try_iter().collect();
        for (path, error) in failed {
            self.roots.remove(&path);
            log::warn!("File system watcher failed for {}: {error}", path.display());
            // A folder that is gone (its drive was pulled) needs no message.
            if path.exists() {
                toast!(Warning, "Live updates unavailable for {}", path.display());
            }
        }
    }

    pub fn check_for_file_system_events(&self) -> ChangeBatch {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!("lwa_fm::DirectoryWatchers::check_for_file_system_events");
        let mut changes = ChangeBatch::default();
        let Some(shared) = &self.shared else {
            return changes;
        };
        let overflowed = shared.rescan_detected.swap(false, Ordering::SeqCst);
        self.overflowed.store(overflowed, Ordering::Relaxed);
        if overflowed {
            // Overflow: the specific paths are unknown, so refresh every root.
            log::info!("Rescan triggered full refresh of watched roots");
            changes.structural_dirs.extend(self.roots.keys().cloned());
        }
        for event_changes in shared.events.try_iter().take(256) {
            changes.extend(event_changes);
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::{ChangeKind, ResolvedChange};
    use crate::helper::normalize_path;
    use std::collections::BTreeSet;
    use std::path::Path;

    #[test]
    fn shared_watcher_reports_changes_for_every_root() {
        let base = normalize_path(&std::env::temp_dir())
            .join(format!("lwa_fm_shared_watch_{}", std::process::id()));
        let (first, second) = (base.join("first"), base.join("second"));
        std::fs::create_dir_all(&first).expect("create first root");
        std::fs::create_dir_all(&second).expect("create second root");
        let mut watchers = super::DirectoryWatchers::default();
        watchers.start(&first, notify::RecursiveMode::NonRecursive);
        watchers.start(&second, notify::RecursiveMode::NonRecursive);
        // Watch setup runs on the control thread and FSEvents reports nothing
        // from before a stream starts, which can take a while under load: keep
        // writing to each root until its change is seen.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut seen = BTreeSet::new();
        let mut round = 0u32;
        while seen.len() < 2 && std::time::Instant::now() < deadline {
            if round.is_multiple_of(10) {
                for (root, file) in [(&first, "a.txt"), (&second, "b.txt")] {
                    if !seen.contains(&Some(root.clone())) {
                        std::fs::write(root.join(file), round.to_string()).expect("write");
                    }
                }
            }
            round += 1;
            watchers.check_for_new_watchers();
            let changes = watchers.check_for_file_system_events();
            for change in changes.changes {
                seen.insert(change.path.parent().map(Path::to_path_buf));
            }
            seen.extend(changes.structural_dirs.into_iter().map(Some));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            seen,
            BTreeSet::from([Some(first.clone()), Some(second.clone())])
        );

        // Ref-counted: one stop keeps a doubly started root watched.
        watchers.start(&first, notify::RecursiveMode::NonRecursive);
        watchers.stop(&first);
        assert_eq!(watchers.roots.get(&first), Some(&1));
        watchers.stop_many([first, second]);
        assert!(watchers.roots.is_empty());
        let _ = std::fs::remove_dir_all(base);
    }

    /// Changes made by another process reach the app as surgical edits. The
    /// empty-file create (`copy nul`) only produces `FILE_ACTION_ADDED`, which
    /// used to be dropped on Windows.
    #[cfg(windows)]
    #[test]
    fn external_create_delete_and_rename_are_surgical() {
        let dir = normalize_path(&std::env::temp_dir())
            .join(format!("lwa_fm_external_watch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create watched dir");
        let mut watchers = super::DirectoryWatchers::default();
        watchers.start(&dir, notify::RecursiveMode::NonRecursive);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut structural = BTreeSet::new();
        let mut wait_for = |label: &str, want: &dyn Fn(&ResolvedChange) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                let batch = watchers.check_for_file_system_events();
                structural.extend(batch.structural_dirs);
                if batch.changes.iter().any(want) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("no change matching {label}");
        };
        let cmd = |args: &[&str]| {
            let status = std::process::Command::new("cmd")
                .arg("/C")
                .args(args)
                .current_dir(&dir)
                .status()
                .expect("run cmd");
            assert!(status.success(), "{args:?}");
        };
        let created = dir.join("created.txt");
        cmd(&["copy", "nul", "created.txt"]);
        wait_for("empty create", &|change| {
            change.path == created
                && matches!(change.kind, ChangeKind::Upsert(meta) if meta.size == 0)
        });
        cmd(&["del", "created.txt"]);
        wait_for("delete", &|change| {
            change.path == created && change.kind == ChangeKind::Remove
        });
        let old = dir.join("old.txt");
        let new = dir.join("new.txt");
        cmd(&["copy", "nul", "old.txt"]);
        wait_for("rename source", &|change| change.path == old);
        cmd(&["ren", "old.txt", "new.txt"]);
        wait_for("rename target", &|change| {
            change.path == new && matches!(change.kind, ChangeKind::Upsert(_))
        });
        assert!(
            structural.is_empty(),
            "unexpected refreshes: {structural:?}"
        );
        watchers.stop(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }
}
