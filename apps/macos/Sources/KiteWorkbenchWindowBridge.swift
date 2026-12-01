import AppKit
#if !KITE_WORKBENCH_SMOKE
import SwiftUI
#endif

private final class KiteWorkbenchFocusSinkView: NSView {
    override var acceptsFirstResponder: Bool { true }

    override func becomeFirstResponder() -> Bool {
        true
    }
}

@MainActor
enum KiteWorkbenchFocus {
    private static let sinkIdentifier = NSUserInterfaceItemIdentifier(
        "workbench.focus.sink"
    )

    static func release(in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        guard let window, let contentView = window.contentView else { return }
        window.endEditing(for: nil)

        let sink: KiteWorkbenchFocusSinkView
        if let existing = contentView.subviews.compactMap({
            $0 as? KiteWorkbenchFocusSinkView
        }).first {
            sink = existing
        } else {
            sink = KiteWorkbenchFocusSinkView(frame: NSRect(x: 0, y: 0, width: 1, height: 1))
            sink.identifier = sinkIdentifier
            sink.alphaValue = 0
            contentView.addSubview(sink)
        }
        _ = window.makeFirstResponder(sink)
    }

    static func releaseSoon(in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        release(in: window)
        for delay in [0.05, 0.15, 0.35] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                MainActor.assumeIsolated {
                    release(in: window)
                }
            }
        }
    }
}

#if !KITE_WORKBENCH_SMOKE
@MainActor
private final class KiteWorkbenchWindowDelegate: NSObject, NSWindowDelegate {
    weak var previousDelegate: NSWindowDelegate?

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard KiteWorkbenchCommandRouter.shared.shouldCloseMainWindow(sender) else {
            return false
        }
        return previousDelegate?.windowShouldClose?(sender) ?? true
    }

    override func responds(to selector: Selector!) -> Bool {
        super.responds(to: selector)
            || previousDelegate?.responds(to: selector) == true
    }

    override func forwardingTarget(for selector: Selector!) -> Any? {
        if previousDelegate?.responds(to: selector) == true {
            return previousDelegate
        }
        return super.forwardingTarget(for: selector)
    }
}

@MainActor
struct KiteWorkbenchWindowBridge: NSViewRepresentable {
    func makeCoordinator() -> Coordinator {
        Coordinator()
    }

    func makeNSView(context: Context) -> NSView {
        let view = NSView(frame: .zero)
        bind(view, coordinator: context.coordinator)
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        bind(nsView, coordinator: context.coordinator)
    }

    private func bind(_ view: NSView, coordinator: Coordinator) {
        Task { @MainActor [weak view, weak coordinator] in
            guard let view, let window = view.window, let coordinator else { return }
            window.tabbingMode = .disallowed
            coordinator.install(on: window)
            KiteWorkbenchCommandRouter.shared.register(mainWindow: window)
        }
    }

    @MainActor
    final class Coordinator {
        private let windowDelegate = KiteWorkbenchWindowDelegate()

        func install(on window: NSWindow) {
            guard window.delegate !== windowDelegate else { return }
            windowDelegate.previousDelegate = window.delegate
            window.delegate = windowDelegate
        }
    }
}
#endif
