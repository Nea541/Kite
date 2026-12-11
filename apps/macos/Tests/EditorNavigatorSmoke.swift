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
            kindLabel: "Markdown"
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
                    kindLabel: "Text"
                ),
                EditorNavigatorEntry(
                    path: project.appendingPathComponent("Alpha").path,
                    isDirectory: true,
                    kindLabel: "Folder"
                ),
                activeFile,
            ]
        )
        let model = EditorNavigatorModel(context: context, dataSource: fakeSource)
        await model.reload().value
        precondition(model.entries.count == 3)
        precondition(model.filteredEntries.first?.isDirectory == true, "folders were not sorted before files")
        precondition(model.context.locations.count == 2)
        precondition(model.context.locations.first(where: { $0.kind == .volume })?.storage?.usedFraction == 0.6)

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
    private(set) var loadedDirectories: [String] = []

    init(locations: [EditorLocation], entries: [EditorNavigatorEntry]) {
        self.locations = locations
        self.entries = entries
    }

    func loadLocations() async -> [EditorLocation] {
        locations
    }

    func loadEntries(in directory: String) async throws -> [EditorNavigatorEntry] {
        loadedDirectories.append(EditorPath.canonical(directory))
        return entries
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
