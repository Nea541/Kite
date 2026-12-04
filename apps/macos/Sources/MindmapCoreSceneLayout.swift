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
    let edgesByChildID: [String: MindmapCoreSceneEdge]
    let bounds: CGRect
    let order: [String]

    static let empty = Self(sheetIndex: 0, nodes: [], nodeMap: [:], edgesByChildID: [:], bounds: .zero, order: [])

    static func parse(sceneJSON: String) throws -> MindmapCoreSceneLayout {
        let document = try JSONDecoder().decode(SceneDocument.self, from: Data(sceneJSON.utf8))
        guard document.schemaVersion == 1, document.bounds.isValid else {
            throw ProjectionError.invalid("Core scene 版本或边界无效")
        }
        var nodes: [MindmapCoreSceneNode] = []
        var nodeMap: [String: MindmapCoreSceneNode] = [:]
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
        }
        var edges: [String: MindmapCoreSceneEdge] = [:]
        edges.reserveCapacity(document.edges.count)
        for edge in document.edges {
            guard let child = nodeMap[edge.childId], !child.detached,
                  child.parentID == edge.parentId, nodeMap[edge.parentId] != nil,
                  edges[edge.childId] == nil, edge.start.isValid, edge.end.isValid else {
                throw ProjectionError.invalid("Core scene 连线或锚点无效：\(edge.childId)")
            }
            edges[edge.childId] = MindmapCoreSceneEdge(
                parentID: edge.parentId, childID: edge.childId,
                start: edge.start.cgPoint, end: edge.end.cgPoint
            )
        }
        for node in nodes where !node.detached && node.parentID != nil {
            guard edges[node.id] != nil else {
                throw ProjectionError.invalid("Core scene 缺少连线：\(node.id)")
            }
        }
        return MindmapCoreSceneLayout(
            sheetIndex: document.sheetIndex, nodes: nodes, nodeMap: nodeMap,
            edgesByChildID: edges, bounds: document.bounds.cgRect, order: nodes.map(\.id)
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
