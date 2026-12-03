import Darwin
import Foundation

@main
@MainActor
struct MindmapHistorySmoke {
    private struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private struct Step {
        let name: String
        let edit: () -> Void
        let check: (Bool) -> Bool
    }

    static func main() {
        do {
            let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
            let store = MindmapRecoveryStore(baseDirectory: directory.appendingPathComponent("recovery"))
            let standalone = directory.appendingPathComponent("standalone.xmind")
            try verifyHistory(standalone, store: store)
            print("PASS: structure, Inspector style/markers/TODO/dates, canvas/connectors, advanced objects, sheets, recovery journal, save/reopen")
            try verifyProviderConflict(directory.appendingPathComponent("embedded.xmind"), store: store)
            print("PASS: provider-backed undo/redo and rejected restore leave the last stable editor state intact")
        } catch {
            FileHandle.standardError.write(Data("Mindmap history smoke failed: \(error.localizedDescription)\n".utf8))
            exit(1)
        }
    }

    private static func verifyHistory(_ file: URL, store: MindmapRecoveryStore) throws {
        let model = try MindmapEditorModel(path: file.path, recoveryStore: store)
        let journal = store.journalURL(for: file.path)
        let start = model.document.contentJson
        let name = "draft"
        model.selectSheet(1)
        model.select(name)
        try expect(model.titleDraft == "Draft" && model.graphDraft.structure == .logicRight, "fixture / sheet projection")
        var rectBeforeGraph: CGRect?
        let originalFormat = model.topicFormat
        let originalGraph = model.graphDraft
        let withDate = "Notes\n2026-02-14"

        let steps = [
            Step(name: "rename and title projection", edit: {
                _ = model.rename(topicID: name, title: "Edited")
            }, check: { applied in
                model.titleDraft == (applied ? "Edited" : "Draft")
                    && model.topics[name]?.title == model.titleDraft
                    && model.exportSnapshot.nodes.first { $0.id == name }?.title == model.titleDraft
            }),
            Step(name: "style and formatting Inspector", edit: {
                model.topicFormat.italic = true
                model.topicFormat.fontSize = 18
                model.topicFormat.fillColorHex = "#112233"
                model.applyTopicFormat()
            }, check: { applied in
                if !applied { return model.topicFormat == originalFormat }
                return model.topicFormat.italic && model.topicFormat.fontSize == 18
                    && model.topics[name]?.style.fillColorHex == "#112233"
                    && model.exportSnapshot.nodes.first { $0.id == name }?.italic == true
            }),
            Step(name: "priority, marker chip and canvas badge", edit: {
                _ = model.applyPriority(3)
            }, check: { applied in
                model.priorityLevel == (applied ? 3 : 0)
                    && model.topicMarkers.contains { $0.id == "priority-3" } == applied
                    && model.exportSnapshot.nodes.first { $0.id == name }?.markerLabels.isEmpty == !applied
            }),
            Step(name: "TODO, task marker and canvas completion", edit: {
                model.toggleTodo()
            }, check: { applied in
                model.topicIsComplete == applied
                    && (model.taskProgressMarkerID == "task-done") == applied
                    && model.exportSnapshot.nodes.first { $0.id == name }?.isComplete == applied
            }),
            Step(name: "date inserted into persisted note", edit: {
                model.dateDraft.date = Calendar.current.date(from: DateComponents(year: 2026, month: 2, day: 14))!
                model.dateDraft.target = .note
                model.insertDate()
            }, check: { applied in
                model.noteDraft == (applied ? withDate : "Notes") && model.selectedTopic?.note == model.noteDraft
            }),
            Step(name: "date inserted into canvas and Inspector title", edit: {
                model.dateDraft.target = .title
                model.insertDate()
            }, check: { applied in
                model.titleDraft == (applied ? "Edited 2026-02-14" : "Edited")
                    && model.exportSnapshot.nodes.first { $0.id == name }?.title == model.titleDraft
            }),
            Step(name: "graph structure, connector and layout", edit: {
                rectBeforeGraph = model.layout.nodeMap[name]?.rect
                model.graphDraft.structure = .orgChart
                model.graphDraft.connectorKind = .roundedElbow
                model.graphDraft.cornerRadius = 24
                model.graphDraft.connectorWidth = "4pt"
                model.graphDraft.connectorColor = "#337799"
                model.graphDraft.connectorPattern = "dash"
                model.applyDocumentStyle()
            }, check: { applied in
                guard model.graphDraft == model.renderedGraphDraft else { return false }
                if !applied { return model.graphDraft == originalGraph && model.layout.nodeMap[name]?.rect == rectBeforeGraph }
                return model.graphDraft.structure == .orgChart && model.graphDraft.connectorKind == .roundedElbow
                    && model.graphDraft.cornerRadius == 24 && model.connectorLineWidth == 4
                    && model.exportSnapshot.connectorColorHex == "#337799"
                    && model.layout.nodeMap[name]?.rect != rectBeforeGraph
            }),
            Step(name: "relationship endpoints and count", edit: {
                model.relationshipTargetDraft = "review"
                model.addRelationship()
            }, check: { applied in
                model.relationshipCount == (applied ? 1 : 0)
                    && model.relationships.contains { $0.end1ID == name && $0.end2ID == "review" } == applied
                    && model.relationshipTargetDraft.isEmpty
            }),
            Step(name: "boundary owner and range", edit: {
                model.select("delivery-root")
                model.addBoundary()
                model.select(name)
            }, check: { applied in
                model.boundaryCount == (applied ? 1 : 0)
                    && model.boundaries.contains { $0.ownerID == "delivery-root" && $0.range == "(0,1)" } == applied
            }),
            Step(name: "summary owner and range", edit: {
                model.select("delivery-root")
                model.addSummary()
                model.select(name)
            }, check: { applied in
                model.summaryCount == (applied ? 1 : 0)
                    && model.summaries.contains { $0.ownerID == "delivery-root" && $0.range == "(0,1)" } == applied
            }),
            Step(name: "reparent and canvas geometry", edit: {
                _ = model.reparent(topicID: name, to: "review")
                // Expand the destination so its child's restored layout is observable.
                model.select("review")
                model.expandSelected()
                model.select(name)
            }, check: { applied in
                let parent = applied ? "review" : "delivery-root"
                return model.topics[name]?.parentID == parent && model.layout.nodeMap[name]?.parentID == parent
            }),
        ]

        let advancedSteps = 4 // relationship, boundary, summary, reparent
        var history = [start]
        for step in steps {
            step.edit()
            try expect(model.errorMessage == nil && step.check(true), "edit \(step.name): \(model.errorMessage ?? model.status)")
            history.append(model.document.contentJson)
        }
        let editedHash = model.document.sourceSha256
        model.selectSheet(0)
        try expect(model.graphDraft.structure == .orgChart && model.rootID == "overview-root", "different sheet before undo")
        for index in steps.indices.reversed() {
            model.undo()
            try expect(model.sheetIndex == 1 && model.sheetTitles == ["Overview", "Delivery"] && model.rootID == "delivery-root", "undo returns to edited sheet")
            try expect(model.selectedID == name && steps[index].check(false), "undo \(steps[index].name)")
            try expect(model.document.contentJson == history[index] && model.undoDepth == index, "undo content and stack at step \(index)")
        }
        try expect(model.document.sourceSha256 == editedHash && model.hasUnsavedChanges, "undo is unsaved in standalone editor")
        let recorded = try readMindmapRecoveryJournal(journalPath: journal.path)
        try expect(recorded.hasUnsavedChanges && recorded.sourceSha256 == editedHash && recorded.contentJson == start, "journal stores the undone state against the current disk baseline")
        let diskAfterUndo = try openMindmapDocument(path: file.path)
        try expect(diskAfterUndo.contentJson == history.last, "undo must not use or rewrite the latest disk content")

        for index in steps.indices {
            model.redo()
            try expect(steps[index].check(true) && model.document.contentJson == history[index + 1], "redo \(steps[index].name)")
        }
        try expect(!model.hasUnsavedChanges && !FileManager.default.fileExists(atPath: journal.path), "redo to saved baseline clears journal")

        // A draft must not leak into the canvas or silently overwrite restored history.
        model.graphDraft.connectorKind = .straight
        try expect(model.renderedGraphDraft.connectorKind == .roundedElbow, "unapplied graph preferences must not affect the canvas")
        model.beginEditingSelected()
        model.inlineTitle = "Uncommitted title"
        model.undo()
        try expect(model.inlineTitle == "Uncommitted title" && model.undoDepth == steps.count, "document undo must not commit or discard an inline draft")
        model.cancelInlineEdit()
        for _ in 0..<advancedSteps { model.undo() }
        try expect(model.graphDraft.connectorKind == .roundedElbow && model.redoDepth == advancedSteps, "history reseeds an unapplied graph draft")
        _ = model.applyPriority(5)
        try expect(!model.canRedo && model.priorityLevel == 5 && model.relationshipCount == 0 && model.selectedTopic?.parentID == "delivery-root", "new edit branches from restored content")
        model.graphDraft.cornerRadius = 32
        model.applyDocumentStyle()
        try expect(model.graphDraft.structure == .orgChart && model.renderedGraphDraft.connectorKind == .roundedElbow
            && model.renderedGraphDraft.cornerRadius == 32, "applying a new graph draft uses restored settings, not stale connector values")
        model.undo()
        model.undo()
        try expect(model.priorityLevel == 3, "undo after branching restores Inspector priority")
        model.saveCurrentContent()
        try expect(!model.hasUnsavedChanges && !FileManager.default.fileExists(atPath: journal.path), "save clears restored dirty content and journal")
        let reopened = try MindmapEditorModel(path: file.path, recoveryStore: store)
        reopened.selectSheet(1)
        reopened.select(name)
        try expect(reopened.document.contentJson == history[steps.count - advancedSteps], "save/reopen retains restored package semantics")
        try expect(reopened.topicFormat == model.topicFormat && reopened.noteDraft == withDate && reopened.priorityLevel == 3
            && reopened.topicIsComplete && reopened.graphDraft == model.graphDraft && reopened.relationshipCount == 0,
            "reopened Inspector and canvas reflect restored semantics")
    }

    private static func verifyProviderConflict(_ file: URL, store: MindmapRecoveryStore) throws {
        let capability = KiteCapabilityClient(core: KiteCore())
        let model = try MindmapEditorModel(path: file.path, capability: capability, recoveryStore: store)
        model.selectSheet(1)
        model.select("draft")
        _ = model.applyPriority(4)
        try expect(model.errorMessage == nil && model.priorityLevel == 4, "embedded edit")
        model.undo()
        let undone = try openMindmapDocument(path: file.path)
        try expect(model.priorityLevel == 0 && !model.hasUnsavedChanges && undone.contentJson == model.document.contentJson, "embedded undo saves the restored document")
        model.redo()
        try expect(model.priorityLevel == 4 && !model.hasUnsavedChanges && model.undoDepth == 1, "embedded redo updates the session baseline")

        let stable = model.document
        let stableLayout = model.layout.order
        let stableGraph = model.graphDraft
        _ = try setMindmapPriority(path: file.path, expectedSourceSha256: stable.sourceSha256, sheetIndex: 1, topicId: "draft", level: 2)
        let externalEdit = try openMindmapDocument(path: file.path)
        model.checkForExternalModification()
        try expect(model.externalChangeDetected, "fixture must present an external change")
        model.undo()
        let afterFailedUndo = try openMindmapDocument(path: file.path)
        try expect(model.errorMessage?.contains("document_external_change_detected") == true, "expected a provider conflict, got \(model.errorMessage ?? model.status)")
        try expect(model.document.contentJson == stable.contentJson && model.document.sourceSha256 == stable.sourceSha256
            && model.priorityLevel == 4 && model.topicMarkers.contains { $0.id == "priority-4" }
            && model.graphDraft == stableGraph && model.layout.order == stableLayout && model.selectedID == "draft"
            && model.externalChangeDetected && !model.hasUnsavedChanges && model.undoDepth == 1 && model.redoDepth == 0,
            "failed restore must not change working copy, derived UI, dirty flag, or history stacks")
        try expect(afterFailedUndo.sourceSha256 == externalEdit.sourceSha256, "failed undo does not clobber external edit")
        try expect(model.closeDocumentSession(discardDirty: false), "failed restore did not leave dirty provider state")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) throws {
        guard condition() else { throw Failure(message: message) }
    }
}
