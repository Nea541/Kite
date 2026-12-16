import AppKit
import Foundation
import SwiftUI

/// Translates Command + mouse wheel / two-finger scroll into pointer-anchored
/// canvas zoom without intercepting normal clicks, drags, or trackpad pinch.
struct MindmapScrollZoomMonitor: NSViewRepresentable {
    let model: MindmapEditorModel

    func makeNSView(context: Context) -> MindmapScrollZoomMonitorView {
        let view = MindmapScrollZoomMonitorView()
        view.model = model
        return view
    }

    func updateNSView(_ nsView: MindmapScrollZoomMonitorView, context: Context) {
        nsView.model = model
    }
}

enum MindmapScrollZoomPolicy {
    static func factor(
        deltaY: CGFloat,
        precise: Bool,
        directionInverted: Bool
    ) -> CGFloat {
        // Zoom follows physical scroll direction (up = zoom in) instead of the
        // user's natural-scroll preference, matching other canvas editors.
        let physicalDelta = directionInverted ? -deltaY : deltaY
        let sensitivity: CGFloat = precise ? 0.0028 : 0.035
        let exponent = max(-0.10, min(0.10, physicalDelta * sensitivity))
        return exp(exponent)
    }
}

final class MindmapScrollZoomMonitorView: NSView {
    weak var model: MindmapEditorModel?
    private var eventMonitor: Any?

    override var isFlipped: Bool { true }

    override func hitTest(_ point: NSPoint) -> NSView? {
        nil
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        removeEventMonitor()
        guard window != nil else { return }
        DispatchQueue.main.async { [weak self] in
            self?.installEventMonitorIfNeeded()
        }
    }

    deinit {
        removeEventMonitor()
    }

    private func installEventMonitorIfNeeded() {
        guard eventMonitor == nil, window != nil else { return }
        eventMonitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) {
            [weak self] event in
            self?.handleWheel(event) ?? event
        }
    }

    private func removeEventMonitor() {
        guard let eventMonitor else { return }
        NSEvent.removeMonitor(eventMonitor)
        self.eventMonitor = nil
    }

    private func handleWheel(_ event: NSEvent) -> NSEvent? {
        guard !isHiddenOrHasHiddenAncestor,
              let window,
              event.window === window,
              window.isKeyWindow,
              event.modifierFlags.contains(.command),
              abs(event.scrollingDeltaY) >= abs(event.scrollingDeltaX),
              abs(event.scrollingDeltaY) > 0.001,
              let model else {
            return event
        }
        let point = convert(event.locationInWindow, from: nil)
        guard bounds.contains(point) else { return event }

        let factor = MindmapScrollZoomPolicy.factor(
            deltaY: event.scrollingDeltaY,
            precise: event.hasPreciseScrollingDeltas,
            directionInverted: event.isDirectionInvertedFromDevice
        )
        model.zoom(
            by: factor,
            around: point,
            canvasSize: bounds.size,
            animated: true
        )
        return nil
    }
}
