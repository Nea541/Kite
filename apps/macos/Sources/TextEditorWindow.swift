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
    private var autosaveTask: Task<Void, Never>?
    private var definitionTask: Task<Void, Never>?
    private var navigationGeneration = 0
    private var pendingSourceFocus: (line: Int, column: Int, length: Int)?
    private(set) var document: TextDocumentDto
    weak var textView: KiteCodeTextView?
    var onOpenCodeLocation: ((KiteCodeLocation) -> Void)?

    @Published private(set) var isDirty = false
    @Published private(set) var message = ""
    @Published private(set) var externalChange: KiteDocumentExternalChangeState?
    @Published private(set) var saveFailure: String?
    @Published private(set) var isReadOnly = false
    @Published private(set) var line = 1
    @Published private(set) var column = 1
    @Published private(set) var lineCount = 1
    @Published private(set) var markdownSource = ""
    @Published private(set) var markdownOutline: [KiteMarkdownOutlineItem] = []
    @Published private(set) var markdownStatistics = KiteMarkdownStatistics.empty
    @Published private(set) var lastSavedAt: Date?
    @Published var autosaveEnabled = true

    convenience init(
        path: String,
        capability: KiteCapabilityClient,
        providerHint: String? = nil
    ) throws {
        let outcome = try capability.openDocument(
            path: path,
            mode: "edit",
            providerHint: providerHint,
            includeContent: true
        )
        switch outcome {
        case .opened(let opened):
            self.init(session: opened, capability: capability)
        case .externalRequired:
            throw KiteCapabilityClientError.operationFailed("该文件没有可编辑的文档 Provider。")
        }
    }

    convenience init(
        untitledDisplayName: String = "未命名.md",
        capability: KiteCapabilityClient,
        providerHint: String? = "markdown"
    ) throws {
        let extensionName = URL(fileURLWithPath: untitledDisplayName)
            .pathExtension
            .lowercased()
        let isMarkdown = providerHint == "markdown"
            || ["md", "markdown", "mdx", "mk"].contains(extensionName)
        let session = try capability.openUntitledDocument(
            displayName: untitledDisplayName,
            contentClass: isMarkdown ? "markdown" : "plain_text",
            language: isMarkdown ? "markdown" : "text",
            providerHint: providerHint ?? (isMarkdown ? "markdown" : "text"),
            initialContent: "",
            idempotencyKey: "untitled-\(UUID().uuidString)"
        )
        self.init(session: session, capability: capability)
    }

    private init(
        session: KiteDocumentSession,
        capability: KiteCapabilityClient
    ) {
        self.capability = capability
        self.session = session
        let descriptor = session.descriptor
        let content = session.content
        self.document = TextDocumentDto(
            path: descriptor.path ?? "",
            text: content?.text ?? "",
            language: descriptor.language,
            lineEnding: content?.lineEnding ?? "lf",
            hasBom: content?.hasBOM ?? false,
            contentSha256: session.state.workingCopySHA256 ?? session.state.baselineLogicalSHA256,
            byteLen: content?.byteLen ?? 0
        )
        markdownSource = descriptor.contentClass == "markdown" ? document.text : ""
        refreshMarkdownAnalysis()
        apply(session)
    }

    var documentID: String { session.descriptor.documentID }
    var revision: String { session.state.revision }
    var isMarkdown: Bool { session.descriptor.contentClass == "markdown" }
    var fileName: String { session.descriptor.displayName }
    var canSaveAs: Bool { session.descriptor.canSaveAs }
    var providerID: String { session.descriptor.providerID }
    var isUntitled: Bool { session.descriptor.path == nil }

    /// The editable model buffer is authoritative in every presentation mode.
    /// The source NSTextView can be absent in live/preview modes, so save and
    /// status operations must never depend on a mounted source-surface view.
    var currentText: String {
        isMarkdown ? markdownSource : (textView?.string ?? document.text)
    }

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

    func attach(_ textView: KiteCodeTextView) {
        self.textView = textView
        textView.isEditable = !isReadOnly
        textView.isSelectable = true
        updateStatistics()
        if let focus = pendingSourceFocus {
            pendingSourceFocus = nil
            DispatchQueue.main.async { [weak self] in
                self?.focusSourcePosition(
                    line: focus.line,
                    column: focus.column,
                    length: focus.length
                )
            }
        }
    }

    func markChanged() {
        guard let textView else { return }
        applyBuffer(textView.string)
        textView.enclosingScrollView?.verticalRulerView?.needsDisplay = true
    }

    /// Receives the serialized Markdown from the live contenteditable surface.
    /// The web view owns its DOM between `input` events; updating the model
    /// here must not force the live DOM to reload or the caret would jump.
    func updateMarkdownSourceFromLiveEditor(_ source: String) {
        guard isMarkdown, source != markdownSource else { return }
        markdownSource = source
        applyBuffer(source)
    }

    func focusSourceLine(_ targetLine: Int) {
        focusSourcePosition(line: targetLine, column: 1)
    }

    func focusSourcePosition(line: Int, column: Int, length: Int = 0) {
        guard textView != nil else {
            pendingSourceFocus = (line, column, length)
            return
        }
        pendingSourceFocus = nil
        applySourceFocus(line: line, column: column, length: length)
    }

    func deferSourceFocus(line: Int, column: Int, length: Int = 0) {
        pendingSourceFocus = (line, column, length)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) { [weak self] in
            self?.applyPendingSourceFocus()
        }
    }

    func applyPendingSourceFocus() {
        guard let focus = pendingSourceFocus, textView != nil else { return }
        pendingSourceFocus = nil
        applySourceFocus(line: focus.line, column: focus.column, length: focus.length)
    }

    private func applySourceFocus(line targetLine: Int, column targetColumn: Int, length: Int) {
        guard let textView else { return }
        let value = textView.string as NSString
        var line = 1
        var location = 0
        while location < value.length && line < max(targetLine, 1) {
            let range = value.lineRange(for: NSRange(location: location, length: 0))
            location = NSMaxRange(range)
            line += 1
        }
        let lineRange = value.lineRange(for: NSRange(location: min(location, value.length), length: 0))
        var contentEnd = NSMaxRange(lineRange)
        while contentEnd > lineRange.location {
            let character = value.character(at: contentEnd - 1)
            guard character == 10 || character == 13 else { break }
            contentEnd -= 1
        }
        let target = min(
            max(lineRange.location + max(targetColumn - 1, 0), lineRange.location),
            contentEnd
        )
        let selectionLength = min(max(length, 0), max(value.length - target, 0))
        let range = NSRange(location: target, length: selectionLength)
        textView.setSelectedRange(range)
        textView.scrollRangeToVisible(range)
        textView.window?.makeFirstResponder(textView)
        if let scrollView = textView.enclosingScrollView {
            Task { @MainActor [weak scrollView] in
                @MainActor func keepLeadingEdgeVisible() {
                    guard let scrollView else { return }
                    let origin = NSPoint(
                        x: 0,
                        y: scrollView.contentView.bounds.origin.y
                    )
                    scrollView.contentView.scroll(to: origin)
                    scrollView.reflectScrolledClipView(scrollView.contentView)
                }
                keepLeadingEdgeVisible()
                // NSTextView can request another horizontal reveal after gaining
                // first responder. Reassert the leading edge after that layout pass.
                try? await Task.sleep(for: .milliseconds(120))
                keepLeadingEdgeVisible()
            }
        }
    }

    func requestDefinitionAtCursor() {
        guard let textView else {
            message = "请切换到源码或分栏模式后跳转定义。"
            return
        }
        requestDefinition(atUTF16Offset: textView.selectedRange().location)
    }

    func requestDefinition(atUTF16Offset offset: Int) {
        guard textView != nil else {
            message = "请切换到源码或分栏模式后跳转定义。"
            return
        }
        let source = currentText
        let language = document.language
        guard let symbol = KiteCodeSymbolLocator.navigableSymbol(
            in: source,
            atUTF16Offset: offset,
            language: language
        ) else {
            message = "请将光标放在代码中的函数、类型或变量名上再跳转。"
            return
        }
        let path = document.path
        let root = capability.gitRepositoryRoot(path: path)
            ?? (path as NSString).deletingLastPathComponent
        navigationGeneration &+= 1
        let generation = navigationGeneration
        definitionTask?.cancel()
        message = "正在查找“\(symbol.name)”的定义…"
        definitionTask = Task { [weak self] in
            let definitions = await Task.detached(priority: .userInitiated) {
                KiteCodeNavigationResolver.definitions(
                    of: symbol.name,
                    in: source,
                    path: path,
                    language: language,
                    repositoryRoot: root,
                    cursorLine: symbol.line
                )
            }.value
            guard let self,
                  !Task.isCancelled,
                  self.navigationGeneration == generation else {
                return
            }
            guard let definition = definitions.first else {
                self.message = "未找到“\(symbol.name)”的定义。"
                return
            }
            let current = URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath().path
            let target = URL(fileURLWithPath: definition.path).standardizedFileURL.resolvingSymlinksInPath().path
            if current == target {
                self.focusSourcePosition(
                    line: definition.line,
                    column: definition.column,
                    length: definition.length
                )
                self.message = definitions.count > 1
                    ? "已跳转到最匹配的定义，共找到 \(definitions.count) 处。"
                    : "已跳转到定义。"
                return
            }
            if let onOpenCodeLocation = self.onOpenCodeLocation {
                onOpenCodeLocation(definition)
                self.message = "已打开“\(URL(fileURLWithPath: definition.path).lastPathComponent)”的定义。"
            } else {
                NSWorkspace.shared.open(URL(fileURLWithPath: definition.path))
                self.message = "已使用系统应用打开定义文件。"
            }
        }
    }

    func updateCursor() {
        updateStatistics()
    }

    func updateLiveCursor(line: Int) {
        self.line = max(line, 1)
        column = 1
        lineCount = max(markdownStatistics.lines, self.line)
    }

    func applyFormatting(_ command: KiteMarkdownFormattingCommand) {
        guard !isReadOnly, let textView else { return }
        let selectedRange = textView.selectedRange()
        let value = textView.string as NSString
        let selectedText = value.substring(with: selectedRange)

        switch command {
        case .bold:
            wrapSourceSelection(textView, selectedRange: selectedRange, selectedText: selectedText,
                                prefix: "**", suffix: "**", placeholder: "粗体")
        case .italic:
            wrapSourceSelection(textView, selectedRange: selectedRange, selectedText: selectedText,
                                prefix: "*", suffix: "*", placeholder: "斜体")
        case .inlineCode:
            wrapSourceSelection(textView, selectedRange: selectedRange, selectedText: selectedText,
                                prefix: "`", suffix: "`", placeholder: "代码")
        case .link:
            let text = selectedText.isEmpty ? "链接" : selectedText
            let replacement = "[\(text)](https://)"
            replaceSource(textView, range: selectedRange, with: replacement, selectedTextRange: NSRange(
                location: selectedRange.location + 1,
                length: (text as NSString).length
            ))
        case .heading:
            prefixSourceLines(textView, selectedRange: selectedRange, prefix: "## ", emptyValue: "## 标题")
        case .bulletList:
            prefixSourceLines(textView, selectedRange: selectedRange, prefix: "- ", emptyValue: "- 项目")
        case .numberedList:
            prefixSourceLines(textView, selectedRange: selectedRange, prefix: "1. ", emptyValue: "1. 项目")
        case .blockquote:
            prefixSourceLines(textView, selectedRange: selectedRange, prefix: "> ", emptyValue: "> 引用")
        case .taskList:
            prefixSourceLines(textView, selectedRange: selectedRange, prefix: "- [ ] ", emptyValue: "- [ ] 待办")
        case .table:
            let table = "| 列 1 | 列 2 |\n| --- | --- |\n| 内容 | 内容 |"
            replaceSource(textView, range: selectedRange, with: table)
        }
    }

    private func wrapSourceSelection(
        _ textView: NSTextView,
        selectedRange: NSRange,
        selectedText: String,
        prefix: String,
        suffix: String,
        placeholder: String
    ) {
        let content = selectedText.isEmpty ? placeholder : selectedText
        let replacement = prefix + content + suffix
        let contentLocation = selectedRange.location + (prefix as NSString).length
        replaceSource(
            textView,
            range: selectedRange,
            with: replacement,
            selectedTextRange: selectedText.isEmpty
                ? NSRange(location: contentLocation, length: (content as NSString).length)
                : nil
        )
    }

    private func prefixSourceLines(
        _ textView: NSTextView,
        selectedRange: NSRange,
        prefix: String,
        emptyValue: String
    ) {
        let value = textView.string as NSString
        guard selectedRange.length > 0 else {
            replaceSource(textView, range: selectedRange, with: emptyValue)
            return
        }
        let lineRange = value.lineRange(for: selectedRange)
        let lines = value.substring(with: lineRange)
            .split(separator: "\n", omittingEmptySubsequences: false)
        let replacement = lines.map { prefix + String($0) }.joined(separator: "\n")
        replaceSource(textView, range: lineRange, with: replacement)
    }

    private func replaceSource(
        _ textView: NSTextView,
        range: NSRange,
        with replacement: String,
        selectedTextRange: NSRange? = nil
    ) {
        guard textView.shouldChangeText(in: range, replacementString: replacement) else { return }
        textView.textStorage?.replaceCharacters(in: range, with: replacement)
        textView.didChangeText()
        if let selectedTextRange {
            textView.setSelectedRange(selectedTextRange)
        } else {
            textView.setSelectedRange(NSRange(
                location: range.location + (replacement as NSString).length,
                length: 0
            ))
        }
        markChanged()
    }

    func save() -> Bool {
        statusTask?.cancel()
        guard !isUntitled else {
            message = "请选择保存位置。"
            saveFailure = nil
            return false
        }
        guard !isReadOnly else {
            message = "文件是只读的，请使用另存为。"
            saveFailure = nil
            return false
        }
        do {
            let saved = try capability.saveDocument(session, text: currentText)
            apply(saved, acceptContent: false)
            message = "已保存"
            saveFailure = nil
            lastSavedAt = Date()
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
        let destinationURL = destination.standardizedFileURL.resolvingSymlinksInPath()
        if !isUntitled {
            let currentURL = URL(fileURLWithPath: document.path).standardizedFileURL.resolvingSymlinksInPath()
            if destinationURL.path == currentURL.path {
                return save()
            }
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
                text: currentText,
                destinationPath: destinationURL.path,
                overwriteConfirmed: overwriteConfirmed
            )
            apply(saved, acceptContent: false)
            message = "已另存为"
            saveFailure = nil
            lastSavedAt = Date()
            textView?.isEditable = !isReadOnly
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
        let preferredExtension = URL(fileURLWithPath: fileName).pathExtension
        if let type = UTType(filenameExtension: preferredExtension) {
            panel.allowedContentTypes = [type]
        }
        guard panel.runModal() == .OK, let destination = panel.url else { return false }
        return saveAs(to: destination)
    }

    func checkForExternalModification() {
        guard !isUntitled else { return }
        do {
            let current = try capability.documentStatus(
                documentID: session.descriptor.documentID,
                workingCopySHA256: workingCopySHA256
            )
            apply(current, acceptContent: false)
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
            if let textView {
                textView.string = content.text
                textView.undoManager?.removeAllActions()
            }
            if isMarkdown {
                markdownSource = content.text
            }
            apply(reloaded)
            saveFailure = nil
            updateStatistics()
            refreshMarkdownAnalysis()
            textView?.enclosingScrollView?.verticalRulerView?.needsDisplay = true
            message = "已从磁盘重新载入"
            textView?.isEditable = !isReadOnly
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
            if let text = rebound.content?.text {
                if isMarkdown {
                    markdownSource = text
                }
                if let textView {
                    textView.string = text
                    textView.undoManager?.removeAllActions()
                }
                refreshMarkdownAnalysis()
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
            statusTask?.cancel()
            autosaveTask?.cancel()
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
        capability.logicalContentSHA256(currentText)
    }

    private func applyBuffer(_ text: String) {
        document = projectedDocument(text: text, session: session)
        isDirty = capability.logicalContentSHA256(text) != session.state.baselineLogicalSHA256
        message = isDirty ? "未保存" : "已保存"
        if isMarkdown {
            markdownSource = text
        }
        updateStatistics()
        refreshMarkdownAnalysis()
        scheduleStatusUpdate(text: text)
        scheduleAutosave()
    }

    private func refreshMarkdownAnalysis() {
        guard isMarkdown else {
            markdownOutline = []
            markdownStatistics = .empty
            return
        }
        markdownOutline = KiteMarkdownDocumentAnalysis.outline(from: markdownSource)
        markdownStatistics = KiteMarkdownDocumentAnalysis.statistics(from: markdownSource)
    }

    private func scheduleAutosave() {
        autosaveTask?.cancel()
        guard autosaveEnabled, !isUntitled, !isReadOnly, isDirty, sessionOpen else { return }
        autosaveTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(900))
            guard let self, !Task.isCancelled, self.autosaveEnabled, self.isDirty else { return }
            _ = self.save()
        }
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
                self.apply(current, acceptContent: false)
            } catch {
                guard let self, !Task.isCancelled else { return }
                self.message = "文档状态刷新失败：\(error.localizedDescription)"
            }
        }
    }

    private func apply(
        _ session: KiteDocumentSession,
        acceptContent: Bool = true
    ) {
        self.session = session
        if acceptContent, let text = session.content?.text {
            if isMarkdown {
                markdownSource = text
            }
            document = projectedDocument(text: text, session: session)
            if let textView, textView.string != text {
                textView.string = text
            }
        } else {
            document = projectedDocument(text: currentText, session: session)
        }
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
        textView?.isEditable = !isReadOnly
        refreshMarkdownAnalysis()
        updateStatistics()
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
        let text = currentText
        let value = text as NSString
        let selectedLocation = textView?.selectedRange().location ?? 0
        let cursor = min(selectedLocation, value.length)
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
        lineCount = text.reduce(into: 1) { count, character in
            if character == "\n" { count += 1 }
        }
    }
}

private let kiteTextEditorGutterWidth: CGFloat = 48

@MainActor
struct KiteTextEditorSurface: NSViewRepresentable {
    @ObservedObject var model: TextEditorDocumentModel
    let embedsInWorkbench: Bool
    let scrollFraction: Double?
    let onScrollFraction: ((Double) -> Void)?
    let openCodeLocation: ((KiteCodeLocation) -> Void)?

    init(
        model: TextEditorDocumentModel,
        embedsInWorkbench: Bool = false,
        scrollFraction: Double? = nil,
        onScrollFraction: ((Double) -> Void)? = nil,
        openCodeLocation: ((KiteCodeLocation) -> Void)? = nil
    ) {
        self.model = model
        self.embedsInWorkbench = embedsInWorkbench
        self.scrollFraction = scrollFraction
        self.onScrollFraction = onScrollFraction
        self.openCodeLocation = openCodeLocation
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(model: model, onScrollFraction: onScrollFraction)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.scrollerStyle = .overlay

        let textView = KiteCodeTextView(frame: .zero)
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
        textView.textContainerInset = NSSize(
            width: kiteTextEditorGutterWidth + 14,
            height: 14
        )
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
        textView.string = model.currentText
        textView.setSelectedRange(NSRange(location: 0, length: 0))
        textView.delegate = context.coordinator
        textView.setAccessibilityIdentifier("workbench.document.source")
        textView.setAccessibilityLabel("文档源码编辑器")
        textView.onCommandClick = { [weak model] location in
            model?.requestDefinition(atUTF16Offset: location)
        }
        textView.onGoToDefinition = { [weak model] location in
            model?.requestDefinition(atUTF16Offset: location)
        }
        model.onOpenCodeLocation = openCodeLocation

        scrollView.documentView = textView
        scrollView.verticalRulerView = LineNumberRulerView(textView: textView)
        scrollView.hasVerticalRuler = true
        scrollView.rulersVisible = true

        model.attach(textView)
        context.coordinator.attach(scrollView)
        DispatchQueue.main.async {
            textView.window?.makeFirstResponder(textView)
        }
        return scrollView
    }

    func updateNSView(_ nsView: NSScrollView, context: Context) {
        context.coordinator.onScrollFraction = onScrollFraction
        model.onOpenCodeLocation = openCodeLocation
        guard let textView = nsView.documentView as? KiteCodeTextView else { return }
        if textView.string != model.currentText && textView.window?.firstResponder !== textView {
            textView.string = model.currentText
            textView.undoManager?.removeAllActions()
            textView.enclosingScrollView?.verticalRulerView?.needsDisplay = true
        }
        context.coordinator.syncSyntaxIfNeeded(textView.string)
        if let scrollFraction {
            context.coordinator.applyScrollFraction(scrollFraction)
        }
    }

    static func dismantleNSView(_ nsView: NSScrollView, coordinator: Coordinator) {
        coordinator.detach()
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        private let model: TextEditorDocumentModel
        var onScrollFraction: ((Double) -> Void)?
        private weak var scrollView: NSScrollView?
        private weak var textView: KiteCodeTextView?
        private var observer: NSObjectProtocol?
        private var isApplyingScroll = false
        private var syntaxTask: Task<Void, Never>?
        private var occurrenceTask: Task<Void, Never>?
        private var scheduledSyntaxSource: String?

        init(
            model: TextEditorDocumentModel,
            onScrollFraction: ((Double) -> Void)?
        ) {
            self.model = model
            self.onScrollFraction = onScrollFraction
        }

        func attach(_ scrollView: NSScrollView) {
            self.scrollView = scrollView
            textView = scrollView.documentView as? KiteCodeTextView
            scrollView.contentView.postsBoundsChangedNotifications = true
            observer = NotificationCenter.default.addObserver(
                forName: NSView.boundsDidChangeNotification,
                object: scrollView.contentView,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.reportScrollFraction()
                }
            }
            scheduleSyntaxHighlight()
        }

        func detach() {
            syntaxTask?.cancel()
            occurrenceTask?.cancel()
            if let observer {
                NotificationCenter.default.removeObserver(observer)
            }
            observer = nil
        }

        func textDidChange(_ notification: Notification) {
            model.markChanged()
            scheduleSyntaxHighlight()
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            model.updateCursor()
            scheduleOccurrenceHighlight()
        }

        func syncSyntaxIfNeeded(_ source: String) {
            guard scheduledSyntaxSource != source else { return }
            scheduleSyntaxHighlight()
        }

        func scheduleSyntaxHighlight() {
            syntaxTask?.cancel()
            guard let textView else { return }
            let source = textView.string
            scheduledSyntaxSource = source
            let language = model.document.language
            syntaxTask = Task { [weak self, weak textView] in
                try? await Task.sleep(for: .milliseconds(45))
                guard !Task.isCancelled else { return }
                let tokens = await Task.detached(priority: .utility) {
                    KiteCodeSyntaxHighlighter.tokens(in: source, language: language)
                }.value
                guard !Task.isCancelled,
                      let self,
                      let textView,
                      textView.string == source else {
                    return
                }
                KiteCodeSyntaxRenderer.apply(tokens: tokens, to: textView)
                self.scheduleOccurrenceHighlight()
            }
        }

        private func scheduleOccurrenceHighlight() {
            occurrenceTask?.cancel()
            guard let textView else { return }
            let selection = textView.selectedRange()
            let source = textView.string
            occurrenceTask = Task { [weak self, weak textView] in
                try? await Task.sleep(for: .milliseconds(35))
                guard !Task.isCancelled, let textView else { return }
                let symbol = KiteCodeSymbolLocator.symbol(in: source, atUTF16Offset: selection.location)
                KiteCodeSyntaxRenderer.highlightOccurrences(of: symbol?.name ?? "", in: textView)
                _ = self
            }
        }

        private func reportScrollFraction() {
            guard !isApplyingScroll,
                  let scrollView,
                  let documentView = scrollView.documentView else { return }
            let available = max(documentView.bounds.height - scrollView.contentView.bounds.height, 1)
            let value = scrollView.contentView.bounds.origin.y / available
            onScrollFraction?(min(max(value, 0), 1))
        }

        func applyScrollFraction(_ fraction: Double) {
            guard let scrollView,
                  let documentView = scrollView.documentView else { return }
            let available = max(documentView.bounds.height - scrollView.contentView.bounds.height, 1)
            let target = min(max(CGFloat(fraction), 0), 1) * available
            guard abs(scrollView.contentView.bounds.origin.y - target) > 1 else { return }
            isApplyingScroll = true
            scrollView.contentView.scroll(to: NSPoint(
                x: scrollView.contentView.bounds.origin.x,
                y: target
            ))
            scrollView.reflectScrolledClipView(scrollView.contentView)
            isApplyingScroll = false
        }
    }
}

@MainActor
enum DocumentInspectorMode: Hashable {
    case details
    case agent
}

@MainActor
final class DocumentWindowUIState: ObservableObject {
    @Published var inspectorExpanded = false
    @Published var inspectorMode: DocumentInspectorMode = .details
}

@MainActor
struct TextEditorWindowView: View {
    @ObservedObject var model: TextEditorDocumentModel
    let embedsInWorkbench: Bool
    let saveAsHandler: (() -> Void)?
    let minimumWorkspaceWidth: CGFloat
    let documentAgent: KiteAgentPanelModel?
    let agentFolderPath: String?
    let openCodeLocation: ((KiteCodeLocation) -> Void)?
    @ObservedObject var uiState: DocumentWindowUIState

    @State private var mode: KiteDocumentViewMode
    @State private var confirmReload = false
    @State private var splitSyncEnabled = true
    @State private var splitScrollFraction = 0.0
    @StateObject private var liveWebController: KiteMarkdownWebController
    @StateObject private var previewWebController: KiteMarkdownWebController

    init(
        model: TextEditorDocumentModel,
        embedsInWorkbench: Bool = false,
        minimumWorkspaceWidth: CGFloat = 0,
        documentAgent: KiteAgentPanelModel? = nil,
        agentFolderPath: String? = nil,
        uiState: DocumentWindowUIState? = nil,
        saveAsHandler: (() -> Void)? = nil,
        openCodeLocation: ((KiteCodeLocation) -> Void)? = nil
    ) {
        self.model = model
        self.embedsInWorkbench = embedsInWorkbench
        self.minimumWorkspaceWidth = minimumWorkspaceWidth
        self.documentAgent = documentAgent
        self.agentFolderPath = agentFolderPath
        self.openCodeLocation = openCodeLocation
        _uiState = ObservedObject(wrappedValue: uiState ?? DocumentWindowUIState())
        self.saveAsHandler = saveAsHandler
        _mode = State(initialValue: model.isMarkdown ? .live : .source)
        _liveWebController = StateObject(wrappedValue: KiteMarkdownWebController())
        _previewWebController = StateObject(wrappedValue: KiteMarkdownWebController())
    }

    private var effectiveMode: KiteDocumentViewMode {
        KiteDocumentModePolicy.normalizedMode(mode, isMarkdown: model.isMarkdown)
    }

    private var canEditCurrentSurface: Bool {
        KiteDocumentModePolicy.allowsEditing(mode: effectiveMode, isReadOnly: model.isReadOnly)
    }

    var body: some View {
        ZStack {
            if !embedsInWorkbench {
                KiteGlassBackdrop()
            }

            VStack(spacing: 0) {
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
                    editorContent
                }
                .padding(.horizontal, embedsInWorkbench ? 0 : 6)
                .padding(.top, embedsInWorkbench ? 0 : 6)
                .padding(.bottom, embedsInWorkbench ? 0 : 4)

                statusBar
            }
        }
        .frame(
            minWidth: max(embedsInWorkbench ? 0 : 720, minimumWorkspaceWidth),
            minHeight: embedsInWorkbench ? 620 : 520
        )
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 1_250_000_000)
                guard !Task.isCancelled else { break }
                model.checkForExternalModification()
            }
        }
        .onChange(of: mode) { _ in
            splitScrollFraction = 0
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

    @ViewBuilder
    private var editorContent: some View {
        if embedsInWorkbench {
            HStack(spacing: 0) {
                canvas
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color(nsColor: .textBackgroundColor))
                if uiState.inspectorExpanded {
                    Divider()
                    inspector
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
        } else {
            HStack(spacing: 6) {
                canvas
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background {
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .fill(Color(nsColor: .textBackgroundColor).opacity(0.72))
                    }
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.5)
                    }
                if uiState.inspectorExpanded {
                    inspector
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.5)
                        }
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .padding(.vertical, 3)
        }
    }

    @ViewBuilder
    private var canvas: some View {
        switch effectiveMode {
        case .source:
            sourcePane(showHeading: false)
        case .live:
            livePane
        case .split:
            HStack(spacing: 0) {
                sourcePane(showHeading: true)
                Divider()
                previewPane
            }
        case .preview:
            previewPane
        }
    }

    private func sourcePane(showHeading: Bool) -> some View {
        VStack(spacing: 0) {
            if showHeading {
                paneHeading("Markdown 源码")
            }
            KiteTextEditorSurface(
                model: model,
                embedsInWorkbench: embedsInWorkbench,
                scrollFraction: effectiveMode == .split && splitSyncEnabled
                    ? splitScrollFraction : nil,
                onScrollFraction: effectiveMode == .split && splitSyncEnabled
                    ? { splitScrollFraction = $0 } : nil,
                openCodeLocation: openCodeLocation
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var livePane: some View {
        KiteMarkdownWebSurface(
            controller: liveWebController,
            source: model.markdownSource,
            editable: canEditCurrentSurface,
            accessibilityLabel: "Markdown 实时编辑画布",
            onSourceChange: { source in
                model.updateMarkdownSourceFromLiveEditor(source)
            },
            onSave: {
                saveCurrentDocument()
            },
            onCaretLine: { line in
                model.updateLiveCursor(line: line)
            }
        )
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var previewPane: some View {
        VStack(spacing: 0) {
            if effectiveMode == .split {
                paneHeading("预览")
            }
            KiteMarkdownWebSurface(
                controller: previewWebController,
                source: model.markdownSource,
                editable: false,
                accessibilityLabel: "Markdown 只读预览",
                scrollFraction: effectiveMode == .split && splitSyncEnabled
                    ? splitScrollFraction : nil,
                onScroll: effectiveMode == .split && splitSyncEnabled
                    ? { fraction in
                        if abs(splitScrollFraction - fraction) > 0.008 {
                            splitScrollFraction = fraction
                        }
                    } : nil
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func paneHeading(_ title: String) -> some View {
        Text(title)
            .font(.caption2.weight(.medium))
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12)
            .frame(height: 26)
            .background(Color(nsColor: .controlBackgroundColor).opacity(0.35))
    }

    @ViewBuilder
    private var toolbar: some View {
        if embedsInWorkbench {
            toolbarContent
        } else {
            toolbarContent.kiteGlassGroup(cornerRadius: 12)
        }
    }

    private var toolbarContent: some View {
        HStack(spacing: 6) {
            compactButton(
                "保存",
                systemImage: "square.and.arrow.down",
                isEnabled: !model.isReadOnly && (model.isUntitled || model.isDirty || effectiveMode == .live)
            ) {
                saveCurrentDocument()
            }

            compactButton(
                "撤销",
                systemImage: "arrow.uturn.backward",
                isEnabled: !model.isReadOnly && effectiveMode != .preview
            ) {
                undo()
            }
            compactButton(
                "重做",
                systemImage: "arrow.uturn.forward",
                isEnabled: !model.isReadOnly && effectiveMode != .preview
            ) {
                redo()
            }

            Divider().frame(height: 18)

            compactButton(
                "查找",
                systemImage: "magnifyingglass",
                isEnabled: effectiveMode == .source || effectiveMode == .split
            ) {
                model.showFindPanel()
            }
            compactButton(
                "替换",
                systemImage: "arrow.triangle.2.circlepath",
                isEnabled: !model.isReadOnly && (effectiveMode == .source || effectiveMode == .split)
            ) {
                model.showReplacePanel()
            }
            compactButton(
                "跳转到定义（⌘ 点击标识符）",
                systemImage: "arrow.turn.down.right",
                isEnabled: effectiveMode == .source || effectiveMode == .split
            ) {
                model.requestDefinitionAtCursor()
            }

            if model.isMarkdown {
                Divider().frame(height: 18)
                HStack(spacing: 2) {
                    ForEach(KiteMarkdownFormattingCommand.allCases) { command in
                        formattingButton(command)
                    }
                }
            }

            Spacer(minLength: 8)

            if model.isMarkdown {
                Picker("视图模式", selection: $mode) {
                    ForEach(KiteDocumentViewMode.allCases) { viewMode in
                        Text(viewMode.title).tag(viewMode)
                    }
                }
                .pickerStyle(.segmented)
                .controlSize(.small)
                .fixedSize()
                .help("切换源码、实时、分栏和预览模式")
                .accessibilityIdentifier("workbench.document.view-mode")
            }

            Divider().frame(height: 18)

            compactButton("检查器", systemImage: "sidebar.right", isEnabled: true) {
                withAnimation(.easeInOut(duration: 0.18)) {
                    uiState.inspectorExpanded.toggle()
                }
            }
            .accessibilityIdentifier("workbench.document.inspector-toggle")
            .accessibilityValue(uiState.inspectorExpanded ? "expanded" : "collapsed")
        }
        .buttonStyle(.plain)
        .padding(.horizontal, embedsInWorkbench ? 12 : 8)
        .frame(height: 36)
    }

    private func compactButton(
        _ title: String,
        systemImage: String,
        isEnabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 13, weight: .medium))
                .frame(width: 24, height: 26)
                .contentShape(Rectangle())
        }
        .disabled(!isEnabled)
        .help(title)
        .accessibilityLabel(title)
    }

    private func formattingButton(_ command: KiteMarkdownFormattingCommand) -> some View {
        Button {
            applyFormatting(command)
        } label: {
            Image(systemName: command.systemImage)
                .font(.system(size: 12, weight: .medium))
                .frame(width: 23, height: 24)
                .contentShape(Rectangle())
        }
        .disabled(!canEditCurrentSurface || effectiveMode == .preview)
        .help(command.title)
        .accessibilityLabel(command.title)
    }

    private var inspector: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                if documentAgent != nil {
                    Picker("右侧面板", selection: $uiState.inspectorMode) {
                        Text("检查器").tag(DocumentInspectorMode.details)
                        Text("Agent").tag(DocumentInspectorMode.agent)
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .frame(width: 150)
                } else {
                    Text("检查器")
                        .font(.caption.weight(.semibold))
                }

                Spacer(minLength: 4)

                if uiState.inspectorMode == .agent {
                    compactButton("新建 Agent 会话", systemImage: "plus", isEnabled: true) {
                        _ = documentAgent?.createSession()
                    }
                    compactButton("Agent 设置", systemImage: "gearshape", isEnabled: true) {
                        KiteSettingsWindowController.open(pane: .agent)
                    }
                }

                compactButton("折叠检查器", systemImage: "chevron.right", isEnabled: true) {
                    withAnimation(.easeInOut(duration: 0.18)) {
                        uiState.inspectorExpanded = false
                    }
                }
            }
            .padding(.horizontal, 12)
            .frame(height: 36)

            Divider()

            if uiState.inspectorMode == .agent, let documentAgent {
                documentAgentInspector(documentAgent)
            } else {
                detailsInspectorContent
            }
        }
        .frame(width: documentAgent == nil ? 276 : 292)
        .background(Color(nsColor: .controlBackgroundColor))
        .accessibilityElement(children: .contain)
        .accessibilityLabel(uiState.inspectorMode == .agent ? "文档 Agent 面板" : "文档检查器")
    }

    private var detailsInspectorContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                fileSection
                if model.isMarkdown {
                    outlineSection
                }
                statisticsSection
                preferencesSection
            }
            .padding(12)
        }
    }

    private func documentAgentInspector(_ agent: KiteAgentPanelModel) -> some View {
        KiteAgentChatSurface(agent: agent, presentation: .inspector)
            .onAppear {
                synchronizeDocumentAgent(agent)
            }
            .onChange(of: model.document.path) { _ in
                synchronizeDocumentAgent(agent)
            }
    }

    private func synchronizeDocumentAgent(_ agent: KiteAgentPanelModel) {
        let path = model.document.path
        guard !model.isUntitled, !path.isEmpty else {
            if let agentFolderPath {
                agent.selectFolderPath(agentFolderPath)
            }
            return
        }
        let fallbackFolder = URL(fileURLWithPath: path).deletingLastPathComponent().path
        agent.selectFolderPath(agentFolderPath ?? fallbackFolder)
        agent.addAttachment(path: path)
    }

    private var fileSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            sectionLabel("文件")
            HStack(spacing: 8) {
                if model.isUntitled {
                    Image(systemName: "doc.text")
                        .font(.system(size: 20, weight: .regular))
                        .foregroundStyle(.secondary)
                        .frame(width: 24, height: 24)
                } else {
                    KiteFileIcon(path: model.document.path, isDirectory: false, size: 24)
                }
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.fileName)
                        .font(.caption.weight(.semibold))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(model.languageLabel)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            metadataRow("类型", model.languageLabel)
            metadataRow("位置", fileLocation, allowsTruncation: true)
            metadataRow("大小", fileSize)
            metadataRow("创建时间", fileCreationDate)
            metadataRow("修改时间", fileModificationDate)
            metadataRow("编码", model.metadataLabel)
        }
    }

    private var outlineSection: some View {
        VStack(alignment: .leading, spacing: 7) {
            sectionLabel("大纲")
            if model.markdownOutline.isEmpty {
                Text("没有标题")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            } else {
                ForEach(Array(model.markdownOutline.enumerated()), id: \.element.id) { index, item in
                    Button {
                        navigateToOutline(item, index: index)
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "number")
                                .font(.system(size: 9, weight: .medium))
                                .foregroundStyle(.tertiary)
                            Text(item.title)
                                .font(.caption)
                                .lineLimit(1)
                                .truncationMode(.tail)
                            Spacer(minLength: 0)
                        }
                        .padding(.leading, CGFloat(max(item.level - 1, 0)) * 10)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                }
            }
        }
    }

    private var statisticsSection: some View {
        VStack(alignment: .leading, spacing: 7) {
            sectionLabel("统计")
            metricRow("字符", value: "\(model.markdownStatistics.characters)")
            metricRow("词", value: "\(model.markdownStatistics.words)")
            metricRow("行", value: "\(model.markdownStatistics.lines)")
            metricRow("标题", value: "\(model.markdownStatistics.headings)")
            metricRow("任务", value: "\(model.markdownStatistics.tasks)")
            metricRow("阅读", value: "\(model.markdownStatistics.readingMinutes) min")
        }
    }

    private var preferencesSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            sectionLabel("编辑器")
            Toggle("自动保存", isOn: $model.autosaveEnabled)
                .font(.caption)
                .toggleStyle(.switch)
                .controlSize(.small)
            Toggle("分栏同步滚动", isOn: $splitSyncEnabled)
                .font(.caption)
                .toggleStyle(.switch)
                .controlSize(.small)
                .disabled(effectiveMode != .split)
            if let lastSavedAt = model.lastSavedAt {
                Text("上次保存 \(lastSavedAt.formatted(date: .omitted, time: .shortened))")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
        }
    }

    private func sectionLabel(_ title: String) -> some View {
        Text(title.uppercased())
            .font(.caption2.weight(.semibold))
            .foregroundStyle(.secondary)
    }

    private func metadataRow(
        _ label: String,
        _ value: String,
        allowsTruncation: Bool = false
    ) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.caption2)
                .foregroundStyle(.secondary)
                .frame(width: 48, alignment: .leading)
            Text(value)
                .font(.caption2)
                .foregroundStyle(.primary)
                .lineLimit(allowsTruncation ? 2 : 1)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func metricRow(_ label: String, value: String) -> some View {
        HStack(spacing: 8) {
            Text(label)
                .font(.caption2)
                .foregroundStyle(.secondary)
            Spacer()
            Text(value)
                .font(.caption2.monospacedDigit())
                .foregroundStyle(.primary)
        }
    }

    private var fileLocation: String {
        guard !model.isUntitled else { return "尚未保存" }
        return URL(fileURLWithPath: model.document.path).deletingLastPathComponent().path
    }

    private var fileSize: String {
        let byteLen: UInt64
        if model.isUntitled {
            byteLen = UInt64(model.currentText.utf8.count)
        } else {
            byteLen = (try? FileManager.default.attributesOfItem(atPath: model.document.path)[.size] as? NSNumber)
                .map { $0.uint64Value } ?? model.document.byteLen
        }
        return ByteCountFormatter.string(fromByteCount: Int64(clamping: byteLen), countStyle: .file)
    }

    private var fileCreationDate: String {
        fileDate(for: .creationDate)
    }

    private var fileModificationDate: String {
        fileDate(for: .modificationDate)
    }

    private func fileDate(for key: FileAttributeKey) -> String {
        guard let date = try? FileManager.default.attributesOfItem(atPath: model.document.path)[key] as? Date else {
            return "—"
        }
        return date.formatted(date: .abbreviated, time: .shortened)
    }

    private func navigateToOutline(_ item: KiteMarkdownOutlineItem, index: Int) {
        switch effectiveMode {
        case .live:
            liveWebController.scrollToHeading(index: index)
        case .preview:
            previewWebController.scrollToHeading(index: index)
        case .source, .split:
            model.focusSourceLine(item.line)
        }
    }

    private func applyFormatting(_ command: KiteMarkdownFormattingCommand) {
        guard canEditCurrentSurface, effectiveMode != .preview else { return }
        if effectiveMode == .live {
            liveWebController.perform(command)
        } else {
            model.applyFormatting(command)
        }
    }

    private func undo() {
        if effectiveMode == .live {
            liveWebController.undo()
        } else {
            model.undo()
        }
    }

    private func redo() {
        if effectiveMode == .live {
            liveWebController.redo()
        } else {
            model.redo()
        }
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
        liveWebController.flush {
            if let saveAsHandler {
                saveAsHandler()
            } else {
                _ = model.chooseSaveAs()
            }
        }
    }

    private func saveCurrentDocument() {
        if model.isUntitled {
            requestSaveAs()
            return
        }
        if effectiveMode == .live {
            liveWebController.flush {
                _ = model.save()
            }
        } else {
            _ = model.save()
        }
    }

    private var statusBar: some View {
        HStack(spacing: 12) {
            HStack(spacing: 9) {
                Text(
                    model.isUntitled
                        ? (model.isDirty ? "● 未保存" : "新文档")
                        : (model.isDirty ? "● 未保存" : "已保存")
                )
                .foregroundStyle(model.saveFailure == nil ? Color.secondary : Color.red)
                if model.isReadOnly {
                    Text("只读")
                        .foregroundStyle(Color.orange)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 10) {
                Text("第 \(model.line) 行，第 \(model.column) 列")
                Text("\(model.lineCount) 行")
            }
            .frame(maxWidth: .infinity, alignment: .center)

            Text(model.message.isEmpty ? model.metadataLabel : model.message)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 10)
        .frame(height: 26)
        .background(Color(nsColor: .windowBackgroundColor).opacity(0.58))
        .overlay(alignment: .top) {
            Divider().opacity(0.72)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("文档状态栏")
    }
}

@MainActor
final class KiteMarkdownWebController: NSObject, ObservableObject, WKScriptMessageHandler, WKNavigationDelegate, WKUIDelegate {
    private weak var webView: WKWebView?
    private var currentSource = ""
    private var editable = false
    private var didLoad = false
    private var renderGeneration = 0
    private var renderTask: Task<Void, Never>?
    private var requestedScrollFraction: Double?

    var onSourceChange: ((String) -> Void)?
    var onSave: (() -> Void)?
    var onScroll: ((Double) -> Void)?
    var onCaretLine: ((Int) -> Void)?

    func attach(_ view: WKWebView, editable: Bool) {
        renderTask?.cancel()
        renderTask = nil
        renderGeneration += 1
        webView = view
        self.editable = editable
        didLoad = false
        currentSource = ""
    }

    func detach(_ view: WKWebView) {
        guard webView === view else { return }
        view.configuration.userContentController.removeScriptMessageHandler(forName: "documentWeb")
        webView = nil
        didLoad = false
        currentSource = ""
        renderGeneration += 1
        renderTask?.cancel()
        renderTask = nil
    }

    func update(source: String, editable: Bool) {
        guard source != currentSource || editable != self.editable || !didLoad else { return }
        let firstRender = !didLoad
        currentSource = source
        self.editable = editable
        didLoad = false
        render(source: source, editable: editable, delayMilliseconds: firstRender ? 0 : 120)
    }

    func setScrollFraction(_ fraction: Double) {
        let value = min(max(fraction, 0), 1)
        requestedScrollFraction = value
        webView?.evaluateJavaScript(
            "window.kiteEditor && window.kiteEditor.scrollToFraction(\(value));",
            completionHandler: nil
        )
    }

    func scrollToHeading(index: Int) {
        webView?.evaluateJavaScript(
            "window.kiteEditor && window.kiteEditor.scrollToHeading(\(index));",
            completionHandler: nil
        )
    }

    func perform(_ command: KiteMarkdownFormattingCommand) {
        webView?.evaluateJavaScript(
            "window.kiteEditor && window.kiteEditor.perform('\(command.rawValue)');",
            completionHandler: nil
        )
    }

    func undo() {
        webView?.evaluateJavaScript(
            "window.kiteEditor && window.kiteEditor.undo();",
            completionHandler: nil
        )
    }

    func redo() {
        webView?.evaluateJavaScript(
            "window.kiteEditor && window.kiteEditor.redo();",
            completionHandler: nil
        )
    }

    func flush(completion: (() -> Void)? = nil) {
        guard let webView else {
            completion?()
            return
        }
        webView.evaluateJavaScript(
            "window.kiteEditor ? window.kiteEditor.serialize() : null"
        ) { [weak self] value, _ in
            if let self,
               let markdown = value as? String,
               markdown != self.currentSource {
                self.currentSource = markdown
                self.onSourceChange?(markdown)
            }
            completion?()
        }
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        guard message.name == "documentWeb",
              let payload = message.body as? [String: Any],
              let type = payload["type"] as? String else {
            return
        }
        switch type {
        case "source":
            guard editable, let markdown = payload["markdown"] as? String else { return }
            currentSource = markdown
            onSourceChange?(markdown)
        case "save":
            if let markdown = payload["markdown"] as? String {
                currentSource = markdown
                onSourceChange?(markdown)
            }
            onSave?()
        case "scroll":
            if let fraction = payload["fraction"] as? Double {
                onScroll?(min(max(fraction, 0), 1))
            }
        case "caret":
            if let line = payload["line"] as? Int {
                onCaretLine?(max(line, 1))
            }
        default:
            break
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        didLoad = true
        configureEditor(in: webView, editable: editable)
        if let requestedScrollFraction {
            setScrollFraction(requestedScrollFraction)
        }
    }

    func webView(
        _ webView: WKWebView,
        runJavaScriptTextInputPanelWithPrompt prompt: String,
        defaultText: String?,
        initiatedByFrame frame: WKFrameInfo,
        completionHandler: @escaping (String?) -> Void
    ) {
        let alert = NSAlert()
        alert.messageText = prompt
        alert.addButton(withTitle: "确定")
        alert.addButton(withTitle: "取消")
        let field = NSTextField(string: defaultText ?? "")
        field.frame = NSRect(x: 0, y: 0, width: 320, height: 24)
        alert.accessoryView = field
        let response = alert.runModal()
        completionHandler(response == .alertFirstButtonReturn ? field.stringValue : nil)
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

    private func render(
        source: String,
        editable: Bool,
        delayMilliseconds: Int
    ) {
        guard let webView else { return }
        renderGeneration += 1
        let generation = renderGeneration
        let frontmatter = KiteMarkdownDocumentAnalysis.splitFrontmatter(source)
        let body = frontmatter?.body ?? source
        renderTask?.cancel()
        renderTask = Task { [weak self, weak webView] in
            if delayMilliseconds > 0 {
                try? await Task.sleep(for: .milliseconds(delayMilliseconds))
            }
            guard !Task.isCancelled else { return }
            let html = await Task.detached(priority: .userInitiated) {
                if editable && body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    return "<p><br></p>"
                }
                return renderLiveMarkdown(source: body)
            }.value
            guard let self, let webView, generation == self.renderGeneration else { return }
            webView.loadHTMLString(
                Self.page(bodyHTML: html, frontmatter: frontmatter?.raw ?? ""),
                baseURL: nil
            )
        }
    }

    private func configureEditor(in webView: WKWebView, editable: Bool) {
        let script = Self.configureScript(editable: editable)
        webView.evaluateJavaScript(script, completionHandler: nil)
    }

    private static func htmlEscaped(_ value: String) -> String {
        value
            .replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
    }

    private static func page(bodyHTML: String, frontmatter: String) -> String {
        """
        <!doctype html><html lang="zh-CN"><head><meta charset="utf-8">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data: https:; base-uri 'none'">
        <meta name="color-scheme" content="light dark">
        <meta name="kite-frontmatter" content="\(htmlEscaped(frontmatter))">
        <style>
        :root { color-scheme: light dark; }
        html, body { min-height: 100%; margin: 0; }
        body { font: 15px/1.65 -apple-system, BlinkMacSystemFont, sans-serif; overflow-wrap: anywhere; }
        #kite-document { box-sizing: border-box; min-height: 100vh; max-width: 820px; margin: 0 auto; padding: 38px 52px 80px; outline: none; }
        #kite-document:focus { outline: none; }
        #kite-placeholder { position: absolute; top: 38px; left: 50%; box-sizing: border-box; width: min(820px, 100%); padding: 0 52px; transform: translateX(-50%); color: GrayText; pointer-events: none; user-select: none; }
        #kite-placeholder[hidden] { display: none; }
        h1, h2, h3, h4, h5, h6 { line-height: 1.25; margin: 1.35em 0 0.55em; }
        h1 { font-size: 2em; letter-spacing: -0.03em; }
        h2 { font-size: 1.35em; letter-spacing: -0.02em; }
        h3 { font-size: 1.1em; }
        p { margin: 0.75em 0; }
        a { color: AccentColor; text-decoration: none; }
        a:hover { text-decoration: underline; }
        blockquote { margin: 1em 0; padding: 0.25em 0 0.25em 15px; border-left: 3px solid color-mix(in srgb, AccentColor 60%, transparent); color: GrayText; }
        pre { overflow: auto; padding: 14px 16px; border-radius: 8px; background: color-mix(in srgb, CanvasText 8%, Canvas); }
        code { font: 0.92em/1.45 ui-monospace, SFMono-Regular, monospace; }
        :not(pre) > code { padding: 0.15em 0.35em; border-radius: 4px; background: color-mix(in srgb, CanvasText 8%, Canvas); }
        table { width: 100%; border-collapse: collapse; margin: 1em 0; }
        th, td { border: 1px solid color-mix(in srgb, CanvasText 22%, transparent); padding: 7px 9px; text-align: left; vertical-align: top; }
        th { background: color-mix(in srgb, CanvasText 7%, Canvas); font-weight: 600; }
        ul, ol { padding-left: 1.5em; }
        li { margin: 0.25em 0; }
        input[type="checkbox"] { margin-right: 0.45em; }
        hr { border: 0; border-top: 1px solid color-mix(in srgb, CanvasText 18%, transparent); margin: 1.5em 0; }
        @media (max-width: 700px) { #kite-document { padding: 26px 22px 60px; } #kite-placeholder { top: 26px; padding: 0 22px; } }
        </style></head><body><div id="kite-placeholder" hidden>输入 Markdown 后，预览会显示在这里。</div><main id="kite-document">\(bodyHTML)</main></body></html>
        """
    }

    private static func configureScript(editable: Bool) -> String {
        let editableLiteral = editable ? "true" : "false"
        return #"""
        (function() {
          const root = document.getElementById('kite-document');
          if (!root) return;
          const placeholder = document.getElementById('kite-placeholder');
          const meta = document.querySelector('meta[name="kite-frontmatter"]');
          const frontmatter = meta ? meta.getAttribute('content') || '' : '';
          const newline = '\n';
          const editable = \#(editableLiteral);
          root.contentEditable = editable ? 'true' : 'false';
          root.spellcheck = editable;
          root.setAttribute('role', 'textbox');
          root.setAttribute('aria-multiline', 'true');

          function escapeText(value) {
            return String(value)
              .replace(/\\/g, '\\\\')
              .replace(/([*_`\[\]])/g, '\\$1');
          }
          function inline(node) {
            if (!node) return '';
            if (node.nodeType === 3) return escapeText(node.nodeValue);
            if (node.nodeType !== 1) return '';
            const tag = node.tagName.toLowerCase();
            const content = Array.from(node.childNodes).map(inline).join('');
            if (tag === 'br') return newline;
            if (tag === 'strong' || tag === 'b') return '**' + content + '**';
            if (tag === 'em' || tag === 'i') return '*' + content + '*';
            if (tag === 'del' || tag === 's') return '~~' + content + '~~';
            if (tag === 'code') {
              const ticks = content.includes('`') ? '``' : '`';
              return ticks + node.textContent + ticks;
            }
            if (tag === 'a') return '[' + content + '](' + (node.getAttribute('href') || '') + ')';
            if (tag === 'img') return '![' + (node.getAttribute('alt') || '') + '](' + (node.getAttribute('src') || '') + ')';
            if (tag === 'input') return '';
            return content;
          }
          function listMarkdown(node, ordered) {
            const lines = [];
            let index = 1;
            Array.from(node.children).filter(child => child.tagName.toLowerCase() === 'li').forEach(li => {
              const checkbox = li.querySelector(':scope > input[type="checkbox"]');
              const clone = li.cloneNode(true);
              const checkboxInClone = clone.querySelector(':scope > input[type="checkbox"]');
              if (checkboxInClone) checkboxInClone.remove();
              clone.querySelectorAll('ul, ol').forEach(nested => nested.remove());
              const prefix = ordered ? (index + '. ') : '- ';
              const task = checkbox ? '[' + (checkbox.checked ? 'x' : ' ') + '] ' : '';
              lines.push(prefix + task + inline(clone).trim());
              li.querySelectorAll(':scope > ul, :scope > ol').forEach(nested => {
                const nestedLines = listMarkdown(nested, nested.tagName.toLowerCase() === 'ol');
                if (nestedLines) lines.push(nestedLines.split(newline).map(line => '  ' + line).join(newline));
              });
              index += 1;
            });
            return lines.join(newline);
          }
          function tableMarkdown(node) {
            const rows = Array.from(node.querySelectorAll('tr')).map(row =>
              Array.from(row.children).map(cell => inline(cell).trim().replace(/\|/g, '\\|'))
            ).filter(row => row.length);
            if (!rows.length) return '';
            const header = '| ' + rows[0].join(' | ') + ' |';
            const divider = '| ' + rows[0].map(() => '---').join(' | ') + ' |';
            const body = rows.slice(1).map(row => '| ' + row.join(' | ') + ' |');
            return [header, divider, ...body].join(newline);
          }
          function block(node) {
            if (!node) return '';
            if (node.nodeType === 3) return escapeText(node.nodeValue.trim());
            if (node.nodeType !== 1) return '';
            const tag = node.tagName.toLowerCase();
            if (/^h[1-6]$/.test(tag)) return '#'.repeat(Number(tag[1])) + ' ' + inline(node).trim();
            if (tag === 'p' || tag === 'div' || tag === 'section' || tag === 'article') return inline(node).trim();
            if (tag === 'ul') return listMarkdown(node, false);
            if (tag === 'ol') return listMarkdown(node, true);
            if (tag === 'blockquote') {
              return inline(node).trim().split(newline).map(line => '> ' + line).join(newline);
            }
            if (tag === 'pre') {
              const code = node.querySelector('code');
              const className = code ? code.className : '';
              const match = className.match(/language-([\w-]+)/);
              const language = match ? match[1] : '';
              return '```' + language + newline + (code ? code.textContent : node.textContent).replace(/\n$/, '') + newline + '```';
            }
            if (tag === 'table') return tableMarkdown(node);
            if (tag === 'hr') return '---';
            if (tag === 'br') return '';
            return inline(node).trim();
          }
          function serialize() {
            const blocks = Array.from(root.childNodes).map(block).filter(Boolean);
            const body = blocks.join(newline + newline).trim();
            if (!frontmatter) return body;
            return body ? frontmatter + newline + body : frontmatter;
          }
          function syncPlaceholder() {
            if (!placeholder) return;
            if (!editable) {
              placeholder.hidden = true;
              return;
            }
            const hasText = root.textContent.replace(/\u200B/g, '').trim().length > 0;
            const hasVisualContent = Boolean(root.querySelector('img, hr, table, pre, blockquote, ul, ol, h1, h2, h3, h4, h5, h6'));
            placeholder.hidden = hasText || hasVisualContent;
          }
          function schedule() {
            if (!editable) return;
            syncPlaceholder();
            clearTimeout(window.kiteTimer);
            window.kiteTimer = setTimeout(() => {
              window.webkit.messageHandlers.documentWeb.postMessage({ type: 'source', markdown: serialize() });
            }, 80);
          }
          function caretLine() {
            if (!editable) return;
            const selection = window.getSelection();
            if (!selection || !selection.anchorNode) return;
            const range = document.createRange();
            range.selectNodeContents(root);
            range.setEnd(selection.anchorNode, selection.anchorOffset);
            const line = range.toString().split(newline).length;
            window.webkit.messageHandlers.documentWeb.postMessage({ type: 'caret', line: line });
          }
          function insertHTML(markup) {
            document.execCommand('insertHTML', false, markup);
            schedule();
          }
          function wrapSelection(tag, fallback) {
            const selection = window.getSelection();
            if (!selection || !selection.rangeCount) return;
            const range = selection.getRangeAt(0);
            const text = range.toString();
            if (!text) {
              insertHTML('<' + tag + '>' + fallback + '</' + tag + '>');
              return;
            }
            range.deleteContents();
            const element = document.createElement(tag);
            element.textContent = text;
            range.insertNode(element);
            selection.removeAllRanges();
            const next = document.createRange();
            next.selectNodeContents(element);
            selection.addRange(next);
            schedule();
          }
          function perform(command) {
            if (!editable) return;
            root.focus();
            document.execCommand('styleWithCSS', false, false);
            if (command === 'bold') document.execCommand('bold');
            else if (command === 'italic') document.execCommand('italic');
            else if (command === 'heading') document.execCommand('formatBlock', false, 'h2');
            else if (command === 'inlineCode') wrapSelection('code', 'code');
            else if (command === 'link') {
              const selection = window.getSelection();
              const url = window.prompt('链接地址', 'https://');
              if (!url) return;
              if (selection && selection.toString()) document.execCommand('createLink', false, url);
              else insertHTML('<a href="' + url.replace(/"/g, '&quot;') + '">链接</a>');
            } else if (command === 'bulletList') document.execCommand('insertUnorderedList');
            else if (command === 'numberedList') document.execCommand('insertOrderedList');
            else if (command === 'blockquote') document.execCommand('formatBlock', false, 'blockquote');
            else if (command === 'taskList') insertHTML('<ul><li><input type="checkbox" contenteditable="false"> 待办</li></ul>');
            else if (command === 'table') insertHTML('<table><thead><tr><th>列 1</th><th>列 2</th></tr></thead><tbody><tr><td>内容</td><td>内容</td></tr></tbody></table>');
            schedule();
          }
          root.querySelectorAll('input[type="checkbox"]').forEach(input => {
            input.contentEditable = 'false';
            if (editable) {
              input.disabled = false;
              input.addEventListener('change', schedule);
            } else {
              input.disabled = true;
            }
          });
          root.addEventListener('input', schedule);
          root.addEventListener('change', schedule);
          root.addEventListener('compositionend', schedule);
          document.addEventListener('selectionchange', caretLine);
          window.addEventListener('scroll', () => {
            const available = Math.max(document.documentElement.scrollHeight - window.innerHeight, 1);
            window.webkit.messageHandlers.documentWeb.postMessage({
              type: 'scroll',
              fraction: Math.min(Math.max(window.scrollY / available, 0), 1)
            });
          }, { passive: true });
          root.addEventListener('keydown', event => {
            if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') {
              event.preventDefault();
              window.webkit.messageHandlers.documentWeb.postMessage({ type: 'save', markdown: serialize() });
            }
          });
          window.kiteEditor = {
            focus: () => root.focus(),
            scrollToFraction: fraction => {
              const available = Math.max(document.documentElement.scrollHeight - window.innerHeight, 1);
              window.scrollTo({ top: fraction * available, behavior: 'auto' });
            },
            scrollToHeading: index => {
              const heading = root.querySelectorAll('h1, h2, h3, h4, h5, h6')[index];
              if (heading) heading.scrollIntoView({ block: 'start', behavior: 'smooth' });
            },
            perform,
            undo: () => { document.execCommand('undo'); schedule(); },
            redo: () => { document.execCommand('redo'); schedule(); },
            serialize: () => serialize()
          };
          syncPlaceholder();
          if (editable) root.focus();
        })();
        """#
    }}

@MainActor
struct KiteMarkdownWebSurface: NSViewRepresentable {
    let controller: KiteMarkdownWebController
    let source: String
    let editable: Bool
    let accessibilityLabel: String
    var scrollFraction: Double?
    var onSourceChange: ((String) -> Void)?
    var onSave: (() -> Void)?
    var onScroll: ((Double) -> Void)?
    var onCaretLine: ((Int) -> Void)?

    init(
        controller: KiteMarkdownWebController,
        source: String,
        editable: Bool,
        accessibilityLabel: String,
        scrollFraction: Double? = nil,
        onSourceChange: ((String) -> Void)? = nil,
        onSave: (() -> Void)? = nil,
        onScroll: ((Double) -> Void)? = nil,
        onCaretLine: ((Int) -> Void)? = nil
    ) {
        self.controller = controller
        self.source = source
        self.editable = editable
        self.accessibilityLabel = accessibilityLabel
        self.scrollFraction = scrollFraction
        self.onSourceChange = onSourceChange
        self.onSave = onSave
        self.onScroll = onScroll
        self.onCaretLine = onCaretLine
    }

    func makeCoordinator() -> KiteMarkdownWebController {
        controller
    }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.userContentController.add(controller, name: "documentWeb")
        configuration.defaultWebpagePreferences.allowsContentJavaScript = true
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = controller
        view.uiDelegate = controller
        view.setAccessibilityIdentifier(
            editable ? "workbench.document.live" : "workbench.document.preview"
        )
        view.setAccessibilityLabel(accessibilityLabel)
        controller.onSourceChange = onSourceChange
        controller.onSave = onSave
        controller.onScroll = onScroll
        controller.onCaretLine = onCaretLine
        controller.attach(view, editable: editable)
        controller.update(source: source, editable: editable)
        return view
    }

    func updateNSView(_ nsView: WKWebView, context: Context) {
        controller.onSourceChange = onSourceChange
        controller.onSave = onSave
        controller.onScroll = onScroll
        controller.onCaretLine = onCaretLine
        controller.update(source: source, editable: editable)
        if let scrollFraction {
            controller.setScrollFraction(scrollFraction)
        }
    }

    static func dismantleNSView(
        _ nsView: WKWebView,
        coordinator: KiteMarkdownWebController
    ) {
        coordinator.detach(nsView)
        nsView.stopLoading()
    }
}

@MainActor
private final class LineNumberRulerView: NSRulerView {
    private weak var textView: NSTextView?

    init(textView: NSTextView) {
        self.textView = textView
        super.init(scrollView: textView.enclosingScrollView, orientation: .verticalRuler)
        clientView = textView
        ruleThickness = kiteTextEditorGutterWidth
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
            contentRect: NSRect(x: 0, y: 0, width: 1320, height: 840),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = documentModel.fileName
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.minSize = NSSize(width: 960, height: 640)
        window.contentViewController = NSHostingController(
            rootView: TextEditorWindowView(
                model: documentModel,
                openCodeLocation: { location in
                    try? TextEditorWindowController.open(
                        path: location.path,
                        capability: capability,
                        focusLine: location.line,
                        focusColumn: location.column,
                        focusLength: location.length
                    )
                }
            )
        )
        super.init(window: window)
        window.delegate = self
        updateTitle()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func open(
        path: String,
        capability: KiteCapabilityClient,
        focusLine: Int? = nil,
        focusColumn: Int? = nil,
        focusLength: Int = 0
    ) throws {
        let normalized = URL(fileURLWithPath: path).standardizedFileURL.path
        if let controller = controllers[normalized] {
            controller.showWindow(nil)
            controller.window?.makeKeyAndOrderFront(nil)
            if let focusLine {
                controller.deferSourceLocation(
                    line: focusLine,
                    column: focusColumn ?? 1,
                    length: focusLength
                )
            }
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let controller = try TextEditorWindowController(path: normalized, capability: capability)
        controllers[normalized] = controller
        controller.showWindow(nil)
        controller.window?.center()
        controller.window?.makeKeyAndOrderFront(nil)
        if let focusLine {
            controller.deferSourceLocation(
                line: focusLine,
                column: focusColumn ?? 1,
                length: focusLength
            )
        }
        NSApp.activate(ignoringOtherApps: true)
    }

    static func saveKeyWindow() {
        KitePreviewWindowController.saveKeyWindow()
    }

    static func showFindInKeyWindow(replace: Bool) {
        KitePreviewWindowController.showFindInKeyWindow(replace: replace)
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

    private func deferSourceLocation(line: Int, column: Int, length: Int) {
        documentModel.deferSourceFocus(line: line, column: column, length: length)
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