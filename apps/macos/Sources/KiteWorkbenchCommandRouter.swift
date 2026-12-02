import AppKit
import Combine
import Foundation

enum KiteWorkbenchOpenKind: Equatable {
    case text
    case mindmap
    case external
}

enum KiteWorkbenchOpenRouting {
    static func kind(
        resolvedProviderID: String,
        preferredProviderID: String? = nil
    ) -> KiteWorkbenchOpenKind {
        let preferred = preferredProviderID?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let provider: String
        if let preferred,
           ["markdown", "text", "xmind"].contains(preferred) {
            provider = preferred
        } else {
            provider = resolvedProviderID
        }

        switch provider {
        case "markdown", "text":
            return .text
        case "xmind":
            return .mindmap
        default:
            return .external
        }
    }
}

enum KiteWorkbenchPathPolicy {
    static func canonicalPath(_ path: String) -> String {
        guard !path.isEmpty else { return "" }
        return URL(fileURLWithPath: path)
            .standardizedFileURL
            .resolvingSymlinksInPath()
            .path
    }

    static func conflictingPath(
        for destination: String,
        among paths: [String]
    ) -> String? {
        let canonicalDestination = canonicalPath(destination)
        guard !canonicalDestination.isEmpty else { return nil }
        return paths.first {
            canonicalPath($0) == canonicalDestination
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
final class KiteWorkbenchCommandRouter: ObservableObject {
    static let shared = KiteWorkbenchCommandRouter()

    @Published private(set) var documentContextTitle: String?
    @Published private(set) var documentContextIsDirty = false

    private weak var model: KiteModel?
    private weak var shellModel: KiteWorkbenchShellModel?
    private weak var documentsWorkspace: KiteDocumentsWorkspaceModel?
    private weak var mainWindow: NSWindow?
    private var pendingDocumentPaths: [String] = []
    private var allowNextMainWindowClose = false

    private init() {}

    func register(model: KiteModel, shellModel: KiteWorkbenchShellModel) {
        self.model = model
        self.shellModel = shellModel
        flushPendingDocumentsIfPossible()
    }

    func register(documentsWorkspace: KiteDocumentsWorkspaceModel) {
        self.documentsWorkspace = documentsWorkspace
        flushPendingDocumentsIfPossible()
        documentsWorkspace.publishCommandContext()
    }

    func register(mainWindow: NSWindow) {
        self.mainWindow = mainWindow
    }

    func updateDocumentContext(title: String?, isDirty: Bool) {
        documentContextTitle = title
        documentContextIsDirty = isDirty
    }

    var isMainShellKey: Bool {
        mainWindow?.isKeyWindow == true
    }

    var isDocumentsActive: Bool {
        isMainShellKey && shellModel?.mode == .documents
    }

    /// Unified document-open entry point for platform open actions.
    ///
    /// File URLs are deliberately routed through Documents even when another
    /// mode is active. Unknown and office formats still fall back to
    /// NSWorkspace inside the Documents workspace.
    @discardableResult
    func openDocuments(_ paths: [String]) -> Bool {
        let normalized = uniqueCanonicalPaths(paths)
        guard !normalized.isEmpty else { return false }

        guard let documentsWorkspace else {
            pendingDocumentPaths = uniqueCanonicalPaths(pendingDocumentPaths + normalized)
            return true
        }

        shellModel?.selectMode(.documents)
        return documentsWorkspace.open(paths: normalized)
    }

    @discardableResult
    func switchMode(_ mode: KiteWorkbenchMode) -> Bool {
        guard isMainShellKey, let shellModel else { return false }
        shellModel.selectMode(mode)
        return true
    }

    @discardableResult
    func save() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        return documentsWorkspace.saveActive()
    }

    @discardableResult
    func saveAs() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        return documentsWorkspace.saveAsActive()
    }

    @discardableResult
    func showFind(replace: Bool) -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.showFindInActive(replace: replace)
        return true
    }

    @discardableResult
    func nextTab() -> Bool {
        guard isDocumentsActive, let documentsWorkspace else {
            return false
        }
        documentsWorkspace.nextTab()
        return true
    }

    @discardableResult
    func previousTab() -> Bool {
        guard isDocumentsActive, let documentsWorkspace else {
            return false
        }
        documentsWorkspace.previousTab()
        return true
    }

    @discardableResult
    func closeTab() -> Bool {
        guard isDocumentsActive,
              let documentsWorkspace,
              documentsWorkspace.activeTab != nil else {
            return false
        }
        documentsWorkspace.closeActive()
        return true
    }

    func confirmApplicationTermination() -> Bool {
        let allowed = documentsWorkspace?.confirmCloseAll(scope: .application) ?? true
        if allowed {
            // NSApplication closes windows after termination approval. Do not
            // ask about the same dirty documents again in windowShouldClose.
            allowNextMainWindowClose = true
        }
        return allowed
    }

    func shouldCloseMainWindow(_ window: NSWindow) -> Bool {
        if let mainWindow, mainWindow !== window {
            return true
        }
        if allowNextMainWindowClose {
            allowNextMainWindowClose = false
            return true
        }
        return documentsWorkspace?.confirmCloseAll(scope: .window) ?? true
    }

    private func flushPendingDocumentsIfPossible() {
        guard documentsWorkspace != nil, !pendingDocumentPaths.isEmpty else { return }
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
