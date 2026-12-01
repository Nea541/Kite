import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers

@MainActor
final class KiteCaptureEditorModel: ObservableObject {
    let client: KiteCaptureCoreClient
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

    init(asset: KiteCaptureAsset, client: KiteCaptureCoreClient) {
        self.asset = asset
        self.client = client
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
