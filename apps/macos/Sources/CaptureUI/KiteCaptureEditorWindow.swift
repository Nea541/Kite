import AppKit
import SwiftUI

struct KiteCaptureEditorView: View {
    @ObservedObject var model: KiteCaptureEditorModel

    var body: some View {
        VStack(spacing: 0) {
            toolbar
            Divider()
            editorCanvas
            Divider()
            statusBar
        }
        .frame(minWidth: 780, minHeight: 560)
        .background(KiteGlassBackdrop())
        .overlay(alignment: .bottom) {
            if let message = model.message {
                Text(message)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .background(Color.black.opacity(0.72), in: Capsule())
                    .padding(.bottom, 42)
                    .transition(.opacity)
            }
        }
        .alert(
            "截图操作失败",
            isPresented: Binding(
                get: { model.errorMessage != nil },
                set: { if !$0 { model.errorMessage = nil } }
            )
        ) {
            Button("好") { model.errorMessage = nil }
        } message: {
            Text(model.errorMessage ?? "")
        }
        .sheet(item: $model.presentedOperationPanel) { panel in
            switch panel {
            case .longCapture:
                KiteLongCapturePanel(model: model)
            case .gifRecording:
                KiteGifRecordingPanel(model: model)
            }
        }
    }

    private var toolbar: some View {
        VStack(spacing: 8) {
            HStack(spacing: 6) {
                ForEach(KiteCaptureTool.allCases) { tool in
                    Button {
                        model.selectedTool = tool
                    } label: {
                        Image(systemName: tool.systemImage)
                            .font(.system(size: 13, weight: .semibold))
                            .frame(width: 28, height: 26)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(model.selectedTool == tool ? Color.white : Color.primary)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(model.selectedTool == tool ? Color.accentColor : Color.primary.opacity(0.055))
                    )
                    .help(tool.title)
                }

                Divider().frame(height: 20)

                ForEach(colorChoices, id: \.self) { color in
                    Button {
                        model.annotationColor = color
                    } label: {
                        Circle()
                            .fill(Color(nsColor: nsColor(color)))
                            .frame(width: 13, height: 13)
                            .overlay(Circle().stroke(Color.white.opacity(0.8), lineWidth: 1))
                    }
                    .buttonStyle(.plain)
                    .help("标注颜色")
                }

                Slider(value: $model.strokeWidth, in: 1...12, step: 1)
                    .frame(width: 80)
                    .help("线条宽度")

                Toggle("填充", isOn: $model.fill)
                    .toggleStyle(.checkbox)
                    .font(.system(size: 11))

                Divider().frame(height: 20)

                Button {
                    Task { await model.undo() }
                } label: {
                    Image(systemName: "arrow.uturn.backward")
                }
                .buttonStyle(.plain)
                .disabled(!model.canUndo || model.isLoading)
                .keyboardShortcut("z", modifiers: [.command])
                .help("撤销")

                Button {
                    Task { await model.redo() }
                } label: {
                    Image(systemName: "arrow.uturn.forward")
                }
                .buttonStyle(.plain)
                .disabled(!model.canRedo || model.isLoading)
                .keyboardShortcut("z", modifiers: [.command, .shift])
                .help("重做")

                Spacer()

                if model.isLoading {
                    ProgressView().controlSize(.small)
                }

                Button {
                    model.presentedOperationPanel = .longCapture
                } label: {
                    Label("长截图", systemImage: "rectangle.portrait.and.arrow.forward")
                }
                .disabled(!model.canStartLiveOperation)

                Button {
                    model.presentedOperationPanel = .gifRecording
                } label: {
                    Label("GIF", systemImage: "record.circle")
                }
                .disabled(!model.canStartLiveOperation)

                Menu {
                    Button("复制识别文本") {
                        Task { await model.copyOCRText() }
                    }
                    Button("打开为文本") {
                        Task { await model.openOCRText() }
                    }
                    Button("保存 TXT…") {
                        Task { await model.saveOCRText() }
                    }
                } label: {
                    Label("OCR", systemImage: "text.viewfinder")
                }
                .disabled(model.isLoading)

                Menu {
                    Button("准备图片文件") {
                        Task { await model.prepareImageDragOut() }
                    }
                    Button("准备 OCR 文本") {
                        Task { await model.prepareOCRTextDragOut() }
                    }
                } label: {
                    Label("拖出", systemImage: "hand.draw")
                }
                .disabled(model.isLoading)

                Button {
                    Task { await model.copyToPasteboard() }
                } label: {
                    Label("复制", systemImage: "doc.on.doc")
                }
                .keyboardShortcut("c", modifiers: [.command])
                .disabled(model.isLoading)

                Button {
                    Task { await model.save() }
                } label: {
                    Label("保存", systemImage: "square.and.arrow.down")
                }
                .keyboardShortcut("s", modifiers: [.command])
                .disabled(model.isLoading)

                Button {
                    Task { await model.pinCurrentImage() }
                } label: {
                    Label("贴图", systemImage: "pin")
                }
                .disabled(model.isLoading)

                Button {
                    Task { await model.share() }
                } label: {
                    Label("分享", systemImage: "square.and.arrow.up")
                }
                .disabled(model.isLoading)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            if let payload = model.dragPayload {
                dragTray(payload)
            }

            if model.longOperation != nil || model.gifOperation != nil {
                captureOperationStrip
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(.ultraThinMaterial)
    }

    private func dragTray(_ payload: KiteCaptureDragPayload) -> some View {
        HStack(spacing: 8) {
            Label("\(payload.kind.title)已准备", systemImage: payload.kind.systemImage)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
            KiteCaptureDragChip(payload: payload)
            Text(payload.fileURL.lastPathComponent)
                .font(.system(size: 10, design: .monospaced))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer()
            Button {
                model.clearDragPayload()
            } label: {
                Image(systemName: "xmark.circle.fill")
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("取消拖出准备")
        }
        .controlSize(.small)
    }

    private var captureOperationStrip: some View {
        HStack(spacing: 10) {
            if let operation = model.longOperation {
                Button {
                    model.presentedOperationPanel = .longCapture
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "rectangle.portrait.and.arrow.forward")
                        Text("长截图 · \(operation.state.title) · \(operation.progress.capturedFrames) 帧")
                        if model.isLongCaptureBusy {
                            ProgressView().controlSize(.mini)
                        }
                    }
                }
            }
            if let operation = model.gifOperation {
                Button {
                    model.presentedOperationPanel = .gifRecording
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "record.circle")
                        Text("GIF · \(operation.state.title) · \(KiteCaptureOperationFormatting.duration(operation.progress.elapsedMs))")
                        if !operation.state.isTerminal {
                            ProgressView().controlSize(.mini)
                        }
                    }
                }
            }
            Spacer()
            Text("Core operation")
                .font(.system(size: 10, weight: .medium, design: .monospaced))
                .foregroundStyle(.secondary)
        }
        .font(.system(size: 11, weight: .medium))
        .buttonStyle(.plain)
    }

    private var editorCanvas: some View {
        GeometryReader { proxy in
            let container = proxy.size
            let imageSize = CGSize(width: model.asset.width, height: model.asset.height)
            let frame = KiteCaptureGeometry.fittedImageRect(
                imageSize: imageSize,
                in: CGSize(width: max(0, container.width - 32), height: max(0, container.height - 32))
            ).offsetBy(dx: 16, dy: 16)

            ZStack {
                Color.black.opacity(0.88)
                if let image = model.previewImage {
                    KiteCaptureEditorCanvas(
                        model: model,
                        image: image,
                        imageSize: imageSize,
                        frame: frame
                    )
                } else {
                    ProgressView("正在载入截图…")
                        .foregroundStyle(.white)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var statusBar: some View {
        HStack(spacing: 12) {
            Label("\(model.asset.width) × \(model.asset.height) px", systemImage: "photo")
            Text("@\(String(format: "%.1f", model.asset.scaleFactor))x")
            Text(model.fileName)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer()
            Text("所有标注与输出由 Kite Core 处理")
                .foregroundStyle(.secondary)
        }
        .font(.system(size: 10.5, weight: .medium, design: .monospaced))
        .padding(.horizontal, 12)
        .frame(height: 28)
        .background(.ultraThinMaterial)
    }

    private var colorChoices: [KiteAnnotationColor] {
        [
            .red,
            .yellow,
            KiteAnnotationColor(r: 73, g: 209, b: 125, a: 255),
            KiteAnnotationColor(r: 72, g: 156, b: 255, a: 255),
            KiteAnnotationColor(r: 255, g: 255, b: 255, a: 255),
            KiteAnnotationColor(r: 20, g: 20, b: 20, a: 255)
        ]
    }

    private func nsColor(_ color: KiteAnnotationColor) -> NSColor {
        NSColor(
            srgbRed: CGFloat(color.r) / 255,
            green: CGFloat(color.g) / 255,
            blue: CGFloat(color.b) / 255,
            alpha: CGFloat(color.a) / 255
        )
    }
}

private struct KiteCaptureDragChip: View {
    let payload: KiteCaptureDragPayload

    var body: some View {
        Label("拖到其他 App", systemImage: "arrow.up.forward.app")
            .font(.system(size: 11, weight: .semibold))
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Color.accentColor.opacity(0.16), in: Capsule())
            .overlay(Capsule().stroke(Color.accentColor.opacity(0.45), lineWidth: 1))
            .contentShape(Capsule())
            .onDrag {
                KiteFileDragProvider.makeProvider(
                    paths: [payload.fileURL.path],
                    primaryPath: payload.fileURL.path
                )
            }
            .help("按住并拖到 Finder、聊天或浏览器")
    }
}

private struct KiteCaptureEditorCanvas: View {
    @ObservedObject var model: KiteCaptureEditorModel
    let image: NSImage
    let imageSize: CGSize
    let frame: CGRect

    @State private var dragStart: CGPoint?
    @State private var draftRect: CGRect?
    @State private var draftPoints: [CGPoint] = []

    var body: some View {
        ZStack {
            Image(nsImage: image)
                .resizable()
                .interpolation(.high)
                .frame(width: frame.width, height: frame.height)
                .position(x: frame.midX, y: frame.midY)
                .shadow(color: .black.opacity(0.55), radius: 18, y: 8)

            draftOverlay
                .frame(width: frame.width, height: frame.height)
                .position(x: frame.midX, y: frame.midY)
                .clipped()
        }
        .frame(width: frame.width, height: frame.height)
        .position(x: frame.midX, y: frame.midY)
        .contentShape(Rectangle())
        .gesture(dragGesture)
        .onChange(of: model.selectedTool) { _ in
            dragStart = nil
            draftRect = nil
            draftPoints = []
        }
    }

    private var dragGesture: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                let tool = model.selectedTool
                guard tool != .select else { return }
                if dragStart == nil {
                    dragStart = clamp(value.startLocation)
                    draftPoints = [clamp(value.startLocation)]
                }
                let point = clamp(value.location)
                switch tool {
                case .pen, .highlight:
                    if draftPoints.last.map({ hypot($0.x - point.x, $0.y - point.y) > 1.5 }) ?? true {
                        draftPoints.append(point)
                    }
                case .line, .arrow:
                    draftPoints = [dragStart ?? point, point]
                default:
                    draftRect = rectangle(from: dragStart ?? point, to: point)
                }
            }
            .onEnded { value in
                let end = clamp(value.location)
                let start = dragStart ?? end
                let tool = model.selectedTool
                switch tool {
                case .select:
                    break
                case .text:
                    Task { await model.commitText(at: imagePoint(start)) }
                case .number:
                    Task { await model.commitNumber(at: imagePoint(start)) }
                case .line, .arrow:
                    Task { await model.commitLine(tool: tool, start: imagePoint(start), end: imagePoint(end)) }
                case .pen, .highlight:
                    Task { await model.commitPoints(tool: tool, points: draftPoints.map(imagePoint)) }
                case .crop:
                    if let rect = draftRect {
                        Task { await model.crop(to: imageRect(rect)) }
                    }
                case .ocr:
                    if let rect = draftRect {
                        model.setOCRRect(imageRect(rect))
                    }
                case .rectangle, .ellipse, .mosaic, .blur:
                    if let rect = draftRect {
                        Task { await model.commitRect(tool: tool, rect: imageRect(rect)) }
                    }
                }
                dragStart = nil
                draftRect = nil
                draftPoints = []
            }
    }

    @ViewBuilder
    private var draftOverlay: some View {
        if let rect = draftRect {
            let color = Color(nsColor: NSColor(
                srgbRed: CGFloat(model.annotationColor.r) / 255,
                green: CGFloat(model.annotationColor.g) / 255,
                blue: CGFloat(model.annotationColor.b) / 255,
                alpha: 1
            ))
            switch model.selectedTool {
            case .ellipse:
                Ellipse()
                    .stroke(color, lineWidth: model.strokeWidth)
                    .background {
                        if model.fill {
                            Ellipse().fill(color.opacity(0.22))
                        }
                    }
                    .frame(width: rect.width, height: rect.height)
                    .position(x: rect.midX, y: rect.midY)
            case .mosaic, .blur:
                Rectangle()
                    .fill(Color.white.opacity(0.16))
                    .overlay(Rectangle().stroke(color, lineWidth: 1.5))
                    .frame(width: rect.width, height: rect.height)
                    .position(x: rect.midX, y: rect.midY)
            case .crop:
                Rectangle()
                    .stroke(Color.white, style: StrokeStyle(lineWidth: 1.5, dash: [6, 4]))
                    .background(Color.black.opacity(0.18))
                    .frame(width: rect.width, height: rect.height)
                    .position(x: rect.midX, y: rect.midY)
            case .ocr:
                Rectangle()
                    .stroke(Color.orange, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                    .background(Color.orange.opacity(0.10))
                    .frame(width: rect.width, height: rect.height)
                    .position(x: rect.midX, y: rect.midY)
            default:
                Rectangle()
                    .stroke(color, lineWidth: model.strokeWidth)
                    .background {
                        if model.fill {
                            Rectangle().fill(color.opacity(0.22))
                        }
                    }
                    .frame(width: rect.width, height: rect.height)
                    .position(x: rect.midX, y: rect.midY)
            }
        }

        if let rect = model.ocrSelection, draftRect == nil {
            let viewRect = CGRect(
                x: rect.origin.x * frame.width / imageSize.width,
                y: rect.origin.y * frame.height / imageSize.height,
                width: rect.width * frame.width / imageSize.width,
                height: rect.height * frame.height / imageSize.height
            )
            Rectangle()
                .stroke(Color.orange, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                .background(Color.orange.opacity(0.10))
                .frame(width: viewRect.width, height: viewRect.height)
                .position(x: viewRect.midX, y: viewRect.midY)
        }

        if draftPoints.count >= 2 {
            let color = Color(nsColor: NSColor(
                srgbRed: CGFloat(model.annotationColor.r) / 255,
                green: CGFloat(model.annotationColor.g) / 255,
                blue: CGFloat(model.annotationColor.b) / 255,
                alpha: model.selectedTool == .highlight ? 0.38 : 1
            ))
            Path { path in
                path.move(to: draftPoints[0])
                for point in draftPoints.dropFirst() {
                    path.addLine(to: point)
                }
            }
            .stroke(
                color,
                style: StrokeStyle(
                    lineWidth: model.selectedTool == .highlight ? max(8, model.strokeWidth * 3) : model.strokeWidth,
                    lineCap: .round,
                    lineJoin: .round
                )
            )

            if model.selectedTool == .arrow, let start = draftPoints.first, let end = draftPoints.last {
                KiteArrowHead(start: start, end: end)
                    .stroke(color, lineWidth: max(2, model.strokeWidth))
            }
        }
    }

    private func clamp(_ point: CGPoint) -> CGPoint {
        CGPoint(
            x: min(max(0, point.x), frame.width),
            y: min(max(0, point.y), frame.height)
        )
    }

    private func rectangle(from start: CGPoint, to end: CGPoint) -> CGRect {
        CGRect(
            x: min(start.x, end.x),
            y: min(start.y, end.y),
            width: abs(end.x - start.x),
            height: abs(end.y - start.y)
        )
    }

    private func imageRect(_ localRect: CGRect) -> CGRect {
        KiteCaptureGeometry.imageRect(
            fromViewRect: localRect,
            imageFrame: CGRect(origin: .zero, size: frame.size),
            imageSize: imageSize
        ).intersection(CGRect(origin: .zero, size: imageSize))
    }

    private func imagePoint(_ localPoint: CGPoint) -> CGPoint {
        KiteCaptureGeometry.imagePoint(
            fromViewPoint: localPoint,
            imageFrame: CGRect(origin: .zero, size: frame.size),
            imageSize: imageSize
        )
    }
}

private struct KiteArrowHead: Shape {
    let start: CGPoint
    let end: CGPoint

    func path(in rect: CGRect) -> Path {
        let angle = atan2(end.y - start.y, end.x - start.x)
        let length: CGFloat = 12
        let spread: CGFloat = .pi / 7
        var path = Path()
        path.move(to: end)
        path.addLine(to: CGPoint(
            x: end.x - cos(angle - spread) * length,
            y: end.y - sin(angle - spread) * length
        ))
        path.move(to: end)
        path.addLine(to: CGPoint(
            x: end.x - cos(angle + spread) * length,
            y: end.y - sin(angle + spread) * length
        ))
        return path
    }
}

private struct KiteLongCapturePanel: View {
    @ObservedObject var model: KiteCaptureEditorModel

    private var operation: KiteLongCaptureOperation? { model.longOperation }
    private var controls: KiteLongCaptureControlState { model.longControls }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text("长截图")
                        .font(.system(size: 18, weight: .semibold))
                    Text("纵向或横向拼接滚动页面；拼接、重叠检测与取消恢复全部由 Kite Core 执行。")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("关闭") { model.presentedOperationPanel = nil }
                    .keyboardShortcut(.cancelAction)
            }

            targetCard

            if shouldShowOptions {
                GroupBox("采集参数") {
                    VStack(alignment: .leading, spacing: 10) {
                        Picker("方向", selection: $model.longDirection) {
                            ForEach(KiteLongCaptureDirection.allCases) { direction in
                                Text(direction.title).tag(direction)
                            }
                        }
                        .pickerStyle(.segmented)

                        Picker("模式", selection: $model.longMode) {
                            ForEach(KiteLongCaptureMode.allCases) { mode in
                                Text(mode.title).tag(mode)
                            }
                        }
                        .pickerStyle(.segmented)

                        Text(model.longMode == .automatic
                             ? "自动模式由 Core 请求辅助功能滚动，并按 Core 的采样间隔连续抓取。"
                             : "手动模式请先在目标页面滚动，再点击“抓取下一帧”。")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                    }
                    .padding(6)
                }
            }

            if let operation {
                GroupBox("Core 状态") {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Label(operation.state.title, systemImage: stateSymbol(operation.state))
                                .font(.system(size: 12, weight: .semibold))
                            Spacer()
                            Text(operation.operationId)
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }

                        if let percent = operation.progress.percent {
                            ProgressView(value: percent)
                        } else {
                            ProgressView()
                        }

                        HStack(spacing: 14) {
                            Text("已抓取 \(operation.progress.capturedFrames) 帧")
                            Text("唯一 \(operation.progress.uniqueFrames) 帧")
                            Text("重复 \(operation.progress.duplicateFrames) 帧")
                            if operation.progress.breakpointCount > 0 {
                                Text("断点 \(operation.progress.breakpointCount)")
                                    .foregroundStyle(.orange)
                            }
                        }
                        .font(.system(size: 11, design: .monospaced))

                        Text("\(operation.progress.estimatedWidth) × \(operation.progress.estimatedHeight) px · \(KiteCaptureOperationFormatting.percent(operation.progress.percent))")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                        Text(operation.progress.message)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)

                        if let failure = operation.failure {
                            Text("\(failure.message) \(failure.recovery)")
                                .font(.system(size: 11))
                                .foregroundStyle(.red)
                        }
                    }
                    .padding(6)
                }
            }

            HStack(spacing: 8) {
                if controls.canStart {
                    Button(operation == nil ? "开始" : "开始新任务") {
                        model.startLongCapture()
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(model.isLongCaptureBusy)
                }
                if controls.canResume {
                    Button("恢复任务") { model.startLongCapture() }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.isLongCaptureBusy)
                }
                if controls.canCaptureNext {
                    Button("抓取下一帧") { model.appendLongCaptureFrame() }
                        .buttonStyle(.borderedProminent)
                        .disabled(model.isLongCaptureBusy)
                }
                if controls.canFinish {
                    Button("停止并拼接") { model.finishLongCapture() }
                }
                if controls.canCancel {
                    Button("取消") { model.cancelLongCapture() }
                        .foregroundStyle(.red)
                }
                Button("刷新状态") {
                    Task { await model.refreshLongCaptureStatus() }
                }
                .disabled(operation == nil)
                Spacer()
                if controls.canOpenResult {
                    Button("打开结果") { model.openLongCaptureResultExternally() }
                    Button("进入编辑器") { model.openLongCaptureResultInEditor() }
                        .buttonStyle(.borderedProminent)
                }
                if operation?.state.isActive == false {
                    Button("清理显示") { model.resetLongCapture() }
                }
            }
            .controlSize(.small)
        }
        .padding(18)
        .frame(width: 600, height: 520)
    }

    private var shouldShowOptions: Bool {
        guard let operation else { return true }
        return operation.state == .finished || operation.state == .cancelled
    }

    private var targetCard: some View {
        GroupBox("当前选区") {
            VStack(alignment: .leading, spacing: 5) {
                if let target = model.operationTarget {
                    Text(target.displayName)
                        .font(.system(size: 12, weight: .medium))
                    Text(target.regionDescription)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Text(target.sourceID)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                } else {
                    Text("此窗口不是从实时屏幕选区打开，长截图入口不可用。")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(6)
        }
    }

    private func stateSymbol(_ state: KiteLongCaptureState) -> String {
        switch state {
        case .running: return "record.circle"
        case .paused: return "pause.circle"
        case .finished: return "checkmark.circle"
        case .cancelled: return "xmark.circle"
        case .failed: return "exclamationmark.triangle"
        }
    }
}

private struct KiteGifRecordingPanel: View {
    @ObservedObject var model: KiteCaptureEditorModel

    private var operation: KiteGifRecordingOperation? { model.gifOperation }
    private var controls: KiteGifRecordingControlState { model.gifControls }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text("GIF 录制")
                        .font(.system(size: 18, weight: .semibold))
                    Text("选区录制、暂停/继续、停止、取消和 GIF 编码全部由 Kite Core 驱动。")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("关闭") { model.presentedOperationPanel = nil }
                    .keyboardShortcut(.cancelAction)
            }

            targetCard

            GroupBox("录制参数") {
                VStack(alignment: .leading, spacing: 9) {
                    HStack {
                        Stepper("帧率 \(model.gifFPS) fps", value: $model.gifFPS, in: 1...30)
                        Spacer()
                        Stepper(
                            "时长 \(KiteCaptureOperationFormatting.duration(UInt64(max(0, model.gifDurationMs))))",
                            value: $model.gifDurationMs,
                            in: 1_000...30_000,
                            step: 1_000
                        )
                    }
                    Toggle("包含鼠标指针", isOn: $model.gifIncludeCursor)
                        .toggleStyle(.checkbox)
                }
                .padding(6)
            }
            .disabled(containsOperation)

            if let operation {
                GroupBox("Core 状态") {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Label(operation.state.title, systemImage: stateSymbol(operation.state))
                                .font(.system(size: 12, weight: .semibold))
                            Spacer()
                            Text(operation.operationId)
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }

                        if let progress = operation.displayProgress {
                            ProgressView(value: progress)
                        } else {
                            ProgressView()
                        }

                        HStack(spacing: 14) {
                            Text("采集 \(operation.progress.capturedFrames)")
                            Text("采样 \(operation.progress.sampledFrames)")
                            Text("编码 \(operation.progress.encodedFrames)")
                            if operation.progress.droppedFrames > 0 {
                                Text("丢帧 \(operation.progress.droppedFrames)")
                                    .foregroundStyle(.orange)
                            }
                        }
                        .font(.system(size: 11, design: .monospaced))

                        Text("\(KiteCaptureOperationFormatting.duration(operation.progress.elapsedMs)) / \(KiteCaptureOperationFormatting.duration(operation.config.durationMs)) · \(operation.config.fps) fps · \(KiteCaptureOperationFormatting.bytes(operation.progress.encodedBytes))")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                        Text(operation.progress.message)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                        if let failure = operation.error {
                            Text("\(failure.message)\(failure.recovery.map { " \($0)" } ?? "")")
                                .font(.system(size: 11))
                                .foregroundStyle(.red)
                        }
                    }
                    .padding(6)
                }
            }

            HStack(spacing: 8) {
                if controls.canStart {
                    Button(operation == nil ? "开始录制" : "开始新录制") {
                        model.startGifRecording()
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(model.isGifRecordingStarting || model.isGifControlBusy)
                }
                if controls.canPause {
                    Button("暂停") {
                        Task { await model.pauseGifRecording() }
                    }
                    .disabled(model.isGifControlBusy)
                }
                if controls.canResume {
                    Button("继续") {
                        Task { await model.resumeGifRecording() }
                    }
                    .disabled(model.isGifControlBusy)
                }
                if controls.canStop {
                    Button("停止并编码") {
                        Task { await model.stopGifRecording() }
                    }
                    .disabled(model.isGifControlBusy)
                }
                if controls.canCancel {
                    Button("取消") {
                        Task { await model.cancelGifRecording() }
                    }
                    .foregroundStyle(.red)
                    .disabled(model.isGifControlBusy)
                }
                if model.isGifRecordingStarting || model.isGifControlBusy {
                    ProgressView().controlSize(.small)
                }
                Button("刷新状态") {
                    Task { await model.refreshGifStatus() }
                }
                .disabled(operation == nil || model.isGifControlBusy)
                Spacer()
                if controls.canOpenResult {
                    Button("打开结果") { model.openGifRecordingResult() }
                        .buttonStyle(.borderedProminent)
                }
                if operation?.state.isTerminal == true {
                    Button("清理显示") { model.resetGifRecording() }
                }
            }
            .controlSize(.small)
        }
        .padding(18)
        .frame(width: 600, height: 500)
    }

    private var containsOperation: Bool {
        guard let operation else { return false }
        return !operation.state.isTerminal
    }

    private var targetCard: some View {
        GroupBox("当前选区") {
            VStack(alignment: .leading, spacing: 5) {
                if let target = model.operationTarget {
                    Text(target.displayName)
                        .font(.system(size: 12, weight: .medium))
                    Text(target.regionDescription)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Text(target.sourceID)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .textSelection(.enabled)
                } else {
                    Text("此窗口不是从实时屏幕选区打开，GIF 录制入口不可用。")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(6)
        }
    }

    private func stateSymbol(_ state: KiteGifRecordingState) -> String {
        switch state {
        case .pending: return "hourglass"
        case .running: return "record.circle"
        case .paused: return "pause.circle"
        case .finalizing: return "gearshape.2"
        case .finished: return "checkmark.circle"
        case .cancelled: return "xmark.circle"
        case .failed: return "exclamationmark.triangle"
        }
    }
}

@MainActor
final class KiteCaptureEditorWindowController: NSWindowController, NSWindowDelegate {
    private static var controllers: [UUID: KiteCaptureEditorWindowController] = [:]
    private let identifier = UUID()
    private let model: KiteCaptureEditorModel
    private var closeInProgress = false
    private var allowClose = false

    init(
        asset: KiteCaptureAsset,
        client: KiteCaptureCoreClient,
        target: KiteCaptureOperationTarget?
    ) {
        let model = KiteCaptureEditorModel(asset: asset, client: client, target: target)
        self.model = model
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1100, height: 760),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Kite 截图"
        window.titlebarAppearsTransparent = true
        window.isMovableByWindowBackground = true
        window.minSize = NSSize(width: 780, height: 560)
        window.contentViewController = NSHostingController(rootView: KiteCaptureEditorView(model: model))
        super.init(window: window)
        window.delegate = self
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func open(
        asset: KiteCaptureAsset,
        client: KiteCaptureCoreClient,
        target: KiteCaptureOperationTarget? = nil
    ) {
        let controller = KiteCaptureEditorWindowController(asset: asset, client: client, target: target)
        controllers[controller.identifier] = controller
        controller.showWindow(nil)
        controller.window?.center()
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if allowClose { return true }
        if closeInProgress { return false }
        closeInProgress = true
        Task { @MainActor [weak self, weak sender] in
            guard let self, let sender else { return }
            let canClose = await self.model.prepareForWindowClose()
            self.closeInProgress = false
            if canClose {
                self.allowClose = true
                sender.close()
            }
        }
        return false
    }

    func windowWillClose(_ notification: Notification) {
        KiteCaptureEditorWindowController.controllers.removeValue(forKey: identifier)
    }
}
