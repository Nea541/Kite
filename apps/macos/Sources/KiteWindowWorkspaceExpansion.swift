import AppKit
import SwiftUI

struct KiteWindowWorkspaceExpansionBridge: View {
    @ObservedObject var model: KiteExtensionWorkspaceModel

    var body: some View {
        KiteWindowWorkspaceExpansionRepresentable(
            isExpanded: model.isExpanded,
            extensionWidth: KiteExtensionWorkspaceMetrics.idealWidth
        )
    }
}

private struct KiteWindowWorkspaceExpansionRepresentable: NSViewRepresentable {
    let isExpanded: Bool
    let extensionWidth: CGFloat

    func makeNSView(context: Context) -> KiteWindowWorkspaceExpansionView {
        KiteWindowWorkspaceExpansionView(
            isExpanded: isExpanded,
            extensionWidth: extensionWidth
        )
    }

    func updateNSView(_ nsView: KiteWindowWorkspaceExpansionView, context: Context) {
        nsView.update(
            isExpanded: isExpanded,
            extensionWidth: extensionWidth
        )
    }
}

private final class KiteWindowWorkspaceExpansionView: NSView {
    private let baseMinimumWindowWidth: CGFloat = 1000
    private var isExpanded: Bool
    private var extensionWidth: CGFloat
    private var hasObservedInitialState = false
    private var appliedExpansionWidth: CGFloat = 0

    init(isExpanded: Bool, extensionWidth: CGFloat) {
        self.isExpanded = isExpanded
        self.extensionWidth = extensionWidth
        super.init(frame: .zero)
    }

    required init?(coder: NSCoder) {
        fatalError("KiteWindowWorkspaceExpansionView is created in code")
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        observeInitialStateIfNeeded()
    }

    func update(isExpanded: Bool, extensionWidth: CGFloat) {
        let widthChanged = abs(self.extensionWidth - extensionWidth) > 0.5
        self.extensionWidth = extensionWidth
        guard hasObservedInitialState else {
            self.isExpanded = isExpanded
            observeInitialStateIfNeeded()
            return
        }
        guard self.isExpanded != isExpanded || widthChanged else { return }
        let wasExpanded = self.isExpanded
        self.isExpanded = isExpanded
        resizeWindow(
            fromExpanded: wasExpanded,
            toExpanded: isExpanded
        )
    }

    private func observeInitialStateIfNeeded() {
        guard window != nil, !hasObservedInitialState else { return }
        hasObservedInitialState = true
        updateMinimumSize()
    }

    private func resizeWindow(fromExpanded: Bool, toExpanded: Bool) {
        guard let window, !window.styleMask.contains(.fullScreen) else {
            updateMinimumSize()
            return
        }

        if !fromExpanded && toExpanded {
            expand(window)
        } else if fromExpanded && !toExpanded {
            collapse(window)
        }
        updateMinimumSize()
    }

    private func expand(_ window: NSWindow) {
        let frame = window.frame
        guard let visibleFrame = window.screen?.visibleFrame ?? NSScreen.main?.visibleFrame else {
            return
        }

        let leftCapacity = max(0, frame.minX - visibleFrame.minX)
        let rightCapacity = max(0, visibleFrame.maxX - frame.maxX)
        let leftExpansion = min(extensionWidth, leftCapacity)
        let rightExpansion = min(extensionWidth - leftExpansion, rightCapacity)
        let totalExpansion = leftExpansion + rightExpansion
        guard totalExpansion > 0 else { return }

        var newFrame = frame
        newFrame.origin.x -= leftExpansion
        newFrame.size.width += totalExpansion
        appliedExpansionWidth = totalExpansion
        window.setFrame(newFrame, display: true, animate: true)
    }

    private func collapse(_ window: NSWindow) {
        let shrink = min(appliedExpansionWidth, max(0, window.frame.width - baseMinimumWindowWidth))
        guard shrink > 0 else {
            appliedExpansionWidth = 0
            return
        }

        var newFrame = window.frame
        newFrame.origin.x += shrink
        newFrame.size.width -= shrink
        appliedExpansionWidth = 0
        window.setFrame(newFrame, display: true, animate: true)
    }

    private func updateMinimumSize() {
        guard let window else { return }
        let width = isExpanded
            ? baseMinimumWindowWidth + extensionWidth
            : baseMinimumWindowWidth
        window.minSize = NSSize(width: width, height: window.minSize.height)
    }
}
