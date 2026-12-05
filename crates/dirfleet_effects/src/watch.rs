use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use crossbeam::channel::{Sender, TryRecvError, bounded, select, unbounded};
use crux_core::Request;
use crux_core::effects::ResolveSink;
use dirfleet_core::app::{Watch, WatchEvent};
use notify::{EventKind, RecursiveMode, Watcher as _};

use crate::fs_changes::{
    FileChange, FileSystemChanges, RenamePairing, changes_of, collapse_large_parent_bursts,
    resolve as read_changes,
};
use crate::listing_cache::Listings;
use crate::paths::normalize_path;

/// Changes closer together than this are reported once.
const COALESCE: Duration = Duration::from_millis(150);
/// Changes that keep coming (a download, an archive being unpacked) are
/// reported this often, so the folder shows them before they end.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

/// More changes than this in one burst are not patched into the folder's
/// kept listing one by one: the folder is read again instead.
const SURGICAL_LIMIT: usize = 128;

/// One thread per watched folder. Dropping its sender stops it.
///
/// Before a change is reported, the folder's kept listing is patched with
/// it (or forgotten, when what happened is unclear), so the read that
/// follows needs no disk.
pub struct WatchHandler {
    start: Box<dyn Fn(Request<Watch>) -> Option<Sender<()>> + Send + Sync>,
    running: Mutex<HashMap<u64, Sender<()>>>,
}

impl WatchHandler {
    pub fn new<R>(sink: Weak<R>, listings: Arc<Listings>) -> Self
    where
        R: ResolveSink<Watch> + Send + Sync + 'static,
    {
        Self {
            start: Box::new(move |request| {
                spawn_watch(request, sink.clone(), Arc::clone(&listings))
            }),
            running: Mutex::new(HashMap::new()),
        }
    }

    pub fn start(&self, request: Request<Watch>) {
        let id = request.operation.id;
        if let Some(stop) = (self.start)(request) {
            self.lock().insert(id, stop);
        }
    }

    pub fn stop(&self, id: u64) {
        self.lock().remove(&id);
    }

    /// How many folders are watched.
    pub fn count(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Sender<()>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Watches the request's folder on a new thread until the returned sender is dropped.
fn spawn_watch<R>(
    mut request: Request<Watch>,
    sink: Weak<R>,
    listings: Arc<Listings>,
) -> Option<Sender<()>>
where
    R: ResolveSink<Watch> + Send + Sync + 'static,
{
    let (stop, stopped) = bounded::<()>(0);
    let resolve = move |request: &mut Request<Watch>, event| {
        sink.upgrade()
            .is_some_and(|sink| sink.resolve_request(request, event).is_ok())
    };
    std::thread::Builder::new()
        .name(format!("dirfleet_watch_{}", request.operation.id))
        .spawn(move || {
            // Created here, not on the caller's thread: starting a watcher
            // waits for the OS (FSEvents' run loop thread on macOS).
            let (on_change, changes) = unbounded::<notify::Result<notify::Event>>();
            let Watch {
                path,
                more,
                recursive,
                ..
            } = request.operation.clone();
            let paths: Vec<PathBuf> = std::iter::once(path)
                .chain(more)
                .map(PathBuf::from)
                .collect();
            let mode = if recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            let on_change = move |event| {
                let _ = on_change.send(event);
            };
            let mut watcher = match notify::recommended_watcher(on_change) {
                Ok(watcher) => watcher,
                Err(error) => {
                    resolve(&mut request, WatchEvent::Failed(error.to_string()));
                    return;
                }
            };
            // Folders that can't be watched are left out; one that can't be
            // read says so through its listing.
            let mut folders = Vec::new();
            let mut failure = None;
            for path in &paths {
                match watcher.watch(path, mode) {
                    Ok(()) => folders.push(path.clone()),
                    Err(_) if !path.is_dir() => {}
                    Err(error) => failure = Some(error.to_string()),
                }
            }
            if folders.is_empty() {
                if let Some(error) = failure {
                    resolve(&mut request, WatchEvent::Failed(error));
                }
                return;
            }
            if !resolve(&mut request, WatchEvent::Ready) {
                return;
            }
            let is_stopped = || matches!(stopped.try_recv(), Err(TryRecvError::Disconnected));
            let mut burst = Burst::new(&folders, recursive);
            loop {
                // Asleep until a change comes or the watch is stopped.
                select! {
                    recv(changes) -> change => match change {
                        Ok(event) => burst.note(event),
                        Err(_) => break,
                    },
                    recv(stopped) -> _ => break,
                }
                // Let the burst settle, then report it once; one that
                // doesn't settle is reported as it goes.
                let began = Instant::now();
                while began.elapsed() < LONGEST_WAIT
                    && let Ok(event) = changes.recv_timeout(COALESCE)
                {
                    burst.note(event);
                }
                burst.settle(&listings);
                if is_stopped() || !resolve(&mut request, WatchEvent::Changed) {
                    break;
                }
            }
            for path in &folders {
                let _ = watcher.unwatch(path);
            }
        })
        .ok()?;
    Some(stop)
}

/// A watched folder by both its names.
struct Root {
    /// As events name it (`/private/var` for `/var`).
    seen_as: PathBuf,
    /// As the core names it, which its kept listing goes by.
    named: PathBuf,
}

impl Root {
    /// `path`, as events name it, by the core's name, when it is below
    /// this folder.
    fn rename(&self, path: &Path) -> Option<PathBuf> {
        path.strip_prefix(&self.seen_as)
            .ok()
            .map(|rest| self.named.join(rest))
    }
}

/// What a watcher saw since it last reported.
struct Burst {
    roots: Vec<Root>,
    /// Subfolders are watched too.
    recursive: bool,
    changes: FileSystemChanges,
    /// The halves of renames, which may arrive in different bursts.
    renames: RenamePairing,
    /// Events were lost, or one failed: what changed is unknown.
    unclear: bool,
}

impl Burst {
    fn new(folders: &[PathBuf], recursive: bool) -> Self {
        Self {
            roots: folders
                .iter()
                .map(|folder| Root {
                    seen_as: normalize_path(folder),
                    named: folder.clone(),
                })
                .collect(),
            recursive,
            changes: FileSystemChanges::default(),
            renames: RenamePairing::default(),
            unclear: false,
        }
    }

    fn note(&mut self, event: notify::Result<notify::Event>) {
        match event {
            // The system dropped events: a rescan is asked for.
            Ok(event) if event.kind == EventKind::Other => self.unclear = true,
            Ok(event) => self.changes.extend(changes_of(event, &mut self.renames)),
            Err(error) => {
                log::warn!("watching {}: {error}", self.roots[0].named.display());
                self.unclear = true;
            }
        }
    }

    /// `path` by both its names: as events name it, and as the core does.
    fn both_names(&self, path: &Path) -> impl Iterator<Item = PathBuf> {
        let renamed = self.roots.iter().find_map(|root| root.rename(path));
        std::iter::once(path.to_path_buf()).chain(renamed)
    }

    /// Brings what is kept of the watched folders up to date with the
    /// burst: what the media service keeps of the changed files is read
    /// again, and a folder's kept listing is patched with changes to its
    /// own entries, or forgotten when anything else happened.
    fn settle(&mut self, listings: &Listings) {
        let mut changes = std::mem::take(&mut self.changes);
        collapse_large_parent_bursts(&mut changes, SURGICAL_LIMIT);
        let unclear = std::mem::take(&mut self.unclear);
        self.forget_media(&changes, unclear);
        if let [root] = self.roots.as_slice()
            && !self.recursive
        {
            let in_folder = |change: &FileChange| {
                let (FileChange::Metadata(path)
                | FileChange::Created(path)
                | FileChange::Removed(path)) = change;
                path.parent() == Some(root.seen_as.as_path())
            };
            let clear = !unclear
                && changes.structural_dirs.is_empty()
                && changes.file_changes.iter().all(in_folder);
            if !clear {
                listings.invalidate(&root.named);
                return;
            }
            // Each changed entry's state is read here, once.
            let read = read_changes(changes);
            if !read.changes.is_empty() {
                listings.apply(&root.named, &read.changes);
            }
            return;
        }
        // A search's folders: every folder something changed in is read
        // again when it is next shown.
        let mut folders: BTreeSet<PathBuf> = changes.structural_dirs;
        folders.extend(changes.file_changes.iter().filter_map(|change| {
            let (FileChange::Metadata(path)
            | FileChange::Created(path)
            | FileChange::Removed(path)) = change;
            path.parent().map(Path::to_path_buf)
        }));
        if unclear {
            folders.extend(self.roots.iter().map(|root| root.seen_as.clone()));
        }
        for folder in folders.iter().flat_map(|folder| self.both_names(folder)) {
            listings.invalidate(&folder);
        }
    }

    /// The media service reads the changed files again; when what changed
    /// is unknown, everything below the watched folders.
    fn forget_media(&self, changes: &FileSystemChanges, unclear: bool) {
        if unclear {
            let roots: Vec<PathBuf> = self
                .roots
                .iter()
                .flat_map(|root| [root.seen_as.clone(), root.named.clone()])
                .collect();
            crate::media::video::invalidate_sources(&roots, true);
            return;
        }
        let files: Vec<PathBuf> = changes
            .file_changes
            .iter()
            .flat_map(|change| {
                let (FileChange::Metadata(path)
                | FileChange::Created(path)
                | FileChange::Removed(path)) = change;
                self.both_names(path)
            })
            .collect();
        if !files.is_empty() {
            crate::media::video::invalidate_sources(&files, false);
        }
    }
}
