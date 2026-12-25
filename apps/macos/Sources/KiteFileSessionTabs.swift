import AppKit
import Combine
import Foundation

enum KiteFileNodeKind: String, CaseIterable, Hashable {
    case volume
    case directory
    case file

    var systemImage: String {
        switch self {
        case .volume: return "externaldrive"
        case .directory: return "folder"
        case .file: return "doc"
        }
    }

    var sortRank: Int {
        switch self {
        case .volume: return 0
        case .directory: return 1
        case .file: return 2
        }
    }
}

struct KiteFileNodeReference: Identifiable, Hashable {
    let url: URL
    let kind: KiteFileNodeKind
    let displayName: String
    let parentDirectoryURL: URL?

    init(
        url: URL,
        kind: KiteFileNodeKind,
        displayName: String? = nil,
        parentDirectoryURL: URL? = nil
    ) {
        let standardizedURL = url.standardizedFileURL
        self.url = standardizedURL
        self.kind = kind
        self.displayName = displayName ?? Self.defaultDisplayName(for: standardizedURL)
        if kind == .file {
            self.parentDirectoryURL = (parentDirectoryURL ?? standardizedURL.deletingLastPathComponent())
                .standardizedFileURL
        } else {
            self.parentDirectoryURL = nil
        }
    }

    var id: String {
        "\(kind.rawValue):\(url.path)"
    }

    var destinationDirectoryURL: URL {
        kind == .file
            ? (parentDirectoryURL ?? url.deletingLastPathComponent()).standardizedFileURL
            : url
    }

    var curtainPath: String {
        Self.compactPath(url.path)
    }

    private static func defaultDisplayName(for url: URL) -> String {
        if url.path == "/" {
            let name = FileManager.default.displayName(atPath: url.path)
            return name.isEmpty ? "Macintosh HD" : name
        }
        let name = FileManager.default.displayName(atPath: url.path)
        return name.isEmpty ? url.lastPathComponent : name
    }

    private static func compactPath(_ path: String) -> String {
        let homePath = FileManager.default.homeDirectoryForCurrentUser.standardizedFileURL.path
        if path == homePath { return "~" }
        if path.hasPrefix(homePath + "/") {
            return "~" + String(path.dropFirst(homePath.count))
        }
        return path
    }
}

struct KiteFileSessionLocation: Equatable {
    let directoryURL: URL
    let selection: KiteFileNodeReference?

    init(directoryURL: URL, selection: KiteFileNodeReference? = nil) {
        self.directoryURL = directoryURL.standardizedFileURL
        self.selection = selection
    }
}

struct KiteFileSessionHistory: Equatable {
    private(set) var backStack: [KiteFileSessionLocation] = []
    private(set) var forwardStack: [KiteFileSessionLocation] = []
    let limit: Int

    init(limit: Int = 64) {
        self.limit = max(1, limit)
    }

    mutating func recordNavigation(from current: KiteFileSessionLocation) {
        backStack.append(current)
        if backStack.count > limit {
            backStack.removeFirst(backStack.count - limit)
        }
        forwardStack.removeAll(keepingCapacity: true)
    }

    mutating func goBack(from current: KiteFileSessionLocation) -> KiteFileSessionLocation? {
        guard let destination = backStack.popLast() else { return nil }
        forwardStack.append(current)
        if forwardStack.count > limit {
            forwardStack.removeFirst(forwardStack.count - limit)
        }
        return destination
    }

    mutating func goForward(from current: KiteFileSessionLocation) -> KiteFileSessionLocation? {
        guard let destination = forwardStack.popLast() else { return nil }
        backStack.append(current)
        if backStack.count > limit {
            backStack.removeFirst(backStack.count - limit)
        }
        return destination
    }
}

struct KiteFileSessionTab: Identifiable, Equatable {
    let id: UUID
    private(set) var folderURL: URL
    private(set) var query: String
    private(set) var selection: KiteFileNodeReference?
    private(set) var history: KiteFileSessionHistory

    init(
        id: UUID = UUID(),
        folderURL: URL,
        query: String = "",
        selection: KiteFileNodeReference? = nil,
        history: KiteFileSessionHistory = KiteFileSessionHistory()
    ) {
        self.id = id
        self.folderURL = folderURL.standardizedFileURL
        self.query = query
        self.selection = selection
        self.history = history
    }

    var title: String {
        let name = FileManager.default.displayName(atPath: folderURL.path)
        return name.isEmpty ? folderURL.lastPathComponent : name
    }

    var location: KiteFileSessionLocation {
        KiteFileSessionLocation(directoryURL: folderURL, selection: selection)
    }

    mutating func updateQuery(_ newQuery: String) {
        guard query != newQuery else { return }
        query = newQuery
    }

    mutating func select(_ node: KiteFileNodeReference?) {
        selection = node
    }

    @discardableResult
    mutating func navigate(to node: KiteFileNodeReference) -> Bool {
        let destination = destinationLocation(for: node)
        guard destination.directoryURL != folderURL || destination.selection != selection else {
            return false
        }
        history.recordNavigation(from: location)
        apply(destination)
        return true
    }

    @discardableResult
    mutating func goBack() -> Bool {
        guard let destination = history.goBack(from: location) else { return false }
        apply(destination)
        return true
    }

    @discardableResult
    mutating func goForward() -> Bool {
        guard let destination = history.goForward(from: location) else { return false }
        apply(destination)
        return true
    }

    private func destinationLocation(for node: KiteFileNodeReference) -> KiteFileSessionLocation {
        KiteFileSessionLocation(
            directoryURL: node.destinationDirectoryURL,
            selection: node.kind == .file ? node : nil
        )
    }

    private mutating func apply(_ destination: KiteFileSessionLocation) {
        folderURL = destination.directoryURL.standardizedFileURL
        selection = destination.selection
        query = ""
    }
}

struct KiteRecentDirectoryEntry: Identifiable, Hashable {
    let url: URL
    let lastAccessedAt: Date

    init(url: URL, lastAccessedAt: Date) {
        self.url = url.standardizedFileURL
        self.lastAccessedAt = lastAccessedAt
    }

    var id: String { url.path }
}

struct KiteRecentDirectoryOrder {
    private(set) var entries: [KiteRecentDirectoryEntry]
    let limit: Int

    init(entries: [KiteRecentDirectoryEntry] = [], limit: Int = 12) {
        self.limit = max(1, limit)
        self.entries = []
        for entry in entries.sorted(by: { $0.lastAccessedAt > $1.lastAccessedAt }) {
            store(entry)
        }
    }

    mutating func touch(_ directoryURL: URL, at date: Date = Date()) {
        store(KiteRecentDirectoryEntry(url: directoryURL, lastAccessedAt: date))
    }

    func sortedEntries() -> [KiteRecentDirectoryEntry] {
        entries.sorted {
            if $0.lastAccessedAt == $1.lastAccessedAt {
                return $0.url.path.localizedStandardCompare($1.url.path) == .orderedAscending
            }
            return $0.lastAccessedAt > $1.lastAccessedAt
        }
    }

    private mutating func store(_ entry: KiteRecentDirectoryEntry) {
        entries.removeAll { $0.url.path == entry.url.path }
        entries.append(entry)
        entries.sort {
            if $0.lastAccessedAt == $1.lastAccessedAt {
                return $0.url.path.localizedStandardCompare($1.url.path) == .orderedAscending
            }
            return $0.lastAccessedAt > $1.lastAccessedAt
        }
        if entries.count > limit {
            entries.removeLast(entries.count - limit)
        }
    }
}

struct KiteFileSearchCatalog: Equatable {
    var volumes: [KiteFileNodeReference]
    var directories: [KiteFileNodeReference]
    var files: [KiteFileNodeReference]

    init(
        volumes: [KiteFileNodeReference] = [],
        directories: [KiteFileNodeReference] = [],
        files: [KiteFileNodeReference] = []
    ) {
        self.volumes = Self.deduplicated(volumes)
        self.directories = Self.deduplicated(directories)
        self.files = Self.deduplicated(files)
    }

    private static func deduplicated(_ nodes: [KiteFileNodeReference]) -> [KiteFileNodeReference] {
        var seen = Set<String>()
        return nodes.filter { seen.insert($0.id).inserted }
    }
}

struct KiteFileCurtainSnapshot {
    let currentDirectoryURL: URL?
    let recentDirectories: [KiteRecentDirectoryEntry]
    let catalog: KiteFileSearchCatalog
    let openTabCountsByDirectory: [String: Int]

    init(
        currentDirectoryURL: URL?,
        recentDirectories: [KiteRecentDirectoryEntry] = [],
        catalog: KiteFileSearchCatalog = KiteFileSearchCatalog(),
        openTabCountsByDirectory: [String: Int] = [:]
    ) {
        self.currentDirectoryURL = currentDirectoryURL?.standardizedFileURL
        self.recentDirectories = recentDirectories.sorted {
            if $0.lastAccessedAt == $1.lastAccessedAt {
                return $0.url.path.localizedStandardCompare($1.url.path) == .orderedAscending
            }
            return $0.lastAccessedAt > $1.lastAccessedAt
        }
        self.catalog = catalog
        self.openTabCountsByDirectory = openTabCountsByDirectory
    }

    static let empty = KiteFileCurtainSnapshot(currentDirectoryURL: nil)
}

struct KiteFileCurtainRow: Identifiable, Equatable {
    let node: KiteFileNodeReference
    let isCurrentDirectory: Bool
    let lastAccessedAt: Date?
    let openTabCount: Int

    var id: String { node.id }

    var metadataLabel: String {
        if isCurrentDirectory { return "当前" }
        switch node.kind {
        case .volume: return "宗卷"
        case .directory:
            guard let lastAccessedAt else { return "目录" }
            return Self.relativeAge(since: lastAccessedAt)
        case .file: return "文件"
        }
    }

    private static func relativeAge(since date: Date) -> String {
        let seconds = max(0, Int(Date().timeIntervalSince(date)))
        if seconds < 60 { return "刚刚" }
        if seconds < 3_600 { return "\(seconds / 60) 分钟前" }
        if seconds < 86_400 { return "\(seconds / 3_600) 小时前" }
        return "\(seconds / 86_400) 天前"
    }
}

enum KiteFileCurtainIndex {
    static let maximumSearchRows = 40

    static func rows(for snapshot: KiteFileCurtainSnapshot, query: String) -> [KiteFileCurtainRow] {
        let normalizedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if normalizedQuery.isEmpty {
            return emptyQueryRows(for: snapshot)
        }
        return searchRows(for: snapshot, query: normalizedQuery)
    }

    private static func emptyQueryRows(for snapshot: KiteFileCurtainSnapshot) -> [KiteFileCurtainRow] {
        var rows: [KiteFileCurtainRow] = []
        var seenPaths = Set<String>()

        if let currentDirectoryURL = snapshot.currentDirectoryURL {
            let currentNode = directoryNode(
                for: currentDirectoryURL,
                matching: snapshot.catalog.directories
            )
            append(
                currentNode,
                isCurrent: true,
                lastAccessedAt: latestAccessDate(
                    for: currentDirectoryURL,
                    in: snapshot.recentDirectories
                ),
                snapshot: snapshot,
                seenPaths: &seenPaths,
                rows: &rows
            )
        }

        for recent in snapshot.recentDirectories {
            let node = directoryNode(for: recent.url, matching: snapshot.catalog.directories)
            append(
                node,
                isCurrent: false,
                lastAccessedAt: recent.lastAccessedAt,
                snapshot: snapshot,
                seenPaths: &seenPaths,
                rows: &rows
            )
        }
        return rows
    }

    private static func searchRows(
        for snapshot: KiteFileCurtainSnapshot,
        query: String
    ) -> [KiteFileCurtainRow] {
        var candidates = snapshot.catalog.volumes
        candidates.append(contentsOf: snapshot.catalog.directories)
        candidates.append(contentsOf: snapshot.catalog.files)

        if let currentDirectoryURL = snapshot.currentDirectoryURL {
            candidates.append(directoryNode(for: currentDirectoryURL, matching: snapshot.catalog.directories))
        }
        candidates.append(contentsOf: snapshot.recentDirectories.map {
            directoryNode(for: $0.url, matching: snapshot.catalog.directories)
        })

        var seen = Set<String>()
        let ranked = candidates.compactMap { node -> (row: KiteFileCurtainRow, score: Int)? in
            guard seen.insert(node.id).inserted, matches(node: node, query: query) else { return nil }
            let row = KiteFileCurtainRow(
                node: node,
                isCurrentDirectory: snapshot.currentDirectoryURL?.path == node.url.path,
                lastAccessedAt: latestAccessDate(for: node.url, in: snapshot.recentDirectories),
                openTabCount: snapshot.openTabCountsByDirectory[node.destinationDirectoryURL.path] ?? 0
            )
            return (row, matchScore(node: node, query: query))
        }

        return ranked.sorted { lhs, rhs in
            if lhs.score != rhs.score { return lhs.score < rhs.score }
            if lhs.row.node.kind.sortRank != rhs.row.node.kind.sortRank {
                return lhs.row.node.kind.sortRank < rhs.row.node.kind.sortRank
            }
            return lhs.row.node.displayName.localizedStandardCompare(rhs.row.node.displayName)
                == .orderedAscending
        }
        .prefix(maximumSearchRows)
        .map(\.row)
    }

    private static func append(
        _ node: KiteFileNodeReference,
        isCurrent: Bool,
        lastAccessedAt: Date?,
        snapshot: KiteFileCurtainSnapshot,
        seenPaths: inout Set<String>,
        rows: inout [KiteFileCurtainRow]
    ) {
        guard seenPaths.insert(node.url.path).inserted else { return }
        rows.append(
            KiteFileCurtainRow(
                node: node,
                isCurrentDirectory: isCurrent,
                lastAccessedAt: lastAccessedAt,
                openTabCount: snapshot.openTabCountsByDirectory[node.url.path] ?? 0
            )
        )
    }

    private static func directoryNode(
        for url: URL,
        matching directories: [KiteFileNodeReference]
    ) -> KiteFileNodeReference {
        let standardizedURL = url.standardizedFileURL
        return directories.first { $0.url.path == standardizedURL.path }
            ?? KiteFileNodeReference(url: standardizedURL, kind: .directory)
    }

    private static func latestAccessDate(
        for url: URL,
        in recentDirectories: [KiteRecentDirectoryEntry]
    ) -> Date? {
        recentDirectories.first { $0.url.path == url.standardizedFileURL.path }?.lastAccessedAt
    }

    private static func matches(node: KiteFileNodeReference, query: String) -> Bool {
        node.displayName.localizedCaseInsensitiveContains(query)
            || node.url.path.localizedCaseInsensitiveContains(query)
    }

    private static func matchScore(node: KiteFileNodeReference, query: String) -> Int {
        let name = node.displayName
        if name.compare(query, options: [.caseInsensitive, .diacriticInsensitive]) == .orderedSame {
            return 0
        }
        if name.range(of: query, options: [.anchored, .caseInsensitive, .diacriticInsensitive]) != nil {
            return 1
        }
        if node.url.path.range(of: query, options: [.anchored, .caseInsensitive]) != nil {
            return 2
        }
        if node.url.path.localizedCaseInsensitiveContains("/" + query) {
            return 3
        }
        return 4
    }
}

enum KiteMainWindowTabShortcut: Equatable {
    case inspector
    case staging

    /// Resolve an unmodified Tab / Shift+Tab only while a selected browser item
    /// owns focus. When no item is focused, return nil so AppKit keeps its
    /// standard accessibility Tab traversal.
    static func parse(event: NSEvent, hasFocusedSelection: Bool) -> KiteMainWindowTabShortcut? {
        guard hasFocusedSelection, event.type == .keyDown else { return nil }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard event.keyCode == 48 || event.charactersIgnoringModifiers == "\t" else { return nil }
        guard flags.subtracting([.shift, .capsLock]).isEmpty else { return nil }
        return flags.contains(.shift) ? .staging : .inspector
    }
}

enum KiteFileSessionTabShortcut: Equatable {
    case index(Int)
    case cycle(forward: Bool)

    static func parse(event: NSEvent) -> KiteFileSessionTabShortcut? {
        guard event.type == .keyDown else { return nil }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard flags.contains(.command),
              !flags.contains(.option),
              !flags.contains(.control)
        else {
            return nil
        }

        if event.keyCode == 48 || event.charactersIgnoringModifiers == "\t" {
            guard flags.subtracting([.command, .shift, .capsLock]).isEmpty else { return nil }
            return .cycle(forward: !flags.contains(.shift))
        }

        guard flags.subtracting([.command, .capsLock]).isEmpty,
              let characters = event.charactersIgnoringModifiers,
              characters.count == 1,
              let digit = Int(characters),
              (1...9).contains(digit)
        else {
            return nil
        }
        return .index(digit - 1)
    }
}

@MainActor
final class KiteFileSessionTabStore: ObservableObject {
    @Published private(set) var tabs: [KiteFileSessionTab]
    @Published private(set) var activeTabID: UUID?
    @Published private(set) var recentDirectories: [KiteRecentDirectoryEntry]
    @Published private(set) var searchCatalog: KiteFileSearchCatalog

    private var recentOrder: KiteRecentDirectoryOrder

    init(
        tabs: [KiteFileSessionTab] = [],
        activeTabID: UUID? = nil,
        recentDirectories: [KiteRecentDirectoryEntry] = [],
        searchCatalog: KiteFileSearchCatalog = KiteFileSearchCatalog(),
        recentLimit: Int = 12
    ) {
        self.tabs = tabs
        if let activeTabID, tabs.contains(where: { $0.id == activeTabID }) {
            self.activeTabID = activeTabID
        } else {
            self.activeTabID = tabs.first?.id
        }
        let recentOrder = KiteRecentDirectoryOrder(entries: recentDirectories, limit: recentLimit)
        self.recentOrder = recentOrder
        self.recentDirectories = recentOrder.sortedEntries()
        self.searchCatalog = searchCatalog
    }

    var activeTab: KiteFileSessionTab? {
        guard let activeTabID else { return nil }
        return tabs.first { $0.id == activeTabID }
    }

    var currentDirectoryURL: URL? {
        activeTab?.folderURL
    }

    var canGoBack: Bool {
        activeTab?.history.backStack.isEmpty == false
    }

    var canGoForward: Bool {
        activeTab?.history.forwardStack.isEmpty == false
    }

    @discardableResult
    func openTab(for node: KiteFileNodeReference, at date: Date = Date()) -> UUID {
        let tab = KiteFileSessionTab(
            folderURL: node.destinationDirectoryURL,
            selection: node.kind == .file ? node : nil
        )
        tabs.append(tab)
        activeTabID = tab.id
        touchDirectory(node.destinationDirectoryURL, at: date)
        return tab.id
    }

    @discardableResult
    func openTab(forDirectoryAt directoryURL: URL, at date: Date = Date()) -> UUID {
        openTab(
            for: KiteFileNodeReference(url: directoryURL, kind: .directory),
            at: date
        )
    }

    @discardableResult
    func closeTab(id: UUID) -> UUID? {
        guard let index = tabs.firstIndex(where: { $0.id == id }) else { return activeTabID }
        let wasActive = activeTabID == id
        tabs.remove(at: index)
        if tabs.isEmpty {
            activeTabID = nil
            return nil
        }
        if wasActive {
            let nextIndex = min(index, tabs.count - 1)
            activeTabID = tabs[nextIndex].id
        }
        return activeTabID
    }

    @discardableResult
    func activateTab(id: UUID) -> Bool {
        guard tabs.contains(where: { $0.id == id }) else { return false }
        guard activeTabID != id else { return true }
        activeTabID = id
        if let directoryURL = activeTab?.folderURL {
            touchDirectory(directoryURL)
        }
        return true
    }

    @discardableResult
    func activateTab(at index: Int) -> Bool {
        guard tabs.indices.contains(index) else { return false }
        return activateTab(id: tabs[index].id)
    }

    @discardableResult
    func cycleTabs(forward: Bool) -> Bool {
        guard !tabs.isEmpty else { return false }
        guard tabs.count > 1 else { return true }
        let currentIndex = activeTabID.flatMap { id in
            tabs.firstIndex { $0.id == id }
        } ?? 0
        let offset = forward ? 1 : -1
        let nextIndex = (currentIndex + offset + tabs.count) % tabs.count
        _ = activateTab(id: tabs[nextIndex].id)
        return true
    }

    @discardableResult
    func handle(_ shortcut: KiteFileSessionTabShortcut, at date: Date = Date()) -> Bool {
        switch shortcut {
        case .index(let index):
            guard (0..<9).contains(index) else { return false }
            return activateTab(at: index)
        case .cycle(let forward):
            return cycleTabs(forward: forward)
        }
    }

    func updateActiveTabQuery(_ query: String) {
        updateActiveTab { tab in
            tab.updateQuery(query)
        }
    }

    func setActiveTabSelection(_ selection: KiteFileNodeReference?) {
        updateActiveTab { tab in
            tab.select(selection)
        }
    }

    @discardableResult
    func navigateActiveTab(to node: KiteFileNodeReference, at date: Date = Date()) -> Bool {
        guard let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID })
        else {
            return false
        }
        let changed = tabs[index].navigate(to: node)
        guard changed else { return false }
        touchDirectory(node.destinationDirectoryURL, at: date)
        return true
    }

    @discardableResult
    func goBackInActiveTab(at date: Date = Date()) -> Bool {
        guard let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID }),
              tabs[index].goBack()
        else {
            return false
        }
        touchDirectory(tabs[index].folderURL, at: date)
        return true
    }

    @discardableResult
    func goForwardInActiveTab(at date: Date = Date()) -> Bool {
        guard let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID }),
              tabs[index].goForward()
        else {
            return false
        }
        touchDirectory(tabs[index].folderURL, at: date)
        return true
    }

    func replaceSearchCatalog(_ catalog: KiteFileSearchCatalog) {
        searchCatalog = catalog
    }

    func touchDirectory(_ directoryURL: URL, at date: Date = Date()) {
        recentOrder.touch(directoryURL, at: date)
        recentDirectories = recentOrder.sortedEntries()
    }

    func curtainSnapshot(currentDirectoryOverride: URL? = nil) -> KiteFileCurtainSnapshot {
        let counts = Dictionary(grouping: tabs, by: { $0.folderURL.path })
            .mapValues(\.count)
        return KiteFileCurtainSnapshot(
            currentDirectoryURL: currentDirectoryOverride ?? currentDirectoryURL,
            recentDirectories: recentDirectories,
            catalog: searchCatalog,
            openTabCountsByDirectory: counts
        )
    }

    private func updateActiveTab(_ update: (inout KiteFileSessionTab) -> Void) {
        guard let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID })
        else {
            return
        }
        update(&tabs[index])
    }
}
