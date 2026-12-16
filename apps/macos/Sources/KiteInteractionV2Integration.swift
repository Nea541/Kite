import AppKit
import Combine
import Foundation
import SwiftUI

// MARK: - Shared navigator data source

@MainActor
final class KiteEditorNavigatorDataSource: EditorNavigatorDataSource {
    private weak var model: KiteModel?
    private var gitStatusCache: (
        repositoryRoot: String,
        changes: GitRepositoryChangesDto,
        timestamp: Date
    )?

    init(model: KiteModel) {
        self.model = model
    }

    func loadLocations() async -> [EditorLocation] {
        guard let model else { return [] }
        let fileManager = FileManager.default
        let standardLocations: [(URL?, String, EditorLocationKind, String)] = [
            (fileManager.homeDirectoryForCurrentUser, "个人", .home, "house.fill"),
            (fileManager.urls(for: .desktopDirectory, in: .userDomainMask).first, "桌面", .desktop, "rectangle.on.rectangle"),
            (fileManager.urls(for: .documentDirectory, in: .userDomainMask).first, "文稿", .documents, "doc.text.fill"),
            (fileManager.urls(for: .downloadsDirectory, in: .userDomainMask).first, "下载", .downloads, "arrow.down.circle.fill"),
        ]

        var locations = standardLocations.compactMap { url, title, kind, image -> EditorLocation? in
            guard let url, fileManager.fileExists(atPath: url.path) else { return nil }
            return EditorLocation(
                title: title,
                path: url.path,
                kind: kind,
                systemImage: image
            )
        }

        for volume in model.volumes where !volume.path.hasPrefix("/System/Volumes/") {
            let isNetwork = volume.kind.localizedCaseInsensitiveContains("network")
            let title = volume.name
                ?? volume.deviceName
                ?? URL(fileURLWithPath: volume.path).lastPathComponent
            locations.append(
                EditorLocation(
                    title: title.isEmpty ? volume.path : title,
                    path: volume.path,
                    kind: isNetwork ? .network : .volume,
                    systemImage: isNetwork
                        ? "network"
                        : "internaldrive.fill",
                    storage: EditorStorageSnapshot(
                        availableBytes: volume.freeBytes,
                        totalBytes: volume.totalBytes
                    )
                )
            )
        }
        return locations
    }

    func loadEntries(in directory: String) async throws -> [EditorNavigatorEntry] {
        guard let model else { throw CancellationError() }
        let capability = model.capability
        let canonicalDirectory = EditorPath.canonical(directory)
        let listing = try await Task.detached(priority: .userInitiated) {
            try capability.filesList(path: canonicalDirectory, sortBy: "name", ascending: true)
        }.value
        var entries = listing.entries.map { entry in
            EditorNavigatorEntry(
                path: entry.path,
                name: entry.name,
                isDirectory: entry.isDirectory,
                kindLabel: entry.kindLabel,
                size: entry.size,
                modifiedAt: entry.modifiedUnixMs.map {
                    Date(timeIntervalSince1970: TimeInterval($0) / 1_000)
                },
                vcsStatus: EditorVcsStatus(code: entry.gitStatus ?? entry.svnStatus)
            )
        }

        if let changes = await gitChanges(containing: canonicalDirectory, capability: capability) {
            var indexByPath = Dictionary(
                uniqueKeysWithValues: entries.enumerated().map {
                    (EditorPath.canonical($0.element.path), $0.offset)
                }
            )
            for change in changes.files where change.group != .ignored {
                let path = absolutePath(for: change, in: changes)
                guard URL(fileURLWithPath: path).deletingLastPathComponent().path
                    == canonicalDirectory else {
                    continue
                }
                guard let status = vcsStatus(for: change) else { continue }
                if let index = indexByPath[path] {
                    entries[index].vcsStatus = status
                } else {
                    let name = URL(fileURLWithPath: path).lastPathComponent
                    entries.append(
                        EditorNavigatorEntry(
                            path: path,
                            name: name,
                            isDirectory: false,
                            kindLabel: status.label,
                            vcsStatus: status
                        )
                    )
                    indexByPath[path] = entries.count - 1
                }
            }
        }
        return entries
    }

    func loadVcsSummary(in directory: String) async -> EditorVcsSummary? {
        guard let model else { return nil }
        let canonicalDirectory = EditorPath.canonical(directory)
        guard let changes = await gitChanges(
            containing: canonicalDirectory,
            capability: model.capability
        ) else {
            return nil
        }

        var statusByPath: [String: EditorVcsStatus] = [:]
        for change in changes.files where change.group != .ignored {
            guard let status = vcsStatus(for: change) else { continue }
            let path = absolutePath(for: change, in: changes)
            if let existing = statusByPath[path], existing.rank >= status.rank {
                continue
            }
            statusByPath[path] = status
        }
        return EditorVcsSummary(
            entries: statusByPath.map { path, status in
                EditorNavigatorEntry(
                    path: path,
                    isDirectory: false,
                    vcsStatus: status
                )
            }
        )
    }

    private func vcsStatus(for change: GitChangeFileDto) -> EditorVcsStatus? {
        switch change.group {
        case .conflicted:
            return .conflicted
        case .untracked:
            return .untracked
        default:
            return EditorVcsStatus(code: change.statusCode)
        }
    }

    private func absolutePath(
        for change: GitChangeFileDto,
        in changes: GitRepositoryChangesDto
    ) -> String {
        let rawPath = change.path.hasPrefix("/")
            ? change.path
            : URL(fileURLWithPath: changes.repositoryRoot)
                .appendingPathComponent(change.path)
                .path
        return EditorPath.canonical(rawPath)
    }

    private func gitChanges(
        containing directory: String,
        capability: KiteCapabilityClient
    ) async -> GitRepositoryChangesDto? {
        if let cached = gitStatusCache,
           Date().timeIntervalSince(cached.timestamp) < 2,
           directory == cached.repositoryRoot
            || directory.hasPrefix(cached.repositoryRoot + "/") {
            return cached.changes
        }

        let loaded = await Task.detached(priority: .utility) {
            try? capability.gitStatus(repository: directory)
        }.value
        if let loaded {
            gitStatusCache = (
                repositoryRoot: EditorPath.canonical(loaded.repositoryRoot),
                changes: loaded,
                timestamp: Date()
            )
        }
        return loaded
    }
}

// MARK: - Independent-window route adapters

@MainActor
final class KiteEditorWindowRouteAdapter: EditorWindowRouting {
    let routedTool: EditorToolIdentity
    private let routeHandler: (EditorWindowRouteRequest) -> EditorWindowRouteResult

    init(
        tool: EditorToolIdentity,
        routeHandler: @escaping (EditorWindowRouteRequest) -> EditorWindowRouteResult
    ) {
        routedTool = tool
        self.routeHandler = routeHandler
    }

    func route(_ request: EditorWindowRouteRequest) -> EditorWindowRouteResult {
        routeHandler(request)
    }
}

// MARK: - Shared integration composition root

@MainActor
final class KiteInteractionV2Integration {
    static let shared = KiteInteractionV2Integration()

    private weak var model: KiteModel?
    private weak var mainCoordinator: KiteMainWorkbenchV2Coordinator?
    private var routeAdapters: [KiteEditorWindowRouteAdapter] = []
    private var navigatorModels: [String: EditorNavigatorModel] = [:]
    private var pendingDocumentPaths: [String] = []
    private var agentOpener: ((String) -> Bool)?

    private init() {}

    var isInstalled: Bool { model != nil }

    func install(model: KiteModel) {
        self.model = model
        model.reloadVolumes()
        registerRoutes(model: model)
        installDirectoryPropertiesPresenter(model: model)
        let pending = pendingDocumentPaths
        pendingDocumentPaths.removeAll()
        for path in pending {
            _ = openDocument(path: path)
        }
    }

    func registerMainCoordinator(_ coordinator: KiteMainWorkbenchV2Coordinator) {
        mainCoordinator = coordinator
        if let model {
            install(model: model)
        }
    }

    func setAgentOpener(_ opener: @escaping (String) -> Bool) {
        agentOpener = opener
    }

    @discardableResult
    func presentNewTabCurtain() -> Bool {
        mainCoordinator?.presentNewTabCurtain() ?? false
    }

    @discardableResult
    func addSelectionToStaging() -> Bool {
        mainCoordinator?.addCurrentSelectionToStaging() ?? false
    }

    @discardableResult
    func openAgentWindow(folderPath: String? = nil) -> Bool {
        guard let folderPath = folderPath ?? model?.currentPath, !folderPath.isEmpty else {
            return false
        }
        return agentOpener?(folderPath) ?? false
    }

    func navigator(
        tool: EditorToolIdentity,
        workingDirectory: String,
        windowTitle: String? = nil,
        activeFile: EditorNavigatorEntry? = nil
    ) -> EditorNavigatorModel {
        let directoryKey = "\(tool.rawValue):\(EditorPath.canonical(workingDirectory))"
        // Mindmap document tabs share one navigator per workspace directory so
        // the left directory tree, search text, and expanded folders stay
        // stable while only the right content column switches documents.
        let key = tool == .mindmap
            ? directoryKey
            : "\(directoryKey):\(activeFile?.path ?? "")"
        if let existing = navigatorModels[key] {
            existing.update(
                context: EditorNavigatorContext(
                    tool: tool,
                    windowTitle: windowTitle,
                    workingDirectory: workingDirectory,
                    activeFile: activeFile
                )
            )
            return existing
        }

        let context = EditorNavigatorContext(
            tool: tool,
            windowTitle: windowTitle,
            workingDirectory: workingDirectory,
            activeFile: activeFile
        )
        let dataSource: any EditorNavigatorDataSource
        if let model {
            dataSource = KiteEditorNavigatorDataSource(model: model)
        } else {
            dataSource = FileSystemEditorNavigatorDataSource()
        }
        let navigator = EditorNavigatorModel(context: context, dataSource: dataSource)
        navigator.onOpenEntry = { [weak self] (entry: EditorNavigatorEntry) in
            self?.open(entry: entry, from: tool)
        }
        navigator.onOpenDirectory = { [weak self] (entry: EditorNavigatorEntry) in
            guard let self, tool == .directoryProperties else { return }
            _ = self.showDirectoryProperties(path: entry.path, name: entry.name)
        }
        navigator.onOpenLocation = { [weak self] (location: EditorLocation) in
            guard let self, tool == .directoryProperties else { return }
            _ = self.showDirectoryProperties(path: location.path, name: location.title)
        }
        navigator.onRouteRequested = { [weak self] request in
            _ = self?.route(request)
        }
        navigatorModels[key] = navigator
        return navigator
    }

    func sharedNavigationView(
        tool: EditorToolIdentity,
        workingDirectory: String,
        windowTitle: String? = nil,
        activeFile: EditorNavigatorEntry? = nil
    ) -> AnyView {
        AnyView(
            EditorNavigatorView(
                model: navigator(
                    tool: tool,
                    workingDirectory: workingDirectory,
                    windowTitle: windowTitle,
                    activeFile: activeFile
                ),
                reservesTrafficLightSpace: true
            )
        )
    }

    @discardableResult
    func openDocument(path: String, queueIfUnavailable: Bool = true) -> Bool {
        let canonical = EditorPath.canonical(path)
        guard !canonical.isEmpty else { return false }
        guard let model else {
            guard queueIfUnavailable else { return false }
            if !pendingDocumentPaths.contains(canonical) {
                pendingDocumentPaths.append(canonical)
            }
            return true
        }
        return KiteDocumentNavigatorWindowController.open(path: canonical, model: model)
    }

    @discardableResult
    func showDirectoryProperties(path: String, name: String) -> Bool {
        guard let model else { return false }
        let url = URL(fileURLWithPath: path).standardizedFileURL
        let context = KiteDirectoryPropertiesLocalContext(
            location: KiteDirectoryPropertiesLocation(url: url, displayName: name)
        )
        let navigator = navigator(
            tool: .directoryProperties,
            workingDirectory: path,
            windowTitle: "目录属性 — \(name)"
        )
        KiteDirectoryPropertiesWindowController.show(
            context: context,
            navigator: navigator
        )
        _ = model
        return true
    }

    func route(_ request: EditorWindowRouteRequest) -> EditorWindowRouteResult {
        EditorWindowRouteCoordinator.shared.route(request)
    }

    private func registerRoutes(model: KiteModel) {
        guard routeAdapters.isEmpty else { return }

        let document = KiteEditorWindowRouteAdapter(tool: .document) { [weak self] request in
            guard let self, let path = Self.routePath(request.route), self.openDocument(path: path) else {
                return .unavailable(.document, reason: "无法打开 Document 窗口。")
            }
            return .opened(request.route)
        }
        let mindmap = KiteEditorWindowRouteAdapter(tool: .mindmap) { request in
            guard let path = Self.routePath(request.route),
                  FileManager.default.fileExists(atPath: path) else {
                return .unavailable(.mindmap, reason: "找不到 Mindmap 文件。")
            }
            KiteMindmapWindowController.open(path: path)
            return .opened(request.route)
        }
        let git = KiteEditorWindowRouteAdapter(tool: .git) { [weak model] request in
            guard let model, let path = Self.routePath(request.route) else {
                return .unavailable(.git, reason: "缺少 Git 仓库上下文。")
            }
            var isDirectory: ObjCBool = false
            let root = FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory)
                && isDirectory.boolValue
                ? path
                : URL(fileURLWithPath: path).deletingLastPathComponent().path
            KiteGitClientWindowController.show(model: model, repositoryPath: root)
            return .opened(request.route)
        }
        let properties = KiteEditorWindowRouteAdapter(tool: .directoryProperties) { [weak self] request in
            guard let self,
                  let path = Self.routePath(request.route),
                  self.showDirectoryProperties(
                    path: path,
                    name: URL(fileURLWithPath: path).lastPathComponent
                  ) else {
                return .unavailable(.directoryProperties, reason: "无法打开目录属性窗口。")
            }
            return .opened(request.route)
        }
        let agent = KiteEditorWindowRouteAdapter(tool: .agent) { [weak self] request in
            guard let self,
                  let folderPath = Self.routePath(request.route) ?? self.model?.currentPath,
                  self.agentOpener?(folderPath) == true else {
                return .unavailable(.agent, reason: "Agent 会话尚未就绪。")
            }
            return .opened(request.route)
        }

        routeAdapters = [document, mindmap, git, properties, agent]
        for adapter in routeAdapters {
            EditorWindowRouteCoordinator.shared.register(adapter)
        }
        _ = model
    }

    private func installDirectoryPropertiesPresenter(model: KiteModel) {
        KiteInspectorWindowRouter.directoryPropertiesPresenter = { [weak self] path, name in
            guard let self, self.model === model else { return false }
            return self.showDirectoryProperties(path: path, name: name)
        }
    }

    private func open(entry: EditorNavigatorEntry, from tool: EditorToolIdentity) {
        if entry.isDirectory {
            model?.loadRoot(entry.path)
            return
        }
        switch KiteInspectorRouting.openRoute(path: entry.path, isDirectory: false) {
        case .document:
            if tool == .document {
                _ = openDocument(path: entry.path)
            } else {
                _ = route(
                    EditorWindowRouteRequest(
                        route: EditorWindowRoute.resolved(
                            tool: .document,
                            workingDirectory: URL(fileURLWithPath: entry.path)
                                .deletingLastPathComponent().path,
                            activeFile: entry
                        ),
                        disposition: .openIfNeeded
                    )
                )
            }
        case .mindmap:
            KiteMindmapWindowController.open(path: entry.path)
        case .browseDirectory, .systemDefault:
            KitePlatform.open(entry.path)
        }
    }

    private static func routePath(_ route: EditorWindowRoute) -> String? {
        route.instanceKey.pathValue ?? route.contextPath
    }
}

// MARK: - Main-window V2 coordinator

@MainActor
final class KiteMainWorkbenchV2Coordinator: ObservableObject {
    private weak var model: KiteModel?
    private var recentDirectories: [KiteRecentDirectoryEntry] = []
    private var searchTask: Task<Void, Never>?
    private var searchGeneration: UInt64 = 0

    lazy var extensionWorkspace: KiteExtensionWorkspaceModel = {
        KiteExtensionWorkspaceModel(
            isExpanded: true,
            selectionProvider: self,
            actionIntent: self
        )
    }()

    lazy var curtainModel: KiteRecentDirectoryCurtainModel = {
        let value = KiteRecentDirectoryCurtainModel(snapshot: curtainSnapshot())
        value.openHandler = { [weak self] node in
            self?.open(node)
        }
        return value
    }()

    init(model: KiteModel) {
        self.model = model
        rememberCurrentDirectory()
        extensionWorkspace.updateDestination(path: model.currentPath)
    }

    func activate() {
        KiteInteractionV2Integration.shared.registerMainCoordinator(self)
    }

    func synchronize(model: KiteModel) {
        self.model = model
        extensionWorkspace.updateDestination(path: model.currentPath)
        rememberCurrentDirectory()
        for (index, tab) in model.tabs.enumerated() {
            remember(
                directory: tab.currentPath,
                at: Date().addingTimeInterval(-Double(index + 1))
            )
        }
        if curtainModel.isPresented {
            curtainModel.updateSnapshot(curtainSnapshot())
        }
    }

    @discardableResult
    func presentNewTabCurtain() -> Bool {
        guard model != nil else { return false }
        rememberCurrentDirectory()
        extensionWorkspace.updateDestination(path: model?.currentPath)
        curtainModel.present(snapshot: curtainSnapshot())
        return true
    }

    @discardableResult
    func addCurrentSelectionToStaging() -> Bool {
        extensionWorkspace.expand()
        return extensionWorkspace.addCurrentSelection() > 0
    }

    func updateCurtainQuery(_ query: String) {
        searchTask?.cancel()
        searchGeneration &+= 1
        let generation = searchGeneration
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            curtainModel.updateSnapshot(curtainSnapshot())
            return
        }
        guard let model else { return }
        let capability = model.capability
        let roots = model.volumes.map(\.path).filter { !$0.isEmpty }
        let fallbackRoots = roots.isEmpty ? [model.currentPath] : roots
        curtainModel.updateSnapshot(curtainSnapshot())
        searchTask = Task { [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                try? capability.searchNames(
                    roots: fallbackRoots,
                    query: trimmed,
                    kind: "all",
                    modifiedWithinSeconds: nil,
                    limit: 40
                )
            }.value
            guard !Task.isCancelled, let self, self.searchGeneration == generation else { return }
            guard let result else { return }
            self.curtainModel.updateSnapshot(self.curtainSnapshot(searchEntries: result.entries))
        }
    }

    func closeOtherTabs(keeping id: UUID) {
        guard let model else { return }
        model.activateTab(id: id)
        for tab in model.tabs where tab.id != id {
            model.closeTab(id: tab.id)
        }
    }

    func duplicateTab(_ tab: BrowserTab) {
        model?.newTab(path: tab.currentPath)
    }

    private func open(_ node: KiteFileNodeReference) {
        guard let model else { return }
        if node.kind == .file {
            model.revealExternalItems([node.url.path])
        } else {
            model.newTab(path: node.destinationDirectoryURL.path)
        }
        recentDirectories.removeAll { $0.url.path == node.destinationDirectoryURL.path }
        recentDirectories.insert(
            KiteRecentDirectoryEntry(url: node.destinationDirectoryURL, lastAccessedAt: Date()),
            at: 0
        )
        trimRecentDirectories()
    }

    private func rememberCurrentDirectory() {
        guard let path = model?.currentPath, !path.isEmpty else { return }
        remember(directory: path)
    }

    private func remember(directory path: String, at date: Date = Date()) {
        let url = URL(fileURLWithPath: path, isDirectory: true).standardizedFileURL
        recentDirectories.removeAll { $0.url.path == url.path }
        recentDirectories.append(
            KiteRecentDirectoryEntry(url: url, lastAccessedAt: date)
        )
        trimRecentDirectories()
    }

    private func trimRecentDirectories() {
        if recentDirectories.count > 12 {
            recentDirectories.removeLast(recentDirectories.count - 12)
        }
    }

    private func curtainSnapshot(
        searchEntries: [DirectoryEntryDto] = []
    ) -> KiteFileCurtainSnapshot {
        guard let model else { return .empty }
        let volumes = model.volumes.map {
            KiteFileNodeReference(
                url: URL(fileURLWithPath: $0.path),
                kind: .volume,
                displayName: $0.name ?? $0.deviceName
            )
        }
        var directories = recentDirectories.map {
            KiteFileNodeReference(url: $0.url, kind: .directory)
        }
        directories.append(contentsOf: model.favorites.map {
            KiteFileNodeReference(
                url: URL(fileURLWithPath: $0.path),
                kind: .directory,
                displayName: $0.name
            )
        })
        var files: [KiteFileNodeReference] = []
        for column in model.columns {
            for entry in column.entries {
                let node = KiteFileNodeReference(
                    url: URL(fileURLWithPath: entry.path),
                    kind: entry.isDirectory ? .directory : .file,
                    displayName: entry.name
                )
                if entry.isDirectory {
                    directories.append(node)
                } else {
                    files.append(node)
                }
            }
        }
        for entry in searchEntries {
            let node = KiteFileNodeReference(
                url: URL(fileURLWithPath: entry.path),
                kind: entry.isDirectory ? .directory : .file,
                displayName: entry.name
            )
            if entry.isDirectory {
                directories.append(node)
            } else {
                files.append(node)
            }
        }
        let currentURL = URL(fileURLWithPath: model.currentPath, isDirectory: true)
        let counts = Dictionary(grouping: model.tabs, by: {
            URL(fileURLWithPath: $0.currentPath, isDirectory: true).standardizedFileURL.path
        }).mapValues(\.count)
        return KiteFileCurtainSnapshot(
            currentDirectoryURL: currentURL,
            recentDirectories: recentDirectories,
            catalog: KiteFileSearchCatalog(
                volumes: volumes,
                directories: directories,
                files: files
            ),
            openTabCountsByDirectory: counts
        )
    }
}

extension KiteMainWorkbenchV2Coordinator: KiteExtensionWorkspaceSelectionProviding {
    var selectedPathsForExtensionWorkspace: [String] {
        model?.selectedColumnEntries.map(\.path) ?? []
    }
}

extension KiteMainWorkbenchV2Coordinator: KiteExtensionWorkspaceActionIntent {
    func copyExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem],
        to destination: URL
    ) async -> KiteExtensionWorkspaceActionResult {
        await perform(
            .copy(paths: items.map(\.path), destination: destination.path)
        )
    }

    func moveExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem],
        to destination: URL
    ) async -> KiteExtensionWorkspaceActionResult {
        await perform(
            .move(paths: items.map(\.path), destination: destination.path)
        )
    }

    func clearExtensionWorkspaceItems(
        _ items: [KiteExtensionWorkspaceItem]
    ) async -> KiteExtensionWorkspaceActionResult {
        _ = items
        return .completed
    }

    private func perform(
        _ request: KiteFileOperationRequest
    ) async -> KiteExtensionWorkspaceActionResult {
        guard let model else { return .failed("主窗口尚未就绪。") }
        let state = KiteFileOperationWindowController.show(request: request)
        let capability = model.capability
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                try request.run(capability: capability, monitor: state.monitor)
            }.value
            state.finish(.success(result))
            model.refresh()
            if result.cancelled { return .cancelled }
            if let failure = result.items.first(where: { $0.status == .failed }) {
                return .failed(failure.error ?? "文件操作未完成。")
            }
            return .completed
        } catch {
            state.finish(.failure(message: error.localizedDescription))
            model.errorMessage = error.localizedDescription
            return .failed(error.localizedDescription)
        }
    }
}
