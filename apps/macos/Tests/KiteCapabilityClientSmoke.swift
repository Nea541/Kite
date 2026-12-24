import Darwin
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

        let sessionPath = root.appendingPathComponent("session.json")
        let settingsPath = root.appendingPathComponent("ui.json")
        precondition(setenv("KITE_SESSION_PATH", sessionPath.path, 1) == 0)
        precondition(setenv("KITE_UI_PREFERENCES_PATH", settingsPath.path, 1) == 0)
        let client = KiteCapabilityClient(core: KiteCore())

        let cancellationRace = KiteSearchCancellationRegistry()
        let raceEpoch = cancellationRace.register("race-request")
        precondition(cancellationRace.isCurrent("race-request", epoch: raceEpoch))
        precondition(!cancellationRace.cancel("race-request"))
        cancellationRace.markSubmitted("race-request", epoch: raceEpoch)
        precondition(!cancellationRace.isCurrent("race-request", epoch: raceEpoch))
        precondition(cancellationRace.cancel("race-request"))
        cancellationRace.unregister("race-request")
        precondition(cancellationRace.activeCount == 0)

        let submittedEpoch = cancellationRace.register("submitted-request")
        cancellationRace.markSubmitted("submitted-request", epoch: submittedEpoch)
        _ = cancellationRace.register("local-request")
        precondition(cancellationRace.cancelAll() == ["submitted-request"])
        cancellationRace.unregister("submitted-request")
        cancellationRace.unregister("local-request")
        precondition(cancellationRace.activeCount == 0)

        let selectedScope = vcsScope(
            path: root.appendingPathComponent("wc").appendingPathComponent("nested").appendingPathComponent("file.txt").path,
            repository: root.appendingPathComponent("wc").path
        )
        precondition(selectedScope["kind"] as? String == "paths")
        precondition(selectedScope["paths"] as? [String] == ["nested/file.txt"])
        let repositoryScope = vcsScope(
            path: root.appendingPathComponent("wc").path,
            repository: root.appendingPathComponent("wc").path
        )
        precondition(repositoryScope["kind"] as? String == "repository")

        for operation in [VcsOperationDto.fetch, .pull, .push, .commit(message: "fixture")] {
            switch vcsShortcutDispatch(for: operation) {
            case .capability:
                break
            case .legacyCancellable:
                preconditionFailure("workspace VCS operations must use the capability path")
            }
        }
        switch vcsShortcutDispatch(for: .stash) {
        case .legacyCancellable:
            break
        case .capability:
            preconditionFailure("stash must remain on the legacy cancellable path")
        }

        let progressMonitor = KiteCapabilityGitProgressMonitor()
        progressMonitor.update(operation: [
            "state": "running",
            "phase": "fetching",
            "progress": [
                "completed_units": 2,
                "total_units": 4,
                "processed_bytes": 10,
                "total_bytes": 20,
                "current_step": "fetching refs",
                "current_path": "origin/main",
            ],
        ], tool: "git_fetch")
        let progress = progressMonitor.snapshot()
        precondition(progress.phase == .transferring)
        precondition(progress.fraction == 0.5)
        precondition(progress.detail.contains("fetching refs"))
        precondition(progress.detail.contains("origin/main"))

        let listing = try client.filesList(path: root.path, sortBy: "name", ascending: true)
        precondition(listing.path == root.path)
        precondition(listing.entries.contains { $0.name == "alpha.txt" })
        precondition(listing.entries.first?.isDirectory == false)
        precondition(
            client.logicalContentSHA256("one\r\ntwo\r\n") ==
            "c3f9c8c283a2b1f2f1896f27a01cbe3cddc0c9d93f752e4639035a0f5b36f6e8"
        )

        let documentPath = root.appendingPathComponent("notes.md").path
        try Data("# Kite\n".utf8).write(to: URL(fileURLWithPath: documentPath))
        guard case .opened(let opened) = try client.openDocument(path: documentPath, mode: "edit") else {
            preconditionFailure("document_open must return a session")
        }
        precondition(opened.descriptor.contentClass == "markdown")
        let savedDocument = try client.saveDocument(opened, text: "# Kite\n\nUpdated\n")
        precondition(savedDocument.state.dirty == false)
        let capabilityDocumentState = try client.documentStatus(
            documentID: savedDocument.descriptor.documentID,
            workingCopySHA256: savedDocument.state.workingCopySHA256
        )
        precondition(capabilityDocumentState.state.revision == savedDocument.state.revision)
        let preview = try client.previewInspect(path: documentPath)
        precondition(preview.descriptor.contentClass == "markdown")
        precondition(preview.text?.contains("Updated") == true)
        try client.closeDocument(savedDocument, discardDirty: false)

        let answerPath = root.appendingPathComponent("agent-answer.md").path
        let savedAnswerPath = try client.saveTextAs(
            "# Agent answer\n",
            destinationPath: answerPath,
            overwriteConfirmed: false
        )
        precondition(savedAnswerPath == answerPath)
        precondition(FileManager.default.fileExists(atPath: answerPath))

        let fileOperationSources = root.appendingPathComponent("file-operation-sources", isDirectory: true)
        let fileOperationDestination = root.appendingPathComponent("file-operation-destination", isDirectory: true)
        try FileManager.default.createDirectory(at: fileOperationSources, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: fileOperationDestination, withIntermediateDirectories: true)
        var fileOperationPaths: [String] = []
        for index in 0..<205 {
            let path = fileOperationSources.appendingPathComponent(String(format: "item-%03d.txt", index))
            try Data("item \(index)".utf8).write(to: path)
            fileOperationPaths.append(path.path)
        }
        let fileOperation = try client.runFileOperation(
            kind: .copy,
            sources: fileOperationPaths,
            destination: fileOperationDestination.path,
            monitor: KiteCapabilityFileOperationMonitor()
        )
        precondition(fileOperation.items.count == 205)
        precondition(fileOperation.items.allSatisfy { $0.status == .completed })

        let archiveSource = root.appendingPathComponent("archive-source", isDirectory: true)
        try FileManager.default.createDirectory(at: archiveSource, withIntermediateDirectories: true)
        try Data("archive".utf8).write(to: archiveSource.appendingPathComponent("data.txt"))
        var archive = try client.archiveCreate(
            source: archiveSource.path,
            format: "zip",
            idempotencyKey: "swift-smoke-archive"
        )
        while !archive.isTerminal {
            Thread.sleep(forTimeInterval: 0.05)
            archive = try client.archiveStatus(
                operationID: archive.operationID,
                afterEventSeq: archive.nextEventSeq,
                waitMs: 1_000
            )
        }
        precondition(archive.state == "succeeded")
        precondition(archive.destinationPath.map { FileManager.default.fileExists(atPath: $0) } == true)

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
                "updates": [
                    "auto_update": false,
                    "channel": "preview",
                    "download_route": "https://mirror.example.com/",
                    "last_checked_at_unix_ms": 42,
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
        precondition(settings?.autoUpdate == false)
        precondition(settings?.updateChannel == "preview")
        precondition(settings?.downloadRoute == "https://mirror.example.com/")
        precondition(settings?.updateLastCheckedAtUnixMs == 42)
        let settingsUpdatesPatch = settings?.patch["updates"] as? [String: Any]
        precondition(settingsUpdatesPatch?["auto_update"] as? Bool == false)
        precondition(settingsUpdatesPatch?["channel"] as? String == "preview")
        precondition(settingsUpdatesPatch?["download_route"] as? String == "https://mirror.example.com/")

        let initialSettings = try client.settingsGet()
        precondition(initialSettings.autoUpdate)
        _ = try client.invoke("settings_update", arguments: [
            "expected_revision": initialSettings.revision,
            "mode": "merge",
            "settings": [
                "tools": [
                    "pinned": ["editor.vscode"],
                    "hidden": ["diff.kaleidoscope"],
                    "order": ["editor.vscode", "diff.kaleidoscope"],
                    "recent": ["editor.vscode"],
                ],
            ],
        ], mutating: true)
        var settingsWithRules = try client.settingsGet()
        settingsWithRules.autoUpdate = false
        settingsWithRules.updateChannel = "stable"
        settingsWithRules.downloadRoute = "127.0.0.1:7890"
        settingsWithRules.columnRules["/tmp/a"] = .default
        settingsWithRules.columnRules["/tmp/b"] = StoredColumnViewRule(
            sortKey: .modified,
            sortAscending: false,
            group: .modified,
            collapsedGroups: ["Today"]
        )
        var replacedSettings = try client.settingsUpdate(settingsWithRules)
        replacedSettings.columnRules.removeValue(forKey: "/tmp/b")
        _ = try client.settingsUpdate(replacedSettings)

        let rawSettingsResult = try client.invoke("settings_get", arguments: ["include_defaults": true])
        let rawSettings = rawSettingsResult.object["settings"] as? [String: Any] ?? [:]
        let rawTools = rawSettings["tools"] as? [String: Any] ?? [:]
        let rawUpdates = rawSettings["updates"] as? [String: Any] ?? [:]
        precondition(rawUpdates["auto_update"] as? Bool == false)
        precondition(rawUpdates["channel"] as? String == "stable")
        precondition(rawUpdates["download_route"] as? String == "127.0.0.1:7890")
        precondition(rawTools["pinned"] as? [String] == ["editor.vscode"])
        precondition(rawTools["hidden"] as? [String] == ["diff.kaleidoscope"])
        let rawColumns = rawSettings["columns"] as? [String: Any] ?? [:]
        let rawRules = rawColumns["rules"] as? [String: Any] ?? [:]
        precondition(rawRules["/tmp/a"] != nil)
        precondition(rawRules["/tmp/b"] == nil)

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
        let freshSessionArguments = client.sessionSaveArguments(session)
        precondition(freshSessionArguments["expected_revision"] == nil)
        guard let savedSession = try client.saveSession(session) else {
            preconditionFailure("session_save must return the persisted session")
        }
        precondition(savedSession.workbenchTabs.contains { $0.kind == .documents })
        guard let restoredSession = try client.restoreSession(fallbackDirectory: root.path) else {
            preconditionFailure("session_restore must return the persisted session")
        }
        let restoredDocuments = restoredSession.workbenchTabs.first { $0.kind == .documents }?.documents ?? []
        precondition(restoredDocuments.count == 1)
        precondition(restoredDocuments[0].documentId == "doc-1")
        precondition(restoredDocuments[0].providerId == "text")
        print("KiteCapabilityClientSmoke passed: \(listing.entries.count) entry")
    }
}