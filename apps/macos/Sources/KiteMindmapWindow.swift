import AppKit
import CryptoKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers

@MainActor
struct MindmapTopicFormatDraft: Equatable {
    var fontFamily = ""
    var fontSize = 12.5
    var fontWeight = "normal"
    var italic = false
    var underline = false
    var strike = false
    var textColorHex = "#1F2328"
    var fillColorHex = "#F6F8FA"
    var borderColorHex = "#D0D7DE"
    var borderWidth = 1.0
    var borderPattern = "solid"
    var cornerRadius = 4.0
    var alignment = "left"
    var lineHeight = ""
    var letterSpacing = ""
}

@MainActor
struct MindmapGraphDraft: Equatable {
    var structure: MindmapGraphStructureDto = .logicRight
    var connectorKind: MindmapConnectorKindDto = .curved
    var cornerRadius = 12.0
    var connectorWidth: String?
    var connectorColor: String?
    var connectorPattern: String?
}

@MainActor
struct MindmapDateDraft: Equatable {
    var date = Date()
    var style: MindmapDateStyleDto = .iso
    var precision: MindmapDatePrecisionDto = .dateOnly
    var target: MindmapDateTargetDto = .title
    var placement: MindmapDatePlacementDto = .end
    var kind: MindmapDateKindDto = .date
}

typealias MindmapNodeLayout = MindmapCoreSceneNode
typealias MindmapLayout = MindmapCoreSceneLayout

private struct MindmapViewportCacheKey: Equatable {
    let layoutRevision: Int
    let canvasWidth: CGFloat
    let canvasHeight: CGFloat
    let panWidth: CGFloat
    let panHeight: CGFloat
    let zoom: CGFloat
    let strokeOverscan: CGFloat
}

private struct MindmapViewportSelection {
    let nodeIndices: [Int]
    let edgeIndices: [Int]
    let relationshipIndices: [Int]
    let boundaryIndices: [Int]
    let summaryIndices: [Int]
}

private struct MindmapOverlayBounds {
    let index: Int
    let minX: CGFloat
    let maxX: CGFloat
    let minY: CGFloat
    let maxY: CGFloat
}

private struct MindmapRetainedOverlayIndex {
    let relationships: [MindmapOverlayBounds]
    let relationshipMaxHeight: CGFloat
    let boundaries: [MindmapOverlayBounds]
    let boundaryMaxHeight: CGFloat
    let summaries: [MindmapOverlayBounds]
    let summaryMaxHeight: CGFloat

    static let empty = Self(
        relationships: [], relationshipMaxHeight: 0,
        boundaries: [], boundaryMaxHeight: 0,
        summaries: [], summaryMaxHeight: 0
    )
}

private struct MindmapDenseTileKey: Hashable {
    let column: Int
    let row: Int
}

private final class MindmapDenseTileBuilder {
    var bounds = CGRect.null
    var regularNodes = Path()
    var rootNodes = Path()
    var completeNodes = Path()
    var regularExtremeNodes = Path()
    var rootExtremeNodes = Path()
    var completeExtremeNodes = Path()
    var edges = Path()
    var extremeEdges = Path()
    var edgeCount = 0

    func include(_ rect: CGRect) {
        bounds = bounds.isNull ? rect : bounds.union(rect)
    }
}

private struct MindmapDenseTile {
    let bounds: CGRect
    let regularNodes: Path
    let rootNodes: Path
    let completeNodes: Path
    let regularExtremeNodes: Path
    let rootExtremeNodes: Path
    let completeExtremeNodes: Path
    let edges: Path
    let extremeEdges: Path
    let edgeCount: Int
}

private struct MindmapRetainedDenseScene {
    let tiles: [MindmapDenseTile]

    static let empty = Self(tiles: [])
}

private enum MindmapDenseSceneBuilder {
    static let tileSize: CGFloat = 2_048

    static func make(
        layout: MindmapCoreSceneLayout,
        topics: [String: MindmapTopic],
        connectorKind: MindmapConnectorKindDto,
        structure: MindmapGraphStructureDto
    ) -> MindmapRetainedDenseScene {
        var tiles: [MindmapDenseTileKey: MindmapDenseTileBuilder] = [:]
        tiles.reserveCapacity(min(layout.nodes.count, 512))
        func tileBuilder(for key: MindmapDenseTileKey) -> MindmapDenseTileBuilder {
            if let tile = tiles[key] { return tile }
            let tile = MindmapDenseTileBuilder()
            tiles[key] = tile
            return tile
        }
        for node in layout.nodes {
            guard let topic = topics[node.id] else { continue }
            let key = tileKey(node.rect.midX, node.rect.midY)
            let tile = tileBuilder(for: key)
            tile.include(node.rect)
            let normalPath = Path(
                roundedRect: node.rect,
                cornerRadius: max(0, min(4, node.rect.height / 2))
            )
            let extremePath = Path(node.rect)
            if topic.parentID == nil {
                tile.rootNodes.addPath(normalPath)
                tile.rootExtremeNodes.addPath(extremePath)
            } else if topic.isComplete {
                tile.completeNodes.addPath(normalPath)
                tile.completeExtremeNodes.addPath(extremePath)
            } else {
                tile.regularNodes.addPath(normalPath)
                tile.regularExtremeNodes.addPath(extremePath)
            }
        }
        for edge in layout.edges {
            let edgeBounds = CGRect(
                x: min(edge.start.x, edge.end.x),
                y: min(edge.start.y, edge.end.y),
                width: abs(edge.end.x - edge.start.x),
                height: abs(edge.end.y - edge.start.y)
            ).insetBy(dx: -1, dy: -1)
            let key = tileKey(edgeBounds.midX, edgeBounds.midY)
            let tile = tileBuilder(for: key)
            tile.include(edgeBounds)
            addEdge(edge, to: &tile.edges, extreme: false,
                    connectorKind: connectorKind, structure: structure)
            addEdge(edge, to: &tile.extremeEdges, extreme: true,
                    connectorKind: connectorKind, structure: structure)
            tile.edgeCount += 1
        }
        return MindmapRetainedDenseScene(tiles: tiles.values.map {
            MindmapDenseTile(
                bounds: $0.bounds,
                regularNodes: $0.regularNodes,
                rootNodes: $0.rootNodes,
                completeNodes: $0.completeNodes,
                regularExtremeNodes: $0.regularExtremeNodes,
                rootExtremeNodes: $0.rootExtremeNodes,
                completeExtremeNodes: $0.completeExtremeNodes,
                edges: $0.edges,
                extremeEdges: $0.extremeEdges,
                edgeCount: $0.edgeCount
            )
        })
    }

    private static func tileKey(_ x: CGFloat, _ y: CGFloat) -> MindmapDenseTileKey {
        MindmapDenseTileKey(
            column: Int(floor(x / tileSize)),
            row: Int(floor(y / tileSize))
        )
    }

    private static func addEdge(
        _ edge: MindmapCoreSceneEdge,
        to path: inout Path,
        extreme: Bool,
        connectorKind: MindmapConnectorKindDto,
        structure: MindmapGraphStructureDto
    ) {
        path.move(to: edge.start)
        switch connectorKind {
        case .straight, .elbow, .roundedElbow:
            path.addLine(to: edge.end)
        case .curved, .unknown:
            if extreme {
                path.addLine(to: edge.end)
            } else if structure == .orgChart {
                let midY = (edge.start.y + edge.end.y) / 2
                path.addCurve(
                    to: edge.end,
                    control1: CGPoint(x: edge.start.x, y: midY),
                    control2: CGPoint(x: edge.end.x, y: midY)
                )
            } else {
                let midX = (edge.start.x + edge.end.x) / 2
                path.addCurve(
                    to: edge.end,
                    control1: CGPoint(x: midX, y: edge.start.y),
                    control2: CGPoint(x: midX, y: edge.end.y)
                )
            }
        }
    }
}

@MainActor
struct MindmapInspectorProjection {
    var topicFormat = MindmapTopicFormatDraft()
    var topicMarkers: [MindmapMarkerChip] = []
    var priorityLevel = 0
    var taskProgressMarkerID = ""
    var topicIsComplete = false
    var noteDraft = ""
    var hyperlinkDraft = ""
    var imageSourceDraft = ""
    var attachmentTitleDraft = ""
    var attachmentHrefDraft = ""
    var relationshipTargetDraft = ""
    var boundaryRangeDraft = "(0,1)"
    var summaryRangeDraft = "(0,1)"
    var summaryTitleDraft = "概要"
}

@MainActor
struct MindmapDerivedProjection {
    let document: MindmapDocumentDto
    let sheetTitles: [String]
    let sheetIndex: Int
    let parsed: MindmapTreeParseResult
    let graphDraft: MindmapGraphDraft
    let collapsedIDs: Set<String>
    let layout: MindmapLayout
    let selectedID: String?
    let inspector: MindmapInspectorProjection

    func replacingDocument(_ document: MindmapDocumentDto) -> Self {
        Self(
            document: document,
            sheetTitles: sheetTitles,
            sheetIndex: sheetIndex,
            parsed: parsed,
            graphDraft: graphDraft,
            collapsedIDs: collapsedIDs,
            layout: layout,
            selectedID: selectedID,
            inspector: inspector
        )
    }
}

@MainActor
struct MindmapOutlineRow: Identifiable {
    let id: String
    let title: String
    let depth: Int
    let childCount: Int
    let isCollapsed: Bool
}

@MainActor
struct MindmapSnapshot {
    let contentJson: String
    let sheetIndex: Int
    let selection: String?
}

struct MindmapDocumentTab: Identifiable, Equatable {
    let path: String
    let title: String
    let isActive: Bool
    let isDirty: Bool
    let isReadOnly: Bool

    var id: String { path }

    init(
        path: String,
        title: String,
        isActive: Bool,
        isDirty: Bool = false,
        isReadOnly: Bool = false
    ) {
        self.path = path
        self.title = title
        self.isActive = isActive
        self.isDirty = isDirty
        self.isReadOnly = isReadOnly
    }
}

@MainActor
enum MindmapMoveDirection {
    case up
    case down
    case left
    case right
}

@MainActor
final class MindmapEditorModel: ObservableObject {
    private(set) var path: String
    private let openedAt = CFAbsoluteTimeGetCurrent()
    private var didLogReady = false
    private var perfInteraction: String?
    @Published private(set) var document: MindmapDocumentDto
    @Published private(set) var topics: [String: MindmapTopic] = [:]
    @Published private(set) var rootID: String?
    @Published private(set) var sheetTitles: [String] = []
    @Published private(set) var sheetIndex = 0
    @Published private(set) var relationshipCount = 0
    @Published private(set) var boundaryCount = 0
    @Published private(set) var summaryCount = 0
    @Published private(set) var relationships: [MindmapRelationshipVisual] = []
    @Published private(set) var boundaries: [MindmapBoundaryVisual] = []
    @Published private(set) var summaries: [MindmapSummaryVisual] = []
    @Published private(set) var layout = MindmapCoreSceneLayout.empty
    @Published private(set) var sceneFailure: String?
    private var projectedTree: MindmapTreeParseResult?
    @Published private(set) var renderedGraphDraft = MindmapGraphDraft()
    @Published var selectedID: String?
    @Published private(set) var collapsedIDs: Set<String> = []
    @Published var titleDraft = ""
    @Published private(set) var inlineEditSession = MindmapInlineEditSession()
    @Published var textInputFocused = false
    @Published var showSidebar = true
    @Published var zenMode = false
    @Published var searchFocusRequest = 0
    @Published var zoom: CGFloat = 0.82
    @Published var pan = CGSize.zero
    @Published var status = "正在加载…"
    @Published var errorMessage: String?
    @Published var isWorking = false
    @Published var searchText = ""
    @Published var documentTabs: [MindmapDocumentTab] = []
    @Published var graphDraft = MindmapGraphDraft()
    @Published var topicFormat = MindmapTopicFormatDraft()
    @Published var topicMarkers: [MindmapMarkerChip] = []
    @Published var priorityLevel = 0
    @Published var taskProgressMarkerID = ""
    @Published var topicIsComplete = false
    @Published var noteDraft = ""
    @Published var hyperlinkDraft = ""
    @Published var imageSourceDraft = ""
    @Published var attachmentTitleDraft = ""
    @Published var attachmentHrefDraft = ""
    @Published var relationshipTargetDraft = ""
    @Published var boundaryRangeDraft = "(0,1)"
    @Published var summaryRangeDraft = "(0,1)"
    @Published var summaryTitleDraft = "概要"
    @Published var dateDraft = MindmapDateDraft()
    @Published var externalChangeDetected = false
    @Published private(set) var externalChange: KiteDocumentExternalChangeState?
    @Published var exportProgress: Double?
    @Published private(set) var isReadOnly = false
    @Published private(set) var documentDirty = false
    @Published private(set) var canSaveAs = true

    private var viewportSize = CGSize(width: 1_000, height: 700)
    private var layoutRevision = 0
    private var viewportCacheKey: MindmapViewportCacheKey?
    private var visibleNodeIndexBuffer: [Int] = []
    private var visibleEdgeIndexBuffer: [Int] = []
    private var visibleRelationshipIndexBuffer: [Int] = []
    private var visibleBoundaryIndexBuffer: [Int] = []
    private var visibleSummaryIndexBuffer: [Int] = []
    private var overlayIndexCache: (revision: Int, index: MindmapRetainedOverlayIndex)?
    private var denseSceneCache: (revision: Int, scene: MindmapRetainedDenseScene)?
    private var outlineRevision = 0
    private var outlineRowsCache: (revision: Int, query: String, rows: [MindmapOutlineRow])?
    private var outlineSearchCache: (revision: Int, titles: [String: String], ids: [String: String])?
    private var projectionCache: [(key: String, projection: MindmapDerivedProjection, weight: Int)] = []
    private var projectionCacheWeight = 0
    private static let projectionCacheEntryLimit = 4
    private static let projectionCacheWeightLimit = 24 * 1024 * 1024
    private var didFit = false
    private var copiedTopicJSON: String?
    private var undoStack: [MindmapSnapshot] = []
    private var redoStack: [MindmapSnapshot] = []
    private var lastSavedContentJson: String
    private var topicFormatBaseline = MindmapTopicFormatDraft()
    private var zoomAnimationTask: Task<Void, Never>?
    private var zoomTargetZoom: CGFloat?
    private var zoomTargetPan: CGSize?
    private let recoveryStore: MindmapRecoveryStore
    private let autosavesHistory: Bool
    private let capability: KiteCapabilityClient
    private var documentSession: KiteDocumentSession?

    var documentID: String? { documentSession?.descriptor.documentID }

    convenience init(path: String, recoveryStore: MindmapRecoveryStore = MindmapRecoveryStore()) throws {
        try self.init(path: path, capability: KiteCapabilityClient(core: KiteCore()),
                      recoveryStore: recoveryStore, autosavesHistory: false)
    }

    init(path: String, capability: KiteCapabilityClient,
         recoveryStore: MindmapRecoveryStore = MindmapRecoveryStore(), autosavesHistory: Bool = true) throws {
        let normalizedPath = MindmapPathIdentity.canonicalPath(path)
        guard case .opened(let session) = try capability.openDocument(
            path: normalizedPath, mode: "edit", includeContent: true
        ) else {
            throw KiteCapabilityClientError.operationFailed("Mindmap Provider 未返回文档会话。")
        }
        let openedDocument: MindmapDocumentDto
        let initialParsed: MindmapTreeParseResult
        do {
            let payload = try Self.documentPayload(session)
            initialParsed = try MindmapTreeCanonicalizer.parse(
                contentJSON: payload.contentJson,
                sheetIndex: 0,
                clampSheetIndex: true
            )
            openedDocument = MindmapDocumentDto(
                path: payload.path,
                contentJson: payload.contentJson,
                sourceSha256: payload.sourceSha256,
                sheetCount: UInt32(clamping: initialParsed.sheetCount),
                entryCount: payload.entryCount
            )
        } catch {
            try? capability.closeDocument(session, discardDirty: false)
            throw error
        }
        self.path = openedDocument.path
        self.document = openedDocument
        self.lastSavedContentJson = openedDocument.contentJson
        self.recoveryStore = recoveryStore
        self.autosavesHistory = autosavesHistory
        self.capability = capability
        self.documentSession = session
        applyDocumentState(session)
        rebuildFromDocument(initial: true, preparsedTree: initialParsed)
        refreshRecoverySnapshot()
        if sceneFailure == nil { status = "Rust Core 已读取 \(topics.count) 个主题" }
    }

    private struct MindmapDocumentPayload {
        let path: String
        let contentJson: String
        let sourceSha256: String
        let entryCount: UInt32
    }

    private static func documentPayload(_ session: KiteDocumentSession) throws -> MindmapDocumentPayload {
        guard let path = session.descriptor.path,
              let content = session.content, content.kind == "mindmap", !content.truncated,
              let json = content.contentJSON, let entryCount = content.entryCount else {
            throw KiteCapabilityClientError.invalidResponse("Mindmap 会话缺少工作副本内容。")
        }
        return MindmapDocumentPayload(
            path: path,
            contentJson: json,
            sourceSha256: session.state.baselineDiskSHA256,
            entryCount: entryCount
        )
    }

    private static func projectDocument(
        _ session: KiteDocumentSession,
        knownContent: String? = nil,
        knownSheetCount: Int? = nil
    ) throws -> MindmapDocumentDto {
        let payload = try documentPayload(session)
        let sheetCount: Int
        if let knownSheetCount, knownContent == payload.contentJson {
            sheetCount = knownSheetCount
        } else {
            sheetCount = MindmapTreeCanonicalizer.sheetTitles(contentJSON: payload.contentJson).count
        }
        return MindmapDocumentDto(
            path: payload.path, contentJson: payload.contentJson,
            sourceSha256: payload.sourceSha256,
            sheetCount: UInt32(clamping: sheetCount),
            entryCount: payload.entryCount
        )
    }
    var selectedTopic: MindmapTopic? {
        selectedID.flatMap { topics[$0] }
    }

    var editingID: String? { inlineEditSession.editingID }
    var inlineTitle: String {
        get { inlineEditSession.draft }
        set { inlineEditSession.updateDraft(newValue) }
    }

    var documentName: String {
        URL(fileURLWithPath: path).lastPathComponent
    }

    var exportSnapshot: MindmapExportSnapshot {
        let exportNodes = layout.order.compactMap { id -> MindmapExportNode? in
            guard let node = layout.nodeMap[id], let topic = topics[id] else { return nil }
            let isRoot = topic.parentID == nil
            let fill = topic.style.fillColorHex
                ?? (isRoot ? "#1B1D20" : "#FBFAF2")
            let border = topic.style.borderColorHex
                ?? (isRoot ? "#111111" : "#AEB2AC")
            let text = topic.style.textColorHex
                ?? (isRoot ? "#FFFFFF" : "#1F201E")
            var contentBadges: [String] = []
            if topic.imageSource != nil { contentBadges.append("IMG") }
            if topic.attachmentCount > 0 { contentBadges.append("ATT") }
            if topic.note != nil { contentBadges.append("NOTE") }
            if topic.hyperlink != nil { contentBadges.append("LINK") }
            if topic.summaryCount > 0 { contentBadges.append("SUM") }
            return MindmapExportNode(
                id: id,
                title: topic.title,
                rect: node.rect,
                fillHex: fill,
                borderHex: border,
                textHex: text,
                accentHex: topic.style.accentHex,
                fontFamily: topic.style.fontFamily,
                fontSize: max(9, min(22, CGFloat(topic.style.fontSize) * 0.86)),
                fontWeight: topic.style.fontWeight,
                italic: topic.style.italic,
                underline: topic.style.underline,
                strike: topic.style.strike,
                alignment: topic.style.alignment,
                borderWidth: CGFloat(topic.style.borderWidth),
                cornerRadius: CGFloat(topic.style.cornerRadius ?? 3),
                isRoot: isRoot,
                isComplete: topic.isComplete,
                markerLabels: topic.markers.map(\.label),
                contentBadges: contentBadges
            )
        }
        let connector: MindmapExportConnector
        switch renderedGraphDraft.connectorKind {
        case .straight: connector = .straight
        case .elbow: connector = .elbow
        case .roundedElbow: connector = .roundedElbow
        case .curved, .unknown: connector = .curved
        }
        return MindmapExportSnapshot(
            documentTitle: documentName,
            sheetTitle: sheetTitles.indices.contains(sheetIndex) ? sheetTitles[sheetIndex] : "Sheet",
            nodes: exportNodes,
            order: layout.order,
            bounds: layout.bounds,
            connector: connector,
            connectorRadius: CGFloat(renderedGraphDraft.cornerRadius),
            connectorColorHex: renderedGraphDraft.connectorColor,
            connectorWidth: Self.measurement(renderedGraphDraft.connectorWidth) ?? 1.25,
            connectorPattern: MindmapExportStrokePattern.from(renderedGraphDraft.connectorPattern),
            edgeAnchors: layout.edgesByChildID.mapValues {
                MindmapExportEdgeAnchors(start: $0.start, end: $0.end, vertical: renderedGraphDraft.structure == .orgChart)
            }
        )
    }

    private static func measurement(_ value: String?) -> CGFloat? {
        guard let value else { return nil }
        let numeric = value.trimmingCharacters(in: .whitespacesAndNewlines)
            .prefix(while: { $0.isNumber || $0 == "." })
        guard let parsed = Double(numeric), parsed.isFinite else { return nil }
        return CGFloat(parsed)
    }

    var connectorLineWidth: CGFloat { Self.measurement(renderedGraphDraft.connectorWidth) ?? 1.25 }
    var relationshipStrokeWidth: CGFloat { 1.5 }

    var canUndo: Bool { !inlineEditSession.isEditing && !undoStack.isEmpty }
    var hasUnsavedChanges: Bool {
        inlineEditSession.isEditing
            || documentDirty
            || document.contentJson != lastSavedContentJson
    }
    var canRedo: Bool { !inlineEditSession.isEditing && !redoStack.isEmpty }
    var undoDepth: Int { undoStack.count }
    var redoDepth: Int { redoStack.count }
    var canEditTopicTree: Bool { !isReadOnly }

    var outlineRows: [MindmapOutlineRow] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        if let cached = outlineRowsCache,
           cached.revision == outlineRevision,
           cached.query == query {
            return cached.rows
        }
        guard let rootID else { return [] }
        let lowerQuery = query.localizedLowercase
        let search = lowerQuery.isEmpty ? nil : outlineSearchKeys()
        var rows: [MindmapOutlineRow] = []

        func appendTree(from startID: String) {
            var stack: [(id: String, depth: Int)] = [(startID, 0)]
            while let (id, depth) = stack.popLast() {
                guard rows.count < 40 || query.isEmpty else { return }
                guard let topic = topics[id] else { continue }
                let matches = query.isEmpty
                    || search?.titles[id]?.contains(lowerQuery) == true
                    || search?.ids[id]?.contains(lowerQuery) == true
                if matches {
                    rows.append(
                        MindmapOutlineRow(
                            id: id,
                            title: topic.title,
                            depth: depth,
                            childCount: topic.childIDs.count,
                            isCollapsed: collapsedIDs.contains(id)
                        )
                    )
                }
                guard query.isEmpty || !collapsedIDs.contains(id) else { continue }
                if !query.isEmpty && rows.count >= 40 { return }
                for childID in topic.childIDs.reversed() {
                    stack.append((childID, depth + 1))
                }
            }
        }

        appendTree(from: rootID)
        for detachedRoot in projectedTree?.detachedRootIDs ?? [] where query.isEmpty || rows.count < 40 {
            appendTree(from: detachedRoot)
        }
        outlineRowsCache = (outlineRevision, query, rows)
        return rows
    }

    private func outlineSearchKeys() -> (titles: [String: String], ids: [String: String]) {
        if let cached = outlineSearchCache, cached.revision == outlineRevision {
            return (cached.titles, cached.ids)
        }
        var titles: [String: String] = [:]
        var ids: [String: String] = [:]
        titles.reserveCapacity(topics.count)
        ids.reserveCapacity(topics.count)
        for (id, topic) in topics {
            titles[id] = topic.title.localizedLowercase
            ids[id] = id.localizedLowercase
        }
        let cache = (revision: outlineRevision, titles: titles, ids: ids)
        outlineSearchCache = cache
        return (titles, ids)
    }
    func noteInteraction(_ interaction: String) {
        perfInteraction = interaction
    }

    private func retainedOverlayIndex() -> MindmapRetainedOverlayIndex {
        if let cached = overlayIndexCache, cached.revision == layoutRevision {
            return cached.index
        }
        let padding: CGFloat = 256
        var relationships: [MindmapOverlayBounds] = []
        relationships.reserveCapacity(self.relationships.count)
        for (index, relationship) in self.relationships.enumerated() {
            guard let start = layout.nodeMap[relationship.end1ID],
                  let end = layout.nodeMap[relationship.end2ID] else { continue }
            let curve = relationshipCurveGeometry(start: start, end: end)
            let minX = min(start.rect.midX, end.rect.midX, curve.control.x) - padding
            let maxX = max(start.rect.midX, end.rect.midX, curve.control.x) + padding
            let minY = min(start.rect.midY, end.rect.midY, curve.control.y) - padding
            let maxY = max(start.rect.midY, end.rect.midY, curve.control.y) + padding
            relationships.append(
                MindmapOverlayBounds(
                    index: index, minX: minX, maxX: maxX, minY: minY, maxY: maxY
                )
            )
        }
        relationships.sort { $0.minY < $1.minY }
        var boundaries: [MindmapOverlayBounds] = []
        boundaries.reserveCapacity(self.boundaries.count)
        for (index, boundary) in self.boundaries.enumerated() {
            guard let node = layout.nodeMap[boundary.ownerID] else { continue }
            let rect = node.rect.insetBy(dx: -12 - padding, dy: -10 - padding)
            boundaries.append(
                MindmapOverlayBounds(
                    index: index, minX: rect.minX, maxX: rect.maxX,
                    minY: rect.minY, maxY: rect.maxY
                )
            )
        }
        boundaries.sort { $0.minY < $1.minY }
        var summaries: [MindmapOverlayBounds] = []
        summaries.reserveCapacity(self.summaries.count)
        for (index, summary) in self.summaries.enumerated() {
            guard let node = layout.nodeMap[summary.ownerID] else { continue }
            let rect = CGRect(
                x: node.rect.minX - 16 - padding,
                y: node.rect.maxY + 4 - padding,
                width: 32 + padding * 2,
                height: 18 + padding * 2
            )
            summaries.append(
                MindmapOverlayBounds(
                    index: index, minX: rect.minX, maxX: rect.maxX,
                    minY: rect.minY, maxY: rect.maxY
                )
            )
        }
        summaries.sort { $0.minY < $1.minY }
        let index = MindmapRetainedOverlayIndex(
            relationships: relationships,
            relationshipMaxHeight: relationships.map { $0.maxY - $0.minY }.max() ?? 0,
            boundaries: boundaries,
            boundaryMaxHeight: boundaries.map { $0.maxY - $0.minY }.max() ?? 0,
            summaries: summaries,
            summaryMaxHeight: summaries.map { $0.maxY - $0.minY }.max() ?? 0
        )
        overlayIndexCache = (layoutRevision, index)
        return index
    }

    private func collectVisibleOverlays(
        _ bounds: [MindmapOverlayBounds],
        maxHeight: CGFloat,
        viewport: CGRect,
        into output: inout [Int]
    ) {
        output.removeAll(keepingCapacity: true)
        guard !bounds.isEmpty else { return }
        let firstTop = viewport.minY - maxHeight
        var low = 0
        var high = bounds.count
        while low < high {
            let middle = (low + high) / 2
            if bounds[middle].minY < firstTop {
                low = middle + 1
            } else {
                high = middle
            }
        }
        output.reserveCapacity(min(bounds.count - low, 512))
        for offset in low..<bounds.count {
            let entry = bounds[offset]
            if entry.minY > viewport.maxY { break }
            if entry.maxX >= viewport.minX && entry.minX <= viewport.maxX
                && entry.maxY >= viewport.minY {
                output.append(entry.index)
            }
        }
        output.sort()
    }

    fileprivate func retainedDenseScene() -> MindmapRetainedDenseScene {
        if let cached = denseSceneCache, cached.revision == layoutRevision {
            return cached.scene
        }
        let scene = MindmapDenseSceneBuilder.make(
            layout: layout,
            topics: topics,
            connectorKind: renderedGraphDraft.connectorKind,
            structure: renderedGraphDraft.structure
        )
        denseSceneCache = (layoutRevision, scene)
        return scene
    }

    fileprivate func visibleViewportSelection(
        canvasSize: CGSize,
        overscan: CGFloat = 80
    ) -> MindmapViewportSelection {
        let strokeOverscan = max(2, connectorLineWidth * 3) / max(0.01, zoom)
        let key = MindmapViewportCacheKey(
            layoutRevision: layoutRevision,
            canvasWidth: canvasSize.width,
            canvasHeight: canvasSize.height,
            panWidth: pan.width,
            panHeight: pan.height,
            zoom: zoom,
            strokeOverscan: strokeOverscan
        )
        if viewportCacheKey == key {
            return MindmapViewportSelection(
                nodeIndices: visibleNodeIndexBuffer,
                edgeIndices: visibleEdgeIndexBuffer,
                relationshipIndices: visibleRelationshipIndexBuffer,
                boundaryIndices: visibleBoundaryIndexBuffer,
                summaryIndices: visibleSummaryIndexBuffer
            )
        }

        layout.visibleNodeIndices(
            canvasSize: canvasSize,
            pan: pan,
            zoom: zoom,
            overscan: overscan,
            into: &visibleNodeIndexBuffer
        )
        layout.visibleEdgeIndices(
            canvasSize: canvasSize,
            pan: pan,
            zoom: zoom,
            overscan: overscan,
            strokeOverscan: strokeOverscan,
            into: &visibleEdgeIndexBuffer
        )
        let scale = max(0.01, zoom)
        let originX = canvasSize.width / 2 + pan.width
        let originY = canvasSize.height / 2 + pan.height
        let worldViewport = CGRect(
            x: (-overscan - originX) / scale,
            y: (-overscan - originY) / scale,
            width: (canvasSize.width + overscan * 2) / scale,
            height: (canvasSize.height + overscan * 2) / scale
        )
        let overlays = retainedOverlayIndex()
        collectVisibleOverlays(
            overlays.relationships,
            maxHeight: overlays.relationshipMaxHeight,
            viewport: worldViewport,
            into: &visibleRelationshipIndexBuffer
        )
        collectVisibleOverlays(
            overlays.boundaries,
            maxHeight: overlays.boundaryMaxHeight,
            viewport: worldViewport,
            into: &visibleBoundaryIndexBuffer
        )
        collectVisibleOverlays(
            overlays.summaries,
            maxHeight: overlays.summaryMaxHeight,
            viewport: worldViewport,
            into: &visibleSummaryIndexBuffer
        )
        viewportCacheKey = key
        return MindmapViewportSelection(
            nodeIndices: visibleNodeIndexBuffer,
            edgeIndices: visibleEdgeIndexBuffer,
            relationshipIndices: visibleRelationshipIndexBuffer,
            boundaryIndices: visibleBoundaryIndexBuffer,
            summaryIndices: visibleSummaryIndexBuffer
        )
    }

    func visibleNodeIDs(canvasSize: CGSize, overscan: CGFloat = 80) -> Set<String> {
        let selection = visibleViewportSelection(canvasSize: canvasSize, overscan: overscan)
        return Set(selection.nodeIndices.map { layout.nodes[$0].id })
    }

    private func installLayout(_ nextLayout: MindmapCoreSceneLayout) {
        cancelZoomAnimation()
        layout = nextLayout
        layoutRevision &+= 1
        outlineRevision &+= 1
        outlineRowsCache = nil
        outlineSearchCache = nil
        viewportCacheKey = nil
        visibleNodeIndexBuffer.removeAll(keepingCapacity: true)
        visibleEdgeIndexBuffer.removeAll(keepingCapacity: true)
        visibleRelationshipIndexBuffer.removeAll(keepingCapacity: true)
        visibleBoundaryIndexBuffer.removeAll(keepingCapacity: true)
        visibleSummaryIndexBuffer.removeAll(keepingCapacity: true)
        overlayIndexCache = nil
        denseSceneCache = nil
    }

    func edgeIntersectsViewport(
        _ parent: MindmapNodeLayout,
        _ child: MindmapNodeLayout,
        canvasSize: CGSize
    ) -> Bool {
        let scale = max(0.01, zoom)
        let parentRect = screenRect(parent.rect, canvasSize: canvasSize, scale: scale)
        let childRect = screenRect(child.rect, canvasSize: canvasSize, scale: scale)
        let union = parentRect.union(childRect).insetBy(dx: -connectorLineWidth * 3, dy: -connectorLineWidth * 3)
        return union.intersects(CGRect(origin: .zero, size: canvasSize).insetBy(dx: -80, dy: -80))
    }

    func rectIntersectsViewport(
        _ rect: CGRect,
        canvasSize: CGSize,
        worldOverscan: CGFloat = 0
    ) -> Bool {
        guard canvasSize.width > 0, canvasSize.height > 0 else { return false }
        let scale = max(0.01, zoom)
        let screen = screenRect(rect, canvasSize: canvasSize, scale: scale)
        let overscan = max(0, worldOverscan * scale)
        return screen.insetBy(dx: -overscan, dy: -overscan)
            .intersects(CGRect(origin: .zero, size: canvasSize))
    }

    func relationshipCurveIntersectsViewport(
        _ start: MindmapNodeLayout,
        _ end: MindmapNodeLayout,
        canvasSize: CGSize
    ) -> Bool {
        guard canvasSize.width > 0, canvasSize.height > 0 else { return false }
        let scale = max(0.01, zoom)
        let curve = relationshipCurveGeometry(start: start, end: end)
        let screenStart = screenPoint(curve.start, canvasSize: canvasSize, scale: scale)
        let screenControl = screenPoint(curve.control, canvasSize: canvasSize, scale: scale)
        let screenEnd = screenPoint(curve.end, canvasSize: canvasSize, scale: scale)
        let strokeOverscan = max(2, relationshipStrokeWidth * scale * 3)
        return MindmapViewportCulling.quadraticCurveIntersectsViewport(
            start: screenStart,
            control: screenControl,
            end: screenEnd,
            viewport: CGRect(origin: .zero, size: canvasSize),
            strokeOverscan: strokeOverscan
        )
    }

    func relationshipCurveGeometry(
        start: MindmapNodeLayout,
        end: MindmapNodeLayout
    ) -> (start: CGPoint, control: CGPoint, end: CGPoint) {
        let startPoint = CGPoint(x: start.rect.midX, y: start.rect.midY)
        let endPoint = CGPoint(x: end.rect.midX, y: end.rect.midY)
        let control = CGPoint(
            x: (startPoint.x + endPoint.x) / 2,
            y: min(startPoint.y, endPoint.y) - 58
        )
        return (startPoint, control, endPoint)
    }

    private func screenPoint(_ point: CGPoint, canvasSize: CGSize, scale: CGFloat) -> CGPoint {
        MindmapViewportCulling.screenPoint(
            point,
            canvasSize: canvasSize,
            pan: pan,
            zoom: scale
        )
    }

    private func screenRect(_ rect: CGRect, canvasSize: CGSize, scale: CGFloat) -> CGRect {
        let origin = screenPoint(rect.origin, canvasSize: canvasSize, scale: scale)
        return CGRect(
            x: origin.x,
            y: origin.y,
            width: rect.width * scale,
            height: rect.height * scale
        )
    }

    func logCanvasFrame(
        startedAt: CFAbsoluteTime,
        canvasSize: CGSize,
        renderedNodes: Int,
        renderedEdges: Int
    ) {
        guard ProcessInfo.processInfo.environment["KITE_MINDMAP_PERF_TRACE"] != nil else { return }
        if !didLogReady, !layout.order.isEmpty {
            didLogReady = true
            emitPerfEvent([
                "event": "mindmap_ready",
                "open_to_interactive_ms": (CFAbsoluteTimeGetCurrent() - openedAt) * 1_000,
                "total_nodes": topics.count,
            ])
        }
        guard let interaction = perfInteraction else { return }
        perfInteraction = nil
        emitPerfEvent([
            "event": "mindmap_frame",
            "interaction": interaction,
            "total_ms": (CFAbsoluteTimeGetCurrent() - startedAt) * 1_000,
            "rendered_nodes": renderedNodes,
            "rendered_edges": renderedEdges,
            "unfolded_nodes": layout.order.count,
            "total_nodes": topics.count,
            "canvas_width": canvasSize.width,
            "canvas_height": canvasSize.height,
        ])
    }

    private func emitPerfEvent(_ event: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: event, options: [.sortedKeys]) else {
            return
        }
        FileHandle.standardError.write(data)
        FileHandle.standardError.write(Data([0x0A]))
    }

    func select(_ id: String?) {
        if inlineEditSession.requiresCommit(beforeSelecting: id), !commitInlineEdit() {
            return
        }
        publishSelection(id)
    }

    private func publishSelection(_ id: String?) {
        selectedID = id
        titleDraft = id.flatMap { topics[$0]?.title } ?? ""
        seedInspector(from: id.flatMap { topics[$0] })
    }

    func selectSheet(_ index: Int) {
        guard sheetTitles.indices.contains(index), index != sheetIndex else { return }
        guard !inlineEditSession.isEditing || commitInlineEdit() else { return }
        do {
            let projection = try derivedProjection(
                contentJSON: document.contentJson,
                requestedSheetIndex: index,
                collapsedIDs: [],
                document: document,
                initial: true,
                previousIDs: [],
                selectionRule: .specific("")
            )
            applyProjection(projection, initial: true)
            status = "已切换到 \(projection.sheetTitles[projection.sheetIndex])"
        } catch {
            errorMessage = error.localizedDescription
            status = "sheet 切换失败，保留当前视图"
        }
    }

    func beginEditingSelected() {
        guard let id = selectedID else { return }
        beginEditing(id)
    }

    func beginEditing(_ id: String) {
        guard let topic = topics[id] else { return }
        guard !isReadOnly else {
            errorMessage = "该文档当前为只读，不能编辑。"
            return
        }
        if inlineEditSession.requiresCommit(beforeSelecting: id), !commitInlineEdit() {
            return
        }
        select(id)
        guard canEditTopicTree else {
            errorMessage = "Core 主题树编辑命令目前只支持第一个 sheet；当前 sheet 可查看和编辑格式，但不能增删改名。"
            return
        }
        inlineEditSession.begin(id: id, title: topic.title)
    }

    @discardableResult
    func commitInlineEdit() -> Bool {
        guard let id = inlineEditSession.editingID else { return true }
        let title = inlineEditSession.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else {
            errorMessage = "主题标题不能为空"
            status = "标题未保存，编辑器保持打开"
            return false
        }
        if title == topics[id]?.title {
            inlineEditSession.finish(committed: true)
            return true
        }
        guard rename(topicID: id, title: title) else {
            status = "标题未保存，编辑器保持打开"
            return false
        }
        inlineEditSession.finish(committed: true)
        return true
    }

    func cancelInlineEdit() {
        inlineEditSession.cancel()
        titleDraft = selectedID.flatMap { topics[$0]?.title } ?? ""
    }

    @discardableResult
    func rename(topicID: String, title: String) -> Bool {
        let normalized = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return false }
        return performEdit(.rename(topicId: topicID, title: normalized), selecting: .keep(topicID))
    }

    private func historySnapshot(on index: Int? = nil) -> MindmapSnapshot {
        let index = index ?? sheetIndex
        return MindmapSnapshot(
            contentJson: document.contentJson,
            sheetIndex: index,
            selection: index == sheetIndex ? selectedID : nil
        )
    }

    func undo() {
        guard canUndo, let snapshot = undoStack.popLast() else { return }
        let current = historySnapshot(on: snapshot.sheetIndex)
        if restore(snapshot) {
            redoStack.append(current)
        } else {
            undoStack.append(snapshot)
        }
    }

    func redo() {
        guard canRedo, let snapshot = redoStack.popLast() else { return }
        let current = historySnapshot(on: snapshot.sheetIndex)
        if restore(snapshot) {
            undoStack.append(current)
        } else {
            redoStack.append(snapshot)
        }
    }

    func moveSelection(_ direction: MindmapMoveDirection) {
        guard let selectedID, let topic = topics[selectedID] else { return }
        switch direction {
        case .left:
            select(topic.parentID)
        case .right:
            if !collapsedIDs.contains(selectedID),
               let child = topic.childIDs.first(where: { topics[$0] != nil }) {
                select(child)
            } else {
                selectAdjacentSibling(selectedID, offset: 1)
            }
        case .up:
            selectAdjacentSibling(selectedID, offset: -1)
        case .down:
            selectAdjacentSibling(selectedID, offset: 1)
        }
    }

    func renameSelected() {
        guard let id = selectedID, let topic = topics[id] else { return }
        let title = titleDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, title != topic.title else { return }
        performEdit(.rename(topicId: id, title: title), selecting: .keep(id))
    }

    func addChild() {
        guard let parentID = selectedID ?? rootID else { return }
        performEdit(.addChild(parentId: parentID, title: "新主题"), selecting: .newest)
    }

    func addSibling() {
        guard let topicID = selectedID ?? rootID else { return }
        performEdit(.addSibling(topicId: topicID, title: "新主题"), selecting: .newest)
    }

    func addSiblingBefore() {
        guard let topicID = selectedID ?? rootID else { return }
        performEdit(
            .insertSiblingBefore(topicId: topicID, title: "新主题"),
            selecting: .newest
        )
    }

    func addParent() {
        guard let topicID = selectedID ?? rootID else { return }
        performEdit(.newParent(topicId: topicID, title: "新父主题"), selecting: .newest)
    }

    func moveSelectedUp() {
        guard let topicID = selectedID else { return }
        performEdit(.moveUp(topicId: topicID), selecting: .keep(topicID))
    }

    func moveSelectedDown() {
        guard let topicID = selectedID else { return }
        performEdit(.moveDown(topicId: topicID), selecting: .keep(topicID))
    }

    func copySelected() {
        guard let topicID = selectedID,
              let json = MindmapTopicClipboard.topicJSON(
                  contentJSON: document.contentJson,
                  sheetIndex: sheetIndex,
                  topicID: topicID
              ) else {
            return
        }
        copiedTopicJSON = json
        status = "已复制主题及其子级"
    }

    func cutSelected() {
        guard selectedID != nil else { return }
        copySelected()
        guard copiedTopicJSON != nil else { return }
        deleteSelected()
    }

    func pasteCopiedTopic() {
        guard let topicJSON = copiedTopicJSON,
              let parentID = selectedID ?? rootID else { return }
        performEdit(
            .paste(parentId: parentID, topicJson: topicJSON),
            selecting: .newest
        )
    }

    func pasteTextAsTopic() {
        guard let value = NSPasteboard.general.string(forType: .string),
              !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let parentID = selectedID ?? rootID else {
            return
        }
        performEdit(.addChild(parentId: parentID, title: value), selecting: .newest)
    }

    func requestSearchFocus() {
        searchFocusRequest &+= 1
    }

    func toggleSidebar() {
        showSidebar.toggle()
    }

    func applyDocumentStyle() {
        guard let structure = graphDraft.structure.supportedStructure,
              let connectorKind = graphDraft.connectorKind.supportedConnector else {
            errorMessage = "当前文档的图结构或连线样式未知，Kite 不会覆盖原值"
            return
        }
        performDocumentOperation(.graphStyle(MindmapDocumentStylePatchDto(
            structure: structure,
            connectorKind: connectorKind,
            connectorCornerRadius: UInt16(max(0, min(256, graphDraft.cornerRadius))),
            connectorWidth: graphDraft.connectorWidth,
            connectorColor: graphDraft.connectorColor,
            connectorPattern: graphDraft.connectorPattern
        )), status: "已更新图结构与连线", fitAfter: true)
    }

    @discardableResult
    func applyPriority(_ level: Int) -> Bool {
        guard let topicID = selectedID else { return false }
        return performDocumentOperation(.priority(topic: topicID, level: UInt8(clamping: level)),
            status: level == 0 ? "已清除优先级" : "已设置优先级 P\(level)")
    }

    func applyTaskProgress() {
        guard let topicID = selectedID else { return }
        performDocumentOperation(.taskProgress(topic: topicID, marker: taskProgressMarkerID), status: "已更新任务进度")
    }

    func addMarker(_ markerID: String) {
        guard let topicID = selectedID else { return }
        performDocumentOperation(.addMarker(topic: topicID, marker: markerID), status: "已添加标记 \(markerID)")
    }

    func removeMarker(_ markerID: String) {
        guard let topicID = selectedID else { return }
        performDocumentOperation(.removeMarker(topic: topicID, marker: markerID), status: "已移除标记 \(markerID)")
    }

    func setTodoCompletion(_ completed: Bool) {
        guard completed != topicIsComplete else { return }
        toggleTodo()
    }

    func toggleTodo() {
        guard let topicID = selectedID else { return }
        if taskProgressMarkerID.isEmpty {
            taskProgressMarkerID = topicIsComplete ? "task-start" : "task-done"
            applyTaskProgress()
            return
        }
        performDocumentOperation(.todo(topic: topicID), status: topicIsComplete ? "已恢复为未完成" : "已标记完成")
    }

    func insertDate() {
        guard let topicID = selectedID else { return }
        let calendar = Calendar.current
        let components = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: dateDraft.date)
        guard let year = components.year,
              let month = components.month,
              let day = components.day else { return }
        let date = String(format: "%04d-%02d-%02d", year, month, day)
        let time = String(
            format: "%02d:%02d:%02d",
            components.hour ?? 0,
            components.minute ?? 0,
            components.second ?? 0
        )
        let systemPattern = Self.systemDatePattern()
        let request = MindmapDateRequestDto(
            date: date,
            time: dateDraft.precision == .dateOnly ? nil : time,
            style: dateDraft.style,
            precision: dateDraft.precision,
            target: dateDraft.target,
            placement: dateDraft.placement,
            kind: dateDraft.kind,
            systemDateOrder: systemPattern?.0,
            systemDateSeparator: systemPattern?.1
        )
        performDocumentOperation(.date(topic: topicID, request: request), status: "已插入日期")
    }

    var hasUnappliedTopicFormat: Bool {
        topicFormat != topicFormatBaseline
    }

    /// Returns the rendered style for a topic, overlaying the selected topic's
    /// Inspector draft so formatting changes preview live before they are saved.
    func previewTopicStyle(for topic: MindmapTopic) -> MindmapTopicVisualStyle {
        guard topic.id == selectedID, hasUnappliedTopicFormat else { return topic.style }
        var style = topic.style
        let fontFamily = topicFormat.fontFamily.trimmingCharacters(in: .whitespacesAndNewlines)
        style.fontFamily = fontFamily.isEmpty ? nil : fontFamily
        style.fontSize = topicFormat.fontSize
        style.fontWeight = topicFormat.fontWeight
        style.italic = topicFormat.italic
        style.underline = topicFormat.underline
        style.strike = topicFormat.strike
        style.textColorHex = topicFormat.textColorHex
        style.fillColorHex = topicFormat.fillColorHex
        style.borderColorHex = topicFormat.borderColorHex
        style.borderWidth = topicFormat.borderWidth
        style.borderPattern = topicFormat.borderPattern
        style.cornerRadius = topicFormat.cornerRadius
        style.alignment = topicFormat.alignment
        style.lineHeight = topicFormat.lineHeight.isEmpty ? nil : topicFormat.lineHeight
        style.letterSpacing = topicFormat.letterSpacing.isEmpty ? nil : topicFormat.letterSpacing
        return style
    }

    func applyTopicFormat() {
        guard let topicID = selectedID else { return }
        let baseline = topicFormatBaseline
        let draft = topicFormat
        func changed(_ lhs: String, _ rhs: String) -> Bool {
            lhs.caseInsensitiveCompare(rhs) != .orderedSame
        }
        let fontFamily = draft.fontFamily.trimmingCharacters(in: .whitespacesAndNewlines)
        let style = MindmapTopicStyleDto(
            fontFamily: fontFamily == baseline.fontFamily
                ? nil
                : (fontFamily.isEmpty ? nil : fontFamily),
            fontSize: draft.fontSize == baseline.fontSize ? nil : draft.fontSize,
            fontWeight: draft.fontWeight == baseline.fontWeight ? nil : draft.fontWeight,
            italic: draft.italic == baseline.italic ? nil : draft.italic,
            underline: draft.underline == baseline.underline ? nil : draft.underline,
            strike: draft.strike == baseline.strike ? nil : draft.strike,
            textColor: changed(draft.textColorHex, baseline.textColorHex)
                ? draft.textColorHex
                : nil,
            alignment: draft.alignment == baseline.alignment ? nil : draft.alignment,
            lineHeight: draft.lineHeight == baseline.lineHeight
                ? nil
                : (draft.lineHeight.isEmpty ? nil : draft.lineHeight),
            letterSpacing: draft.letterSpacing == baseline.letterSpacing
                ? nil
                : (draft.letterSpacing.isEmpty ? nil : draft.letterSpacing),
            nodeFill: changed(draft.fillColorHex, baseline.fillColorHex)
                ? draft.fillColorHex
                : nil,
            borderColor: changed(draft.borderColorHex, baseline.borderColorHex)
                ? draft.borderColorHex
                : nil,
            borderWidth: draft.borderWidth == baseline.borderWidth ? nil : draft.borderWidth,
            borderPattern: draft.borderPattern == baseline.borderPattern
                ? nil
                : draft.borderPattern,
            cornerRadius: draft.cornerRadius == baseline.cornerRadius
                ? nil
                : UInt16(max(0, min(512, draft.cornerRadius)))
        )
        let hasChanges = [
            style.fontFamily != nil,
            style.fontSize != nil,
            style.fontWeight != nil,
            style.italic != nil,
            style.underline != nil,
            style.strike != nil,
            style.textColor != nil,
            style.alignment != nil,
            style.lineHeight != nil,
            style.letterSpacing != nil,
            style.nodeFill != nil,
            style.borderColor != nil,
            style.borderWidth != nil,
            style.borderPattern != nil,
            style.cornerRadius != nil,
        ].contains(true)
        guard hasChanges else {
            status = "没有需要应用的格式更改"
            return
        }
        performDocumentOperation(
            .topicStyle(topic: topicID, style: style),
            status: "已更新文字与节点格式"
        )
    }

    func toggleZenMode() {
        zenMode.toggle()
    }

    func zoomReset() {
        cancelZoomAnimation()
        zoom = 1
    }

    func centerRoot() {
        cancelZoomAnimation()
        guard let rootID, let root = layout.nodeMap[rootID] else { return }
        pan = CGSize(
            width: -viewportSize.width * 0.32,
            height: -root.rect.midY * zoom
        )
    }

    func toggleBranch() {
        guard let selectedID, topics[selectedID]?.hasChildren == true else { return }
        toggleCollapse(selectedID)
    }

    func expandAllDescendants() {
        guard !collapsedIDs.isEmpty, let selectedID else { return }
        var ids = Set<String>()
        func collect(_ id: String) {
            guard let topic = topics[id] else { return }
            ids.insert(id)
            for child in topic.childIDs {
                collect(child)
            }
        }
        collect(selectedID)
        rebuildLayout(collapsed: collapsedIDs.subtracting(ids))
    }

    func deleteSelected() {
        guard let id = selectedID, let topic = topics[id] else { return }
        guard let parentID = topic.parentID else {
            status = "根主题不能删除"
            return
        }
        performEdit(.delete(topicId: id), selecting: .specific(parentID))
    }

    func toggleCollapse(_ id: String) {
        guard let topic = topics[id], topic.hasChildren else { return }
        var collapsed = collapsedIDs
        if collapsed.remove(id) == nil { collapsed.insert(id) }
        rebuildLayout(collapsed: collapsed)
    }

    func expandSelected() {
        guard let id = selectedID else { return }
        rebuildLayout(collapsed: collapsedIDs.subtracting([id]))
    }

    func collapseSelected() {
        guard let id = selectedID, topics[id]?.hasChildren == true else { return }
        rebuildLayout(collapsed: collapsedIDs.union([id]))
    }

    static let minimumZoom: CGFloat = 0.04
    static let maximumZoom: CGFloat = 2.2
    private static let zoomAnimationDuration: TimeInterval = 0.14

    func cancelZoomAnimation() {
        zoomAnimationTask?.cancel()
        zoomAnimationTask = nil
        zoomTargetZoom = nil
        zoomTargetPan = nil
    }

    func zoom(
        by factor: CGFloat,
        around point: CGPoint? = nil,
        canvasSize: CGSize? = nil,
        animated: Bool = false
    ) {
        guard factor.isFinite, factor > 0 else { return }
        let baseZoom = animated ? (zoomTargetZoom ?? zoom) : zoom
        let basePan = animated ? (zoomTargetPan ?? pan) : pan
        guard baseZoom > 0 else { return }
        let nextZoom = max(Self.minimumZoom, min(Self.maximumZoom, baseZoom * factor))
        guard abs(nextZoom - baseZoom) > 0.0001 else { return }

        noteInteraction("zoom")
        var nextPan = basePan
        if let point, let canvasSize, canvasSize.width > 0, canvasSize.height > 0 {
            let ratio = nextZoom / baseZoom
            let offset = CGPoint(
                x: point.x - canvasSize.width / 2 - basePan.width,
                y: point.y - canvasSize.height / 2 - basePan.height
            )
            nextPan = CGSize(
                width: basePan.width + offset.x * (1 - ratio),
                height: basePan.height + offset.y * (1 - ratio)
            )
        }

        guard animated else {
            cancelZoomAnimation()
            pan = nextPan
            zoom = nextZoom
            return
        }

        zoomTargetZoom = nextZoom
        zoomTargetPan = nextPan
        startZoomAnimation(toZoom: nextZoom, targetPan: nextPan)
    }

    private func startZoomAnimation(toZoom: CGFloat, targetPan: CGSize) {
        zoomAnimationTask?.cancel()
        let fromZoom = zoom
        let fromPan = pan
        if abs(toZoom - fromZoom) < 0.0001,
           abs(targetPan.width - fromPan.width) < 0.0001,
           abs(targetPan.height - fromPan.height) < 0.0001 {
            zoom = toZoom
            pan = targetPan
            zoomTargetZoom = nil
            zoomTargetPan = nil
            zoomAnimationTask = nil
            return
        }

        let startedAt = Date()
        zoomAnimationTask = Task { @MainActor [weak self] in
            guard let self else { return }
            while !Task.isCancelled {
                let progress = min(
                    1,
                    Date().timeIntervalSince(startedAt) / Self.zoomAnimationDuration
                )
                let eased = CGFloat(1 - pow(1 - progress, 3))
                self.zoom = fromZoom + (toZoom - fromZoom) * eased
                self.pan = CGSize(
                    width: fromPan.width + (targetPan.width - fromPan.width) * eased,
                    height: fromPan.height + (targetPan.height - fromPan.height) * eased
                )
                if progress >= 1 { break }
                do {
                    try await Task.sleep(nanoseconds: 8_000_000)
                } catch {
                    return
                }
            }
            guard !Task.isCancelled else { return }
            self.zoom = toZoom
            self.pan = targetPan
            if self.zoomTargetZoom == toZoom && self.zoomTargetPan == targetPan {
                self.zoomTargetZoom = nil
                self.zoomTargetPan = nil
                self.zoomAnimationTask = nil
            }
        }
    }

    func zoomIn() {
        zoom(by: 1.18, animated: true)
    }

    func zoomOut() {
        zoom(by: 1 / 1.18, animated: true)
    }

    func updateViewport(_ size: CGSize) {
        guard size.width > 1, size.height > 1 else { return }
        viewportSize = size
        if !didFit {
            didFit = true
            fit()
        }
    }

    func fit() {
        cancelZoomAnimation()
        let bounds = layout.bounds
        guard bounds.width > 0, bounds.height > 0 else { return }
        let available = CGSize(
            width: max(200, viewportSize.width - 120),
            height: max(200, viewportSize.height - 120)
        )
        zoom = max(
            Self.minimumZoom,
            min(1.15, min(available.width / bounds.width, available.height / bounds.height))
        )
        pan = CGSize(
            width: -bounds.midX * zoom,
            height: -bounds.midY * zoom
        )
    }

    @discardableResult
    func saveCurrentContent() -> Bool {
        // Committing the draft already invokes the exact same persistence path.
        if inlineEditSession.isEditing, inlineEditSession.draft.trimmingCharacters(in: .whitespacesAndNewlines) != topics[inlineEditSession.editingID ?? ""]?.title {
            return commitInlineEdit()
        }
        guard !isReadOnly else {
            errorMessage = "该文档当前为只读，不能保存。"
            return false
        }
        guard !inlineEditSession.isEditing || commitInlineEdit() else { return false }
        do {
            let previousIDs = Set(topics.keys)
            let rule = SelectionRule.keep(selectedID ?? rootID ?? "")
            let projection = try derivedProjection(
                contentJSON: document.contentJson,
                requestedSheetIndex: sheetIndex,
                collapsedIDs: collapsedIDs,
                document: document,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            let saved = try saveSession(document.contentJson)
            try validateAndCommit(
                session: saved,
                requestedContent: document.contentJson,
                requestedProjection: projection,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            status = "已保存"
            errorMessage = sceneFailure
            refreshRecoverySnapshot()
            return true
        } catch {
            reportSaveFailure(error, status: "保存失败")
            return false
        }
    }

    @discardableResult
    func saveAs(to destination: URL) -> URL? {
        let normalized = MindmapPathIdentity.canonicalURL(destination)
        let oldPath = path
        guard canSaveAs else {
            errorMessage = "当前 Provider 不允许另存为。"
            return nil
        }
        guard !MindmapPathIdentity.sameFile(URL(fileURLWithPath: path), normalized) else {
            return saveCurrentContent() ? URL(fileURLWithPath: path) : nil
        }
        do {
            let targetHash: String?
            if FileManager.default.fileExists(atPath: normalized.path) {
                targetHash = try capability.documentDestinationSHA256(normalized.path)
                let alert = NSAlert()
                alert.alertStyle = .warning
                alert.messageText = "目标文件已存在"
                alert.informativeText = "确定要覆盖 \(normalized.lastPathComponent) 吗？"
                alert.addButton(withTitle: "覆盖")
                alert.addButton(withTitle: "取消")
                guard alert.runModal() == .alertFirstButtonReturn else { return nil }
            } else {
                targetHash = nil
            }
            // Apply the inline draft in memory. Never write it to the old path.
            let content = try contentIncludingInlineDraft()
            let previousIDs = Set(topics.keys)
            let rule = SelectionRule.keep(selectedID ?? rootID ?? "")
            let projection = try derivedProjection(
                contentJSON: content,
                requestedSheetIndex: sheetIndex,
                collapsedIDs: collapsedIDs,
                document: document,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            let saved = try saveSession(
                content,
                destination: normalized.path,
                confirmedTargetHash: targetHash
            )
            try validateAndCommit(
                session: saved,
                requestedContent: content,
                requestedProjection: projection,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            inlineEditSession.finish(committed: true)
            refreshRecoverySnapshot()
            if oldPath != path {
                try? FileManager.default.removeItem(at: recoveryStore.journalURL(for: oldPath))
                recoveryStore.removeSnapshot(for: oldPath)
            }
            status = "已另存为 \(normalized.lastPathComponent)"
            errorMessage = nil
            return URL(fileURLWithPath: path)
        } catch {
            reportSaveFailure(error, status: "另存为失败")
            return nil
        }
    }

    private func contentIncludingInlineDraft() throws -> String {
        guard let id = inlineEditSession.editingID else { return document.contentJson }
        let title = inlineEditSession.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else {
            throw KiteCapabilityClientError.invalidArguments("主题标题不能为空")
        }
        guard title != topics[id]?.title else { return document.contentJson }
        return try capability.mindmapEditedContent(document.contentJson, sheet: sheetIndex,
            edit: .sheet(.rename(topicId: id, title: title)))
    }

    private func saveSession(
        _ content: String,
        destination: String? = nil,
        confirmedTargetHash: String? = nil
    ) throws -> KiteDocumentSession {
        guard let session = documentSession else {
            throw KiteCapabilityClientError.operationFailed("Mindmap 会话已关闭。")
        }
        isWorking = true
        defer { isWorking = false }
        if let destination {
            return try capability.saveDocumentAs(session, text: content, destinationPath: destination,
                overwriteConfirmed: confirmedTargetHash != nil, confirmedTargetSHA256: confirmedTargetHash)
        }
        return try capability.saveDocument(session, text: content)
    }

    @discardableResult
    private func validateAndCommit(
        session: KiteDocumentSession,
        requestedContent: String?,
        requestedProjection: MindmapDerivedProjection?,
        initial: Bool,
        previousIDs: Set<String>,
        selectionRule: SelectionRule
    ) throws -> MindmapDerivedProjection {
        let accepted = try Self.projectDocument(
            session,
            knownContent: requestedContent,
            knownSheetCount: requestedProjection?.sheetTitles.count
        )
        let projection: MindmapDerivedProjection
        if let requestedProjection, let requestedContent, accepted.contentJson == requestedContent {
            projection = requestedProjection.replacingDocument(accepted)
        } else {
            projection = try derivedProjection(
                contentJSON: accepted.contentJson,
                requestedSheetIndex: sheetIndex,
                collapsedIDs: collapsedIDs,
                document: accepted,
                initial: initial,
                previousIDs: previousIDs,
                selectionRule: selectionRule
            )
        }
        try installDocument(session)
        applyProjection(projection, initial: initial)
        refreshRecoverySnapshot()
        return projection
    }

    private func reportSaveFailure(_ error: Error, status: String) {
        checkForExternalModification()
        errorMessage = error.localizedDescription
        self.status = status
    }

    func currentDocumentStatus(checkExternal: Bool = true) throws -> KiteDocumentSession? {
        guard let session = documentSession else { return nil }
        // The draft is not necessarily valid content (for example an empty
        // title). Still report it dirty to Core with a separate hash domain.
        let material = inlineEditSession.isEditing
            ? "mindmap-inline-draft:\(inlineEditSession.editingID ?? ""):\(inlineEditSession.draft):\(document.contentJson)"
            : document.contentJson
        let hash = capability.documentContentSHA256(material, providerID: session.descriptor.providerID)
        return try capability.documentStatus(documentID: session.descriptor.documentID,
            workingCopySHA256: hash, checkExternal: checkExternal)
    }

    func checkForExternalModification() {
        guard !isWorking else { return }
        do {
            guard let current = try currentDocumentStatus() else { return }
            // Status observes disk and dirty state; it cannot grant permission
            // to write over a new revision that this editor has not loaded.
            applyDocumentState(current)
        } catch {
            status = "文档状态检查失败：\(error.localizedDescription)"
        }
    }

    private func applyDocumentState(_ session: KiteDocumentSession) {
        documentDirty = session.state.dirty && !inlineEditSession.isEditing
        isReadOnly = !KiteMindmapProviderPolicy.canEdit(
            providerCanEdit: session.descriptor.canEdit, stateReadOnly: session.state.readOnly)
        canSaveAs = KiteMindmapProviderPolicy.canSaveAs(providerCanSaveAs: session.descriptor.canSaveAs)
        externalChangeDetected = session.state.externalChanged
        externalChange = session.state.externalChanged ? KiteDocumentExternalChangeState(
            observation: session.state.externalChangeKind == "missing" ? .missing : .modified(sha256: session.state.diskSHA256),
            hasUnsavedChanges: session.state.dirty || inlineEditSession.isEditing,
            acknowledgedSHA256: session.state.externalChangeAcknowledged ? session.state.diskSHA256 : nil,
            recoveryOptionNames: session.state.recoveryOptions
        ) : nil
    }

    private func installDocument(_ session: KiteDocumentSession) throws {
        let accepted = try Self.projectDocument(session)
        documentSession = session
        document = accepted
        path = accepted.path
        lastSavedContentJson = accepted.contentJson
        sheetTitles = MindmapTreeCanonicalizer.sheetTitles(contentJSON: accepted.contentJson)
        sheetIndex = min(sheetIndex, max(0, sheetTitles.count - 1))
        applyDocumentState(session)
    }

    private func refreshRecoverySnapshot() {
        guard FileManager.default.fileExists(atPath: path) else { return }
        do {
            if hasUnsavedChanges {
                _ = try writeMindmapRecoveryJournal(
                    path: path,
                    expectedSourceSha256: document.sourceSha256,
                    contentJson: document.contentJson,
                    journalPath: recoveryStore.journalURL(for: path).path
                )
            } else {
                recoveryStore.removeJournal(for: path)
            }
            try recoveryStore.writeSnapshot(
                from: URL(fileURLWithPath: path),
                for: path
            )
        } catch {
            status = "恢复快照写入失败：\(error.localizedDescription)"
        }
    }

    func reloadFromDisk() {
        _ = reloadFromDisk {
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = "丢弃未保存的更改并重新载入？"
            alert.addButton(withTitle: "重新载入")
            alert.addButton(withTitle: "取消")
            return alert.runModal() == .alertFirstButtonReturn
        }
    }

    @discardableResult
    func reloadFromDisk(confirmDiscard: () -> Bool) -> Bool {
        do {
            guard let current = try currentDocumentStatus() else { return false }
            let dirty = hasUnsavedChanges || current.state.dirty
            guard !dirty || confirmDiscard() else { return false }
            let reloaded = try capability.recoverDocument(current, action: "reload_from_disk",
                includeContent: true, confirmed: dirty)
            let accepted = try Self.projectDocument(reloaded)
            let previousIDs = Set(topics.keys)
            let rule = SelectionRule.keep(selectedID ?? rootID ?? "")
            let projection = try derivedProjection(
                contentJSON: accepted.contentJson,
                requestedSheetIndex: sheetIndex,
                collapsedIDs: collapsedIDs,
                document: accepted,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            try installDocument(reloaded)
            applyProjection(projection, initial: false)
            inlineEditSession.cancel()
            undoStack.removeAll()
            redoStack.removeAll()
            refreshRecoverySnapshot()
            errorMessage = nil
            status = "已从磁盘重新载入"
            return true
        } catch {
            reportSceneFailure(error)
            status = "重新载入失败"
            return false
        }
    }

    func revealInFinder() {
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
    }

    @discardableResult
    func closeDocumentSession(discardDirty: Bool) -> Bool {
        do {
            guard let current = try currentDocumentStatus(checkExternal: false) else { return true }
            try capability.closeDocument(current, discardDirty: discardDirty)
            documentSession = nil
            documentDirty = false
            inlineEditSession.cancel()
            return true
        } catch {
            errorMessage = error.localizedDescription
            status = "关闭文档失败：\(error.localizedDescription)"
            return false
        }
    }

    private enum SelectionRule {
        case keep(String)
        case specific(String)
        case newest
    }

    @discardableResult
    private func performDocumentOperation(
        _ edit: KiteMindmapContentEdit,
        status successStatus: String,
        fitAfter: Bool = false
    ) -> Bool {
        guard !inlineEditSession.isEditing || commitInlineEdit() else { return false }
        let saved = applyAndSave(edit, selecting: .keep(selectedID ?? rootID ?? ""), status: successStatus)
        if saved && fitAfter { fit() }
        return saved
    }

    private struct MindmapProjectionError: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private func inspectorProjection(from topic: MindmapTopic?) throws -> MindmapInspectorProjection {
        guard let topic else { return MindmapInspectorProjection() }
        guard topic.style.fontSize.isFinite,
              topic.style.borderWidth.isFinite,
              (topic.style.cornerRadius ?? 0).isFinite else {
            throw MindmapProjectionError(message: "主题 \(topic.id) 的 Inspector 数值无效")
        }
        var projection = MindmapInspectorProjection()
        projection.topicMarkers = topic.markers
        projection.topicIsComplete = topic.isComplete
        projection.noteDraft = topic.note ?? ""
        projection.hyperlinkDraft = topic.hyperlink ?? ""
        projection.imageSourceDraft = topic.imageSource ?? ""
        projection.priorityLevel = topic.markers.first(where: { $0.family == "priority" })
            .flatMap { Int($0.id.split(separator: "-").last ?? "") } ?? 0
        projection.taskProgressMarkerID = topic.markers.first(where: { $0.family == "task" })?.id
            ?? topic.task?.effectiveTaskMarkerID
            ?? ""
        let isRoot = topic.parentID == nil
        projection.topicFormat = MindmapTopicFormatDraft(
            fontFamily: topic.style.fontFamily ?? "",
            fontSize: topic.style.fontSize,
            fontWeight: topic.style.fontWeight ?? (isRoot ? "600" : "500"),
            italic: topic.style.italic,
            underline: topic.style.underline,
            strike: topic.style.strike,
            textColorHex: topic.style.textColorHex ?? (isRoot ? "#FFFFFF" : "#1F201F"),
            fillColorHex: topic.style.fillColorHex ?? (isRoot ? "#1A1B1C" : "#FBFAF2"),
            borderColorHex: topic.style.borderColorHex ?? (isRoot ? "#1C1C1E" : "#D2D0CA"),
            borderWidth: topic.style.borderWidth,
            borderPattern: topic.style.borderPattern ?? "solid",
            cornerRadius: topic.style.cornerRadius
                ?? (topic.shapeClass?.contains("rounded") == true ? 8 : 3),
            alignment: topic.style.alignment ?? "left",
            lineHeight: topic.style.lineHeight ?? "",
            letterSpacing: topic.style.letterSpacing ?? ""
        )
        return projection
    }

    private func applyInspector(_ projection: MindmapInspectorProjection) {
        topicFormat = projection.topicFormat
        topicFormatBaseline = projection.topicFormat
        topicMarkers = projection.topicMarkers
        priorityLevel = projection.priorityLevel
        taskProgressMarkerID = projection.taskProgressMarkerID
        topicIsComplete = projection.topicIsComplete
        noteDraft = projection.noteDraft
        hyperlinkDraft = projection.hyperlinkDraft
        imageSourceDraft = projection.imageSourceDraft
        attachmentTitleDraft = projection.attachmentTitleDraft
        attachmentHrefDraft = projection.attachmentHrefDraft
        relationshipTargetDraft = projection.relationshipTargetDraft
        boundaryRangeDraft = projection.boundaryRangeDraft
        summaryRangeDraft = projection.summaryRangeDraft
        summaryTitleDraft = projection.summaryTitleDraft
    }

    private func seedInspector(from topic: MindmapTopic?) {
        do {
            applyInspector(try inspectorProjection(from: topic))
        } catch {
            applyInspector(MindmapInspectorProjection())
            errorMessage = error.localizedDescription
        }
    }

    private func resolveSelectionID(
        parsed: MindmapTreeParseResult,
        initial: Bool,
        previousIDs: Set<String>,
        rule: SelectionRule
    ) -> String? {
        if initial { return parsed.rootID }
        switch rule {
        case .keep(let id), .specific(let id):
            return parsed.topics[id] == nil ? parsed.rootID : id
        case .newest:
            var newest: String?
            for id in parsed.topics.keys where !previousIDs.contains(id) {
                if newest == nil || id < newest! {
                    newest = id
                }
            }
            return newest ?? parsed.rootID
        }
    }

    private func derivedProjection(
        contentJSON: String,
        requestedSheetIndex: Int,
        collapsedIDs: Set<String>,
        document: MindmapDocumentDto,
        initial: Bool,
        previousIDs: Set<String>,
        selectionRule: SelectionRule,
        preparsedTree: MindmapTreeParseResult? = nil
    ) throws -> MindmapDerivedProjection {
        let cacheKey = Self.contentCacheKey(contentJSON)
        if let cached = cachedProjection(
            key: cacheKey,
            requestedSheetIndex: requestedSheetIndex,
            collapsedIDs: collapsedIDs,
            document: document,
            initial: initial,
            previousIDs: previousIDs,
            selectionRule: selectionRule
        ) {
            return cached
        }
        let parsed: MindmapTreeParseResult
        if let preparsedTree {
            parsed = preparsedTree
        } else {
            do {
                parsed = try MindmapTreeCanonicalizer.parse(
                    contentJSON: contentJSON,
                    sheetIndex: requestedSheetIndex,
                    clampSheetIndex: true
                )
            } catch MindmapTreeCanonicalizationError.sheetOutOfRange {
                throw MindmapProjectionError(message: "Mindmap 内容没有可用的 sheet")
            }
        }
        let sheetTitles = parsed.sheetTitles
        let sheetIndex = parsed.sheetIndex
        guard let rootID = parsed.rootID, parsed.topics[rootID] != nil else {
            throw MindmapProjectionError(message: "Mindmap 内容缺少 root topic")
        }
        let graphDraft = Self.graphDraft(from: parsed)
        let selectedID = resolveSelectionID(
            parsed: parsed,
            initial: initial,
            previousIDs: previousIDs,
            rule: selectionRule
        )
        let switchingSheet = requestedSheetIndex != self.sheetIndex
        var effectiveCollapsed = initial || switchingSheet
            ? Set(parsed.topics.values.lazy.filter { $0.depth >= 1 && $0.hasChildren }.map(\.id))
            : collapsedIDs.intersection(parsed.topics.keys)
        var ancestor = selectedID.flatMap { parsed.topics[$0]?.parentID }
        while let id = ancestor {
            effectiveCollapsed.remove(id)
            ancestor = parsed.topics[id]?.parentID
        }
        let layout = try coreSceneLayout(
            contentJSON: contentJSON,
            index: sheetIndex,
            collapsed: effectiveCollapsed,
            graph: graphDraft
        )
        try layout.validate(tree: parsed, collapsed: effectiveCollapsed)
        guard layout.nodeMap[rootID] != nil,
              layout.order.allSatisfy({ layout.nodeMap[$0] != nil }) else {
            throw MindmapProjectionError(message: "Core scene 与主题树不一致")
        }
        let inspector = try inspectorProjection(from: selectedID.flatMap { parsed.topics[$0] })
        let projection = MindmapDerivedProjection(
            document: document,
            sheetTitles: sheetTitles,
            sheetIndex: sheetIndex,
            parsed: parsed,
            graphDraft: graphDraft,
            collapsedIDs: effectiveCollapsed,
            layout: layout,
            selectedID: selectedID,
            inspector: inspector
        )
        rememberProjection(projection, key: cacheKey)
        return projection
    }

    private static func contentCacheKey(_ contentJSON: String) -> String {
        SHA256.hash(data: Data(contentJSON.utf8))
            .map { String(format: "%02x", $0) }
            .joined()
    }

    private func cachedProjection(
        key: String,
        requestedSheetIndex: Int,
        collapsedIDs: Set<String>,
        document: MindmapDocumentDto,
        initial: Bool,
        previousIDs: Set<String>,
        selectionRule: SelectionRule
    ) -> MindmapDerivedProjection? {
        guard let index = projectionCache.firstIndex(where: { $0.key == key }) else {
            return nil
        }
        let base = projectionCache[index].projection
        let clampedSheetIndex = min(max(0, requestedSheetIndex), max(0, base.sheetTitles.count - 1))
        guard base.sheetIndex == clampedSheetIndex else { return nil }
        let selectedID = resolveSelectionID(
            parsed: base.parsed,
            initial: initial,
            previousIDs: previousIDs,
            rule: selectionRule
        )
        let switchingSheet = requestedSheetIndex != self.sheetIndex
        var effectiveCollapsed: Set<String>
        if initial || switchingSheet {
            effectiveCollapsed = Set(
                base.parsed.topics.values.lazy
                    .filter { $0.depth >= 1 && $0.hasChildren }
                    .map(\.id)
            )
        } else {
            effectiveCollapsed = collapsedIDs.intersection(base.parsed.topics.keys)
        }
        var ancestor = selectedID.flatMap { base.parsed.topics[$0]?.parentID }
        while let id = ancestor {
            effectiveCollapsed.remove(id)
            ancestor = base.parsed.topics[id]?.parentID
        }
        guard effectiveCollapsed == base.collapsedIDs else { return nil }
        let inspector: MindmapInspectorProjection
        do {
            inspector = try inspectorProjection(from: selectedID.flatMap { base.parsed.topics[$0] })
        } catch {
            return nil
        }
        if index != 0 {
            let entry = projectionCache.remove(at: index)
            projectionCache.insert(entry, at: 0)
        }
        return MindmapDerivedProjection(
            document: document,
            sheetTitles: base.sheetTitles,
            sheetIndex: base.sheetIndex,
            parsed: base.parsed,
            graphDraft: base.graphDraft,
            collapsedIDs: base.collapsedIDs,
            layout: base.layout,
            selectedID: selectedID,
            inspector: inspector
        )
    }

    private func rememberProjection(_ projection: MindmapDerivedProjection, key: String) {
        projectionCache.removeAll { entry in
            if entry.key == key {
                projectionCacheWeight -= entry.weight
                return true
            }
            return false
        }
        let weight = projection.document.contentJson.utf8.count + projection.layout.nodes.count * 512
        guard weight <= Self.projectionCacheWeightLimit else { return }
        projectionCache.insert((key: key, projection: projection, weight: weight), at: 0)
        projectionCacheWeight += weight
        while projectionCache.count > Self.projectionCacheEntryLimit
                || projectionCacheWeight > Self.projectionCacheWeightLimit {
            let removed = projectionCache.removeLast()
            projectionCacheWeight -= removed.weight
        }
    }

    private func applyProjection(_ projection: MindmapDerivedProjection, initial: Bool) {
        document = projection.document
        path = projection.document.path
        sheetTitles = projection.sheetTitles
        sheetIndex = projection.sheetIndex
        topics = projection.parsed.topics
        rootID = projection.parsed.rootID
        relationshipCount = projection.parsed.relationshipCount
        boundaryCount = projection.parsed.boundaryCount
        summaryCount = projection.parsed.summaryCount
        relationships = projection.parsed.relationships
        boundaries = projection.parsed.boundaries
        summaries = projection.parsed.summaries
        projectedTree = projection.parsed
        graphDraft = projection.graphDraft
        renderedGraphDraft = projection.graphDraft
        collapsedIDs = projection.collapsedIDs
        installLayout(projection.layout)
        if let sceneFailure, errorMessage == sceneFailure { errorMessage = nil }
        sceneFailure = nil
        selectedID = projection.selectedID
        titleDraft = projection.selectedID.flatMap { projection.parsed.topics[$0]?.title } ?? ""
        applyInspector(projection.inspector)
    }

    private static func graphDraft(from parsed: MindmapTreeParseResult) -> MindmapGraphDraft {
        let structure: MindmapGraphStructureDto
        switch parsed.structure {
        case "mind-map": structure = .mindMap
        case "logic-left": structure = .logicLeft
        case "org-chart": structure = .orgChart
        case "tree": structure = .tree
        case "logic-right": structure = .logicRight
        default: structure = .logicRight
        }
        let connectorKind: MindmapConnectorKindDto
        switch parsed.connector.kind {
        case "straight": connectorKind = .straight
        case "elbow": connectorKind = .elbow
        case "rounded-elbow": connectorKind = .roundedElbow
        case "curved": connectorKind = .curved
        default: connectorKind = .curved
        }
        return MindmapGraphDraft(
            structure: structure,
            connectorKind: connectorKind,
            cornerRadius: parsed.connector.cornerRadius.flatMap(Double.init) ?? 12,
            connectorWidth: parsed.connector.width,
            connectorColor: parsed.connector.color,
            connectorPattern: parsed.connector.pattern
        )
    }

    private static func systemDatePattern() -> (MindmapDatePartOrderDto, String)? {
        let pattern = DateFormatter.dateFormat(
            fromTemplate: "yMd",
            options: 0,
            locale: Locale.current
        ) ?? "y/M/d"
        let separator = pattern.first(where: { !$0.isLetter && !$0.isNumber }).map(String.init) ?? "/"
        let stripped = pattern.filter { $0 == "y" || $0 == "M" || $0 == "d" }
        if stripped.hasPrefix("y") { return (.yearMonthDay, separator) }
        if stripped.hasPrefix("M") { return (.monthDayYear, separator) }
        return (.dayMonthYear, separator)
    }

    @discardableResult
    private func performEdit(_ edit: MindmapEditDto, selecting rule: SelectionRule) -> Bool {
        let sheetEdit: MindmapSheetEditDto
        switch edit {
        case .rename(let topicId, let title):
            sheetEdit = .rename(topicId: topicId, title: title)
        case .addChild(let parentId, let title):
            sheetEdit = .addChild(
                parentId: parentId,
                topicId: Self.newTopicID(),
                title: title
            )
        case .addSibling(let topicId, let title):
            sheetEdit = .addSibling(topicId: topicId, title: title)
        case .insertSiblingBefore(let topicId, let title):
            sheetEdit = .insertSiblingBefore(topicId: topicId, title: title)
        case .newParent(let topicId, let title):
            sheetEdit = .newParent(topicId: topicId, title: title)
        case .moveUp(let topicId):
            sheetEdit = .moveUp(topicId: topicId)
        case .moveDown(let topicId):
            sheetEdit = .moveDown(topicId: topicId)
        case .paste(let parentId, let topicJson):
            sheetEdit = .paste(parentId: parentId, topicJson: topicJson)
        case .delete(let topicId):
            sheetEdit = .delete(topicId: topicId)
        }
        return performSheetEdit(sheetEdit, selecting: rule)
    }

    @discardableResult
    private func performSheetEdit(
        _ edit: MindmapSheetEditDto,
        selecting rule: SelectionRule
    ) -> Bool {
        applyAndSave(.sheet(edit), selecting: rule, status: "已应用到 sheet \(sheetIndex + 1)")
    }

    private func applyAndSave(_ edit: KiteMindmapContentEdit, selecting rule: SelectionRule, status successStatus: String) -> Bool {
        guard !isReadOnly else {
            errorMessage = "该文档当前为只读，不能编辑。"
            status = "文档只读"
            return false
        }
        let previousIDs: Set<String>
        if case .newest = rule {
            previousIDs = Set(topics.keys)
        } else {
            previousIDs = []
        }
        let snapshot = historySnapshot()
        do {
            let content = try capability.mindmapEditedContent(snapshot.contentJson, sheet: sheetIndex, edit: edit)
            let projection = try derivedProjection(
                contentJSON: content,
                requestedSheetIndex: sheetIndex,
                collapsedIDs: collapsedIDs,
                document: document,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            let saved = try saveSession(content)
            try validateAndCommit(
                session: saved,
                requestedContent: content,
                requestedProjection: projection,
                initial: false,
                previousIDs: previousIDs,
                selectionRule: rule
            )
            if content != snapshot.contentJson {
                undoStack.append(snapshot)
                redoStack.removeAll()
            }
            errorMessage = nil
            status = "\(successStatus) · 已保存"
            refreshRecoverySnapshot()
            return true
        } catch {
            reportSaveFailure(error, status: "编辑未保存")
            return false
        }
    }

    private static func newTopicID() -> String {
        UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    }

    private static func fieldPatch(path: [String], string value: String) -> MindmapObjectFieldPatchDto {
        let data = (try? JSONSerialization.data(
            withJSONObject: value,
            options: [.fragmentsAllowed]
        )) ?? Data("\"\"".utf8)
        return MindmapObjectFieldPatchDto(
            path: path,
            value: .set(valueJson: String(decoding: data, as: UTF8.self))
        )
    }

    func reparent(topicID: String, to parentID: String) -> Bool {
        guard topicID != parentID else { return false }
        let index = UInt32(topics[parentID]?.childIDs.count ?? 0)
        return performSheetEdit(
            .reparent(topicId: topicID, newParentId: parentID, index: index),
            selecting: .keep(topicID)
        )
    }

    func applyNote() {
        guard let topicID = selectedID else { return }
        let value = noteDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.isEmpty {
            clearNote()
            return
        }
        _ = performSheetEdit(
            .note(
                topicId: topicID,
                edit: .set(fields: [Self.fieldPatch(path: ["plain", "content"], string: noteDraft)])
            ),
            selecting: .keep(topicID)
        )
    }

    func clearNote() {
        guard let topicID = selectedID else { return }
        _ = performSheetEdit(
            .note(topicId: topicID, edit: .delete),
            selecting: .keep(topicID)
        )
    }

    func applyHyperlink() {
        guard let topicID = selectedID else { return }
        let value = hyperlinkDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        _ = performSheetEdit(
            .hyperlink(topicId: topicID, href: value.isEmpty ? nil : value),
            selecting: .keep(topicID)
        )
    }

    func applyImageSource() {
        guard let topicID = selectedID else { return }
        let value = imageSourceDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let edit: MindmapImageEditDto = value.isEmpty
            ? .delete
            : .set(fields: [Self.fieldPatch(path: ["src"], string: value)])
        _ = performSheetEdit(.image(topicId: topicID, edit: edit), selecting: .keep(topicID))
    }

    func addAttachment() {
        guard let parentID = selectedID else { return }
        let title = attachmentTitleDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let href = attachmentHrefDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, !href.isEmpty else {
            status = "附件需要名称和链接"
            return
        }
        _ = performSheetEdit(
            .attachment(edit: .add(
                parentTopicId: parentID,
                topicId: Self.newTopicID(),
                title: title,
                href: href,
                fields: []
            )),
            selecting: .keep(parentID)
        )
    }

    func addRelationship() {
        guard let sourceID = selectedID else { return }
        let target = relationshipTargetDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !target.isEmpty, topics[target] != nil, target != sourceID else {
            status = "请输入当前 sheet 中另一个主题的 ID"
            return
        }
        _ = performSheetEdit(
            .relationship(edit: .add(
                relationshipId: Self.newTopicID(),
                end1TopicId: sourceID,
                end2TopicId: target,
                fields: []
            )),
            selecting: .keep(sourceID)
        )
    }

    func addBoundary() {
        guard let topicID = selectedID else { return }
        let range = boundaryRangeDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !range.isEmpty else {
            status = "外框范围不能为空"
            return
        }
        _ = performSheetEdit(
            .boundary(edit: .add(
                ownerTopicId: topicID,
                boundaryId: Self.newTopicID(),
                range: range,
                fields: []
            )),
            selecting: .keep(topicID)
        )
    }

    func addSummary() {
        guard let ownerID = selectedID else { return }
        let title = summaryTitleDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let range = summaryRangeDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty, !range.isEmpty else {
            status = "概要标题和范围不能为空"
            return
        }
        _ = performSheetEdit(
            .summary(edit: .add(
                ownerTopicId: ownerID,
                summaryId: Self.newTopicID(),
                topicId: Self.newTopicID(),
                range: range,
                title: title,
                summaryFields: [],
                topicFields: []
            )),
            selecting: .keep(ownerID)
        )
    }

    private func restore(_ snapshot: MindmapSnapshot) -> Bool {
        guard !isReadOnly else {
            errorMessage = "该文档当前为只读，不能恢复历史版本。"
            return false
        }
        guard !inlineEditSession.isEditing else {
            errorMessage = "请先提交或取消当前标题编辑，再撤销/重做。"
            status = "撤销/重做已跳过"
            return false
        }
        let previousGraphDraft = graphDraft
        let previousIDs: Set<String> = []
        let switchingSheet = sheetIndex != snapshot.sheetIndex
        let restoredSelection = switchingSheet
            ? snapshot.selection
            : selectedID ?? snapshot.selection
        let rule = SelectionRule.specific(restoredSelection ?? "")
        do {
            let applied: MindmapDerivedProjection
            if autosavesHistory {
                let projection = try derivedProjection(
                    contentJSON: snapshot.contentJson,
                    requestedSheetIndex: snapshot.sheetIndex,
                    collapsedIDs: collapsedIDs,
                    document: document,
                    initial: false,
                    previousIDs: previousIDs,
                    selectionRule: rule
                )
                let saved = try saveSession(snapshot.contentJson)
                applied = try validateAndCommit(
                    session: saved,
                    requestedContent: snapshot.contentJson,
                    requestedProjection: projection,
                    initial: false,
                    previousIDs: previousIDs,
                    selectionRule: rule
                )
            } else {
                let inMemoryDocument = MindmapDocumentDto(
                    path: document.path,
                    contentJson: snapshot.contentJson,
                    sourceSha256: document.sourceSha256,
                    sheetCount: document.sheetCount,
                    entryCount: document.entryCount
                )
                applied = try derivedProjection(
                    contentJSON: snapshot.contentJson,
                    requestedSheetIndex: snapshot.sheetIndex,
                    collapsedIDs: collapsedIDs,
                    document: inMemoryDocument,
                    initial: false,
                    previousIDs: previousIDs,
                    selectionRule: rule
                )
                applyProjection(applied, initial: false)
                documentDirty = document.contentJson != lastSavedContentJson
                refreshRecoverySnapshot()
            }
            if previousGraphDraft != applied.graphDraft { fit() }
            errorMessage = nil
            status = hasUnsavedChanges
                ? "已恢复历史版本，保存后写入文件"
                : "已恢复历史版本"
            return true
        } catch {
            reportSaveFailure(error, status: "撤销/重做失败")
            return false
        }
    }

    private func selectAdjacentSibling(_ id: String, offset: Int) {
        guard let parentID = topics[id]?.parentID,
              let siblings = topics[parentID]?.childIDs,
              let index = siblings.firstIndex(of: id) else { return }
        let target = index + offset
        guard siblings.indices.contains(target) else { return }
        select(siblings[target])
    }

    private func rebuildFromDocument(
        initial: Bool,
        targetSheet: Int? = nil,
        previousIDs: Set<String> = [],
        selectionRule: SelectionRule = .specific(""),
        preparsedTree: MindmapTreeParseResult? = nil
    ) {
        do {
            let projection = try derivedProjection(
                contentJSON: document.contentJson,
                requestedSheetIndex: targetSheet ?? sheetIndex,
                collapsedIDs: collapsedIDs,
                document: document,
                initial: initial,
                previousIDs: previousIDs,
                selectionRule: selectionRule,
                preparsedTree: preparsedTree
            )
            applyProjection(projection, initial: initial)
            status = "已自动保存 · \(topics.count) 个主题"
        } catch {
            reportSceneFailure(error)
        }
    }

    private func rebuildLayout(collapsed: Set<String>) {
        guard let tree = projectedTree else { return }
        guard sceneFailure == nil else {
            // A failed document rebuild may have left the working copy ahead of
            // the last good tree. Recover the full projection before folding.
            rebuildFromDocument(initial: false, selectionRule: .keep(selectedID ?? ""))
            return
        }
        do {
            let candidate = try coreSceneLayout(
                contentJSON: document.contentJson, index: sheetIndex, collapsed: collapsed, graph: renderedGraphDraft
            )
            try candidate.validate(tree: tree, collapsed: collapsed)
            collapsedIDs = collapsed
            installLayout(candidate)
        } catch {
            reportSceneFailure(error)
        }
    }

    private func reportSceneFailure(_ error: Error) {
        let detail = layout.order.isEmpty ? "" : "（保留上一稳定布局）"
        let message = "无法更新 Mindmap 布局\(detail)：\(error.localizedDescription)"
        sceneFailure = message
        errorMessage = message
    }

    private func coreSceneLayout(
        contentJSON: String, index: Int, collapsed: Set<String>, graph: MindmapGraphDraft
    ) throws -> MindmapCoreSceneLayout {
        let sceneJSON = try capability.mindmapScene(contentJSON, sheet: index, collapsed: Array(collapsed),
                                                  structure: graph.structure, connector: graph.connectorKind)
        let parsed = try MindmapCoreSceneLayout.parse(sceneJSON: sceneJSON)
        guard parsed.sheetIndex == index else {
            throw MindmapCoreSceneLayout.ProjectionError.invalid("Core scene 的 sheet 与布局投影不一致")
        }
        return parsed
    }

}

private enum MindmapInspectorTab: String, CaseIterable, Identifiable {
    case outline
    case format
    case semantics

    var id: String { rawValue }

    var title: String {
        switch self {
        case .outline: return "大纲"
        case .format: return "格式"
        case .semantics: return "语义"
        }
    }
}

@MainActor
struct KiteMindmapEditorView: View {
    @ObservedObject var model: MindmapEditorModel
    let embedsInWorkbench: Bool
    private let performanceMode: Bool
    private let onOpenDocument: ((URL) -> Void)?
    private let onSaveAs: ((URL) -> Bool)?
    private let documentPathBarNavigator: EditorNavigatorModel?
    private let showsDocumentTitleInHeader: Bool
    @State private var dragOrigin: CGSize?
    @State private var magnificationOrigin: CGFloat?
    @State private var inspectorTab: MindmapInspectorTab = .outline
    @FocusState private var inlineEditorFocused: Bool
    @FocusState private var searchFocused: Bool
    @FocusState private var inspectorTitleFocused: Bool

    init(
        model: MindmapEditorModel,
        embedsInWorkbench: Bool = false,
        onOpenDocument: ((URL) -> Void)? = nil,
        onSaveAs: ((URL) -> Bool)? = nil,
        documentPathBarNavigator: EditorNavigatorModel? = nil,
        showsDocumentTitleInHeader: Bool = true
    ) {
        self.model = model
        self.embedsInWorkbench = embedsInWorkbench
        self.performanceMode =
            ProcessInfo.processInfo.environment["KITE_MINDMAP_PERF_TRACE"] != nil
        self.onOpenDocument = onOpenDocument
        self.onSaveAs = onSaveAs
        self.documentPathBarNavigator = documentPathBarNavigator
        self.showsDocumentTitleInHeader = showsDocumentTitleInHeader
    }

    var body: some View {
        editorBody
        .frame(minWidth: embedsInWorkbench ? 0 : 1000, minHeight: embedsInWorkbench ? 0 : 700)
        .onAppear {
            searchFocused = false
            inspectorTitleFocused = false
            inlineEditorFocused = false
            model.textInputFocused = false
        }
        .task {
            guard embedsInWorkbench else { return }
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 1_250_000_000)
                guard !Task.isCancelled else { break }
                model.checkForExternalModification()
            }
        }
        .onChange(of: model.editingID) { id in
            if id != nil {
                DispatchQueue.main.async { inlineEditorFocused = true }
            } else {
                inlineEditorFocused = false
                updateTextInputFocus()
            }
        }
        .onChange(of: inlineEditorFocused) { _ in updateTextInputFocus() }
        .onChange(of: searchFocused) { _ in updateTextInputFocus() }
        .onChange(of: inspectorTitleFocused) { _ in updateTextInputFocus() }
        .onChange(of: model.searchFocusRequest) { _ in
            NSApp.keyWindow?.makeFirstResponder(nil)
            searchFocused = true
        }
        .onChange(of: model.sheetIndex) { index in
            KiteMindmapWindowController.updateSessionSheet(path: model.path, sheetIndex: index)
        }
        .alert("Mindmap 错误", isPresented: Binding(
            get: { model.errorMessage != nil },
            set: { if !$0 { model.errorMessage = nil } }
        )) {
            Button("好") { model.errorMessage = nil }
        } message: {
            Text(model.errorMessage ?? "")
        }
    }

    @ViewBuilder
    private var editorBody: some View {
        if performanceMode {
            canvas
        } else {
            ZStack {
                Color(nsColor: .windowBackgroundColor)
                    .ignoresSafeArea()

                VStack(spacing: 0) {
                    if !model.zenMode {
                        header
                        Divider().overlay(Color.primary.opacity(0.10))
                        if let documentPathBarNavigator {
                            MindmapDocumentPathBar(
                                documentPath: model.path,
                                navigator: documentPathBarNavigator
                            )
                        }
                        if model.externalChangeDetected {
                            externalChangeBanner
                            Divider().overlay(Color.primary.opacity(0.08))
                        }
                    }
                    HStack(spacing: 0) {
                        if embedsInWorkbench {
                            canvas
                            if model.showSidebar && !model.zenMode {
                                Rectangle()
                                    .fill(Color.primary.opacity(0.08))
                                    .frame(width: 1)
                                sidebar
                            }
                        } else {
                            if model.showSidebar && !model.zenMode {
                                sidebar
                                Rectangle()
                                    .fill(Color.primary.opacity(0.08))
                                    .frame(width: 1)
                            }
                            canvas
                        }
                    }
                    if !model.zenMode || model.sceneFailure != nil {
                        Divider().overlay(Color.primary.opacity(0.08))
                        statusBar
                    }
                }
            }
        }
    }

    private var documentStatusLabel: String {
        if model.isReadOnly { return "XMind · 只读" }
        return model.hasUnsavedChanges ? "XMind · 正在保存…" : "XMind · 已自动保存"
    }

    private var documentStatusColor: Color {
        if model.errorMessage != nil || model.sceneFailure != nil {
            return Color.red.opacity(0.88)
        }
        if model.isReadOnly || model.hasUnsavedChanges {
            return Color.orange.opacity(0.92)
        }
        return Color.secondary.opacity(0.58)
    }

    private var documentStatusRow: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(documentStatusColor)
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)

            Text(documentStatusLabel)
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)

            if model.sheetTitles.count > 1 {
                Menu {
                    ForEach(Array(model.sheetTitles.enumerated()), id: \.offset) { index, title in
                        Button {
                            model.selectSheet(index)
                        } label: {
                            if index == model.sheetIndex {
                                Label(title, systemImage: "checkmark")
                            } else {
                                Text(title)
                            }
                        }
                    }
                } label: {
                    Label(model.sheetTitles[model.sheetIndex], systemImage: "square.stack.3d.up")
                        .font(.system(size: 11, weight: .medium))
                        .lineLimit(1)
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("切换工作表")
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(documentStatusLabel)
    }

    private var header: some View {
        HStack(spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(Color(red: 0.72, green: 0.34, blue: 0.15))
                Image(systemName: "point.3.connected.trianglepath.dotted")
                    .font(.system(size: 12.5, weight: .bold))
                    .foregroundStyle(.white)
            }
            .frame(width: 26, height: 26)
            .accessibilityHidden(true)

            if showsDocumentTitleInHeader {
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.documentName)
                        .font(.system(size: 12.5, weight: .semibold))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    documentStatusRow
                }
            } else {
                documentStatusRow
                    .layoutPriority(1)
            }

            Spacer(minLength: 16)

            HStack(spacing: 2) {
                headerButton(
                    "arrow.uturn.backward",
                    "撤销 (Command+Z)",
                    enabled: !model.isReadOnly && model.canUndo
                ) {
                    model.undo()
                }
                .accessibilityIdentifier("mindmap.toolbar.undo")
                headerButton(
                    "arrow.uturn.forward",
                    "重做 (Command+Shift+Z)",
                    enabled: !model.isReadOnly && model.canRedo
                ) {
                    model.redo()
                }
                .accessibilityIdentifier("mindmap.toolbar.redo")
                toolbarDivider
                headerButton("folder", "打开 Mindmap 或文档") { performDocumentAction(.open) }
                    .accessibilityIdentifier("mindmap.toolbar.open")
                headerButton("arrow.clockwise", "重新载入") { model.reloadFromDisk() }
                    .accessibilityIdentifier("mindmap.toolbar.reload")
                toolbarDivider
                headerButton("minus.magnifyingglass", "缩小") { model.zoomOut() }
                    .accessibilityIdentifier("mindmap.toolbar.zoomOut")
                headerButton("plus.magnifyingglass", "放大") { model.zoomIn() }
                    .accessibilityIdentifier("mindmap.toolbar.zoomIn")
                headerButton("aspectratio", "适应画布") { model.fit() }
                    .accessibilityIdentifier("mindmap.toolbar.fit")
                toolbarDivider
                Menu {
                    Button("保存") { model.saveCurrentContent() }
                        .disabled(model.isReadOnly)
                    Button("另存为…") { performDocumentAction(.saveAs) }
                        .disabled(!model.canSaveAs)
                    Divider()
                    Button("导出 PNG…") { KiteMindmapWindowController.exportKeyWindow(.png) }
                    Button("导出 SVG…") { KiteMindmapWindowController.exportKeyWindow(.svg) }
                    Button("打印…") { KiteMindmapWindowController.printKeyWindow() }
                    Button("共享…") { KiteMindmapWindowController.shareKeyWindow() }
                    Divider()
                    Button("在 Finder 中显示") { model.revealInFinder() }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 13, weight: .medium))
                        .frame(width: 28, height: 26)
                        .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("更多操作")
                .accessibilityLabel("更多操作")
                .accessibilityIdentifier("mindmap.toolbar.more")
            }

            if let progress = model.exportProgress {
                HStack(spacing: 5) {
                    ProgressView(value: progress)
                        .frame(width: 64)
                    Button {
                        KiteMindmapWindowController.cancelExportKeyWindow()
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                    }
                    .buttonStyle(.plain)
                    .help("取消导出")
                }
            } else if model.isWorking {
                ProgressView().controlSize(.small)
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 38)
        .background(.bar)
    }

    private var toolbarDivider: some View {
        Rectangle()
            .fill(Color.primary.opacity(0.12))
            .frame(width: 1, height: 18)
            .padding(.horizontal, 4)
            .accessibilityHidden(true)
    }

    private func performDocumentAction(_ action: KiteMindmapDocumentAction) {
        switch KiteMindmapDocumentActionRouter.target(
            for: action,
            embedsInWorkbench: embedsInWorkbench
        ) {
        case .currentDocument:
            switch action {
            case .open:
                chooseEmbeddedDocument()
            case .saveAs:
                chooseEmbeddedSaveAs()
            }
        case .legacyWindowController:
            switch action {
            case .open:
                KiteMindmapWindowController.chooseAndOpen()
            case .saveAs:
                KiteMindmapWindowController.saveAsKeyWindow()
            }
        }
    }

    private func chooseEmbeddedDocument() {
        let panel = NSOpenPanel()
        panel.title = "打开 Mindmap 或文档"
        panel.prompt = "打开"
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedFileTypes = KitePlatform.mindmapOpenExtensions()
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let onOpenDocument else {
            model.errorMessage = "Documents 容器尚未配置文档打开处理器。"
            return
        }
        if KitePlatform.isMindmapFile(url.path) {
            onOpenDocument(url)
            return
        }
        model.status = "正在转换为 Mindmap…"
        let openDocument = onOpenDocument
        KiteMindmapDirectOpen.convertIfNeeded(sourcePath: url.path) { result in
            switch result {
            case .success(let outputPath):
                model.status = "已打开 Mindmap"
                openDocument(URL(fileURLWithPath: outputPath))
            case .failure(let error):
                model.status = "无法打开 Mindmap"
                model.errorMessage = error.localizedDescription
            }
        }
    }

    private func chooseEmbeddedSaveAs() {
        let panel = NSSavePanel()
        panel.title = "另存为 XMind"
        panel.prompt = "存储"
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = model.documentName
        if let type = UTType(filenameExtension: "xmind") {
            panel.allowedContentTypes = [type]
        }
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        if let onSaveAs {
            _ = onSaveAs(destination)
        } else {
            _ = model.saveAs(to: destination)
        }
    }

    private var externalChangeBanner: some View {
        HStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            Text("文件已在 Kite 外被修改。继续编辑会被拒绝，请先重新载入。")
                .font(.system(size: 11, weight: .medium))
            Spacer()
            Button("重新载入") { model.reloadFromDisk() }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        }
        .padding(.horizontal, 14)
        .frame(height: 34)
        .background(Color.orange.opacity(0.12))
    }

    private var sidebar: some View {
        VStack(spacing: 0) {
            inspectorTabBar
            Rectangle()
                .fill(Color.primary.opacity(0.10))
                .frame(height: 0.5)
            switch inspectorTab {
            case .outline:
                outlinePanel
            case .format:
                inspectorScroll { formatInspectorContent }
            case .semantics:
                inspectorScroll { semanticsInspectorContent }
            }
        }
        .frame(width: 292)
        .background {
            KiteNavigationSurface(layer: .raised)
        }
    }

    private var inspectorTabBar: some View {
        Picker("检查器分类", selection: $inspectorTab) {
            ForEach(MindmapInspectorTab.allCases) { tab in
                Text(tab.title).tag(tab)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .controlSize(.small)
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(Color.primary.opacity(0.025))
        .accessibilityLabel("检查器分类")
    }

    private func inspectorScroll<Content: View>(
        @ViewBuilder content: () -> Content
    ) -> some View {
        ScrollView {
            content()
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var outlinePanel: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(.tertiary)
                        TextField("搜索主题", text: $model.searchText)
                            .textFieldStyle(.plain)
                            .font(.system(size: 11))
                            .focused($searchFocused)
                    }
                    .padding(.horizontal, 8)
                    .frame(height: 29)
                    .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 6))

                    Text("\(model.outlineRows.count)")
                        .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .frame(minWidth: 24, alignment: .trailing)
                        .help("\(model.outlineRows.count) 个可见主题")
                }

                if model.outlineRows.isEmpty {
                    Text("没有匹配主题")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 2) {
                            ForEach(model.outlineRows) { row in
                                outlineRow(row)
                            }
                        }
                    }
                    .scrollIndicators(.hidden)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)

            if let topic = model.selectedTopic {
                Rectangle()
                    .fill(Color.primary.opacity(0.10))
                    .frame(height: 0.5)
                outlineActionsFooter(topic)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
            }
        }
    }

    private func outlineActionsFooter(_ topic: MindmapTopic) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 6) {
                Button("添加子主题") { model.addChild() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(!model.canEditTopicTree)
                Button("添加同级") { model.addSibling() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(topic.parentID == nil || !model.canEditTopicTree)
            }
            HStack(spacing: 6) {
                Button(topic.childIDs.isEmpty ? "无子级" : "展开") { model.expandSelected() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(topic.childIDs.isEmpty)
                Button(topic.childIDs.isEmpty ? "无子级" : "折叠") { model.collapseSelected() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(topic.childIDs.isEmpty)
                Spacer(minLength: 0)
                Button(role: .destructive) {
                    model.deleteSelected()
                } label: {
                    Image(systemName: "trash")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(topic.parentID == nil || !model.canEditTopicTree)
                .help("删除主题")
                .accessibilityLabel("删除主题")
            }
            Text(topic.title.isEmpty ? "未命名主题" : topic.title)
                .font(.system(size: 10.5, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
        }
    }

    private func outlineRow(_ row: MindmapOutlineRow) -> some View {
        HStack(spacing: 3) {
            Spacer()
                .frame(width: CGFloat(min(row.depth, 7)) * 10)
            Button {
                clearTextInputFocus()
                model.toggleCollapse(row.id)
            } label: {
                Image(systemName: row.isCollapsed ? "chevron.right" : "chevron.down")
                    .font(.system(size: 8, weight: .bold))
                    .frame(width: 13, height: 20)
                    .foregroundStyle(.secondary)
                    .opacity(row.childCount > 0 ? 1 : 0.2)
            }
            .buttonStyle(.plain)
            .disabled(row.childCount == 0)

            Button {
                clearTextInputFocus()
                model.select(row.id)
            } label: {
                HStack(spacing: 6) {
                    Text(row.title)
                        .font(.system(size: 10.5, weight: model.selectedID == row.id ? .semibold : .regular))
                        .lineLimit(1)
                    Spacer(minLength: 2)
                    if row.childCount > 0 {
                        Text("\(row.childCount)")
                            .font(.system(size: 8.5, design: .monospaced))
                            .foregroundStyle(.tertiary)
                    }
                }
                .padding(.horizontal, 6)
                .frame(height: 22)
                .background(
                    model.selectedID == row.id
                        ? Color.accentColor.opacity(0.12)
                        : Color.clear,
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
            }
            .buttonStyle(.plain)
            .draggable(row.id)
            .dropDestination(for: String.self) { items, _ in
                guard let source = items.first else { return false }
                return model.reparent(topicID: source, to: row.id)
            }
        }
    }

    private var formatInspectorContent: some View {
        VStack(alignment: .leading, spacing: 14) {
            documentStylePanel
            Divider().overlay(Color.primary.opacity(0.08))

            if let topic = model.selectedTopic {
                topicFormatPanel
                Divider().overlay(Color.primary.opacity(0.08))
                VStack(alignment: .leading, spacing: 8) {
                    sectionHeader("TOPIC INFO")
                    Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 7) {
                        metaRow("深度", "\(topic.depth)")
                        metaRow("子主题", "\(topic.childIDs.count)")
                        metaRow("形状", topic.shapeClass ?? "默认")
                        metaRow("字体", model.previewTopicStyle(for: topic).fontFamily ?? "系统")
                    }
                }
            } else {
                Text("选择一个主题以编辑文字和节点格式")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }

            Divider().overlay(Color.primary.opacity(0.08))
            documentInfoSummary
        }
    }

    private var semanticsInspectorContent: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let topic = model.selectedTopic {
                topicTitleSection
                Divider().overlay(Color.primary.opacity(0.08))
                topicSemanticPanel
                Divider().overlay(Color.primary.opacity(0.08))
                topicContentPanel(topic)
            } else {
                Text("选择一个主题以编辑标题、标记、TODO 和内容")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var topicTitleSection: some View {
        VStack(alignment: .leading, spacing: 7) {
            sectionHeader("TITLE")
            TextField("主题标题", text: $model.titleDraft)
                .textFieldStyle(.plain)
                .disabled(!model.canEditTopicTree)
                .font(.system(size: 12.5, weight: .medium))
                .focused($inspectorTitleFocused)
                .padding(.horizontal, 9)
                .frame(height: 30)
                .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 6))
                .onSubmit { model.renameSelected() }
            HStack(spacing: 6) {
                Button("应用") { model.renameSelected() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(!model.canEditTopicTree)
            }
        }
    }

    private var documentInfoSummary: some View {
        VStack(alignment: .leading, spacing: 5) {
            Label(
                "\(model.topics.count) 个主题 · \(model.document.sheetCount) 个 sheet",
                systemImage: "square.stack.3d.up"
            )
            if model.relationshipCount + model.boundaryCount + model.summaryCount > 0 {
                Text("\(model.relationshipCount) 关系 · \(model.boundaryCount) 外框 · \(model.summaryCount) 概要")
            }
        }
        .font(.system(size: 10))
        .foregroundStyle(.tertiary)
    }

    private func topicContentPanel(_ topic: MindmapTopic) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            sectionHeader("CONTENT")
            HStack(spacing: 5) {
                if topic.imageSource != nil { capabilityChip("图片", "photo") }
                if topic.attachmentCount > 0 { capabilityChip("附件 \(topic.attachmentCount)", "paperclip") }
                if topic.note != nil { capabilityChip("备注", "note.text") }
                if topic.hyperlink != nil { capabilityChip("链接", "link") }
                if topic.summaryCount > 0 { capabilityChip("概要 \(topic.summaryCount)", "text.append") }
            }

            TextField("备注（纯文本）", text: $model.noteDraft, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .controlSize(.small)
            HStack {
                Button("应用备注") { model.applyNote() }
                    .controlSize(.small)
                Button("删除备注") { model.clearNote() }
                    .controlSize(.small)
                    .disabled(topic.note == nil)
            }

            TextField("https://…", text: $model.hyperlinkDraft)
                .textFieldStyle(.roundedBorder)
                .controlSize(.small)
            HStack {
                Button("应用链接") { model.applyHyperlink() }
                    .controlSize(.small)
                if let hyperlink = topic.hyperlink, let url = URL(string: hyperlink) {
                    Link("打开", destination: url)
                        .font(.system(size: 10))
                }
            }

            TextField("图片资源，如 xap:resources/image.png", text: $model.imageSourceDraft)
                .textFieldStyle(.roundedBorder)
                .controlSize(.small)
            Button("应用图片引用") { model.applyImageSource() }
                .controlSize(.small)

            HStack(spacing: 6) {
                TextField("附件名称", text: $model.attachmentTitleDraft)
                TextField("附件链接", text: $model.attachmentHrefDraft)
                Button("添加附件") { model.addAttachment() }
                    .controlSize(.small)
            }
            .textFieldStyle(.roundedBorder)
            .controlSize(.small)

            HStack(spacing: 6) {
                Picker("关系目标", selection: $model.relationshipTargetDraft) {
                    Text("选择目标主题").tag("")
                    ForEach(
                        model.topics.values
                            .filter { $0.id != topic.id }
                            .sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
                    ) { candidate in
                        Text(candidate.title).tag(candidate.id)
                    }
                }
                .pickerStyle(.menu)
                .controlSize(.small)
                Button("添加关系线") { model.addRelationship() }
                    .controlSize(.small)
            }

            HStack(spacing: 6) {
                TextField("外框范围", text: $model.boundaryRangeDraft)
                Button("添加外框") { model.addBoundary() }
                    .controlSize(.small)
            }
            .textFieldStyle(.roundedBorder)
            .controlSize(.small)

            HStack(spacing: 6) {
                TextField("概要范围", text: $model.summaryRangeDraft)
                TextField("概要标题", text: $model.summaryTitleDraft)
                Button("添加概要") { model.addSummary() }
                    .controlSize(.small)
            }
            .textFieldStyle(.roundedBorder)
            .controlSize(.small)
        }
    }

    private func capabilityChip(_ label: String, _ symbol: String) -> some View {
        Label(label, systemImage: symbol)
            .font(.system(size: 8.5, weight: .semibold))
            .padding(.horizontal, 6)
            .frame(height: 20)
            .background(Color.primary.opacity(0.08), in: Capsule())
    }

    private var documentStylePanel: some View {
        VStack(alignment: .leading, spacing: 7) {
            sectionHeader("DOCUMENT GRAPH")
            Picker("结构", selection: $model.graphDraft.structure) {
                Text("思维导图").tag(MindmapGraphStructureDto.mindMap)
                Text("右向逻辑图").tag(MindmapGraphStructureDto.logicRight)
                Text("左向逻辑图").tag(MindmapGraphStructureDto.logicLeft)
                Text("组织架构图").tag(MindmapGraphStructureDto.orgChart)
                Text("树形图").tag(MindmapGraphStructureDto.tree)
            }
            .pickerStyle(.menu)
            .controlSize(.small)
            Picker("连线", selection: $model.graphDraft.connectorKind) {
                Text("曲线").tag(MindmapConnectorKindDto.curved)
                Text("直线").tag(MindmapConnectorKindDto.straight)
                Text("直角折线").tag(MindmapConnectorKindDto.elbow)
                Text("圆角折线").tag(MindmapConnectorKindDto.roundedElbow)
            }
            .pickerStyle(.menu)
            .controlSize(.small)
            if model.graphDraft.connectorKind == .roundedElbow {
                HStack {
                    Text("拐角半径")
                    Slider(value: $model.graphDraft.cornerRadius, in: 0...48, step: 1)
                    Text("\(Int(model.graphDraft.cornerRadius))")
                        .font(.system(size: 9, design: .monospaced))
                        .frame(width: 24, alignment: .trailing)
                }
                .font(.system(size: 10))
            }
            Button("应用图结构") { model.applyDocumentStyle() }
                .buttonStyle(.bordered)
                .controlSize(.small)
        }
    }

    private var topicSemanticPanel: some View {
        VStack(alignment: .leading, spacing: 8) {
            sectionHeader("MARKERS · TODO · DATE")
            if !model.topicMarkers.isEmpty {
                FlowMarkerRow(markers: model.topicMarkers) { markerID in
                    model.removeMarker(markerID)
                }
            }

            HStack(spacing: 6) {
                Toggle(isOn: Binding(
                    get: { model.topicIsComplete },
                    set: { model.setTodoCompletion($0) }
                )) {
                    Text("TODO 完成")
                        .font(.system(size: 10))
                }
                .toggleStyle(.checkbox)
                Spacer()
                Button(model.topicIsComplete ? "设为未完成" : "设为完成") { model.toggleTodo() }
                    .controlSize(.mini)
            }

            HStack(spacing: 5) {
                Picker("优先级", selection: $model.priorityLevel) {
                    Text("无").tag(0)
                    ForEach(1...5, id: \.self) { level in
                        Text("P\(level)").tag(level)
                    }
                }
                .pickerStyle(.menu)
                .controlSize(.small)
                Button("应用") { model.applyPriority(model.priorityLevel) }
                    .controlSize(.mini)
            }

            HStack(spacing: 5) {
                Picker("任务进度", selection: $model.taskProgressMarkerID) {
                    Text("无").tag("")
                    Text("未开始").tag("task-start")
                    Text("25%").tag("task-quarter")
                    Text("50%").tag("task-half")
                    Text("75%").tag("task-3quar")
                    Text("完成").tag("task-done")
                    Text("暂停").tag("task-pause")
                }
                .pickerStyle(.menu)
                .controlSize(.small)
                Button("应用") { model.applyTaskProgress() }
                    .controlSize(.mini)
            }

            Menu("添加通用标记") {
                Button("红旗") { model.addMarker("flag-red") }
                Button("黄旗") { model.addMarker("flag-yellow") }
                Button("星标") { model.addMarker("star-yellow") }
                Button("警示") { model.addMarker("symbol-attention") }
                Button("标签") { model.addMarker("tag-red") }
            }
            .menuStyle(.borderlessButton)
            .controlSize(.small)

            HStack(spacing: 6) {
                DatePicker(
                    "",
                    selection: $model.dateDraft.date,
                    displayedComponents: model.dateDraft.precision == .dateOnly ? [.date] : [.date, .hourAndMinute]
                )
                .labelsHidden()
                Picker("", selection: $model.dateDraft.style) {
                    Text("ISO").tag(MindmapDateStyleDto.iso)
                    Text("中文").tag(MindmapDateStyleDto.chinese)
                    Text("English").tag(MindmapDateStyleDto.englishUs)
                    Text("系统").tag(MindmapDateStyleDto.system)
                }
                .labelsHidden()
                .pickerStyle(.menu)
                .controlSize(.small)
                Button("插入") { model.insertDate() }
                    .controlSize(.mini)
            }
            HStack(spacing: 6) {
                Picker("位置", selection: $model.dateDraft.target) {
                    Text("标题").tag(MindmapDateTargetDto.title)
                    Text("备注").tag(MindmapDateTargetDto.note)
                }
                .pickerStyle(.segmented)
                .controlSize(.mini)
                Picker("精度", selection: $model.dateDraft.precision) {
                    Text("日期").tag(MindmapDatePrecisionDto.dateOnly)
                    Text("分钟").tag(MindmapDatePrecisionDto.minutes)
                    Text("秒").tag(MindmapDatePrecisionDto.seconds)
                }
                .labelsHidden()
                .pickerStyle(.menu)
                .controlSize(.small)
            }
        }
    }

    private var topicFormatPanel: some View {
        VStack(alignment: .leading, spacing: 8) {
            sectionHeader("TEXT · NODE")
            HStack(spacing: 6) {
                TextField("字体族", text: $model.topicFormat.fontFamily)
                    .textFieldStyle(.plain)
                    .padding(.horizontal, 7)
                    .frame(height: 26)
                    .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 5))
                Stepper(value: $model.topicFormat.fontSize, in: 8...72, step: 1) {
                    Text("\(Int(model.topicFormat.fontSize)) pt")
                        .font(.system(size: 9, design: .monospaced))
                        .frame(width: 42, alignment: .trailing)
                }
                .controlSize(.mini)
            }
            HStack(spacing: 6) {
                Picker("", selection: $model.topicFormat.fontWeight) {
                    Text("Regular").tag("normal")
                    Text("Medium").tag("500")
                    Text("Semibold").tag("600")
                    Text("Bold").tag("bold")
                }
                .labelsHidden()
                .pickerStyle(.menu)
                .controlSize(.small)
                Toggle("I", isOn: $model.topicFormat.italic).toggleStyle(.button)
                Toggle("U", isOn: $model.topicFormat.underline).toggleStyle(.button)
                Toggle("S", isOn: $model.topicFormat.strike).toggleStyle(.button)
            }
            ColorPicker("文字", selection: colorBinding(\.textColorHex), supportsOpacity: false)
            ColorPicker("节点背景", selection: colorBinding(\.fillColorHex), supportsOpacity: false)
            ColorPicker("节点边框", selection: colorBinding(\.borderColorHex), supportsOpacity: false)
            HStack(spacing: 8) {
                Stepper(value: $model.topicFormat.borderWidth, in: 0...8, step: 0.5) {
                    Text("边框 \(model.topicFormat.borderWidth, specifier: "%.1f")")
                }
                Stepper(value: $model.topicFormat.cornerRadius, in: 0...32, step: 1) {
                    Text("圆角 \(Int(model.topicFormat.cornerRadius))")
                }
            }
            .font(.system(size: 9.5))
            .controlSize(.mini)
            HStack(spacing: 8) {
                Button("应用文字与节点格式") { model.applyTopicFormat() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                if model.hasUnappliedTopicFormat {
                    Text("预览中 · 点击应用保存")
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(.orange)
                }
            }
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 9, weight: .bold, design: .monospaced))
            .tracking(1.1)
            .foregroundStyle(.secondary)
    }

    private func colorBinding(_ keyPath: WritableKeyPath<MindmapTopicFormatDraft, String>) -> Binding<Color> {
        Binding(
            get: { Color(hex: model.topicFormat[keyPath: keyPath]) ?? .black },
            set: { color in
                if let hex = color.hexString {
                    model.topicFormat[keyPath: keyPath] = hex
                }
            }
        )
    }

    private var canvas: some View {
        GeometryReader { proxy in
            ZStack(alignment: .bottomTrailing) {
                industrialCanvas(size: proxy.size)
                    .onAppear { model.updateViewport(proxy.size) }
                    .onChange(of: proxy.size) { size in model.updateViewport(size) }
                if let editingID = model.editingID,
                   let node = model.layout.nodeMap[editingID],
                   let topic = model.topics[editingID] {
                    inlineEditor(topic: topic, node: node, size: proxy.size)
                }
                zoomBadge
                    .padding(14)
            }
        }
    }

    private func industrialCanvas(size: CGSize) -> some View {
        Canvas { context, canvasSize in
            let frameStartedAt = CFAbsoluteTimeGetCurrent()
            drawGrid(context: &context, size: canvasSize)
            var scene = context
            scene.translateBy(
                x: canvasSize.width / 2 + model.pan.width,
                y: canvasSize.height / 2 + model.pan.height
            )
            scene.scaleBy(x: model.zoom, y: model.zoom)
            let viewport = model.visibleViewportSelection(canvasSize: canvasSize)
            let visibleIndices = viewport.nodeIndices
            var renderedEdges = 0
            let denseOverview = model.zoom <= 0.12 || visibleIndices.count >= 400
            if denseOverview {
                renderedEdges = drawDenseOverviewEdges(
                    context: &scene,
                    canvasSize: canvasSize,
                    visibleNodeCount: visibleIndices.count
                )
                drawDenseOverviewNodes(
                    context: &scene,
                    visibleNodeIndices: visibleIndices,
                    canvasSize: canvasSize
                )
            } else {
                for index in viewport.edgeIndices {
                    let edge = model.layout.edges[index]
                    guard let topic = model.topics[edge.childID] else { continue }
                    drawEdge(context: &scene, edge: edge, colorHex: topic.style.accentHex, isComplete: topic.isComplete)
                    renderedEdges += 1
                }
                for index in visibleIndices {
                    let node = model.layout.nodes[index]
                    guard let topic = model.topics[node.id] else { continue }
                    drawNode(context: &scene, topic: topic, layout: node)
                }
            }
            for index in viewport.relationshipIndices {
                let relationship = model.relationships[index]
                guard let start = model.layout.nodeMap[relationship.end1ID],
                      let end = model.layout.nodeMap[relationship.end2ID],
                      model.relationshipCurveIntersectsViewport(start, end, canvasSize: canvasSize) else {
                    continue
                }
                drawRelationship(context: &scene, start: start, end: end)
            }
            for index in viewport.boundaryIndices {
                let boundary = model.boundaries[index]
                guard let node = model.layout.nodeMap[boundary.ownerID],
                      model.rectIntersectsViewport(
                          node.rect.insetBy(dx: -12, dy: -10),
                          canvasSize: canvasSize,
                          worldOverscan: 2
                      ) else { continue }
                drawBoundary(context: &scene, node: node)
            }
            for index in viewport.summaryIndices {
                let summary = model.summaries[index]
                guard let node = model.layout.nodeMap[summary.ownerID],
                      model.rectIntersectsViewport(
                          CGRect(
                              x: node.rect.minX - 16,
                              y: node.rect.maxY + 4,
                              width: 32,
                              height: 18
                          ),
                          canvasSize: canvasSize,
                          worldOverscan: 2
                      ) else { continue }
                drawSummary(context: &scene, node: node)
            }
            model.logCanvasFrame(
                startedAt: frameStartedAt,
                canvasSize: canvasSize,
                renderedNodes: visibleIndices.count,
                renderedEdges: renderedEdges
            )
        }
        .background(MindmapScrollZoomMonitor(model: model))
        .background(Color(red: 0.92, green: 0.91, blue: 0.875))
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 3)
                .onChanged { value in
                    if dragOrigin == nil {
                        dragOrigin = model.pan
                        model.cancelZoomAnimation()
                    }
                    let origin = dragOrigin ?? .zero
                    model.noteInteraction("pan")
                    model.pan = CGSize(
                        width: origin.width + value.translation.width,
                        height: origin.height + value.translation.height
                    )
                }
                .onEnded { _ in dragOrigin = nil }
        )
        .gesture(
            MagnificationGesture()
                .onChanged { value in
                    if magnificationOrigin == nil {
                        magnificationOrigin = model.zoom
                        model.cancelZoomAnimation()
                    }
                    model.noteInteraction("zoom")
                    model.zoom = max(
                        MindmapEditorModel.minimumZoom,
                        min(MindmapEditorModel.maximumZoom, (magnificationOrigin ?? 1) * value)
                    )
                }
                .onEnded { _ in magnificationOrigin = nil }
        )
        .simultaneousGesture(
            SpatialTapGesture()
                .onEnded { value in
                    clearTextInputFocus()
                    let point = worldPoint(value.location, size: size)
                    if let node = model.layout.hitTest(point), let topic = model.topics[node.id] {
                        let hit = node.id
                        if toggleBadgeRect(for: node).contains(point) {
                            model.toggleCollapse(hit)
                        } else if topic.hasTodo && todoCheckboxRect(for: node).contains(point) {
                            model.select(hit)
                            model.toggleTodo()
                        } else {
                            model.select(hit)
                        }
                    }
                }
        )
        .simultaneousGesture(
            SpatialTapGesture(count: 2)
                .onEnded { value in
                    clearTextInputFocus()
                    let point = worldPoint(value.location, size: size)
                    if let node = model.layout.hitTest(point), let topic = model.topics[node.id] {
                        let hit = node.id
                        if toggleBadgeRect(for: node).contains(point) {
                            model.select(hit)
                            model.toggleCollapse(hit)
                        } else if topic.hasTodo && todoCheckboxRect(for: node).contains(point) {
                            model.select(hit)
                            model.toggleTodo()
                        } else {
                            model.beginEditing(hit)
                        }
                    }
                }
        )
    }

    private func updateTextInputFocus() {
        model.textInputFocused = searchFocused || inspectorTitleFocused || inlineEditorFocused
    }

    private func clearTextInputFocus() {
        searchFocused = false
        inspectorTitleFocused = false
        model.textInputFocused = false
        NSApp.keyWindow?.makeFirstResponder(nil)
    }

    private func inlineEditor(topic: MindmapTopic, node: MindmapNodeLayout, size: CGSize) -> some View {
        let rect = screenRect(node.rect, size: size)
        let lineCount = max(1, model.inlineTitle.split(separator: "\n", omittingEmptySubsequences: false).count)
        let style = model.previewTopicStyle(for: topic)
        let scaledFont = max(8, min(32, style.fontSize * max(0.25, model.zoom)))
        let editorHeight = max(rect.height, CGFloat(min(12, lineCount)) * 18 * max(0.6, model.zoom) + 14)
        return MindmapNativeTextView(
            text: Binding(
                get: { model.inlineTitle },
                set: { model.inlineTitle = $0 }
            ),
            focused: $inlineEditorFocused,
            fontSize: scaledFont,
            fontWeight: style.fontWeight,
            italic: style.italic,
            underline: style.underline,
            strike: style.strike,
            textColorHex: style.textColorHex,
            onCommit: { _ = model.commitInlineEdit() },
            onCancel: model.cancelInlineEdit
        )
            .frame(width: max(130, rect.width), height: editorHeight)
            .background(
                Color(red: 0.99, green: 0.985, blue: 0.96),
                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .stroke(Color(red: 0.72, green: 0.34, blue: 0.15), lineWidth: 2)
            )
            .position(x: rect.midX, y: rect.midY)
    }

    private func screenRect(_ rect: CGRect, size: CGSize) -> CGRect {
        CGRect(
            x: size.width / 2 + model.pan.width + rect.minX * model.zoom,
            y: size.height / 2 + model.pan.height + rect.minY * model.zoom,
            width: rect.width * model.zoom,
            height: rect.height * model.zoom
        )
    }

    private func toggleBadgeRect(for node: MindmapNodeLayout) -> CGRect {
        CGRect(
            x: node.rect.maxX - 26,
            y: node.rect.midY - 12,
            width: 24,
            height: 24
        )
    }

    private var zoomBadge: some View {
        Text("\(Int(model.zoom * 100))%")
            .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(.black.opacity(0.72), in: Capsule())
            .foregroundStyle(.white.opacity(0.8))
            .help("按住 Command 滚动鼠标滚轮缩放")
    }

    private func drawRelationship(
        context: inout GraphicsContext,
        start: MindmapNodeLayout,
        end: MindmapNodeLayout
    ) {
        let curve = model.relationshipCurveGeometry(start: start, end: end)
        var path = Path()
        path.move(to: curve.start)
        path.addQuadCurve(to: curve.end, control: curve.control)
        context.stroke(
            path,
            with: .color(Color(red: 0.22, green: 0.48, blue: 0.78).opacity(0.8)),
            style: StrokeStyle(lineWidth: model.relationshipStrokeWidth, dash: [6, 4])
        )
    }

    private func drawBoundary(context: inout GraphicsContext, node: MindmapNodeLayout) {
        let rect = node.rect.insetBy(dx: -12, dy: -10)
        let path = Path(roundedRect: rect, cornerRadius: 12)
        context.stroke(
            path,
            with: .color(Color(red: 0.76, green: 0.43, blue: 0.18).opacity(0.75)),
            style: StrokeStyle(lineWidth: 1.4, dash: [7, 4])
        )
    }

    private func drawSummary(context: inout GraphicsContext, node: MindmapNodeLayout) {
        let rect = CGRect(
            x: node.rect.minX - 16,
            y: node.rect.maxY + 4,
            width: 32,
            height: 18
        )
        let path = Path(roundedRect: rect, cornerRadius: 9)
        context.fill(
            path,
            with: .color(Color(red: 0.48, green: 0.31, blue: 0.72).opacity(0.16))
        )
        context.stroke(
            path,
            with: .color(Color(red: 0.48, green: 0.31, blue: 0.72).opacity(0.7)),
            lineWidth: 1
        )
        let label = context.resolve(
            Text("Σ")
                .font(.system(size: 10, weight: .bold, design: .rounded))
                .foregroundColor(Color(red: 0.35, green: 0.2, blue: 0.58))
        )
        context.draw(label, at: CGPoint(x: rect.midX, y: rect.midY))
    }

    private func drawGrid(context: inout GraphicsContext, size: CGSize) {
        let spacing = max(18, 36 * model.zoom)
        let offsetX = model.pan.width.truncatingRemainder(dividingBy: spacing)
        let offsetY = model.pan.height.truncatingRemainder(dividingBy: spacing)
        var path = Path()
        var x = offsetX - spacing
        while x < size.width {
            path.move(to: CGPoint(x: x, y: 0))
            path.addLine(to: CGPoint(x: x, y: size.height))
            x += spacing
        }
        var y = offsetY - spacing
        while y < size.height {
            path.move(to: CGPoint(x: 0, y: y))
            path.addLine(to: CGPoint(x: size.width, y: y))
            y += spacing
        }
        context.stroke(path, with: .color(.black.opacity(0.045)), lineWidth: 0.5)
    }

    private func drawEdge(
        context: inout GraphicsContext,
        edge: MindmapCoreSceneEdge,
        colorHex: String?,
        isComplete: Bool
    ) {
        let isVertical = model.renderedGraphDraft.structure == .orgChart
        let start = edge.start
        let end = edge.end

        var path = Path()
        path.move(to: start)
        switch model.renderedGraphDraft.connectorKind {
        case .straight:
            path.addLine(to: end)
        case .elbow:
            if isVertical {
                let midY = (start.y + end.y) / 2
                path.addLine(to: CGPoint(x: start.x, y: midY))
                path.addLine(to: CGPoint(x: end.x, y: midY))
            } else {
                let midX = (start.x + end.x) / 2
                path.addLine(to: CGPoint(x: midX, y: start.y))
                path.addLine(to: CGPoint(x: midX, y: end.y))
            }
            path.addLine(to: end)
        case .roundedElbow:
            appendRoundedElbow(to: &path, start: start, end: end, vertical: isVertical)
        case .curved, .unknown:
            if isVertical {
                let midY = (start.y + end.y) / 2
                path.addCurve(
                    to: end,
                    control1: CGPoint(x: start.x, y: midY),
                    control2: CGPoint(x: end.x, y: midY)
                )
            } else {
                let midX = (start.x + end.x) / 2
                path.addCurve(
                    to: end,
                    control1: CGPoint(x: midX, y: start.y),
                    control2: CGPoint(x: midX, y: end.y)
                )
            }
        }
        let color = Color(hex: model.renderedGraphDraft.connectorColor)
            ?? Color(hex: colorHex)
            ?? Color(red: 0.24, green: 0.25, blue: 0.24)
        context.stroke(
            path,
            with: .color(color.opacity(isComplete ? 0.28 : 0.58)),
            style: StrokeStyle(
                lineWidth: model.connectorLineWidth,
                lineCap: .round,
                lineJoin: .round,
                dash: connectorDash(model.renderedGraphDraft.connectorPattern)
            )
        )
    }

    private func connectorDash(_ pattern: String?) -> [CGFloat] {
        switch pattern?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "dash", "dashed": return [8, 5]
        case "dot", "dotted": return [2, 4]
        case "dash-dot", "dashdot": return [8, 4, 2, 4]
        default: return []
        }
    }

    private func appendRoundedElbow(to path: inout Path, start: CGPoint, end: CGPoint, vertical: Bool) {
        let requested = CGFloat(max(0, min(64, model.renderedGraphDraft.cornerRadius)))
        if vertical {
            let midY = (start.y + end.y) / 2
            let dx = end.x - start.x
            let dy = end.y - start.y
            let radius = min(requested, abs(dx) / 2, abs(dy) / 2)
            let xSign: CGFloat = dx >= 0 ? 1 : -1
            let ySign: CGFloat = dy >= 0 ? 1 : -1
            path.addLine(to: CGPoint(x: start.x, y: midY - ySign * radius))
            path.addQuadCurve(
                to: CGPoint(x: start.x + xSign * radius, y: midY),
                control: CGPoint(x: start.x, y: midY)
            )
            path.addLine(to: CGPoint(x: end.x - xSign * radius, y: midY))
            path.addQuadCurve(
                to: CGPoint(x: end.x, y: midY + ySign * radius),
                control: CGPoint(x: end.x, y: midY)
            )
            path.addLine(to: end)
        } else {
            let midX = (start.x + end.x) / 2
            let dx = end.x - start.x
            let dy = end.y - start.y
            let radius = min(requested, abs(dx) / 2, abs(dy) / 2)
            let xSign: CGFloat = dx >= 0 ? 1 : -1
            let ySign: CGFloat = dy >= 0 ? 1 : -1
            path.addLine(to: CGPoint(x: midX - xSign * radius, y: start.y))
            path.addQuadCurve(
                to: CGPoint(x: midX, y: start.y + ySign * radius),
                control: CGPoint(x: midX, y: start.y)
            )
            path.addLine(to: CGPoint(x: midX, y: end.y - ySign * radius))
            path.addQuadCurve(
                to: CGPoint(x: midX + xSign * radius, y: end.y),
                control: CGPoint(x: midX, y: end.y)
            )
            path.addLine(to: end)
        }
    }

    private func drawDenseOverviewEdges(
        context: inout GraphicsContext,
        canvasSize: CGSize,
        visibleNodeCount: Int
    ) -> Int {
        var path = Path()
        var count = 0
        let extremeOverview = visibleNodeCount >= 3_000 || model.zoom <= 0.05
        let retainedScene = model.retainedDenseScene()
        for tile in retainedScene.tiles
        where model.rectIntersectsViewport(tile.bounds, canvasSize: canvasSize) {
            path.addPath(extremeOverview ? tile.extremeEdges : tile.edges)
            count += tile.edgeCount
        }
        context.stroke(
            path,
            with: .color(Color(red: 0.24, green: 0.25, blue: 0.24).opacity(0.5)),
            lineWidth: 1
        )
        return count
    }

    private func drawDenseOverviewNodes(
        context: inout GraphicsContext,
        visibleNodeIndices: [Int],
        canvasSize: CGSize
    ) {
        var regular = Path()
        var roots = Path()
        var complete = Path()
        let extremeOverview = visibleNodeIndices.count >= 3_000 || model.zoom <= 0.05
        let retainedScene = model.retainedDenseScene()
        for tile in retainedScene.tiles
        where model.rectIntersectsViewport(tile.bounds, canvasSize: canvasSize) {
            regular.addPath(extremeOverview ? tile.regularExtremeNodes : tile.regularNodes)
            roots.addPath(extremeOverview ? tile.rootExtremeNodes : tile.rootNodes)
            complete.addPath(extremeOverview ? tile.completeExtremeNodes : tile.completeNodes)
        }
        context.fill(regular, with: .color(Color(red: 0.985, green: 0.98, blue: 0.95)))
        context.fill(complete, with: .color(Color(red: 0.86, green: 0.88, blue: 0.84)))
        if !extremeOverview {
            context.stroke(regular, with: .color(.black.opacity(0.18)), lineWidth: 0.8)
            context.stroke(complete, with: .color(.black.opacity(0.12)), lineWidth: 0.8)
        }
        context.fill(roots, with: .color(Color(red: 0.10, green: 0.105, blue: 0.11)))
        context.stroke(roots, with: .color(.black.opacity(0.6)), lineWidth: 1)

        var selected = Path()
        if let selectedID = model.selectedID,
           visibleNodeIndices.contains(where: { model.layout.nodes[$0].id == selectedID }),
           let node = model.layout.nodeMap[selectedID] {
            selected.addPath(
                extremeOverview
                    ? Path(node.rect)
                    : Path(
                        roundedRect: node.rect,
                        cornerRadius: max(0, min(4, node.rect.height / 2))
                    )
            )
        }
        context.fill(selected, with: .color(Color(red: 1.0, green: 0.93, blue: 0.82)))
        context.stroke(selected, with: .color(Color(red: 0.72, green: 0.34, blue: 0.15)), lineWidth: 1.6)
    }

    private func drawNode(context: inout GraphicsContext, topic: MindmapTopic, layout: MindmapNodeLayout) {
        let rect = layout.rect
        let style = model.previewTopicStyle(for: topic)
        let selected = model.selectedID == topic.id
        let isRoot = topic.parentID == nil
        let accent = Color(hex: style.accentHex) ?? Color(red: 0.72, green: 0.34, blue: 0.15)
        let fill = Color(hex: style.fillColorHex)
            ?? (isRoot
                ? Color(red: 0.10, green: 0.105, blue: 0.11)
                : Color(red: 0.985, green: 0.98, blue: 0.95))
        let textColor = Color(hex: style.textColorHex)
            ?? (isRoot ? .white : Color(red: 0.12, green: 0.125, blue: 0.12))
        let borderColor = Color(hex: style.borderColorHex)
            ?? (isRoot ? .black.opacity(0.65) : .black.opacity(0.16))
        let radius = CGFloat(style.cornerRadius ?? (topic.shapeClass?.contains("rounded") == true ? 8 : 3))
        let nodePath = Path(roundedRect: rect, cornerRadius: max(0, min(radius, rect.height / 2)))

        context.fill(nodePath, with: .color(fill.opacity(topic.isComplete ? 0.68 : 1)))
        if style.borderWidth > 0 {
            context.stroke(
                nodePath,
                with: .color(selected ? accent : borderColor.opacity(topic.isComplete ? 0.55 : 0.9)),
                lineWidth: selected ? 2.2 : max(0.6, min(4, style.borderWidth))
            )
        } else if selected {
            context.stroke(nodePath, with: .color(accent), lineWidth: 2.2)
        }

        if !isRoot && style.borderWidth <= 0 {
            context.fill(
                Path(roundedRect: CGRect(x: rect.minX, y: rect.minY + 5, width: 3, height: rect.height - 10), cornerRadius: 1.5),
                with: .color(accent.opacity(topic.isComplete ? 0.45 : 0.9))
            )
        }

        var markerX = rect.minX + 9
        if !topic.markers.isEmpty {
            let markerY = rect.minY + 4
            for marker in topic.markers.prefix(8) {
                let markerRect = CGRect(x: markerX, y: markerY, width: markerWidth(marker), height: 13)
                let markerColor = markerColor(marker)
                context.fill(Path(roundedRect: markerRect, cornerRadius: 4), with: .color(markerColor.opacity(0.92)))
                context.draw(
                    Text(marker.label)
                        .font(.system(size: 7.5, weight: .bold, design: .rounded))
                        .foregroundColor(.white),
                    at: CGPoint(x: markerRect.midX, y: markerRect.midY - 0.3),
                    anchor: .center
                )
                markerX += markerRect.width + 4
            }
        }

        let textStartX: CGFloat
        if topic.hasTodo {
            let checkboxRect = todoCheckboxRect(for: layout)
            context.fill(Path(roundedRect: checkboxRect, cornerRadius: 3), with: .color(topic.isComplete ? accent : fill))
            context.stroke(Path(roundedRect: checkboxRect, cornerRadius: 3), with: .color(accent), lineWidth: 1)
            if topic.isComplete {
                context.draw(
                    Text("✓").font(.system(size: 9, weight: .bold)).foregroundColor(.white),
                    at: CGPoint(x: checkboxRect.midX, y: checkboxRect.midY - 0.5),
                    anchor: .center
                )
            }
            textStartX = checkboxRect.maxX + 6
        } else {
            textStartX = rect.minX + 11
        }

        let font = topicFont(topic, isRoot: isRoot)
        var text = Text(topic.title)
            .font(font)
            .foregroundColor(textColor.opacity(topic.isComplete ? 0.58 : 1))
            .underline(style.underline)
            .strikethrough(style.strike || topic.isComplete)
        if topic.markers.isEmpty && topic.hasTodo {
            text = text.font(.system(size: max(9.5, min(14, style.fontSize * 0.9)), weight: fontWeight(style.fontWeight, root: isRoot)))
        }
        var textContext = context
        textContext.clip(to: nodePath)
        let textY: CGFloat = topic.markers.isEmpty ? rect.midY : rect.minY + 30
        let resolvedText = context.resolve(text)
        let alignment = style.alignment ?? "left"
        let textX: CGFloat
        switch alignment {
        case "center": textX = rect.midX
        case "right": textX = rect.maxX - 22
        default: textX = textStartX
        }
        context.draw(
            resolvedText,
            at: CGPoint(x: textX, y: textY),
            anchor: alignment == "center" ? .center : alignment == "right" ? .trailing : .leading
        )

        if topic.hasContentBadges {
            let symbols: [String] = [
                topic.imageSource == nil ? nil : "▧",
                topic.attachmentCount == 0 ? nil : "⌕",
                topic.note == nil ? nil : "≡",
                topic.hyperlink == nil ? nil : "↗",
                topic.summaryCount == 0 ? nil : "＋",
            ].compactMap { $0 }
            var badgeX = rect.maxX - 12
            for symbol in symbols.reversed().prefix(5) {
                context.draw(
                    Text(symbol)
                        .font(.system(size: 8.5, weight: .semibold, design: .monospaced))
                        .foregroundColor(textColor.opacity(0.62)),
                    at: CGPoint(x: badgeX, y: rect.maxY - 7),
                    anchor: .trailing
                )
                badgeX -= 12
            }
        }

        if topic.hasChildren {
            let badge = CGRect(x: rect.maxX - 18, y: rect.midY - 6, width: 12, height: 12)
            context.fill(Path(ellipseIn: badge), with: .color(accent.opacity(0.9)))
            let sign = model.collapsedIDs.contains(topic.id) ? "+" : "−"
            context.draw(
                Text(sign).font(.system(size: 8, weight: .bold)).foregroundColor(.white),
                at: CGPoint(x: badge.midX, y: badge.midY - 0.5),
                anchor: .center
            )
        }
    }

    private func topicFont(_ topic: MindmapTopic, isRoot: Bool) -> Font {
        let style = model.previewTopicStyle(for: topic)
        let size = max(9.5, min(24, style.fontSize * 0.86))
        let weight = fontWeight(style.fontWeight, root: isRoot)
        let family = style.fontFamily?.trimmingCharacters(in: .whitespacesAndNewlines)
        var font = family?.isEmpty == false
            ? Font.custom(family!, size: size).weight(weight)
            : Font.system(size: size, weight: weight, design: .rounded)
        if style.italic {
            font = font.italic()
        }
        return font
    }

    private func fontWeight(_ value: String?, root: Bool) -> Font.Weight {
        switch value?.lowercased() {
        case "bold", "700", "800", "900": return .bold
        case "600", "semibold": return .semibold
        case "500", "medium": return .medium
        case "300", "light": return .light
        default: return root ? .semibold : .medium
        }
    }

    private func markerWidth(_ marker: MindmapMarkerChip) -> CGFloat {
        marker.label.count <= 2 ? 21 : max(24, CGFloat(marker.label.count) * 7)
    }

    private func markerColor(_ marker: MindmapMarkerChip) -> Color {
        switch marker.id {
        case "flag-red", "priority-1": return Color(red: 0.73, green: 0.16, blue: 0.12)
        case "flag-yellow", "star-yellow", "priority-2": return Color(red: 0.82, green: 0.52, blue: 0.08)
        case "priority-3": return Color(red: 0.46, green: 0.42, blue: 0.18)
        case "task-done": return Color(red: 0.18, green: 0.52, blue: 0.31)
        case "task-pause": return Color(red: 0.43, green: 0.45, blue: 0.49)
        default:
            switch marker.family {
            case "priority": return Color(red: 0.72, green: 0.34, blue: 0.15)
            case "task": return Color(red: 0.23, green: 0.42, blue: 0.56)
            case "flag": return Color(red: 0.72, green: 0.22, blue: 0.18)
            case "star": return Color(red: 0.78, green: 0.56, blue: 0.10)
            case "people": return Color(red: 0.30, green: 0.48, blue: 0.36)
            case "symbol": return Color(red: 0.50, green: 0.31, blue: 0.58)
            default: return Color(red: 0.34, green: 0.36, blue: 0.38)
            }
        }
    }

    private func todoCheckboxRect(for node: MindmapNodeLayout) -> CGRect {
        let y = node.rect.midY - 7
        return CGRect(x: node.rect.minX + 9, y: y, width: 14, height: 14)
    }

    private func worldPoint(_ point: CGPoint, size: CGSize) -> CGPoint {
        CGPoint(
            x: (point.x - size.width / 2 - model.pan.width) / model.zoom,
            y: (point.y - size.height / 2 - model.pan.height) / model.zoom
        )
    }

    private var statusBar: some View {
        HStack(spacing: 12) {
            Circle()
                .fill(model.errorMessage == nil && model.sceneFailure == nil ? Color.green.opacity(0.85) : Color.orange)
                .frame(width: 6, height: 6)
            Text(model.sceneFailure ?? model.status)
                .lineLimit(1)
                .help(model.sceneFailure ?? model.status)
            Spacer()
            Text(model.document.sourceSha256.prefix(10))
                .font(.system(size: 9, design: .monospaced))
                .foregroundStyle(.tertiary)
            Text("Tab 子主题 · Enter 同级 · Space 编辑 · ⌘ 滚轮缩放")
                .foregroundStyle(.tertiary)
            Text("\(model.layout.order.count) visible")
            Text("Rust Core")
        }
        .font(.system(size: 10, weight: .medium, design: .monospaced))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 14)
        .frame(height: 30)
        .background(Color(nsColor: .windowBackgroundColor).opacity(0.58))
    }

    private func headerButton(
        _ symbol: String,
        _ help: String,
        enabled: Bool = true,
        action: @escaping () -> Void
    ) -> some View {
        MindmapHeaderToolbarButton(
            symbol: symbol,
            help: help,
            enabled: enabled,
            action: action
        )
    }

    private func metaRow(_ label: String, _ value: String) -> some View {
        GridRow {
            Text(label)
                .foregroundStyle(.secondary)
            Text(value)
                .foregroundStyle(.primary.opacity(0.9))
                .lineLimit(1)
        }
        .font(.system(size: 10.5, design: .monospaced))
    }
}

@MainActor
private struct MindmapHeaderToolbarButton: View {
    let symbol: String
    let help: String
    let enabled: Bool
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 12.5, weight: .medium))
                .frame(width: 28, height: 26)
                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                .background(
                    isHovering && enabled
                        ? Color.primary.opacity(0.09)
                        : Color.clear,
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
        }
        .buttonStyle(.plain)
        .foregroundStyle(enabled ? Color.primary.opacity(0.88) : Color.secondary.opacity(0.42))
        .disabled(!enabled)
        .onHover { isHovering = $0 }
        .help(help)
        .accessibilityLabel(help)
    }
}

/// HIG-aligned shell for a standalone Mindmap window.
///
/// The left navigator is a workspace surface shared by documents in the same
/// directory. Document tabs live only in the right content column, directly
/// above the editor toolbar, and macOS native window tabbing is disabled so
/// the tab strip can never span the sidebar/content boundary.
@MainActor
private struct KiteMindmapStandaloneWindowView: View {
    @ObservedObject var navigator: EditorNavigatorModel
    @ObservedObject var editor: MindmapEditorModel
    @AppStorage("KiteMindmapNavigatorVisible.v1") private var isSidebarVisible = true

    var body: some View {
        HStack(spacing: 0) {
            if isSidebarVisible {
                EditorNavigatorView(
                    model: navigator,
                    reservesTrafficLightSpace: false,
                    showsWindowTitleBar: false,
                    showsLocationBar: false,
                    showsNavigatorStatusBar: true,
                    showsFileTreeToolbar: true,
                    showsFileTreeActionBar: true,
                    showsDocumentChromeBar: true,
                    documentChromeBarHeight: 38,
                    fileTreeToolbarHeight: 38,
                    fileTreeActionBarHeight: 32,
                    reservesTrafficLightSpaceInFileTreeToolbar: false,
                    showsStatusBarPath: false,
                    usesUnifiedSidebarSurface: true,
                    minWidth: 260,
                    idealWidth: 300,
                    maxWidth: 360,
                    onToggleSidebar: {
                        withAnimation(.easeInOut(duration: 0.16)) {
                            isSidebarVisible = false
                        }
                    }
                )
                Rectangle()
                    .fill(Color.primary.opacity(0.10))
                    .frame(width: 0.5)
                    .ignoresSafeArea()
            }
            VStack(spacing: 0) {
                MindmapDocumentTabBar(
                    tabs: resolvedDocumentTabs,
                    activePath: editor.path,
                    reservesTrafficLightSpace: !isSidebarVisible,
                    showsSidebarToggle: !isSidebarVisible,
                    toggleSidebar: {
                        withAnimation(.easeInOut(duration: 0.16)) {
                            isSidebarVisible = true
                        }
                    },
                    activate: { path in
                        KiteMindmapWindowController.activateDocumentTab(path: path)
                    },
                    close: { path in
                        KiteMindmapWindowController.closeDocumentTab(path: path)
                    },
                    add: {
                        KiteMindmapWindowController.chooseAndOpen()
                    }
                )
                KiteMindmapEditorView(
                    model: editor,
                    embedsInWorkbench: true,
                    documentPathBarNavigator: navigator,
                    showsDocumentTitleInHeader: false
                )
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background {
            KiteGlassBackdrop()
        }
        .ignoresSafeArea(.container, edges: .top)
    }

    private var resolvedDocumentTabs: [MindmapDocumentTab] {
        let source = editor.documentTabs.isEmpty
            ? [MindmapDocumentTab(
                path: editor.path,
                title: editor.documentName,
                isActive: true
            )]
            : editor.documentTabs
        return source.map { tab in
            guard tab.path == editor.path else { return tab }
            return MindmapDocumentTab(
                path: tab.path,
                title: editor.documentName,
                isActive: true,
                isDirty: editor.hasUnsavedChanges,
                isReadOnly: editor.isReadOnly
            )
        }
    }
}

@MainActor
extension Notification.Name {
    static let kiteMindmapPerformanceExpandAll = Notification.Name(
        "KiteMindmapPerformanceExpandAll"
    )
}

@MainActor
final class KiteMindmapWindowController: NSWindowController, NSWindowDelegate {
    private static let capability = KiteCapabilityClient(core: KiteCore())
    private static var controllers: [String: KiteMindmapWindowController] = [:]
    private static let sessionDefaultsKey = "KiteMindmapOpenDocuments.v1"
    private static var isTerminating = false
    private static var didRestoreSession = false
    private static weak var mostRecentController: KiteMindmapWindowController?
    private static var windowSession = MindmapWindowSession()
    private static var activeExportToken: MindmapExportCancellationToken?
    private let model: MindmapEditorModel
    private let navigator: EditorNavigatorModel
    private var keyMonitor: Any?
    private var externalChangeTimer: Timer?
    private var performanceObserver: NSObjectProtocol?
    private var menuTrackingObservers: [NSObjectProtocol] = []
    private var isTrackingMenu = false

    init(path: String) throws {
        let normalized = URL(fileURLWithPath: path).standardizedFileURL.path
        let editorModel = try MindmapEditorModel(
            path: normalized,
            capability: KiteMindmapWindowController.capability,
            autosavesHistory: false
        )
        self.model = editorModel
        let title = URL(fileURLWithPath: normalized).lastPathComponent
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1_360, height: 860),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = title
        window.representedURL = URL(fileURLWithPath: normalized)
        window.titlebarAppearsTransparent = true
        window.titlebarSeparatorStyle = .none
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 900, height: 620)
        // Document tabs are rendered inside the right content column. Native
        // NSWindow tabbing would span the sidebar/content split and visually
        // compete with the window controls, so it is disabled explicitly.
        window.tabbingMode = .disallowed
        let workingDirectory = URL(fileURLWithPath: normalized).deletingLastPathComponent().path
        let activeFile = EditorNavigatorEntry(
            path: normalized,
            name: URL(fileURLWithPath: normalized).lastPathComponent,
            isDirectory: false,
            kindLabel: "XMind"
        )
        let navigator = KiteInteractionV2Integration.shared.navigator(
            tool: .mindmap,
            workingDirectory: workingDirectory,
            windowTitle: title,
            activeFile: activeFile
        )
        self.navigator = navigator
        window.contentViewController = NSHostingController(
            rootView: KiteMindmapStandaloneWindowView(
                navigator: navigator,
                editor: editorModel
            )
        )
        window.setFrameAutosaveName("KiteMindmapEditorWindow")
        super.init(window: window)
        window.delegate = self
        window.center()
        installMenuTrackingMonitor()
        installKeyboardMonitor()
        installExternalChangeMonitor()
        performanceObserver = NotificationCenter.default.addObserver(
            forName: .kiteMindmapPerformanceExpandAll,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                self?.model.expandAllDescendants()
            }
        }
    }

    deinit {
        if let performanceObserver {
            NotificationCenter.default.removeObserver(performanceObserver)
        }
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func open(path: String) {
        let normalized = MindmapPathIdentity.canonicalPath(path)
        if let existing = controllerMatching(url: URL(fileURLWithPath: normalized)) {
            let anchor = frontmostController()
            mostRecentController = existing
            windowSession.addTab(path: existing.model.path, sheetIndex: existing.model.sheetIndex)
            windowSession.activate(path: existing.model.path)
            persistWindowSession()
            presentDocumentWindow(
                existing,
                replacing: anchor === existing ? nil : anchor
            )
            refreshDocumentTabs()
            return
        }
        do {
            let anchor = frontmostController()
            let controller = try KiteMindmapWindowController(path: normalized)
            controllers[normalized] = controller
            windowSession.addTab(path: normalized, sheetIndex: 0)
            windowSession.activate(path: normalized)
            mostRecentController = controller
            persistWindowSession()
            presentDocumentWindow(controller, replacing: anchor)
            refreshDocumentTabs()
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "无法打开 Mindmap"
            alert.informativeText = error.localizedDescription
            alert.runModal()
        }
    }

    /// Present one document from the shared tab set in the same window slot.
    /// Each document keeps its own controller so dirty/undo/inspector state is
    /// isolated, while only one document surface and one shared sidebar are
    /// visible at a time.
    private static func presentDocumentWindow(
        _ controller: KiteMindmapWindowController,
        replacing anchor: KiteMindmapWindowController?
    ) {
        guard let window = controller.window else { return }
        if window.isMiniaturized {
            window.deminiaturize(nil)
        }
        if let anchor,
           anchor !== controller,
           let anchorWindow = anchor.window,
           anchorWindow !== window {
            if !anchorWindow.styleMask.contains(.fullScreen)
                && !window.styleMask.contains(.fullScreen) {
                window.setFrame(anchorWindow.frame, display: false)
            }
            anchorWindow.orderOut(nil)
            anchorWindow.isExcludedFromWindowsMenu = true
        }
        for other in controllers.values where other !== controller {
            guard let otherWindow = other.window,
                  otherWindow !== window,
                  otherWindow.isVisible else { continue }
            otherWindow.orderOut(nil)
            otherWindow.isExcludedFromWindowsMenu = true
        }
        window.isExcludedFromWindowsMenu = false
        controller.showWindow(nil)
        window.makeKeyAndOrderFront(nil)
        window.makeFirstResponder(window.contentView)
        NSApp.activate(ignoringOtherApps: true)
    }

    static func chooseAndOpen() {
        let panel = NSOpenPanel()
        panel.title = "打开 Mindmap 或文档"
        panel.prompt = "打开"
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedFileTypes = KitePlatform.mindmapOpenExtensions()
        guard panel.runModal() == .OK, let url = panel.url else { return }
        KiteMindmapDirectOpen.convertIfNeeded(sourcePath: url.path) { result in
            switch result {
            case .success(let outputPath):
                KiteMindmapWindowController.open(path: outputPath)
            case .failure(let error):
                KiteMindmapDirectOpen.presentError(error)
            }
        }
    }

    static func openSample() {
        guard let bundled = Bundle.main.url(
            forResource: "kite-rust-gpui-capability",
            withExtension: "xmind"
        ) else {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "找不到 Mindmap 示例"
            alert.informativeText = "应用包中缺少 kite-rust-gpui-capability.xmind。"
            alert.runModal()
            return
        }

        let support = FileManager.default.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        ).first!.appendingPathComponent("Kite/Mindmaps", isDirectory: true)
        try? FileManager.default.createDirectory(
            at: support,
            withIntermediateDirectories: true
        )
        let destination = support.appendingPathComponent("Kite Rust GPUI 能力地图.xmind")
        if !FileManager.default.fileExists(atPath: destination.path) {
            try? FileManager.default.copyItem(at: bundled, to: destination)
        }
        open(path: destination.path)
    }

    static func newDocument() {
        let panel = NSSavePanel()
        panel.title = "新建 XMind Mindmap"
        panel.prompt = "创建"
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = "未命名 Mindmap.xmind"
        if let type = UTType(filenameExtension: "xmind") {
            panel.allowedContentTypes = [type]
        }
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        if focusOpenController(for: destination) { return }

        let starter = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-mindmap-starter-\(UUID().uuidString).md")
        let markdown = "# 未命名主题\n\n从这里开始整理你的想法。\n"
        do {
            try markdown.write(to: starter, atomically: true, encoding: .utf8)
            defer { try? FileManager.default.removeItem(at: starter) }
            let sourceData = Data(markdown.utf8)
            let sourceSHA = SHA256.hash(data: sourceData)
                .map { String(format: "%02x", $0) }
                .joined()
            let options = MindmapConversionOptionsDto(
                preset: .structureFirst,
                splitContent: false,
                preserveOriginalParagraphs: true,
                mergeShortFragments: false,
                minFragmentChars: 2,
                maxTitleChars: 120,
                maxNodes: 10_000,
                maxDepth: 8,
                includeSourcePath: false,
                tableStrategy: .note,
                codeStrategy: .topicNote,
                imageStrategy: .topicLink
            )
            let result = try capability.mindmapImportConvert(
                sourcePath: starter.path,
                expectedSourceSha256: sourceSHA,
                outputPath: destination.path,
                overwriteExistingOutput: true,
                options: options,
                idempotencyKey: UUID().uuidString
            )
            open(path: result.outputPath)
        } catch {
            presentAlert(title: "无法新建 Mindmap", message: error.localizedDescription)
        }
    }

    static func saveKeyWindow() {
        frontmostController()?.model.saveCurrentContent()
    }

    static func saveAsKeyWindow() {
        guard let controller = frontmostController() else { return }
        let panel = NSSavePanel()
        panel.title = "另存为 XMind"
        panel.prompt = "存储"
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = controller.model.documentName
        if let type = UTType(filenameExtension: "xmind") {
            panel.allowedContentTypes = [type]
        }
        let oldPath = controller.model.path
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        let openPaths = controllers.values.map(\.model.path)
        switch MindmapTabPolicy.resolveSaveAs(
            destination: destination.path,
            currentPath: controller.model.path,
            openPaths: openPaths
        ) {
        case .currentDocument:
            controller.model.saveCurrentContent()
        case .openElsewhere(let existingPath):
            guard let existing = controllerMatching(
                url: URL(fileURLWithPath: existingPath)
            ) else { return }
            activateDocumentTab(path: existing.model.path)
            presentAlert(
                title: "目标文件已在 Kite 中打开",
                message: "已切换到现有文档标签页，未覆盖任何文件。请选择另一个另存为路径。"
            )
        case .available:
            guard let savedURL = controller.model.saveAs(to: destination) else { return }
            controller.didChangePath(from: oldPath, to: savedURL.path)
        }
    }

    static func exportKeyWindow(_ format: MindmapExportFormat) {
        guard let controller = frontmostController() else { return }
        if activeExportToken != nil { return }
        let panel = NSSavePanel()
        panel.title = format == .png ? "导出 PNG" : "导出 SVG"
        panel.prompt = "导出"
        panel.canCreateDirectories = true
        let base = (controller.model.documentName as NSString).deletingPathExtension
        panel.nameFieldStringValue = "\(base).\(format == .png ? "png" : "svg")"
        panel.allowedContentTypes = [format == .png ? .png : .svg]
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        let snapshot = controller.model.exportSnapshot
        let token = MindmapExportCancellationToken()
        activeExportToken = token
        controller.model.exportProgress = 0
        controller.model.status = "正在后台导出 \(destination.lastPathComponent)"
        DispatchQueue.global(qos: .userInitiated).async {
            let progress: (Double) -> Void = { value in
                DispatchQueue.main.async {
                    guard activeExportToken === token else { return }
                    controller.model.exportProgress = value
                }
            }
            let data: Data?
            switch format {
            case .png:
                data = MindmapExportRenderer.pngData(
                    snapshot: snapshot,
                    cancellation: token,
                    progress: progress
                )
            case .svg:
                data = MindmapExportRenderer.svgData(
                    snapshot: snapshot,
                    cancellation: token,
                    progress: progress
                )
            }
            var resultError: Error?
            if let data, !token.isCancelled {
                do {
                    try data.write(to: destination, options: .atomic)
                } catch {
                    resultError = error
                }
            }
            DispatchQueue.main.async {
                guard activeExportToken === token else { return }
                activeExportToken = nil
                controller.model.exportProgress = nil
                if token.isCancelled {
                    controller.model.status = "导出已取消"
                } else if let resultError {
                    controller.model.status = "导出失败"
                    presentAlert(title: "导出失败", message: resultError.localizedDescription)
                } else if data == nil {
                    controller.model.status = "导出失败"
                    presentAlert(
                        title: "导出失败",
                        message: "画布过大，无法导出图像"
                    )
                } else {
                    controller.model.status = "已导出 \(destination.lastPathComponent)"
                }
            }
        }
    }

    static func cancelExportKeyWindow() {
        guard let token = activeExportToken else { return }
        token.cancel()
        activeExportToken = nil
        frontmostController()?.model.exportProgress = nil
        frontmostController()?.model.status = "导出已取消"
    }

    static func printKeyWindow() {
        guard let controller = frontmostController(),
              let window = controller.window,
              let data = MindmapExportRenderer.pngData(snapshot: controller.model.exportSnapshot),
              let image = NSImage(data: data) else { return }
        let imageView = NSImageView(frame: NSRect(origin: .zero, size: image.size))
        imageView.image = image
        imageView.imageScaling = .scaleProportionallyUpOrDown
        let printInfo = NSPrintInfo.shared.copy() as? NSPrintInfo ?? NSPrintInfo.shared
        printInfo.horizontalPagination = .fit
        printInfo.verticalPagination = .fit
        printInfo.isHorizontallyCentered = true
        printInfo.isVerticallyCentered = true
        let operation = NSPrintOperation(view: imageView, printInfo: printInfo)
        operation.runModal(
            for: window,
            delegate: nil,
            didRun: nil,
            contextInfo: nil
        )
    }

    static func shareKeyWindow() {
        guard let controller = frontmostController(),
              let window = controller.window,
              let contentView = window.contentView,
              let data = MindmapExportRenderer.pngData(snapshot: controller.model.exportSnapshot) else {
            return
        }
        let base = (controller.model.documentName as NSString).deletingPathExtension
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(base)-\(UUID().uuidString).png")
        do {
            try data.write(to: url, options: .atomic)
            let picker = NSSharingServicePicker(items: [url])
            picker.show(
                relativeTo: NSRect(x: contentView.bounds.midX, y: contentView.bounds.midY, width: 1, height: 1),
                of: contentView,
                preferredEdge: .minY
            )
        } catch {
            presentAlert(title: "无法共享", message: error.localizedDescription)
        }
    }

    static func restoreSessionIfNeeded() {
        guard !didRestoreSession else { return }
        didRestoreSession = true
        let plan = loadWindowSession().restorePlan(
            canonicalPath: { MindmapPathIdentity.canonicalPath($0) },
            pathExists: { FileManager.default.fileExists(atPath: $0) },
            sameFile: { lhs, rhs in
                MindmapPathIdentity.sameFile(
                    URL(fileURLWithPath: lhs),
                    URL(fileURLWithPath: rhs)
                )
            }
        )
        applyRestorePlan(plan, showMissingWarning: true)
    }

    private static func applyRestorePlan(
        _ plan: MindmapWindowRestorePlan,
        showMissingWarning: Bool
    ) {
        let plannedActivePath = plan.session.activePath
        windowSession = plan.session
        persistWindowSession()
        for tab in plan.session.tabs {
            open(path: tab.path)
            if let controller = controllerMatching(url: URL(fileURLWithPath: tab.path)) {
                controller.model.selectSheet(tab.sheetIndex)
                windowSession.setSheet(
                    path: tab.path,
                    sheetIndex: controller.model.sheetIndex
                )
            }
        }
        persistWindowSession()
        if let activePath = plannedActivePath,
           FileManager.default.fileExists(atPath: activePath) {
            activateDocumentTab(path: activePath)
        }
        if showMissingWarning, !plan.missingPaths.isEmpty {
            let missingPaths = plan.missingPaths
            DispatchQueue.main.async {
                presentRestoreWarning(missingPaths)
            }
        }
    }

    static func prepareForTermination() {
        isTerminating = true
        for controller in controllers.values {
            windowSession.addTab(path: controller.model.path, sheetIndex: controller.model.sheetIndex)
        }
        if let active = frontmostController()?.model.path {
            windowSession.activePath = active
        }
        persistWindowSession()
    }

    static func configureAcceptanceState(sheetIndex: Int?, beginEditing: Bool) {
        guard let controller = frontmostController() else { return }
        if let sheetIndex {
            controller.model.selectSheet(sheetIndex)
        }
        if beginEditing {
            controller.model.beginEditingSelected()
        }
    }

    private struct TabsIsolationFailure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private static func requireScenario(
        _ condition: @autoclosure () -> Bool,
        _ message: String
    ) throws {
        if !condition() {
            throw TabsIsolationFailure(message: message)
        }
    }

    private static func scenarioController(
        for path: String,
        label: String
    ) throws -> KiteMindmapWindowController {
        let canonical = MindmapPathIdentity.canonicalPath(path)
        guard let controller = controllerMatching(
            url: URL(fileURLWithPath: canonical)
        ) else {
            throw TabsIsolationFailure(message: "\(label) controller was not opened: \(canonical)")
        }
        return controller
    }

    /// Exercises the three-document tab contract without synthetic mouse input.
    /// Dirty, undo, Inspector and sheet state are mutated through the same model
    /// entry points the SwiftUI controls call.
    static func runTabsIsolationScenario(
        primaryPath: String,
        secondaryPath: String,
        tertiaryPath: String
    ) {
        do {
            let primary = try scenarioController(for: primaryPath, label: "primary")
            let secondary = try scenarioController(for: secondaryPath, label: "secondary")
            let tertiary = try scenarioController(for: tertiaryPath, label: "tertiary")
            try requireScenario(
                controllers.count == 3,
                "expected exactly three editable document controllers, got \(controllers.count)"
            )
            try requireScenario(
                Set([primary.model.path, secondary.model.path, tertiary.model.path]).count == 3,
                "the three acceptance documents did not resolve to distinct identities"
            )
            let initialDirtyStates = [
                ("primary", primary),
                ("secondary", secondary),
                ("tertiary", tertiary),
            ].map { label, controller in
                "\(label)[dirty=\(controller.model.hasUnsavedChanges), "
                    + "documentDirty=\(controller.model.documentDirty), "
                    + "editing=\(controller.model.editingID != nil), "
                    + "status=\(controller.model.status)]"
            }.joined(separator: "; ")
            try requireScenario(
                !primary.model.hasUnsavedChanges
                    && !secondary.model.hasUnsavedChanges
                    && !tertiary.model.hasUnsavedChanges,
                "documents opened dirty before any acceptance edit: \(initialDirtyStates)"
            )
            guard let primaryRoot = primary.model.rootID,
                  let secondaryRoot = secondary.model.rootID,
                  let tertiaryRoot = tertiary.model.rootID else {
                throw TabsIsolationFailure(message: "an acceptance document had no root topic")
            }
            let primaryOriginalNote = primary.model.topics[primaryRoot]?.note
            let tertiaryOriginalNote = tertiary.model.topics[tertiaryRoot]?.note

            primary.model.select(primaryRoot)
            primary.model.titleDraft = "Issue 295 primary root"
            primary.model.renameSelected()
            primary.model.noteDraft = "Primary inspector note"
            primary.model.applyNote()

            secondary.model.select(secondaryRoot)
            secondary.model.noteDraft = "Secondary inspector note"
            secondary.model.applyNote()

            let primaryNote = primary.model.topics[primaryRoot]?.note
            let secondaryNote = secondary.model.topics[secondaryRoot]?.note
            let tertiaryNote = tertiary.model.topics[tertiaryRoot]?.note
            try requireScenario(primaryNote == "Primary inspector note", "primary Inspector note was not applied")
            try requireScenario(secondaryNote == "Secondary inspector note", "secondary Inspector note was not applied")
            try requireScenario(
                tertiaryNote == tertiaryOriginalNote,
                "tertiary document inherited another tab's Inspector note"
            )

            primary.model.beginEditing(primaryRoot)
            try requireScenario(
                primary.model.hasUnsavedChanges
                    && !secondary.model.hasUnsavedChanges
                    && !tertiary.model.hasUnsavedChanges,
                "active inline-edit dirty state leaked across tabs"
            )
            primary.model.cancelInlineEdit()
            try requireScenario(
                !primary.model.hasUnsavedChanges
                    && !secondary.model.hasUnsavedChanges
                    && !tertiary.model.hasUnsavedChanges,
                "cancelling the inline editor did not clear the primary dirty state"
            )
            try requireScenario(
                primary.model.undoDepth == 2
                    && secondary.model.undoDepth == 1
                    && tertiary.model.undoDepth == 0,
                "undo stacks were not isolated per document"
            )

            primary.model.undo()
            try requireScenario(
                primary.model.topics[primaryRoot]?.note == primaryOriginalNote,
                "undo in the primary tab did not restore its own prior content "
                    + "(note=\(String(describing: primary.model.topics[primaryRoot]?.note)) "
                    + "expected=\(String(describing: primaryOriginalNote)) "
                    + "depth=\(primary.model.undoDepth) "
                    + "status=\(primary.model.status) "
                    + "error=\(primary.model.errorMessage ?? "nil"))"
            )
            try requireScenario(
                secondary.model.topics[secondaryRoot]?.note == "Secondary inspector note",
                "undo in the primary tab changed the secondary document"
            )
            try requireScenario(
                tertiary.model.topics[tertiaryRoot]?.note == tertiaryOriginalNote
                    && tertiary.model.undoDepth == 0,
                "undo in the primary tab changed the clean tertiary document"
            )
            try requireScenario(
                primary.model.hasUnsavedChanges
                    && !secondary.model.hasUnsavedChanges
                    && !tertiary.model.hasUnsavedChanges,
                "undo dirty state leaked across tabs"
            )
            try requireScenario(
                secondary.model.noteDraft == "Secondary inspector note"
                    && tertiary.model.noteDraft.isEmpty,
                "Inspector draft state leaked across tabs"
            )

            guard primary.model.sheetTitles.count > 1 else {
                throw TabsIsolationFailure(message: "primary acceptance document needs at least two sheets")
            }
            primary.model.selectSheet(1)
            try requireScenario(primary.model.sheetIndex == 1, "primary sheet switch did not take effect")
            try requireScenario(
                secondary.model.sheetIndex == 0 && tertiary.model.sheetIndex == 0,
                "sheet selection leaked across tabs"
            )
            try requireScenario(
                secondary.model.selectedID == secondaryRoot,
                "sheet switching in the primary tab cleared another tab's selection"
            )

            let scratch = FileManager.default.temporaryDirectory
                .appendingPathComponent("kite-issue-295-\(UUID().uuidString)", isDirectory: true)
            try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: scratch) }
            let symlink = scratch.appendingPathComponent("secondary-symlink.xmind")
            let hardlink = scratch.appendingPathComponent("secondary-hardlink.xmind")
            let fresh = scratch.appendingPathComponent("fresh-target.xmind")
            try FileManager.default.createSymbolicLink(
                at: symlink,
                withDestinationURL: URL(fileURLWithPath: secondary.model.path)
            )
            try FileManager.default.linkItem(
                at: URL(fileURLWithPath: secondary.model.path),
                to: hardlink
            )

            open(path: symlink.path)
            try requireScenario(controllers.count == 3, "opening a symlink created a duplicate tab")
            try requireScenario(
                controllerMatching(url: symlink) === secondary,
                "symlink open did not resolve to the existing tab"
            )
            open(path: hardlink.path)
            try requireScenario(controllers.count == 3, "opening a hardlink created a duplicate tab")
            try requireScenario(
                controllerMatching(url: hardlink) === secondary,
                "hardlink open did not resolve to the existing tab"
            )
            try requireScenario(
                windowSession.activePath == secondary.model.path,
                "duplicate opens did not activate the existing tab"
            )

            let openPaths = controllers.values.map(\.model.path)
            let symlinkResolution = MindmapTabPolicy.resolveSaveAs(
                destination: symlink.path,
                currentPath: primary.model.path,
                openPaths: openPaths
            )
            let hardlinkResolution = MindmapTabPolicy.resolveSaveAs(
                destination: hardlink.path,
                currentPath: primary.model.path,
                openPaths: openPaths
            )
            try requireScenario(
                symlinkResolution == .openElsewhere(path: secondary.model.path),
                "Save As did not detect the symlink target as an open tab"
            )
            try requireScenario(
                hardlinkResolution == .openElsewhere(path: secondary.model.path),
                "Save As did not detect the hardlink target as an open tab"
            )
            try requireScenario(
                MindmapTabPolicy.resolveSaveAs(
                    destination: primary.model.path,
                    currentPath: primary.model.path,
                    openPaths: openPaths
                ) == .currentDocument,
                "Save As to the current document was not routed through the guarded save path"
            )
            try requireScenario(
                MindmapTabPolicy.resolveSaveAs(
                    destination: fresh.path,
                    currentPath: primary.model.path,
                    openPaths: openPaths
                ) == .available,
                "Save As to a fresh path was incorrectly treated as a conflict"
            )

            let secondaryBytesBefore = try Data(contentsOf: URL(fileURLWithPath: secondary.model.path))
            _ = MindmapTabPolicy.resolveSaveAs(
                destination: hardlink.path,
                currentPath: primary.model.path,
                openPaths: openPaths
            )
            let secondaryBytesAfter = try Data(contentsOf: URL(fileURLWithPath: secondary.model.path))
            try requireScenario(
                secondaryBytesBefore == secondaryBytesAfter,
                "Save As conflict resolution modified the existing document"
            )

            for controller in [primary, secondary, tertiary] {
                let expectedTitle = URL(fileURLWithPath: controller.model.path).lastPathComponent
                try requireScenario(
                    controller.window?.title == expectedTitle,
                    "window title drifted from the document tab title: \(controller.window?.title ?? "<nil>")"
                )
            }
            let documentTabCount = primary.model.documentTabs.count
            let visibleWindowCount = controllers.values.filter { $0.window?.isVisible == true }.count
            try requireScenario(
                documentTabCount == 3
                    && [primary, secondary, tertiary].allSatisfy {
                        $0.model.documentTabs.count == 3
                    },
                "expected three documents in the content-scoped tab strip, got \(documentTabCount)"
            )
            try requireScenario(
                primary.window?.tabbingMode == .disallowed
                    && primary.window?.tabbedWindows == nil,
                "native window tabbing must stay disabled so tabs never span the sidebar"
            )
            try requireScenario(
                visibleWindowCount == 1,
                "only the active document window may be visible, got \(visibleWindowCount)"
            )

            let report: [String: Any] = [
                "schema_version": 1,
                "issue": 295,
                "platform": "macos",
                "status": "passed",
                "captured_at": ISO8601DateFormatter().string(from: Date()),
                "window_tab_count": documentTabCount,
                "document_tab_titles": primary.model.documentTabs.map(\.title),
                "window_tab_style": "content-scoped",
                "active_tab": secondary.model.documentName,
                "documents": [
                    [
                        "path": primary.model.path,
                        "title": primary.model.documentName,
                        "sheet_index": primary.model.sheetIndex,
                        "sheet_count": primary.model.sheetTitles.count,
                        "dirty": primary.model.hasUnsavedChanges,
                        "undo_depth": primary.model.undoDepth,
                        "selected_id": primary.model.selectedID ?? "",
                    ],
                    [
                        "path": secondary.model.path,
                        "title": secondary.model.documentName,
                        "sheet_index": secondary.model.sheetIndex,
                        "sheet_count": secondary.model.sheetTitles.count,
                        "dirty": secondary.model.hasUnsavedChanges,
                        "undo_depth": secondary.model.undoDepth,
                        "selected_id": secondary.model.selectedID ?? "",
                    ],
                    [
                        "path": tertiary.model.path,
                        "title": tertiary.model.documentName,
                        "sheet_index": tertiary.model.sheetIndex,
                        "sheet_count": tertiary.model.sheetTitles.count,
                        "dirty": tertiary.model.hasUnsavedChanges,
                        "undo_depth": tertiary.model.undoDepth,
                        "selected_id": tertiary.model.selectedID ?? "",
                    ],
                ],
                "checks": [
                    "distinct_document_tabs": true,
                    "dirty_state_isolated": true,
                    "undo_state_isolated": true,
                    "inspector_state_isolated": true,
                    "sheet_state_isolated": true,
                    "symlink_duplicate_activated_existing": true,
                    "hardlink_duplicate_activated_existing": true,
                    "save_as_symlink_collision_refused": true,
                    "save_as_hardlink_collision_refused": true,
                    "save_as_current_document_guarded": true,
                    "window_titles_match_tabs": true,
                    "content_scoped_tab_strip": true,
                    "native_window_tabbing_disabled": true,
                    "only_one_visible_document_window": true,
                ],
            ]
            KiteAcceptanceCapture.writeReport(report)
        } catch {
            KiteAcceptanceCapture.fail(
                "issue 295 macOS tab isolation failed: \(error.localizedDescription)"
            )
        }
    }

    /// Replays the persisted-session restore path with real files and one
    /// deliberately missing path, without requiring a previous app process.
    static func runRestoreScenario(
        primaryPath: String,
        secondaryPath: String,
        tertiaryPath: String,
        missingPath: String
    ) {
        do {
            didRestoreSession = true
            var planned = MindmapWindowSession()
            planned.addTab(path: primaryPath, sheetIndex: 1)
            planned.addTab(path: secondaryPath, sheetIndex: 0)
            planned.addTab(path: tertiaryPath, sheetIndex: 0)
            planned.addTab(path: missingPath, sheetIndex: 0)
            planned.activate(path: secondaryPath)
            let plan = planned.restorePlan(
                canonicalPath: { MindmapPathIdentity.canonicalPath($0) },
                pathExists: { FileManager.default.fileExists(atPath: $0) },
                sameFile: { lhs, rhs in
                    MindmapPathIdentity.sameFile(
                        URL(fileURLWithPath: lhs),
                        URL(fileURLWithPath: rhs)
                    )
                }
            )
            try requireScenario(
                plan.missingPaths == [missingPath],
                "restore plan did not report the invalid path exactly once"
            )
            try requireScenario(
                plan.session.tabs.count == 3,
                "restore plan kept \(plan.session.tabs.count) tabs instead of three valid tabs"
            )
            applyRestorePlan(plan, showMissingWarning: false)
            try requireScenario(
                controllers.count == 3 && windowSession.tabs.count == 3,
                "restored session did not produce three document tabs "
                    + "(controllers=\(controllers.count), sessionTabs=\(windowSession.tabs.count), "
                    + "controllerPaths=\(controllers.keys.sorted()), "
                    + "sessionPaths=\(windowSession.tabs.map(\.path)))"
            )
            let primary = try scenarioController(for: primaryPath, label: "primary")
            let secondary = try scenarioController(for: secondaryPath, label: "secondary")
            let tertiary = try scenarioController(for: tertiaryPath, label: "tertiary")
            try requireScenario(
                primary.model.sheetIndex == 1,
                "restore did not reapply the primary tab's sheet index"
            )
            try requireScenario(
                secondary.model.sheetIndex == 0 && tertiary.model.sheetIndex == 0,
                "restore leaked the primary tab's sheet index"
            )
            try requireScenario(
                windowSession.activePath == secondary.model.path,
                "restore did not activate the recorded active tab"
            )
            let documentTabCount = primary.model.documentTabs.count
            try requireScenario(
                documentTabCount == 3
                    && primary.window?.tabbingMode == .disallowed
                    && primary.window?.tabbedWindows == nil,
                "restored session did not recreate three content-scoped document tabs"
            )
            let report: [String: Any] = [
                "schema_version": 1,
                "issue": 295,
                "platform": "macos",
                "status": "passed",
                "captured_at": ISO8601DateFormatter().string(from: Date()),
                "window_tab_count": documentTabCount,
                "document_tab_titles": primary.model.documentTabs.map(\.title),
                "window_tab_style": "content-scoped",
                "restored_tabs": windowSession.tabs.map {
                    ["path": $0.path, "sheet_index": $0.sheetIndex]
                },
                "missing_paths": plan.missingPaths,
                "duplicate_paths": plan.duplicatePaths,
                "active_path": windowSession.activePath ?? "",
                "primary_sheet_index": primary.model.sheetIndex,
                "checks": [
                    "invalid_path_reported": true,
                    "valid_tabs_restored": true,
                    "per_tab_sheet_restored": true,
                    "active_tab_restored": true,
                    "window_tab_count_is_three": true,
                    "content_scoped_tab_strip": true,
                    "native_window_tabbing_disabled": true,
                ],
            ]
            KiteAcceptanceCapture.writeReport(report)
        } catch {
            KiteAcceptanceCapture.fail(
                "issue 295 macOS session restore failed: \(error.localizedDescription)"
            )
        }
    }

    static func runReleaseAcceptanceScenario(mode: String) {
        guard let controller = frontmostController() else {
            KiteAcceptanceCapture.fail("release acceptance has no frontmost Mindmap window")
        }
        do {
            let report: [String: Any]
            switch mode {
            case "editor-full":
                let expectedTopics = ProcessInfo.processInfo.environment[
                    "KITE_MINDMAP_ACCEPTANCE_EXPECTED_TOPICS"
                ].flatMap(Int.init)
                report = try MindmapReleaseAcceptance.fullCapability(
                    model: controller.model,
                    expectedTopics: expectedTopics
                )
            case "editor-advanced":
                report = try MindmapReleaseAcceptance.advancedObjects(model: controller.model)
            default:
                KiteAcceptanceCapture.fail("unknown release acceptance mode: \(mode)")
            }
            KiteAcceptanceCapture.writeReport(report)
        } catch {
            KiteAcceptanceCapture.fail(error.localizedDescription)
        }
    }

    static func scheduleAcceptanceCaptureForFrontmost() {
        frontmostController()?.scheduleAcceptanceCapture()
    }

    static var isKeyWindowMindmap: Bool {
        NSApp.keyWindow?.windowController is KiteMindmapWindowController
    }

    func windowWillClose(_ notification: Notification) {
        if let keyMonitor {
            NSEvent.removeMonitor(keyMonitor)
        }
        keyMonitor = nil
        removeMenuTrackingMonitor()
        externalChangeTimer?.invalidate()
        externalChangeTimer = nil
        let canonicalPath = MindmapPathIdentity.canonicalPath(model.path)
        let closedActiveTab = KiteMindmapWindowController.windowSession.activePath == canonicalPath
            || window?.isKeyWindow == true
        KiteMindmapWindowController.controllers.removeValue(forKey: canonicalPath)
        if !KiteMindmapWindowController.isTerminating {
            KiteMindmapWindowController.windowSession.removeTab(path: canonicalPath)
            KiteMindmapWindowController.persistWindowSession()
        }
        KiteMindmapWindowController.refreshDocumentTabs()
        guard !KiteMindmapWindowController.isTerminating,
              closedActiveTab,
              let nextPath = KiteMindmapWindowController.windowSession.activePath,
              let next = KiteMindmapWindowController.controllerMatching(
                url: URL(fileURLWithPath: nextPath)
              ) else { return }
        DispatchQueue.main.async {
            KiteMindmapWindowController.activateDocumentTab(path: next.model.path)
        }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        Self.isTerminating || (confirmCloseDecision() && model.closeDocumentSession(discardDirty: model.hasUnsavedChanges))
    }

    static func confirmTermination() -> Bool {
        controllers.values.allSatisfy { $0.confirmCloseDecision() }
    }

    static func closeSessionsForTermination() -> Bool {
        controllers.values.allSatisfy { $0.model.closeDocumentSession(discardDirty: $0.model.hasUnsavedChanges) }
    }

    private func confirmCloseDecision() -> Bool {
        guard model.hasUnsavedChanges else { return true }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "关闭前保存 Mindmap 更改？"
        alert.informativeText = URL(fileURLWithPath: model.path).lastPathComponent
        alert.addButton(withTitle: "保存")
        alert.addButton(withTitle: "不保存")
        alert.addButton(withTitle: "取消").keyEquivalent = "\u{1b}"
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            return model.saveCurrentContent()
        case .alertSecondButtonReturn:
            return true
        default:
            return false
        }
    }

    func windowDidBecomeKey(_ notification: Notification) {
        KiteMindmapWindowController.windowSession.activate(path: model.path)
        KiteMindmapWindowController.persistWindowSession()
        syncNavigatorToCurrentDocument(reloadEntries: false)
        KiteMindmapWindowController.refreshDocumentTabs()
    }

    private func navigatorContextForCurrentDocument() -> EditorNavigatorContext {
        let fileName = model.documentName
        return EditorNavigatorContext(
            tool: .mindmap,
            windowTitle: fileName,
            workingDirectory: URL(fileURLWithPath: model.path).deletingLastPathComponent().path,
            activeFile: EditorNavigatorEntry(
                path: model.path,
                name: fileName,
                isDirectory: false,
                kindLabel: "XMind"
            ),
            locations: navigator.context.locations
        )
    }

    private func syncNavigatorToCurrentDocument(reloadEntries: Bool) {
        navigator.update(
            context: navigatorContextForCurrentDocument(),
            reloadEntries: reloadEntries
        )
        if !reloadEntries {
            navigator.focus(.activeFile)
        }
    }

    private func didChangePath(from oldPath: String, to path: String) {
        let normalized = MindmapPathIdentity.canonicalPath(path)
        KiteMindmapWindowController.controllers.removeValue(
            forKey: MindmapPathIdentity.canonicalPath(oldPath)
        )
        KiteMindmapWindowController.controllers[normalized] = self
        let fileName = URL(fileURLWithPath: normalized).lastPathComponent
        window?.title = fileName
        window?.representedURL = URL(fileURLWithPath: normalized)
        syncNavigatorToCurrentDocument(reloadEntries: true)
        KiteMindmapWindowController.windowSession.replacePath(
            from: MindmapPathIdentity.canonicalPath(oldPath),
            to: normalized,
            sheetIndex: model.sheetIndex
        )
        KiteMindmapWindowController.persistWindowSession()
        KiteMindmapWindowController.refreshDocumentTabs()
    }

    static func reopenForDockActivation() -> Bool {
        let activePathController = windowSession.activePath.flatMap { path in
            controllerMatching(url: URL(fileURLWithPath: path))
        }
        guard let controller = mostRecentController
            ?? activePathController
            ?? frontmostController() else { return false }
        presentDocumentWindow(controller, replacing: nil)
        return true
    }

    static func activateDocumentTab(path: String) {
        let normalized = MindmapPathIdentity.canonicalPath(path)
        guard let controller = controllerMatching(
            url: URL(fileURLWithPath: normalized)
        ) else {
            open(path: normalized)
            return
        }
        let anchor = frontmostController()
        mostRecentController = controller
        windowSession.addTab(
            path: controller.model.path,
            sheetIndex: controller.model.sheetIndex
        )
        windowSession.activate(path: controller.model.path)
        persistWindowSession()
        presentDocumentWindow(
            controller,
            replacing: anchor === controller ? nil : anchor
        )
        refreshDocumentTabs()
    }

    static func closeDocumentTab(path: String) {
        let normalized = MindmapPathIdentity.canonicalPath(path)
        guard let controller = controllerMatching(
            url: URL(fileURLWithPath: normalized)
        ), let window = controller.window else { return }
        if window.isVisible {
            window.performClose(nil)
        } else if controller.windowShouldClose(window) {
            window.close()
        }
    }

    static func updateSessionSheet(path: String, sheetIndex: Int) {
        windowSession.setSheet(path: path, sheetIndex: sheetIndex)
        persistWindowSession()
    }

    private func installExternalChangeMonitor() {
        externalChangeTimer = Timer.scheduledTimer(withTimeInterval: 1.25, repeats: true) {
            [weak self] _ in
            Task { @MainActor in
                self?.model.checkForExternalModification()
            }
        }
        if let externalChangeTimer {
            RunLoop.main.add(externalChangeTimer, forMode: .common)
        }
    }

    private func installMenuTrackingMonitor() {
        let center = NotificationCenter.default
        menuTrackingObservers = [
            center.addObserver(
                forName: NSMenu.didBeginTrackingNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                Task { @MainActor in
                    self?.isTrackingMenu = true
                }
            },
            center.addObserver(
                forName: NSMenu.didEndTrackingNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                Task { @MainActor in
                    self?.isTrackingMenu = false
                }
            },
        ]
    }

    private func removeMenuTrackingMonitor() {
        let center = NotificationCenter.default
        for observer in menuTrackingObservers {
            center.removeObserver(observer)
        }
        menuTrackingObservers.removeAll()
    }

    private func installKeyboardMonitor() {
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self,
                  event.window === self.window,
                  self.window?.isKeyWindow == true,
                  !self.isTrackingMenu,
                  NSApp.modalWindow == nil else { return event }

            let command = event.modifierFlags.contains(.command)
            let option = event.modifierFlags.contains(.option)
            let control = event.modifierFlags.contains(.control)
            let shift = event.modifierFlags.contains(.shift)
            let key = event.charactersIgnoringModifiers?.lowercased()

            // ⌘W closes the active document tab, keeping the remaining tab
            // group on screen. Native window tabbing is disabled, so this is
            // the single, predictable close affordance advertised by the strip.
            if command, !shift, !option, key == "w" {
                self.window?.performClose(nil)
                return nil
            }
            if command, !shift, !option,
               let key,
               let tabNumber = Int(key),
               (1...9).contains(tabNumber),
               self.model.documentTabs.indices.contains(tabNumber - 1) {
                KiteMindmapWindowController.activateDocumentTab(
                    path: self.model.documentTabs[tabNumber - 1].path
                )
                return nil
            }

            if self.model.textInputFocused
                || self.model.editingID != nil
                || !MindmapShortcutRouting.allowsTopicShortcut(
                    firstResponder: self.window?.firstResponder
                ) {
                return event
            }

            if command, key == "z" {
                shift ? self.model.redo() : self.model.undo()
                return nil
            }
            if command, key == "y" {
                self.model.redo()
                return nil
            }
            if command, key == "o" {
                KiteMindmapWindowController.chooseAndOpen()
                return nil
            }
            if command, shift, key == "s" {
                KiteMindmapWindowController.saveAsKeyWindow()
                return nil
            }
            if command, key == "s" {
                KiteMindmapWindowController.saveKeyWindow()
                return nil
            }
            if command, shift, key == "n" {
                self.model.applyNote()
                return nil
            }
            if command, key == "n" {
                KiteMindmapWindowController.newDocument()
                return nil
            }
            if command, key == "p" {
                KiteMindmapWindowController.printKeyWindow()
                return nil
            }
            if command, key == "f" {
                self.model.requestSearchFocus()
                return nil
            }
            if command, key == "0" {
                self.model.zoomReset()
                return nil
            }
            if command, key == "+" || (command && key == "=") {
                self.model.zoomIn()
                return nil
            }
            if command, key == "-" {
                self.model.zoomOut()
                return nil
            }
            if command, event.keyCode == 96 {
                self.model.fit()
                return nil
            }
            if command, event.keyCode == 115 {
                self.model.centerRoot()
                return nil
            }
            if command, option, key == "f" {
                self.model.toggleSidebar()
                return nil
            }
            if option, event.keyCode == 126 {
                self.model.moveSelectedUp()
                return nil
            }
            if option, event.keyCode == 125 {
                self.model.moveSelectedDown()
                return nil
            }
            if command, shift, event.keyCode == 36 || control, shift, event.keyCode == 36 {
                self.model.addParent()
                return nil
            }
            if command, key == "c", !option {
                self.model.copySelected()
                return nil
            }
            if command, key == "x" {
                self.model.cutSelected()
                return nil
            }
            if command, shift, key == "v" {
                self.model.pasteTextAsTopic()
                return nil
            }
            if command, key == "v" {
                self.model.pasteCopiedTopic()
                return nil
            }
            if command, option, key == "c" || command, option, key == "v" {
                self.model.status = "复制/粘贴样式尚未实现"
                return nil
            }
            if command, shift, key == "l" {
                self.model.status = "自由主题尚未实现"
                return nil
            }
            if command, key == "l" {
                self.model.addRelationship()
                return nil
            }
            if command, key == "b" {
                self.model.addBoundary()
                return nil
            }
            if command, key == "]" {
                self.model.addSummary()
                return nil
            }
            if command, key == "k" {
                self.model.applyHyperlink()
                return nil
            }
            if event.keyCode == 100 {
                self.model.toggleZenMode()
                return nil
            }

            switch event.keyCode {
            case 48:
                self.model.addChild()
                return nil
            case 36:
                if shift {
                    self.model.addSiblingBefore()
                } else {
                    self.model.addSibling()
                }
                return nil
            case 49, 120:
                self.model.beginEditingSelected()
                return nil
            case 51, 117:
                self.model.deleteSelected()
                return nil
            case 53:
                self.model.cancelInlineEdit()
                return nil
            case 123:
                self.model.moveSelection(.left)
                return nil
            case 124:
                self.model.moveSelection(.right)
                return nil
            case 125:
                self.model.moveSelection(.down)
                return nil
            case 126:
                self.model.moveSelection(.up)
                return nil
            default:
                if key == "/" {
                    self.model.toggleBranch()
                    return nil
                }
                if key == "*" {
                    self.model.expandAllDescendants()
                    return nil
                }
                return event
            }
        }
    }

    private func scheduleAcceptanceCapture() {
        guard let mode = KiteAcceptanceCapture.mode,
              ["editor", "editor-tabs", "editor-tabs-3", "editor-restore", "editor-sheet", "editor-edit", "editor-full", "editor-advanced"]
                .contains(mode),
              let window else { return }
        KiteAcceptanceCapture.waitUntilReady(window: window) { [weak self] in
            guard let self else { return false }
            return !self.model.layout.order.isEmpty
        }
    }

    static func acceptanceDocumentTabSnapshot(
        for window: NSWindow
    ) -> (count: Int, titles: [String])? {
        guard let controller = window.windowController as? KiteMindmapWindowController else {
            return nil
        }
        let tabs = controller.model.documentTabs
        if tabs.isEmpty {
            return (1, [controller.model.documentName])
        }
        return (tabs.count, tabs.map(\.title))
    }

    private static func frontmostController() -> KiteMindmapWindowController? {
        if let controller = NSApp.keyWindow?.windowController as? KiteMindmapWindowController {
            return controller
        }
        for window in NSApp.orderedWindows {
            if let controller = window.windowController as? KiteMindmapWindowController {
                return controller
            }
        }
        if let mostRecentController { return mostRecentController }
        return controllers.values.first { $0.window?.isVisible == true }
    }

    private static func controllerMatching(url: URL) -> KiteMindmapWindowController? {
        controllers.values.first { controller in
            MindmapPathIdentity.sameFile(
                URL(fileURLWithPath: controller.model.path),
                url
            )
        }
    }

    @discardableResult
    private static func focusOpenController(for url: URL) -> Bool {
        guard let existing = controllerMatching(url: url) else { return false }
        activateDocumentTab(path: existing.model.path)
        presentAlert(
            title: "目标文件已在 Kite 中打开",
            message: "已切换到现有文档标签页，未覆盖或重复注册该路径。"
        )
        return true
    }

    private static func loadWindowSession() -> MindmapWindowSession {
        if let data = UserDefaults.standard.data(forKey: sessionDefaultsKey),
           let session = try? JSONDecoder().decode(MindmapWindowSession.self, from: data) {
            return session
        }
        let legacyPaths = UserDefaults.standard.stringArray(forKey: sessionDefaultsKey) ?? []
        var migrated = MindmapWindowSession()
        for path in legacyPaths {
            migrated.addTab(path: MindmapPathIdentity.canonicalPath(path))
        }
        migrated.activePath = migrated.tabs.last?.path
        return migrated
    }

    private static func persistWindowSession() {
        guard let data = try? JSONEncoder().encode(windowSession) else { return }
        UserDefaults.standard.set(data, forKey: sessionDefaultsKey)
    }

    private static func presentAlert(title: String, message: String) {
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = title
        alert.informativeText = message
        alert.runModal()
    }

    private static func presentRestoreWarning(_ missingPaths: [String]) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "部分 Mindmap 文档未能恢复"
        let shown = missingPaths.prefix(5).map { "• \($0)" }.joined(separator: "\n")
        let remainder = missingPaths.count > 5
            ? "\n…以及另外 \(missingPaths.count - 5) 个路径。"
            : ""
        alert.informativeText = """
        以下路径已失效，已从本次会话移除：

        \(shown)\(remainder)
        """
        alert.addButton(withTitle: "好")
        alert.runModal()
    }

    private static func refreshDocumentTabs() {
        let controllersByPath = Dictionary(
            uniqueKeysWithValues: controllers.values.map {
                (MindmapPathIdentity.canonicalPath($0.model.path), $0)
            }
        )
        let controllerPaths = Set(controllersByPath.keys)
        var orderedPaths = windowSession.tabs.map(\.path).filter { controllerPaths.contains($0) }
        for path in controllerPaths.sorted() where !orderedPaths.contains(path) {
            orderedPaths.append(path)
        }
        let activePath = windowSession.activePath.map(MindmapPathIdentity.canonicalPath)
        for controller in controllers.values {
            controller.model.documentTabs = orderedPaths.compactMap { path in
                guard let candidate = controllersByPath[path] else { return nil }
                return MindmapDocumentTab(
                    path: path,
                    title: candidate.model.documentName,
                    isActive: path == activePath,
                    isDirty: candidate.model.hasUnsavedChanges,
                    isReadOnly: candidate.model.isReadOnly
                )
            }
        }
    }
}

private struct FlowMarkerRow: View {
    let markers: [MindmapMarkerChip]
    let remove: (String) -> Void

    private let columns = [GridItem(.adaptive(minimum: 68), spacing: 4, alignment: .leading)]

    var body: some View {
        LazyVGrid(columns: columns, alignment: .leading, spacing: 4) {
            ForEach(markers) { marker in
                HStack(spacing: 3) {
                    Text(marker.label)
                        .font(.system(size: 8.5, weight: .semibold, design: .monospaced))
                    Button {
                        remove(marker.id)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 6.5, weight: .bold))
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 6)
                .frame(height: 20)
                .background(Color.primary.opacity(0.08), in: Capsule())
            }
        }
    }
}

private extension MindmapGraphStructureDto {
    var supportedStructure: MindmapGraphStructureDto? {
        self == .unknown ? nil : self
    }
}

private extension MindmapConnectorKindDto {
    var supportedConnector: MindmapConnectorKindDto? {
        self == .unknown ? nil : self
    }
}

private extension Color {
    init?(hex: String?) {
        guard let hex else { return nil }
        let value = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard value.hasPrefix("#") else { return nil }
        let digits = String(value.dropFirst())
        let number: UInt64
        switch digits.count {
        case 6:
            guard let parsed = UInt64(digits, radix: 16) else { return nil }
            number = parsed << 8 | 0xFF
        case 8:
            guard let parsed = UInt64(digits, radix: 16) else { return nil }
            number = parsed
        default:
            return nil
        }
        self.init(
            red: Double((number >> 24) & 0xFF) / 255,
            green: Double((number >> 16) & 0xFF) / 255,
            blue: Double((number >> 8) & 0xFF) / 255,
            opacity: Double(number & 0xFF) / 255
        )
    }

    var hexString: String? {
        guard let color = NSColor(self).usingColorSpace(.sRGB) else { return nil }
        return String(
            format: "#%02X%02X%02X",
            Int(round(color.redComponent * 255)),
            Int(round(color.greenComponent * 255)),
            Int(round(color.blueComponent * 255))
        )
    }
}
