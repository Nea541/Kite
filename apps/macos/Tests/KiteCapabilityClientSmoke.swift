import Foundation

enum BrowserColumnSortKey: String, Codable {
    case name
    case modified
    case kind
    case size
}

enum BrowserColumnGroup: String, Codable {
    case none
    case kind
    case extensionName
    case modified
}

struct StoredColumnViewRule: Codable, Equatable {
    var sortKey: BrowserColumnSortKey = .name
    var sortAscending: Bool = true
    var group: BrowserColumnGroup = .none
    var collapsedGroups: Set<String> = []

    static let `default` = StoredColumnViewRule()

    var withoutCollapsedGroups: StoredColumnViewRule {
        var value = self
        value.collapsedGroups = []
        return value
    }
}

@main
struct KiteCapabilityClientSmoke {
    static func main() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-capability-smoke-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try Data("alpha".utf8).write(to: root.appendingPathComponent("alpha.txt"))

        let client = KiteCapabilityClient(core: KiteCore())
        let listing = try client.filesList(path: root.path, sortBy: "name", ascending: true)
        precondition(listing.path == root.path)
        precondition(listing.entries.contains { $0.name == "alpha.txt" })
        precondition(listing.entries.first?.isDirectory == false)

        let settings = KiteSettingsSnapshot(data: [
            "settings": [
                "revision": "rev_test",
                "startup": ["restore_session": false],
                "appearance": "dark",
                "layout": ["sidebar_visible": false],
                "git": [
                    "auto_fetch": true,
                    "branch_favorites": ["/tmp/repo": ["main"]],
                    "protected_patterns": ["/tmp/repo": ["release/*"]],
                ],
                "columns": [
                    "default_rule": [
                        "sort": ["key": "modified", "ascending": false],
                        "group": "extension",
                        "collapsed_groups": ["TXT"],
                    ],
                    "rules": [:],
                ],
            ],
        ])
        precondition(settings?.revision == "rev_test")
        precondition(settings?.restoreSession == false)
        precondition(settings?.branchFavorites["/tmp/repo"] == Set(["main"]))
        precondition(settings?.defaultColumnRule.sortKey == .modified)
        precondition((settings?.patch["appearance"] as? String) == "dark")

        let session = SessionStateDto(
            schemaVersion: 2,
            activeTab: 0,
            tabs: [SessionTabDto(currentDirectory: root.path, viewMode: "columns", showPathBar: true)],
            workbenchTabs: [
                WorkbenchTab(id: "files", kind: .files, title: "Files", closable: false,
                             documents: [], activeDocumentTab: nil),
                WorkbenchTab(id: "documents", kind: .documents, title: "Documents", closable: false,
                             documents: [DocumentTab(documentId: "doc-1", path: root.appendingPathComponent("alpha.txt").path,
                                                      providerId: "text", viewState: nil)],
                             activeDocumentTab: "doc-1"),
            ],
            activeWorkbenchTab: "documents",
            gitClientWindows: []
        )
        let document = client.makeSessionDocument(session)
        let workspaces = document["workspaces"] as? [[String: Any]] ?? []
        let documentsWorkspace = workspaces.first { $0["kind"] as? String == "documents" }
        let documentTab = (documentsWorkspace?["tabs"] as? [[String: Any]])?.first
        let documentState = documentTab?["state"] as? [String: Any]
        precondition(documentTab?["kind"] as? String == "documents")
        precondition(documentState?["schema"] as? String == "kite.document.tab")
        precondition(documentState?["schema_version"] as? Int == 1)
        print("KiteCapabilityClientSmoke passed: \(listing.entries.count) entry")
    }
}
