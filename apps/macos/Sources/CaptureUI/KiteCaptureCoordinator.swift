import AppKit
import Foundation

@MainActor
final class KiteCaptureCoordinator {
    static let shared = KiteCaptureCoordinator()

    private let overlay = KiteCaptureOverlayController()
    private var busy = false
    private var pinRestoreRequested = false

    func restorePinnedWindowsIfNeeded(core: KiteCore) {
        guard !pinRestoreRequested else { return }
        pinRestoreRequested = true
        let client = KiteCaptureCoreClient(core: core)
        Task { @MainActor [weak self] in
            do {
                _ = try await KitePinnedWindowController.restoreOpenSessions(client: client)
            } catch {
                self?.pinRestoreRequested = false
                NSLog("Kite cannot restore pinned windows: %@", error.localizedDescription)
            }
        }
    }

    func start(core: KiteCore) {
        restorePinnedWindowsIfNeeded(core: core)
        guard !busy, !overlay.isActive else { return }
        guard explainPermissionOnFirstUse() else { return }
        busy = true
        let client = KiteCaptureCoreClient(core: core)
        Task { @MainActor in
            defer { busy = false }
            do {
                let sources = try await client.sources(includeThumbnails: false)
                let displays = sources.filter(\.isDisplay)
                guard !displays.isEmpty else {
                    throw KiteCaptureClientError.invalidResponse("没有找到可截图的显示器。")
                }
                let windows = sources.filter(\.isWindow)
                var snapshots: [KiteCaptureSnapshot] = []
                var lastError: Error?
                for display in displays {
                    do {
                        let asset = try await client.capture(sourceID: display.id)
                        snapshots.append(try KiteCaptureSnapshot(source: display, asset: asset))
                    } catch {
                        lastError = error
                    }
                }
                guard !snapshots.isEmpty else {
                    throw lastError ?? KiteCaptureClientError.invalidResponse("无法获取任何显示器画面。")
                }
                let session = KiteCaptureOverlaySession(
                    displaySources: displays,
                    windowSources: windows,
                    snapshots: snapshots
                )
                overlay.present(session: session) { [weak self] result in
                    self?.finish(result, client: client)
                } onCancel: {
                    NSApp.activate(ignoringOtherApps: false)
                }
            } catch {
                present(error, core: core)
            }
        }
    }

    func cancel() {
        overlay.cancel()
    }

    private func finish(_ result: KiteCaptureSelectionResult, client: KiteCaptureCoreClient) {
        Task { @MainActor in
            if let windowSource = result.windowSource {
                do {
                    let windowAsset = try await client.capture(sourceID: windowSource.id)
                    let target = KiteCaptureOperationTarget(
                        sourceID: windowSource.id,
                        region: nil,
                        displayName: windowSource.name
                    )
                    KiteCaptureEditorWindowController.open(asset: windowAsset, client: client, target: target)
                    return
                } catch {
                    // The window may have moved or closed while the overlay was visible.
                    // Fall back to the frozen display region the user selected.
                }
            }
            openFrozenRegion(result, client: client)
        }
    }

    private func openFrozenRegion(_ result: KiteCaptureSelectionResult, client: KiteCaptureCoreClient) {
        let source = result.displaySource
        let asset = result.snapshot.asset
        let displayBounds = source.displayBounds.cgRect
        let globalSelection = result.localRect.offsetBy(
            dx: displayBounds.minX,
            dy: displayBounds.minY
        )
        let pixelRect = KiteCaptureCoordinateMapping.sourceLocalPixelRect(
            globalPointRect: globalSelection,
            displayPointBounds: displayBounds,
            scaleFactor: source.scaleFactor,
            sourcePixelSize: CGSize(width: CGFloat(asset.width), height: CGFloat(asset.height))
        )
        guard pixelRect.width >= 1, pixelRect.height >= 1 else {
            present(KiteCaptureClientError.invalidResponse("选区超出截图边界。"), core: KiteCore())
            return
        }
        let operationRegion = KiteCaptureRect(pixelRect)
        Task { @MainActor in
            do {
                let cropped = try await client.crop(asset: asset, rect: pixelRect)
                let target = KiteCaptureOperationTarget(
                    sourceID: source.id,
                    region: operationRegion,
                    displayName: source.name
                )
                KiteCaptureEditorWindowController.open(asset: cropped, client: client, target: target)
            } catch {
                present(error, core: KiteCore())
            }
        }
    }

    private func explainPermissionOnFirstUse() -> Bool {
        let key = "kite.macos.capture.permission-explained"
        if UserDefaults.standard.bool(forKey: key) {
            return true
        }
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Kite 截图需要屏幕录制权限"
        alert.informativeText = "Kite 仅在本机读取屏幕帧用于截图、窗口选择和标注，不会上传屏幕内容。首次截图时 macOS 会请求授权。"
        alert.addButton(withTitle: "继续")
        alert.addButton(withTitle: "取消")
        guard alert.runModal() == .alertFirstButtonReturn else { return false }
        UserDefaults.standard.set(true, forKey: key)
        return true
    }

    private func present(_ error: Error, core: KiteCore) {
        if (error as? KiteCaptureClientError)?.isPermissionDenied == true {
            KiteCapturePermissionPrompt.present(error) { [weak self] in
                DispatchQueue.main.async {
                    self?.start(core: core)
                }
            }
            return
        }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "无法开始截图"
        alert.informativeText = error.localizedDescription
        alert.addButton(withTitle: "好")
        alert.runModal()
    }
}
