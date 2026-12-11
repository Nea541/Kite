import AppKit
import Combine
import Foundation
import UniformTypeIdentifiers

enum KiteExtensionWorkspaceKind: String, CaseIterable, Codable, Identifiable {
    case staging

    var id: String { rawValue }

    var title: String {
        switch self {
        case .staging:
            return "暂存"
        }
    }

    var systemImage: String {
        switch self {
        case .staging:
            return "tray.full"
        }
    }
}

enum KiteExtensionWorkspaceMetrics {
    static let minWidth: CGFloat = 176
    static let idealWidth: CGFloat = 204
    static let maxWidth: CGFloat = 232
    static let filenameLineLimit = 2
    static let metadataLineLimit = 1
    static let rowIconSize: CGFloat = 22
    static let cornerRadius: CGFloat = 8
}

struct KiteExtensionWorkspaceItem: Identifiable, Hashable, Codable {
    let id: String
    let path: String
    let name: String
    let parentPath: String
    let isDirectory: Bool
    let kindLabel: String

    init?(
        path: String,
        fileManager: FileManager = .default
    ) {
        let expandedPath = (path as NSString).expandingTildeInPath
        let url = URL(fileURLWithPath: expandedPath).standardizedFileURL
        var isDirectory: ObjCBool = false
        guard fileManager.fileExists(atPath: url.path, isDirectory: &isDirectory) else {
            return nil
        }

        let values = try? url.resourceValues(forKeys: [.localizedNameKey])
        let displayName = values?.localizedName
            ?? fileManager.displayName(atPath: url.path)
        let name = displayName.isEmpty ? url.lastPathComponent : displayName
        let parent = url.deletingLastPathComponent().path

        self.id = url.path
        self.path = url.path
        self.name = name.isEmpty ? url.path : name
        self.parentPath = parent
        self.isDirectory = isDirectory.boolValue
        self.kindLabel = KiteExtensionWorkspaceTypeClassifier.label(
            for: url,
            isDirectory: isDirectory.boolValue
        )
    }

    init(
        id: String,
        path: String,
        name: String,
        parentPath: String,
        isDirectory: Bool,
        kindLabel: String
    ) {
        self.id = id
        self.path = path
        self.name = name
        self.parentPath = parentPath
        self.isDirectory = isDirectory
        self.kindLabel = kindLabel
    }

    var displayParentPath: String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        guard parentPath == home || parentPath.hasPrefix(home + "/") else {
            return parentPath
        }
        return "~" + parentPath.dropFirst(home.count)
    }
}

struct KiteExtensionWorkspaceSnapshot: Codable, Equatable {
    var kind: KiteExtensionWorkspaceKind
    var items: [KiteExtensionWorkspaceItem]
    var isExpanded: Bool
    var destinationPath: String?
}

enum KiteExtensionWorkspaceActionResult: Equatable {
    case completed
    case cancelled
    case failed(String)
}

@MainActor
protocol KiteExtensionWorkspaceSelectionProviding: AnyObject {
    var selectedPathsForExtensionWorkspace: [String] { get }
}

@MainActor
protocol KiteExtensionWorkspaceActionIntent: AnyObject {
    func copyExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem],
        to destination: URL
    ) async -> KiteExtensionWorkspaceActionResult

    func moveExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem],
        to destination: URL
    ) async -> KiteExtensionWorkspaceActionResult

    func clearExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem]
    ) async -> KiteExtensionWorkspaceActionResult
}

@MainActor
final class KiteExtensionWorkspaceModel: ObservableObject {
    @Published private(set) var kind: KiteExtensionWorkspaceKind
    @Published private(set) var items: [KiteExtensionWorkspaceItem]
    @Published private(set) var isExpanded: Bool
    @Published private(set) var destinationPath: String?
    @Published private(set) var actionInProgress: KiteExtensionWorkspaceAction?
    @Published private(set) var lastActionError: String?

    private weak var selectionProvider: (any KiteExtensionWorkspaceSelectionProviding)?
    private let actionIntent: any KiteExtensionWorkspaceActionIntent

    init(
        kind: KiteExtensionWorkspaceKind = .staging,
        items: [KiteExtensionWorkspaceItem] = [],
        isExpanded: Bool = true,
        destinationPath: String? = nil,
        selectionProvider: (any KiteExtensionWorkspaceSelectionProviding)? = nil,
        actionIntent: any KiteExtensionWorkspaceActionIntent
    ) {
        self.kind = kind
        self.items = Self.unique(items)
        self.isExpanded = isExpanded
        self.destinationPath = destinationPath
        self.selectionProvider = selectionProvider
        self.actionIntent = actionIntent
    }

    var title: String { kind.title }
    var systemImage: String { kind.systemImage }
    var count: Int { items.count }
    var canAddCurrentSelection: Bool { selectionProvider != nil }
    var hasItems: Bool { !items.isEmpty }
    var hasDestination: Bool { destinationURL != nil }
    var isBusy: Bool { actionInProgress != nil }
    var effectiveWidth: CGFloat {
        isExpanded ? KiteExtensionWorkspaceMetrics.idealWidth : 0
    }

    var destinationURL: URL? {
        guard let destinationPath else { return nil }
        return URL(fileURLWithPath: destinationPath).standardizedFileURL
    }

    func setSelectionProvider(
        _ provider: (any KiteExtensionWorkspaceSelectionProviding)?
    ) {
        selectionProvider = provider
    }

    func updateDestination(path: String?) {
        guard let path, !path.isEmpty else {
            destinationPath = nil
            return
        }
        let expandedPath = (path as NSString).expandingTildeInPath
        let url = URL(fileURLWithPath: expandedPath).standardizedFileURL
        var isDirectory: ObjCBool = false
        if FileManager.default.fileExists(
            atPath: url.path,
            isDirectory: &isDirectory
        ), !isDirectory.boolValue {
            destinationPath = url.deletingLastPathComponent().path
        } else {
            destinationPath = url.path
        }
    }

    func expand() {
        isExpanded = true
    }

    func collapse() {
        isExpanded = false
    }

    func toggleExpanded() {
        isExpanded.toggle()
    }

    @discardableResult
    func addCurrentSelection() -> Int {
        guard !isBusy, let selectedPaths = selectionProvider?.selectedPathsForExtensionWorkspace else {
            return 0
        }
        return add(paths: selectedPaths)
    }

    @discardableResult
    func add(paths: [String]) -> Int {
        guard !isBusy else { return 0 }
        let newItems = paths.compactMap { KiteExtensionWorkspaceItem(path: $0) }
        return add(items: newItems)
    }

    @discardableResult
    func add(items newItems: [KiteExtensionWorkspaceItem]) -> Int {
        guard !isBusy else { return 0 }
        let existingIDs = Set(items.map(\.id))
        var acceptedIDs = existingIDs
        let accepted = newItems.filter { item in
            acceptedIDs.insert(item.id).inserted
        }
        guard !accepted.isEmpty else { return 0 }
        items = accepted + items
        lastActionError = nil
        return accepted.count
    }

    func remove(id: String) {
        guard !isBusy else { return }
        items.removeAll { $0.id == id }
        lastActionError = nil
    }

    func copyAll() async {
        guard let destinationURL else {
            lastActionError = "请先选择目标文件夹"
            return
        }
        _ = await runAction(.copy) { [actionIntent] items in
            await actionIntent.copyExtensionWorkspaceItems(items, to: destinationURL)
        }
    }

    func moveAll() async {
        guard let destinationURL else {
            lastActionError = "请先选择目标文件夹"
            return
        }
        let movingItems = items
        let result = await runAction(.move) { [actionIntent] items in
            await actionIntent.moveExtensionWorkspaceItems(items, to: destinationURL)
        }
        guard result == .completed else { return }
        let movingIDs = Set(movingItems.map(\.id))
        items.removeAll { movingIDs.contains($0.id) }
    }

    func clear() async {
        let clearingItems = items
        let result = await runAction(.clear) { [actionIntent] items in
            await actionIntent.clearExtensionWorkspaceItems(items)
        }
        guard result == .completed else { return }
        let clearingIDs = Set(clearingItems.map(\.id))
        items.removeAll { clearingIDs.contains($0.id) }
    }

    func snapshot() -> KiteExtensionWorkspaceSnapshot {
        KiteExtensionWorkspaceSnapshot(
            kind: kind,
            items: items,
            isExpanded: isExpanded,
            destinationPath: destinationPath
        )
    }

    func restore(_ snapshot: KiteExtensionWorkspaceSnapshot) {
        guard !isBusy else { return }
        kind = snapshot.kind
        items = Self.unique(snapshot.items)
        isExpanded = snapshot.isExpanded
        destinationPath = snapshot.destinationPath
        lastActionError = nil
    }

    private func runAction(
        _ action: KiteExtensionWorkspaceAction,
        operation: (
            _ items: [KiteExtensionWorkspaceItem]
        ) async -> KiteExtensionWorkspaceActionResult
    ) async -> KiteExtensionWorkspaceActionResult? {
        guard !isBusy, !items.isEmpty else { return nil }

        let actionItems = items
        actionInProgress = action
        lastActionError = nil
        let result = await operation(actionItems)
        actionInProgress = nil

        switch result {
        case .completed, .cancelled:
            break
        case .failed(let message):
            lastActionError = message.isEmpty ? "操作失败" : message
        }
        return result
    }

    private static func unique(
        _ items: [KiteExtensionWorkspaceItem]
    ) -> [KiteExtensionWorkspaceItem] {
        var seen = Set<String>()
        return items.filter { seen.insert($0.id).inserted }
    }
}

enum KiteExtensionWorkspaceAction: String, Equatable {
    case copy
    case move
    case clear
}

private enum KiteExtensionWorkspaceTypeClassifier {
    private static let extensionLabels: [String: String] = [
        "md": "Markdown",
        "markdown": "Markdown",
        "txt": "纯文本",
        "rtf": "富文本",
        "pdf": "PDF",
        "json": "JSON",
        "yaml": "YAML",
        "yml": "YAML",
        "toml": "TOML",
        "xml": "XML",
        "swift": "Swift",
        "rs": "Rust",
        "js": "JavaScript",
        "ts": "TypeScript",
        "html": "HTML",
        "css": "CSS",
        "sh": "Shell",
        "zip": "压缩包",
        "tar": "压缩包",
        "gz": "压缩包",
        "xmind": "Mindmap"
    ]

    static func label(for url: URL, isDirectory: Bool) -> String {
        if isDirectory { return "文件夹" }
        let fileExtension = url.pathExtension.lowercased()
        if let label = extensionLabels[fileExtension] {
            return label
        }
        guard let type = try? url.resourceValues(forKeys: [.contentTypeKey]).contentType else {
            return fileExtension.isEmpty ? "文件" : fileExtension.uppercased()
        }
        if type.conforms(to: .image) { return "图片" }
        if type.conforms(to: .movie) { return "视频" }
        if type.conforms(to: .audio) { return "音频" }
        if type.conforms(to: .archive) { return "压缩包" }
        if type.conforms(to: .sourceCode) { return "源代码" }
        if type.conforms(to: .plainText) { return "纯文本" }
        if type.conforms(to: .pdf) { return "PDF" }
        return fileExtension.isEmpty ? "文件" : fileExtension.uppercased()
    }
}
