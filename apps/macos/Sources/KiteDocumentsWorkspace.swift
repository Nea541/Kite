import AppKit
import Combine
import SwiftUI

enum KiteWorkbenchCloseScope {
    case window
    case application

    var alertTitle: String {
        switch self {
        case .window: return "关闭 Workbench 窗口？"
        case .application: return "退出 Kite？"
        }
    }

    var alertMessage: String {
        switch self {
        case .window:
            return "仍有文档包含未保存的更改。关闭窗口前请逐项处理。"
        case .application:
            return "仍有文档包含未保存的更改。退出 Kite 前请逐项处理。"
        }
    }
}

@MainActor
final class KiteWorkbenchDocumentTab: ObservableObject, Identifiable {
    let id = UUID()
    private(set) var documentID: String
    let route: KiteWorkbenchDocumentRoute
    let providerID: String
    @Published private(set) var path: String
    let textModel: TextEditorDocumentModel?
    let mindmapModel: MindmapEditorModel?

    var stateDidChange: (() -> Void)?
    private var cancellables: Set<AnyCancellable> = []

    init(
        path: String,
        descriptor: KiteDocumentDescriptor,
        route: KiteWorkbenchDocumentRoute,
        documentID: String?,
        preferredProviderID: String?,
        capability: KiteCapabilityClient
    ) throws {
        self.path = path
        self.documentID = documentID ?? descriptor.documentID
        self.route = route
        self.providerID = descriptor.providerID

        switch route {
        case .text:
            let model = try TextEditorDocumentModel(
                path: path,
                capability: capability,
                providerHint: preferredProviderID
            )
            textModel = model
            self.documentID = model.documentID
            mindmapModel = nil
            model.objectWillChange
                .receive(on: RunLoop.main)
                .sink { [weak self] _ in
                    self?.objectWillChange.send()
                    DispatchQueue.main.async {
                        self?.stateDidChange?()
                    }
                }
                .store(in: &cancellables)
        case .mindmap:
            let model = try MindmapEditorModel(path: path, capability: capability)
            textModel = nil
            mindmapModel = model
            self.documentID = model.documentID ?? self.documentID
            model.objectWillChange
                .receive(on: RunLoop.main)
                .sink { [weak self] _ in
                    self?.objectWillChange.send()
                    DispatchQueue.main.async {
                        self?.stateDidChange?()
                    }
                }
                .store(in: &cancellables)
        case .external:
            textModel = nil
            mindmapModel = nil
        }
    }

    init(
        untitledDisplayName: String,
        capability: KiteCapabilityClient
    ) throws {
        let model = try TextEditorDocumentModel(
            untitledDisplayName: untitledDisplayName,
            capability: capability,
            providerHint: "markdown"
        )
        self.path = ""
        self.documentID = model.documentID
        self.route = .text
        self.providerID = model.providerID
        self.textModel = model
        self.mindmapModel = nil
        model.objectWillChange
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in
                self?.objectWillChange.send()
                DispatchQueue.main.async {
                    self?.stateDidChange?()
                }
            }
            .store(in: &cancellables)
    }

    var title: String {
        if let textModel {
            return textModel.fileName
        }
        return URL(fileURLWithPath: path).lastPathComponent
    }

    var isUntitled: Bool {
        textModel?.isUntitled == true
    }

    var isDirty: Bool {
        textModel?.isDirty == true || mindmapModel?.hasUnsavedChanges == true
    }

    var isReadOnly: Bool {
        textModel?.isReadOnly == true || mindmapModel?.isReadOnly == true
    }

    var canSaveAs: Bool {
        textModel?.canSaveAs == true || mindmapModel?.canSaveAs == true
    }

    var saveFailureDetail: String {
        if let textModel, !textModel.message.isEmpty {
            return textModel.message
        }
        if let mindmapModel {
            if let error = mindmapModel.errorMessage, !error.isEmpty {
                return error
            }
            return mindmapModel.status
        }
        return "没有可保存的文档编辑器。"
    }

    @discardableResult
    func save() -> Bool {
        let saved: Bool
        if let textModel, textModel.isUntitled {
            objectWillChange.send()
            return false
        } else if let textModel {
            saved = textModel.save()
        } else if let mindmapModel {
            saved = mindmapModel.saveCurrentContent()
        } else {
            saved = false
        }
        objectWillChange.send()
        return saved
    }

    @discardableResult
    func saveAs(to destination: URL) -> Bool {
        guard canSaveAs else {
            return false
        }
        if let textModel {
            guard textModel.saveAs(to: destination) else { return false }
            path = destination.standardizedFileURL.path
        } else if let mindmapModel {
            guard let savedURL = mindmapModel.saveAs(to: destination) else {
                return false
            }
            path = savedURL.path
        } else {
            return false
        }
        objectWillChange.send()
        return true
    }

    @discardableResult
    func closeDocumentSession(discardDirty: Bool) -> Bool {
        if let textModel {
            return textModel.close(discardDirty: discardDirty)
        }
        if let mindmapModel {
            return mindmapModel.closeDocumentSession(discardDirty: discardDirty)
        }
        return true
    }

    func showFind(replace: Bool) {
        if let textModel {
            if replace {
                textModel.showReplacePanel()
            } else {
                textModel.showFindPanel()
            }
        } else if let mindmapModel {
            mindmapModel.searchFocusRequest += 1
        }
    }
}

@MainActor
final class KiteDocumentsWorkspaceModel: ObservableObject {
    @Published private(set) var tabs: [KiteWorkbenchDocumentTab] = []
    @Published private(set) var activeTabID: UUID?
    @Published private(set) var failureMessage: String?
    @Published var pendingCloseTab: KiteWorkbenchDocumentTab?
    @Published var showingCloseConfirmation = false

    private let model: KiteModel
    private weak var hostContext: KiteWorkbenchHostContext?

    init(model: KiteModel) {
        self.model = model
        restoreDocuments()
        ensureDefaultDocument()
        publishCommandContext()
    }

    func attach(hostContext: KiteWorkbenchHostContext) {
        self.hostContext = hostContext
        hostContext.documentsWorkspace = self
        KiteWorkbenchCommandRouter.shared.register(hostContext)
        ensureDefaultDocument()
        publishCommandContext()
    }

    var activeTab: KiteWorkbenchDocumentTab? {
        guard let activeTabID else { return nil }
        return tabs.first { $0.id == activeTabID }
    }

    var activeDocumentID: String? {
        activeTab?.documentID
    }

    var dirtyTabs: [KiteWorkbenchDocumentTab] {
        tabs.filter(\.isDirty)
    }

    @discardableResult
    func open(
        path: String,
        preferredProviderID: String? = nil,
        documentID: String? = nil,
        synchronizeSession: Bool = true,
        clearFailureOnSuccess: Bool = true
    ) -> Bool {
        let canonicalPath = KiteWorkbenchPathPolicy.canonicalPath(path)
        guard !canonicalPath.isEmpty else {
            presentFailure("打开文档失败", "路径为空。")
            return false
        }

        if let existing = tabs.first(where: {
            KiteWorkbenchPathPolicy.sameFile($0.path, canonicalPath)
        }) {
            activeTabID = existing.id
            if synchronizeSession {
                syncSession()
            }
            return true
        }

        do {
            let descriptor = try model.capability.documentResolve(
                path: canonicalPath,
                providerHint: preferredProviderID
            )
            let route = KiteWorkbenchDocumentRoute.resolve(
                viewKind: descriptor.viewKind
            )
            guard route != .external else {
                if NSWorkspace.shared.open(URL(fileURLWithPath: canonicalPath)) {
                    if clearFailureOnSuccess {
                        failureMessage = nil
                    }
                    return true
                }
                presentFailure("外部打开失败", canonicalPath)
                return false
            }

            let tab = try KiteWorkbenchDocumentTab(
                path: canonicalPath,
                descriptor: descriptor,
                route: route,
                documentID: documentID,
                preferredProviderID: preferredProviderID,
                capability: model.capability
            )
            tab.stateDidChange = { [weak self, weak tab] in
                guard let self, let tab, self.activeTabID == tab.id else { return }
                self.publishCommandContext()
            }
            discardPristineUntitled()
            tabs.append(tab)
            activeTabID = tab.id
            if clearFailureOnSuccess {
                failureMessage = nil
            }
            if synchronizeSession {
                syncSession()
            }
            return true
        } catch {
            presentFailure("打开文档失败", "\(canonicalPath)：\(error.localizedDescription)")
            return false
        }
    }

    @discardableResult
    func openCodeLocation(_ location: KiteCodeLocation) -> Bool {
        guard open(path: location.path) else { return false }
        guard let textModel = activeTab?.textModel else { return false }
        textModel.deferSourceFocus(
            line: location.line,
            column: location.column,
            length: location.length
        )
        return true
    }

    @discardableResult
    func requestDefinitionAtActiveDocument() -> Bool {
        guard let textModel = activeTab?.textModel else { return false }
        textModel.requestDefinitionAtCursor()
        return true
    }

    @discardableResult
    func open(paths: [String]) -> Bool {
        var completed = 0
        var failed = 0
        for path in paths {
            if open(
                path: path,
                synchronizeSession: false,
                clearFailureOnSuccess: false
            ) {
                completed += 1
            } else {
                failed += 1
            }
        }
        syncSession()
        if failed == 0 {
            failureMessage = nil
        }
        return completed > 0
    }

    func chooseDocument() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Open"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        _ = open(path: url.path)
    }

    func activate(_ id: UUID) {
        guard tabs.contains(where: { $0.id == id }) else { return }
        guard activeTabID != id else { return }
        KiteWorkbenchFocus.releaseSoon(in: hostContext?.window)
        activeTabID = id
        syncSession()
    }

    func requestClose(_ tab: KiteWorkbenchDocumentTab) {
        guard tabs.contains(where: { $0.id == tab.id }) else { return }
        if tab.isDirty {
            pendingCloseTab = tab
            showingCloseConfirmation = true
        } else if tab.closeDocumentSession(discardDirty: false) {
            close(tab)
        } else {
            presentFailure("关闭文档失败", tab.saveFailureDetail)
        }
    }

    func confirmClose(save: Bool) {
        guard let tab = pendingCloseTab else { return }
        showingCloseConfirmation = false
        if save {
            let saved = tab.isUntitled ? saveAs(tab) : tab.save()
            guard saved else {
                pendingCloseTab = nil
                if !tab.isUntitled {
                    presentFailure(
                        "保存失败",
                        "\(tab.title)：\(tab.saveFailureDetail)"
                    )
                }
                return
            }
        }
        guard tab.closeDocumentSession(discardDirty: !save) else {
            pendingCloseTab = nil
            presentFailure(
                "关闭文档失败",
                "\(tab.title)：\(tab.saveFailureDetail)"
            )
            return
        }
        pendingCloseTab = nil
        failureMessage = nil
        close(tab)
    }

    func cancelClose() {
        pendingCloseTab = nil
        showingCloseConfirmation = false
    }

    @discardableResult
    func saveActive() -> Bool {
        guard let activeTab else { return false }
        if activeTab.isUntitled {
            return saveAs(activeTab)
        }
        guard !activeTab.isReadOnly else {
            presentFailure("保存不可用", "\(activeTab.title)：当前文档为只读。")
            return false
        }
        guard activeTab.save() else {
            presentFailure(
                "保存失败",
                "\(activeTab.title)：\(activeTab.saveFailureDetail)"
            )
            return false
        }
        failureMessage = nil
        syncSession()
        return true
    }

    @discardableResult
    func saveAsActive() -> Bool {
        guard let activeTab else { return false }
        return saveAs(activeTab)
    }

    @discardableResult
    private func saveAs(_ tab: KiteWorkbenchDocumentTab) -> Bool {
        guard tab.canSaveAs else {
            presentFailure("另存为不可用", "\(tab.title)：当前 Provider 未声明另存为能力。")
            return false
        }
        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.title = "另存为"
        panel.prompt = "存储"
        panel.nameFieldStringValue = tab.title
        guard panel.runModal() == .OK, let url = panel.url else { return false }
        return saveAs(tab, to: url)
    }

    @discardableResult
    func saveAsActive(to url: URL) -> Bool {
        guard let activeTab else { return false }
        return saveAs(activeTab, to: url)
    }

    @discardableResult
    private func saveAs(_ tab: KiteWorkbenchDocumentTab, to url: URL) -> Bool {
        guard tab.canSaveAs else { return false }
        let destination = KiteWorkbenchPathPolicy.canonicalPath(url.path)
        if let existing = tabs.first(where: {
            $0.id != tab.id && KiteWorkbenchPathPolicy.sameFile($0.path, destination)
        }) {
            activeTabID = existing.id
            syncSession()
            presentFailure(
                "另存为失败",
                "目标文档已在当前 Workbench 中打开，已切换到现有 Tab：\(destination)。"
            )
            return false
        }

        if !tab.isUntitled, KiteWorkbenchPathPolicy.sameFile(destination, tab.path) {
            // Save As to the original path must still use the external-change
            // guarded save path instead of TextEditorDocumentModel.saveAs.
            guard tab.save() else {
                presentFailure(
                    "保存失败",
                    "\(tab.title)：\(tab.saveFailureDetail)"
                )
                return false
            }
        } else {
            guard tab.saveAs(to: URL(fileURLWithPath: destination)) else {
                presentFailure(
                    "另存为失败",
                    "\(tab.title)：\(tab.saveFailureDetail)"
                )
                return false
            }
        }

        failureMessage = nil
        syncSession()
        return true
    }

    func showFindInActive(replace: Bool) {
        activeTab?.showFind(replace: replace)
    }

    func nextTab() {
        guard tabs.count > 1,
              let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID }) else {
            return
        }
        KiteWorkbenchFocus.releaseSoon()
        self.activeTabID = tabs[(index + 1) % tabs.count].id
        syncSession()
    }

    func previousTab() {
        guard tabs.count > 1,
              let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID }) else {
            return
        }
        KiteWorkbenchFocus.releaseSoon()
        self.activeTabID = tabs[(index + tabs.count - 1) % tabs.count].id
        syncSession()
    }

    func closeActive() {
        guard let activeTab else { return }
        requestClose(activeTab)
    }

    func dismissFailure() {
        failureMessage = nil
    }

    func publishCommandContext() {
        guard let hostContext else { return }
        hostContext.documentContextTitle = activeTab?.title
        hostContext.documentContextIsDirty = activeTab?.isDirty == true
        hostContext.documentContextIsReadOnly = activeTab?.isReadOnly == true
    }

    func confirmCloseAll(scope: KiteWorkbenchCloseScope) -> Bool {
        let dirtyTabs = self.dirtyTabs
        guard !dirtyTabs.isEmpty else { return closeCleanSessions() }

        var plan = KiteWorkbenchDirtyClosePlan(
            documents: dirtyTabs.map {
                KiteWorkbenchDirtyDocument(id: $0.id, title: $0.title)
            }
        )
        var ordinal = 1

        while let item = plan.current {
            guard let tab = tabs.first(where: { $0.id == item.id }) else {
                _ = plan.record(.saveSucceeded)
                continue
            }

            let alert = NSAlert()
            alert.alertStyle = .warning
            alert.messageText = scope.alertTitle
            alert.informativeText = """
            \(scope.alertMessage)

            \(ordinal) / \(dirtyTabs.count)：\(item.title)
            """
            alert.addButton(withTitle: "保存")
            alert.addButton(withTitle: "不保存")
            alert.addButton(withTitle: "取消")
            alert.buttons[2].keyEquivalent = "\u{1b}"

            let response = alert.runModal()
            let decision: KiteWorkbenchCloseDecision
            switch response {
            case .alertFirstButtonReturn:
                let saved = tab.isUntitled ? saveAs(tab) : tab.save()
                if !saved {
                    _ = plan.record(.saveFailed)
                    if !tab.isUntitled {
                        presentBlockingFailure(
                            "保存失败，已取消操作",
                            "\(tab.title)：\(tab.saveFailureDetail)"
                        )
                    }
                    return false
                }
                decision = .saveSucceeded
            case .alertSecondButtonReturn:
                decision = .discard
            default:
                decision = .cancel
            }

            let state = plan.record(decision)
            switch state {
            case .completed:
                for tab in tabs {
                    guard tab.closeDocumentSession(discardDirty: tab.isDirty) else {
                        presentBlockingFailure(
                            "关闭文档失败，已取消操作",
                            "\(tab.title)：\(tab.saveFailureDetail)"
                        )
                        return false
                    }
                }
                failureMessage = nil
                return true
            case .cancelled, .saveFailed:
                return false
            case .prompting:
                ordinal += 1
            }
        }

        return true
    }

    private func restoreDocuments() {
        let activePath = model.workbenchDocuments
            .first { $0.documentID == model.activeWorkbenchDocumentID }?
            .path
        for document in model.workbenchDocuments {
            _ = open(
                path: document.path,
                preferredProviderID: document.providerID,
                synchronizeSession: false,
                clearFailureOnSuccess: false
            )
        }
        if let activePath,
           let tab = tabs.first(where: {
               KiteWorkbenchPathPolicy.sameFile($0.path, activePath)
           }) {
            activeTabID = tab.id
        } else {
            activeTabID = tabs.first?.id
        }
        syncSession()
    }

    private func closeCleanSessions() -> Bool {
        for tab in tabs {
            guard tab.closeDocumentSession(discardDirty: false) else {
                presentBlockingFailure(
                    "关闭文档失败，已取消操作",
                    "\(tab.title)：\(tab.saveFailureDetail)"
                )
                return false
            }
        }
        return true
    }

    private func close(_ tab: KiteWorkbenchDocumentTab) {
        guard let index = tabs.firstIndex(where: { $0.id == tab.id }) else { return }
        tabs.remove(at: index)
        if activeTabID == tab.id {
            if tabs.indices.contains(index) {
                activeTabID = tabs[index].id
            } else {
                activeTabID = tabs.last?.id
            }
        }
        ensureDefaultDocument()
        syncSession()
    }

    private func discardPristineUntitled() {
        guard let index = tabs.firstIndex(where: { $0.isUntitled && !$0.isDirty }) else {
            return
        }
        let tab = tabs.remove(at: index)
        if activeTabID == tab.id {
            activeTabID = tabs.indices.contains(index) ? tabs[index].id : tabs.last?.id
        }
        _ = tab.closeDocumentSession(discardDirty: false)
    }

    @discardableResult
    private func ensureDefaultDocument() -> Bool {
        guard tabs.isEmpty else { return false }
        do {
            let tab = try KiteWorkbenchDocumentTab(
                untitledDisplayName: "未命名.md",
                capability: model.capability
            )
            tab.stateDidChange = { [weak self, weak tab] in
                guard let self, let tab, self.activeTabID == tab.id else { return }
                self.publishCommandContext()
            }
            tabs.append(tab)
            activeTabID = tab.id
            syncSession()
            return true
        } catch {
            presentFailure("新建文档失败", error.localizedDescription)
            return false
        }
    }

    private func syncSession() {
        let persistedTabs = tabs.filter { !$0.isUntitled }
        let persistedActiveID = activeTab?.isUntitled == true ? nil : activeDocumentID
        model.setWorkbenchDocuments(
            persistedTabs.map {
                KiteWorkbenchDocumentSession(
                    documentID: $0.documentID,
                    path: $0.path,
                    providerID: $0.providerID
                )
            },
            activeDocumentID: persistedActiveID
        )
        publishCommandContext()
    }

    private func presentFailure(_ title: String, _ message: String) {
        failureMessage = "\(title)：\(message)"
    }

    private func presentBlockingFailure(_ title: String, _ message: String) {
        presentFailure(title, message)
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "好")
        alert.runModal()
    }
}

@MainActor
struct KiteDocumentsWorkspace: View {
    @ObservedObject private var model: KiteModel
    @ObservedObject private var navigator: EditorNavigatorModel
    @EnvironmentObject private var hostContext: KiteWorkbenchHostContext
    @StateObject private var workspace: KiteDocumentsWorkspaceModel
    private let reservesTrafficLightSpace: Bool

    init(
        model: KiteModel,
        navigator: EditorNavigatorModel,
        reservesTrafficLightSpace: Bool = false
    ) {
        self.model = model
        self.navigator = navigator
        self.reservesTrafficLightSpace = reservesTrafficLightSpace
        _workspace = StateObject(wrappedValue: KiteDocumentsWorkspaceModel(model: model))
    }

    var body: some View {
        VStack(spacing: 0) {
            tabStrip
            if let failureMessage = workspace.failureMessage {
                failureBanner(failureMessage)
            }
            Divider()
            if workspace.tabs.isEmpty {
                emptyState
            } else {
                ZStack {
                    ForEach(workspace.tabs) { tab in
                        KiteWorkbenchDocumentView(
                            tab: tab,
                            isActive: workspace.activeTabID == tab.id,
                            saveAs: { _ = workspace.saveAsActive() }
                        )
                        .opacity(workspace.activeTabID == tab.id ? 1 : 0)
                        .allowsHitTesting(workspace.activeTabID == tab.id)
                        .accessibilityHidden(workspace.activeTabID != tab.id)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .alert("Close document?", isPresented: $workspace.showingCloseConfirmation) {
            Button("Save") {
                workspace.confirmClose(save: true)
            }
            Button("Don't Save", role: .destructive) {
                workspace.confirmClose(save: false)
            }
            Button("Cancel", role: .cancel) {
                workspace.cancelClose()
            }
        } message: {
            Text("Save changes to \(workspace.pendingCloseTab?.title ?? "this document") before closing?")
        }
        .onAppear {
            workspace.attach(hostContext: hostContext)
            configureNavigator()
            syncNavigatorContext()
        }
        .onChange(of: workspace.activeTabID) { _ in
            syncNavigatorContext()
            KiteWorkbenchFocus.releaseSoon(in: hostContext.window)
        }
        .onDisappear {
            KiteWorkbenchFocus.releaseSoon(in: hostContext.window)
        }
    }

    private func configureNavigator() {
        let documents = workspace
        let navigatorModel = navigator
        navigatorModel.onOpenEntry = { entry in
            guard !entry.isDirectory else { return }
            _ = documents.open(path: entry.path)
        }
        navigatorModel.onOpenDirectory = { [weak navigatorModel] entry in
            navigatorModel?.locate(.directory(entry.path))
        }
        navigatorModel.onRouteRequested = { request in
            let targetPath = request.route.instanceKey.pathValue.flatMap {
                $0.isEmpty ? nil : $0
            } ?? request.route.contextPath
            if request.route.tool == .document,
               let targetPath,
               !targetPath.isEmpty {
                _ = documents.open(path: targetPath)
            } else {
                _ = KiteInteractionV2Integration.shared.route(request)
            }
        }
    }

    private func syncNavigatorContext() {
        let activeTab = workspace.activeTab
        let activeFile: EditorNavigatorEntry? = {
            guard let activeTab, !activeTab.isUntitled, !activeTab.path.isEmpty else {
                return nil
            }
            let kindLabel: String
            if activeTab.route == .mindmap {
                kindLabel = "Mindmap"
            } else if KitePlatform.isMarkdownFile(activeTab.path) {
                kindLabel = "Markdown"
            } else {
                kindLabel = "Document"
            }
            return EditorNavigatorEntry(
                path: activeTab.path,
                isDirectory: false,
                kindLabel: kindLabel
            )
        }()
        let workingDirectory = navigator.context.workingDirectory.isEmpty
            ? KiteWorkbenchPathPolicy.canonicalPath(model.currentPath)
            : navigator.context.workingDirectory
        let context = EditorNavigatorContext(
            tool: .document,
            windowTitle: "Documents",
            workingDirectory: workingDirectory,
            activeFile: activeFile,
            locations: navigator.context.locations
        )
        navigator.update(context: context, reloadEntries: false)
    }

    private var tabStrip: some View {
        HStack(spacing: 2) {
            if reservesTrafficLightSpace {
                Color.clear
                    .frame(width: 62, height: 1)
                    .allowsHitTesting(false)

                Image(systemName: "doc.text")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.secondary)

                Text("Documents")
                    .font(.system(size: 12, weight: .semibold))
                    .lineLimit(1)

                Divider()
                    .frame(height: 14)
                    .padding(.horizontal, 4)
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 2) {
                    ForEach(workspace.tabs) { tab in
                        KiteWorkbenchDocumentTabButton(
                            tab: tab,
                            isActive: workspace.activeTabID == tab.id,
                            activate: { workspace.activate(tab.id) },
                            close: { workspace.requestClose(tab) }
                        )
                    }
                }
            }
            Spacer(minLength: 0)
            Button {
                workspace.chooseDocument()
            } label: {
                Image(systemName: "plus")
            }
            .buttonStyle(.borderless)
            .help("打开文档")
            .accessibilityIdentifier("workbench.documents.open")
            .accessibilityLabel("打开文档")
        }
        .padding(.horizontal, 8)
        .frame(height: 34)
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private func failureBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            Text(message)
                .font(.caption)
                .lineLimit(2)
                .truncationMode(.tail)
                .textSelection(.enabled)
            Spacer(minLength: 8)
            Button {
                workspace.dismissFailure()
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss Workbench error")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(Color.orange.opacity(0.12))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("workbench.documents.error")
    }

    private var emptyState: some View {
        VStack(spacing: 12) {
            Image(systemName: "doc.text")
                .font(.system(size: 34, weight: .light))
                .foregroundStyle(.secondary)
            Text("尚未打开文档")
                .font(.headline)
            Text("Markdown 和 XMind 可在页签中打开，其他格式将使用系统默认应用。")
                .font(.caption)
                .foregroundStyle(.secondary)
            Button("打开文档…") {
                workspace.chooseDocument()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

@MainActor
final class KiteDocumentsWindowController: NSWindowController, NSWindowDelegate {
    private static var hub: KiteDocumentsWindowController?

    private let hostContext: KiteWorkbenchHostContext
    private let navigator: EditorNavigatorModel

    @discardableResult
    static func show(model: KiteModel) -> Bool {
        if let hub {
            hub.focus()
            return true
        }
        let controller = KiteDocumentsWindowController(model: model)
        hub = controller
        controller.showWindow(nil)
        controller.focus()
        return true
    }

    private init(model: KiteModel) {
        let hostContext = KiteWorkbenchHostContext()
        self.hostContext = hostContext

        let workingDirectory = KiteWorkbenchPathPolicy.canonicalPath(model.currentPath)
        let navigator = EditorNavigatorModel(
            context: EditorNavigatorContext(
                tool: .document,
                windowTitle: "Documents",
                workingDirectory: workingDirectory
            ),
            dataSource: KiteEditorNavigatorDataSource(model: model)
        )
        self.navigator = navigator

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1_320, height: 820),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Documents"
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 1_040, height: 640)

        hostContext.model = model
        hostContext.window = window
        hostContext.windowTitle = "Documents"

        window.contentViewController = NSHostingController(
            rootView: AnyView(
                EditorNavigatorShell(model: navigator) {
                    KiteDocumentsWorkspace(
                        model: model,
                        navigator: navigator,
                        reservesTrafficLightSpace: false
                    )
                }
                .environmentObject(hostContext)
                .ignoresSafeArea(.container, edges: .top)
            )
        )

        super.init(window: window)
        window.delegate = self
        window.center()
        window.setFrameAutosaveName("KiteDocumentsWorkspaceWindow")
    }

    required init?(coder: NSCoder) {
        fatalError("KiteDocumentsWindowController is created in code")
    }

    private func focus() {
        if window?.isMiniaturized == true {
            window?.deminiaturize(nil)
        }
        showWindow(nil)
        window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        KiteWorkbenchCommandRouter.shared.shouldCloseMainWindow(sender)
    }

    func windowWillClose(_ notification: Notification) {
        KiteWorkbenchCommandRouter.shared.unregister(hostContext)
        Self.hub = nil
    }
}

private struct KiteWorkbenchDocumentTabButton: View {
    @ObservedObject var tab: KiteWorkbenchDocumentTab
    let isActive: Bool
    let activate: () -> Void
    let close: () -> Void

    private var accessibilityLabel: String {
        let state = tab.isDirty
            ? "unsaved changes"
            : (tab.isUntitled ? "new document" : (tab.isReadOnly ? "read only" : "saved"))
        return "\(tab.title), \(state)"
    }

    var body: some View {
        HStack(spacing: 5) {
            Button(action: activate) {
                HStack(spacing: 5) {
                    Image(systemName: tab.route == .mindmap ? "point.3.connected.trianglepath.dotted" : "doc.text")
                    Text(tab.title)
                        .lineLimit(1)
                    if tab.isDirty {
                        Circle()
                            .fill(Color.secondary)
                            .frame(width: 5, height: 5)
                    } else if tab.isReadOnly {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 8, weight: .semibold))
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("workbench.document.\(tab.documentID)")
            .accessibilityLabel(accessibilityLabel)
            .accessibilityValue(
                tab.isDirty ? "dirty" : (tab.isUntitled ? "new" : (tab.isReadOnly ? "read only" : "clean"))
            )
            .accessibilityAddTraits(isActive ? .isSelected : [])

            Button(action: close) {
                Image(systemName: "xmark")
                    .font(.system(size: 9, weight: .semibold))
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("workbench.document.close.\(tab.documentID)")
            .accessibilityLabel("Close \(tab.title)")
        }
        .background(
            RoundedRectangle(cornerRadius: 6)
                .fill(isActive ? Color.accentColor.opacity(0.14) : Color.clear)
        )
    }
}

private struct KiteWorkbenchDocumentView: View {
    @ObservedObject var tab: KiteWorkbenchDocumentTab
    @EnvironmentObject private var hostContext: KiteWorkbenchHostContext
    let isActive: Bool
    let saveAs: () -> Void

    @ViewBuilder
    var body: some View {
        Group {
            if let textModel = tab.textModel {
                TextEditorWindowView(
                    model: textModel,
                    embedsInWorkbench: true,
                    saveAsHandler: saveAs,
                    openCodeLocation: { location in
                        _ = hostContext.documentsWorkspace?.openCodeLocation(location)
                    }
                )
            } else if let mindmapModel = tab.mindmapModel {
                KiteMindmapEditorView(
                    model: mindmapModel,
                    embedsInWorkbench: true,
                    onOpenDocument: { url in
                        _ = hostContext.documentsWorkspace?.open(path: url.path)
                    }
                )
            } else {
                Color.clear
            }
        }
        .onChange(of: isActive) { active in
            if active {
                tab.textModel?.applyPendingSourceFocus()
            } else {
                KiteWorkbenchFocus.releaseSoon(in: hostContext.window)
            }
        }
    }
}
