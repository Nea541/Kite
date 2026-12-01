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
                    Task { await model.copyOCRText() }
                } label: {
                    Label("OCR 复制", systemImage: "text.viewfinder")
                }
                .disabled(model.isLoading)

                Button {
                    Task { await model.saveOCRText() }
                } label: {
                    Label("TXT", systemImage: "doc.plaintext")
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
                    Task { await model.share() }
                } label: {
                    Label("分享", systemImage: "square.and.arrow.up")
                }
                .disabled(model.isLoading)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(.ultraThinMaterial)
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

@MainActor
final class KiteCaptureEditorWindowController: NSWindowController, NSWindowDelegate {
    private static var controllers: [UUID: KiteCaptureEditorWindowController] = [:]
    private let identifier = UUID()

    init(asset: KiteCaptureAsset, client: KiteCaptureCoreClient) {
        let model = KiteCaptureEditorModel(asset: asset, client: client)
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

    static func open(asset: KiteCaptureAsset, client: KiteCaptureCoreClient) {
        let controller = KiteCaptureEditorWindowController(asset: asset, client: client)
        controllers[controller.identifier] = controller
        controller.showWindow(nil)
        controller.window?.center()
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowWillClose(_ notification: Notification) {
        KiteCaptureEditorWindowController.controllers.removeValue(forKey: identifier)
    }
}
