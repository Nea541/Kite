import AppKit
import Foundation
import QuickLookUI
import UniformTypeIdentifiers

enum KitePlatform {
    private static let quickLookController = QuickLookController()
    private static let fileCutPasteboardType = NSPasteboard.PasteboardType(
        "dev.kite.file-cut"
    )
    static let fileDragContentType = KiteFileDragProvider.contentType

    @MainActor
    static func open(_ path: String) {
        let url = URL(fileURLWithPath: path)
        let isDirectory = (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
        if isDirectory {
            NSWorkspace.shared.open(url)
            return
        }
        _ = KiteWorkbenchCommandRouter.shared.openDocuments([path])
    }

    @MainActor
    static func openMindmapConversion(_ path: String) {
        KiteMindmapDirectOpen.convertIfNeeded(sourcePath: path) { result in
            switch result {
            case .success(let outputPath):
                KiteMindmapDirectOpen.openInWorkspace(outputPath)
            case .failure(let error):
                KiteMindmapDirectOpen.presentError(error)
            }
        }
    }

    @MainActor
    static func openPreview(_ path: String) {
        do {
            try KitePreviewWindowController.open(path: path)
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = "无法打开预览窗口"
            alert.informativeText = error.localizedDescription
            alert.runModal()
        }
    }

    @MainActor
    static func openTextEditor(_ path: String) {
        if KiteInteractionV2Integration.shared.openDocument(path: path) {
            return
        }
        _ = KiteWorkbenchCommandRouter.shared.openDocuments([path])
    }

    @MainActor
    static func openPreviewEntry(_ path: String) {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory),
              !isDirectory.boolValue else {
            open(path)
            return
        }
        if isMindmapFile(path) {
            KiteMindmapWindowController.open(path: path)
            return
        }
        do {
            try KitePreviewWindowController.open(path: path)
        } catch {
            open(path)
        }
    }

    @MainActor
    static func openWorkspaceEditor(_ path: String, capability: KiteCapabilityClient) {
        do {
            try WorkspaceEditorWindowController.open(path: path, capability: capability)
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = "无法打开工作区编辑器"
            alert.informativeText = error.localizedDescription
            alert.runModal()
        }
    }

    static func isMindmapFile(_ path: String) -> Bool {
        URL(fileURLWithPath: path).pathExtension.lowercased() == "xmind"
    }

    /// Mindmap-only formats that Kite can convert to `.xmind` but does not edit
    /// in place. `.md` is intentionally excluded because opening it normally
    /// should continue to use the Markdown editor.
    static func requiresMindmapConversion(_ path: String) -> Bool {
        let extensionName = URL(fileURLWithPath: path).pathExtension.lowercased()
        return ["mm", "freemind", "opml", "opmlm"].contains(extensionName)
    }

    /// Extensions accepted by the explicit “打开 Mindmap 或文档” file picker.
    /// The exact extension list is used instead of
    /// `UTType` filtering because `.mm` is shared with Objective-C++ sources.
    @MainActor
    static func mindmapOpenExtensions() -> [String] {
        var extensions = [
            "xmind",
            "md", "markdown", "mdx", "mk",
            "txt", "text", "log",
            "docx", "html", "htm",
            "mm", "freemind",
            "opml", "opmlm",
        ]
        let capability = KiteCapabilityClient(core: KiteCore())
        if let formats = try? capability.mindmapFormats() {
            for format in formats where format.supported {
                extensions.append(contentsOf: format.extensions)
            }
        }
        var seen = Set<String>()
        return extensions
            .map { $0.lowercased() }
            .filter { seen.insert($0).inserted }
    }

    static func isMarkdownFile(_ path: String) -> Bool {
        let extensionName = URL(fileURLWithPath: path).pathExtension.lowercased()
        return ["md", "markdown", "mdx", "mk"].contains(extensionName)
    }

    static func isEditableTextFile(_ path: String) -> Bool {
        if isMarkdownFile(path) { return true }
        let extensionName = URL(fileURLWithPath: path).pathExtension.lowercased()
        return [
            "", "txt", "log", "json", "jsonc", "toml", "yaml", "yml",
            "xml", "ini", "conf", "cfg", "properties", "env", "csv", "tsv", "svg",
            "rs", "py", "pyw", "js", "mjs", "cjs", "jsx", "ts", "tsx", "html", "htm",
            "css", "scss", "less", "c", "h", "cc", "cpp", "cxx", "hpp", "hxx", "cs",
            "java", "go", "kt", "kts", "sh", "bash", "zsh", "bat", "cmd", "ps1", "psm1",
            "psd1", "sql", "swift", "lua", "rb", "php", "proto", "cmake", "diff", "patch"
        ].contains(extensionName)
    }

    static func revealInFinder(_ path: String) {
        revealInFinder([path])
    }

    static func revealInFinder(_ paths: [String]) {
        guard !paths.isEmpty else { return }
        NSWorkspace.shared.activateFileViewerSelecting(
            paths.map { URL(fileURLWithPath: $0) }
        )
    }

    @MainActor
    static func showInfo(_ path: String) {
        let escapedPath = path
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        let source = """
        tell application "Finder"
            activate
            open information window of (POSIX file "\(escapedPath)" as alias)
        end tell
        """

        guard let script = NSAppleScript(source: source) else {
            presentInfoError("无法创建 Finder 简介窗口请求。")
            return
        }

        var error: NSDictionary?
        script.executeAndReturnError(&error)
        guard let error else { return }
        let message = error[NSAppleScript.errorMessage] as? String
            ?? "Finder 无法显示此项目的简介。"
        presentInfoError(message)
    }

    @MainActor
    private static func presentInfoError(_ message: String) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "无法显示简介"
        alert.informativeText = message
        alert.runModal()
    }

    static func quickLook(_ path: String) {
        quickLookController.show(path)
    }

    static func copyPath(_ path: String) {
        copyText(path)
    }

    static func copyText(_ text: String) {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    static func writeFilePasteboard(_ paths: [String], cut: Bool) {
        let urls = paths.map { URL(fileURLWithPath: $0) as NSURL }
        guard !urls.isEmpty else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.writeObjects(urls)
        if cut {
            pasteboard.setString("1", forType: fileCutPasteboardType)
        }
    }

    static func filePasteboardPaths() -> [String] {
        let urls = NSPasteboard.general.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [NSURL] ?? []
        return urls.compactMap { $0 as URL }.map(\.path)
    }

    static func filePasteboardIsCut() -> Bool {
        NSPasteboard.general.string(forType: fileCutPasteboardType) == "1"
    }

    static func clearFilePasteboard() {
        NSPasteboard.general.clearContents()
    }

    static func fileDragItemProvider(paths: [String], primaryPath: String) -> NSItemProvider {
        KiteFileDragProvider.makeProvider(paths: paths, primaryPath: primaryPath)
    }

    static func loadDroppedFilePaths(
        from providers: [NSItemProvider],
        completion: @escaping ([String], _ isInternal: Bool) -> Void
    ) {
        loadDropProvider(
            providers,
            index: 0,
            paths: [],
            isInternal: false,
            completion: completion
        )
    }

    private static func loadDropProvider(
        _ providers: [NSItemProvider],
        index: Int,
        paths: [String],
        isInternal: Bool,
        completion: @escaping ([String], _ isInternal: Bool) -> Void
    ) {
        guard index < providers.count else {
            var seen = Set<String>()
            let uniquePaths = paths.filter { seen.insert($0).inserted }
            DispatchQueue.main.async {
                completion(uniquePaths, isInternal)
            }
            return
        }

        let provider = providers[index]
        let finish: ([String], Bool) -> Void = { loadedPaths, internalDrop in
            loadDropProvider(
                providers,
                index: index + 1,
                paths: paths + loadedPaths,
                isInternal: isInternal || internalDrop,
                completion: completion
            )
        }

        if provider.hasItemConformingToTypeIdentifier(fileDragContentType.identifier) {
            KiteFileDragProvider.loadInternalPaths(from: provider) { loadedPaths in
                DispatchQueue.main.async {
                    finish(loadedPaths ?? [], true)
                }
            }
            return
        }

        provider.loadItem(
            forTypeIdentifier: UTType.fileURL.identifier,
            options: nil
        ) { item, _ in
            let path: String?
            if let url = item as? URL {
                path = url.path
            } else if let url = item as? NSURL {
                path = url.path
            } else if let data = item as? Data,
                      let url = URL(dataRepresentation: data, relativeTo: nil) {
                path = url.path
            } else {
                path = nil
            }
            DispatchQueue.main.async {
                finish(path.map { [$0] } ?? [], false)
            }
        }
    }

    static func chooseDirectory(prompt: String) -> String? {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = true
        panel.prompt = prompt
        return panel.runModal() == .OK ? panel.url?.path : nil
    }

    static func chooseContextPaths(prompt: String) -> [String] {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        panel.canCreateDirectories = false
        panel.prompt = prompt
        return panel.runModal() == .OK ? panel.urls.map(\.path) : []
    }

    static func share(_ path: String) {
        share([path])
    }

    static func share(_ paths: [String]) {
        guard !paths.isEmpty else { return }
        guard let view = NSApp.keyWindow?.contentView else { return }
        let picker = NSSharingServicePicker(
            items: paths.map { URL(fileURLWithPath: $0) }
        )
        picker.show(relativeTo: NSRect(x: 0, y: 0, width: 1, height: 1), of: view, preferredEdge: .minY)
    }

    static func moveToTrash(_ path: String) throws {
        try FileManager.default.trashItem(at: URL(fileURLWithPath: path), resultingItemURL: nil)
    }

    static func promptForName(title: String, message: String, defaultValue: String) -> String? {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "确定")
        alert.addButton(withTitle: "取消")

        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        field.stringValue = defaultValue
        field.placeholderString = "名称"
        alert.accessoryView = field
        alert.window.initialFirstResponder = field

        guard alert.runModal() == .alertFirstButtonReturn else {
            return nil
        }
        return field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func createFolder(in directory: String, name: String) throws {
        try validateName(name)
        let url = URL(fileURLWithPath: directory).appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
    }

    static func createFile(in directory: String, name: String) throws {
        try validateName(name)
        let url = URL(fileURLWithPath: directory).appendingPathComponent(name, isDirectory: false)
        try Data().write(to: url, options: .withoutOverwriting)
    }

    static func rename(_ path: String, to name: String) throws {
        try validateName(name)
        let source = URL(fileURLWithPath: path)
        let destination = source.deletingLastPathComponent().appendingPathComponent(name)
        try FileManager.default.moveItem(at: source, to: destination)
    }

    static func canModify(_ path: String) -> Bool {
        URL(fileURLWithPath: path).standardizedFileURL.path != "/"
    }

    static func canCompress(_ path: String) -> Bool {
        let url = URL(fileURLWithPath: path).standardizedFileURL
        return canModify(path) && url.deletingLastPathComponent().path != url.path
    }

    static func archiveFormat(_ path: String) -> String? {
        let name = URL(fileURLWithPath: path).lastPathComponent.lowercased()
        if name.hasSuffix(".zip") {
            return "zip"
        }
        if name.hasSuffix(".tar.gz") || name.hasSuffix(".tgz") {
            return "tar.gz"
        }
        return nil
    }

    static var canSetDefaultFolderHandler: Bool {
        if #available(macOS 26.0, *) {
            return false
        }
        return true
    }

    static func setKiteAsDefaultFileViewer() async throws {
        guard let bundleIdentifier = Bundle.main.bundleIdentifier else {
            throw platformError("无法读取 Kite 的应用标识。")
        }

        try setGlobalFileViewer(bundleIdentifier)
        if canSetDefaultFolderHandler {
            try await NSWorkspace.shared.setDefaultApplication(
                at: Bundle.main.bundleURL,
                toOpen: .folder
            )
        }
    }

    static func restoreFinderAsDefaultFileViewer() async throws {
        try setGlobalFileViewer(nil)

        guard canSetDefaultFolderHandler else { return }
        let finder = URL(
            fileURLWithPath: "/System/Library/CoreServices/Finder.app",
            isDirectory: true
        )
        try await NSWorkspace.shared.setDefaultApplication(at: finder, toOpen: .folder)
    }

    private static func setGlobalFileViewer(_ bundleIdentifier: String?) throws {
        let key = "NSFileViewer" as CFString
        CFPreferencesSetValue(
            key,
            bundleIdentifier as CFString?,
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost
        )
        let synchronized = CFPreferencesSynchronize(
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost
        )
        let current = CFPreferencesCopyValue(
            key,
            kCFPreferencesAnyApplication,
            kCFPreferencesCurrentUser,
            kCFPreferencesAnyHost
        ) as? String

        guard synchronized, current == bundleIdentifier else {
            throw platformError("未能写入 macOS 的文件查看器设置。")
        }
    }

    private static func platformError(_ message: String) -> NSError {
        NSError(
            domain: "KitePlatform",
            code: 3,
            userInfo: [NSLocalizedDescriptionKey: message]
        )
    }

    private static func validateName(_ name: String) throws {
        guard !name.isEmpty, name != ".", name != "..", !name.contains("/") else {
            throw NSError(
                domain: "KitePlatform",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "请输入有效名称。名称不能包含斜杠。"]
            )
        }
    }
}

private final class QuickLookController: NSObject, QLPreviewPanelDataSource, QLPreviewPanelDelegate {
    private var currentURL: URL?

    func show(_ path: String) {
        currentURL = URL(fileURLWithPath: path)
        guard let panel = QLPreviewPanel.shared() else { return }
        panel.dataSource = self
        panel.delegate = self
        panel.makeKeyAndOrderFront(nil)
    }

    func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int {
        currentURL == nil ? 0 : 1
    }

    func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> QLPreviewItem! {
        currentURL as NSURL?
    }
}
