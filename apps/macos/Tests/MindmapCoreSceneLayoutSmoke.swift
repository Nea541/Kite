import Darwin
import Foundation

@main
struct MindmapCoreSceneLayoutSmoke {
    static func main() {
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
            {"id":"left","parentId":"root","depth":1,"title":"Left","rect":{"x":-260,"y":-20,"width":140,"height":40},"detached":false,"collapsed":false,"style":null,"markers":[],"hasNotes":false,"href":null}
          ],
          "edges": [{"parentId":"root","childId":"left","start":{"x":-80,"y":0},"end":{"x":-120,"y":0}}]
        }
        """
        guard let layout = try? MindmapCoreSceneLayout.parse(sceneJSON: json),
              layout.edgesByChildID["left"]?.start == CGPoint(x: -80, y: 0),
              layout.edgesByChildID["left"]?.end == CGPoint(x: -120, y: 0),
              layout.order == ["root", "left"],
              layout.nodeMap["left"]?.parentID == "root",
              layout.nodeMap["left"]?.rect.minX == -260,
              layout.bounds.minX == -260 else {
            fail("Core scene JSON did not produce the expected left-layout viewport geometry")
        }

        let folded = """
        {
          "schemaVersion":1,"sheetIndex":0,
          "bounds":{"x":-260,"y":-40,"width":520,"height":120},
          "nodes":[
            {"id":"root","depth":0,"rect":{"x":-80,"y":-20,"width":160,"height":40},"detached":false,"collapsed":true},
            {"id":"left","parentId":"root","depth":1,"rect":{"x":30,"y":40,"width":140,"height":40},"detached":true,"collapsed":false}
          ],
          "edges":[]
        }
        """
        do {
            let content = """
            [{"id":"sheet","rootTopic":{"id":"root","children":{
              "attached":[{"id":"hidden"}], "detached":[{"id":"left"}]
            }}}]
            """
            let tree = try MindmapTreeCanonicalizer.parse(contentJSON: content)
            let projection = try MindmapCoreSceneLayout.parse(sceneJSON: folded)
            try projection.validate(tree: tree, collapsed: ["root"])
            guard projection.edgesByChildID.isEmpty, tree.detachedRootIDs == ["left"],
                  MindmapTopicClipboard.topicJSON(contentJSON: content, sheetIndex: 0, topicID: "left") != nil else {
                fail("Folded owner must not hide or connect the detached root")
            }
            assertRejects { try projection.validate(tree: tree, collapsed: []) }
        } catch {
            fail("Valid folded/detached projection rejected: \(error)")
        }
        assertRejects { _ = try MindmapCoreSceneLayout.parse(sceneJSON: "{") }
        assertRejects {
            _ = try MindmapCoreSceneLayout.parse(sceneJSON: json.replacingOccurrences(of: "\"childId\":\"left\"", with: "\"childId\":\"missing\""))
        }
        assertRejects {
            _ = try MindmapCoreSceneLayout.parse(sceneJSON: json.replacingOccurrences(of: "\"id\":\"left\"", with: "\"id\":\"root\""))
        }

        let canvasSize = CGSize(width: 1_000, height: 700)
        let viewport = CGRect(origin: .zero, size: canvasSize)
        let visibleNodes = layout.visibleNodeIndices(
            canvasSize: canvasSize,
            pan: .zero,
            zoom: 1,
            overscan: 80
        )
        let visibleEdges = layout.visibleEdgeIndices(
            canvasSize: canvasSize,
            pan: .zero,
            zoom: 1,
            overscan: 80,
            strokeOverscan: 4
        )
        guard visibleNodes == [0, 1], visibleEdges == [0],
              layout.edgeIndicesByMinY == [0] else {
            fail("Retained scene index did not preserve layout order during viewport culling")
        }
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

    private static func assertRejects(_ operation: () throws -> Void) {
        do {
            try operation()
            fail("Invalid Core projection unexpectedly accepted")
        } catch { }
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap Core scene layout smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
