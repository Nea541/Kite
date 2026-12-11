import AppKit

/// Computes absolute window targets for the extension and inspector panes.
///
/// Window animations can be interrupted by another toggle. Planning from the
/// previous target, rather than from the current animated frame, prevents a
/// rapid expand/collapse/expand sequence from shrinking the window twice.
struct KiteWindowWorkspaceExpansionPlanner {
    private var targetFrame: NSRect?
    private var appliedLeftExpansionWidth: CGFloat = 0
    private var appliedRightExpansionWidth: CGFloat = 0

    mutating func observe(windowFrame: NSRect) {
        targetFrame = windowFrame
        appliedLeftExpansionWidth = 0
        appliedRightExpansionWidth = 0
    }

    mutating func plan(
        windowFrame: NSRect,
        visibleFrame: NSRect,
        leftExpansionWidth: CGFloat,
        rightExpansionWidth: CGFloat
    ) -> NSRect {
        var frame = targetFrame ?? windowFrame
        shrinkExcessExpansion(
            frame: &frame,
            targetLeft: max(0, leftExpansionWidth),
            targetRight: max(0, rightExpansionWidth)
        )
        growRequestedExpansion(
            frame: &frame,
            visibleFrame: visibleFrame,
            targetLeft: max(0, leftExpansionWidth),
            targetRight: max(0, rightExpansionWidth)
        )
        targetFrame = frame
        return frame
    }

    private mutating func shrinkExcessExpansion(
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

    private mutating func growRequestedExpansion(
        frame: inout NSRect,
        visibleFrame: NSRect,
        targetLeft: CGFloat,
        targetRight: CGFloat
    ) {
        var leftNeeded = max(0, targetLeft - appliedLeftExpansionWidth)
        var rightNeeded = max(0, targetRight - appliedRightExpansionWidth)

        leftNeeded -= growLeft(by: leftNeeded, frame: &frame, visibleFrame: visibleFrame)
        rightNeeded -= growRight(by: rightNeeded, frame: &frame, visibleFrame: visibleFrame)

        // If the preferred side of the screen is full, spill the request to the
        // opposite side. Any remaining space is handled by the in-window layout.
        _ = growRight(by: leftNeeded, frame: &frame, visibleFrame: visibleFrame)
        _ = growLeft(by: rightNeeded, frame: &frame, visibleFrame: visibleFrame)
    }

    @discardableResult
    private mutating func growLeft(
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
    private mutating func growRight(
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
}
