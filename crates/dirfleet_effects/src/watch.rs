use std::collections::HashMap;
use std::path::Path;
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
            let path = Path::new(&request.operation.path).to_path_buf();
            let on_change = move |event| {
                let _ = on_change.send(event);
            };
            let watcher = notify::recommended_watcher(on_change).and_then(|mut watcher| {
                watcher.watch(&path, RecursiveMode::NonRecursive)?;
                Ok(watcher)
            });
            let mut watcher = match watcher {
                Ok(watcher) => watcher,
                // A folder that can't be read says so through its listing.
                Err(_) if !path.is_dir() => return,
                Err(error) => {
                    resolve(&mut request, WatchEvent::Failed(error.to_string()));
                    return;
                }
            };
            if !resolve(&mut request, WatchEvent::Ready) {
                return;
            }
            let is_stopped = || matches!(stopped.try_recv(), Err(TryRecvError::Disconnected));
            // Events name the folder as the system does (`/private/var` for
            // `/var`); the kept listing goes by the name the core uses.
            let mut burst = Burst::new(normalize_path(&path));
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
                burst.settle(&listings, &path);
                if is_stopped() || !resolve(&mut request, WatchEvent::Changed) {
                    break;
                }
            }
            let _ = watcher.unwatch(&path);
        })
        .ok()?;
    Some(stop)
}

/// What a watcher saw since it last reported.
struct Burst {
    /// The watched folder, as events name it.
    folder: std::path::PathBuf,
    changes: FileSystemChanges,
    /// The halves of renames, which may arrive in different bursts.
    renames: RenamePairing,
    /// Events were lost, or one failed: what changed is unknown.
    unclear: bool,
}

impl Burst {
    fn new(folder: std::path::PathBuf) -> Self {
        Self {
            folder,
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
                log::warn!("watching {}: {error}", self.folder.display());
                self.unclear = true;
            }
        }
    }

    /// Brings the kept listing of `dir` (the watched folder, as the core
    /// names it) up to date with the burst: patched with changes to its own
    /// entries, forgotten when anything else happened.
    fn settle(&mut self, listings: &Listings, dir: &Path) {
        let mut changes = std::mem::take(&mut self.changes);
        collapse_large_parent_bursts(&mut changes, SURGICAL_LIMIT);
        let in_folder = |change: &FileChange| {
            let (FileChange::Metadata(path)
            | FileChange::Created(path)
            | FileChange::Removed(path)) = change;
            path.parent() == Some(self.folder.as_path())
        };
        let clear = !std::mem::take(&mut self.unclear)
            && changes.structural_dirs.is_empty()
            && changes.file_changes.iter().all(in_folder);
        if !clear {
            listings.invalidate(dir);
            return;
        }
        // Each changed entry's state is read here, once.
        let read = read_changes(changes);
        if !read.changes.is_empty() {
            listings.apply(dir, &read.changes);
        }
    }
}
