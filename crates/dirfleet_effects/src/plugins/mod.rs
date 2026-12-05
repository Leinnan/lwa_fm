//! The Lua runtime of plugins.
//!
//! Finding and loading them (`discovery`), a worker thread per plugin owning
//! its Lua state (`runtime`), jobs on threads of their own (`jobs`), the
//! sandbox and the `dirfleet` API. Lua never runs on the caller's thread.
//!
//! What plugin threads report goes to the [`PluginEnv`] they were started
//! with: the egui app's command queue, or the shared core's stream.

pub mod activation;
pub mod api;
pub mod discovery;
mod folder_usage;
mod handler;
pub mod jobs;
pub mod runtime;
pub mod sandbox;

pub use handler::PluginHandler;

use std::path::PathBuf;
use std::sync::Arc;

pub use activation::{ActivationExt, activated};
pub use dirfleet_core::plugins::{
    AppRequest, BarSegment, CallContext, Form, InspectorRow, JobEvent, NotifyLevel, PluginCode,
    PluginMsg, Request, RowUpdate, Source, TableSpec, TargetInfo, Values, manifest, permissions,
};

/// Where plugins live: users' plugin folders and plugins' own storage.
/// Without them only the bundled plugins load and storage is off.
#[derive(Debug, Clone, Default)]
pub struct PluginDirs {
    pub plugins: Option<PathBuf>,
    pub data: Option<PathBuf>,
}

type Bus = dyn Fn(PluginMsg) + Send + Sync;

/// What plugins run for: where their messages go and their files are.
///
/// Each host (the core's handler, egui's host, a test) has its own, so two
/// in one process never take each other's messages.
#[derive(Clone)]
pub struct PluginEnv {
    bus: Arc<Bus>,
    pub dirs: PluginDirs,
}

impl PluginEnv {
    pub fn new(dirs: PluginDirs, bus: impl Fn(PluginMsg) + Send + Sync + 'static) -> Self {
        Self {
            bus: Arc::new(bus),
            dirs,
        }
    }

    /// No folders, and messages are dropped: for checks and tests that call
    /// Lua directly.
    pub fn detached() -> Self {
        Self::new(PluginDirs::default(), |_| {})
    }

    /// Hands a message to the host.
    pub fn send(&self, message: PluginMsg) {
        (self.bus)(message);
    }

    /// Where users put plugins: one folder per plugin.
    /// `DIRFLEET_PLUGINS_DIR` overrides it.
    pub fn plugins_dir(&self) -> Option<PathBuf> {
        std::env::var_os("DIRFLEET_PLUGINS_DIR")
            .map(PathBuf::from)
            .or_else(|| self.dirs.plugins.clone())
    }
}

impl Default for PluginEnv {
    fn default() -> Self {
        Self::detached()
    }
}

impl std::fmt::Debug for PluginEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginEnv")
            .field("dirs", &self.dirs)
            .finish_non_exhaustive()
    }
}
