import CoreGraphics
import Foundation

struct KiteCaptureRect: Codable, Hashable {
    var x: Double
    var y: Double
    var width: Double
    var height: Double

    init(_ rect: CGRect) {
        x = rect.origin.x
        y = rect.origin.y
        width = rect.width
        height = rect.height
    }

    var cgRect: CGRect {
        CGRect(x: x, y: y, width: width, height: height)
    }
}

enum KiteCaptureSourceKind: String, Codable, Hashable {
    case display
    case window
    case region
}

enum KiteCapturePermission: String, Codable, Hashable {
    case granted
    case denied
    case unknown
}

struct KiteCaptureSource: Codable, Identifiable, Hashable {
    let id: String
    let kind: KiteCaptureSourceKind
    let name: String
    let displayBounds: KiteCaptureRect
    let scaleFactor: Double
    let thumbnailPath: String?
    let permission: KiteCapturePermission
    let displayID: UInt32?
    let windowLayer: Int?

    var isDisplay: Bool { kind == .display }
    var isWindow: Bool { kind == .window }
}

struct KiteCaptureAssetSource: Codable, Hashable {
    let kind: String
    let id: String?
    let displayName: String?
}

struct KiteCaptureAsset: Codable, Identifiable, Hashable {
    let schemaVersion: Int
    let assetId: String
    let source: KiteCaptureAssetSource
    let width: Int
    let height: Int
    let scaleFactor: Double
    let capturedAtUnixMs: UInt64
    let tempPath: String
    let format: String
    let byteLen: UInt64
    let contentSha256: String

    var id: String { assetId }
    var pixelSize: CGSize { CGSize(width: width, height: height) }
}

struct KiteCaptureArtifact: Codable, Identifiable, Hashable {
    let path: String
    let fileName: String
    let format: String
    let width: Int
    let height: Int
    let byteLen: UInt64
    let contentSha256: String
    let createdAtUnixMs: UInt64

    var id: String { path }
}

struct KiteCaptureSourcesPayload: Codable {
    let sources: [KiteCaptureSource]
}

struct KiteCaptureImagePayload: Codable {
    let asset: KiteCaptureAsset
    let permission: KiteCapturePermission
}

struct KiteCaptureMutationPayload: Codable {
    let asset: KiteCaptureAsset
}

struct KiteCaptureSavePayload: Codable {
    let artifact: KiteCaptureArtifact
}

struct KiteCaptureCopyPayload: Codable {
    let copied: Bool
    let mimeType: String
}

struct KiteCaptureSharePayload: Codable {
    let shared: Bool
    let target: String?
}

struct KiteOcrRect: Codable, Hashable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double
}

struct KiteOcrRegion: Codable, Hashable {
    let text: String
    let boundingBox: KiteOcrRect
    let confidence: Double?
    let lineIndex: Int
    let wordIndex: Int?
}

struct KiteOcrLine: Codable, Hashable {
    let text: String
    let boundingBox: KiteOcrRect
    let confidence: Double?
    let regions: [KiteOcrRegion]
}

struct KiteOcrRecognition: Codable {
    let text: String
    let lines: [KiteOcrLine]
    let regions: [KiteOcrRegion]
    let confidence: Double?
    let language: String?
    let localOnly: Bool
}

struct KiteOcrLanguage: Codable, Hashable, Identifiable {
    let tag: String
    let name: String

    var id: String { tag }
}

struct KiteOcrLanguagePayload: Codable {
    let languages: [KiteOcrLanguage]
    let localOnly: Bool
}

struct KiteOutputTextArtifact: Codable {
    let path: String
    let fileName: String
    let format: String
    let byteLen: UInt64
    let contentSha256: String
    let createdAtUnixMs: UInt64
}

struct KiteOutputTextSavePayload: Codable {
    let artifact: KiteOutputTextArtifact
}

struct KiteAnnotationPoint: Codable, Hashable {
    var x: Double
    var y: Double
}

struct KiteAnnotationRect: Codable, Hashable {
    var x: Double
    var y: Double
    var width: Double
    var height: Double

    init(_ rect: CGRect) {
        x = rect.origin.x
        y = rect.origin.y
        width = rect.width
        height = rect.height
    }
}

struct KiteAnnotationColor: Codable, Hashable {
    var r: UInt8
    var g: UInt8
    var b: UInt8
    var a: UInt8

    static let red = KiteAnnotationColor(r: 239, g: 68, b: 68, a: 255)
    static let yellow = KiteAnnotationColor(r: 250, g: 204, b: 21, a: 255)
}

struct KiteAnnotationStyle: Codable, Hashable {
    var color: KiteAnnotationColor
    var strokeWidth: Double
    var fill: Bool
    var opacity: Double

    static func standard(
        color: KiteAnnotationColor = .red,
        strokeWidth: Double = 3,
        fill: Bool = false,
        opacity: Double = 1
    ) -> Self {
        Self(color: color, strokeWidth: strokeWidth, fill: fill, opacity: opacity)
    }
}

struct KiteAnnotationGeometry: Codable, Hashable {
    var rect: KiteAnnotationRect?
    var points: [KiteAnnotationPoint]
}

struct KiteAnnotationOperation: Codable, Identifiable, Hashable {
    let id: String
    let type: String
    var geometry: KiteAnnotationGeometry
    var style: KiteAnnotationStyle
    var text: String?
    var number: UInt32?
    var blockSize: UInt32?
    var blurRadius: UInt32?
    var fontSize: Double?
}

struct KiteAnnotationDocument: Codable {
    var schemaVersion: Int
    var assetId: String
    var baseWidth: Int
    var baseHeight: Int
    var operations: [KiteAnnotationOperation]
    var redoOperations: [KiteAnnotationOperation]
    var revision: UInt64
    var nextNumber: UInt32

    var canUndo: Bool { !operations.isEmpty }
    var canRedo: Bool { !redoOperations.isEmpty }
}

enum KiteCaptureTool: String, CaseIterable, Identifiable {
    case select
    case crop
    case rectangle
    case ellipse
    case arrow
    case line
    case pen
    case highlight
    case text
    case number
    case mosaic
    case blur
    case ocr

    var id: String { rawValue }

    var coreType: String? {
        switch self {
        case .select, .ocr: return nil
        case .crop: return "crop"
        case .rectangle: return "rect"
        case .ellipse: return "ellipse"
        case .arrow: return "arrow"
        case .line: return "line"
        case .pen: return "pen"
        case .highlight: return "highlight"
        case .text: return "text"
        case .number: return "number"
        case .mosaic: return "mosaic"
        case .blur: return "blur"
        }
    }

    var title: String {
        switch self {
        case .select: return "选择"
        case .crop: return "裁剪"
        case .rectangle: return "矩形"
        case .ellipse: return "椭圆"
        case .arrow: return "箭头"
        case .line: return "直线"
        case .pen: return "画笔"
        case .highlight: return "高亮"
        case .text: return "文字"
        case .number: return "序号"
        case .mosaic: return "马赛克"
        case .blur: return "模糊"
        case .ocr: return "OCR 选区"
        }
    }

    var systemImage: String {
        switch self {
        case .select: return "cursorarrow"
        case .crop: return "crop"
        case .rectangle: return "rectangle"
        case .ellipse: return "circle"
        case .arrow: return "arrow.up.right"
        case .line: return "line.diagonal"
        case .pen: return "pencil"
        case .highlight: return "highlighter"
        case .text: return "textformat"
        case .number: return "1.circle"
        case .mosaic: return "square.grid.3x3.fill"
        case .blur: return "drop.halffull"
        case .ocr: return "text.viewfinder"
        }
    }
}

enum KiteCaptureGeometry {
    static func fittedImageRect(imageSize: CGSize, in container: CGSize) -> CGRect {
        guard imageSize.width > 0, imageSize.height > 0,
              container.width > 0, container.height > 0 else {
            return .zero
        }
        let scale = min(container.width / imageSize.width, container.height / imageSize.height)
        let size = CGSize(width: imageSize.width * scale, height: imageSize.height * scale)
        return CGRect(
            x: (container.width - size.width) / 2,
            y: (container.height - size.height) / 2,
            width: size.width,
            height: size.height
        )
    }

    static func imageRect(fromViewRect rect: CGRect, imageFrame: CGRect, imageSize: CGSize) -> CGRect {
        guard imageFrame.width > 0, imageFrame.height > 0 else { return .zero }
        let scaleX = imageSize.width / imageFrame.width
        let scaleY = imageSize.height / imageFrame.height
        return CGRect(
            x: (rect.minX - imageFrame.minX) * scaleX,
            y: (rect.minY - imageFrame.minY) * scaleY,
            width: rect.width * scaleX,
            height: rect.height * scaleY
        ).integral
    }

    static func imagePoint(fromViewPoint point: CGPoint, imageFrame: CGRect, imageSize: CGSize) -> CGPoint {
        guard imageFrame.width > 0, imageFrame.height > 0 else { return .zero }
        return CGPoint(
            x: (point.x - imageFrame.minX) * imageSize.width / imageFrame.width,
            y: (point.y - imageFrame.minY) * imageSize.height / imageFrame.height
        )
    }
}
