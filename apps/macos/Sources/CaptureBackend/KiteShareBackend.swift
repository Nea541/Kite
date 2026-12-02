import AppKit
import Foundation

@MainActor
final class KiteShareBackend {
    func share(path: String) async throws -> [String: Any] {
        let url = URL(fileURLWithPath: path)
        guard FileManager.default.isReadableFile(atPath: path) else {
            throw KiteCaptureHelperFailure.unauthorized(
                "share_permission_denied",
                "Kite 无法读取要分享的截图文件。",
                recovery: "确认截图临时文件仍存在，然后重试。"
            )
        }
        let target = try await KiteSharePanelController.present(url: url)
        return ["shared": true, "target": target]
    }
}

@MainActor
private final class KiteSharePanelController: NSObject, NSWindowDelegate, NSSharingServicePickerDelegate {
    private let url: URL
    private let panel: NSPanel
    private let shareButton: NSButton
    private var picker: NSSharingServicePicker?
    private var continuation: CheckedContinuation<String, Error>?

    private init(url: URL) {
        self.url = url
        self.panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 360, height: 128),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        self.shareButton = NSButton(title: "分享…", target: nil, action: nil)
        super.init()
        panel.title = "分享截图"
        panel.isReleasedWhenClosed = false
        panel.delegate = self
        shareButton.target = self
        shareButton.action = #selector(openSharePicker)
        shareButton.bezelStyle = .rounded
        let cancelButton = NSButton(title: "取消", target: self, action: #selector(cancel))
        cancelButton.bezelStyle = .rounded
        let buttons = NSStackView(views: [shareButton, cancelButton])
        buttons.orientation = .horizontal
        buttons.spacing = 8
        let label = NSTextField(labelWithString: "选择系统分享目标。Kite 不会上传截图。")
        label.textColor = .secondaryLabelColor
        let stack = NSStackView(views: [label, buttons])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 14
        stack.edgeInsets = NSEdgeInsets(top: 18, left: 18, bottom: 18, right: 18)
        panel.contentView = stack
        panel.center()
    }

    static func present(url: URL) async throws -> String {
        let controller = KiteSharePanelController(url: url)
        return try await withCheckedThrowingContinuation { continuation in
            controller.continuation = continuation
            controller.panel.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
    }

    @objc private func openSharePicker() {
        let picker = NSSharingServicePicker(items: [url])
        self.picker = picker
        picker.delegate = self
        picker.show(relativeTo: shareButton.bounds, of: shareButton, preferredEdge: .minY)
    }

    @objc private func cancel() {
        finish(with: .failure(KiteCaptureHelperFailure.cancelled(
            "share_cancelled",
            "用户取消了系统分享。"
        )))
    }

    func sharingServicePicker(_ sharingServicePicker: NSSharingServicePicker, didChoose service: NSSharingService?) {
        if let service {
            finish(with: .success(service.title))
        } else {
            finish(with: .failure(KiteCaptureHelperFailure.cancelled(
                "share_cancelled",
                "用户关闭了系统分享菜单。"
            )))
        }
    }

    func windowWillClose(_ notification: Notification) {
        if continuation != nil {
            cancel()
        }
    }

    private func finish(with result: Result<String, Error>) {
        guard let continuation else { return }
        self.continuation = nil
        picker?.delegate = nil
        picker = nil
        continuation.resume(with: result)
        panel.close()
    }
}
