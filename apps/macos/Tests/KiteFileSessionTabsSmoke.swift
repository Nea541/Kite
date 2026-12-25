import AppKit
import Foundation

@main
struct KiteFileSessionTabsSmoke {
    @MainActor
    static func main() {
        testRecentOrderingAndCurrentFirst()
        testSearchAndKeyboardSelection()
        testFileResultPreservesContainingDirectoryAndSelection()
        testTabShortcutsAndCycleSemantics()
        testPerTabStateAndHistory()
        testCurtainSearchFieldKeepsFocusAndDispatchesCommands()
        print("KiteFileSessionTabsSmoke passed")
    }

    @MainActor
    private static func testRecentOrderingAndCurrentFirst() {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let current = root.appendingPathComponent("Current")
        let older = root.appendingPathComponent("Older")
        let newest = root.appendingPathComponent("Newest")
        for directory in [current, older, newest] {
            try! FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        }

        let now = Date(timeIntervalSince1970: 10_000)
        let store = KiteFileSessionTabStore(
            tabs: [KiteFileSessionTab(folderURL: current)],
            recentDirectories: [
                KiteRecentDirectoryEntry(url: older, lastAccessedAt: now.addingTimeInterval(-200)),
                KiteRecentDirectoryEntry(url: newest, lastAccessedAt: now.addingTimeInterval(-50)),
                KiteRecentDirectoryEntry(url: current, lastAccessedAt: now)
            ]
        )
        let rows = KiteFileCurtainIndex.rows(for: store.curtainSnapshot(), query: "")
        expect(rows.first?.node.url.path == current.standardizedFileURL.path, "current directory must be first")
        expect(rows.first?.isCurrentDirectory == true, "first row must be marked current")
        expect(rows.dropFirst().map(\.node.displayName) == ["Newest", "Older"], "recent directories must be sorted by recency")
    }

    @MainActor
    private static func testSearchAndKeyboardSelection() {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let current = root.appendingPathComponent("Workspace")
        let reports = root.appendingPathComponent("Reports")
        let reportFile = reports.appendingPathComponent("Quarterly Report.md")
        try! FileManager.default.createDirectory(at: reports, withIntermediateDirectories: true)
        try! Data("# report".utf8).write(to: reportFile)

        let volume = KiteFileNodeReference(url: URL(fileURLWithPath: "/"), kind: .volume, displayName: "Macintosh HD")
        let reportDirectory = KiteFileNodeReference(url: reports, kind: .directory)
        let report = KiteFileNodeReference(url: reportFile, kind: .file, parentDirectoryURL: reports)
        let catalog = KiteFileSearchCatalog(
            volumes: [volume],
            directories: [reportDirectory],
            files: [report]
        )
        let snapshot = KiteFileCurtainSnapshot(
            currentDirectoryURL: current,
            recentDirectories: [],
            catalog: catalog
        )
        var opened: [KiteFileNodeReference] = []
        let model = KiteRecentDirectoryCurtainModel(snapshot: snapshot) { node in
            opened.append(node)
        }

        model.present()
        expect(model.activeRowID == model.rows.first?.id, "first result must be keyboard-active when opened")
        expect(opened.isEmpty, "presenting the curtain must not open a tab")
        model.setQuery("report")
        expect(model.rows.contains { $0.node.kind == .file }, "file results must be searchable")
        expect(model.rows.contains { $0.node.kind == .directory }, "directory results must be searchable")
        expect(model.activeRowID == model.rows.first?.id, "first result must be active after filtering")
        expect(opened.isEmpty, "filtering must not open a tab")

        model.moveActive(by: 1)
        expect(model.activeRowID == model.rows[1].id, "down arrow must move keyboard-active result")
        model.moveActive(by: -1)
        expect(model.activeRowID == model.rows[0].id, "up arrow must move keyboard-active result")
        expect(model.submit(), "Enter must open the keyboard-active result")
        expect(opened.count == 1, "Enter must invoke the open action exactly once")
        expect(!model.isPresented, "Enter must dismiss the curtain after choosing a result")

        model.present()
        expect(model.isPresented, "curtain must be presentable after dismissal")
        model.dismissFromOutsideClick()
        expect(!model.isPresented, "outside click must dismiss the curtain")
    }

    @MainActor
    private static func testFileResultPreservesContainingDirectoryAndSelection() {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let directory = root.appendingPathComponent("Project")
        let file = directory.appendingPathComponent("README.md")
        try! FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try! Data("# readme".utf8).write(to: file)

        let result = KiteFileNodeReference(
            url: file,
            kind: .file,
            parentDirectoryURL: directory
        )
        let store = KiteFileSessionTabStore()
        let model = store.makeRecentDirectoryCurtainModel()
        model.present(
            snapshot: KiteFileCurtainSnapshot(
                currentDirectoryURL: directory,
                catalog: KiteFileSearchCatalog(files: [result])
            )
        )
        model.setQuery("readme")
        expect(store.tabs.isEmpty, "searching must not create a tab before the user chooses a result")
        expect(model.submit(), "file search result must be openable")
        expect(store.tabs.count == 1, "choosing a file result must create one tab")
        expect(store.activeTab?.folderURL.path == directory.standardizedFileURL.path, "file result must open its containing directory")
        expect(store.activeTab?.selection?.url.path == file.standardizedFileURL.path, "file result must preserve the selected file")
    }

    @MainActor
    private static func testTabShortcutsAndCycleSemantics() {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let tabs = (0..<11).map { index in
            KiteFileSessionTab(folderURL: root.appendingPathComponent("Tab\(index)"))
        }
        let store = KiteFileSessionTabStore(tabs: tabs, activeTabID: tabs[0].id)

        expect(store.handle(.index(0)), "Command+1 must select the first tab")
        expect(store.activeTabID == tabs[0].id, "Command+1 selected the wrong tab")
        expect(store.handle(.index(8)), "Command+9 must select the ninth tab")
        expect(store.activeTabID == tabs[8].id, "Command+9 selected the wrong tab")
        expect(!store.handle(.index(9)), "a shortcut outside Command+1...9 must not select a tab")

        expect(store.cycleTabs(forward: true), "forward cycling must be handled")
        expect(store.activeTabID == tabs[9].id, "forward cycling must advance one tab")

        _ = store.activateTab(at: 10)
        expect(store.cycleTabs(forward: true), "forward cycling must wrap")
        expect(store.activeTabID == tabs[0].id, "forward cycling must wrap from last to first")

        expect(store.cycleTabs(forward: false), "reverse cycling must wrap")
        expect(store.activeTabID == tabs[10].id, "reverse cycling must wrap from first to last")

        let commandDigit = keyEvent(characters: "2", keyCode: 19, flags: [.command])
        let commandTab = keyEvent(characters: "\t", keyCode: 48, flags: [.command])
        let reverseTab = keyEvent(characters: "\t", keyCode: 48, flags: [.command, .shift])
        let plainTab = keyEvent(characters: "\t", keyCode: 48, flags: [])
        let shiftTab = keyEvent(characters: "\t", keyCode: 48, flags: [.shift])
        let optionTab = keyEvent(characters: "\t", keyCode: 48, flags: [.option])
        expect(KiteFileSessionTabShortcut.parse(event: commandDigit) == .index(1), "Command+2 event mapping failed")
        expect(KiteFileSessionTabShortcut.parse(event: commandTab) == .cycle(forward: true), "Command+Tab event mapping failed")
        expect(KiteFileSessionTabShortcut.parse(event: reverseTab) == .cycle(forward: false), "Command+Shift+Tab event mapping failed")
        expect(
            KiteMainWindowTabShortcut.parse(event: plainTab, hasFocusedSelection: true) == .inspector,
            "Tab on a focused selection must open the inspector"
        )
        expect(
            KiteMainWindowTabShortcut.parse(event: shiftTab, hasFocusedSelection: true) == .staging,
            "Shift+Tab on a focused selection must open staging"
        )
        expect(
            KiteMainWindowTabShortcut.parse(event: plainTab, hasFocusedSelection: false) == nil,
            "Tab without a focused selection must remain accessibility traversal"
        )
        expect(
            KiteMainWindowTabShortcut.parse(event: optionTab, hasFocusedSelection: true) == nil,
            "modified Tab shortcuts must remain available to the system"
        )
        expect(
            KiteMainWindowTabShortcut.parse(event: commandTab, hasFocusedSelection: true) == nil,
            "Command+Tab must stay on the file-session tab shortcut path"
        )
    }

    @MainActor
    private static func testPerTabStateAndHistory() {
        let root = temporaryRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let first = root.appendingPathComponent("First")
        let second = root.appendingPathComponent("Second")
        let third = root.appendingPathComponent("Third")
        let file = third.appendingPathComponent("notes.md")
        try! FileManager.default.createDirectory(at: third, withIntermediateDirectories: true)
        try! Data("notes".utf8).write(to: file)

        let tabA = KiteFileSessionTab(folderURL: first)
        let tabB = KiteFileSessionTab(folderURL: second)
        let store = KiteFileSessionTabStore(tabs: [tabA, tabB], activeTabID: tabA.id)
        store.updateActiveTabQuery("alpha")
        store.setActiveTabSelection(KiteFileNodeReference(url: file, kind: .file))
        _ = store.activateTab(id: tabB.id)
        store.updateActiveTabQuery("beta")
        _ = store.activateTab(id: tabA.id)
        expect(store.activeTab?.query == "alpha", "tab A query must survive tab switching")
        expect(store.activeTab?.selection?.url.path == file.standardizedFileURL.path, "tab A selection must survive tab switching")

        let fileResult = KiteFileNodeReference(url: file, kind: .file, parentDirectoryURL: third)
        expect(store.navigateActiveTab(to: fileResult), "navigating to a file result must succeed")
        expect(store.activeTab?.folderURL.path == third.standardizedFileURL.path, "navigation must change the tab folder")
        expect(store.activeTab?.selection?.url.path == file.standardizedFileURL.path, "navigation must select the file")
        expect(store.goBackInActiveTab(), "back navigation must be available")
        expect(store.activeTab?.folderURL.path == first.standardizedFileURL.path, "back navigation restored the wrong folder")
        expect(store.goForwardInActiveTab(), "forward navigation must be available")
        expect(store.activeTab?.selection?.url.path == file.standardizedFileURL.path, "forward navigation restored the wrong selection")
    }

    @MainActor
    private static func testCurtainSearchFieldKeepsFocusAndDispatchesCommands() {
        _ = NSApplication.shared
        var moves: [Int] = []
        var submits = 0
        var cancels = 0
        let field = KiteCurtainSearchFieldControl(frame: NSRect(x: 0, y: 0, width: 260, height: 24))
        field.onMove = { moves.append($0) }
        field.onSubmit = { submits += 1 }
        field.onCancel = { cancels += 1 }

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 120),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        let container = NSView(frame: NSRect(x: 0, y: 0, width: 320, height: 120))
        container.addSubview(field)
        window.contentView = container
        expect(window.makeFirstResponder(field), "search field must accept keyboard focus")
        let focusedResponder = window.firstResponder

        expect(field.handleCommand(#selector(NSResponder.moveDown(_:))), "move-down command must be handled")
        expect(field.handleCommand(#selector(NSResponder.moveUp(_:))), "move-up command must be handled")
        expect(field.handleCommand(#selector(NSResponder.insertNewline(_:))), "submit command must be handled")
        expect(field.handleCommand(#selector(NSResponder.cancelOperation(_:))), "cancel command must be handled")
        expect(window.firstResponder === focusedResponder, "keyboard navigation must keep search focus")
        expect(moves == [1, -1], "arrow commands mapped incorrectly")
        expect(submits == 1 && cancels == 1, "submit/cancel commands mapped incorrectly")
        window.orderOut(nil)
    }

    private static func keyEvent(
        characters: String,
        keyCode: UInt16,
        flags: NSEvent.ModifierFlags
    ) -> NSEvent {
        NSEvent.keyEvent(
            with: .keyDown,
            location: .zero,
            modifierFlags: flags,
            timestamp: 0,
            windowNumber: 0,
            context: nil,
            characters: characters,
            charactersIgnoringModifiers: characters,
            isARepeat: false,
            keyCode: keyCode
        )!
    }

    private static func temporaryRoot() -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-file-session-\(UUID().uuidString)", isDirectory: true)
        try! FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("KiteFileSessionTabsSmoke failed: \(message)\n".utf8))
            exit(1)
        }
    }
}
