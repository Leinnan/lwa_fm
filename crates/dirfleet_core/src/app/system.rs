//! Handing things to the system, as egui's entry actions do: open files in
//! their apps (or one the user picks), show them in the file manager, open a
//! terminal, Get Info, copy paths as text. Folders are browsed into instead,
//! several of them in new tabs.
use crux_core::Command;
use crux_core::capability::Operation;
use facet::Facet;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::archives::Opening;
use super::{DirFleet, Effect, Event, Model, PickFolderOutput, Tab, ToastKind, tab_id};
use crate::listing::EntryType;

/// Something for the operating system to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemOp {
    /// Open each in its default app.
    Open(Vec<String>),
    /// Open files in their default apps, supplying the originating folder for shell scripts.
    OpenFromTab {
        paths: Vec<String>,
        folder: Option<PathBuf>,
    },
    /// Run a Bash script explicitly and report its exit status.
    RunBash {
        script: BashScript,
        runtime: BashRuntime,
    },
    /// Open these with the app at `app`.
    OpenWith { app: String, paths: Vec<String> },
    /// Show these selected in the system's file manager.
    Reveal(Vec<String>),
    /// Open this folder in the system's file manager; a package (which
    /// opening would launch) is shown selected instead.
    OpenFolder(String),
    /// Open the terminal `app` in `folder`.
    Terminal { folder: String, app: String },
    /// Show the system's information window for these.
    GetInfo(Vec<String>),
    /// Put this text on the clipboard.
    CopyText(String),
    /// Open the system's privacy settings (Full Disk Access on macOS).
    OpenPrivacySettings,
    /// Start the app again once this process has quit, so a new Full Disk
    /// Access grant takes effect.
    Relaunch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Facet)]
#[facet(opaque)]
#[repr(u8)]
pub enum BashRuntime {
    GitBash,
    Wsl,
}

impl BashRuntime {
    pub const ALL: [Self; 2] = [Self::GitBash, Self::Wsl];

    pub const fn label(self) -> &'static str {
        match self {
            Self::GitBash => "Git Bash",
            Self::Wsl => "WSL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Facet)]
#[facet(opaque)]
pub struct BashScript {
    pub path: PathBuf,
    pub folder: PathBuf,
}

impl BashScript {
    pub fn from_path(path: &Path, folder: Option<&Path>) -> Option<Self> {
        if !path.is_absolute() || !is_bash_script(path) {
            return None;
        }
        Some(Self {
            path: path.to_owned(),
            folder: folder
                .filter(|folder| folder.is_absolute())
                .or_else(|| path.parent())?
                .to_owned(),
        })
    }
}

pub fn is_bash_script(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sh"))
}

/// How a [`SystemOp`] went. Opaque to facet: it never leaves the core.
#[derive(Clone, Debug, PartialEq, Eq, Facet)]
#[facet(opaque)]
pub struct SystemDone(pub Result<(), String>);

impl Operation for SystemOp {
    type Output = SystemDone;
}

/// Change the open history: count opens, forget them, or clear it all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenHistoryOp {
    Record(Vec<String>),
    Forget(Vec<String>),
    /// Items renamed or moved, `(from, to)`: their records and those of
    /// everything below them follow.
    Rename(Vec<(String, String)>),
    Clear,
}

impl Operation for OpenHistoryOp {
    type Output = ();
}

/// Ask the user for an application, with the platform's own picker.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PickApp {
    pub title: String,
}

impl Operation for PickApp {
    type Output = PickFolderOutput;
}

impl Tab {
    fn script_folder(&self) -> Option<PathBuf> {
        if self.trash || self.results.is_some() || self.scope.is_some() {
            return None;
        }
        self.location()?.as_local().map(PathBuf::from)
    }

    pub(super) fn selected_bash_script(&self) -> Option<BashScript> {
        if !cfg!(windows) || self.trash || self.selection.len() != 1 {
            return None;
        }
        let row = self.selection.rows().next()?;
        let entry = *self.order.get(row)? as usize;
        if self.listing.meta(entry).entry_type != EntryType::File {
            return None;
        }
        BashScript::from_path(&self.row_path(row)?, self.script_folder().as_deref())
    }

    fn file_open_op(&self, paths: Vec<String>) -> SystemOp {
        if cfg!(windows) && !self.trash && paths.iter().any(|path| is_bash_script(Path::new(path)))
        {
            SystemOp::OpenFromTab {
                paths,
                folder: self.script_folder(),
            }
        } else {
            SystemOp::Open(paths)
        }
    }

    /// The selected rows' paths, or the cursor's when nothing is selected,
    /// each with whether it is a folder to browse.
    fn chosen(&self) -> Vec<(String, bool)> {
        self.chosen_rows()
            .into_iter()
            .filter_map(|row| {
                let entry = *self.order.get(row)? as usize;
                let folder = self.listing.meta(entry).entry_type == EntryType::Directory;
                let path = self.row_path(row)?.to_string_lossy().into_owned();
                Some((path, folder))
            })
            .collect()
    }

    /// The selected rows, or the cursor's when nothing is selected.
    fn chosen_rows(&self) -> Vec<usize> {
        if self.selection.is_empty() {
            self.selection.cursor().into_iter().collect()
        } else {
            self.selection.rows().collect()
        }
    }

    /// The chosen paths, or the tab's folder when none is chosen. Nothing
    /// where the tab shows no folder of this machine: other programs can't
    /// be handed what is inside an archive.
    fn chosen_or_folder(&self) -> Vec<String> {
        if !self.is_local() {
            return Vec::new();
        }
        let chosen: Vec<String> = self.chosen().into_iter().map(|(path, _)| path).collect();
        if chosen.is_empty() {
            self.path.clone().into_iter().collect()
        } else {
            chosen
        }
    }
}

impl DirFleet {
    pub(super) fn system(op: SystemOp) -> Command<Effect, Event> {
        Command::request_from_shell(op).then_send(|done| Event::SystemDone { done })
    }

    /// Runs a file-opening `SystemOp`, recording `paths` in open history
    /// only after the launch succeeds.
    pub(super) fn system_opening(
        model: &Model,
        op: SystemOp,
        paths: Vec<String>,
    ) -> Command<Effect, Event> {
        if !model.settings.track_open_history || paths.is_empty() {
            return Self::system(op);
        }
        Command::request_from_shell(op).then_send(move |done| Event::OpenDone { paths, done })
    }

    /// Opens the row: a folder is browsed into, anything else (packages
    /// too) opens in its app.
    pub(super) fn open_row(model: &Model, tab: u32, row: u32) -> Command<Effect, Event> {
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get(&id)) else {
            return Command::done();
        };
        match state.opening(row as usize, model.settings.browse_archives) {
            None => Command::done(),
            Some(Opening::Browse(path)) => Command::event(Event::Navigate { tab, path }),
            Some(Opening::Open(path)) => {
                Self::system_opening(model, state.file_open_op(vec![path.clone()]), vec![path])
            }
            Some(Opening::OpenElsewhere(location)) => Self::open_elsewhere(location),
        }
    }

    /// Opens the selection: one folder is browsed into, several open in new
    /// tabs; files open in their apps.
    pub(super) fn open_selection(model: &Model, tab: u32) -> Command<Effect, Event> {
        let Some(id) = tab_id(tab) else {
            return Command::done();
        };
        let Some(state) = model.tabs.get(&id) else {
            return Command::done();
        };
        let (mut folders, mut files, mut elsewhere) = (Vec::new(), Vec::new(), Vec::new());
        for row in state.chosen_rows() {
            match state.opening(row, model.settings.browse_archives) {
                Some(Opening::Browse(path)) => folders.push((path, true)),
                Some(Opening::Open(path)) => files.push(path),
                Some(Opening::OpenElsewhere(location)) => elsewhere.push(location),
                None => {}
            }
        }
        let open_files = if files.is_empty() {
            Command::done()
        } else {
            Self::system_opening(model, state.file_open_op(files.clone()), files)
        };
        let open_files = open_files.and(Command::all(
            elsewhere.into_iter().map(Self::open_elsewhere),
        ));
        let browse = match folders.as_slice() {
            [] => Command::done(),
            [(path, _)] => Command::event(Event::Navigate {
                tab,
                path: path.clone(),
            }),
            several => {
                let Some(window) = model.window_of(id).map(|index| model.windows[index].id) else {
                    return open_files;
                };
                Command::all(several.iter().map(|(path, _)| {
                    Command::event(Event::NewTab {
                        window: window.number(),
                        path: Some(path.clone()),
                    })
                }))
            }
        };
        open_files.and(browse)
    }

    /// Runs an open-history operation in order on the shell's worker and
    /// reorders affected tabs once it finishes (no disk re-read or re-scan).
    pub(super) fn history(op: OpenHistoryOp) -> Command<Effect, Event> {
        let affected = match &op {
            OpenHistoryOp::Record(paths) | OpenHistoryOp::Forget(paths) => Some(paths.clone()),
            OpenHistoryOp::Rename(pairs) => Some(
                pairs
                    .iter()
                    .flat_map(|(from, to)| [from.clone(), to.clone()])
                    .collect(),
            ),
            OpenHistoryOp::Clear => None,
        };
        Command::request_from_shell(op).then_send(move |()| Event::HistoryChanged { affected })
    }

    /// Counts the opens when the settings say to.
    fn record_opens(model: &Model, paths: Vec<String>) -> Command<Effect, Event> {
        if !model.settings.track_open_history || paths.is_empty() {
            return Command::done();
        }
        Self::history(OpenHistoryOp::Record(paths))
    }

    /// Reorders loaded tabs affected by an open-history mutation without
    /// flashing a loading spinner or re-running folder reads/scans.
    fn reorder_for_history(model: &Model, affected: Option<&[String]>) -> Command<Effect, Event> {
        let norm = |path: &str| {
            let p = path.strip_prefix(r"\\?\").unwrap_or(path);
            let p = if cfg!(target_os = "macos") {
                ["/var", "/tmp", "/etc"]
                    .iter()
                    .find_map(|linked| {
                        p.strip_prefix("/private").filter(|rest| {
                            rest.strip_prefix(linked)
                                .is_some_and(|after| after.is_empty() || after.starts_with('/'))
                        })
                    })
                    .unwrap_or(p)
            } else {
                p
            };
            if cfg!(windows) {
                p.to_lowercase()
            } else {
                p.to_owned()
            }
        };
        let affected_keys: Option<Vec<String>> =
            affected.map(|paths| paths.iter().map(|p| norm(p)).collect());
        let parent_keys: Option<Vec<String>> = affected.map(|paths| {
            paths
                .iter()
                .filter_map(|p| Path::new(p).parent())
                .map(|parent| norm(&parent.to_string_lossy()))
                .collect()
        });
        let commands: Vec<_> = model
            .tabs
            .iter()
            .filter(|(_, tab)| {
                if tab.generation == 0 || tab.trash || tab.listing.is_empty() || tab.reading {
                    return false;
                }
                let (Some(keys), Some(parents)) = (&affected_keys, &parent_keys) else {
                    return true;
                };
                tab.listing.dirs().iter().any(|dir| {
                    let dir_key = norm(dir.as_ref());
                    let dir_path = Path::new(&dir_key);
                    parents.iter().any(|parent| parent == &dir_key)
                        || keys
                            .iter()
                            .any(|key| dir_path.starts_with(Path::new(key)))
                })
            })
            .map(|(id, tab)| {
                let tab_num = id.number();
                Command::request_from_shell(super::OrderListing {
                    listing: std::sync::Arc::clone(&tab.listing),
                    view: tab.list_view(),
                })
                .then_send(move |output| Event::Ordered {
                    tab: tab_num,
                    output,
                })
            })
            .collect();
        Command::all(commands)
    }

    /// The events that hand things to the system.
    pub(super) fn system_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        if let Event::Materialized { location, output } = event {
            return Self::materialized(model, location, output);
        }
        let state = |tab: u32| tab_id(tab).and_then(|id| model.tabs.get(&id));
        match event {
            Event::RunBash { script, runtime } => {
                Self::system(SystemOp::RunBash { script, runtime })
            }
            Event::RevealSelection { tab } => state(tab)
                .map(Tab::chosen_or_folder)
                .filter(|paths| !paths.is_empty())
                .map_or_else(Command::done, |paths| Self::system(SystemOp::Reveal(paths))),
            Event::GetInfo { tab } => state(tab)
                .map(Tab::chosen_or_folder)
                .filter(|paths| !paths.is_empty())
                .map_or_else(Command::done, |paths| {
                    Self::system(SystemOp::GetInfo(paths))
                }),
            Event::CopyPaths { tab } => state(tab)
                .map(Tab::chosen_or_folder)
                .filter(|paths| !paths.is_empty())
                .map_or_else(Command::done, |paths| {
                    Self::system(SystemOp::CopyText(paths.join("\n")))
                }),
            Event::OpenInTerminal { tab } => state(tab)
                .filter(|state| state.is_local())
                .and_then(|state| state.path.clone())
                .map_or_else(Command::done, |folder| {
                    let app = model.settings.terminal.clone();
                    Self::system(SystemOp::Terminal { folder, app })
                }),
            Event::ShowPackageContents { tab } => {
                let package = state(tab).and_then(|state| {
                    let row = state.selection.cursor()?;
                    let entry = *state.order.get(row)? as usize;
                    (state.listing.meta(entry).entry_type == EntryType::Package)
                        .then(|| state.row_path(row))
                        .flatten()
                });
                package.map_or_else(Command::done, |path| {
                    Command::event(Event::Navigate {
                        tab,
                        path: path.to_string_lossy().into_owned(),
                    })
                })
            }
            Event::OpenWith { tab } => {
                let paths: Vec<String> = state(tab)
                    .map(|state| state.chosen().into_iter().map(|(path, _)| path).collect())
                    .unwrap_or_default();
                if paths.is_empty() {
                    return Command::done();
                }
                Command::request_from_shell(PickApp {
                    title: "Open with".into(),
                })
                .then_send(move |output| Event::AppPicked { paths, output })
            }
            Event::AppPicked {
                paths,
                output: PickFolderOutput::Picked(app),
            } => Self::system_opening(
                model,
                SystemOp::OpenWith {
                    app,
                    paths: paths.clone(),
                },
                paths,
            ),
            Event::RevealPath { path } => Self::system(SystemOp::Reveal(vec![path])),
            Event::OpenInFileManager { path } => Self::system(SystemOp::OpenFolder(path)),
            Event::OpenTerminalAt { path } => Self::system(SystemOp::Terminal {
                folder: path,
                app: model.settings.terminal.clone(),
            }),
            Event::CopyPath { path } => Self::system(SystemOp::CopyText(path)),
            Event::OpenPrivacySettings => Self::system(SystemOp::OpenPrivacySettings),
            Event::ForgetOpened { tab } => {
                let paths: Vec<String> = state(tab)
                    .map(|state| state.chosen().into_iter().map(|(path, _)| path).collect())
                    .unwrap_or_default();
                if paths.is_empty() {
                    return Command::done();
                }
                Self::history(OpenHistoryOp::Forget(paths))
            }
            Event::ClearOpenHistory => Self::history(OpenHistoryOp::Clear),
            Event::OpenDone {
                paths,
                done: SystemDone(Ok(())),
            } => Self::record_opens(model, paths),
            Event::OpenDone {
                done: SystemDone(Err(error)),
                ..
            } => Self::toast(model, ToastKind::Error, error),
            Event::HistoryChanged { affected } => {
                Self::reorder_for_history(model, affected.as_deref())
            }
            Event::SystemDone {
                done: SystemDone(Err(error)),
            } => Self::toast(model, ToastKind::Error, error),
            _ => Command::done(),
        }
    }
}
