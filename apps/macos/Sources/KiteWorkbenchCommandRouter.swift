import AppKit
import Combine
import Darwin
import Foundation

enum KiteWorkbenchDocumentRoute: Equatable {
    case text
    case mindmap
    case external

    static func resolve(viewKind: String) -> KiteWorkbenchDocumentRoute {
        switch viewKind {
        case "text":
            return .text
        case "mindmap":
            return .mindmap
        default:
            return .external
        }
    }
}

enum KiteWorkbenchPathPolicy {
    private struct FileIdentity: Equatable {
        let device: dev_t
        let inode: ino_t
    }

    static func canonicalURL(_ url: URL) -> URL {
        let standardized = url.standardizedFileURL
        var probe = standardized
        var missingComponents: [String] = []
        while true {
            if let resolved = realPath(probe.path) {
                var result = URL(fileURLWithPath: resolved)
                for component in missingComponents.reversed() {
                    result.appendPathComponent(component)
                }
                return result
            }
            let parent = probe.deletingLastPathComponent()
            if parent.path == probe.path { break }
            missingComponents.append(probe.lastPathComponent)
            probe = parent
        }
        return standardized.resolvingSymlinksInPath()
    }

    /// POSIX `realpath` resolves aliases such as `/tmp -> /private/tmp`
    /// consistently with the Rust Core. Foundation's
    /// `resolvingSymlinksInPath()` leaves those system aliases unresolved.
    private static func realPath(_ path: String) -> String? {
        guard let resolved = realpath(path, nil) else { return nil }
        defer { free(resolved) }
        return String(cString: resolved)
    }

    static func canonicalPath(_ path: String) -> String {
        guard !path.isEmpty else { return "" }
        return canonicalURL(URL(fileURLWithPath: path)).path
    }

    static func sameFile(_ lhs: String, _ rhs: String) -> Bool {
        guard !lhs.isEmpty, !rhs.isEmpty else { return false }
        let left = canonicalURL(URL(fileURLWithPath: lhs))
        let right = canonicalURL(URL(fileURLWithPath: rhs))
        if left.path == right.path { return true }
        if let leftID = fileIdentity(left), let rightID = fileIdentity(right) {
            return leftID == rightID
        }
        guard !FileManager.default.fileExists(atPath: left.path),
              !FileManager.default.fileExists(atPath: right.path) else {
            return false
        }
        if caseInsensitiveVolume(at: left.deletingLastPathComponent()) {
            return left.path.compare(
                right.path,
                options: [.caseInsensitive, .diacriticInsensitive],
                locale: Locale(identifier: "en_US_POSIX")
            ) == .orderedSame
        }
        return false
    }

    static func conflictingPath(
        for destination: String,
        among paths: [String]
    ) -> String? {
        guard !canonicalPath(destination).isEmpty else { return nil }
        return paths.first {
            sameFile($0, destination)
        }
    }

    private static func fileIdentity(_ url: URL) -> FileIdentity? {
        var value = stat()
        guard stat(url.path, &value) == 0 else { return nil }
        return FileIdentity(device: value.st_dev, inode: value.st_ino)
    }

    private static func caseInsensitiveVolume(at directory: URL) -> Bool {
        let values = try? directory.resourceValues(
            forKeys: [.volumeSupportsCaseSensitiveNamesKey]
        )
        return values?.volumeSupportsCaseSensitiveNames == false
    }
}

enum KiteWorkbenchContextPolicy {
    static func projectName(rootPath: String) -> String {
        let canonical = KiteWorkbenchPathPolicy.canonicalPath(rootPath)
        guard !canonical.isEmpty else { return "Kite" }
        if canonical == "/" { return "/" }
        let name = URL(fileURLWithPath: canonical).lastPathComponent
        return name.isEmpty ? canonical : name
    }

    static func relativeLocation(currentPath: String, rootPath: String) -> String {
        let current = KiteWorkbenchPathPolicy.canonicalPath(currentPath)
        let root = KiteWorkbenchPathPolicy.canonicalPath(rootPath)
        guard !current.isEmpty else { return "" }
        guard !root.isEmpty else { return current }
        if current == root { return "." }
        let prefix = root == "/" ? "/" : root + "/"
        guard current.hasPrefix(prefix) else { return current }
        return String(current.dropFirst(prefix.count))
    }

    static func repositoryName(rootPath: String) -> String? {
        let name = projectName(rootPath: rootPath)
        return name == "Kite" ? nil : name
    }

    static func branchLabel(
        branch: String?,
        detached: Bool,
        shortHash: String?,
        ahead: UInt32,
        behind: UInt32
    ) -> String? {
        let trimmedBranch = branch?.trimmingCharacters(in: .whitespacesAndNewlines)
        let identity: String?
        if let trimmedBranch, !trimmedBranch.isEmpty {
            identity = trimmedBranch
        } else if let shortHash, !shortHash.isEmpty {
            identity = detached ? "detached@\(shortHash)" : shortHash
        } else {
            identity = detached ? "detached HEAD" : nil
        }
        guard var identity else { return nil }
        if ahead > 0 {
            identity += " ↑\(ahead)"
        }
        if behind > 0 {
            identity += " ↓\(behind)"
        }
        return identity
    }

    static func scopedPathLabel(kind: String, path: String) -> String? {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "." else { return nil }
        switch kind {
        case "directory":
            return "Directory: \(trimmed)"
        case "file":
            return "File: \(trimmed)"
        default:
            return trimmed
        }
    }

    static func windowTitle(
        mode: String,
        projectName: String,
        location: String,
        repositoryName: String?,
        branch: String?,
        documentTitle: String?,
        isDirty: Bool
    ) -> String {
        let project = projectName.isEmpty ? "Kite" : projectName
        switch mode {
        case "files":
            if location.isEmpty || location == "." {
                return "Kite — \(project)"
            }
            return "Kite — \(project) — \(location)"
        case "git":
            let repository = repositoryName.flatMap { $0.isEmpty ? nil : $0 } ?? "Repository"
            let branchName = branch.flatMap { $0.isEmpty ? nil : $0 }
            if let branchName {
                return "Kite — \(project) — Git — \(repository)/\(branchName)"
            }
            return "Kite — \(project) — Git — \(repository)"
        case "documents":
            if let documentTitle, !documentTitle.isEmpty {
                return "Kite — \(project) — \(documentTitle)\(isDirty ? "●" : "")"
            }
            return "Kite — \(project) — Documents"
        default:
            return "Kite — \(project)"
        }
    }
}

struct KiteWorkbenchDirtyDocument: Identifiable, Equatable {
    let id: UUID
    let title: String
}

enum KiteWorkbenchCloseDecision: Equatable {
    case saveSucceeded
    case saveFailed
    case discard
    case cancel
}

enum KiteWorkbenchClosePlanState: Equatable {
    case prompting(KiteWorkbenchDirtyDocument)
    case completed
    case saveFailed
    case cancelled
}

struct KiteWorkbenchDirtyClosePlan {
    private let documents: [KiteWorkbenchDirtyDocument]
    private var index = 0

    init(documents: [KiteWorkbenchDirtyDocument]) {
        self.documents = documents
    }

    var current: KiteWorkbenchDirtyDocument? {
        documents.indices.contains(index) ? documents[index] : nil
    }

    var state: KiteWorkbenchClosePlanState {
        current.map(KiteWorkbenchClosePlanState.prompting) ?? .completed
    }

    mutating func record(_ decision: KiteWorkbenchCloseDecision) -> KiteWorkbenchClosePlanState {
        switch decision {
        case .cancel:
            return .cancelled
        case .saveFailed:
            return .saveFailed
        case .saveSucceeded, .discard:
            index += 1
            return state
        }
    }
}

#if !KITE_WORKBENCH_SMOKE
@MainActor
final class KiteWorkbenchHostContext: ObservableObject {
    let id = UUID()

    weak var model: KiteModel?
    weak var shellModel: KiteWorkbenchShellModel?
    weak var documentsWorkspace: KiteDocumentsWorkspaceModel?
    weak var window: NSWindow?

    @Published var documentContextTitle: String?
    @Published var documentContextIsDirty = false
    @Published var documentContextIsReadOnly = false
    @Published var windowTitle = "Kite"

    var allowNextWindowClose = false
}

@MainActor
final class KiteWorkbenchCommandRouter: ObservableObject {
    static let shared = KiteWorkbenchCommandRouter()

    private var hosts: [ObjectIdentifier: KiteWorkbenchHostContext] = [:]
    private var pendingDocumentPaths: [String] = []

    private init() {}

    func register(_ host: KiteWorkbenchHostContext) {
        guard let window = host.window else { return }
        hosts[ObjectIdentifier(window)] = host
        window.title = host.windowTitle
        flushPendingDocumentsIfPossible()
    }

    func unregister(_ host: KiteWorkbenchHostContext) {
        guard let window = host.window else { return }
        hosts.removeValue(forKey: ObjectIdentifier(window))
    }

    var isMainShellKey: Bool {
        currentHost != nil
    }

    var isDocumentsActive: Bool {
        currentHost?.documentsWorkspace != nil
    }

    /// Unified document-open entry point for platform open actions.
    ///
    /// File URLs are deliberately routed through Documents even when another
    /// mode is active. Unknown and office formats still fall back to
    /// NSWorkspace inside the Documents workspace.
    @discardableResult
    func openDocuments(_ paths: [String], queueIfUnavailable: Bool = true) -> Bool {
        let requested = uniqueCanonicalPaths(paths)
        guard !requested.isEmpty else { return false }

        var converted = false
        var normalized: [String] = []
        for path in requested {
            if KitePlatform.requiresMindmapConversion(path) {
                converted = true
                KiteMindmapDirectOpen.convertIfNeeded(sourcePath: path) { result in
                    switch result {
                    case .success(let outputPath):
                        KiteMindmapDirectOpen.openInWorkspace(outputPath)
                    case .failure(let error):
                        KiteMindmapDirectOpen.presentError(error)
                    }
                }
            } else {
                normalized.append(path)
            }
        }
        guard !normalized.isEmpty else { return converted }

        if let host = currentHost ?? visibleHost,
           let documentsWorkspace = host.documentsWorkspace {
            host.shellModel?.selectMode(.documents, in: host.window)
            return documentsWorkspace.open(paths: normalized)
        }

        let integration = KiteInteractionV2Integration.shared
        guard integration.isInstalled else {
            guard queueIfUnavailable else { return converted }
            pendingDocumentPaths = uniqueCanonicalPaths(pendingDocumentPaths + normalized)
            return true
        }

        var opened = converted
        for path in normalized {
            if KitePlatform.isMindmapFile(path) {
                KiteMindmapWindowController.open(path: path)
                opened = true
            } else {
                opened = integration.openDocument(path: path, queueIfUnavailable: false) || opened
            }
        }
        if opened { return true }

        guard queueIfUnavailable else { return false }
        pendingDocumentPaths = uniqueCanonicalPaths(pendingDocumentPaths + normalized)
        return true
    }

    @discardableResult
    func switchMode(_ mode: KiteWorkbenchMode) -> Bool {
        guard let host = currentHost, let shellModel = host.shellModel else { return false }
        shellModel.selectMode(mode, in: host.window)
        return true
    }

    @discardableResult
    func save() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        return documentsWorkspace.saveActive()
    }

    @discardableResult
    func saveAs() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        return documentsWorkspace.saveAsActive()
    }

    @discardableResult
    func goToDefinition() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace else {
            return false
        }
        return documentsWorkspace.requestDefinitionAtActiveDocument()
    }

    @discardableResult
    func showFind(replace: Bool) -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.showFindInActive(replace: replace)
        return true
    }

    @discardableResult
    func nextTab() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace else {
            return false
        }
        documentsWorkspace.nextTab()
        return true
    }

    @discardableResult
    func previousTab() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace else {
            return false
        }
        documentsWorkspace.previousTab()
        return true
    }

    @discardableResult
    func closeTab() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace = currentHost?.documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.closeActive()
        return true
    }

    var hasUnsavedDocuments: Bool {
        hosts.values.contains { host in
            !(host.documentsWorkspace?.dirtyTabs.isEmpty ?? true)
        }
    }

    func confirmApplicationTermination() -> Bool {
        let documentHosts = hosts.values.filter { $0.documentsWorkspace != nil }
        for host in documentHosts {
            guard host.documentsWorkspace?.confirmCloseAll(scope: .application) ?? true else {
                return false
            }
        }
        for host in documentHosts {
            // NSApplication closes windows after termination approval. Do not
            // ask about the same dirty documents again in windowShouldClose.
            host.allowNextWindowClose = true
        }
        return true
    }

    func shouldCloseMainWindow(_ window: NSWindow) -> Bool {
        guard let host = hosts[ObjectIdentifier(window)] else { return true }
        if host.allowNextWindowClose {
            host.allowNextWindowClose = false
            return true
        }
        return host.documentsWorkspace?.confirmCloseAll(scope: .window) ?? true
    }

    private var currentHost: KiteWorkbenchHostContext? {
        guard let keyWindow = NSApp.keyWindow else { return nil }
        return hosts[ObjectIdentifier(keyWindow)]
    }

    private var visibleHost: KiteWorkbenchHostContext? {
        hosts.values.first {
            $0.window?.isVisible == true && $0.documentsWorkspace != nil
        }
    }

    private func flushPendingDocumentsIfPossible() {
        guard !pendingDocumentPaths.isEmpty else { return }
        let host = currentHost ?? visibleHost
        guard let host, host.documentsWorkspace != nil else { return }
        let paths = pendingDocumentPaths
        pendingDocumentPaths.removeAll()
        _ = openDocuments(paths)
    }

    private func uniqueCanonicalPaths(_ paths: [String]) -> [String] {
        var seen = Set<String>()
        return paths.compactMap { path in
            let canonical = KiteWorkbenchPathPolicy.canonicalPath(path)
            guard !canonical.isEmpty, seen.insert(canonical).inserted else {
                return nil
            }
            return canonical
        }
    }
}
#endif
