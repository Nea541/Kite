import Foundation

enum KiteCaptureClientError: LocalizedError {
    case capability(kind: String, code: String, message: String, retryable: Bool, recovery: String?, details: [String: Any]?)
    case invalidResponse(String)

    var errorDescription: String? {
        switch self {
        case .capability(_, _, let message, _, _, _):
            return message
        case .invalidResponse(let message):
            return message
        }
    }

    var recoverySuggestion: String? {
        switch self {
        case .capability(_, _, _, _, let recovery, _):
            return recovery
        case .invalidResponse:
            return nil
        }
    }

    var code: String? {
        switch self {
        case .capability(_, let code, _, _, _, _):
            return code
        case .invalidResponse:
            return nil
        }
    }

    var settingsURL: URL? {
        guard case .capability(_, _, _, _, _, let details) = self,
              let value = details?["settingsURL"] as? String else {
            return nil
        }
        return URL(string: value)
    }

    var isPermissionDenied: Bool {
        code == "screen_capture_permission_denied"
    }
}

final class KiteCaptureCoreClient {
    private let core: KiteCore

    init(core: KiteCore) {
        self.core = core
    }

    func sources(includeThumbnails: Bool = false) async throws -> [KiteCaptureSource] {
        let data = try await invokeCapability(
            "capture.sources",
            arguments: ["includeThumbnails": includeThumbnails]
        )
        return try decode(KiteCaptureSourcesPayload.self, from: data).sources
    }

    func capture(
        sourceID: String,
        region: CGRect? = nil,
        includeCursor: Bool = false
    ) async throws -> KiteCaptureAsset {
        var arguments: [String: Any] = [
            "sourceId": sourceID,
            "includeCursor": includeCursor
        ]
        if let region {
            arguments["region"] = [
                "x": region.origin.x,
                "y": region.origin.y,
                "width": region.width,
                "height": region.height
            ]
        }
        let data = try await invokeCapability("capture.image", arguments: arguments)
        return try decode(KiteCaptureImagePayload.self, from: data).asset
    }

    /// `annotation.edit` has no create action, so seed only the stable document
    /// schema. Every subsequent mutation is dispatched back through Core.
    func newAnnotationDocument(for asset: KiteCaptureAsset) throws -> String {
        try KiteCaptureDocumentSession.encode(
            KiteCaptureDocumentSession.initialDocument(for: asset)
        )
    }

    func push(
        _ operation: KiteAnnotationOperation,
        onto documentJSON: String
    ) async throws -> KiteAnnotationDocument {
        try await edit(
            action: "push",
            operation: jsonObject(operation),
            documentJSON: documentJSON
        )
    }

    func undo(documentJSON: String) async throws -> KiteAnnotationDocument {
        try await edit(action: "undo", operation: nil, documentJSON: documentJSON)
    }

    func redo(documentJSON: String) async throws -> KiteAnnotationDocument {
        try await edit(action: "redo", operation: nil, documentJSON: documentJSON)
    }

    func crop(asset: KiteCaptureAsset, rect: CGRect) async throws -> KiteCaptureAsset {
        let documentJSON = try newAnnotationDocument(for: asset)
        let operation = KiteAnnotationOperation(
            id: UUID().uuidString,
            type: "crop",
            geometry: KiteAnnotationGeometry(rect: KiteAnnotationRect(rect), points: []),
            style: .standard(),
            text: nil,
            number: nil,
            blockSize: nil,
            blurRadius: nil,
            fontSize: nil
        )
        let croppedDocument = try await push(operation, onto: documentJSON)
        let croppedDocumentJSON = try KiteCaptureDocumentSession.encode(croppedDocument)
        let data = try await invokeCapability(
            "annotation.apply",
            arguments: [
                "assetPath": asset.tempPath,
                "document": jsonObject(from: croppedDocumentJSON),
                "format": "png"
            ]
        )
        return try decode(KiteCaptureMutationPayload.self, from: data).asset
    }

    func render(asset: KiteCaptureAsset, documentJSON: String) async throws -> KiteCaptureAsset {
        let data = try await invokeCapability(
            "annotation.apply",
            arguments: [
                "assetPath": asset.tempPath,
                "document": jsonObject(from: documentJSON),
                "format": "png"
            ]
        )
        return try decode(KiteCaptureMutationPayload.self, from: data).asset
    }

    func save(
        asset: KiteCaptureAsset,
        documentJSON: String,
        path: String,
        format: String = "png"
    ) async throws -> KiteCaptureArtifact {
        let data = try await invokeCapability(
            "output.save",
            arguments: [
                "assetPath": asset.tempPath,
                "document": jsonObject(from: documentJSON),
                "format": format,
                "destination": ["kind": "file", "path": path],
                "conflictPolicy": "append"
            ]
        )
        return try decode(KiteCaptureSavePayload.self, from: data).artifact
    }

    func copy(asset: KiteCaptureAsset, documentJSON: String) async throws -> KiteCaptureCopyPayload {
        let data = try await invokeCapability(
            "output.copy",
            arguments: [
                "assetPath": asset.tempPath,
                "document": jsonObject(from: documentJSON),
                "format": "png"
            ]
        )
        return try decode(KiteCaptureCopyPayload.self, from: data)
    }

    func copyText(_ text: String) async throws -> KiteCaptureCopyPayload {
        let data = try await invokeCapability(
            "output.copy",
            arguments: ["text": text]
        )
        return try decode(KiteCaptureCopyPayload.self, from: data)
    }

    func saveText(_ text: String, path: String) async throws -> KiteOutputTextArtifact {
        let data = try await invokeCapability(
            "output.saveText",
            arguments: [
                "text": text,
                "destination": ["kind": "file", "path": path],
                "conflictPolicy": "append"
            ]
        )
        return try decode(KiteOutputTextSavePayload.self, from: data).artifact
    }

    func recognize(
        asset: KiteCaptureAsset,
        region: CGRect?,
        languages: [String] = [],
        minimumConfidence: Double = 0
    ) async throws -> KiteOcrRecognition {
        var arguments: [String: Any] = [
            "assetPath": asset.tempPath,
            "languages": languages,
            "minimumConfidence": minimumConfidence
        ]
        if let region {
            arguments["region"] = [
                "x": region.origin.x,
                "y": region.origin.y,
                "width": region.width,
                "height": region.height
            ]
        }
        let data = try await invokeCapability("ocr.recognize", arguments: arguments)
        return try decode(KiteOcrRecognition.self, from: data)
    }

    func ocrLanguages() async throws -> [KiteOcrLanguage] {
        let data = try await invokeCapability("ocr.languages", arguments: [:])
        return try decode(KiteOcrLanguagePayload.self, from: data).languages
    }

    func inspectPins(includeClosed: Bool = false) async throws -> [KitePinnedImageSession] {
        let data = try await invokeCapability(
            "pin.inspect",
            arguments: [
                "action": "list",
                "includeClosed": includeClosed
            ],
            readOnly: true
        )
        return try decode(KitePinnedSessionListPayload.self, from: data).sessions
    }

    func createPin(
        sessionID: String,
        asset: KiteCaptureAsset,
        x: Double,
        y: Double,
        width: Double,
        height: Double,
        opacity: Double = 1,
        layer: Int32 = 0
    ) async throws -> KitePinnedImageSession {
        let data = try await invokeCapability(
            "pin.session",
            arguments: [
                "action": "create",
                "sessionId": sessionID,
                "asset": try jsonObject(asset),
                "x": x,
                "y": y,
                "width": width,
                "height": height,
                "opacity": opacity,
                "layer": layer
            ]
        )
        return try decode(KitePinnedSessionMutationPayload.self, from: data).session
    }

    func updatePin(
        sessionID: String,
        x: Double,
        y: Double,
        width: Double,
        height: Double
    ) async throws -> KitePinnedImageSession {
        let data = try await invokeCapability(
            "pin.session",
            arguments: [
                "action": "update",
                "sessionId": sessionID,
                "x": x,
                "y": y,
                "width": width,
                "height": height
            ]
        )
        return try decode(KitePinnedSessionMutationPayload.self, from: data).session
    }

    func closePin(sessionID: String) async throws -> KitePinnedImageSession {
        let data = try await invokeCapability(
            "pin.session",
            arguments: [
                "action": "close",
                "sessionId": sessionID
            ]
        )
        return try decode(KitePinnedSessionMutationPayload.self, from: data).session
    }

    func share(asset: KiteCaptureAsset, documentJSON: String) async throws -> KiteCaptureSharePayload {
        let data = try await invokeCapability(
            "output.share",
            arguments: [
                "assetPath": asset.tempPath,
                "document": jsonObject(from: documentJSON),
                "format": "png"
            ]
        )
        return try decode(KiteCaptureSharePayload.self, from: data)
    }

    func captureLong(
        action: String,
        operationID: String? = nil,
        target: KiteCaptureOperationTarget? = nil,
        direction: KiteLongCaptureDirection = .vertical,
        mode: KiteLongCaptureMode = .manual,
        frameIntervalMs: UInt64 = 500
    ) async throws -> KiteLongCaptureOperation {
        var arguments: [String: Any] = ["action": action]
        if let operationID {
            arguments["operationId"] = operationID
        }
        if action == "start" {
            guard let target else {
                throw KiteCaptureClientError.invalidResponse("当前窗口没有可复用的屏幕选区。")
            }
            arguments["sourceId"] = target.sourceID
            if let region = target.region {
                arguments["region"] = Self.captureRegionObject(region)
            }
            arguments["direction"] = direction.rawValue
            arguments["mode"] = mode.rawValue
            arguments["frameIntervalMs"] = frameIntervalMs
        }
        let data = try await invokeCapability("capture.long", arguments: arguments)
        return try decode(KiteLongCaptureOperation.self, from: data)
    }

    func recordingGIF(
        action: String,
        operationID: String? = nil,
        target: KiteCaptureOperationTarget? = nil,
        fps: UInt32 = 15,
        durationMs: UInt64 = 10_000,
        includeCursor: Bool = false
    ) async throws -> KiteGifRecordingOperation {
        var arguments: [String: Any] = ["action": action]
        if let operationID {
            arguments["operationId"] = operationID
        }
        if action == "start" {
            guard let target else {
                throw KiteCaptureClientError.invalidResponse("当前窗口没有可复用的屏幕选区。")
            }
            arguments["sourceId"] = target.sourceID
            if let region = target.region {
                arguments["region"] = Self.captureRegionObject(region)
            }
            arguments["fps"] = fps
            arguments["durationMs"] = durationMs
            arguments["includeCursor"] = includeCursor
        }
        let data = try await invokeCapability("recording.gif", arguments: arguments)
        return try decode(KiteGifRecordingOperation.self, from: data)
    }

    private func edit(
        action: String,
        operation: Any?,
        documentJSON: String
    ) async throws -> KiteAnnotationDocument {
        var arguments: [String: Any] = [
            "document": try jsonObject(from: documentJSON),
            "action": action
        ]
        if let operation {
            arguments["operation"] = operation
        }
        let data = try await invokeCapability("annotation.edit", arguments: arguments)
        return try decode(KiteAnnotationEditPayload.self, from: data).document
    }

    private static func captureRegionObject(_ region: KiteCaptureRect) -> [String: Int] {
        [
            "x": Int(region.x.rounded()),
            "y": Int(region.y.rounded()),
            "width": max(1, Int(region.width.rounded())),
            "height": max(1, Int(region.height.rounded()))
        ]
    }

    private func invokeCapability(
        _ capability: String,
        arguments: [String: Any],
        readOnly: Bool = false
    ) async throws -> Data {
        let argumentsData = try JSONSerialization.data(withJSONObject: arguments)
        guard let argumentsJSON = String(data: argumentsData, encoding: .utf8) else {
            throw KiteCaptureClientError.invalidResponse("无法编码 \(capability) 参数。")
        }
        let core = core
        do {
            let response = try await Task.detached(priority: .userInitiated) {
                try core.invokeCapabilityJson(
                    capability: capability,
                    argumentsJson: argumentsJSON,
                    context: CapabilityInvocationContext(
                        traceId: UUID().uuidString,
                        actor: "kite-macos",
                        deadlineMs: nil,
                        idempotencyKey: nil,
                        readOnly: readOnly,
                        confirmed: true
                    )
                )
            }.value
            return try Self.dataPayload(from: response)
        } catch {
            throw Self.mapError(error)
        }
    }

    private func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        do {
            return try JSONDecoder().decode(type, from: data)
        } catch {
            throw KiteCaptureClientError.invalidResponse("Core 返回了无法解析的 \(type) 数据：\(error.localizedDescription)")
        }
    }

    private func jsonObject(from json: String) throws -> Any {
        guard let data = json.data(using: .utf8) else {
            throw KiteCaptureClientError.invalidResponse("标注文档不是有效 UTF-8。")
        }
        return try JSONSerialization.jsonObject(with: data)
    }

    private func jsonObject<T: Encodable>(_ value: T) throws -> Any {
        let data = try JSONEncoder().encode(value)
        return try JSONSerialization.jsonObject(with: data)
    }

    private static func dataPayload(from response: String) throws -> Data {
        guard let data = response.data(using: .utf8),
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let payload = object["data"] else {
            throw KiteCaptureClientError.invalidResponse("Core 响应缺少 data 字段。")
        }
        return try JSONSerialization.data(withJSONObject: payload)
    }

    private static func mapError(_ error: Error) -> KiteCaptureClientError {
        if let error = error as? KiteCaptureClientError {
            return error
        }
        if let kiteError = error as? KiteError {
            switch kiteError {
            case let .Capability(kind, code, message, retryable, recovery, detailsJSON):
                return .capability(
                    kind: kind,
                    code: code,
                    message: message,
                    retryable: retryable,
                    recovery: recovery,
                    details: details(from: detailsJSON)
                )
            case .OperationFailed(let message):
                return .invalidResponse(message)
            default:
                return .invalidResponse(kiteError.localizedDescription)
            }
        }
        return .invalidResponse(error.localizedDescription)
    }

    private static func details(from json: String?) -> [String: Any]? {
        guard let json, let data = json.data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }
}
