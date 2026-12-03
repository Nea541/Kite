import CoreGraphics
import Foundation

struct MindmapCoreScenePoint: Equatable {
    let x: CGFloat
    let y: CGFloat
}

struct MindmapCoreSceneNode: Equatable {
    let id: String
    let parentID: String?
    let rect: CGRect
    let detached: Bool
    let collapsed: Bool
}

struct MindmapCoreSceneEdge: Equatable {
    let parentID: String
    let childID: String
    let start: MindmapCoreScenePoint
    let end: MindmapCoreScenePoint
}

struct MindmapCoreSceneLayout: Equatable {
    let nodes: [MindmapCoreSceneNode]
    let edges: [MindmapCoreSceneEdge]
    let order: [String]
    let bounds: CGRect

    var nodeMap: [String: MindmapCoreSceneNode] {
        Dictionary(uniqueKeysWithValues: nodes.map { ($0.id, $0) })
    }

    static func parse(sceneJSON: String) throws -> MindmapCoreSceneLayout {
        guard let data = sceneJSON.data(using: .utf8),
              let document = try? JSONDecoder().decode(SceneDocument.self, from: data) else {
            throw MindmapCoreSceneProjectionError.invalidSceneJSON
        }
        guard document.schemaVersion == 1 else {
            throw MindmapCoreSceneProjectionError.unsupportedSchemaVersion(document.schemaVersion)
        }
        guard document.bounds.isFinite,
              document.bounds.width >= 0,
              document.bounds.height >= 0 else {
            throw MindmapCoreSceneProjectionError.invalidBounds
        }
        var seenIDs = Set<String>()
        for node in document.nodes {
            guard !node.id.isEmpty else {
                throw MindmapCoreSceneProjectionError.emptyNodeID
            }
            guard seenIDs.insert(node.id).inserted else {
                throw MindmapCoreSceneProjectionError.duplicateNodeID(node.id)
            }
            guard node.rect.isFinite, node.rect.width >= 0, node.rect.height >= 0 else {
                throw MindmapCoreSceneProjectionError.invalidNodeRect(node.id)
            }
        }
        var seenEdges = Set<String>()
        for edge in document.edges {
            let key = "\(edge.parentId)\u{0}\(edge.childId)"
            guard seenEdges.insert(key).inserted else {
                throw MindmapCoreSceneProjectionError.duplicateEdge(
                    parentID: edge.parentId,
                    childID: edge.childId
                )
            }
        }
        let nodes = document.nodes.map { node in
            MindmapCoreSceneNode(
                id: node.id,
                parentID: node.parentId,
                rect: CGRect(
                    x: node.rect.x,
                    y: node.rect.y,
                    width: node.rect.width,
                    height: node.rect.height
                ),
                detached: node.detached,
                collapsed: node.collapsed
            )
        }
        return MindmapCoreSceneLayout(
            nodes: nodes,
            edges: document.edges.map { edge in
                MindmapCoreSceneEdge(
                    parentID: edge.parentId,
                    childID: edge.childId,
                    start: MindmapCoreScenePoint(x: edge.start.x, y: edge.start.y),
                    end: MindmapCoreScenePoint(x: edge.end.x, y: edge.end.y)
                )
            },
            order: nodes.map(\.id),
            bounds: CGRect(
                x: document.bounds.x,
                y: document.bounds.y,
                width: document.bounds.width,
                height: document.bounds.height
            )
        )
    }
}

enum MindmapCoreSceneProjectionError: LocalizedError, Equatable {
    case invalidSceneJSON
    case unsupportedSchemaVersion(UInt32)
    case invalidBounds
    case emptyNodeID
    case duplicateNodeID(String)
    case invalidNodeRect(String)
    case duplicateEdge(parentID: String, childID: String)
    case missingRoot(String)
    case unknownTopic(String)
    case unknownEdgeEndpoint(parentID: String, childID: String)
    case inconsistentEdgeParent(parentID: String, childID: String)

    var errorDescription: String? {
        switch self {
        case .invalidSceneJSON:
            return "Core scene JSON 无法解码"
        case .unsupportedSchemaVersion(let version):
            return "不支持的 Core scene schemaVersion \(version)"
        case .invalidBounds:
            return "Core scene bounds 无效"
        case .emptyNodeID:
            return "Core scene 包含空节点 ID"
        case .duplicateNodeID(let id):
            return "Core scene 节点 ID 重复：\(id)"
        case .invalidNodeRect(let id):
            return "Core scene 节点矩形无效：\(id)"
        case .duplicateEdge(let parentID, let childID):
            return "Core scene 连线重复：\(parentID) -> \(childID)"
        case .missingRoot(let id):
            return "Core scene 缺少根主题：\(id)"
        case .unknownTopic(let id):
            return "Core scene 引用了未知主题：\(id)"
        case .unknownEdgeEndpoint(let parentID, let childID):
            return "Core scene 连线引用未知主题：\(parentID) -> \(childID)"
        case .inconsistentEdgeParent(let parentID, let childID):
            return "Core scene 连线父主题不一致：\(parentID) -> \(childID)"
        }
    }
}

struct MindmapNodeLayout: Equatable {
    let id: String
    let rect: CGRect
    let parentID: String?
}

struct MindmapLayout: Equatable {
    let nodes: [String: MindmapNodeLayout]
    let order: [String]
    let bounds: CGRect
}

enum MindmapCoreSceneProjection {
    static func layout(
        sceneJSON: String,
        knownTopicIDs: Set<String>,
        rootID: String?
    ) throws -> MindmapLayout {
        let scene = try MindmapCoreSceneLayout.parse(sceneJSON: sceneJSON)
        if let rootID {
            guard scene.nodeMap[rootID] != nil else {
                throw MindmapCoreSceneProjectionError.missingRoot(rootID)
            }
        } else if !scene.nodes.isEmpty {
            throw MindmapCoreSceneProjectionError.missingRoot("")
        }
        for node in scene.nodes where !knownTopicIDs.contains(node.id) {
            throw MindmapCoreSceneProjectionError.unknownTopic(node.id)
        }
        for edge in scene.edges {
            guard let parent = scene.nodeMap[edge.parentID],
                  let child = scene.nodeMap[edge.childID] else {
                throw MindmapCoreSceneProjectionError.unknownEdgeEndpoint(
                    parentID: edge.parentID,
                    childID: edge.childID
                )
            }
            guard child.parentID == parent.id else {
                throw MindmapCoreSceneProjectionError.inconsistentEdgeParent(
                    parentID: edge.parentID,
                    childID: edge.childID
                )
            }
        }
        return MindmapLayout(
            nodes: Dictionary(uniqueKeysWithValues: scene.nodes.map { node in
                (
                    node.id,
                    MindmapNodeLayout(
                        id: node.id,
                        rect: node.rect,
                        parentID: node.parentID
                    )
                )
            }),
            order: scene.order,
            bounds: scene.bounds
        )
    }
}

private struct SceneDocument: Decodable {
    let schemaVersion: UInt32
    let bounds: SceneRect
    let nodes: [SceneNode]
    let edges: [SceneEdge]
}

private struct SceneNode: Decodable {
    let id: String
    let parentId: String?
    let rect: SceneRect
    let detached: Bool
    let collapsed: Bool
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
}

private struct SceneRect: Decodable {
    let x: CGFloat
    let y: CGFloat
    let width: CGFloat
    let height: CGFloat

    var isFinite: Bool {
        x.isFinite && y.isFinite && width.isFinite && height.isFinite
    }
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
