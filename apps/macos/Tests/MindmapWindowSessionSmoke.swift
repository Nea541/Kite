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

        var restoreSession = MindmapWindowSession()
        restoreSession.addTab(path: "/real/a.xmind", sheetIndex: 1)
        restoreSession.addTab(path: "/alias/a.xmind", sheetIndex: 7)
        restoreSession.addTab(path: "/missing/missing.xmind", sheetIndex: 4)
        restoreSession.addTab(path: "/real/b.xmind", sheetIndex: -1)
        restoreSession.activate(path: "/alias/a.xmind")
        let plan = restoreSession.restorePlan(
            canonicalPath: { path in
                path == "/alias/a.xmind" ? "/real/a.xmind" : path
            },
            pathExists: { !$0.contains("/missing/") },
            sameFile: { lhs, rhs in
                lhs == rhs || (lhs == "/real/a.xmind" && rhs == "/alias/a.xmind")
            }
        )
        guard plan.session.tabs.map(\.path) == ["/real/a.xmind", "/real/b.xmind"] else {
            fail("restore plan did not deduplicate aliases or drop missing tabs")
        }
        guard plan.session.tabs.map(\.sheetIndex) == [1, 0] else {
            fail("restore plan did not clamp per-tab sheet state")
        }
        guard plan.session.activePath == "/real/a.xmind" else {
            fail("restore plan did not map the active alias to the retained tab")
        }
        guard plan.missingPaths == ["/missing/missing.xmind"] else {
            fail("restore plan did not report the missing path for a user warning")
        }
        guard plan.duplicatePaths == ["/alias/a.xmind"] else {
            fail("restore plan did not report the collapsed duplicate path")
        }
        print("Mindmap window session smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap window session smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
