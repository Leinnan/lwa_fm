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

/// Where the core keeps its state between runs, once the app has said
/// ([`use_core_state_file`]). Unset (as in tests), nothing is kept.
static STATE_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();

/// Keeps the core's state in `path` from now on: its keymap, tags, folder
/// views and the rest of `PersistedState`, and, beside it, the effects'
/// files (which item has which tag, among others). Called once, at start.
pub fn use_core_state_file(path: std::path::PathBuf) {
    let _ = STATE_FILE.set(path);
}

/// Where the core keeps its state, when the app said.
pub fn core_state_file() -> Option<std::path::PathBuf> {
    STATE_FILE.get().cloned()
}

/// Marks the view model stale and wakes egui; called from handler threads.
#[derive(Default)]
struct Repaint {
    ctx: OnceLock<egui::Context>,
    stale: AtomicBool,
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
}

impl std::fmt::Debug for CoreLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreLink").finish_non_exhaustive()
    }
}

impl Default for CoreLink {
    /// The core, keeping its state where the app said
    /// ([`use_core_state_file`]).
    fn default() -> Self {
        Self::new(STATE_FILE.get().cloned())
    }
}

impl CoreLink {
    /// The core, keeping its state in `state_file`, or nothing with `None`.
    pub fn new(state_file: Option<std::path::PathBuf>) -> Self {
        let keeps_state = state_file.is_some();
        let router = EffectRouter::new(Core::<DirFleet>::new(), move |routes: EguiRoutes| {
            let handlers = Handlers::new(&routes.router, state_file);
            move |effect: Effect| {
                // Tests launch no programs: what the core opens is left for
                // them to read, as the shell's.
                #[cfg(test)]
                let effect = match effect {
                    Effect::System(request)
                        if matches!(request.operation, dirfleet_core::app::SystemOp::Open(_)) =>
                    {
                        Effect::System(request)
                    }
                    effect => match handlers.handle(effect) {
                        Some(effect) => effect,
                        None => return,
                    },
                };
                #[cfg(not(test))]
                let Some(effect) = handlers.handle(effect) else {
                    return;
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
        // What was kept from the last run, without the core's windows:
        // egui keeps its own.
        if keeps_state {
            let home = directories::UserDirs::new().map_or_else(String::new, |dirs| {
                dirs.home_dir().to_string_lossy().into_owned()
            });
            router.update(Event::StartedWithShellWindows { home });
        }
        let view = router.view();
        Self { router, view }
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
    fn what_the_core_keeps_comes_back_in_the_next_run_without_its_windows() {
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
            !core.view().commands.is_empty()
        });
        first.send(Event::NewWindow { path: None });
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
        assert_eq!(second.view().windows.len(), 0, "egui keeps its own windows");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
