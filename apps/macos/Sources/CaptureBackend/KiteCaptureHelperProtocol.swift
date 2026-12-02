import CoreGraphics
import CoreMedia
import Foundation

struct KiteCaptureHelperFailure: Codable, Error {
    let kind: String
    let code: String
    let message: String
    let retryable: Bool
    let recovery: String?
    let details: [String: String]?

    static func permissionDenied() -> Self {
        Self(
            kind: "external",
            code: "screen_capture_permission_denied",
            message: "Kite 需要“屏幕录制”权限才能枚举窗口和捕获屏幕。",
            retryable: false,
            recovery: "打开“系统设置 > 隐私与安全性 > 屏幕与系统音频录制”，允许 Kite 后重新启动应用。",
            details: ["settingsURL": "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"]
        )
    }

    static func accessibilityPermissionDenied() -> Self {
        Self(
            kind: "external",
            code: "accessibility_permission_denied",
            message: "Kite 需要“辅助功能”权限才能自动滚动长截图。",
            retryable: false,
            recovery: "打开“系统设置 > 隐私与安全性 > 辅助功能”，允许 Kite 后重试；也可切换到手动滚动模式。",
            details: ["settingsURL": "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"]
        )
    }

    static func invalidRequest(_ message: String) -> Self {
        Self(
            kind: "invalid_input",
            code: "invalid_capture_request",
            message: message,
            retryable: false,
            recovery: nil,
            details: nil
        )
    }

    static func sourceNotFound(_ sourceID: String) -> Self {
        Self(
            kind: "not_found",
            code: "capture_source_not_found",
            message: "截图来源不存在或已经关闭：\(sourceID)。",
            retryable: true,
            recovery: "重新枚举截图来源后再试。",
            details: ["sourceId": sourceID]
        )
    }

    static func external(_ code: String, _ message: String, recovery: String? = nil) -> Self {
        Self(
            kind: "external",
            code: code,
            message: message,
            retryable: true,
            recovery: recovery,
            details: nil
        )
    }

    static func unauthorized(_ code: String, _ message: String, recovery: String? = nil) -> Self {
        Self(
            kind: "unauthorized",
            code: code,
            message: message,
            retryable: false,
            recovery: recovery,
            details: nil
        )
    }

    static func unsupported(_ code: String, _ message: String, recovery: String? = nil) -> Self {
        Self(
            kind: "unsupported",
            code: code,
            message: message,
            retryable: false,
            recovery: recovery,
            details: nil
        )
    }

    static func cancelled(_ code: String, _ message: String) -> Self {
        Self(
            kind: "cancelled",
            code: code,
            message: message,
            retryable: false,
            recovery: nil,
            details: nil
        )
    }

    static func internalFailure(_ message: String) -> Self {
        Self(
            kind: "internal",
            code: "capture_helper_failure",
            message: message,
            retryable: true,
            recovery: "重试截图；若问题持续，请重新构建 Kite macOS helper。",
            details: nil
        )
    }
}

struct KiteCaptureHelperImageResult: Codable {
    let pngPath: String
    let scaleFactor: Double
    let sourceKind: String
    let sourceId: String
    let sourceName: String
}

struct KiteCaptureFramePayload {
    let image: CGImage
    let presentationTime: CMTime
    let receivedAt: ContinuousClock.Instant
}

enum KiteCaptureHelperResponse {
    static func writeSuccess(_ data: Any) {
        write(["ok": true, "data": data])
    }

    static func writeFailure(_ failure: KiteCaptureHelperFailure) {
        var error: [String: Any] = [
            "kind": failure.kind,
            "code": failure.code,
            "message": failure.message,
            "retryable": failure.retryable
        ]
        if let recovery = failure.recovery {
            error["recovery"] = recovery
        }
        if let details = failure.details, !details.isEmpty {
            error["details"] = details
        }
        write(["ok": false, "error": error])
    }

    private static func write(_ object: [String: Any]) {
        do {
            let data = try JSONSerialization.data(withJSONObject: object, options: [])
            FileHandle.standardOutput.write(data)
            FileHandle.standardOutput.write(Data([0x0A]))
        } catch {
            let fallback = "{\"ok\":false,\"error\":{\"kind\":\"internal\",\"code\":\"helper_encoding_failed\",\"message\":\"capture helper could not encode its response\",\"retryable\":false}}"
            FileHandle.standardOutput.write(Data(fallback.utf8))
            FileHandle.standardOutput.write(Data([0x0A]))
        }
    }
}
