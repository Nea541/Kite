import AppKit
import Darwin

@main
struct WindowWorkspaceExpansionSmoke {
    static func main() {
        let visible = NSRect(x: 0, y: 0, width: 1_400, height: 900)
        let base = NSRect(x: 100, y: 100, width: 1_000, height: 700)
        var planner = KiteWindowWorkspaceExpansionPlanner()
        planner.observe(windowFrame: base)

        let expanded = planner.plan(
            windowFrame: base,
            visibleFrame: visible,
            leftExpansionWidth: 0,
            rightExpansionWidth: 316
        )
        expect(expanded.width == 1_316, "right pane should add exactly its width")
        expect(expanded.minX == 84, "right-side overflow should spill left")

        // Simulate toggling while the window is still halfway through expanding.
        let collapsed = planner.plan(
            windowFrame: NSRect(x: 92, y: 100, width: 1_108, height: 700),
            visibleFrame: visible,
            leftExpansionWidth: 0,
            rightExpansionWidth: 0
        )
        expect(collapsed == base, "collapse from an interrupted animation leaked frame width")

        let expandedAgain = planner.plan(
            windowFrame: NSRect(x: 96, y: 100, width: 1_072, height: 700),
            visibleFrame: visible,
            leftExpansionWidth: 0,
            rightExpansionWidth: 316
        )
        expect(expandedAgain == expanded, "rapid re-expand drifted from the first absolute target")

        var constrained = KiteWindowWorkspaceExpansionPlanner()
        constrained.observe(windowFrame: base)
        let bothPanes = constrained.plan(
            windowFrame: base,
            visibleFrame: visible,
            leftExpansionWidth: 400,
            rightExpansionWidth: 316
        )
        expect(bothPanes.width == visible.width, "both panes should use all available screen width")
        expect(bothPanes.minX == visible.minX, "both panes should spill to the available left edge")

        print("Window workspace expansion smoke passed")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("Window workspace expansion smoke failed: \(message)\n".utf8))
            exit(1)
        }
    }
}
