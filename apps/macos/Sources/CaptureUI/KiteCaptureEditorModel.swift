import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers

@MainActor
final class KiteCaptureEditorModel: ObservableObject {
    let client: KiteCaptureCoreClient
    let operationTarget: KiteCaptureOperationTarget?
    @Published private(set) var asset: KiteCaptureAsset
    @Published private(set) var previewImage: NSImage?
    @Published private(set) var documentJSON = ""
    @Published private(set) var isLoading = false
    @Published private(set) var message: String?
    @Published var errorMessage: String?
    @Published var selectedTool: KiteCaptureTool = .rectangle
    @Published var annotationColor: KiteAnnotationColor = .red
    @Published var strokeWidth: Double = 3
    @Published var fill = false
    @Published var ocrSelection: CGRect?
    @Published private(set) var ocrText: String?
    @Published var presentedOperationPanel: KiteCaptureOperationPanel?
    @Published var longDirection: KiteLongCaptureDirection = .vertical
    @Published var longMode: KiteLongCaptureMode = .manual
    @Published var gifFPS = 15
    @Published var gifDurationMs = 10_000
    @Published var gifIncludeCursor = false
    @Published private(set) var longOperation: KiteLongCaptureOperation?
    @Published private(set) var gifOperation: KiteGifRecordingOperation?
    @Published private(set) var isLongCaptureBusy = false
    @Published private(set) var isGifRecordingStarting = false
    @Published private(set) var isGifControlBusy = false

    private var longWorkTask: Task<Void, Never>?
    private var gifMonitorTask: Task<Void, Never>?
    private var pendingLongControl: KitePendingLongControl?
    private var gifCompletionAnnounced = false

    private enum KitePendingLongControl {
        case finish
        case cancel
    }

    init(
        asset: KiteCaptureAsset,
        client: KiteCaptureCoreClient,
        target: KiteCaptureOperationTarget? = nil
    ) {
        self.asset = asset
        self.client = client
        self.operationTarget = target
        self.previewImage = NSImage(contentsOfFile: asset.tempPath)
        Task { await prepare() }
    }

    var canUndo: Bool {
        decodedDocument?.canUndo == true
    }

    var canRedo: Bool {
        decodedDocument?.canRedo == true
    }

    var fileName: String {
        URL(fileURLWithPath: asset.tempPath).lastPathComponent
    }

    var longControls: KiteLongCaptureControlState {
        KiteLongCaptureControlState(operation: longOperation)
    }

    var gifControls: KiteGifRecordingControlState {
        KiteGifRecordingControlState(operation: gifOperation)
    }

    var canStartLiveOperation: Bool {
        operationTarget != nil
    }

    func prepare() async {
        isLoading = true
        defer { isLoading = false }
        do {
            documentJSON = try await client.newAnnotationDocument(for: asset)
            await renderPreview()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func commitRect(tool: KiteCaptureTool, rect: CGRect) async {
        guard let type = tool.coreType, rect.width >= 1, rect.height >= 1 else { return }
        let operation = KiteAnnotationOperation(
            id: UUID().uuidString,
            type: type,
            geometry: KiteAnnotationGeometry(rect: KiteAnnotationRect(rect.integral), points: []),
            style: style(for: tool),
            text: nil,
            number: nil,
            blockSize: tool == .mosaic ? 18 : nil,
            blurRadius: tool == .blur ? 12 : nil,
            fontSize: nil
        )
        await push(operation)
    }

    func commitLine(tool: KiteCaptureTool, start: CGPoint, end: CGPoint) async {
        guard let type = tool.coreType, hypot(end.x - start.x, end.y - start.y) >= 2 else { return }
        let operation = KiteAnnotationOperation(
            id: UUID().uuidString,
            type: type,
            geometry: KiteAnnotationGeometry(
                rect: nil,
                points: [KiteAnnotationPoint(x: start.x, y: start.y), KiteAnnotationPoint(x: end.x, y: end.y)]
            ),
            style: style(for: tool),
            text: nil,
            number: nil,
            blockSize: nil,
            blurRadius: nil,
            fontSize: nil
        )
        await push(operation)
    }

    func commitPoints(tool: KiteCaptureTool, points: [CGPoint]) async {
        guard let type = tool.coreType, points.count >= 2 else { return }
        let operation = KiteAnnotationOperation(
            id: UUID().uuidString,
            type: type,
            geometry: KiteAnnotationGeometry(
                rect: nil,
                points: points.map { KiteAnnotationPoint(x: $0.x, y: $0.y) }
            ),
            style: style(for: tool),
            text: nil,
            number: nil,
            blockSize: nil,
            blurRadius: nil,
            fontSize: nil
        )
        await push(operation)
    }

    func commitText(at point: CGPoint) async {
        guard let text = promptForText(), !text.isEmpty else { return }
        let operation = KiteAnnotationOperation(
            id: UUID().uuidString,
            type: "text",
            geometry: KiteAnnotationGeometry(
                rect: nil,
                points: [KiteAnnotationPoint(x: point.x, y: point.y)]
            ),
            style: style(for: .text),
            text: text,
            number: nil,
            blockSize: nil,
            blurRadius: nil,
            fontSize: max(16, strokeWidth * 5)
        )
        await push(operation)
    }

    func commitNumber(at point: CGPoint) async {
        let operation = KiteAnnotationOperation(
            id: UUID().uuidString,
            type: "number",
            geometry: KiteAnnotationGeometry(
                rect: nil,
                points: [KiteAnnotationPoint(x: point.x, y: point.y)]
            ),
            style: style(for: .number),
            text: nil,
            number: nil,
            blockSize: nil,
            blurRadius: nil,
            fontSize: max(16, strokeWidth * 5)
        )
        await push(operation)
    }

    func crop(to rect: CGRect) async {
        guard rect.width >= 1, rect.height >= 1 else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let operation = KiteAnnotationOperation(
                id: UUID().uuidString,
                type: "crop",
                geometry: KiteAnnotationGeometry(rect: KiteAnnotationRect(rect.integral), points: []),
                style: .standard(),
                text: nil,
                number: nil,
                blockSize: nil,
                blurRadius: nil,
                fontSize: nil
            )
            let updatedJSON = try await client.push(operation, onto: documentJSON)
            asset = try await client.render(asset: asset, documentJSON: updatedJSON)
            previewImage = NSImage(contentsOfFile: asset.tempPath)
            documentJSON = try await client.newAnnotationDocument(for: asset)
            ocrSelection = nil
            ocrText = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func undo() async {
        guard canUndo else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            documentJSON = try await client.undo(documentJSON: documentJSON)
            await renderPreview()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func redo() async {
        guard canRedo else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            documentJSON = try await client.redo(documentJSON: documentJSON)
            await renderPreview()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func copyToPasteboard() async {
        isLoading = true
        defer { isLoading = false }
        do {
            _ = try await client.copy(asset: asset, documentJSON: documentJSON)
            message = "已复制到剪贴板"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func setOCRRect(_ rect: CGRect) {
        let clipped = rect.intersection(CGRect(origin: .zero, size: asset.pixelSize)).integral
        guard clipped.width >= 1, clipped.height >= 1 else {
            ocrSelection = nil
            ocrText = nil
            return
        }
        ocrSelection = clipped
        ocrText = nil
        message = "已选择 OCR 区域"
    }

    func copyOCRText() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let result = try await client.recognize(asset: asset, region: ocrSelection)
            let text = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else {
                throw KiteCaptureClientError.invalidResponse("没有识别到文字。")
            }
            _ = try await client.copyText(text)
            ocrText = text
            message = "已复制 OCR 文本（\(text.count) 字）"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func saveOCRText() async {
        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.allowedContentTypes = [.plainText]
        panel.nameFieldStringValue = "OCR_\(Self.timestamp()).txt"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let result = try await client.recognize(asset: asset, region: ocrSelection)
            let text = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else {
                throw KiteCaptureClientError.invalidResponse("没有识别到文字。")
            }
            let artifact = try await client.saveText(text, path: url.path)
            ocrText = text
            message = "OCR 文本已保存：\(artifact.path)"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func save() async {
        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.allowedContentTypes = [.png]
        panel.nameFieldStringValue = "Screenshot_\(Self.timestamp()).png"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let artifact = try await client.save(
                asset: asset,
                documentJSON: documentJSON,
                path: url.path,
                format: "png"
            )
            message = "已保存：\(artifact.path)"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func share() async {
        isLoading = true
        defer { isLoading = false }
        do {
            _ = try await client.share(asset: asset, documentJSON: documentJSON)
            message = "已打开系统分享"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func startLongCapture() {
        guard !isLongCaptureBusy else { return }
        guard operationTarget != nil else {
            errorMessage = "当前窗口没有可复用的屏幕选区，无法开始长截图。"
            return
        }
        pendingLongControl = nil
        let resumeID = longOperation?.state == .failed ? longOperation?.operationId : nil
        let direction = longDirection
        let mode = longMode
        isLongCaptureBusy = true
        longWorkTask?.cancel()
        longWorkTask = Task { [weak self] in
            guard let self else { return }
            do {
                var operation = try await self.client.captureLong(
                    action: "start",
                    operationID: resumeID,
                    target: self.operationTarget,
                    direction: direction,
                    mode: mode
                )
                self.longOperation = operation
                self.message = mode == .automatic ? "正在自动滚动采集…" : "长截图已开始，请滚动目标页面后抓取下一帧。"
                if operation.state == .running && operation.mode == .automatic {
                    operation = try await self.advanceAutomaticLongCapture(from: operation)
                }
                if let pending = self.pendingLongControl {
                    self.pendingLongControl = nil
                    operation = try await self.performLongControl(pending, operationID: operation.operationId)
                }
                if operation.state == .finished {
                    self.message = "长截图已完成，可以进入编辑器继续标注。"
                }
            } catch is CancellationError {
            } catch {
                await self.refreshLongCaptureAfterFailure()
                self.errorMessage = error.localizedDescription
            }
            self.isLongCaptureBusy = false
        }
    }

    func appendLongCaptureFrame() {
        guard !isLongCaptureBusy, longControls.canCaptureNext,
              let operationID = longOperation?.operationId else {
            return
        }
        isLongCaptureBusy = true
        longWorkTask?.cancel()
        longWorkTask = Task { [weak self] in
            guard let self else { return }
            do {
                var operation = try await self.client.captureLong(
                    action: "append",
                    operationID: operationID
                )
                self.longOperation = operation
                self.message = operation.progress.atEnd
                    ? "已到达结束条件，请停止并拼接。"
                    : "已抓取第 \(operation.progress.capturedFrames) 帧。"
                if let pending = self.pendingLongControl {
                    self.pendingLongControl = nil
                    operation = try await self.performLongControl(pending, operationID: operation.operationId)
                }
                if operation.state == .finished {
                    self.message = "长截图已完成，可以进入编辑器继续标注。"
                }
            } catch is CancellationError {
            } catch {
                await self.refreshLongCaptureAfterFailure()
                self.errorMessage = error.localizedDescription
            }
            self.isLongCaptureBusy = false
        }
    }

    func finishLongCapture() {
        guard longControls.canFinish, let operationID = longOperation?.operationId else { return }
        if isLongCaptureBusy {
            pendingLongControl = .finish
            message = "将在当前帧完成后停止并拼接。"
            return
        }
        isLongCaptureBusy = true
        longWorkTask?.cancel()
        longWorkTask = Task { [weak self] in
            guard let self else { return }
            do {
                let operation = try await self.performLongControl(.finish, operationID: operationID)
                if operation.state == .finished {
                    self.message = "长截图已完成，可以进入编辑器继续标注。"
                }
            } catch is CancellationError {
            } catch {
                await self.refreshLongCaptureAfterFailure()
                self.errorMessage = error.localizedDescription
            }
            self.isLongCaptureBusy = false
        }
    }

    func cancelLongCapture() {
        guard longControls.canCancel, let operationID = longOperation?.operationId else { return }
        if isLongCaptureBusy {
            pendingLongControl = .cancel
            message = "将在当前帧完成后取消。"
            return
        }
        isLongCaptureBusy = true
        longWorkTask?.cancel()
        longWorkTask = Task { [weak self] in
            guard let self else { return }
            do {
                let operation = try await self.performLongControl(.cancel, operationID: operationID)
                self.longOperation = operation
                self.message = operation.asset == nil
                    ? "长截图已取消。"
                    : "长截图已取消，已保留当前可拼接部分。"
            } catch is CancellationError {
            } catch {
                await self.refreshLongCaptureAfterFailure()
                self.errorMessage = error.localizedDescription
            }
            self.isLongCaptureBusy = false
        }
    }

    func refreshLongCaptureStatus() async {
        guard let operationID = longOperation?.operationId else { return }
        do {
            longOperation = try await client.captureLong(action: "status", operationID: operationID)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func resetLongCapture() {
        guard !isLongCaptureBusy else { return }
        longOperation = nil
        pendingLongControl = nil
    }

    func openLongCaptureResultInEditor() {
        guard let asset = longOperation?.asset else { return }
        KiteCaptureEditorWindowController.open(asset: asset, client: client, target: operationTarget)
    }

    func openLongCaptureResultExternally() {
        guard let asset = longOperation?.asset else { return }
        NSWorkspace.shared.open(URL(fileURLWithPath: asset.tempPath))
    }

    func startGifRecording() {
        guard !isGifRecordingStarting, !isGifControlBusy else { return }
        guard operationTarget != nil else {
            errorMessage = "当前窗口没有可复用的屏幕选区，无法开始 GIF 录制。"
            return
        }
        gifMonitorTask?.cancel()
        gifCompletionAnnounced = false
        let fps = UInt32(min(30, max(1, gifFPS)))
        let durationMs = UInt64(min(30_000, max(1_000, gifDurationMs)))
        let includeCursor = gifIncludeCursor
        isGifRecordingStarting = true
        gifMonitorTask = Task { [weak self] in
            guard let self else { return }
            do {
                let operation = try await self.client.recordingGIF(
                    action: "start",
                    target: self.operationTarget,
                    fps: fps,
                    durationMs: durationMs,
                    includeCursor: includeCursor
                )
                self.isGifRecordingStarting = false
                self.applyGifOperation(operation)
                await self.monitorGifRecording(operationID: operation.operationId)
            } catch is CancellationError {
                self.isGifRecordingStarting = false
            } catch {
                self.isGifRecordingStarting = false
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func pauseGifRecording() async {
        await controlGifRecording(action: "pause")
    }

    func resumeGifRecording() async {
        await controlGifRecording(action: "resume")
    }

    func stopGifRecording() async {
        await controlGifRecording(action: "stop")
    }

    func cancelGifRecording() async {
        await controlGifRecording(action: "cancel")
    }

    func refreshGifStatus() async {
        guard let operationID = gifOperation?.operationId else { return }
        do {
            applyGifOperation(try await client.recordingGIF(action: "status", operationID: operationID))
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func resetGifRecording() {
        guard !isGifRecordingStarting, !isGifControlBusy else { return }
        gifOperation = nil
        gifCompletionAnnounced = false
    }

    func openGifRecordingResult() {
        guard let asset = gifOperation?.asset else { return }
        NSWorkspace.shared.open(URL(fileURLWithPath: asset.tempPath))
    }

    private func advanceAutomaticLongCapture(
        from initial: KiteLongCaptureOperation
    ) async throws -> KiteLongCaptureOperation {
        var operation = initial
        while !Task.isCancelled && operation.state == .running && !operation.progress.atEnd {
            if let pending = pendingLongControl {
                pendingLongControl = nil
                return try await performLongControl(pending, operationID: operation.operationId)
            }
            operation = try await client.captureLong(action: "append", operationID: operation.operationId)
            longOperation = operation
            message = "正在自动采集第 \(operation.progress.capturedFrames) 帧…"
        }
        if Task.isCancelled {
            return operation
        }
        if let pending = pendingLongControl {
            pendingLongControl = nil
            return try await performLongControl(pending, operationID: operation.operationId)
        }
        if operation.state == .running || operation.state == .paused {
            operation = try await client.captureLong(action: "finish", operationID: operation.operationId)
            longOperation = operation
        }
        return operation
    }

    private func performLongControl(
        _ control: KitePendingLongControl,
        operationID: String
    ) async throws -> KiteLongCaptureOperation {
        let action: String
        switch control {
        case .finish: action = "finish"
        case .cancel: action = "cancel"
        }
        let operation = try await client.captureLong(action: action, operationID: operationID)
        longOperation = operation
        return operation
    }

    private func refreshLongCaptureAfterFailure() async {
        guard let operationID = longOperation?.operationId else { return }
        do {
            longOperation = try await client.captureLong(action: "status", operationID: operationID)
        } catch {
        }
    }

    private func monitorGifRecording(operationID: String) async {
        while !Task.isCancelled {
            if let operation = gifOperation, operation.state.isTerminal {
                return
            }
            do {
                try await Task.sleep(nanoseconds: 250_000_000)
            } catch {
                return
            }
            do {
                let operation = try await client.recordingGIF(
                    action: "status",
                    operationID: operationID
                )
                applyGifOperation(operation)
                if operation.state.isTerminal {
                    return
                }
            } catch {
                errorMessage = error.localizedDescription
                return
            }
        }
    }

    private func controlGifRecording(action: String) async {
        guard !isGifControlBusy, let operationID = gifOperation?.operationId else { return }
        isGifControlBusy = true
        defer { isGifControlBusy = false }
        do {
            applyGifOperation(try await client.recordingGIF(action: action, operationID: operationID))
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func applyGifOperation(_ operation: KiteGifRecordingOperation) {
        gifOperation = operation
        if operation.state == .failed, let failure = operation.error {
            errorMessage = failure.message
        }
        if operation.state == .finished && !gifCompletionAnnounced {
            gifCompletionAnnounced = true
            message = "GIF 录制已完成，可以打开结果。"
        }
    }

    private var decodedDocument: KiteAnnotationDocument? {
        guard let data = documentJSON.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(KiteAnnotationDocument.self, from: data)
    }

    private func push(_ operation: KiteAnnotationOperation) async {
        isLoading = true
        defer { isLoading = false }
        do {
            documentJSON = try await client.push(operation, onto: documentJSON)
            await renderPreview()
            message = "已添加\(toolName(operation.type))标注"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func renderPreview() async {
        do {
            let bytes = try await client.previewPNG(assetPath: asset.tempPath, documentJSON: documentJSON)
            guard let image = NSImage(data: bytes) else {
                throw KiteCaptureClientError.invalidResponse("Core 标注预览无法解码。")
            }
            previewImage = image
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func style(for tool: KiteCaptureTool) -> KiteAnnotationStyle {
        let color: KiteAnnotationColor
        switch tool {
        case .highlight:
            color = .yellow
        default:
            color = annotationColor
        }
        return KiteAnnotationStyle(
            color: color,
            strokeWidth: tool == .highlight ? max(8, strokeWidth * 3) : strokeWidth,
            fill: fill && (tool == .rectangle || tool == .ellipse),
            opacity: tool == .highlight ? 0.38 : 1
        )
    }

    private func promptForText() -> String? {
        let alert = NSAlert()
        alert.messageText = "添加文字"
        alert.informativeText = "输入要放到截图上的文字。"
        alert.addButton(withTitle: "添加")
        alert.addButton(withTitle: "取消")
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        field.placeholderString = "文字"
        alert.accessoryView = field
        alert.window.initialFirstResponder = field
        guard alert.runModal() == .alertFirstButtonReturn else { return nil }
        return field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func toolName(_ type: String) -> String {
        KiteCaptureTool.allCases.first { $0.coreType == type }?.title ?? type
    }

    private static func timestamp() -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd_HH-mm-ss"
        return formatter.string(from: Date())
    }
}
