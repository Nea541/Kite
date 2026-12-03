import Darwin
import Foundation

@main
struct MindmapCoreSceneLayoutSmoke {
    static func main() throws {
        let json = """
        {
          "schemaVersion": 1,
          "sheetIndex": 0,
          "sheetId": "sheet",
          "sheetTitle": "Sheet",
          "structure": "logic_left",
          "connector": "curved",
          "zoom": 1,
          "bounds": {"x": -260, "y": -40, "width": 520, "height": 120},
          "nodes": [
            {"id":"root","parentId":null,"depth":0,"title":"Root","rect":{"x":-80,"y":-20,"width":160,"height":40},"detached":false,"collapsed":false,"style":null,"markers":[],"hasNotes":false,"href":null},
            {"id":"left","parentId":"root","depth":1,"title":"Left","rect":{"x":-260,"y":-20,"width":140,"height":40},"detached":false,"collapsed":false,"style":null,"markers":[],"hasNotes":false,"href":null},
            {"id":"detached","parentId":null,"depth":0,"title":"Detached","rect":{"x":0,"y":80,"width":140,"height":40},"detached":true,"collapsed":false,"style":null,"markers":[],"hasNotes":false,"href":null}
          ],
          "edges": [
            {"parentId":"root","childId":"left","start":{"x":-80,"y":0},"end":{"x":-120,"y":0}}
          ]
        }
        """
        let scene = try MindmapCoreSceneLayout.parse(sceneJSON: json)
        guard scene.order == ["root", "left", "detached"],
              scene.nodeMap["left"]?.parentID == "root",
              scene.nodeMap["left"]?.rect.minX == -260,
              scene.nodeMap["detached"]?.detached == true,
              scene.edges == [
                MindmapCoreSceneEdge(
                    parentID: "root",
                    childID: "left",
                    start: MindmapCoreScenePoint(x: -80, y: 0),
                    end: MindmapCoreScenePoint(x: -120, y: 0)
                )
              ],
              scene.bounds.minX == -260 else {
            fail("Core scene JSON did not produce the expected left-layout viewport geometry")
        }
        let projected = try MindmapCoreSceneProjection.layout(
            sceneJSON: json,
            knownTopicIDs: ["root", "left", "detached"],
            rootID: "root"
        )
        guard projected.order == scene.order,
              projected.nodes["detached"]?.rect.midY == 100 else {
            fail("Core scene projection did not preserve node order and detached geometry")
        }
        do {
            _ = try MindmapCoreSceneProjection.layout(
                sceneJSON: json,
                knownTopicIDs: ["root", "detached"],
                rootID: "root"
            )
            fail("Core scene projection accepted a node absent from the canonical topic map")
        } catch let error as MindmapCoreSceneProjectionError {
            guard case .unknownTopic("left") = error else {
                fail("unexpected Core scene projection error: \(error)")
            }
        }

        let duplicate = json.replacingOccurrences(
            of: "\"id\":\"detached\"",
            with: "\"id\":\"left\""
        )
        do {
            _ = try MindmapCoreSceneLayout.parse(sceneJSON: duplicate)
            fail("Core scene parser accepted duplicate node IDs")
        } catch let error as MindmapCoreSceneProjectionError {
            guard case .duplicateNodeID("left") = error else {
                fail("unexpected duplicate-node error: \(error)")
            }
        }

        let canvasSize = CGSize(width: 1_000, height: 700)
        let viewport = CGRect(origin: .zero, size: canvasSize)
        let transformed = MindmapViewportCulling.screenPoint(
            CGPoint(x: 100, y: 50),
            canvasSize: canvasSize,
            pan: CGSize(width: 20, height: -10),
            zoom: 2
        )
        guard abs(transformed.x - 720) < 0.001,
              abs(transformed.y - 440) < 0.001 else {
            fail("Viewport culling did not use the canvas screen transform")
        }

        guard MindmapViewportCulling.quadraticCurveIntersectsViewport(
            start: CGPoint(x: -200, y: 350),
            control: CGPoint(x: 500, y: 40),
            end: CGPoint(x: 1_200, y: 350),
            viewport: viewport,
            strokeOverscan: 8
        ) else {
            fail("A relationship curve crossing the viewport was culled with both endpoints outside")
        }

        guard !MindmapViewportCulling.quadraticCurveIntersectsViewport(
            start: CGPoint(x: -400, y: -240),
            control: CGPoint(x: -250, y: -160),
            end: CGPoint(x: -300, y: -220),
            viewport: viewport,
            strokeOverscan: 8
        ) else {
            fail("A relationship curve fully outside the viewport was not culled")
        }

        let nearEdge = CGPoint(x: -3, y: 350)
        guard !MindmapViewportCulling.quadraticCurveIntersectsViewport(
            start: nearEdge,
            control: nearEdge,
            end: nearEdge,
            viewport: viewport,
            strokeOverscan: 0
        ),
        MindmapViewportCulling.quadraticCurveIntersectsViewport(
            start: nearEdge,
            control: nearEdge,
            end: nearEdge,
            viewport: viewport,
            strokeOverscan: 4
        ) else {
            fail("Relationship stroke overscan was not included in curve bounds")
        }

        print("Mindmap Core scene layout smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap Core scene layout smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
