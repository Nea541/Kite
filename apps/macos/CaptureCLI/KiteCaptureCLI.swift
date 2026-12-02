import AppKit
import ApplicationServices
import Foundation

@main
@MainActor
struct KiteCaptureCLI {
    static func main() async {
        let arguments = Array(CommandLine.arguments.dropFirst())
        guard let capability = arguments.first else {
            KiteCaptureHelperResponse.writeFailure(
                .invalidRequest("usage: kite-capture-macos <capture.sources|capture.image|recording.gif|capture.long.scroll|ocr.recognize|ocr.languages|output.copy|output.share>")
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
            case "capture.long.scroll":
                KiteCaptureHelperResponse.writeSuccess(try postLongCaptureScroll(payload))
            case "recording.gif":
                let request = try JSONDecoder().decode(RecordingRequest.self, from: input)
                KiteCaptureHelperResponse.writeSuccess(try await request.collect())
            case "output.copy":
                KiteCaptureHelperResponse.writeSuccess(try copyToPasteboard(payload))
            case "ocr.languages":
                let languages = try KiteOcrBackend().languages()
                KiteCaptureHelperResponse.writeSuccess([
                    "languages": languages,
                    "localOnly": true
                ])
            case "ocr.recognize":
                guard let path = payload["path"] as? String, !path.isEmpty else {
                    throw KiteCaptureHelperFailure.invalidRequest("ocr.recognize requires path.")
                }
                let languages = payload["languages"] as? [String] ?? []
                let result = try KiteOcrBackend().recognize(path: path, languages: languages)
                let language: Any = result.language ?? NSNull()
                KiteCaptureHelperResponse.writeSuccess([
                    "language": language,
                    "lines": result.lines
                ])
            case "output.share":
                guard let path = payload["path"] as? String, !path.isEmpty else {
                    throw KiteCaptureHelperFailure.invalidRequest("output.share requires path.")
                }
                KiteCaptureHelperResponse.writeSuccess(try await KiteShareBackend().share(path: path))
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

    private static func postLongCaptureScroll(_ payload: [String: Any]) throws -> [String: Any] {
        guard let direction = payload["direction"] as? String,
              direction == "vertical" || direction == "horizontal" else {
            throw KiteCaptureHelperFailure.invalidRequest("capture.long.scroll requires vertical or horizontal direction.")
        }
        let rawAmount = payload["amount"] as? Int ?? 1
        let amount = Int32(max(1, min(100, rawAmount)))
        let promptKey = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        let options = [promptKey: true] as CFDictionary
        guard AXIsProcessTrustedWithOptions(options) else {
            throw KiteCaptureHelperFailure.accessibilityPermissionDenied()
        }
        let vertical = direction == "vertical" ? -amount * 120 : 0
        let horizontal = direction == "horizontal" ? amount * 120 : 0
        guard let event = CGEvent(
            scrollWheelEvent2Source: nil,
            units: .pixel,
            wheelCount: 2,
            wheel1: vertical,
            wheel2: horizontal,
            wheel3: 0
        ) else {
            throw KiteCaptureHelperFailure.external(
                "long_capture_scroll_failed",
                "无法创建 macOS 滚动事件。",
                recovery: "重试自动长截图，或切换到手动滚动模式。"
            )
        }
        event.post(tap: .cghidEventTap)
        return [
            "posted": true,
            "direction": direction,
            "amount": Int(amount),
            "accessibilityPermission": "granted"
        ]
    }

    private static func copyToPasteboard(_ payload: [String: Any]) throws -> [String: Any] {
        if let text = payload["text"] as? String {
            guard !text.isEmpty else {
                throw KiteCaptureHelperFailure.invalidRequest("output.copy text must not be empty.")
            }
            let pasteboard = NSPasteboard.general
            pasteboard.clearContents()
            guard pasteboard.setString(text, forType: .string) else {
                throw KiteCaptureHelperFailure.external(
                    "clipboard_write_failed",
                    "无法把文本写入系统剪贴板。"
                )
            }
            return ["copied": true, "mimeType": "text/plain"]
        }
        guard let path = payload["path"] as? String, !path.isEmpty else {
            throw KiteCaptureHelperFailure.invalidRequest("output.copy requires path or text.")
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

private struct RecordingRequest: Decodable {
    struct Region: Decodable {
        let x: Double
        let y: Double
        let width: Double
        let height: Double

        func rect() throws -> CGRect {
            guard [x, y, width, height, x + width, y + height].allSatisfy(\.isFinite),
                  width >= 0.5, height >= 0.5 else {
                throw KiteCaptureHelperFailure.invalidRequest("region must have finite coordinates and positive dimensions.")
            }
            return CGRect(x: x, y: y, width: width, height: height)
        }
    }

    let sourceId: String
    let region: Region?
    let includeCursor: Bool?
    let fps: Int?
    let durationMs: Int?
    let maxWidth: Int?
    let maxHeight: Int?
    let maxFrames: Int?
    let framesDirectory: String
    let controlPath: String

    @MainActor
    func collect() async throws -> [String: Any] {
        guard !sourceId.isEmpty else {
            throw KiteCaptureHelperFailure.invalidRequest("recording.gif requires sourceId.")
        }
        guard [framesDirectory, controlPath].allSatisfy({ $0.hasPrefix("/") && !$0.utf8.contains(0) }) else {
            throw KiteCaptureHelperFailure.invalidRequest("framesDirectory and controlPath must be absolute paths.")
        }
        let fps = try checked(fps ?? 15, upperBound: 30, name: "fps")
        let durationMs = try checked(durationMs ?? 30_000, upperBound: 30_000, name: "durationMs")
        let width = try checked(maxWidth ?? 1920, upperBound: 4096, name: "maxWidth")
        let height = try checked(maxHeight ?? 1080, upperBound: 4096, name: "maxHeight")
        let frameLimit = try checked(maxFrames ?? (durationMs * fps + 999) / 1000, upperBound: 1800, name: "maxFrames")

        return try await KiteScreenCaptureBackend().collectRecordingFrames(
            sourceID: sourceId,
            region: try region?.rect(),
            includeCursor: includeCursor ?? false,
            fps: fps,
            durationMs: durationMs,
            maximumSize: CGSize(width: width, height: height),
            maxFrames: frameLimit,
            directory: URL(fileURLWithPath: framesDirectory, isDirectory: true),
            controlURL: URL(fileURLWithPath: controlPath)
        )
    }

    private func checked(_ value: Int, upperBound: Int, name: String) throws -> Int {
        guard (1...upperBound).contains(value) else {
            throw KiteCaptureHelperFailure.invalidRequest("\(name) must be between 1 and \(upperBound).")
        }
        return value
    }
}
