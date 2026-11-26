# Workspace design (T3)

T3 moves windows, tabs, panes and navigation into the core for both apps.
It is also where the egui app first takes its *state* from the core. Up to
T2 it has only shared *code* with it: the listing model, the reader, the
sort, the hidden-file rule and the columns. This page settles both before
any code is written.

## Where things stand

| | egui app | Mac app |
|---|---|---|
| Windows | `Workspace` (`src/app/dock/workspace.rs`): `windows[0]` is the main window, each with an `egui_dock::DockState<TabId>` | Core windows (`dirfleet_core::app`), one SwiftUI window each |
| Tabs | `TabStore` of `TabData` (`src/app/dock.rs:236`): listing, order, selection, search, history, view, load state and drawing state together | Core tabs: path, back stack, listing, order, view, selection |
| Panes | egui_dock splits with any nesting, drag to split, tear-off | none |
| Saved | `app.ron`: each window's `DockState<PathBuf>` and position | `state.json`: windows, each with tab folders and the visible tab |

About 550 places in the egui crate read `TabData` directly, so moving it
in one step would be the riskiest change of the migration.

## The core's workspace

```text
Workspace
  windows: Vec<Window>            in opening order
  tabs: BTreeMap<TabId, Tab>      every tab, wherever it is
  closed: Vec<ClosedTab>          the last 20 closed tabs, for Reopen
Window
  id: WindowId
  layout: Node                    egui_dock's tree, as plain data
  focused: TabId                  the tab keyboard commands go to
  group: Option<u32>              the Mac's native tab group, for restore
Node
  Pane { tabs: Vec<TabId>, active: usize }
  Split { vertical: bool, permille: u16, first: Box<Node>, second: Box<Node> }
Tab                               as now, plus history (back and forward)
                                  entries that keep the folder's search,
                                  scroll row and selection, as egui's do
```

New events. Every event names its window or tab.
- **Tabs:** `NewTab { window, path }`, `CloseTab { tab }`, `ActivateTab { tab }`, `DuplicateTab { tab }`, `CloseOtherTabs { tab }`, `ReopenClosedTab { window }`, `CycleTab { window, step }`, `GoToTab { window, index }` (the last index means the last tab).
- **Panes:** `SplitPane { tab, direction }`, `ResizeSplit { window, path, permille }` and `MoveTab { tab, to }`, where `to` is a pane and index in some window, or a new window. Dragging a tab out of a window is a `MoveTab` to a new window.
- **Navigation:** `Forward { tab }`, `Up { tab }` and `Restore { tab, entry }`. `Back` exists already.
- **Windows:** `CloseWindow` applies egui's main-window rule. Closing the main window hands its tabs to the next window. This is the only egui-only rule, and the Mac app never triggers it.

Saving extends `PersistedWindow` with the layout tree and `group`, using
serde defaults, so `state.json` files written today still load.

## How each app shows it

**egui:** the core's layout tree *is* the dock layout.
- egui keeps an `egui_dock::DockState<TabId>` only as a drawing mirror, rebuilt from the core whenever the layout changes.
- egui_dock's own changes (a drag, a split, a close button) are read back from it after the frame and sent as `MoveTab`, `SplitPane` or `CloseTab`.

The core then owns the layout without reimplementing egui_dock.

**Mac:** each core *window* is one NSWindow, as now.
- AppKit's native tabs group those windows. ⌘T asks the core for a new window and adds it to the current window's tab group (`NSWindow.addTabbedWindow`).
- Tear-off, merging and moving between groups come free from AppKit.
- The shell reports the group with a `WindowGrouped` event, so the core can save it and restore the grouping.
- A split shows the window's first pane and second pane side by side (`HSplitView`). The Mac app never builds deeper trees. egui can, but the two apps never share saved state.
- The tab commands (next, previous, go to tab N, reopen closed tab) map to native window-tab commands and to the core's reopen stack.

This is the mapping the plan named ("a native tab group is one core
window"), corrected: a core window is one Mac *tab*. The group is
recorded, but it's AppKit's to manage.

## Moving egui over, in steps

Each step lands with the egui tests at the baseline and the snapshots
unchanged, as every track has so far.

1. **Run the core inside egui.** The egui `App` creates an `EffectRouter` (as `examples/core_spike.rs` does) and keeps the core's view model for the frame. Nothing reads it yet.
2. **Tab identity and layout.** egui's `Workspace` hands windows, layout and tab ids to the core. `TabData` keeps everything else, keyed by the core's `TabId`.
3. **Navigation.** `path`, history and Back/Forward/Up move to the core tab. `TabData` reads the core's current folder.
   *Landed:* `Workspace` runs the one core, with its effect handlers, through `CoreLink` (`src/app/core_link.rs`); the handler-less `Structure` core is gone. Every folder or Trash egui opens is sent as `Navigate`/`OpenTrash`; Up goes through the core's `Up` when the core shows the tab's folder, and Refresh sends `Refresh` too. When the core moves a shown tab by itself (Up, a sidebar row, a plugin, the path bar), `Workspace::take_follows` hands the place to egui, which shows it there (`egui_follows_the_core_when_it_moves_a_tab`). Two things stay in egui until the search moves (T8): Back/Forward walk egui's own `History`, since its entries carry egui's search, and several folders at once (favorites) are egui's only. Background tabs are listed by the core only when shown, as egui does.
4. **Listing.** `listing`, `order` and `selection` move to the core tab, and egui's list and grid read the core's rows. egui reads the row window from the view model, as the Mac app does, so its virtual scrolling reports a viewport.
   *Landed so far:* egui draws from the core's listing itself rather than from its row window: `TabViewModel::shared` (serde- and facet-skipped, so Swift and the bridge never see it) hands Rust shells the tab's `Arc<Listing>` and shown order. A refresh of a tab showing one folder (searched in it at most) sends egui's sort and hidden-files settings to the core (`SortBy`, `SetReverse`, `SetShowHidden`), has the core read the folder again, and shows the core's listing once it has finished, filtered by egui's search (`the_core_lists_a_shown_tab_and_sorts_it_as_egui_says`). Selections are kept the same both ways through that shared listing (`selections_go_both_ways_between_egui_and_the_core`). Still egui's: reading several folders, the Trash and searches through subfolders (`read_directory_streaming`, and with it `dir_handling.rs`'s walk and `database.rs`), which go when the search does (T8); no `ViewportChanged` is sent, since egui needs no row window. The file-op runner is gone: egui's operations are queued in the core (`Event::RunOperation`, Rust-only), progress and Cancel come from the core's view, and egui follows each outcome up from `ViewModel::shared_operations` (its own undo stack, which also holds search edits, its Activity list, toasts and plugins). The core records an undo step for them too, which egui does not use until the search moves. The keymap is the core's: egui asks it for the other systems' shortcuts on a Mac too (`UseOtherShortcuts`) and binds each command the core knows to the core's shortcut, so one changed in the core is seen at once; the static table keeps only second shortcuts of unchanged commands and the commands only egui has. Batch rename is the core's: egui starts it with `StartBatchRenameOf` (its own listing names the items) and draws `BatchRenameView`. The core keeps its state in `state.json` beside egui's `app.ron` (`use_core_state_file`, set in `main`; tests run without one): egui starts it with `StartedWithShellWindows`, which loads the keymap, tags, folder views (sort, hidden items, grouping) and the rest of `PersistedState` but opens no window and leaves media notices, plugins and the disk access check to egui. The effects keep their files beside it (`tags.json`, and their own `open_history.json` and `thumbnail_choices.json`, which are not egui's open history or thumbnail choices). egui's settings that the core also has (queue mode, verify copies, the inspector) are egui's and are sent over the loaded ones. Still to come: a rebinding UI.
   *Since (2026-11-26):* several folders at once (the favorites) and a search's `in:` folders are the core's too. egui gives it the folders with `SetScope` (Rust-only), the core reads them together as it does its own favorites scope, and `TabViewModel::scope` (never serialized) says so back, so egui knows the tab is where it put it (`the_favorites_and_a_search_s_other_folders_are_read_by_the_core`). The Trash followed, and with it egui's own reader went (`read_directory_streaming`, the `FilesLoaded` actions, the sled cache of listings in `database.rs`): the core reads everything a tab shows. A tab behind another, whose rows the core's view does not carry, is refreshed when it is next drawn (`TabData::refresh_when_shown`). The search bar's Stop now stops the core's walk (`StopSearch`). egui's watcher stays for now: it tells the thumbnails and egui's plugin host what changed, and asks for the refresh a change deep in a searched tree needs.
5. **Drawing state stays in egui:** scroll offsets, hover, text layout caches, textures and the dock mirror.

Search state and its walk move in T8, and file-operation state in T5. Until
then they stay in `TabData` beside the core tab.

## What could go wrong

- **egui_dock's tree differs from the core's.** egui_dock nests splits per surface, and windows are surfaces. Each egui window maps to one core window, with the main surface's tree as its layout.
- **Frame timing in egui.** Effects resolve on handler threads, so egui must redraw when the core renders: the spike's `Repaint` pattern. Tests drive kittest frames; settle frames may need adjusting, as the memory notes on driving the app already warn.
- **Performance.** egui currently reads `Arc<Listing>` and `order` directly. Step 4 replaces that with the view model's row window, which the spike gate already covers (p95 well under 2 ms).
