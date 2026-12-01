import Darwin
import Foundation

@main
struct MindmapWindowSessionSmoke {
    static func main() throws {
        var session = MindmapWindowSession()
        session.addTab(path: "/b.xmind", sheetIndex: 2)
        session.addTab(path: "/a.xmind", sheetIndex: 0)
        session.activate(path: "/b.xmind")
        guard session.tabs.map(\.path) == ["/b.xmind", "/a.xmind"],
              session.activePath == "/b.xmind",
              session.tab(for: "/b.xmind")?.sheetIndex == 2 else {
            fail("tab order, active tab, or per-tab sheet was not retained")
        }
        session.setSheet(path: "/b.xmind", sheetIndex: 3)
        session.replacePath(from: "/b.xmind", to: "/c.xmind", sheetIndex: 4)
        guard session.tabs.map(\.path) == ["/c.xmind", "/a.xmind"],
              session.activePath == "/c.xmind",
              session.tab(for: "/c.xmind")?.sheetIndex == 4 else {
            fail("Save As path replacement lost tab order or sheet state")
        }
        let data = try JSONEncoder().encode(session)
        let decoded = try JSONDecoder().decode(MindmapWindowSession.self, from: data)
        guard decoded == session else { fail("session Codable round-trip drifted") }
        session.removeTab(path: "/c.xmind")
        guard session.tabs.map(\.path) == ["/a.xmind"], session.activePath == "/a.xmind" else {
            fail("closing the active tab did not select a stable neighbor")
        }
        print("Mindmap window session smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap window session smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
