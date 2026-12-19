import AppKit
import SwiftUI

@MainActor
final class KiteDocumentNavigatorWindowController: NSWindowController, NSWindowDelegate {
    private enum ReplacementAction {
        case saveAndClose
        case discardAndClose
    }

    private static var controllers = KiteDocumentWindowRegistry<KiteDocumentNavigatorWindowController>()

    private var path: String
    private var documentModel: TextEditorDocumentModel
    private var tabs: [KiteStandaloneDocumentTab]
    private var activeTabID: UUID
    private let navigator: EditorNavigatorModel
    private let kiteModel: KiteModel
    private let agentModel: KiteAgentPanelModel
    private let uiState = DocumentWindowUIState()

    private init(path: String, kiteModel: KiteModel) throws {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        self.path = canonicalPath
        self.kiteModel = kiteModel
        let documentModel = try TextEditorDocumentModel(
            path: canonicalPath,
            capability: kiteModel.capability
        )
        self.documentModel = documentModel
        let initialTab = KiteStandaloneDocumentTab(path: canonicalPath, model: documentModel)
        self.tabs = [initialTab]
        self.activeTabID = initialTab.id
        let agentModel = KiteAgentPanelModel.shared
        self.agentModel = agentModel

        let context = Self.navigatorContext(
            for: canonicalPath,
            locations: [],
            projectRoot: kiteModel.capability.gitRepositoryRoot(path: canonicalPath)
        )
        let navigator = EditorNavigatorModel(
            context: context,
            dataSource: KiteEditorNavigatorDataSource(model: kiteModel)
        )
        self.navigator = navigator

        let initialSize = Self.preferredWindowSize()
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: initialSize),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = context.windowTitle
        window.representedURL = URL(fileURLWithPath: canonicalPath)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.minSize = Self.minimumWindowSize(for: initialSize)
        window.contentMinSize = NSSize(width: 1080, height: 680)
        super.init(window: window)
        window.contentViewController = NSHostingController(rootView: makeRootView())
        window.delegate = self
        window.setFrameAutosaveName("KiteDocumentNavigatorWindow.v2")
        if window.frame.width < 1180 || window.frame.height < 720 {
            window.setContentSize(initialSize)
        }
        window.center()

        configureNavigatorCallbacks()
    }

    required init?(coder: NSCoder) {
        fatalError("KiteDocumentNavigatorWindowController is created in code")
    }

    static func open(
        path: String,
        model: KiteModel,
        focusLine: Int? = nil,
        focusColumn: Int? = nil
    ) -> Bool {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        guard !canonicalPath.isEmpty else {
            model.errorMessage = "路径无效。"
            return false
        }
        if let existing = controller(containing: canonicalPath) {
            existing.activateTab(containing: canonicalPath)
            existing.focus()
            if let focusLine {
                DispatchQueue.main.async {
                    existing.deferSourceLocation(line: focusLine, column: focusColumn ?? 1)
                }
            }
            return true
        }
        do {
            let controller = try KiteDocumentNavigatorWindowController(
                path: canonicalPath,
                kiteModel: model
            )
            controllers.register(controller, for: canonicalPath)
            controller.showWindow(nil)
            controller.focus()
            if let focusLine {
                DispatchQueue.main.async {
                    controller.deferSourceLocation(line: focusLine, column: focusColumn ?? 1)
                }
            }
            return true
        } catch {
            model.errorMessage = Self.userFacingOpenError(error)
            return false
        }
    }

    static func goToDefinitionInKeyWindow() -> Bool {
        guard let controller = keyWindowController() else { return false }
        controller.documentModel.requestDefinitionAtCursor()
        return true
    }

    static func saveKeyWindow() -> Bool {
        guard let controller = keyWindowController() else { return false }
        return controller.documentModel.save()
    }

    static func saveAsKeyWindow() -> Bool {
        guard let controller = keyWindowController() else { return false }
        return controller.saveActiveDocumentAs()
    }

    static func showFindInKeyWindow(replace: Bool) -> Bool {
        guard let controller = keyWindowController() else { return false }
        if replace {
            controller.documentModel.showReplacePanel()
        } else {
            controller.documentModel.showFindPanel()
        }
        return true
    }

    private static func controller(
        containing path: String
    ) -> KiteDocumentNavigatorWindowController? {
        if let direct = controllers.value(for: path) {
            return direct
        }
        return controllers.allValues.first { $0.hasTab(at: path) }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard !tabs.isEmpty else { return true }
        guard let action = closeWindowAction() else { return false }
        for tab in tabs {
            guard tab.model.close(discardDirty: action == .discardAndClose) else {
                presentCloseError(tab.model.message)
                return false
            }
        }
        return true
    }

    func windowWillClose(_ notification: Notification) {
        for tab in tabs {
            Self.controllers.remove(for: tab.path) { $0 === self }
        }
    }

    private func configureNavigatorCallbacks() {
        navigator.onOpenEntry = { [weak self] entry in
            guard let self, !entry.isDirectory else { return }
            switch KiteInspectorRouting.openRoute(path: entry.path, isDirectory: false) {
            case .mindmap:
                KiteMindmapWindowController.open(path: entry.path)
            case .document:
                self.openDocumentTab(at: entry.path)
            case .browseDirectory, .systemDefault:
                KitePlatform.open(entry.path)
            }
        }
        navigator.onOpenDirectory = { [weak self] entry in
            self?.navigator.locate(.directory(entry.path))
        }
        navigator.onRouteRequested = { [weak self, weak navigator] request in
            guard let self, let navigator else { return }
            if request.route.tool == .document,
               let targetPath = Self.routePath(request.route) {
                self.openDocumentTab(at: targetPath)
            } else {
                _ = KiteInteractionV2Integration.shared.route(request)
                navigator.update(context: self.currentNavigatorContext())
            }
        }
    }

    private func hasTab(at path: String) -> Bool {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        return tabs.contains { $0.path == canonicalPath }
    }

    @discardableResult
    private func activateTab(containing path: String) -> Bool {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        guard let tab = tabs.first(where: { $0.path == canonicalPath }) else {
            return false
        }
        activateTab(tab.id)
        return true
    }

    private func openDocumentTab(at targetPath: String) {
        let canonicalTarget = KiteDocumentWindowPath.canonical(targetPath)
        guard !canonicalTarget.isEmpty else {
            restoreNavigatorAfterRejectedSwitch()
            return
        }
        if activateTab(containing: canonicalTarget) {
            return
        }

        if let existing = Self.controller(containing: canonicalTarget), existing !== self {
            existing.activateTab(containing: canonicalTarget)
            existing.focus()
            restoreNavigatorAfterRejectedSwitch()
            return
        }

        let nextModel: TextEditorDocumentModel
        do {
            nextModel = try TextEditorDocumentModel(
                path: canonicalTarget,
                capability: kiteModel.capability
            )
        } catch {
            kiteModel.errorMessage = Self.userFacingOpenError(error)
            restoreNavigatorAfterRejectedSwitch()
            return
        }

        let tab = KiteStandaloneDocumentTab(path: canonicalTarget, model: nextModel)
        tabs.append(tab)
        Self.controllers.register(self, for: canonicalTarget)
        activateTab(tab.id)
    }

    private func activateTab(_ id: UUID) {
        guard let tab = tabs.first(where: { $0.id == id }) else { return }
        activeTabID = tab.id
        path = tab.path
        documentModel = tab.model
        installActiveDocument()
    }

    private func closeTab(_ id: UUID) {
        guard let index = tabs.firstIndex(where: { $0.id == id }) else { return }
        let tab = tabs[index]
        guard let action = askForDirtyClose(tab) else { return }
        guard tab.model.close(discardDirty: action == .discardAndClose) else {
            presentCloseError(tab.model.message)
            return
        }
        Self.controllers.remove(for: tab.path) { $0 === self }
        tabs.remove(at: index)

        guard !tabs.isEmpty else {
            window?.close()
            return
        }
        if activeTabID == id {
            let next = tabs[min(index, tabs.count - 1)]
            activeTabID = next.id
            path = next.path
            documentModel = next.model
        }
        installActiveDocument()
    }

    private func chooseDocumentTab() {
        let panel = NSOpenPanel()
        panel.title = "打开文档标签页"
        panel.prompt = "打开"
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = true
        guard panel.runModal() == .OK else { return }
        for url in panel.urls {
            switch KiteInspectorRouting.openRoute(path: url.path, isDirectory: false) {
            case .document:
                openDocumentTab(at: url.path)
            case .mindmap:
                KiteMindmapWindowController.open(path: url.path)
            case .browseDirectory, .systemDefault:
                KitePlatform.open(url.path)
            }
        }
    }

    private func askForDirtyClose(_ tab: KiteStandaloneDocumentTab) -> ReplacementAction? {
        guard tab.isDirty else { return .saveAndClose }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "有未保存的更改"
        alert.informativeText = "“\(tab.title)”包含未保存的修改。"
        alert.addButton(withTitle: "保存并关闭")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃更改")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            guard tab.model.save() else {
                presentCloseError(tab.model.message)
                return nil
            }
            return .saveAndClose
        case .alertThirdButtonReturn:
            return .discardAndClose
        default:
            return nil
        }
    }

    private func closeWindowAction() -> ReplacementAction? {
        let dirtyTabs = tabs.filter(\.isDirty)
        guard !dirtyTabs.isEmpty else { return .saveAndClose }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "有未保存的文档"
        alert.informativeText = "\(dirtyTabs.count) 个标签页包含未保存的修改。"
        alert.addButton(withTitle: "全部保存并关闭")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "全部放弃")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            for tab in dirtyTabs {
                guard tab.model.save() else {
                    presentCloseError(tab.model.message)
                    return nil
                }
            }
            return .saveAndClose
        case .alertThirdButtonReturn:
            return .discardAndClose
        default:
            return nil
        }
    }

    private func installActiveDocument() {
        let context = currentNavigatorContext()
        navigator.update(context: context)
        window?.title = context.windowTitle
        window?.representedURL = URL(fileURLWithPath: path)
        window?.contentViewController = NSHostingController(rootView: makeRootView())
    }

    private func restoreNavigatorAfterRejectedSwitch() {
        navigator.update(context: currentNavigatorContext())
    }

    private func currentNavigatorContext() -> EditorNavigatorContext {
        Self.navigatorContext(
            for: path,
            locations: navigator.context.locations,
            projectRoot: kiteModel.capability.gitRepositoryRoot(path: path)
        )
    }

    private func focus() {
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func deferSourceLocation(line: Int, column: Int) {
        documentModel.deferSourceFocus(line: line, column: column)
    }

    private func presentCloseError(_ message: String) {
        let error = NSAlert()
        error.alertStyle = .critical
        error.messageText = "无法关闭文档"
        error.informativeText = message
        error.runModal()
    }

    private static func keyWindowController() -> KiteDocumentNavigatorWindowController? {
        guard let keyWindow = NSApp.keyWindow,
              let controller = controllers.allValues.first(where: { $0.window === keyWindow }) else {
            return nil
        }
        return controller
    }

    private static func navigatorContext(
        for path: String,
        locations: [EditorLocation],
        projectRoot: String?
    ) -> EditorNavigatorContext {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        let fileURL = URL(fileURLWithPath: canonicalPath)
        let parent = fileURL.deletingLastPathComponent().path
        let workingDirectory = projectRoot.flatMap {
            $0.isEmpty ? nil : EditorPath.canonical($0)
        } ?? parent
        let fileName = fileURL.lastPathComponent
        let activeFile = EditorNavigatorEntry(
            path: canonicalPath,
            isDirectory: false,
            kindLabel: KitePlatform.isMarkdownFile(canonicalPath) ? "Markdown" : "Document"
        )
        return EditorNavigatorContext(
            tool: .document,
            windowTitle: fileName,
            workingDirectory: workingDirectory,
            activeFile: activeFile,
            locations: locations
        )
    }

    private static func preferredWindowSize() -> NSSize {
        let visible = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let width = min(max(1320, visible.width * 0.78), max(960, visible.width - 64))
        let height = min(max(820, visible.height * 0.80), max(680, visible.height - 64))
        return NSSize(width: floor(width), height: floor(height))
    }

    private static func minimumWindowSize(for initialSize: NSSize) -> NSSize {
        NSSize(
            width: min(1180, max(980, initialSize.width - 160)),
            height: min(740, max(640, initialSize.height - 120))
        )
    }

    private static func routePath(_ route: EditorWindowRoute) -> String? {
        if let path = route.instanceKey.pathValue, !path.isEmpty {
            return path
        }
        return route.contextPath
    }

    private static func userFacingOpenError(_ error: Error) -> String {
        guard let failure = error as? KiteCapabilityFailure else {
            return error.localizedDescription
        }
        if failure.code == "document_read_only" {
            return "该文件不支持在 Kite 中编辑。"
        }
        return failure.message.isEmpty ? "无法打开文件。" : failure.message
    }

    @discardableResult
    private func saveActiveDocumentAs() -> Bool {
        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = documentModel.fileName
        guard panel.runModal() == .OK, let url = panel.url else { return true }

        let previousPath = path
        guard documentModel.saveAs(to: url) else { return false }
        let nextPath = KiteDocumentWindowPath.canonical(documentModel.document.path)
        path = nextPath
        Self.controllers.remove(for: previousPath) { $0 === self }
        Self.controllers.register(self, for: nextPath)
        window?.representedURL = URL(fileURLWithPath: nextPath)
        window?.title = URL(fileURLWithPath: nextPath).lastPathComponent
        return true
    }

    private func makeRootView() -> some View {
        EditorNavigatorShell(
            model: navigator,
            usesDocumentPathHeader: true,
            documentTopBar: { [weak self] context in
                guard let self else { return AnyView(EmptyView()) }
                return AnyView(
                    KiteDocumentTabBar(
                        tabs: self.tabs,
                        activeTabID: self.activeTabID,
                        reservesTrafficLightSpace: !context.isSidebarVisible,
                        showsSidebarToggle: !context.isSidebarVisible,
                        toggleSidebar: context.toggleSidebar,
                        activate: { [weak self] id in self?.activateTab(id) },
                        close: { [weak self] id in self?.closeTab(id) },
                        add: { [weak self] in self?.chooseDocumentTab() }
                    )
                )
            }
        ) {
            TextEditorWindowView(
                model: documentModel,
                embedsInWorkbench: true,
                minimumWorkspaceWidth: 680,
                documentAgent: agentModel,
                agentFolderPath: navigator.context.workingDirectory,
                uiState: uiState,
                saveAsHandler: { [weak self] in _ = self?.saveActiveDocumentAs() },
                openCodeLocation: { [weak self] location in
                    guard let self else { return }
                    _ = KiteDocumentNavigatorWindowController.open(
                        path: location.path,
                        model: self.kiteModel,
                        focusLine: location.line,
                        focusColumn: location.column
                    )
                }
            )
        }
        .ignoresSafeArea(.container, edges: .top)
    }
}
