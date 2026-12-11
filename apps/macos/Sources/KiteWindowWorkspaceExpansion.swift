import AppKit
import QuartzCore
import SwiftUI

struct KiteWindowWorkspaceExpansionBridge: View {
    @ObservedObject var model: KiteExtensionWorkspaceModel
    var rightPaneExpansionWidth: CGFloat = 0

    var body: some View {
        KiteWindowWorkspaceExpansionRepresentable(
            leftExpansionWidth: model.isExpanded
                ? KiteExtensionWorkspaceMetrics.idealWidth
                : 0,
            rightExpansionWidth: max(0, rightPaneExpansionWidth)
        )
    }
}

private struct KiteWindowWorkspaceExpansionRepresentable: NSViewRepresentable {
    let leftExpansionWidth: CGFloat
    let rightExpansionWidth: CGFloat

    func makeNSView(context: Context) -> KiteWindowWorkspaceExpansionView {
        KiteWindowWorkspaceExpansionView(
            leftExpansionWidth: leftExpansionWidth,
            rightExpansionWidth: rightExpansionWidth
        )
    }

    func updateNSView(_ nsView: KiteWindowWorkspaceExpansionView, context: Context) {
        nsView.update(
            leftExpansionWidth: leftExpansionWidth,
            rightExpansionWidth: rightExpansionWidth
        )
    }
}

private final class KiteWindowWorkspaceExpansionView: NSView {
    private let baseMinimumWindowWidth: CGFloat = 1000
    private var leftExpansionWidth: CGFloat
    private var rightExpansionWidth: CGFloat
    private var hasObservedInitialState = false
    private var planner = KiteWindowWorkspaceExpansionPlanner()

    init(leftExpansionWidth: CGFloat, rightExpansionWidth: CGFloat) {
        self.leftExpansionWidth = leftExpansionWidth
        self.rightExpansionWidth = rightExpansionWidth
        super.init(frame: .zero)
    }

    required init?(coder: NSCoder) {
        fatalError("KiteWindowWorkspaceExpansionView is created in code")
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observeInitialStateIfNeeded()
    }

    func update(leftExpansionWidth: CGFloat, rightExpansionWidth: CGFloat) {
        let geometryChanged = abs(self.leftExpansionWidth - leftExpansionWidth) > 0.5
            || abs(self.rightExpansionWidth - rightExpansionWidth) > 0.5
        self.leftExpansionWidth = leftExpansionWidth
        self.rightExpansionWidth = rightExpansionWidth
        guard hasObservedInitialState else {
            observeInitialStateIfNeeded()
            return
        }
        guard geometryChanged else { return }
        resizeWindow()
    }

    private func observeInitialStateIfNeeded() {
        guard window != nil, !hasObservedInitialState else { return }
        hasObservedInitialState = true
        if let window {
            planner.observe(windowFrame: window.frame)
        }
        updateMinimumSize()
        guard leftExpansionWidth > 0 || rightExpansionWidth > 0 else { return }
        DispatchQueue.main.async { [weak self] in
            self?.resizeWindow()
        }
    }

    private func resizeWindow() {
        guard let window, !window.styleMask.contains(.fullScreen) else {
            updateMinimumSize()
            return
        }
        let visibleFrame = window.screen?.visibleFrame ?? NSScreen.main?.visibleFrame
        guard let visibleFrame else {
            updateMinimumSize()
            return
        }

        let frame = planner.plan(
            windowFrame: window.frame,
            visibleFrame: visibleFrame,
            leftExpansionWidth: leftExpansionWidth,
            rightExpansionWidth: rightExpansionWidth
        )
        if frame != window.frame {
            NSAnimationContext.runAnimationGroup { context in
                context.duration = KiteWorkspaceExpansionMotion.duration
                context.timingFunction = CAMediaTimingFunction(name: .easeOut)
                window.animator().setFrame(frame, display: true)
            }
        }
        updateMinimumSize()
    }

    private func updateMinimumSize() {
        guard let window else { return }
        window.minSize = NSSize(
            width: baseMinimumWindowWidth,
            height: window.minSize.height
        )
    }
}
