import AppKit
import SwiftUI

@MainActor
final class KitePinnedWindowController: NSWindowController, NSWindowDelegate {
    private static var controllers: [String: KitePinnedWindowController] = [:]

    private let client: KiteCaptureCoreClient
    private var session: KitePinnedImageSession
    private var allowClose = false
    private var closeInProgress = false
    private var boundsTask: Task<Void, Never>?

    private init(session: KitePinnedImageSession, client: KiteCaptureCoreClient) throws {
        guard FileManager.default.fileExists(atPath: session.asset.tempPath),
              let image = NSImage(contentsOfFile: session.asset.tempPath) else {
            throw KiteCaptureClientError.invalidResponse("Core 贴图状态指向的图片不可读取。")
        }

        self.session = session
        self.client = client
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        super.init(window: window)

        window.delegate = self
        window.isReleasedWhenClosed = false
        window.isMovableByWindowBackground = true
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .visible
        window.backgroundColor = .clear
        window.isOpaque = false
        window.hasShadow = true
        window.level = .floating
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.hidesOnDeactivate = false
        // Pinned images are output surfaces, not screenshot sources.
        window.sharingType = .none
        window.minSize = NSSize(width: 120, height: 80)

        let root = KitePinnedImageView(session: session, image: image)
        let hosting = NSHostingController(rootView: root)
        hosting.view.wantsLayer = true
        hosting.view.layer?.backgroundColor = NSColor.clear.cgColor
        window.contentViewController = hosting
        apply(session)
        setWindowFrame(from: session)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func show(
        _ session: KitePinnedImageSession,
        client: KiteCaptureCoreClient,
        activate: Bool = true
    ) throws {
        guard session.status == .open else { return }
        if let existing = controllers[session.sessionId] {
            existing.window?.orderFrontRegardless()
            if activate {
                existing.window?.makeKey()
            }
            return
        }

        let controller = try KitePinnedWindowController(session: session, client: client)
        controllers[session.sessionId] = controller
        controller.showWindow(nil)
        if activate {
            NSApp.activate(ignoringOtherApps: true)
            controller.window?.makeKeyAndOrderFront(nil)
        } else {
            controller.window?.orderFront(nil)
        }
    }

    @discardableResult
    static func restoreOpenSessions(client: KiteCaptureCoreClient) async throws -> Int {
        let sessions = try await client.inspectPins(includeClosed: false)
            .filter { $0.status == .open }
            .sorted {
                if $0.layer != $1.layer { return $0.layer < $1.layer }
                return $0.createdAtUnixMs < $1.createdAtUnixMs
            }

        var opened = 0
        var firstError: Error?
        for session in sessions {
            do {
                try show(session, client: client, activate: false)
                opened += 1
            } catch {
                if firstError == nil { firstError = error }
                NSLog("Kite cannot restore pinned session %@: %@", session.sessionId, error.localizedDescription)
            }
        }
        if opened == 0, let firstError {
            throw firstError
        }
        return opened
    }

    static func nextLayer() -> Int32 {
        let highest = controllers.values.map { $0.session.layer }.max() ?? -1
        return highest == Int32.max ? Int32.max : highest + 1
    }

    func windowDidMove(_ notification: Notification) {
        scheduleBoundsPersistence()
    }

    func windowDidResize(_ notification: Notification) {
        scheduleBoundsPersistence()
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if allowClose { return true }
        if closeInProgress { return false }
        closeInProgress = true
        boundsTask?.cancel()

        let frame = sender.frame
        session = KitePinnedImageSession(
            sessionId: session.sessionId,
            asset: session.asset,
            document: session.document,
            status: session.status,
            x: frame.origin.x,
            y: frame.origin.y,
            width: frame.width,
            height: frame.height,
            opacity: session.opacity,
            layer: session.layer,
            createdAtUnixMs: session.createdAtUnixMs,
            closedAtUnixMs: session.closedAtUnixMs
        )

        Task { @MainActor [weak self, weak sender] in
            guard let self, let sender else { return }
            do {
                _ = try await self.client.updatePin(
                    sessionID: self.session.sessionId,
                    x: frame.origin.x,
                    y: frame.origin.y,
                    width: frame.width,
                    height: frame.height
                )
                let closed = try await self.client.closePin(sessionID: self.session.sessionId)
                self.apply(closed)
                self.allowClose = true
                self.closeInProgress = false
                sender.close()
            } catch {
                self.closeInProgress = false
                self.presentCloseFailure(error, window: sender)
            }
        }
        return false
    }

    func windowWillClose(_ notification: Notification) {
        boundsTask?.cancel()
        KitePinnedWindowController.controllers.removeValue(forKey: session.sessionId)
    }

    private func scheduleBoundsPersistence() {
        guard !closeInProgress, let window else { return }
        let frame = window.frame
        session = KitePinnedImageSession(
            sessionId: session.sessionId,
            asset: session.asset,
            document: session.document,
            status: session.status,
            x: frame.origin.x,
            y: frame.origin.y,
            width: frame.width,
            height: frame.height,
            opacity: session.opacity,
            layer: session.layer,
            createdAtUnixMs: session.createdAtUnixMs,
            closedAtUnixMs: session.closedAtUnixMs
        )
        boundsTask?.cancel()
        let client = client
        let sessionID = session.sessionId
        boundsTask = Task { @MainActor [weak self] in
            try? await Task.sleep(nanoseconds: 240_000_000)
            guard !Task.isCancelled, self != nil else { return }
            do {
                _ = try await client.updatePin(
                    sessionID: sessionID,
                    x: frame.origin.x,
                    y: frame.origin.y,
                    width: frame.width,
                    height: frame.height
                )
            } catch {
                NSLog("Kite cannot persist pinned window bounds: %@", error.localizedDescription)
            }
        }
    }

    private func apply(_ updated: KitePinnedImageSession) {
        session = updated
        guard let window else { return }
        window.title = "Kite 贴图 · 层级 \(updated.layer)"
        window.alphaValue = CGFloat(min(1, max(0, updated.opacity)))
    }

    private func setWindowFrame(from session: KitePinnedImageSession) {
        guard let window else { return }
        let width = CGFloat(max(120, min(8_192, session.width)))
        let height = CGFloat(max(80, min(8_192, session.height)))
        let requested = NSRect(
            x: CGFloat(session.x),
            y: CGFloat(session.y),
            width: width,
            height: height
        )
        let targetScreen = NSScreen.screens.first {
            $0.visibleFrame.intersects(requested.insetBy(dx: -20, dy: -20))
        } ?? NSScreen.main
        if let targetScreen {
            window.setFrame(window.constrainFrameRect(requested, to: targetScreen), display: false)
        } else {
            window.setFrame(requested, display: false)
        }
    }

    private func presentCloseFailure(_ error: Error, window: NSWindow) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "无法关闭贴图"
        alert.informativeText = "Kite Core 未能保存贴图关闭状态：\(error.localizedDescription)"
        alert.addButton(withTitle: "好")
        alert.beginSheetModal(for: window) { _ in }
    }
}

private struct KitePinnedImageView: View {
    let session: KitePinnedImageSession
    let image: NSImage

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            Color.black.opacity(0.78)
            Image(nsImage: image)
                .resizable()
                .interpolation(.high)
                .scaledToFit()
                .padding(2)
            Text("\(session.asset.width) × \(session.asset.height) px")
                .font(.system(size: 10, weight: .medium, design: .monospaced))
                .foregroundStyle(.white.opacity(0.9))
                .padding(.horizontal, 7)
                .padding(.vertical, 4)
                .background(Color.black.opacity(0.58), in: Capsule())
                .padding(7)
                .allowsHitTesting(false)
        }
        .frame(minWidth: 120, minHeight: 80)
    }
}
