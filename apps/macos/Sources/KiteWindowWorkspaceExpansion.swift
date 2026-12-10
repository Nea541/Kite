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
    private var appliedLeftExpansionWidth: CGFloat = 0
    private var appliedRightExpansionWidth: CGFloat = 0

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

        var frame = window.frame
        shrinkExcessExpansion(
            frame: &frame,
            targetLeft: leftExpansionWidth,
            targetRight: rightExpansionWidth
        )
        growRequestedExpansion(
            frame: &frame,
            visibleFrame: visibleFrame,
            targetLeft: leftExpansionWidth,
            targetRight: rightExpansionWidth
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

    private func shrinkExcessExpansion(
        frame: inout NSRect,
        targetLeft: CGFloat,
        targetRight: CGFloat
    ) {
        let shrinkLeft = min(
            appliedLeftExpansionWidth,
            max(0, appliedLeftExpansionWidth - targetLeft)
        )
        if shrinkLeft > 0 {
            frame.origin.x += shrinkLeft
            frame.size.width -= shrinkLeft
            appliedLeftExpansionWidth -= shrinkLeft
        }

        let shrinkRight = min(
            appliedRightExpansionWidth,
            max(0, appliedRightExpansionWidth - targetRight)
        )
        if shrinkRight > 0 {
            frame.size.width -= shrinkRight
            appliedRightExpansionWidth -= shrinkRight
        }
    }

    private func growRequestedExpansion(
        frame: inout NSRect,
        visibleFrame: NSRect,
        targetLeft: CGFloat,
        targetRight: CGFloat
    ) {
        var leftNeeded = max(0, targetLeft - appliedLeftExpansionWidth)
        var rightNeeded = max(0, targetRight - appliedRightExpansionWidth)

        leftNeeded -= growLeft(
            by: leftNeeded,
            frame: &frame,
            visibleFrame: visibleFrame
        )
        rightNeeded -= growRight(
            by: rightNeeded,
            frame: &frame,
            visibleFrame: visibleFrame
        )

        // If the preferred side of the screen is full, spill the request to the
        // opposite side. Any remaining space is handled by the in-window layout.
        _ = growRight(
            by: leftNeeded,
            frame: &frame,
            visibleFrame: visibleFrame
        )
        _ = growLeft(
            by: rightNeeded,
            frame: &frame,
            visibleFrame: visibleFrame
        )
    }

    @discardableResult
    private func growLeft(
        by requested: CGFloat,
        frame: inout NSRect,
        visibleFrame: NSRect
    ) -> CGFloat {
        let growth = min(max(0, requested), max(0, frame.minX - visibleFrame.minX))
        guard growth > 0 else { return 0 }
        frame.origin.x -= growth
        frame.size.width += growth
        appliedLeftExpansionWidth += growth
        return growth
    }

    @discardableResult
    private func growRight(
        by requested: CGFloat,
        frame: inout NSRect,
        visibleFrame: NSRect
    ) -> CGFloat {
        let growth = min(max(0, requested), max(0, visibleFrame.maxX - frame.maxX))
        guard growth > 0 else { return 0 }
        frame.size.width += growth
        appliedRightExpansionWidth += growth
        return growth
    }

    private func updateMinimumSize() {
        guard let window else { return }
        window.minSize = NSSize(
            width: baseMinimumWindowWidth,
            height: window.minSize.height
        )
    }
}
