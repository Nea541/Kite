import Foundation

struct KiteCaptureOperationTarget: Hashable {
    let sourceID: String
    let region: KiteCaptureRect?
    let displayName: String

    var regionDescription: String {
        guard let region else {
            return "完整来源"
        }
        return "\(Int(region.x)), \(Int(region.y)) · \(Int(region.width)) × \(Int(region.height)) pt"
    }
}

enum KiteCaptureOperationPanel: String, Identifiable, Hashable {
    case longCapture
    case gifRecording

    var id: String { rawValue }
}

enum KiteLongCaptureDirection: String, CaseIterable, Identifiable, Codable, Hashable {
    case vertical
    case horizontal

    var id: String { rawValue }

    var title: String {
        switch self {
        case .vertical: return "纵向"
        case .horizontal: return "横向"
        }
    }
}

enum KiteLongCaptureMode: String, CaseIterable, Identifiable, Codable, Hashable {
    case automatic
    case manual

    var id: String { rawValue }

    var title: String {
        switch self {
        case .automatic: return "自动滚动"
        case .manual: return "手动滚动"
        }
    }
}

enum KiteLongCaptureState: String, Codable, Hashable {
    case running
    case paused
    case finished
    case cancelled
    case failed

    var title: String {
        switch self {
        case .running: return "采集中"
        case .paused: return "已暂停"
        case .finished: return "已完成"
        case .cancelled: return "已取消"
        case .failed: return "失败"
        }
    }

    var isActive: Bool {
        self == .running || self == .paused
    }
}

struct KiteLongCaptureProgress: Codable, Hashable {
    let capturedFrames: UInt32
    let uniqueFrames: UInt32
    let duplicateFrames: UInt32
    let breakpointCount: UInt32
    let capturedPixels: UInt64
    let estimatedWidth: UInt32
    let estimatedHeight: UInt32
    let percent: Double?
    let atEnd: Bool
    let message: String
    let updatedAtUnixMs: UInt64
}

struct KiteLongCaptureOptions: Codable, Hashable {
    let direction: KiteLongCaptureDirection
    let mode: KiteLongCaptureMode
    let frameIntervalMs: UInt64
    let scrollAmount: UInt32
    let maxFrames: UInt32
    let minOverlapPixels: UInt32
    let fixedLeadingPixels: UInt32
    let fixedTrailingPixels: UInt32
    let breakpointPolicy: String
    let stopAfterDuplicateFrames: UInt32
    let includeCursor: Bool
}

struct KiteLongCaptureFrame: Codable, Hashable {
    let index: UInt32
    let capturedAtUnixMs: UInt64
    let sourcePath: String
    let assetPath: String
    let scaleFactor: Double
    let width: UInt32
    let height: UInt32
    let contentStart: UInt32
    let contentLength: UInt32
    let contentSha256: String
    let overlapPixels: UInt32
    let duplicate: Bool
    let accepted: Bool
    let breakpoint: Bool
}

struct KiteLongCaptureBreakpoint: Codable, Hashable {
    let frameIndex: UInt32
    let reason: String
    let overlapPixels: UInt32
    let minimumOverlapPixels: UInt32
    let recovery: String
}

struct KiteLongCaptureFailure: Codable, Hashable {
    let code: String
    let message: String
    let retryable: Bool
    let recovery: String
    let frameIndex: UInt32?
    let occurredAtUnixMs: UInt64
}

struct KiteLongCaptureOperation: Codable, Identifiable, Hashable {
    let schemaVersion: UInt32
    let operationId: String
    let state: KiteLongCaptureState
    let direction: KiteLongCaptureDirection
    let mode: KiteLongCaptureMode
    let sourceId: String?
    let region: KiteCaptureRect?
    let options: KiteLongCaptureOptions
    let createdAtUnixMs: UInt64
    let updatedAtUnixMs: UInt64
    let progress: KiteLongCaptureProgress
    let cancellable: Bool
    let recoveryPoint: String
    let asset: KiteCaptureAsset?
    let frames: [KiteLongCaptureFrame]
    let breakpoints: [KiteLongCaptureBreakpoint]
    let failure: KiteLongCaptureFailure?
    let duplicateStreak: UInt32
    let totalExpectedFrames: UInt32?
    let changed: Bool

    var id: String { operationId }
}

struct KiteLongCaptureControlState: Equatable {
    let canStart: Bool
    let canResume: Bool
    let canCaptureNext: Bool
    let canFinish: Bool
    let canCancel: Bool
    let canOpenResult: Bool

    init(operation: KiteLongCaptureOperation?) {
        guard let operation else {
            canStart = true
            canResume = false
            canCaptureNext = false
            canFinish = false
            canCancel = false
            canOpenResult = false
            return
        }
        canStart = operation.state == .finished || operation.state == .cancelled
        canResume = operation.state == .failed
        canCaptureNext = operation.state == .running && operation.mode == .manual && !operation.progress.atEnd
        canFinish = operation.state.isActive
        canCancel = operation.cancellable && operation.state.isActive
        canOpenResult = operation.asset != nil
    }
}

enum KiteGifRecordingState: String, Codable, Hashable {
    case pending
    case running
    case paused
    case finalizing
    case finished
    case cancelled
    case failed

    var title: String {
        switch self {
        case .pending: return "准备中"
        case .running: return "录制中"
        case .paused: return "已暂停"
        case .finalizing: return "编码中"
        case .finished: return "已完成"
        case .cancelled: return "已取消"
        case .failed: return "失败"
        }
    }

    var isTerminal: Bool {
        self == .finished || self == .cancelled || self == .failed
    }
}

struct KiteGifRecordingProgress: Codable, Hashable {
    let capturedFrames: UInt64
    let sampledFrames: UInt64
    let encodedFrames: UInt64
    let queuedFrames: UInt64
    let droppedFrames: UInt64
    let missedFrameIntervals: UInt64
    let encodedBytes: UInt64
    let elapsedMs: UInt64
    let message: String
}

struct KiteGifRecordingConfig: Codable, Hashable {
    let sourceId: String?
    let region: KiteCaptureRect?
    let fps: UInt32
    let durationMs: UInt64
    let includeCursor: Bool
    let maxWidth: UInt32
    let maxHeight: UInt32
    let maxBytes: UInt64
    let maxFrames: UInt32
    let outputPath: String?
}

struct KiteGifRecordingFailure: Codable, Hashable {
    let kind: String
    let code: String
    let message: String
    let retryable: Bool
    let recovery: String?
}

struct KiteGifRecordingOperation: Codable, Identifiable, Hashable {
    let operationId: String
    let state: KiteGifRecordingState
    let progress: KiteGifRecordingProgress
    let cancellable: Bool
    let recoveryPoint: String
    let config: KiteGifRecordingConfig
    let asset: KiteCaptureAsset?
    let error: KiteGifRecordingFailure?
    let createdAtUnixMs: UInt64
    let updatedAtUnixMs: UInt64
    let changed: Bool

    var id: String { operationId }

    var displayProgress: Double? {
        guard config.durationMs > 0 else { return nil }
        return min(1, max(0, Double(progress.elapsedMs) / Double(config.durationMs)))
    }
}

struct KiteGifRecordingControlState: Equatable {
    let canStart: Bool
    let canPause: Bool
    let canResume: Bool
    let canStop: Bool
    let canCancel: Bool
    let canOpenResult: Bool

    init(operation: KiteGifRecordingOperation?) {
        guard let operation else {
            canStart = true
            canPause = false
            canResume = false
            canStop = false
            canCancel = false
            canOpenResult = false
            return
        }
        canStart = operation.state.isTerminal
        canPause = operation.state == .running
        canResume = operation.state == .paused
        canStop = operation.state == .running || operation.state == .paused
        canCancel = operation.cancellable && !operation.state.isTerminal
        canOpenResult = operation.asset != nil
    }
}

enum KiteCaptureOperationFormatting {
    static func duration(_ milliseconds: UInt64) -> String {
        let totalSeconds = Double(milliseconds) / 1_000
        if totalSeconds < 60 {
            return String(format: "%.1f 秒", totalSeconds)
        }
        let minutes = Int(totalSeconds) / 60
        let seconds = Int(totalSeconds) % 60
        return "\(minutes):\(String(format: "%02d", seconds))"
    }

    static func bytes(_ count: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(count), countStyle: .file)
    }

    static func percent(_ value: Double?) -> String {
        guard let value else { return "按结束条件停止" }
        return "\(Int((value * 100).rounded()))%"
    }
}
