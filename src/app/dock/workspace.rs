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

use super::columns::{Column, ListColumns};
use super::mirror::{dock_from_flat, flat_from_dock, focused_tab};
use super::{MyTabViewer, TabData, TabId, TabRequests, TabStore};
use crate::app::assets::AssetManager;
use crate::app::core_link::CoreLink;
use dirfleet_core::CurrentPath;
use dirfleet_core::app::{
    AdoptedTab, Effect, Event, FlatLayout, SharedListing, TabTarget, TabViewModel, ViewModel,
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

    /// Adds a tab to the mirror only, as a drag from elsewhere would.
    #[cfg(test)]
    fn push(&mut self, id: TabId) {
        self.dock_state.push_to_focused_leaf(id);
    }
}

/// A window as saved between runs: its panes, with the folder each tab showed.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SavedWindow {
    layout: DockState<PathBuf>,
    /// Where it was on screen; the main window's place is kept by eframe.
    open_at: Option<egui::Rect>,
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

fn adopted(tab: &TabData) -> AdoptedTab {
    AdoptedTab {
        tab: tab.id.number(),
        path: tab
            .current_path
            .single_path()
            .map(|path| path.to_string_lossy().into_owned()),
    }
}

/// Where each of `entries` (indices into a listing of `len` entries) is in
/// `order`, in order; entries `order` leaves out are left out.
fn positions(order: &[u32], entries: &[u32], len: usize) -> Vec<u32> {
    let mut wanted = vec![false; len];
    for &entry in entries {
        if let Some(slot) = wanted.get_mut(entry as usize) {
            *slot = true;
        }
    }
    order
        .iter()
        .zip(0u32..)
        .filter(|&(&entry, _)| wanted.get(entry as usize).copied().unwrap_or(false))
        .map(|(_, position)| position)
        .collect()
}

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
}

#[derive(Debug, Default, Clone)]
pub struct CoreRow {
    /// The first line of the file the content search matched, or "".
    pub matched: String,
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
    /// The listing the core last showed in each shown tab, and the folder.
    core_listings: std::collections::HashMap<TabId, (CurrentPath, SharedListing)>,
    /// Listings the core read or re-ordered that egui has yet to take.
    listings: Vec<(TabId, CoreListing)>,
    /// Each tab's selection as egui and as the core had it when they last
    /// agreed, as sorted indices into the listing they share. They differ
    /// where egui's search hides some of the core's selection.
    selections: std::collections::HashMap<TabId, (Vec<u32>, Vec<u32>)>,
    /// The core's requests for a folder, waiting for the system's panel.
    folder_picks: Vec<crux_core::Request<dirfleet_core::app::PickFolder>>,
    /// What the core opened with other programs, which tests launch not.
    #[cfg(test)]
    pub opened: Vec<String>,
    /// What the core's rows add to each shown tab's entries.
    pub core_cells: std::collections::HashMap<TabId, CoreCells>,
    /// The rows last said to be in view of each tab, `(first, count)`.
    viewports: std::collections::HashMap<TabId, (u32, u32)>,
    /// The search last given to the core for each tab.
    core_searches: std::collections::HashMap<TabId, Option<crate::app::Search>>,
    current: WindowId,
    /// Closed tabs whose watchers and loads still need releasing.
    retired: Vec<TabData>,
    /// The current window's file view takes keyboard input.
    pub focused: bool,
    /// Items cut to the clipboard; drawn dimmed until pasted or replaced.
    pub cut: Arc<std::collections::HashSet<PathBuf>>,
    /// Folders of recently closed tabs, newest last, for "Reopen closed tab".
    pub closed: Vec<PathBuf>,
    /// Mounted removable drives, offered as "Copy to" / "Move to" targets.
    pub removable_drives: Vec<PathBuf>,
}

impl Workspace {
    pub fn new(path: &Path) -> Self {
        Self::from_tabs(vec![TabData::from_path(path)])
    }

    /// A main window with one pane holding these tabs; the first is active.
    pub fn from_tabs(tabs: Vec<TabData>) -> Self {
        let mut workspace = Self::empty();
        workspace.adopt_window(tabs, 0);
        workspace
    }

    fn empty() -> Self {
        Self {
            tabs: TabStore::default(),
            windows: Vec::new(),
            core: CoreLink::default(),
            core_paths: std::collections::HashMap::new(),
            core_listings: std::collections::HashMap::new(),
            listings: Vec::new(),
            selections: std::collections::HashMap::new(),
            core_searches: std::collections::HashMap::new(),
            core_cells: std::collections::HashMap::new(),
            folder_picks: Vec::new(),
            #[cfg(test)]
            opened: Vec::new(),
            viewports: std::collections::HashMap::new(),
            follows: Vec::new(),
            current: WindowId::MAIN,
            retired: Vec::new(),
            focused: false,
            cut: Arc::default(),
            closed: Vec::new(),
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
                #[cfg(test)]
                Effect::System(request) => {
                    if let dirfleet_core::app::SystemOp::Open(paths) = &request.operation {
                        self.opened.extend(paths.iter().cloned());
                    }
                }
                // The shell's other requests come with the features that make them.
                _ => {}
            }
        }
        opened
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

    /// Sends an event about a tab or window to the core.
    pub fn send_to_core(&mut self, event: Event) {
        self.send(event);
    }

    /// Takes the tabs the core moved to another folder since the last call,
    /// for egui to show there too.
    pub fn take_follows(&mut self) -> Vec<(TabId, CurrentPath)> {
        std::mem::take(&mut self.follows)
    }

    /// egui showed `path` in tab `id`: the core goes there too, unless it
    /// already is.
    pub fn navigated(&mut self, id: TabId, path: &CurrentPath) {
        if self.core_paths.get(&id) == Some(path) {
            return;
        }
        let event = match path {
            CurrentPath::One(folder) => Event::Navigate {
                tab: id.number(),
                path: folder.to_string_lossy().into_owned(),
            },
            CurrentPath::Trash => Event::OpenTrash { tab: id.number() },
            // Several folders at once (the favorites): read together.
            CurrentPath::Multiple(folders) => Event::SetScope {
                tab: id.number(),
                folders: folders
                    .iter()
                    .map(|folder| folder.to_string_lossy().into_owned())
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
            if before.is_some_and(|before| before != path)
                && let Some(data) = self.tabs.get(&id)
                && data.current_path != path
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
        let finished: Vec<(TabId, CurrentPath, SharedListing, bool, Option<String>)> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .filter(|tab| (!tab.loading || searching(tab)) && !tab.in_trash)
            .filter_map(|tab| {
                let path = followable(tab)?;
                let going = tab.loading.then(|| tab.progress.clone());
                Some((
                    tab_id(tab.id)?,
                    path,
                    tab.shared.clone(),
                    tab.error.is_some(),
                    going,
                ))
            })
            .collect();
        for (id, path, shared, failed, going) in finished {
            let seen = self
                .core_listings
                .get(&id)
                .is_some_and(|(seen_path, seen)| *seen_path == path && *seen == shared);
            // A tab still waiting takes the listing even when it is the one
            // before: re-sorting an empty folder changes nothing. While the
            // core still searches, only what changed is taken.
            let waiting =
                going.is_none() && self.tabs.get(&id).is_some_and(|tab| tab.load.is_loading());
            // A folder the core could not read reaches egui only when asked
            // for, as egui's own reads did.
            if (seen || failed) && !waiting {
                continue;
            }
            self.core_listings
                .insert(id, (path.clone(), shared.clone()));
            self.listings.retain(|(tab, _)| *tab != id);
            self.listings.push((
                id,
                CoreListing {
                    path,
                    shared,
                    loading: going.is_some(),
                    progress: going.unwrap_or_default(),
                },
            ));
        }
    }

    /// Takes the listings the core finished since the last call.
    pub fn take_listings(&mut self) -> Vec<(TabId, CoreListing)> {
        std::mem::take(&mut self.listings)
    }

    /// Keeps each shown tab's selection the same in egui and the core while
    /// both show the same listing: what egui changed since the last call is
    /// sent (`SetSelection`), and otherwise what the core changed is taken.
    pub fn sync_selections(&mut self) {
        let shown: Vec<(TabId, SharedListing, Vec<dirfleet_core::app::RowRange>)> = self
            .core
            .view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
            .filter_map(|tab| Some((tab_id(tab.id)?, tab.shared.clone(), tab.selection.clone())))
            .collect();
        for (id, shared, ranges) in shown {
            let Some(tab) = self.tabs.get_mut(&id) else {
                continue;
            };
            if !Arc::ptr_eq(&tab.listing, &shared.listing) || shared.listing.is_empty() {
                continue;
            }
            let mut in_egui: Vec<u32> = tab
                .selection
                .rows()
                .filter_map(|row| tab.visible_entries.get(row).copied())
                .collect();
            in_egui.sort_unstable();
            let mut in_core: Vec<u32> = ranges
                .iter()
                .flat_map(|range| range.start..range.end)
                .filter_map(|row| shared.order.get(row as usize).copied())
                .collect();
            in_core.sort_unstable();
            let (egui_was, core_was) = self.selections.get(&id).cloned().unzip();
            if egui_was.as_ref() != Some(&in_egui) {
                let rows = positions(&shared.order, &in_egui, shared.listing.len());
                self.selections.insert(id, (in_egui.clone(), in_egui));
                if egui_was.is_some() || !rows.is_empty() {
                    self.send(Event::SetSelection {
                        tab: id.number(),
                        rows,
                    });
                }
            } else if core_was.as_ref() != Some(&in_core) {
                let rows = positions(&tab.visible_entries, &in_core, shared.listing.len());
                let mut shown: Vec<u32> = rows
                    .iter()
                    .filter_map(|&row| tab.visible_entries.get(row as usize).copied())
                    .collect();
                tab.selection
                    .set_rows(rows.into_iter().map(|row| row as usize));
                shown.sort_unstable();
                self.selections.insert(id, (shown, in_core));
            }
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

    /// Tells the core which rows of each shown tab are in view, and shows
    /// the media columns there that egui shows, while egui shows something
    /// only the core's rows fill: a content search's matches, dimensions or
    /// durations. Otherwise nothing is said, so the core makes no
    /// thumbnails egui makes too.
    pub fn sync_core_rows(&mut self, columns: &ListColumns, folder_sizes: bool) {
        for column in [Column::Dimensions, Column::Duration] {
            let in_core = self
                .core
                .view()
                .optional_columns
                .iter()
                .any(|choice| choice.column == column && choice.shown);
            if in_core != columns.is_shown(column) {
                self.send(Event::ToggleColumn { column });
            }
        }
        // Tag dots come from the core's rows too, while anything is tagged.
        let tagged = self.core.view().tags.iter().any(|tag| tag.count > 0);
        // So do folder sizes, while the core adds them up.
        let media = tagged
            || (folder_sizes && columns.is_shown(Column::Size))
            || columns.is_shown(Column::Dimensions)
            || columns.is_shown(Column::Duration);
        let mut wanted = Vec::new();
        for (id, cells) in &self.core_cells {
            if !(media || cells.show_match) {
                continue;
            }
            let (Some(tab), Some(shown)) = (self.tabs.get(id), self.shown_in_core(*id)) else {
                continue;
            };
            // Rows match the core's only while egui filters nothing more out.
            if !Arc::ptr_eq(&tab.listing, &shown.shared.listing)
                || tab.visible_entries.len() != shown.shared.order.len()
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

    /// Gives the core egui's search for tab `id`. Returns whether it changed,
    /// so the core's new results follow.
    pub fn set_core_search(&mut self, id: TabId, search: Option<crate::app::Search>) -> bool {
        // An empty search shows the folder as no search does.
        let search = search.filter(|search| search.has_query() || search.depth > 1);
        if self.core_searches.get(&id).unwrap_or(&None) == &search {
            return false;
        }
        self.core_searches.insert(id, search.clone());
        self.send(Event::SetSearch {
            tab: id.number(),
            search: dirfleet_core::app::SharedSearch(search),
        });
        true
    }

    /// Has the core sort and filter tab `id` as egui's settings for its
    /// folder say. Returns whether anything changed, so a new order follows.
    pub fn set_core_view(
        &mut self,
        id: TabId,
        settings: &crate::app::directory_view_settings::DirectoryViewSettings,
        show_hidden: bool,
    ) -> bool {
        let Some(view) = self.shown_in_core(id).map(|tab| tab.view) else {
            return false;
        };
        let tab = id.number();
        let mut events = Vec::new();
        if view.sort != settings.sorting {
            // Sorting by another column keeps the direction.
            events.push(Event::SortBy {
                tab,
                sort: settings.sorting,
            });
        }
        if view.invert != settings.invert_sort || view.sort != settings.sorting {
            events.push(Event::SetReverse {
                tab,
                reverse: settings.invert_sort,
            });
        }
        if view.show_hidden != show_hidden {
            events.push(Event::SetShowHidden {
                tab,
                show: show_hidden,
            });
        }
        let changed = !events.is_empty();
        for event in events {
            self.send(event);
        }
        changed
    }

    /// Makes each window's mirror match the core where the core changed,
    /// and retires the tabs the core no longer has.
    fn sync(&mut self) {
        self.note_core_paths();
        self.note_core_cells();
        let view = self.core.view();
        let mut old = std::mem::take(&mut self.windows);
        for window in &view.windows {
            let Some(id) = NonZeroU32::new(window.id).map(WindowId::new) else {
                continue;
            };
            let mut mirror = old
                .iter()
                .position(|w| w.id == id)
                .map_or_else(|| Window::new(id), |index| old.remove(index));
            let synced = Some((window.layout.clone(), tab_id(window.active.id)));
            if mirror.synced != synced {
                if let Some(dock) = dock_from_flat(&window.layout, tab_id(window.active.id)) {
                    mirror.dock_state = dock;
                }
                mirror.synced = synced;
            }
            self.windows.push(mirror);
        }
        let kept: std::collections::HashSet<TabId> = view
            .windows
            .iter()
            .flat_map(|window| window.tabs.iter().filter_map(|t| tab_id(t.id)))
            .collect();
        // Tabs the core made itself (a scan's results) are egui's too.
        for &id in &kept {
            self.tabs
                .entry(id)
                .or_insert_with(|| TabData::from_core(id));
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
            self.selections.remove(&id);
            self.core_searches.remove(&id);
            self.core_cells.remove(&id);
            self.viewports.remove(&id);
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

    /// Opens a window of tabs made here, focused on the one at `active`.
    fn adopt_window(&mut self, tabs: Vec<TabData>, active: usize) -> Option<WindowId> {
        let adopted: Vec<AdoptedTab> = tabs.iter().map(adopted).collect();
        for tab in tabs {
            self.tabs.insert(tab.id, tab);
        }
        self.send(Event::AdoptWindow {
            tabs: adopted,
            active: u32::try_from(active).unwrap_or(0),
        })
    }

    /// Adds a tab made here to the end of the current window's focused pane.
    fn adopt_tab(&mut self, tab: TabData) -> TabId {
        let id = tab.id;
        let event = Event::AdoptTab {
            window: self.current.number(),
            tab: adopted(&tab),
        };
        self.tabs.insert(id, tab);
        self.send(event);
        id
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

    /// Opens a window with one tab at `path`.
    pub fn open_window_at(&mut self, path: &Path) -> WindowId {
        self.adopt_window(vec![TabData::from_path(path)], 0)
            .unwrap_or(self.current)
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

    // ── Saving ──────────────────────────────────────────────────────────

    /// Every window's layout, with folders in place of tabs.
    pub fn save(&self) -> Vec<SavedWindow> {
        self.windows
            .iter()
            .map(|window| SavedWindow {
                layout: window
                    .dock_state
                    .filter_map_tabs(|id| self.tabs.get(id)?.current_path.single_path()),
                open_at: window
                    .outer_rect
                    .zip(window.content_rect)
                    .map(|(outer, content)| egui::Rect::from_min_size(outer.min, content.size())),
            })
            .filter(|saved| saved.layout.iter_all_tabs().next().is_some())
            .collect()
    }

    /// The windows saved by [`Self::save`], minus folders that are gone.
    /// The first window left becomes the main one. `None` when nothing is left.
    pub fn restore(saved: Vec<SavedWindow>) -> Option<Self> {
        let mut workspace = Self::empty();
        for saved in saved {
            let mut tabs = Vec::new();
            let mut layout = saved.layout.filter_map_tabs(|path| {
                let tab = path.is_dir().then(|| TabData::unloaded(path))?;
                let id = tab.id;
                tabs.push(tab);
                Some(id)
            });
            if tabs.is_empty() {
                continue;
            }
            // Filtering keeps each pane's active index, which can now be past
            // its tabs, both here and in `save`. Such a pane shows nothing,
            // and when focused leaves the window without a current tab.
            for (_, leaf) in layout.iter_leaves_mut() {
                leaf.active.0 = leaf.active.0.min(leaf.len().saturating_sub(1));
            }
            let focus = focused_tab(&layout);
            let Some(id) = workspace.adopt_window(tabs, 0) else {
                continue;
            };
            if let Some(flat) = flat_from_dock(&layout) {
                workspace.send(Event::SetLayout {
                    window: id.number(),
                    layout: flat,
                });
            }
            if let Some(tab) = focus {
                workspace.send(Event::ActivateTab { tab: tab.number() });
            }
            if let Some(window) = workspace.window_by_id_mut(id) {
                window.open_at = saved.open_at.filter(|_| id != WindowId::MAIN);
            }
        }
        (!workspace.windows.is_empty()).then_some(workspace)
    }

    // ── Tabs ────────────────────────────────────────────────────────────

    /// Re-maps each tab's selected rows after its rows were re-sorted,
    /// filtered or reloaded, so the selection keeps pointing at the same files.
    pub(crate) fn reconcile_selection(&mut self) {
        for tab in self.tabs.values_mut() {
            tab.reconcile_selection();
        }
    }
    fn remember_selection(&mut self) {
        for tab in self.tabs.values_mut() {
            tab.remember_selection();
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

    /// Drops a tab no layout shows any more and remembers its folder.
    fn retire(&mut self, id: TabId) {
        let Some(tab) = self.tabs.remove(&id) else {
            return;
        };
        if let Some(folder) = tab.current_path.single_path() {
            self.remember_closed(vec![folder]);
        }
        self.retired.push(tab);
    }

    /// Opens a tab at `path` in the current window and returns its id.
    pub fn open_in_new_tab(&mut self, path: &Path) -> TabId {
        self.pull();
        self.adopt_tab(TabData::from_path(path))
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
            other_pane,
            tags: &self.core.view().tags,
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
        self.pull();
        self.remember_selection();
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
            self.adopt_tab(TabData::from_path(&path));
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

    fn remember_closed(&mut self, paths: Vec<PathBuf>) {
        self.closed.extend(paths);
        let excess = self.closed.len().saturating_sub(20);
        self.closed.drain(..excess);
    }

    /// Opens the most recently closed tab again.
    pub fn reopen_closed_tab(&mut self) {
        if let Some(path) = self.closed.pop() {
            self.open_in_new_tab(&path);
        }
    }

    /// The folder of every tab, in tab order, for restoring after a restart.
    pub fn open_paths(&self) -> Vec<PathBuf> {
        self.get_tabs_paths()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::dock::CurrentPath;

    fn tab(folder: &str) -> TabData {
        let mut tab = TabData::from_path(Path::new(folder));
        tab.current_path = CurrentPath::One(folder.into());
        tab
    }

    /// eframe's storage, in memory.
    #[derive(Default)]
    struct Memory(std::collections::HashMap<String, String>);
    impl eframe::Storage for Memory {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }
    /// Tests that touch the shared command queue run one at a time.
    fn lock() -> std::sync::MutexGuard<'static, ()> {
        egui_mev_test::snapshot_lock()
    }

    fn drain() {
        while crate::app::commands::COMMANDS_QUEUE.pop().is_some() {}
    }

    #[test]
    fn moving_a_window_s_last_tab_closes_that_window() {
        let _guard = lock();
        let (a, b) = (tab("src"), tab("src/app"));
        let (a_id, b_id) = (a.id, b.id);
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        let second = workspace.new_window(vec![b_id], None);
        drain();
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
        drain();
        workspace.set_current_window(second);
        assert_eq!(workspace.get_current_index(), Some(ids[1]));

        workspace.close_window(second);
        assert_eq!(workspace.current_window(), WindowId::MAIN);
        assert_eq!(workspace.get_tab_ids(), vec![ids[0]]);
        assert_eq!(workspace.take_retired().len(), 2);
        assert_eq!(workspace.closed.len(), 2);
    }

    #[test]
    fn closing_another_window_s_last_tab_closes_the_window() {
        let _guard = lock();
        let (a, b) = (tab("src"), tab("src/app"));
        let (a_id, b_id) = (a.id, b.id);
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        let second = workspace.new_window(vec![b_id], None);
        drain();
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
        drain();
        assert!(workspace.adopt_into_main());
        assert_eq!(workspace.window_ids(), vec![WindowId::MAIN]);
        assert_eq!(workspace.get_tab_ids(), vec![b_id]);
        assert!(workspace.get_tab_by_id(a_id).is_none());
        assert!(!workspace.adopt_into_main());
    }

    #[test]
    fn windows_and_splits_survive_save_and_restore() {
        let _guard = lock();
        let (a, b, c) = (tab("src"), tab("src/app"), tab("src/data"));
        let c_id = c.id;
        let mut workspace = Workspace::from_tabs(vec![a, b]);
        workspace.split_right(c);
        let gone = tab("src/no such folder");
        let gone_id = gone.id;
        workspace.tabs.insert(gone_id, gone);
        workspace.window_mut().push(gone_id);
        let second = workspace.new_window(vec![c_id], None);
        workspace
            .window_by_id_mut(second)
            .expect("window")
            .outer_rect = Some(egui::Rect::from_min_size(
            egui::pos2(50.0, 60.0),
            egui::vec2(800.0, 600.0),
        ));
        workspace
            .window_by_id_mut(second)
            .expect("window")
            .content_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(780.0, 560.0),
        ));
        drain();

        // Through eframe's own storage format, as on shutdown and startup.
        let mut storage = Memory::default();
        eframe::set_value(&mut storage, "windows", &workspace.save());
        let saved: Vec<SavedWindow> = eframe::get_value(&storage, "windows").expect("load");
        let mut restored = Workspace::restore(saved).expect("restored");
        drain();
        assert_eq!(restored.window_ids().len(), 2);
        assert_eq!(
            restored.get_tab_ids().len(),
            3,
            "the missing folder is dropped"
        );
        let main_panes = restored.windows[0].dock_state.iter_leaves().count();
        assert_eq!(main_panes, 1, "the split emptied when its tab moved out");
        let other = restored.window_ids()[1];
        assert_eq!(
            restored.window_by_id_mut(other).expect("window").open_at,
            Some(egui::Rect::from_min_size(
                egui::pos2(50.0, 60.0),
                egui::vec2(780.0, 560.0)
            ))
        );
        assert!(Workspace::restore(Vec::new()).is_none());
    }

    /// Saving leaves out tabs without a single folder, and restoring those
    /// whose folder is gone. The pane's active tab must still exist: without
    /// it there is no current tab, and the window stays blank on every start.
    #[test]
    fn a_restored_pane_keeps_an_active_tab_when_tabs_are_dropped() {
        let _guard = lock();
        let (a, mut trash, c) = (tab("src"), tab("src/app"), tab("src/data"));
        trash.current_path = CurrentPath::Trash;
        let c_id = c.id;
        let mut workspace = Workspace::from_tabs(vec![a, trash, c]);
        workspace.get_current_index();
        workspace.select_tab(3);
        assert_eq!(workspace.get_current_index(), Some(c_id));
        drain();

        let mut restored = Workspace::restore(workspace.save()).expect("restored");
        drain();
        assert_eq!(restored.get_tab_ids().len(), 2);
        let current = restored.get_current_tab().expect("a current tab");
        assert_eq!(current.current_path, CurrentPath::One("src/data".into()));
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
        drain();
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

    /// The order egui's own reader gave the same listing.
    fn egui_order(
        shared: &SharedListing,
        settings: &crate::app::directory_view_settings::DirectoryViewSettings,
        show_hidden: bool,
    ) -> Vec<u32> {
        let order = crate::app::dir_handling::sort_order(&shared.listing, settings);
        crate::app::dir_handling::filter_visible(&shared.listing, &order, show_hidden, None)
    }

    #[test]
    fn the_core_lists_a_shown_tab_and_sorts_it_as_egui_says() {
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
        let defaults = crate::app::directory_view_settings::DirectoryViewSettings::default();
        assert_eq!(*shared.order, *egui_order(&shared, &defaults, false));

        let reversed = crate::app::directory_view_settings::DirectoryViewSettings {
            invert_sort: true,
            ..Default::default()
        };
        assert!(workspace.set_core_view(id, &reversed, true));
        let shared = listed(&mut workspace, id);
        assert_eq!(names(&shared).len(), 4, "hidden items show");
        assert_eq!(
            *shared.order,
            *egui_order(&shared, &reversed, true),
            "the core sorts as egui's reader did"
        );
        assert!(
            !workspace.set_core_view(id, &reversed, true),
            "nothing to change"
        );
        let _ = std::fs::remove_dir_all(&folder);
        drain();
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
        assert!(workspace.set_core_search(
            id,
            Some(Search {
                value: "txt".into(),
                chips: vec![Chip::In(other)],
                ..Search::default()
            })
        ));
        shows(&mut workspace, &["here.txt", "other.txt"]);
        let _ = std::fs::remove_dir_all(&root);
        drain();
    }

    #[test]
    fn selections_go_both_ways_between_egui_and_the_core() {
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
        // As the app shows it, with a search leaving out "a.txt".
        let visible: Vec<u32> = shared.order.iter().copied().skip(1).collect();
        let data = workspace.get_tab_by_id(id).expect("tab");
        data.set_listing(Arc::clone(&shared.listing), shared.order.to_vec(), visible);
        workspace.sync_selections();

        // egui selects "c.txt", second of what it shows, third in the core.
        workspace
            .get_tab_by_id(id)
            .expect("tab")
            .selection
            .set_rows([1]);
        workspace.sync_selections();
        let core = workspace.shown_in_core(id).expect("shown");
        assert_eq!(core.selected_count, 1);
        assert_eq!(
            core.selection,
            [dirfleet_core::app::RowRange { start: 2, end: 3 }]
        );

        // The core selects everything; egui takes what it shows of that.
        workspace.send_to_core(Event::SelectAll { tab: id.number() });
        workspace.sync_selections();
        let rows: Vec<usize> = workspace
            .get_tab_by_id(id)
            .expect("tab")
            .selection
            .rows()
            .collect();
        assert_eq!(rows, [0, 1]);
        workspace.sync_selections();
        assert_eq!(
            workspace.shown_in_core(id).expect("shown").selected_count,
            3,
            "taking the core's selection sends nothing back"
        );
        let _ = std::fs::remove_dir_all(&folder);
        drain();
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
        assert!(workspace.set_core_search(
            id,
            Some(Search {
                value: "needle".into(),
                depth: 3,
                ..Search::default()
            })
        ));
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
        assert!(workspace.set_core_search(
            id,
            Some(Search {
                chips: vec![Chip::Content {
                    pattern: "hello".into(),
                    kind: SearchTermType::Plain,
                }],
                ..Search::default()
            })
        ));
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
        assert!(
            !workspace.set_core_search(
                id,
                Some(Search {
                    chips: vec![Chip::Content {
                        pattern: "hello".into(),
                        kind: SearchTermType::Plain,
                    }],
                    ..Search::default()
                })
            ),
            "the same search again changes nothing"
        );
        let _ = std::fs::remove_dir_all(&folder);
        drain();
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
            data.set_listing(
                Arc::clone(&shared.listing),
                shared.order.to_vec(),
                shared.order.to_vec(),
            );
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
        let mut columns = ListColumns::default();
        columns.toggle(Column::Dimensions);
        workspace.sync_core_rows(&columns, false);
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
        workspace.set_core_search(
            id,
            Some(Search {
                chips: vec![Chip::Content {
                    pattern: "hello".into(),
                    kind: SearchTermType::Plain,
                }],
                ..Search::default()
            }),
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
        workspace.sync_core_rows(&columns, false);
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
        drain();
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
        data.set_listing(
            Arc::clone(&shared.listing),
            shared.order.to_vec(),
            shared.order.to_vec(),
        );
        data.view.row_pitch = 20.0;
        data.view.viewport_height = 200.0;

        let mut columns = ListColumns::default();
        columns.toggle(Column::Duration);
        workspace.sync_core_rows(&columns, false);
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
        drain();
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
        workspace.set_core_search(id, Some(search(false)));
        found(&mut workspace, &["keep.txt", "noise.log"]);
        workspace.set_core_search(id, Some(search(true)));
        found(&mut workspace, &["keep.txt"]);
        let _ = std::fs::remove_dir_all(&folder);
        drain();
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
        data.set_listing(
            Arc::clone(&shared.listing),
            shared.order.to_vec(),
            shared.order.to_vec(),
        );
        data.view.row_pitch = 20.0;
        data.view.viewport_height = 200.0;
        workspace.sync_core_rows(&ListColumns::default(), true);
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
        drain();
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
        drain();
    }

    #[test]
    fn a_closed_window_id_falls_back_to_the_main_window() {
        let _guard = lock();
        let mut workspace = Workspace::from_tabs(vec![tab("src")]);
        let second = workspace.open_window_at(Path::new("src/app"));
        drain();
        workspace.close_window(second);
        workspace.set_current_window(second);
        assert_eq!(workspace.current_window(), WindowId::MAIN);
    }
}
