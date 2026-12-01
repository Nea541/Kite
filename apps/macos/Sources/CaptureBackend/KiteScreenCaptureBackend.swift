import AppKit
import CoreGraphics
import CoreImage
import CoreMedia
import CoreVideo
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

final class KiteScreenCaptureBackend {
    private static let captureQueue = DispatchQueue(label: "com.wyz541.kite.capture.samples", qos: .userInitiated)
    private let ciContext = CIContext(options: [.cacheIntermediates: false])

    func enumerateSources(includeThumbnails: Bool) async throws -> [[String: Any]] {
        try ensureScreenCapturePermission()
        do {
            let content = try await SCShareableContent.excludingDesktopWindows(
                false,
                onScreenWindowsOnly: true
            )
            let displays = content.displays.sorted { $0.displayID < $1.displayID }
            var sources: [[String: Any]] = []
            for (index, display) in displays.enumerated() {
                let screen = screen(for: display.displayID)
                let bounds = display.frame
                let scale = screen?.backingScaleFactor ?? fallbackScale(for: display)
                sources.append([
                    "id": "display:\(display.displayID)",
                    "kind": "display",
                    "name": screen?.localizedName ?? "显示器 \(index + 1)",
                    "displayBounds": rectObject(bounds),
                    "scaleFactor": scale,
                    "thumbnailPath": NSNull(),
                    "permission": "granted",
                    "displayID": display.displayID
                ])
            }

            let windows = content.windows
                .filter { window in
                    window.isOnScreen
                        && window.frame.width >= 2
                        && window.frame.height >= 2
                        && window.windowLayer == 0
                        && (window.title?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
                            || window.owningApplication?.applicationName.isEmpty == false)
                }
                .sorted { lhs, rhs in
                    if lhs.windowLayer != rhs.windowLayer {
                        return lhs.windowLayer < rhs.windowLayer
                    }
                    return lhs.windowID < rhs.windowID
                }
                .prefix(500)

            for window in windows {
                let applicationName = window.owningApplication?.applicationName
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let title = window.title?.trimmingCharacters(in: .whitespacesAndNewlines)
                let name = [applicationName, title]
                    .compactMap { value in value?.isEmpty == false ? value : nil }
                    .joined(separator: " — ")
                sources.append([
                    "id": "window:\(window.windowID)",
                    "kind": "window",
                    "name": name.isEmpty ? "窗口 \(window.windowID)" : name,
                    "displayBounds": rectObject(window.frame),
                    "scaleFactor": scaleFactor(for: window.frame),
                    "thumbnailPath": NSNull(),
                    "permission": "granted",
                    "windowLayer": window.windowLayer
                ])
            }
            _ = includeThumbnails
            return sources
        } catch {
            throw mappedError(error)
        }
    }

    func captureImage(
        sourceID: String,
        region: CGRect?,
        includeCursor: Bool
    ) async throws -> KiteCaptureHelperImageResult {
        try ensureScreenCapturePermission()
        let target = try await resolveTarget(sourceID: sourceID)
        let filter = target.filter
        let configuration = SCStreamConfiguration()
        let targetScale = target.scaleFactor
        let sourceRect = region.map(sanitizedRect) ?? CGRect(origin: .zero, size: target.frame.size)
        guard sourceRect.width >= 0.5, sourceRect.height >= 0.5 else {
            throw KiteCaptureHelperFailure.invalidRequest("截图区域必须大于零。")
        }
        configuration.sourceRect = sourceRect
        let requestedWidth = max(1, Int((sourceRect.width * targetScale).rounded()))
        let requestedHeight = max(1, Int((sourceRect.height * targetScale).rounded()))
        configuration.width = requestedWidth
        configuration.height = requestedHeight
        configuration.showsCursor = includeCursor
        configuration.capturesAudio = false
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        configuration.colorSpaceName = CGColorSpace.sRGB
        configuration.queueDepth = 1
        if #available(macOS 14.0, *) {
            configuration.scalesToFit = true
        }

        let image: CGImage
        do {
            if #available(macOS 14.0, *) {
                image = try await SCScreenshotManager.captureImage(
                    contentFilter: filter,
                    configuration: configuration
                )
            } else {
                image = try await captureSingleFrame(filter: filter, configuration: configuration)
            }
        } catch {
            throw mappedError(error)
        }

        let scale = Double(image.width) / Double(max(1, sourceRect.width))
        let pngPath = try writePNG(image)
        return KiteCaptureHelperImageResult(
            pngPath: pngPath,
            scaleFactor: scale,
            sourceKind: region == nil ? target.kind : "region",
            sourceId: sourceID,
            sourceName: target.name
        )
    }

    func frames(
        sourceID: String,
        region: CGRect?,
        includeCursor: Bool,
        fps: Int
    ) async throws -> AsyncThrowingStream<KiteCaptureFramePayload, Error> {
        try ensureScreenCapturePermission()
        let target = try await resolveTarget(sourceID: sourceID)
        let configuration = SCStreamConfiguration()
        let sourceRect = region.map(sanitizedRect) ?? CGRect(origin: .zero, size: target.frame.size)
        configuration.width = max(1, Int((sourceRect.width * target.scaleFactor).rounded()))
        configuration.height = max(1, Int((sourceRect.height * target.scaleFactor).rounded()))
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, min(30, fps))))
        configuration.showsCursor = includeCursor
        configuration.capturesAudio = false
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        configuration.colorSpaceName = CGColorSpace.sRGB
        configuration.queueDepth = 3
        if #available(macOS 14.0, *) {
            configuration.scalesToFit = true
        }
        let producer = try await KiteContinuousFrameProducer.open(
            filter: target.filter,
            configuration: configuration,
            context: ciContext,
            queue: Self.captureQueue
        )
        return producer.frames
    }

    private func ensureScreenCapturePermission() throws {
        if CGPreflightScreenCaptureAccess() {
            return
        }
        if CGRequestScreenCaptureAccess() {
            return
        }
        throw KiteCaptureHelperFailure.permissionDenied()
    }

    private func resolveTarget(sourceID: String) async throws -> KiteCaptureTarget {
        let content: SCShareableContent
        do {
            content = try await SCShareableContent.excludingDesktopWindows(
                false,
                onScreenWindowsOnly: true
            )
        } catch {
            throw mappedError(error)
        }
        let parts = sourceID.split(separator: ":", maxSplits: 1).map(String.init)
        guard parts.count == 2, let identifier = UInt32(parts[1]) else {
            throw KiteCaptureHelperFailure.invalidRequest("无效的截图来源标识：\(sourceID)。")
        }
        switch parts[0] {
        case "display":
            guard let display = content.displays.first(where: { $0.displayID == identifier }) else {
                throw KiteCaptureHelperFailure.sourceNotFound(sourceID)
            }
            let screen = screen(for: display.displayID)
            let name = screen?.localizedName ?? "显示器 \(display.displayID)"
            return KiteCaptureTarget(
                filter: SCContentFilter(display: display, excludingWindows: []),
                frame: display.frame,
                scaleFactor: screen?.backingScaleFactor ?? fallbackScale(for: display),
                kind: "display",
                name: name
            )
        case "window":
            guard let window = content.windows.first(where: { $0.windowID == identifier }) else {
                throw KiteCaptureHelperFailure.sourceNotFound(sourceID)
            }
            let applicationName = window.owningApplication?.applicationName
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let title = window.title?.trimmingCharacters(in: .whitespacesAndNewlines)
            let name = [applicationName, title]
                .compactMap { value in value?.isEmpty == false ? value : nil }
                .joined(separator: " — ")
            return KiteCaptureTarget(
                filter: SCContentFilter(desktopIndependentWindow: window),
                frame: window.frame,
                scaleFactor: scaleFactor(for: window.frame),
                kind: "window",
                name: name.isEmpty ? "窗口 \(window.windowID)" : name
            )
        default:
            throw KiteCaptureHelperFailure.invalidRequest("不支持的截图来源类型：\(parts[0])。")
        }
    }

    private func captureSingleFrame(
        filter: SCContentFilter,
        configuration: SCStreamConfiguration
    ) async throws -> CGImage {
        let capture = KiteSingleFrameCapture(
            filter: filter,
            configuration: configuration,
            context: ciContext,
            queue: Self.captureQueue
        )
        return try await capture.capture()
    }

    private func screen(for displayID: CGDirectDisplayID) -> NSScreen? {
        NSScreen.screens.first { screen in
            guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else {
                return false
            }
            return CGDirectDisplayID(number.uint32Value) == displayID
        }
    }

    private func fallbackScale(for display: SCDisplay) -> CGFloat {
        let width = max(1, display.width)
        let points = max(1, Int(display.frame.width.rounded()))
        return CGFloat(width) / CGFloat(points)
    }

    private func scaleFactor(for frame: CGRect) -> CGFloat {
        let candidates = NSScreen.screens.compactMap { screen -> (NSScreen, CGFloat)? in
            let intersection = screen.frame.intersection(frame)
            guard !intersection.isNull else { return nil }
            return (screen, intersection.width * intersection.height)
        }
        if let best = candidates.max(by: { $0.1 < $1.1 }) {
            return best.0.backingScaleFactor
        }
        return NSScreen.main?.backingScaleFactor ?? 1
    }

    private func sanitizedRect(_ rect: CGRect) -> CGRect {
        let normalized = CGRect(
            x: min(rect.minX, rect.maxX),
            y: min(rect.minY, rect.maxY),
            width: abs(rect.width),
            height: abs(rect.height)
        )
        return normalized.width >= 0.5 && normalized.height >= 0.5 ? normalized : .zero
    }

    private func rectObject(_ rect: CGRect) -> [String: Double] {
        [
            "x": Double(rect.origin.x),
            "y": Double(rect.origin.y),
            "width": Double(rect.width),
            "height": Double(rect.height)
        ]
    }

    private func writePNG(_ image: CGImage) throws -> String {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-capture-helper", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let path = directory.appendingPathComponent("capture-\(UUID().uuidString).png")
        guard let destination = CGImageDestinationCreateWithURL(
            path as CFURL,
            UTType.png.identifier as CFString,
            1,
            nil
        ) else {
            throw KiteCaptureHelperFailure.internalFailure("无法创建 PNG 输出。")
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw KiteCaptureHelperFailure.internalFailure("无法完成 PNG 编码。")
        }
        return path.path
    }

    private func mappedError(_ error: Error) -> Error {
        if let helper = error as? KiteCaptureHelperFailure {
            return helper
        }
        let nsError = error as NSError
        let description = nsError.localizedDescription
        let lower = description.lowercased()
        if lower.contains("declined")
            || lower.contains("permission")
            || lower.contains("not authorized")
            || lower.contains("tcc") {
            return KiteCaptureHelperFailure.permissionDenied()
        }
        if lower.contains("no longer") || lower.contains("not found") || lower.contains("disappear") {
            return KiteCaptureHelperFailure.sourceNotFound("window")
        }
        return KiteCaptureHelperFailure.external(
            "screen_capture_failed",
            description,
            recovery: "确认应用仍在屏幕上且未被系统保护，然后重试。"
        )
    }
}

private struct KiteCaptureTarget {
    let filter: SCContentFilter
    let frame: CGRect
    let scaleFactor: CGFloat
    let kind: String
    let name: String
}

private final class KiteSingleFrameCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    private let stream: SCStream
    private let context: CIContext
    private let queue: DispatchQueue
    private let lock = NSLock()
    private var continuation: CheckedContinuation<CGImage, Error>?
    private var completed = false

    init(
        filter: SCContentFilter,
        configuration: SCStreamConfiguration,
        context: CIContext,
        queue: DispatchQueue
    ) {
        self.stream = SCStream(filter: filter, configuration: configuration, delegate: nil)
        self.context = context
        self.queue = queue
        super.init()
    }

    func capture() async throws -> CGImage {
        try await withCheckedThrowingContinuation { continuation in
            lock.lock()
            self.continuation = continuation
            lock.unlock()
            do {
                try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
                Task {
                    do {
                        try await stream.startCapture()
                    } catch {
                        finish(.failure(error))
                    }
                }
            } catch {
                finish(.failure(error))
            }
        }
    }

    func stream(
        _ stream: SCStream,
        didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
        of type: SCStreamOutputType
    ) {
        guard type == .screen,
              let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else {
            return
        }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(
            sampleBuffer,
            createIfNecessary: false
        ) as? [[SCStreamFrameInfo: Any]],
           let rawStatus = attachments.first?[.status] as? Int,
           let status = SCFrameStatus(rawValue: rawStatus),
           status != .complete {
            return
        }
        let ciImage = CIImage(cvPixelBuffer: pixelBuffer)
        guard let image = context.createCGImage(ciImage, from: ciImage.extent) else {
            finish(.failure(KiteCaptureHelperFailure.internalFailure("无法从屏幕帧创建图像。")))
            return
        }
        finish(.success(image))
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        finish(.failure(error))
    }

    private func finish(_ result: Result<CGImage, Error>) {
        lock.lock()
        guard !completed, let continuation else {
            lock.unlock()
            return
        }
        completed = true
        self.continuation = nil
        lock.unlock()
        Task {
            try? await stream.stopCapture()
        }
        continuation.resume(with: result)
    }
}

private final class KiteContinuousFrameProducer: NSObject, SCStreamOutput, SCStreamDelegate {
    let frames: AsyncThrowingStream<KiteCaptureFramePayload, Error>
    private let stream: SCStream
    private let context: CIContext
    private let continuation: AsyncThrowingStream<KiteCaptureFramePayload, Error>.Continuation

    private init(
        filter: SCContentFilter,
        configuration: SCStreamConfiguration,
        context: CIContext,
        queue: DispatchQueue
    ) throws {
        let pair = AsyncThrowingStream<KiteCaptureFramePayload, Error>.makeStream()
        self.frames = pair.stream
        self.continuation = pair.continuation
        self.stream = SCStream(filter: filter, configuration: configuration, delegate: nil)
        self.context = context
        super.init()
        try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
    }

    static func open(
        filter: SCContentFilter,
        configuration: SCStreamConfiguration,
        context: CIContext,
        queue: DispatchQueue
    ) async throws -> KiteContinuousFrameProducer {
        let producer = try KiteContinuousFrameProducer(
            filter: filter,
            configuration: configuration,
            context: context,
            queue: queue
        )
        try await producer.stream.startCapture()
        return producer
    }

    func stream(
        _ stream: SCStream,
        didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
        of type: SCStreamOutputType
    ) {
        guard type == .screen,
              let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else {
            return
        }
        let ciImage = CIImage(cvPixelBuffer: pixelBuffer)
        guard let image = context.createCGImage(ciImage, from: ciImage.extent) else {
            continuation.finish(throwing: KiteCaptureHelperFailure.internalFailure("无法从连续屏幕帧创建图像。"))
            return
        }
        continuation.yield(
            KiteCaptureFramePayload(
                image: image,
                presentationTime: CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
            )
        )
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        continuation.finish(throwing: error)
    }

    deinit {
        continuation.finish()
    }
}
