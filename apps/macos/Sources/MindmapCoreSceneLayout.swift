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
