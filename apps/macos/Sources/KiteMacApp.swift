import AppKit
import Combine
import CoreServices
import SwiftUI

extension Notification.Name {
    static let kiteOpenFolders = Notification.Name("KiteOpenFolders")
    static let kiteRevealItems = Notification.Name("KiteRevealItems")
}

@MainActor
final class KiteOpenRequestRouter {
    static let shared = KiteOpenRequestRouter()

    private var pendingFolderPaths: [String] = []
    private var pendingRevealPaths: [String] = []

    func enqueue(urls: [URL]) {
        var folderPaths: [String] = []
        var revealPaths: [String] = []

        for url in urls where url.isFileURL {
            let values = try? url.resourceValues(forKeys: [.isDirectoryKey])
            if values?.isDirectory == true {
                folderPaths.append(url.path)
            } else {
                revealPaths.append(url.path)
            }
        }

        if !folderPaths.isEmpty {
            pendingFolderPaths.append(contentsOf: folderPaths)
            NotificationCenter.default.post(name: .kiteOpenFolders, object: nil)
        }
        if !revealPaths.isEmpty {
            pendingRevealPaths.append(contentsOf: revealPaths)
            NotificationCenter.default.post(name: .kiteRevealItems, object: nil)
        }
    }

    func enqueueReveal(urls: [URL]) {
        let paths = urls.filter(\.isFileURL).map(\.path)
        guard !paths.isEmpty else { return }
        pendingRevealPaths.append(contentsOf: paths)
        NotificationCenter.default.post(name: .kiteRevealItems, object: nil)
    }

    func drainFolders() -> [String] {
        defer { pendingFolderPaths.removeAll() }
        return pendingFolderPaths
    }

    func drainRevealItems() -> [String] {
        defer { pendingRevealPaths.removeAll() }
        return pendingRevealPaths
    }
}

@MainActor
final class KiteAppleEventRouter: NSObject {
    static let shared = KiteAppleEventRouter()

    @objc
    func handleShow(
        _ event: NSAppleEventDescriptor,
        reply: NSAppleEventDescriptor
    ) {
        let urls = Self.fileURLs(in: event)
        guard !urls.isEmpty else { return }
        NSApp.activate(ignoringOtherApps: true)
        KiteOpenRequestRouter.shared.enqueueReveal(urls: urls)
    }

    private static func fileURLs(in event: NSAppleEventDescriptor) -> [URL] {
        guard let directObject = event.paramDescriptor(forKeyword: keyDirectObject) else {
            return []
        }
        if directObject.numberOfItems == 0 {
            return [directObject.fileURLValue].compactMap { $0 }
        }
        return (1...directObject.numberOfItems).compactMap {
            directObject.atIndex($0)?.fileURLValue
        }
    }

    static let finderEventClass = fourCharacterCode("FNDR")
    static let finderShowEvent = fourCharacterCode("show")

    private static func fourCharacterCode(_ value: String) -> AEEventClass {
        AEEventClass(value.utf8.reduce(0) { ($0 << 8) | UInt32($1) })
    }
}

@MainActor
final class KiteAppDelegate: NSObject, NSApplicationDelegate {
    weak var model: KiteModel?
    private weak var lastKeyWindow: NSWindow?

    func applicationWillFinishLaunching(_ notification: Notification) {
        NSWindow.allowsAutomaticWindowTabbing = true
        let manager = NSAppleEventManager.shared()
        let router = KiteAppleEventRouter.shared
        manager.setEventHandler(
            router,
            andSelector: #selector(KiteAppleEventRouter.handleShow(_:reply:)),
            forEventClass: AEEventClass(kAEMiscStandards),
            andEventID: AEEventID(kAEMakeObjectsVisible)
        )
        manager.setEventHandler(
            router,
            andSelector: #selector(KiteAppleEventRouter.handleShow(_:reply:)),
            forEventClass: KiteAppleEventRouter.finderEventClass,
            andEventID: AEEventID(KiteAppleEventRouter.finderShowEvent)
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowDidBecomeKey(_:)),
            name: NSWindow.didBecomeKeyNotification,
            object: nil
        )
    }

    @objc
    private func windowDidBecomeKey(_ notification: Notification) {
        guard let window = notification.object as? NSWindow,
              isTrackableWindow(window) else { return }
        lastKeyWindow = window
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        NSApp.activate(ignoringOtherApps: true)

        var directories: [URL] = []
        var documents: [String] = []
        for url in urls where url.isFileURL {
            let isDirectory = (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
            if isDirectory {
                directories.append(url)
            } else {
                documents.append(url.path)
            }
        }

        if !directories.isEmpty {
            KiteOpenRequestRouter.shared.enqueue(urls: directories)
        }
        _ = KiteWorkbenchCommandRouter.shared.openDocuments(documents)
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if let model {
            let idleRestart = model.takeAutomaticIdleUpdateRestartRequest()
            if idleRestart && model.hasVisibleApplicationWindowForTermination() {
                return .terminateCancel
            }
        }
        guard KiteMindmapWindowController.confirmTermination() else {
            return .terminateCancel
        }
        guard KiteWorkbenchCommandRouter.shared.confirmApplicationTermination() else {
            return .terminateCancel
        }
        guard KiteMindmapWindowController.closeSessionsForTermination() else {
            return .terminateCancel
        }
        guard KitePreviewWindowController.prepareForTermination() else {
            return .terminateCancel
        }
        if model?.beginAutomaticUpdateForTermination() == true {
            return .terminateLater
        }
        return .terminateNow
    }

    func applicationShouldOpenUntitledFile(_ sender: NSApplication) -> Bool {
        !sender.windows.contains { isReopenableWindow($0) }
    }

    func applicationShouldHandleReopen(
        _ sender: NSApplication,
        hasVisibleWindows _: Bool
    ) -> Bool {
        if let lastKeyWindow, isReopenableWindow(lastKeyWindow) {
            focus(lastKeyWindow)
            return false
        }
        if let frontmost = sender.orderedWindows.first(where: isReopenableWindow) {
            focus(frontmost)
            return false
        }
        if KiteAgentWindowController.reopenForDockActivation() {
            return false
        }
        if KiteMindmapWindowController.reopenForDockActivation() {
            return false
        }
        return true
    }

    private func focus(_ window: NSWindow) {
        if window.isMiniaturized {
            window.deminiaturize(nil)
        }
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func isTrackableWindow(_ window: NSWindow) -> Bool {
        window.windowNumber != 0
            && window.styleMask.contains(.titled)
            && window.canBecomeMain
            && window.level == .normal
            && window.sheetParent == nil
            && !window.isSheet
    }

    private func isReopenableWindow(_ window: NSWindow) -> Bool {
        isTrackableWindow(window) && (window.isVisible || window.isMiniaturized)
    }

    func applicationWillTerminate(_ notification: Notification) {
        KiteGlobalCaptureHotkey.shared.unregister()
        KiteMindmapWindowController.prepareForTermination()
    }
}

@MainActor
private enum KiteAcceptanceLaunchGate {
    static var didStart = false
}

@MainActor
@main
struct KiteMacApp: App {
    @StateObject private var model = KiteModel()
    @NSApplicationDelegateAdaptor(KiteAppDelegate.self) private var appDelegate

    var body: some Scene {
        WindowGroup {
            Group {
                if ProcessInfo.processInfo.environment["KITE_MINDMAP_ACCEPTANCE"] != nil {
                    Color(red: 0.075, green: 0.078, blue: 0.082)
                        .ignoresSafeArea()
                } else {
                    KiteWorkbenchShell(model: model) {
                        ContentView(model: model)
                    }
                }
            }
                .preferredColorScheme(preferredColorScheme)
                .onAppear {
                    if let delegate = NSApp.delegate as? KiteAppDelegate {
                        delegate.model = model
                    }
                    model.openExternalFolders(KiteOpenRequestRouter.shared.drainFolders())
                    model.revealExternalItems(KiteOpenRequestRouter.shared.drainRevealItems())
                    Task { @MainActor in
                        await Task.yield()
                        KiteGlobalCaptureHotkey.shared.register {
                            model.beginCapture()
                        }
                    }
                    Task { @MainActor in
                        await Task.yield()
                        KitePermissionsOnboardingWindowController.presentIfNeeded()
                        let environment = ProcessInfo.processInfo.environment
                        let arguments = ProcessInfo.processInfo.arguments
                        if let mode = environment["KITE_MINDMAP_ACCEPTANCE"],
                           let path = environment["KITE_MINDMAP_ACCEPTANCE_PATH"] {
                            // SwiftUI may restore more than one WindowGroup window.
                            // The acceptance launch must drive exactly one scenario.
                            guard !KiteAcceptanceLaunchGate.didStart else { return }
                            KiteAcceptanceLaunchGate.didStart = true
                            switch mode {
                            case "editor-restore":
                                guard let secondary = environment["KITE_MINDMAP_ACCEPTANCE_SECONDARY_PATH"],
                                      let tertiary = environment["KITE_MINDMAP_ACCEPTANCE_TERTIARY_PATH"],
                                      let missing = environment["KITE_MINDMAP_ACCEPTANCE_MISSING_PATH"] else {
                                    KiteAcceptanceCapture.fail("editor-restore requires secondary, tertiary, and missing paths")
                                }
                                KiteMindmapWindowController.runRestoreScenario(
                                    primaryPath: path,
                                    secondaryPath: secondary,
                                    tertiaryPath: tertiary,
                                    missingPath: missing
                                )
                                KiteMindmapWindowController.scheduleAcceptanceCaptureForFrontmost()
                            case "editor", "editor-tabs", "editor-tabs-3", "editor-sheet", "editor-edit", "editor-full", "editor-advanced":
                                KiteMindmapWindowController.open(path: path)
                                if (mode == "editor-tabs" || mode == "editor-tabs-3"),
                                   let secondary = environment["KITE_MINDMAP_ACCEPTANCE_SECONDARY_PATH"] {
                                    KiteMindmapWindowController.open(path: secondary)
                                }
                                let tertiary = environment["KITE_MINDMAP_ACCEPTANCE_TERTIARY_PATH"]
                                if mode == "editor-tabs-3", let tertiary {
                                    KiteMindmapWindowController.open(path: tertiary)
                                }
                                let sheet = environment["KITE_MINDMAP_ACCEPTANCE_SHEET"].flatMap(Int.init)
                                let shouldEdit = mode == "editor-edit"
                                    || environment["KITE_MINDMAP_ACCEPTANCE_EDIT"] == "1"
                                KiteMindmapWindowController.configureAcceptanceState(
                                    sheetIndex: sheet,
                                    beginEditing: shouldEdit
                                )
                                if mode == "editor-full" || mode == "editor-advanced" {
                                    KiteMindmapWindowController.runReleaseAcceptanceScenario(mode: mode)
                                }
                                if mode == "editor-tabs-3",
                                   let secondary = environment["KITE_MINDMAP_ACCEPTANCE_SECONDARY_PATH"],
                                   let tertiary {
                                    KiteMindmapWindowController.runTabsIsolationScenario(
                                        primaryPath: path,
                                        secondaryPath: secondary,
                                        tertiaryPath: tertiary
                                    )
                                }
                                KiteMindmapWindowController.scheduleAcceptanceCaptureForFrontmost()
                            case "import":
                                KiteMindmapImportWindowController.open(sourcePath: path)
                            default:
                                KiteAcceptanceCapture.fail("unknown Mindmap acceptance mode: \(mode)")
                            }
                        } else if arguments.contains("--mindmap-sample") {
                            KiteMindmapWindowController.openSample()
                        } else if let index = arguments.firstIndex(of: "--mindmap"),
                                  arguments.indices.contains(index + 1) {
                            KiteMindmapWindowController.open(path: arguments[index + 1])
                        } else if let index = arguments.firstIndex(of: "--mindmap-import"),
                                  arguments.indices.contains(index + 1) {
                            KiteMindmapImportWindowController.open(sourcePath: arguments[index + 1])
                        } else {
                            KiteMindmapWindowController.restoreSessionIfNeeded()
                        }
                    }
                }
                .onReceive(NotificationCenter.default.publisher(for: .kiteOpenFolders)) { _ in
                    model.openExternalFolders(KiteOpenRequestRouter.shared.drainFolders())
                }
                .onReceive(NotificationCenter.default.publisher(for: .kiteRevealItems)) { _ in
                    model.revealExternalItems(KiteOpenRequestRouter.shared.drainRevealItems())
                }
                .onReceive(NotificationCenter.default.publisher(for: NSApplication.willTerminateNotification)) { _ in
                    model.saveSession()
                }
                .onDisappear {
                    model.saveSession()
                }
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentMinSize)
        .defaultSize(width: 1240, height: 800)
        .commands {
            CommandGroup(after: .newItem) {
                Button("打开 Mindmap 或文档…") {
                    KiteMindmapWindowController.chooseAndOpen()
                }
                .keyboardShortcut("m", modifiers: [.command, .shift])
            }
            CommandGroup(replacing: .saveItem) {
                Button("保存") {
                    if KiteDocumentNavigatorWindowController.saveKeyWindow() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.save() {
                        return
                    }
                    if KiteMindmapWindowController.isKeyWindowMindmap {
                        KiteMindmapWindowController.saveKeyWindow()
                    } else {
                        KitePreviewWindowController.saveKeyWindow()
                    }
                }
                .keyboardShortcut("s", modifiers: [.command])

                Button("另存为…") {
                    if KiteDocumentNavigatorWindowController.saveAsKeyWindow() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.saveAs() {
                        return
                    }
                    if KiteMindmapWindowController.isKeyWindowMindmap {
                        KiteMindmapWindowController.saveAsKeyWindow()
                    }
                }
                .keyboardShortcut("s", modifiers: [.command, .shift])
            }
            CommandMenu("编辑器") {
                Button("查找…") {
                    if KiteDocumentNavigatorWindowController.showFindInKeyWindow(replace: false) {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.showFind(replace: false) {
                        return
                    }
                    KitePreviewWindowController.showFindInKeyWindow(replace: false)
                }
                .keyboardShortcut("f", modifiers: [.command])

                Button("查找并替换…") {
                    if KiteDocumentNavigatorWindowController.showFindInKeyWindow(replace: true) {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.showFind(replace: true) {
                        return
                    }
                    KitePreviewWindowController.showFindInKeyWindow(replace: true)
                }
                .keyboardShortcut("f", modifiers: [.command, .option])

                Divider()

                Button("跳转到定义") {
                    if KiteDocumentNavigatorWindowController.goToDefinitionInKeyWindow() {
                        return
                    }
                    _ = KiteWorkbenchCommandRouter.shared.goToDefinition()
                }
                .keyboardShortcut("j", modifiers: [.command, .control])
            }
            CommandGroup(after: .appInfo) {
                Button("检查更新…") {
                    model.checkForUpdates()
                }
                .disabled(model.updateInProgress)

                Divider()

                Button("文件访问权限…") {
                    KitePermissionsOnboardingWindowController.show(force: true)
                }
            }
            CommandMenu("Mindmap") {
                Button("新建 XMind…") {
                    KiteMindmapWindowController.newDocument()
                }
                .keyboardShortcut("n", modifiers: [.command])

                Button("新建标签页…") {
                    KiteMindmapWindowController.chooseAndOpen()
                }
                .keyboardShortcut("t", modifiers: [.command])

                Button("打开 Mindmap 或文档…") {
                    KiteMindmapWindowController.chooseAndOpen()
                }

                Button("导出 PNG…") {
                    KiteMindmapWindowController.exportKeyWindow(.png)
                }
                .disabled(!KiteMindmapWindowController.isKeyWindowMindmap)

                Button("导出 SVG…") {
                    KiteMindmapWindowController.exportKeyWindow(.svg)
                }
                .disabled(!KiteMindmapWindowController.isKeyWindowMindmap)

                Button("打印…") {
                    KiteMindmapWindowController.printKeyWindow()
                }
                .keyboardShortcut("p", modifiers: [.command])
                .disabled(!KiteMindmapWindowController.isKeyWindowMindmap)

                Button("共享…") {
                    KiteMindmapWindowController.shareKeyWindow()
                }
                .disabled(!KiteMindmapWindowController.isKeyWindowMindmap)

                Button("打开示例") {
                    KiteMindmapWindowController.openSample()
                }
            }
            CommandMenu("截图") {
                Button("区域截图…") {
                    model.beginCapture()
                }
                .keyboardShortcut("4", modifiers: [.command, .shift, .control])

                Button("全屏截图…") {
                    model.beginCapture()
                }

                Divider()

                Button("屏幕录制权限…") {
                    KiteCapturePermissionPrompt.openSettings()
                }
            }
            CommandMenu("Agent") {
                Button("审阅结构化结果…") {
                    model.presentAgentReviewFile()
                }
            }
            CommandMenu("导航") {

                Divider()

                Button("聚焦路径栏") {
                    model.focusAddress()
                }
                .keyboardShortcut("l", modifiers: [.command])

                Button("全局搜索…") {
                    KiteGlobalSearchWindowController.shared.show(model: model)
                }
                .keyboardShortcut("f", modifiers: [.command, .shift])

                Divider()

                Button("刷新") {
                    model.refresh()
                }
                .keyboardShortcut("r", modifiers: [.command])
            }
            CommandMenu("Git") {
                Button("交互式 Rebase…") {
                    KiteGitRebaseWindowController.show(path: model.currentPath, model: model)
                }

                Divider()

                Button("打开 Git Graph…") {
                    model.openGitLog(path: model.currentPath, scope: .repository)
                }
                .keyboardShortcut("g", modifiers: [.command, .option])

                Button("打开 Git 客户端…") {
                    KiteGitClientWindowController.show(model: model, repositoryPath: model.currentPath)
                }
                .keyboardShortcut("g", modifiers: [.command, .shift])

                Divider()

                Button("拉取…") {
                    presentGitPullChoice(model: model, path: model.currentPath)
                }
                .keyboardShortcut("l", modifiers: [.command, .shift])

                Button("推送…") {
                    KiteGitWindows.shared.showPush(model: model, path: model.currentPath)
                }
                .keyboardShortcut("p", modifiers: [.command, .shift])

                Menu("获取") {
                    Button("获取当前远程") {
                        KiteGitService.shared.fetch(
                            model: model,
                            path: model.currentPath,
                            allRemotes: false
                        )
                    }
                    Button("获取全部远程") {
                        KiteGitService.shared.fetch(
                            model: model,
                            path: model.currentPath,
                            allRemotes: true
                        )
                    }
                }

                Button("管理远程…") {
                    KiteGitWindows.shared.showRemotes(model: model, path: model.currentPath)
                }

                Divider()

                Button("克隆仓库…") {
                    KiteGitWindows.shared.showClone(
                        model: model,
                        directory: model.currentPath
                    )
                }
                .keyboardShortcut("o", modifiers: [.command, .shift])

                Button("初始化仓库") {
                    Task {
                        do {
                            let path = try await KiteGitService.shared.initRepository(
                                path: model.currentPath
                            )
                            model.updateGitOperationStatus("Git 仓库已初始化：\(path)")
                            model.refresh()
                        } catch {
                            model.errorMessage = error.localizedDescription
                        }
                    }
                }
            }
            CommandMenu("文件与页签") {
                ForEach(1...9, id: \.self) { index in
                    Button("切换到标签页 \(index)") {
                        if KiteWorkbenchCommandRouter.shared.isMainShellKey,
                           model.tabs.indices.contains(index - 1) {
                            model.activateTab(id: model.tabs[index - 1].id)
                        }
                    }
                    .keyboardShortcut(
                        KeyEquivalent(Character(String(index))),
                        modifiers: [.command]
                    )
                }

                Divider()
                Button("后退") {
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.goBack()
                    }
                }
                .keyboardShortcut("[", modifiers: [.command])

                Button("前进") {
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.goForward()
                    }
                }
                .keyboardShortcut("]", modifiers: [.command])

                Button("新建页签") {
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey,
                       !KiteInteractionV2Integration.shared.presentNewTabCurtain() {
                        model.newTab()
                    }
                }
                .keyboardShortcut("t", modifiers: [.command])

                Button("关闭页签") {
                    if KiteWorkbenchCommandRouter.shared.closeTab() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        if !model.closeActiveTab() {
                            NSApp.keyWindow?.performClose(nil)
                        }
                    } else {
                        NSApp.keyWindow?.performClose(nil)
                    }
                }
                .keyboardShortcut("w", modifiers: [.command])

                Divider()

                Button("下一个页签") {
                    if KiteWorkbenchCommandRouter.shared.nextTab() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.nextTab()
                    } else {
                        NSApp.keyWindow?.selectNextTab(nil)
                    }
                }
                .keyboardShortcut(.tab, modifiers: [.command])

                Button("上一个页签") {
                    if KiteWorkbenchCommandRouter.shared.previousTab() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.previousTab()
                    } else {
                        NSApp.keyWindow?.selectPreviousTab(nil)
                    }
                }
                .keyboardShortcut(.tab, modifiers: [.command, .shift])

                Button("下一个页签（兼容 Control+Tab）") {
                    if KiteWorkbenchCommandRouter.shared.nextTab() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.nextTab()
                    } else {
                        NSApp.keyWindow?.selectNextTab(nil)
                    }
                }
                .keyboardShortcut(.tab, modifiers: [.control])

                Button("上一个页签（兼容 Control+Shift+Tab）") {
                    if KiteWorkbenchCommandRouter.shared.previousTab() {
                        return
                    }
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.previousTab()
                    } else {
                        NSApp.keyWindow?.selectPreviousTab(nil)
                    }
                }
                .keyboardShortcut(.tab, modifiers: [.control, .shift])

                Divider()

                Button("加入暂存区") {
                    _ = KiteInteractionV2Integration.shared.addSelectionToStaging()
                }
                .keyboardShortcut("a", modifiers: [.command, .shift])

                Button("显示或隐藏检查器") {
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        model.setPreviewVisible(!model.preferences.previewVisible)
                    }
                }
                .keyboardShortcut("i", modifiers: [.command, .option])

                Button("打开 Agent 窗口") {
                    if KiteWorkbenchCommandRouter.shared.isMainShellKey {
                        _ = KiteInteractionV2Integration.shared.openAgentWindow()
                    }
                }
                .keyboardShortcut("a", modifiers: [.command, .option])

                Divider()

                Button("新建文件夹…") {
                    model.createFolder(in: model.currentPath)
                }
                .keyboardShortcut("n", modifiers: [.command, .shift])

                Button("新建文件…") {
                    model.createFile(in: model.currentPath)
                }
                .keyboardShortcut("n", modifiers: [.command])

                Divider()

                Button("全选") {
                    model.selectAll()
                }
                .keyboardShortcut("a", modifiers: [.command])

                Divider()

                Button(
                    KitePlatform.canSetDefaultFolderHandler
                        ? "设为默认文件夹打开方式…"
                        : "设为默认文件查看器…"
                ) {
                    model.setAsDefaultFileViewer()
                }

                Button("恢复 Finder 为默认…") {
                    model.restoreFinderAsDefaultFileViewer()
                }
            }
        }

        MenuBarExtra("Kite 截图", systemImage: "camera.viewfinder") {
            Button("区域截图…") {
                model.beginCapture()
            }
            .keyboardShortcut("4", modifiers: [.command, .shift, .control])

            Button("全屏截图…") {
                model.beginCapture()
            }

            Divider()

            Button("屏幕录制权限…") {
                KiteCapturePermissionPrompt.openSettings()
            }

            if let status = KiteGlobalCaptureHotkey.shared.registrationStatus,
               status != 0 {
                Divider()
                Text("全局快捷键注册失败：\(status)")
            }
        }

        Settings {
            KiteSettingsView(model: model)
                .preferredColorScheme(preferredColorScheme)
        }
    }

    private var preferredColorScheme: ColorScheme? {
        KiteAppearance(rawValue: model.preferences.appearance)?.colorScheme
    }
}
