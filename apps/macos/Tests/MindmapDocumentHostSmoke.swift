import Foundation

@main
struct MindmapDocumentHostSmoke {
    @MainActor
    static func main() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let source = root.appendingPathComponent("source.xmind")
        let copy = root.appendingPathComponent("copy.xmind")
        let markdown = root.appendingPathComponent("outline.md")
        try Data("# Host smoke\n\n## Child\n".utf8).write(to: markdown)
        let client = KiteCapabilityClient(core: KiteCore())
        let options = MindmapConversionOptionsDto(
            preset: .structureFirst, splitContent: false, preserveOriginalParagraphs: true,
            mergeShortFragments: false, minFragmentChars: 2, maxTitleChars: 120,
            maxNodes: 100, maxDepth: 8, includeSourcePath: false, tableStrategy: .note,
            codeStrategy: .topicNote, imageStrategy: .topicLink
        )
        let formats = try client.mindmapFormats()
        precondition(formats.contains { $0.id == "docx" && $0.supported })
        let detected = try client.mindmapImportSource(path: markdown.path)
        precondition(detected?.format.id == "markdown")
        let preview = try client.mindmapImportPreview(sourcePath: markdown.path, options: options)
        let converted = try client.mindmapImportConvert(sourcePath: markdown.path,
            expectedSourceSha256: preview.sourceSha256, outputPath: source.path,
            overwriteExistingOutput: false, options: options)
        precondition(converted.sourceUnchanged)

        let descriptor = try client.documentResolve(path: source.path)
        let tab = try KiteWorkbenchDocumentTab(path: source.path, descriptor: descriptor, route: .mindmap,
            documentID: nil, preferredProviderID: nil, capability: client)
        let model = tab.mindmapModel!
        let topic = model.rootID!
        precondition(tab.documentID == model.documentID)
        precondition(!tab.isDirty)
        let original = try Data(contentsOf: source)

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
        let committed = try Data(contentsOf: source)
        precondition(committed != original && model.topics[topic]?.title == "Committed from Workbench")
        model.undo()
        precondition(model.topics[topic]?.title != "Committed from Workbench")
        model.redo()
        precondition(model.topics[topic]?.title == "Committed from Workbench")
        model.applyPriority(2)
        precondition(model.priorityLevel == 2)

        // External bytes must survive failed explicit save, inline autosave,
        // formatting, and undo. Then save the dirty draft away from the source.
        try original.write(to: source, options: .atomic)
        precondition(!tab.save(), "clean local UI is not proof that the save succeeded")
        model.applyPriority(3)
        precondition(model.priorityLevel == 2 || model.errorMessage != nil)
        let undoDepth = model.undoDepth
        model.undo()
        precondition(model.undoDepth == undoDepth)
        model.beginEditing(topic)
        model.inlineTitle = "Recovered draft"
        precondition(!model.commitInlineEdit() && tab.isDirty)
        let untouched = try Data(contentsOf: source)
        precondition(untouched == original)
        try files.removeItem(at: source)
        precondition(tab.saveAs(to: copy))
        precondition(!files.fileExists(atPath: source.path) && !tab.isDirty)
        precondition(model.topics[topic]?.title == "Recovered draft")
        precondition(tab.closeDocumentSession(discardDirty: false))
        let reopened = try MindmapEditorModel(path: copy.path, capability: client)
        precondition(reopened.documentID != tab.documentID)
        precondition(reopened.topics[topic]?.title == "Recovered draft")
        reopened.beginEditing(topic)
        reopened.inlineTitle = "Discard me"
        precondition(reopened.closeDocumentSession(discardDirty: true))
        let afterDiscard = try MindmapEditorModel(path: copy.path, capability: client)
        precondition(afterDiscard.topics[topic]?.title == "Recovered draft")
        precondition(afterDiscard.closeDocumentSession(discardDirty: false))
        print("Mindmap document host smoke passed")
    }
}
