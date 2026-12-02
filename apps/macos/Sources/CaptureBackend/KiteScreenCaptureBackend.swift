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
        let sourceRect = region.map { sanitizedRect(CGRect(x: $0.minX / max(1, target.scaleFactor), y: $0.minY / max(1, target.scaleFactor), width: $0.width / max(1, target.scaleFactor), height: $0.height / max(1, target.scaleFactor))) } ?? CGRect(origin: .zero, size: target.frame.size)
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

    @MainActor
    func frames(
        sourceID: String,
        region: CGRect?,
        includeCursor: Bool,
        fps: Int,
        maximumSize: CGSize? = nil
    ) async throws -> AsyncThrowingStream<KiteCaptureFramePayload, Error> {
        try ensureScreenCapturePermission()
        let target = try await resolveTarget(sourceID: sourceID)
        let configuration = SCStreamConfiguration()
        let sourceRect = region.map { sanitizedRect(CGRect(x: $0.minX / max(1, target.scaleFactor), y: $0.minY / max(1, target.scaleFactor), width: $0.width / max(1, target.scaleFactor), height: $0.height / max(1, target.scaleFactor))) } ?? CGRect(origin: .zero, size: target.frame.size)
        let width = sourceRect.width * target.scaleFactor
        let height = sourceRect.height * target.scaleFactor
        guard width.isFinite, height.isFinite, width >= 0.5, height >= 0.5 else {
            throw KiteCaptureHelperFailure.invalidRequest("录制区域必须具有有效尺寸。")
        }
        let scale = maximumSize.map { min(1, $0.width / width, $0.height / height) } ?? 1
        configuration.sourceRect = sourceRect
        configuration.width = max(1, Int((width * scale).rounded(.down)))
        configuration.height = max(1, Int((height * scale).rounded(.down)))
        configuration.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, min(30, fps))))
        configuration.showsCursor = includeCursor
        configuration.capturesAudio = false
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        configuration.colorSpaceName = CGColorSpace.sRGB
        configuration.queueDepth = 3
        if #available(macOS 14.0, *) {
            configuration.scalesToFit = true
        }
        return try await KiteContinuousFrameProducer.open(
            filter: target.filter,
            configuration: configuration,
            context: ciContext,
            queue: Self.captureQueue
        )
    }

    @MainActor
    func collectRecordingFrames(
        sourceID: String,
        region: CGRect?,
        includeCursor: Bool,
        fps: Int,
        durationMs: Int,
        maximumSize: CGSize,
        maxFrames: Int,
        directory: URL,
        controlURL: URL
    ) async throws -> [String: Any] {
        var state = try await RecordingControl.read(from: controlURL)
        var timeline = RecordingTimeline()
        var active = Duration.zero
        var samples: [[String: Any]] = []
        var outputFiles: [URL] = []
        var keepOutput = false
        defer {
            if !keepOutput {
                for file in outputFiles { try? FileManager.default.removeItem(at: file) }
            }
        }

        if !state.isTerminal {
            do {
                try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            } catch {
                throw KiteCaptureHelperFailure.external("recording_output_failed", error.localizedDescription)
            }

            // Consume a bounded stream separately so control and duration work even when no frames arrive.
            var latest: KiteCaptureFramePayload?
            let clock = ContinuousClock()
            var captureReadyAt: ContinuousClock.Instant?
            var started = false
            var captureError: Error?
            let reader = Task {
                do {
                    let stream = try await frames(
                        sourceID: sourceID,
                        region: region,
                        includeCursor: includeCursor,
                        fps: fps,
                        maximumSize: maximumSize
                    )
                    captureReadyAt = clock.now
                    for try await frame in stream {
                        if Task.isCancelled { return }
                        latest = frame
                    }
                    captureError = KiteCaptureHelperFailure.external(
                        "capture_stream_closed", "屏幕录制流已结束。"
                    )
                } catch {
                    captureError = error
                }
            }
            defer { reader.cancel() }

            let duration = Duration.milliseconds(durationMs)
            let interval = Duration.seconds(1) / fps
            var nextSample = Duration.zero
            let filePrefix = "recording-\(UUID().uuidString)"
            while true {
                try Task.checkCancellation()
                let wasRunning = state == .run
                state = try await RecordingControl.read(from: controlURL)
                let now = clock.now
                if !started, let readyAt = captureReadyAt {
                    started = true
                    // ScreenCaptureKit can send its first frame before startCapture returns.
                    if wasRunning && state == .run {
                        timeline.setRunning(true, at: min(readyAt, latest?.receivedAt ?? readyAt))
                    }
                }
                timeline.setRunning(started && state == .run, at: now)
                active = timeline.elapsed(at: now)
                if state.isTerminal || samples.count >= maxFrames { break }
                if let captureError { throw mappedError(captureError) }

                if let frame = latest {
                    latest = nil
                    if let timestamp = timeline.timestamp(for: frame.receivedAt),
                       timestamp >= nextSample, timestamp < duration {
                        let path = directory.appendingPathComponent("\(filePrefix)-\(samples.count).png")
                        outputFiles.append(path)
                        try writePNG(try fittedImage(frame.image, to: maximumSize), to: path)
                        samples.append(["path": path.path, "timestampMs": timestamp.milliseconds])
                        // Stay on the requested sampling grid; missed slots do not produce duplicates.
                        let nextSlot = Int(timestamp / interval) + 1
                        nextSample = interval * nextSlot
                        continue // Recheck control after PNG encoding, even for the final frame.
                    }
                }
                if active >= duration { break }
                try await Task.sleep(for: .milliseconds(8))
            }
        }

        if state == .cancel {
            do {
                for file in outputFiles { try FileManager.default.removeItem(at: file) }
            } catch {
                throw KiteCaptureHelperFailure.external("recording_cleanup_failed", error.localizedDescription)
            }
            outputFiles.removeAll()
            samples.removeAll()
        }
        keepOutput = true
        return [
            "frames": samples,
            "framesDirectory": directory.path,
            "cancelled": state == .cancel,
            "stopped": state == .stop,
            "durationMs": min(durationMs, active.milliseconds)
        ]
    }

    private func fittedImage(_ image: CGImage, to size: CGSize) throws -> CGImage {
        guard CGFloat(image.width) > size.width || CGFloat(image.height) > size.height else { return image }
        let scale = min(size.width / CGFloat(image.width), size.height / CGFloat(image.height))
        let width = max(1, Int((CGFloat(image.width) * scale).rounded(.down)))
        let height = max(1, Int((CGFloat(image.height) * scale).rounded(.down)))
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw KiteCaptureHelperFailure.internalFailure("无法为录制帧创建缩放缓冲区。")
        }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let resized = context.makeImage() else {
            throw KiteCaptureHelperFailure.internalFailure("无法缩放录制帧。")
        }
        return resized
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
        try writePNG(image, to: path)
        return path.path
    }

    private func writePNG(_ image: CGImage, to path: URL) throws {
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

private enum RecordingControl: String, Decodable {
    case run, pause, stop, cancel

    private struct Document: Decodable {
        let state: RecordingControl
    }

    var isTerminal: Bool { self == .stop || self == .cancel }

    static func read(from url: URL) async throws -> RecordingControl {
        // A truncate-and-write update can briefly expose an empty or incomplete JSON document.
        for attempt in 0...10 {
            let data: Data
            do {
                data = try Data(contentsOf: url)
            } catch {
                if attempt == 10 {
                    throw KiteCaptureHelperFailure.external("recording_control_read_failed", error.localizedDescription)
                }
                try await Task.sleep(for: .milliseconds(10))
                continue
            }
            if let document = try? JSONDecoder().decode(Document.self, from: data) { return document.state }
            if attempt < 10 { try await Task.sleep(for: .milliseconds(10)) }
        }
        throw KiteCaptureHelperFailure.invalidRequest("controlPath must contain a JSON state of run, pause, stop, or cancel.")
    }
}

private struct RecordingTimeline {
    private var runStarted: ContinuousClock.Instant?
    private var accumulated = Duration.zero

    mutating func setRunning(_ running: Bool, at instant: ContinuousClock.Instant) {
        if let start = runStarted {
            if !running {
                accumulated += start.duration(to: instant)
                runStarted = nil
            }
        } else if running {
            runStarted = instant
        }
    }

    func elapsed(at instant: ContinuousClock.Instant) -> Duration {
        accumulated + (runStarted?.duration(to: instant) ?? .zero)
    }

    func timestamp(for instant: ContinuousClock.Instant) -> Duration? {
        guard let start = runStarted, instant >= start else { return nil }
        return accumulated + start.duration(to: instant)
    }
}

private extension Duration {
    var milliseconds: Int {
        Int(components.seconds * 1000 + components.attoseconds / 1_000_000_000_000_000)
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
    private let context: CIContext
    private let continuation: AsyncThrowingStream<KiteCaptureFramePayload, Error>.Continuation

    private init(
        context: CIContext,
        continuation: AsyncThrowingStream<KiteCaptureFramePayload, Error>.Continuation
    ) {
        self.context = context
        self.continuation = continuation
        super.init()
    }

    static func open(
        filter: SCContentFilter,
        configuration: SCStreamConfiguration,
        context: CIContext,
        queue: DispatchQueue
    ) async throws -> AsyncThrowingStream<KiteCaptureFramePayload, Error> {
        typealias Frames = AsyncThrowingStream<KiteCaptureFramePayload, Error>
        let pair = Frames.makeStream(bufferingPolicy: .bufferingNewest(1))
        let producer = KiteContinuousFrameProducer(context: context, continuation: pair.continuation)
        let stream = SCStream(filter: filter, configuration: configuration, delegate: producer)
        // Retain the output/delegate until consumption ends; the producer does not own pair.stream.
        pair.continuation.onTermination = { _ in
            Task { [producer] in
                try? await stream.stopCapture()
                try? stream.removeStreamOutput(producer, type: .screen)
            }
        }
        do {
            try stream.addStreamOutput(producer, type: .screen, sampleHandlerQueue: queue)
            try await stream.startCapture()
        } catch {
            pair.continuation.finish(throwing: error)
            throw error
        }
        return pair.stream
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
        let receivedAt = ContinuousClock().now
        let ciImage = CIImage(cvPixelBuffer: pixelBuffer)
        guard let image = context.createCGImage(ciImage, from: ciImage.extent) else {
            continuation.finish(throwing: KiteCaptureHelperFailure.internalFailure("无法从连续屏幕帧创建图像。"))
            return
        }
        continuation.yield(
            KiteCaptureFramePayload(
                image: image,
                presentationTime: CMSampleBufferGetPresentationTimeStamp(sampleBuffer),
                receivedAt: receivedAt
            )
        )
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        continuation.finish(throwing: error)
    }
}
