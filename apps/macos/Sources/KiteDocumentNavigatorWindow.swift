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

    private init(path: String, kiteModel: KiteModel) throws {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        self.path = canonicalPath
        self.kiteModel = kiteModel
        let documentModel = try TextEditorDocumentModel(
            path: canonicalPath,
            capability: kiteModel.capability
        )
        self.documentModel = documentModel

        let context = Self.navigatorContext(for: canonicalPath, locations: [])
        let navigator = EditorNavigatorModel(
            context: context,
            dataSource: KiteEditorNavigatorDataSource(model: kiteModel)
        )
        self.navigator = navigator

        let root = Self.makeRootView(
            documentModel: documentModel,
            navigator: navigator
        )

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1180, height: 760),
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
        window.minSize = NSSize(width: 900, height: 600)
        window.contentViewController = NSHostingController(rootView: root)
        super.init(window: window)
        window.delegate = self
        window.setFrameAutosaveName("KiteDocumentNavigatorWindow")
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
            rootView: Self.makeRootView(documentModel: model, navigator: navigator)
        )
    }

    private func restoreNavigatorAfterRejectedSwitch() {
        navigator.update(context: currentNavigatorContext())
    }

    private func currentNavigatorContext() -> EditorNavigatorContext {
        Self.navigatorContext(
            for: path,
            locations: navigator.context.locations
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
        locations: [EditorLocation]
    ) -> EditorNavigatorContext {
        let canonicalPath = KiteDocumentWindowPath.canonical(path)
        let fileURL = URL(fileURLWithPath: canonicalPath)
        let parent = fileURL.deletingLastPathComponent().path
        let fileName = fileURL.lastPathComponent
        let activeFile = EditorNavigatorEntry(
            path: canonicalPath,
            isDirectory: false,
            kindLabel: KitePlatform.isMarkdownFile(canonicalPath) ? "Markdown" : "Document"
        )
        return EditorNavigatorContext(
            tool: .document,
            windowTitle: "Document — \(fileName)",
            workingDirectory: parent,
            activeFile: activeFile,
            locations: locations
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
        navigator: EditorNavigatorModel
    ) -> some View {
        EditorNavigatorShell(model: navigator) {
            TextEditorWindowView(
                model: documentModel,
                embedsInWorkbench: true,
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
