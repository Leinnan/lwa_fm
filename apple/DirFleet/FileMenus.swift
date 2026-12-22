import App
import AppKit

/// One item of a menu, as data. The file views show a list of these as an
/// `NSMenu` built when the menu opens; SwiftUI's menus draw the same lists
/// (`EntryMenu`), so each menu is written once.
@MainActor
struct MenuEntry {
    enum Kind {
        case action(@MainActor () -> Void)
        case submenu([MenuEntry])
        case separator
        /// A title over the items after it.
        case header
    }

    var title = ""
    var kind: Kind
    var enabled = true
    /// Whether a checkable item is on; nil for one that isn't checkable.
    var checked: Bool?
    var help = ""
    /// Its key in the menu bar.
    var key: (Character, NSEvent.ModifierFlags)?

    static let separator = MenuEntry(kind: .separator)

    static func header(_ title: String) -> MenuEntry {
        MenuEntry(title: title, kind: .header)
    }

    static func item(
        _ title: String, enabled: Bool = true, checked: Bool? = nil, help: String = "",
        key: (Character, NSEvent.ModifierFlags)? = nil, _ run: @escaping @MainActor () -> Void
    ) -> MenuEntry {
        MenuEntry(title: title, kind: .action(run), enabled: enabled, checked: checked, help: help, key: key)
    }

    static func submenu(_ title: String, enabled: Bool = true, _ entries: [MenuEntry]) -> MenuEntry {
        MenuEntry(title: title, kind: .submenu(entries), enabled: enabled)
    }
}

/// The menus of a folder's rows and of its empty space.
@MainActor
enum FileMenus {
    /// The menu of the tab's selected rows: open, rename, move, copy, show.
    static func row(core: Core, tab: TabViewModel) -> [MenuEntry] {
        let id = tab.id
        let count = tab.selectedCount
        // Inside an archive nothing is made or changed, and neither there
        // nor on a server are paths handed to other apps.
        let caps = tab.location.caps
        var entries: [MenuEntry] = [
            .item("Open") { core.update(.openSelection(tab: id)) },
            .item("Open With…", enabled: caps.realPaths) { core.update(.openWith(tab: id)) },
            .item("Quick Look", enabled: caps.realPaths) { core.toggleQuickLook(tab: id) },
            .separator,
            .item(count > 1 ? "Rename \(count) Items…" : "Rename", enabled: count > 0 && !tab.inTrash && caps.rename) {
                core.update(.startRename(tab: id))
            },
            .item("Duplicate", enabled: caps.writable) { core.update(.duplicate(tab: id)) },
        ]
        if tab.canExtract {
            entries += [
                .item("Extract Here", enabled: caps.writable || tab.location.kind == .archive) {
                    core.update(.extractHere(tab: id))
                },
                .item("Extract To…") { core.extractSelection(tab: id) },
            ]
        }
        if caps.writable, caps.realPaths, count > 0 {
            entries.append(.item("Compress…") { core.update(.startCompress(tab: id)) })
        }
        let folders = tab.rows.filter { $0.selected && $0.isDir }
        if caps.realPaths, !folders.isEmpty {
            entries.append(.item("Find Duplicates in Selected Folders") {
                core.update(.findDuplicates(tab: id, selected: true))
            })
        }
        if count == 1, let folder = folders.first, caps.realPaths {
            let path = tab.path(of: folder)
            let favorite = core.view.favorites.contains(path)
            entries.append(.item(favorite ? "Remove from Favorites" : "Add to Favorites") {
                core.update(favorite ? .removeFavorite(path: path) : .addFavorite(path: path))
            })
        }
        if count == 1, let video = tab.rows.first(where: \.selected), video.thumbnailChoice != .none {
            entries.append(.item("Select Thumbnail…") { core.update(.selectThumbnail(tab: id, row: video.index)) })
            if video.thumbnailChoice == .chosen {
                entries.append(.item("Reset Thumbnail") { core.update(.resetThumbnail(tab: id, row: video.index)) })
            }
        }
        let hasFiles = tab.rows.contains { $0.selected && !$0.isDir }
        entries += [
            .item(caps.trash ? "Move to \(core.view.trash.label)" : "Delete…", enabled: caps.writable) {
                core.trashSelection(tab: id)
            },
            transfer(core: core, tab: tab, selected: count > 0 && caps.writable, copy: false),
            transfer(core: core, tab: tab, selected: count > 0, copy: true),
            .separator,
            .item("Copy", enabled: !tab.inTrash) { core.update(.copySelection(tab: id)) },
            .item("Cut", enabled: !tab.inTrash && caps.writable) { core.update(.cutSelection(tab: id)) },
            .item("Copy as Pathname", enabled: caps.realPaths) { core.update(.copyPaths(tab: id)) },
            .separator,
            tags(core: core, tab: tab),
            .separator,
            .item("Show in Finder", enabled: caps.realPaths) { core.update(.revealSelection(tab: id)) },
            .item("Get Info", enabled: caps.realPaths) { core.update(.getInfo(tab: id)) },
            .item("Remove from Open History", enabled: caps.realPaths && !tab.inTrash && hasFiles) {
                core.update(.forgetOpened(tab: id))
            },
        ]
        if !tab.pluginActions.isEmpty {
            entries.append(.separator)
            entries += tab.pluginActions.map { action in
                .item(action.title, help: action.plugin) { core.runPluginAction(action, tab: id) }
            }
        }
        return entries
    }

    /// The menu of Trash rows: put back where possible, delete for good,
    /// and show where it is.
    static func trashRow(core: Core, tab: TabViewModel) -> [MenuEntry] {
        let id = tab.id
        var entries: [MenuEntry] = []
        if core.view.trash.canRestore {
            entries.append(.item("Put Back") { core.update(.restoreSelection(tab: id)) })
        }
        entries += [
            .item("Delete Immediately…") { core.purgeSelection(tab: id) },
            .separator,
            .item("Show in Finder") { core.update(.revealSelection(tab: id)) },
            .item("Copy as Pathname") { core.update(.copyPaths(tab: id)) },
        ]
        return entries
    }

    /// The menu of the folder's empty space: new items, paste, view,
    /// refresh, undo.
    static func emptyArea(core: Core, tab: TabViewModel) -> [MenuEntry] {
        let id = tab.id
        var entries: [MenuEntry] = []
        if !tab.inTrash && !tab.path.isEmpty && tab.location.caps.writable {
            entries += [
                .item("New Folder") { core.update(.newFolder(tab: id)) },
                .item("New Text Document") { core.update(.newTextFile(tab: id)) },
                .item("Paste") { core.update(.paste(tab: id)) },
                .separator,
            ]
        }
        entries += [
            .submenu("View", viewOptions(core: core, tab: tab)),
            .item("Refresh") { core.update(.refresh(tab: id)) },
        ]
        if let undo = core.view.undo {
            entries.append(.item("Undo \(undo.capitalizedFirst)") { core.update(.undo) })
        }
        if !tab.folderPluginActions.isEmpty {
            entries.append(.separator)
            entries += tab.folderPluginActions.map { action in
                .item(action.title, help: action.plugin) { core.runPluginAction(action, tab: id) }
            }
        }
        if !tab.path.isEmpty {
            entries.append(.separator)
            entries += folderActions(core: core, path: tab.path)
        }
        return entries
    }

    /// The toolbar's More menu, Settings… aside (a SwiftUI link): view
    /// options, the inspector, the folder's commands, servers, commands and
    /// shortcuts.
    static func more(core: Core, tab: TabViewModel) -> [MenuEntry] {
        let id = tab.id
        let caps = tab.location.caps
        var entries = viewOptions(core: core, tab: tab)
        entries += [
            .separator,
            .item(core.view.inspectorShown ? "Hide Inspector" : "Show Inspector") {
                core.update(.setInspector(shown: !core.view.inspectorShown))
            },
            .separator,
            .item("Refresh") { core.update(.refresh(tab: id)) },
            .item("Go to Folder…") { core.update(.openGoTo(tab: id)) },
            .item("Open in Terminal", enabled: !tab.path.isEmpty && caps.realPaths) { core.update(.openInTerminal(tab: id)) },
            .item("New Folder", enabled: !tab.path.isEmpty && caps.writable) { core.update(.newFolder(tab: id)) },
            .item("New Text Document", enabled: !tab.path.isEmpty && caps.writable) { core.update(.newTextFile(tab: id)) },
            .separator,
            .item("Connect to Server…") { core.update(.openConnect(tab: id, edit: nil)) },
        ]
        if let server = tab.connection {
            entries.append(.item("Edit This Server…") { core.update(.openConnect(tab: id, edit: server)) })
        }
        entries += [
            .separator,
            .item("Commands…") { core.update(.setPaletteText(text: "")) },
            .item("Keyboard Shortcuts") { core.showingShortcuts = true },
        ]
        return entries
    }

    /// Move To or Copy To: other tabs' folders, favorites and drives, then a
    /// folder picker, as egui's submenu. `selected` says the tab has a
    /// selection to send.
    static func transfer(core: Core, tab: TabViewModel, selected: Bool, copy: Bool) -> MenuEntry {
        let id = tab.id
        var entries: [MenuEntry] = tab.transferTargets.map { folder in
            .item(folder.title, help: "\(folder.detail): \(folder.path)") {
                core.update(copy ? .copyTo(tab: id, folder: folder.path) : .moveTo(tab: id, folder: folder.path))
            }
        }
        if !entries.isEmpty {
            entries.append(.separator)
        }
        entries.append(.item("Choose Folder…") { core.sendSelection(tab: id, copy: copy) })
        return .submenu(copy ? "Copy To" : "Move To", enabled: !tab.inTrash && selected, entries)
    }

    /// Sort, reverse and hidden items for a tab: the toolbar menu, the View
    /// menu and the folder's own.
    static func viewOptions(core: Core, tab: TabViewModel) -> [MenuEntry] {
        let id = tab.id
        var entries: [MenuEntry] = [.header("Sort by")]
        entries += core.view.sorts.map { choice in
            .item(choice.label, checked: choice.sort == tab.view.sort) {
                if choice.sort != tab.view.sort { core.update(.sortBy(tab: id, sort: choice.sort)) }
            }
        }
        entries.append(.submenu("Group by", core.view.groupings.map { choice in
            .item(choice.label, checked: choice.group == tab.view.group) {
                core.update(.setGroupBy(tab: id, group: choice.group))
            }
        }))
        entries += [
            .separator,
            .item("Reverse order", enabled: tab.view.sort != .random, checked: tab.view.invert) {
                core.update(.setReverse(tab: id, reverse: !tab.view.invert))
            },
            .separator,
            .item("Show hidden items", checked: tab.view.showHidden, key: (".", [.command, .shift])) {
                core.update(.setShowHidden(tab: id, show: !tab.view.showHidden))
            },
            .separator,
            .item("as Icons", key: ("1", .command)) { core.update(.setDisplay(tab: id, display: .icons)) },
            .item("as List", key: ("2", .command)) { core.update(.setDisplay(tab: id, display: .list)) },
        ]
        return entries
    }

    /// What every folder offers wherever it is shown: the folder itself, a
    /// crumb, a sidebar row.
    static func folderActions(core: Core, path: String) -> [MenuEntry] {
        let favorite = core.view.favorites.contains(path)
        // The window showing the folder, or the first: found when an item is
        // chosen, so the menu doesn't follow every change to the windows.
        let window = { core.view.snapshot.first { $0.active.path == path } ?? core.view.snapshot.first }
        // Archive and server folders aren't paths other apps can be handed.
        let local = isLocalPath(path)
        return [
            .item("Open in New Tab") {
                if let window = window() { core.newTab(of: window.id, path: path) }
            },
            .item("Paste Into Folder", enabled: local) {
                if let window = window() { core.update(.pasteInto(tab: window.active.id, folder: path)) }
            },
            .item(favorite ? "Remove from Favorites" : "Add to Favorites") {
                core.update(favorite ? .removeFavorite(path: path) : .addFavorite(path: path))
            },
            .item("Open in Finder", enabled: local) { core.update(.openInFileManager(path: path)) },
            .item("Show in Finder", enabled: local) { core.update(.revealPath(path: path)) },
            .item("Copy as Pathname", enabled: local) { core.update(.copyPath(path: path)) },
        ]
    }
}

/// Runs a menu item's closure; the item keeps it alive.
@MainActor
private final class MenuAction: NSObject {
    let run: @MainActor () -> Void

    init(_ run: @escaping @MainActor () -> Void) {
        self.run = run
    }

    @objc func chosen(_: Any?) {
        run()
    }
}

extension NSMenu {
    /// A menu of `entries`, for a file view's right-click.
    @MainActor
    convenience init(entries: [MenuEntry]) {
        self.init()
        autoenablesItems = false
        for entry in entries {
            addItem(Self.item(entry))
        }
    }

    @MainActor
    private static func item(_ entry: MenuEntry) -> NSMenuItem {
        switch entry.kind {
        case .separator:
            return .separator()
        case .header:
            return .sectionHeader(title: entry.title)
        case let .action(run):
            let action = MenuAction(run)
            let item = NSMenuItem(title: entry.title, action: #selector(MenuAction.chosen(_:)), keyEquivalent: "")
            item.target = action
            item.representedObject = action
            item.isEnabled = entry.enabled
            item.state = entry.checked == true ? .on : .off
            item.toolTip = entry.help.isEmpty ? nil : entry.help
            return item
        case let .submenu(entries):
            let item = NSMenuItem(title: entry.title, action: nil, keyEquivalent: "")
            item.submenu = NSMenu(entries: entries)
            item.isEnabled = entry.enabled
            return item
        }
    }
}

/// Whether `path` names a file on this machine, rather than a place inside
/// an archive (`archive:…`) or on a server (`sftp://…` and the like).
func isLocalPath(_ path: String) -> Bool {
    path.hasPrefix("/")
}
