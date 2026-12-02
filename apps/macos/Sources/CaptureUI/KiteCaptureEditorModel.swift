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
    @Published private(set) var dragPayload: KiteCaptureDragPayload?

    private var documentSession: KiteCaptureDocumentSession
    private var isClosingForWindow = false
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
        let session = KiteCaptureDocumentSession(asset: asset)
        self.documentSession = session
        self.asset = session.renderedAsset
        self.documentJSON = (try? session.documentJSON()) ?? ""
        self.client = client
        self.operationTarget = target
        self.previewImage = NSImage(contentsOfFile: session.renderedAsset.tempPath)
        Task { await prepare() }
    }

    var canUndo: Bool {
        documentSession.document.canUndo
    }

    var canRedo: Bool {
        documentSession.document.canRedo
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
            documentJSON = try documentSession.documentJSON()
            try await renderPreview()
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
            let edited = try await client.push(operation, onto: documentJSON)
            try await applyCoreDocument(edited)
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
            let edited = try await client.undo(documentJSON: documentJSON)
            try await applyCoreDocument(edited)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func redo() async {
        guard canRedo else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let edited = try await client.redo(documentJSON: documentJSON)
            try await applyCoreDocument(edited)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func copyToPasteboard() async {
        isLoading = true
        defer { isLoading = false }
        do {
            _ = try await client.copy(asset: documentSession.baseAsset, documentJSON: documentJSON)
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
        dragPayload = nil
        message = "已选择 OCR 区域"
    }

    func copyOCRText() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let text = try await recognizedOCRText()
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
            let text = try await recognizedOCRText()
            let artifact = try await client.saveText(text, path: url.path)
            ocrText = text
            message = "OCR 文本已保存：\(artifact.path)"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func openOCRText() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let text = try await recognizedOCRText()
            let directory = try ensureDragDirectory()
            let url = KiteCaptureTemporaryArtifact.fileURL(
                prefix: "OCR",
                fileExtension: "txt",
                directory: directory
            )
            let artifact = try await client.saveText(text, path: url.path)
            ocrText = text
            KitePlatform.openPreview(artifact.path)
            message = "OCR 文本已保存并打开：\(artifact.path)"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func prepareImageDragOut() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let directory = try ensureDragDirectory()
            let url = KiteCaptureTemporaryArtifact.fileURL(
                prefix: "Screenshot",
                fileExtension: "png",
                directory: directory
            )
            let artifact = try await client.save(
                asset: documentSession.baseAsset,
                documentJSON: documentJSON,
                path: url.path,
                format: "png"
            )
            dragPayload = KiteCaptureDragPayload(
                fileURL: URL(fileURLWithPath: artifact.path),
                kind: .image
            )
            message = "截图文件已准备，可拖到其他 App。"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func prepareOCRTextDragOut() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let text = try await recognizedOCRText()
            let directory = try ensureDragDirectory()
            let url = KiteCaptureTemporaryArtifact.fileURL(
                prefix: "OCR",
                fileExtension: "txt",
                directory: directory
            )
            let artifact = try await client.saveText(text, path: url.path)
            ocrText = text
            dragPayload = KiteCaptureDragPayload(
                fileURL: URL(fileURLWithPath: artifact.path),
                kind: .text
            )
            message = "OCR 文本已准备，可拖到其他 App。"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func clearDragPayload() {
        dragPayload = nil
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
                asset: documentSession.baseAsset,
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
            _ = try await client.share(asset: documentSession.baseAsset, documentJSON: documentJSON)
            message = "已打开系统分享"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func pinCurrentImage() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let sourceFrame = NSApp.keyWindow?.frame
                ?? NSScreen.main?.visibleFrame
                ?? NSRect(x: 0, y: 0, width: 1_100, height: 760)
            let scale = CGFloat(asset.scaleFactor > 0 ? asset.scaleFactor : 1)
            let naturalWidth = max(120, CGFloat(asset.width) / scale)
            let naturalHeight = max(80, CGFloat(asset.height) / scale)
            let width = min(720, naturalWidth)
            let height = max(80, naturalHeight * width / naturalWidth)
            let sessionID = "pin-\(UUID().uuidString.lowercased())"
            let session = try await client.createPin(
                sessionID: sessionID,
                asset: asset,
                x: Double(sourceFrame.minX + 28),
                y: Double(sourceFrame.minY - 28),
                width: Double(width),
                height: Double(height),
                opacity: 1,
                layer: KitePinnedWindowController.nextLayer()
            )
            do {
                try KitePinnedWindowController.show(session, client: client)
                message = "已创建贴图"
            } catch {
                _ = try? await client.closePin(sessionID: session.sessionID)
                throw error
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Cancels known long-running Core operations before the editor window is
    /// allowed to close. The returned Core state is stored on the model even
    /// though the window is about to be removed.
    func prepareForWindowClose() async -> Bool {
        guard !isClosingForWindow else { return false }
        isClosingForWindow = true
        defer { isClosingForWindow = false }

        longWorkTask?.cancel()
        gifMonitorTask?.cancel()
        if let longWorkTask { await longWorkTask.value }
        if let gifMonitorTask { await gifMonitorTask.value }
        pendingLongControl = nil

        let plan = closeCancellationPlan()
        guard !plan.isEmpty else { return true }
        var succeeded = true

        if let operationID = plan.longOperationID {
            do {
                let operation = try await client.captureLong(
                    action: "cancel",
                    operationID: operationID
                )
                longOperation = await awaitLongTerminal(operation)
            } catch {
                errorMessage = "关闭前取消长截图失败：\(error.localizedDescription)"
                succeeded = false
            }
        }

        if let operationID = plan.gifOperationID {
            do {
                let operation = try await client.recordingGIF(
                    action: "cancel",
                    operationID: operationID
                )
                applyGifOperation(await awaitGifTerminal(operation))
            } catch {
                errorMessage = "关闭前取消 GIF 录制失败：\(error.localizedDescription)"
                succeeded = false
            }
        }

        isLongCaptureBusy = false
        isGifRecordingStarting = false
        isGifControlBusy = false
        return succeeded
    }

    func startLongCapture() {
        guard !isClosingForWindow else { return }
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
        guard !isClosingForWindow,
              !isGifRecordingStarting,
              !isGifControlBusy else { return }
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

    private func push(_ operation: KiteAnnotationOperation) async {
        isLoading = true
        defer { isLoading = false }
        do {
            let edited = try await client.push(operation, onto: documentJSON)
            try await applyCoreDocument(edited)
            message = "已添加\(toolName(operation.type))标注"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func applyCoreDocument(_ document: KiteAnnotationDocument) async throws {
        dragPayload = nil
        let encoded = try KiteCaptureDocumentSession.encode(document)
        let rendered = try await client.render(
            asset: documentSession.baseAsset,
            documentJSON: encoded
        )
        try documentSession.accept(document: document, renderedAsset: rendered)
        documentJSON = encoded
        asset = rendered
        previewImage = NSImage(contentsOfFile: rendered.tempPath)
    }

    private func renderPreview() async throws {
        let encoded = try documentSession.documentJSON()
        let rendered = try await client.render(
            asset: documentSession.baseAsset,
            documentJSON: encoded
        )
        try documentSession.accept(
            document: documentSession.document,
            renderedAsset: rendered
        )
        documentJSON = encoded
        asset = rendered
        previewImage = NSImage(contentsOfFile: rendered.tempPath)
    }

    private func recognizedOCRText() async throws -> String {
        let result = try await client.recognize(asset: asset, region: ocrSelection)
        let text = result.text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            throw KiteCaptureClientError.invalidResponse("没有识别到文字。")
        }
        return text
    }

    private func ensureDragDirectory() throws -> URL {
        let directory = KiteCaptureTemporaryArtifact.dragDirectory()
        try FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true
        )
        return directory
    }

    private func closeCancellationPlan() -> KiteCaptureCloseCancellationPlan {
        KiteCaptureCloseCancellationPlan(
            longOperationID: longOperation?.operationId,
            longIsActive: longOperation?.state.isActive == true,
            longCanCancel: longOperation?.cancellable == true,
            gifOperationID: gifOperation?.operationId,
            gifIsActive: gifOperation.map { !$0.state.isTerminal } ?? false,
            gifCanCancel: gifOperation?.cancellable == true
        )
    }

    private func awaitLongTerminal(
        _ initial: KiteLongCaptureOperation
    ) async -> KiteLongCaptureOperation {
        var operation = initial
        for _ in 0..<20 where operation.state.isActive {
            try? await Task.sleep(nanoseconds: 100_000_000)
            guard let updated = try? await client.captureLong(
                action: "status",
                operationID: operation.operationId
            ) else { break }
            operation = updated
        }
        return operation
    }

    private func awaitGifTerminal(
        _ initial: KiteGifRecordingOperation
    ) async -> KiteGifRecordingOperation {
        var operation = initial
        for _ in 0..<20 where !operation.state.isTerminal {
            try? await Task.sleep(nanoseconds: 100_000_000)
            guard let updated = try? await client.recordingGIF(
                action: "status",
                operationID: operation.operationId
            ) else { break }
            operation = updated
        }
        return operation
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
