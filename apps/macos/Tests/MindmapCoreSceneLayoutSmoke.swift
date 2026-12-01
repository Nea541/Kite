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
          "edges": []
        }
        """
        guard let layout = MindmapCoreSceneLayout.parse(sceneJSON: json),
              layout.order == ["root", "left"],
              layout.nodeMap["left"]?.parentID == "root",
              layout.nodeMap["left"]?.rect.minX == -260,
              layout.bounds.minX == -260 else {
            fail("Core scene JSON did not produce the expected left-layout viewport geometry")
        }
        print("Mindmap Core scene layout smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap Core scene layout smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
