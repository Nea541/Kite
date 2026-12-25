import AppKit
import Combine
import SwiftUI

private struct KiteSidebarToggleButton: View {
    let title: String
    let systemName: String
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 16, weight: .semibold))
                .symbolRenderingMode(.hierarchical)
                .frame(width: 34, height: 34)
                .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                .background {
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(isHovering ? Color.primary.opacity(0.075) : Color.clear)
                }
        }
        .buttonStyle(.plain)
        .foregroundStyle(isHovering ? Color.primary : Color.secondary)
        .onHover { isHovering = $0 }
        .help(title)
        .accessibilityLabel(title)
        .accessibilityIdentifier("sidebar.toggle")
    }
}

struct ContentView: View {
    @ObservedObject var model: KiteModel
    let embedsInWorkbench: Bool
    @ObservedObject private var gitService = KiteGitService.shared
    @StateObject private var agent = KiteAgentPanelModel.shared
    @StateObject private var v2: KiteMainWorkbenchV2Coordinator

    private var showsSidebar: Bool {
        get { model.preferences.sidebarVisible }
        nonmutating set { model.setSidebarVisible(newValue) }
    }

    private var showsPreview: Bool {
        get { model.preferences.previewVisible }
        nonmutating set { model.setPreviewVisible(newValue) }
    }

    private var showsPreviewBinding: Binding<Bool> {
        Binding(get: { showsPreview }, set: { showsPreview = $0 })
    }
    @State private var rightPaneMode: KiteRightPaneMode = .preview
    @State private var isEditingAddress = false
    @FocusState private var addressFocused: Bool
    @FocusState private var toolbarSearchFocused: Bool
    @State private var focusedBrowserEntryPath: String?

    init(model: KiteModel, embedsInWorkbench: Bool = false) {
        self.model = model
        self.embedsInWorkbench = embedsInWorkbench
        _v2 = StateObject(wrappedValue: KiteMainWorkbenchV2Coordinator(model: model))
    }

    var body: some View {
        rootContent
            .frame(minWidth: embedsInWorkbench ? 0 : 1000, minHeight: embedsInWorkbench ? 0 : 660)
            .ignoresSafeArea(.container, edges: embedsInWorkbench ? Edge.Set() : .top)
            .background {
                KiteWindowConfigurator()
                if !embedsInWorkbench {
                    KiteWindowWorkspaceExpansionBridge(
                        model: v2.extensionWorkspace,
                        rightPaneExpansionWidth: showsPreview
                            ? KiteTheme.rightPaneWidth
                            : 0
                    )
                }
                KiteGlobalKeyboardMonitor(
                    handler: handleKeyboardEvent,
                    mouseDownHandler: handleGlobalMouseDown
                )
            }
            .onAppear(perform: handleAppear)
            .onChange(of: model.focusedAddressRequest) { _ in
                beginAddressEditing()
            }
            .onChange(of: model.currentPath) { _ in
                v2.synchronize(model: model)
                synchronizeAgentContext()
            }
            .onChange(of: focusedBrowserEntryPath) { path in
                guard path != nil else { return }
                toolbarSearchFocused = false
                addressFocused = false
            }
            .onChange(of: toolbarSearchFocused) { focused in
                if focused {
                    focusedBrowserEntryPath = nil
                }
            }
            .onChange(of: addressFocused) { focused in
                if focused {
                    focusedBrowserEntryPath = nil
                }
            }
            .onChange(of: model.tabs.map(\.id)) { _ in
                v2.synchronize(model: model)
            }
            .onChange(of: model.selectedColumnEntries.map(\.path)) { _ in
                synchronizeAgentContext()
            }
            .onChange(of: v2.curtainModel.query) { query in
                v2.updateCurtainQuery(query)
            }
            .onChange(of: agent.presentationToken) { _ in
                showsPreview = true
                rightPaneMode = .agent
            }
            .onReceive(NotificationCenter.default.publisher(for: .kiteAgentProfilesDidChange)) { _ in
                agent.refreshAgentProfiles(core: model.core)
            }
            .animation(.snappy(duration: 0.22), value: showsSidebar)
            .environmentObject(agent)
    }

    private var rootContent: some View {
        ZStack(alignment: .topLeading) {
            if embedsInWorkbench {
                Color.clear
            } else {
                KiteGlassBackdrop()
            }

            HStack(spacing: 0) {
                if showsSidebar {
                    sidebarColumn
                        .transition(.move(edge: .leading).combined(with: .opacity))
                }

                fileWorkspace
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }

            if !embedsInWorkbench && !showsSidebar {
                windowSidebarRevealToggle
            }
        }
    }

    private var windowSidebarToggle: some View {
        KiteSidebarToggleButton(
            title: "隐藏侧边栏",
            systemName: "sidebar.left"
        ) {
            withAnimation(.snappy(duration: 0.22)) {
                showsSidebar.toggle()
            }
        }
    }

    private var windowSidebarRevealToggle: some View {
        KiteSidebarToggleButton(
            title: "显示侧边栏",
            systemName: "sidebar.left"
        ) {
            withAnimation(.snappy(duration: 0.22)) {
                showsSidebar.toggle()
            }
        }
        .padding(.leading, KiteTheme.trafficLightInset + 2)
        .padding(.top, 2)
    }

    private func handleAppear() {
        PerformanceTrace.markOnce("macos.content_view_appeared")
        v2.activate()
        model.setActiveWorkbenchTab("files")
        KiteInteractionV2Integration.shared.install(model: model)
        KiteInteractionV2Integration.shared.setAgentOpener { [weak model, weak agent] folderPath in
            guard let model, let agent else { return false }
            return KiteAgentWindowController.show(
                model: model,
                agent: agent,
                folderPath: folderPath,
                navigatorDataSource: KiteEditorNavigatorDataSource(model: model)
            )
        }
        v2.synchronize(model: model)
        agent.contextMode = .followSelection
        synchronizeAgentContext()
    }

    private func synchronizeAgentContext() {
        let selected = model.selectedColumnEntries
        if !selected.isEmpty {
            agent.updateFollowedSelection(entries: selected)
        } else if agent.contextMode == .followSelection,
                  model.currentPath != agent.selectedFolderPath {
            agent.workspace.selectFolder(model.currentPath)
        }
    }

    private func handleKeyboardEvent(_ event: NSEvent) -> Bool {
        if let shortcut = KiteFileSessionTabShortcut.parse(event: event) {
            switch shortcut {
            case .index(let index):
                guard model.tabs.indices.contains(index) else { return false }
                model.activateTab(id: model.tabs[index].id)
                return true
            case .cycle(let forward):
                if forward {
                    model.nextTab()
                } else {
                    model.previousTab()
                }
                return true
            }
        }

        if let shortcut = KiteMainWindowTabShortcut.parse(
            event: event,
            hasFocusedSelection: hasFocusedBrowserSelection(in: event)
        ) {
            switch shortcut {
            case .inspector:
                rightPaneMode = .preview
                showsPreview = true
            case .staging:
                v2.extensionWorkspace.expand()
            }
            return true
        }

        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if flags == [.command, .shift],
           event.charactersIgnoringModifiers?.lowercased() == "a" {
            return v2.addCurrentSelectionToStaging()
        }
        return model.handleGlobalKey(event)
    }

    private func handleGlobalMouseDown(_: NSEvent) {
        focusedBrowserEntryPath = nil
    }

    private func hasFocusedBrowserSelection(in event: NSEvent) -> Bool {
        guard let focusedPath = focusedBrowserEntryPath,
              model.isBrowserEntrySelected(path: focusedPath) else {
            return false
        }
        guard let responder = event.window?.firstResponder else { return true }
        return !(responder is NSTextView || responder is NSTextField || responder is NSSearchField)
    }

    private var sidebarColumn: some View {
        VStack(spacing: 0) {
            if !embedsInWorkbench {
                HStack(spacing: 0) {
                    Spacer(minLength: 0)
                    windowSidebarToggle
                }
                .padding(.trailing, 4)
                .frame(height: 36)
            }

            KiteSidebar(model: model)
                .frame(maxHeight: .infinity)
        }
        .frame(width: KiteTheme.sidebarWidth)
        .background {
            KiteNavigationSurface()
        }
        .overlay(alignment: .trailing) {
            Rectangle()
                .fill(Color.primary.opacity(0.10))
                .frame(width: 0.5)
        }
    }

    private var fileWorkspace: some View {
        VStack(spacing: 0) {
            tabBarHeader
            Divider()

            HStack(spacing: 0) {
                KiteExtensionWorkspaceView(model: v2.extensionWorkspace)

                Divider()

                ZStack(alignment: .top) {
                    VStack(spacing: 0) {
                        toolbar
                        Divider()
                        pathBar
                        Divider()

                        if model.isInitialWorkspaceLoading {
                            initialWorkspaceLoadingState
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                        } else {
                            KiteColumnBrowser(
                                model: model,
                                showsPreview: showsPreviewBinding,
                                rightPaneMode: $rightPaneMode,
                                focusedEntryPath: $focusedBrowserEntryPath
                            )
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                        }

                        Divider()
                        statusBar
                    }

                    KiteRecentDirectoryCurtain(model: v2.curtainModel)
                        .padding(.top, 6)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private var initialWorkspaceLoadingState: some View {
        VStack(spacing: 10) {
            ProgressView()
                .controlSize(.small)
            Text("正在载入目录…")
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("正在载入目录")
    }

    private var chromeLeadingInset: CGFloat {
        if showsSidebar || embedsInWorkbench { return 0 }
        return KiteTheme.trafficLightInset
    }

    private var tabBarHeader: some View {
        HStack(spacing: 6) {
            Color.clear
                .frame(width: chromeLeadingInset, height: 32)
                .contentShape(Rectangle())

            tabBar
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 8)
        .frame(height: 36)
        .background(.bar)
    }

    private var toolbar: some View {
        HStack(spacing: 8) {
            toolbarNavigationIsland

            Spacer(minLength: 16)

            toolbarToolsIsland
            toolbarActionIsland
            toolbarMoreMenu

            KiteToolbarSearchField(model: model, focused: $toolbarSearchFocused)
                .frame(minWidth: 190, idealWidth: 235, maxWidth: 280)
        }
        .padding(.horizontal, 10)
        .frame(height: 40)
        .background(.bar)
    }

    private var pathBar: some View {
        addressBar
            .padding(.horizontal, 8)
            .frame(height: 30)
            .background(
                embedsInWorkbench
                    ? Color.clear
                    : Color(nsColor: .windowBackgroundColor).opacity(0.16)
            )
    }

    private var toolbarNavigationIsland: some View {
        HStack(spacing: 1) {
            KiteToolbarIconButton(
                systemName: "chevron.left",
                title: "后退 (Command+[)",
                isEnabled: model.canGoBack
            ) {
                model.goBack()
            }

            KiteToolbarIconButton(
                systemName: "chevron.right",
                title: "前进 (Command+])",
                isEnabled: model.canGoForward
            ) {
                model.goForward()
            }

            Divider()
                .frame(height: 16)
                .padding(.horizontal, 1)

            KiteToolbarIconButton(
                systemName: "arrow.up",
                title: "上层文件夹 (Command+↑)",
                isEnabled: canNavigateUp
            ) {
                model.navigateUp()
            }

            KiteToolbarIconButton(
                systemName: "arrow.clockwise",
                title: "刷新"
            ) {
                model.refresh()
            }
        }
        .padding(.horizontal, 2)
        .frame(height: 34)
        .background(
            Color.primary.opacity(0.045),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
    }

    private var toolbarActionIsland: some View {
        HStack(spacing: 1) {
            toolbarOpenMenu

            Divider()
                .frame(height: 16)
                .padding(.horizontal, 1)

            KiteToolbarIconButton(
                systemName: "sidebar.right",
                title: showsPreview ? "隐藏检查器 (⌘⌥I)" : "显示检查器 (⌘⌥I)",
                isActive: showsPreview
            ) {
                showsPreview.toggle()
            }

            KiteExtensionWorkspaceToggle(model: v2.extensionWorkspace)
        }
        .padding(.horizontal, 2)
        .frame(height: 34)
        .background(
            Color.primary.opacity(0.045),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
    }

    private var toolbarToolsIsland: some View {
        let gitAvailable = model.columns.last?.gitAvailable == true
        return HStack(spacing: 1) {
            KiteToolbarIconButton(
                systemName: "arrow.triangle.branch",
                title: gitAvailable ? "Git 客户端" : "Git 客户端（当前目录不是 Git 仓库）",
                isEnabled: gitAvailable
            ) {
                guard gitAvailable else { return }
                KiteGitClientWindowController.show(model: model, repositoryPath: model.currentPath)
            }
            .accessibilityIdentifier("toolbar.tools.git")

            KiteToolbarIconButton(
                systemName: "doc.text",
                title: "Documents"
            ) {
                _ = KiteDocumentsWindowController.show(model: model)
            }
            .accessibilityIdentifier("toolbar.tools.documents")

            KiteToolbarIconButton(
                systemName: "sparkles",
                title: "Agent"
            ) {
                _ = KiteAgentWindowController.show(
                    model: model,
                    agent: agent,
                    folderPath: model.currentPath,
                    navigatorDataSource: KiteEditorNavigatorDataSource(model: model)
                )
            }
            .accessibilityIdentifier("toolbar.tools.agent")
        }
        .padding(.horizontal, 2)
        .frame(height: 34)
        .background(
            Color.primary.opacity(0.045),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
    }

    private var toolbarOpenMenu: some View {
        let selectedEntries = model.selectedColumnEntries
        return Menu {
            Button("打开所选项目") {
                guard let entry = selectedEntries.first, selectedEntries.count == 1 else { return }
                openToolbarEntry(entry)
            }
            .disabled(selectedEntries.count != 1)

            Button("快速查看") {
                guard let entry = selectedEntries.first,
                      selectedEntries.count == 1,
                      !entry.isDirectory else { return }
                KitePlatform.openPreviewEntry(entry.path)
            }
            .disabled(selectedEntries.count != 1 || selectedEntries.first?.isDirectory == true)

            Divider()

            Button("打开 Mindmap 或文档…") {
                KiteMindmapWindowController.chooseAndOpen()
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "rectangle.portrait.and.arrow.forward")
                    .font(.system(size: 12, weight: .medium))
                Text("打开")
                    .font(.system(size: 11.5, weight: .medium))
                Image(systemName: "chevron.down")
                    .font(.system(size: 7, weight: .bold))
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 7)
            .frame(height: 30)
            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("打开文件或 Mindmap")
    }

    private var toolbarMoreMenu: some View {
        let selectedEntries = model.selectedColumnEntries
        let selectedPaths = selectedEntries.map(\.path)
        return Menu {
            Button(currentFolderIsFavorite ? "取消收藏当前文件夹" : "收藏当前文件夹") {
                model.toggleFavorite(
                    path: model.currentPath,
                    name: currentFolderName,
                    isDirectory: true
                )
            }

            Divider()

            Button(selectedEntries.count > 1 ? "拷贝所选项目" : "拷贝选中项目") {
                model.copyFiles(selectedPaths)
            }
            .disabled(selectedEntries.isEmpty)

            Button(selectedEntries.count > 1 ? "剪切所选项目" : "剪切选中项目") {
                model.cutFiles(selectedPaths)
            }
            .disabled(selectedEntries.isEmpty)

            Button("粘贴文件") {
                model.pasteFiles(into: model.currentPath)
            }

            Button("新建文件夹") {
                model.createFolder(in: model.currentPath)
            }
            .disabled(!KitePlatform.canModify(model.currentPath))

            Divider()

            Button("全局搜索…") {
                KiteGlobalSearchWindowController.shared.show(model: model)
            }
            .keyboardShortcut("f", modifiers: [.command, .shift])
        } label: {
            Image(systemName: "ellipsis.circle")
                .font(.system(size: 14, weight: .medium))
                .symbolRenderingMode(.hierarchical)
                .frame(width: 30, height: 30)
                .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("更多文件操作")
        .accessibilityLabel("更多文件操作")
    }

    private func openToolbarEntry(_ entry: BrowserEntry) {
        if entry.isDirectory {
            model.loadRoot(entry.path)
        } else {
            KitePlatform.open(entry.path)
        }
    }

    private var tabBar: some View {
        HStack(spacing: 2) {
            ScrollView(.horizontal) {
                HStack(spacing: 2) {
                    ForEach(model.tabs) { tab in
                        KiteTabItem(
                            model: model,
                            tab: tab,
                            isActive: model.activeTabID == tab.id,
                            closeOthers: { v2.closeOtherTabs(keeping: tab.id) },
                            duplicate: { v2.duplicateTab(tab) }
                        )
                    }

                    KiteTabAddButton(
                        action: { v2.presentNewTabCurtain() },
                        help: "新建页签（打开近期目录）",
                        accessibilityLabel: "新建页签"
                    )
                }
                .padding(.vertical, 2)
            }
            .scrollIndicators(.hidden)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var addressBar: some View {
        HStack(spacing: 5) {
            Image(systemName: "point.topleft.down.to.point.bottomright.curvepath")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
                .padding(.leading, 7)

            if isEditingAddress {
                TextField("输入路径", text: $model.address)
                    .textFieldStyle(.plain)
                    .font(.system(size: 11.5, design: .monospaced))
                    .focused($addressFocused)
                    .onSubmit {
                        commitAddress()
                    }
                    .onExitCommand {
                        cancelAddressEditing()
                    }

                Button("前往") {
                    commitAddress()
                }
                .buttonStyle(.plain)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Color.accentColor)
                .padding(.horizontal, 8)
                .frame(height: 26)
                .background(Color.accentColor.opacity(0.12), in: Capsule())
            } else {
                breadcrumbs
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .onTapGesture(count: 2) {
                        beginAddressEditing()
                    }
            }
        }
        .padding(.horizontal, 4)
        .frame(maxWidth: .infinity)
        .frame(height: 26)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        // Auxiliary Surface: path-bar editing and location actions are not file targets.
        .contextMenu {
            Button("编辑路径") { beginAddressEditing() }
            Button("拷贝当前路径") { KitePlatform.copyPath(model.currentPath) }
            Button("在 Finder 中显示") { KitePlatform.revealInFinder(model.currentPath) }
        }
    }

    private var breadcrumbs: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 2) {
                ForEach(breadcrumbParts) { part in
                    Button {
                        model.loadRoot(part.path)
                    } label: {
                        Text(part.title)
                            .font(.system(
                                size: 11.5,
                                weight: part.isCurrent ? .semibold : .regular
                            ))
                            .foregroundStyle(part.isCurrent ? Color.primary : Color.secondary)
                            .lineLimit(1)
                            .padding(.horizontal, 5)
                            .frame(height: 24)
                            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .background {
                        if part.isCurrent {
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(Color.accentColor.opacity(0.10))
                        }
                    }
                    .help(part.path)
                    .accessibilityLabel("打开 \(part.title)")

                    if !part.isCurrent {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 7.5, weight: .bold))
                            .foregroundStyle(.quaternary)
                    }
                }
            }
            .padding(.horizontal, 1)
        }
        .scrollIndicators(.hidden)
    }

    private var currentFolderIsFavorite: Bool {
        model.isFavorite(path: model.currentPath)
    }

    private var currentFolderName: String {
        let displayName = FileManager.default.displayName(atPath: model.currentPath)
        if !displayName.isEmpty {
            return displayName
        }
        let lastName = URL(fileURLWithPath: model.currentPath).lastPathComponent
        return lastName.isEmpty ? model.currentPath : lastName
    }

    private var statusBar: some View {
        let selectedEntries = model.selectedColumnEntries
        let selectedBytes = selectedEntries
            .filter { !$0.isDirectory }
            .reduce(UInt64(0)) { $0 &+ $1.size }
        return HStack(spacing: 8) {
            if showsPrimaryStatusMessage {
                Image(systemName: statusSystemImage)
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(statusAccent)

                Text(statusText)
                    .font(.system(size: 10.5))
                    .foregroundStyle(statusAccent)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            HStack(spacing: 5) {
                if model.errorMessage == nil {
                    Circle()
                        .fill(Color.green)
                        .frame(width: 5, height: 5)
                }

                Text("\(model.columns.last?.totalEntries ?? 0) 个项目")
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.secondary)
            }

            if !selectedEntries.isEmpty {
                Text("\(selectedEntries.count) 已选择")
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.secondary)
            }

            if let availableText {
                Text("· \(availableText) 可用")
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.tertiary)
            }

            if let download = model.updateDownload {
                if let fraction = download.fraction {
                    ProgressView(value: fraction)
                        .progressViewStyle(.linear)
                        .frame(width: 96)
                }

                Text(download.summaryText)
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }

            if let operation = gitService.operation {
                if let fraction = operation.progress.fraction {
                    ProgressView(value: fraction)
                        .progressViewStyle(.linear)
                        .frame(width: 96)
                } else {
                    ProgressView()
                        .controlSize(.mini)
                }

                Text(operation.progress.message.isEmpty ? operation.label : operation.progress.message)
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)

                Button("取消") {
                    gitService.cancel()
                }
                .buttonStyle(.plain)
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(Color.accentColor)
                .disabled(operation.progress.cancelled)
            }

            if !selectedEntries.isEmpty, selectedBytes > 0 {
                Text(ByteCountFormatter.string(
                    fromByteCount: Int64(clamping: selectedBytes),
                    countStyle: .file
                ))
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.tertiary)
            }

            Spacer(minLength: 8)

            if let skipped = model.columns.last?.skipped, skipped > 0 {
                Text("已跳过 \(skipped)")
                    .font(.system(size: 10.5, design: .rounded))
                    .foregroundStyle(.tertiary)
            }

            if model.columns.last?.gitAvailable == true {
                Button {
                    KiteGitClientWindowController.show(model: model, repositoryPath: model.currentPath)
                } label: {
                    KiteStatusBadge(title: "Git", systemImage: "arrow.triangle.branch")
                }
                .buttonStyle(.plain)
                .help("打开 Git 客户端")
            }

            if model.columns.last?.svnAvailable == true {
                KiteStatusBadge(title: "SVN", systemImage: "arrow.triangle.branch")
            }
        }
        .padding(.horizontal, 9)
        .frame(height: 24)
        .background(Color(nsColor: .windowBackgroundColor).opacity(0.58))
        .overlay(alignment: .top) {
            Divider().opacity(0.72)
        }
    }

    private var canNavigateUp: Bool {
        URL(fileURLWithPath: model.currentPath).deletingLastPathComponent().path
            != model.currentPath
    }

    private var showsPrimaryStatusMessage: Bool {
        model.errorMessage != nil
            || model.gitStatusMessage != nil
            || model.updateStatusMessage != nil
            || model.updateInProgress
    }

    private var availableText: String? {
        guard let freeBytes = currentVolumeFreeBytes else { return nil }
        return ByteCountFormatter.string(
            fromByteCount: Int64(clamping: freeBytes),
            countStyle: .file
        )
    }

    private var currentVolumeFreeBytes: UInt64? {
        let currentPath = model.currentPath
        let candidates = model.volumes.filter { volume in
            let root = URL(fileURLWithPath: volume.path).standardizedFileURL.path
            if root == "/" { return currentPath.hasPrefix("/") }
            return currentPath == root || currentPath.hasPrefix(root + "/")
        }
        return candidates.max { left, right in
            left.path.count < right.path.count
        }?.freeBytes
    }

    private var statusText: String {
        if let error = model.errorMessage {
            return error
        }
        if let gitStatus = model.gitStatusMessage {
            return gitStatus
        }
        if let update = model.updateStatusMessage {
            return update
        }
        if model.updateInProgress {
            return "正在检查更新…"
        }
        let name = FileManager.default.displayName(atPath: model.currentPath)
        return name.isEmpty ? model.currentPath : name
    }

    private var statusAccent: Color {
        model.errorMessage == nil ? Color.secondary : Color.red
    }

    private var statusSystemImage: String {
        if model.errorMessage != nil {
            return "exclamationmark.triangle.fill"
        }
        if model.updateInProgress || model.updateStatusMessage != nil {
            return "arrow.triangle.2.circlepath"
        }
        return "wind"
    }

    private var breadcrumbParts: [KiteBreadcrumbPart] {
        let url = URL(fileURLWithPath: model.currentPath).standardizedFileURL
        let components = url.pathComponents
        guard !components.isEmpty else { return [] }

        var current = URL(fileURLWithPath: "/", isDirectory: true)
        var parts: [KiteBreadcrumbPart] = []

        for component in components {
            if component == "/" {
                let title = FileManager.default.displayName(atPath: "/")
                parts.append(KiteBreadcrumbPart(title: title, path: "/"))
                continue
            }

            current.appendPathComponent(component, isDirectory: true)
            parts.append(
                KiteBreadcrumbPart(
                    title: FileManager.default.displayName(atPath: current.path),
                    path: current.path
                )
            )
        }

        guard let last = parts.indices.last else { return parts }
        for index in parts.indices {
            parts[index].isCurrent = index == last
        }
        return parts
    }

    private func beginAddressEditing() {
        model.address = model.currentPath
        isEditingAddress = true
        DispatchQueue.main.async {
            addressFocused = true
        }
    }

    private func commitAddress() {
        model.submitAddress(model.address)
        isEditingAddress = false
        addressFocused = false
    }

    private func cancelAddressEditing() {
        model.address = model.currentPath
        isEditingAddress = false
        addressFocused = false
    }
}

private struct KiteToolbarSearchField: View {
    @ObservedObject var model: KiteModel
    @FocusState.Binding var focused: Bool

    private var isSearching: Bool {
        model.activeColumnSearchPath != nil
    }

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(focused ? Color.accentColor : Color.secondary)

            TextField(
                "搜索当前目录",
                text: Binding(
                    get: { model.columnSearchText },
                    set: { text in
                        if model.activeColumnSearchPath == nil {
                            model.beginColumnSearch()
                        }
                        model.setColumnSearchText(text)
                    }
                )
            )
            .textFieldStyle(.plain)
            .font(.system(size: 11.5))
            .focused($focused)
            .onSubmit {
                guard let path = model.activeColumnSearchPath else { return }
                model.submitColumnSearch(path: path)
            }

            if model.columnSearchLoading {
                ProgressView()
                    .controlSize(.small)
            }

            if isSearching {
                Button {
                    if let path = model.activeColumnSearchPath {
                        model.clearColumnSearch(path: path)
                    }
                    focused = false
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 11))
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
                .help("关闭搜索")
                .accessibilityLabel("关闭搜索")
            } else {
                Text("⌘F")
                    .font(.system(size: 9, design: .rounded))
                    .foregroundStyle(.tertiary)
            }
        }
        .padding(.horizontal, 9)
        .frame(height: 30)
        .background(
            Color.primary.opacity(0.045),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(
                    focused ? Color.accentColor.opacity(0.45) : Color.primary.opacity(0.07),
                    lineWidth: 0.75
                )
        }
        .onChange(of: model.focusedColumnSearchRequest) { _ in
            focused = true
        }
        .onExitCommand {
            if let path = model.activeColumnSearchPath {
                model.clearColumnSearch(path: path)
            }
            focused = false
        }
        .help("搜索当前目录 (⌘F)")
        .accessibilityLabel("搜索当前目录")
    }
}

private struct KiteTabItem: View {
    @ObservedObject var model: KiteModel
    let tab: BrowserTab
    let isActive: Bool
    let closeOthers: () -> Void
    let duplicate: () -> Void

    var body: some View {
        let closeAction: (() -> Void)? = model.canCloseTab
            ? { model.closeTab(id: tab.id) }
            : nil
        KiteTabButton(
            title: tab.title,
            systemImage: "folder.fill",
            isActive: isActive,
            width: 154,
            closeHelp: "关闭页签",
            tabAccessibilityLabel: "切换到 \(tab.title)",
            activate: { model.activateTab(id: tab.id) },
            close: closeAction
        )
        // Auxiliary Surface: tab controls remain separate from the file context Composer.
        .contextMenu {
            let state = KiteTabContextMenuState(
                title: tab.title,
                path: tab.currentPath,
                canClose: model.canCloseTab,
                canCloseOthers: model.tabs.count > 1
            )
            ForEach(Array(KiteTabContextMenuPlanner.groups(for: state).enumerated()), id: \.offset) { _, group in
                if let title = group.title {
                    Text(title)
                }
                ForEach(group.items, id: \.command) { item in
                    Button(item.title) {
                        perform(item.command)
                    }
                    .disabled(!item.enabled)
                }
            }
        }
    }

    private func perform(_ command: KiteTabContextMenuCommand) {
        switch command {
        case .activate:
            model.activateTab(id: tab.id)
        case .close:
            model.closeTab(id: tab.id)
        case .closeOthers:
            closeOthers()
        case .duplicate:
            duplicate()
        case .copyPath:
            KitePlatform.copyPath(tab.currentPath)
        case .reveal:
            KitePlatform.revealInFinder(tab.currentPath)
        case .systemNative:
            KitePlatform.revealInFinder(tab.currentPath)
        }
    }
}

private struct KiteBreadcrumbPart: Identifiable {
    let title: String
    let path: String
    var isCurrent = false

    var id: String { path }
}

private struct KiteStatusBadge: View {
    let title: String
    let systemImage: String

    var body: some View {
        Label(title, systemImage: systemImage)
            .font(.system(size: 9, weight: .semibold))
            .foregroundStyle(.tertiary)
            .labelStyle(.titleAndIcon)
            .padding(.horizontal, 2)
            .padding(.vertical, 1)
    }
}
