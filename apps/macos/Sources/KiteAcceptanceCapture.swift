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

    private static var screenshotFile: String? {
        ProcessInfo.processInfo.environment["KITE_MINDMAP_ACCEPTANCE_SCREENSHOT"]
    }

    private static var reportFile: String? {
        ProcessInfo.processInfo.environment["KITE_MINDMAP_ACCEPTANCE_REPORT"]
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

    static func writeReport(_ payload: [String: Any]) {
        guard let reportFile else { return }
        do {
            let data = try JSONSerialization.data(
                withJSONObject: payload,
                options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
            )
            try data.write(to: URL(fileURLWithPath: reportFile), options: .atomic)
        } catch {
            fail("could not write acceptance report: \(error.localizedDescription)")
        }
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
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
                do {
                    try captureContentView(window: window)
                    writeReady(window: window)
                } catch {
                    fail("could not capture window content: \(error.localizedDescription)")
                }
            }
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

    private static func captureContentView(window: NSWindow) throws {
        guard let screenshotFile else { return }
        guard let view = window.contentView else {
            throw NSError(
                domain: "KiteAcceptanceCapture",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "window has no content view"]
            )
        }
        view.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        let bounds = view.bounds
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: bounds) else {
            throw NSError(
                domain: "KiteAcceptanceCapture",
                code: 2,
                userInfo: [NSLocalizedDescriptionKey: "could not allocate bitmap"]
            )
        }
        view.cacheDisplay(in: bounds, to: bitmap)
        guard let data = bitmap.representation(using: .png, properties: [:]) else {
            throw NSError(
                domain: "KiteAcceptanceCapture",
                code: 3,
                userInfo: [NSLocalizedDescriptionKey: "could not encode PNG"]
            )
        }
        let url = URL(fileURLWithPath: screenshotFile)
        try data.write(to: url, options: .atomic)
        guard FileManager.default.fileExists(atPath: url.path) else {
            throw NSError(
                domain: "KiteAcceptanceCapture",
                code: 4,
                userInfo: [NSLocalizedDescriptionKey: "screenshot file was not written"]
            )
        }
    }

    private static func writeReady(window: NSWindow) {
        guard let readyFile else { return }
        let mindmapTabs = KiteMindmapWindowController.acceptanceDocumentTabSnapshot(for: window)
        let documentTabCount = mindmapTabs?.count ?? window.tabbedWindows?.count ?? 1
        let documentTabTitles = mindmapTabs?.titles
            ?? window.tabbedWindows?.map(\.title)
            ?? [window.title]
        let payload: [String: Any] = [
            "status": "ready",
            "mode": mode ?? "unknown",
            "windowNumber": window.windowNumber,
            "windowTitle": window.title,
            "documentTabCount": documentTabCount,
            "documentTabTitles": documentTabTitles,
            // Keep the historical keys for existing acceptance drivers.
            "tabbedWindowCount": documentTabCount,
            "tabbedWindowTitles": documentTabTitles,
            "screenshotFile": screenshotFile ?? "",
            "screenshotExists": screenshotFile.map {
                FileManager.default.fileExists(atPath: $0)
            } ?? false,
            "reportFile": reportFile ?? "",
            "reportExists": reportFile.map {
                FileManager.default.fileExists(atPath: $0)
            } ?? false,
        ]
        do {
            let data = try JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
            try data.write(to: URL(fileURLWithPath: readyFile), options: .atomic)
            if ProcessInfo.processInfo.environment["KITE_MINDMAP_PERF_EXPAND_AFTER_READY"] == "1" {
                DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
                    NotificationCenter.default.post(
                        name: .kiteMindmapPerformanceExpandAll,
                        object: nil
                    )
                }
            }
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
