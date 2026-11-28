import AppKit
import Darwin
import Foundation

/// Coordinates headless acceptance launches with a screenshot shell driver.
///
/// The app writes the native window number only after the requested UI state is
/// ready. The driver can then use `screencapture -l` without accessibility
/// automation or synthetic mouse events.
@MainActor
enum KiteAcceptanceCapture {
    static var mode: String? {
        ProcessInfo.processInfo.environment["KITE_MINDMAP_ACCEPTANCE"]
    }

    static var path: String? {
        ProcessInfo.processInfo.environment["KITE_MINDMAP_ACCEPTANCE_PATH"]
    }

    private static var readyFile: String? {
        ProcessInfo.processInfo.environment["KITE_MINDMAP_ACCEPTANCE_READY_FILE"]
    }

    static func waitUntilReady(
        window: NSWindow,
        isReady: @escaping () -> Bool,
        errorMessage: @escaping () -> String? = { nil },
        timeout: TimeInterval = 20
    ) {
        guard readyFile != nil else { return }
        poll(
            window: window,
            isReady: isReady,
            errorMessage: errorMessage,
            deadline: Date().addingTimeInterval(timeout)
        )
    }

    static func fail(_ message: String) -> Never {
        writeFailure(message)
        FileHandle.standardError.write(Data(("acceptance capture failed: \(message)\n").utf8))
        exit(1)
    }

    private static func poll(
        window: NSWindow,
        isReady: @escaping () -> Bool,
        errorMessage: @escaping () -> String?,
        deadline: Date
    ) {
        if let message = errorMessage() {
            fail(message)
        }
        if isReady(), window.isVisible, window.windowNumber != 0 {
            window.displayIfNeeded()
            window.contentView?.layoutSubtreeIfNeeded()
            writeReady(window: window)
            return
        }
        if Date() >= deadline {
            fail("timed out waiting for the \(mode ?? "requested") window")
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
            poll(
                window: window,
                isReady: isReady,
                errorMessage: errorMessage,
                deadline: deadline
            )
        }
    }

    private static func writeReady(window: NSWindow) {
        guard let readyFile else { return }
        let payload: [String: Any] = [
            "status": "ready",
            "mode": mode ?? "unknown",
            "windowNumber": window.windowNumber,
            "windowTitle": window.title,
        ]
        do {
            let data = try JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
            try data.write(to: URL(fileURLWithPath: readyFile), options: .atomic)
        } catch {
            fail("could not write ready file: \(error.localizedDescription)")
        }
    }

    private static func writeFailure(_ message: String) {
        guard let readyFile else { return }
        let payload: [String: Any] = [
            "status": "failed",
            "mode": mode ?? "unknown",
            "error": message,
        ]
        if let data = try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys]) {
            try? data.write(to: URL(fileURLWithPath: readyFile), options: .atomic)
        }
    }
}
