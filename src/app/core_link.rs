//! The shared core (`dirfleet_core`) running inside the egui app, with its
//! Rust effect handlers, as every shell runs it. Handler threads mark the view
//! model stale and wake egui; each frame takes a fresh view model only then.
//!
//! The egui app moves onto it in steps (`docs/crux-migration/workspace.md`).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crux_core::Core;
use crux_core::effects::{EffectRouter, Routes};
use dirfleet_core::app::{DirFleet, Effect, Event, ViewModel};
use dirfleet_effects::Handlers;

/// Marks the view model stale and wakes egui; called from handler threads.
#[derive(Default)]
struct Repaint {
    ctx: OnceLock<egui::Context>,
    stale: AtomicBool,
}

/// Folders tests make up: the core's read of one is answered with its
/// entries, in the order given, as if read from the disk.
#[cfg(test)]
static VIRTUAL_FOLDERS: Mutex<Vec<(String, Arc<dirfleet_core::listing::Listing>)>> =
    Mutex::new(Vec::new());

/// Has the core read `listing` at `path`, a folder the test made up.
#[cfg(test)]
pub fn show_virtual_folder(path: &std::path::Path, listing: Arc<dirfleet_core::listing::Listing>) {
    let path = path.to_string_lossy().into_owned();
    if let Ok(mut folders) = VIRTUAL_FOLDERS.lock() {
        folders.retain(|(kept, _)| *kept != path);
        folders.push((path, listing));
    }
}

/// A made-up folder's rows: in the order the test gave them, or as the core
/// would filter and sort them while a search is open.
#[cfg(test)]
fn virtual_order(
    listing: &dirfleet_core::listing::Listing,
    view: &dirfleet_core::app::ListView,
) -> Vec<u32> {
    if view.filter.is_some() {
        dirfleet_effects::display_order(listing, view)
    } else {
        (0..u32::try_from(listing.len()).unwrap_or(0)).collect()
    }
}

#[cfg(test)]
fn virtual_folder(path: &str) -> Option<Arc<dirfleet_core::listing::Listing>> {
    let folders = VIRTUAL_FOLDERS.lock().ok()?;
    folders
        .iter()
        .find(|(kept, _)| kept == path)
        .map(|(_, listing)| Arc::clone(listing))
}

impl Repaint {
    fn request(&self) {
        self.stale.store(true, Ordering::SeqCst);
        if let Some(ctx) = self.ctx.get() {
            ctx.request_repaint();
        }
    }
}

#[derive(Clone)]
struct EguiRoutes {
    repaint: Arc<Repaint>,
    /// Effects the Rust handlers leave to the shell, for egui to take.
    outbox: Arc<Mutex<Vec<Effect>>>,
    router: Weak<EffectRouter<DirFleet, Self>>,
}

impl Routes<DirFleet> for EguiRoutes {
    fn new(router: Weak<EffectRouter<DirFleet, Self>>) -> Self {
        Self {
            repaint: Arc::default(),
            outbox: Arc::default(),
            router,
        }
    }
}

/// The core, and its view model as of the last render.
pub struct CoreLink {
    router: Arc<EffectRouter<DirFleet, EguiRoutes>>,
    view: ViewModel,
    keeps_state: bool,
}

impl std::fmt::Debug for CoreLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreLink").finish_non_exhaustive()
    }
}

/// What tests answer themselves: made-up folders are listed and searched
/// without the disk. Every other effect is handed back.
#[cfg(test)]
fn answer_in_tests(
    effect: Effect,
    router: &Weak<EffectRouter<DirFleet, EguiRoutes>>,
) -> Option<Effect> {
    match effect {
        Effect::ListDir(mut request) if virtual_folder(&request.operation.path).is_some() => {
            let listing = virtual_folder(&request.operation.path).unwrap_or_default();
            let order = virtual_order(&listing, &request.operation.view);
            let output = dirfleet_core::app::ListDirOutput::Listed {
                listing,
                order,
                view: request.operation.view.clone(),
                opened: Arc::default(),
            };
            if let Some(router) = router.upgrade() {
                let _ = router.resolve(&mut request, output);
            }
            None
        }
        // A search through made-up folders finds what the
        // first of them lists.
        Effect::SearchWalk(mut request)
            if request
                .operation
                .roots
                .first()
                .is_some_and(|root| virtual_folder(root).is_some()) =>
        {
            let root = request.operation.roots[0].clone();
            let listing = virtual_folder(&root).unwrap_or_default();
            let order = virtual_order(&listing, &request.operation.view);
            let update = dirfleet_core::app::WalkUpdate {
                output: dirfleet_core::app::ListDirOutput::Listed {
                    listing,
                    order,
                    view: request.operation.view.clone(),
                    opened: Arc::default(),
                },
                done: true,
                root,
                matched: Arc::default(),
                scanned: 0,
            };
            if let Some(router) = router.upgrade() {
                let _ = router.resolve(&mut request, update);
            }
            None
        }
        // A made-up video has an hour of frames, each extracted at once.
        Effect::PickerTiming(mut request) if in_virtual_folder(&request.operation.path) => {
            let length = dirfleet_core::app::VideoLength {
                duration_ms: Some(3_600_000),
                frame_rate_milli: Some(30_000),
                default_ms: 180_000,
            };
            if let Some(router) = router.upgrade() {
                let _ = router.resolve(&mut request, dirfleet_core::app::VideoTiming(Ok(length)));
            }
            None
        }
        Effect::PickerFrame(mut request) if in_virtual_folder(&request.operation.path) => {
            let file = format!("/virtual/frames/{}.jpg", request.operation.at_ms);
            if let Some(router) = router.upgrade() {
                let _ = router.resolve(&mut request, Some(file));
            }
            None
        }
        effect => Some(effect),
    }
}

/// Whether `path` is in a made-up folder a test shows.
#[cfg(test)]
fn in_virtual_folder(path: &str) -> bool {
    std::path::Path::new(path)
        .parent()
        .is_some_and(|folder| virtual_folder(&folder.to_string_lossy()).is_some())
}

/// Whether the effect is left for the test to read, as the shell's: tests
/// launch no programs and touch no clipboard.
const fn left_to_tests(effect: &Effect) -> bool {
    cfg!(test)
        && matches!(
            effect,
            Effect::System(request)
                if matches!(
                    request.operation,
                    dirfleet_core::app::SystemOp::Open(_)
                        | dirfleet_core::app::SystemOp::OpenFromTab { .. }
                        | dirfleet_core::app::SystemOp::OpenFolder(_)
                        | dirfleet_core::app::SystemOp::Terminal { .. }
                        | dirfleet_core::app::SystemOp::CopyText(_)
                )
        )
}

impl Default for CoreLink {
    /// A core that keeps nothing between runs, as tests want.
    fn default() -> Self {
        Self::new(None)
    }
}

impl CoreLink {
    /// The core, keeping its state in `state_file`, or nothing with `None`.
    pub fn new(state_file: Option<std::path::PathBuf>) -> Self {
        Self::starting(state_file, None, None)
    }

    /// As [`Self::new`], taking what earlier builds kept (`legacy`) before
    /// the kept state is read, and opening `open` in place of the windows
    /// it kept.
    pub fn starting(
        state_file: Option<std::path::PathBuf>,
        legacy: Option<dirfleet_core::app::LegacyState>,
        open: Option<std::path::PathBuf>,
    ) -> Self {
        let keeps_state = state_file.is_some();
        // The media service's files stay where this app always kept them.
        // Tests keep theirs beside their state file, as the handlers would.
        let media_dirs = (keeps_state && !cfg!(test))
            .then(crate::paths::project_dirs)
            .flatten()
            .map(|dirs| dirfleet_effects::media::MediaDirs {
                cache: dirs.cache_dir,
                data: dirs.data_local_dir,
            });
        let router = EffectRouter::new(Core::<DirFleet>::new(), move |routes: EguiRoutes| {
            let handlers = Handlers::with_options(
                &routes.router,
                dirfleet_effects::HandlerOptions {
                    state_file,
                    media_dirs,
                    ..dirfleet_effects::HandlerOptions::default()
                },
            );
            move |effect: Effect| {
                #[cfg(test)]
                let Some(effect) = answer_in_tests(effect, &routes.router) else {
                    return;
                };
                let effect = if left_to_tests(&effect) {
                    effect
                } else {
                    match handlers.handle(effect) {
                        Some(effect) => effect,
                        None => return,
                    }
                };
                if matches!(effect, Effect::Render(_)) {
                    routes.repaint.request();
                } else if let Ok(mut outbox) = routes.outbox.lock() {
                    outbox.push(effect);
                }
            }
        });
        // The egui app binds the shortcuts written for other systems on a
        // Mac too, with Cmd for Ctrl.
        router.update(Event::UseOtherShortcuts);
        // The handlers have installed the thumbnail choices by now.
        #[cfg(not(test))]
        if keeps_state {
            crate::app::thumbnail_choice::import_once();
        }
        // What earlier builds kept waits for the kept state, and comes
        // into it once.
        if let Some(legacy) = legacy {
            router.update(Event::ImportLegacyState(Box::new(legacy)));
        }
        // What was kept from the last run, its windows among it.
        if keeps_state {
            // Tests get an empty home: reading the real one is slow, and
            // changes as other programs run.
            let home = if cfg!(test) {
                let home = std::env::temp_dir().join("dirfleet_test_home");
                let _ = std::fs::create_dir_all(&home);
                home.to_string_lossy().into_owned()
            } else {
                directories::UserDirs::new().map_or_else(String::new, |dirs| {
                    dirs.home_dir().to_string_lossy().into_owned()
                })
            };
            router.update(Event::Started {
                open: open.map(|folder| folder.to_string_lossy().into_owned()),
                home,
            });
        }
        let view = router.view();
        Self {
            router,
            view,
            keeps_state,
        }
    }

    /// Whether the core keeps its state in a file (and opens the windows it
    /// kept).
    pub const fn keeps_state(&self) -> bool {
        self.keeps_state
    }

    /// Takes new view models as the handlers answer, until `done` holds or
    /// `timeout` passes; returns whether it held.
    pub fn wait_for(
        &mut self,
        timeout: std::time::Duration,
        done: impl Fn(&ViewModel) -> bool,
    ) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if self
                .router
                .routes
                .repaint
                .stale
                .swap(false, Ordering::SeqCst)
            {
                self.view = self.router.view();
            }
            if done(&self.view) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Called at the start of every frame: wakes egui from now on, and takes
    /// the new view model when the core rendered since the last frame.
    /// Returns whether it did.
    pub fn begin_frame(&mut self, ctx: &egui::Context) -> bool {
        let repaint = &self.router.routes.repaint;
        let _ = repaint.ctx.set(ctx.clone());
        let stale = repaint.stale.swap(false, Ordering::SeqCst);
        if stale {
            self.view = self.router.view();
        }
        stale
    }

    /// Sends `event` to the core and takes its view model at once: the
    /// core's own state changes as the event is processed, and only what
    /// handlers do in the background arrives by a later frame.
    pub fn send(&mut self, event: Event) {
        self.router.update(event);
        self.router
            .routes
            .repaint
            .stale
            .store(false, Ordering::SeqCst);
        self.view = self.router.view();
    }

    /// Answers the core's request for a folder (`PickFolder`), and takes its
    /// view model at once.
    pub fn answer_folder(
        &mut self,
        request: &mut crux_core::Request<dirfleet_core::app::PickFolder>,
        output: dirfleet_core::app::PickFolderOutput,
    ) {
        if self.router.resolve(request, output).is_ok() {
            self.router
                .routes
                .repaint
                .stale
                .store(false, Ordering::SeqCst);
            self.view = self.router.view();
        }
    }

    /// Takes the effects the handlers left to the shell, oldest first.
    pub fn take_shell_effects(&self) -> Vec<Effect> {
        self.router
            .routes
            .outbox
            .lock()
            .map(|mut outbox| std::mem::take(&mut *outbox))
            .unwrap_or_default()
    }

    /// The view model as of the last render.
    pub const fn view(&self) -> &ViewModel {
        &self.view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_runs_inside_egui_and_its_renders_reach_the_frame() {
        let ctx = egui::Context::default();
        let mut core = CoreLink::default();
        core.begin_frame(&ctx);
        core.send(Event::NewWindow { path: None });
        assert_eq!(core.view().windows.len(), 1, "the core's state is at hand");
        // A folder of its own: the shared temp folder changes as other tests
        // run, and every change has the core read it again.
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_link_{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("creates");
        std::fs::write(folder.join("a.txt"), "a").expect("writes");
        let tab = core.view().windows[0].active.id;
        core.send(Event::Navigate {
            tab,
            path: folder.to_string_lossy().into_owned(),
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while core.view().windows[0].active.total_rows == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "no render reached the frame"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
            core.begin_frame(&ctx);
        }
        let shared = &core.view().windows[0].active.shared;
        assert_eq!(shared.listing.name(shared.order[0] as usize), "a.txt");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn what_the_core_keeps_comes_back_in_the_next_run_with_its_windows() {
        use dirfleet_core::app::CommandId;
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_state_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        let file = folder.join("state.json");
        let ctx = egui::Context::default();
        let wait = |core: &mut CoreLink, what: &str, done: &dyn Fn(&CoreLink) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !done(core) {
                assert!(std::time::Instant::now() < deadline, "never {what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
                core.begin_frame(&ctx);
            }
        };
        let back = |core: &CoreLink| {
            core.view()
                .commands
                .iter()
                .find(|command| command.id == CommandId::Back)
                .is_some_and(|command| command.customized)
        };

        let mut first = CoreLink::new(Some(file.clone()));
        first.begin_frame(&ctx);
        wait(&mut first, "loaded", &|core| {
            !core.view().windows.is_empty()
        });
        assert_eq!(first.view().windows.len(), 1, "one window, at home");
        first.send(Event::SetShortcut {
            command: CommandId::Back,
            text: "Ctrl+B".into(),
        });
        assert!(back(&first));
        wait(&mut first, "saved", &|_| {
            std::fs::read_to_string(&file).is_ok_and(|text| text.contains("Ctrl+B"))
        });
        drop(first);

        let mut second = CoreLink::new(Some(file));
        wait(&mut second, "loaded again", &back);
        assert_eq!(second.view().windows.len(), 1, "its window comes back");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn old_favorites_come_into_the_kept_state_once() {
        use dirfleet_core::app::{Bookmark, LegacyState};
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_import_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        let file = folder.join("state.json");
        let ctx = egui::Context::default();
        let wait = |core: &mut CoreLink, what: &str, done: &dyn Fn(&CoreLink) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !done(core) {
                assert!(std::time::Instant::now() < deadline, "never {what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
                core.begin_frame(&ctx);
            }
        };
        let legacy = || {
            Event::ImportLegacyState(Box::new(LegacyState {
                favorites: Some(vec![
                    Bookmark {
                        name: "Projects".into(),
                        path: "/old/projects".into(),
                    },
                    Bookmark {
                        name: "Photos".into(),
                        path: "/old/photos".into(),
                    },
                ]),
                ..LegacyState::default()
            }))
        };
        let favorites = |core: &CoreLink| core.view().favorites.len();

        let mut first = CoreLink::new(Some(file.clone()));
        first.send(legacy());
        wait(&mut first, "imported", &|core| favorites(core) == 2);
        first.send(Event::RemoveFavorite {
            path: "/old/photos".into(),
        });
        wait(&mut first, "saved", &|_| {
            std::fs::read_to_string(&file)
                .is_ok_and(|text| text.contains("/old/projects") && !text.contains("/old/photos"))
        });
        drop(first);

        let mut second = CoreLink::new(Some(file));
        second.send(legacy());
        wait(&mut second, "loaded again", &|core| favorites(core) > 0);
        assert_eq!(
            second.view().favorites[0].path,
            "/old/projects",
            "the kept favorites, not the old ones again"
        );
        assert_eq!(favorites(&second), 1);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
