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

        let connectorContent = """
        [
          {
            "id": "one",
            "title": "One",
            "theme": {
              "centralTopic": {"properties": {
                "line-width": "3pt",
                "line-color": "#112233",
                "line-pattern": "dash"
              }}
            },
            "rootTopic": {
              "id": "root-one",
              "title": "Root One",
              "structureClass": "org.xmind.ui.logic.left",
              "style": {"properties": {"line-class": "org.xmind.branchConnection.straight"}},
              "children": {"attached": [{"id": "child-one", "title": "Child"}]}
            }
          },
          {"id": "two", "title": "Two", "rootTopic": {"id": "root-two", "title": "Root Two"}}
        ]
        """
        do {
            let connector = try MindmapTreeCanonicalizer.parse(contentJSON: connectorContent)
            guard connector.connector.kind == "straight",
                  connector.connector.width == "3pt",
                  connector.connector.color == "#112233",
                  connector.connector.pattern == "dash" else {
                fail("Field-level connector inheritance regressed: \(connector.connector)")
            }
            let parsed = try MindmapTreeCanonicalizer.parse(
                contentJSON: connectorContent,
                sheetIndex: 99,
                clampSheetIndex: true
            )
            guard parsed.sheetIndex == 1,
                  parsed.sheetTitles == ["One", "Two"] else {
                fail("Clamped sheet parsing regressed: \(parsed.sheetIndex) \(parsed.sheetTitles)")
            }
        } catch {
            fail("Clamped multi-sheet parser failed: \(error)")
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

        guard layout.hitTest(CGPoint(x: -150, y: 0))?.id == "left" else {
            fail("Spatial hit testing did not resolve the topmost node")
        }
        var reusableVisibleBuffer = [99, 98, 97]
        layout.visibleNodeIndices(
            canvasSize: canvasSize,
            pan: .zero,
            zoom: 1,
            overscan: 80,
            into: &reusableVisibleBuffer
        )
        guard reusableVisibleBuffer == [0, 1] else {
            fail("Reusable viewport buffer did not preserve culling order")
        }

        let denseNodeCount = 5_000
        var denseNodes: [String] = []
        var denseEdges: [String] = []
        denseNodes.reserveCapacity(denseNodeCount)
        denseEdges.reserveCapacity(denseNodeCount - 1)
        denseNodes.append(
            #"{"id":"root","parentId":null,"depth":0,"rect":{"x":-100,"y":-20,"width":200,"height":40},"detached":false,"collapsed":false}"#
        )
        for index in 1..<denseNodeCount {
            let y = Double(index * 60)
            denseNodes.append(
                """
                {"id":"n\(index)","parentId":"root","depth":1,"rect":{"x":120,"y":\(y),"width":140,"height":40},"detached":false,"collapsed":false}
                """
            )
            denseEdges.append(
                """
                {"parentId":"root","childId":"n\(index)","start":{"x":100,"y":0},"end":{"x":120,"y":\(y + 20)}}
                """
            )
        }
        let denseJSON = """
        {"schemaVersion":1,"sheetIndex":0,"bounds":{"x":-100,"y":-20,"width":5000,"height":\(denseNodeCount * 60)},"nodes":[\(denseNodes.joined(separator: ","))],"edges":[\(denseEdges.joined(separator: ","))]}
        """
        let parseStarted = CFAbsoluteTimeGetCurrent()
        guard let denseLayout = try? MindmapCoreSceneLayout.parse(sceneJSON: denseJSON) else {
            fail("5,000-node compact scene failed to decode")
        }
        let parseMs = (CFAbsoluteTimeGetCurrent() - parseStarted) * 1_000
        var denseVisible: [Int] = []
        let cullStarted = CFAbsoluteTimeGetCurrent()
        for frame in 0..<400 {
            let panY = CGFloat(frame) * 12
            denseLayout.visibleNodeIndices(
                canvasSize: CGSize(width: 1_180, height: 760),
                pan: CGSize(width: 0, height: panY),
                zoom: 0.5,
                overscan: 80,
                into: &denseVisible
            )
        }
        let cullMs = (CFAbsoluteTimeGetCurrent() - cullStarted) * 1_000 / 400
        let hitStarted = CFAbsoluteTimeGetCurrent()
        for frame in 1..<401 {
            let worldY = CGFloat(frame) * 60 - 20 + 20
            guard denseLayout.hitTest(CGPoint(x: 150, y: worldY))?.id == "n\(frame)" else {
                fail("Spatial hit testing missed node \(frame) in a 5,000-node scene")
            }
        }
        let hitMs = (CFAbsoluteTimeGetCurrent() - hitStarted) * 1_000 / 400
        guard parseMs < 2_000, cullMs < 2, hitMs < 2 else {
            fail(String(format: "Dense scene budget missed: parse=%.2fms cull=%.3fms hit=%.3fms", parseMs, cullMs, hitMs))
        }
        print(String(format: "Mindmap dense scene smoke: parse=%.2fms cull=%.4fms hit=%.4fms", parseMs, cullMs, hitMs))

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
