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
    fn default() -> Self {
        let router = EffectRouter::new(Core::<DirFleet>::new(), |routes: EguiRoutes| {
            let handlers = Handlers::new(&routes.router, None);
            move |effect| match handlers.handle(effect) {
                Some(Effect::Render(_)) => routes.repaint.request(),
                Some(effect) => {
                    if let Ok(mut outbox) = routes.outbox.lock() {
                        outbox.push(effect);
                    }
                }
                None => {}
            }
        });
        // The egui app binds the shortcuts written for other systems on a
        // Mac too, with Cmd for Ctrl.
        router.update(Event::UseOtherShortcuts);
        let view = router.view();
        Self { router, view }
    }
}

impl CoreLink {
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
}
