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

        // Opening a Markdown source through the Mindmap flow should create a
        // fresh XMind file and return it directly, without touching the source
        // or replacing an existing sibling XMind.
        let existingXmind = root.appendingPathComponent("outline.xmind")
        let existingSentinel = Data("existing xmind must remain untouched".utf8)
        try existingSentinel.write(to: existingXmind)
        let originalMarkdown = try Data(contentsOf: markdown)
        let directOutput = try await withCheckedThrowingContinuation {
            (continuation: CheckedContinuation<String, Error>) in
            KiteMindmapDirectOpen.convertIfNeeded(sourcePath: markdown.path) { result in
                continuation.resume(with: result)
            }
        }
        precondition(
            directOutput == root.appendingPathComponent("outline 2.xmind").path,
            "direct conversion should choose a unique XMind path, got \(directOutput)"
        )
        let markdownAfter = try Data(contentsOf: markdown)
        let existingAfter = try Data(contentsOf: existingXmind)
        precondition(markdownAfter == originalMarkdown)
        precondition(existingAfter == existingSentinel)
        guard case .opened(let directDocument) = try client.openDocument(path: directOutput, mode: "edit") else {
            preconditionFailure("direct conversion did not create an openable XMind")
        }
        try client.closeDocument(directDocument, discardDirty: false)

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
        func expectDefaultTextTab(_ context: String) {
            precondition(workspace.tabs.count == 1, "\(context): closing the last document must leave one default tab")
            precondition(workspace.activeTab?.isUntitled == true, "\(context): default tab must be untitled")
            precondition(workspace.activeTab?.route == .text, "\(context): default tab must use the text editor")
            precondition(workspace.activeTab?.isDirty == false, "\(context): default tab must be clean")
        }
        let router = KiteWorkbenchCommandRouter.shared
        defer { router.unregister(host); window.close() }

        importer.outputPath = source.path
        await importer.convert()!.value
        precondition(importer.status == "已生成并打开")
        precondition(shell.mode == .documents)
        precondition(workspace.tabs.count == 1 && workspace.activeTab?.route == .mindmap)
        precondition(workspace.activeTab?.path == MindmapPathIdentity.canonicalPath(source.path))
        workspace.closeActive()
        expectDefaultTextTab("closed imported Mindmap document")

        // Seed a second sheet through the canonical save path, then enter the
        // editor again via the real Workbench router.
        guard case .opened(let seed) = try client.openDocument(path: source.path, mode: "edit") else {
            preconditionFailure("generated package did not open")
        }
        let content = Data(seed.content!.contentJSON!.utf8)
        var sheets = try JSONSerialization.jsonObject(with: content) as! [[String: Any]]
        let secondTopic = "host-smoke-second-root"
        let detachedTopic = "host-smoke-detached-root"
        let detachedChild = "host-smoke-detached-child"
        var firstRoot = sheets[0]["rootTopic"] as! [String: Any]
        var firstChildren = firstRoot["children"] as? [String: Any] ?? [:]
        firstChildren["detached"] = [[
            "id": detachedTopic,
            "title": "Detached smoke",
            "position": ["x": 320.0, "y": 260.0],
            "children": ["attached": [[
                "id": detachedChild,
                "title": "Detached child",
            ]]],
        ]]
        firstRoot["children"] = firstChildren
        sheets[0]["rootTopic"] = firstRoot
        sheets.append(["id": "second-sheet", "title": "Second sheet",
            "rootTopic": ["id": secondTopic, "class": "topic", "title": "Second original"]])
        let seededContent = try JSONSerialization.data(withJSONObject: sheets, options: [.sortedKeys])
        let seeded = try client.saveDocument(seed, text: String(decoding: seededContent, as: UTF8.self))
        try client.closeDocument(seeded, discardDirty: false)

        let sceneSource = root.appendingPathComponent("dirty-detached-scene.xmind")
        try files.copyItem(at: source, to: sceneSource)
        func currentScene(_ model: MindmapEditorModel) throws -> MindmapCoreSceneLayout {
            let json = try client.mindmapScene(
                model.document.contentJson,
                sheet: model.sheetIndex,
                collapsed: Array(model.collapsedIDs),
                structure: model.graphDraft.structure,
                connector: model.graphDraft.connectorKind
            )
            return try MindmapCoreSceneLayout.parse(sceneJSON: json)
        }

        let sceneModel = try MindmapEditorModel(path: sceneSource.path, capability: client)

        // Command+wheel zoom is pointer anchored and follows physical wheel up
        // even when natural scrolling is enabled.
        let originalZoom = sceneModel.zoom
        let originalPan = sceneModel.pan
        sceneModel.zoom = 1
        sceneModel.pan = .zero
        let zoomCanvas = CGSize(width: 900, height: 600)
        let zoomAnchor = CGPoint(x: 720, y: 140)
        func worldPoint(at point: CGPoint) -> CGPoint {
            CGPoint(
                x: (point.x - zoomCanvas.width / 2 - sceneModel.pan.width) / sceneModel.zoom,
                y: (point.y - zoomCanvas.height / 2 - sceneModel.pan.height) / sceneModel.zoom
            )
        }
        let worldBeforeZoom = worldPoint(at: zoomAnchor)
        sceneModel.zoom(by: 1.25, around: zoomAnchor, canvasSize: zoomCanvas)
        let worldAfterZoom = worldPoint(at: zoomAnchor)
        precondition(abs(sceneModel.zoom - 1.25) < 0.0001)
        precondition(abs(worldAfterZoom.x - worldBeforeZoom.x) < 0.0001)
        precondition(abs(worldAfterZoom.y - worldBeforeZoom.y) < 0.0001)
        sceneModel.zoom = MindmapEditorModel.maximumZoom
        sceneModel.zoom(by: 4, around: zoomAnchor, canvasSize: zoomCanvas)
        precondition(abs(sceneModel.zoom - MindmapEditorModel.maximumZoom) < 0.0001)
        let discreteWheelStep = MindmapScrollZoomPolicy.factor(
            deltaY: 1,
            precise: false,
            directionInverted: false
        )
        precondition(discreteWheelStep > 1 && discreteWheelStep < 1.06)
        precondition(
            MindmapScrollZoomPolicy.factor(deltaY: -1, precise: false, directionInverted: true) > 1
        )
        precondition(
            MindmapScrollZoomPolicy.factor(deltaY: -1, precise: true, directionInverted: false) < 1
        )
        precondition(
            abs(discreteWheelStep * MindmapScrollZoomPolicy.factor(
                deltaY: -1,
                precise: false,
                directionInverted: false
            ) - 1) < 0.0001
        )

        sceneModel.zoom = 1
        sceneModel.pan = .zero
        let animatedWorldBefore = worldPoint(at: zoomAnchor)
        sceneModel.zoom(by: 1.10, around: zoomAnchor, canvasSize: zoomCanvas, animated: true)
        precondition(sceneModel.zoom < 1.05, "animated wheel zoom jumped to its target")
        try await Task.sleep(nanoseconds: 260_000_000)
        precondition(abs(sceneModel.zoom - 1.10) < 0.002, "animated wheel zoom did not settle")
        let animatedWorldAfter = worldPoint(at: zoomAnchor)
        precondition(abs(animatedWorldAfter.x - animatedWorldBefore.x) < 0.001)
        precondition(abs(animatedWorldAfter.y - animatedWorldBefore.y) < 0.001)

        sceneModel.cancelZoomAnimation()
        sceneModel.zoom = originalZoom
        sceneModel.pan = originalPan

        precondition(sceneModel.topics[detachedTopic] != nil)
        precondition(sceneModel.topics[detachedChild]?.parentID == detachedTopic)
        sceneModel.select(detachedTopic)
        sceneModel.expandSelected()
        sceneModel.select(detachedChild)
        precondition(sceneModel.selectedID == detachedChild)

        let sheetZeroBaseline = try currentScene(sceneModel)
        let detachedBaseline = sheetZeroBaseline.nodeMap[detachedTopic]!
        let detachedChildBaseline = sheetZeroBaseline.nodeMap[detachedChild]!
        // Core stores the XMind position at the center of the topic rectangle.
        precondition(detachedBaseline.detached)
        precondition(abs(detachedBaseline.rect.midX - 320) < 0.001 && abs(detachedBaseline.rect.midY - 260) < 0.001)
        sceneModel.selectSheet(1)
        precondition(sceneModel.sheetIndex == 1)
        sceneModel.selectSheet(0)
        precondition(sceneModel.sheetIndex == 0)
        sceneModel.select(detachedTopic)
        sceneModel.expandSelected()
        let afterSheetRoundTrip = try currentScene(sceneModel)
        precondition(afterSheetRoundTrip == sheetZeroBaseline)

        let mainRoot = sceneModel.rootID!
        precondition(sceneModel.rename(topicID: mainRoot, title: "Host smoke renamed"))
        let afterMainEdit = try currentScene(sceneModel)
        precondition(afterMainEdit.order == sheetZeroBaseline.order)
        precondition(afterMainEdit.nodeMap[detachedTopic]?.rect == detachedBaseline.rect)
        precondition(afterMainEdit.nodeMap[detachedChild]?.rect == detachedChildBaseline.rect)

        sceneModel.select(detachedChild)
        precondition(sceneModel.rename(topicID: detachedChild, title: "Detached child edited"))
        let afterDetachedEdit = try currentScene(sceneModel)
        sceneModel.select(detachedTopic)
        let beforeAddIDs = Set(sceneModel.topics.keys)
        sceneModel.addChild()
        let addedID = Set(sceneModel.topics.keys).subtracting(beforeAddIDs).first!
        let afterAdd = try currentScene(sceneModel)
        precondition(afterAdd.nodeMap[addedID]?.parentID == detachedTopic)
        precondition(afterAdd.order.count == afterDetachedEdit.order.count + 1)
        precondition(afterAdd.nodeMap[detachedTopic]?.rect == detachedBaseline.rect)

        sceneModel.undo()
        let afterUndo = try currentScene(sceneModel)
        precondition(afterUndo == afterDetachedEdit)
        precondition(afterUndo.nodeMap[addedID] == nil)
        sceneModel.redo()
        let afterRedo = try currentScene(sceneModel)
        precondition(afterRedo == afterAdd)

        precondition(sceneModel.saveCurrentContent())
        let savedScene = try currentScene(sceneModel)
        let savedDocumentID = sceneModel.documentID
        precondition(sceneModel.closeDocumentSession(discardDirty: false))
        let reopenedSceneModel = try MindmapEditorModel(path: sceneSource.path, capability: client)
        precondition(reopenedSceneModel.documentID != savedDocumentID)
        precondition(reopenedSceneModel.topics[detachedTopic] != nil)
        reopenedSceneModel.select(detachedTopic)
        reopenedSceneModel.expandSelected()
        let reopenedScene = try currentScene(reopenedSceneModel)
        precondition(reopenedScene.order == savedScene.order)
        precondition(reopenedScene.edgesByChildID == savedScene.edgesByChildID)
        precondition(reopenedScene.bounds == savedScene.bounds)
        for id in savedScene.order {
            precondition(reopenedScene.nodeMap[id]?.rect == savedScene.nodeMap[id]?.rect)
            precondition(reopenedScene.nodeMap[id]?.parentID == savedScene.nodeMap[id]?.parentID)
        }
        precondition(reopenedSceneModel.closeDocumentSession(discardDirty: false))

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
        model.graphDraft.connectorKind = .elbow
        precondition(model.graphDraft.connectorKind != .curved)
        model.applyDocumentStyle()
        precondition(model.errorMessage == nil, "sheet 1 graph mutation failed: \(model.errorMessage ?? "")")
        let secondSheetGraph = model.graphDraft
        precondition(secondSheetGraph.connectorKind == .elbow)
        precondition(model.rename(topicID: secondTopic, title: "Second edited"))
        model.selectSheet(0)
        precondition(model.topics[topic]?.title == firstSheetTitle)
        precondition(model.graphDraft != secondSheetGraph, "sheet 0 must rebuild its own graph projection")
        model.selectSheet(1)
        precondition(model.topics[secondTopic]?.title == "Second edited")
        precondition(model.graphDraft == secondSheetGraph, "sheet 1 graph projection was not rebuilt")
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
        let stableGraph = model.graphDraft
        let stableMarkers = model.topicMarkers.map(\.id).sorted()
        let stableNote = model.noteDraft
        let stableTodo = model.topicIsComplete
        model.undo()
        model.redo()
        precondition(model.undoDepth == undoDepth && model.redoDepth == redoDepth)
        precondition(model.topics[topic]?.title == "Committed from Workbench")
        precondition(model.graphDraft == stableGraph, "failed undo/redo committed a graph draft")
        precondition(model.topicMarkers.map(\.id).sorted() == stableMarkers,
            "failed undo/redo committed stale markers")
        precondition(model.noteDraft == stableNote && model.topicIsComplete == stableTodo,
            "failed undo/redo committed stale Inspector state")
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
        expectDefaultTextTab("closed clean Mindmap document")
        precondition(router.openDocuments([copy.path], queueIfUnavailable: false))
        let reopened = workspace.activeTab!.mindmapModel!
        precondition(reopened.documentID != tab.documentID)
        precondition(reopened.topics[topic]?.title == "Recovered draft")
        reopened.beginEditing(topic)
        reopened.inlineTitle = "Discard me"
        workspace.closeActive()
        workspace.confirmClose(save: false)
        expectDefaultTextTab("discarded dirty Mindmap document")
        precondition(router.openDocuments([copy.path], queueIfUnavailable: false))
        precondition(workspace.activeTab?.mindmapModel?.topics[topic]?.title == "Recovered draft")
        workspace.closeActive()

        try runDerivedStateChecks(root: root, client: client)
        print("Mindmap document host smoke passed (import replay and routing, two sheets, conflicts, reload, close, derived undo/redo)")
    }

    private struct DerivedExpectation: Equatable {
        let title: String
        let markerIDs: [String]
        let isComplete: Bool
        let note: String
        let priority: Int
        let taskMarker: String
        let fill: String
        let borderWidth: Double
        let graph: MindmapGraphDraft
        let relationships: Int
        let boundaries: Int
        let summaries: Int
        let visibleNodes: Int
        let selectedNodeVisible: Bool
        let rootNodeVisible: Bool
    }

    @MainActor
    private static func runDerivedStateChecks(root: URL, client: KiteCapabilityClient) throws {
        let repositoryRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let fixture = repositoryRoot.appendingPathComponent("tests/fixtures/mindmap/xmind-advanced-objects.xmind")
        let source = root.appendingPathComponent("derived-state.xmind")
        try FileManager.default.copyItem(at: fixture, to: source)

        let styleSource = root.appendingPathComponent("topic-style-inheritance.xmind")
        try FileManager.default.copyItem(at: fixture, to: styleSource)
        let styleModel = try MindmapEditorModel(path: styleSource.path, capability: client)
        defer { _ = styleModel.closeDocumentSession(discardDirty: true) }
        let styleRoot = styleModel.rootID!
        styleModel.select(styleRoot)
        precondition(
            styleModel.topicFormat.textColorHex == "#FFFFFF",
            "root Inspector did not show the effective white text color"
        )
        precondition(
            styleModel.topicFormat.fillColorHex == "#1A1B1C",
            "root Inspector did not show the effective dark fill color"
        )
        styleModel.topicFormat.fontSize = 18
        let previewStyle = styleModel.previewTopicStyle(for: styleModel.topics[styleRoot]!)
        precondition(previewStyle.fontSize == 18 && previewStyle.textColorHex == "#FFFFFF")
        precondition(styleModel.hasUnappliedTopicFormat, "format draft was not exposed as live preview")
        styleModel.applyTopicFormat()
        precondition(styleModel.errorMessage == nil)
        precondition(!styleModel.hasUnappliedTopicFormat)
        let appliedStyle = styleModel.topics[styleRoot]!.style
        precondition(appliedStyle.fontSize == 18)
        precondition(appliedStyle.textColorHex == nil, "root text color inheritance was overwritten")
        precondition(appliedStyle.fillColorHex == nil, "root fill inheritance was overwritten")

        let model = try MindmapEditorModel(path: source.path, capability: client)
        defer { _ = model.closeDocumentSession(discardDirty: true) }
        guard let topic = model.topics.values.first(where: {
            $0.note != nil && $0.markers.contains(where: { $0.family == "priority" })
        }) ?? model.topics.values.first(where: { $0.note != nil }) ?? model.topics.values.first else {
            preconditionFailure("derived-state fixture has no editable topic")
        }
        let topicID = topic.id

        func prepare(_ model: MindmapEditorModel) {
            if let rootID = model.rootID {
                model.select(rootID)
                model.expandAllDescendants()
            }
            model.select(topicID)
        }

        func capture(_ model: MindmapEditorModel) -> DerivedExpectation {
            prepare(model)
            return DerivedExpectation(
                title: model.topics[topicID]?.title ?? "",
                markerIDs: model.topicMarkers.map(\.id).sorted(),
                isComplete: model.topicIsComplete,
                note: model.noteDraft,
                priority: model.priorityLevel,
                taskMarker: model.taskProgressMarkerID,
                fill: model.topicFormat.fillColorHex.lowercased(),
                borderWidth: model.topicFormat.borderWidth,
                graph: model.graphDraft,
                relationships: model.relationships.count,
                boundaries: model.boundaries.count,
                summaries: model.summaries.count,
                visibleNodes: model.layout.order.count,
                selectedNodeVisible: model.layout.nodeMap[topicID] != nil,
                rootNodeVisible: model.rootID.flatMap { model.layout.nodeMap[$0] } != nil
            )
        }

        prepare(model)
        var checkpoints = [capture(model)]

        model.topicFormat.fillColorHex = checkpoints[0].fill == "#112233" ? "#445566" : "#112233"
        model.topicFormat.borderWidth = max(2, checkpoints[0].borderWidth + 1)
        model.applyTopicFormat()
        precondition(model.errorMessage == nil, "topic style mutation failed: \(model.errorMessage ?? "")")
        checkpoints.append(capture(model))
        precondition(checkpoints[1] != checkpoints[0], "topic style mutation did not change derived state")

        model.addMarker("flag-blue")
        precondition(model.errorMessage == nil, "marker mutation failed: \(model.errorMessage ?? "")")
        checkpoints.append(capture(model))
        precondition(checkpoints[2].markerIDs.contains("flag-blue"), "marker did not reach Inspector projection")

        model.toggleTodo()
        precondition(model.errorMessage == nil, "TODO mutation failed: \(model.errorMessage ?? "")")
        checkpoints.append(capture(model))
        precondition(checkpoints[3].isComplete != checkpoints[2].isComplete
            || checkpoints[3].taskMarker != checkpoints[2].taskMarker,
            "TODO mutation did not change derived state")

        model.dateDraft.date = Date(timeIntervalSince1970: 1_800_000_000)
        model.insertDate()
        precondition(model.errorMessage == nil, "date mutation failed: \(model.errorMessage ?? "")")
        checkpoints.append(capture(model))
        precondition(checkpoints[4].title != checkpoints[3].title, "date mutation did not reach the topic title")

        model.noteDraft = "Kite #300 derived note"
        model.applyNote()
        precondition(model.errorMessage == nil, "note mutation failed: \(model.errorMessage ?? "")")
        checkpoints.append(capture(model))
        precondition(checkpoints[5].note == "Kite #300 derived note", "note did not reach Inspector projection")

        model.graphDraft.structure = model.graphDraft.structure == .orgChart ? .logicRight : .orgChart
        model.graphDraft.connectorKind = model.graphDraft.connectorKind == .elbow ? .straight : .elbow
        model.applyDocumentStyle()
        precondition(model.errorMessage == nil, "graph mutation failed: \(model.errorMessage ?? "")")
        checkpoints.append(capture(model))
        precondition(checkpoints[6].graph != checkpoints[5].graph, "graph mutation did not rebuild graph draft")
        precondition(checkpoints[6].selectedNodeVisible && checkpoints[6].rootNodeVisible,
            "graph mutation did not rebuild a valid layout projection")

        let targetID = model.topics.keys.first(where: { $0 != topicID })
        precondition(targetID != nil, "derived-state fixture has no relationship target")
        model.select(topicID)
        model.relationshipTargetDraft = targetID!
        model.addRelationship()
        checkpoints.append(capture(model))
        precondition(checkpoints[7].relationships > checkpoints[6].relationships,
            "relationship mutation did not reach derived relationship state")
        model.select(model.rootID ?? topicID)
        model.boundaryRangeDraft = "(0,1)"
        model.addBoundary()
        checkpoints.append(capture(model))
        precondition(checkpoints[8].boundaries > checkpoints[7].boundaries,
            "boundary mutation did not reach derived boundary state")
        model.summaryTitleDraft = "Kite #300 summary"
        model.summaryRangeDraft = "(0,1)"
        model.addSummary()
        checkpoints.append(capture(model))
        precondition(checkpoints[9].summaries > checkpoints[8].summaries,
            "summary mutation did not reach derived summary state")

        for index in stride(from: checkpoints.count - 1, through: 1, by: -1) {
            model.undo()
            let actual = capture(model)
            precondition(actual == checkpoints[index - 1],
                "undo step \(index) left stale derived state: \(actual) != \(checkpoints[index - 1])")
        }
        for index in 1..<checkpoints.count {
            model.redo()
            let actual = capture(model)
            precondition(actual == checkpoints[index],
                "redo step \(index) left stale derived state: \(actual) != \(checkpoints[index])")
        }

        let final = checkpoints.last!
        model.beginEditing(topicID)
        model.inlineTitle = "After redo mutation"
        precondition(model.commitInlineEdit())
        let mutated = capture(model)
        precondition(model.redoDepth == 0, "new mutation after redo must clear redo history")
        precondition(mutated.title == "After redo mutation")
        precondition(mutated.markerIDs == final.markerIDs, "stale marker draft overwrote new mutation")
        precondition(mutated.isComplete == final.isComplete && mutated.taskMarker == final.taskMarker,
            "stale TODO draft overwrote new mutation")
        precondition(mutated.note == final.note, "stale note draft overwrote new mutation")
        precondition(mutated.graph == final.graph, "stale graph draft overwrote new mutation")

        precondition(model.saveCurrentContent())
        let expectedAfterMutation = capture(model)
        let canonical = try MindmapTreeCanonicalizer.parse(
            contentJSON: model.document.contentJson,
            sheetIndex: model.sheetIndex
        ).canonicalSHA256()
        precondition(model.closeDocumentSession(discardDirty: false))

        let reopened = try MindmapEditorModel(path: source.path, capability: client)
        let reopenedState = capture(reopened)
        precondition(reopenedState == expectedAfterMutation,
            "undo/redo save/reopen drifted derived state: \(reopenedState) != \(expectedAfterMutation)")
        let reopenedCanonical = try MindmapTreeCanonicalizer.parse(
            contentJSON: reopened.document.contentJson,
            sheetIndex: reopened.sheetIndex
        ).canonicalSHA256()
        precondition(reopenedCanonical == canonical, "undo/redo save/reopen changed canonical content")

        reopened.beginEditing(topicID)
        reopened.inlineTitle = "Save As undo mutation"
        precondition(reopened.commitInlineEdit())
        let beforeUndo = capture(reopened)
        reopened.undo()
        let undone = capture(reopened)
        precondition(undone != beforeUndo, "undo before Save As did not restore a prior derived state")
        let copy = root.appendingPathComponent("derived-state-copy.xmind")
        precondition(reopened.saveAs(to: copy) != nil)
        precondition(reopened.closeDocumentSession(discardDirty: false))

        let copied = try MindmapEditorModel(path: copy.path, capability: client)
        defer { _ = copied.closeDocumentSession(discardDirty: true) }
        let copiedState = capture(copied)
        precondition(copiedState == undone,
            "undo -> Save As -> reopen drifted derived state: \(copiedState) != \(undone)")
        print("Mindmap derived-state controller checks passed")
    }
}
