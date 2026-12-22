//! What the shells draw: every window, each with its visible tabs' rows.
use super::{
    AccessView, ActivityView, BatchRenameView, ChildrenView, Column, CommandView, ComparePair,
    CompressView, ConflictView, ConnectView, CrumbView, DriveStatusView, EjectConfirmView,
    FilterGroup, FlatLayout, FolderView, GoToView, GroupBy, HostKeyView, IconSizeChoice,
    InspectorView, KeymapView, Listing, LocationView, OperationView, OtherPane, PaletteView,
    PasswordView, PluginActionView, PluginBarView, PluginFormView, PluginJobView,
    PluginResultsView, PluginSectionView, PluginShortcutView, PluginsView, RenameView, ResultsView,
    RowRange, SavedBadge, SavedSearchView, SearchHelpRow, SearchView, SelectPatternView, Settings,
    SharedOperations, SidebarSectionView, Sort, TagColor, TagDraftView, TagView, TextRange,
    ThumbnailChoice, ThumbnailPickerView, ToastView, TransferTarget, TrashInfo, WindowFrame,
};
use facet::Facet;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Every window, each with only its visible tab's rows.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct ViewModel {
    /// What file operations did, for Rust shells. Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub shared_operations: SharedOperations,
    /// The egui app's side panels. Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub panels: super::PanelLayout,
    /// The favorites, in the user's order, for Rust shells. Never
    /// serialized: other shells draw them from each window's sidebar.
    #[serde(skip)]
    #[facet(skip)]
    pub favorites: Vec<super::Bookmark>,
    /// The recent folders, newest first, for Rust shells. Never
    /// serialized, as `favorites`.
    #[serde(skip)]
    #[facet(skip)]
    pub recent: Vec<String>,
    /// Every sidebar section, top to bottom, and the collapsed ones, for
    /// Rust shells. Never serialized, as `favorites`.
    #[serde(skip)]
    #[facet(skip)]
    pub sidebar_order: Vec<super::SidebarSection>,
    #[serde(skip)]
    #[facet(skip)]
    pub collapsed_sections: Vec<super::SidebarSection>,
    /// The plugin jobs that ended last, newest first, for Rust shells.
    /// Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub plugin_finished_jobs: Vec<super::FinishedPluginJobView>,
    /// Plugin results kept from ended runs and not shown, for Rust shells.
    /// Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub plugin_kept_results: Vec<super::KeptResultsView>,
    /// Each folder's own view, by the path its tab is keyed by
    /// ([`super::TRASH_VIEW`] for the Trash), for Rust shells; a folder
    /// without one has `folder_defaults`. Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub folder_views: std::sync::Arc<std::collections::BTreeMap<String, super::FolderView>>,
    /// The list's columns as kept, for Rust shells that lay them out
    /// themselves. Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub list_columns: crate::columns::ListColumns,
    pub windows: Vec<WindowView>,
    /// Every sort, in menu order, with its label.
    pub sorts: Vec<SortChoice>,
    /// Every way of grouping, in menu order, with its label.
    pub groupings: Vec<GroupChoice>,
    /// The list view's columns, in order, Name first.
    pub columns: Vec<ColumnView>,
    /// The columns that can be shown or hidden, in menu order.
    pub optional_columns: Vec<ColumnChoice>,
    pub trash: TrashInfo,
    /// The preset filters a search offers.
    pub search_filters: Vec<FilterGroup>,
    /// Short messages, newest last, each until it expires or `DismissToast`.
    pub toasts: Vec<ToastView>,
    pub inspector_shown: bool,
    pub settings: Settings,
    /// Every command with its label and shortcut.
    pub commands: Vec<CommandView>,
    pub palette: Option<PaletteView>,
    pub saved_searches: Vec<SavedSearchView>,
    /// The saved searches themselves, for a shell in Rust whose editor
    /// edits their folders too (the egui app). Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub saved_list: Vec<super::SharedSavedSearch>,
    pub icon_sizes: Vec<IconSizeChoice>,
    /// The view of folders without their own.
    pub folder_defaults: FolderView,
    /// File operations still running.
    pub operations: Vec<OperationView>,
    /// Finished operations, newest first (the last 30).
    pub activity: Vec<ActivityView>,
    /// Ejecting a drive waits for this question's answer.
    pub eject_confirm: Option<EjectConfirmView>,
    /// The search syntax, for the search bar's help.
    pub search_help: Vec<SearchHelpRow>,
    /// Recent search queries, newest first.
    pub recent_searches: Vec<super::RecentSearchView>,
    /// Full Disk Access, the terminal check and About, for the banner and
    /// Settings.
    pub access: AccessView,
    /// Items cut to the clipboard and not pasted yet ("3 cut").
    pub cut_count: u32,
    /// The "Choose thumbnail" dialog, while open.
    pub thumbnail_picker: Option<ThumbnailPickerView>,
    /// Settings ▸ Plugins.
    pub plugins: PluginsView,
    /// A plugin action's form, while open.
    pub plugin_form: Option<PluginFormView>,
    /// Plugin jobs running or waiting, oldest first.
    pub plugin_jobs: Vec<PluginJobView>,
    /// Plugin actions bound to shortcuts, for the menu bar.
    pub plugin_shortcuts: Vec<PluginShortcutView>,
    /// The keyboard settings: what is being recorded, refused or asked.
    pub keymap: KeymapView,
    /// The tags, in the user's order.
    pub tags: Vec<TagView>,
    /// The tag editor, while it is open.
    pub tag_draft: Option<TagDraftView>,
    /// A plugin's results dialog, while shown.
    pub plugin_results: Option<PluginResultsView>,
    /// What Undo and Redo would do ("rename"), when they can.
    pub undo: Option<String>,
    pub redo: Option<String>,
    /// A copy or move waiting for the user to say how clashing names go.
    pub conflict: Option<ConflictView>,
    /// An archive asks for its password.
    pub archive_password: Option<PasswordView>,
    /// The dialog that connects to a server, while it is open.
    pub connect: Option<ConnectView>,
    /// A server showed a key nobody accepted yet.
    pub host_key: Option<HostKeyView>,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ColumnView {
    pub column: Column,
    pub title: String,
    /// Points; 0 for Name, which takes the space left.
    pub width: u32,
    pub right_aligned: bool,
    /// The sort clicking the header chooses, if any.
    pub sort: Option<Sort>,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ColumnChoice {
    pub column: Column,
    pub title: String,
    pub shown: bool,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SortChoice {
    pub sort: Sort,
    pub label: String,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GroupChoice {
    pub group: GroupBy,
    pub label: String,
}

/// A run of a tab's rows under one heading.
#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GroupView {
    pub label: String,
    pub first_row: u32,
    pub count: u32,
}

impl ViewModel {
    pub fn window(&self, id: u32) -> Option<&WindowView> {
        self.windows.iter().find(|window| window.id == id)
    }
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WindowView {
    pub id: u32,
    /// Every tab of the window, pane by pane.
    pub tabs: Vec<TabTitle>,
    /// The focused tab.
    pub active: TabViewModel,
    /// Each pane: its tabs and the one it shows.
    pub panes: Vec<PaneView>,
    /// How the panes are arranged; tabs by number.
    pub layout: FlatLayout,
    pub group: Option<u32>,
    /// Where the window was on screen, for the shell to put it back.
    pub frame: Option<WindowFrame>,
    /// The window's sidebar: rows mark what its focused tab shows.
    pub sidebar: Vec<SidebarSectionView>,
    /// The two folders `CompareFolders` would compare: the one the focused
    /// pane shows and the next pane's, the one further left first. `None`
    /// unless both are folders of this machine, neither inside the other.
    pub compare: Option<ComparePair>,
    /// The pane the two-pane commands act with: the one after the focused
    /// pane. `None` in a window of one pane.
    pub other_pane: Option<OtherPane>,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PaneView {
    pub tabs: Vec<TabTitle>,
    pub shown: TabViewModel,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TabTitle {
    pub id: u32,
    pub title: String,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "what a shell draws, flag by flag"
)]
pub struct TabViewModel {
    pub id: u32,
    pub path: String,
    /// What sort of place `path` is, and what can be done there.
    pub location: LocationView,
    /// Extract has something to take: archives are selected, or the tab is
    /// inside one.
    pub can_extract: bool,
    /// The Compress dialog, while it is open.
    pub compress: Option<CompressView>,
    pub title: String,
    /// How the folder is shown.
    pub view: FolderView,
    /// Where Back, Forward and Up can go.
    pub nav: NavView,
    /// Scroll so this row shows, when `scroll_count` changes (Back and
    /// Forward return to where you were).
    pub scroll_to: Option<u32>,
    pub scroll_count: u32,
    /// `scroll_to` is the row to put at the top of the view (Back and
    /// Forward return there), for a shell in Rust; otherwise the row is
    /// brought into view. Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub scroll_top: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// The folder couldn't be read for lack of permission: the shell offers
    /// the Privacy settings.
    pub denied: bool,
    /// What a search through subfolders is doing ("Scanning 12 folders…").
    pub progress: String,
    pub total_rows: u32,
    /// When nothing is shown: how many entries are hidden items, so the
    /// shell can offer to show them. 0 otherwise.
    pub hidden_count: u32,
    /// The tab shows the Trash: its Modified column holds deletion times.
    pub in_trash: bool,
    /// The batch rename dialog, while it is open.
    pub batch_rename: Option<BatchRenameView>,
    /// The plugin actions the item menu offers for the selection.
    pub plugin_actions: Vec<PluginActionView>,
    /// The plugin actions on the folder, for the empty area's menu.
    pub folder_plugin_actions: Vec<PluginActionView>,
    /// The plugin actions the command palette offers in this tab: on its
    /// selection, or its folder without one. For Rust shells, whose palette
    /// is their own; never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub palette_plugin_actions: Vec<PluginActionView>,
    /// Plugins' segments of the bar below the folder.
    pub plugin_bar: Vec<PluginBarView>,
    /// Plugins' inspector sections for the selection, while the inspector
    /// is shown.
    pub plugin_sections: Vec<PluginSectionView>,
    /// The drive the folder is on: free space, details, eject.
    pub drive_status: Option<DriveStatusView>,
    /// Where Move to / Copy to can send the selection.
    pub transfer_targets: Vec<TransferTarget>,
    /// The tab's search, while it is open.
    pub search: Option<SearchView>,
    /// Results come from several folders: rows fill `folder`, and lists
    /// show the Folder column.
    pub show_folder: bool,
    /// File contents are searched: rows fill `matched`, and lists show the
    /// Match column.
    pub show_match: bool,
    /// The groups the rows are in, first to last, each with its heading;
    /// empty when the view does not group. Together they hold every row.
    pub groups: Vec<GroupView>,
    /// The tab shows what a scan found rather than a folder: `path` is
    /// empty, every row fills `folder` with the whole of its folder, and
    /// `groups` are the sets found.
    pub results: Option<ResultsView>,
    /// The row being renamed in place.
    pub renaming: Option<RenameView>,
    /// The path bar's crumbs, from the anchor on.
    pub crumbs: Vec<CrumbView>,
    /// The folders above the anchor, for its menu.
    pub crumbs_above: Vec<CrumbView>,
    pub children: Option<ChildrenView>,
    pub goto: Option<GoToView>,
    /// The Select by Pattern dialog, while it is open.
    pub select_pattern: Option<SelectPatternView>,
    /// The tags every selected item has, for menus to mark.
    pub selection_tags: Vec<u32>,
    /// The selection described, while the inspector is shown.
    pub inspector: Option<InspectorView>,
    /// The saved search the tab's search came from.
    pub saved: Option<SavedBadge>,
    /// The selected rows, as ranges over every row.
    pub selection: Vec<RowRange>,
    pub selected_count: u32,
    /// The row keyboard navigation moves from.
    pub cursor: Option<u32>,
    /// The position of `rows[0]`.
    pub first_row: u32,
    pub rows: Vec<RowView>,
    /// Every entry and the order they show in, for a shell in Rust that
    /// draws from the listing itself (the egui app). Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub shared: SharedListing,
    /// The folders shown instead of the tab's own (the favorites, or what
    /// `SetScope` gave), for a shell in Rust. Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub scope: Vec<String>,
    /// The tab's whole search, for a shell in Rust that edits it with its
    /// own widgets (the egui app). Never serialized.
    #[serde(skip)]
    #[facet(skip)]
    pub query: super::SharedSearch,
    /// The single local script selected in a Windows pane.
    #[serde(skip)]
    #[facet(skip)]
    pub bash_script: Option<super::BashScript>,
}

/// A tab's listing and its shown order, shared without copying the entries.
/// Opaque to facet and skipped by serde: it never leaves Rust.
#[derive(Clone, Debug, Default, Facet)]
#[facet(opaque)]
pub struct SharedListing {
    pub listing: Arc<Listing>,
    /// The entries shown, as indices into `listing`, in display order.
    pub order: Arc<[u32]>,
}

impl PartialEq for SharedListing {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.listing, &other.listing) && self.order == other.order
    }
}

impl Eq for SharedListing {}

#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools, reason = "one flag per button")]
pub struct NavView {
    pub back: bool,
    pub forward: bool,
    pub up: bool,
}

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RowView {
    pub index: u32,
    pub name: String,
    pub is_dir: bool,
    /// The text of each column after Name, in `ViewModel::columns` order.
    pub cells: Vec<String>,
    pub selected: bool,
    /// Where the name matches the search's words.
    pub highlights: Vec<TextRange>,
    /// Cut to the clipboard: drawn dimmed until pasted.
    pub cut: bool,
    /// A video's thumbnail can be chosen (and was).
    pub thumbnail_choice: ThumbnailChoice,
    /// The entry's folder, below the tab's, when `show_folder`.
    pub folder: String,
    /// The thumbnail's image file, or "" while there is none.
    pub thumbnail: String,
    /// The animated GIF to play instead, for the grid tile that plays, or "".
    pub animation: String,
    /// The exact dates the columns show as "3 days ago", one per line; ""
    /// until the time is known and dates show exactly anyway.
    pub tooltip: String,
    /// A file's size, for the line under large grid tiles ("" for folders;
    /// search results show `folder` there instead).
    pub detail: String,
    /// The first line of the file that the content search matched, or "".
    pub matched: String,
    /// That line's number, from 1; 0 when there is none.
    pub matched_line: u32,
    /// Where in `matched` the search's text is.
    pub matched_highlights: Vec<TextRange>,
    /// The colours of the item's tags, in the tags' order.
    pub tags: Vec<TagColor>,
}
