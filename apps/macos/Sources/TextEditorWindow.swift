import AppKit
import Combine
import SwiftUI
import UniformTypeIdentifiers
import WebKit

@MainActor
final class TextEditorDocumentModel: ObservableObject {
    private let capability: KiteCapabilityClient
    private var session: KiteDocumentSession
    private var sessionOpen = true
    private var statusTask: Task<Void, Never>?
    private(set) var document: TextDocumentDto
    weak var textView: NSTextView?

    @Published private(set) var isDirty = false
    @Published private(set) var message = ""
    @Published private(set) var externalChange: KiteDocumentExternalChangeState?
    @Published private(set) var saveFailure: String?
    @Published private(set) var isReadOnly = false
    @Published private(set) var line = 1
    @Published private(set) var column = 1
    @Published private(set) var lineCount = 1
    @Published private(set) var markdownSource = ""

    init(
        path: String,
        capability: KiteCapabilityClient,
        providerHint: String? = nil
    ) throws {
        self.capability = capability
        let outcome = try capability.openDocument(
            path: path,
            mode: "edit",
            providerHint: providerHint,
            includeContent: true
        )
        switch outcome {
        case .opened(let opened):
            self.session = opened
        case .externalRequired:
            throw KiteCapabilityClientError.operationFailed("该文件没有可编辑的文档 Provider。")
        }
        let descriptor = session.descriptor
        let content = session.content
        self.document = TextDocumentDto(
            path: descriptor.path ?? path,
            text: content?.text ?? "",
            language: descriptor.language,
            lineEnding: content?.lineEnding ?? "lf",
            hasBom: content?.hasBOM ?? false,
            contentSha256: session.state.workingCopySHA256 ?? session.state.baselineLogicalSHA256,
            byteLen: content?.byteLen ?? 0
        )
        markdownSource = descriptor.contentClass == "markdown" ? document.text : ""
        apply(session)
    }

    deinit {
        statusTask?.cancel()
    }

    var documentID: String { session.descriptor.documentID }
    var revision: String { session.state.revision }
    var isMarkdown: Bool { session.descriptor.contentClass == "markdown" }
    var fileName: String { session.descriptor.displayName }
    var canSaveAs: Bool { session.descriptor.canSaveAs }

    var languageLabel: String {
        switch document.language {
        case "rust": return "Rust"
        case "javascript": return "JavaScript"
        case "typescript": return "TypeScript"
        case "tsx": return "TSX"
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
        let ending = document.lineEnding == "crlf" ? "CRLF" : "LF"
        let bom = document.hasBom ? " · BOM" : ""
        return "\(languageLabel) · UTF-8\(bom) · \(ending)"
    }

    func attach(_ textView: NSTextView) {
        self.textView = textView
        textView.isEditable = !isReadOnly
        textView.isSelectable = true
        updateStatistics()
    }

    func markChanged() {
        guard let textView else { return }
        let text = textView.string
        document = projectedDocument(text: text, session: session)
        isDirty = capability.logicalContentSHA256(text) != session.state.baselineLogicalSHA256
        message = isDirty ? "未保存" : "已保存"
        if isMarkdown {
            markdownSource = text
        }
        updateStatistics()
        textView.enclosingScrollView?.verticalRulerView?.needsDisplay = true
        scheduleStatusUpdate(text: text)
    }

    func updateCursor() {
        updateStatistics()
    }

    func save() -> Bool {
        statusTask?.cancel()
        guard !isReadOnly else {
            message = "文件是只读的，请使用另存为。"
            saveFailure = nil
            return false
        }
        guard let textView else {
            saveFailure = "编辑器尚未连接，无法保存。"
            message = saveFailure ?? "保存失败"
            return false
        }
        do {
            let saved = try capability.saveDocument(session, text: textView.string)
            apply(saved)
            message = "已保存"
            saveFailure = nil
            return true
        } catch {
            let failure = error.localizedDescription
            isDirty = true
            saveFailure = failure
            message = "保存失败：\(failure)"
            checkForExternalModification()
            return false
        }
    }

    @discardableResult
    func saveAs(to destination: URL) -> Bool {
        statusTask?.cancel()
        guard let textView else {
            saveFailure = "编辑器尚未连接，无法另存为。"
            message = saveFailure ?? "另存为失败"
            return false
        }
        let destinationURL = destination.standardizedFileURL.resolvingSymlinksInPath()
        let currentURL = URL(fileURLWithPath: document.path).standardizedFileURL.resolvingSymlinksInPath()
        if destinationURL.path == currentURL.path {
            return save()
        }
        var overwriteConfirmed = false
        if FileManager.default.fileExists(atPath: destinationURL.path) {
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = "目标文件已存在"
            alert.informativeText = "确认覆盖以下文件？\n\(destinationURL.path)"
            alert.addButton(withTitle: "覆盖")
            alert.addButton(withTitle: "取消")
            guard alert.runModal() == .alertFirstButtonReturn else { return false }
            overwriteConfirmed = true
        }
        do {
            let saved = try capability.saveDocumentAs(
                session,
                text: textView.string,
                destinationPath: destinationURL.path,
                overwriteConfirmed: overwriteConfirmed
            )
            apply(saved)
            message = "已另存为"
            saveFailure = nil
            textView.isEditable = !isReadOnly
            return true
        } catch {
            let failure = error.localizedDescription
            isDirty = true
            saveFailure = failure
            message = "另存为失败：\(failure)"
            return false
        }
    }

    func chooseSaveAs() -> Bool {
        let panel = NSSavePanel()
        panel.title = "另存为"
        panel.prompt = "存储"
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = fileName
        if let type = UTType(filenameExtension: URL(fileURLWithPath: document.path).pathExtension) {
            panel.allowedContentTypes = [type]
        }
        guard panel.runModal() == .OK, let destination = panel.url else { return false }
        return saveAs(to: destination)
    }

    func checkForExternalModification() {
        do {
            let current = try capability.documentStatus(
                documentID: session.descriptor.documentID,
                workingCopySHA256: workingCopySHA256
            )
            apply(current)
        } catch {
            message = "外部修改检查失败：\(error.localizedDescription)"
        }
    }

    func keepCurrentContent() {
        do {
            let kept = try capability.recoverDocument(
                session,
                action: "keep_working_copy",
                includeContent: false,
                confirmed: true
            )
            apply(kept)
            message = "已保留当前内容；保存会使用明确的外部覆盖确认。"
        } catch {
            message = "无法保留当前内容：\(error.localizedDescription)"
        }
    }

    @discardableResult
    func reloadFromDisk() -> Bool {
        guard let textView else {
            saveFailure = "编辑器尚未连接，无法重新载入。"
            message = saveFailure ?? "重新载入失败"
            return false
        }
        do {
            let reloaded = try capability.recoverDocument(
                session,
                action: "reload_from_disk",
                includeContent: true,
                confirmed: true
            )
            guard let content = reloaded.content else {
                throw KiteCapabilityClientError.invalidResponse("重新载入未返回文档内容。")
            }
            textView.string = content.text
            textView.undoManager?.removeAllActions()
            apply(reloaded)
            saveFailure = nil
            markdownSource = isMarkdown ? content.text : ""
            updateStatistics()
            textView.enclosingScrollView?.verticalRulerView?.needsDisplay = true
            message = "已从磁盘重新载入"
            textView.isEditable = !isReadOnly
            return true
        } catch {
            let failure = error.localizedDescription
            saveFailure = failure
            message = "重新载入失败：\(failure)"
            return false
        }
    }

    @discardableResult
    func chooseRebindPath() -> Bool {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.prompt = "重新绑定"
        guard panel.runModal() == .OK, let path = panel.url?.path else { return false }
        do {
            let rebound = try capability.recoverDocument(
                session,
                action: "rebind_path",
                path: path,
                includeContent: true,
                confirmed: true
            )
            apply(rebound)
            if let text = rebound.content?.text, let textView {
                textView.string = text
                textView.undoManager?.removeAllActions()
            }
            message = "已重新绑定文档路径"
            return true
        } catch {
            saveFailure = error.localizedDescription
            message = "重新绑定失败：\(error.localizedDescription)"
            return false
        }
    }

    func clearSaveFailure() {
        saveFailure = nil
    }

    func close(discardDirty: Bool) -> Bool {
        guard sessionOpen else { return true }
        do {
            if discardDirty {
                let current = try capability.documentStatus(
                    documentID: session.descriptor.documentID,
                    workingCopySHA256: workingCopySHA256
                )
                session = current
            }
            try capability.closeDocument(session, discardDirty: discardDirty)
            sessionOpen = false
            return true
        } catch {
            saveFailure = error.localizedDescription
            message = "关闭文档失败：\(error.localizedDescription)"
            return false
        }
    }

    func undo() {
        textView?.undoManager?.undo()
    }

    func redo() {
        textView?.undoManager?.redo()
    }

    func showFindPanel() {
        showTextFinderAction(.showFindInterface)
    }

    func showReplacePanel() {
        showTextFinderAction(.showReplaceInterface)
    }

    private var workingCopySHA256: String {
        if let textView {
            return capability.logicalContentSHA256(textView.string)
        }
        return session.state.workingCopySHA256 ?? session.state.baselineLogicalSHA256
    }

    private func scheduleStatusUpdate(text: String) {
        statusTask?.cancel()
        let capability = self.capability
        let documentID = session.descriptor.documentID
        let hash = capability.logicalContentSHA256(text)
        statusTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(150))
            guard !Task.isCancelled else { return }
            do {
                let current = try await Task.detached(priority: .utility) {
                    try capability.documentStatus(
                        documentID: documentID,
                        workingCopySHA256: hash
                    )
                }.value
                guard let self, !Task.isCancelled else { return }
                self.apply(current)
            } catch {
                guard let self, !Task.isCancelled else { return }
                self.message = "文档状态刷新失败：\(error.localizedDescription)"
            }
        }
    }

    private func apply(_ session: KiteDocumentSession) {
        self.session = session
        let text = session.content?.text ?? document.text
        self.document = projectedDocument(text: text, session: session)
        self.isDirty = session.state.dirty
        self.isReadOnly = session.state.readOnly
        self.saveFailure = session.state.saveFailed ? (self.message.isEmpty ? "保存失败" : self.message) : nil
        if session.state.externalChanged {
            let observation: KiteDocumentDiskObservation = session.state.externalChangeKind == "missing"
                ? .missing
                : .modified(sha256: session.state.changeToken)
            self.externalChange = KiteDocumentExternalChangeState(
                observation: observation,
                hasUnsavedChanges: session.state.dirty,
                acknowledgedSHA256: session.state.externalChangeAcknowledged ? session.state.changeToken : nil,
                recoveryOptionNames: session.state.recoveryOptions
            )
        } else {
            self.externalChange = nil
        }
        if isMarkdown {
            markdownSource = text
        }
        textView?.isEditable = !isReadOnly
    }

    private func projectedDocument(text: String, session: KiteDocumentSession) -> TextDocumentDto {
        TextDocumentDto(
            path: session.descriptor.path ?? document.path,
            text: text,
            language: session.descriptor.language,
            lineEnding: session.content?.lineEnding ?? document.lineEnding,
            hasBom: session.content?.hasBOM ?? document.hasBom,
            contentSha256: session.state.workingCopySHA256 ?? session.state.baselineLogicalSHA256,
            byteLen: UInt64(text.utf8.count)
        )
    }

    private func showTextFinderAction(_ action: NSTextFinder.Action) {
        guard let textView else { return }
        let sender = NSMenuItem()
        sender.tag = action.rawValue
        textView.performTextFinderAction(sender)
    }

    private func updateStatistics() {
        guard let textView else { return }
        let value = textView.string as NSString
        let cursor = min(textView.selectedRange().location, value.length)
        let beforeCursor = value.substring(to: cursor)
        let currentLine = beforeCursor.reduce(into: 1) { count, character in
            if character == "\n" { count += 1 }
        }
        let currentColumn = beforeCursor
            .split(separator: "\n", omittingEmptySubsequences: false)
            .last?
            .count ?? 0
        line = currentLine
        column = currentColumn + 1
        lineCount = textView.string.reduce(into: 1) { count, character in
            if character == "\n" { count += 1 }
        }
    }
}

@MainActor
struct KiteTextEditorSurface: NSViewRepresentable {
    @ObservedObject var model: TextEditorDocumentModel
    let embedsInWorkbench: Bool

    init(model: TextEditorDocumentModel, embedsInWorkbench: Bool = false) {
        self.model = model
        self.embedsInWorkbench = embedsInWorkbench
    }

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
        textView.string = model.document.text
        textView.delegate = context.coordinator

        scrollView.documentView = textView
        scrollView.verticalRulerView = LineNumberRulerView(textView: textView)
        scrollView.hasVerticalRuler = true
        scrollView.rulersVisible = true

        model.attach(textView)
        DispatchQueue.main.async {
            textView.window?.makeFirstResponder(textView)
            textView.setSelectedRange(NSRange(location: 0, length: 0))
            textView.scrollRangeToVisible(NSRange(location: 0, length: 0))
        }
        return scrollView
    }

    func updateNSView(_ nsView: NSScrollView, context: Context) {}

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        private let model: TextEditorDocumentModel

        init(model: TextEditorDocumentModel) {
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
struct TextEditorWindowView: View {
    @ObservedObject var model: TextEditorDocumentModel
    let embedsInWorkbench: Bool
    let saveAsHandler: (() -> Void)?
    @State private var showMarkdownPreview = true
    @State private var confirmReload = false

    init(
        model: TextEditorDocumentModel,
        embedsInWorkbench: Bool = false,
        saveAsHandler: (() -> Void)? = nil
    ) {
        self.model = model
        self.embedsInWorkbench = embedsInWorkbench
        self.saveAsHandler = saveAsHandler
    }

    var body: some View {
        ZStack {
            KiteGlassBackdrop()

            VStack(spacing: 0) {
                toolbar
                if let externalChange = model.externalChange {
                    externalChangeBanner(externalChange)
                }
                if model.isReadOnly {
                    readOnlyBanner
                }
                if let saveFailure = model.saveFailure {
                    saveFailureBanner(saveFailure)
                }
                HStack(spacing: 0) {
                    VStack(spacing: 0) {
                        if model.isMarkdown && showMarkdownPreview {
                            paneHeading("Markdown 源码")
                        }
                        KiteTextEditorSurface(model: model, embedsInWorkbench: embedsInWorkbench)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)

                    if model.isMarkdown && showMarkdownPreview {
                        Divider()
                        VStack(spacing: 0) {
                            paneHeading("实时预览")
                            LiveMarkdownPreview(source: model.markdownSource)
                                .accessibilityLabel("Markdown 实时预览")
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
                statusBar
            }
            .padding(10)
        }
        .frame(minWidth: embedsInWorkbench ? 0 : 720, minHeight: embedsInWorkbench ? 0 : 520)
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 1_250_000_000)
                guard !Task.isCancelled else { break }
                model.checkForExternalModification()
            }
        }
        .alert("重新载入文档？", isPresented: $confirmReload) {
            Button("取消", role: .cancel) {}
            Button("放弃当前内容并重新载入", role: .destructive) {
                _ = model.reloadFromDisk()
            }
        } message: {
            Text("磁盘上的文件已经更改。重新载入会丢弃当前未保存的编辑内容。")
        }
    }

    private func paneHeading(_ title: String) -> some View {
        Text(title)
            .font(.caption)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
    }

    private var toolbar: some View {
        HStack(spacing: 8) {
            Button {
                _ = model.save()
            } label: {
                Label("保存", systemImage: "square.and.arrow.down")
            }
            .disabled(!model.isDirty || model.isReadOnly)
            .help(model.isReadOnly ? "只读文件，请另存为" : "保存 ⌘S")

            Button {
                model.undo()
            } label: {
                Image(systemName: "arrow.uturn.backward")
            }
            .disabled(model.isReadOnly)
            .help("撤销 ⌘Z")

            Button {
                model.redo()
            } label: {
                Image(systemName: "arrow.uturn.forward")
            }
            .disabled(model.isReadOnly)
            .help("重做 ⇧⌘Z")

            Divider()
                .frame(height: 18)

            Button {
                model.showFindPanel()
            } label: {
                Label("查找", systemImage: "magnifyingglass")
            }
            .help("查找 ⌘F")

            Button {
                model.showReplacePanel()
            } label: {
                Label("替换", systemImage: "arrow.triangle.2.circlepath")
            }
            .disabled(model.isReadOnly)
            .help("查找并替换 ⌥⌘F")

            if model.isMarkdown {
                Toggle("实时预览", isOn: $showMarkdownPreview)
                    .toggleStyle(.button)
            }

            Spacer()

            Text(model.metadataLabel)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .buttonStyle(.borderless)
        .padding(.horizontal, 12)
        .frame(height: 38)
        .kiteGlassGroup(cornerRadius: 12)
    }

    private func externalChangeBanner(_ state: KiteDocumentExternalChangeState) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            VStack(alignment: .leading, spacing: 2) {
                Text(externalChangeTitle(state))
                    .font(.caption.weight(.semibold))
                Text(externalChangeDetail(state))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            ForEach(state.recoveryActions, id: \.rawValue) { action in
                if action == .reload {
                    Button(action.title) {
                        performRecoveryAction(action, state: state)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                } else {
                    Button(action.title) {
                        performRecoveryAction(action, state: state)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Color.orange.opacity(0.13))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("外部修改提示")
    }

    private func saveFailureBanner(_ failure: String) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "xmark.octagon.fill")
                .foregroundStyle(.red)
            Text("保存失败：\(failure)")
                .font(.caption)
                .lineLimit(2)
            Spacer()
            Button("另存为…") { requestSaveAs() }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            Button {
                model.clearSaveFailure()
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(.plain)
            .accessibilityLabel("关闭保存失败提示")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Color.red.opacity(0.12))
    }

    private var readOnlyBanner: some View {
        HStack(spacing: 8) {
            Image(systemName: "lock.fill")
                .foregroundStyle(.orange)
            VStack(alignment: .leading, spacing: 1) {
                Text("只读文件")
                    .font(.caption.weight(.semibold))
                Text("当前文件不可写；请在副本中编辑。")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("另存为…") { requestSaveAs() }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Color.orange.opacity(0.10))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("workbench.document.read-only")
        .accessibilityLabel("Read-only document. Save As to edit a copy.")
    }

    private func externalChangeTitle(_ state: KiteDocumentExternalChangeState) -> String {
        if case .missing = state.observation {
            return "磁盘文件已不存在"
        }
        if state.isAcknowledged {
            return "正在保留当前编辑内容"
        }
        return state.hasUnsavedChanges ? "外部修改与未保存内容冲突" : "文件已在 Kite 外被修改"
    }

    private func externalChangeDetail(_ state: KiteDocumentExternalChangeState) -> String {
        switch state.observation {
        case .unchanged:
            return ""
        case .missing:
            return state.hasUnsavedChanges
                ? "重新载入不可用。当前内容仍保留，请另存为。"
                : "可选择新路径另存为。"
        case .modified:
            if state.isAcknowledged {
                return "写入仍会被拒绝；请重新载入或另存为。"
            }
            return state.hasUnsavedChanges
                ? "重新载入会丢弃当前编辑；保留当前内容后仍须另存为。"
                : "重新载入以显示磁盘上的最新内容。"
        }
    }

    private func performRecoveryAction(
        _ action: KiteDocumentRecoveryAction,
        state: KiteDocumentExternalChangeState
    ) {
        switch KiteDocumentExternalChangePolicy.decision(
            for: action,
            observation: state.observation,
            hasUnsavedChanges: state.hasUnsavedChanges,
            acknowledgedSHA256: state.acknowledgedSHA256
        ) {
        case .reloadFromDisk:
            if state.hasUnsavedChanges {
                confirmReload = true
            } else {
                _ = model.reloadFromDisk()
            }
        case .keepCurrentContent:
            model.keepCurrentContent()
        case .chooseSaveAs:
            requestSaveAs()
        case .rebindPath:
            _ = model.chooseRebindPath()
        case .unavailable:
            break
        }
    }

    private func requestSaveAs() {
        if let saveAsHandler {
            saveAsHandler()
        } else {
            _ = model.chooseSaveAs()
        }
    }

    private var statusBar: some View {
        HStack(spacing: 12) {
            Text(model.isDirty ? "● 未保存" : "已保存")
                .foregroundStyle(model.saveFailure == nil ? Color.secondary : Color.red)
            if model.isReadOnly {
                Text("只读")
                    .foregroundStyle(Color.orange)
            }
            Text("第 \(model.line) 行，第 \(model.column) 列")
            Text("\(model.lineCount) 行")
            Spacer()
            if !model.message.isEmpty {
                Text(model.message)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 12)
        .frame(height: 28)
        .kiteGlassGroup(cornerRadius: 10)
    }
}

@MainActor
private struct LiveMarkdownPreview: NSViewRepresentable {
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
            </style></head><body>\(content)</body></html>
            """
        }
    }
}

@MainActor
private final class LineNumberRulerView: NSRulerView {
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
        let glyphRange = layoutManager.glyphRange(
            forBoundingRect: visibleRect,
            in: textContainer
        )
        let characterRange = layoutManager.characterRange(
            forGlyphRange: glyphRange,
            actualGlyphRange: nil
        )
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
            let lineRect = layoutManager.lineFragmentRect(
                forGlyphAt: glyphIndex,
                effectiveRange: &lineGlyphRange
            )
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
final class TextEditorWindowController: NSWindowController, NSWindowDelegate {
    private static var controllers: [String: TextEditorWindowController] = [:]
    private let documentModel: TextEditorDocumentModel
    private let path: String

    init(path: String, capability: KiteCapabilityClient) throws {
        self.path = URL(fileURLWithPath: path).standardizedFileURL.path
        self.documentModel = try TextEditorDocumentModel(path: path, capability: capability)

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 980, height: 720),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = documentModel.fileName
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.minSize = NSSize(width: 720, height: 520)
        window.contentViewController = NSHostingController(
            rootView: TextEditorWindowView(model: documentModel)
        )
        super.init(window: window)
        window.delegate = self
        updateTitle()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func open(path: String, capability: KiteCapabilityClient) throws {
        let normalized = URL(fileURLWithPath: path).standardizedFileURL.path
        if let controller = controllers[normalized] {
            controller.showWindow(nil)
            controller.window?.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let controller = try TextEditorWindowController(path: normalized, capability: capability)
        controllers[normalized] = controller
        controller.showWindow(nil)
        controller.window?.center()
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    static func saveKeyWindow() {
        controller(for: NSApp.keyWindow)?.save()
    }

    static func showFindInKeyWindow(replace: Bool) {
        guard let model = controller(for: NSApp.keyWindow)?.documentModel else { return }
        if replace {
            model.showReplacePanel()
        } else {
            model.showFindPanel()
        }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard documentModel.isDirty else {
            if documentModel.close(discardDirty: false) { return true }
            presentCloseError(documentModel.message)
            return false
        }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "有未保存的更改"
        alert.informativeText = "关闭窗口会丢失当前修改。"
        alert.addButton(withTitle: "保存并关闭")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃更改")

        switch alert.runModal() {
        case .alertFirstButtonReturn:
            if documentModel.save(), documentModel.close(discardDirty: false) {
                return true
            }
            presentCloseError(documentModel.message)
            return false
        case .alertThirdButtonReturn:
            if documentModel.close(discardDirty: true) { return true }
            presentCloseError(documentModel.message)
            return false
        default:
            return false
        }
    }

    private func presentCloseError(_ message: String) {
        let error = NSAlert()
        error.alertStyle = .critical
        error.messageText = "无法关闭文档"
        error.informativeText = message
        error.runModal()
    }

    func windowWillClose(_ notification: Notification) {
        TextEditorWindowController.controllers.removeValue(forKey: path)
    }

    private func save() {
        if documentModel.save() {
            updateTitle()
        }
    }

    private func updateTitle() {
        window?.title = documentModel.fileName
        window?.representedURL = URL(fileURLWithPath: documentModel.document.path)
    }

    private static func controller(for window: NSWindow?) -> TextEditorWindowController? {
        controllers.values.first { $0.window === window }
    }
}
