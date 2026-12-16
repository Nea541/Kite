import Foundation

@main
@MainActor
struct EditorNavigatorSmoke {
    static func main() async throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-editor-navigator-\(UUID().uuidString)", isDirectory: true)
        let documents = root.appendingPathComponent("Documents", isDirectory: true)
        let project = documents.appendingPathComponent("Project", isDirectory: true)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let activeURL = project.appendingPathComponent("README.md")
        try Data("# Kite".utf8).write(to: activeURL)
        let alias = project.appendingPathComponent("Sources/../README.md")

        let canonicalProject = EditorPath.canonical(project.path)
        precondition(
            EditorPath.canonical(alias.path) == EditorPath.canonical(activeURL.path),
            "aliased file paths did not collapse to one stable route path"
        )

        let breadcrumbs = EditorPath.breadcrumbs(for: project.path, home: documents.path)
        precondition(breadcrumbs.first?.path == "/", "breadcrumbs did not start at root")
        precondition(breadcrumbs.last?.path == canonicalProject, "breadcrumbs did not end at the working directory")
        precondition(
            breadcrumbs.contains { $0.path == EditorPath.canonical(documents.path) && $0.title == "个人" },
            "home segment was not represented consistently"
        )

        let fileSystemSource = FileSystemEditorNavigatorDataSource()
        let fileSystemEntries = try await fileSystemSource.loadEntries(in: project.path)
        precondition(
            fileSystemEntries.contains { $0.path == EditorPath.canonical(activeURL.path) },
            "default file-system data source did not read the active directory"
        )
        let fileSystemLocations = await fileSystemSource.loadLocations()
        precondition(!fileSystemLocations.isEmpty, "default file-system data source returned no locations")

        let activeFile = EditorNavigatorEntry(
            path: activeURL.path,
            name: "README.md",
            isDirectory: false,
            kindLabel: "Markdown",
            vcsStatus: .modified
        )
        let context = EditorNavigatorContext(
            tool: .document,
            windowTitle: "Document — README.md",
            workingDirectory: project.path,
            activeFile: activeFile,
            homePath: documents.path
        )
        precondition(context.workingDirectory == canonicalProject)
        precondition(context.tool == .document)
        precondition(context.isActive(activeFile))
        precondition(context.breadcrumbs.last?.isFile == true)
        precondition(context.breadcrumbs.last?.path == EditorPath.canonical(activeURL.path))
        precondition(context.activeDisplayPath.hasSuffix("README.md"))

        let routeA = EditorWindowRoute(
            tool: .document,
            instanceKey: .path(alias.path),
            contextPath: alias.path
        )
        let routeB = EditorWindowRoute(
            tool: .document,
            instanceKey: .path(activeURL.path),
            contextPath: activeURL.path
        )
        precondition(routeA.stableID == routeB.stableID, "route aliases did not share a stable instance key")
        precondition(!routeA.restorationKey.isEmpty)

        let workspaceRoute = EditorWindowRoute.resolved(
            tool: .agent,
            workingDirectory: alias.deletingLastPathComponent().path
        )
        precondition(workspaceRoute.instanceKey.stableValue == "path:\(canonicalProject)")
        precondition(workspaceRoute.contextPath == canonicalProject)

        let fakeSource = FakeNavigatorDataSource(
            locations: [
                EditorLocation(
                    title: "Macintosh HD",
                    path: "/",
                    kind: .volume,
                    systemImage: "internaldrive.fill",
                    storage: EditorStorageSnapshot(availableBytes: 40, totalBytes: 100)
                ),
                EditorLocation(
                    title: "个人",
                    path: documents.path,
                    kind: .home,
                    systemImage: "house.fill"
                ),
            ],
            entries: [
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("zeta.txt").path,
                    isDirectory: false,
                    kindLabel: "Text",
                    vcsStatus: .added
                ),
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("Alpha").path,
                    isDirectory: true,
                    kindLabel: "Folder",
                    vcsStatus: .modified
                ),
                activeFile,
            ],
            summary: EditorVcsSummary(entries: [
                activeFile,
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("zeta.txt").path,
                    isDirectory: false,
                    vcsStatus: .added
                ),
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("removed.txt").path,
                    isDirectory: false,
                    vcsStatus: .deleted
                ),
            ])
        )
        let model = EditorNavigatorModel(context: context, dataSource: fakeSource)
        await model.reload().value
        precondition(model.entries.count == 3)
        precondition(model.filteredEntries.first?.isDirectory == true, "folders were not sorted before files")
        precondition(model.usesDirectoryTree, "document navigator did not enable the lazy directory tree")
        precondition(model.treeRows.count == 3, "document tree did not expose root children")
        precondition(model.treeRows.first?.entry.isDirectory == true, "tree rows did not sort folders first")
        precondition(model.vcsSummary.added == 1, "added status was not summarized")
        precondition(model.treeRows.first?.entry.vcsStatus == .modified, "directory aggregate status was not preserved")
        precondition(model.vcsSummary.modified == 1, "modified status was not summarized")
        precondition(model.vcsSummary.deleted == 1, "repository-wide VCS summary was not retained")
        precondition(model.vcsSummary.statusByPath[activeFile.id] == .modified, "summary did not retain per-file status")
        precondition(EditorVcsStatus(code: "?") == .untracked, "untracked status code was not normalized")
        precondition(EditorVcsStatus.untracked.rawValue == "?", "untracked badge did not use Git notation")
        precondition(model.context.locations.count == 2)
        precondition(model.context.locations.first(where: { $0.kind == .volume })?.storage?.usedFraction == 0.6)

        let statuslessSource = FakeNavigatorDataSource(
            locations: [],
            entries: [
                EditorNavigatorEntry(path: activeURL.path, isDirectory: false, kindLabel: "Text"),
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("zeta.txt").path,
                    isDirectory: false,
                    kindLabel: "Text"
                ),
            ],
            summary: EditorVcsSummary(entries: [
                activeFile,
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("zeta.txt").path,
                    isDirectory: false,
                    vcsStatus: .added
                ),
            ])
        )
        let statuslessModel = EditorNavigatorModel(context: context, dataSource: statuslessSource)
        await statuslessModel.reload().value
        precondition(
            statuslessModel.treeRows.first(where: { $0.entry.name == "README.md" })?.entry.vcsStatus == .modified,
            "repository VCS summary did not restore a transiently missing file badge"
        )
        precondition(
            statuslessModel.treeRows.first(where: { $0.entry.name == "zeta.txt" })?.entry.vcsStatus == .added,
            "repository VCS summary did not restore all file statuses"
        )

        model.searchText = "read"
        precondition(model.filteredEntries.map(\.name) == ["README.md"])
        model.searchText = ""
        model.locateActiveFile()
        precondition(model.selectedEntryID == activeFile.id)
        let focusTokenBefore = model.focusRequest.token
        model.focus(.location)
        precondition(model.focusRequest.target == .location)
        precondition(model.focusRequest.token > focusTokenBefore)

        var openedDirectory: EditorNavigatorEntry?
        model.onOpenDirectory = { openedDirectory = $0 }
        let alpha = try require(model.entries.first(where: { $0.name == "Alpha" }), "folder fixture missing")
        model.activate(alpha)
        precondition(model.context.workingDirectory == alpha.path)
        precondition(openedDirectory?.id == alpha.id)
        await model.refresh().value
        precondition(fakeSource.loadedDirectories.contains(alpha.path))

        let mindmapContext = EditorNavigatorContext(
            tool: .mindmap,
            windowTitle: "README.md",
            workingDirectory: project.path,
            activeFile: activeFile,
            homePath: documents.path
        )
        let mindmapModel = EditorNavigatorModel(context: mindmapContext, dataSource: fakeSource)
        await mindmapModel.reload().value
        precondition(mindmapModel.usesDirectoryTree, "mindmap navigator did not enable the directory tree")
        precondition(mindmapModel.treeIncludesRootDirectory)
        let rootRow = try require(mindmapModel.treeRows.first, "mindmap tree missing root directory row")
        precondition(rootRow.entry.path == canonicalProject && rootRow.depth == 0)
        precondition(rootRow.isExpanded && rootRow.childCount == 3)
        precondition(
            mindmapModel.treeRows.dropFirst().allSatisfy { $0.depth == 1 },
            "mindmap children were not indented below the root folder"
        )
        precondition(mindmapModel.statusText == "3 项", "root row inflated the item count")
        mindmapModel.toggleTreeDirectory(rootRow.entry)
        precondition(
            mindmapModel.treeRows.count == 1 && mindmapModel.treeRows.first?.isExpanded == false,
            "root directory did not collapse"
        )
        mindmapModel.toggleTreeDirectory(rootRow.entry)
        precondition(mindmapModel.treeRows.count == 4, "root directory did not expand")
        mindmapModel.searchText = "read"
        precondition(
            mindmapModel.filteredTreeRows.first?.entry.path == canonicalProject
                && mindmapModel.filteredTreeRows.contains { $0.entry.name == "README.md" },
            "mindmap search lost the root hierarchy"
        )

        let coordinator = EditorWindowRouteCoordinator()
        let documentRouter = FakeWindowRouter(tool: .document)
        coordinator.register(documentRouter)

        let request = EditorWindowRouteRequest(route: routeA, disposition: .focusExisting)
        let result = coordinator.route(request)
        precondition(result == .focused(routeA))
        precondition(documentRouter.requests == [request])

        let unavailable = coordinator.route(
            EditorWindowRouteRequest(
                route: EditorWindowRoute(tool: .git, instanceKey: .path(root.path)),
                disposition: .focusExisting
            )
        )
        guard case .unavailable(.git, _) = unavailable else {
            fail("an unregistered tool did not fail closed")
        }

        coordinator.unregister(tool: .document)
        guard case .unavailable(.document, _) = coordinator.route(request) else {
            fail("unregistering a tool did not remove its stable route handler")
        }

        print("Editor Navigator smoke passed")
    }

    private static func require<T>(_ value: T?, _ message: String) throws -> T {
        guard let value else { throw SmokeFailure(message: message) }
        return value
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Editor Navigator smoke failed: \(message)\n".utf8))
        exit(1)
    }
}

@MainActor
private final class FakeNavigatorDataSource: EditorNavigatorDataSource {
    let locations: [EditorLocation]
    let entries: [EditorNavigatorEntry]
    let summary: EditorVcsSummary?
    private(set) var loadedDirectories: [String] = []

    init(
        locations: [EditorLocation],
        entries: [EditorNavigatorEntry],
        summary: EditorVcsSummary? = nil
    ) {
        self.locations = locations
        self.entries = entries
        self.summary = summary
    }

    func loadLocations() async -> [EditorLocation] {
        locations
    }

    func loadEntries(in directory: String) async throws -> [EditorNavigatorEntry] {
        loadedDirectories.append(EditorPath.canonical(directory))
        return entries
    }

    func loadVcsSummary(in directory: String) async -> EditorVcsSummary? {
        summary
    }
}

@MainActor
private final class FakeWindowRouter: EditorWindowRouting {
    let routedTool: EditorToolIdentity
    private(set) var requests: [EditorWindowRouteRequest] = []

    init(tool: EditorToolIdentity) {
        routedTool = tool
    }

    func route(_ request: EditorWindowRouteRequest) -> EditorWindowRouteResult {
        requests.append(request)
        return .focused(request.route)
    }
}

private struct SmokeFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}
