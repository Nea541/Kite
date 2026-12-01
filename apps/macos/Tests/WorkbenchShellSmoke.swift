import AppKit
import Foundation

@main
struct WorkbenchShellSmoke {
    @MainActor
    static func main() {
        testOpenRouting()
        testPathPolicy()
        testDirtyClosePlan()
        testFirstResponderRelease()
        print("WorkbenchShellSmoke passed")
    }

    private static func testOpenRouting() {
        precondition(KiteWorkbenchOpenRouting.kind(
            resolvedProviderID: "markdown"
        ) == .text)
        precondition(KiteWorkbenchOpenRouting.kind(
            resolvedProviderID: "text"
        ) == .text)
        precondition(KiteWorkbenchOpenRouting.kind(
            resolvedProviderID: "xmind"
        ) == .mindmap)
        precondition(KiteWorkbenchOpenRouting.kind(
            resolvedProviderID: "office-docx"
        ) == .external)
        precondition(KiteWorkbenchOpenRouting.kind(
            resolvedProviderID: "external-open"
        ) == .external)
        precondition(KiteWorkbenchOpenRouting.kind(
            resolvedProviderID: "external-open",
            preferredProviderID: "markdown"
        ) == .text)
    }

    private static func testPathPolicy() {
        let canonical = KiteWorkbenchPathPolicy.canonicalPath(".")
        precondition(!canonical.isEmpty)
        precondition(KiteWorkbenchPathPolicy.conflictingPath(
            for: ".",
            among: [canonical]
        ) == canonical)
        precondition(KiteWorkbenchPathPolicy.conflictingPath(
            for: "/tmp/kite-workbench-other-\(UUID().uuidString)",
            among: [canonical]
        ) == nil)
    }

    private static func testDirtyClosePlan() {
        let first = KiteWorkbenchDirtyDocument(id: UUID(), title: "one.md")
        let second = KiteWorkbenchDirtyDocument(id: UUID(), title: "two.md")

        var plan = KiteWorkbenchDirtyClosePlan(documents: [first, second])
        precondition(plan.current == first)
        precondition(plan.record(.saveSucceeded) == .prompting(second))
        precondition(plan.record(.discard) == .completed)

        var cancelPlan = KiteWorkbenchDirtyClosePlan(documents: [first])
        precondition(cancelPlan.record(.cancel) == .cancelled)
        precondition(cancelPlan.current == first)

        var failurePlan = KiteWorkbenchDirtyClosePlan(documents: [first])
        precondition(failurePlan.record(.saveFailed) == .saveFailed)
        precondition(failurePlan.current == first)

        let emptyPlan = KiteWorkbenchDirtyClosePlan(documents: [])
        precondition(emptyPlan.state == .completed)
    }

    @MainActor
    private static func testFirstResponderRelease() {
        _ = NSApplication.shared
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 200),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        let container = NSView(frame: window.contentView?.bounds ?? .zero)
        let textView = NSTextView(frame: container.bounds)
        container.addSubview(textView)
        window.contentView = container
        precondition(window.makeFirstResponder(textView))
        precondition(window.firstResponder === textView)

        KiteWorkbenchFocus.release(in: window)
        precondition(window.firstResponder !== textView)
        window.orderOut(nil)
    }
}
