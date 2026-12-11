import AppKit
import Combine
import SwiftUI

enum KiteWorkbenchMode: String, CaseIterable, Identifiable, Hashable {
    case files
    case git
    case documents

    var id: Self { self }

    var title: String {
        switch self {
        case .files: return "Files"
        case .git: return "Git"
        case .documents: return "Documents"
        }
    }

    var systemImage: String {
        switch self {
        case .files: return "folder"
        case .git: return "arrow.triangle.branch"
        case .documents: return "doc.text"
        }
    }

    var shortcutHint: String {
        switch self {
        case .files: return "Command+1"
        case .git: return "Command+2"
        case .documents: return "Command+3"
        }
    }
}

@MainActor
final class KiteWorkbenchShellModel: ObservableObject {
    @Published private(set) var mode: KiteWorkbenchMode
    private weak var model: KiteModel?

    init(model: KiteModel) {
        self.model = model
        self.mode = .files
        if model.activeWorkbenchTabID != KiteWorkbenchMode.files.rawValue {
            model.setActiveWorkbenchTab(KiteWorkbenchMode.files.rawValue)
        }
    }

    func selectMode(_ mode: KiteWorkbenchMode, in hostWindow: NSWindow? = nil) {
        guard self.mode != mode else { return }
        let previousMode = self.mode
        let window = hostWindow ?? NSApp.keyWindow
        _ = KiteWorkbenchFocus.capture(for: previousMode.rawValue, in: window)
        KiteWorkbenchFocus.release(in: window)
        self.mode = mode
        model?.setActiveWorkbenchTab(mode.rawValue)
        KiteWorkbenchFocus.restoreSoon(for: mode.rawValue, in: window)
    }
}

@MainActor
final class KiteWorkbenchShellContextModel: ObservableObject {
    @Published private(set) var repositoryRoot: String?
    @Published private(set) var branch: String?
    @Published private(set) var detached = false
    @Published private(set) var shortHash: String?
    @Published private(set) var ahead: UInt32 = 0
    @Published private(set) var behind: UInt32 = 0
    @Published private(set) var scopeTitle: String?

    private weak var model: KiteModel?
    private weak var workspace: KiteGitWorkspaceModel?
    private var gitObservation: AnyCancellable?
    private var headRefreshTask: Task<Void, Never>?

    var repositoryName: String? {
        repositoryRoot.flatMap(KiteWorkbenchContextPolicy.repositoryName(rootPath:))
    }

    var branchDisplay: String? {
        KiteWorkbenchContextPolicy.branchLabel(
            branch: branch,
            detached: detached,
            shortHash: shortHash,
            ahead: ahead,
            behind: behind
        )
    }

    var isGitScoped: Bool {
        scopeTitle != nil
    }

    func refreshGitContext(
        model: KiteModel,
        path: String,
        includeScope: Bool
    ) async {
        self.model = model
        let summary = await model.gitHeadSummary(path: path)
        guard !Task.isCancelled else { return }
        apply(summary)
        guard summary != nil else {
            scopeTitle = nil
            gitObservation = nil
            headRefreshTask?.cancel()
            headRefreshTask = nil
            workspace = nil
            return
        }

        guard includeScope, let repositoryRoot else {
            scopeTitle = nil
            gitObservation = nil
            workspace = nil
            return
        }

        let workspace = KiteGitWorkspaceRegistry.shared.workspace(
            model: model,
            repositoryRoot: repositoryRoot
        )
        observeScope(for: workspace)
    }

    func clearGitScope() {
        guard let workspace else { return }
        Task { @MainActor [weak self, weak workspace] in
            await workspace?.logModel.clearScope()
            guard let self, let workspace, self.workspace === workspace else {
                return
            }
            updateScope(for: workspace)
        }
    }

    private func observeScope(for workspace: KiteGitWorkspaceModel) {
        if self.workspace === workspace, gitObservation != nil {
            updateScope(for: workspace)
            return
        }
        self.workspace = workspace
        gitObservation = workspace.logModel.$scope
            .combineLatest(workspace.logModel.$context)
            .receive(on: RunLoop.main)
            .sink { [weak self, weak workspace] _ in
                MainActor.assumeIsolated {
                    guard let self, let workspace else { return }
                    self.updateScope(for: workspace)
                    self.scheduleHeadRefresh(for: workspace)
                }
            }
        updateScope(for: workspace)
        scheduleHeadRefresh(for: workspace)
    }

    private func updateScope(for workspace: KiteGitWorkspaceModel) {
        switch workspace.logModel.scope {
        case .repository:
            scopeTitle = nil
        case .directory(let path):
            scopeTitle = KiteWorkbenchContextPolicy.scopedPathLabel(
                kind: "directory",
                path: path
            )
        case .file(let path):
            scopeTitle = KiteWorkbenchContextPolicy.scopedPathLabel(
                kind: "file",
                path: path
            )
        }
    }

    private func apply(_ summary: GitHeadSummaryDto?) {
        guard let summary else {
            repositoryRoot = nil
            branch = nil
            detached = false
            shortHash = nil
            ahead = 0
            behind = 0
            return
        }
        repositoryRoot = summary.repositoryRoot
        branch = summary.branch
        detached = summary.detached
        shortHash = summary.shortHash
        ahead = summary.ahead
        behind = summary.behind
    }

    private func scheduleHeadRefresh(for workspace: KiteGitWorkspaceModel) {
        headRefreshTask?.cancel()
        guard let model else { return }
        let root = workspace.repositoryRoot
        headRefreshTask = Task { @MainActor [weak self, weak workspace] in
            try? await Task.sleep(for: .milliseconds(120))
            guard !Task.isCancelled, let self, let workspace,
                  self.workspace === workspace else {
                return
            }
            let summary = await model.gitHeadSummary(path: root)
            guard !Task.isCancelled, self.workspace === workspace else { return }
            apply(summary)
            updateScope(for: workspace)
        }
    }
}

@MainActor
struct KiteWorkbenchShell<Files: View>: View {
    @ObservedObject private var model: KiteModel
    @StateObject private var shell: KiteWorkbenchShellModel
    @StateObject private var hostContext: KiteWorkbenchHostContext

    private let files: Files

    init(model: KiteModel, @ViewBuilder files: () -> Files) {
        self.model = model
        self.files = files()
        _shell = StateObject(wrappedValue: KiteWorkbenchShellModel(model: model))
        _hostContext = StateObject(wrappedValue: KiteWorkbenchHostContext())
    }

    var body: some View {
        files
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(KiteGlassBackdrop())
            .background(KiteWorkbenchWindowBridge(hostContext: hostContext))
            .environmentObject(hostContext)
            .onAppear {
                hostContext.model = model
                hostContext.shellModel = shell
                hostContext.windowTitle = windowTitle
                KiteWorkbenchCommandRouter.shared.register(hostContext)
            }
            .onChange(of: windowTitle) { title in
                hostContext.windowTitle = title
                hostContext.window?.title = title
            }
    }

    private var windowTitle: String {
        "Kite — " + KiteWorkbenchContextPolicy.projectName(rootPath: model.currentPath)
    }
}
