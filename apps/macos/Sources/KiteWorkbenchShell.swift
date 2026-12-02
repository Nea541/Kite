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
        self.mode = KiteWorkbenchMode(rawValue: model.activeWorkbenchTabID) ?? .files
    }

    func selectMode(_ mode: KiteWorkbenchMode) {
        guard self.mode != mode else { return }
        let previousMode = self.mode
        let window = NSApp.keyWindow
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
        if let context = workspace.logModel.logContext {
            branch = context.currentBranch
        }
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
struct KiteWorkbenchShell<Files: View, Git: View, Documents: View>: View {
    @ObservedObject private var model: KiteModel
    @StateObject private var shell: KiteWorkbenchShellModel
    @StateObject private var context: KiteWorkbenchShellContextModel
    @StateObject private var hostContext: KiteWorkbenchHostContext

    private let files: Files
    private let git: Git
    private let documents: Documents

    init(
        model: KiteModel,
        @ViewBuilder files: () -> Files,
        @ViewBuilder git: () -> Git,
        @ViewBuilder documents: () -> Documents
    ) {
        self.model = model
        self.files = files()
        self.git = git()
        self.documents = documents()
        _shell = StateObject(wrappedValue: KiteWorkbenchShellModel(model: model))
        _context = StateObject(wrappedValue: KiteWorkbenchShellContextModel())
        _hostContext = StateObject(wrappedValue: KiteWorkbenchHostContext())
    }

    var body: some View {
        VStack(spacing: 0) {
            modeBar
            contextBar
            workspaceStack
        }
        .background(KiteGlassBackdrop())
        .background(KiteWorkbenchWindowBridge(hostContext: hostContext))
        .environmentObject(hostContext)
        .onAppear {
            hostContext.model = model
            hostContext.shellModel = shell
            hostContext.windowTitle = windowTitle
            KiteWorkbenchCommandRouter.shared.register(hostContext)
            if shell.mode == .documents {
                KiteWorkbenchFocus.releaseSoon()
            }
        }
        .onChange(of: windowTitle) { title in
            hostContext.windowTitle = title
            hostContext.window?.title = title
        }
        .task(id: contextRefreshKey) {
            await context.refreshGitContext(
                model: model,
                path: model.currentPath,
                includeScope: shell.mode == .git
            )
        }
    }

    private var modeBar: some View {
        KiteGlassEffectContainer(spacing: 4) {
            HStack(spacing: 4) {
                Color.clear
                    .frame(width: KiteTheme.trafficLightInset, height: 1)
                    .contentShape(Rectangle())

                ForEach(KiteWorkbenchMode.allCases) { item in
                    Button {
                        shell.selectMode(item)
                    } label: {
                        Label(item.title, systemImage: item.systemImage)
                            .labelStyle(.titleAndIcon)
                            .font(.system(size: 12, weight: .semibold))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 7)
                            .frame(maxWidth: .infinity, alignment: .center)
                            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(shell.mode == item ? Color.accentColor : Color.primary)
                    .kiteGlass(
                        shell.mode == item ? .selection : .clear,
                        cornerRadius: 9
                    )
                    .accessibilityIdentifier("workbench.mode.\(item.rawValue)")
                    .accessibilityLabel("\(item.title) workspace")
                    .accessibilityValue(shell.mode == item ? "selected" : "not selected")
                    .accessibilityHint("Switch with \(item.shortcutHint)")
                    .accessibilityAddTraits(shell.mode == item ? .isSelected : [])
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("workbench.modes")
        .accessibilityLabel("Workbench modes")
    }

    private var workspaceStack: some View {
        ZStack {
            files
                .opacity(shell.mode == .files ? 1 : 0)
                .allowsHitTesting(shell.mode == .files)
                .disabled(shell.mode != .files)
                .accessibilityHidden(shell.mode != .files)

            git
                .opacity(shell.mode == .git ? 1 : 0)
                .allowsHitTesting(shell.mode == .git)
                .disabled(shell.mode != .git)
                .accessibilityHidden(shell.mode != .git)

            documents
                .opacity(shell.mode == .documents ? 1 : 0)
                .allowsHitTesting(shell.mode == .documents)
                .disabled(shell.mode != .documents)
                .accessibilityHidden(shell.mode != .documents)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var contextBar: some View {
        HStack(spacing: 8) {
            contextPill(
                systemImage: shell.mode.systemImage,
                title: shell.mode.title,
                help: "\(shell.mode.title) workspace",
                identifier: "workbench.context.mode",
                priority: 3
            )

            Divider()
                .frame(height: 12)

            contextPill(
                systemImage: "folder",
                title: projectName,
                help: projectRoot,
                identifier: "workbench.context.project",
                priority: 2
            )

            contextPill(
                systemImage: "point.topleft.down.to.point.bottomright.curvepath",
                title: locationTitle,
                help: model.currentPath,
                identifier: "workbench.context.path",
                priority: 0
            )

            if let repositoryName = context.repositoryName {
                Divider()
                    .frame(height: 12)
                contextPill(
                    systemImage: "externaldrive.connected.to.line.below",
                    title: repositoryName,
                    help: context.repositoryRoot ?? repositoryName,
                    identifier: "workbench.context.repository",
                    priority: 2
                )
                if let branch = context.branchDisplay {
                    contextPill(
                        systemImage: "arrow.triangle.branch",
                        title: branch,
                        help: "Current Git branch",
                        identifier: "workbench.context.branch",
                        priority: 2
                    )
                }
            }

            if shell.mode == .git, let scopeTitle = context.scopeTitle {
                HStack(spacing: 4) {
                    Image(systemName: "scope")
                        .font(.system(size: 9, weight: .semibold))
                    Text(scopeTitle)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Button {
                        context.clearGitScope()
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.system(size: 9))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear Git scope")
                }
                .font(.caption)
                .foregroundStyle(Color.accentColor)
                .padding(.horizontal, 7)
                .padding(.vertical, 3)
                .background(Color.accentColor.opacity(0.12), in: Capsule())
                .help("Clear Git scope and return to the repository")
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("workbench.context.scope")
                .accessibilityLabel("Git scope \(scopeTitle)")
            }

            Spacer(minLength: 4)

            if shell.mode == .documents {
                if let documentTitle = hostContext.documentContextTitle {
                    Divider()
                        .frame(height: 12)
                    contextPill(
                        systemImage: "doc.text",
                        title: documentTitle,
                        help: documentTitle,
                        identifier: "workbench.context.document",
                        priority: 4
                    )
                    Text(
                        hostContext.documentContextIsReadOnly
                            ? "Read-only"
                            : (hostContext.documentContextIsDirty ? "● Unsaved" : "Saved")
                    )
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(
                            hostContext.documentContextIsDirty || hostContext.documentContextIsReadOnly
                                ? Color.orange
                                : Color.secondary
                        )
                        .accessibilityIdentifier("workbench.context.dirty")
                        .accessibilityValue(
                            hostContext.documentContextIsReadOnly
                                ? "read only"
                                : (hostContext.documentContextIsDirty ? "unsaved changes" : "saved")
                        )
                } else {
                    Text("No active document")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("workbench.context.document")
                }
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 30)
        .kiteGlass(.control, cornerRadius: 10)
        .padding(.horizontal, 10)
        .padding(.top, 2)
        .padding(.bottom, 6)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("workbench.context")
        .accessibilityLabel(contextAccessibilityLabel)
    }

    private var contextRefreshKey: String {
        "\(shell.mode.rawValue)|\(model.currentPath)|\(model.activeTabID?.uuidString ?? "")"
    }

    private var projectRoot: String {
        model.activeTab?.columns.first?.path ?? model.currentPath
    }

    private var projectName: String {
        KiteWorkbenchContextPolicy.projectName(rootPath: projectRoot)
    }

    private var locationTitle: String {
        let location = KiteWorkbenchContextPolicy.relativeLocation(
            currentPath: model.currentPath,
            rootPath: projectRoot
        )
        return location.isEmpty ? "No current path" : location
    }

    private var windowTitle: String {
        KiteWorkbenchContextPolicy.windowTitle(
            mode: shell.mode.rawValue,
            projectName: projectName,
            location: locationTitle,
            repositoryName: context.repositoryName,
            branch: context.branchDisplay,
            documentTitle: hostContext.documentContextTitle,
            isDirty: hostContext.documentContextIsDirty
        )
    }

    private var contextAccessibilityLabel: String {
        var fields = [
            "\(shell.mode.title) workspace",
            "Project \(projectName), \(projectRoot)",
            "Location \(locationTitle)",
        ]
        if let repositoryName = context.repositoryName {
            fields.append("Repository \(repositoryName)")
        }
        if let branch = context.branchDisplay {
            fields.append("Branch \(branch)")
        }
        if shell.mode == .git, let scopeTitle = context.scopeTitle {
            fields.append("Scope \(scopeTitle)")
        }
        if shell.mode == .documents {
            if let documentTitle = hostContext.documentContextTitle {
                fields.append("Document \(documentTitle)")
                fields.append(
                    hostContext.documentContextIsReadOnly
                        ? "Read-only"
                        : (hostContext.documentContextIsDirty ? "Unsaved changes" : "Saved")
                )
            } else {
                fields.append("No active document")
            }
        }
        return fields.joined(separator: ", ")
    }

    private func contextPill(
        systemImage: String,
        title: String,
        help: String,
        identifier: String,
        priority: Double
    ) -> some View {
        Label(title, systemImage: systemImage)
            .font(.caption)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.middle)
            .help(help)
            .layoutPriority(priority)
            .accessibilityIdentifier(identifier)
            .accessibilityLabel(title)
            .accessibilityHint(help)
    }
}
