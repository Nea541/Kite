import AppKit
#if !KITE_WORKBENCH_SMOKE
import SwiftUI
#endif

@MainActor
enum KiteWorkbenchFocus {
    static func release(in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        guard let window else { return }
        guard window.firstResponder !== window else { return }
        if !window.makeFirstResponder(nil) {
            window.makeFirstResponder(window.contentView)
        }
    }

    static func releaseSoon(in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        release(in: window)
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                release(in: window)
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
            MainActor.assumeIsolated {
                release(in: window)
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
