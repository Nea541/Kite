import AppKit
import CoreGraphics
import Foundation
import ImageIO
import Vision

struct KiteOcrHelperResult {
    let language: String?
    let lines: [[String: Any]]
}

final class KiteOcrBackend {
    func languages() throws -> [[String: Any]] {
        let tags = try supportedTags()
        return tags.map { tag in
            let locale = Locale(identifier: tag)
            let name = locale.localizedString(forIdentifier: tag) ?? tag
            return ["tag": tag, "name": name]
        }
    }

    func recognize(path: String, languages: [String]) throws -> KiteOcrHelperResult {
        guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            throw KiteCaptureHelperFailure.invalidRequest("OCR 输入图片无法解码。")
        }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = true
        if !languages.isEmpty {
            let supported = Set(try supportedTags().map { $0.lowercased() })
            let unsupported = languages.filter { !supported.contains($0.lowercased()) }
            guard unsupported.isEmpty else {
                throw KiteCaptureHelperFailure.unsupported(
                    "ocr_language_unsupported",
                    "系统未安装以下 OCR 语言：\(unsupported.joined(separator: ", "))。",
                    recovery: "在系统设置中安装对应语言，或改用 ocr.languages 返回的语言标签。"
                )
            }
            request.recognitionLanguages = languages
        }
        if #available(macOS 13.0, *) {
            request.automaticallyDetectsLanguage = languages.isEmpty
        }
        let handler = VNImageRequestHandler(cgImage: image, options: [:])
        do {
            try handler.perform([request])
        } catch {
            throw KiteCaptureHelperFailure.external(
                "ocr_recognition_failed",
                "Vision 文字识别失败：\(error.localizedDescription)",
                recovery: "确认图片可读，并检查系统语言资源后重试。"
            )
        }
        let width = Double(image.width)
        let height = Double(image.height)
        let lines = (request.results ?? []).compactMap { observation -> [String: Any]? in
            guard let candidate = observation.topCandidates(1).first else { return nil }
            let text = candidate.string.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { return nil }
            let box = observation.boundingBox
            let rect: [String: Any] = [
                "x": box.minX * width,
                "y": (1.0 - box.maxY) * height,
                "width": box.width * width,
                "height": box.height * height
            ]
            return [
                "text": text,
                "confidence": min(max(Double(candidate.confidence), 0), 1),
                "boundingBox": rect,
                "regions": []
            ]
        }
        return KiteOcrHelperResult(language: languages.first, lines: lines)
    }

    private func supportedTags() throws -> [String] {
        do {
            return try VNRecognizeTextRequest.supportedRecognitionLanguages(
                for: .accurate,
                revision: VNRecognizeTextRequestRevision3
            )
        } catch {
            throw KiteCaptureHelperFailure.unsupported(
                "ocr_engine_unavailable",
                "当前 macOS 版本没有可用的 Vision 文字识别语言。",
                recovery: "升级 macOS 或安装系统语言资源后重试。"
            )
        }
    }
}
