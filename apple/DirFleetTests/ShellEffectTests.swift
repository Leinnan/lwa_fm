import App
import AppKit
import Foundation
import ImageIO
import XCTest

/// Answers every pick with a fixed folder, or cancels when there is none.
private struct FakePicker: FolderPicker {
    let path: String?
    func pick(title _: String) async -> String? { path }
}

/// Records what it was asked for and cancels.
private final class AppPickerSpy: FolderPicker {
    var asked: [String] = []
    func pick(title _: String) async -> String? { nil }
    func pickApp(title: String) async -> String? {
        asked.append(title)
        return nil
    }
}

/// Effects the Swift shell handles itself, answered through `CoreFfi.resolve`.
@MainActor
final class ShellEffectTests: XCTestCase {
    /// Tests never download FFmpeg.
    override class func setUp() {
        super.setUp()
        setenv("DIRFLEET_NO_DOWNLOADS", "1", 1)
    }

    private func waitFor(_ what: String, _ done: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(10)
        while !done() {
            XCTAssertLessThan(Date(), deadline, "timed out waiting for \(what)")
            if Date() >= deadline { return }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    func testOpenFolderShowsThePickedFolder() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_pick_\(UUID().uuidString)")
        try FileManager.default.createDirectory(
            at: folder.appendingPathComponent("inside"), withIntermediateDirectories: true
        )
        defer { try? FileManager.default.removeItem(at: folder) }

        let core = Core(picker: FakePicker(path: folder.path))
        core.update(.newWindow(path: nil))
        core.update(.openFolder(tab: 1))
        try await waitFor("the picked folder") {
            core.window(1)?.active.path == folder.path && core.window(1)?.active.loading == false
        }
        XCTAssertEqual(core.window(1)?.active.rows.map(\.name), ["inside"])
    }

    /// The Trash is read for real: with Full Disk Access it lists, without
    /// it the tab says why. Either way the tab shows the Trash.
    func testTheTrashOpensInATabAndBackLeavesIt() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_trash_\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: folder.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        core.update(.openTrash(tab: 1))
        try await waitFor("the Trash") {
            core.window(1)?.active.inTrash == true && core.window(1)?.active.loading == false
        }
        XCTAssertEqual(core.window(1)?.active.title, core.view.trash.label)
        XCTAssertFalse(core.view.trash.canRestore, "macOS cannot put items back")
        XCTAssertEqual(core.window(1)?.active.nav.up, false)

        core.update(.back(tab: 1))
        try await waitFor("the folder again") { core.window(1)?.active.path == folder.path }
        XCTAssertEqual(core.window(1)?.active.inTrash, false)
    }

    func testSearchFiltersAsYouTypeAndFindsResultsInSubfolders() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_search_\(UUID().uuidString)")
        let deep = folder.appendingPathComponent("deep/inner")
        try FileManager.default.createDirectory(at: deep, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        for file in [folder.appendingPathComponent("report.pdf"),
                     folder.appendingPathComponent("notes.txt"),
                     deep.appendingPathComponent("old-report.md")] {
            try Data("x".utf8).write(to: file)
        }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: folder.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        core.update(.setSearchText(tab: 1, text: "rep"))
        try await waitFor("the filtered folder") {
            core.window(1)?.active.loading == false && core.window(1)?.active.totalRows == 1
        }
        XCTAssertEqual(core.window(1)?.active.rows.first?.highlights, [NameRange(start: 0, end: 3)])

        core.update(.setSearchDepth(tab: 1, depth: 3))
        try await waitFor("the walk through subfolders") {
            core.window(1)?.active.search?.searching == false && core.window(1)?.active.totalRows == 2
        }
        let tab = try XCTUnwrap(core.window(1)?.active)
        XCTAssertTrue(tab.showFolder)
        XCTAssertEqual(Set(tab.rows.map(\.folder)), ["", "deep/inner"])

        core.update(.closeSearch(tab: 1))
        try await waitFor("the whole folder") { core.window(1)?.active.totalRows == 3 }
        XCTAssertNil(core.window(1)?.active.search)
    }

    func testTheSidebarShowsFoldersDrivesFavoritesAndRecentFolders() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_sidebar_\(UUID().uuidString)")
        let other = dir.appendingPathComponent("other")
        try FileManager.default.createDirectory(at: other, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        core.update(.started(open: dir.path, home: NSHomeDirectory()))
        let sections = { core.view.snapshot.first?.sidebar ?? [] }
        func items(_ section: SidebarSection) -> [SidebarItem] {
            sections().first { $0.section == section }?.items ?? []
        }
        try await waitFor("the user's folders and the drives") {
            !items(.drives).isEmpty && items(.locations).count > 1
        }
        XCTAssertEqual(items(.locations).first?.path, NSHomeDirectory())
        XCTAssertEqual(items(.locations).last?.trash, true)
        XCTAssertTrue(items(.drives).contains { $0.path == "/" }, "the boot volume is listed")

        core.update(.addFavorite(path: dir.path))
        try await waitFor("the favorite") { !items(.favorites).isEmpty }
        XCTAssertEqual(items(.favorites).map(\.path), [dir.path])
        XCTAssertEqual(items(.favorites).first?.active, true)

        let tab = try XCTUnwrap(core.view.snapshot.first?.active.id)
        core.update(.navigate(tab: tab, path: other.path))
        core.update(.navigate(tab: tab, path: dir.path))
        try await waitFor("the recent folder") { !items(.recent).isEmpty }
        XCTAssertEqual(items(.recent).map(\.path), [other.path], "recent leaves out the folder shown")
    }

    func testOpenWithAsksTheShellForAnApp() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_openwith_\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try Data("x".utf8).write(to: folder.appendingPathComponent("a.txt"))

        let spy = AppPickerSpy()
        let core = Core(picker: spy)
        core.update(.newWindow(path: folder.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 1 }
        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        core.update(.openWith(tab: 1))
        try await waitFor("the app picker") { !spy.asked.isEmpty }
        XCTAssertEqual(spy.asked, ["Open with"])
    }

    /// Real disk changes through the Rust worker. The Trash is left out: on
    /// macOS it asks for permission to drive Finder.
    func testFileOperationsChangeTheDiskAndUndoReverts() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_ops_\(UUID().uuidString)")
        let other = dir.appendingPathComponent("other")
        try fm.createDirectory(at: other, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: dir.appendingPathComponent("a.txt"))
        try Data("y".utf8).write(to: other.appendingPathComponent("a.txt"))
        func exists(_ name: String) -> Bool { fm.fileExists(atPath: dir.appendingPathComponent(name).path) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 2 }

        core.update(.newFolder(tab: 1))
        try await waitFor("the new folder, being renamed") { core.window(1)?.active.renaming != nil }
        XCTAssertTrue(exists("New folder"))
        core.update(.rename(tab: 1, name: "Made"))
        try await waitFor("the rename") { exists("Made") && core.view.undo == "rename" }

        core.update(.undo)
        try await waitFor("the undone rename") { exists("New folder") && !exists("Made") }

        let row = { (name: String) in core.window(1)?.active.rows.first { $0.name == name }?.index }
        try await waitFor("a.txt listed") { row("a.txt") != nil }
        core.update(.click(tab: 1, row: row("a.txt")!, command: false, shift: false))
        core.update(.duplicate(tab: 1))
        try await waitFor("the duplicate") { (try? fm.contentsOfDirectory(atPath: dir.path).count) == 4 }

        core.update(.click(tab: 1, row: row("a.txt")!, command: false, shift: false))
        core.update(.copyTo(tab: 1, folder: other.path))
        try await waitFor("the clash") { core.view.conflict != nil }
        XCTAssertEqual(core.view.conflict?.name, "a.txt")
        core.update(.resolveConflict(choice: .keepBoth))
        try await waitFor("a kept copy") { (try? fm.contentsOfDirectory(atPath: other.path).count) == 2 }
        XCTAssertEqual(try String(contentsOf: other.appendingPathComponent("a.txt"), encoding: .utf8), "y")
    }

    func testThePathBarListsSubfoldersAndGoToFolderChecksTheFolder() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_path_\(UUID().uuidString)")
        for name in ["summer", "spring", "winter"] {
            try fm.createDirectory(at: dir.appendingPathComponent(name), withIntermediateDirectories: true)
        }
        defer { try? fm.removeItem(at: dir) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 3 }
        XCTAssertEqual(core.window(1)?.active.crumbs.last?.title, dir.lastPathComponent)

        core.update(.listChildren(tab: 1, path: dir.path))
        try await waitFor("the subfolders") { core.window(1)?.active.children != nil }
        XCTAssertEqual(core.window(1)?.active.children?.names, ["spring", "summer", "winter"])

        core.update(.openGoTo(tab: 1))
        core.update(.goToTyped(tab: 1, text: dir.path + "/s"))
        try await waitFor("the matches") { core.window(1)?.active.goto?.matches.count == 2 }
        core.update(.goToTyped(tab: 1, text: dir.path + "/autumn"))
        core.update(.goToSubmit(tab: 1, path: nil))
        try await waitFor("the missing folder") { core.window(1)?.active.goto?.error != nil }
        core.update(.goToSubmit(tab: 1, path: dir.appendingPathComponent("winter").path))
        try await waitFor("the folder opened") { core.window(1)?.active.title == "winter" }
        XCTAssertNil(core.window(1)?.active.goto)
    }

    func testAFinishedOperationShowsAToastThatGoesAway() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_toast_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: dir.appendingPathComponent("a.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 1 }
        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        core.update(.duplicate(tab: 1))
        try await waitFor("the toast") { !core.view.toasts.isEmpty }
        XCTAssertEqual(core.view.toasts.first?.text, "Duplicated 1 item")
        XCTAssertEqual(core.view.toasts.first?.kind, .success)
        try await waitFor("the toast to expire") { core.view.toasts.isEmpty }
    }

    func testTheInspectorDescribesTheSelectionAndAddsUpAFolder() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_inspect_\(UUID().uuidString)")
        let sub = dir.appendingPathComponent("sub")
        try fm.createDirectory(at: sub, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data(repeating: 1, count: 5000).write(to: sub.appendingPathComponent("big.bin"))
        try Data("abc".utf8).write(to: dir.appendingPathComponent("a.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 2 }
        core.update(.setInspector(shown: true))
        core.update(.click(tab: 1, row: 1, command: false, shift: false))
        try await waitFor("the file described") { core.window(1)?.active.inspector?.item?.name == "a.txt" }
        XCTAssertEqual(core.window(1)?.active.inspector?.item?.size, .known("3 B"))

        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        try await waitFor("the folder described") { core.window(1)?.active.inspector?.item?.isDir == true }
        core.update(.calculateSize(path: sub.path))
        try await waitFor("the folder's size") {
            if case .known = core.window(1)?.active.inspector?.item?.size { return true }
            return false
        }

        core.update(.selectAll(tab: 1))
        try await waitFor("the summary") { core.window(1)?.active.inspector?.summary?.count == 2 }
    }

    func testTheInspectorWorksOutChecksumsAndComparesThem() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_checksums_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        let file = dir.appendingPathComponent("a.txt")
        try Data("abc".utf8).write(to: file)
        try Data("\(sha256)  a.txt\n".utf8).write(to: dir.appendingPathComponent("a.txt.sha256"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 2 }
        core.update(.setInspector(shown: true))
        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        let checksums = { core.window(1)?.active.inspector?.item?.checksums }
        try await waitFor("the file's checksums") { checksums() != nil }
        XCTAssertEqual(core.window(1)?.active.inspector?.item?.name, "a.txt")

        core.update(.computeChecksum(path: file.path, algorithm: .sha256))
        try await waitFor("SHA-256") { checksums()?.rows.first { $0.algorithm == .sha256 }?.value == sha256 }

        core.update(.verifyChecksum(path: file.path, expected: sha256.uppercased()))
        try await waitFor("a match") { checksums()?.verdict == .match }
        core.update(.verifyChecksum(path: file.path, expected: String(repeating: "0", count: 64)))
        try await waitFor("a mismatch") { checksums()?.verdict == .mismatch }
        core.update(.verifyChecksum(path: file.path, expected: ""))
        try await waitFor("no comparison") { checksums()?.verdict == ChecksumVerdict.none }

        let sidecar = try XCTUnwrap(checksums()?.sidecars.first)
        XCTAssertTrue(sidecar.hasSuffix("a.txt.sha256"))
        core.update(.verifySidecar(path: file.path, sidecar: sidecar))
        try await waitFor("the checksum file's match") { checksums()?.verdict == .match }
    }

    func testImagesGetThumbnailsInRowsTilesAndTheInspector() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_thumbs_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let wide = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 400, pixelsHigh: 200, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        )!
        for x in 0 ..< 400 { for y in 0 ..< 200 { wide.setColor(.systemRed, atX: x, y: y) } }
        try wide.representation(using: .png, properties: [:])!.write(to: dir.appendingPathComponent("wide.png"))
        try Data("abc".utf8).write(to: dir.appendingPathComponent("notes.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let row = { (name: String) in core.window(1)?.active.rows.first { $0.name == name } }
        try await waitFor("the list thumbnail") { row("wide.png")?.thumbnail.isEmpty == false }
        let listFile = try XCTUnwrap(row("wide.png")?.thumbnail)
        let listImage = try XCTUnwrap(NSBitmapImageRep(data: Data(contentsOf: URL(fileURLWithPath: listFile))))
        XCTAssertEqual([listImage.pixelsWide, listImage.pixelsHigh], [64, 32])
        XCTAssertEqual(row("notes.txt")?.thumbnail, "", "only images and videos")

        core.update(.setDisplay(tab: 1, display: .icons))
        try await waitFor("the tile thumbnail") {
            guard let file = row("wide.png")?.thumbnail, !file.isEmpty else { return false }
            return file != listFile
        }
        let tile = try XCTUnwrap(NSImage(contentsOfFile: row("wide.png")!.thumbnail))
        XCTAssertGreaterThan(tile.size.width, 64)

        core.update(.setInspector(shown: true))
        let wideRow = try XCTUnwrap(row("wide.png")?.index)
        core.update(.click(tab: 1, row: wideRow, command: false, shift: false))
        try await waitFor("the preview") {
            if case .ready = core.window(1)?.active.inspector?.item?.preview { return true }
            return false
        }
        let notesRow = try XCTUnwrap(row("notes.txt")?.index)
        core.update(.click(tab: 1, row: notesRow, command: false, shift: false))
        try await waitFor("no preview for text") { core.window(1)?.active.inspector?.item?.preview == PreviewState.none }
    }

    func testAGifTilePlaysOnHoverAndWhenSelected() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_play_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        // A two-frame GIF, red then blue.
        let gif = dir.appendingPathComponent("loop.gif")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(gif as CFURL, "com.compuserve.gif" as CFString, 2, nil))
        for color in [NSColor.systemRed, NSColor.systemBlue] {
            let frame = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: 200, pixelsHigh: 100, bitsPerSample: 8,
                samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                bytesPerRow: 0, bitsPerPixel: 0
            )!
            for x in 0 ..< 200 { for y in 0 ..< 100 { frame.setColor(color, atX: x, y: y) } }
            let delay = [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: 0.1]]
            CGImageDestinationAddImage(destination, try XCTUnwrap(frame.cgImage), delay as CFDictionary)
        }
        XCTAssertTrue(CGImageDestinationFinalize(destination))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let row = { core.window(1)?.active.rows.first { $0.name == "loop.gif" } }
        try await waitFor("the folder") { row() != nil }
        core.update(.setDisplay(tab: 1, display: .icons))
        core.update(.hoverRow(tab: 1, row: 0, inside: true))
        try await waitFor("the tile playing") { row()?.animation.isEmpty == false }
        let file = try XCTUnwrap(row()?.animation)
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(URL(fileURLWithPath: file) as CFURL, nil))
        XCTAssertEqual(CGImageSourceGetCount(source), 2, "both frames play")

        core.update(.hoverRow(tab: 1, row: 0, inside: false))
        try await waitFor("the tile stopping") { row()?.animation == "" }

        var settings = core.view.settings
        settings.animateSelectedPreviews = true
        core.update(.changeSettings(settings: settings))
        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        try await waitFor("the selected tile playing") { row()?.animation == file }
    }

    func testListingDetailsDatesPermissionsAndPackages() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_details_\(UUID().uuidString)")
        let locked = dir.appendingPathComponent("locked")
        let app = dir.appendingPathComponent("Tool.app/Contents")
        try fm.createDirectory(at: locked, withIntermediateDirectories: true)
        try fm.createDirectory(at: app, withIntermediateDirectories: true)
        try Data("<plist/>".utf8).write(to: app.appendingPathComponent("Info.plist"))
        try Data(repeating: 1, count: 2500).write(to: dir.appendingPathComponent("notes.txt"))
        defer {
            try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: locked.path)
            try? fm.removeItem(at: dir)
        }

        // Started, the core gets the time and dates read as time ago.
        let core = Core(picker: FakePicker(path: nil))
        var window: UInt32?
        core.start(open: dir.path, home: dir.path) { window = $0 }
        let row = { (name: String) in core.window(window)?.active.rows.first { $0.name == name } }
        try await waitFor("the folder") { row("notes.txt") != nil }
        let modified = try XCTUnwrap(core.view.columns.dropFirst().firstIndex { $0.column == .modified }) - 1
        try await waitFor("a date as time ago") { row("notes.txt")?.cells[modified] == "Just now" }
        XCTAssertTrue(row("notes.txt")?.tooltip.hasPrefix("Modified: ") == true, "the exact date in the tooltip")
        XCTAssertEqual(row("notes.txt")?.detail, "2.5 KB")

        // An app bundle is one item, not a folder to open.
        XCTAssertEqual(row("Tool.app")?.isDir, false)
        XCTAssertEqual(core.window(window)?.active.totalRows, 3)

        // A folder the app may not read offers the Privacy settings.
        try fm.setAttributes([.posixPermissions: 0], ofItemAtPath: locked.path)
        let tab = try XCTUnwrap(core.window(window)?.active.id)
        core.update(.navigate(tab: tab, path: locked.path))
        try await waitFor("the refusal") { core.window(window)?.active.denied == true }
        XCTAssertTrue(core.window(window)?.active.error?.contains("locked") == true)
    }

    func testFileOperationsRenameManyMoveToDeleteAndListActivity() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_ops_\(UUID().uuidString)")
        let other = dir.appendingPathComponent("other")
        try fm.createDirectory(at: other, withIntermediateDirectories: true)
        try fm.createDirectory(at: dir.appendingPathComponent("Tool.app/Contents"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["a.jpg", "b.jpg"] {
            try Data("x".utf8).write(to: dir.appendingPathComponent(name))
        }
        let exists = { (path: String) in fm.fileExists(atPath: dir.appendingPathComponent(path).path) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let tab = { core.window(1)?.active }
        let index = { (name: String) in tab()?.rows.first { $0.name == name }?.index }
        try await waitFor("the folder") { tab()?.totalRows == 4 }

        // A new text document is made and renamed in place.
        core.update(.newTextFile(tab: 1))
        try await waitFor("the new document renaming") { tab()?.renaming != nil }
        core.update(.rename(tab: 1, name: "notes.txt"))
        try await waitFor("the document on disk") { exists("notes.txt") }

        // Two selected items renamed at once, from a pattern.
        try await waitFor("the document listed") { tab()?.totalRows == 5 }
        core.update(.click(tab: 1, row: try XCTUnwrap(index("a.jpg")), command: false, shift: false))
        core.update(.click(tab: 1, row: try XCTUnwrap(index("b.jpg")), command: true, shift: false))
        core.update(.startRename(tab: 1))
        try await waitFor("batch rename") { tab()?.batchRename != nil }
        var fields = try XCTUnwrap(tab()?.batchRename?.fields)
        fields.template = "Trip {n}{ext}"
        core.update(.setBatchRename(tab: 1, fields: fields))
        try await waitFor("the preview") { tab()?.batchRename?.items.map(\.new) == ["Trip 1.jpg", "Trip 2.jpg"] }
        core.update(.applyBatchRename(tab: 1))
        try await waitFor("both renamed") { exists("Trip 1.jpg") && exists("Trip 2.jpg") && !exists("a.jpg") }

        // Move To another tab's folder, from the submenu's targets.
        core.update(.newTab(window: 1, path: other.path))
        try await waitFor("the other tab") { tab()?.path == other.path }
        core.update(.activateTab(tab: 1))
        try await waitFor("back in the first tab") { tab()?.id == 1 && index("Trip 1.jpg") != nil }
        let target = try XCTUnwrap(tab()?.transferTargets.first { $0.path == other.path })
        XCTAssertEqual(target.detail, "Tab")
        core.update(.click(tab: 1, row: try XCTUnwrap(index("Trip 1.jpg")), command: false, shift: false))
        core.update(.moveTo(tab: 1, folder: target.path))
        try await waitFor("the move") { fm.fileExists(atPath: other.appendingPathComponent("Trip 1.jpg").path) }

        // Delete permanently (the shell has already confirmed).
        try await waitFor("the move listed") { index("Trip 1.jpg") == nil && index("Trip 2.jpg") != nil }
        core.update(.click(tab: 1, row: try XCTUnwrap(index("Trip 2.jpg")), command: false, shift: false))
        core.update(.deleteSelection(tab: 1))
        try await waitFor("the deletion") { !exists("Trip 2.jpg") }

        // Each finished operation is in the Activity list, newest first.
        try await waitFor("the activity") { core.view.activity.count >= 4 }
        XCTAssertTrue(core.view.activity.allSatisfy { $0.state == .done })

        // An app bundle opens as a folder from Show Package Contents.
        try await waitFor("the bundle listed") { index("Tool.app") != nil }
        core.update(.click(tab: 1, row: try XCTUnwrap(index("Tool.app")), command: false, shift: false))
        core.update(.showPackageContents(tab: 1))
        try await waitFor("inside the bundle") { tab()?.path.hasSuffix("Tool.app") == true }
    }

    func testAccessTerminalAndAboutAfterStart() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("dirfleet_access_\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let core = Core(picker: FakePicker(path: nil))
        var window: UInt32?
        core.start(open: dir.path, home: dir.path) { window = $0 }
        try await waitFor("the folder") { core.window(window)?.active.loading == false }

        // The test runner is not a built app: no Full Disk Access banner.
        try await waitFor("the terminal check") { core.view.access.terminalFound }
        XCTAssertEqual(core.view.access.prompt, .hidden)
        XCTAssertFalse(core.view.access.diskAccessApplies)
        XCTAssertTrue(core.view.access.version.hasPrefix("Version "))

        var settings = core.view.settings
        settings.terminal = "Definitely Not A Terminal 42"
        core.update(.changeSettings(settings: settings))
        try await waitFor("the missing terminal noticed") { !core.view.access.terminalFound }
        settings.terminal = "Terminal"
        core.update(.changeSettings(settings: settings))
        try await waitFor("Terminal found again") { core.view.access.terminalFound }
    }

    func testContentSearchReadsFilesShowsTheMatchAndSkipsIgnoredOnes() async throws {
        let fm = FileManager.default
        let folder = fm.temporaryDirectory.appendingPathComponent("dirfleet_content_\(UUID().uuidString)")
        let build = folder.appendingPathComponent("build")
        try fm.createDirectory(at: build, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: folder) }
        try Data("first line\nthe needle is here\n".utf8).write(to: folder.appendingPathComponent("a.txt"))
        try Data("nothing to see\n".utf8).write(to: folder.appendingPathComponent("b.txt"))
        try Data("a needle too\n".utf8).write(to: build.appendingPathComponent("c.txt"))
        try Data("build/\n".utf8).write(to: folder.appendingPathComponent(".gitignore"))
        // A .gitignore counts inside a repository.
        try fm.createDirectory(at: folder.appendingPathComponent(".git"), withIntermediateDirectories: true)

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: folder.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        core.update(.setSearchText(tab: 1, text: "content:needle"))
        try await waitFor("the term waiting for Return") { core.window(1)?.active.search?.contentPending == true }
        core.update(.commitSearchText(tab: 1))
        let done = { core.window(1)?.active.search?.searching == false && core.window(1)?.active.search?.contentPending == false }
        try await waitFor("the folder's own match") { done() && core.window(1)?.active.totalRows == 1 }
        let tab = try XCTUnwrap(core.window(1)?.active)
        XCTAssertTrue(tab.showMatch)
        let row = try XCTUnwrap(tab.rows.first { $0.name == "a.txt" })
        XCTAssertEqual(row.matched, "the needle is here")
        XCTAssertEqual(row.matchedLine, 2)
        XCTAssertEqual(row.matchedHighlights, [NameRange(start: 4, end: 10)])

        core.update(.setSearchDepth(tab: 1, depth: 3))
        try await waitFor("the subfolder's match too") { done() && core.window(1)?.active.totalRows == 2 }
        core.update(.setSearchIgnored(tab: 1, on: true))
        try await waitFor("the ignored folder left out") {
            done() && core.window(1)?.active.search?.skipIgnored == true && core.window(1)?.active.totalRows == 1
        }
        XCTAssertEqual(core.window(1)?.active.rows.first?.name, "a.txt")
    }

    func testSearchUndoNoResultsOffersAndEscape() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_search2_\(UUID().uuidString)")
        let deep = dir.appendingPathComponent("a/b")
        try fm.createDirectory(at: deep, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: deep.appendingPathComponent("hidden-gem.txt"))
        try Data("x".utf8).write(to: dir.appendingPathComponent("notes.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let tab = { core.window(1)?.active }
        try await waitFor("the folder") { tab()?.totalRows == 2 }

        // Nothing here: the bar offers subfolders, which find it.
        core.update(.setSearchText(tab: 1, text: "gem"))
        try await waitFor("the offer") { tab()?.search?.offerSubfolders == true && tab()?.totalRows == 0 }
        XCTAssertFalse(core.view.searchHelp.isEmpty)
        core.update(.setSearchDepth(tab: 1, depth: 4))
        try await waitFor("the deep result") { tab()?.rows.first?.name == "hidden-gem.txt" }
        XCTAssertEqual(tab()?.search?.offerSubfolders, false)

        // Search edits are on the Edit menu's Undo.
        XCTAssertEqual(core.view.undo, "search subfolders")
        core.update(.undo)
        try await waitFor("the depth undone") { tab()?.search?.depth == 1 }
        XCTAssertEqual(core.view.redo, "search subfolders")

        // Escape: the text goes, then the search closes.
        core.update(.searchEscape(tab: 1))
        try await waitFor("the text cleared") { tab()?.search?.text == "" }
        core.update(.searchEscape(tab: 1))
        try await waitFor("the search closed") { tab()?.search == nil && tab()?.totalRows == 2 }
    }

    func testFramesSectionOrderAndFolderViewsComeBackAndSavedSearchesOpenInNewTabs() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_persist_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("home")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: folder.appendingPathComponent("report.txt"))
        let stateFile = dir.appendingPathComponent("state.json").path

        let first = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        var window: UInt32?
        first.start(open: nil, home: folder.path) { window = $0 }
        try await waitFor("home") { first.window(window)?.active.totalRows == 1 }
        let id = try XCTUnwrap(window)
        let tab = try XCTUnwrap(first.window(window)?.active.id)
        let frame = WindowFrame(x: 120, y: 80, width: 820, height: 540)
        first.update(.windowFramed(window: id, frame: frame))
        first.update(.addFavorite(path: folder.path))
        first.update(.setDisplay(tab: tab, display: .icons))
        try await waitFor("favorites shown") { first.window(window)?.sidebar.first?.section == .favorites }
        let last = try XCTUnwrap(first.window(window)?.sidebar.last?.section)
        first.update(.moveSidebarSection(section: last, to: .favorites))
        try await waitFor("the order changed") { first.window(window)?.sidebar.first?.section == last }

        // A saved search opens in a new window (a native tab in the app).
        first.update(.setSearchText(tab: tab, text: "report"))
        first.update(.saveSearch(tab: tab, name: "Reports"))
        try await waitFor("saved") { !first.view.savedSearches.isEmpty }
        first.update(.closeSearch(tab: tab))
        first.update(.runSavedSearchInNewWindow(tab: tab, id: first.view.savedSearches[0].id))
        try await waitFor("the new window") {
            first.view.snapshot.count == 2 && first.view.snapshot[1].active.saved?.name == "Reports"
        }
        XCTAssertEqual(first.view.snapshot[1].active.path, folder.path)
        try await waitFor("the state saved") {
            (try? String(contentsOfFile: stateFile, encoding: .utf8))?.contains("820") == true
        }

        let second = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        var again: UInt32?
        second.start(open: nil, home: folder.path) { again = $0 }
        try await waitFor("restored") { second.window(again)?.active.totalRows == 1 }
        XCTAssertEqual(second.window(again)?.frame, frame)
        XCTAssertEqual(second.window(again)?.active.view.display, .icons, "the folder's own view")
        try await waitFor("the moved section first again") { second.window(again)?.sidebar.first?.section == last }
    }

    func testTheStatusLineShowsFreeSpaceAndARightClickSelectsItsRow() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_status_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["a.txt", "b.txt"] {
            try Data("x".utf8).write(to: dir.appendingPathComponent(name))
        }
        let core = Core(picker: FakePicker(path: nil))
        var window: UInt32?
        core.start(open: dir.path, home: dir.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the folder") { tab()?.totalRows == 2 }

        // The drives are listed: the folder's drive says how much room it has.
        try await waitFor("the drive's free space") { tab()?.driveStatus?.free.hasSuffix("available") == true }
        XCTAssertTrue(tab()?.driveStatus?.detail.contains("free of") == true)
        XCTAssertNil(tab()?.driveStatus?.eject, "the system disk isn't ejected")

        let id = try XCTUnwrap(tab()?.id)
        core.update(.click(tab: id, row: 0, command: false, shift: false))
        core.update(.contextClick(tab: id, row: 1))
        try await waitFor("the right-clicked row selected") {
            tab()?.rows.filter(\.selected).map(\.name) == ["b.txt"]
        }
    }

    /// Reading a file updates when it was last opened, which no folder
    /// watcher reports; coming back to the window reads the folder again.
    func testComingBackToTheWindowReordersAFolderSortedByDateOpened() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_focus_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        // Opened at the start of 2001 and of 2000, changed in 2002: APFS
        // only notes a read of a file opened before its last change.
        for (name, opened) in [("a.txt", 978_307_200), ("b.txt", 946_684_800)] {
            let file = dir.appendingPathComponent(name)
            try Data("x".utf8).write(to: file)
            var times = [timeval(tv_sec: opened, tv_usec: 0), timeval(tv_sec: 1_009_843_200, tv_usec: 0)]
            XCTAssertEqual(utimes(file.path, &times), 0)
        }
        let core = Core(picker: FakePicker(path: nil))
        var window: UInt32?
        core.start(open: dir.path, home: dir.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the folder") { tab()?.totalRows == 2 }
        let id = try XCTUnwrap(tab()?.id)
        core.update(.sortBy(tab: id, sort: .accessed))
        try await waitFor("sorted by date opened") { tab()?.view.sort == .accessed && tab()?.loading == false }
        // A new folder shows up once the folder is watched (folders come first).
        try fm.createDirectory(at: dir.appendingPathComponent("c"), withIntermediateDirectories: false)
        try await waitFor("the watch running") { tab()?.totalRows == 3 && tab()?.loading == false }
        let files = { tab()?.rows.map(\.name).filter { $0.hasSuffix(".txt") } }
        let before = try XCTUnwrap(files())

        // Open the one opened longest ago, as another app would.
        _ = try Data(contentsOf: dir.appendingPathComponent("b.txt"))
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(files(), before, "nothing tells the app yet")

        let nsWindow = NSWindow(contentRect: .init(x: 0, y: 0, width: 400, height: 300),
                                styleMask: [.titled], backing: .buffered, defer: true)
        core.register(window: try XCTUnwrap(window), nsWindow: nsWindow)
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: nsWindow)
        try await waitFor("read again, in the new order") { files() == before.reversed() }
    }

    /// Files opened earlier (the history beside the state file) show when
    /// and how often; a file is forgotten, then the whole history, on disk too.
    func testOpenHistoryShowsInColumnsAndIsForgottenAndCleared() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_opened_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("files")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["a.txt", "b.txt"] {
            try Data("x".utf8).write(to: folder.appendingPathComponent(name))
        }
        let history = dir.appendingPathComponent("open_history.json")
        let opened = [
            folder.appendingPathComponent("a.txt").path: ["last_opened": 1_762_610_580, "count": 3],
            folder.appendingPathComponent("b.txt").path: ["last_opened": 1_762_610_000, "count": 2],
        ]
        try JSONSerialization.data(withJSONObject: opened).write(to: history)

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the folder") { tab()?.totalRows == 2 && tab()?.loading == false }
        if !core.view.columns.contains(where: { $0.column == .openCount }) {
            core.update(.toggleColumn(column: .openCount))
        }
        // Cells follow the shown columns after Name.
        let opens = {
            core.view.columns.dropFirst().firstIndex { $0.column == .openCount }.map { index in
                tab()?.rows.map { $0.cells[index - 1] } ?? []
            } ?? []
        }
        try await waitFor("the counts") { opens() == ["3", "2"] }

        let id = try XCTUnwrap(tab()?.id)
        core.update(.click(tab: id, row: 0, command: false, shift: false))
        core.update(.forgetOpened(tab: id))
        try await waitFor("a.txt forgotten") { opens() == ["", "2"] }
        let kept = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: history)) as? [String: Any])
        XCTAssertEqual(kept.keys.map { URL(fileURLWithPath: $0).lastPathComponent }, ["b.txt"])

        core.update(.clearOpenHistory)
        try await waitFor("everything forgotten") { opens() == ["", ""] }
        let left = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: history)) as? [String: Any])
        XCTAssertTrue(left.isEmpty)

        var settings = core.view.settings
        settings.trackOpenHistory = false
        core.update(.changeSettings(settings: settings))
        try await waitFor("opens no longer remembered") { core.view.settings.trackOpenHistory == false }
    }

    /// A real video's frames are offered, one becomes its thumbnail (kept
    /// beside the state file), and resetting it, or all, brings the default back.
    /// Needs FFmpeg, as the shared media code does; skipped without it.
    func testAVideosThumbnailIsChosenFromItsFramesAndReset() async throws {
        let ffmpeg = ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"]
            .first { FileManager.default.isExecutableFile(atPath: $0) }
        guard let tool = ffmpeg else { throw XCTSkip("FFmpeg isn't installed") }
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_picker_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("videos")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let clip = folder.appendingPathComponent("clip.mp4")
        let make = Process()
        make.executableURL = URL(fileURLWithPath: tool)
        make.arguments = ["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=duration=6:size=320x180:rate=10",
                          "-pix_fmt", "yuv420p", clip.path]
        try make.run()
        make.waitUntilExit()
        XCTAssertEqual(make.terminationStatus, 0)
        let choices = dir.appendingPathComponent("thumbnail_choices.json")

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the video") { tab()?.rows.first?.thumbnailChoice == .automatic }
        let id = try XCTUnwrap(tab()?.id)

        core.update(.selectThumbnail(tab: id, row: 0))
        let ready = { core.view.thumbnailPicker?.frames.filter { !$0.image.isEmpty } ?? [] }
        try await waitFor("two frames extracted") { ready().count >= 2 }
        XCTAssertEqual(core.view.thumbnailPicker?.duration, "0:06")
        XCTAssertTrue(fm.fileExists(atPath: ready()[0].image), "frames are image files")
        let other = try XCTUnwrap(ready().first { $0.badge != "Default" })
        core.update(.selectPickerFrame(atMs: other.atMs))
        try await waitFor("can use it") { core.view.thumbnailPicker?.canApply == true }
        core.update(.usePickerFrame)
        try await waitFor("chosen") { core.view.thumbnailPicker == nil && tab()?.rows.first?.thumbnailChoice == .chosen }
        let kept = try String(contentsOf: choices, encoding: .utf8)
        XCTAssertTrue(kept.contains("clip.mp4") && kept.contains("\(other.atMs)"), kept)
        try await waitFor("the poster from that frame") { tab()?.rows.first?.thumbnail.contains("_t\(other.atMs)") == true }

        core.update(.resetThumbnail(tab: id, row: 0))
        try await waitFor("the default again") { tab()?.rows.first?.thumbnailChoice == .automatic }
        XCTAssertFalse(try String(contentsOf: choices, encoding: .utf8).contains("clip.mp4"))

        // Chosen again, then Settings' Reset All.
        core.update(.selectThumbnail(tab: id, row: 0))
        try await waitFor("the frames again") { ready().contains { $0.atMs == other.atMs } }
        core.update(.selectPickerFrame(atMs: other.atMs))
        core.update(.usePickerFrame)
        try await waitFor("chosen again") { tab()?.rows.first?.thumbnailChoice == .chosen }
        core.update(.resetAllThumbnails)
        try await waitFor("all reset") { tab()?.rows.first?.thumbnailChoice == .automatic }
        XCTAssertEqual(try String(contentsOf: choices, encoding: .utf8), "{}")
    }

    /// A plugin in the plugins folder beside the state: off until turned on
    /// and its permission allowed, then its action is offered for a file and
    /// runs in Lua.
    func testAUserPluginIsTurnedOnAndItsActionRunsOnTheSelection() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_plugins_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("files")
        let plugin = dir.appendingPathComponent("plugins/io.example.hello")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        try fm.createDirectory(at: plugin, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: folder.appendingPathComponent("a.txt"))
        try Data("""
        api_version = 1
        id = "io.example.hello"
        name = "Hello"
        version = "1.0.0"
        author = "Tests"
        permissions = ["clipboard"]

        [[action]]
        id = "greet"
        title = "Say Hello"
        context_menu = "entry"
        targets = { kind = "files" }
        """.utf8).write(to: plugin.appendingPathComponent("plugin.toml"))
        try Data("""
        local M = { actions = {} }
        function M.actions.greet(ctx)
          dirfleet.notify("Hello " .. ctx.targets[1].name, "success")
        end
        return M
        """.utf8).write(to: plugin.appendingPathComponent("main.lua"))

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        let tab = { core.window(window)?.active }
        let hello = { core.view.plugins.plugins.first { $0.id == "io.example.hello" } }
        try await waitFor("the plugin found") { hello() != nil && tab()?.totalRows == 1 }
        XCTAssertEqual(hello()?.status, "Off", "a user's plugin starts off")
        XCTAssertTrue(core.view.plugins.plugins.contains { $0.bundled }, "the built-in ones are listed too")

        core.update(.setPluginEnabled(id: "io.example.hello", enabled: true))
        try await waitFor("waiting for approval") { hello()?.needsApproval == true }
        XCTAssertEqual(hello()?.permissions, ["Write to the clipboard"])
        core.update(.approvePlugin(id: "io.example.hello"))
        try await waitFor("running") { hello()?.status == "Running" }
        let id = try XCTUnwrap(tab()?.id)
        core.update(.click(tab: id, row: 0, command: false, shift: false))
        try await waitFor("its action offered") { tab()?.pluginActions.map(\.title) == ["Say Hello"] }
        core.runPluginAction(try XCTUnwrap(tab()?.pluginActions.first), tab: id)
        try await waitFor("Lua's toast, named after its plugin") { core.view.toasts.contains { $0.text == "Hello: Hello a.txt" } }
    }

    /// A plugin action's form is filled in, refused by the plugin's own
    /// validate, then runs with the values; a per-item job reports how it went.
    func testAPluginFormIsValidatedByLuaAndAJobRunsPerItem() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_plugin_form_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("files")
        let plugin = dir.appendingPathComponent("plugins/io.example.forms")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        try fm.createDirectory(at: plugin, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["a.txt", "b.txt"] {
            try Data("x".utf8).write(to: folder.appendingPathComponent(name))
        }
        try Data("""
        api_version = 1
        id = "io.example.forms"
        name = "Forms"
        version = "1.0.0"
        author = "Tests"

        [[action]]
        id = "greet"
        title = "Greet…"
        context_menu = "entry"
        form = "static"

        [[action.field]]
        id = "who"
        type = "text"
        required = true

        [[action]]
        id = "count"
        title = "Count"
        context_menu = "entry"
        mode = "job"
        per_item = true
        """.utf8).write(to: plugin.appendingPathComponent("plugin.toml"))
        try Data("""
        local M = { actions = {} }
        M.actions.greet = {
          validate = function(ctx, values)
            if values.who == "nobody" then return { who = "Pick someone" } end
          end,
          run = function(ctx, values)
            dirfleet.notify("Hi " .. values.who, "success")
          end,
        }
        M.actions.count = {
          run_item = function(ctx, item, values) end,
        }
        return M
        """.utf8).write(to: plugin.appendingPathComponent("main.lua"))

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the plugin found") { core.view.plugins.plugins.contains { $0.id == "io.example.forms" } }
        core.update(.setPluginEnabled(id: "io.example.forms", enabled: true))
        try await waitFor("running") {
            core.view.plugins.plugins.first { $0.id == "io.example.forms" }?.status == "Running" && tab()?.totalRows == 2
        }
        let id = try XCTUnwrap(tab()?.id)
        core.update(.selectAll(tab: id))
        try await waitFor("its actions") { tab()?.pluginActions.map(\.title) == ["Greet…", "Count"] }

        core.runPluginAction(try XCTUnwrap(tab()?.pluginActions.first), tab: id)
        try await waitFor("the form") { core.view.pluginForm?.fields.first?.id == "who" }
        XCTAssertEqual(core.view.pluginForm?.tab, id)
        core.update(.setPluginFormField(id: "who", text: "nobody"))
        core.update(.submitPluginForm)
        try await waitFor("Lua refuses it") { core.view.pluginForm?.fields.first?.error == "Pick someone" }
        core.update(.setPluginFormField(id: "who", text: "Ada"))
        core.update(.submitPluginForm)
        try await waitFor("it ran") {
            core.view.pluginForm == nil && core.view.toasts.contains { $0.text == "Forms: Hi Ada" }
        }

        core.runPluginAction(try XCTUnwrap(tab()?.pluginActions.last), tab: id)
        try await waitFor("the job's summary") {
            core.view.toasts.contains { $0.text == "Count (2 items): 2 done" } && core.view.pluginJobs.isEmpty
        }
    }

    /// Folder actions are offered in the empty area where the plugin applies;
    /// a results action's job fills its dialog's table, a row's menu action
    /// runs on its folder, and a row opens.
    func testFolderActionsAndAResultsDialogFromARealPlugin() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_plugin_results_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("files")
        let plugin = dir.appendingPathComponent("plugins/io.example.usage")
        try fm.createDirectory(at: folder.appendingPathComponent("sub"), withIntermediateDirectories: true)
        try fm.createDirectory(at: plugin, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("""
        api_version = 1
        id = "io.example.usage"
        name = "Usage"
        version = "1.0.0"
        author = "Tests"

        [activation]
        always = true

        [[action]]
        id = "hello"
        title = "Hello Folder"
        targets = { kind = "current_dir" }
        context_menu = "background"

        [[action]]
        id = "scan"
        title = "Folder Usage…"
        targets = { kind = "current_dir" }
        context_menu = "background"
        mode = "job"
        results = true

        [[action]]
        id = "forget"
        title = "Forget"
        targets = { kind = "current_dir" }
        mode = "job"
        """.utf8).write(to: plugin.appendingPathComponent("plugin.toml"))
        try Data("""
        local M = { actions = {} }
        function M.actions.hello(ctx)
          dirfleet.notify("Hello " .. dirfleet.path.name(ctx.dir), "info")
        end
        M.actions.scan = {
          run = function(ctx, values)
            dirfleet.app.show_table({
              title = "Folder Usage",
              columns = { { id = "name", label = "Folder" }, { id = "size", label = "Size", kind = "size" } },
              rows = {
                { path = ctx.dir .. "/sub", cells = { name = "sub", size = 2048 } },
                { path = ctx.dir .. "/old", cells = { name = "old", size = 1024 },
                  menu = { { label = "Forget", action = "forget", busy = "Forgetting…" } } },
              },
            })
          end,
        }
        M.actions.forget = {
          run = function(ctx, values)
            dirfleet.app.update_table_row({ path = ctx.dir, remove = true })
          end,
        }
        return M
        """.utf8).write(to: plugin.appendingPathComponent("main.lua"))

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the plugin found") { core.view.plugins.plugins.contains { $0.id == "io.example.usage" } }
        core.update(.setPluginEnabled(id: "io.example.usage", enabled: true))
        // The built-in Folder Usage applies everywhere too: just this plugin's.
        let mine = { tab()?.folderPluginActions.filter { $0.plugin == "Usage" } ?? [] }
        try await waitFor("its folder actions") { mine().map(\.title) == ["Hello Folder", "Folder Usage…"] }
        let id = try XCTUnwrap(tab()?.id)
        let actions = mine()
        core.runPluginAction(actions[0], tab: id)
        try await waitFor("Lua's toast") { core.view.toasts.contains { $0.text == "Usage: Hello files" } }

        core.runPluginAction(actions[1], tab: id)
        try await waitFor("the dialog") { core.view.pluginResults?.title == "Folder Usage: files" }
        XCTAssertEqual(core.view.pluginResults?.tab, id)
        core.update(.runPluginResults)
        try await waitFor("the table") {
            core.view.pluginResults?.rows.first?.cells.first == "sub" && core.view.pluginResults?.running == false
        }
        XCTAssertEqual(core.view.pluginResults?.columns.map(\.title), ["Folder", "Size"])
        // A row's own action runs on its folder; this one drops the row.
        let old = try XCTUnwrap(core.view.pluginResults?.rows.first { $0.cells.first == "old" })
        XCTAssertEqual(old.menu.map(\.label), ["Forget"])
        core.update(.pluginResultsRowAction(path: old.path, action: "forget"))
        try await waitFor("the row gone") { core.view.pluginResults?.rows.map { $0.cells[0] } == ["sub"] }
        let row = try XCTUnwrap(core.view.pluginResults?.rows.first)
        XCTAssertTrue(row.path.hasSuffix("/files/sub"))
        let windows = core.view.snapshot.count
        core.update(.openPluginResultsRow(path: row.path))
        try await waitFor("a new tab on it") {
            core.view.snapshot.count == windows + 1 && core.view.pluginResults == nil
        }
    }

    /// A plugin's bar below the folder, its inspector section for the
    /// selection, an event it subscribes to, and its action in the palette.
    func testAPluginsBarInspectorEventsAndPaletteAction() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_plugin_bar_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("files")
        let plugin = dir.appendingPathComponent("plugins/io.example.status")
        try fm.createDirectory(at: folder.appendingPathComponent("sub"), withIntermediateDirectories: true)
        try fm.createDirectory(at: plugin, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: folder.appendingPathComponent("a.txt"))
        try Data("""
        api_version = 1
        id = "io.example.status"
        name = "Status"
        version = "1.0.0"
        author = "Tests"

        [activation]
        always = true

        [bar]

        [inspector]
        title = "Status"
        targets = { kind = "files", max = 1 }

        [events]
        subscribe = ["folder_opened"]

        [[action]]
        id = "hi"
        title = "Say Hi"
        targets = { kind = "current_dir" }
        """.utf8).write(to: plugin.appendingPathComponent("plugin.toml"))
        try Data("""
        local M = { actions = {} }
        function M.bar(ctx) return { { text = "in " .. dirfleet.path.name(ctx.dir) }, { button = "Hi", action = "hi" } } end
        function M.inspector(ctx) return { { "Name", ctx.targets[1].name } } end
        function M.on_folder_opened(ctx, data) dirfleet.notify("opened " .. dirfleet.path.name(ctx.dir)) end
        function M.actions.hi(ctx) dirfleet.notify("hi") end
        return M
        """.utf8).write(to: plugin.appendingPathComponent("main.lua"))

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        let tab = { core.window(window)?.active }
        try await waitFor("the plugin found") { core.view.plugins.plugins.contains { $0.id == "io.example.status" } }
        core.update(.setPluginEnabled(id: "io.example.status", enabled: true))
        try await waitFor("its bar") { tab()?.pluginBar.first?.segments.first?.text == "in files" }
        XCTAssertEqual(tab()?.pluginBar.first?.segments.last?.action, "io.example.status.hi")

        let id = try XCTUnwrap(tab()?.id)
        core.update(.setInspector(shown: true))
        let file = try XCTUnwrap(tab()?.rows.firstIndex { $0.name == "a.txt" })
        core.update(.click(tab: id, row: UInt32(file), command: false, shift: false))
        try await waitFor("its section") { tab()?.pluginSections.first?.rows.first?.value == "a.txt" }
        XCTAssertEqual(tab()?.pluginSections.first?.title, "Status")

        core.update(.navigate(tab: id, path: folder.appendingPathComponent("sub").path))
        try await waitFor("folder_opened heard") { core.view.toasts.contains { $0.text == "Status: opened sub" } }
        try await waitFor("its bar for the new folder") { tab()?.pluginBar.first?.segments.first?.text == "in sub" }

        core.update(.setPaletteText(text: "Say Hi"))
        let hi = { core.view.palette?.items.first { $0.target == .pluginAction("io.example.status.hi") } }
        try await waitFor("its action in the palette") { hi() != nil }
        let item = try XCTUnwrap(hi())
        core.run(item.target, tab: id, window: try XCTUnwrap(window))
        try await waitFor("the action ran") { core.view.toasts.contains { $0.text == "Status: hi" } }
    }

    func testPluginShortcutsTheSandboxAndAnEditedPluginReloading() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_plugin_keys_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("files")
        let plugin = dir.appendingPathComponent("plugins/io.example.keys")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        try fm.createDirectory(at: plugin, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: folder.appendingPathComponent("a.txt"))
        let manifest = { (title: String) in
            """
            api_version = 1
            id = "io.example.keys"
            name = "Keys"
            version = "1.0.0"
            author = "Tests"

            [[action]]
            id = "spin"
            title = "\(title)"
            shortcut = "Ctrl+Alt+K"
            targets = { kind = "current_dir" }

            [[action]]
            id = "peek"
            title = "Peek"
            targets = { kind = "current_dir" }
            """
        }
        try Data(manifest("Spin").utf8).write(to: plugin.appendingPathComponent("plugin.toml"))
        try Data("""
        local M = { actions = {} }
        function M.actions.spin(ctx) while true do end end
        function M.actions.peek(ctx) dirfleet.fs.read_text(ctx.dir .. "/a.txt") end
        return M
        """.utf8).write(to: plugin.appendingPathComponent("main.lua"))

        let core = Core(picker: FakePicker(path: nil), stateFile: dir.appendingPathComponent("state.json").path)
        var window: UInt32?
        core.start(open: folder.path, home: folder.path) { window = $0 }
        try await waitFor("the plugin found") { core.view.plugins.plugins.contains { $0.id == "io.example.keys" } }
        core.update(.setPluginEnabled(id: "io.example.keys", enabled: true))
        let spin = { core.view.pluginShortcuts.first { $0.action == "io.example.keys.spin" } }
        try await waitFor("its shortcut bound") { spin() != nil }
        let binding = try XCTUnwrap(spin())
        XCTAssertEqual(binding.text, "⌥⌘K")
        XCTAssertEqual(binding.menuKey, "k")
        XCTAssertEqual([binding.command, binding.alt, binding.shift], [true, true, false])

        core.update(.setPluginShortcut(plugin: "io.example.keys", action: "peek", text: "Ctrl+R"))
        let peekSetting = { core.view.plugins.plugins.first { $0.id == "io.example.keys" }?.shortcuts.last }
        try await waitFor("the clash noted") { peekSetting()?.note == "⌘R is used by “Refresh”" }
        core.update(.setPluginShortcut(plugin: "io.example.keys", action: "peek", text: "Ctrl+Shift+F5"))
        let bound = { core.view.pluginShortcuts.first { $0.action == "io.example.keys.peek" } }
        try await waitFor("the user's own bound") { bound() != nil }
        let peek = try XCTUnwrap(bound())
        XCTAssertEqual(peek.text, "⇧⌘F5")
        XCTAssertEqual(peek.menuKey, UnicodeScalar(NSF5FunctionKey).map(Character.init))

        // Lua that never ends is stopped; an API call it may not make fails.
        let tab = try XCTUnwrap(core.window(window)?.active.id)
        let errors = { core.view.plugins.plugins.first { $0.id == "io.example.keys" }?.errors ?? [] }
        core.update(.runPluginAction(tab: tab, action: "io.example.keys.spin"))
        try await waitFor("the time limit") { errors().contains { $0.contains("took too long") } }
        core.update(.runPluginAction(tab: tab, action: "io.example.keys.peek"))
        try await waitFor("the permission check") {
            errors().contains { $0.contains("this needs the \"fs.read\" permission") }
        }

        try Data(manifest("Spin Faster").utf8).write(to: plugin.appendingPathComponent("plugin.toml"))
        try await waitFor("the edit reloaded") { spin()?.title == "Spin Faster" }
        XCTAssertTrue(core.view.toasts.contains { $0.text.hasPrefix("Plugin reloaded: ") })
    }

    func testSettingsApplyAndComeBackOnTheNextStart() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_settings_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let stateFile = dir.appendingPathComponent("state.json").path

        let core = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        core.update(.started(open: dir.path, home: NSHomeDirectory()))
        let trashShown = { core.view.snapshot.first?.sidebar.contains { $0.items.contains(where: \.trash) } ?? false }
        try await waitFor("the window and its Trash row") { trashShown() }
        var settings = core.view.settings
        settings.showTrash = false
        settings.iconSize = .large
        settings.appearance = .dark
        core.update(.changeSettings(settings: settings))
        try await waitFor("the settings applied") { core.view.settings.iconSize == .large && !trashShown() }
        try await waitFor("the save") { fm.fileExists(atPath: stateFile) }
        core.update(.quitting)

        let again = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        again.update(.started(open: nil, home: NSHomeDirectory()))
        try await waitFor("the settings back") { again.view.settings.appearance == .dark }
        XCTAssertEqual(again.view.settings.iconSize, .large)
        XCTAssertFalse(again.view.settings.showTrash)
    }

    func testTwoPanesCopyIntoEachOtherAndRowsAreSelectedByPattern() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_panes_\(UUID().uuidString)")
        let left = root.appendingPathComponent("left")
        let right = root.appendingPathComponent("right")
        try fm.createDirectory(at: left, withIntermediateDirectories: true)
        try fm.createDirectory(at: right, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        for name in ["a.jpg", "b.jpg", "c.txt"] {
            try Data(name.utf8).write(to: right.appendingPathComponent(name))
        }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: left.path))
        try await waitFor("the left folder") { core.window(1)?.active.loading == false }
        core.update(.splitNew(tab: 1, side: .right))
        try await waitFor("the second pane") { core.window(1)?.otherPane != nil }
        let shown = try XCTUnwrap(core.window(1)?.active.id)
        core.update(.navigate(tab: shown, path: right.path))
        try await waitFor("the right folder") { core.window(1)?.active.totalRows == 3 }
        XCTAssertEqual(core.window(1)?.otherPane?.path, left.path)
        XCTAssertEqual(core.window(1)?.otherPane?.writable, true)
        let active = { core.window(1)?.active }

        core.update(.openSelectPattern(tab: shown))
        try await waitFor("the dialog") { active()?.selectPattern != nil }
        core.update(.setSelectPattern(tab: shown, text: "*.jpg"))
        try await waitFor("two matches") { active()?.selectPattern?.matches == 2 }
        core.update(.applySelectPattern(tab: shown, select: true))
        try await waitFor("both pictures selected") { active()?.selectPattern == nil && active()?.selectedCount == 2 }

        core.update(.copyToOtherPane(window: 1))
        try await waitFor("the copies") {
            fm.fileExists(atPath: left.appendingPathComponent("a.jpg").path)
                && fm.fileExists(atPath: left.appendingPathComponent("b.jpg").path)
        }
        XCTAssertFalse(fm.fileExists(atPath: left.appendingPathComponent("c.txt").path))

        let a = try XCTUnwrap(active()?.rows.first { $0.name == "a.jpg" }?.index)
        core.update(.click(tab: shown, row: a, command: false, shift: false))
        try await waitFor("one selected") { active()?.selectedCount == 1 }
        core.update(.selectSameExtension(tab: shown))
        try await waitFor("every picture") { active()?.selectedCount == 2 }

        core.update(.mirrorToOtherPane(window: 1))
        try await waitFor("the same folder beside") { core.window(1)?.otherPane?.path == right.path }
        XCTAssertEqual(active()?.id, shown, "the focus stays")
        core.update(.swapPanes(window: 1))
        try await waitFor("the panes swapped") { core.window(1)?.active.id == shown }
    }

    func testDuplicatesAreFoundAndAllButOneOfEachSelected() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_dupes_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("the same bytes".utf8).write(to: dir.appendingPathComponent("a.txt"))
        try Data("the same bytes".utf8).write(to: dir.appendingPathComponent("b.txt"))
        try Data("other bytes...".utf8).write(to: dir.appendingPathComponent("c.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 3 }
        core.update(.findDuplicates(tab: 1, selected: false))
        let results = { core.window(1)?.active.results }
        try await waitFor("one set found") { results()?.running == false && results()?.sets == 1 }
        let tab = try XCTUnwrap(core.window(1)?.active)
        XCTAssertTrue(tab.path.isEmpty, "a results tab has no folder")
        XCTAssertEqual(Set(tab.rows.map(\.name)), ["a.txt", "b.txt"])
        core.update(.selectDuplicates(tab: tab.id, keep: .first))
        try await waitFor("all but one selected") { core.window(1)?.active.selectedCount == 1 }
        XCTAssertEqual(results()?.wholeSets, 0)
        core.update(.selectAll(tab: tab.id))
        try await waitFor("every copy selected") { results()?.wholeSets == 1 }
    }

    func testTwoFoldersAreComparedAndSyncedOneWay() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_compare_\(UUID().uuidString)")
        let left = root.appendingPathComponent("left")
        let right = root.appendingPathComponent("right")
        try fm.createDirectory(at: left, withIntermediateDirectories: true)
        try fm.createDirectory(at: right, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        try Data("old".utf8).write(to: left.appendingPathComponent("x.txt"))
        try Data("newer".utf8).write(to: right.appendingPathComponent("x.txt"))
        try Data("only here".utf8).write(to: right.appendingPathComponent("y.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: left.path))
        try await waitFor("the left folder") { core.window(1)?.active.loading == false }
        core.update(.splitNew(tab: 1, side: .right))
        try await waitFor("the second pane") { core.window(1)?.otherPane != nil }
        let beside = try XCTUnwrap(core.window(1)?.active.id)
        core.update(.navigate(tab: beside, path: right.path))
        try await waitFor("the right folder") { core.window(1)?.active.totalRows == 2 }

        core.update(.compareFolders(window: 1))
        let compare = { core.window(1)?.active.results?.compare }
        try await waitFor("the differences") {
            core.window(1)?.active.results?.running == false && compare()?.differences == 2
        }
        XCTAssertEqual(compare()?.toLeft.copies, 2)
        XCTAssertEqual(compare()?.toLeft.replaces, 1)
        let results = try XCTUnwrap(core.window(1)?.active.id)
        core.update(.syncSelection(tab: results, toLeft: true))
        try await waitFor("the question") { compare()?.asking != nil }
        core.update(.answerSync(tab: results, choice: .replace))
        try await waitFor("the left folder synced") {
            (try? String(contentsOf: left.appendingPathComponent("x.txt"), encoding: .utf8)) == "newer"
                && fm.fileExists(atPath: left.appendingPathComponent("y.txt").path)
        }
    }

    func testTagsMarkRowsCountInTheSidebarAndListTheirItems() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_tags_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("a".utf8).write(to: dir.appendingPathComponent("a.txt"))
        try Data("b".utf8).write(to: dir.appendingPathComponent("b.txt"))
        // Tags are kept beside the state file: away from the folder listed.
        let state = fm.temporaryDirectory.appendingPathComponent("dirfleet_tags_state_\(UUID().uuidString)")
        try fm.createDirectory(at: state, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: state) }
        let stateFile = state.appendingPathComponent("state.json").path

        let core = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        core.update(.started(open: dir.path, home: NSHomeDirectory()))
        try await waitFor("the folder") {
            core.window(1)?.active.loading == false && core.window(1)?.active.totalRows == 2 && !core.view.tags.isEmpty
        }
        let tab = try XCTUnwrap(core.window(1)?.active.id)
        let red = try XCTUnwrap(core.view.tags.first)
        let a = try XCTUnwrap(core.window(1)?.active.rows.first { $0.name == "a.txt" }?.index)
        core.update(.click(tab: tab, row: a, command: false, shift: false))
        core.update(.toggleTag(tab: tab, tag: red.id))
        try await waitFor("the dot") { core.window(1)?.active.rows.first { $0.name == "a.txt" }?.tags == [red.color] }
        XCTAssertEqual(core.window(1)?.active.selectionTags, [red.id])
        try await waitFor("the count") { core.view.tags.first?.count == 1 }

        core.update(.editTag(tag: nil))
        try await waitFor("the editor") { core.view.tagDraft != nil }
        core.update(.setTagDraft(name: "Taxes", color: .green))
        try await waitFor("the name") { core.view.tagDraft?.name == "Taxes" }
        core.update(.applyTagDraft)
        try await waitFor("the new tag") { core.view.tags.contains { $0.name == "Taxes" && $0.color == .green } }

        core.update(.openTag(tab: tab, tag: red.id))
        try await waitFor("the tag's items") {
            core.window(1)?.active.results?.tag?.id == red.id && core.window(1)?.active.totalRows == 1
        }
        XCTAssertEqual(core.window(1)?.active.rows.first?.name, "a.txt")
    }

    /// Runs /usr/bin/zip in `folder`.
    private func zip(_ arguments: [String], in folder: URL) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/zip")
        process.arguments = ["-q"] + arguments
        process.currentDirectoryURL = folder
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "zip \(arguments)")
    }

    func testArchivesOpenAsFoldersAreExtractedMadeAndAskForTheirPassword() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_archives_\(UUID().uuidString)")
        let docs = dir.appendingPathComponent("docs")
        try fm.createDirectory(at: docs, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("inside".utf8).write(to: docs.appendingPathComponent("x.txt"))
        try zip(["-r", "plain.zip", "docs"], in: dir)
        try zip(["-r", "-P", "sesame", "locked.zip", "docs"], in: dir)
        try fm.removeItem(at: docs)

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 2 }
        let active = { core.window(1)?.active }
        let row = { (name: String) in active()?.rows.first { $0.name == name }?.index }

        // Open: inside, nothing can be changed or handed to other apps.
        core.update(.click(tab: 1, row: try XCTUnwrap(row("plain.zip")), command: false, shift: false))
        try await waitFor("an archive selected") { active()?.canExtract == true }
        core.update(.openSelection(tab: 1))
        try await waitFor("the archive's top") { active()?.location.kind == .archive && row("docs") != nil }
        XCTAssertFalse(active()?.location.caps.writable ?? true)
        XCTAssertFalse(active()?.location.caps.realPaths ?? true)
        core.update(.up(tab: 1))
        try await waitFor("out again") { active()?.location.kind == .local && active()?.totalRows == 2 }

        // Extract Here.
        core.update(.click(tab: 1, row: try XCTUnwrap(row("plain.zip")), command: false, shift: false))
        core.update(.extractHere(tab: 1))
        try await waitFor("the extracted file") { fm.fileExists(atPath: docs.appendingPathComponent("x.txt").path) }

        // Compress the folder that came out.
        try await waitFor("the folder listed") { row("docs") != nil }
        core.update(.click(tab: 1, row: try XCTUnwrap(row("docs")), command: false, shift: false))
        core.update(.startCompress(tab: 1))
        try await waitFor("the dialog") { active()?.compress != nil }
        core.update(.setCompress(tab: 1, name: "packed", format: .zip))
        try await waitFor("the name") { active()?.compress?.fileName == "packed.zip" }
        core.update(.applyCompress(tab: 1))
        try await waitFor("the new archive") { fm.fileExists(atPath: dir.appendingPathComponent("packed.zip").path) }

        // A locked archive asks for its password when it is extracted.
        try await waitFor("everything listed") { row("locked.zip") != nil && active()?.compress == nil }
        core.update(.click(tab: 1, row: try XCTUnwrap(row("locked.zip")), command: false, shift: false))
        core.update(.extractHere(tab: 1))
        try await waitFor("the question") { core.view.archivePassword != nil }
        core.update(.submitArchivePassword(password: Secret(text: "wrong")))
        try await waitFor("asked again") { core.view.archivePassword?.wrong == true }
        core.update(.submitArchivePassword(password: Secret(text: "sesame")))
        // "docs" is taken, so it goes into a folder named after the archive.
        try await waitFor("the locked archive extracted") {
            core.view.archivePassword == nil
                && fm.fileExists(atPath: dir.appendingPathComponent("locked/docs/x.txt").path)
        }
    }

    func testShortcutsAreRebound_askedAboutWhenTaken_andReset() async throws {
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: NSHomeDirectory()))
        try await waitFor("the commands") { !core.view.commands.isEmpty }
        let command = { (id: CommandId) in core.view.commands.first { $0.id == id } }
        XCTAssertEqual(command(.newTab)?.shortcut, "⌘T")

        core.update(.editShortcut(command: .swapPanes))
        try await waitFor("recording") { core.view.keymap.recording == .swapPanes }
        core.update(.setShortcut(command: .swapPanes, text: "Cmd+Shift+U"))
        try await waitFor("the new key") { command(.swapPanes)?.key?.key == "U" }
        XCTAssertEqual(command(.swapPanes)?.key?.shift, true)
        XCTAssertEqual(command(.swapPanes)?.customized, true)
        XCTAssertNil(core.view.keymap.recording)

        // Another command's shortcut waits for a yes, then leaves it.
        core.update(.editShortcut(command: .compareFolders))
        core.update(.setShortcut(command: .compareFolders, text: "Cmd+T"))
        try await waitFor("the question") { core.view.keymap.conflict != nil }
        XCTAssertEqual(core.view.keymap.conflict?.command, .compareFolders)
        core.update(.confirmShortcut)
        try await waitFor("taken") { command(.compareFolders)?.shortcut == "⌘T" && command(.newTab)?.shortcut == "" }

        core.update(.resetAllShortcuts)
        try await waitFor("all back") { core.view.keymap.customized == 0 && command(.newTab)?.shortcut == "⌘T" }
        XCTAssertEqual(command(.swapPanes)?.shortcut, "")
    }

    func testFilterTermsAreAddedAndASavedSearchIsEdited() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_filters_\(UUID().uuidString)")
        let here = root.appendingPathComponent("here")
        let there = root.appendingPathComponent("there")
        try fm.createDirectory(at: here, withIntermediateDirectories: true)
        try fm.createDirectory(at: there, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        for name in ["report.pdf", "report draft.txt", "notes.txt"] {
            try Data("x".utf8).write(to: here.appendingPathComponent(name))
        }
        try Data("x".utf8).write(to: there.appendingPathComponent("report old.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: here.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 3 }
        core.addSearchTerm(tab: 1, "ext:txt")
        try await waitFor("text files only") { active()?.totalRows == 2 && active()?.search?.chips.count == 1 }
        core.addSearchTerm(tab: 1, "-draft")
        try await waitFor("the draft left out") { active()?.totalRows == 1 && active()?.rows.first?.name == "notes.txt" }
        core.update(.closeSearch(tab: 1))
        try await waitFor("the whole folder") { active()?.search == nil && active()?.totalRows == 3 }
        core.addSearchTerm(tab: 1, "report")
        core.addSearchTerm(tab: 1, "in:" + quoted(there.path))
        try await waitFor("the other folder searched too") {
            active()?.search?.searching == false && active()?.totalRows == 3
        }

        // Saved, then edited: another query, the favorites off.
        core.update(.saveSearch(tab: 1, name: "Reports"))
        try await waitFor("saved") { core.view.savedSearches.first?.name == "Reports" }
        let saved = try XCTUnwrap(core.view.savedSearches.first)
        core.update(.editSavedSearch(
            id: saved.id, name: "PDF reports", text: "report ext:pdf",
            caseSensitive: true, depth: 2, any: false, favorites: false
        ))
        try await waitFor("the edit kept") { core.view.savedSearches.first?.name == "PDF reports" }
        let edited = try XCTUnwrap(core.view.savedSearches.first)
        XCTAssertEqual(edited.text, "report ext:pdf")
        XCTAssertTrue(edited.caseSensitive)
        XCTAssertEqual(edited.depth, 2)
        XCTAssertFalse(edited.summary.isEmpty)
        core.update(.closeSearch(tab: 1))
        core.update(.runSavedSearch(tab: 1, id: edited.id))
        try await waitFor("the edited search run") { active()?.totalRows == 1 && active()?.rows.first?.name == "report.pdf" }
    }

    func testRowFolderAndTrashMenusHoldTheirItems() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_menus_\(UUID().uuidString)")
        try fm.createDirectory(at: dir.appendingPathComponent("photos"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: dir.appendingPathComponent("a.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        let titles = { (entries: [MenuEntry]) in entries.map(\.title).filter { !$0.isEmpty } }

        // A folder's row: open, change, send, tags, favorites, duplicates.
        let folder = try XCTUnwrap(active()?.rows.first { $0.name == "photos" }?.index)
        core.update(.click(tab: 1, row: folder, command: false, shift: false))
        try await waitFor("the folder selected") { active()?.selectedCount == 1 }
        let row = titles(FileMenus.row(core: core, tab: try XCTUnwrap(active())))
        for wanted in ["Open", "Open With…", "Rename", "Duplicate", "Compress…", "Move to \(core.view.trash.label)",
                       "Move To", "Copy To", "Copy", "Cut", "Copy as Pathname", "Tags", "Show in Finder", "Get Info",
                       "Find Duplicates in Selected Folders", "Add to Favorites"] {
            XCTAssertTrue(row.contains(wanted), "the row menu has \(wanted): \(row)")
        }
        // Empty space: new items, paste, view, refresh, the folder's actions.
        let empty = titles(FileMenus.emptyArea(core: core, tab: try XCTUnwrap(active())))
        for wanted in ["New Folder", "New Text Document", "Paste", "View", "Refresh", "Open in Finder", "Copy as Pathname"] {
            XCTAssertTrue(empty.contains(wanted), "the folder's menu has \(wanted): \(empty)")
        }
        // A Trash row: delete for good, show, copy the path.
        let trash = titles(FileMenus.trashRow(core: core, tab: try XCTUnwrap(active())))
        for wanted in ["Delete Immediately…", "Show in Finder", "Copy as Pathname"] {
            XCTAssertTrue(trash.contains(wanted), "the Trash row menu has \(wanted): \(trash)")
        }
        // The toolbar's More menu.
        let more = titles(FileMenus.more(core: core, tab: try XCTUnwrap(active())))
        for wanted in ["Sort by", "Group by", "Show Inspector", "Refresh", "Go to Folder…", "Open in Terminal",
                       "New Folder", "New Text Document", "Connect to Server…", "Commands…", "Keyboard Shortcuts"] {
            XCTAssertTrue(more.contains(wanted), "the More menu has \(wanted): \(more)")
        }
        // The system's icons, for folders and by extension.
        XCTAssertGreaterThan(FileIcons.icon(for: dir.path, isDir: true).size.width, 0)
        XCTAssertGreaterThan(FileIcons.icon(for: dir.appendingPathComponent("a.txt").path, isDir: false).size.width, 0)
        XCTAssertFalse(FileIcons.icon(for: "x.txt", isDir: false) === FileIcons.icon(for: "x", isDir: true))
    }

    func testDeletedDuplicatesLeaveTheResultsAndContentsAreCompared() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_dupes_gone_\(UUID().uuidString)")
        let left = root.appendingPathComponent("left")
        let right = root.appendingPathComponent("right")
        try fm.createDirectory(at: left, withIntermediateDirectories: true)
        try fm.createDirectory(at: right, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        try Data("same".utf8).write(to: left.appendingPathComponent("a.txt"))
        try Data("same".utf8).write(to: left.appendingPathComponent("b.txt"))
        // Alike in size and time, different in bytes: only reading tells.
        try Data("1234".utf8).write(to: right.appendingPathComponent("a.txt"))
        let when = try XCTUnwrap(fm.attributesOfItem(atPath: left.appendingPathComponent("a.txt").path)[.modificationDate])
        try fm.setAttributes([.modificationDate: when], ofItemAtPath: right.appendingPathComponent("a.txt").path)

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: left.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        core.update(.findDuplicates(tab: 1, selected: false))
        try await waitFor("one set") { active()?.results?.running == false && active()?.results?.sets == 1 }
        let results = try XCTUnwrap(active()?.id)
        core.update(.selectDuplicates(tab: results, keep: .first))
        try await waitFor("one copy selected") { active()?.selectedCount == 1 }
        core.update(.deleteSelection(tab: results))
        try await waitFor("no set left") { active()?.results?.sets == 0 && active()?.totalRows == 0 }

        // Compare: by time and size the files are alike; read, they differ.
        core.update(.navigate(tab: results, path: left.path))
        try await waitFor("back in the folder") { active()?.results == nil && active()?.loading == false }
        core.update(.splitNew(tab: results, side: .right))
        try await waitFor("the second pane") { core.window(1)?.otherPane != nil }
        let beside = try XCTUnwrap(active()?.id)
        core.update(.navigate(tab: beside, path: right.path))
        try await waitFor("the right folder") { active()?.totalRows == 1 }
        core.update(.compareFolders(window: 1))
        let compare = { active()?.results?.compare }
        try await waitFor("compared") { active()?.results?.running == false && compare() != nil }
        XCTAssertEqual(compare()?.differences, 0, "same size and time")
        let tab = try XCTUnwrap(active()?.id)
        core.update(.setCompareOptions(tab: tab, contents: true))
        try await waitFor("read and told apart") {
            compare()?.contents == true && active()?.results?.running == false && compare()?.differences == 1
        }
    }

    func testTagsAreSearchedForAndFollowWhatIsRenamed() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_tag_search_\(UUID().uuidString)")
        let state = fm.temporaryDirectory.appendingPathComponent("dirfleet_tag_search_state_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        try fm.createDirectory(at: state, withIntermediateDirectories: true)
        defer {
            try? fm.removeItem(at: dir)
            try? fm.removeItem(at: state)
        }
        for name in ["a.txt", "b.txt"] { try Data(name.utf8).write(to: dir.appendingPathComponent(name)) }

        let core = Core(picker: FakePicker(path: nil), stateFile: state.appendingPathComponent("state.json").path)
        core.update(.started(open: dir.path, home: NSHomeDirectory()))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 && !core.view.tags.isEmpty }
        let tab = try XCTUnwrap(active()?.id)
        let tag = try XCTUnwrap(core.view.tags.first)
        let a = try XCTUnwrap(active()?.rows.first { $0.name == "a.txt" }?.index)
        core.update(.click(tab: tab, row: a, command: false, shift: false))
        core.update(.setTag(tab: tab, tag: tag.id, on: true))
        try await waitFor("tagged") { core.view.tags.first?.count == 1 }
        // The sidebar lists the tags, with how many items have each.
        let tagsSection = { core.window(1)?.sidebar.first { $0.section == .tags } }
        try await waitFor("the Tags section") { tagsSection()?.items.contains { $0.tag == tag.id } == true }

        core.addSearchTerm(tab: tab, "tag:" + quoted(tag.name.lowercased()))
        try await waitFor("found by its tag") { active()?.totalRows == 1 && active()?.rows.first?.name == "a.txt" }
        core.update(.closeSearch(tab: tab))
        try await waitFor("the whole folder") { active()?.search == nil && active()?.totalRows == 2 }

        // Renamed in the app, it keeps its tag.
        let row = try XCTUnwrap(active()?.rows.first { $0.name == "a.txt" }?.index)
        core.update(.click(tab: tab, row: row, command: false, shift: false))
        core.update(.startRename(tab: tab))
        try await waitFor("renaming") { active()?.renaming != nil }
        core.update(.rename(tab: tab, name: "renamed.txt"))
        try await waitFor("renamed") { fm.fileExists(atPath: dir.appendingPathComponent("renamed.txt").path) }
        try await waitFor("the tag followed") {
            active()?.rows.first { $0.name == "renamed.txt" }?.tags == [tag.color]
        }
        core.update(.openTag(tab: tab, tag: tag.id))
        try await waitFor("the tag's items") { active()?.results?.tag != nil && active()?.totalRows == 1 }
        XCTAssertEqual(active()?.rows.first?.name, "renamed.txt")
        XCTAssertEqual(active()?.results?.tag?.missing, 0)
    }

    func testBatchRenameFindsByExpressionChangesCaseAndSwapsNames() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_batch_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["IMG_001 trip.JPG", "IMG_002  trip.JPG"] {
            try Data(name.utf8).write(to: dir.appendingPathComponent(name))
        }
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        core.update(.selectAll(tab: 1))
        core.update(.startRename(tab: 1))
        try await waitFor("batch rename") { active()?.batchRename != nil }
        let names = { active()?.batchRename?.items.map(\.new) ?? [] }
        var fields = try XCTUnwrap(active()?.batchRename?.fields)
        fields.find = "^IMG_(\\d+)"
        fields.replace = "Day $1"
        fields.regex = true
        fields.scope = .name
        fields.trim = true
        fields.letterCase = .lower
        core.update(.setBatchRename(tab: 1, fields: fields))
        try await waitFor("the preview") { names() == ["day 001 trip.jpg", "day 002 trip.jpg"] }
        fields.find = "("
        core.update(.setBatchRename(tab: 1, fields: fields))
        try await waitFor("the expression refused") { active()?.batchRename?.error.isEmpty == false }
        fields.find = "^IMG_(\\d+)"
        core.update(.setBatchRename(tab: 1, fields: fields))
        try await waitFor("readable again") { active()?.batchRename?.error.isEmpty == true }
        core.update(.applyBatchRename(tab: 1))
        try await waitFor("renamed") { fm.fileExists(atPath: dir.appendingPathComponent("day 001 trip.jpg").path) }

        // A name handed on down a line: a takes b's name while b moves on.
        let chain = dir.appendingPathComponent("chain")
        try fm.createDirectory(at: chain, withIntermediateDirectories: true)
        for name in ["a.txt", "b.txt"] { try Data(name.utf8).write(to: chain.appendingPathComponent(name)) }
        core.update(.navigate(tab: 1, path: chain.path))
        try await waitFor("the chain folder") { active()?.path == chain.path && active()?.totalRows == 2 }
        core.update(.selectAll(tab: 1))
        core.update(.startRename(tab: 1))
        try await waitFor("batch rename again") { active()?.batchRename != nil }
        fields = try XCTUnwrap(active()?.batchRename?.fields)
        fields.template = "{n}{ext}"
        fields.find = "^1"
        fields.replace = "b"
        fields.regex = true
        fields.scope = .whole
        fields.trim = false
        fields.letterCase = .keep
        core.update(.setBatchRename(tab: 1, fields: fields))
        try await waitFor("handed on") { names() == ["b.txt", "2.txt"] && active()?.batchRename?.problems == 0 }
        core.update(.applyBatchRename(tab: 1))
        try await waitFor("both renamed") {
            (try? String(contentsOf: chain.appendingPathComponent("b.txt"), encoding: .utf8)) == "a.txt"
                && (try? String(contentsOf: chain.appendingPathComponent("2.txt"), encoding: .utf8)) == "b.txt"
        }
    }

    func testFolderSizesAndPictureDimensionsShowInTheList() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_sizes_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("inside")
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data(repeating: 7, count: 300_000).write(to: folder.appendingPathComponent("big.bin"))
        let picture = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 3, pixelsHigh: 2, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        )?.representation(using: .png, properties: [:]))
        try picture.write(to: dir.appendingPathComponent("dot.png"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        let cell = { (name: String, column: Column) -> String? in
            guard let index = core.view.columns.dropFirst().firstIndex(where: { $0.column == column }),
                  let row = active()?.rows.first(where: { $0.name == name }) else { return nil }
            let at = core.view.columns.dropFirst().distance(from: core.view.columns.dropFirst().startIndex, to: index)
            return at < row.cells.count ? row.cells[at] : nil
        }
        var settings = core.view.settings
        settings.folderSizes = true
        core.update(.changeSettings(settings: settings))
        try await waitFor("the folder's size") { (cell("inside", .size) ?? "").contains("KB") }

        if !core.view.columns.contains(where: { $0.column == .dimensions }) {
            core.update(.toggleColumn(column: .dimensions))
        }
        try await waitFor("the picture's size in pixels") { cell("dot.png", .dimensions) == "3 × 2" }
        core.update(.setInspector(shown: true))
        let png = try XCTUnwrap(active()?.rows.first { $0.name == "dot.png" }?.index)
        core.update(.click(tab: 1, row: png, command: false, shift: false))
        try await waitFor("the inspector's dimensions") { active()?.inspector?.item?.dimensions == "3 × 2" }
    }

    func testAKeyPressIsWrittenAsTheCoreReadsShortcuts() throws {
        func press(_ code: UInt16, _ characters: String, _ flags: NSEvent.ModifierFlags) throws -> String? {
            shortcutText(try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: 0, context: nil,
                characters: characters, charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code
            )))
        }
        XCTAssertEqual(try press(40, "k", [.command, .shift]), "Cmd+Shift+K")
        XCTAssertEqual(try press(96, "", [.option]), "Alt+F5")
        XCTAssertEqual(try press(43, ",", [.command, .control]), "Cmd+Control+Comma")
        XCTAssertEqual(try press(126, "", [.command]), "Cmd+Up")
        XCTAssertEqual(try press(51, "", [.command]), "Cmd+Backspace")
    }

    /// Starts `just apple-test`'s SFTP server on `root`: the process and its
    /// port. Skips the test when it wasn't built.
    private func sftpServer(serving root: URL) throws -> (Process, UInt16) {
        guard let path = ProcessInfo.processInfo.environment["DIRFLEET_SFTP_SERVER"],
              FileManager.default.isExecutableFile(atPath: path) else {
            throw XCTSkip("no test SFTP server: run the tests with just apple-test")
        }
        let server = Process()
        server.executableURL = URL(fileURLWithPath: path)
        server.arguments = [root.path]
        let output = Pipe()
        server.standardOutput = output
        server.standardInput = Pipe()
        try server.run()
        var line = Data()
        while !line.contains(UInt8(ascii: "\n")) {
            let more = output.fileHandleForReading.availableData
            if more.isEmpty { break }
            line.append(more)
        }
        let port = try XCTUnwrap(UInt16(String(decoding: line, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)))
        return (server, port)
    }

    func testAServerIsConnectedTrustedBrowsedCopiedToAndFromAndChanged() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_server_\(UUID().uuidString)")
        let served = root.appendingPathComponent("served")
        let local = root.appendingPathComponent("local")
        try fm.createDirectory(at: served.appendingPathComponent("docs"), withIntermediateDirectories: true)
        try fm.createDirectory(at: local, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        try Data("on the server".utf8).write(to: served.appendingPathComponent("readme.txt"))
        try Data("from here".utf8).write(to: local.appendingPathComponent("upload.txt"))
        let (server, port) = try sftpServer(serving: served)
        defer { server.terminate() }

        // No state file: passwords are kept in memory, not the keychain.
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: local.path))
        let active = { core.window(1)?.active }
        try await waitFor("the local folder") { active()?.totalRows == 1 }
        let tab = try XCTUnwrap(active()?.id)

        core.update(.openConnect(tab: tab, edit: nil))
        try await waitFor("the dialog") { core.view.connect != nil }
        var fields = try XCTUnwrap(core.view.connect?.fields)
        fields.name = "Test server"
        fields.scheme = .sftp
        fields.host = "127.0.0.1"
        fields.port = "\(port)"
        fields.user = "ann"
        core.update(.setConnect(fields: fields))
        core.update(.submitConnect(secret: Secret(text: "wrong"), remember: false))
        try await waitFor("the server's key shown") { core.view.hostKey != nil }
        XCTAssertFalse(core.view.hostKey?.fingerprint.isEmpty ?? true)
        core.update(.acceptHostKey(accept: true))
        try await waitFor("the wrong password refused") {
            core.view.hostKey == nil && core.view.connect?.busy == false && core.view.connect?.error.isEmpty == false
        }
        core.update(.submitConnect(secret: Secret(text: "secret"), remember: true))
        try await waitFor("the server's top") {
            core.view.connect == nil && active()?.location.kind == .remote && active()?.totalRows == 2
        }
        let id = try XCTUnwrap(active()?.connection)
        XCTAssertFalse(active()?.location.caps.trash ?? true, "a server has no Trash")
        let drives = { core.window(1)?.sidebar.first { $0.section == .drives }?.items ?? [] }
        try await waitFor("the server among the drives") { drives().contains { $0.title == "Test server" && $0.eject != nil } }
        let row = { (name: String) in active()?.rows.first { $0.name == name }?.index }

        // From the server: Copy To a folder here.
        core.update(.click(tab: tab, row: try XCTUnwrap(row("readme.txt")), command: false, shift: false))
        core.update(.copyTo(tab: tab, folder: local.path))
        try await waitFor("brought here") {
            (try? String(contentsOf: local.appendingPathComponent("readme.txt"), encoding: .utf8)) == "on the server"
        }
        // Copied on the server, pasted here: kept in the app.
        core.update(.copySelection(tab: tab))
        let serverPath = try XCTUnwrap(active()?.path)
        core.update(.navigate(tab: tab, path: local.path))
        try await waitFor("here again") { active()?.location.kind == .local && active()?.totalRows == 2 }
        try fm.removeItem(at: local.appendingPathComponent("readme.txt"))
        core.update(.refresh(tab: tab))
        try await waitFor("listed again") { active()?.totalRows == 1 }
        core.update(.paste(tab: tab))
        try await waitFor("pasted from the server") { fm.fileExists(atPath: local.appendingPathComponent("readme.txt").path) }

        // To the server: Copy To its folder.
        try await waitFor("the paste listed") { row("upload.txt") != nil && active()?.totalRows == 2 }
        core.update(.click(tab: tab, row: try XCTUnwrap(row("upload.txt")), command: false, shift: false))
        core.update(.copyTo(tab: tab, folder: serverPath))
        try await waitFor("sent there") {
            (try? String(contentsOf: served.appendingPathComponent("upload.txt"), encoding: .utf8)) == "from here"
        }

        // Changes there: a new folder, a rename, a delete for good.
        core.update(.disconnectServer(id: id))
        core.update(.navigate(tab: tab, path: serverPath))
        try await waitFor("back on the server, with the kept password") {
            active()?.location.kind == .remote && active()?.totalRows == 3 && core.view.connect == nil
        }
        core.update(.click(tab: tab, row: try XCTUnwrap(row("upload.txt")), command: false, shift: false))
        core.update(.startRename(tab: tab))
        try await waitFor("renaming") { active()?.renaming != nil }
        core.update(.rename(tab: tab, name: "uploaded.txt"))
        try await waitFor("renamed there") { fm.fileExists(atPath: served.appendingPathComponent("uploaded.txt").path) }
        try await waitFor("listed renamed") { row("uploaded.txt") != nil }
        core.update(.click(tab: tab, row: try XCTUnwrap(row("uploaded.txt")), command: false, shift: false))
        core.update(.deleteSelection(tab: tab))
        try await waitFor("deleted there") { !fm.fileExists(atPath: served.appendingPathComponent("uploaded.txt").path) }
        core.update(.newFolder(tab: tab))
        try await waitFor("a new folder there") {
            ((try? fm.contentsOfDirectory(atPath: served.path)) ?? []).count == 3
        }

        // Edited, then removed.
        core.update(.openConnect(tab: tab, edit: id))
        try await waitFor("the saved connection") { core.view.connect?.editing == true }
        XCTAssertEqual(core.view.connect?.fields.host, "127.0.0.1")
        core.update(.removeConnection(id: id))
        try await waitFor("forgotten") { !drives().contains { $0.title == "Test server" } }
    }

    /// Runs `/usr/bin/hdiutil` with `arguments`.
    private func hdiutil(_ arguments: [String]) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/hdiutil")
        process.arguments = arguments
        process.standardOutput = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "hdiutil \(arguments)")
    }

    /// Copies to another volume are real copies, not APFS clones: they take
    /// turns, pause, say how far they are, and are read back when asked.
    func testCopiesToAnotherDriveTakeTurnsPauseAndAreVerified() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_queue_\(UUID().uuidString)")
        let source = root.appendingPathComponent("source")
        let mount = root.appendingPathComponent("drive")
        try fm.createDirectory(at: source, withIntermediateDirectories: true)
        try fm.createDirectory(at: mount, withIntermediateDirectories: true)
        let image = root.appendingPathComponent("drive.dmg")
        try hdiutil(["create", "-quiet", "-size", "900m", "-fs", "APFS", "-volname", "DirFleetTest", image.path])
        try hdiutil(["attach", "-quiet", "-nobrowse", "-mountpoint", mount.path, image.path])
        defer {
            try? hdiutil(["detach", "-quiet", "-force", mount.path])
            try? fm.removeItem(at: root)
        }
        // Big enough to still be copying while it is looked at.
        let big = Data(repeating: 0x5A, count: 300 * 1024 * 1024)
        try big.write(to: source.appendingPathComponent("first.bin"))
        try big.write(to: source.appendingPathComponent("second.bin"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: source.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        var settings = core.view.settings
        settings.queueMode = .oneAtATime
        settings.verifyCopies = true
        core.update(.changeSettings(settings: settings))
        try await waitFor("one at a time") { core.view.settings.queueMode == .oneAtATime }
        let row = { (name: String) in active()?.rows.first { $0.name == name }?.index }
        for name in ["first.bin", "second.bin"] {
            core.update(.click(tab: 1, row: try XCTUnwrap(row(name)), command: false, shift: false))
            core.update(.copyTo(tab: 1, folder: mount.path))
        }
        let operations = { core.view.operations }
        try await waitFor("one copying, one waiting") {
            operations().count == 2 && operations().contains { $0.state == .waiting }
                && operations().contains { $0.state == .running }
        }
        let running = try XCTUnwrap(operations().first { $0.state == .running })
        XCTAssertTrue(running.canPause)
        core.update(.pauseOperation(id: running.id))
        try await waitFor("paused, the other going") {
            operations().first { $0.id == running.id }?.state == .paused
                && operations().contains { $0.id != running.id && $0.state == .running }
        }
        try await waitFor("how far it is") { operations().contains { $0.detail.contains("MB") } }
        core.update(.resumeOperation(id: running.id))
        let deadline = Date().addingTimeInterval(60)
        while !operations().isEmpty, Date() < deadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertTrue(operations().isEmpty, "both copies done")
        for name in ["first.bin", "second.bin"] {
            let copied = mount.appendingPathComponent(name)
            XCTAssertEqual(try fm.attributesOfItem(atPath: copied.path)[.size] as? Int, big.count)
        }
        XCTAssertEqual(core.view.activity.filter { $0.text.contains("(verified)") }.count, 2, "\(core.view.activity.map(\.text))")
    }

    /// The clipboard as it was, put back when the test ends: the tests
    /// below write the user's clipboard.
    private func keepingTheClipboard() -> () -> Void {
        let board = NSPasteboard.general
        let saved: [NSPasteboardItem] = (board.pasteboardItems ?? []).map { item in
            let copy = NSPasteboardItem()
            for type in item.types {
                if let data = item.data(forType: type) { copy.setData(data, forType: type) }
            }
            return copy
        }
        return {
            board.clearContents()
            if !saved.isEmpty { board.writeObjects(saved) }
        }
    }

    func testCopyCutPasteAndCopyAsPathnameGoThroughTheClipboard() async throws {
        let restore = keepingTheClipboard()
        defer { restore() }
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_clipboard_\(UUID().uuidString)")
        let from = root.appendingPathComponent("from")
        let into = root.appendingPathComponent("into")
        try fm.createDirectory(at: from, withIntermediateDirectories: true)
        try fm.createDirectory(at: into, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        try Data("a".utf8).write(to: from.appendingPathComponent("a.txt"))
        try Data("b".utf8).write(to: from.appendingPathComponent("b.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: from.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        let row = { (name: String) in active()?.rows.first { $0.name == name }?.index }
        let board = NSPasteboard.general

        // Copy as Pathname writes the path as text.
        core.update(.click(tab: 1, row: try XCTUnwrap(row("a.txt")), command: false, shift: false))
        core.update(.copyPaths(tab: 1))
        try await waitFor("the path as text") {
            board.string(forType: .string)?.hasSuffix("/from/a.txt") == true
        }
        // Copy writes the file, as Finder reads it; Paste Into a folder copies it there.
        core.update(.copySelection(tab: 1))
        try await waitFor("the file on the clipboard") {
            (board.readObjects(forClasses: [NSURL.self]) as? [URL])?.first?.lastPathComponent == "a.txt"
        }
        core.update(.pasteInto(tab: 1, folder: into.path))
        try await waitFor("pasted into the folder") { fm.fileExists(atPath: into.appendingPathComponent("a.txt").path) }
        XCTAssertTrue(fm.fileExists(atPath: from.appendingPathComponent("a.txt").path), "a copy leaves the original")

        // Cut: dimmed and counted until pasted, then moved.
        core.update(.click(tab: 1, row: try XCTUnwrap(row("b.txt")), command: false, shift: false))
        core.update(.cutSelection(tab: 1))
        try await waitFor("cut, dimmed and counted") {
            core.view.cutCount == 1 && active()?.rows.first { $0.name == "b.txt" }?.cut == true
        }
        core.update(.navigate(tab: 1, path: into.path))
        try await waitFor("the other folder") { active()?.path == into.path }
        core.update(.paste(tab: 1))
        try await waitFor("moved") {
            fm.fileExists(atPath: into.appendingPathComponent("b.txt").path)
                && !fm.fileExists(atPath: from.appendingPathComponent("b.txt").path)
        }
        try await waitFor("nothing cut any more") { core.view.cutCount == 0 }
    }

    func testADropAsksWhetherToMoveOrCopyWhenTheSettingSaysSo() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent("dirfleet_drop_\(UUID().uuidString)")
        let into = root.appendingPathComponent("into")
        try fm.createDirectory(at: into, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: root) }
        let one = root.appendingPathComponent("one.txt")
        let two = root.appendingPathComponent("two.txt")
        try Data("1".utf8).write(to: one)
        try Data("2".utf8).write(to: two)

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: into.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        var settings = core.view.settings
        settings.confirmDrop = true
        core.update(.changeSettings(settings: settings))
        try await waitFor("asking") { core.view.settings.confirmDrop }
        var asked: [Int] = []
        var answer: Bool? = nil
        core.askMoveOrCopy = { count in
            asked.append(count)
            return answer
        }
        XCTAssertFalse(core.dropItems(tab: 1, urls: [one], target: nil), "cancelled")
        answer = false
        XCTAssertTrue(core.dropItems(tab: 1, urls: [one], target: nil))
        try await waitFor("copied") {
            fm.fileExists(atPath: into.appendingPathComponent("one.txt").path) && fm.fileExists(atPath: one.path)
        }
        answer = true
        XCTAssertTrue(core.dropItems(tab: 1, urls: [two], target: nil))
        try await waitFor("moved") {
            fm.fileExists(atPath: into.appendingPathComponent("two.txt").path) && !fm.fileExists(atPath: two.path)
        }
        XCTAssertEqual(asked, [1, 1, 1])
    }

    /// Runs the menu item titled `title`.
    private func choose(_ entries: [MenuEntry], _ title: String, file: StaticString = #filePath, line: UInt = #line) {
        guard let entry = entries.first(where: { $0.title == title }) else {
            return XCTFail("no \(title) in \(entries.map(\.title))", file: file, line: line)
        }
        XCTAssertTrue(entry.enabled, "\(title) is enabled", file: file, line: line)
        if case let .action(run) = entry.kind { run() }
    }

    /// A folder standing in for Finder, other apps and the Trash (see the
    /// effects' `stand_in`): what would be handed over is logged there.
    private func standIn() throws -> (dir: URL, log: () -> [String]) {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("dirfleet_stand_in_\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        setenv("DIRFLEET_SYSTEM_STAND_IN", dir.path, 1)
        addTeardownBlock {
            unsetenv("DIRFLEET_SYSTEM_STAND_IN")
            try? FileManager.default.removeItem(at: dir)
        }
        let log = {
            ((try? String(contentsOf: dir.appendingPathComponent("system.log"), encoding: .utf8)) ?? "")
                .split(separator: "\n").map(String.init)
        }
        return (dir, log)
    }

    func testOpenShowInFinderGetInfoAndTerminalHandTheSelectionToTheSystem() async throws {
        let fm = FileManager.default
        let system = try standIn()
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_open_\(UUID().uuidString)")
        try fm.createDirectory(at: dir.appendingPathComponent("photos"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("x".utf8).write(to: dir.appendingPathComponent("a.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 2 }
        let file = try XCTUnwrap(active()?.rows.first { $0.name == "a.txt" }?.index)
        core.update(.click(tab: 1, row: file, command: false, shift: false))
        try await waitFor("the file selected") { active()?.selectedCount == 1 }
        let path = try XCTUnwrap(active()?.path).appending("/a.txt")
        let row = { FileMenus.row(core: core, tab: active()!) }

        // Double-click, File ▸ Open and the row menu all send Open.
        core.update(.openRow(tab: 1, row: file))
        try await waitFor("opened") { system.log().count == 1 }
        // One at a time: each is handed over on a thread of its own, so
        // only waiting for it says which line of the log it wrote.
        choose(row(), "Open")
        try await waitFor("opened again") { system.log().count == 2 }
        choose(row(), "Show in Finder")
        try await waitFor("shown in Finder") { system.log().count == 3 }
        choose(row(), "Get Info")
        try await waitFor("info asked for") { system.log().count == 4 }
        core.run(.openInTerminal, tab: 1, window: 1)
        try await waitFor("everything handed over") { system.log().count == 5 }
        XCTAssertEqual(system.log(), [
            "Open([\"\(path)\"])",
            "Open([\"\(path)\"])",
            "Reveal([\"\(path)\"])",
            "GetInfo([\"\(path)\"])",
            "Terminal { folder: \"\(active()!.path)\", app: \"\(core.view.settings.terminal)\" }",
        ])

        // A folder's own menu opens it in Finder or shows it there.
        let photos = active()!.path.appending("/photos")
        choose(FileMenus.folderActions(core: core, path: photos), "Open in Finder")
        try await waitFor("the folder opened") { system.log().count == 6 }
        choose(FileMenus.folderActions(core: core, path: photos), "Show in Finder")
        try await waitFor("the folder handed over") { system.log().count == 7 }
        XCTAssertEqual(Array(system.log().suffix(2)), ["OpenFolder(\"\(photos)\")", "Reveal([\"\(photos)\"])"])
    }

    func testAFileInsideAnArchiveOpensFromACopyBroughtOut() async throws {
        let fm = FileManager.default
        let system = try standIn()
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_member_\(UUID().uuidString)")
        let docs = dir.appendingPathComponent("docs")
        try fm.createDirectory(at: docs, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        try Data("inside".utf8).write(to: docs.appendingPathComponent("x.txt"))
        try zip(["-r", "plain.zip", "docs"], in: dir)
        try fm.removeItem(at: docs)

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        let row = { (name: String) in active()?.rows.first { $0.name == name }?.index }
        try await waitFor("the folder") { row("plain.zip") != nil }
        core.update(.openRow(tab: 1, row: try XCTUnwrap(row("plain.zip"))))
        try await waitFor("the archive") { row("docs") != nil }
        core.update(.openRow(tab: 1, row: try XCTUnwrap(row("docs"))))
        try await waitFor("its folder") { row("x.txt") != nil }
        core.update(.openRow(tab: 1, row: try XCTUnwrap(row("x.txt"))))
        try await waitFor("the copy opened") { !system.log().isEmpty }

        let line = try XCTUnwrap(system.log().first)
        XCTAssertTrue(line.hasPrefix("Open([\""), line)
        let copy = String(line.dropFirst("Open([\"".count).dropLast("\"])".count))
        XCTAssertTrue(copy.hasSuffix("/x.txt"), copy)
        XCTAssertFalse(copy.contains("plain.zip!"), "a real file, not a path inside the archive")
        XCTAssertEqual(try String(contentsOfFile: copy, encoding: .utf8), "inside")
    }

    func testItemsGoToTheTrashAreDeletedThereAndTheTrashIsEmptied() async throws {
        let fm = FileManager.default
        let system = try standIn()
        let trash = system.dir.appendingPathComponent("Trash")
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_trashing_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["a.txt", "b.txt", "c.txt"] {
            try Data(name.utf8).write(to: dir.appendingPathComponent(name))
        }
        let inTrash = { (try? fm.contentsOfDirectory(atPath: trash.path))?.sorted() ?? [] }

        let core = Core(picker: FakePicker(path: nil))
        var asked: [String] = []
        var answer = false
        core.confirmer = { message, _, _ in
            asked.append(message)
            return answer
        }
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        let row = { (name: String) in active()?.rows.first { $0.name == name }?.index }
        try await waitFor("the folder") { active()?.totalRows == 3 }
        let select = { (name: String) in
            core.update(.click(tab: 1, row: try XCTUnwrap(row(name)), command: false, shift: false))
            try await self.waitFor("\(name) selected") { active()?.selectedCount == 1 }
        }

        // Move to Trash asks first when the setting says so; No keeps it.
        var settings = core.view.settings
        settings.confirmTrash = true
        core.update(.changeSettings(settings: settings))
        try await waitFor("asking") { core.view.settings.confirmTrash }
        try await select("a.txt")
        core.run(.moveToTrash, tab: 1, window: 1)
        XCTAssertEqual(asked, ["Move this item to the \(core.view.trash.label)?"])
        XCTAssertTrue(inTrash().isEmpty)
        answer = true
        core.run(.moveToTrash, tab: 1, window: 1)
        try await waitFor("a.txt in the Trash") { inTrash() == ["a.txt"] && active()?.totalRows == 2 }
        XCTAssertFalse(fm.fileExists(atPath: dir.appendingPathComponent("a.txt").path))
        try await select("b.txt")
        core.run(.moveToTrash, tab: 1, window: 1)
        try await waitFor("b.txt too") { inTrash() == ["a.txt", "b.txt"] }

        // In the Trash, Delete Immediately removes the selected item for good.
        core.update(.openTrash(tab: 1))
        try await waitFor("the Trash listed") { active()?.inTrash == true && active()?.totalRows == 2 }
        try await select("a.txt")
        asked = []
        choose(FileMenus.trashRow(core: core, tab: try XCTUnwrap(active())), "Delete Immediately…")
        XCTAssertEqual(asked, ["Delete this item immediately?"])
        try await waitFor("a.txt gone for good") { inTrash() == ["b.txt"] && active()?.totalRows == 1 }

        // Empty Trash asks, then deletes everything in it.
        asked = []
        core.run(.emptyTrash, tab: 1, window: 1)
        XCTAssertEqual(asked, ["Empty the \(core.view.trash.label)?"])
        try await waitFor("the Trash empty") { inTrash().isEmpty && active()?.totalRows == 0 }
        XCTAssertTrue(fm.fileExists(atPath: dir.appendingPathComponent("c.txt").path), "nothing else is touched")
    }

    func testTheMouseSideButtonsGoBackAndForward() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_mouse_\(UUID().uuidString)")
        try fm.createDirectory(at: dir.appendingPathComponent("inside"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 1 }
        let top = try XCTUnwrap(active()?.path)
        core.update(.openRow(tab: 1, row: 0))
        try await waitFor("inside") { active()?.path.hasSuffix("/inside") == true }

        func press(_ button: UInt32) throws -> NSEvent? {
            let cg = try XCTUnwrap(CGEvent(
                mouseEventSource: nil, mouseType: .otherMouseDown,
                mouseCursorPosition: .zero, mouseButton: try XCTUnwrap(CGMouseButton(rawValue: button))
            ))
            let event = try XCTUnwrap(NSEvent(cgEvent: cg))
            XCTAssertEqual(event.buttonNumber, Int(button))
            return MouseButtons.Coordinator(core: core, tab: 1).handle(event)
        }
        XCTAssertNil(try press(3), "button 4 is taken")
        try await waitFor("back") { active()?.path == top }
        XCTAssertNil(try press(4), "button 5 is taken")
        try await waitFor("forward") { active()?.path.hasSuffix("/inside") == true }
        XCTAssertNotNil(try press(2), "the middle button passes on")
    }

    func testCrumbsFoldInTheMiddleWhenTheyDontFitAndTheFolderStaysShown() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_crumbs_\(UUID().uuidString)")
        let deep = dir.appendingPathComponent("first folder/second folder/third folder/fourth folder")
        try fm.createDirectory(at: deep, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: deep.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        let crumbs = try XCTUnwrap(core.window(1)?.active.crumbs)
        XCTAssertGreaterThan(crumbs.count, 4)
        XCTAssertEqual(crumbs.last?.title, "fourth folder")

        let wide = PathBar.fit(crumbs, width: 5000)
        XCTAssertEqual(wide.folded, [], "crumbs that fit all show")
        XCTAssertTrue(wide.fits)
        // Some width shows the first and last two with the middle in "…".
        let middle = try XCTUnwrap(stride(from: 5000, through: 50, by: -10).lazy.map {
            PathBar.fit(crumbs, width: CGFloat($0))
        }.first { !$0.folded.isEmpty })
        XCTAssertEqual(middle.folded, Array(1 ..< crumbs.count - 2), "the middle folds first")
        XCTAssertTrue(middle.fits)
        // Narrower still, the row is cut on the left so the folder shown stays.
        let narrow = PathBar.fit(crumbs, width: 40)
        XCTAssertEqual(narrow.folded, Array(1 ..< crumbs.count - 2))
        XCTAssertFalse(narrow.fits)
    }

    func testAFolderGivenAtLaunchReplacesTheSavedWindows() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_launch_\(UUID().uuidString)")
        let saved = dir.appendingPathComponent("saved")
        let given = dir.appendingPathComponent("given")
        try fm.createDirectory(at: saved, withIntermediateDirectories: true)
        try fm.createDirectory(at: given, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let stateFile = dir.appendingPathComponent("state.json").path

        let first = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        var window: UInt32?
        first.start(open: saved.path, home: dir.path) { window = $0 }
        try await waitFor("the saved folder") {
            (try? String(contentsOfFile: stateFile, encoding: .utf8))?.contains(saved.path) == true
        }

        // `-folder <path>` arrives in the argument domain, as on a real launch.
        let arguments = UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain)
        UserDefaults.standard.setVolatileDomain(
            arguments.merging(["folder": given.path]) { $1 }, forName: UserDefaults.argumentDomain
        )
        defer { UserDefaults.standard.setVolatileDomain(arguments, forName: UserDefaults.argumentDomain) }
        XCTAssertEqual(launchFolder, given.path)

        let second = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        var opened: UInt32?
        second.start(open: launchFolder, home: dir.path) { opened = $0 }
        try await waitFor("the given folder") { second.window(opened)?.active.path == given.path }
        XCTAssertEqual(second.view.snapshot.count, 1, "the saved window is not restored")
        _ = window
    }

    func testTheTrashOffersNoEdits() async throws {
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: NSHomeDirectory()))
        try await waitFor("the window") { core.window(1) != nil }
        core.update(.openTrash(tab: 1))
        try await waitFor("the Trash") { core.window(1)?.active.inTrash == true }
        let tab = try XCTUnwrap(core.window(1)?.active)
        let entries = FileMenus.row(core: core, tab: tab)
        let enabled = { (title: String) in entries.first { $0.title.hasPrefix(title) }?.enabled }
        XCTAssertEqual(enabled("Rename"), false)
        XCTAssertEqual(enabled("Copy"), false)
        XCTAssertEqual(enabled("Cut"), false)
        XCTAssertEqual(enabled("Move To"), false)
        XCTAssertEqual(enabled("Copy To"), false)
        let empty = FileMenus.emptyArea(core: core, tab: tab).map(\.title)
        XCTAssertFalse(empty.contains("New Folder"))
        XCTAssertFalse(empty.contains("Paste"))
    }

    func testVideosGetADurationDimensionsAndAPoster() async throws {
        let ffmpeg = "/opt/homebrew/bin/ffmpeg"
        guard FileManager.default.isExecutableFile(atPath: ffmpeg) else {
            throw XCTSkip("no FFmpeg at \(ffmpeg)")
        }
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_video_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let video = dir.appendingPathComponent("clip.mp4")
        let make = Process()
        make.executableURL = URL(fileURLWithPath: ffmpeg)
        make.arguments = ["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=duration=3:size=64x48:rate=10",
                          "-pix_fmt", "yuv420p", video.path]
        try make.run()
        make.waitUntilExit()
        XCTAssertEqual(make.terminationStatus, 0)

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        let active = { core.window(1)?.active }
        try await waitFor("the folder") { active()?.totalRows == 1 }
        for column in [Column.duration, .dimensions] where !core.view.columns.contains(where: { $0.column == column }) {
            core.update(.toggleColumn(column: column))
        }
        let cell = { (column: Column) -> String? in
            let shown = Array(core.view.columns.dropFirst())
            guard let at = shown.firstIndex(where: { $0.column == column }), let row = active()?.rows.first,
                  at < row.cells.count else { return nil }
            return row.cells[at]
        }
        try await waitFor("the duration and the size in pixels") { cell(.duration) == "0:03" && cell(.dimensions) == "64 × 48" }
        core.update(.setInspector(shown: true))
        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        try await waitFor("the inspector's facts") { active()?.inspector?.item?.duration == "0:03" }
        try await waitFor("a poster") { active()?.rows.first?.thumbnail.isEmpty == false }
    }

    func testTheFilesSettingsComeBackOnTheNextStart() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_files_settings_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        let stateFile = dir.appendingPathComponent("state.json").path

        let core = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        core.update(.started(open: dir.path, home: NSHomeDirectory()))
        try await waitFor("the window") { core.window(1) != nil }
        var settings = core.view.settings
        settings.browseArchives = !settings.browseArchives
        settings.verifyCopies = !settings.verifyCopies
        settings.folderSizes = !settings.folderSizes
        settings.showTags = !settings.showTags
        settings.queueMode = .oneAtATime
        core.update(.changeSettings(settings: settings))
        try await waitFor("the settings applied") { core.view.settings.queueMode == .oneAtATime }
        try await waitFor("the save") { fm.fileExists(atPath: stateFile) }
        core.update(.quitting)

        let again = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        again.update(.started(open: nil, home: NSHomeDirectory()))
        try await waitFor("the settings back") { again.view.settings.queueMode == .oneAtATime }
        XCTAssertEqual(again.view.settings, settings)
    }

    func testASavedSearchShowsInTheSidebarAndRunsAgain() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_saved_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["report.pdf", "notes.txt"] {
            try Data("x".utf8).write(to: dir.appendingPathComponent(name))
        }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 2 }
        core.update(.setSearchText(tab: 1, text: "report"))
        core.update(.saveSearch(tab: 1, name: "Reports"))
        try await waitFor("the saved search") { !core.view.savedSearches.isEmpty }
        let row = { core.window(1)?.sidebar.first { $0.section == .savedSearches }?.items.first }
        XCTAssertEqual(row()?.title, "Reports")
        XCTAssertEqual(row()?.active, true)

        core.update(.closeSearch(tab: 1))
        try await waitFor("the whole folder") { core.window(1)?.active.totalRows == 2 && core.window(1)?.active.search == nil }
        core.update(.runSavedSearch(tab: 1, id: core.view.savedSearches[0].id))
        try await waitFor("the saved search run") { core.window(1)?.active.totalRows == 1 }
        XCTAssertEqual(core.window(1)?.active.saved?.name, "Reports")
    }

    func testDroppedFilesMoveOnTheSameDriveOrCopyWithTheCopyKey() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_drop_\(UUID().uuidString)")
        let from = dir.appendingPathComponent("from")
        let to = dir.appendingPathComponent("to")
        try fm.createDirectory(at: from, withIntermediateDirectories: true)
        try fm.createDirectory(at: to, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["moved.txt", "copied.txt"] {
            try Data("x".utf8).write(to: from.appendingPathComponent(name))
        }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: to.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        core.update(.dropItems(tab: 1, paths: [from.appendingPathComponent("moved.txt").path], target: nil, copy: false, forceMove: false))
        try await waitFor("the move") { fm.fileExists(atPath: to.appendingPathComponent("moved.txt").path) }
        XCTAssertFalse(fm.fileExists(atPath: from.appendingPathComponent("moved.txt").path))

        core.update(.dropItems(tab: 1, paths: [from.appendingPathComponent("copied.txt").path], target: nil, copy: true, forceMove: false))
        try await waitFor("the copy") { fm.fileExists(atPath: to.appendingPathComponent("copied.txt").path) }
        XCTAssertTrue(fm.fileExists(atPath: from.appendingPathComponent("copied.txt").path))
    }

    func testTypingSelectsByNameAndQuickLookStepsThroughTheFolder() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_type_\(UUID().uuidString)")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }
        for name in ["apple.txt", "banana.txt", "berry.txt"] {
            try Data("x".utf8).write(to: dir.appendingPathComponent(name))
        }
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 3 }
        core.update(.typeSelect(tab: 1, text: "be"))
        try await waitFor("berry selected") {
            core.window(1)?.active.rows.first(where: \.selected)?.name == "berry.txt"
        }
        core.update(.quickLook(tab: 1))
        try await waitFor("the preview") { !core.previewItems.isEmpty }
        XCTAssertEqual(core.previewItems.count, 3, "the folder's rows to step through")
        XCTAssertEqual(core.previewURL?.lastPathComponent, "berry.txt")
    }

    func testThePaletteFindsAFavoriteAndRunsIt() async throws {
        let fm = FileManager.default
        let dir = fm.temporaryDirectory.appendingPathComponent("dirfleet_palette_\(UUID().uuidString)")
        let work = dir.appendingPathComponent("Workbench")
        try fm.createDirectory(at: work, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: dir) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: dir.path))
        try await waitFor("the folder") { core.window(1)?.active.loading == false }
        core.update(.addFavorite(path: work.path))
        core.update(.setPaletteText(text: "workb"))
        try await waitFor("the match") { core.view.palette?.items.first != nil }
        let first = try XCTUnwrap(core.view.palette?.items.first)
        XCTAssertEqual(first.target, .folder(work.path))
        core.run(first.target, tab: 1, window: 1)
        try await waitFor("the favorite opened") { core.window(1)?.active.title == "Workbench" }
        XCTAssertNil(core.view.palette)
        XCTAssertFalse(core.view.commands.contains { $0.shortcut.contains("Ctrl") })
    }

    func testCancelledPickChangesNothing() async throws {
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: nil))
        core.update(.openFolder(tab: 1))
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(core.window(1)?.active.path, "")
        XCTAssertEqual(core.window(1)?.active.loading, false)
    }

    func testWindowsComeBackOnTheNextStart() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_state_\(UUID().uuidString)")
        let folder = dir.appendingPathComponent("home")
        try FileManager.default.createDirectory(
            at: folder.appendingPathComponent("inside"), withIntermediateDirectories: true
        )
        defer { try? FileManager.default.removeItem(at: dir) }
        let stateFile = dir.appendingPathComponent("state.json").path
        let inside = folder.appendingPathComponent("inside").path

        let first = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        var window: UInt32?
        first.start(open: nil, home: folder.path) { window = $0 }
        try await waitFor("home") {
            first.window(window)?.active.path == folder.path && first.window(window)?.active.loading == false
        }
        let tab = try XCTUnwrap(first.window(window)?.active.id)
        first.update(.openRow(tab: tab, row: 0))
        try await waitFor("the saved subfolder") {
            (try? String(contentsOfFile: stateFile, encoding: .utf8))?.contains(inside) == true
        }

        let second = Core(picker: FakePicker(path: nil), stateFile: stateFile)
        var restored: UInt32?
        second.start(open: nil, home: "/") { restored = $0 }
        try await waitFor("the restored window") { second.window(restored)?.active.path == inside }
    }

    func testAChangeOnDiskShowsUp() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_watch_\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: folder.path))
        try await waitFor("the empty folder") { core.window(1)?.active.loading == false }
        try Data("x".utf8).write(to: folder.appendingPathComponent("new.txt"))
        try await waitFor("the new file") { core.window(1)?.active.rows.map(\.name) == ["new.txt"] }
    }

    func testAMissingFolderShowsAnError() async throws {
        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: "/dirfleet-missing-\(UUID().uuidString)"))
        try await waitFor("the error") { core.window(1)?.active.error != nil }
        XCTAssertEqual(core.window(1)?.active.loading, false)
    }

    func testQuickLookShowsTheSelection() async throws {
        let folder = FileManager.default.temporaryDirectory
            .appendingPathComponent("dirfleet_look_\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        for name in ["a.txt", "b.txt", "c.txt"] {
            try Data(name.utf8).write(to: folder.appendingPathComponent(name))
        }

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: folder.path))
        try await waitFor("the files") { core.window(1)?.active.totalRows == 3 }
        core.update(.click(tab: 1, row: 0, command: false, shift: false))
        core.update(.click(tab: 1, row: 2, command: true, shift: false))
        core.toggleQuickLook(tab: 1)
        try await waitFor("Quick Look") { core.previewURL != nil }
        XCTAssertEqual(core.previewItems.map(\.lastPathComponent), ["a.txt", "c.txt"])
        XCTAssertEqual(core.previewURL?.lastPathComponent, "c.txt", "starts at the cursor")
        XCTAssertEqual(core.previewTab, 1)
        core.toggleQuickLook(tab: 1)
        XCTAssertNil(core.previewURL, "the same key closes it")
    }

    /// Return in the panel opens the item it shows: here a folder, which the
    /// tab goes into (a file would open in its app).
    func testReturnInQuickLookOpensTheItemItShows() async throws {
        let fm = FileManager.default
        let folder = fm.temporaryDirectory.appendingPathComponent("dirfleet_look_open_\(UUID().uuidString)")
        try fm.createDirectory(at: folder.appendingPathComponent("inside"), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: folder) }
        try Data("x".utf8).write(to: folder.appendingPathComponent("a.txt"))

        let core = Core(picker: FakePicker(path: nil))
        core.update(.newWindow(path: folder.path))
        try await waitFor("the folder") { core.window(1)?.active.totalRows == 2 }
        core.update(.selectAll(tab: 1))
        core.toggleQuickLook(tab: 1)
        try await waitFor("Quick Look") { core.previewURL != nil }
        let inside = try XCTUnwrap(core.previewItems.first { $0.lastPathComponent == "inside" })
        // The panel's arrow keys move it, as here.
        core.previewURL = inside
        XCTAssertTrue(core.openPreviewed())
        XCTAssertNil(core.previewURL, "the panel closes")
        try await waitFor("inside the folder") { core.window(1)?.active.path.hasSuffix("/inside") == true }
        XCTAssertFalse(core.openPreviewed(), "nothing shown, nothing opened")
    }

    func testANewTabJoinsItsWindowsTabGroupAndTheGroupIsSaved() async throws {
        _ = NSApplication.shared
        let window = { () -> NSWindow in
            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                styleMask: [.titled, .closable], backing: .buffered, defer: false
            )
            window.isReleasedWhenClosed = false
            window.tabbingMode = .preferred
            return window
        }
        let core = Core(picker: FakePicker(path: nil))
        var opened: [UInt32] = []
        core.openWindow = { opened.append($0) }
        core.update(.newWindow(path: nil))
        try await waitFor("the first window") { opened == [1] }
        let first = window()
        first.orderFront(nil)
        core.register(window: 1, nsWindow: first)

        core.newTab(of: 1, path: nil)
        try await waitFor("the new tab's window") { opened == [1, 2] }
        let second = window()
        core.register(window: 2, nsWindow: second)
        XCTAssertEqual(first.tabbedWindows?.count, 2, "joined the first window's group")

        core.reportGroups()
        try await waitFor("the groups") { core.view.snapshot.allSatisfy { $0.group == 1 } }
        first.close()
        second.close()
    }

    func testCoreOpenedWindowsAreShownAndLaunchWindowsAdopted() async throws {
        let core = Core(picker: FakePicker(path: nil))
        var opened: [UInt32] = []
        core.openWindow = { opened.append($0) }
        var adopted: UInt32?
        core.adopt(path: nil) { adopted = $0 }
        core.update(.newWindow(path: nil))
        try await waitFor("both windows") { core.view.snapshot.count == 2 && !opened.isEmpty }
        XCTAssertEqual(adopted, 1, "the launch window takes the first id")
        XCTAssertEqual(opened, [2], "only the core's own window is opened")

        core.update(.windowClosed(window: 1))
        try await waitFor("the closed window to go") { core.view.snapshot.map(\.id) == [2] }
    }
}
