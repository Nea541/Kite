import AppKit
import Combine
import SwiftUI
import WebKit

enum KitePreviewOpenMode: Equatable {
    case preview
    case edit
}

enum KiteMarkdownDisplayMode: String, CaseIterable, Identifiable {
    case source
    case preview
    case split

    var id: Self { self }

    var title: String {
        switch self {
        case .source: return "源码"
        case .preview: return "预览"
        case .split: return "并排"
        }
    }
}

struct KitePreviewUIWindowBounds: Codable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double
    let maximized: Bool
}

struct KitePreviewUITabState: Codable {
    let path: String
    let markdownLayout: String
    let editing: Bool
}

struct KitePreviewUIWindowState: Codable {
    let bounds: KitePreviewUIWindowBounds
    let activeTab: Int
    let tabs: [KitePreviewUITabState]
}

enum KitePreviewUIStateStore {
    private static let defaultsKey = "KitePreviewWindowState.v1"

    static func load(defaults: UserDefaults = .standard) -> KitePreviewUIWindowState? {
        guard let data = defaults.data(forKey: defaultsKey),
              let state = try? JSONDecoder().decode(KitePreviewUIWindowState.self, from: data),
              !state.tabs.isEmpty else {
            return nil
        }
        return state
    }

    static func save(
        _ state: KitePreviewUIWindowState,
        defaults: UserDefaults = .standard
    ) {
        guard let data = try? JSONEncoder().encode(state) else { return }
        defaults.set(data, forKey: defaultsKey)
    }

    static func clear(defaults: UserDefaults = .standard) {
        defaults.removeObject(forKey: defaultsKey)
    }
}

@MainActor
final class KitePreviewDocumentSession: ObservableObject, Identifiable {
    let id = UUID()
    let preview: PreviewDocument
    private let core: KiteCore

    @Published private(set) var document: DocumentReadResult?
    @Published private(set) var text = ""
    @Published private(set) var isDirty = false
    @Published private(set) var message = ""
    @Published private(set) var hasExternalConflict = false
    @Published private(set) var line = 1
    @Published private(set) var column = 1
    @Published private(set) var lineCount = 1
    @Published var markdownMode: KiteMarkdownDisplayMode = .split
    @Published var imageZoom: CGFloat = 1

    weak var textView: NSTextView?
    private var isSynchronizingText = false

    init(
        path: String,
        preferredMode: KitePreviewOpenMode,
        savedState: KitePreviewUITabState? = nil,
        core: KiteCore
    ) throws {
        let inspected = try core.previewInspect(path: path)
        self.preview = inspected
        self.core = core

        if Self.isTextKind(inspected.kind) {
            let read = try core.documentRead(path: inspected.path, maxBytes: nil)
            self.document = read
            self.text = read.text
            self.markdownMode = Self.resolvedMarkdownMode(
                savedState: savedState,
                preferredMode: preferredMode
            )
            self.message = read.truncated ? "文件过大，当前内容为只读截断视图" : ""
            self.lineCount = read.text.reduce(into: 1) { count, character in
                if character == "\n" { count += 1 }
            }
        } else if inspected.capabilities.markdownPreview {
            self.markdownMode = .source
        }
    }

    var path: String { preview.path }
    var displayName: String { preview.displayName }
    var isMarkdown: Bool {
        if case .markdown = preview.kind { return true }
        return false
    }

    var isImage: Bool {
        if case .image = preview.kind { return true }
        return false
    }

    var isUnsupported: Bool {
        if case .unsupported = preview.kind { return true }
        return false
    }
    var isTruncated: Bool { document?.truncated == true }
    var canEdit: Bool { preview.capabilities.edit && document != nil && !isTruncated }
    var byteLength: UInt64 { document?.byteLen ?? preview.byteLen }
    var persistentState: KitePreviewUITabState {
        KitePreviewUITabState(
            path: path,
            markdownLayout: markdownMode.rawValue,
            editing: canEdit && (!isMarkdown || markdownMode != .preview)
        )
    }

    var systemImageName: String {
        switch preview.kind {
        case .image: return "photo"
        case .video: return "video"
        case .markdown: return "text.document"
        case .code: return "chevron.left.forwardslash.chevron.right"
        case .text: return "doc.plaintext"
        case .unsupported: return "doc.questionmark"
        }
    }

    var languageLabel: String {
        switch document?.language ?? preview.language ?? "text" {
        case "rust": return "Rust"
        case "javascript": return "JavaScript"
        case "typescript": return "TypeScript"
        case "tsx": return "TSX"
        case "jsx": return "JSX"
        case "python": return "Python"
        case "json": return "JSON"
        case "toml": return "TOML"
        case "yaml": return "YAML"
        case "markdown": return "Markdown"
        case "html": return "HTML"
        case "css": return "CSS"
        case "c": return "C"
        case "cpp": return "C++"
        case "csharp": return "C#"
        case "java": return "Java"
        case "go": return "Go"
        case "kotlin": return "Kotlin"
        case "bash": return "Shell"
        case "sql": return "SQL"
        case "swift": return "Swift"
        case "lua": return "Lua"
        case "ruby": return "Ruby"
        case "php": return "PHP"
        case "proto": return "Protocol Buffers"
        case "cmake": return "CMake"
        case "make": return "Make"
        case "diff": return "Diff"
        default: return "纯文本"
        }
    }

    var metadataLabel: String {
        if let document {
            let ending = document.lineEnding == "crlf" ? "CRLF" : "LF"
            let bom = document.hasBom ? " · BOM" : ""
            return "\(languageLabel) · UTF-8\(bom) · \(ending)"
        }
        return "\(preview.mimeType) · \(ByteCountFormatter.string(fromByteCount: Int64(clamping: byteLength), countStyle: .file))"
    }

    func preferEditing() {
        guard isMarkdown, canEdit else { return }
        markdownMode = .source
    }

    func attach(_ textView: NSTextView) {
        self.textView = textView
        textView.isEditable = canEdit
        updateCursor()
    }

    func markChanged() {
        guard !isSynchronizingText else { return }
        let value = textView?.string ?? text
        text = value
        isDirty = value != (document?.text ?? value)
        message = isDirty ? "未保存" : "已保存"
        updateStatistics(from: value, selectedRange: textView?.selectedRange())
    }

    func updateCursor() {
        updateStatistics(from: textView?.string ?? text, selectedRange: textView?.selectedRange())
    }

    func save() -> Bool {
        guard let document else { return false }
        guard canEdit else {
            message = isTruncated ? "文件过大，无法从截断内容保存" : "当前文档不可编辑"
            return false
        }
        let value = textView?.string ?? text
        do {
            let saved = try core.documentSave(
                input: DocumentSaveInput(
                    path: document.path,
                    text: value,
                    expectedSha256: document.contentSha256,
                    lineEnding: document.lineEnding,
                    hasBom: document.hasBom,
                    maxBytes: nil,
                    mode: nil,
                    destinationPath: nil,
                    overwrite: nil,
                    expectedTargetDiskSha256: nil
                )
            )
            self.document = saved
            self.text = saved.text
            self.isDirty = false
            self.hasExternalConflict = false
            self.message = saved.truncated ? "已保存；后续内容仍未载入" : "已保存"
            updateStatistics(from: saved.text, selectedRange: textView?.selectedRange())
            return true
        } catch {
            message = error.localizedDescription
            hasExternalConflict = Self.isDocumentConflict(error)
            return false
        }
    }

    @discardableResult
    func reloadFromDisk() -> Bool {
        do {
            let read = try core.documentRead(path: preview.path, maxBytes: nil)
            document = read
            text = read.text
            isDirty = false
            hasExternalConflict = false
            message = read.truncated ? "已重新载入；内容已截断" : "已重新载入"
            isSynchronizingText = true
            textView?.string = read.text
            isSynchronizingText = false
            updateStatistics(from: read.text, selectedRange: nil)
            return true
        } catch {
            message = error.localizedDescription
            return false
        }
    }

    func undo() { textView?.undoManager?.undo() }
    func redo() { textView?.undoManager?.redo() }
    func showFindPanel() { showTextFinderAction(.showFindInterface) }
    func showReplacePanel() { showTextFinderAction(.showReplaceInterface) }

    private func showTextFinderAction(_ action: NSTextFinder.Action) {
        guard let textView else { return }
        let sender = NSMenuItem()
        sender.tag = action.rawValue
        textView.performTextFinderAction(sender)
    }

    private func updateStatistics(from value: String, selectedRange: NSRange?) {
        let string = value as NSString
        let cursor = min(max(selectedRange?.location ?? 0, 0), string.length)
        let beforeCursor = string.substring(to: cursor)
        line = beforeCursor.reduce(into: 1) { count, character in
            if character == "\n" { count += 1 }
        }
        column = (beforeCursor.split(separator: "\n", omittingEmptySubsequences: false).last?.count ?? 0) + 1
        lineCount = value.reduce(into: 1) { count, character in
            if character == "\n" { count += 1 }
        }
    }

    private static func isTextKind(_ kind: PreviewKind) -> Bool {
        switch kind {
        case .text, .code, .markdown: return true
        default: return false
        }
    }

    private static func resolvedMarkdownMode(
        savedState: KitePreviewUITabState?,
        preferredMode: KitePreviewOpenMode
    ) -> KiteMarkdownDisplayMode {
        if let rawValue = savedState?.markdownLayout,
           let savedMode = KiteMarkdownDisplayMode(rawValue: rawValue) {
            return savedMode
        }
        return preferredMode == .edit ? .source : .split
    }

    private static func isDocumentConflict(_ error: Error) -> Bool {
        let description = String(describing: error) + " " + error.localizedDescription
        return description.contains("document_conflict")
            || description.contains("changed outside Kite")
            || description.contains("已在 Kite 外被修改")
    }
}

@MainActor
final class KitePreviewWorkspaceModel: ObservableObject {
    @Published private(set) var sessions: [KitePreviewDocumentSession] = []
    @Published var selectedID: UUID?

    var hasUnsavedChanges: Bool {
        sessions.contains(where: \.isDirty)
    }

    let restoredWindowState: KitePreviewUIWindowState?
    private let core: KiteCore
    private var windowBounds = KitePreviewUIWindowBounds(
        x: 0,
        y: 0,
        width: 1_040,
        height: 760,
        maximized: false
    )
    private var tabObservers: [UUID: AnyCancellable] = [:]
    private var cancellables: Set<AnyCancellable> = []
    private var persistenceTask: Task<Void, Never>?

    init(core: KiteCore = KiteCore()) {
        self.core = core
        let restoredWindowState = KitePreviewUIStateStore.load()
        self.restoredWindowState = restoredWindowState

        var restoredActiveID: UUID?
        if let restoredWindowState {
            let activeIndex = Int(restoredWindowState.activeTab)
            for (index, savedTab) in restoredWindowState.tabs.enumerated() {
                guard let session = try? KitePreviewDocumentSession(
                    path: savedTab.path,
                    preferredMode: savedTab.editing ? .edit : .preview,
                    savedState: savedTab,
                    core: core
                ) else {
                    continue
                }
                sessions.append(session)
                observe(session)
                if index == activeIndex {
                    restoredActiveID = session.id
                }
            }
        }
        selectedID = restoredActiveID ?? sessions.first?.id

        $selectedID
            .dropFirst()
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in self?.schedulePersistence() }
            .store(in: &cancellables)
    }

    var selectedSession: KitePreviewDocumentSession? {
        guard let selectedID else { return nil }
        return sessions.first { $0.id == selectedID }
    }

    func open(path: String, preferredMode: KitePreviewOpenMode = .preview) throws {
        let normalized = URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath().path
        if let existing = sessions.first(where: { $0.path == normalized }) {
            selectedID = existing.id
            if preferredMode == .edit {
                existing.preferEditing()
            }
            return
        }

        let session = try KitePreviewDocumentSession(
            path: normalized,
            preferredMode: preferredMode,
            core: core
        )
        sessions.append(session)
        observe(session)
        selectedID = session.id
    }

    func select(_ session: KitePreviewDocumentSession) {
        selectedID = session.id
    }

    func close(_ session: KitePreviewDocumentSession) {
        guard confirmClose(session) else { return }
        remove(session)
    }

    func requestCloseAll() -> Bool {
        let dirty = sessions.filter(\.isDirty)
        guard !dirty.isEmpty else { return true }

        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = dirty.count == 1 ? "有未保存的更改" : "有 \(dirty.count) 个未保存的文档"
        alert.informativeText = "关闭窗口前可以保存全部修改，或放弃这些修改。"
        alert.addButton(withTitle: "全部保存并关闭")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃更改")

        switch alert.runModal() {
        case .alertFirstButtonReturn:
            return saveAll()
        case .alertThirdButtonReturn:
            return true
        default:
            return false
        }
    }

    func saveSelected() -> Bool {
        guard let selectedSession else { return false }
        return save(selectedSession)
    }

    func showFindInSelected(replace: Bool) {
        guard let selectedSession else { return }
        if replace {
            selectedSession.showReplacePanel()
        } else {
            selectedSession.showFindPanel()
        }
    }

    private func saveAll() -> Bool {
        for session in sessions where session.isDirty {
            if !save(session) {
                return false
            }
        }
        return true
    }

    private func save(_ session: KitePreviewDocumentSession) -> Bool {
        if session.save() {
            return true
        }
        presentSaveFailure(session)
        return false
    }

    private func confirmClose(_ session: KitePreviewDocumentSession) -> Bool {
        guard session.isDirty else { return true }

        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "有未保存的更改"
        alert.informativeText = "关闭“\(session.displayName)”会丢失当前修改。"
        alert.addButton(withTitle: "保存并关闭")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃更改")

        switch alert.runModal() {
        case .alertFirstButtonReturn:
            return save(session)
        case .alertThirdButtonReturn:
            return true
        default:
            return false
        }
    }

    private func remove(_ session: KitePreviewDocumentSession) {
        let oldIndex = sessions.firstIndex { $0.id == session.id }
        tabObservers.removeValue(forKey: session.id)
        sessions.removeAll { $0.id == session.id }
        guard selectedID == session.id else {
            schedulePersistence()
            return
        }
        guard !sessions.isEmpty else {
            selectedID = nil
            return
        }
        let nextIndex = min(oldIndex ?? 0, sessions.count - 1)
        selectedID = sessions[nextIndex].id
    }

    func trackWindowBounds(_ frame: NSRect, maximized: Bool, schedule: Bool = true) {
        windowBounds = KitePreviewUIWindowBounds(
            x: frame.origin.x,
            y: frame.origin.y,
            width: frame.width,
            height: frame.height,
            maximized: maximized
        )
        if schedule {
            schedulePersistence()
        }
    }

    func persistWindowState(frame: NSRect? = nil, maximized: Bool? = nil) {
        if let frame, let maximized {
            trackWindowBounds(frame, maximized: maximized, schedule: false)
        }
        guard !sessions.isEmpty else {
            KitePreviewUIStateStore.clear()
            return
        }
        let activeTab = sessions.firstIndex { $0.id == selectedID } ?? 0
        let state = KitePreviewUIWindowState(
            bounds: windowBounds,
            activeTab: activeTab,
            tabs: sessions.map(\.persistentState)
        )
        KitePreviewUIStateStore.save(state)
    }

    private func observe(_ session: KitePreviewDocumentSession) {
        tabObservers[session.id] = session.$markdownMode
            .dropFirst()
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in self?.schedulePersistence() }
    }

    private func schedulePersistence() {
        guard !sessions.isEmpty else {
            persistenceTask?.cancel()
            KitePreviewUIStateStore.clear()
            return
        }
        persistenceTask?.cancel()
        persistenceTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(180))
            guard !Task.isCancelled else { return }
            self?.persistWindowState()
        }
    }

    private func presentSaveFailure(_ session: KitePreviewDocumentSession) {
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = "无法保存“\(session.displayName)”"
        alert.informativeText = session.message
        if session.hasExternalConflict {
            alert.addButton(withTitle: "重新载入")
            alert.addButton(withTitle: "取消")
            if alert.runModal() == .alertFirstButtonReturn {
                _ = session.reloadFromDisk()
            }
        } else {
            alert.addButton(withTitle: "好")
            alert.runModal()
        }
    }
}

@MainActor
private struct KitePreviewWindowView: View {
    @ObservedObject var workspace: KitePreviewWorkspaceModel

    var body: some View {
        ZStack {
            KiteGlassBackdrop()

            VStack(spacing: 8) {
                tabStrip

                if let session = workspace.selectedSession {
                    KitePreviewDocumentView(workspace: workspace, session: session)
                        .id(session.id)
                } else {
                    emptyState
                }
            }
            .padding(10)
        }
        .frame(minWidth: 760, minHeight: 540)
    }

    private var tabStrip: some View {
        HStack(spacing: 6) {
            ScrollView(.horizontal) {
                HStack(spacing: 5) {
                    ForEach(workspace.sessions) { session in
                        tab(session)
                    }
                }
                .padding(.vertical, 2)
            }
            .scrollIndicators(.hidden)

            Spacer(minLength: 0)
        }
        .padding(5)
        .kiteGlassGroup(cornerRadius: 13)
    }

    private func tab(_ session: KitePreviewDocumentSession) -> some View {
        HStack(spacing: 4) {
            Button {
                workspace.select(session)
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: session.systemImageName)
                        .font(.system(size: 10.5, weight: .semibold))
                    Text(session.displayName)
                        .font(.system(size: 11.5, weight: workspace.selectedID == session.id ? .semibold : .regular))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if session.isDirty {
                        Circle()
                            .fill(Color.accentColor)
                            .frame(width: 5, height: 5)
                    }
                }
                .padding(.leading, 9)
                .padding(.vertical, 6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Button {
                workspace.close(session)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 8.5, weight: .bold))
                    .frame(width: 18, height: 18)
                    .contentShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
            }
            .buttonStyle(.plain)
            .help("关闭 \(session.displayName)")
            .accessibilityLabel("关闭 \(session.displayName)")
        }
        .padding(.trailing, 4)
        .background {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(
                    workspace.selectedID == session.id
                        ? Color.primary.opacity(0.10)
                        : Color.primary.opacity(0.035)
                )
        }
        .overlay {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(
                    workspace.selectedID == session.id
                        ? Color.accentColor.opacity(0.24)
                        : Color.primary.opacity(0.05),
                    lineWidth: 0.6
                )
        }
        .help(session.path)
    }

    private var emptyState: some View {
        VStack(spacing: 10) {
            Image(systemName: "rectangle.stack.badge.plus")
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(.tertiary)
            Text("从文件列表或预览卡打开图片、文本、代码或 Markdown")
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .kiteGlass(.panel, cornerRadius: 16)
    }
}

@MainActor
private struct KitePreviewDocumentView: View {
    @ObservedObject var workspace: KitePreviewWorkspaceModel
    @ObservedObject var session: KitePreviewDocumentSession

    var body: some View {
        VStack(spacing: 0) {
            toolbar
            if session.hasExternalConflict {
                conflictBanner
            }
            Divider().opacity(0.5)
            content
            Divider().opacity(0.5)
            statusBar
        }
        .background(
            Color(nsColor: .controlBackgroundColor).opacity(0.20),
            in: RoundedRectangle(cornerRadius: 14, style: .continuous)
        )
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.06), lineWidth: 0.6)
        }
    }

    private var toolbar: some View {
        HStack(spacing: 5) {
            KiteToolbarIconButton(
                systemName: "square.and.arrow.down",
                title: session.isDirty ? "保存 ⌘S" : "没有未保存的更改",
                isEnabled: session.isDirty && session.canEdit
            ) {
                _ = workspace.saveSelected()
            }

            if session.canEdit {
                KiteToolbarIconButton(systemName: "arrow.uturn.backward", title: "撤销 ⌘Z") {
                    session.undo()
                }
                KiteToolbarIconButton(systemName: "arrow.uturn.forward", title: "重做 ⇧⌘Z") {
                    session.redo()
                }
                Divider().frame(height: 18)
                KiteToolbarIconButton(systemName: "magnifyingglass", title: "查找 ⌘F") {
                    session.showFindPanel()
                }
                KiteToolbarIconButton(systemName: "arrow.triangle.2.circlepath", title: "查找并替换 ⌥⌘F") {
                    session.showReplacePanel()
                }
            }

            if session.isMarkdown && session.canEdit {
                Divider().frame(height: 18)
                Picker("Markdown 显示模式", selection: $session.markdownMode) {
                    ForEach(KiteMarkdownDisplayMode.allCases) { mode in
                        Text(mode.title).tag(mode)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 190)
                .help("切换 Markdown 源码、预览或并排模式")
            }

            if session.isImage {
                Divider().frame(height: 18)
                imageZoomControls
            }

            Spacer(minLength: 8)

            Text(session.metadataLabel)
                .font(.system(size: 10.5))
                .foregroundStyle(.secondary)
                .lineLimit(1)

            Divider().frame(height: 18)

            KiteToolbarIconButton(
                systemName: "arrow.up.forward.app",
                title: "用系统应用打开"
            ) {
                NSWorkspace.shared.open(URL(fileURLWithPath: session.path))
            }

            KiteToolbarIconButton(systemName: "folder", title: "在 Finder 中显示") {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: session.path)])
            }
        }
        .padding(.horizontal, 10)
        .frame(height: 44)
    }

    private var imageZoomControls: some View {
        HStack(spacing: 2) {
            KiteToolbarIconButton(systemName: "minus.magnifyingglass", title: "缩小") {
                session.imageZoom = max(0.25, session.imageZoom / 1.25)
            }
            Button {
                session.imageZoom = 1
            } label: {
                Text("\(Int((session.imageZoom * 100).rounded()))%")
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .monospacedDigit()
                    .frame(minWidth: 42)
            }
            .buttonStyle(.plain)
            .help("恢复适合窗口")
            KiteToolbarIconButton(systemName: "plus.magnifyingglass", title: "放大") {
                session.imageZoom = min(8, session.imageZoom * 1.25)
            }
        }
    }

    private var conflictBanner: some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            Text("文件已在 Kite 外被修改。保存已被 Core 拒绝。")
                .font(.system(size: 11.5, weight: .medium))
            Spacer()
            Button("重新载入磁盘版本") {
                _ = session.reloadFromDisk()
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Color.orange.opacity(0.10))
    }

    @ViewBuilder
    private var content: some View {
        switch session.preview.kind {
        case .image:
            KiteImageDocumentPreview(session: session)
        case .video:
            unsupportedContent
        case .text, .code:
            KiteCodeEditorSurface(model: session)
        case .markdown:
            markdownContent
        case .unsupported:
            unsupportedContent
        }
    }

    @ViewBuilder
    private var markdownContent: some View {
        switch session.markdownMode {
        case .source:
            KiteCodeEditorSurface(model: session)
        case .preview:
            KiteMarkdownDocumentPreview(source: session.text)
                .accessibilityLabel("Markdown 预览")
        case .split:
            HSplitView {
                KiteCodeEditorSurface(model: session)
                    .frame(minWidth: 300)
                KiteMarkdownDocumentPreview(source: session.text)
                    .frame(minWidth: 300)
                    .accessibilityLabel("Markdown 并排预览")
            }
        }
    }

    private var unsupportedContent: some View {
        VStack(spacing: 14) {
            KiteQuickLookPreview(url: URL(fileURLWithPath: session.path))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            if let reason = session.preview.readOnlyReason {
                Text(reason)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .padding(.horizontal, 20)
            }
            Button("用系统应用打开") {
                NSWorkspace.shared.open(URL(fileURLWithPath: session.path))
            }
            .buttonStyle(.borderedProminent)
            .padding(.bottom, 18)
        }
    }

    private var statusBar: some View {
        HStack(spacing: 12) {
            Text(session.isDirty ? "● 未保存" : "已保存")
                .foregroundStyle(session.isDirty ? Color.accentColor : Color.secondary)
            if session.document != nil {
                Text("第 \(session.line) 行，第 \(session.column) 列")
                Text("\(session.lineCount) 行")
            }
            if let width = session.preview.imageWidth, let height = session.preview.imageHeight {
                Text("\(width) × \(height) px")
            }
            if session.isTruncated {
                Text("只读：内容已截断")
                    .foregroundStyle(.orange)
            }
            Spacer()
            if !session.message.isEmpty {
                Text(session.message)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .font(.system(size: 10.5))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 12)
        .frame(height: 29)
    }
}

@MainActor
private struct KiteCodeEditorSurface: NSViewRepresentable {
    @ObservedObject var model: KitePreviewDocumentSession

    func makeCoordinator() -> Coordinator {
        Coordinator(model: model)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.scrollerStyle = .overlay

        let textView = NSTextView(frame: .zero)
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.usesFindBar = true
        textView.isIncrementalSearchingEnabled = true
        textView.isContinuousSpellCheckingEnabled = false
        textView.isGrammarCheckingEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.smartInsertDeleteEnabled = false
        textView.drawsBackground = false
        textView.textColor = .labelColor
        textView.insertionPointColor = .controlAccentColor
        textView.font = .monospacedSystemFont(ofSize: 13.5, weight: .regular)
        textView.textContainerInset = NSSize(width: 14, height: 14)
        textView.minSize = NSSize(width: 0, height: 0)
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = true
        textView.autoresizingMask = [.width]
        textView.textContainer?.containerSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude,
            height: CGFloat.greatestFiniteMagnitude
        )
        textView.textContainer?.widthTracksTextView = false
        textView.textContainer?.lineFragmentPadding = 8
        textView.string = model.text
        textView.isEditable = model.canEdit
        textView.delegate = context.coordinator

        scrollView.documentView = textView
        scrollView.verticalRulerView = KiteLineNumberRulerView(textView: textView)
        scrollView.hasVerticalRuler = model.preview.capabilities.lineNumbers
        scrollView.rulersVisible = model.preview.capabilities.lineNumbers

        model.attach(textView)
        DispatchQueue.main.async {
            textView.window?.makeFirstResponder(textView)
            textView.setSelectedRange(NSRange(location: 0, length: 0))
            textView.scrollRangeToVisible(NSRange(location: 0, length: 0))
        }
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? NSTextView else { return }
        textView.isEditable = model.canEdit
        if !model.isDirty, textView.string != model.text {
            textView.string = model.text
            textView.setSelectedRange(NSRange(location: 0, length: 0))
        }
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        private let model: KitePreviewDocumentSession

        init(model: KitePreviewDocumentSession) {
            self.model = model
        }

        func textDidChange(_ notification: Notification) {
            model.markChanged()
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            model.updateCursor()
        }
    }
}

@MainActor
private struct KiteMarkdownDocumentPreview: NSViewRepresentable {
    let source: String

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = context.coordinator
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.update(source, in: view)
    }

    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.pending?.cancel()
        view.stopLoading()
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        private var source: String?
        var pending: Task<Void, Never>?

        func update(_ source: String, in view: WKWebView) {
            guard source != self.source else { return }
            let firstRender = self.source == nil
            self.source = source
            pending?.cancel()
            pending = Task { @MainActor [weak view] in
                if !firstRender {
                    try? await Task.sleep(for: .milliseconds(150))
                }
                guard !Task.isCancelled else { return }
                let html = await Task.detached(priority: .userInitiated) {
                    renderLiveMarkdown(source: source)
                }.value
                guard !Task.isCancelled else { return }
                view?.loadHTMLString(Self.page(html), baseURL: nil)
            }
        }

        func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction
        ) async -> WKNavigationActionPolicy {
            if navigationAction.navigationType == .linkActivated,
               let url = navigationAction.request.url,
               url.scheme == "https" || url.scheme == "http" {
                NSWorkspace.shared.open(url)
            }
            return navigationAction.request.url?.absoluteString == "about:blank" ? .allow : .cancel
        }

        private static func page(_ content: String) -> String {
            """
            <!doctype html><html lang="zh-CN"><head><meta charset="utf-8">
            <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'">
            <meta name="color-scheme" content="light dark">
            <style>
            body { font: 14px/1.55 -apple-system, sans-serif; margin: 24px; overflow-wrap: anywhere; }
            pre { overflow: auto; padding: 12px; }
            pre, th { background: light-dark(#f3f3f5, #252527); }
            table { border-collapse: collapse; }
            td, th { border: 1px solid GrayText; padding: 4px 8px; }
            blockquote { margin-left: 0; padding-left: 12px; border-left: 2px solid GrayText; }
            img { max-width: 100%; }
            </style></head><body>\(content)</body></html>
            """
        }
    }
}

@MainActor
private struct KiteImageDocumentPreview: View {
    @ObservedObject var session: KitePreviewDocumentSession
    @State private var image: NSImage?
    @State private var loadError: String?

    var body: some View {
        GeometryReader { proxy in
            ZStack {
                Color(nsColor: .textBackgroundColor).opacity(0.20)

                if let image {
                    ScrollView([.horizontal, .vertical]) {
                        let fitted = fittedSize(image.size, in: proxy.size)
                        SwiftUI.Image(nsImage: image)
                            .resizable()
                            .interpolation(.high)
                            .frame(
                                width: max(1, fitted.width * session.imageZoom),
                                height: max(1, fitted.height * session.imageZoom)
                            )
                            .padding(24)
                            .frame(
                                minWidth: proxy.size.width,
                                minHeight: proxy.size.height,
                                alignment: .center
                            )
                            .onTapGesture(count: 2) {
                                session.imageZoom = 1
                            }
                    }
                } else if let loadError {
                    VStack(spacing: 10) {
                        Image(systemName: "exclamationmark.triangle")
                            .font(.system(size: 24))
                            .foregroundStyle(.orange)
                        Text(loadError)
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    }
                    .padding(20)
                } else {
                    ProgressView()
                }
            }
            .task(id: session.path) {
                if let loaded = NSImage(contentsOfFile: session.path) {
                    image = loaded
                    loadError = nil
                } else {
                    image = nil
                    loadError = "无法读取图片预览"
                }
            }
        }
    }

    private func fittedSize(_ imageSize: NSSize, in available: CGSize) -> NSSize {
        guard imageSize.width > 0, imageSize.height > 0 else { return .zero }
        let width = max(available.width - 48, 80)
        let height = max(available.height - 48, 80)
        let scale = min(width / imageSize.width, height / imageSize.height)
        return NSSize(width: imageSize.width * scale, height: imageSize.height * scale)
    }
}

@MainActor
private final class KiteLineNumberRulerView: NSRulerView {
    private weak var textView: NSTextView?

    init(textView: NSTextView) {
        self.textView = textView
        super.init(scrollView: textView.enclosingScrollView, orientation: .verticalRuler)
        clientView = textView
        ruleThickness = 48
    }

    required init(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    override func drawHashMarksAndLabels(in rect: NSRect) {
        NSColor.textBackgroundColor.withAlphaComponent(0.14).setFill()
        NSBezierPath(rect: rect).fill()

        guard let textView,
              let layoutManager = textView.layoutManager,
              let textContainer = textView.textContainer,
              let scrollView else {
            return
        }

        let visibleRect = scrollView.contentView.bounds
        let glyphRange = layoutManager.glyphRange(forBoundingRect: visibleRect, in: textContainer)
        let characterRange = layoutManager.characterRange(forGlyphRange: glyphRange, actualGlyphRange: nil)
        let value = textView.string as NSString
        let font = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .regular)
        let attributes: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: NSColor.secondaryLabelColor
        ]

        var lineNumber = 1
        var index = 0
        while index < min(characterRange.location, value.length) {
            if value.character(at: index) == 10 {
                lineNumber += 1
            }
            index += 1
        }

        if glyphRange.length == 0 {
            drawLineNumber(1, atY: textView.textContainerOrigin.y, attributes: attributes)
            return
        }

        var glyphIndex = glyphRange.location
        while glyphIndex < NSMaxRange(glyphRange) {
            var lineGlyphRange = NSRange()
            let lineRect = layoutManager.lineFragmentRect(forGlyphAt: glyphIndex, effectiveRange: &lineGlyphRange)
            let rectInTextView = lineRect.offsetBy(dx: 0, dy: textView.textContainerOrigin.y)
            let rectInRuler = textView.convert(rectInTextView, to: self)
            drawLineNumber(lineNumber, atY: rectInRuler.minY, attributes: attributes)
            lineNumber += 1
            glyphIndex = NSMaxRange(lineGlyphRange)
        }
    }

    private func drawLineNumber(
        _ lineNumber: Int,
        atY y: CGFloat,
        attributes: [NSAttributedString.Key: Any]
    ) {
        let value = "\(lineNumber)" as NSString
        let size = value.size(withAttributes: attributes)
        value.draw(
            at: NSPoint(x: ruleThickness - size.width - 9, y: y + 1),
            withAttributes: attributes
        )
    }
}

@MainActor
final class KitePreviewWindowController: NSWindowController, NSWindowDelegate {
    private static var shared: KitePreviewWindowController?
    private let workspace: KitePreviewWorkspaceModel
    private var cancellables: Set<AnyCancellable> = []
    private var shouldRestoreMaximized = false

    private init() {
        let workspace = KitePreviewWorkspaceModel()
        self.workspace = workspace

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1040, height: 760),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Kite 预览"
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.minSize = NSSize(width: 760, height: 540)
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(
            rootView: KitePreviewWindowView(workspace: workspace)
        )

        super.init(window: window)
        window.delegate = self

        if let restored = workspace.restoredWindowState {
            window.setFrame(
                NSRect(
                    x: CGFloat(restored.bounds.x),
                    y: CGFloat(restored.bounds.y),
                    width: CGFloat(restored.bounds.width),
                    height: CGFloat(restored.bounds.height)
                ),
                display: false
            )
            shouldRestoreMaximized = restored.bounds.maximized
        }
        workspace.trackWindowBounds(window.frame, maximized: shouldRestoreMaximized, schedule: false)

        workspace.$selectedID
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in self?.updateWindowIdentity() }
            .store(in: &cancellables)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func open(path: String, mode: KitePreviewOpenMode = .preview) throws {
        let controller: KitePreviewWindowController
        let shouldCenter: Bool
        if let shared {
            controller = shared
            shouldCenter = false
        } else {
            controller = KitePreviewWindowController()
            shouldCenter = controller.workspace.restoredWindowState == nil
        }

        try controller.workspace.open(path: path, preferredMode: mode)
        shared = controller
        controller.showWindow(nil)
        if shouldCenter {
            controller.window?.center()
        } else if controller.shouldRestoreMaximized {
            controller.window?.zoom(nil)
            controller.shouldRestoreMaximized = false
        }
        if let window = controller.window {
            controller.workspace.trackWindowBounds(window.frame, maximized: window.isZoomed)
        }
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    static func saveKeyWindow() {
        guard let controller = keyWindowController else { return }
        _ = controller.workspace.saveSelected()
    }

    static func showFindInKeyWindow(replace: Bool) {
        keyWindowController?.workspace.showFindInSelected(replace: replace)
    }

    static var isKeyWindowPreview: Bool {
        keyWindowController != nil
    }

    static var hasUnsavedChanges: Bool {
        shared?.workspace.hasUnsavedChanges ?? false
    }

    static func prepareForTermination() -> Bool {
        guard let shared else { return true }
        guard shared.workspace.requestCloseAll() else { return false }
        if let window = shared.window {
            shared.workspace.persistWindowState(
                frame: window.frame,
                maximized: window.isZoomed
            )
        }
        return true
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard workspace.requestCloseAll() else { return false }
        workspace.persistWindowState(frame: sender.frame, maximized: sender.isZoomed)
        return true
    }

    func windowDidMove(_ notification: Notification) {
        guard let window else { return }
        workspace.trackWindowBounds(window.frame, maximized: window.isZoomed)
    }

    func windowDidResize(_ notification: Notification) {
        guard let window else { return }
        workspace.trackWindowBounds(window.frame, maximized: window.isZoomed)
    }

    func windowWillClose(_ notification: Notification) {
        if Self.shared === self {
            Self.shared = nil
        }
    }

    private static var keyWindowController: KitePreviewWindowController? {
        guard let controller = NSApp.keyWindow?.windowController as? KitePreviewWindowController else {
            return nil
        }
        return controller
    }

    private func updateWindowIdentity() {
        guard let window else { return }
        if let session = workspace.selectedSession {
            window.title = "Kite 预览 — \(session.displayName)"
            window.representedURL = URL(fileURLWithPath: session.path)
        } else {
            window.title = "Kite 预览"
            window.representedURL = nil
        }
    }
}
