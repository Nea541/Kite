import AppKit
import CryptoKit
import Foundation

/// Converts a supported document into the native `.xmind` format and returns
/// the generated path. The source file is never modified.
@MainActor
enum KiteMindmapDirectOpen {
    typealias Completion = @MainActor (Result<String, Error>) -> Void

    private nonisolated static let readChunkSize = 1024 * 1024
    private nonisolated static let maxCollisionRetries = 8

    static func convertIfNeeded(
        sourcePath: String,
        completion: @escaping Completion
    ) {
        let normalized = URL(fileURLWithPath: sourcePath).standardizedFileURL.path
        if KitePlatform.isMindmapFile(normalized) {
            completion(.success(normalized))
            return
        }

        let capability = KiteCapabilityClient(core: KiteCore())
        let source: MindmapImportSourceDto
        do {
            guard let detected = try capability.mindmapImportSource(path: normalized) else {
                completion(.failure(KiteMindmapDirectOpenError.unsupportedFormat(
                    "Kite 未识别该文件格式。支持 XMind、Markdown、TXT、DOCX、HTML、FreeMind/Freeplane 和 OPML。"
                )))
                return
            }
            guard detected.format.supported else {
                let note = detected.format.supportNote.trimmingCharacters(in: .whitespacesAndNewlines)
                completion(.failure(KiteMindmapDirectOpenError.unsupportedFormat(
                    note.isEmpty
                        ? "\(detected.format.displayName) 转换尚未接入。"
                        : note
                )))
                return
            }
            source = detected
        } catch {
            completion(.failure(error))
            return
        }

        let options = defaultOptions
        Task { @MainActor in
            do {
                let outputPath = try await Task.detached(priority: .userInitiated) {
                    try convert(source: source, capability: capability, options: options)
                }.value
                completion(.success(outputPath))
            } catch {
                completion(.failure(error))
            }
        }
    }

    /// Prefer the active Documents workspace, then fall back to a dedicated
    /// Mindmap window if the workspace is unavailable.
    static func openInWorkspace(_ outputPath: String) {
        if KiteWorkbenchCommandRouter.shared.openDocuments(
            [outputPath],
            queueIfUnavailable: false
        ) {
            return
        }
        KiteMindmapWindowController.open(path: outputPath)
    }

    static func presentError(
        _ error: Error,
        title: String = "无法打开 Mindmap"
    ) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = error.localizedDescription
        alert.runModal()
    }

    private static var defaultOptions: MindmapConversionOptionsDto {
        MindmapConversionOptionsDto(
            preset: .structureFirst,
            splitContent: true,
            preserveOriginalParagraphs: true,
            mergeShortFragments: true,
            minFragmentChars: 12,
            maxTitleChars: 120,
            maxNodes: 10_000,
            maxDepth: 8,
            includeSourcePath: false,
            tableStrategy: .note,
            codeStrategy: .topicNote,
            imageStrategy: .topicLink
        )
    }

    private nonisolated static func convert(
        source: MindmapImportSourceDto,
        capability: KiteCapabilityClient,
        options: MindmapConversionOptionsDto
    ) throws -> String {
        let sourceSHA256 = try fileSHA256Hex(at: source.path)
        var outputPath = source.defaultOutputPath

        for attempt in 0..<maxCollisionRetries {
            do {
                let result = try capability.mindmapImportConvert(
                    sourcePath: source.path,
                    expectedSourceSha256: sourceSHA256,
                    outputPath: outputPath,
                    overwriteExistingOutput: false,
                    options: options,
                    idempotencyKey: UUID().uuidString
                )
                return result.outputPath
            } catch let failure as KiteCapabilityFailure
                where failure.code == "target_exists" && attempt + 1 < maxCollisionRetries
            {
                guard let refreshed = try capability.mindmapImportSource(path: source.path) else {
                    throw failure
                }
                outputPath = refreshed.defaultOutputPath
            }
        }

        throw KiteMindmapDirectOpenError.outputCollision(outputPath)
    }

    private nonisolated static func fileSHA256Hex(at path: String) throws -> String {
        let handle = try FileHandle(forReadingFrom: URL(fileURLWithPath: path))
        defer { try? handle.close() }
        var hasher = SHA256()
        while true {
            let data = try handle.read(upToCount: readChunkSize) ?? Data()
            if data.isEmpty { break }
            hasher.update(data: data)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

private enum KiteMindmapDirectOpenError: LocalizedError {
    case unsupportedFormat(String)
    case outputCollision(String)

    var errorDescription: String? {
        switch self {
        case .unsupportedFormat(let message):
            return message
        case .outputCollision(let path):
            return "无法为 \(URL(fileURLWithPath: path).lastPathComponent) 创建新的 Mindmap 文件，请清理同名输出后重试。"
        }
    }
}
