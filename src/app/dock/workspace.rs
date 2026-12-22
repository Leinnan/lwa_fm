//! The open windows, the tabs each shows, and how they are laid out.
//!
//! The shared core (`dirfleet_core`) owns which windows exist, which tabs
//! each holds and how its panes are split; this module runs it and keeps
//! each window's `egui_dock` state as a mirror of it (`mirror`). Changes
//! made through `egui_dock` itself (a drag, a close button, a click on a
//! pane) are read back from the mirror and sent to the core.
//!
//! Tab data lives in one store keyed by [`TabId`], as before; the core
//! adopts the ids egui gives its tabs. The core runs with its effect
//! handlers ([`CoreLink`]) and owns where each tab is: egui tells it of
//! every folder it opens, and follows it when the core moves a tab itself
//! (step 3 of `docs/crux-migration/workspace.md`).

use super::columns::Column;
use super::mirror::{dock_from_flat, flat_from_dock, focused_tab};
use super::{MyTabViewer, TabData, TabId, TabRequests, TabStore};
use crate::app::assets::{AssetManager, CoreMedia, CoreMediaMap};
use crate::app::core_link::CoreLink;
use dirfleet_core::CurrentPath;
use dirfleet_core::app::{
    Effect, Event, FlatLayout, SharedListing, TabTarget, TabViewModel, ViewModel,
};
use egui::Ui;
use egui_dock::{DockArea, DockState, Style};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use dirfleet_core::WindowId;

/// The egui viewport a window is drawn in.
pub fn viewport(id: WindowId) -> egui::ViewportId {
    if id == WindowId::MAIN {
        egui::ViewportId::ROOT
    } else {
        egui::ViewportId::from_hash_of(("lwa_fm_window", id.number()))
    }
}

/// One OS window: its tab layout and the panels drawn over it.
#[derive(Debug)]
pub struct Window {
    pub id: WindowId,
    /// Which pane shows which tabs, by id: a mirror of the core's layout.
    pub(in crate::app) dock_state: DockState<TabId>,
    /// The core's layout and focus the mirror was last made from or sent
    /// to; anything else in the mirror is egui's change, not yet sent.
    synced: Option<(FlatLayout, Option<TabId>)>,
    /// The sidebar is shown over the files (a narrow window).
    pub sidebar_overlay: bool,
    /// The inspector is shown over the files (a narrow window).
    pub inspector_overlay: bool,
    /// Where the window was on screen in its last frame, for drops.
    pub outer_rect: Option<egui::Rect>,
    /// The area inside the window, as of its last frame.
    pub content_rect: Option<egui::Rect>,
    /// Where a new window should open, in screen points.
    pub open_at: Option<egui::Rect>,
}

impl Window {
    fn new(id: WindowId) -> Self {
        Self {
            id,
            dock_state: DockState::new(Vec::new()),
            synced: None,
            sidebar_overlay: false,
            inspector_overlay: false,
            outer_rect: None,
            content_rect: None,
            open_at: None,
        }
    }

    pub fn tab_ids(&self) -> impl Iterator<Item = TabId> + '_ {
        self.dock_state.iter_all_tabs().map(|(_, id)| *id)
    }

    fn tab_count(&self) -> usize {
        self.dock_state.iter_all_tabs().count()
    }
}

/// Where a tab dragged out of a window was let go, in screen points.
#[derive(Debug, Clone, Copy)]
struct TearOff {
    pointer: egui::Pos2,
    /// Size for a new window there.
    size: egui::Vec2,
}

fn tab_id(number: u32) -> Option<TabId> {
    NonZeroU32::new(number).map(TabId::new)
}

/// Where the core shows `tab`, when egui can show the same place: a folder
/// on this machine or the Trash. Places inside archives and on servers come
/// with the listing (step 4 of `docs/crux-migration/workspace.md`).
fn followable(tab: &dirfleet_core::app::TabViewModel) -> Option<CurrentPath> {
    if tab.in_trash {
        return Some(CurrentPath::Trash);
    }
    // What a scan found is in no one folder.
    if tab.results.is_some() {
        return Some(CurrentPath::None);
    }
    // Several folders at once, as egui gave them (`Workspace::navigated`).
    if !tab.scope.is_empty() {
        return Some(CurrentPath::Multiple(
            tab.scope.iter().map(PathBuf::from).collect(),
        ));
    }
    let location = dirfleet_core::Location::parse(&tab.path);
    match location.kind() {
        // A place inside an archive or on a server is egui's too, written
        // as the core writes it ("archive:/a.zip!/inner", "sftp://id/dir");
        // the core lists it.
        dirfleet_core::location::LocationKind::Archive
        | dirfleet_core::location::LocationKind::Remote => {
            Some(CurrentPath::One(PathBuf::from(&tab.path)))
        }
        dirfleet_core::location::LocationKind::Local => location
            .as_local()
            .filter(|path| !path.is_empty())
            .map(|path| CurrentPath::One(PathBuf::from(path))),
    }
}

#[cfg(test)]
fn adopted(tab: &TabData) -> dirfleet_core::app::AdoptedTab {
    dirfleet_core::app::AdoptedTab {
        tab: tab.id.number(),
        path: tab.current_path.single_path().map(|path| {
            crate::helper::local_path(&path)
                .to_string_lossy()
                .into_owned()
        }),
    }
}

/// A shown tab's rows, selected ranges, cursor and scroll count, as the
/// core has them.
type ShownSelection = (
    TabId,
    SharedListing,
    Vec<dirfleet_core::app::RowRange>,
    Option<u32>,
    // How many times the core asked to scroll, and the row to put at the top.
    (u32, Option<u32>),
);

/// What the core's rows say of the entries a tab shows that egui doesn't
/// work out itself: a content search's matching line, and media facts.
#[derive(Debug, Default)]
pub struct CoreCells {
    /// File contents are searched: the list shows the Match column.
    pub show_match: bool,
    /// By index into the tab's listing.
    pub rows: std::collections::HashMap<u32, CoreRow>,
    /// The groups the core's order is in, each with its heading.
    pub groups: Vec<dirfleet_core::app::GroupView>,
    /// The tags every selected item has.
    pub selection_tags: Vec<u32>,
    /// Extract has something to take: archives are selected, or the tab
    /// is inside one.
    pub can_extract: bool,
    /// What the tab shows can be changed (not the inside of an archive).
    pub writable: bool,
    /// The listing and how many rows the core shows of it: the groups'
    /// rows are egui's while egui shows the same.
    pub listing: Arc<crate::data::files::Listing>,
    pub order_len: usize,
    /// The plugin actions the item menu offers for the selection, and the
    /// folder's for the empty area's menu.
    pub plugin_actions: Vec<dirfleet_core::app::PluginActionView>,
    pub folder_plugin_actions: Vec<dirfleet_core::app::PluginActionView>,
}

#[derive(Debug, Default, Clone)]
pub struct CoreRow {
    /// The first line of the file the content search matched, or "".
    pub matched: String,
    /// Line number of `matched` (1-based; 0 when none).
    pub matched_line: u32,
    /// Highlight byte ranges within `matched`.
    pub matched_highlights: Vec<dirfleet_core::app::TextRange>,
    /// Friendly folder label formatted by the core (e.g. `★ Work / Finance`).
    pub folder: String,
    /// "1920 × 1080", or "".
    pub dimensions: String,
    /// "3:07", or "".
    pub duration: String,
    /// The colours of the entry's tags, in the tags' order.
    pub tags: Vec<dirfleet_core::app::TagColor>,
    /// A folder's size, added up by the core, or "".
    pub size: String,
}

/// A listing the core read for a tab egui shows.
#[derive(Debug, Clone)]
pub struct CoreListing {
    /// The folder it is of.
    pub path: CurrentPath,
    pub shared: SharedListing,
    /// What a search through subfolders found so far: more follows.
    pub loading: bool,
    /// What the search is doing ("Scanning 12 folders…"), or "".
    pub progress: String,
    /// Why the core could not read the place, when it could not.
    pub error: Option<String>,
}

/// Every window and every tab. Methods without a window argument act on the
/// current window: the one being drawn, or the one a command came from.
#[derive(Debug)]
pub struct Workspace {
    tabs: TabStore,
    /// The core's windows, in its order; `windows[0]` is the main window.
    windows: Vec<Window>,
    core: CoreLink,
    /// Where the core last showed each shown tab; a change is the core
    /// moving the tab, which egui then follows.
    core_paths: std::collections::HashMap<TabId, CurrentPath>,
    /// Tabs the core moved somewhere egui has yet to follow.
    follows: Vec<(TabId, CurrentPath)>,
    /// The folders tests' tabs open once an app takes them.
    #[cfg(test)]
    test_opens: Vec<(TabId, CurrentPath)>,
    /// The listing the core last showed in each shown tab, and the folder.
    core_listings: std::collections::HashMap<TabId, (CurrentPath, SharedListing)>,
    /// Listings the core read or re-ordered that egui has yet to take.
    listings: Vec<(TabId, CoreListing)>,
    /// Each shown tab's cursor and scroll count as last mirrored, so the
    /// view scrolls when either changes.
    cursors: std::collections::HashMap<TabId, (Option<u32>, u32)>,
    /// The core's requests for a folder, waiting for the system's panel.
    folder_picks: Vec<crux_core::Request<dirfleet_core::app::PickFolder>>,
    /// The core asked the app to quit.
    quit: bool,
    /// What the core opened with other programs, which tests launch not.
    #[cfg(test)]
    pub opened: Vec<String>,
    /// What the core put on the clipboard, which tests leave alone.
    #[cfg(test)]
    pub copied: Vec<String>,
    /// Folders the core opened in a terminal, with the terminal's name.
    #[cfg(test)]
    pub terminals: Vec<(String, String)>,
    /// Folders the core opened in the system's file manager.
    #[cfg(test)]
    pub shown_folders: Vec<String>,
    /// What the core's rows add to each shown tab's entries.
    pub core_cells: std::collections::HashMap<TabId, CoreCells>,
    /// What the core made of the media files its shown tabs and inspectors
    /// show, handed to the assets each frame.
    core_media: CoreMediaMap,
    /// The rows last said to be in view of each tab, `(first, count)`.
    viewports: std::collections::HashMap<TabId, (u32, u32)>,
    current: WindowId,
    /// Closed tabs whose watchers and loads still need releasing.
    retired: Vec<TabData>,
    /// The current window's file view takes keyboard input.
    pub focused: bool,
    /// Items cut to the clipboard; drawn dimmed until pasted or replaced.
    pub cut: Arc<std::collections::HashSet<PathBuf>>,
    /// Mounted removable drives, offered as "Copy to" / "Move to" targets.
    pub removable_drives: Vec<PathBuf>,
}

impl Workspace {
    /// A main window with one tab at `path`, kept by a core that keeps
    /// nothing between runs.
    pub fn new(path: &Path) -> Self {
        let mut workspace = Self::empty(CoreLink::default());
        workspace.open_window_at(path);
        workspace
    }

    /// A main window with one pane holding these tabs, made by a test; the
    /// first is active.
    #[cfg(test)]
    pub fn from_tabs(tabs: Vec<TabData>) -> Self {
        Self::with_core(CoreLink::default(), tabs)
    }

    /// As [`Self::from_tabs`], with `core` as the core.
    #[cfg(test)]
    pub fn with_core(core: CoreLink, tabs: Vec<TabData>) -> Self {
        let mut workspace = Self::empty(core);
        workspace.adopt_window(tabs, 0);
        workspace
    }

    fn empty(core: CoreLink) -> Self {
        Self {
            tabs: TabStore::default(),
            windows: Vec::new(),
            core,
            core_paths: std::collections::HashMap::new(),
            core_listings: std::collections::HashMap::new(),
            listings: Vec::new(),
            cursors: std::collections::HashMap::new(),
            core_cells: std::collections::HashMap::new(),
            core_media: CoreMediaMap::default(),
            folder_picks: Vec::new(),
            quit: false,
            #[cfg(test)]
            opened: Vec::new(),
            #[cfg(test)]
            copied: Vec::new(),
            #[cfg(test)]
            terminals: Vec::new(),
            #[cfg(test)]
            shown_folders: Vec::new(),
            viewports: std::collections::HashMap::new(),
            follows: Vec::new(),
            #[cfg(test)]
            test_opens: Vec::new(),
            current: WindowId::MAIN,
            retired: Vec::new(),
            focused: false,
            cut: Arc::default(),
            removable_drives: Vec::new(),
        }
    }

    // ── The core ────────────────────────────────────────────────────────

    /// Sends `event` to the core and brings the mirrors up to date. Returns
    /// the window the core opened for it, if any.
    fn send(&mut self, event: Event) -> Option<WindowId> {
        self.core.send(event);
        let opened = self.take_shell_effects();
        self.sync();
        opened
    }

    /// Takes what the core asks of the shell: a window it opened (returned)
    /// and folders to pick (kept for [`Self::answer_folder_picks`]).
    fn take_shell_effects(&mut self) -> Option<WindowId> {
        let mut opened = None;
        for effect in self.core.take_shell_effects() {
            match effect {
                Effect::OpenWindow(request) => {
                    opened = NonZeroU32::new(request.operation.window).map(WindowId::new);
                }
                Effect::PickFolder(request) => self.folder_picks.push(request),
                Effect::QuitApp(_) => self.quit = true,
                #[cfg(test)]
                Effect::System(request) => match &request.operation {
                    dirfleet_core::app::SystemOp::Open(paths)
                    | dirfleet_core::app::SystemOp::OpenFromTab { paths, .. } => {
                        self.opened.extend(paths.iter().cloned());
                    }
                    dirfleet_core::app::SystemOp::Terminal { folder, app } => {
                        self.terminals.push((folder.clone(), app.clone()));
                    }
                    dirfleet_core::app::SystemOp::OpenFolder(folder) => {
                        self.shown_folders.push(folder.clone());
                    }
                    dirfleet_core::app::SystemOp::CopyText(text) => {
                        self.copied.push(text.clone());
                    }
                    _ => {}
                },
                // The shell's other requests come with the features that make them.
                _ => {}
            }
        }
        opened
    }

    /// Whether the core asked the app to quit since the last call.
    pub const fn take_quit(&mut self) -> bool {
        std::mem::replace(&mut self.quit, false)
    }

    /// Answers the core's requests for a folder with what `pick` chose (the
    /// system's folder panel in the app), given the panel's title.
    pub fn answer_folder_picks(&mut self, mut pick: impl FnMut(&str) -> Option<PathBuf>) {
        for mut request in std::mem::take(&mut self.folder_picks) {
            let output = pick(&request.operation.title).map_or(
                dirfleet_core::app::PickFolderOutput::Cancelled,
                |path| {
                    dirfleet_core::app::PickFolderOutput::Picked(
                        path.to_string_lossy().into_owned(),
                    )
                },
            );
            self.core.answer_folder(&mut request, output);
            drop(self.core.take_shell_effects());
            self.sync();
        }
    }

    const fn view(&self) -> &ViewModel {
        self.core.view()
    }

    /// Called at the start of every frame: takes what the core's handlers
    /// did since the last one.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        let rendered = self.core.begin_frame(ctx);
        // Not every request of the shell comes with a render.
        self.take_shell_effects();
        if rendered {
            self.sync();
        }
    }

    /// The core's view model as of its last render.
    pub const fn core_view(&self) -> &ViewModel {
        self.core.view()
    }

    /// How the core shows `path`: the folder's own view, or the defaults.
    pub fn folder_view(&self, path: &CurrentPath) -> dirfleet_core::app::FolderView {
        let view = self.core_view();
        let key = match path {
            CurrentPath::One(folder) => folder.to_string_lossy(),
            CurrentPath::Trash => std::borrow::Cow::Borrowed(dirfleet_core::app::TRASH_VIEW),
            CurrentPath::Multiple(_) | CurrentPath::None => return view.folder_defaults,
        };
        view.folder_views
            .get(key.as_ref())
            .copied()
            .unwrap_or(view.folder_defaults)
    }

    /// Whether `path` has a view of its own in the core.
    pub fn has_folder_view(&self, path: &std::path::Path) -> bool {
        self.core_view()
            .folder_views
            .contains_key(path.to_string_lossy().as_ref())
    }

    /// The folders opened lately, newest first, as the core keeps them.
    pub fn recent(&self) -> Vec<PathBuf> {
        self.core_view().recent.iter().map(PathBuf::from).collect()
    }

    /// Sends an event about a tab or window to the core.
    pub fn send_to_core(&mut self, event: Event) {
        self.send(event);
    }

    /// Takes the tabs the core moved to another folder since the last call,
    /// for egui to show there too.
    /// The folders tests' tabs open, for the app to go to.
    #[cfg(test)]
    pub fn take_test_opens(&mut self) -> Vec<(TabId, CurrentPath)> {
        std::mem::take(&mut self.test_opens)
    }

    pub fn take_follows(&mut self) -> Vec<(TabId, CurrentPath)> {
        std::mem::take(&mut self.follows)
    }

    /// egui showed `path` in tab `id`: the core goes there too, unless it
    /// already is.
    pub fn navigated(&mut self, id: TabId, path: &CurrentPath) {
        if self.core_paths.get(&id) == Some(path) {
            return;
        }
        // A view an earlier build kept for the folder comes in first, so
        // the folder opens with it.
        if let CurrentPath::One(folder) = path
            && !self.has_folder_view(folder)
            && let Some(old) = crate::legacy_import::folder_view(
                crate::legacy_import::saved(),
                folder,
                self.core_view().folder_defaults,
            )
        {
            self.send(Event::ImportLegacyState(Box::new(old)));
        }
        let event = match path {
            CurrentPath::One(folder) => Event::Navigate {
                tab: id.number(),
                path: crate::helper::local_path(folder)
                    .to_string_lossy()
                    .into_owned(),
            },
            CurrentPath::Trash => Event::OpenTrash { tab: id.number() },
            // Several folders at once (the favorites): read together.
            CurrentPath::Multiple(folders) => Event::SetScope {
                tab: id.number(),
                folders: folders
                    .iter()
                    .map(|folder| {
                        crate::helper::local_path(folder)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect(),
            },
            CurrentPath::None => return,
        };
        self.send(event);
    }

    /// Where the core shows `id`, when it is a place egui can show too.
    pub fn core_path(&self, id: TabId) -> Option<&CurrentPath> {
        self.core_paths.get(&id)
    }

    /// Notes where the core shows each shown tab, and queues the tabs it
    /// moved for egui to follow.
    fn note_core_paths(&mut self) {
        let shown: Vec<(TabId, CurrentPath)> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .filter_map(|tab| Some((tab_id(tab.id)?, followable(tab)?)))
            .collect();
        self.note_core_listings();
        for (id, path) in shown {
            let before = self.core_paths.insert(id, path.clone());
            // Follow when the core moved an existing tab, or when a tab the
            // core created itself (such as one restored from `state.json` on
            // startup) still has no path in egui.
            if let Some(data) = self.tabs.get(&id)
                && data.current_path != path
                && (before.is_some_and(|before| before != path)
                    || data.current_path == CurrentPath::None)
            {
                self.follows.retain(|(tab, _)| *tab != id);
                self.follows.push((id, path));
            }
        }
    }

    /// Queues the listings the core finished for its shown tabs since the
    /// last look, and those of tabs egui waits for, for egui to take.
    pub fn note_core_listings(&mut self) {
        // A search through subfolders is shown as it goes.
        let searching = |tab: &TabViewModel| {
            tab.search.as_ref().is_some_and(|s| s.searching)
                || tab.results.as_ref().is_some_and(|results| results.running)
        };
        let finished: Vec<(TabId, CoreListing)> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .filter(|tab| !tab.loading || searching(tab))
            .filter_map(|tab| {
                let listing = CoreListing {
                    path: followable(tab)?,
                    shared: tab.shared.clone(),
                    loading: tab.loading,
                    progress: if tab.loading {
                        tab.progress.clone()
                    } else {
                        String::new()
                    },
                    error: tab.error.clone(),
                };
                Some((tab_id(tab.id)?, listing))
            })
            .collect();
        for (id, listing) in finished {
            let seen = self
                .core_listings
                .get(&id)
                .is_some_and(|(path, seen)| *path == listing.path && *seen == listing.shared);
            // A tab still waiting takes the listing even when it is the one
            // before: re-sorting an empty folder changes nothing. While the
            // core still searches, only what changed is taken.
            let waiting =
                !listing.loading && self.tabs.get(&id).is_some_and(|tab| tab.load.is_loading());
            // A folder the core could not read reaches egui only when asked
            // for, as egui's own reads did.
            if (seen || listing.error.is_some()) && !waiting {
                continue;
            }
            self.core_listings
                .insert(id, (listing.path.clone(), listing.shared.clone()));
            self.listings.retain(|(tab, _)| *tab != id);
            self.listings.push((id, listing));
        }
    }

    /// Takes the listings the core finished since the last call.
    pub fn take_listings(&mut self) -> Vec<(TabId, CoreListing)> {
        std::mem::take(&mut self.listings)
    }

    /// Draws each shown tab's selection as the core has it, while egui
    /// shows the core's rows.
    pub fn follow_core_selections(&mut self) {
        self.mirror_selections();
    }

    /// Takes the core's selection into the tabs that show its rows.
    /// Puts each shown tab's search and `SearchView` as the core has them
    /// into egui's copy, which the search bar's widgets edit and send back.
    fn mirror_searches(&mut self) {
        let shown: Vec<(
            TabId,
            Option<crate::app::Search>,
            Option<dirfleet_core::app::SearchView>,
        )> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .filter_map(|tab| {
                Some((
                    tab_id(tab.id)?,
                    tab.query.0.clone(),
                    tab.search.clone(),
                ))
            })
            .collect();
        for (id, search, search_view) in shown {
            if let Some(tab) = self.tabs.get_mut(&id) {
                tab.search = search;
                tab.search_view = search_view;
            }
        }
    }

    fn mirror_selections(&mut self) {
        let shown: Vec<ShownSelection> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .filter_map(|tab| {
                Some((
                    tab_id(tab.id)?,
                    tab.shared.clone(),
                    tab.selection.clone(),
                    tab.cursor,
                    (tab.scroll_count, tab.scroll_to.filter(|_| tab.scroll_top)),
                ))
            })
            .collect();
        for (id, shared, ranges, cursor, (scrolls, top)) in shown {
            let Some(tab) = self.tabs.get_mut(&id) else {
                continue;
            };
            if tab.rows != shared {
                continue;
            }
            let mut selection = egui_mev_core::selection::Selection::default();
            selection.set_rows(
                ranges
                    .iter()
                    .flat_map(|range| range.start as usize..range.end as usize),
            );
            if let Some(row) = cursor {
                selection.set_cursor(row as usize);
            }
            // The view scrolls to the cursor when it moved, or when the core
            // says to (a name typed, items an operation made).
            let moved = self.cursors.insert(id, (cursor, scrolls)) != Some((cursor, scrolls));
            // Back and Forward put the row you saw first at the top again.
            if moved && let Some(row) = top {
                tab.view.restore_row = Some(row as usize);
            }
            selection.just_changed =
                tab.selection.just_changed || (moved && cursor.is_some() && top.is_none());
            tab.selection = selection;
        }
    }

    /// The core's view of tab `id`, while a pane shows it.
    pub fn shown_in_core(&self, id: TabId) -> Option<&TabViewModel> {
        self.core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .find(|tab| tab.id == id.number())
    }

    /// Takes what the core's rows say of each shown tab's entries.
    fn note_core_cells(&mut self) {
        let view = self.core.view();
        // Cells follow the optional columns the core shows, in their order.
        let shown: Vec<Column> = view
            .optional_columns
            .iter()
            .filter(|choice| choice.shown)
            .map(|choice| choice.column)
            .collect();
        let at = |column: Column| shown.iter().position(|&c| c == column);
        let (dimensions, duration) = (at(Column::Dimensions), at(Column::Duration));
        let size = at(Column::Size);
        let mut cells = std::collections::HashMap::new();
        let mut groupings = Vec::new();
        let media = Self::core_media_of(view);
        if media != *self.core_media {
            self.core_media = Arc::new(media);
        }
        for tab in view
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
        {
            let Some(id) = tab_id(tab.id) else {
                continue;
            };
            let cell = |row: &dirfleet_core::app::RowView, at: Option<usize>| {
                at.and_then(|at| row.cells.get(at).cloned())
                    .unwrap_or_default()
            };
            let rows = tab
                .rows
                .iter()
                .filter_map(|row| {
                    let entry = *tab.shared.order.get(row.index as usize)?;
                    Some((
                        entry,
                        CoreRow {
                            matched: row.matched.clone(),
                            matched_line: row.matched_line,
                            matched_highlights: row.matched_highlights.clone(),
                            folder: row.folder.clone(),
                            dimensions: cell(row, dimensions),
                            duration: cell(row, duration),
                            tags: row.tags.clone(),
                            size: if row.is_dir {
                                cell(row, size)
                            } else {
                                String::new()
                            },
                        },
                    ))
                })
                .collect();
            cells.insert(
                id,
                CoreCells {
                    show_match: tab.show_match,
                    rows,
                    groups: tab.groups.clone(),
                    selection_tags: tab.selection_tags.clone(),
                    can_extract: tab.can_extract,
                    writable: tab.location.caps.writable,
                    listing: Arc::clone(&tab.shared.listing),
                    order_len: tab.shared.order.len(),
                    plugin_actions: tab.plugin_actions.clone(),
                    folder_plugin_actions: tab.folder_plugin_actions.clone(),
                },
            );
            groupings.push((id, tab.view.group, tab.results.clone()));
        }
        self.core_cells = cells;
        for tab in self.tabs.values_mut() {
            tab.view.group_by = None;
        }
        for (id, group, results) in groupings {
            if let Some(tab) = self.tabs.get_mut(&id) {
                tab.view.group_by = Some(group);
                tab.results = results;
            }
        }
    }

    /// What the core made of the media files in the shown tabs' rows and
    /// in their inspectors, by path, each still with the edge it was made
    /// at.
    fn core_media_of(
        view: &dirfleet_core::app::ViewModel,
    ) -> foldhash::HashMap<PathBuf, CoreMedia> {
        use dirfleet_core::DisplayType;
        let grid_edge = dirfleet_core::app::grid_edge_for(view.settings.icon_size);
        let mut media: foldhash::HashMap<PathBuf, CoreMedia> = foldhash::HashMap::default();
        for tab in view
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
        {
            let edge = match tab.view.display {
                DisplayType::List => dirfleet_core::app::LIST_EDGE,
                DisplayType::Icons => grid_edge,
            };
            for row in &tab.rows {
                if row.thumbnail.is_empty() && row.animation.is_empty() {
                    continue;
                }
                let Some(&entry) = tab.shared.order.get(row.index as usize) else {
                    continue;
                };
                let known = media
                    .entry(tab.shared.listing.entry(entry as usize).get_path())
                    .or_default();
                CoreMedia::add(&mut known.stills, edge, &row.thumbnail);
                CoreMedia::add(&mut known.animations, edge, &row.animation);
            }
            let Some(item) = tab
                .inspector
                .as_ref()
                .and_then(|inspector| inspector.item.as_ref())
            else {
                continue;
            };
            let known = media.entry(PathBuf::from(&item.path)).or_default();
            if let dirfleet_core::app::PreviewState::Ready(file) = &item.preview {
                CoreMedia::add(&mut known.stills, dirfleet_core::app::PREVIEW_EDGE, file);
            }
            CoreMedia::add(
                &mut known.animations,
                dirfleet_core::app::PREVIEW_EDGE,
                &item.animation,
            );
            known.preview = Some(item.preview.clone());
        }
        media
    }

    /// Tells the core which rows of each shown tab are in view: it makes
    /// the thumbnails of those, and fills what only its rows have (a content
    /// search's matches, dimensions, durations, folder sizes, tags).
    pub fn sync_core_rows(&mut self) {
        let mut wanted = Vec::new();
        for id in self.core_cells.keys() {
            let (Some(tab), Some(shown)) = (self.tabs.get(id), self.shown_in_core(*id)) else {
                continue;
            };
            // Rows match the core's only while egui filters nothing more out.
            if !Arc::ptr_eq(&tab.rows.listing, &shown.shared.listing)
                || tab.rows.order.len() != shown.shared.order.len()
                || tab.view.row_pitch <= 0.0
            {
                continue;
            }
            let per_row = tab.view.columns.max(1);
            let first =
                (tab.view.scroll_y / tab.view.row_pitch).floor().max(0.0) as usize * per_row;
            let count =
                ((tab.view.viewport_height / tab.view.row_pitch).ceil() as usize + 1) * per_row;
            let viewport = (
                u32::try_from(first).unwrap_or(u32::MAX),
                u32::try_from(count).unwrap_or(u32::MAX),
            );
            if self.viewports.get(id) != Some(&viewport) {
                wanted.push((*id, viewport));
            }
        }
        for (id, (first_row, rows)) in wanted {
            self.viewports.insert(id, (first_row, rows));
            self.send(Event::ViewportChanged {
                tab: id.number(),
                first_row,
                rows,
            });
        }
    }

    /// Sends the core the events that turn tab `id`'s search into `after`,
    /// as egui's search widgets left it: options one by one, the text and
    /// chips together, recorded at once when `record` (else typing is
    /// recorded after a pause and chips being edited not at all).
    pub fn edit_search(&mut self, id: TabId, after: Option<&crate::app::Search>, record: bool) {
        let tab = id.number();
        let current = |this: &Self| this.shown_in_core(id).and_then(|view| view.query.0.clone());
        let Some(after) = after else {
            if current(self).is_some() {
                self.send(Event::CloseSearch { tab });
            }
            return;
        };
        if current(self).is_none() {
            self.send(Event::OpenSearch { tab });
        }
        let Some(before) = current(self) else {
            return;
        };
        if before.case_sensitive != after.case_sensitive {
            self.send(Event::SetSearchCase {
                tab,
                on: after.case_sensitive,
            });
        }
        if before.depth != after.depth {
            self.send(Event::SetSearchDepth {
                tab,
                depth: u32::try_from(after.depth).unwrap_or(u32::MAX),
            });
        }
        if before.skip_ignored != after.skip_ignored {
            self.send(Event::SetSearchIgnored {
                tab,
                on: after.skip_ignored,
            });
        }
        if before.invert != after.invert {
            self.send(Event::SetSearchInvert {
                tab,
                on: after.invert,
            });
        }
        if before.match_mode != after.match_mode {
            self.send(Event::SetSearchAny {
                tab,
                any: after.match_mode == crate::app::MatchMode::Any,
            });
        }
        if before.value != after.value || before.chips != after.chips || record {
            self.send(Event::EditSearchQuery {
                tab,
                text: after.value.clone(),
                chips: dirfleet_core::app::SharedChips(after.chips.clone()),
                record,
            });
        }
    }

    /// Makes each window's mirror match the core where the core changed,
    /// and retires the tabs the core no longer has.
    fn sync(&mut self) {
        // Tabs the core made itself (restored windows, a scan's results) must
        // exist before `note_core_paths` checks whether egui should follow them.
        let kept: std::collections::HashSet<TabId> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.tabs.iter().filter_map(|t| tab_id(t.id)))
            .collect();
        for &id in &kept {
            self.tabs
                .entry(id)
                .or_insert_with(|| TabData::from_core(id));
        }
        self.note_core_paths();
        self.note_core_cells();
        self.mirror_selections();
        self.mirror_searches();
        let view = self.core.view();
        let mut old = std::mem::take(&mut self.windows);
        for window in &view.windows {
            let Some(id) = NonZeroU32::new(window.id).map(WindowId::new) else {
                continue;
            };
            let mut mirror = old.iter().position(|w| w.id == id).map_or_else(
                || {
                    // A window the core opened goes where it was.
                    let mut new = Window::new(id);
                    new.open_at = window.frame.filter(|_| id != WindowId::MAIN).map(|f| {
                        egui::Rect::from_min_size(
                            egui::pos2(f.x as f32, f.y as f32),
                            egui::vec2(f.width as f32, f.height as f32),
                        )
                    });
                    new
                },
                |index| old.remove(index),
            );
            let synced = Some((window.layout.clone(), tab_id(window.active.id)));
            if mirror.synced != synced {
                if let Some(dock) = dock_from_flat(&window.layout, tab_id(window.active.id)) {
                    mirror.dock_state = dock;
                }
                mirror.synced = synced;
            }
            self.windows.push(mirror);
        }
        let gone: Vec<TabId> = self
            .tabs
            .keys()
            .copied()
            .filter(|id| !kept.contains(id))
            .collect();
        for id in gone {
            self.retire(id);
            self.core_paths.remove(&id);
            self.core_listings.remove(&id);
            self.cursors.remove(&id);
            self.core_cells.remove(&id);
            self.viewports.remove(&id);
        }
        let views: Vec<_> = self
            .tabs
            .iter()
            .map(|(&id, tab)| (id, self.folder_view(&tab.current_path)))
            .collect();
        // A view the core changed itself (one loaded, imported or new
        // defaults) shows at once.
        for (id, view) in views {
            if let Some(tab) = self.tabs.get_mut(&id)
                && tab.folder_view != view
            {
                tab.folder_view = view;
                tab.show_hidden = view.show_hidden;
                tab.display_type = view.display;
            }
        }
        self.set_current_window(self.current);
    }

    /// Sends what egui changed in the mirrors (a drag, a click on another
    /// pane or tab) to the core.
    fn pull(&mut self) {
        let mut events = Vec::new();
        for window in &mut self.windows {
            let Some(flat) = flat_from_dock(&window.dock_state) else {
                continue;
            };
            let focus = focused_tab(&window.dock_state);
            let (synced_flat, synced_focus) = window
                .synced
                .clone()
                .unwrap_or_else(|| (flat.clone(), None));
            if flat != synced_flat {
                events.push(Event::SetLayout {
                    window: window.id.number(),
                    layout: flat.clone(),
                });
            }
            if let Some(tab) = focus.filter(|&tab| Some(tab) != synced_focus) {
                events.push(Event::ActivateTab { tab: tab.number() });
            }
            if !events.is_empty() {
                // As the core will have it, so its answer rebuilds nothing.
                window.synced = Some((flat, focus.or(synced_focus)));
            }
        }
        for event in events {
            self.send(event);
        }
    }

    /// Opens a window of tabs a test made, focused on the one at `active`.
    #[cfg(test)]
    fn adopt_window(&mut self, tabs: Vec<TabData>, active: usize) -> Option<WindowId> {
        let adopted: Vec<dirfleet_core::app::AdoptedTab> = tabs.iter().map(adopted).collect();
        for mut tab in tabs {
            self.open_test_folder(&mut tab);
            self.tabs.insert(tab.id, tab);
        }
        self.send(Event::AdoptWindow {
            tabs: adopted,
            active: u32::try_from(active).unwrap_or(0),
        })
    }

    /// Adds a tab a test made to the end of the current window's focused
    /// pane.
    #[cfg(test)]
    fn adopt_tab(&mut self, mut tab: TabData) -> TabId {
        self.open_test_folder(&mut tab);
        let id = tab.id;
        let event = Event::AdoptTab {
            window: self.current.number(),
            tab: adopted(&tab),
        };
        self.tabs.insert(id, tab);
        self.send(event);
        id
    }

    /// A test's tab opens its folder as the app's tabs do, once an app
    /// takes it with [`Self::take_test_opens`].
    #[cfg(test)]
    fn open_test_folder(&mut self, tab: &mut TabData) {
        if let Some(path) = tab.opens.take() {
            self.test_opens.push((tab.id, CurrentPath::One(path)));
        }
    }

    /// The core's focused tab of window `id`.
    fn focused_in(&self, id: WindowId) -> Option<TabId> {
        self.view()
            .window(id.number())
            .and_then(|window| tab_id(window.active.id))
    }

    // ── Windows ─────────────────────────────────────────────────────────

    pub const fn current_window(&self) -> WindowId {
        self.current
    }

    /// Makes `id` the current window; an id that was closed means the main one.
    pub fn set_current_window(&mut self, id: WindowId) {
        self.current = if self.window_index(id).is_some() {
            id
        } else {
            WindowId::MAIN
        };
    }

    pub fn window_ids(&self) -> Vec<WindowId> {
        self.windows.iter().map(|window| window.id).collect()
    }

    fn window_index(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|window| window.id == id)
    }

    pub fn window(&self) -> &Window {
        let index = self.window_index(self.current).unwrap_or(0);
        &self.windows[index]
    }

    pub fn window_mut(&mut self) -> &mut Window {
        let index = self.window_index(self.current).unwrap_or(0);
        &mut self.windows[index]
    }

    pub fn window_by_id_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        let index = self.window_index(id)?;
        Some(&mut self.windows[index])
    }

    /// The window showing this tab.
    #[cfg(test)]
    pub fn window_of(&self, tab: TabId) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|window| window.dock_state.find_tab(&tab).is_some())
            .map(|window| window.id)
    }

    /// The current window's layout.
    #[cfg(test)]
    pub(in crate::app) fn dock_mut(&mut self) -> &mut DockState<TabId> {
        &mut self.window_mut().dock_state
    }

    /// Opens a window showing these tabs (taken from wherever they were).
    pub fn new_window(&mut self, tabs: Vec<TabId>, open_at: Option<egui::Rect>) -> WindowId {
        self.pull();
        let mut tabs = tabs.into_iter();
        let Some(first) = tabs.next() else {
            return self.current;
        };
        let Some(id) = self.send(Event::MoveTab {
            tab: first.number(),
            to: TabTarget::NewWindow,
        }) else {
            return self.current;
        };
        let mut moved_more = false;
        for (index, tab) in tabs.enumerate() {
            self.send(Event::MoveTab {
                tab: tab.number(),
                to: TabTarget::Beside {
                    tab: first.number(),
                    index: u32::try_from(index + 1).unwrap_or(u32::MAX),
                },
            });
            moved_more = true;
        }
        // A new window shows its first tab, as egui_dock would.
        if moved_more {
            self.send(Event::ActivateTab {
                tab: first.number(),
            });
        }
        if let Some(window) = self.window_by_id_mut(id) {
            window.open_at = open_at;
        }
        id
    }

    /// Opens a window with one tab at `path`. The core makes both, with
    /// their ids; egui's tab follows the core's.
    pub fn open_window_at(&mut self, path: &Path) -> WindowId {
        let Some(window) = self.send(Event::NewWindow {
            path: Some(path.to_string_lossy().into_owned()),
        }) else {
            return self.current;
        };
        if let Some(tab) = self.focused_in(window) {
            self.show_new_tab(tab, path);
        }
        window
    }

    /// egui's copy of a tab the core just made at `path` follows it there.
    /// Kept with this workspace, not the app's command queue: another core
    /// (a test's, or `App::default`'s) gives the same ids to its own tabs.
    fn show_new_tab(&mut self, tab: TabId, path: &Path) {
        self.follows.retain(|(id, _)| *id != tab);
        self.follows
            .push((tab, CurrentPath::One(path.to_path_buf())));
    }

    /// Moves a tab to the focused pane of another window.
    pub fn move_tab(&mut self, tab: TabId, to: WindowId) {
        self.pull();
        if !self.tabs.contains_key(&tab) {
            return;
        }
        let Some(beside) = self.focused_in(to) else {
            return;
        };
        self.send(Event::MoveTab {
            tab: tab.number(),
            to: TabTarget::Beside {
                tab: beside.number(),
                index: u32::MAX,
            },
        });
    }

    /// Closes a window and its tabs. The main window can't be closed this
    /// way; see [`Self::adopt_into_main`].
    pub fn close_window(&mut self, id: WindowId) {
        if id == WindowId::MAIN {
            return;
        }
        self.send(Event::WindowClosed {
            window: id.number(),
        });
    }

    /// The main window was asked to close while others are open: it takes
    /// over the first other window's tabs and that window closes instead,
    /// so the app keeps running. Returns false when no other window exists.
    pub fn adopt_into_main(&mut self) -> bool {
        if self.windows.len() < 2 {
            return false;
        }
        let (sidebar, inspector) = (
            self.windows[1].sidebar_overlay,
            self.windows[1].inspector_overlay,
        );
        self.pull();
        self.send(Event::CloseFirstWindow);
        self.windows[0].sidebar_overlay = sidebar;
        self.windows[0].inspector_overlay = inspector;
        true
    }

    // ── Starting and frames ─────────────────────────────────────────────

    /// The windows `core` opens as it starts: the ones it kept, or one at
    /// the folder it was started with. Waits for the first, briefly; a
    /// core that keeps nothing (or takes too long) gets one at `start`.
    pub fn started(core: CoreLink, start: &Path) -> Self {
        let mut workspace = Self::empty(core);
        let opened = workspace.core.keeps_state()
            && workspace
                .core
                .wait_for(std::time::Duration::from_secs(5), |view| {
                    !view.windows.is_empty()
                });
        workspace.take_shell_effects();
        workspace.sync();
        if !opened || workspace.windows.is_empty() {
            workspace.open_window_at(start);
        }
        workspace
    }

    /// Tells the core where window `id` is on screen, when that changed, to
    /// put it back there next time; the main window's place is eframe's.
    pub fn note_frame(&mut self, id: WindowId, outer: Option<egui::Rect>, content: egui::Rect) {
        let Some(outer) = outer.filter(|_| id != WindowId::MAIN) else {
            return;
        };
        let frame = dirfleet_core::app::WindowFrame {
            x: outer.min.x.round() as i32,
            y: outer.min.y.round() as i32,
            width: content.width().round().max(0.0) as u32,
            height: content.height().round().max(0.0) as u32,
        };
        let known = self
            .core
            .view()
            .windows
            .iter()
            .find(|window| window.id == id.number())
            .map(|window| window.frame);
        if known.is_some_and(|known| known != Some(frame)) {
            self.send(Event::WindowFramed {
                window: id.number(),
                frame,
            });
        }
    }

    // ── Tabs ────────────────────────────────────────────────────────────

    /// Has the core select `rows` of tab `id`, as a click would.
    #[cfg(test)]
    pub fn select_rows(&mut self, id: TabId, rows: impl IntoIterator<Item = usize>) {
        let rows = rows
            .into_iter()
            .filter_map(|row| u32::try_from(row).ok())
            .collect();
        self.send(Event::SetSelection {
            tab: id.number(),
            rows,
        });
    }

    /// Sends the core what the files views collected while drawing.
    pub(crate) fn send_collected_events(&mut self) {
        let events: Vec<Event> = self
            .tabs
            .values_mut()
            .flat_map(|tab| std::mem::take(&mut tab.core_events))
            .collect();
        for event in events {
            self.send(event);
        }
    }

    pub fn get_current_path(&mut self) -> Option<PathBuf> {
        let active_tab = self.get_current_tab()?;
        active_tab.current_path.single_path()
    }

    /// The active tab of the current window's focused pane.
    pub fn get_current_index(&mut self) -> Option<TabId> {
        self.pull();
        self.focused_in(self.current)
    }

    /// The active tab of the current window's focused pane.
    pub fn get_current_tab(&mut self) -> Option<&mut TabData> {
        let id = self.get_current_index()?;
        self.tabs.get_mut(&id)
    }

    pub fn has_loading(&self) -> bool {
        self.tabs.values().any(|tab| tab.load.is_loading())
    }

    #[inline]
    pub fn get_tab_by_id(&mut self, id: TabId) -> Option<&mut TabData> {
        self.tabs.get_mut(&id)
    }

    /// Ids of all tabs in every window, in layout order.
    pub fn get_tab_ids(&self) -> Vec<TabId> {
        self.windows.iter().flat_map(Window::tab_ids).collect()
    }

    pub fn tabs(&self) -> impl Iterator<Item = &TabData> {
        self.tabs.values()
    }

    /// Puts `tab` in a new pane right of everything, as if dragged there.
    #[cfg(test)]
    pub(crate) fn split_right(&mut self, tab: TabData) -> [egui_dock::NodeIndex; 2] {
        let id = self.adopt_tab(tab);
        self.send(Event::SplitTab {
            tab: id.number(),
            side: dirfleet_core::app::Side::Right,
        });
        let root = egui_dock::NodeIndex::root();
        [root.left(), root.right()]
    }

    /// Takes the tabs closed since the last call, for the app to release
    /// their watchers and cancel their loads.
    pub fn take_retired(&mut self) -> Vec<TabData> {
        std::mem::take(&mut self.retired)
    }

    /// Drops a tab no layout shows any more. The core remembers its folder
    /// for Reopen.
    fn retire(&mut self, id: TabId) {
        let Some(tab) = self.tabs.remove(&id) else {
            return;
        };
        self.retired.push(tab);
    }

    /// Opens a tab at `path` at the end of the current window's focused
    /// pane, and returns the id the core gave it.
    pub fn open_in_new_tab(&mut self, path: &Path) -> Option<TabId> {
        self.pull();
        let before = self.focused_in(self.current);
        self.send(Event::NewTab {
            window: self.current.number(),
            path: Some(path.to_string_lossy().into_owned()),
        });
        let tab = self
            .focused_in(self.current)
            .filter(|&tab| Some(tab) != before)?;
        self.show_new_tab(tab, path);
        Some(tab)
    }

    /// Draws the current window's tabs.
    pub fn ui(&mut self, ui: &mut Ui, assets: &mut AssetManager) {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!("lwa_fm::Workspace::ui");
        let mut tab_paths = self.get_tabs_paths();
        tab_paths.extend(self.removable_drives.iter().cloned());
        let Some(active_tab) = self.get_current_index() else {
            return;
        };
        let other_pane = self
            .core
            .view()
            .window(self.current.number())
            .is_some_and(|window| window.other_pane.is_some());
        assets.set_core_media(&self.core_media);
        let index = self.window_index(self.current).unwrap_or(0);
        let window = &mut self.windows[index];
        let tabs_len = window.tab_count();
        let mut my_tab_viewer = MyTabViewer {
            tabs: &mut self.tabs,
            // The main window keeps one tab; closing another's last tab
            // closes that window.
            closeable: tabs_len > 1 || window.id != WindowId::MAIN,
            has_other_tabs: tabs_len > 1,
            tab_paths,
            active_tab,
            focused: self.focused,
            assets,
            cut: Arc::clone(&self.cut),
            tab_requests: TabRequests::default(),
            show_full_paths: false,
            core_cells: &self.core_cells,
            list_columns: &self.core.view().list_columns,
            other_pane,
            tags: &self.core.view().tags,
            track_opens: self.core.view().settings.track_open_history,
        };
        ui.spacing_mut().item_spacing = [0.0, 0.0].into();
        DockArea::new(&mut window.dock_state)
            .id(egui::Id::unique(("dock_area", window.id)))
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show_add_popup(false)
            .show_add_buttons(true)
            .style(Self::get_dock_style(ui.style().as_ref(), tabs_len))
            .show_inside(ui, &mut my_tab_viewer);
        let requests = my_tab_viewer.tab_requests;
        self.apply_tab_requests(requests);
        // A thumbnail egui couldn't read is made again.
        for file in assets.take_unreadable() {
            self.send(Event::ThumbnailUnreadable { file });
        }
        let drop = ui.ctx().input(|i| {
            let origin = i.viewport().inner_rect?.min;
            Some(TearOff {
                pointer: origin + i.pointer.latest_pos()?.to_vec2(),
                size: i.content_rect().size() * 0.8,
            })
        });
        if let Some(target) = self.take_torn_off_tabs(drop) {
            ui.ctx()
                .send_viewport_cmd_to(viewport(target), egui::ViewportCommand::Focus);
        }
        self.send_collected_events();
        self.pull();
    }

    /// `egui_dock` floats a tab dragged out of the dock in a window inside
    /// this one. Such tabs go to the OS window under the pointer, or to a
    /// new OS window there. Returns the window that received them.
    fn take_torn_off_tabs(&mut self, drop: Option<TearOff>) -> Option<WindowId> {
        let index = self.window_index(self.current).unwrap_or(0);
        let dock = &mut self.windows[index].dock_state;
        let floating: Vec<egui_dock::SurfaceIndex> = dock
            .iter_surfaces_indexed()
            .filter(|(surface, _)| !surface.is_main())
            .map(|(surface, _)| surface)
            .collect();
        let mut tabs = Vec::new();
        for surface in floating.into_iter().rev() {
            if let Some(surface) = dock.remove_surface(surface) {
                tabs.extend(surface.iter_all_tabs().map(|(_, id)| *id));
            }
        }
        if tabs.is_empty() {
            return None;
        }
        // The core still has them where they were; it moves them now.
        self.windows[index].synced = None;
        let into = drop.and_then(|drop| {
            self.windows
                .iter()
                .filter(|window| window.id != self.current)
                .find(|window| window.outer_rect.is_some_and(|r| r.contains(drop.pointer)))
                .map(|window| window.id)
        });
        let target = if let Some(window) = into {
            for tab in tabs {
                self.move_tab(tab, window);
            }
            window
        } else {
            let at = drop.map(|drop| {
                egui::Rect::from_min_size(drop.pointer - egui::vec2(40.0, 15.0), drop.size)
            });
            self.new_window(tabs, at)
        };
        Some(target)
    }

    pub(super) fn apply_tab_requests(&mut self, requests: TabRequests) {
        // egui_dock already took these out of the mirror.
        for id in requests.closed {
            self.send(Event::CloseTab { tab: id.number() });
        }
        let index = self.window_index(self.current).unwrap_or(0);
        for (node, path) in requests.add {
            let dock = &self.windows[index].dock_state;
            // A new tab opens at the folder of the pane's active tab.
            let shown = dock
                .leaf(node)
                .ok()
                .and_then(|leaf| leaf.tabs().get(leaf.active.0).copied());
            let path = path.or_else(|| self.tabs.get(&shown?)?.current_path.single_path());
            let Some(path) = path else {
                continue;
            };
            // Into that pane: focus it first.
            if let Some(shown) = shown {
                self.send(Event::ActivateTab {
                    tab: shown.number(),
                });
            }
            self.open_in_new_tab(&path);
        }
        if let Some(id) = requests.duplicate {
            self.duplicate_tab(id);
        }
        if let Some(id) = requests.to_new_window {
            self.new_window(vec![id], None);
        }
        // Closing can empty a pane and reshape the tree, so every tab is
        // looked up afresh rather than by a path recorded while drawing.
        for id in requests.close {
            self.close_tab(id);
        }
        if let Some(keep) = requests.close_others {
            self.send(Event::CloseOtherTabs { tab: keep.number() });
        }
    }

    /// Closes the tab with this id. The main window keeps its last tab;
    /// another window closes along with its last tab.
    pub fn close_tab(&mut self, id: TabId) {
        self.pull();
        self.send(Event::CloseTab { tab: id.number() });
    }

    /// Reopens the window's last closed tab, as the core's command does.
    #[cfg(test)]
    pub fn reopen_closed_tab(&mut self) {
        self.pull();
        self.send(Event::ReopenClosedTab {
            window: self.current.number(),
        });
    }

    /// Sends the core what changed in tab `id`'s folder view; whether
    /// anything did.
    #[cfg(test)]
    pub fn set_folder_view(&mut self, id: TabId, view: dirfleet_core::app::FolderView) -> bool {
        let Some(old) = self.tabs.get(&id).map(|tab| tab.folder_view) else {
            return false;
        };
        let events = folder_view_events(id, old, view);
        let changed = !events.is_empty();
        for event in events {
            self.send(event);
        }
        changed
    }

    /// Opens a copy of tab `id` right after it.
    pub fn duplicate_tab(&mut self, id: TabId) {
        self.pull();
        self.send(Event::DuplicateTab { tab: id.number() });
    }

    /// Closes the focused tab of the current window.
    pub fn close_active_tab(&mut self) {
        if let Some(id) = self.get_current_index() {
            self.close_tab(id);
        }
    }

    /// Activates tab `n` (1-based) of the focused pane; 9 means the last tab.
    pub fn select_tab(&mut self, n: u8) {
        self.pull();
        self.send(Event::GoToTab {
            window: self.current.number(),
            number: n,
        });
    }

    /// Activates the next (or previous) tab in the focused pane, wrapping around.
    pub fn cycle_active_tab(&mut self, forward: bool) {
        self.pull();
        self.send(Event::CycleTab {
            window: self.current.number(),
            forward,
        });
    }

    /// Folders of the tabs in every window, in layout order.
    fn get_tabs_paths(&self) -> Vec<PathBuf> {
        self.get_tab_ids()
            .iter()
            .filter_map(|id| self.tabs.get(id)?.current_path.single_path())
            .collect()
    }

    fn get_dock_style(ui: &egui::Style, tabs_amount: usize) -> Style {
        let mut style = Style::from_egui(ui);
        style.dock_area_padding = None;
        style.tab_bar.fill_tab_bar = true;
        style.tab.tab_body.inner_margin = egui::Margin::same(0);
        style.tab.tab_body.stroke = egui::Stroke::NONE;
        style.tab.tab_body.bg_fill = ui.visuals.panel_fill;
        style.tab_bar.height = if tabs_amount > 1 {
            ui.spacing.interact_size.y.max(30.0)
        } else {
            0.0
        };
        style
    }
}

/// The events that make the core show tab `id` as `new` where it shows `old`.
pub fn folder_view_events(
    id: TabId,
    old: dirfleet_core::app::FolderView,
    new: dirfleet_core::app::FolderView,
) -> Vec<Event> {
    let tab = id.number();
    let mut events = Vec::new();
    if new.sort != old.sort {
        // Sorting by another column keeps the direction.
        events.push(Event::SortBy {
            tab,
            sort: new.sort,
        });
    }
    if new.invert != old.invert {
        events.push(Event::SetReverse {
            tab,
            reverse: new.invert,
        });
    }
    if new.display != old.display {
        events.push(Event::SetDisplay {
            tab,
            display: new.display,
        });
    }
    if new.show_hidden != old.show_hidden {
        events.push(Event::SetShowHidden {
            tab,
            show: new.show_hidden,
        });
    }
    if new.group != old.group {
        events.push(Event::SetGroupBy {
            tab,
            group: new.group,
        });
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::dock::CurrentPath;

    fn tab(folder: &str) -> TabData {
        let mut tab = TabData::from_path(Path::new(folder));
        tab.current_path = CurrentPath::One(folder.into());
        tab
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        egui_mev_test::snapshot_lock()
    }

    #[test]
    fn moving_a_window_s_last_tab_closes_that_window() {
        let _guard = lock();
        let (a, b) = (tab("src"), tab("src/app"));
        let (a_id, b_id) = (a.id, b.id);
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        let second = workspace.new_window(vec![b_id], None);
        assert_eq!(workspace.window_ids(), vec![WindowId::MAIN, second]);
        assert_eq!(workspace.window_of(b_id), Some(second));

        workspace.move_tab(b_id, WindowId::MAIN);
        assert_eq!(workspace.window_ids(), vec![WindowId::MAIN]);
        assert_eq!(workspace.get_tab_ids(), vec![a_id, b_id]);
        assert!(
            workspace.get_tab_by_id(b_id).is_some(),
            "the data moved too"
        );
    }

    #[test]
    fn closing_a_window_retires_its_tabs_only() {
        let _guard = lock();
        let (a, b, c) = (tab("src"), tab("src/app"), tab("src/data"));
        let ids = [a.id, b.id, c.id];
        let mut workspace = Workspace::from_tabs(vec![a, b, c]);
        let second = workspace.new_window(vec![ids[1], ids[2]], None);
        workspace.set_current_window(second);
        assert_eq!(workspace.get_current_index(), Some(ids[1]));

        workspace.close_window(second);
        assert_eq!(workspace.current_window(), WindowId::MAIN);
        assert_eq!(workspace.get_tab_ids(), vec![ids[0]]);
        assert_eq!(workspace.take_retired().len(), 2);
        // The core remembers both for Reopen.
        workspace.reopen_closed_tab();
        workspace.reopen_closed_tab();
        assert_eq!(workspace.get_tab_ids().len(), 3);
    }

    #[test]
    fn closing_another_window_s_last_tab_closes_the_window() {
        let _guard = lock();
        let (a, b) = (tab("src"), tab("src/app"));
        let (a_id, b_id) = (a.id, b.id);
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        let second = workspace.new_window(vec![b_id], None);
        workspace.close_tab(b_id);
        assert_eq!(workspace.window_ids(), vec![WindowId::MAIN]);
        // The main window keeps its last tab.
        workspace.close_tab(a_id);
        assert_eq!(workspace.get_tab_ids(), vec![a_id]);
        assert!(workspace.window_by_id_mut(second).is_none());
    }

    #[test]
    fn main_window_adopts_another_window_when_closed() {
        let _guard = lock();
        let (a, b) = (tab("src"), tab("src/app"));
        let (a_id, b_id) = (a.id, b.id);
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        workspace.new_window(vec![b_id], None);
        assert!(workspace.adopt_into_main());
        assert_eq!(workspace.window_ids(), vec![WindowId::MAIN]);
        assert_eq!(workspace.get_tab_ids(), vec![b_id]);
        assert!(workspace.get_tab_by_id(a_id).is_none());
        assert!(!workspace.adopt_into_main());
    }

    #[test]
    fn tabs_cycle_and_are_picked_by_number_through_the_core() {
        let _guard = lock();
        let (a, b, c) = (tab("src"), tab("src/app"), tab("src/data"));
        let ids = [a.id, b.id, c.id];
        let mut workspace = Workspace::from_tabs(vec![a, b, c]);
        workspace.select_tab(1);
        assert_eq!(workspace.get_current_index(), Some(ids[0]));
        workspace.cycle_active_tab(true);
        assert_eq!(workspace.get_current_index(), Some(ids[1]));
        workspace.cycle_active_tab(false);
        workspace.cycle_active_tab(false);
        assert_eq!(workspace.get_current_index(), Some(ids[2]), "it wraps");
        workspace.select_tab(9);
        assert_eq!(workspace.get_current_index(), Some(ids[2]), "9 is the last");
        let focused = workspace
            .core_view()
            .window(WindowId::MAIN.number())
            .map(|window| window.active.id);
        assert_eq!(focused, Some(ids[2].number()), "the core focuses it too");
    }

    #[test]
    fn tabs_are_duplicated_and_reopened_by_the_core() {
        let _guard = lock();
        let (a, b) = (tab("src"), tab("src/app"));
        let (a_id, b_id) = (a.id, b.id);
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        workspace.duplicate_tab(a_id);
        let ids = workspace.get_tab_ids();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], a_id);
        assert_eq!(ids[2], b_id, "the copy goes right after its tab");
        let copy = ids[1];
        assert_eq!(
            workspace.core_path(copy),
            Some(&CurrentPath::One("src".into()))
        );

        workspace.close_tab(b_id);
        assert_eq!(workspace.get_tab_ids(), vec![a_id, copy]);
        workspace.reopen_closed_tab();
        let ids = workspace.get_tab_ids();
        assert_eq!(ids.len(), 3);
        assert_eq!(
            workspace.core_path(ids[2]),
            Some(&CurrentPath::One("src/app".into()))
        );
    }

    /// What the core keeps of the windows (their tabs, a second window and
    /// where it was) opens them again in the next run.
    #[test]
    fn windows_come_back_from_the_core_where_they_were() {
        let _guard = lock();
        let here = std::env::current_dir().expect("cwd");
        let folder = std::env::temp_dir().join(format!("dirfleet_windows_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        let file = folder.join("state.json");

        let mut first = Workspace::started(CoreLink::new(Some(file.clone())), &here);
        assert_eq!(first.window_ids().len(), 1, "a window at home");
        first.adopt_tab(tab(&here.join("src/app").to_string_lossy()));
        first.split_right(tab(&here.join("src/plugins").to_string_lossy()));
        let data = first.adopt_tab(tab(&here.join("src/data").to_string_lossy()));
        let second = first.new_window(vec![data], None);
        first.note_frame(
            second,
            Some(egui::Rect::from_min_size(
                egui::pos2(50.0, 60.0),
                egui::vec2(800.0, 600.0),
            )),
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(780.0, 560.0)),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !std::fs::read_to_string(&file).is_ok_and(|text| text.contains("\"width\": 780")) {
            assert!(std::time::Instant::now() < deadline, "never saved");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(first);

        let mut restored = Workspace::started(CoreLink::new(Some(file.clone())), &here);
        assert_eq!(restored.window_ids().len(), 2);
        assert_eq!(restored.get_tab_ids().len(), 4);
        let main = restored.window_ids()[0];
        let panes = |workspace: &mut Workspace, id| {
            let window = workspace.window_by_id_mut(id).expect("window");
            window
                .dock_state
                .main_surface()
                .iter()
                .filter(|node| node.is_leaf())
                .count()
        };
        assert_eq!(panes(&mut restored, main), 2, "the split is kept");
        let other = restored.window_ids()[1];
        assert_eq!(
            restored.window_by_id_mut(other).expect("window").open_at,
            Some(egui::Rect::from_min_size(
                egui::pos2(50.0, 60.0),
                egui::vec2(780.0, 560.0)
            ))
        );
        assert!(restored.get_current_tab().is_some(), "a current tab");
        let follows: std::collections::HashSet<CurrentPath> = restored
            .take_follows()
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        assert!(
            follows.contains(&CurrentPath::One(here.join("src/app")))
                && follows.contains(&CurrentPath::One(here.join("src/plugins")))
                && follows.contains(&CurrentPath::One(here.join("src/data"))),
            "restored tabs must follow their saved folders, got: {follows:?}"
        );
        drop(restored);

        // A folder given at launch opens alone; the saved windows stay shut.
        let src = here.join("src");
        let core = CoreLink::starting(Some(file), None, Some(src.clone()));
        let mut given = Workspace::started(core, &here);
        assert_eq!(given.window_ids().len(), 1);
        let id = given.get_current_index().expect("a tab");
        assert_eq!(given.core_path(id), Some(&CurrentPath::One(src)));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn egui_follows_the_core_when_it_moves_a_tab() {
        let _guard = lock();
        let here = std::env::current_dir().expect("cwd");
        let folder = here.join("src/app");
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        assert_eq!(
            workspace.core_path(id),
            Some(&CurrentPath::One(folder)),
            "the core shows the folder egui adopted"
        );
        // egui going somewhere itself tells the core, and follows nothing.
        let src = here.join("src");
        workspace.get_tab_by_id(id).expect("tab").current_path = CurrentPath::One(src.clone());
        workspace.navigated(id, &CurrentPath::One(src.clone()));
        assert_eq!(workspace.core_path(id), Some(&CurrentPath::One(src)));
        assert_eq!(workspace.take_follows(), Vec::new());
        // The core going up by itself is followed.
        workspace.send_to_core(Event::Up { tab: id.number() });
        assert_eq!(workspace.take_follows(), vec![(id, CurrentPath::One(here))]);
    }

    /// Frames until the core has finished a listing of `id`.
    fn listed(workspace: &mut Workspace, id: TabId) -> SharedListing {
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            workspace.begin_frame(&ctx);
            if let Some((_, listing)) = workspace
                .take_listings()
                .into_iter()
                .rfind(|(tab, _)| *tab == id)
            {
                return listing.shared;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the core listed nothing"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn names(shared: &SharedListing) -> Vec<&str> {
        shared
            .order
            .iter()
            .map(|&index| shared.listing.name(index as usize))
            .collect()
    }

    #[test]
    fn the_core_lists_a_shown_tab_and_sorts_it_as_its_folder_view_says() {
        let _guard = lock();
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_lists_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("sub")).expect("creates");
        for name in ["b.txt", "a.txt", ".hidden"] {
            std::fs::write(folder.join(name), name).expect("writes");
        }
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        let shared = listed(&mut workspace, id);
        assert_eq!(names(&shared), ["sub", "a.txt", "b.txt"]);

        let reversed = crate::app::directory_view_settings::DirectoryViewSettings {
            invert_sort: true,
            ..Default::default()
        };
        let view = dirfleet_core::app::FolderView {
            show_hidden: true,
            ..reversed.applied_to(dirfleet_core::app::FolderView::default())
        };
        assert!(workspace.set_folder_view(id, view));
        assert_eq!(
            workspace.get_tab_by_id(id).map(|tab| tab.folder_view),
            Some(view),
            "the tab has the core's view"
        );
        let shared = listed(&mut workspace, id);
        assert_eq!(
            names(&shared),
            ["sub", ".hidden", "b.txt", "a.txt"],
            "hidden items show, folders first, the dot ignored"
        );
        assert!(!workspace.set_folder_view(id, view), "nothing to change");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn several_folders_and_a_search_s_other_folders_are_read_by_the_core() {
        use crate::app::Search;
        use dirfleet_core::search::Chip;
        let _guard = lock();
        let root =
            std::env::temp_dir().join(format!("dirfleet_core_scopes_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (here, fav, other) = (root.join("here"), root.join("fav"), root.join("other"));
        for (folder, file) in [
            (&here, "here.txt"),
            (&fav, "fav.txt"),
            (&other, "other.txt"),
        ] {
            std::fs::create_dir_all(folder).expect("creates");
            std::fs::write(folder.join(file), file).expect("writes");
        }
        let mut workspace = Workspace::from_tabs(vec![tab(&here.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        assert_eq!(names(&listed(&mut workspace, id)), ["here.txt"]);
        // Until what the core shows names every file wanted, and no other.
        let shows = |workspace: &mut Workspace, wanted: &[&str]| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                let shared = listed(workspace, id);
                let mut found = names(&shared);
                found.sort_unstable();
                if found == wanted {
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the core shows {found:?}, not {wanted:?}"
                );
            }
        };

        // The favorites, as "Search favorites" shows them.
        let favorites = CurrentPath::Multiple(vec![fav, other.clone()]);
        // As the app goes somewhere: the tab first, then the core.
        let go = |workspace: &mut Workspace, path: &CurrentPath| {
            let _ = workspace
                .get_tab_by_id(id)
                .expect("tab")
                .set_path(path.clone());
            workspace.navigated(id, path);
        };
        go(&mut workspace, &favorites);
        shows(&mut workspace, &["fav.txt", "other.txt"]);
        assert_eq!(workspace.core_path(id), Some(&favorites));
        assert!(
            workspace.take_follows().is_empty(),
            "egui went there itself: there is nothing to follow"
        );

        // Back in the tab's folder.
        let folder = CurrentPath::One(here);
        go(&mut workspace, &folder);
        assert_eq!(workspace.take_follows(), Vec::new());
        shows(&mut workspace, &["here.txt"]);
        assert_eq!(workspace.core_path(id), Some(&folder));

        // A search that takes in another folder (`in:`).
        workspace.edit_search(
            id,
            Some(&Search {
                value: "txt".into(),
                chips: vec![Chip::In(other)],
                ..Search::default()
            }),
            true,
        );
        shows(&mut workspace, &["here.txt", "other.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn egui_draws_the_core_s_selection_and_sends_it_its_gestures() {
        let _guard = lock();
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_selects_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(folder.join(name), name).expect("writes");
        }
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        let shared = listed(&mut workspace, id);
        let data = workspace.get_tab_by_id(id).expect("tab");
        data.set_rows(shared);
        let rows = |workspace: &mut Workspace| -> (Vec<usize>, Option<usize>) {
            let tab = workspace.get_tab_by_id(id).expect("tab");
            (tab.selection.rows().collect(), tab.selection.cursor())
        };

        // A click on "c.txt" is the core's, and egui draws its answer.
        let data = workspace.get_tab_by_id(id).expect("tab");
        data.core_events.push(Event::Click {
            tab: id.number(),
            row: 2,
            command: false,
            shift: false,
        });
        workspace.send_collected_events();
        let core = workspace.shown_in_core(id).expect("shown");
        assert_eq!(
            core.selection,
            [dirfleet_core::app::RowRange { start: 2, end: 3 }]
        );
        assert_eq!(rows(&mut workspace), (vec![2], Some(2)));
        assert!(
            workspace
                .get_tab_by_id(id)
                .expect("tab")
                .selection
                .just_changed,
            "the view scrolls to the moved cursor"
        );

        // Shift+Up extends from it; Select All takes every row.
        workspace.send_to_core(Event::MoveCursor {
            tab: id.number(),
            row: 1,
            command: false,
            shift: true,
        });
        assert_eq!(rows(&mut workspace), (vec![1, 2], Some(1)));
        workspace.send_to_core(Event::SelectAll { tab: id.number() });
        assert_eq!(rows(&mut workspace).0, [0, 1, 2]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn egui_s_search_is_walked_and_searched_by_content_in_the_core() {
        use crate::app::{Search, SearchTermType};
        use dirfleet_core::search::Chip;
        let _guard = lock();
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_searches_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("sub/deeper")).expect("creates");
        std::fs::write(folder.join("sub/deeper/needle.txt"), "hello").expect("writes");
        std::fs::write(folder.join("hay.txt"), "hello there").expect("writes");
        std::fs::write(folder.join("straw.txt"), "nothing").expect("writes");
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        listed(&mut workspace, id);

        // Through subfolders, by name.
        workspace.edit_search(
            id,
            Some(&Search {
                value: "needle".into(),
                depth: 3,
                ..Search::default()
            }),
            true,
        );
        let mut found = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !found.iter().any(|name: &String| name == "needle.txt") {
            assert!(
                std::time::Instant::now() < deadline,
                "the walk found nothing"
            );
            found = names(&listed(&mut workspace, id))
                .into_iter()
                .map(str::to_owned)
                .collect();
        }

        // In the folder, by what the files say.
        workspace.edit_search(
            id,
            Some(&Search {
                chips: vec![Chip::Content {
                    pattern: "hello".into(),
                    kind: SearchTermType::Plain,
                }],
                ..Search::default()
            }),
            true,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let shared = listed(&mut workspace, id);
            if names(&shared) == ["hay.txt"] {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "content search found {:?}",
                names(&shared)
            );
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_core_fills_match_and_dimensions_for_the_rows_in_view() {
        use crate::app::{Search, SearchTermType};
        use dirfleet_core::search::Chip;
        let _guard = lock();
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_cells_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        std::fs::write(folder.join("hay.txt"), "first\nhello there").expect("writes");
        image::RgbImage::new(3, 2)
            .save(folder.join("dot.png"))
            .expect("writes a picture");
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        let show = |workspace: &mut Workspace, shared: &SharedListing| {
            let data = workspace.get_tab_by_id(id).expect("tab");
            data.set_rows(shared.clone());
            data.view.row_pitch = 20.0;
            data.view.viewport_height = 200.0;
        };
        let shared = listed(&mut workspace, id);
        show(&mut workspace, &shared);
        let entry_of = |shared: &SharedListing, name: &str| {
            (0..shared.listing.len())
                .find(|&index| shared.listing.name(index) == name)
                .and_then(|index| u32::try_from(index).ok())
                .expect("listed")
        };
        let ctx = egui::Context::default();
        let wait = |workspace: &mut Workspace, what: &str, done: &dyn Fn(&Workspace) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !done(workspace) {
                assert!(std::time::Instant::now() < deadline, "never {what}");
                std::thread::sleep(std::time::Duration::from_millis(5));
                workspace.begin_frame(&ctx);
            }
        };

        // Dimensions, once the column is shown.
        workspace.send(Event::ToggleColumn {
            column: Column::Dimensions,
        });
        workspace.sync_core_rows();
        let dot = entry_of(&shared, "dot.png");
        wait(&mut workspace, "measured", &|workspace| {
            workspace
                .core_cells
                .get(&id)
                .and_then(|cells| cells.rows.get(&dot))
                .is_some_and(|row| !row.dimensions.is_empty())
        });
        assert_eq!(workspace.core_cells[&id].rows[&dot].dimensions, "3 × 2");

        // The matching line, when the contents are searched.
        workspace.edit_search(
            id,
            Some(&Search {
                chips: vec![Chip::Content {
                    pattern: "hello".into(),
                    kind: SearchTermType::Plain,
                }],
                ..Search::default()
            }),
            true,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let shared = loop {
            let shared = listed(&mut workspace, id);
            if names(&shared) == ["hay.txt"] {
                break shared;
            }
            assert!(std::time::Instant::now() < deadline, "nothing matched");
        };
        show(&mut workspace, &shared);
        workspace.sync_core_rows();
        let hay = entry_of(&shared, "hay.txt");
        wait(&mut workspace, "matched", &|workspace| {
            workspace.core_cells.get(&id).is_some_and(|cells| {
                cells.show_match
                    && cells
                        .rows
                        .get(&hay)
                        .is_some_and(|row| !row.matched.is_empty())
            })
        });
        assert!(
            workspace.core_cells[&id].rows[&hay]
                .matched
                .contains("hello there")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_video_s_duration_fills_its_column_once_shown() {
        // Like the Mac's test, it needs FFmpeg's tools where Homebrew
        // puts them; without them it checks nothing.
        let ffmpeg = std::path::Path::new("/opt/homebrew/bin/ffmpeg");
        if !ffmpeg.is_file() {
            eprintln!("no FFmpeg at {}", ffmpeg.display());
            return;
        }
        let _guard = lock();
        let folder =
            std::env::temp_dir().join(format!("dirfleet_core_duration_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        let made = std::process::Command::new(ffmpeg)
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc=duration=3:size=64x48:rate=10")
            .args(["-pix_fmt", "yuv420p"])
            .arg(folder.join("clip.mp4"))
            .status()
            .expect("FFmpeg runs");
        assert!(made.success());
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        let shared = listed(&mut workspace, id);
        let data = workspace.get_tab_by_id(id).expect("tab");
        data.set_rows(shared);
        data.view.row_pitch = 20.0;
        data.view.viewport_height = 200.0;

        workspace.send(Event::ToggleColumn {
            column: Column::Duration,
        });
        workspace.sync_core_rows();
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let duration = |workspace: &Workspace| {
            workspace
                .core_cells
                .get(&id)
                .and_then(|cells| cells.rows.get(&0))
                .map(|row| row.duration.clone())
                .unwrap_or_default()
        };
        while duration(&workspace).is_empty() {
            assert!(std::time::Instant::now() < deadline, "never read");
            std::thread::sleep(std::time::Duration::from_millis(5));
            workspace.begin_frame(&ctx);
        }
        assert_eq!(duration(&workspace), "0:03");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn what_gitignore_leaves_out_is_left_out_of_a_search_when_asked() {
        use crate::app::Search;
        let _guard = lock();
        let folder = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("dirfleet_core_gitignore_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("sub")).expect("creates");
        std::fs::create_dir_all(folder.join(".git")).expect("creates");
        std::fs::write(folder.join(".gitignore"), "*.log\n").expect("writes");
        for name in ["sub/keep.txt", "sub/noise.log"] {
            std::fs::write(folder.join(name), name).expect("writes");
        }
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        listed(&mut workspace, id);
        let search = |skip_ignored| Search {
            value: "e".into(),
            depth: 3,
            skip_ignored,
            ..Search::default()
        };
        let found = |workspace: &mut Workspace, wanted: &[&str]| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                let shared = listed(workspace, id);
                let mut names = names(&shared);
                names.sort_unstable();
                if names == wanted {
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "found {names:?}");
            }
        };
        workspace.edit_search(id, Some(&search(false)), true);
        found(&mut workspace, &["keep.txt", "noise.log"]);
        workspace.edit_search(id, Some(&search(true)), true);
        found(&mut workspace, &["keep.txt"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn folders_in_view_get_the_size_the_core_adds_up() {
        let _guard = lock();
        let folder = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("dirfleet_core_sizes_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("sub")).expect("creates");
        std::fs::write(folder.join("sub/data.bin"), vec![7_u8; 4096]).expect("writes");
        let mut workspace = Workspace::from_tabs(vec![tab(&folder.to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        let settings = dirfleet_core::app::Settings {
            folder_sizes: true,
            ..workspace.core_view().settings.clone()
        };
        workspace.send_to_core(Event::ChangeSettings { settings });
        let shared = listed(&mut workspace, id);
        let data = workspace.get_tab_by_id(id).expect("tab");
        data.set_rows(shared);
        data.view.row_pitch = 20.0;
        data.view.viewport_height = 200.0;
        workspace.sync_core_rows();
        let ctx = egui::Context::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            workspace.begin_frame(&ctx);
            let size = workspace
                .core_cells
                .get(&id)
                .and_then(|cells| cells.rows.get(&0))
                .map(|row| row.size.clone())
                .unwrap_or_default();
            if size.contains("KB") || size.contains("kB") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no size: {size:?}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn open_folder_asks_for_a_folder_and_the_tab_goes_there() {
        let _guard = lock();
        let here = std::env::current_dir().expect("cwd");
        let mut workspace = Workspace::from_tabs(vec![tab(&here.join("src").to_string_lossy())]);
        let id = workspace.get_current_index().expect("a tab");
        // As the toolbar's Open folder… does.
        workspace.send_to_core(Event::OpenFolder { tab: id.number() });
        let mut asked = Vec::new();
        let picked = here.join("src/app");
        workspace.answer_folder_picks(|title| {
            asked.push(title.to_owned());
            Some(picked.clone())
        });
        assert_eq!(
            asked,
            ["Open folder"],
            "the system's panel, titled by the core"
        );
        assert_eq!(
            workspace.take_follows(),
            vec![(id, CurrentPath::One(picked))],
            "the tab follows where the core went"
        );
        // Given up: nothing moves.
        workspace.send_to_core(Event::OpenFolder { tab: id.number() });
        workspace.answer_folder_picks(|_| None);
        assert_eq!(workspace.take_follows(), Vec::new());
    }

    /// The app's new tabs and windows are the core's: it gives their ids,
    /// and egui's copy of each goes to the folder the core opened.
    #[test]
    fn new_tabs_and_windows_get_their_ids_from_the_core() {
        let _guard = lock();
        let mut workspace = Workspace::new(Path::new("src"));
        let first = workspace.get_current_index().expect("a tab");
        let id = workspace
            .open_in_new_tab(Path::new("src/app"))
            .expect("the core made it");
        assert_ne!(id, first);
        assert_eq!(
            workspace.core_view().windows[0].active.id,
            id.number(),
            "the core's own tab, focused"
        );
        assert!(workspace.get_tab_by_id(id).is_some(), "egui has a copy");
        let window = workspace.open_window_at(Path::new("src/data"));
        assert_ne!(window, WindowId::MAIN);
        let in_window = workspace
            .view()
            .window(window.number())
            .and_then(|window| tab_id(window.active.id))
            .expect("its tab");
        let followed = workspace.take_follows();
        for (tab, folder) in [(first, "src"), (id, "src/app"), (in_window, "src/data")] {
            assert!(
                followed.contains(&(tab, CurrentPath::One(folder.into()))),
                "{folder} is followed: {followed:?}"
            );
        }
    }

    #[test]
    fn a_closed_window_id_falls_back_to_the_main_window() {
        let _guard = lock();
        let mut workspace = Workspace::from_tabs(vec![tab("src")]);
        let second = workspace.open_window_at(Path::new("src/app"));
        workspace.close_window(second);
        workspace.set_current_window(second);
        assert_eq!(workspace.current_window(), WindowId::MAIN);
    }
}
