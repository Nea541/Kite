import Foundation

/// UI-local drag metadata. The file itself is always produced by a Core output
/// capability first; this type never writes or mutates capture output.
struct KiteCaptureDragPayload: Identifiable, Equatable {
    enum Kind: Equatable {
        case image
        case text

        var title: String {
            switch self {
            case .image: return "截图文件"
            case .text: return "OCR 文本"
            }
        }

        var systemImage: String {
            switch self {
            case .image: return "photo.on.rectangle"
            case .text: return "doc.plaintext"
            }
        }
    }

    let fileURL: URL
    let kind: Kind

    var id: String { fileURL.path }
}

enum KiteCaptureTemporaryArtifact {
    static let dragDirectoryName = "KiteCaptureDrag"

    static func dragDirectory(fileManager: FileManager = .default) -> URL {
        fileManager.temporaryDirectory.appendingPathComponent(
            dragDirectoryName,
            isDirectory: true
        )
    }

    static func fileURL(
        prefix: String,
        fileExtension: String,
        directory: URL? = nil,
        now: Date = Date(),
        id: UUID = UUID()
    ) -> URL {
        let base = directory ?? dragDirectory()
        let normalizedPrefix = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
        let safePrefix = normalizedPrefix.isEmpty ? "KiteCapture" : normalizedPrefix
        let stamp = Int64(now.timeIntervalSince1970 * 1_000)
        let normalizedExtension = fileExtension
            .trimmingCharacters(in: CharacterSet(charactersIn: "."))
        let name = "\(safePrefix)-\(stamp)-\(id.uuidString.lowercased())"
        if normalizedExtension.isEmpty {
            return base.appendingPathComponent(name, isDirectory: false)
        }
        return base.appendingPathComponent("\(name).\(normalizedExtension)", isDirectory: false)
    }
}

/// The subset of Core cancellation work required before an editor window can
/// close. It deliberately contains operation ids only, not operation state.
struct KiteCaptureCloseCancellationPlan: Equatable {
    let longOperationID: String?
    let gifOperationID: String?

    init(
        longOperationID: String?,
        longIsActive: Bool,
        longCanCancel: Bool,
        gifOperationID: String?,
        gifIsActive: Bool,
        gifCanCancel: Bool
    ) {
        self.longOperationID = longIsActive && longCanCancel ? longOperationID : nil
        self.gifOperationID = gifIsActive && gifCanCancel ? gifOperationID : nil
    }

    var isEmpty: Bool {
        longOperationID == nil && gifOperationID == nil
    }
}
