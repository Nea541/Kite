import Combine
import Foundation

enum KiteAgentChatRole: String, Codable, Hashable, Sendable {
    case user
    case assistant
    case system
}

enum KiteAgentChatMessageStatus: String, Codable, Hashable, Sendable {
    case streaming
    case cancelling
    case complete
    case cancelled
    case failed

    var isTerminal: Bool {
        switch self {
        case .complete, .cancelled, .failed:
            return true
        case .streaming, .cancelling:
            return false
        }
    }
}

enum KiteAgentInteractionMode: String, CaseIterable, Codable, Hashable, Identifiable, Sendable {
    case standard
    case fast
    case plan

    var id: String { rawValue }

    var title: String {
        switch self {
        case .standard: return "标准"
        case .fast: return "快速"
        case .plan: return "计划"
        }
    }

    var systemImage: String {
        switch self {
        case .standard: return "slider.horizontal.3"
        case .fast: return "bolt"
        case .plan: return "checklist"
        }
    }

    var summary: String {
        switch self {
        case .standard:
            return "遵循所选 Harness 的默认执行策略。"
        case .fast:
            return "减少额外探索，优先执行并给出可执行结果。"
        case .plan:
            return "先拆解步骤与风险，确认后再执行或修改文件。"
        }
    }

}

enum KiteAgentHarnessKind: String, CaseIterable, Hashable, Identifiable, Sendable {
    case claudeCode
    case codex
    case generic

    var id: String { rawValue }

    var title: String {
        switch self {
        case .codex: return "Codex"
        case .claudeCode: return "Claude Code"
        case .generic: return "Agent"
        }
    }

    var description: String {
        switch self {
        case .codex:
            return "OpenAI Codex · 支持快速模式与计划提示"
        case .claudeCode:
            return "Anthropic Claude Code · 支持计划与逐次权限确认"
        case .generic:
            return "通用 ACP Agent"
        }
    }

    var systemImage: String {
        switch self {
        case .codex: return "chevron.left.forwardslash.chevron.right"
        case .claudeCode: return "sparkle"
        case .generic: return "cpu"
        }
    }

    var supportsFastMode: Bool {
        self == .codex
    }

    var accessOptions: [KiteAgentAccessOption] {
        switch self {
        case .codex:
            return [
                KiteAgentAccessOption(
                    policy: .readOnly,
                    title: "只读",
                    compactTitle: "只读",
                    summary: "仅读取文件；修改、命令与联网由 Kite 拦截",
                    systemImage: "lock.shield"
                ),
                KiteAgentAccessOption(
                    policy: .confirmWrites,
                    title: "写入确认",
                    compactTitle: "确认",
                    summary: "修改文件或运行命令前逐次确认",
                    systemImage: "checkmark.shield"
                ),
                KiteAgentAccessOption(
                    policy: .agentManaged,
                    title: "完全访问",
                    compactTitle: "完全",
                    summary: "由 Codex 管理权限边界，Kite 不额外拦截",
                    systemImage: "shield.slash",
                    isDangerous: true
                ),
            ]
        case .claudeCode:
            return [
                KiteAgentAccessOption(
                    policy: .readOnly,
                    title: "只读",
                    compactTitle: "只读",
                    summary: "仅分析上下文；拒绝写入与命令授权",
                    systemImage: "lock.shield"
                ),
                KiteAgentAccessOption(
                    policy: .confirmWrites,
                    title: "逐次确认",
                    compactTitle: "确认",
                    summary: "Claude Code 每次调用敏感工具前询问",
                    systemImage: "checkmark.shield"
                ),
                KiteAgentAccessOption(
                    policy: .agentManaged,
                    title: "完全访问",
                    compactTitle: "完全",
                    summary: "由 Claude Code 管理权限边界，Kite 不额外拦截",
                    systemImage: "shield.slash",
                    isDangerous: true
                ),
            ]
        case .generic:
            return [
                KiteAgentAccessOption(
                    policy: .readOnly,
                    title: "只读",
                    compactTitle: "只读",
                    summary: "拒绝写入、命令和网络授权请求",
                    systemImage: "lock.shield"
                ),
                KiteAgentAccessOption(
                    policy: .confirmWrites,
                    title: "写入确认",
                    compactTitle: "确认",
                    summary: "敏感操作逐次确认",
                    systemImage: "checkmark.shield"
                ),
                KiteAgentAccessOption(
                    policy: .agentManaged,
                    title: "完全访问",
                    compactTitle: "完全",
                    summary: "由所选 Harness 管理权限边界",
                    systemImage: "shield.slash",
                    isDangerous: true
                ),
            ]
        }
    }

    func accessOption(for policy: KiteAgentAccessLevel) -> KiteAgentAccessOption {
        accessOptions.first(where: { $0.policy == policy }) ?? accessOptions[0]
    }
}

enum KiteAgentAccessLevel: String, CaseIterable, Hashable, Identifiable, Sendable {
    case readOnly
    case confirmWrites
    case agentManaged

    var id: String { rawValue }
}

struct KiteAgentAccessOption: Identifiable, Hashable, Sendable {
    let policy: KiteAgentAccessLevel
    let title: String
    let compactTitle: String
    let summary: String
    let systemImage: String
    let isDangerous: Bool

    var id: KiteAgentAccessLevel { policy }

    init(
        policy: KiteAgentAccessLevel,
        title: String,
        compactTitle: String,
        summary: String,
        systemImage: String,
        isDangerous: Bool = false
    ) {
        self.policy = policy
        self.title = title
        self.compactTitle = compactTitle
        self.summary = summary
        self.systemImage = systemImage
        self.isDangerous = isDangerous
    }
}

struct KiteAgentChatAttachment: Identifiable, Hashable, Codable, Sendable {
    let path: String
    let isDirectory: Bool
    let displayName: String

    var id: String { path }

    init(path: String, isDirectory: Bool, displayName: String? = nil) {
        let canonical = KiteAgentWorkspacePath.canonical(path)
        self.path = canonical
        self.isDirectory = isDirectory
        let supplied = displayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let pathName = URL(fileURLWithPath: canonical).lastPathComponent
        self.displayName = supplied.isEmpty
            ? (pathName.isEmpty ? canonical : pathName)
            : supplied
    }
}

struct KiteAgentChatMessage: Identifiable, Hashable, Codable, Sendable {
    let id: String
    let role: KiteAgentChatRole
    var text: String
    var status: KiteAgentChatMessageStatus
    let createdAt: Date
    var thinkingEnabled: Bool
    var sourceTitles: [String]

    init(
        id: String = UUID().uuidString,
        role: KiteAgentChatRole,
        text: String,
        status: KiteAgentChatMessageStatus = .complete,
        createdAt: Date = Date(),
        thinkingEnabled: Bool = false,
        sourceTitles: [String] = []
    ) {
        self.id = id
        self.role = role
        self.text = text
        self.status = status
        self.createdAt = createdAt
        self.thinkingEnabled = thinkingEnabled
        self.sourceTitles = sourceTitles
    }
}

struct KiteAgentWorkspaceSession: Identifiable, Hashable, Codable, Sendable {
    let id: String
    var folderPath: String
    var title: String
    var profileID: String
    var modelID: String
    var messages: [KiteAgentChatMessage]
    var draft: String
    var attachments: [KiteAgentChatAttachment]
    var thinkingEnabled: Bool
    var searchEnabled: Bool
    private var interactionModeRaw: String?
    var updatedAt: Date

    init(
        id: String,
        folderPath: String,
        title: String = "新会话",
        profileID: String = "",
        modelID: String = "",
        messages: [KiteAgentChatMessage] = [],
        draft: String = "",
        attachments: [KiteAgentChatAttachment] = [],
        thinkingEnabled: Bool = false,
        searchEnabled: Bool = false,
        interactionMode: KiteAgentInteractionMode = .standard,
        updatedAt: Date = Date()
    ) {
        self.id = id
        self.folderPath = KiteAgentWorkspacePath.canonical(folderPath)
        self.title = title
        self.profileID = profileID
        self.modelID = modelID
        self.messages = messages
        self.draft = draft
        self.attachments = Self.unique(attachments)
        self.thinkingEnabled = thinkingEnabled
        self.searchEnabled = searchEnabled
        self.interactionModeRaw = interactionMode.rawValue
        self.updatedAt = updatedAt
    }

    var interactionMode: KiteAgentInteractionMode {
        get { KiteAgentInteractionMode(rawValue: interactionModeRaw ?? "") ?? .standard }
        set { interactionModeRaw = newValue.rawValue }
    }

    var lastUserMessage: KiteAgentChatMessage? {
        messages.last { $0.role == .user }
    }

    var lastAssistantMessage: KiteAgentChatMessage? {
        messages.last { $0.role == .assistant }
    }

    var displayTitle: String {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty && trimmed != "新会话" {
            return trimmed
        }
        if let prompt = lastUserMessage?.text, !prompt.isEmpty {
            return String(prompt.prefix(48))
        }
        return "新会话"
    }

    fileprivate static func unique(_ attachments: [KiteAgentChatAttachment]) -> [KiteAgentChatAttachment] {
        var seen = Set<String>()
        return attachments.filter { seen.insert($0.path).inserted }
    }
}

struct KiteAgentWorkspaceGroup: Identifiable, Hashable, Sendable {
    let folderPath: String
    let sessions: [KiteAgentWorkspaceSession]

    var id: String { folderPath }

    var folderName: String {
        let name = URL(fileURLWithPath: folderPath).lastPathComponent
        return name.isEmpty ? folderPath : name
    }

    var displayPath: String {
        KiteAgentWorkspacePath.display(folderPath)
    }

    var latestUpdatedAt: Date {
        sessions.map(\.updatedAt).max() ?? .distantPast
    }
}

struct KiteAgentQueuedPrompt: Identifiable, Hashable, Sendable {
    let id: String
    let text: String
    let thinkingEnabled: Bool
    let searchEnabled: Bool
    let interactionMode: KiteAgentInteractionMode
    let attachments: [KiteAgentChatAttachment]
    let createdAt: Date

    init(
        id: String = UUID().uuidString,
        text: String,
        thinkingEnabled: Bool,
        searchEnabled: Bool,
        interactionMode: KiteAgentInteractionMode = .standard,
        attachments: [KiteAgentChatAttachment],
        createdAt: Date = Date()
    ) {
        self.id = id
        self.text = text
        self.thinkingEnabled = thinkingEnabled
        self.searchEnabled = searchEnabled
        self.interactionMode = interactionMode
        self.attachments = attachments
        self.createdAt = createdAt
    }
}

struct KiteAgentPromptQueue: Equatable, Sendable {
    private(set) var items: [KiteAgentQueuedPrompt] = []

    var isEmpty: Bool { items.isEmpty }
    var count: Int { items.count }
    var first: KiteAgentQueuedPrompt? { items.first }

    mutating func enqueue(_ prompt: KiteAgentQueuedPrompt) {
        items.append(prompt)
    }

    mutating func prepend(_ prompt: KiteAgentQueuedPrompt) {
        items.insert(prompt, at: 0)
    }

    mutating func prioritize(_ promptID: String) {
        guard let index = items.firstIndex(where: { $0.id == promptID }),
              index > 0 else {
            return
        }
        let prompt = items.remove(at: index)
        items.insert(prompt, at: 0)
    }

    @discardableResult
    mutating func remove(_ promptID: String) -> KiteAgentQueuedPrompt? {
        guard let index = items.firstIndex(where: { $0.id == promptID }) else {
            return nil
        }
        return items.remove(at: index)
    }

    @discardableResult
    mutating func takeFirst() -> KiteAgentQueuedPrompt? {
        guard !items.isEmpty else { return nil }
        return items.removeFirst()
    }

    mutating func removeAll() {
        items.removeAll()
    }
}

struct KiteAgentWorktreeEntry: Identifiable, Hashable, Sendable {
    let path: String
    let branch: String?
    let headHash: String?
    let isCurrent: Bool
    let isBare: Bool
    let isDetached: Bool
    let isNewDuringRun: Bool

    var id: String { path }

    var displayName: String {
        let name = URL(fileURLWithPath: path).lastPathComponent
        return name.isEmpty ? path : name
    }

    var shortHeadHash: String? {
        headHash.map { String($0.prefix(8)) }
    }
}

struct KiteAgentWorktreeSnapshot: Equatable, Sendable {
    let openedPath: String
    let repositoryRoot: String
    let currentWorktreePath: String
    let headBranch: String?
    let headShortHash: String?
    let dirty: Bool
    let worktrees: [KiteAgentWorktreeEntry]

    var newWorktreeCount: Int {
        worktrees.filter(\.isNewDuringRun).count
    }

    var currentWorktree: KiteAgentWorktreeEntry? {
        worktrees.first { $0.path == currentWorktreePath }
    }
}

struct KiteAgentRunOptions: Hashable, Sendable {
    let profileID: String
    let modelID: String
    let thinkingEnabled: Bool
    let searchEnabled: Bool
    let interactionMode: KiteAgentInteractionMode
}

struct KiteAgentModelChoice: Identifiable, Hashable, Sendable {
    let id: String
    let profileID: String
    let modelID: String?
    let title: String
    let detail: String
    let harness: KiteAgentHarnessKind

    init(
        id: String? = nil,
        profileID: String,
        modelID: String? = nil,
        title: String,
        detail: String = "",
        harness: KiteAgentHarnessKind = .generic
    ) {
        self.id = id ?? profileID
        self.profileID = profileID
        self.modelID = modelID
        self.title = title
        self.detail = detail
        self.harness = harness
    }

    var menuTitle: String {
        guard modelID != nil else { return title }
        let modelTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !modelTitle.isEmpty,
              modelTitle.caseInsensitiveCompare(harness.title) != .orderedSame else {
            return harness.title
        }
        return "\(harness.title) · \(modelTitle)"
    }

    var detailLabel: String {
        let value = detail.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty,
              value.caseInsensitiveCompare(harness.title) != .orderedSame,
              value.caseInsensitiveCompare(title) != .orderedSame else {
            return harness.description
        }
        return value
    }
}

enum KiteAgentWorkspacePath {
    static func canonical(_ path: String) -> String {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let expanded = (trimmed as NSString).expandingTildeInPath
        guard expanded.hasPrefix("/") else {
            return URL(fileURLWithPath: expanded).standardizedFileURL.path
        }
        return URL(fileURLWithPath: expanded)
            .standardizedFileURL
            .resolvingSymlinksInPath()
            .path
    }

    static func display(_ path: String, home: String = FileManager.default.homeDirectoryForCurrentUser.path) -> String {
        let canonicalPath = canonical(path)
        let canonicalHome = canonical(home)
        guard !canonicalPath.isEmpty else { return "" }
        if canonicalPath == canonicalHome { return "~" }
        if canonicalPath.hasPrefix(canonicalHome + "/") {
            return "~" + canonicalPath.dropFirst(canonicalHome.count)
        }
        return canonicalPath
    }
}

enum KiteAgentWorkspaceMetrics {
    static let windowMinWidth: CGFloat = 1_180
    static let windowMinHeight: CGFloat = 640
    static let windowIdealWidth: CGFloat = 1_360
    static let windowIdealHeight: CGFloat = 760
    static let navigatorMinWidth: CGFloat = 208
    static let navigatorIdealWidth: CGFloat = 220
    static let navigatorMaxWidth: CGFloat = 248
    static let workspaceRailMinWidth: CGFloat = 184
    static let workspaceRailIdealWidth: CGFloat = 208
    static let workspaceRailMaxWidth: CGFloat = 256
    static let sessionRailMinWidth: CGFloat = 204
    static let sessionRailIdealWidth: CGFloat = 236
    static let sessionRailMaxWidth: CGFloat = 300
    static let inspectorComposerMinHeight: CGFloat = 58
    static let windowComposerMinHeight: CGFloat = 76
    static let messageHorizontalInset: CGFloat = 14
    static let messageVerticalInset: CGFloat = 12
}

private struct KiteAgentWorkspaceArchiveState: Codable {
    let archivedWorkspacePaths: [String]
}

@MainActor
final class KiteAgentWorkspaceStore: ObservableObject {
    @Published private(set) var sessions: [KiteAgentWorkspaceSession]
    @Published private(set) var selectedFolderPath: String
    @Published private(set) var activeSessionID: String?
    @Published private(set) var knownWorkspacePaths: [String]
    @Published private(set) var archivedWorkspacePaths: [String]
    @Published var selectedModelID: String
    @Published var draft = ""
    @Published var thinkingEnabled = false
    @Published var searchEnabled = false
    @Published var interactionMode: KiteAgentInteractionMode = .standard
    @Published private(set) var attachments: [KiteAgentChatAttachment] = []
    @Published private(set) var editingMessageID: String?
    @Published private(set) var revision: UInt64 = 0
    @Published private(set) var transcriptRevision: UInt64 = 0
    @Published var errorMessage: String?
    private let archiveFileURL: URL?

    static var defaultArchiveFileURL: URL {
        let support = FileManager.default.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        ).first ?? FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support", isDirectory: true)
        return support
            .appendingPathComponent("Kite", isDirectory: true)
            .appendingPathComponent("agent-workspaces.json")
    }

    init(
        sessions: [KiteAgentWorkspaceSession] = [],
        selectedFolderPath: String = "",
        selectedModelID: String = "",
        archiveFileURL: URL? = nil
    ) {
        let restoredSessions = Self.uniqueSessions(sessions)
        let canonicalSelectedFolder = KiteAgentWorkspacePath.canonical(selectedFolderPath)
        self.sessions = restoredSessions
        self.selectedFolderPath = canonicalSelectedFolder
        self.selectedModelID = selectedModelID
        self.activeSessionID = nil
        var paths: [String] = []
        for folderPath in restoredSessions.map(\.folderPath) where !paths.contains(folderPath) {
            paths.append(folderPath)
        }
        if !canonicalSelectedFolder.isEmpty {
            paths.removeAll { $0 == canonicalSelectedFolder }
            paths.insert(canonicalSelectedFolder, at: 0)
        }
        self.knownWorkspacePaths = paths
        self.archiveFileURL = archiveFileURL
        self.archivedWorkspacePaths = Self.loadArchivedWorkspacePaths(from: archiveFileURL)
        if let latest = restoredSessions
            .filter({ $0.folderPath == canonicalSelectedFolder })
            .max(by: { $0.updatedAt < $1.updatedAt }) {
            self.activeSessionID = latest.id
            loadEditorState(from: latest)
        }
    }

    var activeSession: KiteAgentWorkspaceSession? {
        guard let activeSessionID else { return nil }
        return sessions.first { $0.id == activeSessionID }
    }

    var folderName: String {
        let name = URL(fileURLWithPath: selectedFolderPath).lastPathComponent
        return name.isEmpty ? selectedFolderPath : name
    }

    var displayFolderPath: String {
        KiteAgentWorkspacePath.display(selectedFolderPath)
    }

    var filteredSessions: [KiteAgentWorkspaceSession] {
        sessions
            .filter { $0.folderPath == selectedFolderPath }
            .sorted { $0.updatedAt > $1.updatedAt }
    }

    private var allWorkspaceGroups: [KiteAgentWorkspaceGroup] {
        let grouped = Dictionary(grouping: sessions, by: \.folderPath)
        let knownPaths = knownWorkspacePaths
        var paths = Set(knownPaths).union(grouped.keys)
        if !selectedFolderPath.isEmpty {
            paths.insert(selectedFolderPath)
        }
        let knownOrder = Dictionary(
            uniqueKeysWithValues: knownPaths.enumerated().map { ($0.element, $0.offset) }
        )
        return paths.map { path in
            KiteAgentWorkspaceGroup(
                folderPath: path,
                sessions: (grouped[path] ?? []).sorted { $0.updatedAt > $1.updatedAt }
            )
        }
        .sorted { lhs, rhs in
            if lhs.folderPath == selectedFolderPath { return true }
            if rhs.folderPath == selectedFolderPath { return false }
            if let lhsIndex = knownOrder[lhs.folderPath],
               let rhsIndex = knownOrder[rhs.folderPath],
               lhsIndex != rhsIndex {
                return lhsIndex < rhsIndex
            }
            if lhs.latestUpdatedAt != rhs.latestUpdatedAt {
                return lhs.latestUpdatedAt > rhs.latestUpdatedAt
            }
            return lhs.folderName.localizedStandardCompare(rhs.folderName) == .orderedAscending
        }
    }

    var workspaceGroups: [KiteAgentWorkspaceGroup] {
        let archived = Set(archivedWorkspacePaths)
        return allWorkspaceGroups.filter { !archived.contains($0.folderPath) }
    }

    var archivedWorkspaceGroups: [KiteAgentWorkspaceGroup] {
        let archived = Set(archivedWorkspacePaths)
        return allWorkspaceGroups.filter { archived.contains($0.folderPath) }
    }

    var messages: [KiteAgentChatMessage] {
        activeSession?.messages ?? []
    }

    var lastAssistantText: String {
        activeSession?.lastAssistantMessage?.text ?? ""
    }

    var activeRunOptions: KiteAgentRunOptions {
        KiteAgentRunOptions(
            profileID: activeSession?.profileID ?? "",
            modelID: selectedModelID.isEmpty ? (activeSession?.modelID ?? "") : selectedModelID,
            thinkingEnabled: thinkingEnabled,
            searchEnabled: searchEnabled,
            interactionMode: interactionMode
        )
    }

    var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !(activeSession?.messages.contains { !$0.status.isTerminal } ?? false)
    }

    func replaceSessions(_ sessions: [KiteAgentWorkspaceSession]) {
        self.sessions = Self.uniqueSessions(sessions)
        for folderPath in self.sessions.map(\.folderPath) {
            rememberWorkspace(folderPath)
        }
        if let activeSessionID,
           !self.sessions.contains(where: { $0.id == activeSessionID }) {
            self.activeSessionID = nil
        }
        synchronizeActiveSession()
        revision &+= 1
        transcriptRevision &+= 1
    }

    @discardableResult
    func selectFolder(_ folderPath: String, preferredSessionID: String? = nil) -> KiteAgentWorkspaceSession? {
        let canonical = KiteAgentWorkspacePath.canonical(folderPath)
        selectedFolderPath = canonical
        rememberWorkspace(canonical)
        unarchiveWorkspace(canonical)
        let candidates = sessions
            .filter { $0.folderPath == canonical }
            .sorted { $0.updatedAt > $1.updatedAt }
        let session = preferredSessionID.flatMap { id in
            candidates.first { $0.id == id }
        } ?? candidates.first
        if let session {
            activeSessionID = session.id
            loadEditorState(from: session)
            selectedModelID = session.modelID.isEmpty ? selectedModelID : session.modelID
        } else {
            activeSessionID = nil
            draft = ""
            thinkingEnabled = false
            searchEnabled = false
            interactionMode = .standard
            attachments = []
            editingMessageID = nil
        }
        revision &+= 1
        transcriptRevision &+= 1
        return session
    }

    func archiveWorkspace(_ folderPath: String) {
        let canonical = KiteAgentWorkspacePath.canonical(folderPath)
        guard !canonical.isEmpty,
              knownWorkspacePaths.contains(canonical) || sessions.contains(where: {
                  $0.folderPath == canonical
              }),
              !archivedWorkspacePaths.contains(canonical) else {
            return
        }
        archivedWorkspacePaths.insert(canonical, at: 0)
        persistArchivedWorkspacePaths()
        revision &+= 1
    }

    func unarchiveWorkspace(_ folderPath: String) {
        let canonical = KiteAgentWorkspacePath.canonical(folderPath)
        guard archivedWorkspacePaths.contains(canonical) else { return }
        archivedWorkspacePaths.removeAll { $0 == canonical }
        persistArchivedWorkspacePaths()
        revision &+= 1
    }

    func clearSelection() {
        selectedFolderPath = ""
        activeSessionID = nil
        draft = ""
        thinkingEnabled = false
        searchEnabled = false
        interactionMode = .standard
        attachments = []
        editingMessageID = nil
        errorMessage = nil
        revision &+= 1
        transcriptRevision &+= 1
    }

    @discardableResult
    func createSession(
        id: String,
        folderPath: String,
        profileID: String,
        modelID: String
    ) -> KiteAgentWorkspaceSession {
        synchronizeActiveSession()
        let session = KiteAgentWorkspaceSession(
            id: id,
            folderPath: folderPath,
            profileID: profileID,
            modelID: modelID
        )
        sessions.append(session)
        selectedFolderPath = session.folderPath
        rememberWorkspace(session.folderPath)
        activeSessionID = session.id
        selectedModelID = modelID
        draft = ""
        attachments = []
        thinkingEnabled = false
        searchEnabled = false
        interactionMode = .standard
        editingMessageID = nil
        errorMessage = nil
        revision &+= 1
        transcriptRevision &+= 1
        return session
    }

    func selectSession(_ sessionID: String) {
        guard let session = sessions.first(where: { $0.id == sessionID }) else { return }
        synchronizeActiveSession()
        selectedFolderPath = session.folderPath
        activeSessionID = session.id
        selectedModelID = session.modelID.isEmpty ? selectedModelID : session.modelID
        loadEditorState(from: session)
        revision &+= 1
        transcriptRevision &+= 1
    }

    func deleteSession(_ sessionID: String) {
        sessions.removeAll { $0.id == sessionID }
        if activeSessionID == sessionID {
            activeSessionID = nil
            draft = ""
            attachments = []
            editingMessageID = nil
            if let latest = filteredSessions.first {
                selectSession(latest.id)
            }
        }
        revision &+= 1
        transcriptRevision &+= 1
    }

    func setSessionProfile(sessionID: String, profileID: String, modelID: String) {
        updateSession(sessionID) { session in
            session.profileID = profileID
            session.modelID = modelID
        }
    }

    func appendMessage(_ message: KiteAgentChatMessage, to sessionID: String, touch: Bool = true) {
        updateSession(sessionID) { session in
            session.messages.append(message)
            if touch {
                session.updatedAt = Date()
                if message.role == .user, message.text.count > 0 {
                    session.title = String(message.text.prefix(48))
                }
            }
        }
        transcriptRevision &+= 1
    }

    func updateMessage(
        sessionID: String,
        messageID: String,
        text: String? = nil,
        status: KiteAgentChatMessageStatus? = nil
    ) {
        updateSession(sessionID) { session in
            guard let index = session.messages.firstIndex(where: { $0.id == messageID }) else { return }
            if let text {
                session.messages[index].text = text
            }
            if let status {
                session.messages[index].status = status
            }
            session.updatedAt = Date()
        }
        transcriptRevision &+= 1
    }

    func finishMessage(
        sessionID: String,
        messageID: String,
        text: String? = nil,
        status: KiteAgentChatMessageStatus
    ) {
        updateMessage(
            sessionID: sessionID,
            messageID: messageID,
            text: text,
            status: status
        )
    }

    func setDraft(_ value: String) {
        draft = value
        updateActiveDraft()
    }

    func setThinkingEnabled(_ enabled: Bool) {
        thinkingEnabled = enabled
        updateActiveDraft()
    }

    func setSearchEnabled(_ enabled: Bool) {
        searchEnabled = enabled
        updateActiveDraft()
    }

    func setInteractionMode(_ mode: KiteAgentInteractionMode) {
        interactionMode = mode
        updateActiveDraft()
    }

    func setAttachments(_ values: [KiteAgentChatAttachment]) {
        attachments = KiteAgentWorkspaceSession.unique(values)
        updateActiveDraft()
        revision &+= 1
    }

    func addAttachments(_ values: [KiteAgentChatAttachment]) {
        setAttachments(attachments + values)
    }

    func removeAttachment(path: String) {
        let canonical = KiteAgentWorkspacePath.canonical(path)
        setAttachments(attachments.filter { $0.path != canonical })
    }

    func beginEditing(messageID: String) {
        guard let message = activeSession?.messages.first(where: { $0.id == messageID }),
              message.role == .user else {
            return
        }
        editingMessageID = messageID
        draft = message.text
        revision &+= 1
    }

    func cancelEditing() {
        editingMessageID = nil
        revision &+= 1
    }

    @discardableResult
    func truncateForEditedMessage(_ messageID: String) -> Bool {
        guard var session = activeSession,
              let index = session.messages.firstIndex(where: { $0.id == messageID }),
              session.messages[index].role == .user else {
            return false
        }
        session.messages.removeSubrange(index...)
        session.updatedAt = Date()
        replace(session)
        editingMessageID = nil
        transcriptRevision &+= 1
        return true
    }

    @discardableResult
    func prepareRegeneration() -> String? {
        guard var session = activeSession,
              let userIndex = session.messages.lastIndex(where: { $0.role == .user }) else {
            return nil
        }
        let prompt = session.messages[userIndex].text
        session.messages.removeSubrange(userIndex...)
        session.updatedAt = Date()
        replace(session)
        draft = prompt
        editingMessageID = nil
        revision &+= 1
        transcriptRevision &+= 1
        return prompt
    }

    func synchronizeActiveSession() {
        updateActiveDraft()
        revision &+= 1
    }

    private func loadEditorState(from session: KiteAgentWorkspaceSession) {
        draft = session.draft
        thinkingEnabled = session.thinkingEnabled
        searchEnabled = session.searchEnabled
        interactionMode = session.interactionMode
        attachments = session.attachments
        editingMessageID = nil
    }

    private func updateActiveDraft() {
        guard let activeSessionID else { return }
        updateSession(activeSessionID, touch: false) { session in
            session.draft = draft
            session.thinkingEnabled = thinkingEnabled
            session.searchEnabled = searchEnabled
            session.interactionMode = interactionMode
            session.attachments = attachments
            if !selectedModelID.isEmpty {
                session.modelID = selectedModelID
            }
        }
    }

    private func updateSession(
        _ sessionID: String,
        touch: Bool = true,
        mutate: (inout KiteAgentWorkspaceSession) -> Void
    ) {
        guard let index = sessions.firstIndex(where: { $0.id == sessionID }) else { return }
        mutate(&sessions[index])
        if touch {
            sessions[index].updatedAt = Date()
        }
        if sessions[index].id == activeSessionID {
            selectedModelID = sessions[index].modelID.isEmpty
                ? selectedModelID
                : sessions[index].modelID
        }
        revision &+= 1
    }

    private static func loadArchivedWorkspacePaths(from url: URL?) -> [String] {
        guard let url,
              let data = try? Data(contentsOf: url),
              let state = try? JSONDecoder().decode(KiteAgentWorkspaceArchiveState.self, from: data) else {
            return []
        }
        var paths: [String] = []
        for rawPath in state.archivedWorkspacePaths {
            let path = KiteAgentWorkspacePath.canonical(rawPath)
            if !path.isEmpty, !paths.contains(path) {
                paths.append(path)
            }
        }
        return paths
    }

    private func persistArchivedWorkspacePaths() {
        guard let archiveFileURL else { return }
        let state = KiteAgentWorkspaceArchiveState(
            archivedWorkspacePaths: archivedWorkspacePaths
        )
        guard let data = try? JSONEncoder().encode(state) else { return }
        do {
            try FileManager.default.createDirectory(
                at: archiveFileURL.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            try data.write(to: archiveFileURL, options: .atomic)
            try? FileManager.default.setAttributes(
                [.posixPermissions: 0o600],
                ofItemAtPath: archiveFileURL.path
            )
        } catch {
            // Archiving remains available for the current session if persistence fails.
        }
    }

    private func rememberWorkspace(_ path: String) {
        guard !path.isEmpty else { return }
        knownWorkspacePaths.removeAll { $0 == path }
        knownWorkspacePaths.insert(path, at: 0)
    }

    private func replace(_ session: KiteAgentWorkspaceSession) {
        guard let index = sessions.firstIndex(where: { $0.id == session.id }) else { return }
        sessions[index] = session
        revision &+= 1
    }

    private static func uniqueSessions(_ sessions: [KiteAgentWorkspaceSession]) -> [KiteAgentWorkspaceSession] {
        var order: [String] = []
        var byID: [String: KiteAgentWorkspaceSession] = [:]
        for session in sessions {
            if byID[session.id] == nil {
                order.append(session.id)
            }
            byID[session.id] = session
        }
        return order.compactMap { byID[$0] }
    }
}
