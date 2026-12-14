import AppKit
import Foundation
import UniformTypeIdentifiers

@MainActor
private final class SmokeSelectionProvider: KiteExtensionWorkspaceSelectionProviding {
    var selectedPathsForExtensionWorkspace: [String]

    init(paths: [String]) {
        self.selectedPathsForExtensionWorkspace = paths
    }
}

@MainActor
private final class SmokeActionIntent: KiteExtensionWorkspaceActionIntent {
    var copyResult: KiteExtensionWorkspaceActionResult = .completed
    var moveResult: KiteExtensionWorkspaceActionResult = .completed
    var clearResult: KiteExtensionWorkspaceActionResult = .completed

    private(set) var copiedItems: [KiteExtensionWorkspaceItem] = []
    private(set) var movedItems: [KiteExtensionWorkspaceItem] = []
    private(set) var clearedItems: [KiteExtensionWorkspaceItem] = []
    private(set) var copyDestination: URL?
    private(set) var moveDestination: URL?

    func copyExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem],
        to destination: URL
    ) async -> KiteExtensionWorkspaceActionResult {
        copiedItems = items
        copyDestination = destination
        return copyResult
    }

    func moveExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem],
        to destination: URL
    ) async -> KiteExtensionWorkspaceActionResult {
        movedItems = items
        moveDestination = destination
        return moveResult
    }

    func clearExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem]
    ) async -> KiteExtensionWorkspaceActionResult {
        clearedItems = items
        return clearResult
    }
}

@main
enum KiteExtensionWorkspaceSmoke {
    @MainActor
    static func main() async throws {
        let fixture = try Fixture()
        defer { fixture.cleanUp() }

        let alpha = fixture.root.appendingPathComponent("alpha.md")
        let longName = String(repeating: "Very-Long-Project-Filename-", count: 5) + ".swift"
        let longFile = fixture.root.appendingPathComponent(longName)
        let folder = fixture.root.appendingPathComponent("A Folder With Several Words", isDirectory: true)
        let destination = fixture.root.appendingPathComponent("Destination", isDirectory: true)
        let secondDestination = fixture.root.appendingPathComponent("Second Destination", isDirectory: true)
        let anchorFile = destination.appendingPathComponent("anchor.md")

        try Data("# Alpha\n".utf8).write(to: alpha)
        try Data("struct VeryLongProjectFilename {}\n".utf8).write(to: longFile)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: secondDestination, withIntermediateDirectories: true)
        try Data("# Anchor\n".utf8).write(to: anchorFile)

        let selection = SmokeSelectionProvider(paths: [alpha.path, longFile.path])
        let intent = SmokeActionIntent()
        let model = KiteExtensionWorkspaceModel(
            destinationPath: destination.path,
            selectionProvider: selection,
            actionIntent: intent
        )

        expect(model.kind == .staging, "staging must be the only shipped extension workspace")
        expect(
            KiteExtensionWorkspaceKind.allCases == [.staging],
            "the component must not expose placeholder activity workspaces"
        )
        expect(model.isExpanded, "extension workspace must start expanded")
        expect(
            model.effectiveWidth == KiteExtensionWorkspaceMetrics.idealWidth,
            "expanded width must use the constrained ideal width"
        )
        expect(
            model.effectiveWidth >= KiteExtensionWorkspaceMetrics.minWidth
                && model.effectiveWidth <= KiteExtensionWorkspaceMetrics.maxWidth,
            "width must remain inside its declared bounds"
        )
        expect(
            KiteExtensionWorkspaceMetrics.filenameLineLimit == 2,
            "filenames must wrap to at most two lines"
        )
        expect(
            KiteExtensionWorkspaceMetrics.metadataLineLimit == 1,
            "path and type metadata must stay on one line"
        )

        model.collapse()
        expect(!model.isExpanded, "collapse must close the workspace")
        expect(model.effectiveWidth == 0, "collapsed workspace must return all width")
        model.toggleExpanded()
        expect(model.isExpanded, "toggle must reopen the workspace")

        expect(model.addCurrentSelection() == 2, "current selection must add both paths")
        expect(model.count == 2, "current selection must populate staging")
        expect(model.items.map(\.path) == [alpha.path, longFile.path], "selection order must be stable")
        expect(model.addCurrentSelection() == 0, "duplicate selection must be ignored")
        expect(
            model.items.first?.kindLabel == "Markdown",
            "file type metadata must be derived for the row"
        )

        model.add(items: [KiteExtensionWorkspaceItem(path: folder.path)!])
        expect(model.count == 3, "drag/drop identifiers must be accepted through the model")
        expect(model.items.first?.isDirectory == true, "newly dropped folders must lead the list")
        model.remove(id: folder.path)
        expect(model.count == 2, "remove must delete the requested staging item")
        model.add(paths: [folder.path, folder.path])
        expect(model.count == 3, "path identifiers must be de-duplicated")

        let beforeTabSwitch = model.snapshot()
        model.updateDestination(path: secondDestination.path)
        expect(
            model.items == beforeTabSwitch.items,
            "changing file tabs or destinations must preserve staging items"
        )
        let encoded = try JSONEncoder().encode(beforeTabSwitch)
        let decoded = try JSONDecoder().decode(
            KiteExtensionWorkspaceSnapshot.self,
            from: encoded
        )
        expect(decoded == beforeTabSwitch, "staging state must round-trip through persistence")
        model.restore(decoded)
        expect(model.items == beforeTabSwitch.items, "restored staging must remain intact")

        model.updateDestination(path: anchorFile.path)
        expect(
            model.destinationURL?.path == destination.path,
            "a file destination must resolve to its containing folder"
        )

        await model.copyAll()
        expect(intent.copiedItems.count == model.count, "copy intent must receive all staging items")
        expect(intent.copyDestination?.path == destination.path, "copy destination must be current folder")
        expect(model.count == 3, "copy must retain staging items")

        intent.moveResult = .cancelled
        await model.moveAll()
        expect(model.count == 3, "cancelled move must retain staging items")

        intent.moveResult = .failed("move denied")
        await model.moveAll()
        expect(model.count == 3, "failed move must retain staging items")
        expect(model.lastActionError == "move denied", "failed move must surface its error")

        intent.moveResult = .completed
        await model.moveAll()
        expect(intent.movedItems.count == 3, "move intent must receive all staging items")
        expect(intent.moveDestination?.path == destination.path, "move destination must be current folder")
        expect(model.items.isEmpty, "completed move must remove moved staging items")

        model.add(paths: [alpha.path, longFile.path])
        model.updateDestination(path: nil)
        await model.copyAll()
        expect(model.count == 2, "copy without a destination must retain staging items")
        expect(model.lastActionError == "请先选择目标文件夹", "missing destination must be surfaced")

        intent.clearResult = .completed
        await model.clear()
        expect(intent.clearedItems.count == 2, "clear intent must receive all staging items")
        expect(model.items.isEmpty, "completed clear must empty staging")

        let provider = KiteFileDragProvider.makeProvider(
            paths: [alpha.path, folder.path],
            primaryPath: alpha.path
        )
        let droppedPaths = await KiteExtensionWorkspaceDropPolicy.loadPaths(from: [provider])
        expect(
            droppedPaths == [alpha.path, folder.path],
            "internal drag identifiers must preserve multi-selection order"
        )
        model.add(paths: droppedPaths)
        expect(model.count == 2, "dropped identifiers must populate the staging workspace")

        let externalProvider = NSItemProvider()
        externalProvider.registerItem(
            forTypeIdentifier: UTType.fileURL.identifier
        ) { completion, _, _ in
            completion?(longFile as NSURL, nil)
        }
        let externalPaths = await KiteExtensionWorkspaceDropPolicy.loadPaths(
            from: [externalProvider]
        )
        expect(
            externalPaths == [longFile.path],
            "Finder file URL drags must resolve to stable path identifiers"
        )
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("kite-extension-workspace-smoke"))
        pasteboard.clearContents()
        let internalPayload = try JSONEncoder().encode(["paths": [alpha.path, folder.path]])
        pasteboard.setData(
            internalPayload,
            forType: NSPasteboard.PasteboardType(KiteFileDragProvider.contentType.identifier)
        )
        expect(
            KiteFileDragProvider.paths(from: pasteboard) == [alpha.path, folder.path],
            "drag pasteboard must resolve internal paths synchronously"
        )

        pasteboard.clearContents()
        expect(
            pasteboard.writeObjects([longFile as NSURL]),
            "file URL pasteboard setup failed"
        )
        expect(
            KiteFileDragProvider.paths(from: pasteboard) == [longFile.path],
            "drag pasteboard must resolve external file URLs synchronously"
        )

        expect(model.snapshot().kind == .staging, "snapshot must not add placeholder workspace modes")

        print("KiteExtensionWorkspaceSmoke passed")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        precondition(condition(), message)
    }
}

private struct Fixture {
    let root: URL

    init() throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-extension-workspace-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    func cleanUp() {
        try? FileManager.default.removeItem(at: root)
    }
}
