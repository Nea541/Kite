import AppKit
import Foundation

@main
struct MindmapWorkbenchIntegrationSmoke {
    @MainActor
    static func main() throws {
        _ = NSApplication.shared
        let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
        let map = directory.appendingPathComponent("detached.xmind")
        try checkScene(map, directory: directory)
        try checkWorkbench(directory, map: map)
    }

    @MainActor
    private static func checkScene(_ url: URL, directory: URL) throws {
        let model = try MindmapEditorModel(path: url.path)
        precondition(model.sceneFailure == nil, model.sceneFailure ?? "")
        precondition(model.sheetTitles == ["Detached", "Second"])
        precondition(model.outlineRows.contains { $0.id == "floating" && $0.depth == 0 })
        let originalPosition = model.layout.nodeMap["floating"]!.rect.origin
        let originalDisk = try Data(contentsOf: url)
        model.select("root")
        model.titleDraft = "BasE"
        model.renameSelected()
        precondition(model.topics["root"]?.title == "BasE")
        precondition(model.layout.nodeMap["floating"]?.rect.origin == originalPosition)
        let editedDisk = try Data(contentsOf: url)
        precondition(editedDisk != originalDisk)
        model.undo()
        precondition(model.hasUnsavedChanges && model.topics["root"]?.title == "Base")
        let diskAfterUndo = try Data(contentsOf: url)
        precondition(diskAfterUndo == editedDisk)
        model.select("floating")
        model.toggleBranch()
        precondition(model.layout.nodeMap["floating-child"]?.parentID == "floating")
        precondition(model.layout.edgesByChildID["floating"] == nil)
        precondition(model.layout.edgesByChildID["floating-child"]?.parentID == "floating")
        model.redo()
        model.select("floating")
        model.titleDraft = "Float"
        model.renameSelected()
        precondition(model.topics["floating"]?.title == "Float")
        model.addChild()
        let newID = model.selectedID!
        precondition(model.layout.nodeMap[newID]?.parentID == "floating")
        model.undo()
        precondition(model.layout.nodeMap[newID] == nil)
        model.redo()
        precondition(model.layout.nodeMap[newID]?.parentID == "floating")
        model.saveCurrentContent()
        precondition(model.sceneFailure == nil && model.errorMessage == nil && !model.hasUnsavedChanges)
        let saved = try buildMindmapScene(
            path: url.path, sheetIndex: 0, collapsedTopicIds: Array(model.collapsedIDs),
            structure: model.graphDraft.structure, connectorKind: model.graphDraft.connectorKind, zoom: 1
        )
        let savedLayout = try MindmapCoreSceneLayout.parse(sceneJSON: saved.sceneJson)
        precondition(savedLayout.nodes == model.layout.nodes)
        precondition(savedLayout.edgesByChildID == model.layout.edgesByChildID)
        model.selectSheet(1)
        precondition(model.sheetIndex == 1 && model.layout.order == ["second-root"])
        let reopened = try MindmapEditorModel(path: url.path)
        precondition(reopened.topics[newID]?.parentID == "floating")
        precondition(reopened.layout.nodeMap["floating"]?.detached == true)

        let valid = try Data(contentsOf: url)
        let stableNodes = reopened.layout.nodes
        let stableEdges = reopened.layout.edgesByChildID
        for fixture in ["invalid-tree.xmind", "invalid-core.xmind"] {
            let invalid = try Data(contentsOf: directory.appendingPathComponent(fixture))
            try invalid.write(to: url, options: .atomic)
            precondition(!reopened.reloadFromDisk(confirmDiscard: { true }))
            precondition(reopened.sceneFailure != nil, "Expected diagnostics for \(fixture)")
            precondition(reopened.layout.nodes == stableNodes && reopened.layout.edgesByChildID == stableEdges)
            precondition(reopened.topics[newID]?.parentID == "floating")
        }
        try valid.write(to: url, options: .atomic)
        precondition(reopened.reloadFromDisk(confirmDiscard: { true }))
        precondition(reopened.sceneFailure == nil && reopened.errorMessage == nil)
        print("Mindmap integration smoke passed: dirty undo, detached edits, fold, redo, save/reopen, sheet and Core anchor parity, malformed projection retention")
    }

    @MainActor
    private static func checkWorkbench(_ directory: URL, map: URL) throws {
        let other = directory.appendingPathComponent("other.xmind")
        let third = directory.appendingPathComponent("third.xmind")
        let hardlink = directory.appendingPathComponent("hard.xmind")
        let symlink = directory.appendingPathComponent("sym.xmind")
        let files = FileManager.default
        try files.copyItem(at: map, to: other)
        try files.copyItem(at: map, to: third)
        try files.linkItem(at: map, to: hardlink)
        try files.createSymbolicLink(at: symlink, withDestinationURL: map)
        let model = KiteModel()
        let workspace = KiteDocumentsWorkspaceModel(model: model)
        for url in [other, map, third] { precondition(workspace.open(path: url.path), workspace.failureMessage ?? "") }
        let targetID = workspace.tabs[1].id
        let thirdMap = workspace.tabs[2].mindmapModel!
        thirdMap.selectSheet(1)
        precondition(thirdMap.sheetIndex == 1 && workspace.tabs[1].mindmapModel?.sheetIndex == 0)
        for alias in [hardlink, symlink] {
            precondition(workspace.open(path: alias.path) && workspace.activeTabID == targetID)
            precondition(workspace.tabs.count == 3)
            precondition(workspace.open(path: other.path))
            let before = try Data(contentsOf: map)
            precondition(!workspace.saveAsActive(to: alias))
            precondition(workspace.activeTabID == targetID && workspace.failureMessage != nil)
            let after = try Data(contentsOf: map)
            let aliasAfter = try Data(contentsOf: alias)
            precondition(before == after && before == aliasAfter)
            precondition(KiteWorkbenchPathPolicy.sameFile(alias.path, map.path))
        }
        let seeded = workspace.tabs.enumerated().map { index, tab in
            KiteWorkbenchDocumentSession(documentID: "saved-\(index)", path: tab.path, providerID: tab.providerID)
        }
        for tab in workspace.tabs { precondition(tab.closeDocumentSession(discardDirty: false)) }
        let activeAlias = KiteWorkbenchDocumentSession(documentID: "active-alias", path: hardlink.path, providerID: seeded[1].providerID)
        model.setWorkbenchDocuments(seeded + [activeAlias], activeDocumentID: activeAlias.documentID)
        let restored = KiteDocumentsWorkspaceModel(model: model)
        precondition(restored.tabs.count == 3, "Restored \(restored.tabs.map(\.path)); \(restored.failureMessage ?? "no error")")
        precondition(restored.activeTab.map { KiteWorkbenchPathPolicy.sameFile($0.path, map.path) } == true,
                     "Expected active file \(map.path), got \(restored.activeTab?.path ?? "no tab")")
        let retainedDocumentID = restored.activeDocumentID
        model.saveSession()
        let persisted = try model.capability.restoreSession(fallbackDirectory: directory.path)
        let restoredDocuments = persisted?.workbenchTabs.first { $0.kind == .documents }
        precondition(restoredDocuments?.documents.count == 3)
        precondition(restoredDocuments?.activeDocumentTab == retainedDocumentID)
        for tab in restored.tabs { precondition(tab.closeDocumentSession(discardDirty: false)) }
        print("Workbench integration smoke passed: three tabs, symlink/hardlink activation, blocked Save As without writes, active alias restoration")
    }
}
