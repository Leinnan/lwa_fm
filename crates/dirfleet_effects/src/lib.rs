//! Effect handlers for the core: the file system, watchers, processes and OS integration.
//!
//! Each handler resolves its requests from its own thread through a
//! [`ResolveSink`], normally the shell's `crux_core::effects::EffectRouter`, so
//! every shell gets the same behavior and only draws.
// The binary never needed `#[must_use]`; as a library this lint would ask for it everywhere.
#![allow(clippy::must_use_candidate)]

pub mod access;
pub mod access_time;
pub mod child_process;
pub mod clipboard;
pub mod compare;
pub mod compressing;
pub mod content;
pub mod credentials;
pub mod drives;
pub mod duplicates;
pub mod extracting;
mod file_jobs;
pub mod fileops;
pub mod fs_changes;
pub mod fs_enum;
pub mod fs_ops;
pub mod hash_cache;
pub mod hashing;
mod list;
/// What a listing shows with a view, as the core orders it.
pub use list::{display_order, display_order_with};
pub mod listing_cache;
pub mod listing_io;
mod local_time;
pub mod media;
pub mod open_history;
pub mod paths;
mod picker;
pub mod places;
#[cfg(feature = "plugins")]
pub mod plugins;
mod searching;
mod sizes;
pub mod sort;
mod stand_in;
mod storage;
pub mod system;
pub mod tags;
pub mod thumbnail_choices;
mod thumbnails;
pub mod transfer;
pub mod trash_bin;
pub mod usage;
#[cfg(target_os = "macos")]
mod usage_bulk;
pub mod vfs;
pub mod walk;
mod watch;
#[cfg(windows)]
pub mod windows_media;

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use crux_core::effects::ResolveSink;
use dirfleet_core::app::{
    CheckActivation, ChildDirs, ClipboardChanges, ClipboardOp, Clock, CompareFolders, Delay,
    DiskAccessCheck, Effect, Eject, FindConflicts, FindDuplicates, FolderSize, HashFile, ListDir,
    ListTrash, LoadPlugins, LoadState, MediaNotices, OpenHistoryOp, OrderListing, PickerFrame,
    PickerTiming, PluginMessages, ProbeMedia, ReadSidecar, Recompare, RunFileOp, SearchWalk,
    StillThere, SystemOp, TerminalCheck, Thumbnail, ThumbnailChoiceOp, TrashOp, UserFolders, Watch,
    WatchDrives, WatchPlugins,
};
use dirfleet_core::app::{Connect, ConnectOutput, Connection};
use dirfleet_core::app::{ListTagged, LocalOffsets, TagOp};
use dirfleet_core::app::{Materialize, Materialized, Unreadable};
use dirfleet_core::location::Location;

pub use list::list_dir;
pub use storage::{load as load_state, save as save_state};

/// Answers a request on the spot.
type Answer<T> = Arc<dyn Fn(&mut crux_core::Request<T>) + Send + Sync>;
type Threaded<T> = Arc<dyn Fn(crux_core::Request<T>) + Send + Sync>;

/// Every handler that runs in Rust.
pub struct Handlers {
    list: list::ListHandler,
    watch: watch::WatchHandler,
    walk: searching::WalkHandler,
    history_jobs: std::sync::mpsc::Sender<crux_core::Request<OpenHistoryOp>>,
    files: file_jobs::FileJobs,
    hashes: hashing::HashHandler,
    sizes: sizes::SizeHandler,
    duplicates: duplicates::DuplicateHandler,
    still_there: Threaded<StillThere>,
    compare: compare::CompareHandler,
    recompare: Threaded<Recompare>,
    probe_media: Threaded<ProbeMedia>,
    materialize: Threaded<Materialize>,
    connect: Threaded<Connect>,
    secrets: Arc<dyn credentials::Secrets>,
    vfs: Arc<vfs::Vfs>,
    sidecar: Threaded<ReadSidecar>,
    storage: storage::StorageHandler,
    thumbnails: thumbnails::ThumbnailHandler,
    notices: Arc<dyn Fn(crux_core::Request<MediaNotices>) + Send + Sync>,
    clock: Arc<dyn Fn(crux_core::Request<Clock>) + Send + Sync>,
    answer_access: Answer<DiskAccessCheck>,
    answer_terminal: Answer<TerminalCheck>,
    answer_clipboard: Answer<ClipboardChanges>,
    answer_offsets: Answer<LocalOffsets>,
    answer_tags: Answer<TagOp>,
    list_tagged: Threaded<ListTagged>,
    answer_choices: Answer<ThumbnailChoiceOp>,
    picker_timing: Threaded<PickerTiming>,
    picker_frame: Threaded<PickerFrame>,
    plugins: PluginEffects,
    delay: Arc<dyn Fn(crux_core::Request<Delay>) + Send + Sync>,
    places: Arc<dyn Fn(Effect) + Send + Sync>,
}

/// What the effect handlers answer through: every request type the core
/// sends to them. The crux bridge of each shell is one.
pub trait Sinks:
    ResolveSink<ListDir>
    + ResolveSink<OrderListing>
    + ResolveSink<ListTrash>
    + ResolveSink<TrashOp>
    + ResolveSink<Watch>
    + ResolveSink<SearchWalk>
    + ResolveSink<Delay>
    + ResolveSink<UserFolders>
    + ResolveSink<WatchDrives>
    + ResolveSink<Eject>
    + ResolveSink<OpenHistoryOp>
    + ResolveSink<SystemOp>
    + ResolveSink<RunFileOp>
    + ResolveSink<FindConflicts>
    + ResolveSink<ClipboardOp>
    + ResolveSink<ChildDirs>
    + ResolveSink<FolderSize>
    + ResolveSink<ProbeMedia>
    + ResolveSink<FindDuplicates>
    + ResolveSink<StillThere>
    + ResolveSink<CompareFolders>
    + ResolveSink<Recompare>
    + ResolveSink<HashFile>
    + ResolveSink<Materialize>
    + ResolveSink<Connect>
    + ResolveSink<ReadSidecar>
    + ResolveSink<LoadState>
    + ResolveSink<Thumbnail>
    + ResolveSink<MediaNotices>
    + ResolveSink<Clock>
    + ResolveSink<DiskAccessCheck>
    + ResolveSink<TerminalCheck>
    + ResolveSink<ClipboardChanges>
    + ResolveSink<LocalOffsets>
    + ResolveSink<TagOp>
    + ResolveSink<ListTagged>
    + ResolveSink<ThumbnailChoiceOp>
    + ResolveSink<PickerTiming>
    + ResolveSink<PickerFrame>
    + ResolveSink<LoadPlugins>
    + ResolveSink<PluginMessages>
    + ResolveSink<CheckActivation>
    + ResolveSink<WatchPlugins>
    + Send
    + Sync
    + 'static
{
}

impl<T> Sinks for T where
    T: ResolveSink<ListDir>
        + ResolveSink<OrderListing>
        + ResolveSink<ListTrash>
        + ResolveSink<TrashOp>
        + ResolveSink<Watch>
        + ResolveSink<SearchWalk>
        + ResolveSink<Delay>
        + ResolveSink<UserFolders>
        + ResolveSink<WatchDrives>
        + ResolveSink<Eject>
        + ResolveSink<OpenHistoryOp>
        + ResolveSink<SystemOp>
        + ResolveSink<RunFileOp>
        + ResolveSink<FindConflicts>
        + ResolveSink<ClipboardOp>
        + ResolveSink<ChildDirs>
        + ResolveSink<FolderSize>
        + ResolveSink<ProbeMedia>
        + ResolveSink<FindDuplicates>
        + ResolveSink<StillThere>
        + ResolveSink<CompareFolders>
        + ResolveSink<Recompare>
        + ResolveSink<HashFile>
        + ResolveSink<Materialize>
        + ResolveSink<Connect>
        + ResolveSink<ReadSidecar>
        + ResolveSink<LoadState>
        + ResolveSink<Thumbnail>
        + ResolveSink<MediaNotices>
        + ResolveSink<Clock>
        + ResolveSink<DiskAccessCheck>
        + ResolveSink<TerminalCheck>
        + ResolveSink<ClipboardChanges>
        + ResolveSink<LocalOffsets>
        + ResolveSink<TagOp>
        + ResolveSink<ListTagged>
        + ResolveSink<ThumbnailChoiceOp>
        + ResolveSink<PickerTiming>
        + ResolveSink<PickerFrame>
        + ResolveSink<LoadPlugins>
        + ResolveSink<PluginMessages>
        + ResolveSink<CheckActivation>
        + ResolveSink<WatchPlugins>
        + Send
        + Sync
        + 'static
{
}

/// What a shell tells the effect handlers about itself.
#[derive(Debug, Clone, Default)]
pub struct HandlerOptions {
    /// Where the app's state is kept between launches; without one nothing
    /// is loaded or saved, and no plugin of the user's loads.
    pub state_file: Option<PathBuf>,
    /// Where thumbnails are cached and downloaded tools go. By default the
    /// user's cache folder under the name of the state file's folder, and
    /// beside the state file.
    pub media_dirs: Option<media::MediaDirs>,
    /// Where the user's plugins are and plugins keep their storage. By
    /// default `plugins` and `plugin-data` beside the state file.
    #[cfg(feature = "plugins")]
    pub plugin_dirs: Option<plugins::PluginDirs>,
}

impl Handlers {
    /// [`Handlers::with_options`] with only a state file.
    pub fn new<R: Sinks>(sink: &Weak<R>, state_file: Option<PathBuf>) -> Self {
        Self::with_options(
            sink,
            HandlerOptions {
                state_file,
                ..HandlerOptions::default()
            },
        )
    }

    /// `options.state_file` is where the app's state is kept between
    /// launches; without one nothing is loaded or saved. With one, thumbnails
    /// are cached in the user's cache folder under the name of the state
    /// file's folder, and downloaded tools go beside the state file, unless
    /// the options say where; `FFmpeg` is then fetched at start when it is
    /// missing, unless the `DIRFLEET_NO_DOWNLOADS` environment variable is
    /// set (tests set it).
    #[allow(clippy::too_many_lines, reason = "a line or two for each handler")]
    pub fn with_options<R: Sinks>(sink: &Weak<R>, options: HandlerOptions) -> Self {
        let HandlerOptions {
            state_file,
            media_dirs,
            #[cfg(feature = "plugins")]
            plugin_dirs,
        } = options;
        #[cfg(not(feature = "plugins"))]
        let plugin_dirs = ();
        let keeps_files = state_file.is_some();
        configure_media(state_file.as_deref(), media_dirs);
        let history = open_history::OpenHistory::shared(
            state_file
                .as_ref()
                .map(|file| file.with_file_name("open_history.json")),
        );
        let (history_jobs, history_rx) =
            std::sync::mpsc::channel::<crux_core::Request<OpenHistoryOp>>();
        {
            let history = Arc::clone(&history);
            let sink = sink.clone();
            let spawned = std::thread::Builder::new()
                .name("dirfleet_open_history".into())
                .spawn(move || {
                    let paths =
                        |paths: &[String]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
                    while let Ok(mut request) = history_rx.recv() {
                        match &request.operation {
                            OpenHistoryOp::Record(list) => history.record(&paths(list)),
                            OpenHistoryOp::Forget(list) => history.forget(&paths(list)),
                            OpenHistoryOp::Rename(pairs) => {
                                let pairs: Vec<_> = pairs
                                    .iter()
                                    .map(|(from, to)| (PathBuf::from(from), PathBuf::from(to)))
                                    .collect();
                                history.rename(&pairs);
                            }
                            OpenHistoryOp::Clear => history.clear(),
                        }
                        if let Some(sink) = sink.upgrade() {
                            let _ = sink.resolve_request(&mut request, ());
                        }
                    }
                });
            if let Err(error) = spawned {
                log::error!("could not start the open history thread: {error}");
            }
        }
        let choices = thumbnail_choices::ThumbnailChoices::shared(
            state_file
                .as_ref()
                .map(|file| file.with_file_name("thumbnail_choices.json")),
        );
        choices.install();
        choices.prune_in_background();
        let tags = Arc::new(tags::TagStore::load(
            state_file
                .as_ref()
                .map(|file| file.with_file_name("tags.json")),
        ));
        history.attach_tags(Arc::clone(&tags));
        let tagged_history = Arc::clone(&history);
        let plugin_dirs = plugin_folders(state_file.as_deref(), plugin_dirs);
        let vfs = Arc::new(vfs::Vfs::default());
        // Runs that keep no files keep no passwords either.
        let secrets: Arc<dyn credentials::Secrets> = if keeps_files {
            Arc::new(credentials::Keychain)
        } else {
            Arc::new(credentials::Memory::default())
        };
        // What folders hold, shared by the reads and the watchers.
        let listings = Arc::new(listing_cache::Listings::default());
        Self {
            list: list::ListHandler::new(
                sink.clone(),
                Arc::clone(&history),
                Arc::clone(&vfs),
                Arc::clone(&listings),
            ),
            watch: watch::WatchHandler::new(sink.clone(), listings),
            walk: searching::WalkHandler::new(sink.clone(), Arc::clone(&history)),
            duplicates: duplicates::DuplicateHandler::new(
                sink.clone(),
                Arc::clone(&history),
                // The hashes scans work out, kept beside the thumbnails;
                // for the run only when nothing is kept in files.
                Arc::new(hash_cache::PlainHashCache::open(
                    cache_folder(state_file.as_deref()).map(|cache| cache.join("hashes.bin")),
                )),
            ),
            still_there: on_thread(sink, duplicates::still_there),
            compare: compare::CompareHandler::new(sink.clone(), Arc::clone(&history)),
            recompare: on_thread(sink, compare::recompare),
            history_jobs,
            files: file_jobs::FileJobs::new(sink.clone(), Arc::clone(&vfs)),
            vfs: Arc::clone(&vfs),
            hashes: hashing::HashHandler::new(sink.clone()),
            sizes: sizes::SizeHandler::new(sink.clone()),
            // A picture's header or a short run of FFprobe: each on its own
            // thread, a few at a time as the core asks.
            probe_media: on_thread(sink, media::info::read),
            materialize: materializer(sink, &vfs),
            connect: connector(sink, &vfs, &secrets),
            secrets,
            sidecar: on_thread(sink, hashing::read_sidecar),
            storage: storage::StorageHandler::new(sink.clone(), state_file),
            thumbnails: thumbnails::ThumbnailHandler::new(sink),
            notices: {
                let sink = sink.clone();
                let downloads = keeps_files && std::env::var_os("DIRFLEET_NO_DOWNLOADS").is_none();
                Arc::new(move |request| thumbnails::notices(request, &sink, downloads))
            },
            clock: {
                let sink = sink.clone();
                Arc::new(move |request| searching::clock(request, sink.clone()))
            },
            // A file check or two, or a counter: answered on the spot.
            answer_access: answer(sink, |_: &DiskAccessCheck| access::check()),
            answer_terminal: answer(sink, |check: &TerminalCheck| {
                access::terminal_found(&check.app)
            }),
            answer_clipboard: answer(sink, |_: &ClipboardChanges| clipboard::sequence_number()),
            answer_offsets: answer(sink, local_time::offsets),
            answer_tags: {
                let tags = Arc::clone(&tags);
                answer(sink, move |op: &TagOp| tags.apply(op))
            },
            // Each tagged item is looked at: on a thread of its own.
            list_tagged: {
                let (sink, history) = (sink.clone(), tagged_history);
                Arc::new(move |mut request: crux_core::Request<ListTagged>| {
                    let (sink, tags, history) =
                        (sink.clone(), Arc::clone(&tags), Arc::clone(&history));
                    std::thread::spawn(move || {
                        let listed = tags.list(&request.operation, &history);
                        if let Some(sink) = sink.upgrade() {
                            let _ = sink.resolve_request(&mut request, listed);
                        }
                    });
                })
            },
            // Answered on the spot, so a thumbnail asked for next uses it.
            answer_choices: answer(sink, move |op: &ThumbnailChoiceOp| choices.apply(op)),
            // Reading a video takes a while: each on its own thread.
            picker_timing: on_thread(sink, picker::timing),
            picker_frame: on_thread(sink, picker::frame),
            plugins: PluginEffects::new(sink, plugin_dirs),
            delay: {
                let sink = sink.clone();
                let timer = searching::Timer::new();
                Arc::new(move |request| timer.delay(request, sink.clone()))
            },
            places: {
                let sink = sink.clone();
                let vfs = Arc::clone(&vfs);
                Arc::new(move |effect| match effect {
                    Effect::UserFolders(request) => places::answer_user_folders(request, &sink),
                    Effect::WatchDrives(request) => places::watch_drives(request, sink.clone()),
                    Effect::Eject(request) => places::eject(request, sink.clone()),
                    Effect::System(request) => system::handle(request, sink.clone()),
                    Effect::FindConflicts(request) => {
                        file_jobs::find_conflicts(request, sink.clone(), Arc::clone(&vfs));
                    }
                    Effect::Clipboard(request) => file_jobs::clipboard(request, sink.clone()),
                    Effect::ChildDirs(mut request) => {
                        let sink = sink.clone();
                        std::thread::spawn(move || {
                            let ChildDirs { path, show_hidden } = &request.operation;
                            let names = listing_io::child_directories(
                                std::path::Path::new(path),
                                *show_hidden,
                            )
                            .map_err(|error| error.to_string());
                            if let Some(sink) = sink.upgrade() {
                                let _ = sink.resolve_request(
                                    &mut request,
                                    dirfleet_core::app::ChildDirsOutput(names),
                                );
                            }
                        });
                    }
                    _ => {}
                })
            },
        }
    }

    /// How many folders are being watched.
    pub fn watch_count(&self) -> usize {
        self.watch.count()
    }

    /// How many folders are being added up.
    pub fn size_count(&self) -> usize {
        self.sizes.count()
    }

    /// How many scans for duplicates are running.
    pub fn duplicate_scan_count(&self) -> usize {
        self.duplicates.count()
    }

    /// How many comparisons of folders are running.
    pub fn compare_count(&self) -> usize {
        self.compare.count()
    }

    /// How many searches are reading subfolders.
    pub fn walk_count(&self) -> usize {
        self.walk.count()
    }

    /// Handles `effect`, or gives it back when the shell must (rendering, pickers, windows).
    pub fn handle(&self, effect: Effect) -> Option<Effect> {
        match effect {
            Effect::ListDir(request) => self.list.process(request),
            Effect::OrderListing(request) => self.list.order(request),
            Effect::ListTrash(request) => self.list.list_trash(request),
            Effect::Trash(request) => self.list.trash(request),
            Effect::Watch(request) => self.watch.start(request),
            Effect::Unwatch(request) => self.watch.stop(request.operation.id),
            Effect::SearchWalk(request) => self.walk.start(request),
            Effect::StopWalk(request) => self.walk.stop(request.operation.id),
            Effect::Delay(request) => (self.delay)(request),
            Effect::OpenHistory(request) => {
                if self.history_jobs.send(request).is_err() {
                    log::warn!("open history thread stopped");
                }
            }
            Effect::HashFile(request) => self.hashes.start(request),
            Effect::FolderSize(request) => self.sizes.start(request),
            Effect::StopFolderSize(request) => self.sizes.stop(&request.operation.path),
            Effect::ProbeMedia(request) => (self.probe_media)(request),
            Effect::FindDuplicates(request) => self.duplicates.start(request),
            Effect::StopDuplicates(request) => self.duplicates.stop(request.operation.id),
            Effect::StillThere(request) => (self.still_there)(request),
            Effect::CompareFolders(request) => self.compare.start(request),
            Effect::StopCompare(request) => self.compare.stop(request.operation.id),
            Effect::Recompare(request) => (self.recompare)(request),
            Effect::Materialize(request) => (self.materialize)(request),
            Effect::Connect(request) => (self.connect)(request),
            Effect::Disconnect(request) => self.vfs.disconnect(&request.operation.id),
            Effect::ForgetSecret(request) => self.secrets.forget(&request.operation.id),
            Effect::SetArchivePassword(request) => {
                // Done before the next effect is looked at: what waited for
                // the password is asked for right after it.
                let archive = Location::parse(&request.operation.archive);
                let password = request.operation.password.reveal().to_owned();
                if let Err(error) = self.vfs.set_password(&archive, password) {
                    log::warn!("the archive's password was not kept: {error}");
                }
            }
            Effect::StopHash(request) => self.hashes.stop(request.operation.id),
            Effect::ReadSidecar(request) => (self.sidecar)(request),
            Effect::RunFileOp(request) => self.files.run(request),
            Effect::CancelFileOp(request) => self.files.cancel(request.operation.id),
            Effect::PauseFileOp(request) => {
                self.files
                    .pause(request.operation.id, request.operation.paused);
            }
            effect @ (Effect::UserFolders(_)
            | Effect::WatchDrives(_)
            | Effect::Eject(_)
            | Effect::System(_)
            | Effect::FindConflicts(_)
            | Effect::Clipboard(_)
            | Effect::ChildDirs(_)) => {
                (self.places)(effect);
            }
            Effect::LoadState(request) => self.storage.load(request),
            Effect::Thumbnail(request) => self.thumbnails.make(request),
            Effect::ForgetThumbnails(request) => self.thumbnails.forget(&request.operation.keys),
            Effect::MediaNotices(request) => (self.notices)(request),
            Effect::Clock(request) => (self.clock)(request),
            Effect::DiskAccessCheck(mut request) => (self.answer_access)(&mut request),
            Effect::TerminalCheck(mut request) => (self.answer_terminal)(&mut request),
            Effect::ClipboardChanges(mut request) => (self.answer_clipboard)(&mut request),
            Effect::LocalOffsets(mut request) => (self.answer_offsets)(&mut request),
            Effect::Tags(mut request) => (self.answer_tags)(&mut request),
            Effect::ListTagged(request) => (self.list_tagged)(request),
            Effect::ThumbnailChoice(mut request) => (self.answer_choices)(&mut request),
            Effect::PickerTiming(request) => (self.picker_timing)(request),
            Effect::PickerFrame(request) => (self.picker_frame)(request),
            Effect::LoadPlugins(request) => (self.plugins.load)(request),
            Effect::PluginMessages(request) => (self.plugins.messages)(request),
            Effect::CheckActivation(request) => (self.plugins.activation)(request),
            Effect::WatchPlugins(request) => (self.plugins.watch)(request),
            #[cfg(feature = "plugins")]
            Effect::PluginControl(request) => self.plugins.handler.control(&request.operation),
            #[cfg(not(feature = "plugins"))]
            Effect::PluginControl(_) => {}
            Effect::SaveState(request) => self.storage.save(request.operation.state),
            effect @ (Effect::Render(_)
            | Effect::PickFolder(_)
            | Effect::OpenWindow(_)
            | Effect::QuickLook(_)
            | Effect::PickApp(_)
            | Effect::QuitApp(_)) => {
                return Some(effect);
            }
        }
        None
    }
}

/// What `connection` and `secret` are to the remote crate.
fn endpoint_of(connection: &Connection, secret: String) -> dirfleet_remote::Endpoint {
    use dirfleet_core::location::Scheme;
    dirfleet_remote::Endpoint {
        kind: match connection.scheme {
            Scheme::Sftp => dirfleet_remote::Kind::Sftp,
            Scheme::Ftp => dirfleet_remote::Kind::Ftp,
            Scheme::Dav => dirfleet_remote::Kind::WebDav,
            Scheme::S3 => dirfleet_remote::Kind::S3,
        },
        host: connection.host.clone(),
        port: connection.port,
        user: connection.user.clone(),
        secret,
        root: connection.root.clone(),
        secure: connection.secure,
        bucket: connection.bucket.clone(),
        region: connection.region.clone(),
        host_key: connection.host_key.clone(),
        key_file: connection.key_file.clone(),
    }
}

/// Connects to `request`'s server with the password given, or else the
/// keychain's, and keeps the one given there when asked to.
pub fn connect(
    vfs: &vfs::Vfs,
    secrets: &dyn credentials::Secrets,
    request: &Connect,
) -> ConnectOutput {
    let connection = &request.connection;
    let given = request
        .secret
        .as_ref()
        .map(|secret| secret.reveal().to_owned());
    let secret = given
        .clone()
        .or_else(|| secrets.get(&connection.id))
        .unwrap_or_default();
    match vfs.connect(&connection.id, &endpoint_of(connection, secret)) {
        Ok(()) => {
            if let (true, Some(given)) = (request.remember, &given) {
                secrets.set(&connection.id, given);
            }
            ConnectOutput::Connected
        }
        Err(dirfleet_remote::ConnectError::NeedsSecret) => ConnectOutput::NeedsSecret,
        Err(dirfleet_remote::ConnectError::UnknownHostKey { fingerprint }) => {
            ConnectOutput::UnknownHostKey { fingerprint }
        }
        Err(dirfleet_remote::ConnectError::Failed(reason)) => ConnectOutput::Failed(reason),
    }
}

/// Connects to servers, each try on a thread of its own: a server may
/// take its time to answer.
fn connector<R>(
    sink: &Weak<R>,
    vfs: &Arc<vfs::Vfs>,
    secrets: &Arc<dyn credentials::Secrets>,
) -> Threaded<Connect>
where
    R: ResolveSink<Connect> + Send + Sync + 'static,
{
    let (sink, vfs, secrets) = (sink.clone(), Arc::clone(vfs), Arc::clone(secrets));
    Arc::new(move |mut request: crux_core::Request<Connect>| {
        let (sink, vfs, secrets) = (sink.clone(), Arc::clone(&vfs), Arc::clone(&secrets));
        std::thread::spawn(move || {
            let output = connect(&vfs, secrets.as_ref(), &request.operation);
            if let Some(sink) = sink.upgrade() {
                let _ = sink.resolve_request(&mut request, output);
            }
        });
    })
}

/// Takes a file out of an archive (or wherever it is) to be opened, each on
/// a thread of its own: it may take a while.
fn materializer<R>(sink: &Weak<R>, vfs: &Arc<vfs::Vfs>) -> Threaded<Materialize>
where
    R: ResolveSink<Materialize> + Send + Sync + 'static,
{
    let (sink, vfs) = (sink.clone(), Arc::clone(vfs));
    Arc::new(move |mut request: crux_core::Request<Materialize>| {
        let (sink, vfs) = (sink.clone(), Arc::clone(&vfs));
        std::thread::spawn(move || {
            let location = Location::parse(&request.operation.location);
            let copy = vfs
                .local_file(&location)
                .map(|file| file.to_string_lossy().into_owned())
                .map_err(|error| match error {
                    vfs::VfsError::Password { wrong } => Unreadable::Password { wrong },
                    other => Unreadable::Failed(other.to_string()),
                });
            if let Some(sink) = sink.upgrade() {
                let _ = sink.resolve_request(&mut request, Materialized(copy));
            }
        });
    })
}

/// Answers a request on the spot with `answer`.
fn answer<T, R>(
    sink: &Weak<R>,
    answer: impl Fn(&T) -> T::Output + Send + Sync + 'static,
) -> Answer<T>
where
    T: crux_core::capability::Operation,
    R: ResolveSink<T> + Send + Sync + 'static,
{
    let sink = sink.clone();
    Arc::new(move |request| {
        let output = answer(&request.operation);
        if let Some(sink) = sink.upgrade() {
            let _ = sink.resolve_request(request, output);
        }
    })
}

/// Answers each request on a thread of its own, for work that takes a while.
fn on_thread<T, R>(sink: &Weak<R>, answer: fn(&T) -> T::Output) -> Threaded<T>
where
    T: crux_core::capability::Operation,
    R: ResolveSink<T> + Send + Sync + 'static,
{
    let sink = sink.clone();
    Arc::new(move |mut request| {
        let sink = sink.clone();
        std::thread::spawn(move || {
            // A panic loses this one answer, not the app.
            let output = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                answer(&request.operation)
            })) {
                Ok(output) => output,
                Err(panic) => {
                    log::warn!(
                        "an effect panicked: {}",
                        media::process::panic_message(panic.as_ref())
                    );
                    return;
                }
            };
            if let Some(sink) = sink.upgrade() {
                let _ = sink.resolve_request(&mut request, output);
            }
        });
    })
}

/// Thumbnails are cached in the user's cache folder under the name of the
/// state file's folder; downloaded tools go beside the state file.
/// Loading plugins, their workers and their messages; with the `plugins`
/// feature off, there are none.
struct PluginEffects {
    load: Threaded<LoadPlugins>,
    messages: Threaded<PluginMessages>,
    watch: Threaded<WatchPlugins>,
    activation: Threaded<CheckActivation>,
    #[cfg(feature = "plugins")]
    handler: Arc<plugins::PluginHandler>,
}

impl PluginEffects {
    #[cfg_attr(not(feature = "plugins"), allow(clippy::unused_unit))]
    fn new<R>(
        sink: &Weak<R>,
        #[cfg(feature = "plugins")] dirs: plugins::PluginDirs,
        #[cfg(not(feature = "plugins"))] (): (),
    ) -> Self
    where
        R: ResolveSink<LoadPlugins>
            + ResolveSink<PluginMessages>
            + ResolveSink<CheckActivation>
            + ResolveSink<WatchPlugins>
            + Send
            + Sync
            + 'static,
    {
        #[cfg(feature = "plugins")]
        {
            let handler = Arc::new(plugins::PluginHandler::new(dirs));
            let (load_sink, message_sink) = (sink.clone(), sink.clone());
            let (loader, listener, watcher) = (
                Arc::clone(&handler),
                Arc::clone(&handler),
                Arc::clone(&handler),
            );
            Self {
                load: Arc::new(move |request| loader.load(request, load_sink.clone())),
                messages: Arc::new(move |request| {
                    listener.messages(request, message_sink.clone());
                }),
                // It looks at the folder and its parents: a thread of its own.
                activation: on_thread(sink, plugins::activated),
                watch: {
                    let sink = sink.clone();
                    Arc::new(move |request| watcher.watch(request, sink.clone()))
                },
                handler,
            }
        }
        #[cfg(not(feature = "plugins"))]
        {
            let activation = on_thread(sink, |_: &CheckActivation| {
                dirfleet_core::app::ActivatedPlugins(Vec::new())
            });
            let sink = sink.clone();
            Self {
                load: Arc::new(move |mut request| {
                    if let Some(sink) = sink.upgrade() {
                        let found = dirfleet_core::app::PluginsFound {
                            plugins: Vec::new(),
                            broken: Vec::new(),
                            ffmpeg: None,
                            folder: None,
                        };
                        let _ = sink.resolve_request(&mut request, found);
                    }
                }),
                messages: Arc::new(|_| {}),
                watch: Arc::new(|_| {}),
                activation,
            }
        }
    }
}

/// The folders the shell gave, or else the user's plugins in `plugins`
/// beside the state file and their storage in `plugin-data`; without a
/// state file only bundled plugins load.
#[cfg(feature = "plugins")]
fn plugin_folders(
    state_file: Option<&std::path::Path>,
    given: Option<plugins::PluginDirs>,
) -> plugins::PluginDirs {
    given.unwrap_or_else(|| {
        let folder = state_file.and_then(std::path::Path::parent);
        plugins::PluginDirs {
            plugins: folder.map(|folder| folder.join("plugins")),
            data: folder.map(|folder| folder.join("plugin-data")),
        }
    })
}

#[cfg(not(feature = "plugins"))]
const fn plugin_folders(_: Option<&std::path::Path>, (): ()) {}

/// Where what can be made again is kept, for the app whose state is in
/// `state_file`: the system's cache folder, under the name of the state's
/// folder. `None` for a run that keeps nothing in files.
fn cache_folder(state_file: Option<&std::path::Path>) -> Option<PathBuf> {
    let folder = state_file.and_then(std::path::Path::parent)?;
    Some(
        directories::BaseDirs::new()
            .zip(folder.file_name())
            .map_or_else(
                || folder.join("cache"),
                |(base, name)| base.cache_dir().join(name),
            ),
    )
}

/// Points the media service at the folders the shell gave, or else at the
/// ones that go with the state file. A run without either leaves it alone.
fn configure_media(state_file: Option<&std::path::Path>, given: Option<media::MediaDirs>) {
    let dirs = given.or_else(|| {
        let (folder, cache) = state_file
            .and_then(std::path::Path::parent)
            .zip(cache_folder(state_file))?;
        Some(media::MediaDirs {
            cache,
            data: folder.to_path_buf(),
        })
    });
    if let Some(dirs) = dirs {
        media::configure(dirs);
    }
}
