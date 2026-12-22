use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, Context, FontId, FontSelection, Galley, Id, TextFormat, Ui, WidgetText};
use egui_dock::TabViewer;
use egui_mev_widgets::text_fit;
use lru::LruCache;
use serde::{Deserialize, Serialize};
use std::num::NonZeroUsize;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use super::assets::AssetManager;
use super::commands::ActionToPerform;
use crate::app::commands::TabAction;
use crate::app::top_bottom::TopDisplayPath;
use crate::app::{DisplayType, Search};
use crate::data::files::EntryRef;
use crate::data::time::ElapsedTime;
use crate::locations::Locations;
use egui_mev_core::selection::Selection;
use std::cell::RefCell;

mod columns;
mod entry_actions;
mod grid_view;
mod interaction;
mod list_view;
mod mirror;
pub use mirror::{flat_from_dock, focused_tab};
mod quick_look;
mod workspace;

mod results_bar;
pub use columns::ListColumns;
pub use columns::kind_label;
#[cfg(test)]
pub use columns::{CELL_PADDING, Column};
pub use workspace::{CoreListing, CoreRow, WindowId, Workspace, folder_view_events, viewport};

thread_local! {
    pub static TIME_POOL: RefCell<LruCache<ElapsedTime, Arc<Galley>>> =
        RefCell::new(LruCache::new(NonZeroUsize::new(2048).expect("capacity must be > 0")));
}

pub fn populate_time_pool(components: impl Iterator<Item = ElapsedTime>, ui: &Context) {
    TIME_POOL.with_borrow_mut(|pool| {
        for component in components {
            if pool.peek(&component).is_some() {
                continue;
            }
            let galley = WidgetText::LayoutJob(Arc::new(LayoutJob::simple_singleline(
                component.to_string(),
                FontId::default(),
                ui.global_style().visuals.weak_text_color(),
            )))
            .into_galley_impl(
                ui,
                &ui.global_style(),
                TextWrapping::default(),
                FontSelection::Default,
                egui::Align::Center,
            );
            pool.put(component, galley);
        }
    });
}

thread_local! {
    pub static SIZES_POOL: RefCell<LruCache<u64, Arc<Galley>>> =
        RefCell::new(LruCache::new(NonZeroUsize::new(2048).expect("capacity must be > 0")));
}
thread_local! {
    /// Pre-rendered galleys for file entry names, keyed by the file name string.
    /// Keying by `String` (rather than `(String, bool)`) lets the per-row lookup
    /// borrow the entry's `&str` name via `Borrow<str>` without allocating a
    /// throwaway `String` key every frame. Directories use a separate cache
    /// because the galley colour is baked in and differs between files/folders.
    pub static FILE_NAME_POOL: RefCell<LruCache<String, Arc<Galley>>> =
        RefCell::new(LruCache::new(NonZeroUsize::new(2048).expect("capacity must be > 0")));
    pub static FOLDER_NAME_POOL: RefCell<LruCache<String, Arc<Galley>>> =
        RefCell::new(LruCache::new(NonZeroUsize::new(2048).expect("capacity must be > 0")));
    static TEXT_CACHE_STYLE: RefCell<Option<TextCacheStyle>> = const { RefCell::new(None) };
}

#[cfg(test)]
static FILE_NAME_LAYOUT_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[derive(PartialEq)]
struct TextCacheStyle {
    context_id: u64,
    pixels_per_point: u32,
    font: FontId,
    text: Color32,
    secondary: Color32,
    options: egui::epaint::text::TextOptions,
}

fn ensure_text_cache_style(ui: &Ui) {
    static NEXT_CONTEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let context_id = ui.ctx().data_mut(|data| {
        *data.get_temp_mut_or_insert_with(egui::Id::unique("text_cache_context"), || {
            NEXT_CONTEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        })
    });
    // Appearance changes rebuild egui's font atlas on the following pass.
    // Include the active atlas options, rather than only the requested theme.
    let key = TextCacheStyle {
        context_id,
        pixels_per_point: ui.ctx().pixels_per_point().to_bits(),
        font: egui::TextStyle::Body.resolve(ui.style()),
        text: ui.visuals().text_color(),
        secondary: ui.visuals().weak_text_color(),
        options: ui.fonts(|fonts| *fonts.options()),
    };
    let changed = TEXT_CACHE_STYLE.with_borrow_mut(|current| {
        if current.as_ref() == Some(&key) {
            false
        } else {
            *current = Some(key);
            true
        }
    });
    if changed {
        FILE_NAME_POOL.with_borrow_mut(LruCache::clear);
        FOLDER_NAME_POOL.with_borrow_mut(LruCache::clear);
        TIME_POOL.with_borrow_mut(LruCache::clear);
        SIZES_POOL.with_borrow_mut(LruCache::clear);
        text_fit::clear_pool();
    }
}

/// A file name with the searched words highlighted; `None` when nothing in
/// the name matches (then the cached plain galley is used).
fn highlighted_name_galley(
    ui: &Ui,
    name: &str,
    highlights: &crate::app::search::filter::Highlights,
) -> Option<Arc<Galley>> {
    let ranges = highlights.ranges(name);
    if ranges.is_empty() {
        return None;
    }
    let plain = TextFormat::simple(FontId::default(), ui.visuals().text_color());
    let marked = TextFormat {
        background: crate::app::ui::Palette::of(ui).accent.gamma_multiply(0.45),
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    let mut at = 0;
    for range in ranges {
        job.append(&name[at..range.start], 0.0, plain.clone());
        job.append(&name[range.clone()], 0.0, marked.clone());
        at = range.end;
    }
    job.append(&name[at..], 0.0, plain);
    Some(ui.fonts_mut(|fonts| fonts.layout_job(job)))
}

fn file_name_galley(ui: &Ui, name: &str, is_dir: bool) -> Arc<Galley> {
    let color = ui.visuals().text_color();
    let make = || {
        #[cfg(test)]
        FILE_NAME_LAYOUT_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        WidgetText::LayoutJob(Arc::new(LayoutJob::simple_singleline(
            name.to_owned(),
            FontId::default(),
            color,
        )))
        .into_galley_impl(
            ui.ctx(),
            ui.style(),
            TextWrapping::default(),
            FontSelection::Default,
            egui::Align::Center,
        )
    };
    if is_dir {
        FOLDER_NAME_POOL.with_borrow_mut(|pool| {
            if let Some(galley) = pool.get(name) {
                return galley.clone();
            }
            let galley = make();
            pool.put(name.to_owned(), galley.clone());
            galley
        })
    } else {
        FILE_NAME_POOL.with_borrow_mut(|pool| {
            if let Some(galley) = pool.get(name) {
                return galley.clone();
            }
            let galley = make();
            pool.put(name.to_owned(), galley.clone());
            galley
        })
    }
}

pub fn populate_sizes_pool(components: impl Iterator<Item = u64>, ui: &Context) {
    SIZES_POOL.with_borrow_mut(|pool| {
        for component in components {
            if pool.peek(&component).is_some() {
                continue;
            }
            let galley = WidgetText::LayoutJob(Arc::new(LayoutJob::simple_singleline(
                egui_mev_core::format::format_bytes(component),
                FontId::default(),
                ui.global_style().visuals.weak_text_color(),
            )))
            .into_galley_impl(
                ui,
                &ui.global_style(),
                TextWrapping::default(),
                FontSelection::Default,
                egui::Align::Center,
            );
            pool.put(component, galley);
        }
    });
}

pub use dirfleet_core::{CurrentPath, TabId};

/// The folder at `path`, or nothing when it is not a folder (any more).
pub fn existing_dir(path: PathBuf) -> CurrentPath {
    if path.is_dir() {
        CurrentPath::One(path)
    } else {
        CurrentPath::None
    }
}

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct TabData {
    /// The folder a test's tab opens once the workspace has it.
    #[cfg(test)]
    pub opens: Option<PathBuf>,
    /// The core's listing of what the tab shows and its rows: indices into
    /// the listing, sorted, with hidden items and the search left out.
    pub rows: dirfleet_core::app::SharedListing,
    pub current_path: CurrentPath,
    pub show_hidden: bool,
    pub display_type: DisplayType,
    /// How the core shows the tab's folder: its own view, or the defaults.
    /// The core keeps it; this is its copy as of the last sync.
    pub folder_view: dirfleet_core::app::FolderView,
    /// The core's search, as of its last view: the search bar's widgets
    /// edit it and send what changed back (`Workspace::edit_search`).
    pub search: Option<Search>,
    /// The core's read-only view of the active search (scope name, awaiting
    /// query, stopped state, content scan progress, etc.).
    pub search_view: Option<dirfleet_core::app::SearchView>,
    /// The address bar is being edited: its text and suggestions.
    pub(crate) path_edit: Option<crate::app::directory_path_info::DirectoryPathInfo>,
    pub load: LoadState,
    pub id: TabId,
    pub top_display_path: TopDisplayPath,
    /// The core's selection and cursor (positions in `rows.order`), as of
    /// its last view: egui draws it and sends gestures to the core.
    pub selection: Selection,
    /// Events the files view collected while drawing the tab, sent to the
    /// core once the dock is drawn.
    pub(crate) core_events: Vec<dirfleet_core::app::Event>,
    /// Quick Look is showing a large preview of the focused item.
    pub(crate) quick_look: bool,
    /// Scroll and pointer state of the files view.
    pub(crate) view: ViewState,
    /// A refresh was asked for while no pane showed the tab: the core reads
    /// only what its panes show, so the folder is read when the tab is
    /// next drawn.
    pub(crate) refresh_when_shown: bool,
    /// What a scan the core runs found, when the tab shows that rather
    /// than a folder: duplicates, or two folders compared. The core makes
    /// such tabs and fills them.
    pub results: Option<dirfleet_core::app::ResultsView>,
}

/// Whether the tab waits for the core to read what it shows.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum LoadState {
    #[default]
    Idle,
    Loading {
        /// What the core is doing, once it has said.
        progress: Option<String>,
    },
}

impl LoadState {
    pub const fn loading(progress: Option<String>) -> Self {
        Self::Loading { progress }
    }
    pub const fn is_loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }
    pub fn progress(&self) -> Option<&str> {
        match self {
            Self::Loading { progress } => progress.as_deref(),
            Self::Idle => None,
        }
    }
}

/// Scroll and pointer state of a tab's files view, measured while drawing.
#[derive(Debug, Default)]
pub struct ViewState {
    /// Full rows that fit on screen, for Page Up and Page Down.
    pub page_rows: usize,
    /// The scroll offset when last drawn.
    pub scroll_y: f32,
    /// Height of the list's sticky header row when last drawn.
    pub header_height: f32,
    /// Distance between the tops of two rows when last drawn.
    pub row_pitch: f32,
    /// Empty space between two rows (part of `row_pitch`): 0 in the list.
    pub row_gap: f32,
    /// Height of the area rows scroll in, below any header.
    pub viewport_height: f32,
    /// Items per row: 1 in the list.
    pub columns: usize,
    /// Screen area the rows scroll in (below any header), when last drawn.
    pub rows_area: Option<egui::Rect>,
    /// Grid tiles when last drawn: left edge of the first column, tile
    /// size and the gaps between tiles. For hit-testing drag selection.
    pub tiles: Option<GridGeometry>,
    /// How the core groups the folder, while it lists it; `None` otherwise.
    pub group_by: Option<dirfleet_core::GroupBy>,
    /// How a grouped grid was laid out when last drawn: each group on lines
    /// of its own, its heading in the first cell. `None` when ungrouped.
    pub grid_layout: Option<std::sync::Arc<GridLayout>>,
    /// The list's group headings, as of the last draw: each is drawn on a
    /// line of its own before the row (a position in `rows.order`)
    /// that starts its group. Ascending; empty when nothing is grouped.
    pub headings: Vec<usize>,
    /// The folder shown when last drawn: a new one starts at the top.
    shown_path: Option<CurrentPath>,
    /// The row Back / Forward returns to, put at the top once the folder is
    /// listed (the core's `scroll_to` with `scroll_top`).
    pub(crate) restore_row: Option<usize>,
    /// The grid tile that plays under the pointer, as the core was told.
    pub(crate) hovered_tile: Option<usize>,
}

/// Where the grid's tiles were drawn, in screen points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridGeometry {
    pub left: f32,
    pub tile: egui::Vec2,
    pub gap: egui::Vec2,
}

/// Where a view should scroll this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollRequest {
    /// Show this row, scrolling as little as possible.
    Cursor(usize),
    /// Put this row at the top.
    Top(usize),
    /// Scroll to this offset from the top.
    Offset(f32),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct PopupOpened(pub Id, pub usize);

impl Default for PopupOpened {
    fn default() -> Self {
        Self(Id::unique(0), usize::MAX)
    }
}

/// What a cell of a grouped grid holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridCell {
    /// The heading of the group at this place among the groups.
    Heading(usize),
    /// The row (a position in `rows.order`).
    Entry(usize),
}

/// A grouped grid: each group starts a line, its heading in the first cell,
/// its rows after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridLayout {
    pub lines: Vec<Vec<GridCell>>,
    /// Where each row is: `(line, cell)`.
    at: Vec<(usize, usize)>,
}

impl GridLayout {
    /// The layout of `len` rows in `columns` columns, groups starting at the
    /// rows in `headings` (ascending). Rows before the first heading go
    /// first, without one.
    pub fn new(headings: &[usize], len: usize, columns: usize) -> Self {
        let columns = columns.max(1);
        let mut lines: Vec<Vec<GridCell>> = Vec::new();
        let mut at = vec![(0, 0); len];
        let mut starts: Vec<(Option<usize>, usize)> = Vec::new();
        if headings.first().is_none_or(|&first| first > 0) {
            starts.push((None, 0));
        }
        starts.extend(
            headings
                .iter()
                .enumerate()
                .map(|(group, &row)| (Some(group), row)),
        );
        for (index, &(group, start)) in starts.iter().enumerate() {
            let end = starts
                .get(index + 1)
                .map_or(len, |&(_, next)| next)
                .min(len);
            let mut line: Vec<GridCell> = group.map(GridCell::Heading).into_iter().collect();
            for (row, place) in at.iter_mut().enumerate().take(end).skip(start) {
                if line.len() == columns {
                    lines.push(std::mem::take(&mut line));
                }
                *place = (lines.len(), line.len());
                line.push(GridCell::Entry(row));
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        Self { lines, at }
    }

    /// The line row `row` is on.
    pub fn line_of(&self, row: usize) -> usize {
        self.at.get(row).map_or(0, |&(line, _)| line)
    }

    /// The row `lines` lines down (up when negative) from `from`, in the
    /// same cell or as near as that line has, past a heading.
    pub fn step(&self, from: usize, lines: isize) -> usize {
        let Some(&(line, cell)) = self.at.get(from) else {
            return from;
        };
        let last = self.lines.len().saturating_sub(1);
        let target = line.saturating_add_signed(lines).min(last);
        let cells = &self.lines[target];
        let cell = cell.min(cells.len().saturating_sub(1));
        match cells.get(cell) {
            Some(&GridCell::Entry(row)) => row,
            // A heading's cell: the group's first row beside it.
            _ => match cells.get(cell + 1) {
                Some(&GridCell::Entry(row)) => row,
                _ => from,
            },
        }
    }
}

/// The line the list draws row `row` on, after the group headings
/// (`headings`, ascending rows that start a group) above it.
pub fn line_of(headings: &[usize], row: usize) -> usize {
    row + headings.iter().filter(|&&heading| heading <= row).count()
}

/// What the list draws on `line`: a row, or (`Err`) the heading of the
/// group at that place among `headings`.
pub fn row_or_heading(headings: &[usize], line: usize) -> Result<usize, usize> {
    let mut above = 0;
    for (index, &heading) in headings.iter().enumerate() {
        match (heading + index).cmp(&line) {
            std::cmp::Ordering::Less => above += 1,
            std::cmp::Ordering::Equal => return Err(index),
            std::cmp::Ordering::Greater => break,
        }
    }
    Ok(line - above)
}

/// Where egui memory keeps the tab's open row menu.
fn popup_memory_id(tab: TabId) -> Id {
    Id::unique(("popup_opened", tab))
}

impl ViewState {
    /// The row the list draws on `line`; `None` for a heading's line.
    pub fn row_at_line(&self, line: usize) -> Option<usize> {
        row_or_heading(&self.headings, line).ok()
    }

    /// Whether the whole of row `index` was on screen when last drawn.
    #[cfg(test)]
    pub fn shows(&self, index: usize) -> bool {
        let top = (line_of(&self.headings, index) / self.columns.max(1)) as f32 * self.row_pitch;
        top >= self.scroll_y - 0.5
            && top + self.row_pitch - self.row_gap <= self.scroll_y + self.viewport_height + 0.5
    }
}

impl TabData {
    /// Takes where the view should scroll this frame: the top of a newly
    /// shown folder, a position restored by Back / Forward once loaded, or
    /// the cursor after it moved (`cursor_moved`).
    pub(crate) fn take_scroll_request(&mut self, cursor_moved: bool) -> Option<ScrollRequest> {
        if self.view.shown_path.as_ref() != Some(&self.current_path) {
            self.view.shown_path = Some(self.current_path.clone());
            if self.view.restore_row.is_none() {
                return Some(ScrollRequest::Offset(0.0));
            }
        }
        if !self.load.is_loading()
            && let Some(row) = self.view.restore_row.take()
        {
            return Some(ScrollRequest::Top(row));
        }
        cursor_moved
            .then(|| self.selection.cursor())
            .flatten()
            .map(ScrollRequest::Cursor)
    }
}

/// The next tab id a test's own tab gets; ids the core gave are never
/// given again. The app's tabs get theirs from the core.
#[cfg(test)]
static NEXT_TAB_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

#[cfg(test)]
fn next_tab_id() -> TabId {
    let id = NEXT_TAB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    TabId::new(std::num::NonZeroU32::new(id).expect("tab ids start at 1"))
}

impl TabData {
    /// Stops the watchers of a closed tab and forgets the per-tab state
    /// kept in egui memory. (What the core still read for it, the core
    /// stopped when it closed the tab.)
    pub fn release(self, ctx: &Context) {
        ctx.data_mut(|data| data.remove::<PopupOpened>(popup_memory_id(self.id)));
    }

    /// The search has an `opened:` filter, whose results change with the
    /// open history.
    pub fn filters_by_opening(&self) -> bool {
        self.search.as_ref().is_some_and(|search| {
            search
                .effective_chips()
                .iter()
                .any(|chip| matches!(chip, crate::app::search::Chip::Opened(_)))
        })
    }

    pub fn is_searching(&self) -> bool {
        self.search.as_ref().is_some_and(Search::has_query)
    }

    /// Borrow the entry visible at `visible_row` (0-based in visible order).
    /// No allocation: the row borrows the shared listing.
    pub fn entry_at(&self, visible_row: usize) -> Option<EntryRef<'_>> {
        let index = *self.rows.order.get(visible_row)? as usize;
        Some(self.rows.listing.entry(index))
    }

    pub fn total_entry_count(&self) -> usize {
        self.rows.listing.len()
    }
    /// A tab a test makes at `path`, with an id of its own.
    #[cfg(test)]
    pub fn from_path(path: &Path) -> Self {
        let path = crate::helper::local_path(path);
        let mut new = Self::blank(next_tab_id(), &path);
        new.opens = Some(path);
        new
    }

    /// egui's copy of a tab the core made, with the core's id.
    pub fn from_core(id: TabId) -> Self {
        #[cfg(test)]
        NEXT_TAB_ID.fetch_max(
            id.number().saturating_add(1),
            std::sync::atomic::Ordering::Relaxed,
        );
        Self::blank(id, Path::new(""))
    }

    fn blank(id: TabId, path: &Path) -> Self {
        let mut top_display_path = TopDisplayPath::default();
        top_display_path.build(path);
        Self {
            id,
            rows: dirfleet_core::app::SharedListing::default(),
            current_path: CurrentPath::None,
            show_hidden: false,
            display_type: DisplayType::default(),
            folder_view: dirfleet_core::app::FolderView::default(),
            search: None,
            search_view: None,
            path_edit: None,
            load: LoadState::Idle,
            top_display_path,
            selection: Selection::default(),
            core_events: Vec::new(),
            quick_look: false,
            view: ViewState::default(),
            refresh_when_shown: false,
            results: None,
            #[cfg(test)]
            opens: None,
        }
    }
}

#[allow(clippy::struct_excessive_bools)]
pub struct MyTabViewer<'a> {
    tabs: &'a mut TabStore,
    closeable: bool,
    /// The window has more than one tab, so one can move out.
    has_other_tabs: bool,
    tab_paths: Vec<PathBuf>,
    active_tab: TabId,
    focused: bool,
    assets: &'a mut AssetManager,
    cut: Arc<std::collections::HashSet<PathBuf>>,
    /// Tab-bar actions collected while drawing, applied after the dock is shown.
    tab_requests: TabRequests,
    /// Grid tooltips show full paths (search results can share names).
    show_full_paths: bool,
    /// What the core's rows add to the entries of the tabs it shows.
    core_cells: &'a std::collections::HashMap<TabId, workspace::CoreCells>,
    /// The list's columns, as the core keeps them.
    list_columns: &'a ListColumns,
    /// The window has a second pane, for the two-pane commands.
    other_pane: bool,
    /// Every tag, for the item menu.
    tags: &'a [dirfleet_core::app::TagView],
    /// Files dropped on an app go into the open history (the core's
    /// "Remember opened files").
    track_opens: bool,
}

/// Tab-bar actions that change the dock layout, which can't be done while
/// the dock is being drawn.
#[derive(Default)]
struct TabRequests {
    /// Panes whose "+" (or "New tab") was used: open a tab there.
    add: Vec<(egui_dock::NodePath, Option<PathBuf>)>,
    /// Tabs to close.
    close: Vec<TabId>,
    /// Close every tab except this one.
    close_others: Option<TabId>,
    /// Open a copy of this tab right after it.
    duplicate: Option<TabId>,
    /// Move this tab into a window of its own.
    to_new_window: Option<TabId>,
    /// Tabs the dock already took out of the layout while drawing.
    closed: Vec<TabId>,
}

const GRID_TILE_PADDING: f32 = 10.0;
const GRID_VIEW_PADDING: f32 = 8.0;

/// Captured row interaction result collected while the taffy tui borrow is active,
/// so they can be processed afterwards (when `tab` can be borrowed again).
struct RowResult {
    row_index: usize,
    response: egui::Response,
}

/// Shared per-frame setup extracted from [`MyTabViewer::grid_view`] and
/// [`MyTabViewer::list_view`]: keyboard shortcuts (toggle hidden, go to
/// parent, undoer feed) handled identically by both views, plus the per-tab
/// interaction state (open popup, favorites) loaded once instead of in each
/// view. Returns `None` when the caller should early-return (parent
/// navigation was scheduled, or the tab is still loading).
struct ViewHeader {
    tab_id: TabId,
    tab_popup_id: Id,
    opened_popup: usize,
    /// Where to scroll this frame: the moved cursor, or a folder's start or
    /// restored position.
    scroll: Option<ScrollRequest>,
    favorites: Locations,
    /// Click target behind the rows: clicking empty space clears the
    /// selection, dragging selects the items in a rectangle and
    /// right-clicking it opens the folder's menu.
    background: egui::Response,
}

/// Draws the keyboard cursor's ring: a thin inset outline, so the cursor
/// shows inside a selected row as well as on its own.
/// Tells assistive technology what a row or tile is.
fn describe_entry(response: &egui::Response, entry: &EntryRef<'_>, selected: bool) {
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, entry.file_name)
    });
}

fn draw_cursor_ring(ui: &Ui, rect: egui::Rect, radius: f32) {
    ui.painter().rect_stroke(
        rect.shrink(2.0),
        radius,
        egui::Stroke::new(1.0, ui.visuals().text_color().gamma_multiply(0.6)),
        egui::StrokeKind::Inside,
    );
}

impl MyTabViewer<'_> {
    /// The row whose cursor ring to draw: the cursor, while this view has
    /// keyboard focus and the cursor isn't simply the one selected row.
    fn cursor_ring_row(&self, tab: &TabData) -> Option<usize> {
        let cursor = tab.selection.cursor()?;
        let only_selected = tab.selection.len() == 1 && tab.selection.contains(cursor);
        (self.focused && self.active_tab == tab.id && !only_selected).then_some(cursor)
    }

    /// Selection color: the accent while this view has keyboard focus,
    /// faded otherwise, so the focused pane of a split stands out.
    fn selection_fill(&self, ui: &Ui, tab: &TabData) -> Color32 {
        let fill = ui.visuals().selection.bg_fill;
        if self.focused && self.active_tab == tab.id {
            fill
        } else {
            ui.visuals().gray_out(fill)
        }
    }

    /// The message shown in place of an empty folder, an awaiting-query
    /// Favorites/custom scope, or a zero-result search with recovery actions.
    #[allow(clippy::too_many_lines)]
    fn empty_folder_message(ui: &mut Ui, tab: &TabData) {
        let area = ui.available_rect_before_wrap();
        let rect = egui::Rect::from_center_size(
            area.center(),
            egui::vec2(area.width().min(560.0), 220.0),
        );
        let mut message = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        let palette = crate::app::ui::Palette::of(&message);
        if let Some(sv) = &tab.search_view
            && sv.awaiting_query
        {
            message.label(
                crate::app::ui::glyph(lucide_icons::Icon::Search)
                    .size(28.0)
                    .color(palette.text_weak),
            );
            message.add_space(6.0);
            message.strong(format!("Search across {}", sv.scope_name));
            message.weak("Type a name, add a filter, or pick a quick start below.");
            message.add_space(10.0);
            let tab_num = tab.id.number();
            message.horizontal_wrapped(|ui| {
                for (label, token) in [
                    ("Images", "kind:image"),
                    ("Videos", "kind:video"),
                    ("Documents", "kind:doc"),
                    ("Modified today", "modified:today"),
                    ("Over 100 MB", "size:>100mb"),
                ] {
                    if ui.button(label).clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::ToggleSearchFilter {
                                tab: tab_num,
                                token: token.to_owned(),
                            },
                        ))
                        .schedule(ui.ctx());
                    }
                }
            });
            return;
        }
        if tab.is_searching() {
            let sv = tab.search_view.as_ref();
            let scope_label = sv.map_or("this folder", |s| s.scope_name.as_str());
            message.label(
                crate::app::ui::glyph(lucide_icons::Icon::SearchX)
                    .size(26.0)
                    .color(palette.text_weak),
            );
            message.add_space(6.0);
            message.strong(format!("No matches found in {scope_label}"));
            if sv.is_some_and(|s| s.stopped) {
                message.weak("Search was stopped before finishing.");
            } else {
                message.weak("Try broadening the scope or adjusting your filters.");
            }
            message.add_space(10.0);
            let tab_num = tab.id.number();
            let has_favorites = !Locations::favorites(ui.ctx()).locations.is_empty();
            message.horizontal_wrapped(|ui| {
                if let Some(sv) = sv {
                    if sv.stopped && ui.button("Resume search").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::ResumeSearch { tab: tab_num },
                        ))
                        .schedule(ui.ctx());
                    }
                    if sv.depth <= 1 && ui.button("Include subfolders").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::SetSearchDepth {
                                tab: tab_num,
                                depth: 4,
                            },
                        ))
                        .schedule(ui.ctx());
                    } else if sv.depth > 1 && !sv.unlimited && ui.button("Search all subfolders").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::SetSearchDepth {
                                tab: tab_num,
                                depth: crate::app::search::UNLIMITED_DEPTH_U32,
                            },
                        ))
                        .schedule(ui.ctx());
                    }
                    if has_favorites
                        && sv.scope == dirfleet_core::app::SearchScope::Folder
                        && ui.button("Search Favorites").clicked()
                    {
                        TabAction::SearchInFavorites(true).schedule_tab(ui.ctx(), tab.id);
                    }
                    if sv.case_sensitive && ui.button("Turn off Match case").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::SetSearchCase {
                                tab: tab_num,
                                on: false,
                            },
                        ))
                        .schedule(ui.ctx());
                    }
                    if sv.invert && ui.button("Turn off Invert filter").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::SetSearchInvert {
                                tab: tab_num,
                                on: false,
                            },
                        ))
                        .schedule(ui.ctx());
                    }
                    if sv.skip_ignored && ui.button("Include .gitignore'd").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::SetSearchIgnored {
                                tab: tab_num,
                                on: false,
                            },
                        ))
                        .schedule(ui.ctx());
                    }
                }
                if ui.button("Clear filters").clicked() {
                    ActionToPerform::CoreEvent(Box::new(
                        dirfleet_core::app::Event::EditSearchQuery {
                            tab: tab_num,
                            text: String::new(),
                            chips: dirfleet_core::app::SharedChips::default(),
                            record: true,
                        },
                    ))
                    .schedule(ui.ctx());
                }
            });
            return;
        }
        if tab.current_path.is_trash() {
            message.weak(format!("The {} is empty", crate::fileops::trash_bin::LABEL));
            return;
        }
        if Self::access_denied(ui, tab) {
            message.weak("DirFleet doesn't have permission to open this folder");
            #[cfg(target_os = "macos")]
            if message.link("Open Privacy settings").clicked() {
                ActionToPerform::CoreEvent(Box::new(
                    dirfleet_core::app::Event::OpenDiskAccessSettings,
                ))
                .schedule(ui.ctx());
            }
            return;
        }
        message.weak("This folder is empty");
        if !tab.show_hidden {
            message.weak("Hidden items aren't shown.");
            if message.link("Show hidden items").clicked() {
                ActionToPerform::RunCommand(crate::app::keymap::Command::ToggleHidden)
                    .schedule(ui.ctx());
            }
        }
    }

    /// Whether the folder came back empty because it can't be read. Asked
    /// once per loaded listing, not every frame.
    fn access_denied(ui: &Ui, tab: &TabData) -> bool {
        let Some(path) = tab.current_path.single_path() else {
            return false;
        };
        let id = Id::unique(("access_denied", tab.id, Arc::as_ptr(&tab.rows.listing)));
        ui.data_mut(|data| {
            *data.get_temp_mut_or_insert_with(id, || {
                std::fs::read_dir(&path)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
            })
        })
    }

    /// Whether the entry was cut to the clipboard and should look dimmed.
    fn is_cut(&self, entry: &EntryRef<'_>) -> bool {
        !self.cut.is_empty() && self.cut.contains(&entry.get_path())
    }

    /// Shared header for both views. Runs the keyboard shortcuts that
    /// `grid_view` and `list_view` previously duplicated verbatim, draws the
    /// loading spinner, and loads the per-tab interaction state into a
    /// [`ViewHeader`]. Returning `None` signals the caller must early-return.
    fn begin_view(ui: &mut Ui, tab: &mut TabData) -> Option<ViewHeader> {
        if tab.load.is_loading() && tab.rows.order.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.spinner();
                ui.label(tab.load.progress().unwrap_or("Loading..."));
            });
            return None;
        }

        let tab_id = tab.id;
        let opened_popup = ui
            .ctx()
            .data(|data| data.get_temp::<PopupOpened>(popup_memory_id(tab_id)))
            .and_then(|d| {
                if egui::Popup::is_id_open(ui.ctx(), d.0) {
                    Some(d.1)
                } else {
                    None
                }
            })
            .unwrap_or(usize::MAX);
        let just_changed = std::mem::take(&mut tab.selection.just_changed);
        let scroll = tab.take_scroll_request(just_changed);
        // Registered before the rows, so rows (added later) win the hit test.
        let background = ui.interact(
            ui.available_rect_before_wrap(),
            Id::unique("view_background").with(tab_id),
            egui::Sense::click_and_drag(),
        );
        if !tab.load.is_loading() && tab.rows.order.is_empty() {
            Self::empty_folder_message(ui, tab);
        }
        Some(ViewHeader {
            background,
            tab_id,
            tab_popup_id: Id::unique(tab_id).with(1500),
            opened_popup,
            scroll,
            favorites: Locations::favorites(ui.ctx()),
        })
    }
}

impl TabViewer for MyTabViewer<'_> {
    // The dock holds only the layout; tab data lives in `Workspace::tabs`.
    type Tab = TabId;

    // A tab dragged out of the dock becomes an OS window of its own (see
    // `Workspace::take_torn_off_tabs`). The main window keeps its last tab.
    fn allowed_in_windows(&self, _tab: &mut Self::Tab) -> bool {
        self.closeable
    }

    fn closeable(&mut self, _: &mut Self::Tab) -> bool {
        self.closeable
    }

    fn on_add(&mut self, path: egui_dock::NodePath) {
        self.tab_requests.add.push((path, None));
    }

    // Middle-click and the close button are handled by egui_dock itself,
    // which calls `on_close` once per tab. Closing from the context menu is
    // applied after the dock is drawn (see `Workspace::apply_tab_requests`):
    // queuing those through `force_close` as well removed the same tab twice
    // and, once a split pane emptied, indexed a node that no longer existed.
    fn on_close(&mut self, tab: &mut Self::Tab) -> egui_dock::widgets::tab_viewer::OnCloseResponse {
        self.tab_requests.closed.push(*tab);
        egui_dock::widgets::tab_viewer::OnCloseResponse::Close
    }

    fn context_menu(&mut self, ui: &mut Ui, tab: &mut Self::Tab, path: egui_dock::NodePath) {
        let id = *tab;
        if ui.button("New tab").clicked() {
            self.tab_requests.add.push((path, None));
            ui.close();
        }
        if ui.button("Duplicate tab").clicked() {
            self.tab_requests.duplicate = Some(id);
            ui.close();
        }
        if ui
            .add_enabled(self.has_other_tabs, egui::Button::new("Move to new window"))
            .clicked()
        {
            self.tab_requests.to_new_window = Some(id);
            ui.close();
        }
        ui.separator();
        ui.add_enabled_ui(self.closeable, |ui| {
            if ui.button("Close tab").clicked() {
                self.tab_requests.close.push(id);
                ui.close();
            }
            if ui.button("Close other tabs").clicked() {
                self.tab_requests.close_others = Some(id);
                ui.close();
            }
        });
        if ui.button("Reopen closed tab").clicked() {
            crate::app::commands::ActionToPerform::RunCommand(
                crate::app::keymap::Command::ReopenClosedTab,
            )
            .schedule(ui.ctx());
            ui.close();
        }
    }

    fn id(&mut self, tab: &mut Self::Tab) -> Id {
        Id::unique(*tab)
    }

    // Returns the current `tab`'s title.
    fn title(&mut self, tab: &mut Self::Tab) -> egui_dock::egui::WidgetText {
        let Some(tab) = self.tabs.get(tab) else {
            return WidgetText::default();
        };
        // What a scan found is named after it.
        if let Some(results) = &tab.results {
            return results.title.clone().into();
        }
        if tab.is_searching() {
            tab.search
                .as_ref()
                .map(|s| format!("Searching: {}", s.value))
                .unwrap_or_default()
                .into()
        } else {
            let path = tab.current_path.get_name_from_path();
            path.into()
        }
    }
    fn scroll_bars(&self, _tab: &Self::Tab) -> [bool; 2] {
        [false, false]
    }

    /// Defines the contents of a given `tab`.
    #[allow(clippy::too_many_lines)]
    fn ui(&mut self, ui: &mut Ui, tab: &mut Self::Tab) {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!("lwa_fm::MyTabViewer::ui");
        // Taken out while drawn, so the views can borrow the viewer mutably.
        let Some(mut data) = self.tabs.remove(tab) else {
            return;
        };
        if std::mem::take(&mut data.refresh_when_shown) {
            TabAction::RequestFilesRefresh.schedule_tab(ui.ctx(), data.id);
        }
        if let Some(results) = &data.results {
            results_bar::results_bar(ui, data.id, results);
            ui.separator();
        }
        match data.display_type {
            DisplayType::List => self.list_view(ui, &mut data),
            DisplayType::Icons => self.grid_view(ui, &mut data),
        }
        self.tabs.insert(*tab, data);
    }
}

/// Every open tab, by id. The dock layout only refers to them.
pub type TabStore = foldhash::HashMap<TabId, TabData>;

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::data::files::{DirEntry, EntryType};

    use image::{Rgba, RgbaImage};
    use std::cell::RefCell;
    use std::sync::OnceLock;

    /// Build a list of [`DirEntry`] values from the project's `src/` directory.
    ///
    /// Using real filesystem entries means paths, timestamps, and sizes are all
    /// realistic, which exercises the galley-pool paths in the renderer.
    /// A fixed listing, so snapshots don't change when the source tree does.
    fn make_entries() -> Vec<DirEntry> {
        let folders = ["app", "data", "widgets"];
        let files = [
            "consts.rs",
            "helper.rs",
            "locations.rs",
            "main.rs",
            // No longer a file in src/; kept so the snapshots stay the same.
            "watcher.rs",
            "windows_tools.rs",
        ];
        folders
            .iter()
            .map(|name| {
                let mut entry = DirEntry::test_new(&format!("src/{name}"));
                entry.meta.entry_type = crate::data::files::EntryType::Directory;
                entry
            })
            .chain(
                files
                    .iter()
                    .map(|name| DirEntry::test_new(&format!("src/{name}"))),
            )
            .collect()
    }

    fn fixture_root() -> &'static std::path::Path {
        static ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();
        ROOT.get_or_init(|| {
            let root = std::env::temp_dir().join("lwa_fm_kittest_grid");
            std::fs::create_dir_all(&root).expect("grid fixture root must be created");

            for dir_name in ["Applications", "Projects", "Pictures"] {
                std::fs::create_dir_all(root.join(dir_name))
                    .expect("grid fixture directory must be created");
            }

            for (name, width, height, base) in [
                ("Zrzut ekranu 2026-03-16 o 12.45.04.png", 160, 90, [52, 152, 219, 255]),
                ("Zrzut ekranu 2026-03-09 o 13.14.58.png", 90, 160, [231, 76, 60, 255]),
                (
                    "Vacation panorama with a very descriptive title.png",
                    240,
                    72,
                    [46, 204, 113, 255],
                ),
                ("Square album art.png", 128, 128, [241, 196, 15, 255]),
            ] {
                write_png_fixture(&root.join(name), width, height, base);
            }

            for name in [
                "Old World.app",
                "Factorio save data.zip",
                "Meeting notes.txt",
                "Quarterly financial summary.pdf",
                "README.md",
                "Recording archive.rs",
                "super-extra-long filename that should truncate gracefully in the icon grid view.txt",
            ] {
                std::fs::write(root.join(name), b"fixture").expect("text fixture must be written");
            }

            root
        })
        .as_path()
    }

    fn write_png_fixture(path: &std::path::Path, width: u32, height: u32, base: [u8; 4]) {
        let mut image = RgbaImage::new(width, height);
        let max_x = width.saturating_sub(1).max(1);
        let max_y = height.saturating_sub(1).max(1);

        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let red = base[0].saturating_add(((x * 40) / max_x) as u8);
            let green = base[1].saturating_add(((y * 40) / max_y) as u8);
            let blue = base[2].saturating_sub(((x * 30) / max_x) as u8);
            *pixel = Rgba([red, green, blue, base[3]]);
        }

        image
            .save(path)
            .expect("png fixture must be generated successfully");
    }

    fn grid_entries() -> Vec<DirEntry> {
        let mut entries: Vec<_> = std::fs::read_dir(fixture_root())
            .expect("grid fixture root must exist")
            .filter_map(std::result::Result::ok)
            .filter_map(|entry| crate::data::files::dir_entry_of(&entry))
            .collect();
        entries.sort_by(|left, right| left.get_splitted_path().1.cmp(right.get_splitted_path().1));
        entries
    }

    fn long_name_entries() -> Vec<DirEntry> {
        let mut entries = grid_entries();
        entries.sort_by(|left, right| {
            right
                .get_splitted_path()
                .1
                .len()
                .cmp(&left.get_splitted_path().1.len())
        });
        entries.truncate(9);
        entries
    }

    fn mixed_thumbnail_entries() -> Vec<DirEntry> {
        let mut entries = grid_entries();
        entries.sort_by_key(|entry| {
            let name = entry.get_splitted_path().1;
            match name {
                "Vacation panorama with a very descriptive title.png" => 0,
                "Zrzut ekranu 2026-03-09 o 13.14.58.png" => 1,
                "Square album art.png" => 2,
                "Zrzut ekranu 2026-03-16 o 12.45.04.png" => 3,
                "Applications" => 4,
                "README.md" => 5,
                _ => 6,
            }
        });
        entries.truncate(8);
        entries
    }

    fn populated_tabs_from_entries(entries: &[DirEntry], display_type: DisplayType) -> Workspace {
        let path = fixture_root();
        let mut tab = TabData::from_path(path);
        tab.display_type = display_type;
        tab.set_entries(entries);
        {
            let mut tabs = Workspace::from_tabs(vec![tab]);
            tabs.focused = true;
            tabs
        }
    }

    /// Build a [`Workspace`] whose active tab is populated from `src/`.
    fn populated_tabs() -> Workspace {
        let path = std::path::Path::new("src");
        let mut tab = TabData::from_path(path);
        tab.set_entries(&make_entries());
        {
            let mut tabs = Workspace::from_tabs(vec![tab]);
            tabs.focused = true;
            tabs
        }
    }

    /// Draw one frame of the dock view, seeding galley pools and draining commands.
    fn draw_frame(
        ui: &mut egui::Ui,
        my_tabs: &mut Workspace,
        assets: &RefCell<crate::app::assets::AssetManager>,
    ) {
        draw_frame_with_selection(ui, my_tabs, None, assets);
    }

    fn draw_frame_with_selection(
        ui: &mut egui::Ui,
        my_tabs: &mut Workspace,
        selected_fields: Option<&[usize]>,
        assets: &RefCell<crate::app::assets::AssetManager>,
    ) {
        let ctx = ui.ctx().clone();
        crate::app::ui::configure_test(&ctx, false);
        ctx.set_theme(egui::Theme::Dark);
        // The UI harness adds an outer margin; paint it like the full-window panel.
        ui.painter().with_clip_rect(ctx.content_rect()).rect_filled(
            ctx.content_rect(),
            0.0,
            ctx.global_style().visuals.panel_fill,
        );
        FILE_NAME_POOL.with_borrow_mut(LruCache::clear);
        FOLDER_NAME_POOL.with_borrow_mut(LruCache::clear);
        text_fit::clear_pool();
        TIME_POOL.with_borrow_mut(LruCache::clear);
        SIZES_POOL.with_borrow_mut(LruCache::clear);
        TEXT_CACHE_STYLE.with_borrow_mut(|style| *style = None);
        let mut assets = assets.borrow_mut();
        assets.poll_results(&ctx);
        {
            if let Some(indices) = selected_fields {
                my_tabs
                    .get_current_tab()
                    .expect("missing active tab")
                    .selection
                    .set_rows(indices.iter().copied());
            }
            my_tabs.ui(ui, &mut assets);
        }
        assets.wait_for_idle(&ctx);

        // Drain the command queue so it does not fill up across frames.
        while crate::app::commands::pop(&ctx).is_some() {}
        // Asset decoding is intentionally asynchronous. Give workers a small,
        // deterministic opportunity to finish between synthetic frames so
        // snapshots do not depend on host scheduling speed.
    }

    /// Has `assets` draw each picture of the fixture as the core's thumbnail
    /// of it (the picture itself stands in for the file the core makes), and
    /// steps `harness` until all of them are decoded.
    fn settle_thumbnails(
        harness: &mut egui_kittest::Harness<'_, Workspace>,
        assets: &RefCell<crate::app::assets::AssetManager>,
    ) {
        let pictures: Vec<String> = std::fs::read_dir(fixture_root())
            .expect("fixture")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let media = pictures
            .iter()
            .map(|file| {
                let made = crate::app::assets::CoreMedia {
                    stills: vec![(dirfleet_core::app::PREVIEW_EDGE, file.clone())],
                    ..Default::default()
                };
                (std::path::PathBuf::from(file), made)
            })
            .collect();
        assets
            .borrow_mut()
            .pin_core_media(std::sync::Arc::new(media));
        let shown: Vec<String> = {
            let tab = harness.state_mut().get_current_tab().expect("a tab");
            tab.rows
                .order
                .iter()
                .map(|&entry| tab.rows.listing.name(entry as usize).to_owned())
                .collect()
        };
        let wanted: Vec<&String> = pictures
            .iter()
            .filter(|file| {
                std::path::Path::new(file.as_str())
                    .file_name()
                    .is_some_and(|name| shown.iter().any(|shown| *shown == *name.to_string_lossy()))
            })
            .collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !wanted
            .iter()
            .all(|file| assets.borrow().holds_texture(file))
        {
            assert!(
                std::time::Instant::now() < deadline,
                "thumbnails never came"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
            harness.run_steps(1);
        }
        harness.run_steps(2);
    }

    #[test]
    fn large_list_only_lays_out_virtualized_file_names() {
        let _guard = egui_mev_test::snapshot_lock();
        FILE_NAME_LAYOUT_COUNT.store(0, std::sync::atomic::Ordering::Relaxed);
        let entries: Vec<DirEntry> = (0..10_000)
            .map(|index| DirEntry::test_new(&format!("/virtual/file_{index:05}.txt")))
            .collect();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(900.0, 500.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs_from_entries(&entries, DisplayType::List),
            );

        harness.run_steps(1);

        let layouts = FILE_NAME_LAYOUT_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            layouts < 256,
            "virtualized list laid out {layouts} names for 10,000 entries"
        );
        FILE_NAME_POOL.with_borrow(|pool| assert!(pool.len() < 64));
    }

    /// Frame-time baseline for large listings. Run with
    /// `cargo test --release perf_ -- --ignored --nocapture`.
    /// `LWA_PERF_N` overrides the entry count (default 100k).
    fn perf_frame_time(display_type: DisplayType, select_all: bool) {
        let _guard = egui_mev_test::snapshot_lock();
        let count = crate::app::perf_tests::perf_count(100_000);
        let entries: Vec<DirEntry> = (0..count)
            .map(|index| DirEntry::test_new(&format!("/virtual/file_{index:06}.txt")))
            .collect();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let selection: Option<Vec<usize>> = select_all.then(|| (0..count).collect());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(1100.0, 720.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| {
                    let ctx = ui.ctx().clone();
                    crate::app::ui::configure_test(&ctx, false);
                    if let Some(indices) = &selection {
                        let tab = my_tabs.get_current_tab().expect("missing active tab");
                        if tab.selection.is_empty() {
                            tab.selection.set_rows(indices.iter().copied());
                        }
                    }
                    let mut assets = assets.borrow_mut();
                    assets.begin_frame();
                    assets.poll_results(&ctx);
                    my_tabs.ui(ui, &mut assets);
                    assets.end_frame();
                    while crate::app::commands::pop(&ctx).is_some() {}
                },
                populated_tabs_from_entries(&entries, display_type),
            );
        // Warm galley pools and icon requests before measuring.
        harness.run_steps(5);
        let frames = 50;
        let started = std::time::Instant::now();
        for _ in 0..frames {
            harness.run_steps(1);
        }
        let per_frame = started.elapsed() / frames;
        eprintln!(
            "perf frame {display_type:?} entries={count} select_all={select_all}: {per_frame:?}/frame"
        );
    }

    #[test]
    #[ignore = "performance baseline; run explicitly"]
    fn perf_list_view_frame() {
        perf_frame_time(DisplayType::List, false);
    }

    #[test]
    #[ignore = "performance baseline; run explicitly"]
    fn perf_list_view_frame_all_selected() {
        perf_frame_time(DisplayType::List, true);
    }

    #[test]
    #[ignore = "performance baseline; run explicitly"]
    fn perf_grid_view_frame_all_selected() {
        perf_frame_time(DisplayType::Icons, true);
    }

    // ── Snapshot: dock view at a standard desktop width ──────────────────────

    #[test]
    fn test_dock_view_wide() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(900.0, 500.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs(),
            );

        harness.run_steps(12);
        harness.snapshot("dock_view_wide");
    }

    // ── Snapshot: dock view at a narrow width (split-pane scenario) ───────────
    //
    // Before the fix the name column had `min_size.width = 260 px` and the grid
    // had `overflow.x = Visible`, which forced cells to bleed outside the panel
    // at this width.  The snapshot now shows text clipped with "…" instead.

    #[test]
    fn test_dock_view_narrow() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(350.0, 500.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs(),
            );

        harness.run_steps(12);
        harness.snapshot("dock_view_narrow");
    }

    // ── Snapshot: dock view with long / duplicated names (ellipsis stress) ────

    #[test]
    fn test_dock_view_long_names() {
        let _guard = egui_mev_test::snapshot_lock();
        // Duplicate entries so we get more rows and more truncation to render.
        let entries = make_entries();
        let all: Vec<DirEntry> = entries
            .iter()
            .chain(entries.iter())
            .take(20)
            .cloned()
            .collect();

        let path = std::path::Path::new("src");
        let mut tab = TabData::from_path(path);
        tab.set_entries(&all);
        let my_tabs = {
            let mut tabs = Workspace::from_tabs(vec![tab]);
            tabs.focused = false;
            tabs
        };

        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(400.0, 600.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                my_tabs,
            );

        harness.run_steps(12);
        harness.snapshot("dock_view_long_names");
    }

    // ── Snapshot: empty tab (no entries) ─────────────────────────────────────

    #[test]
    fn test_dock_view_empty_tab() {
        let _guard = egui_mev_test::snapshot_lock();
        let tab = TabData::from_path(std::path::Path::new("src"));
        let my_tabs = {
            let mut tabs = Workspace::from_tabs(vec![tab]);
            tabs.focused = false;
            tabs
        };

        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(700.0, 400.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                my_tabs,
            );

        harness.run_steps(12);
        harness.snapshot("dock_view_empty_tab");
    }

    #[test]
    fn test_dock_view_icons_wide() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(960.0, 620.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs_from_entries(&grid_entries(), DisplayType::Icons),
            );

        harness.run_steps(12);
        settle_thumbnails(&mut harness, &assets);
        harness.snapshot("dock_view_icons_wide");
    }

    #[test]
    fn test_dock_view_icons_narrow() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(420.0, 620.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs_from_entries(&grid_entries(), DisplayType::Icons),
            );

        harness.run_steps(12);
        harness.snapshot("dock_view_icons_narrow");
    }

    #[test]
    fn test_dock_view_icons_long_names() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(620.0, 700.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs_from_entries(&long_name_entries(), DisplayType::Icons),
            );

        harness.run_steps(24);
        settle_thumbnails(&mut harness, &assets);
        harness.snapshot("dock_view_icons_long_names");
    }

    #[test]
    fn test_dock_view_icons_mixed_thumbnails() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(820.0, 520.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                populated_tabs_from_entries(&mixed_thumbnail_entries(), DisplayType::Icons),
            );

        harness.run_steps(24);
        settle_thumbnails(&mut harness, &assets);
        harness.snapshot("dock_view_icons_mixed_thumbnails");
    }

    #[test]
    fn test_dock_view_icons_empty_tab() {
        let _guard = egui_mev_test::snapshot_lock();
        let mut tab = TabData::from_path(fixture_root());
        tab.display_type = DisplayType::Icons;
        let my_tabs = {
            let mut tabs = Workspace::from_tabs(vec![tab]);
            tabs.focused = false;
            tabs
        };

        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(720.0, 420.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                my_tabs,
            );

        harness.run_steps(12);
        harness.snapshot("dock_view_icons_empty_tab");
    }

    #[test]
    fn test_dock_view_icons_selected() {
        let _guard = egui_mev_test::snapshot_lock();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(egui::Vec2::new(960.0, 620.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| {
                    draw_frame_with_selection(ui, my_tabs, Some(&[2]), &assets);
                },
                populated_tabs_from_entries(&grid_entries(), DisplayType::Icons),
            );

        harness.run_steps(24);
        settle_thumbnails(&mut harness, &assets);
        harness.snapshot("dock_view_icons_selected");
    }

    /// Two panes: `[a, b]` on the left, `[c]` alone on the right, as after
    /// dragging a tab to the right edge.
    fn split_tabs() -> (Workspace, [TabId; 3]) {
        let [a, b, c] = ["src", "src/app", "src/data"].map(|folder| {
            let mut tab = TabData::from_path(Path::new(folder));
            tab.current_path = CurrentPath::One(folder.into());
            tab
        });
        let ids = [a.id, b.id, c.id];
        let mut tabs = Workspace::from_tabs(vec![a, b]);
        tabs.focused = true;
        tabs.split_right(c);
        (tabs, ids)
    }

    #[test]
    fn closing_lone_tab_of_split_pane_keeps_the_rest() {
        let _guard = egui_mev_test::snapshot_lock();
        let (mut tabs, [a, b, c]) = split_tabs();
        tabs.apply_tab_requests(TabRequests {
            close: vec![c, c],
            ..TabRequests::default()
        });
        assert_eq!(tabs.get_tab_ids(), vec![a, b]);
        // Closed once: one Reopen brings it back, a second finds nothing.
        tabs.reopen_closed_tab();
        tabs.reopen_closed_tab();
        assert_eq!(tabs.get_tab_ids().len(), 3);
    }

    /// Middle-clicking the lone tab of a split pane used to queue its removal
    /// twice and panic once the pane was gone.
    #[test]
    fn middle_click_closes_lone_tab_of_split_pane() {
        let _guard = egui_mev_test::snapshot_lock();
        let (tabs, [a, b, _]) = split_tabs();
        let assets = RefCell::new(crate::app::assets::AssetManager::default());
        let mut harness = egui_kittest::Harness::builder()
            // egui_dock 0.23 reports its separators as Splitter without a name;
            // egui_kittest 0.38's accessibility check rejects that upstream gap.
            .with_accessibility_check(false)
            .with_size(egui::Vec2::new(900.0, 500.0))
            .build_ui_state(
                |ui, my_tabs: &mut Workspace| draw_frame(ui, my_tabs, &assets),
                tabs,
            );
        harness.run_steps(2);
        // Tab buttons carry no accessibility label: aim at the start of the
        // right pane's tab bar, where its only tab is.
        let pane = harness
            .state_mut()
            .dock_mut()
            .iter_leaves()
            .map(|(_, leaf)| leaf.rect)
            .max_by(|l, r| l.left().total_cmp(&r.left()))
            .expect("two panes");
        let pos = pane.left_top() + egui::vec2(20.0, 12.0);
        harness.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Middle,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run_steps(1);
        }
        harness.run_steps(2);
        assert_eq!(harness.state_mut().get_tab_ids(), vec![a, b]);
    }

    #[test]
    fn close_others_across_split_panes() {
        let _guard = egui_mev_test::snapshot_lock();
        let (mut tabs, [a, b, c]) = split_tabs();
        tabs.apply_tab_requests(TabRequests {
            close_others: Some(b),
            ..TabRequests::default()
        });
        assert_eq!(tabs.get_tab_ids(), vec![b]);
        assert!(tabs.get_tab_by_id(a).is_none() && tabs.get_tab_by_id(c).is_none());
        // The last tab stays open.
        tabs.close_tab(b);
        assert_eq!(tabs.get_tab_ids(), vec![b]);
    }

    // ── Unit: DirEntry constructed from real fs has correct entry type ────────

    #[test]
    fn test_dir_entry_entry_type() {
        let entries = make_entries();
        assert!(!entries.is_empty(), "src/ must contain at least one entry");
        for entry in entries.iter().filter(|entry| entry.get_path().exists()) {
            let path = entry.get_path();
            if path.is_file() {
                assert!(
                    entry.is_file(),
                    "Expected file entry for {}",
                    path.display()
                );
            } else {
                assert!(
                    !entry.is_file(),
                    "Expected directory entry for {}",
                    path.display()
                );
                assert_eq!(
                    entry.meta.entry_type,
                    EntryType::Directory,
                    "Entry type mismatch for {}",
                    path.display()
                );
            }
        }
    }
}

#[cfg(test)]
mod heading_tests {
    use super::{GridCell, GridLayout, line_of, row_or_heading};

    #[test]
    fn a_grouped_grid_starts_each_group_on_a_line_under_its_heading() {
        use GridCell::{Entry as E, Heading as H};
        // Groups of 4 rows (0..4) and 2 rows (4..6), three columns.
        let layout = GridLayout::new(&[0, 4], 6, 3);
        assert_eq!(
            layout.lines,
            [
                vec![H(0), E(0), E(1)],
                vec![E(2), E(3)],
                vec![H(1), E(4), E(5)],
            ]
        );
        // Down keeps the cell, past the heading, or as near as the line has.
        assert_eq!(
            layout.step(0, 1),
            3,
            "row 0 is in the second cell, as row 3 is"
        );
        assert_eq!(
            layout.step(1, 1),
            3,
            "row 1's cell is past row 3's line: its last"
        );
        assert_eq!(
            layout.step(2, 1),
            4,
            "under row 2 is the heading: the row beside it"
        );
        assert_eq!(
            layout.step(5, -1),
            3,
            "row 3's line is short: its last cell"
        );
        assert_eq!(layout.step(0, -1), 0, "nothing above the first line");
        assert_eq!(
            layout.step(3, 5),
            4,
            "down past the end: the same cell of the last line"
        );
        assert_eq!(layout.line_of(4), 2);
        // Rows before the first heading go first, under none.
        let layout = GridLayout::new(&[2], 4, 2);
        assert_eq!(
            layout.lines,
            [vec![E(0), E(1)], vec![H(0), E(2)], vec![E(3)]]
        );
    }

    #[test]
    fn group_headings_take_lines_of_their_own_before_their_rows() {
        // Groups start at rows 0 and 3: lines are H, 0, 1, 2, H, 3, 4.
        let headings = [0, 3];
        let lines: Vec<Result<usize, usize>> =
            (0..7).map(|line| row_or_heading(&headings, line)).collect();
        assert_eq!(lines, [Err(0), Ok(0), Ok(1), Ok(2), Err(1), Ok(3), Ok(4)]);
        for row in 0..5 {
            assert_eq!(row_or_heading(&headings, line_of(&headings, row)), Ok(row));
        }
        assert_eq!(row_or_heading(&[], 4), Ok(4), "ungrouped: lines are rows");
    }
}
