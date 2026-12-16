import AppKit
import Combine
import SwiftUI

enum KiteRightPaneMode: String, Equatable {
    case preview
    case agent
}

enum KiteAgentAction: String, CaseIterable, Identifiable {
    case ask
    case explainFile
    case summarizeFolder
    case reviewChanges
    case generateCommitMessage

    var id: String { rawValue }

    var title: String {
        switch self {
        case .ask: return "询问 Agent…"
        case .explainFile: return "解释此文件…"
        case .summarizeFolder: return "总结此文件夹…"
        case .reviewChanges: return "审查选中变更…"
        case .generateCommitMessage: return "生成提交说明…"
        }
    }

    var prompt: String {
        switch self {
        case .ask:
            return ""
        case .explainFile:
            return "请解释这个文件的作用、关键结构和需要注意的风险。不要修改文件。"
        case .summarizeFolder:
            return "请总结这个文件夹的内容、结构和值得注意的事项。不要修改文件。"
        case .reviewChanges:
            return "请审查当前 Git 工作区中的变更，指出问题、风险和需要补充的测试。不要修改文件。"
        case .generateCommitMessage:
            return "请根据当前变更生成一条简洁、准确的提交说明。只生成准备内容，不要修改文件。"
        }
    }
}

enum KiteAgentContextMode: String, CaseIterable, Identifiable, Equatable {
    case fixed
    case followSelection

    var id: String { rawValue }

    var title: String {
        switch self {
        case .fixed: return "固定目录"
        case .followSelection: return "跟随选择"
        }
    }
}

enum KiteAgentSessionPhase: Equatable {
    case empty
    case unconfigured
    case loading
    case running
    case error
    case ended

    var label: String {
        switch self {
        case .empty: return "等待目录"
        case .unconfigured: return "未配置"
        case .loading: return "正在连接"
        case .running: return "运行中"
        case .error: return "失败"
        case .ended: return "就绪"
        }
    }

    var isRunning: Bool {
        self == .loading || self == .running
    }
}

struct KiteAgentContextPath: Identifiable, Hashable {
    let path: String
    let isDirectory: Bool

    var id: String { path }

    var displayName: String {
        let name = FileManager.default.displayName(atPath: path)
        return name.isEmpty ? path : name
    }
}

struct KiteAgentRuntimeActivity: Identifiable, Equatable, Sendable {
    let id: String
    let toolName: String
    let status: String

    var isCompleted: Bool {
        status.caseInsensitiveCompare("completed") == .orderedSame
    }
}

@MainActor
final class KiteAgentPanelModel: ObservableObject {
    static let shared = KiteAgentPanelModel()

    let workspace: KiteAgentWorkspaceStore

    @Published var contextMode: KiteAgentContextMode = .fixed
    @Published private(set) var phase: KiteAgentSessionPhase = .empty
    @Published private(set) var presentationToken = 0
    @Published private(set) var notice: String?
    @Published private(set) var profile: AgentProfile?
    @Published private(set) var profiles: [AgentProfile] = []
    @Published private(set) var profileSupportsSession = false
    @Published private(set) var selectedProfileID: String?
    @Published private(set) var errorMessage: String?
    @Published private(set) var permissionRequests: [AgentPermissionRequest] = []
    @Published private(set) var canCancel = false
    @Published private(set) var runtimeState: AgentRuntimeState?
    @Published private(set) var runtimeActivities: [KiteAgentRuntimeActivity] = []
    @Published private(set) var queuedPrompts: [KiteAgentQueuedPrompt] = []
    @Published private(set) var worktreeSnapshot: KiteAgentWorktreeSnapshot?
    @Published private(set) var worktreeSnapshotError: String?
    @Published private(set) var isRefreshingWorktrees = false
    @Published private(set) var ccswitchCodex: KiteCCSwitchCodexConfiguration?
    @Published var autoFollow = true

    private var core: KiteCore
    private var runtime: AgentRuntime?
    private var pollTask: Task<Void, Never>?
    private var activeRuntimeSessionID: String?
    private var activeRuntimeMessageID: String?
    private var pendingPrompt: String?
    private var pendingPromptContextPaths: [String] = []
    private var promptSent = false
    private var savedTerminalSnapshot = false
    private var promptQueue = KiteAgentPromptQueue()
    private var worktreeBaseline: Set<String>?
    private var agentCreatedWorktreePaths: Set<String> = []
    private var worktreeRefreshGeneration = 0
    private var worktreeMonitorTask: Task<Void, Never>?
    private var windowWidth: UInt32 = 1_080
    private var windowHeight: UInt32 = 720
    private var workspaceObserver: AnyCancellable?

    init(core: KiteCore = KiteCore()) {
        self.core = core
        workspace = KiteAgentWorkspaceStore(
            archiveFileURL: KiteAgentWorkspaceStore.defaultArchiveFileURL
        )
        workspaceObserver = workspace.objectWillChange.sink { [weak self] _ in
            self?.objectWillChange.send()
        }
        refreshAgentProfiles(core: core)
        restoreSessions()
        resetWorktreeTracking()
    }

    deinit {
        pollTask?.cancel()
        worktreeMonitorTask?.cancel()
        runtime?.shutdown()
    }

    var prompt: String {
        get { workspace.draft }
        set { workspace.setDraft(newValue) }
    }

    var contextPaths: [KiteAgentContextPath] {
        workspace.attachments.map {
            KiteAgentContextPath(path: $0.path, isDirectory: $0.isDirectory)
        }
    }

    var primaryPath: String? {
        workspace.selectedFolderPath.isEmpty ? nil : workspace.selectedFolderPath
    }

    var selectedFolderPath: String {
        workspace.selectedFolderPath
    }

    var hasContext: Bool {
        !workspace.selectedFolderPath.isEmpty
    }

    var hasConfiguredAgent: Bool {
        profile != nil && profileSupportsSession
    }

    var profileName: String {
        profile?.name ?? "未配置 Agent"
    }

    var modelLabel: String {
        guard let profile else { return "Agent 默认模型" }
        let model = profile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return model.isEmpty ? profile.name : model
    }

    var permissionLabel: String {
        guard let mode = profile?.permission else { return "只读" }
        switch mode {
        case .readOnly: return "只读"
        case .confirmWrites: return "写入前确认"
        case .agentManaged: return "完全访问"
        @unknown default: return "只读"
        }
    }

    var canSend: Bool {
        profile != nil
            && profileSupportsSession
            && hasContext
            && !workspace.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (phase.isRunning || workspace.canSend)
    }

    var canRetry: Bool {
        !phase.isRunning
            && workspace.activeSession?.lastUserMessage != nil
            && (phase == .ended || phase == .error)
    }

    var statusLabel: String {
        guard let runtimeState else { return phase.label }
        switch runtimeState {
        case .starting: return "启动中"
        case .initializing: return "握手中"
        case .ready: return "已就绪"
        case .running: return "生成中"
        case .waitingPermission: return "等待权限"
        case .cancelling: return "正在停止"
        case .completed: return "已完成"
        case .failed: return "失败"
        case .cancelled: return "已停止"
        case .closed: return "已关闭"
        @unknown default: return phase.label
        }
    }

    var preferredWindowSize: NSSize {
        NSSize(width: CGFloat(windowWidth), height: CGFloat(windowHeight))
    }

    var filteredSessions: [KiteAgentWorkspaceSession] {
        workspace.filteredSessions
    }

    var activeSession: KiteAgentWorkspaceSession? {
        workspace.activeSession
    }

    var messages: [KiteAgentChatMessage] {
        workspace.messages
    }

    var selectedModelLabel: String {
        guard let profile else { return "选择模型" }
        let model = profile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !model.isEmpty else { return profile.name }
        if profile.transport == .acpStdio,
           profile.name.localizedCaseInsensitiveContains("codex") {
            return "Codex · \(model)"
        }
        return "\(profile.name) · \(model)"
    }

    var selectedHarnessKind: KiteAgentHarnessKind {
        guard let profile else { return .generic }
        return KiteAgentHarnessKind(profile: profile)
    }

    var selectedModelDisplayLabel: String {
        guard let profile else { return "选择模型" }
        let model = profile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !model.isEmpty else { return profile.name }
        if let ccswitchCodex,
           let display = ccswitchCodex.models.first(where: { $0.id == model })?.displayName,
           !display.isEmpty {
            return display
        }
        return model
    }

    var interactionMode: KiteAgentInteractionMode {
        workspace.interactionMode
    }

    var availableInteractionModes: [KiteAgentInteractionMode] {
        selectedHarnessKind.supportsFastMode ? [.standard, .fast, .plan] : [.standard, .plan]
    }

    var accessPolicy: PermissionPolicy {
        profile?.permission ?? .readOnly
    }

    var selectedAccessOption: KiteAgentAccessOption {
        selectedHarnessKind.accessOption(for: KiteAgentAccessLevel(accessPolicy))
    }

    var modelChoices: [KiteAgentModelChoice] {
        profiles.flatMap { profile -> [KiteAgentModelChoice] in
            if profile.id == "codex-acp",
               let ccswitchCodex,
               !ccswitchCodex.models.isEmpty {
                let currentModel = profile.model?
                    .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                var models = ccswitchCodex.models
                if !currentModel.isEmpty,
                   !models.contains(where: { $0.id == currentModel }) {
                    models.insert(
                        KiteCCSwitchCodexModel(id: currentModel, displayName: currentModel),
                        at: 0
                    )
                }
                return models.map { model in
                    KiteAgentModelChoice(
                        id: "\(profile.id):\(model.id)",
                        profileID: profile.id,
                        modelID: model.id,
                        title: model.displayName,
                        detail: ccswitchCodex.providerName,
                        harness: .codex
                    )
                }
            }

            let model = profile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let title = model.isEmpty ? profile.name : model
            return [
                KiteAgentModelChoice(
                    profileID: profile.id,
                    modelID: model.isEmpty ? nil : model,
                    title: title,
                    detail: profile.name,
                    harness: KiteAgentHarnessKind(profile: profile)
                )
            ]
        }
    }

    func isSelectedModelChoice(_ choice: KiteAgentModelChoice) -> Bool {
        guard let profile, choice.profileID == profile.id else { return false }
        let selectedModel = profile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let choiceModel = choice.modelID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return selectedModel == choiceModel
    }

    func refreshAgentProfiles(core: KiteCore) {
        self.core = core
        ccswitchCodex = KiteCCSwitchAgentProfileSync.synchronize(core: core)
        let snapshot = core.agentConfig()
        let runnable = snapshot.profiles.filter {
            core.agentProfileCanStartSession(profile: $0)
        }
        profiles = runnable
        if !synchronizeProfileSelection(
            preferCCSwitchWhenNoSession: true,
            fallbackProfileID: snapshot.defaultProfileId
        ) {
            selectedProfileID = nil
            profile = nil
            profileSupportsSession = false
        }
        if phase.isRunning {
            return
        }
        if profile == nil {
            phase = .unconfigured
            errorMessage = nil
        } else {
            phase = workspace.selectedFolderPath.isEmpty ? .empty : .ended
            errorMessage = nil
        }
    }

    @discardableResult
    private func synchronizeProfileSelection(
        preferCCSwitchWhenNoSession: Bool,
        fallbackProfileID: String? = nil
    ) -> Bool {
        if let session = workspace.activeSession,
           let sessionProfile = profiles.first(where: { $0.id == session.profileID }) {
            selectedProfileID = sessionProfile.id
            profile = sessionProfile
            profileSupportsSession = true
            let sessionModel = session.modelID.trimmingCharacters(in: .whitespacesAndNewlines)
            let profileModel = sessionProfile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            workspace.selectedModelID = sessionModel.isEmpty
                ? (profileModel.isEmpty ? sessionProfile.id : profileModel)
                : sessionModel
            normalizeInteractionModeIfNeeded()
            return true
        }

        let ccswitchCodexID = profiles.first(where: {
            $0.id == "codex-acp"
                || ($0.name.localizedCaseInsensitiveContains("codex")
                    && $0.transport == .acpStdio)
        })?.id
        let candidateIDs = [
            preferCCSwitchWhenNoSession ? ccswitchCodexID : nil,
            selectedProfileID,
            fallbackProfileID
        ].compactMap { $0 }
        guard let selectedID = candidateIDs.first(where: { candidate in
            profiles.contains(where: { $0.id == candidate })
        }), let selectedProfile = profiles.first(where: { $0.id == selectedID }) else {
            return false
        }

        selectedProfileID = selectedProfile.id
        profile = selectedProfile
        profileSupportsSession = true
        let modelID = selectedProfile.model?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        workspace.selectedModelID = modelID.isEmpty ? selectedProfile.id : modelID
        normalizeInteractionModeIfNeeded()
        return true
    }

    func selectProfile(_ profileID: String) {
        guard !phase.isRunning else {
            notice = "运行中的会话不能切换 Harness"
            return
        }
        guard let profile = profiles.first(where: { $0.id == profileID }) else { return }
        selectedProfileID = profile.id
        self.profile = profile
        let modelID = profile.model ?? profile.id
        workspace.selectedModelID = modelID
        if let sessionID = workspace.activeSessionID {
            workspace.setSessionProfile(
                sessionID: sessionID,
                profileID: profile.id,
                modelID: modelID
            )
        }
        normalizeInteractionModeIfNeeded()
        workspace.synchronizeActiveSession()
        persistCurrentSession()
        notice = "已切换到 \(profile.model ?? profile.name)"
    }

    func selectModel(_ choice: KiteAgentModelChoice) {
        guard !phase.isRunning else {
            notice = "运行中的会话不能切换 Harness 或模型"
            return
        }
        guard let profile = profiles.first(where: { $0.id == choice.profileID }),
              let modelID = choice.modelID,
              modelID != profile.model else {
            selectProfile(choice.profileID)
            return
        }
        let updated = AgentProfile(
            id: profile.id,
            name: profile.name,
            transport: profile.transport,
            executable: profile.executable,
            endpoint: profile.endpoint,
            arguments: profile.arguments,
            environment: profile.environment,
            model: modelID,
            workingDirectory: profile.workingDirectory,
            permission: profile.permission,
            timeoutSeconds: profile.timeoutSeconds,
            outputLimitBytes: profile.outputLimitBytes,
            credentialRef: profile.credentialRef,
            credentialEnvVar: profile.credentialEnvVar,
            capabilities: profile.capabilities
        )
        do {
            _ = try core.saveAgentProfile(
                profile: updated,
                credential: nil,
                clearCredential: false
            )
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        profiles = profiles.map { $0.id == updated.id ? updated : $0 }
        selectedProfileID = updated.id
        self.profile = updated
        workspace.selectedModelID = modelID
        if let sessionID = workspace.activeSessionID {
            workspace.setSessionProfile(
                sessionID: sessionID,
                profileID: updated.id,
                modelID: modelID
            )
        }
        normalizeInteractionModeIfNeeded()
        workspace.synchronizeActiveSession()
        persistCurrentSession()
        notice = "已切换到 \(choice.title)"
    }

    func selectPermissionPolicy(_ policy: PermissionPolicy) {
        guard !phase.isRunning else {
            notice = "运行中的会话不能切换访问权限"
            return
        }
        guard var updated = profile, updated.permission != policy else { return }
        updated.permission = policy
        do {
            _ = try core.saveAgentProfile(
                profile: updated,
                credential: nil,
                clearCredential: false
            )
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        profiles = profiles.map { $0.id == updated.id ? updated : $0 }
        profile = updated
        selectedProfileID = updated.id
        workspace.synchronizeActiveSession()
        persistCurrentSession()
        notice = "访问权限已切换为\(selectedHarnessKind.accessOption(for: KiteAgentAccessLevel(policy)).title)"
    }

    func toggleThinking() {
        workspace.setThinkingEnabled(!workspace.thinkingEnabled)
    }

    func toggleSearch() {
        workspace.setSearchEnabled(!workspace.searchEnabled)
    }

    func setInteractionMode(_ mode: KiteAgentInteractionMode) {
        guard availableInteractionModes.contains(mode) else { return }
        workspace.setInteractionMode(mode)
    }

    private func normalizeInteractionModeIfNeeded() {
        if !availableInteractionModes.contains(workspace.interactionMode) {
            workspace.setInteractionMode(.standard)
        }
    }

    func selectFolderPath(_ path: String, createIfMissing: Bool = false) {
        let folder = resolvedFolder(for: path)
        guard !folder.isEmpty else {
            errorMessage = "目录不可用"
            return
        }
        let canonicalFolder = KiteAgentWorkspacePath.canonical(folder)
        guard !phase.isRunning || canonicalFolder == workspace.selectedFolderPath else {
            notice = "当前会话运行中，请等待完成后再切换工作区"
            return
        }
        if canonicalFolder == workspace.selectedFolderPath,
           workspace.activeSession != nil {
            if !phase.isRunning {
                phase = profile == nil ? .unconfigured : .ended
            }
            errorMessage = nil
            return
        }
        if canonicalFolder != workspace.selectedFolderPath {
            resetQueuedPrompts()
            persistCurrentSession()
        }
        workspace.selectFolder(folder)
        resetWorktreeTracking()
        _ = synchronizeProfileSelection(preferCCSwitchWhenNoSession: true)
        runtimeActivities = []
        if workspace.activeSession == nil && createIfMissing {
            _ = createSession()
        }
        if !phase.isRunning {
            phase = profile == nil ? .unconfigured : .ended
            errorMessage = nil
        }
    }

    func selectWorkspace(_ path: String) {
        selectFolderPath(path)
    }

    func refreshWorktrees(captureBaseline: Bool = false) {
        Task { [weak self] in
            await self?.refreshWorktreesNow(captureBaseline: captureBaseline)
        }
    }

    private func refreshWorktreesNow(
        captureBaseline: Bool = false,
        attributeToAgentRun: Bool = false
    ) async {
        let openedPath = workspace.selectedFolderPath
        guard !openedPath.isEmpty else {
            worktreeSnapshot = nil
            worktreeSnapshotError = nil
            return
        }

        worktreeRefreshGeneration &+= 1
        let generation = worktreeRefreshGeneration
        isRefreshingWorktrees = true
        let core = self.core
        do {
            let dto = try await Task.detached(priority: .utility) {
                try core.gitBranchSnapshot(path: openedPath)
            }.value
            guard generation == worktreeRefreshGeneration,
                  openedPath == workspace.selectedFolderPath else {
                return
            }

            let paths = Set(dto.worktrees.map { KiteAgentWorkspacePath.canonical($0.path) })
            if captureBaseline || worktreeBaseline == nil {
                worktreeBaseline = paths
            }
            let baseline = worktreeBaseline ?? paths
            let newPaths = captureBaseline ? Set<String>() : paths.subtracting(baseline)
            if captureBaseline {
                agentCreatedWorktreePaths.removeAll()
            } else if attributeToAgentRun {
                agentCreatedWorktreePaths.formUnion(newPaths)
            }
            let attributedPaths = agentCreatedWorktreePaths
            let currentWorktreePath = dto.worktrees
                .map { KiteAgentWorkspacePath.canonical($0.path) }
                .filter {
                    openedPath == $0 || openedPath.hasPrefix($0 + "/")
                }
                .max { $0.count < $1.count }
                ?? KiteAgentWorkspacePath.canonical(dto.repositoryRoot)

            worktreeSnapshot = KiteAgentWorktreeSnapshot(
                openedPath: openedPath,
                repositoryRoot: KiteAgentWorkspacePath.canonical(dto.repositoryRoot),
                currentWorktreePath: currentWorktreePath,
                headBranch: dto.headBranch,
                headShortHash: dto.headShortHash,
                dirty: dto.dirty,
                worktrees: dto.worktrees.map { worktree in
                    let path = KiteAgentWorkspacePath.canonical(worktree.path)
                    return KiteAgentWorktreeEntry(
                        path: path,
                        branch: worktree.branch,
                        headHash: worktree.headHash,
                        isCurrent: worktree.isCurrent,
                        isBare: worktree.isBare,
                        isDetached: worktree.isDetached,
                        isNewDuringRun: attributedPaths.contains(path)
                    )
                }
            )
            worktreeSnapshotError = nil
        } catch {
            guard generation == worktreeRefreshGeneration,
                  openedPath == workspace.selectedFolderPath else {
                return
            }
            worktreeSnapshot = nil
            worktreeSnapshotError = error.localizedDescription
        }
        if generation == worktreeRefreshGeneration {
            isRefreshingWorktrees = false
        }
    }

    private func resetWorktreeTracking(refresh: Bool = true) {
        worktreeMonitorTask?.cancel()
        worktreeBaseline = nil
        agentCreatedWorktreePaths.removeAll()
        worktreeSnapshot = nil
        worktreeSnapshotError = nil
        if refresh {
            refreshWorktrees(captureBaseline: true)
        }
    }

    private func startWorktreeMonitor() {
        worktreeMonitorTask?.cancel()
        worktreeMonitorTask = Task { [weak self] in
            guard let self else { return }
            await self.refreshWorktreesNow(attributeToAgentRun: true)
            while !Task.isCancelled, self.phase.isRunning {
                try? await Task.sleep(nanoseconds: 2_500_000_000)
                guard !Task.isCancelled, self.phase.isRunning else { break }
                await self.refreshWorktreesNow(attributeToAgentRun: true)
            }
            await self.refreshWorktreesNow(attributeToAgentRun: true)
        }
    }

    func archiveWorkspace(_ path: String) {
        let canonical = KiteAgentWorkspacePath.canonical(path)
        guard !canonical.isEmpty else { return }
        guard !phase.isRunning || canonical != workspace.selectedFolderPath else {
            notice = "当前会话运行中，请等待完成后再归档工作区"
            return
        }

        let wasActive = canonical == workspace.selectedFolderPath
        if wasActive {
            persistCurrentSession()
        }
        workspace.archiveWorkspace(canonical)

        guard wasActive else {
            notice = "工作区已归档"
            return
        }
        if let next = workspace.workspaceGroups.first(where: {
            FileManager.default.fileExists(atPath: $0.folderPath)
        }) {
            selectFolderPath(next.folderPath)
        } else {
            workspace.clearSelection()
            runtimeActivities = []
            permissionRequests = []
            runtimeState = nil
            phase = .empty
        }
        notice = "工作区已归档"
    }

    func unarchiveWorkspace(_ path: String) {
        workspace.unarchiveWorkspace(path)
        notice = "工作区已恢复"
    }

    func selectSession(_ sessionID: String) {
        guard !phase.isRunning || sessionID == workspace.activeSessionID else {
            notice = "当前会话运行中，请等待完成后再切换会话"
            return
        }
        if sessionID != workspace.activeSessionID {
            resetQueuedPrompts()
        }
        persistCurrentSession()
        workspace.selectSession(sessionID)
        resetWorktreeTracking()
        _ = synchronizeProfileSelection(preferCCSwitchWhenNoSession: true)
        runtimeActivities = []
        syncRuntimePhaseForActiveSession()
    }

    @discardableResult
    func createSession() -> KiteAgentWorkspaceSession? {
        guard !workspace.selectedFolderPath.isEmpty else {
            notice = "请先选择文件夹"
            return nil
        }
        guard let profile else {
            notice = "请先配置 Agent"
            return nil
        }
        resetQueuedPrompts()
        persistCurrentSession()
        let session = workspace.createSession(
            id: core.newAgentConversationId(),
            folderPath: workspace.selectedFolderPath,
            profileID: profile.id,
            modelID: profile.model ?? profile.id
        )
        runtimeActivities = []
        phase = .ended
        notice = "已创建新会话"
        return session
    }

    func deleteSession(_ sessionID: String) {
        guard !phase.isRunning || sessionID != activeRuntimeSessionID else {
            notice = "运行中的会话不能删除"
            return
        }
        if sessionID == workspace.activeSessionID {
            resetQueuedPrompts()
        }
        workspace.deleteSession(sessionID)
        _ = try? core.deleteAgentConversation(conversationId: sessionID)
        syncRuntimePhaseForActiveSession()
    }

    func present(action: KiteAgentAction, primary: String, entries: [BrowserEntry]) {
        guard FileManager.default.fileExists(atPath: primary) else {
            errorMessage = "Agent 目标已失效"
            presentationToken &+= 1
            return
        }
        let folder = resolvedFolder(for: primary)
        persistCurrentSession()
        workspace.selectFolder(folder)
        _ = synchronizeProfileSelection(preferCCSwitchWhenNoSession: true)
        if workspace.activeSession == nil {
            _ = createSession()
        }
        let selected = normalizedAttachments(primary: primary, entries: entries)
        workspace.setAttachments(selected)
        workspace.setDraft(action.prompt)
        contextMode = .fixed
        runtimeState = nil
        errorMessage = nil
        permissionRequests = []
        notice = nil
        presentationToken &+= 1
    }

    func presentDirectory(_ path: String, action: KiteAgentAction) {
        guard FileManager.default.fileExists(atPath: path) else {
            errorMessage = "Agent 目标已失效"
            presentationToken &+= 1
            return
        }
        let folder = resolvedFolder(for: path)
        persistCurrentSession()
        workspace.selectFolder(folder)
        _ = synchronizeProfileSelection(preferCCSwitchWhenNoSession: true)
        if workspace.activeSession == nil {
            _ = createSession()
        }
        workspace.setAttachments([
            KiteAgentChatAttachment(path: folder, isDirectory: true)
        ])
        workspace.setDraft(action.prompt)
        contextMode = .fixed
        runtimeState = nil
        errorMessage = nil
        permissionRequests = []
        notice = nil
        presentationToken &+= 1
    }

    func updateFollowedSelection(entries: [BrowserEntry]) {
        guard contextMode == .followSelection, let primary = entries.first else { return }
        let folder = resolvedFolder(for: primary.path)
        guard !folder.isEmpty else { return }
        if KiteAgentWorkspacePath.canonical(folder) != workspace.selectedFolderPath {
            persistCurrentSession()
        }
        workspace.selectFolder(folder)
        _ = synchronizeProfileSelection(preferCCSwitchWhenNoSession: true)
        workspace.setAttachments(normalizedAttachments(primary: primary.path, entries: entries))
        if !phase.isRunning {
            phase = profile == nil ? .unconfigured : .ended
        }
    }

    func setFollowSelection(_ followsSelection: Bool, entries: [BrowserEntry]) {
        contextMode = followsSelection ? .followSelection : .fixed
        if followsSelection {
            updateFollowedSelection(entries: entries)
        }
    }

    func addPaths(_ paths: [String]) {
        let attachments = paths.compactMap(attachment(for:))
        guard !attachments.isEmpty else { return }
        workspace.addAttachments(attachments)
        notice = "已添加 \(attachments.count) 个上下文"
    }

    func addAttachment(path: String) {
        addPaths([path])
    }

    func removePath(_ path: String) {
        workspace.removeAttachment(path: path)
        notice = "已移除上下文"
    }

    func copyOutput() {
        if let messageID = workspace.activeSession?.lastAssistantMessage?.id {
            copyMessage(messageID)
        }
    }

    func copyMessage(_ messageID: String) {
        guard let message = workspace.activeSession?.messages.first(where: { $0.id == messageID }) else {
            return
        }
        KitePlatform.copyText(message.text)
        notice = "已复制消息"
    }

    func editPrompt(messageID: String) {
        guard !phase.isRunning else {
            notice = "请先停止当前生成"
            return
        }
        workspace.beginEditing(messageID: messageID)
    }

    func regenerate() {
        guard !phase.isRunning else { return }
        guard workspace.prepareRegeneration() != nil else {
            notice = "没有可重新生成的问题"
            return
        }
        sendPrompt()
    }

    func retryPrompt() {
        regenerate()
    }

    func sendPrompt() {
        refreshAgentProfiles(core: core)
        guard let profile, profileSupportsSession else {
            phase = .unconfigured
            notice = "请先配置可运行的 Agent"
            return
        }
        let text = workspace.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            notice = "请输入问题或指令"
            return
        }
        let folder = workspace.selectedFolderPath
        guard FileManager.default.fileExists(atPath: folder) else {
            errorMessage = "当前会话目录不可用"
            return
        }

        if phase.isRunning {
            enqueueCurrentPrompt(text: text)
            return
        }

        let started = startPromptTurn(
            text: text,
            folder: folder,
            profile: profile,
            thinkingEnabled: workspace.thinkingEnabled,
            searchEnabled: workspace.searchEnabled,
            interactionMode: workspace.interactionMode,
            attachments: workspace.attachments,
            editingMessageID: workspace.editingMessageID
        )
        if started {
            workspace.setDraft("")
            workspace.cancelEditing()
        }
    }

    func editQueuedPrompt(_ promptID: String) {
        guard let prompt = promptQueue.remove(promptID) else { return }
        syncQueuedPrompts()
        workspace.setDraft(prompt.text)
        workspace.setAttachments(prompt.attachments)
        workspace.setThinkingEnabled(prompt.thinkingEnabled)
        workspace.setSearchEnabled(prompt.searchEnabled)
        workspace.setInteractionMode(prompt.interactionMode)
        notice = "已取回排队消息，可继续编辑"
    }

    func prioritizeQueuedPrompt(_ promptID: String) {
        promptQueue.prioritize(promptID)
        syncQueuedPrompts()
        notice = "已提升排队消息优先级"
    }

    func removeQueuedPrompt(_ promptID: String) {
        guard promptQueue.remove(promptID) != nil else { return }
        syncQueuedPrompts()
        notice = "已移除排队消息"
    }

    func clearQueuedPrompts() {
        guard !promptQueue.isEmpty else { return }
        promptQueue.removeAll()
        syncQueuedPrompts()
        notice = "已清空发送队列"
    }

    func resumeQueuedPrompts() {
        guard !phase.isRunning, !promptQueue.isEmpty else { return }
        scheduleNextQueuedPromptIfNeeded()
    }

    private func enqueueCurrentPrompt(text: String) {
        let queued = KiteAgentQueuedPrompt(
            text: text,
            thinkingEnabled: workspace.thinkingEnabled,
            searchEnabled: workspace.searchEnabled,
            interactionMode: workspace.interactionMode,
            attachments: workspace.attachments
        )
        promptQueue.enqueue(queued)
        syncQueuedPrompts()
        workspace.setDraft("")
        notice = "已加入发送队列（\(promptQueue.count)）"
    }

    private func syncQueuedPrompts() {
        queuedPrompts = promptQueue.items
    }

    private func resetQueuedPrompts() {
        guard !promptQueue.isEmpty else { return }
        promptQueue.removeAll()
        syncQueuedPrompts()
    }

    private func startPromptTurn(
        text: String,
        folder: String,
        profile: AgentProfile,
        thinkingEnabled: Bool,
        searchEnabled: Bool,
        interactionMode: KiteAgentInteractionMode,
        attachments: [KiteAgentChatAttachment],
        editingMessageID: String?
    ) -> Bool {
        if let session = workspace.activeSession,
           let editingMessageID,
           session.messages.contains(where: { $0.id == editingMessageID }) {
            _ = workspace.truncateForEditedMessage(editingMessageID)
        }
        let session = workspace.activeSession ?? workspace.createSession(
            id: core.newAgentConversationId(),
            folderPath: folder,
            profileID: profile.id,
            modelID: profile.model ?? profile.id
        )
        workspace.setSessionProfile(
            sessionID: session.id,
            profileID: profile.id,
            modelID: profile.model ?? profile.id
        )
        let restored = session.messages
            .filter { $0.status.isTerminal && !$0.text.isEmpty }
            .map { message in
                AgentMessage(
                    id: message.id,
                    role: message.role == .assistant ? .assistant : .user,
                    content: message.text,
                    unixMs: UInt64(max(0, message.createdAt.timeIntervalSince1970 * 1_000)),
                    truncated: false
                )
            }
        let contextPaths = attachments.isEmpty
            ? [folder]
            : attachments.map(\.path)
        let effectiveInteractionMode = availableInteractionModes.contains(interactionMode)
            ? interactionMode
            : .standard

        do {
            let runtime = try AgentRuntime.start(
                profile: profile,
                workingDirectory: folder,
                contextPaths: contextPaths,
                restoredMessages: restored
            )
            let userMessage = KiteAgentChatMessage(
                role: .user,
                text: text
            )
            let assistantMessage = KiteAgentChatMessage(
                role: .assistant,
                text: "",
                status: .streaming,
                thinkingEnabled: thinkingEnabled
            )
            workspace.appendMessage(userMessage, to: session.id)
            workspace.appendMessage(assistantMessage, to: session.id)

            self.runtime = runtime
            activeRuntimeSessionID = session.id
            activeRuntimeMessageID = assistantMessage.id
            pendingPrompt = transportPrompt(
                text,
                thinkingEnabled: thinkingEnabled,
                searchEnabled: searchEnabled,
                interactionMode: effectiveInteractionMode,
                harness: KiteAgentHarnessKind(profile: profile)
            )
            pendingPromptContextPaths = contextPaths
            promptSent = false
            savedTerminalSnapshot = false
            runtimeState = .starting
            phase = .loading
            startWorktreeMonitor()
            canCancel = true
            autoFollow = true
            errorMessage = nil
            permissionRequests = []
            runtimeActivities = []
            notice = "Agent 已启动"
            startPolling(runtime, sessionID: session.id, messageID: assistantMessage.id)
            return true
        } catch {
            let failed = KiteAgentChatMessage(
                role: .assistant,
                text: error.localizedDescription,
                status: .failed,
                thinkingEnabled: thinkingEnabled
            )
            workspace.appendMessage(failed, to: session.id)
            phase = .error
            runtimeState = .failed
            errorMessage = error.localizedDescription
            notice = error.localizedDescription
            return false
        }
    }

    private func scheduleNextQueuedPromptIfNeeded() {
        guard !promptQueue.isEmpty else { return }
        refreshAgentProfiles(core: core)
        guard let profile, profileSupportsSession else {
            notice = "发送队列已暂停：Agent 配置不可用"
            return
        }
        let folder = workspace.selectedFolderPath
        guard FileManager.default.fileExists(atPath: folder),
              let queued = promptQueue.takeFirst() else {
            notice = "发送队列已暂停：当前工作区不可用"
            return
        }
        syncQueuedPrompts()
        let started = startPromptTurn(
            text: queued.text,
            folder: folder,
            profile: profile,
            thinkingEnabled: queued.thinkingEnabled,
            searchEnabled: queued.searchEnabled,
            interactionMode: queued.interactionMode,
            attachments: queued.attachments,
            editingMessageID: nil
        )
        if !started {
            promptQueue.prepend(queued)
            syncQueuedPrompts()
            notice = "发送队列已暂停，请检查错误后重试"
        }
    }

    func cancelTask() {
        guard let runtime else {
            markActiveGeneration(status: .cancelled, text: "已停止")
            return
        }
        do {
            try runtime.cancel()
            runtimeState = .cancelling
            phase = .running
            canCancel = false
            if let sessionID = activeRuntimeSessionID,
               let messageID = activeRuntimeMessageID {
                workspace.updateMessage(
                    sessionID: sessionID,
                    messageID: messageID,
                    status: .cancelling
                )
            }
            notice = "正在停止 Agent"
        } catch {
            errorMessage = error.localizedDescription
            notice = error.localizedDescription
            markActiveGeneration(status: .failed, text: error.localizedDescription)
        }
    }

    func respondPermission(_ request: AgentPermissionRequest, decision: AgentPermissionDecision) {
        do {
            try runtime?.respondPermission(requestId: request.requestId, decision: decision)
        } catch {
            notice = error.localizedDescription
        }
    }

    func pauseAutoFollow() { autoFollow = false }
    func resumeAutoFollow() { autoFollow = true }

    func persistWindowState(width: UInt32, height: UInt32) {
        windowWidth = min(max(width, 760), 3_840)
        windowHeight = min(max(height, 560), 2_160)
        persistCurrentSession()
    }

    func dismissError() {
        errorMessage = nil
        notice = nil
    }

    private func startPolling(
        _ runtime: AgentRuntime,
        sessionID: String,
        messageID: String
    ) {
        pollTask?.cancel()
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 80_000_000)
                guard let self else { return }
                self.captureRuntimeEvents(runtime)
                let snapshot = runtime.snapshot()
                self.apply(
                    snapshot,
                    sessionID: sessionID,
                    messageID: messageID
                )
                if snapshot.state == .ready,
                   !self.promptSent,
                   let prompt = self.pendingPrompt {
                    do {
                        try runtime.sendPrompt(
                            prompt: prompt,
                            contextPaths: self.pendingPromptContextPaths
                        )
                        self.promptSent = true
                        self.pendingPrompt = nil
                        self.notice = "Agent 运行中"
                    } catch {
                        self.phase = .error
                        self.runtimeState = .failed
                        self.errorMessage = error.localizedDescription
                        self.notice = error.localizedDescription
                        self.workspace.finishMessage(
                            sessionID: sessionID,
                            messageID: messageID,
                            text: error.localizedDescription,
                            status: .failed
                        )
                    }
                }
                if self.phase == .ended || self.phase == .error {
                    let shouldContinueQueue = self.phase == .ended && !self.promptQueue.isEmpty
                    let queuePaused = self.phase == .error && !self.promptQueue.isEmpty
                    runtime.shutdown()
                    if !self.savedTerminalSnapshot {
                        self.savedTerminalSnapshot = true
                        self.persistSession(sessionID)
                    }
                    self.canCancel = false
                    self.runtime = nil
                    self.activeRuntimeSessionID = nil
                    self.activeRuntimeMessageID = nil
                    if queuePaused {
                        self.notice = "当前任务失败，发送队列已暂停"
                    } else if shouldContinueQueue {
                        Task { @MainActor [weak self] in
                            await Task.yield()
                            self?.scheduleNextQueuedPromptIfNeeded()
                        }
                    }
                    return
                }
            }
        }
    }

    private func captureRuntimeEvents(_ runtime: AgentRuntime) {
        for event in runtime.drainEvents() where event.kind == .diagnostic {
            guard let text = event.text?
                .trimmingCharacters(in: .whitespacesAndNewlines),
                !text.isEmpty,
                let activity = runtimeActivity(from: text, sequence: event.sequence),
                runtimeActivities.last?.toolName != activity.toolName
                    || runtimeActivities.last?.status != activity.status else {
                continue
            }
            runtimeActivities.append(activity)
            if runtimeActivities.count > 20 {
                runtimeActivities.removeFirst(runtimeActivities.count - 20)
            }
        }
    }

    private func runtimeActivity(
        from text: String,
        sequence: UInt64
    ) -> KiteAgentRuntimeActivity? {
        let normalized = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.contains("正在启动"),
              normalized != "Agent 已就绪",
              !normalized.contains("Agent 正在使用工具"),
              !normalized.contains("Agent 已更新任务计划"),
              !normalized.contains("Agent 通知") else {
            return nil
        }
        let parts = normalized.components(separatedBy: " · ")
        guard parts.count >= 2,
              let status = parts.last?.trimmingCharacters(in: .whitespacesAndNewlines),
              !status.isEmpty else {
            return nil
        }
        let toolName = parts.dropLast().joined(separator: " · ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !toolName.isEmpty else { return nil }
        return KiteAgentRuntimeActivity(
            id: String(sequence),
            toolName: toolName,
            status: status
        )
    }

    private func apply(
        _ snapshot: AgentRuntimeSnapshot,
        sessionID: String,
        messageID: String
    ) {
        switch snapshot.state {
        case .starting, .initializing:
            phase = .loading
        case .ready:
            phase = promptSent ? .running : .loading
        case .running, .waitingPermission, .cancelling:
            phase = .running
        case .completed, .cancelled, .closed:
            phase = .ended
        case .failed:
            phase = .error
        }
        runtimeState = snapshot.state
        permissionRequests = snapshot.permissionRequests
        canCancel = snapshot.state == .running || snapshot.state == .waitingPermission

        let status: KiteAgentChatMessageStatus
        switch snapshot.state {
        case .completed:
            status = .complete
        case .ready:
            status = .streaming
        case .cancelled, .closed:
            status = .cancelled
        case .failed:
            status = .failed
        case .cancelling:
            status = .cancelling
        case .starting, .initializing, .running, .waitingPermission:
            status = .streaming
        @unknown default:
            status = .streaming
        }
        let errorText = snapshot.error?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let displayText = snapshot.output.isEmpty
            ? (status == .failed && !errorText.isEmpty ? errorText : nil)
            : snapshot.output
        if status.isTerminal {
            workspace.finishMessage(
                sessionID: sessionID,
                messageID: messageID,
                text: displayText,
                status: status
            )
            switch status {
            case .complete: notice = "Agent 已完成"
            case .cancelled: notice = "Agent 已停止"
            case .failed: notice = errorText.isEmpty ? "Agent 失败" : errorText
            default: break
            }
            errorMessage = status == .failed ? errorText : nil
        } else {
            workspace.updateMessage(
                sessionID: sessionID,
                messageID: messageID,
                text: displayText,
                status: status
            )
        }
    }

    private func markActiveGeneration(
        status: KiteAgentChatMessageStatus,
        text: String?
    ) {
        guard let sessionID = activeRuntimeSessionID,
              let messageID = activeRuntimeMessageID else {
            return
        }
        workspace.finishMessage(
            sessionID: sessionID,
            messageID: messageID,
            text: text,
            status: status
        )
        phase = status == .failed ? .error : .ended
        canCancel = false
    }

    private func syncRuntimePhaseForActiveSession() {
        guard !phase.isRunning else { return }
        if workspace.messages.contains(where: {
            $0.role == .assistant && $0.status == .failed
        }) {
            phase = .error
        } else if workspace.activeSession != nil {
            phase = .ended
        } else {
            phase = workspace.selectedFolderPath.isEmpty ? .empty : .ended
        }
    }

    private func restoreSessions() {
        let restore = core.agentSessionState()
        let restored = restore.store.conversations.map { conversation in
            let messages = conversation.messages.map { message in
                KiteAgentChatMessage(
                    id: message.id,
                    role: message.role == .assistant
                        ? .assistant
                        : (message.role == .system ? .system : .user),
                    text: message.content,
                    status: .complete,
                    createdAt: Date(timeIntervalSince1970: Double(message.unixMs) / 1_000)
                )
            }
            return KiteAgentWorkspaceSession(
                id: conversation.id,
                folderPath: conversation.workingDirectory,
                title: conversation.title,
                profileID: conversation.profileId,
                modelID: conversation.model ?? conversation.profileId,
                messages: messages,
                draft: conversation.draft,
                attachments: conversation.contextPaths.compactMap { attachment(for: $0) },
                updatedAt: Date(timeIntervalSince1970: Double(conversation.updatedUnixMs) / 1_000)
            )
        }
        workspace.replaceSessions(restored)
        let mostRecent = restore.store.activeConversationId.flatMap { id in
            restored.first { $0.id == id }
        } ?? restored.max { $0.updatedAt < $1.updatedAt }
        if let mostRecent {
            workspace.selectSession(mostRecent.id)
            if let restoredProfile = profiles.first(where: { $0.id == mostRecent.profileID }) {
                selectedProfileID = restoredProfile.id
                profile = restoredProfile
                profileSupportsSession = true
            }
            normalizeInteractionModeIfNeeded()
            phase = profile == nil ? .unconfigured : .ended
        }
    }

    private func persistCurrentSession() {
        guard let sessionID = workspace.activeSessionID else { return }
        workspace.synchronizeActiveSession()
        persistSession(sessionID)
    }

    private func persistSession(_ sessionID: String) {
        guard let session = workspace.sessions.first(where: { $0.id == sessionID }),
              let profile = profiles.first(where: { $0.id == session.profileID }) ?? profile,
              !session.folderPath.isEmpty else {
            return
        }
        let messages = session.messages
            .filter { $0.status.isTerminal && !$0.text.isEmpty }
            .map { message in
                AgentMessage(
                    id: message.id,
                    role: message.role == .assistant ? .assistant : .user,
                    content: message.text,
                    unixMs: UInt64(max(0, message.createdAt.timeIntervalSince1970 * 1_000)),
                    truncated: false
                )
            }
        let conversation = AgentConversation(
            id: session.id,
            title: session.displayTitle,
            profileId: profile.id,
            model: profile.model,
            workingDirectory: session.folderPath,
            contextPaths: session.attachments.map(\.path),
            followSelection: contextMode == .followSelection,
            messages: messages,
            remoteSessionId: nil,
            draft: session.draft,
            windowWidth: windowWidth,
            windowHeight: windowHeight,
            updatedUnixMs: UInt64(max(0, session.updatedAt.timeIntervalSince1970 * 1_000))
        )
        _ = try? core.saveAgentConversation(conversation: conversation)
    }

    private func resolvedFolder(for path: String) -> String {
        let canonical = KiteAgentWorkspacePath.canonical(path)
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: canonical, isDirectory: &isDirectory) else {
            return ""
        }
        return isDirectory.boolValue
            ? canonical
            : URL(fileURLWithPath: canonical).deletingLastPathComponent().path
    }

    private func normalizedAttachments(
        primary: String,
        entries: [BrowserEntry]
    ) -> [KiteAgentChatAttachment] {
        var result: [KiteAgentChatAttachment] = []
        var seen = Set<String>()
        if let attachment = attachment(for: primary), seen.insert(attachment.path).inserted {
            result.append(attachment)
        }
        for entry in entries {
            guard let attachment = attachment(for: entry.path),
                  seen.insert(attachment.path).inserted else {
                continue
            }
            result.append(attachment)
        }
        return result
    }

    private func transportPrompt(
        _ text: String,
        thinkingEnabled: Bool,
        searchEnabled: Bool,
        interactionMode: KiteAgentInteractionMode,
        harness: KiteAgentHarnessKind
    ) -> String {
        var directives: [String] = []
        switch interactionMode {
        case .standard:
            break
        case .fast:
            if harness.supportsFastMode {
                directives.append("优先快速完成当前请求，减少不必要的探索；先给出可执行结果，再补充必要说明。")
            }
        case .plan:
            directives.append("先制定清晰、可执行的计划并说明风险；未获得明确确认前不要修改文件或执行命令。")
        }
        if thinkingEnabled {
            directives.append("先进行充分分析，再给出结论。")
        }
        if searchEnabled {
            directives.append("在需要时使用你可用的检索能力，并标注来源。")
        }
        guard !directives.isEmpty else { return text }
        return directives.joined(separator: "\n") + "\n\n" + text
    }

    private func attachment(for path: String) -> KiteAgentChatAttachment? {
        let canonical = KiteAgentWorkspacePath.canonical(path)
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: canonical, isDirectory: &isDirectory) else {
            return nil
        }
        return KiteAgentChatAttachment(
            path: canonical,
            isDirectory: isDirectory.boolValue
        )
    }
}

extension KiteAgentHarnessKind {
    init(profile: AgentProfile) {
        let identity = [profile.id, profile.name, profile.executable ?? ""]
            .joined(separator: " ")
            .lowercased()
        if identity.contains("claude") {
            self = .claudeCode
        } else if identity.contains("codex") {
            self = .codex
        } else {
            self = .generic
        }
    }
}

extension KiteAgentAccessLevel {
    init(_ policy: PermissionPolicy) {
        switch policy {
        case .readOnly:
            self = .readOnly
        case .confirmWrites:
            self = .confirmWrites
        case .agentManaged:
            self = .agentManaged
        }
    }

    var permissionPolicy: PermissionPolicy {
        switch self {
        case .readOnly: return .readOnly
        case .confirmWrites: return .confirmWrites
        case .agentManaged: return .agentManaged
        }
    }
}

struct KiteRightPaneHeader<Accessory: View>: View {
    let mode: KiteRightPaneMode
    let onPreview: () -> Void
    let onAgent: () -> Void
    private let accessory: Accessory

    init(
        mode: KiteRightPaneMode,
        onPreview: @escaping () -> Void,
        onAgent: @escaping () -> Void,
        @ViewBuilder accessory: () -> Accessory
    ) {
        self.mode = mode
        self.onPreview = onPreview
        self.onAgent = onAgent
        self.accessory = accessory()
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                KiteRightPaneTabs(
                    mode: mode,
                    onPreview: onPreview,
                    onAgent: onAgent
                )
                Spacer(minLength: 4)
                accessory
            }
            .padding(.horizontal, KiteTheme.rightPaneInset)
            .frame(height: KiteTheme.rightPaneHeaderHeight)

            Divider()
        }
    }
}

struct KiteRightPaneTabs: View {
    let mode: KiteRightPaneMode
    let onPreview: () -> Void
    let onAgent: () -> Void

    var body: some View {
        HStack(spacing: 3) {
            modeButton("预览", active: mode == .preview, action: onPreview)
            modeButton("Agent", active: mode == .agent, action: onAgent)
        }
        .padding(2)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func modeButton(
        _ title: String,
        active: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 10.5, weight: .semibold))
                .frame(width: 43, height: 23)
                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                .background {
                    if active {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .fill(Color.accentColor.opacity(0.14))
                    }
                }
        }
        .buttonStyle(.plain)
        .foregroundStyle(active ? Color.accentColor : Color.secondary)
        .accessibilityLabel(title)
        .accessibilityAddTraits(active ? .isSelected : [])
    }
}

struct KiteAgentPane: View {
    @ObservedObject var model: KiteModel
    @EnvironmentObject private var agent: KiteAgentPanelModel
    let onShowPreview: () -> Void
    let onClose: () -> Void

    var body: some View {
        let folderPath = KiteAgentWorkspacePath.canonical(model.currentPath)
        KiteAgentPaneContent(
            model: model,
            agent: agent,
            onShowPreview: onShowPreview,
            onClose: onClose
        )
        .id(folderPath)
    }
}

private struct KiteAgentPaneContent: View {
    @ObservedObject var model: KiteModel
    @ObservedObject var agent: KiteAgentPanelModel
    let onShowPreview: () -> Void
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            header
            KiteAgentChatSurface(agent: agent, presentation: .inspector)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear {
            agent.selectFolderPath(model.currentPath)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Agent 栏")
    }

    private var header: some View {
        KiteRightPaneHeader(
            mode: .agent,
            onPreview: onShowPreview,
            onAgent: {}
        ) {
            KiteToolbarIconButton(systemName: "plus", title: "新建 Agent 会话") {
                _ = agent.createSession()
            }

            Menu {
                Section("当前目录") {
                    Text(agent.workspace.folderName)
                }
                if !agent.filteredSessions.isEmpty {
                    Section("会话") {
                        ForEach(agent.filteredSessions) { session in
                            Button {
                                agent.selectSession(session.id)
                            } label: {
                                Label(
                                    session.displayTitle,
                                    systemImage: session.id == agent.activeSession?.id
                                        ? "checkmark"
                                        : "bubble.left"
                                )
                            }
                        }
                    }
                }
                Divider()
                Button("Agent 设置") {
                    KiteSettingsWindowController.open(pane: .agent)
                }
                Button("在独立窗口中打开") {
                    let folder = agent.selectedFolderPath.isEmpty ? model.currentPath : agent.selectedFolderPath
                    _ = KiteAgentWindowController.show(
                        model: model,
                        agent: agent,
                        folderPath: folder,
                        navigatorDataSource: KiteEditorNavigatorDataSource(model: model)
                    )
                }
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: 11, weight: .semibold))
                    .frame(width: 22, height: 22)
                    .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("更多 Agent 操作")
            .accessibilityLabel("更多 Agent 操作")

            KiteToolbarIconButton(systemName: "xmark", title: "关闭 Agent", action: onClose)
                .scaleEffect(0.9)
        }
    }
}

struct KiteAgentWindowView: View {
    @ObservedObject var model: KiteModel
    @EnvironmentObject private var agent: KiteAgentPanelModel
    let navigatorDataSource: (any EditorNavigatorDataSource)?

    init(
        model: KiteModel,
        navigatorDataSource: (any EditorNavigatorDataSource)? = nil
    ) {
        self.model = model
        self.navigatorDataSource = navigatorDataSource
    }

    var body: some View {
        let folderPath = KiteAgentWorkspacePath.canonical(
            agent.selectedFolderPath.isEmpty ? model.currentPath : agent.selectedFolderPath
        )
        KiteAgentWindowWorkspace(
            model: model,
            agent: agent,
            folderPath: folderPath,
            navigatorDataSource: navigatorDataSource
        )
            .id(folderPath)
            .frame(
                minWidth: KiteAgentWorkspaceMetrics.windowMinWidth,
                minHeight: KiteAgentWorkspaceMetrics.windowMinHeight
            )
            .ignoresSafeArea(.container, edges: .top)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Kite Agent 工作区窗口")
    }
}

@MainActor
final class KiteAgentWindowController: NSWindowController, NSWindowDelegate {
    private static let frameAutosaveName = "KiteAgentWorkspaceHub"
    private static var hub: KiteAgentWindowController?

    private weak var model: KiteModel?
    private var agent: KiteAgentPanelModel
    private let navigatorDataSource: any EditorNavigatorDataSource
    private var workspaceObserver: AnyCancellable?

    static func reopenForDockActivation() -> Bool {
        guard let hub else { return false }
        hub.focus()
        return true
    }

    @discardableResult
    static func show(
        model: KiteModel,
        agent: KiteAgentPanelModel,
        folderPath: String,
        navigatorDataSource: (any EditorNavigatorDataSource)? = nil
    ) -> Bool {
        let destination = KiteAgentWorkspacePath.canonical(folderPath)
        guard !destination.isEmpty else { return false }

        if let existing = hub {
            existing.activate(folderPath: destination, agent: agent)
            existing.focus()
            return true
        }

        agent.selectFolderPath(destination)
        let dataSource = navigatorDataSource ?? KiteEditorNavigatorDataSource(model: model)
        let controller = KiteAgentWindowController(
            model: model,
            agent: agent,
            navigatorDataSource: dataSource
        )
        hub = controller
        controller.focus()
        return true
    }

    private init(
        model: KiteModel,
        agent: KiteAgentPanelModel,
        navigatorDataSource: any EditorNavigatorDataSource
    ) {
        self.model = model
        self.agent = agent
        self.navigatorDataSource = navigatorDataSource
        let hosting = NSHostingController(rootView: AnyView(EmptyView()))
        let preferredSize = agent.preferredWindowSize
        let agentWindow = NSWindow(
            contentRect: NSRect(
                x: 0,
                y: 0,
                width: max(preferredSize.width, KiteAgentWorkspaceMetrics.windowIdealWidth),
                height: max(preferredSize.height, KiteAgentWorkspaceMetrics.windowIdealHeight)
            ),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        agentWindow.title = "Kite Agent"
        agentWindow.titlebarAppearsTransparent = true
        agentWindow.titleVisibility = .hidden
        agentWindow.isMovableByWindowBackground = true
        agentWindow.minSize = NSSize(
            width: KiteAgentWorkspaceMetrics.windowMinWidth,
            height: KiteAgentWorkspaceMetrics.windowMinHeight
        )
        agentWindow.isReleasedWhenClosed = false
        agentWindow.contentViewController = hosting
        agentWindow.setFrameAutosaveName(Self.frameAutosaveName)
        if let screen = NSScreen.main ?? NSScreen.screens.first {
            let visible = screen.visibleFrame
            let margin: CGFloat = 24
            let width = min(
                agentWindow.frame.width,
                max(KiteAgentWorkspaceMetrics.windowMinWidth, visible.width - margin * 2)
            )
            let height = min(
                agentWindow.frame.height,
                max(KiteAgentWorkspaceMetrics.windowMinHeight, visible.height - margin * 2)
            )
            agentWindow.setFrame(
                NSRect(
                    x: visible.midX - width / 2,
                    y: visible.midY - height / 2,
                    width: width,
                    height: height
                ),
                display: false
            )
        } else {
            agentWindow.center()
        }
        super.init(window: agentWindow)
        agentWindow.delegate = self
        updateWindowTitle()
        rebuildContent()
        installWorkspaceObserver()
    }

    required init?(coder: NSCoder) {
        fatalError("KiteAgentWindowController is created in code")
    }

    private func focus() {
        if window?.isMiniaturized == true {
            window?.deminiaturize(nil)
        }
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func activate(folderPath: String, agent: KiteAgentPanelModel) {
        if self.agent !== agent {
            self.agent = agent
            rebuildContent()
            installWorkspaceObserver()
        }
        self.agent.selectFolderPath(folderPath)
        updateWindowTitle()
    }

    func windowWillClose(_ notification: Notification) {
        guard let window = notification.object as? NSWindow else { return }
        let width = UInt32(max(CGFloat(1), window.frame.width.rounded()))
        let height = UInt32(max(CGFloat(1), window.frame.height.rounded()))
        agent.persistWindowState(width: width, height: height)
        workspaceObserver = nil
        if Self.hub === self {
            Self.hub = nil
        }
    }

    private func installWorkspaceObserver() {
        workspaceObserver = agent.workspace.$selectedFolderPath.sink { [weak self] path in
            Task { @MainActor [weak self] in
                self?.workspaceDidChange(to: path)
            }
        }
    }

    private func workspaceDidChange(to path: String) {
        guard !KiteAgentWorkspacePath.canonical(path).isEmpty else { return }
        updateWindowTitle()
    }

    private func rebuildContent() {
        guard let model, let window else { return }
        let root = KiteAgentWindowView(
            model: model,
            navigatorDataSource: navigatorDataSource
        )
        .environmentObject(agent)
        window.contentViewController = NSHostingController(rootView: root)
    }

    private func updateWindowTitle() {
        let folderName = URL(fileURLWithPath: agent.selectedFolderPath).lastPathComponent
        window?.title = folderName.isEmpty ? "Kite Agent" : "Kite Agent — \(folderName)"
    }
}
