import AppKit
import Foundation

private final class KiteWorkbenchSmokeResponderView: NSView {
    override var acceptsFirstResponder: Bool { true }
}

@main
struct WorkbenchShellSmoke {
    @MainActor
    static func main() {
        testOpenRouting()
        testPathPolicy()
        testContextPolicy()
        testWindowTitlePolicy()
        testDirtyClosePlan()
        testFirstResponderReleaseAndRestore()
        testNativeWindowPolicy()
        print("WorkbenchShellSmoke passed")
    }

    private static func testOpenRouting() {
        precondition(KiteWorkbenchDocumentRoute.resolve(viewKind: "text") == .text)
        precondition(KiteWorkbenchDocumentRoute.resolve(viewKind: "mindmap") == .mindmap)
        precondition(KiteWorkbenchDocumentRoute.resolve(viewKind: "image") == .external)
        precondition(KiteWorkbenchDocumentRoute.resolve(viewKind: "external") == .external)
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

        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-workbench-path-\(UUID().uuidString)")
        do {
            try FileManager.default.createDirectory(
                at: root,
                withIntermediateDirectories: true
            )
            defer { try? FileManager.default.removeItem(at: root) }
            let source = root.appendingPathComponent("source.xmind")
            let hardlink = root.appendingPathComponent("hardlink.xmind")
            let symlink = root.appendingPathComponent("symlink.xmind")
            let unrelated = root.appendingPathComponent("unrelated.xmind")
            try Data("xmind".utf8).write(to: source)
            try Data("xmind".utf8).write(to: unrelated)
            try FileManager.default.linkItem(at: source, to: hardlink)
            try FileManager.default.createSymbolicLink(at: symlink, withDestinationURL: source)

            for alias in [hardlink, symlink] {
                precondition(KiteWorkbenchPathPolicy.sameFile(source.path, alias.path))
                precondition(KiteWorkbenchPathPolicy.conflictingPath(
                    for: alias.path,
                    among: [unrelated.path, source.path]
                ) == source.path)
            }
            precondition(!KiteWorkbenchPathPolicy.sameFile(unrelated.path, source.path))
        } catch {
            preconditionFailure("Workbench path identity fixture failed: \(error)")
        }
    }

    private static func testContextPolicy() {
        let root = "/tmp/kite"
        precondition(KiteWorkbenchContextPolicy.projectName(rootPath: root) == "kite")
        precondition(KiteWorkbenchContextPolicy.relativeLocation(
            currentPath: root + "/apps/macos",
            rootPath: root
        ) == "apps/macos")
        precondition(KiteWorkbenchContextPolicy.relativeLocation(
            currentPath: root,
            rootPath: root
        ) == ".")
        precondition(KiteWorkbenchContextPolicy.repositoryName(rootPath: root) == "kite")
        precondition(KiteWorkbenchContextPolicy.branchLabel(
            branch: "main",
            detached: false,
            shortHash: "abc1234",
            ahead: 2,
            behind: 1
        ) == "main ↑2 ↓1")
        precondition(KiteWorkbenchContextPolicy.branchLabel(
            branch: nil,
            detached: true,
            shortHash: "abc1234",
            ahead: 0,
            behind: 0
        ) == "detached@abc1234")
        precondition(KiteWorkbenchContextPolicy.scopedPathLabel(
            kind: "file",
            path: "apps/macos/Sources/KiteWorkbenchShell.swift"
        ) == "File: apps/macos/Sources/KiteWorkbenchShell.swift")
        precondition(KiteWorkbenchContextPolicy.scopedPathLabel(
            kind: "repository",
            path: "."
        ) == nil)
    }

    private static func testWindowTitlePolicy() {
        precondition(KiteWorkbenchContextPolicy.windowTitle(
            mode: "files",
            projectName: "kite",
            location: "apps/macos",
            repositoryName: "kite",
            branch: "main",
            documentTitle: nil,
            isDirty: false
        ) == "Kite — kite — apps/macos")
        precondition(KiteWorkbenchContextPolicy.windowTitle(
            mode: "git",
            projectName: "kite",
            location: ".",
            repositoryName: "kite",
            branch: "main ↑1",
            documentTitle: nil,
            isDirty: false
        ) == "Kite — kite — Git — kite/main ↑1")
        precondition(KiteWorkbenchContextPolicy.windowTitle(
            mode: "documents",
            projectName: "kite",
            location: ".",
            repositoryName: "kite",
            branch: "main",
            documentTitle: "notes.md",
            isDirty: true
        ) == "Kite — kite — notes.md●")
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
    private static func testFirstResponderReleaseAndRestore() {
        KiteWorkbenchFocus.reset()
        _ = NSApplication.shared
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 200),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        let container = NSView(frame: window.contentView?.bounds ?? .zero)
        let filesResponder = KiteWorkbenchSmokeResponderView(frame: container.bounds)
        let gitResponder = KiteWorkbenchSmokeResponderView(frame: container.bounds)
        container.addSubview(filesResponder)
        container.addSubview(gitResponder)
        window.contentView = container

        precondition(window.makeFirstResponder(filesResponder))
        precondition(KiteWorkbenchFocus.capture(for: "files", in: window))
        KiteWorkbenchFocus.release(in: window)
        precondition(window.firstResponder !== filesResponder)

        precondition(window.makeFirstResponder(gitResponder))
        precondition(KiteWorkbenchFocus.capture(for: "git", in: window))
        KiteWorkbenchFocus.release(in: window)
        precondition(window.firstResponder !== gitResponder)

        precondition(KiteWorkbenchFocus.restoreIfFocusSink(for: "files", in: window))
        precondition(window.firstResponder === filesResponder)
        precondition(KiteWorkbenchFocus.restore(for: "git", in: window))
        precondition(window.firstResponder === gitResponder)

        KiteWorkbenchFocus.release(in: window)
        precondition(window.makeFirstResponder(filesResponder))
        precondition(
            !KiteWorkbenchFocus.restoreIfFocusSink(for: "git", in: window),
            "delayed focus restoration must not steal a user-selected responder"
        )
        precondition(window.firstResponder === filesResponder)

        precondition(window.makeFirstResponder(gitResponder))
        KiteWorkbenchFocus.releaseSoon(in: window)
        precondition(window.makeFirstResponder(filesResponder))
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        precondition(
            window.firstResponder === filesResponder,
            "delayed focus release must not steal a user-selected responder"
        )

        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 160, height: 28))
        container.addSubview(field)
        precondition(window.makeFirstResponder(field))
        precondition(KiteWorkbenchFocus.capture(for: "field", in: window))
        KiteWorkbenchFocus.release(in: window)
        precondition(KiteWorkbenchFocus.restore(for: "field", in: window))
        let restoredEditor = window.firstResponder as? NSTextView
        precondition(restoredEditor?.delegate as AnyObject? === field)

        let secondWindow = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 200),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        let secondContainer = NSView(frame: secondWindow.contentView?.bounds ?? .zero)
        let secondFilesResponder = KiteWorkbenchSmokeResponderView(
            frame: secondContainer.bounds
        )
        secondContainer.addSubview(secondFilesResponder)
        secondWindow.contentView = secondContainer
        precondition(secondWindow.makeFirstResponder(secondFilesResponder))
        precondition(KiteWorkbenchFocus.capture(for: "files", in: secondWindow))
        precondition(KiteWorkbenchFocus.restore(for: "files", in: window))
        precondition(window.firstResponder === filesResponder)
        precondition(KiteWorkbenchFocus.restore(for: "files", in: secondWindow))
        precondition(secondWindow.firstResponder === secondFilesResponder)

        KiteWorkbenchFocus.reset()
        secondWindow.orderOut(nil)
        window.orderOut(nil)
    }

    private static func testNativeWindowPolicy() {
        precondition(KiteWorkbenchWindowPolicy.tabbingMode == .automatic)
    }
}
