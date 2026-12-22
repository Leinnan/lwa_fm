use crate::app::dock::{TabId, WindowId};
use crate::app::{DataSource, dock::CurrentPath};
use crossbeam::queue::SegQueue;
use std::sync::Arc;
use std::{borrow::Cow, fmt::Display, path::PathBuf, str::FromStr};

/// Where the context keeps its waiting actions.
fn queue_id() -> egui::Id {
    egui::Id::unique("dirfleet_commands")
}

/// Where the context keeps the window being drawn or handling a command.
fn window_id() -> egui::Id {
    egui::Id::unique("dirfleet_command_window")
}

/// The actions waiting for the app in `ctx`.
fn queue(ctx: &egui::Context) -> Arc<CommandQueue> {
    ctx.data_mut(|data| Arc::clone(data.get_temp_mut_or_default::<Arc<CommandQueue>>(queue_id())))
}

/// Runs `f` with commands scheduled meanwhile marked as coming from `window`.
pub fn in_window<R>(ctx: &egui::Context, window: WindowId, f: impl FnOnce() -> R) -> R {
    let previous = ctx.data_mut(|data| {
        let previous = data.get_temp::<WindowId>(window_id());
        data.insert_temp(window_id(), window);
        previous
    });
    let result = f();
    ctx.data_mut(|data| {
        if let Some(previous) = previous {
            data.insert_temp(window_id(), previous);
        } else {
            data.remove::<WindowId>(window_id());
        }
    });
    result
}

/// Leaves `action` for the app to do once this frame's drawing is done,
/// as coming from the window being drawn.
fn push(ctx: &egui::Context, action: ActionToPerform) {
    let window = ctx.data(|data| data.get_temp::<WindowId>(window_id()));
    queue(ctx).0.push(Queued { window, action });
}

/// The next action waiting in `ctx`, without its window, for tests.
#[cfg(test)]
pub fn pop(ctx: &egui::Context) -> Option<ActionToPerform> {
    queue(ctx).0.pop().map(|queued| queued.action)
}

/// The next action waiting in `ctx`, with the window it came from.
pub fn pop_queued(ctx: &egui::Context) -> Option<Queued> {
    queue(ctx).0.pop()
}

/// An action and the window it came from: `None` when it was scheduled
/// outside any window's drawing, and names its tab.
#[derive(Debug)]
pub struct Queued {
    pub window: Option<WindowId>,
    pub action: ActionToPerform,
}

/// Actions waiting for the app. Each remembers the window that scheduled
/// it, so "the active tab" means that window's active tab.
#[derive(Debug, Default)]
struct CommandQueue(SegQueue<Queued>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ModalWindow {
    // NewDirectory,
    Settings,
    Commands,
    Rename,
    Shortcuts,
    ConfirmDelete,
    /// Items were dropped onto a folder: move or copy them?
    ConfirmDrop,
    Conflict,
    ChooseFolder,
    EditSavedSearch,
    BatchRename,
    ConfirmEject,
    /// A plugin action's form.
    PluginForm,
    /// A plugin action's options and results.
    PluginResults,
    /// Choose which overview frame is a video's thumbnail.
    SelectThumbnail,
    /// Select the rows a name pattern matches (the core's dialog).
    SelectPattern,
    /// Make an archive of the selection (the core's dialog).
    Compress,
    /// The password a locked archive asks for.
    ArchivePassword,
    /// Connect to a server (the core's dialog).
    Connect,
    /// Is a server's key the right one?
    HostKey,
    /// A tag's name and colour (the core's editor).
    TagEditor,
}
impl Display for ModalWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Settings => write!(f, "Settings"),
            Self::Commands => write!(f, "Commands"),
            Self::Rename => write!(f, "Rename"),
            Self::Shortcuts => write!(f, "Keyboard shortcuts"),
            Self::ConfirmDelete => write!(f, "Delete permanently"),
            Self::ConfirmDrop => write!(f, "Move or copy"),
            Self::Conflict => write!(f, "Replace or skip"),
            Self::ConfirmEject => write!(f, "Eject drive"),
            Self::PluginForm => write!(f, "Plugin"),
            Self::PluginResults => write!(f, "Plugin results"),
            Self::ChooseFolder => write!(f, "Choose folder"),
            Self::EditSavedSearch => write!(f, "Saved search"),
            Self::BatchRename => write!(f, "Rename items"),
            Self::SelectThumbnail => write!(f, "Select thumbnail"),
            Self::SelectPattern => write!(f, "Select by pattern"),
            Self::Compress => write!(f, "Compress"),
            Self::ArchivePassword => write!(f, "Archive password"),
            Self::Connect => write!(f, "Connect to server"),
            Self::HostKey => write!(f, "Server key"),
            Self::TagEditor => write!(f, "Tag"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TabAction {
    /// Change the current working path to the specified path.
    ChangePaths(CurrentPath),
    /// Request a refresh of the currently displayed files.
    RequestFilesRefresh,
    /// Force a full refresh: invalidates sled cache and re-reads from filesystem.
    ForceRefresh,
    /// `SearchInFavorites`
    SearchInFavorites(bool),
    /// Passive path sync from core (e.g., search scope changed) — updates
    /// egui's path & breadcrumbs without bouncing `Event::Refresh` back.
    SyncPathFromCore(CurrentPath),
}

impl TabAction {
    pub fn schedule_tab(self, ctx: &egui::Context, tab_id: TabId) {
        push(
            ctx,
            ActionToPerform::TabAction(TabTarget::TabWithId(tab_id), self),
        );
    }
    pub fn schedule_active_tab(self, ctx: &egui::Context) {
        push(ctx, ActionToPerform::TabAction(TabTarget::ActiveTab, self));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TabTarget {
    #[default]
    ActiveTab,
    AllTabs,
    TabWithId(TabId),
}
impl Display for TabTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ActiveTab => write!(f, "ActiveTab"),
            Self::AllTabs => write!(f, "AllTabs"),
            Self::TabWithId(id) => write!(f, "TabWithId({id})"),
        }
    }
}

/// Enum representing actions that can be performed within the application.
#[derive(Debug, Clone)]
pub enum ActionToPerform {
    ToggleSidebar,
    ToggleInspector,
    TabAction(TabTarget, TabAction),
    /// Open a new tab with the specified path as the root.
    NewTab(PathBuf),
    /// Open a new window showing the specified folder.
    NewWindow(PathBuf),
    /// Show the Recycle Bin, in the active tab or a new one.
    OpenTrash {
        new_tab: bool,
    },
    /// Ask before emptying the Recycle Bin.
    ConfirmEmptyTrash,
    /// Put the selected Recycle Bin rows back where they came from.
    RestoreTrashSelection,

    /// Toggles the modal window.
    ToggleModalWindow(ModalWindow),
    /// Closes the active modal window.
    CloseActiveModalWindow,

    /// Shows the Path Edit
    ToggleTopEdit,

    /// Add to favorites
    AddToFavorites(Cow<'static, str>),
    /// Remove from favorites
    RemoveFromFavorites(Cow<'static, str>),
    /// Search filter changed
    ViewSettingsChanged(DataSource),
    /// Run an app-wide command, the same one its keyboard shortcut runs.
    RunCommand(crate::app::keymap::Command),
    /// Progress or completion reported by the file operation worker.
    /// Stop the file operation with this id.
    CancelFileOp(u64),
    /// Send this event to the shared core (from drawing code, which has no
    /// hold of it).
    CoreEvent(Box<dirfleet_core::app::Event>),
    /// Copy (or move) items into a folder, asking about name conflicts.
    Transfer {
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        moving: bool,
    },
    /// Items dragged onto a folder: like `Transfer`, but asks first when
    /// the setting says so, since a drag can end over the wrong folder.
    DropTransfer {
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        moving: bool,
    },
    /// Items dragged onto the Recycle Bin.
    DropToTrash(Vec<PathBuf>),
    /// Open the rename dialog for an item.
    BeginRename(PathBuf),
    /// Paste the clipboard's files into a folder.
    PasteInto(PathBuf),
    /// Ask for a destination folder, then copy or move the items there.
    ChooseTransferTarget {
        srcs: Vec<PathBuf>,
        moving: bool,
    },
    /// Open a saved search's folders with its query.
    RunSavedSearch {
        id: u64,
        target: crate::app::saved_searches::RunTarget,
    },
    EditSavedSearch(u64),
    DuplicateSavedSearch(u64),
    DeleteSavedSearch(u64),
    MoveSavedSearch {
        id: u64,
        to: usize,
    },
    /// Run a plugin action in the active tab (its form, or the action
    /// itself), asking first when it says to.
    RunPluginAction(dirfleet_core::app::PluginActionView),
    /// Open the dialog choosing a video's thumbnail from its overview frames.
    SelectThumbnail(Box<crate::data::files::DirEntry>),
    /// Go back to the default thumbnail of a video.
    ResetThumbnail(PathBuf),
    /// Show Explorer's own context menu for these items, all in one folder.
    #[cfg(windows)]
    ShowSystemContextMenu(Vec<PathBuf>),
}

impl ActionToPerform {
    pub fn schedule(self, ctx: &egui::Context) {
        push(ctx, self);
    }
}

/// Says `text` through the core, from code that has no `App` at hand.
pub fn show_toast(ctx: &egui::Context, kind: dirfleet_core::app::ToastKind, text: String) {
    ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::ShowToast {
        kind,
        text,
    }))
    .schedule(ctx);
}

impl From<&ActionToPerform> for Cow<'static, str> {
    fn from(val: &ActionToPerform) -> Self {
        match val {
            ActionToPerform::ToggleSidebar => Cow::Borrowed("Toggle sidebar"),
            ActionToPerform::ToggleInspector => Cow::Borrowed("Toggle inspector"),
            ActionToPerform::TabAction(_, action) => match action {
                TabAction::ChangePaths(_) => Cow::Borrowed("Open"),
                TabAction::RequestFilesRefresh => Cow::Borrowed("Refresh"),
                TabAction::ForceRefresh => Cow::Borrowed("Force refresh"),
                TabAction::SearchInFavorites(favorites) => {
                    if *favorites {
                        Cow::Borrowed("Search in favorites")
                    } else {
                        Cow::Borrowed("Search")
                    }
                }
                TabAction::SyncPathFromCore(_) => Cow::Borrowed("Sync path"),
            },
            ActionToPerform::AddToFavorites(_) => Cow::Borrowed("Add to favorites"),
            ActionToPerform::RemoveFromFavorites(_) => Cow::Borrowed("Remove from favorites"),
            ActionToPerform::NewTab(_) => Cow::Borrowed("Open in new tab"),
            ActionToPerform::NewWindow(_) => Cow::Borrowed("Open in new window"),
            ActionToPerform::OpenTrash { .. } | ActionToPerform::DropToTrash(_) => {
                Cow::Borrowed(crate::fileops::trash_bin::LABEL)
            }
            ActionToPerform::ConfirmEmptyTrash => Cow::Borrowed("Empty the Recycle Bin"),
            ActionToPerform::RestoreTrashSelection => Cow::Borrowed("Restore"),
            ActionToPerform::ToggleModalWindow(modal_window) => {
                Cow::Owned(format!("Toggle {modal_window}"))
            }
            ActionToPerform::CloseActiveModalWindow => Cow::Borrowed("Close popup"),
            ActionToPerform::ToggleTopEdit => Cow::Borrowed("Toggle path edit"),
            ActionToPerform::ViewSettingsChanged(data_source) => {
                if data_source == &DataSource::Local {
                    Cow::Borrowed("Local view settings changed")
                } else {
                    Cow::Borrowed("Global view settings changed")
                }
            }
            ActionToPerform::RunCommand(command) => Cow::Borrowed(command.label()),
            ActionToPerform::CancelFileOp(_) => Cow::Borrowed("Cancel file operation"),
            ActionToPerform::CoreEvent(_) => Cow::Borrowed("Core event"),
            ActionToPerform::Transfer { moving, .. }
            | ActionToPerform::DropTransfer { moving, .. } => {
                Cow::Borrowed(if *moving { "Move" } else { "Copy" })
            }
            ActionToPerform::BeginRename(_) => Cow::Borrowed("Rename"),
            ActionToPerform::PasteInto(_) => Cow::Borrowed("Paste into folder"),
            ActionToPerform::RunSavedSearch { .. } => Cow::Borrowed("Run saved search"),
            ActionToPerform::EditSavedSearch(_) => Cow::Borrowed("Edit saved search"),
            ActionToPerform::DuplicateSavedSearch(_) => Cow::Borrowed("Duplicate saved search"),
            ActionToPerform::DeleteSavedSearch(_) => Cow::Borrowed("Delete saved search"),
            ActionToPerform::MoveSavedSearch { .. } => Cow::Borrowed("Move saved search"),
            ActionToPerform::ChooseTransferTarget { moving, .. } => {
                Cow::Borrowed(if *moving { "Move to…" } else { "Copy to…" })
            }
            ActionToPerform::RunPluginAction(action) => Cow::Owned(action.title.clone()),
            ActionToPerform::SelectThumbnail(_) => Cow::Borrowed("Select thumbnail…"),
            ActionToPerform::ResetThumbnail(_) => Cow::Borrowed("Reset thumbnail"),
            #[cfg(windows)]
            ActionToPerform::ShowSystemContextMenu(_) => Cow::Borrowed("Windows context menu"),
        }
    }
}

impl ActionToPerform {
    /// Creates a new `ActionToPerform` from a string path and a boolean indicating whether to open in a new tab.
    pub fn path_from_str(path: impl AsRef<str>, new_tab: bool) -> Option<Self> {
        PathBuf::from_str(path.as_ref()).map_or(None, |path| {
            if new_tab {
                Some(Self::NewTab(path))
            } else {
                Some(Self::TabAction(
                    TabTarget::ActiveTab,
                    TabAction::ChangePaths(crate::app::dock::existing_dir(path)),
                ))
            }
        })
    }
}
