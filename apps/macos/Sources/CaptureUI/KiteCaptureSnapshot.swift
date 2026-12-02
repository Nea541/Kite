import AppKit
import Foundation

@MainActor
final class KiteCaptureSnapshot {
    let source: KiteCaptureSource
    let asset: KiteCaptureAsset
    let image: NSImage
    let cgImage: CGImage

    init(source: KiteCaptureSource, asset: KiteCaptureAsset) throws {
        guard let image = NSImage(contentsOfFile: asset.tempPath) else {
            throw KiteCaptureClientError.invalidResponse("无法加载截图画面：\(asset.tempPath)")
        }
        var proposed = CGRect(origin: .zero, size: image.size)
        guard let cgImage = image.cgImage(forProposedRect: &proposed, context: nil, hints: nil) else {
            throw KiteCaptureClientError.invalidResponse("无法解码截图画面：\(asset.tempPath)")
        }
        self.source = source
        self.asset = asset
        self.image = image
        self.cgImage = cgImage
    }

    func color(at point: CGPoint) -> NSColor? {
        let pixelX = Int((point.x * source.scaleFactor).rounded())
        let pixelY = Int((point.y * source.scaleFactor).rounded())
        guard pixelX >= 0, pixelY >= 0, pixelX < cgImage.width, pixelY < cgImage.height else {
            return nil
        }
        let bitmap = NSBitmapImageRep(cgImage: cgImage)
        return bitmap.colorAt(x: pixelX, y: max(0, cgImage.height - pixelY - 1))
    }
}

@MainActor
enum KiteCapturePermissionPrompt {
    static func openSettings() {
        let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")!
        NSWorkspace.shared.open(url)
    }

    static func present(_ error: Error, retry: @escaping () -> Void) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Kite 需要屏幕录制权限"
        alert.informativeText = (error as? LocalizedError)?.recoverySuggestion
            ?? "请在“系统设置 > 隐私与安全性 > 屏幕与系统音频录制”中允许 Kite，然后重新启动应用。"
        alert.addButton(withTitle: "打开系统设置")
        alert.addButton(withTitle: "重试")
        alert.addButton(withTitle: "取消")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            if let url = (error as? KiteCaptureClientError)?.settingsURL {
                NSWorkspace.shared.open(url)
            } else {
                openSettings()
            }
        case .alertSecondButtonReturn:
            retry()
        default:
            break
        }
    }
}
