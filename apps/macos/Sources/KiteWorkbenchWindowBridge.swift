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

private final class KiteWorkbenchWeakResponder {
    weak var value: NSResponder?

    init(_ value: NSResponder) {
        self.value = value
    }
}

private struct KiteWorkbenchFocusKey: Hashable {
    let window: ObjectIdentifier
    let name: String
}

enum KiteWorkbenchWindowPolicy {
    static let tabbingMode: NSWindow.TabbingMode = .automatic
}

@MainActor
enum KiteWorkbenchFocus {
    private static let sinkIdentifier = NSUserInterfaceItemIdentifier(
        "workbench.focus.sink"
    )
    private static var savedResponders: [KiteWorkbenchFocusKey: KiteWorkbenchWeakResponder] = [:]
    private static var releaseGenerations: [ObjectIdentifier: Int] = [:]

    @discardableResult
    static func capture(for key: String, in window: NSWindow? = nil) -> Bool {
        let window = window ?? NSApp.keyWindow
        guard let window else { return false }
        _ = nextReleaseGeneration(for: window)
        let focusKey = KiteWorkbenchFocusKey(
            window: ObjectIdentifier(window),
            name: key
        )
        guard let responder = window.firstResponder,
              responder !== window,
              !isFocusSink(responder),
              let durableResponder = durableResponder(for: responder) else {
            savedResponders.removeValue(forKey: focusKey)
            return false
        }
        savedResponders[focusKey] = KiteWorkbenchWeakResponder(durableResponder)
        return true
    }

    @discardableResult
    static func restore(for key: String, in window: NSWindow? = nil) -> Bool {
        let window = window ?? NSApp.keyWindow
        guard let window else { return false }
        let focusKey = KiteWorkbenchFocusKey(
            window: ObjectIdentifier(window),
            name: key
        )
        guard let responder = savedResponders[focusKey]?.value,
              responder !== window,
              !isFocusSink(responder) else {
            savedResponders.removeValue(forKey: focusKey)
            return false
        }
        if let view = responder as? NSView, view.window !== window {
            savedResponders.removeValue(forKey: focusKey)
            return false
        }
        return window.makeFirstResponder(responder)
    }

    static func restoreIfFocusSink(
        for key: String,
        in window: NSWindow? = nil
    ) -> Bool {
        let window = window ?? NSApp.keyWindow
        guard let window, let responder = window.firstResponder,
              isFocusSink(responder) else {
            return false
        }
        return restore(for: key, in: window)
    }

    static func restoreSoon(for key: String, in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        guard let window else { return }
        let generation = nextReleaseGeneration(for: window)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
            MainActor.assumeIsolated {
                guard generation == releaseGeneration(for: window),
                      !restoreIfFocusSink(for: key, in: window) else {
                    return
                }
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.10) {
                    MainActor.assumeIsolated {
                        guard generation == releaseGeneration(for: window) else {
                            return
                        }
                        _ = restoreIfFocusSink(for: key, in: window)
                    }
                }
            }
        }
    }

    static func release(in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        guard let window, let contentView = window.contentView else { return }
        window.endEditing(for: nil)
        guard let sink = focusSink(in: contentView, create: true) else { return }
        _ = window.makeFirstResponder(sink)
    }

    static func releaseSoon(in window: NSWindow? = nil) {
        let window = window ?? NSApp.keyWindow
        guard let window else { return }
        let generation = nextReleaseGeneration(for: window)
        let departedResponder = window.firstResponder.flatMap(durableResponder)
        release(in: window)
        for delay in [0.05, 0.15, 0.35] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                MainActor.assumeIsolated {
                    guard generation == releaseGeneration(for: window) else {
                        return
                    }
                    guard let responder = window.firstResponder,
                          isFocusSink(responder) || responder === departedResponder else {
                        return
                    }
                    release(in: window)
                }
            }
        }
    }

    static func reset() {
        releaseGenerations.removeAll()
        savedResponders.removeAll()
    }

    private static func nextReleaseGeneration(for window: NSWindow) -> Int {
        let id = ObjectIdentifier(window)
        let next = (releaseGenerations[id] ?? 0) + 1
        releaseGenerations[id] = next
        return next
    }

    private static func releaseGeneration(for window: NSWindow) -> Int {
        releaseGenerations[ObjectIdentifier(window)] ?? 0
    }

    private static func durableResponder(for responder: NSResponder) -> NSResponder? {
        if let fieldEditor = responder as? NSTextView,
           let delegate = fieldEditor.delegate as? NSResponder {
            return delegate
        }
        return responder
    }

    private static func isFocusSink(_ responder: NSResponder) -> Bool {
        guard let view = responder as? NSView else { return false }
        return view.identifier == sinkIdentifier
    }

    private static func focusSink(
        in contentView: NSView,
        create: Bool
    ) -> KiteWorkbenchFocusSinkView? {
        if let existing = contentView.subviews.compactMap({
            $0 as? KiteWorkbenchFocusSinkView
        }).first {
            return existing
        }
        guard create else { return nil }
        let sink = KiteWorkbenchFocusSinkView(
            frame: NSRect(x: 0, y: 0, width: 1, height: 1)
        )
        sink.identifier = sinkIdentifier
        sink.alphaValue = 0
        contentView.addSubview(sink)
        return sink
    }
}

#if !KITE_WORKBENCH_SMOKE
@MainActor
private final class KiteWorkbenchWindowDelegate: NSObject, NSWindowDelegate {
    weak var previousDelegate: NSWindowDelegate?
    weak var hostContext: KiteWorkbenchHostContext?

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard KiteWorkbenchCommandRouter.shared.shouldCloseMainWindow(sender) else {
            return false
        }
        return previousDelegate?.windowShouldClose?(sender) ?? true
    }

    func windowWillClose(_ notification: Notification) {
        if let hostContext {
            KiteWorkbenchCommandRouter.shared.unregister(hostContext)
        }
        previousDelegate?.windowWillClose?(notification)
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
    let hostContext: KiteWorkbenchHostContext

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
            window.tabbingMode = KiteWorkbenchWindowPolicy.tabbingMode
            hostContext.window = window
            coordinator.install(on: window, hostContext: hostContext)
            KiteWorkbenchCommandRouter.shared.register(hostContext)
        }
    }

    @MainActor
    final class Coordinator {
        private let windowDelegate = KiteWorkbenchWindowDelegate()

        func install(on window: NSWindow, hostContext: KiteWorkbenchHostContext) {
            windowDelegate.hostContext = hostContext
            guard window.delegate !== windowDelegate else { return }
            windowDelegate.previousDelegate = window.delegate
            window.delegate = windowDelegate
        }
    }
}
#endif
