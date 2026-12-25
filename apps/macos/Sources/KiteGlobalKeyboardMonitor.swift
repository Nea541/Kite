import AppKit
import SwiftUI

struct KiteGlobalKeyboardMonitor: NSViewRepresentable {
    let handler: (NSEvent) -> Bool
    let mouseDownHandler: (NSEvent) -> Void

    func makeNSView(context: Context) -> MonitorView {
        let view = MonitorView()
        view.handler = handler
        view.mouseDownHandler = mouseDownHandler
        return view
    }

    func updateNSView(_ nsView: MonitorView, context: Context) {
        nsView.handler = handler
        nsView.mouseDownHandler = mouseDownHandler
    }

    final class MonitorView: NSView {
        var handler: ((NSEvent) -> Bool)?
        var mouseDownHandler: ((NSEvent) -> Void)?
        private var monitor: Any?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard monitor == nil, window != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(
                matching: [.keyDown, .leftMouseDown, .rightMouseDown]
            ) { [weak self] event in
                guard let self,
                      let window = self.window,
                      event.window === window else {
                    return event
                }
                switch event.type {
                case .keyDown:
                    return self.handler?(event) == true ? nil : event
                case .leftMouseDown, .rightMouseDown:
                    self.mouseDownHandler?(event)
                    return event
                default:
                    return event
                }
            }
        }

        override func removeFromSuperview() {
            if let monitor {
                NSEvent.removeMonitor(monitor)
                self.monitor = nil
            }
            super.removeFromSuperview()
        }

        deinit {
            if let monitor {
                NSEvent.removeMonitor(monitor)
            }
        }
    }
}
