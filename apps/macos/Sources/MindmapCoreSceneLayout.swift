import CoreGraphics
import Foundation

struct MindmapCoreSceneNode {
    let id: String
    let parentID: String?
    let rect: CGRect
}

struct MindmapCoreSceneLayout {
    let nodes: [MindmapCoreSceneNode]
    let order: [String]
    let bounds: CGRect

    var nodeMap: [String: MindmapCoreSceneNode] {
        Dictionary(uniqueKeysWithValues: nodes.map { ($0.id, $0) })
    }

    static func parse(sceneJSON: String) -> MindmapCoreSceneLayout? {
        guard let data = sceneJSON.data(using: .utf8),
              let document = try? JSONDecoder().decode(SceneDocument.self, from: data) else {
            return nil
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
                )
            )
        }
        return MindmapCoreSceneLayout(
            nodes: nodes,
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

private struct SceneDocument: Decodable {
    let bounds: SceneRect
    let nodes: [SceneNode]
}

private struct SceneNode: Decodable {
    let id: String
    let parentId: String?
    let rect: SceneRect
}

private struct SceneRect: Decodable {
    let x: CGFloat
    let y: CGFloat
    let width: CGFloat
    let height: CGFloat
}
