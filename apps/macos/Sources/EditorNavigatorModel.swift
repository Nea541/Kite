import Combine
import Foundation

/// Identity for every independent editor window that reuses the shared navigator.
enum EditorToolIdentity: String, CaseIterable, Identifiable, Hashable, Sendable {
    case git
    case document
    case mindmap
    case agent
    case directoryProperties

    var id: String { rawValue }

    var title: String {
        switch self {
        case .git: return "Git"
        case .document: return "Document"
        case .mindmap: return "Mindmap"
        case .agent: return "Agent"
        case .directoryProperties: return "目录属性"
        }
    }

    var systemImage: String {
        switch self {
        case .git: return "point.3.connected.trianglepath.dotted"
        case .document: return "doc.text"
        case .mindmap: return "point.3.filled.connected.trianglepath.dotted"
        case .agent: return "bubble.left.and.bubble.right"
        case .directoryProperties: return "square.grid.2x2"
        }
    }
}

enum EditorPath {
    static var homePath: String {
        FileManager.default.homeDirectoryForCurrentUser.path
    }

    /// Produces one stable key for aliases, relative paths, symlinks, and `..` segments.
    static func canonical(_ path: String, relativeTo baseDirectory: String? = nil) -> String {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }

        let expanded = (trimmed as NSString).expandingTildeInPath
        let url: URL
        if expanded.hasPrefix("/") {
            url = URL(fileURLWithPath: expanded)
        } else if let baseDirectory, !baseDirectory.isEmpty {
            url = URL(fileURLWithPath: baseDirectory, isDirectory: true)
                .appendingPathComponent(expanded)
        } else {
            url = URL(fileURLWithPath: expanded)
        }
        return url.standardizedFileURL.resolvingSymlinksInPath().path
    }

    static func display(_ path: String, home: String = EditorPath.homePath) -> String {
        let canonicalPath = canonical(path)
        let canonicalHome = canonical(home)
        guard !canonicalPath.isEmpty else { return "" }
        if canonicalPath == canonicalHome { return "~" }
        if canonicalPath.hasPrefix(canonicalHome + "/") {
            return "~" + canonicalPath.dropFirst(canonicalHome.count)
        }
        return canonicalPath
    }

    static func breadcrumbs(
        for directory: String,
        activeFile: String? = nil,
        home: String = EditorPath.homePath,
        rootTitle: String = "/"
    ) -> [EditorBreadcrumbSegment] {
        let canonicalDirectory = canonical(directory)
        guard !canonicalDirectory.isEmpty else { return [] }

        let canonicalHome = canonical(home)
        var segments = [
            EditorBreadcrumbSegment(
                title: rootTitle,
                path: "/",
                isHome: false,
                isVolumeRoot: true
            ),
        ]
        var currentPath = "/"
        for component in canonicalDirectory.split(separator: "/").map(String.init) {
            currentPath = currentPath == "/"
                ? "/\(component)"
                : "\(currentPath)/\(component)"
            let isHome = currentPath == canonicalHome
            segments.append(
                EditorBreadcrumbSegment(
                    title: isHome ? "个人" : component,
                    path: currentPath,
                    isHome: isHome,
                    isVolumeRoot: false
                )
            )
        }

        if let activeFile {
            let canonicalFile = canonical(activeFile)
            let parent = URL(fileURLWithPath: canonicalFile).deletingLastPathComponent().path
            let isInsideDirectory = canonicalDirectory == "/"
                || parent == canonicalDirectory
                || parent.hasPrefix(canonicalDirectory + "/")
            if isInsideDirectory, canonicalFile != canonicalDirectory {
                let rawName = URL(fileURLWithPath: canonicalFile).lastPathComponent
                segments.append(
                    EditorBreadcrumbSegment(
                        title: rawName.isEmpty ? canonicalFile : rawName,
                        path: canonicalFile,
                        isHome: false,
                        isVolumeRoot: false,
                        isFile: true
                    )
                )
            }
        }
        return segments
    }
}

struct EditorBreadcrumbSegment: Identifiable, Hashable, Sendable {
    let title: String
    let path: String
    let isHome: Bool
    let isVolumeRoot: Bool
    let isFile: Bool

    init(
        title: String,
        path: String,
        isHome: Bool,
        isVolumeRoot: Bool,
        isFile: Bool = false
    ) {
        self.title = title
        self.path = path
        self.isHome = isHome
        self.isVolumeRoot = isVolumeRoot
        self.isFile = isFile
    }

    var id: String { path }
}

struct EditorStorageSnapshot: Hashable, Sendable {
    let availableBytes: UInt64?
    let totalBytes: UInt64?

    var usedFraction: Double? {
        guard let availableBytes, let totalBytes, totalBytes > 0 else { return nil }
        return Double(totalBytes - min(availableBytes, totalBytes)) / Double(totalBytes)
    }
}

enum EditorLocationKind: String, Hashable, Sendable {
    case home
    case desktop
    case documents
    case downloads
    case favorite
    case volume
    case network
    case custom
}

struct EditorLocation: Identifiable, Hashable, Sendable {
    let id: String
    let title: String
    let path: String
    let kind: EditorLocationKind
    let systemImage: String
    let storage: EditorStorageSnapshot?

    init(
        id: String? = nil,
        title: String,
        path: String,
        kind: EditorLocationKind,
        systemImage: String,
        storage: EditorStorageSnapshot? = nil
    ) {
        let canonicalPath = EditorPath.canonical(path)
        self.id = id ?? "\(kind.rawValue):\(canonicalPath)"
        self.title = title
        self.path = canonicalPath
        self.kind = kind
        self.systemImage = systemImage
        self.storage = storage
    }

    var isVolume: Bool {
        kind == .volume || kind == .network
    }
}

enum EditorVcsStatus: String, Hashable, Sendable, CaseIterable {
    case added = "A"
    case modified = "M"
    case deleted = "D"
    case renamed = "R"
    case untracked = "?"
    case conflicted = "C"
    case propertyModified = "P"
    case missing = "!"
    case external = "X"

    init?(code: String?) {
        let value = code?.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() ?? ""
        switch value {
        case "A": self = .added
        case "M": self = .modified
        case "D": self = .deleted
        case "R": self = .renamed
        case "?", "U": self = .untracked
        case "C": self = .conflicted
        case "P": self = .propertyModified
        case "!", "MI": self = .missing
        case "X": self = .external
        default: return nil
        }
    }

    var label: String {
        switch self {
        case .added: return "新增"
        case .modified: return "修改"
        case .deleted: return "删除"
        case .renamed: return "重命名"
        case .untracked: return "未跟踪"
        case .conflicted: return "冲突"
        case .propertyModified: return "属性修改"
        case .missing: return "缺失"
        case .external: return "外部"
        }
    }

    var rank: Int {
        switch self {
        case .modified: return 1
        case .propertyModified: return 2
        case .added, .untracked: return 3
        case .renamed: return 4
        case .deleted, .missing: return 5
        case .conflicted: return 6
        case .external: return 0
        }
    }
}

struct EditorVcsSummary: Equatable, Sendable {
    var added = 0
    var modified = 0
    var deleted = 0
    var renamed = 0
    var untracked = 0
    var conflicted = 0
    private(set) var statusByPath: [String: EditorVcsStatus] = [:]

    init(entries: [EditorNavigatorEntry] = []) {
        for entry in entries where !entry.isDirectory {
            guard let status = entry.vcsStatus else { continue }
            statusByPath[entry.id] = status
            switch status {
            case .added: added += 1
            case .modified, .propertyModified: modified += 1
            case .deleted, .missing: deleted += 1
            case .renamed: renamed += 1
            case .untracked: untracked += 1
            case .conflicted: conflicted += 1
            case .external: break
            }
        }
    }

    var total: Int {
        added + modified + deleted + renamed + untracked + conflicted
    }
}

struct EditorNavigatorTreeRow: Identifiable, Hashable, Sendable {
    let entry: EditorNavigatorEntry
    let depth: Int
    let isExpanded: Bool
    let isLoading: Bool
    let childCount: Int?

    var id: String { entry.id }
}

struct EditorNavigatorEntry: Identifiable, Hashable, Sendable {
    let path: String
    let name: String
    let isDirectory: Bool
    let kindLabel: String
    let size: UInt64
    let modifiedAt: Date?
    var vcsStatus: EditorVcsStatus?

    init(
        path: String,
        name: String? = nil,
        isDirectory: Bool,
        kindLabel: String = "",
        size: UInt64 = 0,
        modifiedAt: Date? = nil,
        vcsStatus: EditorVcsStatus? = nil
    ) {
        let canonicalPath = EditorPath.canonical(path)
        self.path = canonicalPath
        let suppliedName = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let pathName = URL(fileURLWithPath: canonicalPath).lastPathComponent
        self.name = !suppliedName.isEmpty
            ? suppliedName
            : (pathName.isEmpty ? canonicalPath : pathName)
        self.isDirectory = isDirectory
        self.kindLabel = kindLabel
        self.size = size
        self.modifiedAt = modifiedAt
        self.vcsStatus = vcsStatus
    }

    var id: String { path }

    var systemImage: String {
        if isDirectory { return "folder.fill" }
        switch URL(fileURLWithPath: path).pathExtension.lowercased() {
        case "md", "markdown", "txt", "rtf", "pdf", "doc", "docx":
            return "doc.text.fill"
        case "swift", "rs", "js", "jsx", "ts", "tsx", "py", "go", "java", "c", "h", "cpp", "hpp", "sh", "zsh", "toml", "yaml", "yml", "json":
            return "chevron.left.forwardslash.chevron.right"
        case "png", "jpg", "jpeg", "gif", "webp", "svg", "heic":
            return "photo.fill"
        case "mp3", "wav", "flac", "aac", "m4a":
            return "waveform"
        case "zip", "tar", "gz", "tgz", "7z", "rar":
            return "archivebox.fill"
        case "xmind":
            return "point.3.filled.connected.trianglepath.dotted"
        case "app":
            return "app.fill"
        default:
            return "doc.fill"
        }
    }
}

struct EditorNavigatorContext: Hashable, Sendable {
    let tool: EditorToolIdentity
    var windowTitle: String
    var workingDirectory: String
    var activeFile: EditorNavigatorEntry?
    var breadcrumbs: [EditorBreadcrumbSegment]
    var locations: [EditorLocation]
    let homePath: String

    init(
        tool: EditorToolIdentity,
        windowTitle: String? = nil,
        workingDirectory: String,
        activeFile: EditorNavigatorEntry? = nil,
        locations: [EditorLocation] = [],
        homePath: String = EditorPath.homePath
    ) {
        let requestedDirectory = workingDirectory.isEmpty ? homePath : workingDirectory
        let canonicalDirectory = EditorPath.canonical(requestedDirectory)
        let folderName = URL(fileURLWithPath: canonicalDirectory).lastPathComponent
        let fallbackTitle = folderName.isEmpty
            ? "\(tool.title)"
            : "\(tool.title) — \(folderName)"

        let suppliedTitle = windowTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.tool = tool
        self.windowTitle = suppliedTitle.isEmpty ? fallbackTitle : suppliedTitle
        self.workingDirectory = canonicalDirectory
        self.activeFile = activeFile
        self.homePath = EditorPath.canonical(homePath)
        self.breadcrumbs = EditorPath.breadcrumbs(
            for: canonicalDirectory,
            activeFile: activeFile?.path,
            home: self.homePath
        )
        self.locations = locations
    }

    var displayPath: String {
        EditorPath.display(workingDirectory, home: homePath)
    }

    var activeDisplayPath: String {
        if let activeFile {
            return EditorPath.display(activeFile.path, home: homePath)
        }
        return displayPath
    }

    var folderName: String {
        let name = URL(fileURLWithPath: workingDirectory).lastPathComponent
        return name.isEmpty ? workingDirectory : name
    }

    mutating func setLocation(_ directory: String, activeFile: EditorNavigatorEntry?) {
        let canonicalDirectory = EditorPath.canonical(directory)
        workingDirectory = canonicalDirectory
        self.activeFile = activeFile
        breadcrumbs = EditorPath.breadcrumbs(
            for: canonicalDirectory,
            activeFile: activeFile?.path,
            home: homePath
        )
    }

    mutating func setActiveFile(_ entry: EditorNavigatorEntry?) {
        activeFile = entry
        breadcrumbs = EditorPath.breadcrumbs(
            for: workingDirectory,
            activeFile: entry?.path,
            home: homePath
        )
    }

    func isActive(_ entry: EditorNavigatorEntry) -> Bool {
        guard let activeFile else { return false }
        return EditorPath.canonical(activeFile.path) == EditorPath.canonical(entry.path)
    }
}

enum EditorWindowInstanceKey: Hashable, Sendable {
    case path(String)
    case identifier(String)

    /// Canonical path for adapters backed by existing path-keyed controller registries.
    var pathValue: String? {
        guard case .path(let path) = self else { return nil }
        return EditorPath.canonical(path)
    }

    /// Opaque identifier for document/session IDs that are not filesystem paths.
    var identifierValue: String? {
        guard case .identifier(let identifier) = self else { return nil }
        return identifier.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var stableValue: String {
        switch self {
        case .path(let path):
            let canonicalPath = EditorPath.canonical(path)
            return "path:\(canonicalPath.isEmpty ? "/" : canonicalPath)"
        case .identifier(let identifier):
            return "id:\(identifier.trimmingCharacters(in: .whitespacesAndNewlines))"
        }
    }
}

struct EditorWindowRoute: Hashable, Sendable {
    let tool: EditorToolIdentity
    let instanceKey: EditorWindowInstanceKey
    let contextPath: String?

    init(
        tool: EditorToolIdentity,
        instanceKey: EditorWindowInstanceKey,
        contextPath: String? = nil
    ) {
        self.tool = tool
        self.instanceKey = instanceKey
        self.contextPath = contextPath.map { EditorPath.canonical($0) }
    }

    static func resolved(
        tool: EditorToolIdentity,
        workingDirectory: String,
        activeFile: EditorNavigatorEntry? = nil
    ) -> EditorWindowRoute {
        let directory = EditorPath.canonical(workingDirectory)
        let instancePath: String
        switch tool {
        case .document, .mindmap:
            instancePath = activeFile?.path ?? directory
        case .git, .agent, .directoryProperties:
            instancePath = directory
        }
        return EditorWindowRoute(
            tool: tool,
            instanceKey: .path(instancePath),
            contextPath: activeFile?.path ?? directory
        )
    }

    /// Use this exact value for controller registries and duplicate-open checks.
    var stableID: String {
        "\(tool.rawValue)|\(instanceKey.stableValue)"
    }

    var restorationKey: String {
        "editor-window.\(stableID)"
    }
}

enum EditorWindowRouteDisposition: Hashable, Sendable {
    case focusExisting
    case openIfNeeded
}

struct EditorWindowRouteRequest: Hashable, Sendable {
    let route: EditorWindowRoute
    let disposition: EditorWindowRouteDisposition

    init(route: EditorWindowRoute, disposition: EditorWindowRouteDisposition = .focusExisting) {
        self.route = route
        self.disposition = disposition
    }
}

enum EditorWindowRouteResult: Hashable, Sendable {
    case focused(EditorWindowRoute)
    case opened(EditorWindowRoute)
    case unavailable(EditorToolIdentity, reason: String)
}

/// Each controller family implements this once around its existing instance registry.
@MainActor
protocol EditorWindowRouting: AnyObject {
    var routedTool: EditorToolIdentity { get }
    func route(_ request: EditorWindowRouteRequest) -> EditorWindowRouteResult
}

/// A small composition root shared by the main window and every independent tool window.
@MainActor
final class EditorWindowRouteCoordinator {
    static let shared = EditorWindowRouteCoordinator()

    private struct WeakRouter {
        weak var value: (any EditorWindowRouting)?
    }

    private var routers: [EditorToolIdentity: WeakRouter] = [:]

    func register(_ router: any EditorWindowRouting) {
        routers[router.routedTool] = WeakRouter(value: router)
    }

    func unregister(tool: EditorToolIdentity) {
        routers.removeValue(forKey: tool)
    }

    func route(_ request: EditorWindowRouteRequest) -> EditorWindowRouteResult {
        guard let router = routers[request.route.tool]?.value else {
            return .unavailable(
                request.route.tool,
                reason: "\(request.route.tool.title) 窗口路由器尚未注册。"
            )
        }
        guard router.routedTool == request.route.tool else {
            return .unavailable(
                request.route.tool,
                reason: "窗口路由器身份不匹配。"
            )
        }
        return router.route(request)
    }
}

enum EditorNavigatorFocusTarget: String, Hashable, Sendable {
    case search
    case location
    case activeFile
}

struct EditorNavigatorFocusRequest: Hashable, Sendable {
    let target: EditorNavigatorFocusTarget
    let token: UInt64
}

enum EditorNavigatorLocateTarget: Hashable, Sendable {
    case directory(String)
    case file(String)
}

@MainActor
protocol EditorNavigatorDataSource: AnyObject {
    func loadLocations() async -> [EditorLocation]
    func loadEntries(in directory: String) async throws -> [EditorNavigatorEntry]
    func loadVcsSummary(in directory: String) async -> EditorVcsSummary?
}

extension EditorNavigatorDataSource {
    func loadVcsSummary(in directory: String) async -> EditorVcsSummary? { nil }
}

/// Usable default for previews and standalone smoke tests. Production adapters should read
/// the same data from Kite Core so the shared navigator and main window do not diverge.
@MainActor
final class FileSystemEditorNavigatorDataSource: EditorNavigatorDataSource {
    private let fileManager: FileManager

    init(fileManager: FileManager = .default) {
        self.fileManager = fileManager
    }

    func loadLocations() async -> [EditorLocation] {
        var result: [EditorLocation] = []
        let standardLocations: [(URL?, String, EditorLocationKind, String)] = [
            (fileManager.homeDirectoryForCurrentUser, "个人", .home, "house.fill"),
            (fileManager.urls(for: .desktopDirectory, in: .userDomainMask).first, "桌面", .desktop, "rectangle.on.rectangle"),
            (fileManager.urls(for: .documentDirectory, in: .userDomainMask).first, "文稿", .documents, "doc.text.fill"),
            (fileManager.urls(for: .downloadsDirectory, in: .userDomainMask).first, "下载", .downloads, "arrow.down.circle.fill"),
        ]

        for (url, title, kind, image) in standardLocations {
            guard let url,
                  fileManager.fileExists(atPath: url.path) else {
                continue
            }
            result.append(
                EditorLocation(
                    title: title,
                    path: url.path,
                    kind: kind,
                    systemImage: image
                )
            )
        }

        let keys: Set<URLResourceKey> = [
            .volumeAvailableCapacityForImportantUsageKey,
            .volumeTotalCapacityKey,
            .volumeIsLocalKey,
            .volumeIsRemovableKey,
            .localizedNameKey,
        ]
        let volumes = fileManager.mountedVolumeURLs(
            includingResourceValuesForKeys: Array(keys),
            options: [.skipHiddenVolumes]
        ) ?? []

        for url in volumes where !url.path.hasPrefix("/System/Volumes/") {
            let values = try? url.resourceValues(forKeys: keys)
            let isLocal = values?.volumeIsLocal ?? true
            let isRemovable = values?.volumeIsRemovable ?? false
            let kind: EditorLocationKind = isLocal ? .volume : .network
            let image = isLocal
                ? (isRemovable ? "externaldrive.fill" : "internaldrive.fill")
                : "network"
            let title = values?.localizedName
                ?? URL(fileURLWithPath: url.path).lastPathComponent
            let available = values?.volumeAvailableCapacityForImportantUsage.map(UInt64.init)
            let total = values?.volumeTotalCapacity.map { UInt64(max($0, 0)) }
            result.append(
                EditorLocation(
                    title: title.isEmpty ? url.path : title,
                    path: url.path,
                    kind: kind,
                    systemImage: image,
                    storage: EditorStorageSnapshot(
                        availableBytes: available,
                        totalBytes: total
                    )
                )
            )
        }
        return result
    }

    func loadEntries(in directory: String) async throws -> [EditorNavigatorEntry] {
        let canonicalDirectory = EditorPath.canonical(directory)
        let keys: Set<URLResourceKey> = [
            .isDirectoryKey,
            .fileSizeKey,
            .contentModificationDateKey,
            .localizedTypeDescriptionKey,
        ]
        let urls = try fileManager.contentsOfDirectory(
            at: URL(fileURLWithPath: canonicalDirectory, isDirectory: true),
            includingPropertiesForKeys: Array(keys),
            options: [.skipsHiddenFiles]
        )
        return urls.map { url in
            let values = try? url.resourceValues(forKeys: keys)
            let isDirectory = values?.isDirectory ?? false
            let kind = values?.localizedTypeDescription
                ?? (isDirectory ? "文件夹" : url.pathExtension.uppercased())
            return EditorNavigatorEntry(
                path: url.path,
                name: fileManager.displayName(atPath: url.path),
                isDirectory: isDirectory,
                kindLabel: kind,
                size: UInt64(max(values?.fileSize ?? 0, 0)),
                modifiedAt: values?.contentModificationDate
            )
        }
    }
}

@MainActor
final class EditorNavigatorModel: ObservableObject {
    @Published private(set) var context: EditorNavigatorContext
    @Published private(set) var entries: [EditorNavigatorEntry] = []
    @Published private(set) var treeRows: [EditorNavigatorTreeRow] = []
    @Published private(set) var vcsSummary = EditorVcsSummary()
    @Published private(set) var isLoading = false
    @Published private(set) var lastError: String?
    @Published private(set) var focusRequest = EditorNavigatorFocusRequest(
        target: .search,
        token: 0
    )
    @Published var searchText = ""
    @Published var locationDraft: String
    @Published var selectedEntryID: String?

    var onOpenEntry: ((EditorNavigatorEntry) -> Void)?
    var onOpenDirectory: ((EditorNavigatorEntry) -> Void)?
    var onOpenLocation: ((EditorLocation) -> Void)?
    var onContextChanged: ((EditorNavigatorContext) -> Void)?
    var onRouteRequested: ((EditorWindowRouteRequest) -> Void)?

    private let dataSource: any EditorNavigatorDataSource
    private var focusToken: UInt64 = 0
    private var reloadGeneration = UUID()
    private var reloadTask: Task<Void, Never>?
    private var hasLoadedInitialData = false
    private var treeChildren: [String: [EditorNavigatorEntry]] = [:]
    private var reportedVcsSummary: EditorVcsSummary?
    private var expandedTreeDirectories: Set<String> = []
    private var loadingTreeDirectories: Set<String> = []
    private var treeLoadTasks: [String: Task<Void, Never>] = [:]

    init(
        context: EditorNavigatorContext,
        dataSource: any EditorNavigatorDataSource
    ) {
        self.context = context
        self.dataSource = dataSource
        locationDraft = context.displayPath
        selectedEntryID = context.activeFile?.id
    }

    deinit {
        reloadTask?.cancel()
        for task in treeLoadTasks.values {
            task.cancel()
        }
    }

    var usesDirectoryTree: Bool {
        context.tool == .document || context.tool == .mindmap
    }

    /// The Mindmap navigator renders its workspace folder as the root tree
    /// node so files and nested folders are visibly indented beneath it.
    var treeIncludesRootDirectory: Bool {
        context.tool == .mindmap
    }

    var activeEntry: EditorNavigatorEntry? {
        guard let activeFile = context.activeFile else { return nil }
        let activePath = EditorPath.canonical(activeFile.path)
        if usesDirectoryTree {
            for children in treeChildren.values {
                if let entry = children.first(where: {
                    EditorPath.canonical($0.path) == activePath
                }) {
                    return entry
                }
            }
        }
        return entries.first {
            EditorPath.canonical($0.path) == activePath
        } ?? activeFile
    }

    var filteredTreeRows: [EditorNavigatorTreeRow] {
        guard usesDirectoryTree else { return [] }
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
            .folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
        guard !query.isEmpty else { return treeRows }

        let matches = treeRows.filter { row in
            let searchable = "\(row.entry.name) \(row.entry.path) \(row.entry.kindLabel)"
                .folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            return searchable.contains(query)
        }
        let matchingPaths = Set(matches.map(\.entry.path))
        var ancestorPaths = matchingPaths.reduce(into: Set<String>()) { paths, path in
            var current = URL(fileURLWithPath: path).deletingLastPathComponent().path
            while current.hasPrefix(context.workingDirectory), current != context.workingDirectory {
                paths.insert(current)
                let parent = URL(fileURLWithPath: current).deletingLastPathComponent().path
                if parent == current { break }
                current = parent
            }
        }
        if treeIncludesRootDirectory {
            ancestorPaths.insert(EditorPath.canonical(context.workingDirectory))
        }
        return treeRows.filter {
            matchingPaths.contains($0.entry.path) || ancestorPaths.contains($0.entry.path)
        }
    }

    var filteredEntries: [EditorNavigatorEntry] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
            .folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
        let filtered = query.isEmpty
            ? entries
            : entries.filter { entry in
                let searchable = "\(entry.name) \(entry.path) \(entry.kindLabel)"
                    .folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
                return searchable.contains(query)
            }
        return filtered.sorted { left, right in
            if left.isDirectory != right.isDirectory {
                return left.isDirectory
            }
            return left.name.localizedStandardCompare(right.name) == .orderedAscending
        }
    }

    var locationSections: (standard: [EditorLocation], volumes: [EditorLocation]) {
        (
            context.locations.filter { !$0.isVolume },
            context.locations.filter(\.isVolume)
        )
    }

    var statusText: String {
        if let lastError { return lastError }
        if isLoading { return "正在读取当前目录…" }
        if usesDirectoryTree {
            let rows = filteredTreeRows
            let includesRoot = treeIncludesRootDirectory
                && rows.first?.entry.path == EditorPath.canonical(context.workingDirectory)
            let itemCount = max(0, rows.count - (includesRoot ? 1 : 0))
            return "\(itemCount) 项"
        }
        return "\(filteredEntries.count) 项"
    }

    func reloadIfNeeded() {
        guard !hasLoadedInitialData else { return }
        hasLoadedInitialData = true
        _ = reload(loadLocations: true)
    }

    @discardableResult
    func reload(loadLocations: Bool = true) -> Task<Void, Never> {
        reloadTask?.cancel()
        let generation = UUID()
        reloadGeneration = generation
        let requestedDirectory = context.workingDirectory
        isLoading = true
        lastError = nil

        let task = Task { [weak self] in
            guard let self else { return }
            if loadLocations {
                let locations = await self.dataSource.loadLocations()
                guard !Task.isCancelled,
                      self.reloadGeneration == generation,
                      self.context.workingDirectory == requestedDirectory else {
                    return
                }
                self.context.locations = locations
                self.onContextChanged?(self.context)
            }

            if self.usesDirectoryTree {
                do {
                    try await self.reloadDirectoryTree(
                        root: requestedDirectory,
                        generation: generation
                    )
                } catch {
                    guard !Task.isCancelled, self.reloadGeneration == generation else { return }
                    self.isLoading = false
                    self.lastError = "无法读取项目目录：\(error.localizedDescription)"
                }
                return
            }

            do {
                let loaded = try await self.dataSource.loadEntries(in: requestedDirectory)
                guard !Task.isCancelled,
                      self.reloadGeneration == generation,
                      self.context.workingDirectory == requestedDirectory else {
                    return
                }
                self.entries = loaded
                self.syncSelectionWithEntries()
                self.isLoading = false
                self.lastError = nil
            } catch {
                guard !Task.isCancelled, self.reloadGeneration == generation else { return }
                self.isLoading = false
                self.lastError = "无法读取目录：\(error.localizedDescription)"
            }
        }
        reloadTask = task
        return task
    }

    func toggleTreeDirectory(_ entry: EditorNavigatorEntry) {
        guard usesDirectoryTree, entry.isDirectory else { return }
        selectedEntryID = entry.id
        if expandedTreeDirectories.contains(entry.path) {
            expandedTreeDirectories.remove(entry.path)
            rebuildTreeRows()
            return
        }

        expandedTreeDirectories.insert(entry.path)
        rebuildTreeRows()
        guard treeChildren[entry.path] == nil else { return }
        loadTreeDirectory(entry.path, generation: reloadGeneration)
    }

    private func reloadDirectoryTree(root: String, generation: UUID) async throws {
        for task in treeLoadTasks.values {
            task.cancel()
        }
        treeLoadTasks.removeAll()
        treeChildren.removeAll(keepingCapacity: true)
        reportedVcsSummary = nil
        loadingTreeDirectories.removeAll(keepingCapacity: true)
        let retainedExpanded = expandedTreeDirectories.filter {
            $0 == root || $0.hasPrefix(root + "/")
        }
        expandedTreeDirectories = Set([root]).union(retainedExpanded)

        let rootEntries = sortedEntries(try await dataSource.loadEntries(in: root))
        guard !Task.isCancelled, reloadGeneration == generation else { return }
        treeChildren[root] = rootEntries
        entries = rootEntries
        reportedVcsSummary = await dataSource.loadVcsSummary(in: root)
        guard !Task.isCancelled, reloadGeneration == generation else { return }

        let activeParent = context.activeFile.map {
            URL(fileURLWithPath: $0.path).deletingLastPathComponent().path
        }
        let activeExpansionPaths = activeParent.map {
            treeExpansionPaths(from: root, through: $0)
        } ?? []
        let expansionPaths = Array(
            Set(activeExpansionPaths).union(retainedExpanded)
        ).sorted {
            $0.split(separator: "/").count < $1.split(separator: "/").count
        }

        for directory in expansionPaths {
            guard !Task.isCancelled, reloadGeneration == generation else { return }
            expandedTreeDirectories.insert(directory)
            guard treeChildren[directory] == nil else { continue }
            if let loaded = try? await dataSource.loadEntries(in: directory) {
                treeChildren[directory] = sortedEntries(loaded)
            }
        }

        guard !Task.isCancelled, reloadGeneration == generation else { return }
        syncSelectionWithEntries()
        rebuildTreeRows()
        isLoading = false
        lastError = nil
    }

    private func loadTreeDirectory(_ path: String, generation: UUID) {
        guard treeLoadTasks[path] == nil,
              loadingTreeDirectories.insert(path).inserted else {
            return
        }
        rebuildTreeRows()
        let dataSource = self.dataSource
        let task = Task { [weak self] in
            defer { self?.treeLoadTasks.removeValue(forKey: path) }
            let loaded = try? await dataSource.loadEntries(in: path)
            guard let self, !Task.isCancelled, self.reloadGeneration == generation else {
                return
            }
            self.loadingTreeDirectories.remove(path)
            if let loaded {
                self.treeChildren[path] = self.sortedEntries(loaded)
                self.syncSelectionWithEntries()
            } else {
                self.lastError = "无法读取目录：\(path)"
            }
            self.rebuildTreeRows()
        }
        treeLoadTasks[path] = task
    }

    private func treeExpansionPaths(from root: String, through directory: String) -> [String] {
        let canonicalRoot = EditorPath.canonical(root)
        let canonicalDirectory = EditorPath.canonical(directory)
        guard canonicalDirectory == canonicalRoot
                || canonicalDirectory.hasPrefix(canonicalRoot + "/") else {
            return []
        }

        var paths: [String] = []
        var current = canonicalDirectory
        while current != canonicalRoot {
            paths.append(current)
            let parent = URL(fileURLWithPath: current).deletingLastPathComponent().path
            if parent == current { break }
            current = parent
        }
        return paths.reversed()
    }

    private func sortedEntries(_ values: [EditorNavigatorEntry]) -> [EditorNavigatorEntry] {
        values.sorted { left, right in
            if left.isDirectory != right.isDirectory {
                return left.isDirectory
            }
            return left.name.localizedStandardCompare(right.name) == .orderedAscending
        }
    }

    private func applyReportedVcsStatuses() {
        guard let reportedVcsSummary else { return }
        for directory in Array(treeChildren.keys) {
            guard var entries = treeChildren[directory] else { continue }
            for index in entries.indices where !entries[index].isDirectory {
                entries[index].vcsStatus = reportedVcsSummary.statusByPath[entries[index].id]
            }
            treeChildren[directory] = entries
        }
    }

    private func rebuildTreeRows() {
        guard usesDirectoryTree else {
            treeRows = []
            vcsSummary = EditorVcsSummary()
            return
        }

        applyReportedVcsStatuses()
        var rows: [EditorNavigatorTreeRow] = []
        var seen: [String: EditorNavigatorEntry] = [:]
        var visitedDirectories: Set<String> = []

        func appendChildren(of directory: String, depth: Int) {
            guard visitedDirectories.insert(directory).inserted else { return }
            for entry in sortedEntries(treeChildren[directory] ?? []) {
                seen[entry.path] = entry
                let expanded = entry.isDirectory
                    && expandedTreeDirectories.contains(entry.path)
                rows.append(
                    EditorNavigatorTreeRow(
                        entry: entry,
                        depth: depth,
                        isExpanded: expanded,
                        isLoading: loadingTreeDirectories.contains(entry.path),
                        childCount: entry.isDirectory
                            ? treeChildren[entry.path]?.count
                            : nil
                    )
                )
                if expanded {
                    appendChildren(of: entry.path, depth: depth + 1)
                }
            }
        }

        let root = context.workingDirectory
        let rootExpanded = expandedTreeDirectories.contains(root)
        if treeIncludesRootDirectory {
            let rootEntry = EditorNavigatorEntry(
                path: root,
                name: context.folderName,
                isDirectory: true,
                kindLabel: "文件夹"
            )
            rows.append(
                EditorNavigatorTreeRow(
                    entry: rootEntry,
                    depth: 0,
                    isExpanded: rootExpanded,
                    isLoading: loadingTreeDirectories.contains(root),
                    childCount: treeChildren[root]?.count
                )
            )
        }
        if !treeIncludesRootDirectory || rootExpanded {
            appendChildren(of: root, depth: treeIncludesRootDirectory ? 1 : 0)
        }
        treeRows = rows
        vcsSummary = reportedVcsSummary ?? EditorVcsSummary(entries: Array(seen.values))
    }

    @discardableResult
    func refresh() -> Task<Void, Never> {
        reload(loadLocations: false)
    }

    func update(context newContext: EditorNavigatorContext, reloadEntries: Bool = true) {
        let directoryChanged = EditorPath.canonical(newContext.workingDirectory)
            != EditorPath.canonical(context.workingDirectory)
        context = newContext
        locationDraft = newContext.displayPath
        selectedEntryID = newContext.activeFile?.id
        if directoryChanged || reloadEntries {
            _ = reload(loadLocations: false)
        } else {
            syncSelectionWithEntries()
        }
    }

    func focus(_ target: EditorNavigatorFocusTarget) {
        focusToken &+= 1
        focusRequest = EditorNavigatorFocusRequest(target: target, token: focusToken)
    }

    func locate(_ target: EditorNavigatorLocateTarget, notifyHost: Bool = true) {
        let resolvedDirectory: String
        let resolvedFile: EditorNavigatorEntry?

        switch target {
        case .directory(let directory):
            resolvedDirectory = EditorPath.canonical(
                directory,
                relativeTo: context.workingDirectory
            )
            resolvedFile = nil
        case .file(let filePath):
            let canonicalFile = EditorPath.canonical(
                filePath,
                relativeTo: context.workingDirectory
            )
            let parent = URL(fileURLWithPath: canonicalFile).deletingLastPathComponent().path
            resolvedDirectory = parent
            resolvedFile = EditorNavigatorEntry(
                path: canonicalFile,
                isDirectory: false
            )
        }

        guard !resolvedDirectory.isEmpty else {
            lastError = "路径无效。"
            return
        }

        context.setLocation(resolvedDirectory, activeFile: resolvedFile)
        locationDraft = context.displayPath
        searchText = ""
        selectedEntryID = resolvedFile?.id
        if notifyHost {
            onContextChanged?(context)
        }
        _ = reload(loadLocations: false)
    }

    func submitLocation() {
        let resolved = EditorPath.canonical(
            locationDraft,
            relativeTo: context.workingDirectory
        )
        guard !resolved.isEmpty else {
            lastError = "路径无效。"
            return
        }

        let values = try? URL(fileURLWithPath: resolved)
            .resourceValues(forKeys: [.isDirectoryKey])
        if values?.isDirectory == false {
            locate(.file(resolved))
        } else {
            locate(.directory(resolved))
        }
    }

    func activate(_ location: EditorLocation) {
        locate(.directory(location.path))
        onOpenLocation?(location)
    }

    func activate(_ entry: EditorNavigatorEntry) {
        selectedEntryID = entry.id
        if entry.isDirectory {
            locate(.directory(entry.path))
            onOpenDirectory?(entry)
            return
        }

        context.setActiveFile(entry)
        onContextChanged?(context)
        onOpenEntry?(entry)
    }

    func activateSelectedEntry() {
        guard let selectedEntryID,
              let entry = entries.first(where: { $0.id == selectedEntryID }) else {
            return
        }
        activate(entry)
    }

    func locateActiveFile() {
        guard let activeEntry else { return }
        searchText = ""
        selectedEntryID = activeEntry.id
        focus(.activeFile)
    }

    func requestRoute(for entry: EditorNavigatorEntry? = nil) {
        let route: EditorWindowRoute
        if let entry {
            if entry.isDirectory {
                route = EditorWindowRoute.resolved(
                    tool: context.tool,
                    workingDirectory: entry.path
                )
            } else {
                route = EditorWindowRoute(
                    tool: context.tool,
                    instanceKey: .path(entry.path),
                    contextPath: entry.path
                )
            }
        } else {
            route = EditorWindowRoute.resolved(
                tool: context.tool,
                workingDirectory: context.workingDirectory,
                activeFile: context.activeFile
            )
        }
        onRouteRequested?(EditorWindowRouteRequest(route: route))
    }

    private func syncSelectionWithEntries() {
        if let activeFile = context.activeFile {
            let activePath = EditorPath.canonical(activeFile.path)
            let containsActive = usesDirectoryTree
                ? treeChildren.values.contains(where: { children in
                    children.contains { EditorPath.canonical($0.path) == activePath }
                })
                : entries.contains { EditorPath.canonical($0.path) == activePath }
            if containsActive {
                selectedEntryID = activeFile.id
                return
            }
        }

        if let selectedEntryID {
            let containsSelection = usesDirectoryTree
                ? treeChildren.values.contains(where: { children in
                    children.contains { $0.id == selectedEntryID }
                })
                : entries.contains { $0.id == selectedEntryID }
            if containsSelection {
                return
            }
        }
        selectedEntryID = nil
    }
}
