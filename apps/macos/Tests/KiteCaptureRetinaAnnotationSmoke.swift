import CoreGraphics
import Foundation

@main
struct KiteCaptureRetinaAnnotationSmoke {
    static func main() throws {
        let negativeDisplay = CGRect(x: -1920, y: -200, width: 1920, height: 1080)
        let negativeSelection = CGRect(x: -1820, y: -180, width: 400, height: 200)
        let retinaPixels = KiteCaptureCoordinateMapping.sourceLocalPixelRect(
            globalPointRect: negativeSelection,
            displayPointBounds: negativeDisplay,
            scaleFactor: 2,
            sourcePixelSize: CGSize(width: 3840, height: 2160)
        )
        expect(
            retinaPixels == CGRect(x: 200, y: 40, width: 800, height: 400),
            "negative-origin 2x display must produce source-local physical pixels"
        )

        let standardDisplay = CGRect(x: 0, y: 0, width: 1440, height: 900)
        let standardSelection = CGRect(x: 120, y: 80, width: 300, height: 180)
        let standardPixels = KiteCaptureCoordinateMapping.sourceLocalPixelRect(
            globalPointRect: standardSelection,
            displayPointBounds: standardDisplay,
            scaleFactor: 1,
            sourcePixelSize: CGSize(width: 1440, height: 900)
        )
        expect(
            standardPixels == CGRect(x: 120, y: 80, width: 300, height: 180),
            "1x display must remain unchanged in pixel space"
        )

        let clippedPixels = KiteCaptureCoordinateMapping.sourceLocalPixelRect(
            globalPointRect: CGRect(x: 1400, y: 850, width: 100, height: 100),
            displayPointBounds: standardDisplay,
            scaleFactor: 2,
            sourcePixelSize: CGSize(width: 2880, height: 1800)
        )
        expect(
            clippedPixels == CGRect(x: 2800, y: 1700, width: 80, height: 100),
            "physical-pixel conversion must clip to the captured source bounds"
        )

        let target = KiteCaptureOperationTarget(
            sourceID: "display:1",
            region: KiteCaptureRect(retinaPixels),
            displayName: "Retina"
        )
        expect(
            target.region?.cgRect == retinaPixels,
            "long/GIF operation target must carry the same physical-pixel region"
        )
        expect(
            target.regionDescription.hasSuffix("px"),
            "operation target UI must label region units as physical pixels"
        )

        let baseAsset = makeAsset(id: "asset-base", width: 100, height: 80)
        var session = KiteCaptureDocumentSession(asset: baseAsset)
        expect(session.document.operations.isEmpty, "initial annotation history must be empty")
        expect(session.baseAsset.assetId == "asset-base", "session must retain the original asset")

        let cropOperation = KiteAnnotationOperation(
            id: "crop-1",
            type: "crop",
            geometry: KiteAnnotationGeometry(
                rect: KiteAnnotationRect(CGRect(x: 10, y: 5, width: 40, height: 30)),
                points: []
            ),
            style: .standard(),
            text: nil,
            number: nil,
            blockSize: nil,
            blurRadius: nil,
            fontSize: nil
        )
        var croppedDocument = session.document
        croppedDocument.operations.append(cropOperation)
        croppedDocument.revision = 1
        let croppedAsset = makeAsset(id: "asset-rendered-crop", width: 40, height: 30)
        try session.accept(document: croppedDocument, renderedAsset: croppedAsset)
        expect(session.renderedAsset.width == 40, "crop must update only the rendered asset")
        expect(session.baseAsset.width == 100, "crop must preserve the original asset width")
        expect(session.document.baseWidth == 100, "crop must preserve the document base width")
        expect(session.document.operations.count == 1, "crop operation must remain in history")

        var undoneDocument = session.document
        let undoneCrop = undoneDocument.operations.removeLast()
        undoneDocument.redoOperations.append(undoneCrop)
        undoneDocument.revision = 2
        try session.accept(document: undoneDocument, renderedAsset: baseAsset)
        expect(session.renderedAsset.width == 100, "undoing crop must restore the full rendered image")
        expect(session.document.operations.isEmpty, "undo must remove crop from active operations")
        expect(session.document.redoOperations.count == 1, "undo must preserve crop in redo history")
        expect(session.document.canRedo, "crop must remain redoable after undo")
        expect(session.baseAsset.assetId == "asset-base", "undo must not replace the original asset")

        let persisted = try session.documentJSON()
        expect(
            persisted.contains("\"redoOperations\""),
            "serialized document must retain the crop redo history"
        )

        print("Kite capture Retina/annotation smoke passed")
    }

    private static func makeAsset(id: String, width: Int, height: Int) -> KiteCaptureAsset {
        KiteCaptureAsset(
            schemaVersion: 1,
            assetId: id,
            source: KiteCaptureAssetSource(kind: "display", id: "display:1", displayName: "Retina"),
            width: width,
            height: height,
            scaleFactor: 2,
            capturedAtUnixMs: 1,
            tempPath: "/tmp/\(id).png",
            format: "png",
            byteLen: 1,
            contentSha256: String(repeating: "a", count: 64)
        )
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("Kite capture Retina/annotation smoke failed: \(message)\n".utf8))
            exit(1)
        }
    }
}
