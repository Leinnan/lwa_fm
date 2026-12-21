//! Thumbnails and animated previews the core asks for, made a few at a time
//! on worker threads and answered with the cached image file, and the media
//! service's notices.
//!
//! Stills and animated previews wait in queues of their own, so a long
//! preview never holds up the stills of the rows in view. What the core no
//! longer wants is dropped from its queue, or cancelled while it is made.
use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};

use crux_core::Request;
use crux_core::effects::ResolveSink;
use dirfleet_core::app::{
    MediaNotice, MediaNotices, Thumbnail, ThumbnailKey, ThumbnailOutcome, ToastKind,
};

use crate::media::process::{ErrorKind, MediaError};
use crate::media::{self, Notice};

/// The core's view of a thumbnail job's result: whether a file that has no
/// thumbnail now should be asked for again later.
fn outcome(result: Result<std::path::PathBuf, MediaError>) -> ThumbnailOutcome {
    match result {
        Ok(file) => ThumbnailOutcome::Made(file.to_string_lossy().into_owned()),
        Err(error) => match error.kind {
            ErrorKind::Cancelled
            | ErrorKind::Busy
            | ErrorKind::Timeout
            | ErrorKind::Unavailable => ThumbnailOutcome::Retry,
            ErrorKind::Unsupported | ErrorKind::InvalidMedia | ErrorKind::Limit => {
                ThumbnailOutcome::Failed
            }
        },
    }
}

/// Thumbnails made at once: half the cores, leaving the rest to the
/// interface and to what the thumbnails are drawn for.
fn workers() -> usize {
    std::thread::available_parallelism().map_or(4, |cores| (cores.get() / 2).clamp(2, 8))
}

fn key_of(thumbnail: &Thumbnail) -> ThumbnailKey {
    ThumbnailKey {
        path: thumbnail.path.clone(),
        edge: thumbnail.edge,
        animated: thumbnail.animated,
    }
}

/// A thumbnail asked for, and how to stop it.
struct Job {
    request: Request<Thumbnail>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct LaneState {
    queue: VecDeque<Job>,
    /// What workers are making, to cancel.
    running: Vec<(ThumbnailKey, Arc<AtomicBool>)>,
    closed: bool,
}

/// A queue and the workers taking from it.
///
/// Cold still and animated lanes run LIFO (so items most recently scrolled
/// into view or hovered run first) and deduplicate queued keys.
#[derive(Default)]
struct Lane {
    state: Mutex<LaneState>,
    ready: Condvar,
    lifo: bool,
}

impl Lane {
    fn lifo() -> Self {
        Self {
            state: Mutex::default(),
            ready: Condvar::new(),
            lifo: true,
        }
    }

    fn lock(&self) -> MutexGuard<'_, LaneState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pushes `request`, replacing any already-queued job with the same key
    /// (returning the superseded job so its caller can be answered).
    fn push(&self, request: Request<Thumbnail>) -> Option<Job> {
        let key = key_of(&request.operation);
        let mut state = self.lock();
        let replaced = state
            .queue
            .iter()
            .position(|existing| key_of(&existing.request.operation) == key)
            .and_then(|index| state.queue.remove(index));
        state.queue.push_back(Job {
            request,
            cancel: Arc::default(),
        });
        drop(state);
        self.ready.notify_one();
        replaced
    }

    /// The next job, once there is one; `None` once the lane is closed.
    fn next(&self) -> Option<Job> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            let next = if self.lifo {
                state.queue.pop_back()
            } else {
                state.queue.pop_front()
            };
            if let Some(job) = next {
                let key = key_of(&job.request.operation);
                state.running.push((key, Arc::clone(&job.cancel)));
                return Some(job);
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn finished(&self, job: &Job) {
        self.lock()
            .running
            .retain(|(_, cancel)| !Arc::ptr_eq(cancel, &job.cancel));
    }

    /// Cancels the running jobs `keys` name, and takes the queued ones out,
    /// for the caller to answer.
    fn forget(&self, keys: &HashSet<ThumbnailKey>) -> Vec<Job> {
        let mut state = self.lock();
        for (key, cancel) in &state.running {
            if keys.contains(key) {
                cancel.store(true, Ordering::Release);
            }
        }
        let (dropped, kept): (VecDeque<Job>, VecDeque<Job>) = std::mem::take(&mut state.queue)
            .into_iter()
            .partition(|job| keys.contains(&key_of(&job.request.operation)));
        state.queue = kept;
        drop(state);
        dropped.into()
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_all();
    }

    #[cfg(test)]
    fn queued(&self) -> usize {
        self.lock().queue.len()
    }
}

/// Answers a request; false once the core is gone.
type Resolve = dyn Fn(Request<Thumbnail>, ThumbnailOutcome) -> bool + Send + Sync;

pub struct ThumbnailHandler {
    /// Dedicated fast lane that only checks the disk cache so warm hits never
    /// wait behind cold PNG or video decodes.
    cache_probe: Arc<Lane>,
    stills: Arc<Lane>,
    animated: Arc<Lane>,
    resolve: Arc<Resolve>,
}

impl ThumbnailHandler {
    pub fn new<R>(sink: &Weak<R>) -> Self
    where
        R: ResolveSink<Thumbnail> + Send + Sync + 'static,
    {
        let sink = sink.clone();
        let resolve: Arc<Resolve> = Arc::new(move |mut request, outcome| {
            let Some(sink) = sink.upgrade() else {
                return false;
            };
            let _ = sink.resolve_request(&mut request, outcome);
            true
        });
        let handler = Self {
            cache_probe: Arc::default(),
            stills: Arc::new(Lane::lifo()),
            animated: Arc::new(Lane::lifo()),
            resolve,
        };
        for worker in 0..2 {
            handler.spawn_probe(format!("dirfleet_thumb_probe_{worker}"));
        }
        for worker in 0..workers() {
            handler.spawn(&handler.stills, format!("dirfleet_thumbnail_{worker}"));
        }
        // Animated previews are long work, one at a time.
        handler.spawn(&handler.animated, "dirfleet_preview".to_owned());
        handler
    }

    fn spawn_probe(&self, name: String) {
        let (probe, stills, resolve) = (
            Arc::clone(&self.cache_probe),
            Arc::clone(&self.stills),
            Arc::clone(&self.resolve),
        );
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            while let Some(job) = probe.next() {
                if job.cancel.load(Ordering::Acquire) {
                    probe.finished(&job);
                    if !resolve(job.request, ThumbnailOutcome::Retry) {
                        return;
                    }
                    continue;
                }
                let hit = {
                    let Thumbnail {
                        path,
                        edge,
                        revision,
                        size,
                        ..
                    } = &job.request.operation;
                    media::cached_thumbnail_file(Path::new(path), *edge, *revision, *size)
                };
                probe.finished(&job);
                if let Some(file) = hit {
                    if !resolve(
                        job.request,
                        ThumbnailOutcome::Made(file.to_string_lossy().into_owned()),
                    ) {
                        return;
                    }
                } else if job.cancel.load(Ordering::Acquire) {
                    if !resolve(job.request, ThumbnailOutcome::Retry) {
                        return;
                    }
                } else if let Some(replaced) = stills.push(job.request)
                    && !resolve(replaced.request, ThumbnailOutcome::Retry)
                {
                    return;
                }
            }
        });
        if let Err(error) = spawned {
            log::warn!("could not start a thumbnail probe worker: {error}");
        }
    }

    fn spawn(&self, lane: &Arc<Lane>, name: String) {
        let (lane, resolve) = (Arc::clone(lane), Arc::clone(&self.resolve));
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            while let Some(job) = lane.next() {
                let result = {
                    let Thumbnail {
                        path,
                        edge,
                        revision,
                        size,
                        animated,
                    } = &job.request.operation;
                    let make = if *animated {
                        media::animated_preview_file_result
                    } else {
                        media::thumbnail_file_result
                    };
                    media::process::isolated(path, || {
                        make(Path::new(path), *edge, *revision, *size, &job.cancel)
                    })
                };
                if let Err(error) = &result {
                    media::video::recover_backend(error.kind);
                }
                lane.finished(&job);
                if !resolve(job.request, outcome(result)) {
                    return;
                }
            }
        });
        if let Err(error) = spawned {
            log::warn!("could not start a thumbnail worker: {error}");
        }
    }

    pub fn make(&self, request: Request<Thumbnail>) {
        let replaced = if request.operation.animated {
            self.animated.push(request)
        } else {
            self.cache_probe.push(request)
        };
        if let Some(old) = replaced {
            (self.resolve)(old.request, ThumbnailOutcome::Retry);
        }
    }

    /// Stops making the thumbnails `keys` name: queued ones are answered
    /// at once, running ones when they notice the cancel.
    pub fn forget(&self, keys: &[ThumbnailKey]) {
        let keys: HashSet<ThumbnailKey> = keys.iter().cloned().collect();
        let dropped = self
            .cache_probe
            .forget(&keys)
            .into_iter()
            .chain(self.stills.forget(&keys))
            .chain(self.animated.forget(&keys));
        for job in dropped {
            (self.resolve)(job.request, ThumbnailOutcome::Retry);
        }
    }
}

impl Drop for ThumbnailHandler {
    fn drop(&mut self) {
        self.cache_probe.close();
        self.stills.close();
        self.animated.close();
    }
}

/// Sends the media service's notices to the core from now on, and fetches
/// `FFmpeg` when it is missing, unless `downloads` is off.
pub fn notices<R>(request: Request<MediaNotices>, sink: &Weak<R>, downloads: bool)
where
    R: ResolveSink<MediaNotices> + Send + Sync + 'static,
{
    let request = Mutex::new(request);
    let sink = sink.clone();
    media::set_notifier(move |level, text| {
        let kind = match level {
            Notice::Info => ToastKind::Info,
            Notice::Success => ToastKind::Success,
            Notice::Warning => ToastKind::Warning,
        };
        if let Some(sink) = sink.upgrade() {
            let mut request = request.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = sink.resolve_request(
                &mut request,
                MediaNotice {
                    kind,
                    text: text.to_owned(),
                },
            );
        }
    });
    // Tests never download. On macOS the system's frameworks make the
    // posters, so FFmpeg is fetched when something first needs it (a file
    // they can't read, a chosen frame, an animated preview), not at launch.
    #[cfg(not(any(test, feature = "test-support")))]
    if downloads && !cfg!(target_os = "macos") {
        media::video::prepare_backend_async();
    }
    #[cfg(any(test, feature = "test-support"))]
    let _ = downloads;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crux_core::Command;
    use dirfleet_core::app::{Effect, Event};

    /// A request for `path`'s thumbnail, as the core makes one.
    fn request(path: &str) -> Request<Thumbnail> {
        let mut cmd: Command<Effect, Event> = Command::request_from_shell(Thumbnail {
            path: path.into(),
            edge: 64,
            revision: 1,
            size: 1,
            animated: false,
        })
        .then_send(|_| Event::RecheckDiskAccess);
        cmd.effects()
            .find_map(|effect| match effect {
                Effect::Thumbnail(request) => Some(request),
                _ => None,
            })
            .expect("a thumbnail request")
    }

    fn key(path: &str) -> ThumbnailKey {
        ThumbnailKey {
            path: path.into(),
            edge: 64,
            animated: false,
        }
    }

    #[test]
    fn what_is_wanted_no_more_is_dropped_or_cancelled() {
        let lane = Lane::default();
        for path in ["/a.jpg", "/b.jpg", "/c.jpg", "/d.jpg"] {
            lane.push(request(path));
        }
        let running = lane.next().expect("a job");
        assert_eq!(
            running.request.operation.path, "/a.jpg",
            "first asked, first made"
        );

        let forgotten: HashSet<ThumbnailKey> = [key("/a.jpg"), key("/c.jpg")].into();
        let dropped = lane.forget(&forgotten);
        assert_eq!(
            dropped
                .iter()
                .map(|job| job.request.operation.path.as_str())
                .collect::<Vec<_>>(),
            ["/c.jpg"],
            "a queued one is taken out to be answered"
        );
        assert!(
            running.cancel.load(Ordering::Acquire),
            "a running one is cancelled"
        );
        assert_eq!(lane.queued(), 2);
        lane.finished(&running);
        assert_eq!(
            lane.next().expect("the next").request.operation.path,
            "/b.jpg"
        );
        lane.close();
        let after = lane.next();
        assert!(after.is_none(), "a closed lane ends its workers");
    }
}
