//! Everything that can happen to the app: what the user does in a shell,
//! and what the effects answer. The order of the variants is part of the
//! bridge's format (`tests/scripts/*.events.bin`): a new one goes after the
//! last one that is serialized, never between two.
use super::{
    ActivatedPlugins, AdoptedTab, Algorithm, ArchiveFormat, BatchFields, BatchSources, Bookmark,
    ChildDirsOutput, ClipboardDone, Column, CommandId, CompareUpdate, ConflictChoice, Conflicts,
    ConnectFields, ConnectOutput, Difference, DiskAccess, DisplayType, DriveList, DuplicatesUpdate,
    EjectDone, FileOpUpdate, FlatLayout, FolderView, GroupBy, HashUpdate, Keep, ListDirOutput,
    LoadedState, Materialized, MediaNotice, Ordered, PickFolderOutput, PluginNotice, PluginsFound,
    Secret, Settings, ShellOperation, Side, SidebarSection, Sort, SystemDone, TabTarget, TagColor,
    Tagged, TaggedListing, ThumbnailChoices, ThumbnailOutcome, TrashDone, VideoTiming, WalkUpdate,
    WatchEvent, WindowFrame,
};
use facet::Facet;
use serde::{Deserialize, Serialize};

#[derive(Facet, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub enum Event {
    /// The shell is up: restore the saved windows, or open one at `home`.
    /// `open`, a folder the app was started with, replaces the saved windows.
    Started {
        open: Option<String>,
        home: String,
    },
    /// The app is quitting: windows closing from now on stay saved.
    Quitting,
    /// Open a window with one tab, showing `path` when given. The shell is
    /// told the new window's id with [`OpenWindow`].
    NewWindow {
        path: Option<String>,
    },
    /// The user closed this window.
    WindowClosed {
        window: u32,
    },
    /// A tab at the end of the window's focused pane, showing `path`, or the
    /// focused tab's folder without one.
    NewTab {
        window: u32,
        path: Option<String>,
    },
    /// Close a tab, keeping its folder for Reopen. The first window keeps
    /// its last tab; another window closes with its last tab.
    CloseTab {
        tab: u32,
    },
    /// Show a tab in its pane and focus it.
    ActivateTab {
        tab: u32,
    },
    /// A copy of the tab right after it.
    DuplicateTab {
        tab: u32,
    },
    /// Close every other tab of the tab's window.
    CloseOtherTabs {
        tab: u32,
    },
    /// Open the most recently closed tab again, in this window.
    ReopenClosedTab {
        window: u32,
    },
    /// Show the next (or previous) tab of the focused pane, wrapping around.
    CycleTab {
        window: u32,
        forward: bool,
    },
    /// Show tab `number` (from 1) of the focused pane; 9 is the last.
    GoToTab {
        window: u32,
        number: u8,
    },
    /// Move the tab into a new pane on `side` of its pane.
    SplitTab {
        tab: u32,
        side: Side,
    },
    /// A copy of the tab in a new pane on `side` of its pane: how a window
    /// with one tab (every Mac window) gets a second pane.
    SplitNew {
        tab: u32,
        side: Side,
    },
    /// Open the most recently closed tab again in a window of its own (a
    /// native tab, on the Mac).
    ReopenClosedAsWindow,
    /// The split at `split` (in the window's flat layout) was dragged.
    ResizeSplit {
        window: u32,
        split: u32,
        permille: u16,
    },
    MoveTab {
        tab: u32,
        to: TabTarget,
    },
    /// The shell rearranged the window's tabs itself (egui after a drag).
    SetLayout {
        window: u32,
        layout: FlatLayout,
    },
    /// A window of tabs the shell made itself, with the ids it chose (egui
    /// makes its tabs before showing them), focused on the tab at `active`.
    AdoptWindow {
        tabs: Vec<AdoptedTab>,
        active: u32,
    },
    /// A tab the shell made itself, at the end of the window's focused pane.
    AdoptTab {
        window: u32,
        tab: AdoptedTab,
    },
    /// egui's rule for closing its main (first) window while others are open:
    /// the first window takes over the second's tabs, and the second closes.
    CloseFirstWindow,
    /// The window joined (or left) a native tab group (the Mac's).
    WindowGrouped {
        window: u32,
        group: Option<u32>,
    },
    /// The window came to the front: folders shown by when items were
    /// opened are read again, since other apps may have opened some.
    WindowFocused {
        window: u32,
    },
    /// The window moved or was resized; kept to put it back next time.
    WindowFramed {
        window: u32,
        frame: WindowFrame,
    },
    /// Move a sidebar section to where `to` is.
    MoveSidebarSection {
        section: SidebarSection,
        to: SidebarSection,
    },
    /// Run the saved search `id` in a new window (on the Mac, a new native
    /// tab), starting from its folder or `tab`'s.
    RunSavedSearchInNewWindow {
        tab: u32,
        id: u64,
    },
    /// Show this folder in the tab, remembering the current one for Back.
    Navigate {
        tab: u32,
        path: String,
    },
    /// Open the row at this position: folders are navigated into.
    OpenRow {
        tab: u32,
        row: u32,
    },
    Back {
        tab: u32,
    },
    Forward {
        tab: u32,
    },
    /// Show the folder holding the tab's folder.
    Up {
        tab: u32,
    },
    Refresh {
        tab: u32,
    },
    /// Ask the user for a folder and show it in the tab.
    OpenFolder {
        tab: u32,
    },
    /// Show the Recycle Bin / Trash in the tab.
    OpenTrash {
        tab: u32,
    },
    EmptyTrash,
    /// Delete the Trash tab's selected items for good.
    PurgeSelection {
        tab: u32,
    },
    /// Put the Trash tab's selected items back (not on macOS).
    RestoreSelection {
        tab: u32,
    },
    /// The search text as typed so far; opens the tab's search. Results
    /// follow each key; history records it after a pause.
    SetSearchText {
        tab: u32,
        text: String,
    },
    /// Enter in the search field: the typed text becomes chips.
    CommitSearchText {
        tab: u32,
    },
    /// Add a filter chip written as it is typed (`kind:image`, `size:>1mb`),
    /// or remove it when the search has it: the presets' toggle.
    ToggleSearchFilter {
        tab: u32,
        token: String,
    },
    RemoveSearchChip {
        tab: u32,
        index: u32,
    },
    SetSearchCase {
        tab: u32,
        on: bool,
    },
    /// 1 searches the folder; more searches subfolders that deep too.
    SetSearchDepth {
        tab: u32,
        depth: u32,
    },
    /// Names match when any word does, rather than all.
    SetSearchAny {
        tab: u32,
        any: bool,
    },
    /// Close the search: the folder shows all of itself again.
    CloseSearch {
        tab: u32,
    },
    /// Escape in the search field: clears the text, then the filters, then
    /// closes the search.
    SearchEscape {
        tab: u32,
    },
    /// Stop reading subfolders, keeping what was found.
    StopSearch {
        tab: u32,
    },
    /// Restart a stopped search walk.
    ResumeSearch {
        tab: u32,
    },
    /// Search the favorites instead of the tab's folder, or go back to it.
    SetSearchFavorites {
        tab: u32,
        on: bool,
    },
    /// Reverse the entire active search filter so non-matching items show.
    SetSearchInvert {
        tab: u32,
        on: bool,
    },
    /// Forget all recent search queries.
    ClearRecentSearches,
    /// Remove a single recent search query by index.
    DeleteRecentSearch {
        index: u32,
    },
    /// Update persistent default search settings.
    SetSearchDefaults {
        depth: u32,
        favorites_depth: u32,
        skip_ignored: bool,
        case_sensitive: bool,
    },
    AddFavorite {
        path: String,
    },
    RemoveFavorite {
        path: String,
    },
    /// Move the favorite at `from` to `to`.
    MoveFavorite {
        from: u32,
        to: u32,
    },
    SetSectionCollapsed {
        section: SidebarSection,
        collapsed: bool,
    },
    /// Eject (or disconnect) the drive mounted at `mount`; when file
    /// operations still run on it, the shell asks first (`eject_confirm`).
    EjectDrive {
        mount: String,
    },
    /// Eject anyway, cancelling the operations on the drive.
    ConfirmEject,
    CancelEject,
    /// A right-click on `row`: outside the selection, it selects that row
    /// first, so the menu acts on it.
    ContextClick {
        tab: u32,
        row: u32,
    },
    DismissToast {
        id: u64,
    },
    /// Show the selection (or the folder) in the system's file manager.
    RevealSelection {
        tab: u32,
    },
    /// Open the selection with an app the user picks.
    OpenWith {
        tab: u32,
    },
    /// Open a terminal in the tab's folder.
    OpenInTerminal {
        tab: u32,
    },
    /// The system's information window for the selection (or the folder).
    GetInfo {
        tab: u32,
    },
    /// Copy the selection's paths (or the folder's) as text.
    CopyPaths {
        tab: u32,
    },
    /// Show `path` in the system's file manager (a crumb or sidebar row).
    RevealPath {
        path: String,
    },
    /// Open the folder `path` in the system's file manager.
    OpenInFileManager {
        path: String,
    },
    /// Copy `path` as text.
    CopyPath {
        path: String,
    },
    /// Open the system's privacy settings, where the app is given access to
    /// folders (Full Disk Access on macOS).
    OpenPrivacySettings,
    /// The Full Disk Access banner's Open System Settings: open them and
    /// watch for the grant.
    OpenDiskAccessSettings,
    /// The banner's Not now, or (`forever`) Don't ask again.
    DismissDiskAccess {
        forever: bool,
    },
    /// The banner's Restart: start again so the grant takes effect.
    RestartApp,
    /// Browse into the selected package (an app bundle) as a folder.
    ShowPackageContents {
        tab: u32,
    },
    /// Make a folder in the tab's folder and rename it once it shows.
    NewFolder {
        tab: u32,
    },
    NewTextFile {
        tab: u32,
    },
    /// Rename the row under the cursor in place.
    StartRename {
        tab: u32,
    },
    /// Finish the rename with `name`.
    Rename {
        tab: u32,
        name: String,
    },
    CancelRename {
        tab: u32,
    },
    /// Copy each selected item beside itself.
    Duplicate {
        tab: u32,
    },
    TrashSelection {
        tab: u32,
    },
    /// Delete the selection for good; shells confirm first.
    DeleteSelection {
        tab: u32,
    },
    CopyTo {
        tab: u32,
        folder: String,
    },
    MoveTo {
        tab: u32,
        folder: String,
    },
    /// How clashing names go for the copy or move waiting on it.
    ResolveConflict {
        choice: ConflictChoice,
    },
    Undo,
    Redo,
    CancelOperation {
        id: u64,
    },
    CopySelection {
        tab: u32,
    },
    CutSelection {
        tab: u32,
    },
    /// Copy (or move, after a cut) the clipboard's files into the tab's folder.
    Paste {
        tab: u32,
    },
    /// Paste into `folder`, from its menu.
    PasteInto {
        tab: u32,
        folder: String,
    },
    /// Open batch rename for the selected items (several of them).
    StartBatchRename {
        tab: u32,
    },
    /// The batch rename dialog's fields changed.
    SetBatchRename {
        tab: u32,
        fields: BatchFields,
    },
    /// Rename the items as previewed, as one undoable step.
    ApplyBatchRename {
        tab: u32,
    },
    CancelBatchRename {
        tab: u32,
    },
    /// Items dragged onto `target` (a folder or an app; the tab's folder when
    /// `None`). `copy` and `force_move` come from the shell's keys.
    DropItems {
        tab: u32,
        paths: Vec<String>,
        target: Option<String>,
        copy: bool,
        force_move: bool,
    },
    /// Items dragged onto the Trash.
    DropOnTrash {
        tab: u32,
        paths: Vec<String>,
    },
    /// Read the subfolders of `path`, for a crumb's menu.
    ListChildren {
        tab: u32,
        path: String,
    },
    /// Open Go to Folder, starting from the tab's folder.
    OpenGoTo {
        tab: u32,
    },
    GoToTyped {
        tab: u32,
        text: String,
    },
    /// Open `path` (a chosen match), or what the text names when `None`.
    GoToSubmit {
        tab: u32,
        path: Option<String>,
    },
    CloseGoTo {
        tab: u32,
    },
    /// Save the tab's search under `name` (made unique).
    SaveSearch {
        tab: u32,
        name: String,
    },
    /// Save the tab's search over the saved search it came from.
    UpdateSavedSearch {
        tab: u32,
    },
    /// Put the tab's search back to the saved search it came from.
    RevertSearch {
        tab: u32,
    },
    RunSavedSearch {
        tab: u32,
        id: u64,
    },
    DeleteSavedSearch {
        id: u64,
    },
    DuplicateSavedSearch {
        id: u64,
    },
    MoveSavedSearch {
        from: u32,
        to: u32,
    },
    /// The saved search editor's result: the query as typed and its options.
    EditSavedSearch {
        id: u64,
        name: String,
        text: String,
        case_sensitive: bool,
        depth: u32,
        any: bool,
        favorites: bool,
    },
    /// Replace the settings with the shell's edited copy.
    ChangeSettings {
        settings: Settings,
    },
    RestoreDefaultSettings,
    /// The view of folders without their own.
    SetFolderDefaults {
        view: FolderView,
    },
    /// Open the command palette, or change what is typed in it.
    SetPaletteText {
        text: String,
    },
    ClosePalette,
    /// Forget that the selected files were opened.
    ForgetOpened {
        tab: u32,
    },
    ClearOpenHistory,
    /// Show or hide the inspector (kept between launches).
    SetInspector {
        shown: bool,
    },
    /// Turn a plugin on or off (Settings ▸ Plugins).
    SetPluginEnabled {
        id: String,
        enabled: bool,
    },
    /// Set the shortcut of a plugin's action; its manifest's (or "" for
    /// none) otherwise.
    SetPluginShortcut {
        plugin: String,
        action: String,
        text: String,
    },
    /// Allow a plugin the permissions it asks for.
    ApprovePlugin {
        id: String,
    },
    /// Find the plugins again.
    ReloadPlugins,
    /// Run the plugin action `action` (`<plugin id>.<action id>`) on the
    /// tab's selection.
    RunPluginAction {
        tab: u32,
        action: String,
    },
    /// A value typed or picked in the plugin form's field `id`, as text
    /// ("true" or "false" for a checkbox).
    SetPluginFormField {
        id: String,
        text: String,
    },
    SubmitPluginForm,
    CancelPluginForm,
    /// Stop a plugin job, or drop it while it waits.
    CancelPluginJob {
        id: u64,
    },
    /// The shown results dialog: run (or restart) with its options.
    RunPluginResults,
    StopPluginResults,
    /// Hide it; its job keeps running.
    HidePluginResults,
    /// Bring back the results dialog `key` (`<plugin id>.<action id>`).
    ShowPluginResults {
        key: String,
    },
    SetPluginResultsField {
        id: String,
        text: String,
    },
    /// Sort by the column at `column`; again reverses.
    SortPluginResults {
        column: u32,
    },
    /// Hide rows smaller than `amount` megabytes or gigabytes.
    FilterPluginResults {
        amount: String,
        gigabytes: bool,
    },
    /// Open a row's folder in a new tab.
    OpenPluginResultsRow {
        path: String,
    },
    /// Measure a row's folder again.
    RefreshPluginResultsRow {
        path: String,
    },
    /// Run one of a row's own actions on its folder.
    PluginResultsRowAction {
        path: String,
        action: String,
    },
    /// Choose the thumbnail of the video at `row` from its frames.
    SelectThumbnail {
        tab: u32,
        row: u32,
    },
    /// The video at `row` goes back to its default thumbnail.
    ResetThumbnail {
        tab: u32,
        row: u32,
    },
    /// Every video goes back to its default thumbnail (Settings).
    ResetAllThumbnails,
    /// Select the picker's frame at `at_ms`.
    SelectPickerFrame {
        at_ms: u64,
    },
    /// Select the finished frame `steps` before or after the selected one
    /// (arrow keys: one, or a row of the sheet).
    StepPickerFrame {
        forward: bool,
        steps: u32,
    },
    /// Add frames to the picker between `from` and `to`.
    FillPickerGap {
        from: u64,
        to: u64,
    },
    /// Make the picker's selected frame the thumbnail, and close it.
    UsePickerFrame,
    /// Go back to the default thumbnail from the picker, and close it.
    ResetPickerFrame,
    ClosePicker,
    /// Try again to make the inspector's preview of `path`.
    RetryPreview {
        path: String,
    },
    /// The pointer entered (`inside`) or left the grid tile `row`; a video
    /// or GIF there plays once it rests.
    HoverRow {
        tab: u32,
        row: u32,
        inside: bool,
    },
    /// Add up the size of the folder at `path`, for the inspector.
    CalculateSize {
        path: String,
    },
    /// Rows `first_row..first_row + rows` of the tab are on screen.
    ViewportChanged {
        tab: u32,
        first_row: u32,
        rows: u32,
    },
    /// Sort the tab's folder by `sort`; the current sort again reverses it.
    SortBy {
        tab: u32,
        sort: Sort,
    },
    SetReverse {
        tab: u32,
        reverse: bool,
    },
    SetDisplay {
        tab: u32,
        display: DisplayType,
    },
    SetShowHidden {
        tab: u32,
        show: bool,
    },
    /// Show or hide an optional list column, in every window.
    ToggleColumn {
        column: Column,
    },
    /// The user dragged a column to `width` points.
    SetColumnWidth {
        column: Column,
        width: u32,
    },
    /// Back to the default columns and widths.
    ResetColumns,
    /// A click on a row: Cmd toggles it, Shift selects from the anchor.
    Click {
        tab: u32,
        row: u32,
        command: bool,
        shift: bool,
    },
    /// The keyboard moved the cursor: Shift extends, Cmd moves only the cursor.
    MoveCursor {
        tab: u32,
        row: u32,
        command: bool,
        shift: bool,
    },
    /// The shell's own list changed its selection to these rows.
    SetSelection {
        tab: u32,
        rows: Vec<u32>,
    },
    SelectAll {
        tab: u32,
    },
    InvertSelection {
        tab: u32,
    },
    ClearSelection {
        tab: u32,
    },
    /// Open the selection: a single folder is navigated into.
    OpenSelection {
        tab: u32,
    },
    /// Preview the selection, or the row under the cursor, with Quick Look.
    QuickLook {
        tab: u32,
    },
    /// Open the item Quick Look shows (Return in its panel, Enter in egui's).
    OpenPreviewed {
        tab: u32,
        path: String,
    },
    /// Letters typed in the list: jump to the next name starting with what
    /// was typed in the last second.
    TypeSelect {
        tab: u32,
        text: String,
    },
    /// Hold a copy, move or deletion where it is. One that has not started
    /// loses its turn; one that runs frees its drive for those waiting.
    PauseOperation {
        id: u64,
    },
    /// Let a paused operation go on, or wait its turn again.
    ResumeOperation {
        id: u64,
    },
    PauseAllOperations,
    ResumeAllOperations,
    /// Start a waiting operation without waiting for its turn.
    StartOperationNow {
        id: u64,
    },
    /// Take the selected archives' contents out beside them; inside an
    /// archive, the selected entries (or the folder shown) into the folder
    /// the archive is in.
    ExtractHere {
        tab: u32,
    },
    /// The same, into `folder`.
    ExtractTo {
        tab: u32,
        folder: String,
    },
    /// Open the dialog that connects to a server: a new one, or the saved
    /// connection `edit`. Once connected, `tab` goes there.
    OpenConnect {
        tab: u32,
        edit: Option<String>,
    },
    /// What the connect dialog's fields hold now.
    SetConnect {
        fields: ConnectFields,
    },
    /// Save the dialog's connection and connect, with the password typed
    /// (empty for the one in the keychain); `remember` keeps it there.
    SubmitConnect {
        secret: Secret,
        remember: bool,
    },
    CancelConnect,
    /// The answer to "is this the right server?" about a key it showed.
    AcceptHostKey {
        accept: bool,
    },
    /// Forget a saved connection and its password.
    RemoveConnection {
        id: String,
    },
    /// Close a server's connection; it stays saved.
    DisconnectServer {
        id: String,
    },
    /// Leave out of the search what `.gitignore` files ignore, or don't.
    SetSearchIgnored {
        tab: u32,
        on: bool,
    },
    /// Put the entries of the tab's folder into groups by `group`.
    SetGroupBy {
        tab: u32,
        group: GroupBy,
    },
    /// Select every row of the tab's group at `group` (its place among
    /// `TabViewModel::groups`), and nothing else.
    SelectGroup {
        tab: u32,
        group: u32,
    },
    /// Look for files that hold the same bytes as another: in the folders
    /// selected in the tab when `selected`, in the tab's own folder
    /// otherwise. What is found shows in a new tab beside it
    /// (`TabViewModel::results`).
    FindDuplicates {
        tab: u32,
        selected: bool,
    },
    /// Stop the scan of the results tab; `Refresh` starts it over.
    StopResults {
        tab: u32,
    },
    /// In a tab of duplicates, select every file of each set but the one
    /// `keep` names, ready to be deleted.
    SelectDuplicates {
        tab: u32,
        keep: Keep,
    },
    /// Compare the folders the window's two panes show
    /// (`WindowView::compare`): what differs shows in a new tab beside the
    /// focused one (`ResultsView::compare`).
    CompareFolders {
        window: u32,
    },
    /// In a tab of compared folders, whether files of one size are read to
    /// tell them apart; the folders are compared again.
    SetCompareOptions {
        tab: u32,
        contents: bool,
    },
    /// In a tab of compared folders, copy the selected files (all of them
    /// when none is selected) to the left folder or the right one. When
    /// that replaces files it is asked about first (`CompareView::asking`).
    SyncSelection {
        tab: u32,
        to_left: bool,
    },
    /// The answer to that question: replace the files, skip the ones that
    /// would replace any, or copy nothing.
    AnswerSync {
        tab: u32,
        choice: ConflictChoice,
    },
    /// Copy the focused tab's selection into the folder the window's other
    /// pane shows (`WindowView::other_pane`), as `CopyTo` does.
    CopyToOtherPane {
        window: u32,
    },
    /// Move it there, as `MoveTo` does.
    MoveToOtherPane {
        window: u32,
    },
    /// Have the window's focused pane and its other pane change places.
    SwapPanes {
        window: u32,
    },
    /// Show the focused tab's folder in the other pane too.
    MirrorToOtherPane {
        window: u32,
    },
    /// Select every row of the tab that ends as one of its selected rows
    /// does: files by their extension, folders with folders.
    SelectSameExtension {
        tab: u32,
    },
    /// Open the tab's Select by Pattern dialog
    /// (`TabViewModel::select_pattern`), with the pattern used last.
    OpenSelectPattern {
        tab: u32,
    },
    /// The dialog's pattern, written as a search is.
    SetSelectPattern {
        tab: u32,
        text: String,
    },
    /// Close the dialog, adding the rows its pattern matches to the
    /// selection (`select`) or taking them out of it.
    ApplySelectPattern {
        tab: u32,
        select: bool,
    },
    CloseSelectPattern {
        tab: u32,
    },
    /// Start recording a shortcut for the command (`KeymapView::recording`):
    /// the shell sends the next key pressed with `SetShortcut`.
    EditShortcut {
        command: CommandId,
    },
    /// Give the command the shortcut `text` (`Ctrl+Shift+K`, where `Ctrl`
    /// is Cmd on a Mac), or none when it is empty. What can't be taken is
    /// refused (`KeymapView::error`); what something else has waits for
    /// `ConfirmShortcut` (`KeymapView::conflict`).
    SetShortcut {
        command: CommandId,
        text: String,
    },
    /// Give the command the shortcut the app gives it.
    ResetShortcut {
        command: CommandId,
    },
    /// Every command gets the app's own shortcut back.
    ResetAllShortcuts,
    /// Take the shortcut asked for from what has it.
    ConfirmShortcut,
    /// Stop recording, and drop the shortcut that was asked about.
    CancelShortcut,
    /// Give the tab's selected items the tag, or take it from them when
    /// every one of them has it.
    ToggleTag {
        tab: u32,
        tag: u32,
    },
    /// Give the tab's selected items the tag (`on`), or take it from them.
    SetTag {
        tab: u32,
        tag: u32,
        on: bool,
    },
    /// Take every tag from the tab's selected items.
    ClearTags {
        tab: u32,
    },
    /// Open the tag editor (`ViewModel::tag_draft`): for the tag, or for a
    /// new one with `None`.
    EditTag {
        tag: Option<u32>,
    },
    /// The editor's name and colour.
    SetTagDraft {
        name: String,
        color: TagColor,
    },
    /// Close the editor, keeping the tag as it is there; nothing happens
    /// while it says why it can't be kept.
    ApplyTagDraft,
    CancelTagDraft,
    /// Delete the tag: no item has it any more.
    DeleteTag {
        tag: u32,
    },
    /// Put the tag at `to` among the tags.
    MoveTag {
        tag: u32,
        to: u32,
    },
    /// Show the tag's items, wherever they are, in a tab beside `tab`
    /// (`ResultsView::tag`).
    OpenTag {
        tab: u32,
        tag: u32,
    },
    /// In a tab of a tag's items, take the tags from the items that are no
    /// longer where they were.
    RemoveMissingTagged {
        tab: u32,
    },
    /// Open the Compress dialog for the tab's selection.
    StartCompress {
        tab: u32,
    },
    /// The dialog's name (without the format's ending) and format.
    SetCompress {
        tab: u32,
        name: String,
        format: ArchiveFormat,
    },
    /// Make the archive beside what goes into it.
    ApplyCompress {
        tab: u32,
    },
    CancelCompress {
        tab: u32,
    },
    /// The password an archive asked for; what waited for it goes on.
    SubmitArchivePassword {
        password: Secret,
    },
    /// No password: what waited for it is given up.
    CancelArchivePassword,
    /// Work out one of a file's checksums, for the inspector.
    ComputeChecksum {
        path: String,
        algorithm: Algorithm,
    },
    /// Stop reading the file for its checksums.
    CancelChecksum {
        path: String,
    },
    /// Compare the file with a checksum the user pasted: the text may hold
    /// more than the checksum, and its length says which kind it is. Empty
    /// text ends the comparison.
    VerifyChecksum {
        path: String,
        expected: String,
    },
    /// Compare the file with the checksum the checksum file `sidecar`, in
    /// the same folder, holds for it.
    VerifySidecar {
        path: String,
        sidecar: String,
    },
    /// Copy one of the file's checksums as text.
    CopyChecksum {
        path: String,
        algorithm: Algorithm,
    },
    /// Run `command` in window `window`, on its tab `tab`, as its menu item
    /// or shortcut would: the event the command stands for follows. A
    /// command only a shell can carry out (its own windows and panels, a
    /// question asked first) does nothing here; see
    /// [`CommandId::is_the_shells`].
    RunCommand {
        command: CommandId,
        window: u32,
        tab: u32,
    },
    /// The thumbnail `file` a row was given couldn't be read (it was
    /// cleared from the cache since): it is made again shortly.
    ThumbnailUnreadable {
        file: String,
    },

    #[serde(skip)]
    #[facet(skip)]
    ConnectAnswered {
        id: String,
        output: ConnectOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    Materialized {
        location: String,
        output: Materialized,
    },
    #[serde(skip)]
    #[facet(skip)]
    ChecksumUpdated {
        id: u64,
        path: String,
        update: HashUpdate,
    },
    #[serde(skip)]
    #[facet(skip)]
    SidecarRead {
        path: String,
        sidecar: String,
        expected: Option<String>,
    },
    #[serde(skip)]
    #[facet(skip)]
    Listed {
        tab: u32,
        generation: u64,
        output: ListDirOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    Watched {
        tab: u32,
        generation: u64,
        event: WatchEvent,
    },
    #[serde(skip)]
    #[facet(skip)]
    FolderPicked {
        tab: u32,
        output: PickFolderOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    Ordered {
        tab: u32,
        output: Ordered,
    },
    #[serde(skip)]
    #[facet(skip)]
    StateLoaded {
        open: Option<String>,
        home: String,
        loaded: LoadedState,
    },
    #[serde(skip)]
    #[facet(skip)]
    TrashChanged {
        done: TrashDone,
    },
    #[serde(skip)]
    #[facet(skip)]
    TypingPaused {
        tab: u32,
        typed: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    SizeCalculated {
        path: String,
        total: Option<u64>,
        ticket: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    MediaProbed {
        path: String,
        revision: u128,
        size: u64,
        width: u32,
        height: u32,
        millis: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    ThumbnailMade {
        path: String,
        edge: u32,
        animated: bool,
        /// Which request this answers.
        attempt: u64,
        outcome: ThumbnailOutcome,
    },
    #[serde(skip)]
    #[facet(skip)]
    DiskAccessChecked {
        found: DiskAccess,
    },
    #[serde(skip)]
    #[facet(skip)]
    RecheckDiskAccess,
    #[serde(skip)]
    #[facet(skip)]
    Relaunching {
        done: SystemDone,
    },
    #[serde(skip)]
    #[facet(skip)]
    TerminalChecked {
        found: bool,
    },
    #[serde(skip)]
    #[facet(skip)]
    ClockTicked {
        now: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    HoverRested {
        tab: u32,
        count: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    MediaNoticed {
        notice: MediaNotice,
    },
    #[serde(skip)]
    #[facet(skip)]
    ChildrenListed {
        tab: u32,
        path: String,
        output: ChildDirsOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    GoToListed {
        tab: u32,
        parent: String,
        output: ChildDirsOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    GoToChecked {
        tab: u32,
        target: String,
        output: ChildDirsOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    FileOpUpdated {
        id: u64,
        update: FileOpUpdate,
    },
    #[serde(skip)]
    #[facet(skip)]
    ConflictsFound {
        conflicts: Conflicts,
    },
    #[serde(skip)]
    #[facet(skip)]
    ClipboardDone {
        tab: u32,
        done: ClipboardDone,
    },
    /// The clipboard's change count: right after a cut, or to check
    /// whether another app replaced the cut items.
    #[serde(skip)]
    #[facet(skip)]
    ClipboardCounted {
        count: u64,
        cut: bool,
    },
    #[serde(skip)]
    #[facet(skip)]
    PastedInto {
        tab: u32,
        folder: String,
        done: ClipboardDone,
    },
    /// The clipboard's change count, asked for before pasting what was
    /// copied on a server: `folder` is where to paste, the tab's when `None`.
    #[serde(skip)]
    #[facet(skip)]
    ClipChecked {
        tab: u32,
        folder: Option<String>,
        count: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    AppPicked {
        paths: Vec<String>,
        output: PickFolderOutput,
    },
    #[serde(skip)]
    #[facet(skip)]
    SystemDone {
        done: SystemDone,
    },
    #[serde(skip)]
    #[facet(skip)]
    UserFoldersFound {
        folders: Vec<Bookmark>,
    },
    #[serde(skip)]
    #[facet(skip)]
    DrivesChanged {
        drives: DriveList,
    },
    #[serde(skip)]
    #[facet(skip)]
    Ejected {
        mount: String,
        done: EjectDone,
    },
    #[serde(skip)]
    #[facet(skip)]
    SearchPaused {
        tab: u32,
        typed: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    Walked {
        tab: u32,
        generation: u64,
        update: WalkUpdate,
    },
    #[serde(skip)]
    #[facet(skip)]
    PickerTimed {
        session: u64,
        timing: VideoTiming,
    },
    #[serde(skip)]
    #[facet(skip)]
    PickerFrameMade {
        session: u64,
        at_ms: u64,
        file: Option<String>,
    },
    #[serde(skip)]
    #[facet(skip)]
    ThumbnailChoicesChanged {
        choices: ThumbnailChoices,
    },
    #[serde(skip)]
    #[facet(skip)]
    PluginsLoaded {
        found: PluginsFound,
    },
    #[serde(skip)]
    #[facet(skip)]
    PluginNoticed {
        notice: PluginNotice,
    },
    #[serde(skip)]
    #[facet(skip)]
    PluginsActivated {
        dir: String,
        plugins: ActivatedPlugins,
    },
    /// The selection rested: plugins hear of it, unless it moved again.
    #[serde(skip)]
    #[facet(skip)]
    SelectionSettled {
        count: u64,
    },
    #[serde(skip)]
    #[facet(skip)]
    PluginFolderChanged {
        folder: String,
    },
    #[serde(skip)]
    #[facet(skip)]
    DuplicatesScanned {
        tab: u32,
        generation: u64,
        update: DuplicatesUpdate,
    },
    /// Whether the files at `entries` of a results tab's listing are still
    /// there, asked after a file operation.
    #[serde(skip)]
    #[facet(skip)]
    ResultsChecked {
        tab: u32,
        generation: u64,
        entries: Vec<u32>,
        there: Vec<bool>,
    },
    #[serde(skip)]
    #[facet(skip)]
    FoldersCompared {
        tab: u32,
        generation: u64,
        update: CompareUpdate,
    },
    /// How the files at `entries` of a tab of compared folders differ now,
    /// asked after a file operation.
    #[serde(skip)]
    #[facet(skip)]
    DifferencesChecked {
        tab: u32,
        generation: u64,
        entries: Vec<u32>,
        kinds: Vec<Difference>,
    },
    /// How far local time was from UTC at each of `times`, for the dates a
    /// batch rename puts in names.
    #[serde(skip)]
    #[facet(skip)]
    BatchOffsets {
        tab: u32,
        times: Vec<u64>,
        offsets: Vec<i32>,
    },
    /// The tags of every tagged item, after they changed.
    #[serde(skip)]
    #[facet(skip)]
    TagsChanged {
        tagged: Tagged,
    },
    #[serde(skip)]
    #[facet(skip)]
    TaggedListed {
        tab: u32,
        generation: u64,
        listed: TaggedListing,
    },
    /// A Rust shell's own file operation, queued and run as the core's own.
    #[serde(skip)]
    #[facet(skip)]
    RunOperation {
        tab: Option<u32>,
        operation: ShellOperation,
    },
    /// The shell takes the shortcuts written for other systems on a Mac
    /// too, with Cmd for Ctrl (the egui app). Sent once, at the start.
    #[serde(skip)]
    #[facet(skip)]
    UseOtherShortcuts,
    /// Open batch rename for these items, which the shell names itself
    /// (the egui app, whose tab may show what the core's doesn't).
    #[serde(skip)]
    #[facet(skip)]
    StartBatchRenameOf {
        tab: u32,
        sources: BatchSources,
    },
    /// Show these folders in the tab instead of its own, read together and
    /// searched together, for a Rust shell that keeps its own favorites
    /// (the egui app); none shows the tab's folder again. Going anywhere
    /// ends it, as it ends [`Event::SetSearchFavorites`].
    #[serde(skip)]
    #[facet(skip)]
    SetScope {
        tab: u32,
        folders: Vec<String>,
    },
    /// Run the local script captured when the context menu was opened.
    #[serde(skip)]
    #[facet(skip)]
    RunBash {
        script: super::BashScript,
        runtime: super::BashRuntime,
    },
    /// A thumbnail that was not made may be asked for again.
    #[serde(skip)]
    #[facet(skip)]
    ThumbnailDue {
        path: String,
        edge: u32,
        animated: bool,
        attempt: u64,
    },
    /// What the egui app kept before the core kept it, read from its old
    /// files; each part is taken once ([`super::LegacySection`]).
    #[serde(skip)]
    #[facet(skip)]
    ImportLegacyState(Box<super::LegacyState>),
    /// The egui app's side panels were shown, hidden or resized.
    #[serde(skip)]
    #[facet(skip)]
    SetPanels(super::PanelLayout),
    /// The sidebar's sections back in their first order, none collapsed.
    #[serde(skip)]
    #[facet(skip)]
    ResetSidebarSections,
    /// Start a plugin that failed again, as it is.
    #[serde(skip)]
    #[facet(skip)]
    RetryPlugin {
        id: String,
    },
    /// Forget a results dialog kept from an ended run.
    #[serde(skip)]
    #[facet(skip)]
    DiscardPluginResults {
        key: String,
    },
    /// Open the tab's search with subfolders enabled (e.g. `Ctrl+Shift+F`).
    #[serde(skip)]
    #[facet(skip)]
    OpenDeepSearch {
        tab: u32,
    },
    /// Change the tab's search scope to custom folders (or empty for the
    /// tab's own folder), automatically applying the user's multi-folder depth.
    #[serde(skip)]
    #[facet(skip)]
    SetSearchScope {
        tab: u32,
        folders: Vec<String>,
    },
    /// Open the tab's search with the options its last one had (subfolders,
    /// match case…), for a shell whose search bar opens before anything is
    /// typed (the egui app).
    #[serde(skip)]
    #[facet(skip)]
    OpenSearch {
        tab: u32,
    },
    /// The search field's text and chips as a Rust shell's chip editor left
    /// them. `record` makes it an Undo step now; otherwise new text is
    /// recorded after a pause, as `SetSearchText`, and chips still being
    /// edited are not recorded at all.
    #[serde(skip)]
    #[facet(skip)]
    EditSearchQuery {
        tab: u32,
        text: String,
        chips: super::SharedChips,
        record: bool,
    },
    /// The egui saved-search editor's result: replaces the saved search with
    /// its id, or adds it. Then runs it in `run`, or marks `attach`'s search
    /// as coming from it.
    #[serde(skip)]
    #[facet(skip)]
    PutSavedSearch {
        saved: super::SharedSavedSearch,
        attach: Option<u32>,
        run: Option<u32>,
    },
    /// Copy (or move, when `copy` is false) `paths` into `folder`, asking
    /// first when names clash, as a paste does: a Rust shell's drops and
    /// pastes of files it read itself.
    #[serde(skip)]
    #[facet(skip)]
    TransferItems {
        tab: u32,
        paths: Vec<std::path::PathBuf>,
        folder: std::path::PathBuf,
        copy: bool,
    },
    /// Open a terminal in the folder `path` (a sidebar row, a crumb).
    /// Rust shells only: the others open one in a tab's folder.
    #[serde(skip)]
    #[facet(skip)]
    OpenTerminalAt {
        path: String,
    },
    /// Say `text`, as one of the core's own toasts: what a Rust shell
    /// found out itself (nothing on the clipboard, a refused drop).
    #[serde(skip)]
    #[facet(skip)]
    ShowToast {
        kind: super::ToastKind,
        text: String,
    },
    /// A file-opening request finished, so open history records only
    /// openings that succeeded.
    #[serde(skip)]
    #[facet(skip)]
    OpenDone {
        paths: Vec<String>,
        done: SystemDone,
    },
    /// Open history finished applying a mutation in memory; affected tabs
    /// reorder with the updated counts/timestamps without re-reading disk.
    #[serde(skip)]
    #[facet(skip)]
    HistoryChanged {
        affected: Option<Vec<String>>,
    },
}

impl Event {
    /// Opening, closing, moving and arranging tabs (`workspace`).
    pub(super) const fn is_workspace(&self) -> bool {
        matches!(
            self,
            Self::NewTab { .. }
                | Self::CloseTab { .. }
                | Self::ActivateTab { .. }
                | Self::DuplicateTab { .. }
                | Self::CloseOtherTabs { .. }
                | Self::ReopenClosedTab { .. }
                | Self::CycleTab { .. }
                | Self::GoToTab { .. }
                | Self::SplitTab { .. }
                | Self::SplitNew { .. }
                | Self::ReopenClosedAsWindow
                | Self::ResizeSplit { .. }
                | Self::MoveTab { .. }
                | Self::SetLayout { .. }
                | Self::WindowGrouped { .. }
                | Self::WindowFramed { .. }
                | Self::WindowFocused { .. }
                | Self::AdoptWindow { .. }
                | Self::AdoptTab { .. }
                | Self::CloseFirstWindow
        )
    }

    /// Changing a tab's search and its results arriving (`finder`).
    pub(super) const fn is_search(&self) -> bool {
        matches!(
            self,
            Self::SetSearchText { .. }
                | Self::SetScope { .. }
                | Self::CommitSearchText { .. }
                | Self::ToggleSearchFilter { .. }
                | Self::RemoveSearchChip { .. }
                | Self::SetSearchCase { .. }
                | Self::SetSearchIgnored { .. }
                | Self::SetSearchInvert { .. }
                | Self::SetSearchDepth { .. }
                | Self::SetSearchAny { .. }
                | Self::CloseSearch { .. }
                | Self::SearchEscape { .. }
                | Self::StopSearch { .. }
                | Self::ResumeSearch { .. }
                | Self::SetSearchFavorites { .. }
                | Self::SetSearchScope { .. }
                | Self::ClearRecentSearches
                | Self::DeleteRecentSearch { .. }
                | Self::SetSearchDefaults { .. }
                | Self::SearchPaused { .. }
                | Self::OpenSearch { .. }
                | Self::OpenDeepSearch { .. }
                | Self::EditSearchQuery { .. }
                | Self::Walked { .. }
        )
    }

    /// The app-wide panels: toasts, the palette, the inspector, settings.
    pub(super) const fn is_panel(&self) -> bool {
        matches!(
            self,
            Self::DismissToast { .. }
                | Self::ShowToast { .. }
                | Self::SetPaletteText { .. }
                | Self::ClosePalette
                | Self::RunCommand { .. }
                | Self::SetInspector { .. }
                | Self::CalculateSize { .. }
                | Self::SizeCalculated { .. }
                | Self::MediaProbed { .. }
                | Self::ThumbnailMade { .. }
                | Self::ThumbnailDue { .. }
                | Self::ThumbnailUnreadable { .. }
                | Self::OpenDiskAccessSettings
                | Self::DismissDiskAccess { .. }
                | Self::RestartApp
                | Self::DiskAccessChecked { .. }
                | Self::RecheckDiskAccess
                | Self::Relaunching { .. }
                | Self::TerminalChecked { .. }
                | Self::RetryPreview { .. }
                | Self::HoverRow { .. }
                | Self::HoverRested { .. }
                | Self::MediaNoticed { .. }
                | Self::ChangeSettings { .. }
                | Self::RestoreDefaultSettings
                | Self::SetFolderDefaults { .. }
                | Self::EditShortcut { .. }
                | Self::SetShortcut { .. }
                | Self::ResetShortcut { .. }
                | Self::ResetAllShortcuts
                | Self::ConfirmShortcut
                | Self::CancelShortcut
                | Self::UseOtherShortcuts
        )
    }

    /// Plugins and Settings ▸ Plugins (`plugins`).
    pub(super) const fn is_plugin(&self) -> bool {
        matches!(
            self,
            Self::SetPluginEnabled { .. }
                | Self::ApprovePlugin { .. }
                | Self::SetPluginShortcut { .. }
                | Self::ReloadPlugins
                | Self::RunPluginAction { .. }
                | Self::SetPluginFormField { .. }
                | Self::SubmitPluginForm
                | Self::CancelPluginForm
                | Self::CancelPluginJob { .. }
                | Self::RunPluginResults
                | Self::StopPluginResults
                | Self::HidePluginResults
                | Self::ShowPluginResults { .. }
                | Self::SetPluginResultsField { .. }
                | Self::SortPluginResults { .. }
                | Self::FilterPluginResults { .. }
                | Self::OpenPluginResultsRow { .. }
                | Self::RefreshPluginResultsRow { .. }
                | Self::PluginResultsRowAction { .. }
                | Self::RetryPlugin { .. }
                | Self::DiscardPluginResults { .. }
                | Self::PluginsLoaded { .. }
                | Self::PluginNoticed { .. }
                | Self::PluginsActivated { .. }
                | Self::SelectionSettled { .. }
                | Self::PluginFolderChanged { .. }
        )
    }

    /// The thumbnail picker and chosen thumbnails (`picker`).
    pub(super) const fn is_picker(&self) -> bool {
        matches!(
            self,
            Self::SelectThumbnail { .. }
                | Self::ResetThumbnail { .. }
                | Self::ResetAllThumbnails
                | Self::SelectPickerFrame { .. }
                | Self::StepPickerFrame { .. }
                | Self::FillPickerGap { .. }
                | Self::UsePickerFrame
                | Self::ResetPickerFrame
                | Self::ClosePicker
                | Self::PickerTimed { .. }
                | Self::PickerFrameMade { .. }
                | Self::ThumbnailChoicesChanged { .. }
        )
    }

    /// Saving, editing and running saved searches (`saved`).
    pub(super) const fn is_saved(&self) -> bool {
        matches!(
            self,
            Self::SaveSearch { .. }
                | Self::PutSavedSearch { .. }
                | Self::UpdateSavedSearch { .. }
                | Self::RevertSearch { .. }
                | Self::RunSavedSearch { .. }
                | Self::RunSavedSearchInNewWindow { .. }
                | Self::DeleteSavedSearch { .. }
                | Self::DuplicateSavedSearch { .. }
                | Self::MoveSavedSearch { .. }
                | Self::EditSavedSearch { .. }
        )
    }

    /// Crumbs' subfolders and Go to Folder (`pathbar`).
    pub(super) const fn is_pathbar(&self) -> bool {
        matches!(
            self,
            Self::ListChildren { .. }
                | Self::OpenGoTo { .. }
                | Self::GoToTyped { .. }
                | Self::GoToSubmit { .. }
                | Self::CloseGoTo { .. }
                | Self::ChildrenListed { .. }
                | Self::GoToListed { .. }
                | Self::GoToChecked { .. }
        )
    }

    /// Tags (`tags`).
    pub(super) const fn is_tags(&self) -> bool {
        matches!(
            self,
            Self::ToggleTag { .. }
                | Self::SetTag { .. }
                | Self::ClearTags { .. }
                | Self::EditTag { .. }
                | Self::SetTagDraft { .. }
                | Self::ApplyTagDraft
                | Self::CancelTagDraft
                | Self::DeleteTag { .. }
                | Self::MoveTag { .. }
                | Self::OpenTag { .. }
                | Self::RemoveMissingTagged { .. }
                | Self::TagsChanged { .. }
                | Self::TaggedListed { .. }
        )
    }

    /// Two-pane commands and selecting by pattern (`panes`).
    pub(super) const fn is_panes(&self) -> bool {
        matches!(
            self,
            Self::CopyToOtherPane { .. }
                | Self::MoveToOtherPane { .. }
                | Self::SwapPanes { .. }
                | Self::MirrorToOtherPane { .. }
                | Self::SelectSameExtension { .. }
                | Self::OpenSelectPattern { .. }
                | Self::SetSelectPattern { .. }
                | Self::ApplySelectPattern { .. }
                | Self::CloseSelectPattern { .. }
        )
    }

    /// Checksums, archives and servers: see [`DirFleet::place_event`].
    pub(super) const fn is_place(&self) -> bool {
        self.is_checksum()
            || self.is_archive()
            || self.is_remote()
            || self.is_results()
            || self.is_panes()
            || self.is_tags()
    }

    /// Tabs that show what a scan found (`results`).
    pub(super) const fn is_results(&self) -> bool {
        matches!(
            self,
            Self::FindDuplicates { .. }
                | Self::StopResults { .. }
                | Self::SelectDuplicates { .. }
                | Self::DuplicatesScanned { .. }
                | Self::ResultsChecked { .. }
                | Self::CompareFolders { .. }
                | Self::SetCompareOptions { .. }
                | Self::SyncSelection { .. }
                | Self::AnswerSync { .. }
                | Self::FoldersCompared { .. }
                | Self::DifferencesChecked { .. }
        )
    }

    /// Connecting to servers (`remote`).
    pub(super) const fn is_remote(&self) -> bool {
        matches!(
            self,
            Self::OpenConnect { .. }
                | Self::SetConnect { .. }
                | Self::SubmitConnect { .. }
                | Self::CancelConnect
                | Self::AcceptHostKey { .. }
                | Self::RemoveConnection { .. }
                | Self::DisconnectServer { .. }
                | Self::ConnectAnswered { .. }
        )
    }

    /// Extracting, and archive passwords (`archives`).
    pub(super) const fn is_archive(&self) -> bool {
        matches!(
            self,
            Self::ExtractHere { .. }
                | Self::ExtractTo { .. }
                | Self::SubmitArchivePassword { .. }
                | Self::CancelArchivePassword
                | Self::StartCompress { .. }
                | Self::SetCompress { .. }
                | Self::ApplyCompress { .. }
                | Self::CancelCompress { .. }
        )
    }

    /// The inspector's checksums (`checksums`).
    pub(super) const fn is_checksum(&self) -> bool {
        matches!(
            self,
            Self::ComputeChecksum { .. }
                | Self::CancelChecksum { .. }
                | Self::VerifyChecksum { .. }
                | Self::VerifySidecar { .. }
                | Self::CopyChecksum { .. }
                | Self::ChecksumUpdated { .. }
                | Self::SidecarRead { .. }
        )
    }

    /// File operations, renames and the clipboard (`files`).
    pub(super) const fn is_file(&self) -> bool {
        matches!(
            self,
            Self::BatchOffsets { .. }
                | Self::NewFolder { .. }
                | Self::NewTextFile { .. }
                | Self::StartRename { .. }
                | Self::Rename { .. }
                | Self::CancelRename { .. }
                | Self::Duplicate { .. }
                | Self::TrashSelection { .. }
                | Self::DeleteSelection { .. }
                | Self::CopyTo { .. }
                | Self::MoveTo { .. }
                | Self::ResolveConflict { .. }
                | Self::Undo
                | Self::Redo
                | Self::CancelOperation { .. }
                | Self::PauseOperation { .. }
                | Self::ResumeOperation { .. }
                | Self::PauseAllOperations
                | Self::ResumeAllOperations
                | Self::StartOperationNow { .. }
                | Self::CopySelection { .. }
                | Self::CutSelection { .. }
                | Self::Paste { .. }
                | Self::PasteInto { .. }
                | Self::PastedInto { .. }
                | Self::StartBatchRename { .. }
                | Self::StartBatchRenameOf { .. }
                | Self::SetBatchRename { .. }
                | Self::ApplyBatchRename { .. }
                | Self::CancelBatchRename { .. }
                | Self::DropItems { .. }
                | Self::DropOnTrash { .. }
                | Self::FileOpUpdated { .. }
                | Self::RunOperation { .. }
                | Self::TransferItems { .. }
                | Self::ConflictsFound { .. }
                | Self::ClipboardDone { .. }
                | Self::ClipboardCounted { .. }
                | Self::ClipChecked { .. }
        )
    }

    /// Handing things to the system (`system`).
    pub(super) const fn is_system(&self) -> bool {
        matches!(
            self,
            Self::RevealSelection { .. }
                | Self::RunBash { .. }
                | Self::OpenWith { .. }
                | Self::OpenInTerminal { .. }
                | Self::GetInfo { .. }
                | Self::CopyPaths { .. }
                | Self::ShowPackageContents { .. }
                | Self::RevealPath { .. }
                | Self::OpenInFileManager { .. }
                | Self::OpenTerminalAt { .. }
                | Self::CopyPath { .. }
                | Self::OpenPrivacySettings
                | Self::ForgetOpened { .. }
                | Self::ClearOpenHistory
                | Self::AppPicked { .. }
                | Self::SystemDone { .. }
                | Self::OpenDone { .. }
                | Self::HistoryChanged { .. }
                | Self::Materialized { .. }
        )
    }

    /// Favorites, sections and drives (`sidebar`).
    pub(super) const fn is_sidebar(&self) -> bool {
        matches!(
            self,
            Self::AddFavorite { .. }
                | Self::RemoveFavorite { .. }
                | Self::MoveFavorite { .. }
                | Self::SetSectionCollapsed { .. }
                | Self::MoveSidebarSection { .. }
                | Self::ResetSidebarSections
                | Self::EjectDrive { .. }
                | Self::ConfirmEject
                | Self::CancelEject
                | Self::UserFoldersFound { .. }
                | Self::DrivesChanged { .. }
                | Self::Ejected { .. }
        )
    }

    /// Selecting rows and acting on the selection (`selection`).
    pub(super) const fn is_selection(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::ContextClick { .. }
                | Self::MoveCursor { .. }
                | Self::SetSelection { .. }
                | Self::SelectAll { .. }
                | Self::InvertSelection { .. }
                | Self::ClearSelection { .. }
                | Self::SelectGroup { .. }
                | Self::OpenSelection { .. }
                | Self::QuickLook { .. }
                | Self::OpenPreviewed { .. }
        )
    }
}
