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

        let root = Self.makeRootView(
            documentModel: documentModel,
            navigator: navigator,
            agentModel: agentModel,
            uiState: uiState
        )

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
        window.contentViewController = NSHostingController(rootView: root)
        super.init(window: window)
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

    static func open(path: String, model: KiteModel) -> Bool {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        guard !canonicalPath.isEmpty else {
            model.errorMessage = "路径无效。"
            return false
        }
        if let existing = controllers.value(for: canonicalPath) {
            existing.focus()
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
            return true
        } catch {
            model.errorMessage = error.localizedDescription
            return false
        }
    }

    static func saveKeyWindow() -> Bool {
        guard let controller = keyWindowController() else { return false }
        return controller.documentModel.save()
    }

    static func saveAsKeyWindow() -> Bool {
        guard let controller = keyWindowController() else { return false }
        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = controller.documentModel.fileName
        guard panel.runModal() == .OK, let url = panel.url else { return true }
        return controller.documentModel.saveAs(to: url)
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

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard let action = closeAction() else { return false }
        guard documentModel.close(discardDirty: action == .discardAndClose) else {
            presentCloseError(documentModel.message)
            return false
        }
        return true
    }

    func windowWillClose(_ notification: Notification) {
        Self.controllers.remove(for: path) { $0 === self }
    }

    private func configureNavigatorCallbacks() {
        navigator.onOpenEntry = { [weak self] entry in
            guard let self, !entry.isDirectory else { return }
            switch KiteInspectorRouting.openRoute(path: entry.path, isDirectory: false) {
            case .mindmap:
                KiteMindmapWindowController.open(path: entry.path)
            case .document:
                self.switchDocument(to: entry.path)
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
                self.switchDocument(to: targetPath)
            } else {
                _ = KiteInteractionV2Integration.shared.route(request)
                navigator.update(context: self.currentNavigatorContext())
            }
        }
    }

    private func switchDocument(to targetPath: String) {
        let canonicalTarget = KiteDocumentWindowPath.canonical(targetPath)
        guard !canonicalTarget.isEmpty else {
            restoreNavigatorAfterRejectedSwitch()
            return
        }
        guard canonicalTarget != path else {
            restoreNavigatorAfterRejectedSwitch()
            return
        }

        if let existing = Self.controllers.value(for: canonicalTarget), existing !== self {
            existing.focus()
            restoreNavigatorAfterRejectedSwitch()
            return
        }

        let action: ReplacementAction
        if documentModel.isDirty {
            guard let choice = askForDirtyReplacement() else {
                restoreNavigatorAfterRejectedSwitch()
                return
            }
            action = choice
        } else {
            action = .saveAndClose
        }

        let nextModel: TextEditorDocumentModel
        do {
            nextModel = try TextEditorDocumentModel(
                path: canonicalTarget,
                capability: kiteModel.capability
            )
        } catch {
            kiteModel.errorMessage = error.localizedDescription
            restoreNavigatorAfterRejectedSwitch()
            return
        }

        guard documentModel.close(discardDirty: action == .discardAndClose) else {
            _ = nextModel.close(discardDirty: true)
            presentCloseError(documentModel.message)
            restoreNavigatorAfterRejectedSwitch()
            return
        }

        let previousPath = path
        Self.controllers.remove(for: previousPath) { $0 === self }
        path = canonicalTarget
        documentModel = nextModel
        Self.controllers.register(self, for: canonicalTarget)
        installDocument(nextModel, at: canonicalTarget)
    }

    private func askForDirtyReplacement() -> ReplacementAction? {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "有未保存的更改"
        alert.informativeText = "切换文档前需要处理当前修改。"
        alert.addButton(withTitle: "保存并切换")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃更改")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            guard documentModel.save() else {
                presentCloseError(documentModel.message)
                return nil
            }
            return .saveAndClose
        case .alertThirdButtonReturn:
            return .discardAndClose
        default:
            return nil
        }
    }

    private func closeAction() -> ReplacementAction? {
        guard documentModel.isDirty else { return .saveAndClose }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "有未保存的更改"
        alert.informativeText = "关闭窗口会丢失当前修改。"
        alert.addButton(withTitle: "保存并关闭")
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃更改")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            guard documentModel.save() else {
                presentCloseError(documentModel.message)
                return nil
            }
            return .saveAndClose
        case .alertThirdButtonReturn:
            return .discardAndClose
        default:
            return nil
        }
    }

    private func installDocument(_ model: TextEditorDocumentModel, at path: String) {
        let context = currentNavigatorContext()
        navigator.update(context: context)
        window?.title = context.windowTitle
        window?.representedURL = URL(fileURLWithPath: path)
        window?.contentViewController = NSHostingController(
            rootView: Self.makeRootView(
                documentModel: model,
                navigator: navigator,
                agentModel: agentModel,
                uiState: uiState
            )
        )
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

    private static func makeRootView(
        documentModel: TextEditorDocumentModel,
        navigator: EditorNavigatorModel,
        agentModel: KiteAgentPanelModel,
        uiState: DocumentWindowUIState
    ) -> some View {
        EditorNavigatorShell(
            model: navigator,
            usesDocumentPathHeader: true
        ) {
            TextEditorWindowView(
                model: documentModel,
                embedsInWorkbench: true,
                minimumWorkspaceWidth: 680,
                documentAgent: agentModel,
                agentFolderPath: navigator.context.workingDirectory,
                uiState: uiState,
                saveAsHandler: { [weak documentModel] in
                    guard let documentModel else { return }
                    let panel = NSSavePanel()
                    panel.canCreateDirectories = true
                    panel.nameFieldStringValue = documentModel.fileName
                    guard panel.runModal() == .OK, let url = panel.url else { return }
                    _ = documentModel.saveAs(to: url)
                }
            )
        }
    }
}
