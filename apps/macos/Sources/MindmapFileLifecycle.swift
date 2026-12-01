import CryptoKit
import Foundation

enum MindmapFileLifecycleError: LocalizedError {
    case sourceMissing
    case sourceChanged
    case recoveryUnavailable

    var errorDescription: String? {
        switch self {
        case .sourceMissing:
            return "原文件已被删除，且没有可验证的恢复快照。"
        case .sourceChanged:
            return "文件已在 Kite 外被修改，请重新载入后再另存为。"
        case .recoveryUnavailable:
            return "恢复快照不完整或哈希不匹配。"
        }
    }
}

enum MindmapSourceState: Equatable {
    case unchanged
    case changed
    case missing
}

enum MindmapFileLifecycle {
    static func sourceState(path: URL, expectedSourceSHA256: String) -> MindmapSourceState {
        guard FileManager.default.fileExists(atPath: path.path) else { return .missing }
        guard let digest = try? sha256(url: path) else { return .changed }
        return digest == expectedSourceSHA256 ? .unchanged : .changed
    }

    static func sha256(path: String) throws -> String {
        try sha256(url: URL(fileURLWithPath: path))
    }

    static func sha256(url: URL) throws -> String {
        let data = try Data(contentsOf: url, options: .mappedIfSafe)
        return SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    static func atomicallyCopy(from source: URL, to destination: URL) throws {
        let directory = destination.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let temporary = directory.appendingPathComponent(".kite-copy-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: temporary) }
        try FileManager.default.copyItem(at: source, to: temporary)
        if FileManager.default.fileExists(atPath: destination.path) {
            _ = try FileManager.default.replaceItemAt(destination, withItemAt: temporary)
        } else {
            try FileManager.default.moveItem(at: temporary, to: destination)
        }
    }

    static func validatedSourceForSaveAs(
        source: URL,
        expectedSourceSHA256: String,
        recovery: URL?
    ) throws -> URL {
        if FileManager.default.fileExists(atPath: source.path) {
            guard try sha256(url: source) == expectedSourceSHA256 else {
                throw MindmapFileLifecycleError.sourceChanged
            }
            return source
        }
        guard let recovery, FileManager.default.fileExists(atPath: recovery.path) else {
            throw MindmapFileLifecycleError.sourceMissing
        }
        guard try sha256(url: recovery) == expectedSourceSHA256 else {
            throw MindmapFileLifecycleError.recoveryUnavailable
        }
        return recovery
    }
}

struct MindmapRecoveryStore {
    private let baseDirectory: URL

    init(baseDirectory: URL? = nil) {
        if let baseDirectory {
            self.baseDirectory = baseDirectory
        } else {
            let support = FileManager.default.urls(
                for: .applicationSupportDirectory,
                in: .userDomainMask
            ).first ?? FileManager.default.temporaryDirectory
            self.baseDirectory = support
                .appendingPathComponent("Kite/MindmapRecovery", isDirectory: true)
        }
    }

    func snapshotURL(for documentPath: String) -> URL {
        let digest = SHA256.hash(
            data: Data(MindmapPathIdentity.canonicalPath(documentPath).utf8)
        ).map { String(format: "%02x", $0) }.joined()
        return baseDirectory.appendingPathComponent("\(digest).xmind")
    }

    func journalURL(for documentPath: String) -> URL {
        snapshotURL(for: documentPath).deletingPathExtension().appendingPathExtension("json")
    }

    @discardableResult
    func writeSnapshot(from source: URL, for documentPath: String) throws -> URL {
        let destination = snapshotURL(for: documentPath)
        try MindmapFileLifecycle.atomicallyCopy(from: source, to: destination)
        return destination
    }

    func removeSnapshot(for documentPath: String) {
        try? FileManager.default.removeItem(at: snapshotURL(for: documentPath))
    }

    func removeJournal(for documentPath: String) {
        try? FileManager.default.removeItem(at: journalURL(for: documentPath))
    }
}
