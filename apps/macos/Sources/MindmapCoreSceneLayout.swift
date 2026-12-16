import CoreGraphics
import Foundation

struct MindmapCoreSceneNode: Equatable {
    let id: String
    let parentID: String?
    let depth: Int
    let detached: Bool
    let collapsed: Bool
    let rect: CGRect
}

struct MindmapCoreSceneEdge: Equatable {
    let parentID: String
    let childID: String
    let start: CGPoint
    let end: CGPoint
}

struct MindmapCoreSceneLayout: Equatable {
    let sheetIndex: Int
    let nodes: [MindmapCoreSceneNode]
    let nodeMap: [String: MindmapCoreSceneNode]
    let edges: [MindmapCoreSceneEdge]
    let edgesByChildID: [String: MindmapCoreSceneEdge]
    let bounds: CGRect
    let order: [String]
    let nodesByMinY: [Int]
    let maxNodeHeight: CGFloat
    let edgeIndicesByMinY: [Int]
    let maxEdgeHeight: CGFloat

    static let empty = Self(
        sheetIndex: 0,
        nodes: [],
        nodeMap: [:],
        edges: [],
        edgesByChildID: [:],
        bounds: .zero,
        order: [],
        nodesByMinY: [],
        maxNodeHeight: 0,
        edgeIndicesByMinY: [],
        maxEdgeHeight: 0
    )

    func visibleNodeIndices(
        canvasSize: CGSize,
        pan: CGSize,
        zoom: CGFloat,
        overscan: CGFloat
    ) -> [Int] {
        var visible: [Int] = []
        visibleNodeIndices(
            canvasSize: canvasSize,
            pan: pan,
            zoom: zoom,
            overscan: overscan,
            into: &visible
        )
        return visible
    }

    func visibleNodeIndices(
        canvasSize: CGSize,
        pan: CGSize,
        zoom: CGFloat,
        overscan: CGFloat,
        into visible: inout [Int]
    ) {
        visible.removeAll(keepingCapacity: true)
        guard canvasSize.width > 0, canvasSize.height > 0, !nodes.isEmpty else { return }
        let scale = max(0.01, zoom)
        let originX = canvasSize.width / 2 + pan.width
        let originY = canvasSize.height / 2 + pan.height
        let viewport = CGRect(
            x: (-overscan - originX) / scale,
            y: (-overscan - originY) / scale,
            width: (canvasSize.width + overscan * 2) / scale,
            height: (canvasSize.height + overscan * 2) / scale
        )
        let firstTop = viewport.minY - maxNodeHeight
        var low = 0
        var high = nodesByMinY.count
        while low < high {
            let middle = (low + high) / 2
            let node = nodes[nodesByMinY[middle]]
            if node.rect.minY < firstTop {
                low = middle + 1
            } else {
                high = middle
            }
        }
        visible.reserveCapacity(min(nodesByMinY.count - low, 2_000))
        for offset in low..<nodesByMinY.count {
            let index = nodesByMinY[offset]
            let node = nodes[index]
            if node.rect.minY > viewport.maxY { break }
            if node.rect.intersects(viewport) {
                visible.append(index)
            }
        }
        // Layout order defines z-order and hit order. Sorting only culled
        // candidates preserves both without copying the full scene.
        visible.sort()
    }

    func visibleEdgeIndices(
        canvasSize: CGSize,
        pan: CGSize,
        zoom: CGFloat,
        overscan: CGFloat,
        strokeOverscan: CGFloat
    ) -> [Int] {
        var visible: [Int] = []
        visibleEdgeIndices(
            canvasSize: canvasSize,
            pan: pan,
            zoom: zoom,
            overscan: overscan,
            strokeOverscan: strokeOverscan,
            into: &visible
        )
        return visible
    }

    func visibleEdgeIndices(
        canvasSize: CGSize,
        pan: CGSize,
        zoom: CGFloat,
        overscan: CGFloat,
        strokeOverscan: CGFloat,
        into visible: inout [Int]
    ) {
        visible.removeAll(keepingCapacity: true)
        guard canvasSize.width > 0, canvasSize.height > 0, !edges.isEmpty else { return }
        let scale = max(0.01, zoom)
        let originX = canvasSize.width / 2 + pan.width
        let originY = canvasSize.height / 2 + pan.height
        let viewport = CGRect(
            x: (-overscan - originX) / scale,
            y: (-overscan - originY) / scale,
            width: (canvasSize.width + overscan * 2) / scale,
            height: (canvasSize.height + overscan * 2) / scale
        ).insetBy(dx: -strokeOverscan, dy: -strokeOverscan)
        let firstTop = viewport.minY - maxEdgeHeight
        var low = 0
        var high = edgeIndicesByMinY.count
        while low < high {
            let middle = (low + high) / 2
            let edge = edges[edgeIndicesByMinY[middle]]
            if min(edge.start.y, edge.end.y) < firstTop {
                low = middle + 1
            } else {
                high = middle
            }
        }
        visible.reserveCapacity(min(edgeIndicesByMinY.count - low, 2_000))
        for offset in low..<edgeIndicesByMinY.count {
            let index = edgeIndicesByMinY[offset]
            let edge = edges[index]
            let top = min(edge.start.y, edge.end.y)
            if top > viewport.maxY { break }
            let edgeBounds = CGRect(
                x: min(edge.start.x, edge.end.x),
                y: top,
                width: abs(edge.end.x - edge.start.x),
                height: abs(edge.end.y - edge.start.y)
            ).insetBy(dx: -0.5, dy: -0.5)
            if edgeBounds.intersects(viewport) {
                visible.append(index)
            }
        }
        visible.sort()
    }

    /// Return the topmost node containing a world-space point. The vertical
    /// broad phase avoids scanning every node on large maps.
    func hitTest(_ point: CGPoint) -> MindmapCoreSceneNode? {
        guard !nodes.isEmpty else { return nil }
        let firstTop = point.y - maxNodeHeight
        var low = 0
        var high = nodesByMinY.count
        while low < high {
            let middle = (low + high) / 2
            let node = nodes[nodesByMinY[middle]]
            if node.rect.minY < firstTop {
                low = middle + 1
            } else {
                high = middle
            }
        }
        var bestIndex: Int?
        for offset in low..<nodesByMinY.count {
            let index = nodesByMinY[offset]
            let node = nodes[index]
            if node.rect.minY > point.y { break }
            if node.rect.contains(point), bestIndex.map({ index > $0 }) ?? true {
                bestIndex = index
            }
        }
        return bestIndex.map { nodes[$0] }
    }

    static func parse(sceneJSON: String) throws -> MindmapCoreSceneLayout {
        let document = try JSONDecoder().decode(SceneDocument.self, from: Data(sceneJSON.utf8))
        guard document.schemaVersion == 1, document.bounds.isValid else {
            throw ProjectionError.invalid("Core scene 版本或边界无效")
        }
        var nodes: [MindmapCoreSceneNode] = []
        var nodeMap: [String: MindmapCoreSceneNode] = [:]
        var maxNodeHeight: CGFloat = 0
        nodes.reserveCapacity(document.nodes.count)
        nodeMap.reserveCapacity(document.nodes.count)
        for node in document.nodes {
            guard !node.id.isEmpty, node.rect.isValid, nodeMap[node.id] == nil else {
                throw ProjectionError.invalid("Core scene 节点重复或无效：\(node.id)")
            }
            let projected = MindmapCoreSceneNode(
                id: node.id, parentID: node.parentId, depth: node.depth,
                detached: node.detached, collapsed: node.collapsed, rect: node.rect.cgRect
            )
            nodes.append(projected)
            nodeMap[node.id] = projected
            maxNodeHeight = max(maxNodeHeight, projected.rect.height)
        }
        var edgeList: [MindmapCoreSceneEdge] = []
        var edgesByChildID: [String: MindmapCoreSceneEdge] = [:]
        var maxEdgeHeight: CGFloat = 0
        edgeList.reserveCapacity(document.edges.count)
        edgesByChildID.reserveCapacity(document.edges.count)
        for edge in document.edges {
            guard let child = nodeMap[edge.childId], !child.detached,
                  child.parentID == edge.parentId, nodeMap[edge.parentId] != nil,
                  edgesByChildID[edge.childId] == nil, edge.start.isValid, edge.end.isValid else {
                throw ProjectionError.invalid("Core scene 连线或锚点无效：\(edge.childId)")
            }
            let projected = MindmapCoreSceneEdge(
                parentID: edge.parentId, childID: edge.childId,
                start: edge.start.cgPoint, end: edge.end.cgPoint
            )
            edgeList.append(projected)
            edgesByChildID[edge.childId] = projected
            maxEdgeHeight = max(maxEdgeHeight, abs(projected.start.y - projected.end.y))
        }
        for node in nodes where !node.detached && node.parentID != nil {
            guard edgesByChildID[node.id] != nil else {
                throw ProjectionError.invalid("Core scene 缺少连线：\(node.id)")
            }
        }
        let nodesByMinY = nodes.indices.sorted {
            nodes[$0].rect.minY == nodes[$1].rect.minY
                ? $0 < $1
                : nodes[$0].rect.minY < nodes[$1].rect.minY
        }
        let edgeIndicesByMinY = edgeList.indices.sorted {
            let left = min(edgeList[$0].start.y, edgeList[$0].end.y)
            let right = min(edgeList[$1].start.y, edgeList[$1].end.y)
            return left == right ? $0 < $1 : left < right
        }
        return MindmapCoreSceneLayout(
            sheetIndex: document.sheetIndex,
            nodes: nodes,
            nodeMap: nodeMap,
            edges: edgeList,
            edgesByChildID: edgesByChildID,
            bounds: document.bounds.cgRect,
            order: nodes.map(\.id),
            nodesByMinY: nodesByMinY,
            maxNodeHeight: maxNodeHeight,
            edgeIndicesByMinY: edgeIndicesByMinY,
            maxEdgeHeight: maxEdgeHeight
        )
    }

    enum ProjectionError: LocalizedError {
        case invalid(String)

        var errorDescription: String? {
            switch self {
            case .invalid(let message): return message
            }
        }
    }
}

private struct SceneDocument: Decodable {
    let schemaVersion: Int
    let sheetIndex: Int
    let bounds: SceneRect
    let nodes: [SceneNode]
    let edges: [SceneEdge]
}

private struct SceneNode: Decodable {
    let id: String
    let parentId: String?
    let depth: Int
    let collapsed: Bool
    let detached: Bool
    let rect: SceneRect
}

private struct SceneEdge: Decodable {
    let parentId: String
    let childId: String
    let start: ScenePoint
    let end: ScenePoint
}

private struct ScenePoint: Decodable {
    let x: CGFloat
    let y: CGFloat

    var isValid: Bool { x.isFinite && y.isFinite }
    var cgPoint: CGPoint { CGPoint(x: x, y: y) }
}

private struct SceneRect: Decodable {
    let x: CGFloat
    let y: CGFloat
    let width: CGFloat
    let height: CGFloat

    var isValid: Bool { x.isFinite && y.isFinite && width.isFinite && height.isFinite && width > 0 && height > 0 }
    var cgRect: CGRect { CGRect(x: x, y: y, width: width, height: height) }
}

enum MindmapViewportCulling {
    static func screenPoint(
        _ point: CGPoint,
        canvasSize: CGSize,
        pan: CGSize,
        zoom: CGFloat
    ) -> CGPoint {
        let scale = max(0.01, zoom)
        return CGPoint(
            x: canvasSize.width / 2 + pan.width + point.x * scale,
            y: canvasSize.height / 2 + pan.height + point.y * scale
        )
    }

    static func conservativeQuadraticBounds(
        start: CGPoint,
        control: CGPoint,
        end: CGPoint
    ) -> CGRect {
        let minX = min(start.x, control.x, end.x)
        let maxX = max(start.x, control.x, end.x)
        let minY = min(start.y, control.y, end.y)
        let maxY = max(start.y, control.y, end.y)
        return CGRect(x: minX, y: minY, width: maxX - minX, height: maxY - minY)
    }

    static func quadraticCurveIntersectsViewport(
        start: CGPoint,
        control: CGPoint,
        end: CGPoint,
        viewport: CGRect,
        strokeOverscan: CGFloat
    ) -> Bool {
        guard viewport.width > 0, viewport.height > 0 else { return false }
        let overscan = max(0, strokeOverscan)
        let bounds = conservativeQuadraticBounds(start: start, control: control, end: end)
        let expandedViewport = viewport.insetBy(dx: -overscan, dy: -overscan)
        return bounds.maxX >= expandedViewport.minX
            && bounds.minX <= expandedViewport.maxX
            && bounds.maxY >= expandedViewport.minY
            && bounds.minY <= expandedViewport.maxY
    }
}
