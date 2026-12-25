import AppKit
import Combine
import Foundation

struct BrowserEntry: Identifiable, Hashable {
    let path: String
    let name: String
    let isDirectory: Bool
    let kindLabel: String
    let size: UInt64
    let modifiedUnixMs: Int64?
    let gitStatus: String?
    let svnStatus: String?

    var id: String { path }

    init(dto: DirectoryEntryDto) {
        path = dto.path
        name = dto.name
        isDirectory = dto.isDirectory
        kindLabel = dto.kindLabel
        size = dto.size
        modifiedUnixMs = dto.modifiedUnixMs
        gitStatus = dto.gitStatus
        svnStatus = dto.svnStatus
    }

    init(contentMatch: BrowserContentFileMatch) {
        path = contentMatch.path
        name = contentMatch.name
        isDirectory = false
        kindLabel = contentMatch.kindLabel
        size = contentMatch.size
        modifiedUnixMs = contentMatch.modifiedUnixMs
        gitStatus = nil
        svnStatus = nil
    }
}

enum BrowserColumnSortKey: String, CaseIterable, Identifiable, Codable {
    case name
    case modified
    case kind
    case size

    var id: String { rawValue }

    var title: String {
        switch self {
        case .name: return "名称"
        case .modified: return "修改日期"
        case .kind: return "类型"
        case .size: return "大小"
        }
    }

    var defaultAscending: Bool {
        switch self {
        case .name, .kind: return true
        case .modified, .size: return false
        }
    }
}

enum BrowserColumnFilter: String, CaseIterable, Identifiable {
    case all
    case folders
    case files
    case media
    case documents

    var id: String { rawValue }

    var title: String {
        switch self {
        case .all: return "全部项目"
        case .folders: return "仅文件夹"
        case .files: return "仅文件"
        case .media: return "媒体文件"
        case .documents: return "文档文件"
        }
    }

    func matches(_ entry: BrowserEntry) -> Bool {
        switch self {
        case .all:
            return true
        case .folders:
            return entry.isDirectory
        case .files:
            return !entry.isDirectory
        case .media:
            return !entry.isDirectory && BrowserFileKind.mediaExtensions.contains(entry.fileExtension)
        case .documents:
            return !entry.isDirectory && BrowserFileKind.documentExtensions.contains(entry.fileExtension)
        }
    }
}

enum BrowserColumnGroup: String, CaseIterable, Identifiable, Codable {
    case none
    case kind
    case extensionName
    case modified

    var id: String { rawValue }

    var title: String {
        switch self {
        case .none: return "不分组"
        case .kind: return "按类型"
        case .extensionName: return "按扩展名"
        case .modified: return "按修改日期"
        }
    }
}

enum BrowserColumnRow: Identifiable {
    case group(title: String, count: Int, isCollapsed: Bool)
    case entry(BrowserEntry)

    var id: String {
        switch self {
        case .group(let title, _, _): return "group:\(title)"
        case .entry(let entry): return "entry:\(entry.path)"
        }
    }
}

struct StoredColumnViewRule: Codable, Equatable {
    var sortKey: BrowserColumnSortKey
    var sortAscending: Bool
    var group: BrowserColumnGroup
    var collapsedGroups: Set<String>

    static let `default` = StoredColumnViewRule(
        sortKey: .name,
        sortAscending: true,
        group: .none,
        collapsedGroups: []
    )

    var withoutCollapsedGroups: StoredColumnViewRule {
        var rule = self
        rule.collapsedGroups = []
        return rule
    }
}

struct StoredColumnViewRules: Codable, Equatable {
    var defaultRule: StoredColumnViewRule
    var rules: [String: StoredColumnViewRule]

    static let `default` = StoredColumnViewRules(
        defaultRule: .default,
        rules: [:]
    )
}

enum BrowserSelectionMode: Equatable {
    case replace
    case toggle
    case range

    init(modifiers: NSEvent.ModifierFlags) {
        if modifiers.contains(.shift) {
            self = .range
        } else if modifiers.contains(.command) {
            self = .toggle
        } else {
            self = .replace
        }
    }
}

private enum BrowserFileKind {
    static let mediaExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico",
        "mp3", "wav", "flac", "aac", "ogg",
        "mp4", "mkv", "mov", "avi", "webm"
    ]

    static let documentExtensions: Set<String> = [
        "txt", "md", "log", "ini", "toml", "yaml", "yml", "json",
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx"
    ]
}

extension BrowserEntry {
    fileprivate var fileExtension: String {
        URL(fileURLWithPath: path).pathExtension.lowercased()
    }
}

struct BrowserColumn: Identifiable {
    let path: String
    var directoryEntries: [BrowserEntry]
    var searchEntries: [BrowserEntry]?
    var entries: [BrowserEntry]
    var isLoading: Bool
    var isLoadingMore: Bool
    var loadError: String?
    var skipped: UInt64
    var totalEntries: UInt64
    var gitAvailable: Bool
    var svnAvailable: Bool
    var selectedPath: String?
    var selectedPaths: Set<String>
    var selectionAnchorPath: String?
    var sortKey: BrowserColumnSortKey
    var sortAscending: Bool
    var filter: BrowserColumnFilter
    var group: BrowserColumnGroup
    var collapsedGroups: Set<String>
    var searchQuery: String?
    var searchTruncated: Bool
    var searchResultsAreFinal: Bool

    init(
        path: String,
        entries: [BrowserEntry],
        skipped: UInt64,
        gitAvailable: Bool,
        svnAvailable: Bool,
        selectedPath: String? = nil,
        isLoading: Bool = false,
        loadError: String? = nil,
        rule: StoredColumnViewRule = .default,
        totalEntries: UInt64? = nil
    ) {
        self.path = path
        self.directoryEntries = entries
        self.searchEntries = nil
        self.entries = []
        self.isLoading = isLoading
        self.isLoadingMore = false
        self.loadError = loadError
        self.skipped = skipped
        self.totalEntries = totalEntries ?? UInt64(entries.count)
        self.gitAvailable = gitAvailable
        self.svnAvailable = svnAvailable
        self.selectedPath = selectedPath
        self.selectedPaths = selectedPath.map { [$0] } ?? []
        self.selectionAnchorPath = selectedPath
        self.sortKey = rule.sortKey
        self.sortAscending = rule.sortAscending
        self.filter = .all
        self.group = rule.group
        self.collapsedGroups = rule.collapsedGroups
        self.searchQuery = nil
        self.searchTruncated = false
        self.searchResultsAreFinal = false
        refreshView()
    }

    var id: String { path }
    var title: String {
        let name = FileManager.default.displayName(atPath: path)
        return name.isEmpty ? path : name
    }

    var isDefaultView: Bool {
        sortKey == .name && sortAscending && filter == .all && group == .none
    }

    var emptyLabel: String {
        if isLoading {
            return "正在加载…"
        }
        if searchQuery != nil {
            return "无搜索结果"
        }
        if filter != .all {
            return "筛选后无项目"
        }
        return "文件夹为空"
    }

    var displayRows: [BrowserColumnRow] {
        guard group != .none else {
            return entries.map(BrowserColumnRow.entry)
        }

        let now = Date()
        var grouped: [String: (rank: Int, entries: [BrowserEntry])] = [:]
        for entry in entries {
            let key = groupKey(for: entry, now: now)
            var group = grouped[key.label] ?? (rank: key.rank, entries: [])
            group.entries.append(entry)
            grouped[key.label] = group
        }

        return grouped
            .sorted { left, right in
                if left.value.rank != right.value.rank {
                    return left.value.rank < right.value.rank
                }
                return left.key.localizedStandardCompare(right.key) == .orderedAscending
            }
            .flatMap { label, group in
                let isCollapsed = collapsedGroups.contains(label)
                var rows = [
                    BrowserColumnRow.group(
                        title: label,
                        count: group.entries.count,
                        isCollapsed: isCollapsed
                    )
                ]
                if !isCollapsed {
                    rows.append(contentsOf: group.entries.map(BrowserColumnRow.entry))
                }
                return rows
            }
    }

    var storedRule: StoredColumnViewRule {
        StoredColumnViewRule(
            sortKey: sortKey,
            sortAscending: sortAscending,
            group: group,
            collapsedGroups: collapsedGroups
        )
    }

    mutating func toggleSortOrder() {
        sortAscending.toggle()
        refreshView()
    }

    mutating func setSortKey(_ key: BrowserColumnSortKey) {
        if sortKey != key {
            sortAscending = key.defaultAscending
        }
        sortKey = key
        refreshView()
    }

    mutating func toggleSort(key: BrowserColumnSortKey) {
        if sortKey == key {
            sortAscending.toggle()
        } else {
            sortKey = key
            sortAscending = key.defaultAscending
        }
        refreshView()
    }

    mutating func setFilter(_ value: BrowserColumnFilter) {
        filter = value
        refreshView()
    }

    mutating func setGroup(_ value: BrowserColumnGroup) {
        if group != value {
            collapsedGroups.removeAll()
        }
        group = value
    }

    mutating func toggleGroupCollapse(_ title: String) {
        if collapsedGroups.contains(title) {
            collapsedGroups.remove(title)
        } else {
            collapsedGroups.insert(title)
            pruneSelectionToVisibleRows()
        }
    }

    mutating func resetView() {
        sortKey = .name
        sortAscending = true
        filter = .all
        group = .none
        collapsedGroups.removeAll()
        refreshView()
    }

    private mutating func pruneSelectionToVisibleRows() {
        let visiblePaths = Set(displayRows.compactMap { row -> String? in
            guard case .entry(let entry) = row else { return nil }
            return entry.path
        })
        selectedPaths.formIntersection(visiblePaths)
        if let selectedPath, !visiblePaths.contains(selectedPath) {
            self.selectedPath = nil
        }
        if let selectionAnchorPath, !visiblePaths.contains(selectionAnchorPath) {
            self.selectionAnchorPath = nil
        }
        if selectedPath == nil {
            selectedPath = selectedPaths.first
        }
    }

    mutating func setSearchResults(query: String, entries: [BrowserEntry], truncated: Bool) {
        searchEntries = entries
        searchQuery = query
        searchTruncated = truncated
        searchResultsAreFinal = true
        refreshView()
    }

    mutating func setSearchPreview(query: String, entries: [BrowserEntry]) {
        searchEntries = entries.sorted { entryComesBefore($0, $1) }
        searchQuery = query
        searchTruncated = false
        searchResultsAreFinal = false
        refreshView()
    }

    mutating func clearSearchResults() {
        searchEntries = nil
        searchQuery = nil
        searchTruncated = false
        searchResultsAreFinal = false
        refreshView()
    }

    mutating func appendListing(
        entries: [BrowserEntry],
        skipped: UInt64,
        gitAvailable: Bool,
        svnAvailable: Bool,
        totalEntries: UInt64
    ) {
        var seen = Set(directoryEntries.map(\.path))
        directoryEntries.append(contentsOf: entries.filter {
            seen.insert($0.path).inserted
        })
        isLoadingMore = false
        loadError = nil
        self.skipped = skipped
        self.gitAvailable = gitAvailable
        self.svnAvailable = svnAvailable
        self.totalEntries = totalEntries
        refreshView()
    }

    mutating func updateListing(
        entries: [BrowserEntry],
        skipped: UInt64,
        gitAvailable: Bool,
        svnAvailable: Bool,
        totalEntries: UInt64? = nil
    ) {
        directoryEntries = entries
        isLoading = false
        isLoadingMore = false
        loadError = nil
        self.skipped = skipped
        self.totalEntries = totalEntries ?? UInt64(entries.count)
        self.gitAvailable = gitAvailable
        self.svnAvailable = svnAvailable
        refreshView()
    }

    mutating func select(path: String, mode: BrowserSelectionMode) {
        switch mode {
        case .replace:
            selectedPaths = [path]
            selectedPath = path
            selectionAnchorPath = path
        case .toggle:
            if selectedPaths.contains(path) {
                selectedPaths.remove(path)
                selectedPath = selectedPaths.min()
            } else {
                selectedPaths.insert(path)
                selectedPath = path
            }
            selectionAnchorPath = path
        case .range:
            let paths = displayRows.compactMap { row -> String? in
                guard case .entry(let entry) = row else { return nil }
                return entry.path
            }
            let anchor = selectionAnchorPath.flatMap { paths.firstIndex(of: $0) }
                ?? selectedPath.flatMap { paths.firstIndex(of: $0) }
            guard let anchor, let target = paths.firstIndex(of: path) else {
                selectedPaths = [path]
                selectedPath = path
                selectionAnchorPath = path
                return
            }
            let range = anchor <= target ? anchor...target : target...anchor
            selectedPaths = Set(paths[range])
            selectedPath = path
            selectionAnchorPath = paths[anchor]
        }
    }

    mutating func selectAll() {
        selectedPaths = Set(entries.map(\.path))
        selectedPath = entries.first?.path
        selectionAnchorPath = entries.first?.path
    }

    private var sourceEntries: [BrowserEntry] {
        searchEntries ?? directoryEntries
    }

    private mutating func refreshView() {
        let source = sourceEntries
        let filtered = filter == .all ? source : source.filter { filter.matches($0) }
        if searchEntries == nil {
            // Directory listings arrive from Core in ascending name order. Avoid
            // re-sorting the entire directory for the default view.
            entries = sortKey == .name && sortAscending
                ? filtered
                : filtered.sorted { entryComesBefore($0, $1) }
        } else {
            entries = filtered
        }

        guard selectedPath != nil
                || !selectedPaths.isEmpty
                || selectionAnchorPath != nil else {
            return
        }

        if let selectedPath,
           !entries.contains(where: { $0.path == selectedPath }) {
            self.selectedPath = nil
        }
        let visiblePaths = Set(entries.lazy.map(\.path))
        selectedPaths.formIntersection(visiblePaths)
        if let selectionAnchorPath, !visiblePaths.contains(selectionAnchorPath) {
            self.selectionAnchorPath = nil
        }
        if self.selectedPath == nil {
            self.selectedPath = selectedPaths.min()
        }
    }

    private func entryComesBefore(_ left: BrowserEntry, _ right: BrowserEntry) -> Bool {
        if left.isDirectory != right.isDirectory {
            return left.isDirectory
        }

        let comparison: ComparisonResult
        switch sortKey {
        case .name:
            comparison = comparedNames(left, right)
        case .modified:
            switch (left.modifiedUnixMs, right.modifiedUnixMs) {
            case (nil, nil):
                return comparedNames(left, right) == .orderedAscending
            case (nil, _):
                return false
            case (_, nil):
                return true
            case (let leftValue?, let rightValue?):
                if leftValue == rightValue {
                    comparison = comparedNames(left, right)
                } else {
                    comparison = leftValue < rightValue ? .orderedAscending : .orderedDescending
                }
            }
        case .kind:
            comparison = left.kindLabel.localizedStandardCompare(right.kindLabel)
        case .size:
            if left.size == right.size {
                comparison = comparedNames(left, right)
            } else {
                comparison = left.size < right.size ? .orderedAscending : .orderedDescending
            }
        }

        if comparison == .orderedSame {
            return false
        }
        return sortAscending
            ? comparison == .orderedAscending
            : comparison == .orderedDescending
    }

    private func comparedNames(_ left: BrowserEntry, _ right: BrowserEntry) -> ComparisonResult {
        let comparison = left.name.localizedStandardCompare(right.name)
        return comparison == .orderedSame
            ? left.path.localizedStandardCompare(right.path)
            : comparison
    }

    private func groupKey(
        for entry: BrowserEntry,
        now: Date
    ) -> (rank: Int, label: String) {
        switch group {
        case .none:
            return (0, "")
        case .kind:
            return entry.isDirectory ? (0, "文件夹") : (1, "文件")
        case .extensionName:
            if entry.isDirectory {
                return (0, "文件夹")
            }
            if entry.fileExtension.isEmpty {
                return (2, "无扩展名")
            }
            return (1, entry.fileExtension.uppercased())
        case .modified:
            guard let modifiedUnixMs = entry.modifiedUnixMs else {
                return (4, "未知日期")
            }
            let modified = Date(timeIntervalSince1970: TimeInterval(modifiedUnixMs) / 1_000)
            let age = max(0, now.timeIntervalSince(modified))
            if age < 24 * 60 * 60 {
                return (0, "今天")
            }
            if age < 7 * 24 * 60 * 60 {
                return (1, "最近 7 天")
            }
            if age < 30 * 24 * 60 * 60 {
                return (2, "最近 30 天")
            }
            return (3, "更早")
        }
    }
}

struct BrowserTabSnapshot {
    let columns: [BrowserColumn]
    let address: String
    let lastOperatedColumnPath: String?
}

struct BrowserTab: Identifiable {
    let id: UUID
    var columns: [BrowserColumn]
    var address: String
    var lastOperatedColumnPath: String?
    var backStack: [BrowserTabSnapshot] = []
    var forwardStack: [BrowserTabSnapshot] = []

    var currentPath: String { columns.last?.path ?? address }
    var isInitialWorkspaceLoading: Bool {
        KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(
            columnLoadingStates: columns.map(\.isLoading)
        )
    }
    var snapshot: BrowserTabSnapshot {
        BrowserTabSnapshot(
            columns: columns,
            address: address,
            lastOperatedColumnPath: lastOperatedColumnPath
        )
    }
    var title: String {
        let name = FileManager.default.displayName(atPath: currentPath)
        return name.isEmpty ? currentPath : name
    }
}

struct BrowserGlobalSearchState {
    let roots: [String]
    let query: String
    let entries: [BrowserEntry]
    let groups: [BrowserGlobalSearchGroup]
    let truncated: Bool
    let partial: Bool

    init(dto: GlobalSearchResultDto) {
        roots = dto.roots
        query = dto.query
        entries = dto.entries.map(BrowserEntry.init(dto:))
        groups = Self.group(entries)
        truncated = dto.truncated
        partial = dto.partial
    }

    private static func group(_ entries: [BrowserEntry]) -> [BrowserGlobalSearchGroup] {
        var groups: [BrowserGlobalSearchGroup] = []
        var indexes: [String: Int] = [:]
        for entry in entries {
            let key = "\(entry.isDirectory ? "dir" : "file"):\(entry.name.lowercased())"
            if let index = indexes[key] {
                groups[index].entries.append(entry)
            } else {
                indexes[key] = groups.count
                groups.append(BrowserGlobalSearchGroup(
                    key: key,
                    name: entry.name,
                    entries: [entry]
                ))
            }
        }
        return groups
    }
}

struct BrowserGlobalSearchGroup: Identifiable {
    let key: String
    let name: String
    var entries: [BrowserEntry]

    var id: String { key }
}

enum GlobalSearchMode: String, CaseIterable, Identifiable {
    case name
    case content

    var id: String { rawValue }

    var title: String {
        switch self {
        case .name: return "名称"
        case .content: return "内容"
        }
    }
}

enum GlobalSearchScope: String, CaseIterable, Identifiable {
    case currentFolder
    case favorites
    case localDisks
    case rootDisk

    var id: String { rawValue }

    var title: String {
        switch self {
        case .currentFolder: return "当前文件夹"
        case .favorites: return "收藏文件夹"
        case .localDisks: return "本地磁盘"
        case .rootDisk:
            let name = FileManager.default.displayName(atPath: "/")
            return name.isEmpty || name == "/" ? "Macintosh HD" : name
        }
    }

    var systemImage: String {
        switch self {
        case .currentFolder: return "folder"
        case .favorites: return "star"
        case .localDisks: return "internaldrive"
        case .rootDisk: return "internaldrive.fill"
        }
    }

    var allowsLiveSearch: Bool {
        self == .currentFolder
    }

    var preparesContentIndexInBackground: Bool {
        self == .currentFolder || self == .favorites
    }
}

struct BrowserContentLineMatch: Identifiable {
    let lineNumber: UInt64
    let columnStart: UInt64?
    let columnEnd: UInt64?
    let text: String

    var id: String { "\(lineNumber):\(columnStart ?? 0):\(text)" }
}

struct BrowserContentFileMatch: Identifiable {
    let path: String
    let root: String
    let relativePath: String
    let name: String
    let kindLabel: String
    let size: UInt64
    let modifiedUnixMs: Int64?
    let score: Double
    let matchCount: UInt64
    let matches: [BrowserContentLineMatch]

    var id: String { path }

    init(dto: ContentFileMatchDto) {
        path = dto.path
        root = dto.root
        relativePath = dto.relativePath
        name = dto.name
        kindLabel = dto.kindLabel
        size = dto.size
        modifiedUnixMs = dto.modifiedUnixMs
        score = dto.score
        matchCount = dto.matchCount
        matches = dto.matches.map { line in
            BrowserContentLineMatch(
                lineNumber: line.lineNumber,
                columnStart: line.columnStart,
                columnEnd: line.columnEnd,
                text: line.text
            )
        }
    }
}

struct BrowserContentSearchState {
    let query: String
    let roots: [String]
    let files: [BrowserContentFileMatch]
    let indexState: String
    let partial: Bool
    let truncated: Bool
    let scannedDocuments: UInt64
    let totalMatches: UInt64
    let durationMs: UInt64

    init(dto: ContentSearchResultDto) {
        query = dto.query
        roots = dto.roots
        files = dto.files.map(BrowserContentFileMatch.init(dto:))
        indexState = dto.indexState
        partial = dto.partial
        truncated = dto.truncated
        scannedDocuments = dto.scannedDocuments
        totalMatches = dto.totalMatches
        durationMs = dto.durationMs
    }
}

struct UpdateDownloadState: Equatable {
    let downloadedBytes: UInt64
    let totalBytes: UInt64

    var fraction: Double? {
        guard totalBytes > 0 else { return nil }
        return min(max(Double(downloadedBytes) / Double(totalBytes), 0), 1)
    }

    var summaryText: String {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let downloaded = formatter.string(fromByteCount: Int64(clamping: downloadedBytes))
        guard totalBytes > 0 else { return downloaded }

        let total = formatter.string(fromByteCount: Int64(clamping: totalBytes))
        guard let fraction else { return "\(downloaded) / \(total)" }
        let percent = Int((fraction * 100).rounded())
        return "\(percent)% · \(downloaded) / \(total)"
    }
}

struct KiteWorkbenchDocumentSession: Identifiable, Equatable {
    let documentID: String
    var path: String
    var providerID: String

    var id: String { documentID }
}

@MainActor
final class KiteModel: ObservableObject {
    private static let sessionSchemaVersion: UInt32 = 2
    private static let columnSearchDebounceNanoseconds: UInt64 = 180_000_000
    private static let maxStoredColumnRules = 512

    let core: KiteCore
    let capability: KiteCapabilityClient
    @Published private(set) var preferences: KiteSettingsSnapshot = .fallback
    private var storedColumnViewRules: StoredColumnViewRules
    private var columnSearchGeneration: UInt64 = 0
    private var globalSearchGeneration: UInt64 = 0
    private var contentSearchGeneration: UInt64 = 0
    private var globalSearchDebounceTask: Task<Void, Never>?
    private var columnSearchDebounceTask: Task<Void, Never>?
    private var columnAutoRefreshGeneration: UInt64 = 0
    private var columnAutoRefreshTask: Task<Void, Never>?
    private var directoryNavigationGeneration: UInt64 = 0
    private var directoryNavigationTask: Task<Void, Never>?
    private var columnRefreshGeneration: UInt64 = 0
    private var columnRefreshTask: Task<Void, Never>?
    private var contentSearchPowerPolicyTask: Task<Void, Never>?
    private var columnKeyMonitor: Any?
    private var lastHoveredColumnPath: String?
    private var gitAutoFetchTask: Task<Void, Never>?
    private var prefetchedDirectoryListings: [String: (listing: DirectoryListingDto, date: Date)] = [:]
    private var prefetchingDirectoryPaths: Set<String> = []
    private var prefetchedDirectoryOrder: [String] = []

    private var loadingMoreColumnPaths: Set<String> = []

    private var tabHydrationTasks: [UUID: Task<Void, Never>] = [:]
    private var tabHydrationGenerations: [UUID: UInt64] = [:]
    private var peripheralStateTask: Task<Void, Never>?
    private lazy var columnDirectoryWatcher = DirectoryWatcher { [weak self] in
        self?.directoryContentsDidChange()
    }

    @Published private(set) var tabs: [BrowserTab] = []
    @Published private(set) var firstContentGeneration: UInt64 = 0
    @Published private(set) var activeWorkbenchTabID = "files"
    @Published private(set) var workbenchDocuments: [KiteWorkbenchDocumentSession] = []
    @Published private(set) var activeWorkbenchDocumentID: String?
    @Published private(set) var favorites: [FavoriteEntryDto] = []
    @Published private(set) var volumes: [VolumeDto] = []
    @Published private(set) var usesInteractiveColumnRendering = false
    @Published private(set) var activeTabID: UUID?
    @Published var errorMessage: String?
    @Published var focusedAddressRequest = 0
    @Published var focusedColumnSearchRequest = 0
    @Published var focusedGlobalSearchRequest = 0
    @Published private(set) var updateInProgress = false
    @Published private(set) var updateStatusMessage: String?
    @Published private(set) var updateDownload: UpdateDownloadState?
    @Published private(set) var updateLatestVersion: String?
    @Published private(set) var updateReleaseNotes: String?
    @Published private(set) var activeUpdateOperationID: String?
    @Published private(set) var updateCancelRequested = false
    @Published private(set) var updateReadyForInstall = false
    @Published private(set) var automaticUpdateCheckInProgress = false
    @Published private(set) var updateRouteUsed: KiteUpdaterRouteStatus?
    private var pendingUpdate: KiteUpdaterCheck?
    private var preparedUpdateArtifactPath: String?
    private var updateAutoCheckTask: Task<Void, Never>?
    private var automaticUpdateDownloadRetryTask: Task<Void, Never>?
    private var automaticUpdateDownloadFailures = 0
    private var automaticUpdateInstallTask: Task<Void, Never>?
    private var automaticIdleUpdateRestartRequested = false
    private var updateInstallHandedOff = false
    private var updateTerminationInstallInProgress = false
    private var manualUpdateInstallRequested = false
    private var windowCloseCancellable: AnyCancellable?
    @Published var activeColumnSearchPath: String?
    @Published var columnSearchText = ""
    @Published var columnSearchSelectionPath: String?
    @Published private(set) var columnSearchLoading = false
    @Published var globalSearchText = ""
    @Published var globalSearchMode: GlobalSearchMode = .name
    @Published var globalSearchScope: GlobalSearchScope = .currentFolder
    @Published var globalSearchKindFilter: SearchKindFilter = .all
    @Published var globalSearchTimeFilter: SearchTimeFilter = .any
    @Published private(set) var globalSearch: BrowserGlobalSearchState?
    @Published private(set) var globalSearchLoading = false
    @Published private(set) var contentSearch: BrowserContentSearchState?
    @Published private(set) var contentSearchLoading = false
    @Published private(set) var gitStatusMessage: String?
    @Published private(set) var gitAutoFetchEnabled: Bool

    init(core: KiteCore = KiteCore()) {
        PerformanceTrace.mark("macos.model_start")
        let capability = KiteCapabilityClient(core: core)
        let preferences = (try? capability.settingsGet()) ?? .fallback
        self.core = core
        self.capability = capability
        self.preferences = preferences
        self.storedColumnViewRules = StoredColumnViewRules(
            defaultRule: preferences.defaultColumnRule.withoutCollapsedGroups,
            rules: preferences.columnRules
        )
        self.gitAutoFetchEnabled = preferences.gitAutoFetch
        PerformanceTrace.mark("macos.preferences_ready")
        restoreOrCreateTabs()
        PerformanceTrace.mark("macos.tabs_ready")
        loadPeripheralStateInBackground()
        updateContentSearchPowerPolicy()
        scheduleGitAutoFetch()
        scheduleAutomaticUpdates()
        windowCloseCancellable = NotificationCenter.default.publisher(
            for: NSWindow.willCloseNotification
        )
        .sink { [weak self] _ in
            Task { @MainActor [weak self] in
                try? await Task.sleep(for: .milliseconds(100))
                self?.scheduleAutomaticUpdateInstallIfReady()
            }
        }
        contentSearchPowerPolicyTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 5_000_000_000)
                guard !Task.isCancelled else { return }
                self?.updateContentSearchPowerPolicy()
            }
        }
        columnKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, self.activeWorkbenchTabID == "files" else { return event }
            return self.handleColumnKeyDown(event) ? nil : event
        }
        PerformanceTrace.mark("macos.model_ready")
    }

    deinit {
        contentSearchPowerPolicyTask?.cancel()
        globalSearchDebounceTask?.cancel()
        directoryNavigationTask?.cancel()
        columnRefreshTask?.cancel()
        gitAutoFetchTask?.cancel()
        updateAutoCheckTask?.cancel()
        automaticUpdateDownloadRetryTask?.cancel()
        automaticUpdateInstallTask?.cancel()
        peripheralStateTask?.cancel()
        for task in tabHydrationTasks.values {
            task.cancel()
        }
        if let columnKeyMonitor {
            NSEvent.removeMonitor(columnKeyMonitor)
        }
    }

    func setGitAutoFetchEnabled(_ enabled: Bool) {
        updatePreferences { $0.gitAutoFetch = enabled }
        gitAutoFetchEnabled = preferences.gitAutoFetch
        scheduleGitAutoFetch()
    }

    func setAutoUpdateEnabled(_ enabled: Bool) {
        updatePreferences { $0.autoUpdate = enabled }
        guard preferences.autoUpdate == enabled else { return }
        if enabled {
            scheduleAutomaticUpdates(immediate: true, forceFirstCheck: true)
            scheduleAutomaticUpdateInstallIfReady()
        } else {
            automaticUpdateDownloadRetryTask?.cancel()
            automaticUpdateDownloadRetryTask = nil
            automaticUpdateDownloadFailures = 0
            automaticUpdateInstallTask?.cancel()
            automaticUpdateInstallTask = nil
            if !automaticUpdateCheckInProgress && !updateInProgress {
                // Let an in-flight download finish; the loop exits as soon as it
                // returns. Cancelling the task here would orphan the Core operation.
                updateAutoCheckTask?.cancel()
                updateAutoCheckTask = nil
            }
        }
    }

    func setUpdateChannel(_ channel: String) {
        let normalized = ["auto", "stable", "preview"].contains(channel) ? channel : "auto"
        updatePreferences { $0.updateChannel = normalized }
        guard preferences.updateChannel == normalized else { return }
        updateRouteUsed = nil
        guard preferences.autoUpdate, Self.automaticUpdatesAllowed else { return }
        scheduleAutomaticUpdates(immediate: true, forceFirstCheck: true)
    }

    func setUpdateDownloadRoute(_ route: String) {
        let normalized = route.trimmingCharacters(in: .whitespacesAndNewlines)
        updatePreferences { $0.downloadRoute = normalized }
        guard preferences.downloadRoute == normalized else { return }
        updateRouteUsed = nil
    }

    func beginCapture() {
        KiteCaptureCoordinator.shared.start(core: core)
    }

    func setRestoreSessionEnabled(_ enabled: Bool) {
        updatePreferences { $0.restoreSession = enabled }
    }

    func setAppearance(_ appearance: KiteAppearance) {
        updatePreferences { $0.appearance = appearance.rawValue }
    }

    func setSidebarVisible(_ visible: Bool) {
        updatePreferences { $0.sidebarVisible = visible }
    }

    func setPreviewVisible(_ visible: Bool) {
        updatePreferences { $0.previewVisible = visible }
    }

    func setColumnDetailsVisible(_ visible: Bool) {
        updatePreferences { $0.columnDetailsVisible = visible }
    }

    func setDateColumnVisible(_ visible: Bool) {
        updatePreferences { $0.dateColumnVisible = visible }
    }

    func setKindColumnVisible(_ visible: Bool) {
        updatePreferences { $0.kindColumnVisible = visible }
    }

    func setSizeColumnVisible(_ visible: Bool) {
        updatePreferences { $0.sizeColumnVisible = visible }
    }

    func setPreferredColumnWidth(_ width: Double) {
        updatePreferences { $0.columnWidth = UInt16(clamping: Int(width.rounded())) }
    }

    func gitBranchFavorites(repositoryRoot: String) -> Set<String> {
        preferences.branchFavorites[normalizedRulePath(repositoryRoot)] ?? []
    }

    func toggleGitBranchFavorite(repositoryRoot: String, referenceID: String) {
        let key = normalizedRulePath(repositoryRoot)
        updatePreferences { settings in
            var values = settings.branchFavorites[key] ?? []
            if values.contains(referenceID) {
                values.remove(referenceID)
            } else {
                values.insert(referenceID)
            }
            if values.isEmpty {
                settings.branchFavorites.removeValue(forKey: key)
            } else {
                settings.branchFavorites[key] = values
            }
        }
    }

    func gitProtectedPatterns(repositoryRoot: String) -> Set<String> {
        preferences.protectedPatterns[normalizedRulePath(repositoryRoot)] ?? []
    }

    func toggleGitProtectedPattern(repositoryRoot: String, pattern: String) {
        let key = normalizedRulePath(repositoryRoot)
        updatePreferences { settings in
            var values = settings.protectedPatterns[key] ?? []
            if values.contains(pattern) {
                values.remove(pattern)
            } else {
                values.insert(pattern)
            }
            if values.isEmpty {
                settings.protectedPatterns.removeValue(forKey: key)
            } else {
                settings.protectedPatterns[key] = values
            }
        }
    }

    private func updatePreferences(_ update: (inout KiteSettingsSnapshot) -> Void) {
        for attempt in 0..<3 {
            var next = preferences
            update(&next)
            do {
                preferences = try capability.settingsUpdate(next)
                errorMessage = nil
                return
            } catch {
                let message = error.localizedDescription
                if attempt < 2,
                   message.contains("settings_revision_conflict"),
                   let refreshed = try? capability.settingsGet() {
                    preferences = refreshed
                    continue
                }
                errorMessage = message
                return
            }
        }
    }

    func updateGitOperationStatus(_ message: String) {
        errorMessage = nil
        gitStatusMessage = message
        Task { [weak self] in
            try? await Task.sleep(nanoseconds: 6_000_000_000)
            guard let self, self.gitStatusMessage == message else { return }
            self.gitStatusMessage = nil
        }
    }

    private static var automaticUpdatesAllowed: Bool {
        let environment = ProcessInfo.processInfo.environment
        guard environment["KITE_DISABLE_AUTO_UPDATE"] == nil,
              environment["KITE_MINDMAP_ACCEPTANCE"] == nil,
              environment["KITE_CAPTURE_ACCEPTANCE"] == nil else {
            return false
        }
        return Bundle.main.bundleIdentifier == "com.wyz541.kite"
    }

    private static let automaticUpdateCheckIntervalMs: UInt64 = 50 * 60 * 1000

    private static func currentUnixMilliseconds() -> UInt64 {
        UInt64(max(0, Date().timeIntervalSince1970 * 1000))
    }

    private func automaticUpdateCheckDue() -> Bool {
        let last = preferences.updateLastCheckedAtUnixMs
        let now = Self.currentUnixMilliseconds()
        return last == 0 || now < last || now - last >= Self.automaticUpdateCheckIntervalMs
    }

    private func scheduleAutomaticUpdates(
        immediate: Bool = false,
        forceFirstCheck: Bool = false
    ) {
        updateAutoCheckTask?.cancel()
        updateAutoCheckTask = nil
        guard preferences.autoUpdate, Self.automaticUpdatesAllowed else { return }
        let initialDelay: UInt64 = immediate ? 0 : 15_000_000_000
        updateAutoCheckTask = Task { [weak self] in
            if initialDelay > 0 {
                try? await Task.sleep(nanoseconds: initialDelay)
            }
            var shouldForce = forceFirstCheck
            while !Task.isCancelled {
                let shouldContinue: Bool
                do {
                    guard let self else { return }
                    guard self.preferences.autoUpdate, Self.automaticUpdatesAllowed else { return }
                    if shouldForce || self.automaticUpdateCheckDue() {
                        shouldForce = false
                        await self.performUpdateCheck(manual: false)
                    }
                    shouldContinue = self.preferences.autoUpdate
                }
                guard !Task.isCancelled, shouldContinue else { return }
                try? await Task.sleep(nanoseconds: 60 * 60 * 1_000_000_000)
            }
        }
    }

    private func scheduleGitAutoFetch() {
        gitAutoFetchTask?.cancel()
        gitAutoFetchTask = nil
        guard gitAutoFetchEnabled else { return }
        gitAutoFetchTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 15 * 60 * 1_000_000_000)
                guard !Task.isCancelled, let self else { return }
                guard KiteGitService.shared.operation == nil else { continue }
                let path = self.currentPath
                let capability = self.capability
                _ = await Task.detached(priority: .utility) {
                    guard let repository = capability.gitRepositoryRoot(path: path) else {
                        return
                    }
                    _ = try? capability.runVcsShortcut(tool: .git, operation: .fetch, path: repository)
                }.value
                guard !Task.isCancelled else { return }
                self.refresh()
            }
        }
    }

    var activeTab: BrowserTab? {
        guard let activeTabID else { return nil }
        return tabs.first { $0.id == activeTabID }
    }

    var activeTabIndex: Int? {
        guard let activeTabID else { return nil }
        return tabs.firstIndex { $0.id == activeTabID }
    }

    var columns: [BrowserColumn] { activeTab?.columns ?? [] }

    var address: String {
        get { activeTab?.address ?? "" }
        set {
            guard let index = activeTabIndex else { return }
            tabs[index].address = newValue
        }
    }

    var selectedColumnEntries: [BrowserEntry] {
        guard let column = columns.last else { return [] }
        return column.entries.filter { column.selectedPaths.contains($0.path) }
    }

    func isBrowserEntrySelected(path: String) -> Bool {
        columns.contains { $0.selectedPaths.contains(path) }
    }

    func selectedEntriesForInspector(focusedPath: String?) -> [BrowserEntry] {
        if let focusedPath,
           let column = columns.first(where: { $0.selectedPaths.contains(focusedPath) }) {
            let focusedEntries = column.entries.filter { column.selectedPaths.contains($0.path) }
            if !focusedEntries.isEmpty {
                return focusedEntries
            }
        }
        return selectedColumnEntries
    }

    func selectedColumnEntries(in columnIndex: Int) -> [BrowserEntry] {
        guard columns.indices.contains(columnIndex) else { return [] }
        let column = columns[columnIndex]
        return column.entries.filter { column.selectedPaths.contains($0.path) }
    }

    var selectedColumnEntry: BrowserEntry? {
        guard let column = columns.last,
              column.selectedPaths.count == 1,
              let selectedPath = column.selectedPath else {
            return nil
        }
        return column.entries.first { $0.path == selectedPath }
    }

    var selectedColumnFile: BrowserEntry? {
        guard let entry = selectedColumnEntry, !entry.isDirectory else {
            return nil
        }
        return entry
    }

    var currentPath: String {
        activeTab?.currentPath ?? core.defaultDirectory()
    }

    var isInitialWorkspaceLoading: Bool {
        activeTab?.isInitialWorkspaceLoading ?? true
    }

    func markFirstContentIfStable() {
        guard let column = activeTab?.columns.last, !column.isLoading else { return }
        syncColumnDirectoryWatchers()
        PerformanceTrace.markOnce("macos.first_content")
    }

    var canCloseTab: Bool { tabs.count > 1 }

    func newTab(path: String? = nil) {
        cancelPendingDirectoryNavigation()
        do {
            let tab = try makeTab(path: path ?? currentPath)
            resetColumnSearchUI()
            tabs.append(tab)
            activeTabID = tab.id
            errorMessage = nil
            schedulePostNavigationRefresh()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @discardableResult
    func closeActiveTab() -> Bool {
        guard canCloseTab, let index = activeTabIndex else { return false }
        cancelPendingDirectoryNavigation()
        resetColumnSearchUI()
        let closingID = tabs[index].id
        invalidateTabHydration(tabID: closingID)
        tabs.remove(at: index)
        if activeTabID == closingID {
            let nextIndex = min(index, tabs.count - 1)
            let nextID = tabs[nextIndex].id
            activeTabID = nextID
            scheduleTabHydration(tabID: nextID)
        }
        return true
    }

    func closeTab(id: UUID) {
        guard canCloseTab, let index = tabs.firstIndex(where: { $0.id == id }) else { return }
        if id == activeTabID {
            cancelPendingDirectoryNavigation()
        }
        let wasActive = activeTabID == id
        if wasActive {
            resetColumnSearchUI()
        }
        tabs.remove(at: index)
        invalidateTabHydration(tabID: id)
        if wasActive {
            let nextID = tabs[min(index, tabs.count - 1)].id
            activeTabID = nextID
            scheduleTabHydration(tabID: nextID)
        }
    }

    func activateTab(id: UUID) {
        guard tabs.contains(where: { $0.id == id }), activeTabID != id else { return }
        cancelPendingDirectoryNavigation()
        resetColumnSearchUI()
        activeTabID = id
        scheduleTabHydration(tabID: id)
    }

    func nextTab() {
        guard tabs.count > 1, let index = activeTabIndex else { return }
        cancelPendingDirectoryNavigation()
        resetColumnSearchUI()
        let nextID = tabs[(index + 1) % tabs.count].id
        activeTabID = nextID
        scheduleTabHydration(tabID: nextID)
    }

    func previousTab() {
        guard tabs.count > 1, let index = activeTabIndex else { return }
        cancelPendingDirectoryNavigation()
        resetColumnSearchUI()
        let previousID = tabs[(index + tabs.count - 1) % tabs.count].id
        activeTabID = previousID
        scheduleTabHydration(tabID: previousID)
    }

    func submitAddress(_ input: String) {
        do {
            let target = try capability.resolveNavigation(
                input: input,
                workingDirectory: currentPath,
                allowFile: true
            )
            if let file = target.selectedFile {
                KitePlatform.open(file)
            } else {
                loadRoot(target.resolvedDirectory)
            }
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    var canGoBack: Bool { activeTab?.backStack.isEmpty == false }
    var canGoForward: Bool { activeTab?.forwardStack.isEmpty == false }

    func loadRoot(_ path: String) {
        cancelPendingDirectoryNavigation()
        guard let index = activeTabIndex else {
            newTab(path: path)
            return
        }
        invalidateTabHydration(tabID: tabs[index].id)
        let previous = tabs[index]
        do {
            var tab = try makeTab(path: path, id: previous.id)
            if previous.currentPath != tab.currentPath {
                tab.backStack = previous.backStack
                tab.backStack.append(previous.snapshot)
                trimHistory(&tab.backStack)
                tab.forwardStack.removeAll(keepingCapacity: true)
            } else {
                tab.backStack = previous.backStack
                tab.forwardStack = previous.forwardStack
            }
            resetColumnSearchUI()
            tabs[index] = tab
            errorMessage = nil
            schedulePostNavigationRefresh()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func goBack() {
        navigateHistory(forward: false)
    }

    func goForward() {
        navigateHistory(forward: true)
    }

    private func navigateHistory(forward: Bool) {
        guard let index = activeTabIndex else { return }
        var current = tabs[index]
        let destination = forward ? current.forwardStack.popLast() : current.backStack.popLast()
        guard let destination else { return }

        PerformanceTrace.mark("macos.history_restore_start")
        var restored = BrowserTab(
            id: current.id,
            columns: destination.columns,
            address: destination.address,
            lastOperatedColumnPath: destination.lastOperatedColumnPath
        )
        if forward {
            restored.backStack = current.backStack
            restored.backStack.append(current.snapshot)
            trimHistory(&restored.backStack)
            restored.forwardStack = current.forwardStack
        } else {
            restored.backStack = current.backStack
            restored.forwardStack = current.forwardStack
            restored.forwardStack.append(current.snapshot)
            trimHistory(&restored.forwardStack)
        }
        cancelPendingDirectoryNavigation()
        resetColumnSearchUI()
        tabs[index] = restored
        errorMessage = nil
        syncColumnDirectoryWatchers()
        PerformanceTrace.mark("macos.history_restore_end")

        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(40))
            guard let self, !Task.isCancelled else { return }
            self.refreshVisibleColumns()
        }
    }

    private func trimHistory<T>(_ stack: inout [T]) {
        if stack.count > 24 {
            stack.removeFirst(stack.count - 24)
        }
    }

    func select(
        column index: Int,
        entry: BrowserEntry,
        modifiers: NSEvent.ModifierFlags = []
    ) {
        guard let tabIndex = activeTabIndex, tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].lastOperatedColumnPath = tabs[tabIndex].columns[index].path
        let mode = BrowserSelectionMode(modifiers: modifiers)
        if mode != .replace, index != tabs[tabIndex].columns.count - 1 {
            return
        }
        tabs[tabIndex].columns[index].select(path: entry.path, mode: mode)
        guard mode == .replace else { return }
        cancelPendingDirectoryNavigation()
        if tabs[tabIndex].columns.count > index + 1 {
            tabs[tabIndex].columns.removeSubrange((index + 1)..<tabs[tabIndex].columns.count)
        }
        guard entry.isDirectory else { return }
        openDirectoryColumn(
            path: entry.path,
            tabID: tabs[tabIndex].id,
            afterColumnIndex: index
        )
    }

    func prepareInteractiveColumnRendering() {
        guard !usesInteractiveColumnRendering else { return }
        usesInteractiveColumnRendering = true
    }

    func prefetchDirectory(path: String) {
        let standardized = URL(fileURLWithPath: path).standardizedFileURL.path
        guard standardized != currentPath,
              prefetchedDirectoryListings[standardized] == nil,
              prefetchingDirectoryPaths.insert(standardized).inserted else {
            return
        }
        let capability = self.capability
        Task { [weak self] in
            let result = await Task.detached(priority: .utility) {
                Result {
                    try capability.filesList(
                        path: standardized,
                        sortBy: "name",
                        ascending: true,
                        includeVcs: false,
                        limit: 160
                    )
                }
            }.value
            guard let self else { return }
            self.prefetchingDirectoryPaths.remove(standardized)
            guard case .success(let listing) = result else { return }
            self.storePrefetchedDirectoryListing(listing, path: standardized)
        }
    }

    private func storePrefetchedDirectoryListing(
        _ listing: DirectoryListingDto,
        path: String
    ) {
        prefetchedDirectoryListings[path] = (listing, Date())
        prefetchedDirectoryOrder.removeAll { $0 == path }
        prefetchedDirectoryOrder.append(path)
        while prefetchedDirectoryOrder.count > 24 {
            let evicted = prefetchedDirectoryOrder.removeFirst()
            prefetchedDirectoryListings.removeValue(forKey: evicted)
        }
    }

    private func consumePrefetchedDirectoryListing(path: String) -> DirectoryListingDto? {
        let standardized = URL(fileURLWithPath: path).standardizedFileURL.path
        guard let cached = prefetchedDirectoryListings.removeValue(forKey: standardized) else {
            return nil
        }
        prefetchedDirectoryOrder.removeAll { $0 == standardized }
        guard Date().timeIntervalSince(cached.date) < 15 else { return nil }
        return cached.listing
    }

    func loadMoreEntries(columnIndex: Int) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(columnIndex),
              tabs[tabIndex].columns[columnIndex].searchEntries == nil else {
            return
        }
        let column = tabs[tabIndex].columns[columnIndex]
        guard !column.isLoadingMore,
              UInt64(column.directoryEntries.count) < column.totalEntries,
              loadingMoreColumnPaths.insert(column.path).inserted else {
            return
        }

        let tabID = tabs[tabIndex].id
        let path = column.path
        let offset = UInt64(column.directoryEntries.count)
        tabs[tabIndex].columns[columnIndex].isLoadingMore = true
        let capability = self.capability
        Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Result {
                    try capability.filesList(
                        path: path,
                        sortBy: "name",
                        ascending: true,
                        includeVcs: true,
                        limit: 160,
                        offset: offset
                    )
                }
            }.value
            guard let self else { return }
            self.loadingMoreColumnPaths.remove(path)
            guard self.activeTabID == tabID,
                  let currentTabIndex = self.activeTabIndex,
                  self.tabs[currentTabIndex].columns.indices.contains(columnIndex),
                  self.tabs[currentTabIndex].columns[columnIndex].path == path else {
                return
            }
            switch result {
            case .success(let listing):
                self.tabs[currentTabIndex].columns[columnIndex].appendListing(
                    entries: listing.entries.map(BrowserEntry.init(dto:)),
                    skipped: listing.skipped,
                    gitAvailable: listing.gitAvailable,
                    svnAvailable: listing.svnAvailable,
                    totalEntries: listing.totalEntries
                )
                PerformanceTrace.mark("macos.column_page_loaded")
            case .failure(let error):
                self.tabs[currentTabIndex].columns[columnIndex].isLoadingMore = false
                self.errorMessage = error.localizedDescription
            }
        }
    }

    private func openDirectoryColumn(
        path: String,
        tabID: UUID,
        afterColumnIndex index: Int
    ) {
        guard let tabIndex = tabs.firstIndex(where: { $0.id == tabID }),
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }

        let generation = directoryNavigationGeneration
        let previousPath = tabs[tabIndex].currentPath
        if previousPath != path {
            tabs[tabIndex].backStack.append(tabs[tabIndex].snapshot)
            trimHistory(&tabs[tabIndex].backStack)
            tabs[tabIndex].forwardStack.removeAll(keepingCapacity: true)
        }
        tabs[tabIndex].columns.append(
            BrowserColumn(
                path: path,
                entries: [],
                skipped: 0,
                gitAvailable: false,
                svnAvailable: false,
                isLoading: true,
                rule: storedColumnViewRule(for: path)
            )
        )
        tabs[tabIndex].address = path
        errorMessage = nil
        PerformanceTrace.mark("macos.directory_navigation_start")

        if let cached = consumePrefetchedDirectoryListing(path: path) {
            PerformanceTrace.mark("macos.directory_navigation_cache_hit")
            let column = column(from: cached)
            tabs[tabIndex].columns[index + 1] = column
            tabs[tabIndex].address = cached.path
            errorMessage = nil
            PerformanceTrace.mark("macos.directory_navigation_end")
            if cached.totalEntries > UInt64(cached.entries.count) {
                PerformanceTrace.mark("macos.directory_navigation_partial")
            }
            schedulePostNavigationRefresh()
            directoryNavigationTask = nil
            syncColumnDirectoryWatchers()
            return
        }

        loadDirectoryColumn(
            path: path,
            tabID: tabID,
            columnIndex: index + 1,
            generation: generation
        )
    }

    func retryDirectoryColumn(_ columnIndex: Int) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(columnIndex) else {
            return
        }
        cancelPendingDirectoryNavigation()
        let path = tabs[tabIndex].columns[columnIndex].path
        let tabID = tabs[tabIndex].id
        tabs[tabIndex].columns[columnIndex].isLoading = true
        tabs[tabIndex].columns[columnIndex].loadError = nil
        errorMessage = nil
        let generation = directoryNavigationGeneration
        loadDirectoryColumn(
            path: path,
            tabID: tabID,
            columnIndex: columnIndex,
            generation: generation
        )
    }

    private func loadDirectoryColumn(
        path: String,
        tabID: UUID,
        columnIndex: Int,
        generation: UInt64
    ) {
        let capability = self.capability
        directoryNavigationTask = Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Result {
                    try capability.filesList(
                        path: path,
                        sortBy: "name",
                        ascending: true,
                        includeVcs: false,
                        limit: 160
                    )
                }
            }.value

            guard let self else { return }
            guard !Task.isCancelled,
                  self.directoryNavigationGeneration == generation,
                  self.activeTabID == tabID,
                  let currentTabIndex = self.activeTabIndex,
                  self.tabs[currentTabIndex].columns.indices.contains(columnIndex),
                  self.tabs[currentTabIndex].columns[columnIndex].path == path else {
                PerformanceTrace.mark("macos.directory_navigation_discarded")
                return
            }

            switch result {
            case .success(let listing):
                PerformanceTrace.mark("macos.directory_navigation_listing_ready")
                let column = self.column(from: listing)
                PerformanceTrace.mark("macos.directory_navigation_column_ready")
                self.tabs[currentTabIndex].columns[columnIndex] = column
                PerformanceTrace.mark("macos.directory_navigation_column_assigned")
                self.tabs[currentTabIndex].address = listing.path
                self.errorMessage = nil
                PerformanceTrace.mark("macos.directory_navigation_end")
                if listing.totalEntries > UInt64(listing.entries.count) {
                    PerformanceTrace.mark("macos.directory_navigation_partial")
                }
                self.schedulePostNavigationRefresh()
            case .failure(let error):
                self.tabs[currentTabIndex].columns[columnIndex].isLoading = false
                self.tabs[currentTabIndex].columns[columnIndex].loadError = error.localizedDescription
                self.tabs[currentTabIndex].address = path
                self.errorMessage = nil
                PerformanceTrace.mark("macos.directory_navigation_failed")
            }

            self.directoryNavigationTask = nil
            self.syncColumnDirectoryWatchers()
        }
    }

    private func cancelPendingDirectoryNavigation() {
        guard directoryNavigationTask != nil else { return }
        directoryNavigationGeneration &+= 1
        directoryNavigationTask?.cancel()
        directoryNavigationTask = nil
        for tabIndex in tabs.indices {
            guard let loadingIndex = tabs[tabIndex].columns.lastIndex(where: \.isLoading) else {
                continue
            }
            tabs[tabIndex].columns.removeSubrange(loadingIndex..<tabs[tabIndex].columns.count)
            tabs[tabIndex].address = tabs[tabIndex].columns.last?.path ?? tabs[tabIndex].address
        }
        PerformanceTrace.mark("macos.directory_navigation_cancel")
    }

    func selectAll() {
        guard let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.indices.last else {
            return
        }
        tabs[tabIndex].columns[columnIndex].selectAll()
    }

    func toggleColumnSort(index: Int) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].toggleSortOrder()
        persistColumnViewRule(index: index)
    }

    func setColumnSortKey(index: Int, key: BrowserColumnSortKey) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].setSortKey(key)
        persistColumnViewRule(index: index)
    }

    func toggleColumnSort(index: Int, key: BrowserColumnSortKey) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].toggleSort(key: key)
        persistColumnViewRule(index: index)
    }

    func setColumnFilter(index: Int, filter: BrowserColumnFilter) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].setFilter(filter)
    }

    func setColumnGroup(index: Int, group: BrowserColumnGroup) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].setGroup(group)
        persistColumnViewRule(index: index)
    }

    func toggleColumnGroup(index: Int, title: String) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].toggleGroupCollapse(title)
        persistColumnViewRule(index: index)
    }

    func noteColumnHover(path: String) {
        lastHoveredColumnPath = path
    }

    func resetColumnView(index: Int) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        tabs[tabIndex].columns[index].resetView()
        persistColumnViewRule(index: index)
    }

    func markColumnHovered(index: Int) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else { return }
        let path = tabs[tabIndex].columns[index].path
        guard tabs[tabIndex].lastOperatedColumnPath != path else { return }
        tabs[tabIndex].lastOperatedColumnPath = path
    }

    func beginColumnSearch(initialText: String = "") {
        guard let tabIndex = activeTabIndex, !tabs[tabIndex].columns.isEmpty else { return }
        let path = tabs[tabIndex].lastOperatedColumnPath
            ?? tabs[tabIndex].columns.last?.path
        guard let path else { return }
        if activeColumnSearchPath != path {
            openColumnSearch(path: path)
        }
        focusedColumnSearchRequest &+= 1
        guard !initialText.isEmpty else { return }
        setColumnSearchText(initialText)
    }

    func toggleColumnSearch(path: String) {
        if activeColumnSearchPath == path {
            clearColumnSearch(path: path)
            return
        }

        openColumnSearch(path: path)
        focusedColumnSearchRequest &+= 1
    }

    private func openColumnSearch(path: String) {

        if let previousPath = activeColumnSearchPath {
            clearColumnSearch(path: previousPath)
        }

        resetColumnSearchRequest()
        activeColumnSearchPath = path
        columnSearchText = columnQuery(for: path) ?? ""
        columnSearchSelectionPath = nil
    }

    private func handleColumnKeyDown(_ event: NSEvent) -> Bool {
        let blockedModifiers: NSEvent.ModifierFlags = [.command, .control, .option, .function]
        guard event.window?.isMainWindow == true else {
            return false
        }

        if let path = activeColumnSearchPath {
            if event.modifierFlags.contains(.command), event.keyCode == 36 { // Cmd+Return
                cancelColumnSearchDebounce()
                startColumnSearch(path: path, query: columnSearchText)
                return true
            }
            switch event.keyCode {
            case 125 where !event.modifierFlags.contains(.shift): // down arrow
                if moveColumnSearchSelection(path: path, forward: true) {
                    return true
                }
            case 126 where !event.modifierFlags.contains(.shift): // up arrow
                if moveColumnSearchSelection(path: path, forward: false) {
                    return true
                }
            case 53: // escape
                clearColumnSearch(path: path)
                return true
            default:
                break
            }
        }

        guard event.modifierFlags.intersection(blockedModifiers).isEmpty else {
            return false
        }

        guard let characters = event.characters,
              !characters.isEmpty,
              !characters.unicodeScalars.contains(where: {
                  CharacterSet.controlCharacters.contains($0)
              }) else {
            return false
        }

        let hoveredPath = lastHoveredColumnPath.flatMap { path in
            columns.contains(where: { $0.path == path }) ? path : nil
        }
        let targetPath = hoveredPath
            ?? columns.last(where: { $0.path == currentPath })?.path
            ?? columns.last?.path
        guard let path = targetPath else { return false }

        if let responder = event.window?.firstResponder,
           responder is NSTextField || responder is NSTextView {
            return false
        }

        if activeColumnSearchPath != path {
            openColumnSearch(path: path)
            columnSearchText = ""
        }
        setColumnSearchText(columnSearchText + characters)
        return true
    }

    func setColumnSearchText(_ text: String) {
        columnSearchText = text
        guard let path = activeColumnSearchPath else { return }

        resetColumnSearchRequest()
        cancelColumnSearchDebounce()

        let query = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else {
            clearColumnSearchResults(for: path)
            return
        }

        if narrowColumnSearch(query: query, path: path) {
            return
        }

        columnSearchLoading = true
        columnSearchDebounceTask = Task { [weak self] in
            try? await Task<Never, Never>.sleep(
                nanoseconds: Self.columnSearchDebounceNanoseconds
            )
            guard !Task.isCancelled, let self else { return }
            guard self.activeColumnSearchPath == path,
                  self.columnSearchText.trimmingCharacters(in: .whitespacesAndNewlines) == query
            else { return }
            self.startColumnSearch(path: path, query: query)
        }
    }

    func submitColumnSearch(path: String) {
        cancelColumnSearchDebounce()
        if activateColumnSearchSelection(path: path) {
            return
        }
        startColumnSearch(path: path, query: columnSearchText)
    }

    /// Opens the highlighted search result, or the first result when nothing is
    /// highlighted. Returns `false` while the search is still running or empty.
    private func activateColumnSearchSelection(path: String) -> Bool {
        guard !columnSearchLoading,
              let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.firstIndex(where: { $0.path == path })
        else {
            return false
        }
        let column = tabs[tabIndex].columns[columnIndex]
        let entry = column.selectedPath
            .flatMap { selected in column.entries.first { $0.path == selected } }
            ?? column.entries.first
        guard let entry else { return false }
        if entry.isDirectory {
            select(column: columnIndex, entry: entry, modifiers: [])
        } else {
            KitePlatform.openPreviewEntry(entry.path)
        }
        return true
    }

    private func moveColumnSearchSelection(path: String, forward: Bool) -> Bool {
        guard let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.firstIndex(where: { $0.path == path })
        else {
            return false
        }
        let entries = tabs[tabIndex].columns[columnIndex].entries
        guard !entries.isEmpty else { return false }
        let current = tabs[tabIndex].columns[columnIndex].selectedPath.flatMap { selected in
            entries.firstIndex(where: { $0.path == selected })
        }
        let target: Int
        if let current {
            target = min(max(current + (forward ? 1 : -1), 0), entries.count - 1)
        } else {
            target = forward ? 0 : entries.count - 1
        }
        let entry = entries[target]
        tabs[tabIndex].columns[columnIndex].select(path: entry.path, mode: .replace)
        columnSearchSelectionPath = entry.path
        return true
    }

    /// Applies local results before the debounced recursive walk runs.
    /// Returns `true` when the previous complete result set already contains
    /// every possible match, so the walk can be skipped entirely.
    private func narrowColumnSearch(query: String, path: String) -> Bool {
        guard let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.firstIndex(where: { $0.path == path })
        else {
            return false
        }
        let column = tabs[tabIndex].columns[columnIndex]
        if column.searchResultsAreFinal,
           let previous = column.searchQuery,
           searchQueryNarrows(previous: previous, next: query) {
            let narrowed = (column.searchEntries ?? []).filter {
                $0.name.localizedCaseInsensitiveContains(query)
            }
            tabs[tabIndex].columns[columnIndex].setSearchResults(
                query: query,
                entries: narrowed,
                truncated: column.searchTruncated
            )
            return !column.searchTruncated
        }
        let direct = column.directoryEntries.filter {
            $0.name.localizedCaseInsensitiveContains(query)
        }
        tabs[tabIndex].columns[columnIndex].setSearchPreview(query: query, entries: direct)
        return false
    }

    private func searchQueryNarrows(previous: String, next: String) -> Bool {
        let previous = previous.trimmingCharacters(in: .whitespacesAndNewlines)
        let next = next.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !previous.isEmpty else { return false }
        return next.range(of: previous, options: [.caseInsensitive]) != nil
    }

    private func startColumnSearch(path: String, query: String) {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else {
            clearColumnSearchResults(for: path)
            resetColumnSearchRequest()
            return
        }

        resetColumnSearchRequest()
        let generation = columnSearchGeneration
        columnSearchLoading = true
        let capability = self.capability

        Task {
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    try capability.searchDirectory(path: path, query: query)
                }.value

                guard generation == self.columnSearchGeneration else { return }
                self.columnSearchLoading = false
                guard let result else { return }
                self.applyColumnSearchResult(result, path: path)
            } catch {
                guard generation == self.columnSearchGeneration else { return }
                self.columnSearchLoading = false
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func handleGlobalKey(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown,
              !(event.window?.firstResponder is NSTextView),
              !(event.window?.firstResponder is NSTextField),
              !(event.window?.firstResponder is NSSearchField) else {
            return false
        }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if flags.contains(.command) || flags.contains(.control) {
            guard event.charactersIgnoringModifiers?.lowercased() == "f" else { return false }
            beginColumnSearch()
            return true
        }
        guard flags.intersection([.option, .control, .command, .function]).isEmpty,
              let characters = event.characters,
              !characters.isEmpty,
              characters.allSatisfy({ character in
                  !character.isNewline
                      && !character.isWhitespace
                      && character.unicodeScalars.allSatisfy { $0.properties.generalCategory != .control }
              }) else {
            return false
        }
        beginColumnSearch(initialText: characters)
        return true
    }

    func clearColumnSearch(path: String) {
        cancelColumnSearchDebounce()
        resetColumnSearchRequest()
        clearColumnSearchResults(for: path)
        activeColumnSearchPath = nil
        columnSearchText = ""
        columnSearchSelectionPath = nil
    }

    var hasGlobalSearchActivity: Bool {
        globalSearch != nil
            || globalSearchLoading
            || contentSearch != nil
            || contentSearchLoading
    }

    var currentSearchScopeTitle: String {
        globalSearchScope.title
    }

    var currentSearchScopeSummary: String {
        "\(globalSearchScope.title) · \(globalSearchScopeDetail(globalSearchScope))"
    }

    func globalSearchScopeMenuTitle(_ scope: GlobalSearchScope) -> String {
        if let reason = globalSearchScopeDisabledReason(scope) {
            return "\(scope.title) · \(reason)"
        }
        return "\(scope.title) · \(globalSearchScopeDetail(scope))"
    }

    func globalSearchScopeDisabledReason(_ scope: GlobalSearchScope) -> String? {
        guard !globalSearchScopeHasRoots(scope) else { return nil }
        switch scope {
        case .currentFolder: return "当前文件夹不可用"
        case .favorites: return "暂无收藏文件夹"
        case .localDisks: return "未检测到本地磁盘"
        case .rootDisk: return "系统根目录不可用"
        }
    }

    func globalSearchScopeDetail(_ scope: GlobalSearchScope) -> String {
        switch scope {
        case .currentFolder:
            if currentPath == "/" { return "/" }
            let name = URL(fileURLWithPath: currentPath).lastPathComponent
            return name.isEmpty ? currentPath : name
        case .favorites:
            let count = favorites.filter(\.isDirectory).count
            return count == 1 ? "1 个位置" : "\(count) 个位置"
        case .localDisks:
            let count = volumes
                .filter { ["fixed", "usb", "removable"].contains($0.kind) }
                .count
            return count == 1 ? "1 个卷" : "\(count) 个卷"
        case .rootDisk:
            return "/"
        }
    }

    func submitGlobalSearch() {
        if !globalSearchScope.allowsLiveSearch && (globalSearchLoading || contentSearchLoading) {
            errorMessage = "当前范围正在搜索，请等待本次搜索结束"
            return
        }
        cancelGlobalSearchDebounce()
        switch globalSearchMode {
        case .name:
            submitNameGlobalSearch()
        case .content:
            submitContentGlobalSearch()
        }
    }

    private var searchFilters: SearchFilters {
        SearchFilters(kind: globalSearchKindFilter, modified: globalSearchTimeFilter)
    }

    var globalSearchKindFilterTitle: String {
        switch globalSearchKindFilter {
        case .all: return "全部项目"
        case .folders: return "文件夹"
        case .documents: return "文档"
        case .sourceCode: return "源代码"
        case .markdown: return "Markdown"
        case .images: return "图片"
        case .media: return "媒体"
        }
    }

    var globalSearchTimeFilterTitle: String {
        switch globalSearchTimeFilter {
        case .any: return "任意时间"
        case .last24Hours: return "最近 24 小时"
        case .last7Days: return "最近 7 天"
        case .last30Days: return "最近 30 天"
        }
    }

    var globalSearchKindFilterCompactTitle: String {
        switch globalSearchKindFilter {
        case .all: return "类型"
        case .folders: return "文件夹"
        case .documents: return "文档"
        case .sourceCode: return "代码"
        case .markdown: return "MD"
        case .images: return "图片"
        case .media: return "媒体"
        }
    }

    var globalSearchTimeFilterCompactTitle: String {
        switch globalSearchTimeFilter {
        case .any: return "时间"
        case .last24Hours: return "24小时"
        case .last7Days: return "7天"
        case .last30Days: return "30天"
        }
    }

    var globalSearchFilterSummary: String? {
        guard globalSearchKindFilter != .all || globalSearchTimeFilter != .any else {
            return nil
        }
        return "\(globalSearchKindFilterTitle) · \(globalSearchTimeFilterTitle)"
    }

    private func submitNameGlobalSearch() {
        let query = globalSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else {
            clearGlobalSearch()
            return
        }

        globalSearchGeneration &+= 1
        let generation = globalSearchGeneration
        let roots = searchRoots()
        guard !roots.isEmpty else {
            errorMessage = "当前搜索范围没有可搜索的文件夹"
            return
        }
        capability.cancelAllSearches()
        globalSearchLoading = true
        contentSearchLoading = false
        globalSearch = nil
        contentSearch = nil
        errorMessage = nil
        let capability = self.capability
        let filters = searchFilters

        Task {
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    try capability.searchNames(
                        roots: roots,
                        query: query,
                        kind: filters.kind.capabilityValue,
                        modifiedWithinSeconds: filters.modified.capabilitySeconds,
                        limit: 1_000
                    )
                }.value

                guard generation == self.globalSearchGeneration else { return }
                self.globalSearchLoading = false
                self.globalSearch = BrowserGlobalSearchState(dto: result)
                self.errorMessage = nil
            } catch {
                guard generation == self.globalSearchGeneration else { return }
                self.globalSearchLoading = false
                self.errorMessage = error.localizedDescription
            }
        }
    }

    private func submitContentGlobalSearch() {
        let query = globalSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else {
            clearGlobalSearch()
            return
        }
        let roots = searchRoots()
        guard !roots.isEmpty else {
            errorMessage = "当前搜索范围没有可搜索的文件夹"
            return
        }

        contentSearchGeneration &+= 1
        let generation = contentSearchGeneration
        capability.cancelAllSearches()
        globalSearchLoading = false
        contentSearchLoading = true
        globalSearch = nil
        contentSearch = nil
        errorMessage = nil
        let capability = self.capability
        let filters = searchFilters

        Task {
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    try capability.searchContent(
                        roots: roots,
                        query: query,
                        kind: filters.kind.capabilityValue,
                        modifiedWithinSeconds: filters.modified.capabilitySeconds,
                        maxFiles: 50
                    )
                }.value

                guard generation == self.contentSearchGeneration else { return }
                self.contentSearchLoading = false
                self.contentSearch = BrowserContentSearchState(dto: result)
                self.errorMessage = nil
            } catch {
                guard generation == self.contentSearchGeneration else { return }
                self.contentSearchLoading = false
                self.errorMessage = error.localizedDescription
            }
        }
    }

    func globalSearchModeDidChange() {
        cancelGlobalSearchDebounce()
        globalSearchGeneration &+= 1
        contentSearchGeneration &+= 1
        capability.cancelAllSearches()
        globalSearchLoading = false
        contentSearchLoading = false
        globalSearch = nil
        contentSearch = nil
        errorMessage = nil
        if globalSearchMode == .content {
            prepareContentIndex()
        }
        scheduleGlobalSearch()
    }

    func globalSearchScopeDidChange() {
        cancelGlobalSearchDebounce()
        globalSearchGeneration &+= 1
        contentSearchGeneration &+= 1
        capability.cancelAllSearches()
        globalSearchLoading = false
        contentSearchLoading = false
        globalSearch = nil
        contentSearch = nil
        errorMessage = nil
        if globalSearchMode == .content {
            prepareContentIndex()
        }
        scheduleGlobalSearch()
    }

    func globalSearchKindFilterDidChange() {
        globalSearchFiltersDidChange()
    }

    func globalSearchTimeFilterDidChange() {
        globalSearchFiltersDidChange()
    }

    private func globalSearchFiltersDidChange() {
        cancelGlobalSearchDebounce()
        globalSearchGeneration &+= 1
        contentSearchGeneration &+= 1
        capability.cancelAllSearches()
        globalSearchLoading = false
        contentSearchLoading = false
        globalSearch = nil
        contentSearch = nil
        errorMessage = nil
        let query = globalSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !query.isEmpty {
            submitGlobalSearch()
        }
    }

    func globalSearchTextDidChange() {
        if globalSearchMode == .content {
            noteContentSearchInteraction()
        }
        scheduleGlobalSearch()
    }

    func noteContentSearchInteraction() {
        // Search capability lifecycle is owned by Core; UI only schedules requests.
    }

    private func prepareContentIndex() {
        guard globalSearchScope.preparesContentIndexInBackground else { return }
        updateContentSearchPowerPolicy()
        let roots = searchRoots()
        guard !roots.isEmpty else { return }
        let capability = self.capability
        Task.detached(priority: .utility) {
            try? capability.rebuildSearch(roots: roots)
        }
    }

    func globalSearchScopeHasRoots(_ scope: GlobalSearchScope) -> Bool {
        !roots(for: scope).isEmpty
    }

    private func searchRoots() -> [String] {
        roots(for: globalSearchScope)
    }

    private func roots(for scope: GlobalSearchScope) -> [String] {
        switch scope {
        case .currentFolder:
            return [currentPath]
        case .favorites:
            return favorites.filter(\.isDirectory).map(\.path)
        case .localDisks:
            return volumes
                .filter { ["fixed", "usb", "removable"].contains($0.kind) }
                .map(\.path)
        case .rootDisk:
            return ["/"]
        }
    }

    private func scheduleGlobalSearch() {
        cancelGlobalSearchDebounce()
        guard globalSearchScope.allowsLiveSearch else { return }
        let query = globalSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard query.count >= 2 else { return }
        globalSearchDebounceTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 280_000_000)
            guard !Task.isCancelled, let self else { return }
            let current = self.globalSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
            guard current == query else { return }
            self.submitGlobalSearch()
        }
    }

    private func cancelGlobalSearchDebounce() {
        globalSearchDebounceTask?.cancel()
        globalSearchDebounceTask = nil
    }

    private func updateContentSearchPowerPolicy() {
        let processInfo = ProcessInfo.processInfo
        let thermalPressure = processInfo.thermalState == .serious
            || processInfo.thermalState == .critical
        let paused = processInfo.isLowPowerModeEnabled || thermalPressure
        let core = self.core
        Task.detached(priority: .utility) {
            core.setContentSearchPaused(paused: paused)
        }
    }

    func clearGlobalSearch() {
        cancelGlobalSearchDebounce()
        globalSearchGeneration &+= 1
        contentSearchGeneration &+= 1
        capability.cancelAllSearches()
        globalSearchLoading = false
        contentSearchLoading = false
        globalSearch = nil
        contentSearch = nil
        globalSearchText = ""
    }

    private func applyColumnSearchResult(_ result: DirectorySearchDto, path: String) {
        guard let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.firstIndex(where: { $0.path == path }) else {
            return
        }
        let entries = result.entries.map(BrowserEntry.init(dto:))
        tabs[tabIndex].columns[columnIndex].setSearchResults(
            query: result.query,
            entries: entries,
            truncated: result.truncated
        )
        errorMessage = nil
    }

    private func clearColumnSearchResults(for path: String) {
        guard let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.firstIndex(where: { $0.path == path }) else {
            return
        }
        tabs[tabIndex].columns[columnIndex].clearSearchResults()
    }

    private func columnQuery(for path: String) -> String? {
        columns.first(where: { $0.path == path })?.searchQuery
    }

    private func cancelColumnSearchDebounce() {
        columnSearchDebounceTask?.cancel()
        columnSearchDebounceTask = nil
    }

    private func resetColumnSearchRequest() {
        columnSearchGeneration &+= 1
        columnSearchLoading = false
        capability.cancelAllSearches()
    }

    private func resetColumnSearchUI() {
        cancelColumnSearchDebounce()
        resetColumnSearchRequest()
        activeColumnSearchPath = nil
        columnSearchText = ""
        columnSearchSelectionPath = nil
        clearGlobalSearch()
    }

    func navigateUp() {
        let parent = URL(fileURLWithPath: currentPath).deletingLastPathComponent().path
        if parent != currentPath {
            loadRoot(parent)
        }
    }

    func focusAddress() {
        focusedAddressRequest += 1
    }

    func focusGlobalSearch() {
        focusedGlobalSearchRequest += 1
    }

    func refresh() {
        if hasGlobalSearchActivity {
            submitGlobalSearch()
            reloadVolumes()
            return
        }
        if let path = activeColumnSearchPath {
            let query = columnSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
            if !query.isEmpty {
                // File operations call refresh; rerun the active query so the
                // result list reflects the new directory contents.
                refreshVisibleColumns()
                startColumnSearch(path: path, query: query)
                return
            }
        }
        refreshVisibleColumns()
    }

    func syncColumnDirectoryWatchers() {
        columnDirectoryWatcher.update(paths: columns.map(\.path))
    }

    private func directoryContentsDidChange() {
        scheduleAutomaticColumnRefresh()
    }

    private func scheduleAutomaticColumnRefresh() {
        guard let tabIndex = activeTabIndex, !tabs[tabIndex].columns.isEmpty else {
            return
        }

        let tabID = tabs[tabIndex].id
        let indexedPaths = tabs[tabIndex].columns.enumerated().compactMap {
            index, column in column.loadError == nil ? (index, column.path) : nil
        }
        guard !indexedPaths.isEmpty else { return }
        let paths = indexedPaths.map(\.1)
        let capability = self.capability
        columnAutoRefreshGeneration &+= 1
        let generation = columnAutoRefreshGeneration
        columnAutoRefreshTask?.cancel()
        columnAutoRefreshTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 80_000_000)
            guard !Task.isCancelled, let self else { return }

            let listings = await Task.detached(priority: .utility) {
                paths.map { path in
                    try? capability.filesList(
                        path: path,
                        sortBy: "name",
                        ascending: true,
                        limit: 160
                    )
                }
            }.value
            guard !Task.isCancelled,
                  self.columnAutoRefreshGeneration == generation,
                  self.activeTabID == tabID,
                  let currentIndex = self.activeTabIndex,
                  self.tabs[currentIndex].columns.enumerated().compactMap({
                      index, column in column.loadError == nil ? (index, column.path) : nil
                  }).map(\.1) == paths else {
                return
            }

            var changed = false
            for (position, listing) in listings.enumerated()
            where indexedPaths.indices.contains(position) {
                let index = indexedPaths[position].0
                guard let listing,
                      self.tabs[currentIndex].columns.indices.contains(index),
                      self.tabs[currentIndex].columns[index].path == listing.path else {
                    continue
                }
                let column = self.tabs[currentIndex].columns[index]
                self.tabs[currentIndex].columns[index].updateListing(
                    entries: listing.entries.map(BrowserEntry.init(dto:)),
                    skipped: listing.skipped,
                    gitAvailable: listing.gitAvailable,
                    svnAvailable: listing.svnAvailable
                )
                let updated = self.tabs[currentIndex].columns[index]
                changed = changed
                    || column.directoryEntries != updated.directoryEntries
                    || column.skipped != updated.skipped
                    || column.gitAvailable != updated.gitAvailable
                    || column.svnAvailable != updated.svnAvailable
            }

            if changed {
                self.trimColumnsAfterMissingSelection(tabIndex: currentIndex)
            }
            self.syncColumnDirectoryWatchers()
        }
    }

    private func trimColumnsAfterMissingSelection(tabIndex: Int) {
        guard tabs.indices.contains(tabIndex) else { return }
        var keepCount = tabs[tabIndex].columns.count
        for index in 1..<tabs[tabIndex].columns.count {
            let childPath = tabs[tabIndex].columns[index].path
            let parentColumn = tabs[tabIndex].columns[index - 1]
            let keepsChild = parentColumn.selectedPath == childPath
                && parentColumn.entries.contains { $0.path == childPath && $0.isDirectory }
            if !keepsChild {
                keepCount = index
                break
            }
        }
        if keepCount < tabs[tabIndex].columns.count {
            tabs[tabIndex].columns.removeSubrange(keepCount..<tabs[tabIndex].columns.count)
        }
    }

    func reloadVolumes() {
        let core = self.core
        Task { [weak self] in
            let volumes = await Task.detached(priority: .userInitiated) {
                core.devices().volumes
            }.value
            guard let self, !Task.isCancelled else { return }
            self.volumes = volumes
        }
    }

    // MARK: - Git

    func isGitAvailable(forEntryPath path: String) -> Bool {
        let parent = (path as NSString).deletingLastPathComponent
        return columns.contains { $0.gitAvailable && $0.path == parent }
    }

    func gitPathSummary(path: String) async -> GitPathSummaryDto? {
        let core = self.core
        return try? await Task.detached(priority: .utility) {
            try core.gitPathSummary(path: path)
        }.value
    }

    func gitRepositoryRoot(path: String) async -> String? {
        let capability = self.capability
        return await Task.detached(priority: .utility) {
            capability.gitRepositoryRoot(path: path)
        }.value
    }

    func loadGitClientWindowState(repositoryRoot: String) -> GitClientWindowSessionDto? {
        capability.loadGitClientWindowState(repositoryRoot: repositoryRoot)
    }

    func saveGitClientWindowState(_ state: GitClientWindowSessionDto) {
        do {
            try capability.saveGitClientWindowState(state)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func runGitOperationControl(
        path: String,
        control: GitOperationControlDto
    ) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.runGitOperationControl(path: path, control: control)
        }.value
    }

    func runVcsOperationCancellable(
        operation: VcsOperationDto,
        path: String,
        cancellation: VcsCancellation
    ) async throws -> String {
        let capability = self.capability
        let core = self.core
        let message = try await Task.detached(priority: .userInitiated) {
            switch vcsShortcutDispatch(for: operation) {
            case .legacyCancellable:
                return try core.runVcsOperationCancellable(
                    tool: .git,
                    operation: operation,
                    path: path,
                    cancellation: cancellation
                )
            case .capability:
                return try capability.runVcsShortcut(
                    tool: .git,
                    operation: operation,
                    path: path,
                    cancellation: cancellation
                )
            }
        }.value
        refresh()
        return message
    }

    func gitFileDiff(path: String) async throws -> [GitDiffLineDto] {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitFileDiff(path: path)
        }.value
    }

    func gitCommitState(path: String) async throws -> GitCommitStateDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCommitState(path: path)
        }.value
    }

    func gitCommit(options: GitCommitOptionsDto) async throws -> GitCommitResultDto {
        let capability = self.capability
        let result = try await Task.detached(priority: .userInitiated) {
            try capability.gitCommit(options: options)
        }.value
        errorMessage = nil
        refresh()
        return result
    }

    func gitRepositoryChanges(
        path: String,
        includeIgnored: Bool
    ) async throws -> GitRepositoryChangesDto {
        let capability = self.capability
        return try await Task.detached(priority: .userInitiated) {
            try capability.gitStatus(repository: path, includeIgnored: includeIgnored)
        }.value
    }

    func gitChangesDiff(
        repositoryRoot: String,
        path: String,
        scope: GitDiffScopeDto
    ) async throws -> GitFileChangesDiffDto {
        let capability = self.capability
        return try await Task.detached(priority: .userInitiated) {
            try capability.gitChangesDiff(
                repositoryRoot: repositoryRoot,
                path: path,
                scope: scope
            )
        }.value
    }

    func gitStageLines(
        repositoryRoot: String,
        path: String,
        selections: [GitLineSelectionDto]
    ) async throws -> GitChangeOperationResultDto {
        let core = self.core
        let result = try await Task.detached(priority: .userInitiated) {
            try core.gitStageLines(
                repositoryRoot: repositoryRoot,
                path: path,
                selections: selections
            )
        }.value
        refresh()
        return result
    }

    func gitUnstageLines(
        repositoryRoot: String,
        path: String,
        selections: [GitLineSelectionDto]
    ) async throws -> GitChangeOperationResultDto {
        let core = self.core
        let result = try await Task.detached(priority: .userInitiated) {
            try core.gitUnstageLines(
                repositoryRoot: repositoryRoot,
                path: path,
                selections: selections
            )
        }.value
        refresh()
        return result
    }

    func gitDiscardLines(
        repositoryRoot: String,
        path: String,
        selections: [GitLineSelectionDto]
    ) async throws -> GitChangeOperationResultDto {
        let core = self.core
        let result = try await Task.detached(priority: .userInitiated) {
            try core.gitDiscardLines(
                repositoryRoot: repositoryRoot,
                path: path,
                selections: selections
            )
        }.value
        refresh()
        return result
    }

    func gitStagePaths(
        repositoryRoot: String,
        paths: [String]
    ) async throws -> GitChangeOperationResultDto {
        let capability = self.capability
        let result = try await Task.detached(priority: .userInitiated) {
            try capability.gitStagePaths(repositoryRoot: repositoryRoot, paths: paths)
        }.value
        refresh()
        return result
    }

    func gitUnstagePaths(
        repositoryRoot: String,
        paths: [String]
    ) async throws -> GitChangeOperationResultDto {
        let capability = self.capability
        let result = try await Task.detached(priority: .userInitiated) {
            try capability.gitUnstagePaths(repositoryRoot: repositoryRoot, paths: paths)
        }.value
        refresh()
        return result
    }

    func gitDiscardPaths(
        repositoryRoot: String,
        paths: [String]
    ) async throws -> GitChangeOperationResultDto {
        let core = self.core
        let result = try await Task.detached(priority: .userInitiated) {
            try core.gitDiscardPaths(repositoryRoot: repositoryRoot, paths: paths)
        }.value
        refresh()
        return result
    }

    func gitAddToGitignore(
        repositoryRoot: String,
        path: String,
        pattern: String?,
        localExclude: Bool
    ) async throws -> String {
        let core = self.core
        let message = try await Task.detached(priority: .userInitiated) {
            try core.gitAddToGitignore(
                repositoryRoot: repositoryRoot,
                path: path,
                pattern: pattern,
                localExclude: localExclude
            )
        }.value
        refresh()
        return message
    }

    func gitDiff(request: GitDiffRequestDto) async throws -> GitDiffDocumentDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitDiff(request: request)
        }.value
    }

    /// Runs a Git or SVN operation, refreshes the columns, and returns the
    /// status message for the caller to show.
    @discardableResult
    func runVcsOperation(
        tool: VcsToolDto,
        operation: VcsOperationDto,
        path: String
    ) async -> String {
        let capability = self.capability
        do {
            let message = try await Task.detached(priority: .userInitiated) {
                try capability.runVcsShortcut(tool: tool, operation: operation, path: path)
            }.value
            errorMessage = nil
            refresh()
            return message
        } catch {
            errorMessage = error.localizedDescription
            return error.localizedDescription
        }
    }

    func gitOperationStatus(path: String) async throws -> GitRepositoryStatusDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitOperationStatus(path: path)
        }.value
    }

    func gitStashList(path: String) async throws -> [GitStashEntryDto] {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashList(path: path)
        }.value
    }

    func gitStashDiff(path: String, index: UInt32) async throws -> [GitDiffLineDto] {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashDiff(path: path, index: index)
        }.value
    }

    func gitStashSave(
        path: String,
        message: String?,
        includeUntracked: Bool,
        keepIndex: Bool,
        paths: [String]
    ) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashSave(
                path: path,
                message: message,
                includeUntracked: includeUntracked,
                keepIndex: keepIndex,
                paths: paths
            )
        }.value
    }

    func gitStashApply(path: String, index: UInt32) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashApply(path: path, index: index)
        }.value
    }

    func gitStashPop(path: String, index: UInt32) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashPop(path: path, index: index)
        }.value
    }

    func gitStashDrop(path: String, index: UInt32, confirmed: Bool) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashDrop(path: path, index: index, confirmed: confirmed)
        }.value
    }

    func gitStashClear(path: String, confirmed: Bool) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashClear(path: path, confirmed: confirmed)
        }.value
    }

    func gitStashBranch(
        path: String,
        index: UInt32,
        branch: String
    ) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitStashBranch(path: path, index: index, branch: branch)
        }.value
    }

    func gitReset(
        path: String,
        mode: GitResetModeDto,
        target: String,
        confirmed: Bool
    ) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitReset(path: path, mode: mode, target: target, confirmed: confirmed)
        }.value
    }

    func gitRevert(path: String, commits: [String]) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitRevert(path: path, commits: commits)
        }.value
    }

    func gitRevertContinue(path: String) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitRevertContinue(path: path)
        }.value
    }

    func gitRevertAbort(path: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitRevertAbort(path: path)
        }.value
    }

    func gitCherryPick(path: String, commits: [String]) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCherryPick(path: path, commits: commits)
        }.value
    }

    func gitCherryPickContinue(path: String) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCherryPickContinue(path: path)
        }.value
    }

    func gitCherryPickSkip(path: String) async throws -> GitCommandOutcomeDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCherryPickSkip(path: path)
        }.value
    }

    func gitCherryPickAbort(path: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCherryPickAbort(path: path)
        }.value
    }

    func gitLogText(path: String) async throws -> String {
        let capability = self.capability
        return try await Task.detached(priority: .userInitiated) {
            try capability.vcsQueryText(tool: .git, path: path, query: .log)
        }.value
    }

    func gitLogContext(path: String) async throws -> GitLogContextDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitLogContext(path: path)
        }.value
    }

    func gitGraphContext(
        repositoryPath: String,
        scope: GitGraphScopeDto
    ) async throws -> GitGraphContextDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitGraphContext(repositoryPath: repositoryPath, scope: scope)
        }.value
    }

    func gitGraphPage(
        repositoryPath: String,
        scope: GitGraphScopeDto,
        filter: GitLogFilterDto,
        cursor: String?,
        pageSize: UInt32
    ) async throws -> GitLogPageDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitGraphPage(
                repositoryPath: repositoryPath,
                scope: scope,
                filter: filter,
                cursor: cursor,
                pageSize: pageSize
            )
        }.value
    }

    func gitGraphCommitDetails(
        repositoryPath: String,
        scope: GitGraphScopeDto,
        hash: String
    ) async throws -> GitCommitDetailsDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitGraphCommitDetails(
                repositoryPath: repositoryPath,
                scope: scope,
                hash: hash
            )
        }.value
    }

    func gitGraphCommitTree(
        repositoryPath: String,
        scope: GitGraphScopeDto,
        hash: String
    ) async throws -> [GitTreeEntryDto] {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitGraphCommitTree(
                repositoryPath: repositoryPath,
                scope: scope,
                hash: hash
            )
        }.value
    }

    func gitGraphFileHistory(
        repositoryPath: String,
        relativePath: String,
        cursor: String?,
        pageSize: UInt32
    ) async throws -> GitLogPageDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitGraphFileHistory(
                repositoryPath: repositoryPath,
                relativePath: relativePath,
                cursor: cursor,
                pageSize: pageSize
            )
        }.value
    }

    func gitLogPage(
        path: String,
        filter: GitLogFilterDto,
        cursor: String?,
        pageSize: UInt32
    ) async throws -> GitLogPageDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitLogPage(
                path: path,
                filter: filter,
                cursor: cursor,
                pageSize: pageSize
            )
        }.value
    }

    func gitCommitDetails(path: String, hash: String) async throws -> GitCommitDetailsDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCommitDetails(path: path, hash: hash)
        }.value
    }

    func gitCommitTree(path: String, hash: String) async throws -> [GitTreeEntryDto] {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCommitTree(path: path, hash: hash)
        }.value
    }

    func gitFileHistory(
        path: String,
        relativePath: String,
        cursor: String?,
        pageSize: UInt32
    ) async throws -> GitLogPageDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitFileHistory(
                path: path,
                relativePath: relativePath,
                cursor: cursor,
                pageSize: pageSize
            )
        }.value
    }

    func openGitLog(path: String, scope: GitGraphScopeDto = .repository) {
        KiteGitLogWindowController.show(model: self, path: path, scope: scope)
    }

    func gitHeadSummary(path: String) async -> GitHeadSummaryDto? {
        let core = self.core
        return try? await Task.detached(priority: .utility) {
            try core.gitHeadSummary(path: path)
        }.value
    }

    func gitBranchSnapshot(path: String) async throws -> GitBranchSnapshotDto {
        let core = self.core
        return try await Task.detached(priority: .utility) {
            try core.gitBranchSnapshot(path: path)
        }.value
    }

    func gitCheckout(
        path: String,
        target: String,
        kind: GitRefKindDto,
        dirtyPolicy: GitDirtyPolicyDto
    ) async throws -> String {
        let core = self.core
        let message = try await Task.detached(priority: .userInitiated) {
            try core.gitCheckout(
                path: path,
                target: target,
                kind: kind,
                dirtyPolicy: dirtyPolicy
            )
        }.value
        refresh()
        return message
    }

    func gitCreateBranch(path: String, name: String, startPoint: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCreateBranch(path: path, name: name, startPoint: startPoint)
        }.value
    }

    func gitRenameBranch(path: String, oldName: String, newName: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitRenameBranch(path: path, oldName: oldName, newName: newName)
        }.value
    }

    func gitDeleteLocalBranch(path: String, name: String, force: Bool) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitDeleteLocalBranch(path: path, name: name, force: force)
        }.value
    }

    func gitDeleteLocalBranches(path: String, names: [String], force: Bool) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitDeleteLocalBranches(path: path, names: names, force: force)
        }.value
    }

    func gitDeleteRemoteBranch(path: String, remote: String, branch: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitDeleteRemoteBranch(path: path, remote: remote, branch: branch)
        }.value
    }

    func gitSetBranchUpstream(
        path: String,
        branch: String,
        upstream: String?
    ) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitSetBranchUpstream(path: path, branch: branch, upstream: upstream)
        }.value
    }

    func gitCompareBranches(path: String, base: String, head: String) async throws -> GitCompareResultDto {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCompareBranches(path: path, base: base, head: head)
        }.value
    }

    func gitCreateTag(
        path: String,
        name: String,
        target: String,
        annotated: Bool,
        message: String?
    ) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCreateTag(
                path: path,
                name: name,
                target: target,
                annotated: annotated,
                message: message
            )
        }.value
    }

    func gitDeleteTag(path: String, name: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitDeleteTag(path: path, name: name)
        }.value
    }

    func gitPushTag(path: String, remote: String, name: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitPushTag(path: path, remote: remote, name: name)
        }.value
    }

    func gitDeleteRemoteTag(path: String, remote: String, name: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitDeleteRemoteTag(path: path, remote: remote, name: name)
        }.value
    }

    func gitCreateWorktree(path: String, destination: String, branch: String) async throws -> String {
        let core = self.core
        return try await Task.detached(priority: .userInitiated) {
            try core.gitCreateWorktree(path: path, destination: destination, branch: branch)
        }.value
    }

    /// Writes the log to a temporary file and opens it, matching the Windows
    /// fallback when no external log viewer is installed.
    func openVcsLog(tool: VcsToolDto, path: String) async {
        let capability = self.capability
        do {
            let text = try await Task.detached(priority: .userInitiated) {
                try capability.vcsQueryText(tool: tool, path: path, query: .log)
            }.value
            let label = tool == .git ? "git" : "svn"
            let file = FileManager.default.temporaryDirectory
                .appendingPathComponent("kite-\(label)-log-\(UUID().uuidString).txt")
            try "\(label.uppercased()) 日志\n目标：\(path)\n\n\(text)\n"
                .write(to: file, atomically: true, encoding: .utf8)
            KitePlatform.open(file.path)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func openVcsDiff(tool: VcsToolDto, path: String) async {
        let capability = self.capability
        do {
            let text = try await Task.detached(priority: .userInitiated) {
                try capability.vcsQueryText(tool: tool, path: path, query: .diff)
            }.value
            let label = tool == .git ? "git" : "svn"
            let file = FileManager.default.temporaryDirectory
                .appendingPathComponent("kite-\(label)-diff-\(UUID().uuidString).diff")
            try text.write(to: file, atomically: true, encoding: .utf8)
            KitePlatform.open(file.path)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func copyFile(_ path: String) {
        copyFiles([path])
    }

    func copyFiles(_ paths: [String]) {
        KitePlatform.writeFilePasteboard(paths, cut: false)
        errorMessage = nil
    }

    func cutFile(_ path: String) {
        cutFiles([path])
    }

    func cutFiles(_ paths: [String]) {
        KitePlatform.writeFilePasteboard(paths, cut: true)
        errorMessage = nil
    }

    func pasteFiles(into directory: String) {
        let paths = KitePlatform.filePasteboardPaths()
        guard !paths.isEmpty else {
            errorMessage = "剪贴板中没有文件。"
            return
        }
        let moveFiles = KitePlatform.filePasteboardIsCut()
        let request: KiteFileOperationRequest = moveFiles
            ? .move(paths: paths, destination: directory)
            : .copy(paths: paths, destination: directory)
        runFileOperation(request) { [weak self] result in
            guard let self else { return }
            if moveFiles {
                self.updateCutClipboard(result: result)
            }
            self.refreshVisibleColumns()
            self.applyFileOperationFeedback(result)
        }
    }

    func copyTo(path: String) {
        copyTo(paths: [path])
    }

    func copyTo(paths: [String]) {
        guard let destination = KitePlatform.chooseDirectory(prompt: "拷贝到这里") else {
            return
        }
        transferPaths(paths, to: destination, moveFiles: false)
    }

    func compress(_ path: String, format: String) {
        runArchiveOperation(.compress(format: format), source: path)
    }

    func extract(_ path: String, to directory: String? = nil) {
        runArchiveOperation(.extract(directory: directory), source: path)
    }

    private func runArchiveOperation(_ operation: KiteArchiveOperation, source: String) {
        let progress = KiteArchiveProgressWindowController.show(
            capability: capability,
            operation: operation,
            source: source
        )
        Task {
            while progress.outcome == nil {
                try? await Task.sleep(for: .milliseconds(100))
            }
            switch progress.outcome {
            case .success:
                errorMessage = nil
                refreshVisibleColumns()
            case .cancelled:
                errorMessage = nil
            case .failure(let message):
                errorMessage = message
            case nil:
                break
            }
        }
    }

    func extractTo(_ path: String) {
        guard let destination = KitePlatform.chooseDirectory(prompt: "解压到这里") else {
            return
        }
        extract(path, to: destination)
    }

    func dragPaths(column index: Int, entry: BrowserEntry) -> [String] {
        guard columns.indices.contains(index) else { return [entry.path] }
        let column = columns[index]
        guard column.selectedPaths.contains(entry.path),
              column.selectedPaths.count > 1 else {
            return [entry.path]
        }
        return column.entries
            .filter { column.selectedPaths.contains($0.path) }
            .map(\.path)
    }

    func handleFileDrop(_ providers: [NSItemProvider], destination: String) {
        let copiesInternalDrop = NSEvent.modifierFlags.contains(.option)
        KitePlatform.loadDroppedFilePaths(from: providers) { [weak self] paths, isInternal in
            Task { @MainActor in
                guard let self, !paths.isEmpty else { return }
                guard isInternal else {
                    self.transferPaths(paths, to: destination, moveFiles: false)
                    return
                }

                switch KiteFileDragProvider.internalDragOperation(
                    copyRequested: copiesInternalDrop
                ) {
                case .cut:
                    self.cutFiles(paths)
                case .copy:
                    self.copyFiles(paths)
                }
                self.pasteFiles(into: destination)
            }
        }
    }

    private func transferPaths(_ paths: [String], to directory: String, moveFiles: Bool) {
        var seen = Set<String>()
        let paths = paths.filter { seen.insert($0).inserted }
        guard !paths.isEmpty else { return }
        let request: KiteFileOperationRequest = moveFiles
            ? .move(paths: paths, destination: directory)
            : .copy(paths: paths, destination: directory)
        runFileOperation(request) { [weak self] result in
            guard let self else { return }
            self.revealDropDestination(directory)
            self.applyFileOperationFeedback(result)
        }
    }

    private func runFileOperation(
        _ request: KiteFileOperationRequest,
        completion: @escaping (FileOperationResultDto) -> Void
    ) {
        let state = KiteFileOperationWindowController.show(request: request)
        let monitor = state.monitor
        let capability = self.capability
        Task {
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    try request.run(capability: capability, monitor: monitor)
                }.value
                state.finish(.success(result))
                completion(result)
            } catch {
                state.finish(.failure(message: error.localizedDescription))
                let failed = FileOperationResultDto(
                    cancelled: false,
                    items: request.paths.map {
                        FileOperationItemDto(
                            source: $0,
                            destination: request.destination,
                            status: .failed,
                            error: error.localizedDescription
                        )
                    }
                )
                completion(failed)
            }
        }
    }

    private func updateCutClipboard(result: FileOperationResultDto) {
        let remaining = result.items
            .filter { $0.status != .completed }
            .map(\.source)
        if remaining.isEmpty {
            KitePlatform.clearFilePasteboard()
        } else {
            KitePlatform.writeFilePasteboard(remaining, cut: true)
        }
    }

    private func applyFileOperationFeedback(_ result: FileOperationResultDto) {
        if result.cancelled {
            errorMessage = nil
            return
        }
        let failed = result.items.filter { $0.status == .failed }
        guard !failed.isEmpty else {
            errorMessage = nil
            return
        }
        let first = failed.first?.error ?? "文件操作失败"
        errorMessage = "\(failed.count) 项未完成：\(first)"
    }

    private func revealDropDestination(_ directory: String) {
        let current = URL(fileURLWithPath: currentPath).standardizedFileURL
        let destination = URL(fileURLWithPath: directory).standardizedFileURL
        if current.path == destination.path {
            refresh()
        } else {
            loadRoot(destination.path)
        }
    }

    private func refreshVisibleColumns() {
        prefetchedDirectoryListings.removeAll(keepingCapacity: true)
        prefetchedDirectoryOrder.removeAll(keepingCapacity: true)
        guard let tabIndex = activeTabIndex,
              !tabs[tabIndex].columns.isEmpty else {
            return
        }

        let tabID = tabs[tabIndex].id
        let indexedPaths = tabs[tabIndex].columns.enumerated().compactMap {
            index, column in column.loadError == nil ? (index, column.path) : nil
        }
        guard !indexedPaths.isEmpty else { return }
        let paths = indexedPaths.map(\.1)
        let capability = self.capability
        let core = self.core
        columnRefreshGeneration &+= 1
        let generation = columnRefreshGeneration
        columnRefreshTask?.cancel()
        PerformanceTrace.mark("macos.column_refresh_start")

        columnRefreshTask = Task { [weak self] in
            let result: Result<([(DirectoryListingDto, [BrowserEntry])], [VolumeDto]), Error> =
                await Task.detached(priority: .utility) {
                    Result {
                        let listings = try paths.map {
                            try capability.filesList(
                                path: $0,
                                sortBy: "name",
                                ascending: true,
                                limit: 160
                            )
                        }
                        let prepared = listings.map { listing in
                            (listing, listing.entries.map(BrowserEntry.init(dto:)))
                        }
                        return (prepared, core.devices().volumes)
                    }
                }.value

            guard let self else { return }
            guard !Task.isCancelled,
                  self.columnRefreshGeneration == generation,
                  self.activeTabID == tabID,
                  let currentTabIndex = self.activeTabIndex,
                  self.tabs[currentTabIndex].columns.enumerated().compactMap({
                      index, column in column.loadError == nil ? (index, column.path) : nil
                  }).map(\.1) == paths else {
                PerformanceTrace.mark("macos.column_refresh_discarded")
                return
            }

            switch result {
            case .success(let (listings, volumes)):
                var refreshedColumns = self.tabs[currentTabIndex].columns
                for (position, prepared) in listings.enumerated()
                where indexedPaths.indices.contains(position) {
                    let index = indexedPaths[position].0
                    guard refreshedColumns.indices.contains(index) else { continue }
                    let (listing, entries) = prepared
                    refreshedColumns[index].updateListing(
                        entries: entries,
                        skipped: listing.skipped,
                        gitAvailable: listing.gitAvailable,
                        svnAvailable: listing.svnAvailable,
                        totalEntries: listing.totalEntries
                    )
                }
                self.tabs[currentTabIndex].columns = refreshedColumns
                self.volumes = volumes
                self.errorMessage = nil
                PerformanceTrace.mark("macos.column_refresh_end")
            case .failure(let error):
                self.errorMessage = error.localizedDescription
                PerformanceTrace.mark("macos.column_refresh_failed")
            }

            self.columnRefreshTask = nil
            self.syncColumnDirectoryWatchers()
        }
    }

    func moveToTrash(_ entry: BrowserEntry) {
        moveToTrash(entries: [entry])
    }

    func moveToTrash(entries: [BrowserEntry]) {
        moveToTrash(paths: entries.map(\.path))
    }

    func moveToTrash(path: String) {
        moveToTrash(paths: [path])
    }

    func moveToTrash(paths: [String]) {
        guard !paths.isEmpty else { return }
        runFileOperation(.recycle(paths: paths)) { [weak self] result in
            guard let self else { return }
            var destination = self.currentPath
            for item in result.items where item.status == .completed {
                destination = self.pathAfterRecycle(destination, removed: item.source)
            }
            if result.items.contains(where: { $0.status == .completed }) || result.cancelled {
                self.loadRoot(destination)
            }
            self.applyFileOperationFeedback(result)
        }
    }

    func createFolder(in directory: String) {
        guard let name = KitePlatform.promptForName(
            title: "新建文件夹",
            message: "在“\(columnTitle(for: directory))”中创建文件夹。",
            defaultValue: ""
        ) else {
            return
        }
        do {
            try KitePlatform.createFolder(in: directory, name: name)
            refresh()
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func createFile(in directory: String) {
        guard let name = KitePlatform.promptForName(
            title: "新建文件",
            message: "在“\(columnTitle(for: directory))”中创建空文件。",
            defaultValue: ""
        ) else {
            return
        }
        do {
            try KitePlatform.createFile(in: directory, name: name)
            refresh()
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func addFavorite(path: String, name: String, isDirectory: Bool) {
        do {
            _ = try core.addFavorite(path: path, name: name, isDirectory: isDirectory)
            favorites = core.favorites()
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func isFavorite(path: String) -> Bool {
        favorite(at: path) != nil
    }

    func toggleFavorite(path: String, name: String, isDirectory: Bool) {
        if let favorite = favorite(at: path) {
            removeFavorite(favorite)
        } else {
            addFavorite(path: path, name: name, isDirectory: isDirectory)
        }
    }

    func removeFavorite(_ favorite: FavoriteEntryDto) {
        do {
            _ = try core.removeFavorite(path: favorite.path)
            favorites = core.favorites()
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func favorite(at path: String) -> FavoriteEntryDto? {
        let normalizedPath = URL(fileURLWithPath: path).standardizedFileURL.path
        return favorites.first {
            URL(fileURLWithPath: $0.path).standardizedFileURL.path == normalizedPath
        }
    }

    func openFavorite(_ favorite: FavoriteEntryDto) {
        if favorite.isDirectory {
            loadRoot(favorite.path)
        } else {
            KitePlatform.openPreviewEntry(favorite.path)
        }
    }

    func rename(_ path: String) {
        let source = URL(fileURLWithPath: path).standardizedFileURL
        guard KitePlatform.canModify(path) else {
            errorMessage = "无法重命名此位置。"
            return
        }
        guard let name = KitePlatform.promptForName(
            title: "重命名",
            message: "输入新名称。",
            defaultValue: source.lastPathComponent
        ) else {
            return
        }
        do {
            try KitePlatform.rename(path, to: name)
            let renamed = source.deletingLastPathComponent().appendingPathComponent(name)
            loadRoot(pathAfterRename(currentPath, original: source.path, renamed: renamed.path))
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func setAsDefaultFileViewer() {
        let canSetFolderHandler = KitePlatform.canSetDefaultFolderHandler
        guard confirmFileViewerChange(
            title: canSetFolderHandler ? "设为默认文件夹打开方式？" : "设为默认文件查看器？",
            message: canSetFolderHandler
                ? "Kite 将成为文件夹的默认应用。"
                : "Kite 将处理“在 Finder 中显示”请求。",
            detail: canSetFolderHandler
                ? "Finder 仍将作为系统外壳。"
                : "macOS 26 及更高版本保留 Finder 为默认文件夹应用。",
            action: "继续"
        ) else {
            return
        }
        Task {
            do {
                try await KitePlatform.setKiteAsDefaultFileViewer()
                errorMessage = nil
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    func restoreFinderAsDefaultFileViewer() {
        let canSetFolderHandler = KitePlatform.canSetDefaultFolderHandler
        guard confirmFileViewerChange(
            title: "恢复 Finder？",
            message: canSetFolderHandler
                ? "Finder 将重新成为文件夹的默认应用。"
                : "Finder 将处理“在 Finder 中显示”请求。",
            detail: canSetFolderHandler
                ? "Kite 的其他文件和目录保持不变。"
                : "文件夹双击仍由 Finder 处理。",
            action: "恢复"
        ) else {
            return
        }
        Task {
            do {
                try await KitePlatform.restoreFinderAsDefaultFileViewer()
                errorMessage = nil
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    func checkForUpdates() {
        Task { [weak self] in
            await self?.performUpdateCheck(manual: true)
        }
    }

    private func performUpdateCheck(manual: Bool) async {
        guard !updateInProgress, !automaticUpdateCheckInProgress else { return }
        if updateReadyForInstall {
            if manual, let version = pendingUpdate?.latestVersion {
                updateStatusMessage = preferences.autoUpdate
                    ? "Kite \(version) 已下载并完成校验，将在退出或空闲时自动安装"
                    : "Kite \(version) 已准备好，可安装并重启"
            }
            return
        }
        if !manual {
            guard preferences.autoUpdate, Self.automaticUpdatesAllowed else { return }
            automaticUpdateCheckInProgress = true
        } else {
            updateInProgress = true
            updateCancelRequested = false
            activeUpdateOperationID = nil
            updateStatusMessage = "正在检查 Kite 更新…"
            updateDownload = nil
            updateLatestVersion = nil
            updateReleaseNotes = nil
            updateReadyForInstall = false
            preparedUpdateArtifactPath = nil
            pendingUpdate = nil
            updateRouteUsed = nil
            automaticUpdateDownloadRetryTask?.cancel()
            automaticUpdateDownloadRetryTask = nil
            automaticUpdateDownloadFailures = 0
            errorMessage = nil
        }

        let capability = self.capability
        let priority: TaskPriority = manual ? .userInitiated : .utility
        let channel = preferences.updateChannel
        let downloadRoute = preferences.downloadRoute
        let checked: Result<KiteUpdaterCheck, Error>
        do {
            let update = try await Task.detached(priority: priority) {
                try capability.updaterCheck(channel: channel, downloadRoute: downloadRoute)
            }.value
            checked = .success(update)
        } catch {
            checked = .failure(error)
        }
        if manual {
            updateInProgress = false
        } else {
            automaticUpdateCheckInProgress = false
        }
        guard !Task.isCancelled else { return }

        let checkedAt = Self.currentUnixMilliseconds()
        updatePreferences { $0.updateLastCheckedAtUnixMs = checkedAt }

        switch checked {
        case .failure(let error):
            if manual {
                updateStatusMessage = "Kite 更新检查失败"
                errorMessage = Self.friendlyUpdateError(error)
            }
        case .success(let update):
            updateRouteUsed = update.routeUsed
            guard update.updateAvailable else {
                if manual {
                    updateStatusMessage = "Kite \(update.currentVersion) 已是最新版本"
                }
                return
            }
            pendingUpdate = update
            updateLatestVersion = update.latestVersion
            updateReleaseNotes = summarizedReleaseNotes(update.releaseNotes)
            updateReadyForInstall = false
            preparedUpdateArtifactPath = nil
            automaticUpdateDownloadRetryTask?.cancel()
            automaticUpdateDownloadRetryTask = nil
            automaticUpdateDownloadFailures = 0
            if !update.installSupported {
                updateStatusMessage = "发现 Kite \(update.latestVersion)，当前构建不可自动安装"
            } else if preferences.autoUpdate {
                updateStatusMessage = "正在后台下载 Kite \(update.latestVersion)…"
                await downloadAvailableUpdate(automatic: true)
            } else {
                updateStatusMessage = "发现 Kite \(update.latestVersion) 新版本，可在设置中下载更新"
            }
        }
    }

    func installAvailableUpdate() {
        guard !updateInProgress, let update = pendingUpdate, update.artifact != nil else {
            return
        }
        guard update.installSupported else {
            errorMessage = "当前 Kite 构建不支持自动安装更新。"
            return
        }
        if updateReadyForInstall, preparedUpdateArtifactPath != nil {
            if preferences.autoUpdate {
                manualUpdateInstallRequested = true
                NSApp.terminate(nil)
            } else {
                promptAndInstallPreparedUpdate()
            }
            return
        }
        automaticUpdateDownloadRetryTask?.cancel()
        automaticUpdateDownloadRetryTask = nil
        automaticUpdateDownloadFailures = 0
        Task { [weak self] in
            await self?.downloadAvailableUpdate(automatic: false)
        }
    }

    @MainActor
    private func downloadAvailableUpdate(automatic: Bool) async {
        guard !updateInProgress,
              let update = pendingUpdate,
              let artifact = update.artifact else { return }
        guard update.installSupported else {
            errorMessage = "当前 Kite 构建不支持自动安装更新。"
            return
        }
        updateInProgress = true
        updateCancelRequested = false
        activeUpdateOperationID = nil
        updateStatusMessage = automatic
            ? "正在后台下载 Kite \(update.latestVersion)…"
            : "正在下载 Kite \(update.latestVersion)…"
        updateDownload = UpdateDownloadState(downloadedBytes: 0, totalBytes: artifact.size)
        errorMessage = nil
        defer {
            updateInProgress = false
            activeUpdateOperationID = nil
            updateDownload = nil
            updateCancelRequested = false
        }

        do {
            let capability = self.capability
            let priority: TaskPriority = automatic ? .utility : .userInitiated
            let downloadRoute = preferences.downloadRoute
            var download = try await Task.detached(priority: priority) {
                try capability.updaterDownload(artifact: artifact, downloadRoute: downloadRoute)
            }.value
            download = try await awaitUpdaterTerminal(
                download,
                version: update.latestVersion,
                runningMessage: "正在下载 Kite \(update.latestVersion)…"
            )
            if let route = KiteUpdaterRouteStatus(value: download.result?["route_used"]) {
                updateRouteUsed = route
            }
            guard download.state == "succeeded", let artifactPath = download.destinationPath else {
                throw KiteCapabilityClientError.operationFailed(
                    download.error?.message ?? "更新下载未成功"
                )
            }

            updateStatusMessage = "正在校验 Kite \(update.latestVersion)…"
            var verify = try await Task.detached(priority: priority) {
                try capability.updaterVerify(artifactPath: artifactPath, artifact: artifact)
            }.value
            verify = try await awaitUpdaterTerminal(
                verify,
                version: update.latestVersion,
                runningMessage: "正在校验 Kite \(update.latestVersion)…"
            )
            guard verify.state == "succeeded" else {
                throw KiteCapabilityClientError.operationFailed(
                    verify.error?.message ?? "更新校验未成功"
                )
            }

            preparedUpdateArtifactPath = artifactPath
            updateReadyForInstall = true
            automaticUpdateDownloadRetryTask?.cancel()
            automaticUpdateDownloadRetryTask = nil
            automaticUpdateDownloadFailures = 0
            if automatic && preferences.autoUpdate {
                updateStatusMessage = "Kite \(update.latestVersion) 已下载并完成校验，将在退出或空闲时自动安装"
                scheduleAutomaticUpdateInstallIfReady()
            } else {
                updateStatusMessage = "Kite \(update.latestVersion) 已下载并完成校验，重启以更新"
            }
        } catch {
            updateReadyForInstall = false
            preparedUpdateArtifactPath = nil
            if updateCancelRequested || error is CancellationError {
                automaticUpdateDownloadFailures = 0
                updateStatusMessage = "已取消下载 Kite \(update.latestVersion)"
                errorMessage = nil
            } else if automatic, preferences.autoUpdate {
                automaticUpdateDownloadFailures += 1
                if let delay = Self.automaticUpdateDownloadRetryDelay(
                    failedAttempts: automaticUpdateDownloadFailures
                ) {
                    updateStatusMessage = "Kite 更新下载失败，将在 \(Self.formatAutomaticUpdateDelay(delay)) 后自动重试（\(automaticUpdateDownloadFailures)/\(Self.automaticUpdateDownloadMaxTries)）…"
                    errorMessage = nil
                    scheduleAutomaticUpdateDownloadRetry(after: delay)
                } else {
                    automaticUpdateDownloadFailures = 0
                    updateStatusMessage = "Kite 更新下载多次失败，可在设置中重试"
                    errorMessage = Self.friendlyUpdateError(error)
                }
            } else {
                updateStatusMessage = "Kite 更新下载失败，可在设置中重试"
                errorMessage = Self.friendlyUpdateError(error)
            }
        }
    }

    private static func friendlyUpdateError(_ error: Error) -> String {
        let message = error.localizedDescription
        if message.contains("updater_network_unavailable")
            || message.contains("updater_release_api_unavailable")
            || message.contains("updater_rate_limited")
            || message.contains("updater_transfer_interrupted") {
            return "无法连接 GitHub 更新服务，请检查网络、下载路线或代理后重试。"
        }
        if message.contains("updater_timeout") {
            return "更新操作超时，请稍后重试。"
        }
        if message.contains("updater_checksum_mismatch")
            || message.contains("updater_size_mismatch")
            || message.contains("updater_artifact_changed") {
            return "更新包校验失败，已丢弃该文件，请重试。"
        }
        if message.contains("updater_release_invalid")
            || message.contains("updater_checksum_invalid")
            || message.contains("updater_checksum_missing") {
            return "Kite 更新服务返回了无法识别的数据，请稍后重试。"
        }
        return message
    }

    private static let automaticUpdateDownloadMaxTries = 4
    private static let automaticUpdateDownloadRetryDelays: [UInt64] = [60, 10 * 60, 60 * 60]

    private static func automaticUpdateDownloadRetryDelay(failedAttempts: Int) -> UInt64? {
        guard failedAttempts > 0, failedAttempts < automaticUpdateDownloadMaxTries else {
            return nil
        }
        return automaticUpdateDownloadRetryDelays[min(failedAttempts - 1, automaticUpdateDownloadRetryDelays.count - 1)]
    }

    private static func formatAutomaticUpdateDelay(_ seconds: UInt64) -> String {
        if seconds >= 3600 {
            return "\(seconds / 3600) 小时"
        }
        if seconds >= 60 {
            return "\(seconds / 60) 分钟"
        }
        return "\(seconds) 秒"
    }

    private func scheduleAutomaticUpdateDownloadRetry(after seconds: UInt64) {
        automaticUpdateDownloadRetryTask?.cancel()
        automaticUpdateDownloadRetryTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: seconds * 1_000_000_000)
            guard !Task.isCancelled, let self else { return }
            guard self.preferences.autoUpdate, !self.updateInProgress else { return }
            await self.downloadAvailableUpdate(automatic: true)
        }
    }

    private func promptAndInstallPreparedUpdate() {
        guard !updateInProgress,
              let update = pendingUpdate,
              updateReadyForInstall,
              preparedUpdateArtifactPath != nil else { return }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "安装 Kite \(update.latestVersion)？"
        alert.informativeText = """
        当前版本：\(update.currentVersion)
        目标版本：\(update.latestVersion)
        安装会退出 Kite，并在完成后重新启动。
        """
        alert.addButton(withTitle: "安装并重启")
        alert.addButton(withTitle: "取消")
        guard alert.runModal() == .alertFirstButtonReturn else {
            updateStatusMessage = "已取消安装 Kite \(update.latestVersion)"
            return
        }
        manualUpdateInstallRequested = true
        NSApp.terminate(nil)
    }

    private var hasVisibleApplicationWindow: Bool {
        NSApp.windows.contains { window in
            window.isVisible && window.canBecomeMain
        }
    }

    private var hasUnsavedDocuments: Bool {
        KiteMindmapWindowController.hasUnsavedChanges
            || KiteWorkbenchCommandRouter.shared.hasUnsavedDocuments
            || KitePreviewWindowController.hasUnsavedChanges
    }

    private func scheduleAutomaticUpdateInstallIfReady() {
        automaticUpdateInstallTask?.cancel()
        automaticUpdateInstallTask = nil
        guard preferences.autoUpdate, updateReadyForInstall else { return }
        automaticUpdateInstallTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            guard !Task.isCancelled, let self else { return }
            guard self.preferences.autoUpdate, self.updateReadyForInstall else { return }
            guard !self.updateInProgress else { return }
            guard !self.hasVisibleApplicationWindow, !self.hasUnsavedDocuments else { return }
            self.automaticIdleUpdateRestartRequested = true
            NSApp.terminate(nil)
            self.automaticIdleUpdateRestartRequested = false
        }
    }

    /// Consumes an idle-triggered restart request so the AppKit termination
    /// gate can cancel it if a window opened while the timer was firing.
    func takeAutomaticIdleUpdateRestartRequest() -> Bool {
        let requested = automaticIdleUpdateRestartRequested
        automaticIdleUpdateRestartRequested = false
        return requested
    }

    func hasVisibleApplicationWindowForTermination() -> Bool {
        hasVisibleApplicationWindow
    }

    /// Starts install-and-restart as part of normal termination. The platform
    /// helper waits for Kite to exit, replaces the bundle, and launches the new
    /// version. Returns true when AppKit should use `.terminateLater`.
    func beginAutomaticUpdateForTermination() -> Bool {
        guard updateReadyForInstall,
              !updateInProgress,
              !updateInstallHandedOff,
              pendingUpdate?.artifact != nil,
              preparedUpdateArtifactPath != nil,
              preferences.autoUpdate || manualUpdateInstallRequested else {
            return false
        }
        if updateTerminationInstallInProgress {
            return true
        }
        updateTerminationInstallInProgress = true
        manualUpdateInstallRequested = false
        automaticIdleUpdateRestartRequested = false
        Task { [weak self] in
            guard let self else {
                NSApp.reply(toApplicationShouldTerminate: true)
                return
            }
            _ = await self.performPreparedUpdateInstall()
            self.updateTerminationInstallInProgress = false
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return true
    }

    @MainActor
    private func performPreparedUpdateInstall() async -> Bool {
        guard !updateInProgress,
              let update = pendingUpdate,
              let artifact = update.artifact,
              let artifactPath = preparedUpdateArtifactPath else { return false }
        updateInProgress = true
        updateCancelRequested = false
        activeUpdateOperationID = nil
        updateStatusMessage = "正在准备安装 Kite \(update.latestVersion)…"
        errorMessage = nil
        defer {
            updateInProgress = false
            activeUpdateOperationID = nil
            updateDownload = nil
            updateCancelRequested = false
        }

        do {
            let capability = self.capability
            var install = try await Task.detached(priority: .utility) {
                try capability.updaterInstall(
                    artifactPath: artifactPath,
                    artifact: artifact,
                    confirmedVersion: artifact.version
                )
            }.value
            install = try await awaitUpdaterTerminal(
                install,
                version: update.latestVersion,
                runningMessage: "正在安装 Kite \(update.latestVersion)…"
            )
            guard ["handed_off", "succeeded"].contains(install.state) else {
                throw KiteCapabilityClientError.operationFailed(
                    install.error?.message ?? "更新安装未成功"
                )
            }
            updateInstallHandedOff = true
            updateStatusMessage = "安装助手已接管，Kite 即将退出…"
            return true
        } catch {
            updateStatusMessage = "Kite 更新失败，可在设置中重试"
            errorMessage = Self.friendlyUpdateError(error)
            return false
        }
    }

    func cancelAvailableUpdate() {
        guard updateInProgress, activeUpdateOperationID != nil else { return }
        updateCancelRequested = true
        updateStatusMessage = "正在取消更新操作…"
    }

    func openAvailableUpdateReleaseNotes() {
        guard let update = pendingUpdate else { return }
        let allowedPrefixes = [
            "https://github.com/Nea541/Kite/releases/",
            "https://github.com/wyz541/kite/releases/",
        ]
        guard allowedPrefixes.contains(where: { update.releaseURL.hasPrefix($0) }),
              let url = URL(string: update.releaseURL) else {
            errorMessage = "发布说明地址无效。"
            return
        }
        NSWorkspace.shared.open(url)
    }

    private func awaitUpdaterTerminal(
        _ initial: KiteOperationSnapshot,
        version: String,
        runningMessage: String
    ) async throws -> KiteOperationSnapshot {
        var snapshot = initial
        applyUpdaterSnapshot(snapshot, version: version, runningMessage: runningMessage)
        while !snapshot.isTerminal {
            if updateCancelRequested, !snapshot.cancelRequested {
                let capability = self.capability
                let operationID = snapshot.operationID
                snapshot = try await Task.detached(priority: .userInitiated) {
                    try capability.updaterCancel(operationID: operationID)
                }.value
                applyUpdaterSnapshot(snapshot, version: version, runningMessage: "正在取消更新操作…")
                if snapshot.isTerminal { break }
            }
            try? await Task.sleep(for: .milliseconds(150))
            guard !Task.isCancelled else { throw CancellationError() }
            let capability = self.capability
            let operationID = snapshot.operationID
            let after = snapshot.nextEventSeq
            snapshot = try await Task.detached(priority: .userInitiated) {
                try capability.updaterStatus(
                    operationID: operationID,
                    afterEventSeq: after,
                    waitMs: 1_000
                )
            }.value
            applyUpdaterSnapshot(snapshot, version: version, runningMessage: runningMessage)
        }
        if let error = snapshot.error {
            throw KiteCapabilityClientError.operationFailed(
                error.recovery.map { "\(error.message)\n\($0)" } ?? error.message
            )
        }
        if snapshot.state == "cancelled" {
            throw KiteCapabilityClientError.operationFailed("更新操作已取消")
        }
        if snapshot.state == "timed_out" {
            throw KiteCapabilityClientError.operationFailed("更新操作超时")
        }
        return snapshot
    }

    private func applyUpdaterSnapshot(
        _ snapshot: KiteOperationSnapshot,
        version: String,
        runningMessage: String
    ) {
        activeUpdateOperationID = snapshot.isTerminal ? nil : snapshot.operationID
        if snapshot.progress.unit == "bytes" {
            updateDownload = UpdateDownloadState(
                downloadedBytes: snapshot.progress.completed,
                totalBytes: snapshot.progress.total ?? 0
            )
        }
        switch snapshot.state {
        case "failed", "timed_out":
            updateStatusMessage = snapshot.error?.message ?? "Kite 更新失败"
        case "cancelled":
            updateStatusMessage = "更新操作已取消"
        case "handed_off":
            updateStatusMessage = "安装助手已接管，等待 Kite 退出…"
        case "succeeded":
            updateStatusMessage = "Kite \(version) 更新操作已完成"
        default:
            if let step = snapshot.progress.currentStep, !step.isEmpty,
               snapshot.phase == "verifying" || snapshot.phase == "staging" ||
               snapshot.phase == "waiting_for_exit" || snapshot.phase == "replacing" {
                updateStatusMessage = "正在\(step) Kite \(version)…"
            } else {
                updateStatusMessage = runningMessage
            }
        }
    }

    private func summarizedReleaseNotes(_ notes: String) -> String {
        let normalized = notes
            .split(whereSeparator: \.isNewline)
            .map { String($0).trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
            .joined(separator: "\n")
        if normalized.isEmpty {
            return "GitHub Release 未提供更新说明。"
        }
        let limit = 1600
        guard normalized.count > limit else { return normalized }
        return String(normalized.prefix(limit)) + "\n…"
    }

    func openExternalFolders(_ paths: [String]) {
        for path in paths {
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory),
                  isDirectory.boolValue else {
                continue
            }
            newTab(path: path)
        }
    }

    func revealExternalItems(_ paths: [String]) {
        for path in paths {
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) else {
                continue
            }

            if isDirectory.boolValue {
                newTab(path: path)
                continue
            }

            let parent = URL(fileURLWithPath: path).deletingLastPathComponent().path
            do {
                let tab = try makeTab(path: parent)
                tabs.append(tab)
                activeTabID = tab.id
                if let index = activeTabIndex,
                   let columnIndex = tabs[index].columns.indices.last {
                    tabs[index].columns[columnIndex].select(path: path, mode: .replace)
                }
                errorMessage = nil
                schedulePostNavigationRefresh()
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    func revealInBrowser(path: String) {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory) else {
            errorMessage = "项目已不存在：\(path)"
            return
        }
        if isDirectory.boolValue && URL(fileURLWithPath: path).path == "/" {
            loadRoot(path)
            return
        }

        let parent = URL(fileURLWithPath: path).deletingLastPathComponent().path
        loadRoot(parent)
        guard let tabIndex = activeTabIndex,
              let columnIndex = tabs[tabIndex].columns.indices.last else {
            return
        }
        tabs[tabIndex].columns[columnIndex].select(path: path, mode: .replace)
        errorMessage = nil
    }

    func setActiveWorkbenchTab(_ id: String) {
        guard ["files", "git", "documents"].contains(id) else { return }
        activeWorkbenchTabID = id
    }

    func setWorkbenchDocuments(
        _ documents: [KiteWorkbenchDocumentSession],
        activeDocumentID: String?
    ) {
        let filtered = documents.filter {
            !$0.documentID.isEmpty && !$0.path.isEmpty && !$0.providerID.isEmpty
        }
        workbenchDocuments = filtered
        if let activeDocumentID,
           filtered.contains(where: { $0.documentID == activeDocumentID }) {
            self.activeWorkbenchDocumentID = activeDocumentID
        } else {
            self.activeWorkbenchDocumentID = filtered.first?.documentID
        }
    }

    func saveSession() {
        let savedTabs = tabs.map { tab in
            SessionTabDto(
                currentDirectory: tab.currentPath,
                viewMode: "columns",
                showPathBar: true
            )
        }
        let documentTabs = workbenchDocuments.map { document in
            DocumentTab(
                documentId: document.documentID,
                path: document.path,
                providerId: document.providerID,
                viewState: nil
            )
        }
        let workbenchTabs = [
            WorkbenchTab(
                id: "files",
                kind: .files,
                title: "Files",
                closable: false,
                documents: [],
                activeDocumentTab: nil
            ),
            WorkbenchTab(
                id: "git",
                kind: .git,
                title: "Git",
                closable: false,
                documents: [],
                activeDocumentTab: nil
            ),
            WorkbenchTab(
                id: "documents",
                kind: .documents,
                title: "Documents",
                closable: false,
                documents: documentTabs,
                activeDocumentTab: activeWorkbenchDocumentID
            ),
        ]
        let activeTab = UInt32(activeTabIndex ?? 0)
        let parent = URL(fileURLWithPath: currentPath).deletingLastPathComponent().path
        let gitClientWindows = (try? capability.restoreSession(fallbackDirectory: parent))?
            .gitClientWindows ?? []
        let state = SessionStateDto(
            schemaVersion: Self.sessionSchemaVersion,
            activeTab: activeTab,
            tabs: savedTabs,
            workbenchTabs: workbenchTabs,
            activeWorkbenchTab: activeWorkbenchTabID,
            gitClientWindows: gitClientWindows
        )
        do {
            _ = try capability.saveSession(state)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func restoreWorkbenchState(from state: SessionStateDto) {
        if let active = state.activeWorkbenchTab,
           ["files", "git", "documents"].contains(active) {
            activeWorkbenchTabID = active
        }
        guard let documentsTab = state.workbenchTabs.first(where: {
            $0.kind == .documents
        }) else {
            workbenchDocuments = []
            activeWorkbenchDocumentID = nil
            return
        }
        setWorkbenchDocuments(
            documentsTab.documents.map {
                KiteWorkbenchDocumentSession(
                    documentID: $0.documentId,
                    path: $0.path,
                    providerID: $0.providerId
                )
            },
            activeDocumentID: documentsTab.activeDocumentTab
        )
    }

    private func loadPeripheralStateInBackground() {
        peripheralStateTask?.cancel()
        let core = self.core
        peripheralStateTask = Task { [weak self] in
            let loaded = await Task.detached(priority: .utility) {
                (core.favorites(), core.devices().volumes)
            }.value
            guard !Task.isCancelled, let self else { return }
            self.favorites = loaded.0
            self.volumes = loaded.1
            self.peripheralStateTask = nil
            PerformanceTrace.mark("macos.deferred_metadata_ready")
        }
    }

    private func restoreOrCreateTabs() {
        let fallbackPath = core.defaultDirectory()
        if let performancePath = ProcessInfo.processInfo.environment["KITE_PERF_START_PATH"],
           !performancePath.isEmpty {
            if Self.isDirectory(performancePath) {
                installRestoredTabs(paths: [performancePath], activeIndex: 0)
                return
            }
            errorMessage = "启动路径不存在或不是文件夹：\(performancePath)"
        }
        let restoresSession = preferences.restoreSession
        if restoresSession,
           let state = try? capability.restoreSession(fallbackDirectory: fallbackPath) {
            restoreWorkbenchState(from: state)
            let requestedIndex = min(Int(state.activeTab), max(state.tabs.count - 1, 0))
            let validTabs = state.tabs.enumerated().filter {
                Self.isDirectory($0.element.currentDirectory)
            }
            if !validTabs.isEmpty {
                let requestedPosition = validTabs.firstIndex {
                    $0.offset == requestedIndex
                } ?? min(requestedIndex, validTabs.count - 1)
                installRestoredTabs(
                    paths: validTabs.map { $0.element.currentDirectory },
                    activeIndex: requestedPosition
                )
                return
            }
        }

        installRestoredTabs(paths: [fallbackPath], activeIndex: 0)
        errorMessage = nil
    }

    private func installRestoredTabs(paths: [String], activeIndex: Int) {
        guard !paths.isEmpty else { return }
        tabs = paths.map { placeholderTab(path: $0) }
        let active = min(max(activeIndex, 0), tabs.count - 1)
        activeTabID = tabs[active].id
        errorMessage = nil
        scheduleTabHydration(tabID: tabs[active].id)
        PerformanceTrace.mark("macos.initial_tabs_ready")
    }

    private func placeholderTab(path: String, id: UUID = UUID()) -> BrowserTab {
        let column = BrowserColumn(
            path: path,
            entries: [],
            skipped: 0,
            gitAvailable: false,
            svnAvailable: false,
            isLoading: true,
            rule: storedColumnViewRule(for: path)
        )
        return BrowserTab(
            id: id,
            columns: [column],
            address: path,
            lastOperatedColumnPath: path
        )
    }

    private func scheduleTabHydration(tabID: UUID) {
        guard let tabIndex = tabs.firstIndex(where: { $0.id == tabID }),
              tabs[tabIndex].columns.count == 1,
              tabs[tabIndex].columns[0].isLoading,
              tabHydrationTasks[tabID] == nil else {
            return
        }
        let path = tabs[tabIndex].currentPath
        let capability = self.capability
        tabHydrationGenerations[tabID, default: 0] &+= 1
        let generation = tabHydrationGenerations[tabID, default: 0]
        PerformanceTrace.mark("macos.tab_hydration_start")
        tabHydrationTasks[tabID] = Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Result {
                    try capability.filesList(
                        path: path,
                        sortBy: "name",
                        ascending: true,
                        includeVcs: false,
                        limit: 160
                    )
                }
            }.value
            guard !Task.isCancelled, let self else { return }
            self.tabHydrationTasks[tabID] = nil
            guard self.tabHydrationGenerations[tabID] == generation,
                  let currentIndex = self.tabs.firstIndex(where: { $0.id == tabID }),
                  self.tabs[currentIndex].currentPath == path else {
                PerformanceTrace.mark("macos.tab_hydration_discarded")
                return
            }
            switch result {
            case .success(let listing):
                self.tabs[currentIndex].columns = [self.column(from: listing)]
                self.tabs[currentIndex].address = listing.path
                self.tabs[currentIndex].lastOperatedColumnPath = listing.path
                self.errorMessage = nil
                self.firstContentGeneration &+= 1
                self.syncColumnDirectoryWatchers()
                PerformanceTrace.mark("macos.first_directory_loaded")
                self.loadAncestorColumns(
                    tabID: tabID,
                    path: listing.path,
                    generation: generation
                )
            case .failure(let error):
                self.tabs[currentIndex].columns[0].isLoading = false
                self.errorMessage = error.localizedDescription
                self.firstContentGeneration &+= 1
                PerformanceTrace.mark("macos.first_directory_failed")
            }
        }
    }

    private func loadAncestorColumns(tabID: UUID, path: String, generation: UInt64) {
        let ancestors = ancestorPaths(for: path).dropLast()
        guard !ancestors.isEmpty else {
            schedulePostNavigationRefresh()
            return
        }
        let capability = self.capability
        Task { [weak self] in
            let listings = await Task.detached(priority: .utility) {
                ancestors.compactMap { ancestor in
                    try? capability.filesList(
                        path: ancestor,
                        sortBy: "name",
                        ascending: true,
                        includeVcs: false,
                        limit: 80
                    )
                }
            }.value
            guard !Task.isCancelled, let self else { return }
            guard self.tabHydrationGenerations[tabID] == generation,
                  let currentIndex = self.tabs.firstIndex(where: { $0.id == tabID }),
                  self.tabs[currentIndex].currentPath == path,
                  self.tabs[currentIndex].columns.count == 1 else {
                return
            }
            var columns = listings.map(self.column(from:))
            columns.append(self.tabs[currentIndex].columns[0])
            if columns.count > 1 {
                for index in 0..<(columns.count - 1) {
                    columns[index].select(path: columns[index + 1].path, mode: .replace)
                }
            }
            self.tabs[currentIndex].columns = columns
            self.firstContentGeneration &+= 1
            self.syncColumnDirectoryWatchers()
            self.schedulePostNavigationRefresh()
            PerformanceTrace.mark("macos.ancestor_columns_loaded")
        }
    }

    private func invalidateTabHydration(tabID: UUID) {
        tabHydrationTasks.removeValue(forKey: tabID)?.cancel()
        tabHydrationGenerations[tabID, default: 0] &+= 1
    }

    private static func isDirectory(_ path: String) -> Bool {
        var isDirectory: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory)
            && isDirectory.boolValue
    }

    private func schedulePostNavigationRefresh() {
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(80))
            guard let self, !Task.isCancelled else { return }
            self.refreshVisibleColumns()
        }
    }

    private func makeTab(path: String, id: UUID = UUID()) throws -> BrowserTab {
        let currentListing = try capability.filesList(
            path: path,
            sortBy: "name",
            ascending: true,
            includeVcs: false,
            limit: 160
        )
        var restoredColumns: [BrowserColumn] = []

        for ancestor in ancestorPaths(for: currentListing.path).dropLast() {
            if let listing = try? capability.filesList(
                path: ancestor,
                sortBy: "name",
                ascending: true,
                includeVcs: false,
                limit: 80
            ) {
                restoredColumns.append(column(from: listing))
            }
        }
        restoredColumns.append(column(from: currentListing))

        if restoredColumns.count > 1 {
            for index in 0..<(restoredColumns.count - 1) {
                restoredColumns[index].select(
                    path: restoredColumns[index + 1].path,
                    mode: .replace
                )
            }
        }

        return BrowserTab(
            id: id,
            columns: restoredColumns,
            address: currentListing.path,
            lastOperatedColumnPath: currentListing.path
        )
    }

    private func ancestorPaths(for path: String) -> [String] {
        var current = URL(fileURLWithPath: path).standardizedFileURL
        var paths: [URL] = []
        while true {
            paths.append(current)
            let parent = current.deletingLastPathComponent()
            if parent.path == current.path {
                break
            }
            current = parent
        }
        return paths.reversed().map(\.path)
    }

    private func column(from listing: DirectoryListingDto) -> BrowserColumn {
        BrowserColumn(
            path: listing.path,
            entries: listing.entries.map(BrowserEntry.init(dto:)),
            skipped: listing.skipped,
            gitAvailable: listing.gitAvailable,
            svnAvailable: listing.svnAvailable,
            rule: storedColumnViewRule(for: listing.path),
            totalEntries: listing.totalEntries
        )
    }

    private func storedColumnViewRule(for path: String) -> StoredColumnViewRule {
        let key = normalizedRulePath(path)
        if let rule = storedColumnViewRules.rules[key] {
            return rule
        }
        return storedColumnViewRules.defaultRule.withoutCollapsedGroups
    }

    private func persistColumnViewRule(index: Int) {
        guard let tabIndex = activeTabIndex,
              tabs[tabIndex].columns.indices.contains(index) else {
            return
        }
        let column = tabs[tabIndex].columns[index]
        let rule = column.storedRule
        let pathKey = normalizedRulePath(column.path)
        let defaultRule = rule.withoutCollapsedGroups
        storedColumnViewRules.rules[pathKey] = rule
        storedColumnViewRules.defaultRule = defaultRule
        pruneStoredColumnViewRules()
        for attempt in 0..<3 {
            var next = preferences
            next.defaultColumnRule = defaultRule
            next.columnRules = storedColumnViewRules.rules
            do {
                preferences = try capability.settingsUpdate(next)
                errorMessage = nil
                return
            } catch {
                let message = error.localizedDescription
                if attempt < 2,
                   message.contains("settings_revision_conflict"),
                   let refreshed = try? capability.settingsGet() {
                    preferences = refreshed
                    var mergedRules = refreshed.columnRules
                    for (key, storedRule) in storedColumnViewRules.rules {
                        mergedRules[key] = storedRule
                    }
                    storedColumnViewRules = StoredColumnViewRules(
                        defaultRule: defaultRule,
                        rules: mergedRules
                    )
                    pruneStoredColumnViewRules()
                    continue
                }
                errorMessage = message
                return
            }
        }
    }

    private func normalizedRulePath(_ path: String) -> String {
        URL(fileURLWithPath: path).standardizedFileURL.path
    }

    private func pruneStoredColumnViewRules() {
        let overflow = storedColumnViewRules.rules.count - Self.maxStoredColumnRules
        guard overflow > 0 else { return }
        for key in storedColumnViewRules.rules.keys.sorted().prefix(overflow) {
            storedColumnViewRules.rules.removeValue(forKey: key)
        }
    }

    private func columnTitle(for path: String) -> String {
        let name = URL(fileURLWithPath: path).lastPathComponent
        return name.isEmpty ? path : name
    }

    private func pathAfterRename(_ current: String, original: String, renamed: String) -> String {
        let currentURL = URL(fileURLWithPath: current).standardizedFileURL
        let originalURL = URL(fileURLWithPath: original).standardizedFileURL
        let renamedURL = URL(fileURLWithPath: renamed).standardizedFileURL
        let currentParts = currentURL.pathComponents
        let originalParts = originalURL.pathComponents
        guard currentParts.starts(with: originalParts) else {
            return current
        }
        let suffix = currentParts.dropFirst(originalParts.count)
        return suffix.reduce(renamedURL) { $0.appendingPathComponent($1) }.path
    }

    private func pathAfterRecycle(_ current: String, removed: String) -> String {
        let currentURL = URL(fileURLWithPath: current).standardizedFileURL
        let removedURL = URL(fileURLWithPath: removed).standardizedFileURL
        guard currentURL.pathComponents.starts(with: removedURL.pathComponents) else {
            return current
        }
        return removedURL.deletingLastPathComponent().path
    }

    private func confirmFileViewerChange(
        title: String,
        message: String,
        detail: String,
        action: String
    ) -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = "\(message)\n\(detail)"
        alert.addButton(withTitle: action)
        alert.addButton(withTitle: "取消")
        return alert.runModal() == .alertFirstButtonReturn
    }
}
