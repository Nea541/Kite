import AppKit
import Foundation

@main
@MainActor
struct KiteCaptureCLI {
    static func main() async {
        let arguments = Array(CommandLine.arguments.dropFirst())
        guard let capability = arguments.first else {
            KiteCaptureHelperResponse.writeFailure(
                .invalidRequest("usage: kite-capture-macos <capture.sources|capture.image|output.copy>")
            )
            return
        }

        let input = FileHandle.standardInput.readDataToEndOfFile()
        let payload: [String: Any]
        do {
            payload = try decodePayload(input)
        } catch {
            KiteCaptureHelperResponse.writeFailure(
                .invalidRequest("could not decode JSON input: \(error.localizedDescription)")
            )
            return
        }

        do {
            switch capability {
            case "capture.sources":
                let includeThumbnails = payload["includeThumbnails"] as? Bool ?? false
                let sources = try await KiteScreenCaptureBackend().enumerateSources(
                    includeThumbnails: includeThumbnails
                )
                KiteCaptureHelperResponse.writeSuccess(["sources": sources])
            case "capture.image":
                guard let sourceID = payload["sourceId"] as? String, !sourceID.isEmpty else {
                    throw KiteCaptureHelperFailure.invalidRequest("capture.image requires sourceId.")
                }
                let region = captureRect(from: payload["region"])
                let includeCursor = payload["includeCursor"] as? Bool ?? false
                let image = try await KiteScreenCaptureBackend().captureImage(
                    sourceID: sourceID,
                    region: region,
                    includeCursor: includeCursor
                )
                KiteCaptureHelperResponse.writeSuccess([
                    "pngPath": image.pngPath,
                    "scaleFactor": image.scaleFactor,
                    "sourceKind": image.sourceKind,
                    "sourceId": image.sourceId,
                    "sourceName": image.sourceName
                ])
            case "output.copy":
                let result = try copyToPasteboard(payload)
                KiteCaptureHelperResponse.writeSuccess(result)
            default:
                throw KiteCaptureHelperFailure.invalidRequest("unsupported capability: \(capability)")
            }
        } catch let failure as KiteCaptureHelperFailure {
            KiteCaptureHelperResponse.writeFailure(failure)
        } catch {
            KiteCaptureHelperResponse.writeFailure(
                .external("capture_helper_failure", error.localizedDescription, recovery: "重试该操作。")
            )
        }
    }

    private static func decodePayload(_ data: Data) throws -> [String: Any] {
        guard !data.isEmpty else { return [:] }
        let object = try JSONSerialization.jsonObject(with: data)
        return object as? [String: Any] ?? [:]
    }

    private static func captureRect(from value: Any?) -> CGRect? {
        guard let dictionary = value as? [String: Any],
              let x = number(dictionary["x"]),
              let y = number(dictionary["y"]),
              let width = number(dictionary["width"]),
              let height = number(dictionary["height"]) else {
            return nil
        }
        return CGRect(x: x, y: y, width: width, height: height)
    }

    private static func number(_ value: Any?) -> Double? {
        if let number = value as? NSNumber { return number.doubleValue }
        if let number = value as? Double { return number }
        if let number = value as? Int { return Double(number) }
        return nil
    }

    private static func copyToPasteboard(_ payload: [String: Any]) throws -> [String: Any] {
        guard let path = payload["path"] as? String, !path.isEmpty else {
            throw KiteCaptureHelperFailure.invalidRequest("output.copy requires path.")
        }
        let mimeType = payload["mimeType"] as? String ?? "image/png"
        let data = try Data(contentsOf: URL(fileURLWithPath: path))
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()

        let pasteboardType: NSPasteboard.PasteboardType
        switch mimeType {
        case "image/jpeg":
            pasteboardType = NSPasteboard.PasteboardType("public.jpeg")
        case "image/webp":
            pasteboardType = NSPasteboard.PasteboardType("org.webmproject.webp")
        case "image/tiff":
            pasteboardType = .tiff
        default:
            pasteboardType = .png
        }
        guard pasteboard.setData(data, forType: pasteboardType) else {
            throw KiteCaptureHelperFailure.external(
                "clipboard_write_failed",
                "无法把截图写入系统剪贴板。"
            )
        }
        if let image = NSImage(data: data), let tiff = image.tiffRepresentation {
            pasteboard.setData(tiff, forType: .tiff)
        }
        return ["copied": true, "mimeType": mimeType]
    }
}
