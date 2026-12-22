//! The Crux app: events in, model updates and effects out, and the view
//! model every shell draws.
//!
//! So far: windows, each holding tabs that list a folder, open subfolders, go
//! back and refresh when the folder changes, kept between launches. Events
//! name their window or tab by number, so no shell needs a notion of "the
//! current one".

mod access;
mod archives;
mod batch;
mod checksums;
mod compare;
mod effect;
mod event;
mod files;
mod finder;
pub mod format;
mod inspector;
mod keymap;
pub mod layout;
mod legacy;
mod media_info;
mod navigation;
pub mod ops;
mod palette;
mod panes;
mod pathbar;
mod picker;
mod plugin_forms;
mod plugin_jobs;
mod plugin_results;
mod plugin_views;
mod plugins;
mod remote;
mod results;
mod saved;
mod selection;
mod settings;
mod sidebar;
mod sizes;
mod system;
mod tags;
mod thumbnails;
mod toasts;
mod trash;
mod undo;
mod view_model;
mod workspace;

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::sync::Arc;

use crux_core::command::AbortHandle;
use crux_core::render::render;
use crux_core::{App, Command};

use crate::columns::{Column, ListColumns};
pub use crate::fileops::ArchiveFormat;
use crate::history::{History, Place};
use crate::ids::{IdAllocator, TabId, WindowId};
use crate::listing::group::GroupSpan;
use crate::listing::{EntryType, Listing, is_shown};
use crate::location::Location;
use crate::plugins::CallContext;
use crate::search::Search;
use crate::{DisplayType, GroupBy, Sort};
pub use access::{
    AccessView, DiskAccess, DiskAccessCheck, DiskAccessPrompt, QuitApp, TerminalCheck,
};
pub use archives::{
    CompressView, FormatChoice, LocationView, Materialize, Materialized, PasswordView, Secret,
    SetArchivePassword, Unreadable, is_archive_name,
};
pub use batch::{
    BATCH_PREVIEW, BatchCase, BatchFields, BatchItem, BatchRenameView, BatchScope, BatchSource,
    BatchSources, LocalOffsets,
};
pub use checksums::{
    Algorithm, ChecksumRow, ChecksumVerdict, ChecksumsView, HashFile, HashUpdate, ReadSidecar,
    StopHash,
};
pub use compare::{
    CompareFolders, ComparePair, CompareUpdate, CompareView, Difference, Differences, Recompare,
    SAME_TIME, StopCompare, SyncAsk, SyncCount,
};
pub use effect::Effect;
use egui_mev_core::selection::Selection;
pub use event::Event;
pub use files::{
    ActivityState, ActivityView, CancelFileOp, ClipboardChanges, ClipboardDone, ClipboardOp,
    ConflictChoice, ConflictView, Conflicts, FileOpUpdate, FindConflicts, OperationState,
    OperationView, PauseFileOp, RenameView, RunFileOp, SharedOperations, ShellOperation,
    TransferTarget,
};
pub use finder::{
    ChipView, Clock, Delay, FilterChoice, FilterGroup, MatchLine, RecentSearchView, SearchHelpRow,
    SearchScope, SearchView, SearchWalk, SharedChips, SharedSearch, StopWalk, TextRange,
    WIDER_DEPTH, WalkUpdate,
};
pub use inspector::{InspectorView, ItemInfo, KindCount, SelectionSummary, SizeInfo};
pub use keymap::{KeyView, KeymapView, ShortcutConflictView};
pub use layout::{FlatLayout, FlatPane, FlatSplit, NodeRef, Side};
use layout::{Node, Pane};
pub use legacy::{Imported, LegacySection, LegacyState, PanelLayout};
pub use media_info::{MediaInfo, ProbeMedia};
pub use ops::{
    FolderView, ListDir, ListDirOutput, ListView, LoadState, LoadedState, OpenWindow, OrderListing,
    Ordered, PersistedState, PersistedWindow, PickFolder, PickFolderOutput, QuickLook,
    STATE_VERSION, SaveState, Unwatch, Watch, WatchEvent, WindowFrame,
};
pub use palette::{CommandId, CommandView, PaletteItem, PaletteTarget, PaletteView};
pub use panes::{OtherPane, SelectPatternView};
pub use pathbar::{
    Anchor, ChildDirs, ChildDirsOutput, ChildrenView, CrumbView, GoToMatch, GoToView, crumbs,
};
pub use picker::{
    ChosenFrame, PickerFrame, PickerFrameView, PickerGapView, PickerTiming, ThumbnailChoice,
    ThumbnailChoiceOp, ThumbnailChoices, ThumbnailPickerView, VideoLength, VideoTiming,
};
pub use plugin_forms::{
    FormFieldKind, FormFieldView, FormOptionView, FormPathMode, FormPathView, PluginFormView,
};
pub use plugin_jobs::{FinishedPluginJobView, PluginJobView};
pub use plugin_results::{
    KeptResultsView, PluginResultsView, ResultsColumnView, ResultsMenuItemView, ResultsRowView,
};
pub use plugin_views::{BarSegmentView, PluginBarView, PluginSectionRow, PluginSectionView};
pub use plugins::{
    ActivatedPlugins, BrokenPluginView, CheckActivation, LoadPlugins, PluginActionView,
    PluginControl, PluginFolderChanged, PluginMessages, PluginNotice, PluginShortcutSetting,
    PluginShortcutView, PluginView, PluginsFound, PluginsView, WatchPlugins,
};
pub use remote::{
    Connect, ConnectFields, ConnectOutput, ConnectView, Connection, Disconnect, ForgetSecret,
    HostKeyView, SchemeChoice,
};
pub use results::{
    DuplicateSets, DuplicatesUpdate, FindDuplicates, Keep, ResultsView, SETS_HEADED, ScanProgress,
    StillThere, StopDuplicates,
};
pub use saved::{SavedBadge, SavedSearchView, SharedSavedSearch};
pub use selection::RowRange;
pub use settings::{Appearance, IconSize, IconSizeChoice, QueueMode, Settings};
pub use sidebar::{
    Bookmark, DriveList, DriveStatusView, Eject, EjectConfirmView, EjectDone, SidebarIcon,
    SidebarItem, SidebarSection, SidebarSectionView, UserFolders, WatchDrives,
};
pub use sizes::{FolderSize, StopFolderSize};
pub use system::{
    BashRuntime, BashScript, OpenHistoryOp, PickApp, SystemDone, SystemOp, is_bash_script,
};
pub use tags::{
    ListTagged, TagColor, TagDef, TagDraftView, TagOp, TagPlaceView, TagView, Tagged, TaggedListing,
};
pub use thumbnails::{
    ForgetThumbnails, LIST_EDGE, MediaNotice, MediaNotices, PREVIEW_EDGE, PreviewState,
    SpriteSheet, Thumbnail, ThumbnailKey, ThumbnailOutcome, grid_edge_for,
};
pub use toasts::{ToastKind, ToastView};
pub use trash::{ListTrash, TRASH_VIEW, TrashDone, TrashInfo, TrashOp};
pub use view_model::{
    ColumnChoice, ColumnView, GroupChoice, GroupView, NavView, PaneView, RowView, SharedListing,
    SortChoice, TabTitle, TabViewModel, ViewModel, WindowView,
};
pub use workspace::{AdoptedTab, TabTarget};

/// Rows sent beyond the visible ones, so small scrolls need no new view.
pub const OVERSCAN: u32 = 20;
/// Rows assumed visible before a shell reports its viewport.
pub const DEFAULT_VISIBLE_ROWS: u32 = 60;
/// The rows a tab's view sends: the visible ones and as many again before
/// and after (at least [`OVERSCAN`]), moving half a screen at a time, so
/// scrolling needs a new view only every half screen, and rows reach the
/// shell before they scroll into sight.
fn row_window(first_row: u32, visible_rows: u32, total_rows: u32) -> (u32, u32) {
    let visible = if visible_rows == 0 {
        DEFAULT_VISIBLE_ROWS
    } else {
        visible_rows
    };
    let step = (visible / 2).max(OVERSCAN / 2);
    let overscan = visible.max(OVERSCAN);
    // Both ends follow the first row rounded down to a step, so the window
    // holds still while the first row stays within that step.
    let base = first_row / step * step;
    let start = base.saturating_sub(overscan).min(total_rows);
    let end = base
        .saturating_add(step)
        .saturating_add(visible)
        .saturating_add(overscan)
        .min(total_rows);
    (start, end)
}

/// The warning when a folder can't be watched for changes, as egui's.
const LIVE_UPDATES_UNAVAILABLE: &str = "Live updates unavailable";

#[derive(Default)]
pub struct Model {
    /// In the order they were opened.
    windows: Vec<Window>,
    tabs: BTreeMap<TabId, Tab>,
    window_ids: IdAllocator,
    tab_ids: IdAllocator,
    /// Bumped on every navigation in any tab; results of older ones are dropped.
    generation: u64,
    persistence: Persistence,
    /// Each folder's own view, by path; shared with Rust shells' views.
    folder_views: Arc<BTreeMap<String, FolderView>>,
    /// The view of folders without their own.
    default_view: FolderView,
    columns: ListColumns,
    /// Folders of the last closed tabs, newest last.
    closed: Vec<String>,
    sidebar: sidebar::Sidebar,
    files: files::Files,
    toasts: toasts::Toasts,
    inspector_shown: bool,
    settings: Settings,
    saved: crate::search::saved::SavedSearches,
    /// The palette's text, while it is open.
    palette: Option<String>,
    /// Folder sizes asked for, by the inspector or for lists.
    sizes: sizes::Sizes,
    /// What is known of pictures, videos and sounds.
    media: media_info::MediaInfos,
    checksums: checksums::Checksums,
    archives: archives::Archives,
    remote: remote::Remote,
    thumbnails: thumbnails::Thumbnails,
    access: access::Access,
    plugins: plugins::Plugins,
    /// The thumbnail picker, while open, and how many were opened.
    picker: Option<picker::Picker>,
    picker_sessions: u64,
    /// Unix seconds, from the shell's clock; 0 until it first ticks, when
    /// dates show exactly rather than as "3 days ago".
    now: u64,
    /// The user's home folder, where tabs go when their drive leaves.
    home: String,
    /// The pattern rows were last selected by, offered again.
    last_pattern: String,
    /// The shortcuts the user gave commands.
    keymap: keymap::Keymap,
    /// The tags, and which item has which.
    tags: tags::Tags,
    /// The egui app's side panels.
    panels: PanelLayout,
    /// The parts of the egui app's old state already brought in.
    imported: Imported,
    /// Old state that came before the saved state was loaded.
    pending_legacy: Option<LegacyState>,
    /// Recent search queries, newest first, kept between launches.
    recent_searches: Vec<ops::PersistedRecentSearch>,
}

impl Model {
    fn view_for(&self, path: &str) -> FolderView {
        self.folder_views
            .get(path)
            .copied()
            .unwrap_or(self.default_view)
    }
}

/// Saving starts once the saved state is loaded, so an empty start never
/// overwrites it, and stops when the app quits, so closing its windows on
/// the way out doesn't forget them.
#[derive(Default)]
struct Persistence {
    loaded: bool,
    quitting: bool,
    /// The state last sent to be saved.
    saved: Option<PersistedState>,
}

struct Window {
    id: WindowId,
    layout: Node,
    /// The tab keyboard commands go to: always a pane's shown tab.
    focused: TabId,
    /// The Mac's native tab group, kept to restore the grouping.
    group: Option<u32>,
    /// Where the window is on screen, as the shell last said.
    frame: Option<WindowFrame>,
}

#[derive(Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent flags of a tab's state"
)]
struct Tab {
    path: Option<String>,
    history: History,
    /// Shows the Trash rather than a folder (`path` is then `None`).
    trash: bool,
    /// Shows what a scan found rather than a folder (`path` is then `None`).
    results: Option<results::Results>,
    /// Where to be once the folder is listed, when Back or Forward got here.
    returning_to: Option<Place>,
    /// A row the shell should scroll to, and a count that changes each time.
    scroll_to: Option<u32>,
    /// `scroll_to` is the row to put at the top (Back, Forward), not one to
    /// bring into view.
    scroll_top: bool,
    scroll_count: u32,
    listing: Arc<Listing>,
    /// `(times opened, last opened)` per entry of `listing`, when known.
    opened: Arc<Vec<(u32, u32)>>,
    /// The entries shown, as indices into `listing`, in display order.
    order: Vec<u32>,
    /// The groups `order` is in, when the view groups its entries.
    groups: Vec<GroupSpan>,
    view: FolderView,
    /// Rows selected, as positions in `order`.
    selection: selection::Tracked,
    /// The generation of the tab's latest navigation.
    generation: u64,
    loading: bool,
    error: Option<String>,
    first_row: u32,
    visible_rows: u32,
    /// The folder's watch: its id and the handle stopping its stream.
    watch: Option<(u64, AbortHandle)>,
    /// The watch of the folders a search walks, while they are other than
    /// the tab's folder alone: its id, its stopping handle and what it
    /// watches.
    search_watch: Option<(u64, AbortHandle, finder::WatchedFolders)>,
    /// A search walk's folders changed while it ran: walk again once it
    /// has ended.
    rewalk: bool,
    /// The search, while the tab's search is open.
    search: Option<Search>,
    /// `search` while it has a query, shared with the listings made for it.
    filter: Option<Arc<Search>>,
    /// The search as last recorded in history.
    committed: Option<Search>,
    /// The options of the search that closed last, for the next one.
    closed_search: Option<Search>,
    /// Counts keystrokes; a pause in typing records only the latest.
    typed: u64,
    /// What the listing was read from.
    read: Option<finder::ReadKey>,
    /// A running walk through subfolders: its id and the handle stopping it.
    walk: Option<(u64, AbortHandle)>,
    /// The folder as the last walk named it, for the Folder column.
    walk_root: Option<String>,
    /// The matching line of each entry of the listing, while file contents
    /// are searched.
    matched: Arc<Vec<finder::MatchLine>>,
    /// How many files' contents the walk has read.
    scanned: u64,
    /// The folders searched instead of the tab's own (the favorites).
    scope: Option<Vec<String>>,
    /// Whether `scope` was chosen as Favorites (vs custom folders).
    scope_is_favorites: bool,
    /// Single-folder search depth remembered while in multi-folder scope.
    folder_depth: Option<usize>,
    /// The last search walk was stopped by the user before completing.
    walk_stopped: bool,
    renaming: Option<files::Renaming>,
    /// Items an operation made, selected once the listing has them.
    select_after: Vec<std::path::PathBuf>,
    /// Rename the first of `select_after` too (New folder).
    rename_after: bool,
    /// What was typed to select by name, until a pause clears it.
    type_prefix: String,
    type_count: u64,
    /// A crumb's subfolders, once read: the crumb's path and their names.
    children: Option<(String, Vec<String>)>,
    goto: Option<pathbar::GoTo>,
    /// The pattern of the Select by Pattern dialog, while it is open.
    select_pattern: Option<String>,
    /// The grid tile the pointer is on.
    hover: thumbnails::Hover,
    /// The folder couldn't be read for lack of permission.
    denied: bool,
    /// The batch rename dialog, while it is open.
    batch: Option<batch::BatchRename>,
    /// The Compress dialog, while it is open.
    compress: Option<archives::Compress>,
    /// The folder is being read: a listing was asked for and hasn't come.
    reading: bool,
    /// The watcher started, or a change came, while the folder was being
    /// read: read it once more when that listing has come.
    refresh_when_listed: bool,
    /// The next read of the folder may be answered by a listing kept from
    /// an earlier one: set for a folder just gone to (read again once its
    /// watcher runs) and for a change its watcher reported (already in the
    /// kept listing). Any other read is from the disk.
    cached_read: bool,
}

impl Tab {
    /// Shows the tab's listing in `order`, as sorted for the tab's view: put
    /// into the view's groups, with ages counted from `now`.
    fn set_order(&mut self, mut order: Vec<u32>, now: u64) {
        self.groups = match &mut self.results {
            // What a scan found is kept set by set, whatever the view groups by.
            Some(results) if results.arranges() => results.arrange(&self.listing, &mut order),
            _ => crate::listing::group::arrange(
                &self.listing,
                &mut order,
                self.view.group,
                self.view.sort,
                now,
            ),
        };
        self.order = order;
    }

    /// Drops what the tab showed, for a new place read with `generation`.
    fn reset_for(&mut self, generation: u64) {
        self.generation = generation;
        self.listing = Arc::default();
        self.order = Vec::new();
        self.groups = Vec::new();
        *self.selection = Selection::default();
        self.loading = true;
        self.error = None;
        self.first_row = 0;
        self.renaming = None;
        self.reading = false;
        self.refresh_when_listed = false;
        self.rewalk = false;
        self.walk_stopped = false;
    }

    fn title(&self) -> String {
        if self.trash {
            crate::current_path::TRASH_LABEL.to_owned()
        } else if let Some(title) = self.results_title() {
            title
        } else {
            title_of(self.path.as_deref().unwrap_or_default())
        }
    }

    /// Listed, and sorted by when items were last opened (or times opened,
    /// which breaks ties by recency) or filtered by it.
    fn shows_by_opening(&self) -> bool {
        self.generation != 0
            && (matches!(self.view.sort, Sort::Accessed | Sort::MostOpened)
                || self.search.as_ref().is_some_and(|search| {
                    search
                        .effective_chips()
                        .iter()
                        .any(|chip| matches!(chip, crate::search::Chip::Opened(_)))
                }))
    }

    /// The key the tab's view is kept under: its folder, the Trash's, or
    /// the one every tab of results shares.
    fn view_key(&self) -> Option<String> {
        if self.trash {
            Some(trash::TRASH_VIEW.to_owned())
        } else if let Some(results) = &self.results {
            Some(results.view_key().to_owned())
        } else {
            self.path.clone()
        }
    }

    /// Stops watching and reading, for a tab that closes.
    fn stop_reading(&mut self) -> Command<Effect, Event> {
        self.stop_watching()
            .and(self.stop_walk())
            .and(self.stop_scan())
    }

    /// Stops watching the folder, telling the handler too (crux #622).
    fn stop_watching(&mut self) -> Command<Effect, Event> {
        let search = self.stop_watching_search();
        match self.watch.take() {
            Some((id, handle)) => {
                handle.abort();
                search.and(Command::notify_shell(Unwatch { id }).into())
            }
            None => search,
        }
    }

    /// Stops watching the folders of the tab's search.
    fn stop_watching_search(&mut self) -> Command<Effect, Event> {
        match self.search_watch.take() {
            Some((id, handle, _)) => {
                handle.abort();
                Command::notify_shell(Unwatch { id }).into()
            }
            None => Command::done(),
        }
    }
}

fn tab_id(number: u32) -> Option<TabId> {
    NonZeroU32::new(number).map(TabId::new)
}

fn window_id(number: u32) -> Option<WindowId> {
    NonZeroU32::new(number).map(WindowId::new)
}

fn title_of(path: &str) -> String {
    Location::parse(path).title()
}

/// Formats `dir` relative to the longest matching Favorite folder as
/// `"★ Name / sub"`, falling back to the full directory path when none match.
fn friendly_scoped_dir(dir: &str, favorites: &[Bookmark]) -> String {
    let dir_norm = dir.replace('\\', "/");
    let best = favorites
        .iter()
        .filter_map(|fav| {
            let fav_norm = fav.path.replace('\\', "/");
            let fav_norm = fav_norm.trim_end_matches('/');
            if fav_norm.is_empty() {
                return None;
            }
            let rest = dir_norm.strip_prefix(fav_norm)?;
            if rest.is_empty() || rest.starts_with('/') {
                Some((fav_norm.len(), fav.name.as_str(), rest.trim_start_matches('/')))
            } else {
                None
            }
        })
        .max_by_key(|(len, _, _)| *len);
    match best {
        Some((_, name, "")) => format!("★ {name}"),
        Some((_, name, rest)) => {
            format!("★ {name} / {}", rest.replace('/', " / "))
        }
        None => dir.to_owned(),
    }
}

#[derive(Default)]
pub struct DirFleet;

impl DirFleet {
    /// Shows `path` in the tab `id` with `search`, dropping what it showed
    /// before.
    fn go(
        model: &mut Model,
        id: TabId,
        path: String,
        search: Option<Search>,
    ) -> Command<Effect, Event> {
        Self::go_scoped(model, id, path, search, None)
    }

    /// Shows `path` (or `scope` when restoring a scoped history entry) in
    /// the tab `id` with `search`, without issuing an extra flat folder read.
    fn go_scoped(
        model: &mut Model,
        id: TabId,
        path: String,
        search: Option<Search>,
        scope: Option<Vec<String>>,
    ) -> Command<Effect, Event> {
        let view = model.view_for(&path);
        let favorites: Vec<String> = model
            .sidebar
            .favorites
            .iter()
            .map(|f| f.path.clone())
            .collect();
        let Some(tab) = model.tabs.get_mut(&id) else {
            return Command::done();
        };
        tab.view = view;
        let scope = scope.filter(|folders| !folders.is_empty());
        tab.scope_is_favorites = scope
            .as_ref()
            .is_some_and(|folders| !favorites.is_empty() && *folders == favorites);
        tab.scope = scope;
        // Arriving at the current entry (Back, Forward) records nothing.
        tab.history
            .visit(navigation::entry_scoped(&path, search.clone(), tab.scope.clone()));
        tab.committed.clone_from(&search);
        tab.set_search(search);
        model.generation += 1;
        let generation = model.generation;
        tab.reset_for(generation);
        tab.path = Some(path.clone());
        tab.trash = false;
        // Shown at once from an earlier visit; the watch started below
        // reads the folder again when it is ready.
        tab.cached_read = true;

        let stop_old = tab.stop_watching().and(tab.leave_results());
        let number = id.number();
        let watch = Command::stream_from_shell(Watch {
            id: generation,
            path,
            more: Vec::new(),
            recursive: false,
        })
        .then_send(move |event| Event::Watched {
            tab: number,
            generation,
            event,
        });
        tab.watch = Some((generation, watch.abort_handle()));

        let load = Self::load(tab, number);
        let opened = CallContext {
            dir: tab.path.clone().map(std::path::PathBuf::from),
            tab: Some(number),
            ..Default::default()
        };
        render()
            .and(stop_old)
            .and(load)
            .and(watch)
            .and(Self::emit_plugin_event(
                model,
                "folder_opened",
                &opened,
                &serde_json::Value::Null,
            ))
    }

    fn list(
        tab: u32,
        path: String,
        view: ListView,
        generation: u64,
        fresh: bool,
    ) -> Command<Effect, Event> {
        Command::request_from_shell(ListDir { path, view, fresh }).then_send(move |output| {
            Event::Listed {
                tab,
                generation,
                output,
            }
        })
    }

    fn new_window(model: &mut Model, path: Option<String>) -> Command<Effect, Event> {
        Self::open_window(model, vec![path], 0, None, None)
    }

    /// Opens a window with a tab per path. Only the visible tab, at
    /// `active`, is listed: the others only remember their folder.
    /// Opens a window with a tab per path, arranged by `layout` (positions
    /// in `paths`; one pane of every tab without it), focused on the tab at
    /// `focused`. Only each pane's shown tab is listed: the others only
    /// remember their folder until they are shown.
    fn open_window(
        model: &mut Model,
        paths: Vec<Option<String>>,
        focused: usize,
        layout: Option<&FlatLayout>,
        group: Option<u32>,
    ) -> Command<Effect, Event> {
        if paths.is_empty() {
            return Command::done();
        }
        let window = WindowId::new(model.window_ids.next_id());
        let tabs: Vec<TabId> = paths
            .into_iter()
            .map(|path| {
                let tab = TabId::new(model.tab_ids.next_id());
                model.tabs.insert(
                    tab,
                    Tab {
                        path,
                        ..Tab::default()
                    },
                );
                tab
            })
            .collect();
        let focused = tabs[focused.min(tabs.len() - 1)];
        let layout = layout
            .and_then(|layout| Node::unflatten(layout, |index| tabs.get(index as usize).copied()))
            .filter(|layout| layout.tabs().len() == tabs.len())
            .unwrap_or_else(|| {
                Node::Pane(Pane {
                    active: tabs.iter().position(|&tab| tab == focused).unwrap_or(0),
                    tabs: tabs.clone(),
                })
            });
        let mut layout = layout;
        layout.activate(focused);
        let shown = layout.shown();
        model.windows.push(Window {
            id: window,
            layout,
            focused,
            group,
            frame: None,
        });
        let open: Command<Effect, Event> = Command::notify_shell(OpenWindow {
            window: window.number(),
        })
        .into();
        let lists: Vec<_> = shown
            .into_iter()
            .map(|tab| Self::show_tab(model, tab))
            .collect();
        open.and(Command::all(lists)).and(render())
    }

    /// Lists a tab that only remembered its folder.
    fn show_tab(model: &mut Model, id: TabId) -> Command<Effect, Event> {
        let Some(path) = model
            .tabs
            .get(&id)
            .filter(|tab| tab.generation == 0)
            .and_then(|tab| tab.path.clone())
        else {
            return Command::done();
        };
        Self::go(model, id, path, None)
    }

    fn state_loaded(
        model: &mut Model,
        open: Option<String>,
        home: String,
        loaded: LoadedState,
    ) -> Command<Effect, Event> {
        model.persistence.loaded = true;
        let state = match loaded {
            LoadedState::Found(state) => state,
            LoadedState::Missing | LoadedState::Failed(_) => PersistedState::default(),
        };
        model.folder_views = Arc::new(state.folder_views);
        model.default_view = state.default_view;
        model.columns = state.columns;
        model.sidebar.favorites = state.favorites;
        model.sidebar.recent = state.recent;
        model.sidebar.collapsed = state.collapsed_sections;
        model.sidebar.order = state.section_order;
        model.inspector_shown = state.inspector_shown;
        model.settings = state.settings;
        model.saved = state.saved_searches.normalized();
        model.remote.connections = state.connections;
        model.plugins.settings = state.plugins;
        model.keymap.load(state.keymap);
        model.tags.load(state.tags);
        model.plugins.set_command_shortcuts(model.keymap.taken());
        model.panels = state.panels;
        model.imported = state.imported;
        model.recent_searches = state.recent_searches;
        let before = model.imported.len();
        let imported_windows = model
            .pending_legacy
            .take()
            .and_then(|legacy| Self::import_legacy(model, legacy));
        let imported_now = model.imported.len() != before;
        if !model.windows.is_empty() {
            // The shell opened windows of its own before the state was
            // loaded (tests do, and egui when the state is slow to come):
            // the saved ones are not opened as well.
            // What is loaded needs no save, unless old state came into it.
            if !imported_now {
                model.persistence.saved = Some(Self::persisted(model));
            }
            // Its tabs may be open already: they show the loaded views.
            let keys: BTreeSet<String> = model.tabs.values().filter_map(Tab::view_key).collect();
            let shown: Vec<_> = keys
                .iter()
                .map(|key| Self::follow_folder_view(model, key))
                .collect();
            return render().and(Command::all(shown));
        }
        if let Some(path) = open {
            return Self::new_window(model, Some(path));
        }
        let saved: Vec<_> = imported_windows
            .unwrap_or(state.windows)
            .into_iter()
            .filter(|window| !window.tabs.is_empty())
            .collect();
        if saved.is_empty() {
            return Self::new_window(model, Some(home));
        }
        if !imported_now {
            // What is on disk already; restoring it needs no save.
            model.persistence.saved = Some(PersistedState {
                windows: saved.clone(),
                ..Self::persisted(model)
            });
        }
        Self::open_saved_windows(model, saved)
    }

    /// Opens windows as they were saved, each with its frame.
    fn open_saved_windows(
        model: &mut Model,
        saved: Vec<PersistedWindow>,
    ) -> Command<Effect, Event> {
        let windows: Vec<_> = saved
            .into_iter()
            .filter(|window| !window.tabs.is_empty())
            .map(|window| {
                let paths = window.tabs.into_iter().map(Some).collect();
                let opened = Self::open_window(
                    model,
                    paths,
                    window.active as usize,
                    window.layout.as_ref(),
                    window.group,
                );
                if let Some(opened) = model.windows.last_mut() {
                    opened.frame = window.frame;
                }
                opened
            })
            .collect();
        Command::all(windows)
    }

    /// What would be saved now.
    fn persisted(model: &Model) -> PersistedState {
        let windows = model
            .windows
            .iter()
            .filter_map(|window| {
                // Tabs without a folder are not kept.
                let mut layout = window.layout.clone();
                for tab in window.layout.tabs() {
                    if model.tabs.get(&tab).and_then(|t| t.path.as_ref()).is_none() {
                        layout.remove(tab);
                    }
                }
                let kept = layout.tabs();
                if kept.is_empty() || layout.is_empty() {
                    return None;
                }
                let tabs: Vec<String> = kept
                    .iter()
                    .filter_map(|tab| model.tabs.get(tab)?.path.clone())
                    .collect();
                let position = |tab: TabId| {
                    kept.iter()
                        .position(|&t| t == tab)
                        .and_then(|index| u32::try_from(index).ok())
                        .unwrap_or_default()
                };
                let flat = layout.flatten(position);
                let single_pane = flat.splits.is_empty();
                Some(PersistedWindow {
                    active: position(window.focused),
                    // One pane needs no layout: state stays as before splits.
                    layout: (!single_pane).then_some(flat),
                    group: window.group,
                    frame: window.frame,
                    tabs,
                })
            })
            .collect();
        PersistedState {
            version: STATE_VERSION,
            windows,
            folder_views: (*model.folder_views).clone(),
            default_view: model.default_view,
            columns: model.columns.clone(),
            favorites: model.sidebar.favorites.clone(),
            recent: model.sidebar.recent.clone(),
            collapsed_sections: model.sidebar.collapsed.clone(),
            section_order: model.sidebar.order.clone(),
            inspector_shown: model.inspector_shown,
            settings: model.settings.clone(),
            saved_searches: model.saved.clone(),
            connections: model.remote.connections.clone(),
            plugins: model.plugins.settings.clone(),
            keymap: model.keymap.saved(),
            tags: Some(model.tags.saved()),
            panels: model.panels,
            imported: model.imported.clone(),
            recent_searches: model.recent_searches.clone(),
        }
    }

    /// Asks for the state to be saved when it changed since it last was.
    fn save_if_changed(model: &mut Model) -> Command<Effect, Event> {
        let persistence = &model.persistence;
        if !persistence.loaded || persistence.quitting {
            return Command::done();
        }
        let state = Self::persisted(model);
        if persistence.saved.as_ref() == Some(&state) {
            return Command::done();
        }
        model.persistence.saved = Some(state.clone());
        Command::notify_shell(SaveState { state }).into()
    }

    /// The window was closed: its tabs stop, and their folders go on the
    /// reopen list unless the app is quitting.
    fn close_window(model: &mut Model, id: WindowId) -> Command<Effect, Event> {
        let Some(position) = model.windows.iter().position(|window| window.id == id) else {
            return Command::done();
        };
        let window = model.windows.remove(position);
        let quitting = model.persistence.quitting;
        let stops: Vec<_> = window
            .layout
            .tabs()
            .iter()
            .filter_map(|tab| model.tabs.remove(tab))
            .map(|mut tab| {
                if let Some(path) = tab.path.take().filter(|_| !quitting) {
                    model.closed.push(path);
                }
                tab.stop_reading()
            })
            .collect();
        let excess = model.closed.len().saturating_sub(workspace::CLOSED_KEPT);
        model.closed.drain(..excess);
        Command::all(stops).and(render())
    }

    /// The tab `tab` when `generation` is its latest navigation.
    fn current(model: &mut Model, tab: u32, generation: u64) -> Option<&mut Tab> {
        tab_id(tab)
            .and_then(|id| model.tabs.get_mut(&id))
            .filter(|state| state.generation == generation)
    }

    fn listed(
        model: &mut Model,
        tab: u32,
        generation: u64,
        output: ListDirOutput,
    ) -> Command<Effect, Event> {
        let Some(state) = Self::current(model, tab, generation) else {
            return Command::done();
        };
        state.loading = false;
        state.reading = false;
        // What the folder contains may have changed which plugins apply.
        if let Some(path) = state.path.clone() {
            model.plugins.forget_activation(&path);
            model.plugins.views.folder_changed(&path);
        }
        if let ListDirOutput::NeedsPassword { wrong } = output {
            return Self::listing_needs_password(model, tab, wrong);
        }
        if let ListDirOutput::NeedsConnection { connection } = &output {
            return Self::listing_needs_connection(model, tab, connection);
        }
        let now = model.now;
        let Some(state) = Self::current(model, tab, generation) else {
            return Command::done();
        };
        match output {
            // Answered above.
            ListDirOutput::NeedsPassword { .. } | ListDirOutput::NeedsConnection { .. } => {}
            ListDirOutput::Listed {
                listing,
                order,
                view,
                opened,
            } => {
                state.opened = opened;
                // The folder was read again and nothing changed (the read
                // that follows a watcher starting, mostly): the rows, their
                // groups and the selection stay as they are.
                let unchanged = Arc::ptr_eq(&state.listing, &listing)
                    && state.groups.is_empty()
                    && state.view.group == GroupBy::None
                    && state.order == order;
                if !unchanged {
                    let kept = state.keep_selection();
                    state.listing = listing;
                    state.set_order(order, now);
                    state.restore_selection(&kept);
                }
                // Back or Forward: where you were.
                if let Some(place) = state.returning_to.take() {
                    state.return_to(&place);
                }
                state.select_new();
                state.error = None;
                state.denied = false;
                // The view or search changed while the folder was read.
                if view != state.list_view() {
                    return Self::reorder(state, tab).and(render());
                }
            }
            ListDirOutput::Failed(error) => {
                state.error = Some(error);
                state.denied = false;
            }
            ListDirOutput::Denied(error) => {
                state.error = Some(error);
                state.denied = true;
            }
        }
        render().and(Self::refresh_if_asked(state, tab))
    }

    /// Reads the folder once more when the watcher started, or a change
    /// came, while the read that just ended was under way: that read may
    /// have missed it. Its rows show meanwhile.
    fn refresh_if_asked(state: &mut Tab, tab: u32) -> Command<Effect, Event> {
        if std::mem::take(&mut state.refresh_when_listed) {
            Command::event(Event::Refresh { tab })
        } else {
            Command::done()
        }
    }

    fn watched(
        model: &mut Model,
        tab: u32,
        generation: u64,
        event: &WatchEvent,
    ) -> Command<Effect, Event> {
        if let Some(state) = tab_id(tab)
            .and_then(|id| model.tabs.get_mut(&id))
            .filter(|state| {
                state
                    .search_watch
                    .as_ref()
                    .is_some_and(|(id, ..)| *id == generation)
            })
        {
            return Self::search_watched(state, tab, event);
        }
        // Watches outlive re-reads for a search, so they go by their own id.
        let Some(state) = tab_id(tab)
            .and_then(|id| model.tabs.get_mut(&id))
            .filter(|state| {
                state
                    .watch
                    .as_ref()
                    .is_some_and(|(id, _)| *id == generation)
            })
        else {
            return Command::done();
        };
        match event {
            // The listing may have been read before the watcher started.
            // While it is still being read, reading again at once would
            // throw that read away and double the wait for the first rows:
            // it is read again when it has come.
            WatchEvent::Ready if state.reading => {
                state.refresh_when_listed = true;
                Command::done()
            }
            WatchEvent::Ready => Command::event(Event::Refresh { tab }),
            WatchEvent::Changed => {
                let dir = state.path.clone().unwrap_or_default();
                // During a read, reading again at once would throw that
                // read away, and changes that keep coming would keep a large
                // folder from ever showing: one more read follows it.
                let refresh = if state.reading {
                    state.refresh_when_listed = true;
                    Command::done()
                } else {
                    // The watcher put the change into the kept listing
                    // before telling of it.
                    state.cached_read = true;
                    Command::event(Event::Refresh { tab })
                };
                refresh.and(Self::emit_plugin_event(
                    model,
                    "fs_changed",
                    &CallContext::default(),
                    &serde_json::json!({ "dirs": [dir] }),
                ))
            }
            // As egui: the listing stays, only without live updates.
            WatchEvent::Failed(_) => {
                state.watch = None;
                // No watcher will read the folder again: what shows may
                // be a kept listing, so it is read now.
                let read = if state.reading {
                    state.refresh_when_listed = true;
                    Command::done()
                } else {
                    Command::event(Event::Refresh { tab })
                };
                if model
                    .toasts
                    .is_shown(ToastKind::Warning, LIVE_UPDATES_UNAVAILABLE)
                {
                    return read;
                }
                read.and(Self::toast(
                    model,
                    ToastKind::Warning,
                    LIVE_UPDATES_UNAVAILABLE,
                ))
            }
        }
    }

    /// Changes how the tab's folder is shown, in every tab showing it, and
    /// remembers it for the folder. Listings are re-ordered, not re-read.
    fn change_view(
        model: &mut Model,
        tab: u32,
        change: impl FnOnce(&mut FolderView),
    ) -> Command<Effect, Event> {
        let Some(path) = tab_id(tab)
            .and_then(|id| model.tabs.get(&id))
            .and_then(Tab::view_key)
        else {
            return Command::done();
        };
        let mut view = model.view_for(&path);
        change(&mut view);
        Arc::make_mut(&mut model.folder_views).insert(path.clone(), view);
        Self::follow_folder_view(model, &path)
    }

    /// Shows the folder `path`'s view in every tab keyed by it, ordering
    /// their listings again where that changes the order.
    fn follow_folder_view(model: &mut Model, path: &str) -> Command<Effect, Event> {
        let view = model.view_for(path);
        let Model {
            tabs, generation, ..
        } = model;
        let reorders: Vec<_> = tabs
            .iter_mut()
            .filter(|(_, state)| state.view_key().as_deref() == Some(path))
            .filter_map(|(id, state)| {
                // Groups are made of a sorted order: it is asked for again.
                let relist =
                    state.view.list_view() != view.list_view() || state.view.group != view.group;
                state.view = view;
                relist.then(|| Self::refilter(state, id.number(), generation))
            })
            .collect();
        render().and(Command::all(reorders))
    }

    /// Orders the tab's listing for its view; the tab is busy until then.
    fn reorder(state: &mut Tab, tab: u32) -> Command<Effect, Event> {
        state.loading = true;
        Command::request_from_shell(OrderListing {
            listing: Arc::clone(&state.listing),
            view: state.list_view(),
        })
        .then_send(move |output| Event::Ordered { tab, output })
    }

    /// Reads the tab's folder again; a walk starts over.
    fn refresh(model: &mut Model, tab: u32) -> Command<Effect, Event> {
        let Model {
            tabs, generation, ..
        } = model;
        let Some(state) = tab_id(tab).and_then(|id| tabs.get_mut(&id)) else {
            return Command::done();
        };
        if state.shows_folders() {
            return Self::reread(state, tab, generation);
        }
        Self::load(state, tab)
    }

    /// The events of the app-wide panels, each to its module.
    fn panel_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        match event {
            Event::DismissToast { id } => Self::dismiss_toast(model, id),
            Event::ShowToast { kind, text } => Self::toast(model, kind, text),
            Event::SetPaletteText { text } => {
                model.palette = Some(text);
                render()
            }
            Event::ClosePalette => {
                model.palette = None;
                render()
            }
            Event::RunCommand {
                command,
                window,
                tab,
            } => Self::command_event(model, command, window, tab)
                .map_or_else(Command::done, Command::event),
            Event::ChangeSettings { .. }
            | Event::RestoreDefaultSettings
            | Event::SetFolderDefaults { .. } => Self::settings_event(model, event),
            Event::EditShortcut { .. }
            | Event::SetShortcut { .. }
            | Event::ResetShortcut { .. }
            | Event::ResetAllShortcuts
            | Event::ConfirmShortcut
            | Event::CancelShortcut
            | Event::UseOtherShortcuts => Self::keymap_event(model, event),
            Event::OpenDiskAccessSettings
            | Event::DismissDiskAccess { .. }
            | Event::RestartApp
            | Event::DiskAccessChecked { .. }
            | Event::RecheckDiskAccess
            | Event::Relaunching { .. }
            | Event::TerminalChecked { .. } => Self::access_event(model, event),
            Event::ThumbnailMade { .. }
            | Event::ThumbnailDue { .. }
            | Event::ThumbnailUnreadable { .. }
            | Event::RetryPreview { .. }
            | Event::HoverRow { .. }
            | Event::HoverRested { .. }
            | Event::MediaNoticed { .. } => Self::thumbnail_event(model, event),
            Event::CalculateSize { .. } | Event::SizeCalculated { .. } => {
                Self::size_event(model, event)
            }
            Event::MediaProbed {
                path,
                revision,
                size,
                width,
                height,
                millis,
            } => Self::media_probed(
                model,
                &path,
                (revision, size),
                MediaInfo {
                    width,
                    height,
                    millis,
                },
            ),
            Event::SetInspector { shown } => {
                model.inspector_shown = shown;
                render()
            }
            _ => Command::done(),
        }
    }

    /// Forgets the typed text, unless typing went on since.
    fn typing_paused(model: &mut Model, tab: u32, typed: u64) -> Command<Effect, Event> {
        if let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id))
            && state.type_count == typed
        {
            state.type_prefix.clear();
        }
        Command::done()
    }

    /// Selects by typed name; the text is forgotten after a second's pause.
    fn type_select(model: &mut Model, tab: u32, text: &str) -> Command<Effect, Event> {
        use unicode_normalization::UnicodeNormalization;
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        let continuing = !state.type_prefix.is_empty();
        // Folded like the listing's folded names.
        state
            .type_prefix
            .extend(text.nfc().flat_map(char::to_lowercase));
        state.type_count += 1;
        let typed = state.type_count;
        let prefix = state.type_prefix.clone();
        state.type_select(&prefix, continuing);
        render().and(
            Command::request_from_shell(Delay { millis: 1000 })
                .then_send(move |()| Event::TypingPaused { tab, typed }),
        )
    }

    /// The events that select rows or act on the selection.
    fn selection_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        let tab = match &event {
            Event::Click { tab, .. }
            | Event::ContextClick { tab, .. }
            | Event::MoveCursor { tab, .. }
            | Event::SetSelection { tab, .. }
            | Event::SelectAll { tab }
            | Event::InvertSelection { tab }
            | Event::ClearSelection { tab }
            | Event::SelectGroup { tab, .. }
            | Event::OpenSelection { tab }
            | Event::QuickLook { tab }
            | Event::OpenPreviewed { tab, .. } => *tab,
            _ => return Command::done(),
        };
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        match event {
            Event::Click {
                row,
                command,
                shift,
                ..
            } => state.click(row, command, shift),
            Event::ContextClick { row, .. } => {
                if state.selection.contains(row as usize) {
                    return Command::done();
                }
                state.click(row, false, false);
            }
            Event::MoveCursor {
                row,
                command,
                shift,
                ..
            } => state.move_cursor(row, command, shift),
            Event::SetSelection { rows, .. } => state.set_selection(&rows),
            Event::SelectAll { .. } => state.selection.select_all(state.order.len()),
            Event::InvertSelection { .. } => state.selection.invert(state.order.len()),
            Event::ClearSelection { .. } => state.selection.deselect_all(),
            Event::SelectGroup { group, .. } => {
                let Some(span) = state.groups.get(group as usize) else {
                    return Command::done();
                };
                let rows = span.first as usize..(span.first + span.len) as usize;
                state.selection.set_rows(rows);
            }
            Event::OpenSelection { .. } => return Self::open_selection(model, tab),
            Event::QuickLook { .. } => {
                let (paths, index) = state.selected_paths();
                if paths.is_empty() {
                    return Command::done();
                }
                return Command::notify_shell(QuickLook {
                    tab,
                    paths,
                    index: index as u32,
                })
                .into();
            }
            // The panel steps through items on its own: open by path.
            Event::OpenPreviewed { path, .. } => {
                let row = (0..state.order.len())
                    .find(|&row| {
                        state
                            .row_path(row)
                            .is_some_and(|row| row.to_string_lossy() == path)
                    })
                    .and_then(|row| u32::try_from(row).ok());
                return row.map_or_else(Command::done, |row| {
                    Command::event(Event::OpenRow { tab, row })
                });
            }
            _ => {}
        }
        render().and(Self::selection_moved(model, tab))
    }

    /// The events that change how a folder is shown.
    fn view_event(model: &mut Model, event: &Event) -> Command<Effect, Event> {
        match *event {
            Event::SortBy { tab, sort } => Self::change_view(model, tab, |view| view.sort_by(sort)),
            Event::SetReverse { tab, reverse } => {
                Self::change_view(model, tab, |view| view.invert = reverse)
            }
            Event::SetDisplay { tab, display } => {
                Self::change_view(model, tab, |view| view.display = display)
            }
            Event::SetShowHidden { tab, show } => {
                Self::change_view(model, tab, |view| view.show_hidden = show)
            }
            Event::SetGroupBy { tab, group } => {
                Self::change_view(model, tab, |view| view.group = group)
            }
            _ => Command::done(),
        }
    }

    /// The events that choose and size the list's columns.
    fn column_event(model: &mut Model, event: &Event) -> Command<Effect, Event> {
        match *event {
            Event::ToggleColumn { column } if Column::OPTIONAL.contains(&column) => {
                model.columns.toggle(column);
            }
            // The default width is no width of its own: it follows the default.
            Event::SetColumnWidth { column, width } if width == column.default_width() as u32 => {
                model.columns.reset_width(column);
            }
            Event::SetColumnWidth { column, width } => {
                model.columns.set_width(column, width as f32);
            }
            Event::ResetColumns => model.columns = ListColumns::default(),
            _ => {}
        }
        render()
    }

    /// A new order for the tab, unless its listing was replaced meanwhile.
    fn ordered(model: &mut Model, tab: u32, output: Ordered) -> Command<Effect, Event> {
        let now = model.now;
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        if !Arc::ptr_eq(&state.listing, &output.listing) {
            return Command::done();
        }
        let kept = state.keep_selection();
        state.opened = output.opened;
        state.set_order(output.order, now);
        state.restore_selection(&kept);
        // The view or search changed again while this order was made.
        if output.view != state.list_view() {
            return Self::reorder(state, tab).and(render());
        }
        state.loading = false;
        render().and(Self::refresh_if_asked(state, tab))
    }

    /// The row at `position` of the tab.
    fn row_view(
        tab: &Tab,
        position: u32,
        model: &Model,
        highlights: Option<&crate::search::filter::Highlights>,
        show_folder: bool,
        edge: u32,
    ) -> RowView {
        let (columns, files) = (&model.columns, &model.files);
        let entry = tab.order[position as usize] as usize;
        let meta = tab.listing.meta(entry);
        let name = tab.listing.name(entry);
        let path = tab.row_path(position as usize);
        let path_text = path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let found = tab.match_line(entry);
        let cut = !files.cut_is_empty()
            && tab
                .row_op_path(position as usize)
                .is_some_and(|path| files.is_cut(&path));
        RowView {
            tags: model.row_tags(tab, position as usize),
            index: position,
            name: name.to_owned(),
            is_dir: meta.entry_type == EntryType::Directory,
            selected: tab.selection.contains(position as usize),
            cells: columns
                .shown
                .iter()
                .map(|&column| match column {
                    Column::Modified => format::when(meta.modified_at, model.now),
                    Column::Created => format::when(meta.created_at, model.now),
                    Column::Accessed => format::when(tab.last_opened(entry), model.now),
                    Column::OpenCount => match tab.opened.get(entry) {
                        Some(&(count, _)) if count > 0 => count.to_string(),
                        _ => String::new(),
                    },
                    Column::Size
                        if model.settings.folder_sizes
                            && meta.entry_type == EntryType::Directory =>
                    {
                        model.sizes.cell(&path_text)
                    }
                    Column::Dimensions => model.media.dimensions(&path_text, meta),
                    Column::Duration => model.media.duration(&path_text, meta),
                    _ => format::cell(column, name, meta),
                })
                .collect(),
            // Dates are exact until the clock ticks: no tooltip needed then.
            tooltip: if model.now == 0 {
                String::new()
            } else {
                tab.exact_dates(entry)
            },
            detail: if show_folder {
                String::new()
            } else if meta.entry_type == EntryType::File {
                format::size(meta)
            } else {
                String::new()
            },
            highlights: finder::ranges(highlights, name),
            matched: found.map(|found| found.text.clone()).unwrap_or_default(),
            matched_line: found.map_or(0, |found| found.line),
            matched_highlights: found
                .filter(|found| found.end > found.start)
                .map(|found| TextRange {
                    start: found.start,
                    end: found.end,
                })
                .into_iter()
                .collect(),
            cut,
            thumbnail_choice: path.as_ref().map_or(ThumbnailChoice::None, |path| {
                model.thumbnails.choice(&path.to_string_lossy(), meta)
            }),
            thumbnail: path.as_ref().map_or_else(String::new, |path| {
                model.thumbnails.file(&path.to_string_lossy(), edge, meta)
            }),
            animation: match &path {
                Some(path)
                    if tab.playing_row(model.settings.animate_selected_previews)
                        == Some(position as usize) =>
                {
                    model
                        .thumbnails
                        .animation(&path.to_string_lossy(), edge, meta)
                }
                _ => String::new(),
            },
            folder: if show_folder {
                let dir = tab.listing.dir(entry);
                if tab.scope.is_some() {
                    friendly_scoped_dir(dir, &model.sidebar.favorites)
                } else {
                    finder::relative_dir(dir, tab.walk_root.as_deref().or(tab.path.as_deref()))
                }
            } else {
                String::new()
            },
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "a line or two for each field of the view"
    )]
    fn tab_view(id: TabId, tab: &Tab, model: &Model) -> TabViewModel {
        let (crumbs_above, mut crumbs) = tab.crumb_views(&model.home);
        // A server's top is called what its connection is.
        for crumb in &mut crumbs {
            if let Some(name) = model.remote.top_title(&crumb.path) {
                crumb.title = name;
            }
        }
        let listing = &tab.listing;
        let total_rows = u32::try_from(tab.order.len()).unwrap_or(u32::MAX);
        let (first_row, end) = row_window(tab.first_row, tab.visible_rows, total_rows);
        let highlights = tab.highlights();
        let show_folder = tab.shows_folders();
        let edge = thumbnails::row_edge(tab, model);
        let rows = (first_row..end)
            .map(|position| {
                Self::row_view(tab, position, model, highlights.as_ref(), show_folder, edge)
            })
            .collect();
        // Counted only for an empty view, so a large folder costs nothing.
        let hidden_count = if tab.order.is_empty() && !tab.view.show_hidden {
            let hidden = (0..listing.len())
                .filter(|&index| {
                    is_shown(listing.name(index), listing.meta(index), true)
                        && !is_shown(listing.name(index), listing.meta(index), false)
                })
                .count();
            u32::try_from(hidden).unwrap_or(u32::MAX)
        } else {
            0
        };
        let path = tab.path.clone().unwrap_or_default();
        let can_go_up = Location::parse(&path).parent().is_some();
        let results = model.results_of(tab);
        TabViewModel {
            id: id.number(),
            title: model.remote.top_title(&path).unwrap_or_else(|| tab.title()),
            path,
            location: tab.location_view(),
            can_extract: tab.can_extract(),
            compress: tab.compress_view(),
            view: tab.view,
            nav: NavView {
                back: tab.history.can_go_back(),
                forward: tab.history.can_go_forward(),
                up: can_go_up,
            },
            scroll_to: tab.scroll_to,
            scroll_top: tab.scroll_top,
            scroll_count: tab.scroll_count,
            loading: tab.loading || tab.walk.is_some(),
            error: tab.error.clone(),
            denied: tab.denied,
            progress: tab.busy_text(results.as_ref()),
            total_rows,
            hidden_count,
            in_trash: tab.trash,
            batch_rename: tab.batch.as_ref().map(batch::BatchRename::view),
            folder_plugin_actions: model.plugins.folder_actions_of(tab),
            palette_plugin_actions: model.plugins.palette_actions(tab),
            plugin_bar: Self::plugin_bar_view(model, tab),
            plugin_sections: Self::plugin_sections_view(model, id.number(), tab),
            plugin_actions: model.plugins.item_actions_of(tab),
            drive_status: tab
                .path
                .as_deref()
                .and_then(|path| Self::drive_status(model, path)),
            transfer_targets: if tab.trash {
                Vec::new()
            } else {
                Self::transfer_targets(model, tab.path.as_deref())
            },
            search: tab.search_view(!model.sidebar.favorites.is_empty()),
            show_folder,
            show_match: tab.shows_matches(),
            groups: tab
                .groups
                .iter()
                .map(|span| GroupView {
                    label: span.label.clone(),
                    first_row: span.first,
                    count: span.len,
                })
                .collect(),
            results,
            renaming: tab.rename_view(),
            crumbs,
            crumbs_above,
            children: tab.children_view(),
            goto: Self::goto_view(model, tab),
            select_pattern: tab.select_pattern_view(model.now, &model.tags),
            selection_tags: model.selection_tags(tab),
            inspector: model.inspector_shown.then(|| tab.inspector_view(model)),
            saved: {
                let favs: Vec<String> = model
                    .sidebar
                    .favorites
                    .iter()
                    .map(|f| f.path.clone())
                    .collect();
                tab.saved_badge(&model.saved.searches, &favs)
            },
            selection: tab.selected_ranges(),
            selected_count: u32::try_from(tab.selection.len()).unwrap_or(u32::MAX),
            cursor: tab.selection.cursor().map(|row| row as u32),
            first_row,
            rows,
            shared: SharedListing {
                listing: Arc::clone(&tab.listing),
                order: Arc::from(tab.order.as_slice()),
            },
            scope: tab.scope.clone().unwrap_or_default(),
            query: SharedSearch(tab.search.clone()),
            bash_script: tab.selected_bash_script(),
        }
    }
}

impl App for DirFleet {
    type Event = Event;
    type Model = Model;
    type ViewModel = ViewModel;
    type Effect = Effect;

    fn update(&self, event: Event, model: &mut Model) -> Command<Effect, Event> {
        let command = Self::handle(event, model);
        command
            .and(Self::save_if_changed(model))
            .and(Self::request_thumbnails(model))
            .and(Self::request_sizes(model))
            .and(Self::request_media_info(model))
            .and(Self::request_activation(model))
            .and(Self::request_plugin_views(model))
    }

    fn view(&self, model: &Model) -> ViewModel {
        Self::view_of(model)
    }
}

impl DirFleet {
    /// Reads the saved state and starts what runs for as long as the app
    /// does: drives, media notices, plugin messages and the clock.
    fn started(model: &mut Model, open: Option<String>, home: String) -> Command<Effect, Event> {
        model.home.clone_from(&home);
        Command::request_from_shell(LoadState {
            version: STATE_VERSION,
        })
        .then_send(move |loaded| Event::StateLoaded { open, home, loaded })
        .and(Self::start_sidebar())
        .and(Self::start_media())
        .and(Self::load_thumbnail_choices())
        .and(Self::start_plugins())
        .and(Command::stream_from_shell(Clock).then_send(|now| Event::ClockTicked { now }))
    }

    /// Takes the loaded state, then starts what runs on it.
    fn state_then_start(
        model: &mut Model,
        open: Option<String>,
        home: String,
        loaded: LoadedState,
    ) -> Command<Effect, Event> {
        let command = Self::state_loaded(model, open, home, loaded);
        command.and(Self::after_state(model))
    }

    /// The shell scrolled or resized a tab's rows.
    fn viewport_changed(
        model: &mut Model,
        tab: u32,
        first_row: u32,
        rows: u32,
    ) -> Command<Effect, Event> {
        let Some(state) = tab_id(tab).and_then(|id| model.tabs.get_mut(&id)) else {
            return Command::done();
        };
        if (first_row, rows) == (state.first_row, state.visible_rows) {
            return Command::done();
        }
        let total = u32::try_from(state.order.len()).unwrap_or(u32::MAX);
        let before = row_window(state.first_row, state.visible_rows, total);
        state.first_row = first_row;
        state.visible_rows = rows;
        // Within the rows already sent: nothing new to show. The
        // thumbnails post-pass still sees the new viewport.
        if row_window(first_row, rows, total) == before {
            return Command::done();
        }
        render()
    }

    fn handle(event: Event, model: &mut Model) -> Command<Effect, Event> {
        match event {
            Event::Started { open, home } => Self::started(model, open, home),
            Event::StateLoaded { open, home, loaded } => {
                Self::state_then_start(model, open, home, loaded)
            }
            Event::ClockTicked { now } => {
                model.now = now;
                render()
            }
            Event::Quitting | Event::ImportLegacyState(_) | Event::SetPanels(_) => {
                Self::kept_state_event(model, event)
            }
            Event::NewWindow { path } => Self::new_window(model, path),
            Event::WindowClosed { window } => {
                window_id(window).map_or_else(Command::done, |id| Self::close_window(model, id))
            }
            Event::Navigate { tab, path } => Self::navigate(model, tab, path),
            Event::OpenRow { tab, row } => Self::open_row(model, tab, row),
            Event::Back { tab } => Self::back(model, tab),
            Event::Forward { tab } => Self::forward(model, tab),
            Event::Up { tab } => Self::up(model, tab),
            Event::Refresh { tab } => Self::refresh(model, tab),
            Event::OpenTrash { tab } => Self::open_trash(model, tab),
            Event::EmptyTrash
            | Event::PurgeSelection { .. }
            | Event::RestoreSelection { .. }
            | Event::TrashChanged { .. } => Self::trash_event(model, event),
            Event::OpenFolder { tab } => Command::request_from_shell(PickFolder {
                title: "Open folder".into(),
            })
            .then_send(move |output| Event::FolderPicked { tab, output }),
            Event::FolderPicked {
                tab,
                output: PickFolderOutput::Picked(path),
            } => Command::event(Event::Navigate { tab, path }),
            Event::FolderPicked {
                output: PickFolderOutput::Cancelled,
                ..
            } => Command::done(),
            Event::SortBy { .. }
            | Event::SetReverse { .. }
            | Event::SetDisplay { .. }
            | Event::SetShowHidden { .. }
            | Event::SetGroupBy { .. } => Self::view_event(model, &event),
            Event::ToggleColumn { .. } | Event::SetColumnWidth { .. } | Event::ResetColumns => {
                Self::column_event(model, &event)
            }
            Event::Ordered { tab, output } => Self::ordered(model, tab, output),
            Event::ViewportChanged {
                tab,
                first_row,
                rows,
            } => Self::viewport_changed(model, tab, first_row, rows),
            Event::Listed {
                tab,
                generation,
                output,
            } => Self::listed(model, tab, generation, output),
            Event::Watched {
                tab,
                generation,
                event,
            } => Self::watched(model, tab, generation, &event),
            // Tabs and panes, selection or search: each module has its events.
            event if event.is_selection() => Self::selection_event(model, event),
            event if event.is_search() => Self::search_event(model, event),
            event if event.is_sidebar() => Self::sidebar_event(model, event),
            Event::TypeSelect { tab, text } => Self::type_select(model, tab, &text),
            Event::TypingPaused { tab, typed } => Self::typing_paused(model, tab, typed),
            event if event.is_saved() => Self::saved_event(model, event),
            event if event.is_picker() => Self::picker_event(model, event),
            event if event.is_plugin() => Self::plugin_event(model, event),
            event if event.is_place() => Self::place_event(model, event),
            event if event.is_panel() => Self::panel_event(model, event),
            event if event.is_system() => Self::system_event(model, event),
            event if event.is_file() => Self::file_event(model, event),
            event if event.is_pathbar() => Self::pathbar_event(model, event),
            event => {
                debug_assert!(event.is_workspace(), "unrouted event: {event:?}");
                Self::workspace_event(model, event)
            }
        }
    }

    /// The events of checksums, archives, results, panes and servers: each
    /// module has its own.
    fn place_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        if event.is_checksum() {
            Self::checksum_event(model, event)
        } else if event.is_archive() {
            Self::archive_event(model, event)
        } else if event.is_results() {
            Self::scan_event(model, event)
        } else if event.is_panes() {
            Self::pane_event(model, event)
        } else if event.is_tags() {
            Self::tag_event(model, event)
        } else {
            Self::remote_event(model, event)
        }
    }

    /// Every sort, in menu order, with its label.
    fn sort_choices() -> Vec<SortChoice> {
        Sort::ALL
            .iter()
            .map(|&sort| SortChoice {
                sort,
                label: sort.label().to_owned(),
            })
            .collect()
    }

    /// One window: its panes' tabs, the focused one among them, its sidebar.
    fn window_view(model: &Model, window: &Window) -> WindowView {
        let title = |id: &TabId| {
            let tab = model.tabs.get(id)?;
            Some(TabTitle {
                id: id.number(),
                title: tab
                    .path
                    .as_deref()
                    .and_then(|path| model.remote.top_title(path))
                    .unwrap_or_else(|| tab.title()),
            })
        };
        let tab_view = |id: TabId| {
            model
                .tabs
                .get(&id)
                .map(|tab| Self::tab_view(id, tab, model))
                .unwrap_or_default()
        };
        let panes: Vec<PaneView> = window
            .layout
            .panes()
            .into_iter()
            .map(|pane| PaneView {
                tabs: pane.tabs.iter().filter_map(title).collect(),
                shown: pane.active_tab().map(tab_view).unwrap_or_default(),
            })
            .collect();
        // The focused tab is one of the panes': built once, copied.
        let focused = window.focused.number();
        let active = panes
            .iter()
            .find(|pane| pane.shown.id == focused)
            .map_or_else(|| tab_view(window.focused), |pane| pane.shown.clone());
        WindowView {
            id: window.id.number(),
            tabs: window.layout.tabs().iter().filter_map(title).collect(),
            active,
            panes,
            layout: window.layout.flatten(TabId::number),
            group: window.group,
            frame: window.frame,
            sidebar: model.sidebar.view(
                model.tabs.get(&window.focused),
                &model.settings,
                &model.saved.searches,
                &model.remote,
                &model.tags.views(),
            ),
            compare: model.compare_pair_view(window),
            other_pane: model.other_pane(window),
        }
    }

    fn view_of(model: &Model) -> ViewModel {
        let windows = model
            .windows
            .iter()
            .map(|window| Self::window_view(model, window))
            .collect();
        let columns = std::iter::once(Column::Name)
            .chain(model.columns.shown.iter().copied())
            .map(|column| ColumnView {
                column,
                title: column.title(false).to_owned(),
                width: if column == Column::Name {
                    0
                } else {
                    model.columns.width(column) as u32
                },
                right_aligned: column.right_aligned(),
                sort: column.sort(),
            })
            .collect();
        let optional_columns = Column::OPTIONAL
            .iter()
            .map(|&column| ColumnChoice {
                column,
                title: column.title(false).to_owned(),
                shown: model.columns.is_shown(column),
            })
            .collect();
        ViewModel {
            windows,
            sorts: Self::sort_choices(),
            groupings: GroupBy::ALL
                .iter()
                .map(|&group| GroupChoice {
                    group,
                    label: group.label().to_owned(),
                })
                .collect(),
            columns,
            optional_columns,
            trash: TrashInfo::here(),
            search_filters: finder::filter_groups(),
            toasts: model.toasts.views(),
            inspector_shown: model.inspector_shown,
            settings: model.settings.clone(),
            commands: palette::command_views(&model.keymap),
            palette: model.palette.as_ref().map(|text| PaletteView {
                text: text.clone(),
                items: palette::palette_items(model, text),
            }),
            saved_searches: saved::views(&model.saved.searches),
            saved_list: model
                .saved
                .searches
                .iter()
                .cloned()
                .map(SharedSavedSearch)
                .collect(),
            icon_sizes: settings::icon_size_choices(),
            folder_defaults: model.default_view,
            operations: model.files.operations(),
            shared_operations: model.files.shared(),
            panels: model.panels,
            favorites: model.sidebar.favorites.clone(),
            recent: model.sidebar.recent.clone(),
            sidebar_order: model.sidebar.order(),
            folder_views: Arc::clone(&model.folder_views),
            list_columns: model.columns.clone(),
            collapsed_sections: model.sidebar.collapsed.clone(),
            activity: model.files.activity(model.now),
            eject_confirm: Self::eject_confirm(model),
            search_help: finder::search_help(),
            recent_searches: model
                .recent_searches
                .iter()
                .map(|r| RecentSearchView {
                    query: r.query.clone(),
                    favorites: r.favorites,
                    depth: r.depth,
                })
                .collect(),
            access: model.access.view(),
            cut_count: model.files.cut_count(),
            thumbnail_picker: model.picker.as_ref().map(picker::Picker::view),
            plugins: model.plugins.view(),
            plugin_form: model.plugins.form_view(),
            plugin_jobs: model.plugins.job_views(),
            plugin_finished_jobs: model.plugins.finished.iter().cloned().collect(),
            plugin_kept_results: Self::kept_results_view(model),
            plugin_shortcuts: model.plugins.bindings().0,
            keymap: model.keymap.view(),
            tags: model.tags.views(),
            tag_draft: model.tags.draft_view(),
            plugin_results: Self::results_view(model),
            undo: model.files.undo_label(),
            redo: model.files.redo_label(),
            conflict: model.files.conflict(),
            archive_password: model.archives.password_view(),
            connect: model.remote.connect_view(),
            host_key: model.remote.host_key_view(),
        }
    }
}

#[cfg(test)]
mod tests;
