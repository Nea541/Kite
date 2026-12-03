import AppKit
import Foundation

@main
struct MindmapDocumentHostSmoke {
    @MainActor
    static func main() async throws {
        _ = NSApplication.shared
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let source = root.appendingPathComponent("source.xmind")
        let copy = root.appendingPathComponent("copy.xmind")
        let markdown = root.appendingPathComponent("outline.md")
        try Data("# Host smoke\n\n## Child\n".utf8).write(to: markdown)
        let core = KiteCore()
        let client = KiteCapabilityClient(core: core)
        let formats = try client.mindmapFormats()
        precondition(formats.contains { $0.id == "docx" && $0.supported })
        let detected = try client.mindmapImportSource(path: markdown.path)!
        precondition(detected.format.id == "markdown")

        // Drive the production import model and its completion handler. No host
        // means no queued open or legacy popout, but the generated result survives.
        let importer = KiteMindmapImportModel(source: detected, formats: formats, capability: client)
        let orphan = root.appendingPathComponent("no-host.xmind")
        importer.outputPath = orphan.path
        await importer.requestPreview(debounce: false).value
        await importer.convert()!.value
        precondition(importer.status == "已生成、未打开")
        precondition(importer.errorMessage?.contains(importer.outputPath) == true && files.fileExists(atPath: orphan.path))

        // Replay from the same import model after another writer replaces the
        // target. A fresh key would fail with target_exists or prompt to replace.
        let sentinel = Data("later writer's bytes".utf8)
        try sentinel.write(to: orphan, options: .atomic)
        await importer.convert { _ in preconditionFailure("a no-overwrite replay must not confirm") }!.value
        let replayed = try Data(contentsOf: orphan)
        precondition(importer.status == "已生成、未打开" && replayed == sentinel)

        // Change one request field at a time. If the old key were reused,
        // Core would report an idempotency conflict rather than regenerate.
        try files.removeItem(at: orphan)
        importer.minFragmentChars += 1
        await importer.requestPreview(debounce: false).value
        await importer.convert()!.value
        precondition(importer.status == "已生成、未打开" && files.fileExists(atPath: orphan.path))

        try files.removeItem(at: orphan)
        try Data("# Updated source\n\n## Child\n".utf8).write(to: markdown, options: .atomic)
        await importer.requestPreview(debounce: false).value
        await importer.convert()!.value
        precondition(importer.status == "已生成、未打开" && files.fileExists(atPath: orphan.path))

        let overwriteTarget = root.appendingPathComponent("overwrite.xmind")
        try sentinel.write(to: overwriteTarget)
        importer.outputPath = overwriteTarget.path
        await importer.convert { _ in true }!.value
        let overwritten = try Data(contentsOf: overwriteTarget)
        precondition(importer.status == "已生成、未打开" && overwritten != sentinel)
        try sentinel.write(to: overwriteTarget, options: .atomic)
        await importer.convert { _ in true }!.value
        let overwriteReplay = try Data(contentsOf: overwriteTarget)
        precondition(importer.status == "已生成、未打开" && overwriteReplay == sentinel)
        try files.removeItem(at: overwriteTarget)
        await importer.convert { _ in preconditionFailure("missing target must not confirm") }!.value
        precondition(importer.status == "已生成、未打开" && files.fileExists(atPath: overwriteTarget.path))

        let appModel = KiteModel(core: core)
        let shell = KiteWorkbenchShellModel(model: appModel)
        let workspace = KiteDocumentsWorkspaceModel(model: appModel)
        let host = KiteWorkbenchHostContext()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.orderFront(nil)
        host.window = window
        host.shellModel = shell
        workspace.attach(hostContext: host)
        let router = KiteWorkbenchCommandRouter.shared
        defer { router.unregister(host); window.close() }

        importer.outputPath = source.path
        await importer.convert()!.value
        precondition(importer.status == "已生成并打开")
        precondition(shell.mode == .documents)
        precondition(workspace.tabs.count == 1 && workspace.activeTab?.route == .mindmap)
        precondition(workspace.activeTab?.path == MindmapPathIdentity.canonicalPath(source.path))
        workspace.closeActive()
        precondition(workspace.tabs.isEmpty)

        // Seed a second sheet through the canonical save path, then enter the
        // editor again via the real Workbench router.
        guard case .opened(let seed) = try client.openDocument(path: source.path, mode: "edit") else {
            preconditionFailure("generated package did not open")
        }
        let content = Data(seed.content!.contentJSON!.utf8)
        var sheets = try JSONSerialization.jsonObject(with: content) as! [[String: Any]]
        let secondTopic = "host-smoke-second-root"
        sheets.append(["id": "second-sheet", "title": "Second sheet",
            "rootTopic": ["id": secondTopic, "class": "topic", "title": "Second original"]])
        let seededContent = try JSONSerialization.data(withJSONObject: sheets, options: [.sortedKeys])
        let seeded = try client.saveDocument(seed, text: String(decoding: seededContent, as: UTF8.self))
        try client.closeDocument(seeded, discardDirty: false)
        precondition(router.openDocuments([source.path], queueIfUnavailable: false))
        let tab = workspace.activeTab!
        let model = tab.mindmapModel!
        let topic = model.rootID!
        let firstSheetTitle = model.topics[topic]!.title
        precondition(tab.documentID == model.documentID && !tab.isDirty)
        let original = try Data(contentsOf: source)
        func expectSource(_ expected: Data) throws {
            let actual = try Data(contentsOf: source)
            precondition(actual == expected)
        }

        model.selectSheet(1)
        precondition(model.rootID == secondTopic)
        precondition(model.rename(topicID: secondTopic, title: "Second edited"))
        model.selectSheet(0)
        precondition(model.topics[topic]?.title == firstSheetTitle)
        model.selectSheet(1)
        precondition(model.topics[secondTopic]?.title == "Second edited")
        model.selectSheet(0)

        model.beginEditing(topic)
        model.inlineTitle = " "
        precondition(tab.isDirty && !tab.save())
        precondition(!tab.closeDocumentSession(discardDirty: false))
        let dirty = try model.currentDocumentStatus(checkExternal: false)
        precondition(dirty?.state.dirty == true)
        precondition(dirty?.state.workingCopySHA256 != dirty?.state.baselineLogicalSHA256)
        precondition(model.editingID == topic)
        model.inlineTitle = "Committed from Workbench"
        precondition(tab.save() && !tab.isDirty)
        model.undo()
        precondition(model.topics[topic]?.title == firstSheetTitle)
        model.redo()
        precondition(model.topics[topic]?.title == "Committed from Workbench")
        precondition(model.applyPriority(2) && model.priorityLevel == 2)
        precondition(model.rename(topicID: topic, title: "Pending redo"))
        model.undo()
        precondition(model.canRedo && model.topics[topic]?.title == "Committed from Workbench")
        let committed = try Data(contentsOf: source)
        precondition(committed != original)

        try original.write(to: source, options: .atomic)
        precondition(!tab.save(), "clean local UI is not proof that a save succeeded")
        precondition(!model.applyPriority(3))
        precondition(model.priorityLevel == 2 && model.errorMessage != nil)
        try expectSource(original)
        let undoDepth = model.undoDepth
        let redoDepth = model.redoDepth
        model.undo()
        model.redo()
        precondition(model.undoDepth == undoDepth && model.redoDepth == redoDepth)
        precondition(model.topics[topic]?.title == "Committed from Workbench")
        try expectSource(original)

        model.beginEditing(topic)
        model.inlineTitle = "Unsaved reload draft"
        var requests = 0
        precondition(!model.reloadFromDisk { requests += 1; return false })
        precondition(requests == 1 && model.inlineTitle == "Unsaved reload draft" && tab.isDirty)
        precondition(model.reloadFromDisk { requests += 1; return true })
        precondition(requests == 2 && !tab.isDirty && model.topics[topic]?.title == firstSheetTitle)
        precondition(!model.canUndo && !model.canRedo && !model.externalChangeDetected)
        model.selectSheet(1)
        precondition(model.topics[secondTopic]?.title == "Second original")
        model.selectSheet(0)
        try expectSource(original)

        try committed.write(to: source, options: .atomic)
        model.beginEditing(topic)
        model.inlineTitle = "Recovered draft"
        precondition(!model.commitInlineEdit() && tab.isDirty)
        try expectSource(committed)
        try files.removeItem(at: source)
        precondition(tab.saveAs(to: copy))
        precondition(!files.fileExists(atPath: source.path) && !tab.isDirty)
        precondition(model.topics[topic]?.title == "Recovered draft")
        workspace.closeActive()
        precondition(workspace.tabs.isEmpty)
        precondition(router.openDocuments([copy.path], queueIfUnavailable: false))
        let reopened = workspace.activeTab!.mindmapModel!
        precondition(reopened.documentID != tab.documentID)
        precondition(reopened.topics[topic]?.title == "Recovered draft")
        reopened.beginEditing(topic)
        reopened.inlineTitle = "Discard me"
        workspace.closeActive()
        workspace.confirmClose(save: false)
        precondition(workspace.tabs.isEmpty)
        precondition(router.openDocuments([copy.path], queueIfUnavailable: false))
        precondition(workspace.activeTab?.mindmapModel?.topics[topic]?.title == "Recovered draft")
        workspace.closeActive()
        print("Mindmap document host smoke passed (import replay and routing, two sheets, conflicts, reload and close)")
    }
}
