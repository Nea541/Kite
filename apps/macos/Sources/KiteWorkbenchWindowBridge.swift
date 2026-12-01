import AppKit
import SwiftUI

@MainActor
struct KiteWorkbenchWindowBridge: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView {
        let view = NSView(frame: .zero)
        bind(view)
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        bind(nsView)
    }

    private func bind(_ view: NSView) {
        Task { @MainActor [weak view] in
            guard let window = view?.window else { return }
            window.tabbingMode = .disallowed
            KiteWorkbenchCommandRouter.shared.register(mainWindow: window)
        }
    }
}
