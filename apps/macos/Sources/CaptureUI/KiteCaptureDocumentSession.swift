import CoreGraphics
import Foundation

enum KiteCaptureCoordinateMapping {
    /// Converts a selection in global screen points to source-local physical pixels.
    ///
    /// `displayPointBounds` uses AppKit's global point coordinate space, including
    /// negative origins for displays to the left of or above the primary display.
    /// The returned rectangle is relative to the capture source and is suitable for
    /// `capture.long` and `recording.gif` region arguments.
    static func sourceLocalPixelRect(
        globalPointRect: CGRect,
        displayPointBounds: CGRect,
        scaleFactor: Double,
        sourcePixelSize: CGSize
    ) -> CGRect {
        let displayBounds = displayPointBounds.standardized
        let globalRect = globalPointRect.standardized
        guard displayBounds.width > 0,
              displayBounds.height > 0,
              globalRect.width > 0,
              globalRect.height > 0 else {
            return .zero
        }

        let clippedGlobal = globalRect.intersection(displayBounds)
        guard clippedGlobal.width > 0, clippedGlobal.height > 0 else {
            return .zero
        }

        let localPoints = clippedGlobal.offsetBy(
            dx: -displayBounds.minX,
            dy: -displayBounds.minY
        )
        return sourceLocalPixelRect(
            localPointRect: localPoints,
            scaleFactor: scaleFactor,
            sourcePixelSize: sourcePixelSize
        )
    }

    /// Converts a selection already relative to one display from points to pixels.
    static func sourceLocalPixelRect(
        localPointRect: CGRect,
        scaleFactor: Double,
        sourcePixelSize: CGSize
    ) -> CGRect {
        let pixelBounds = CGRect(origin: .zero, size: sourcePixelSize).standardized.integral
        let pointRect = localPointRect.standardized
        guard pixelBounds.width >= 1,
              pixelBounds.height >= 1,
              pointRect.width > 0,
              pointRect.height > 0 else {
            return .zero
        }

        let scale = scaleFactor.isFinite && scaleFactor > 0 ? CGFloat(scaleFactor) : 1
        let scaled = CGRect(
            x: pointRect.minX * scale,
            y: pointRect.minY * scale,
            width: pointRect.width * scale,
            height: pointRect.height * scale
        )
        let pixels = scaled.integral.intersection(pixelBounds).integral
        guard pixels.width >= 1, pixels.height >= 1 else { return .zero }
        return pixels
    }
}

enum KiteCaptureDocumentSessionError: LocalizedError, Equatable {
    case assetMismatch
    case baseDimensionsMismatch
    case revisionReversed

    var errorDescription: String? {
        switch self {
        case .assetMismatch:
            return "Core 返回的标注文档属于其他截图资产。"
        case .baseDimensionsMismatch:
            return "Core 返回的标注文档基准尺寸与原始截图不一致。"
        case .revisionReversed:
            return "Core 返回的标注文档版本早于当前状态。"
        }
    }
}

/// Holds one immutable capture asset and the Core-owned annotation document.
///
/// Crop operations only change the rendered asset. `baseAsset` remains the
/// original capture used by `annotation.apply`, so undoing a crop restores the
/// full image and the complete operation history remains in the document.
struct KiteCaptureDocumentSession {
    let baseAsset: KiteCaptureAsset
    private(set) var renderedAsset: KiteCaptureAsset
    private(set) var document: KiteAnnotationDocument

    init(asset: KiteCaptureAsset) {
        baseAsset = asset
        renderedAsset = asset
        document = Self.initialDocument(for: asset)
    }

    mutating func accept(
        document: KiteAnnotationDocument,
        renderedAsset: KiteCaptureAsset
    ) throws {
        guard document.assetId == baseAsset.assetId else {
            throw KiteCaptureDocumentSessionError.assetMismatch
        }
        guard document.baseWidth == baseAsset.width,
              document.baseHeight == baseAsset.height else {
            throw KiteCaptureDocumentSessionError.baseDimensionsMismatch
        }
        guard document.revision >= self.document.revision else {
            throw KiteCaptureDocumentSessionError.revisionReversed
        }
        self.document = document
        self.renderedAsset = renderedAsset
    }

    func documentJSON() throws -> String {
        try Self.encode(document)
    }

    static func initialDocument(for asset: KiteCaptureAsset) -> KiteAnnotationDocument {
        KiteAnnotationDocument(
            schemaVersion: 1,
            assetId: asset.assetId,
            baseWidth: asset.width,
            baseHeight: asset.height,
            operations: [],
            redoOperations: [],
            revision: 0,
            nextNumber: 1
        )
    }

    static func encode(_ document: KiteAnnotationDocument) throws -> String {
        let data = try JSONEncoder().encode(document)
        return String(decoding: data, as: UTF8.self)
    }
}
