import AppKit
import Combine
import SwiftUI

struct ContentView: View {
    @ObservedObject var model: KiteModel
    let embedsInWorkbench: Bool
    @ObservedObject private var gitService = KiteGitService.shared
    @StateObject private var agent = KiteAgentPanelModel()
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
                KiteGlobalKeyboardMonitor(handler: handleKeyboardEvent)
            }
            .onAppear(perform: handleAppear)
            .onChange(of: model.focusedAddressRequest) { _ in
                beginAddressEditing()
            }
            .onChange(of: model.currentPath) { _ in
                v2.synchronize(model: model)
                synchronizeAgentContext()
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

            if !embedsInWorkbench {
                windowSidebarToggle
            }
        }
    }

    private var windowSidebarToggle: some View {
        KiteToolbarIconButton(
            systemName: "sidebar.left",
            title: showsSidebar ? "隐藏侧边栏" : "显示侧边栏",
            isActive: showsSidebar
        ) {
            withAnimation(.snappy(duration: 0.22)) {
                showsSidebar.toggle()
            }
        }
        .scaleEffect(0.9)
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

        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if flags == [.command, .shift],
           event.charactersIgnoringModifiers?.lowercased() == "a" {
            return v2.addCurrentSelectionToStaging()
        }
        return model.handleGlobalKey(event)
    }

    private var sidebarColumn: some View {
        VStack(spacing: 0) {
            if !embedsInWorkbench {
                Color.clear
                    .frame(height: 30)
                    .contentShape(Rectangle())
            }

            KiteSidebar(model: model)
                .frame(maxHeight: .infinity)
        }
        .frame(width: KiteTheme.sidebarWidth)
        .background {
            KiteSidebarMaterialBackground()
                .ignoresSafeArea()
        }
        .overlay(alignment: .trailing) {
            Rectangle()
                .fill(Color.primary.opacity(0.10))
                .frame(width: 0.5)
        }
    }

    private var fileWorkspace: some View {
        HStack(spacing: 0) {
            KiteExtensionWorkspaceView(model: v2.extensionWorkspace)

            Divider()

            VStack(spacing: 0) {
                tabBarHeader
                Divider()

                ZStack(alignment: .top) {
                    VStack(spacing: 0) {
                        toolbar
                        Divider()
                        pathBar
                        Divider()

                        KiteColumnBrowser(
                            model: model,
                            showsPreview: showsPreviewBinding,
                            rightPaneMode: $rightPaneMode
                        )
                        .frame(maxWidth: .infinity, maxHeight: .infinity)

                        Divider()
                        statusBar
                    }

                    KiteRecentDirectoryCurtain(model: v2.curtainModel)
                        .padding(.top, 6)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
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
        HStack(spacing: 6) {
            toolbarLeadingControls
            Spacer(minLength: 12)
            actionControls
        }
        .padding(.horizontal, 8)
        .frame(height: 38)
        .background(.bar)
    }

    private var pathBar: some View {
        addressBar
            .padding(.horizontal, 8)
            .frame(height: 30)
            .background(embedsInWorkbench ? Color.clear : Color(nsColor: .windowBackgroundColor).opacity(0.16))
    }

    private var toolbarLeadingControls: some View {
        HStack(spacing: 3) {
            KiteExtensionWorkspaceToggle(model: v2.extensionWorkspace)

            Divider()
                .frame(height: 17)
                .padding(.horizontal, 2)

            navigationControls
        }
        .frame(height: 30)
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

                    Button {
                        v2.presentNewTabCurtain()
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 10.5, weight: .semibold))
                            .frame(width: 25, height: 25)
                            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                    .help("新建页签（打开近期目录）")
                    .accessibilityLabel("新建页签")
                }
                .padding(.vertical, 2)
            }
            .scrollIndicators(.hidden)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var navigationControls: some View {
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
        .frame(height: 30)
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

    private var actionControls: some View {
        let selectedEntries = model.selectedColumnEntries
        let selectedPaths = selectedEntries.map(\.path)
        return HStack(spacing: 2) {
            KiteGitBranchButton(model: model)
            KiteGitMenu(model: model, path: model.currentPath)
                .menuStyle(.borderlessButton)
                .fixedSize()

            KiteToolbarIconButton(
                systemName: "point.3.connected.trianglepath.dotted",
                title: "打开 Mindmap (⌘⇧M)"
            ) {
                KiteMindmapWindowController.chooseAndOpen()
            }

            if model.columns.last?.gitAvailable == true {
                KiteToolbarIconButton(
                    systemName: "arrow.triangle.branch",
                    title: "打开 Git 客户端 (⌘⇧G)"
                ) {
                    KiteGitClientWindowController.show(model: model, repositoryPath: model.currentPath)
                }
            }

            KiteToolbarIconButton(
                systemName: currentFolderIsFavorite ? "star.fill" : "star",
                title: currentFolderIsFavorite ? "取消收藏当前文件夹" : "收藏当前文件夹",
                isActive: currentFolderIsFavorite
            ) {
                model.toggleFavorite(
                    path: model.currentPath,
                    name: currentFolderName,
                    isDirectory: true
                )
            }

            if selectedEntries.count == 1, let selectedEntry = selectedEntries.first {
                KiteToolbarIconButton(
                    systemName: selectedEntry.isDirectory
                        ? "arrow.down.right"
                        : "arrow.up.forward.app",
                    title: selectedEntry.isDirectory ? "进入文件夹" : "打开文件"
                ) {
                    if selectedEntry.isDirectory {
                        model.loadRoot(selectedEntry.path)
                    } else {
                        KitePlatform.open(selectedEntry.path)
                    }
                }
            }

            KiteToolbarIconButton(
                systemName: "doc.on.doc",
                title: selectedEntries.count > 1 ? "拷贝所选项目" : "拷贝选中项目",
                isEnabled: !selectedEntries.isEmpty
            ) {
                model.copyFiles(selectedPaths)
            }

            KiteToolbarIconButton(
                systemName: "scissors",
                title: selectedEntries.count > 1 ? "剪切所选项目" : "剪切选中项目",
                isEnabled: !selectedEntries.isEmpty
            ) {
                model.cutFiles(selectedPaths)
            }

            KiteToolbarIconButton(
                systemName: "doc.on.clipboard",
                title: "粘贴文件"
            ) {
                model.pasteFiles(into: model.currentPath)
            }

            KiteToolbarIconButton(
                systemName: "folder.badge.plus",
                title: "新建文件夹",
                isEnabled: KitePlatform.canModify(model.currentPath)
            ) {
                model.createFolder(in: model.currentPath)
            }

            Divider()
                .frame(height: 17)
                .padding(.horizontal, 2)

            KiteToolbarIconButton(
                systemName: "bubble.left.and.bubble.right",
                title: "打开 Agent 窗口 (⌘⌥A)"
            ) {
                _ = KiteAgentWindowController.show(
                    model: model,
                    agent: agent,
                    folderPath: model.currentPath,
                    navigatorDataSource: KiteEditorNavigatorDataSource(model: model)
                )
            }

            KiteToolbarIconButton(
                systemName: rightPaneMode == .agent ? "sparkles" : "sidebar.right",
                title: showsPreview ? "隐藏检查器 (⌘⌥I)" : "显示检查器 (⌘⌥I)",
                isActive: showsPreview
            ) {
                showsPreview.toggle()
            }

            KiteToolbarIconButton(
                systemName: "magnifyingglass",
                title: "全局搜索 (⌘⇧F)",
                isActive: KiteGlobalSearchWindowController.shared.isVisible
            ) {
                KiteGlobalSearchWindowController.shared.show(model: model)
            }
        }
        .frame(height: 30)
        .fixedSize(horizontal: true, vertical: false)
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
            Image(systemName: statusSystemImage)
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(statusAccent)

            Text(statusText)
                .font(.system(size: 10.5))
                .foregroundStyle(statusAccent)
                .lineLimit(1)
                .truncationMode(.middle)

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

            Spacer(minLength: 8)

            if selectedEntries.count > 1 {
                Text(
                    "已选择 \(selectedEntries.count) 项 · "
                        + ByteCountFormatter.string(
                            fromByteCount: Int64(clamping: selectedBytes),
                            countStyle: .file
                        )
                )
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            } else if let selectedEntry = selectedEntries.first {
                Text(selectedEntry.name)
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            Text("\(model.columns.last?.entries.count ?? 0) 个项目")
                .font(.system(size: 10.5, design: .rounded))
                .foregroundStyle(.secondary)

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
        .background(.bar)
    }

    private var canNavigateUp: Bool {
        URL(fileURLWithPath: model.currentPath).deletingLastPathComponent().path
            != model.currentPath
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

private struct KiteTabItem: View {
    @ObservedObject var model: KiteModel
    let tab: BrowserTab
    let isActive: Bool
    let closeOthers: () -> Void
    let duplicate: () -> Void

    @State private var isHovering = false

    var body: some View {
        HStack(spacing: 4) {
            Button {
                model.activateTab(id: tab.id)
            } label: {
                HStack(spacing: 7) {
                    Image(systemName: "folder.fill")
                        .font(.system(size: 11, weight: .semibold))
                        .symbolRenderingMode(.hierarchical)
                        .foregroundStyle(isActive ? Color.accentColor : Color.secondary)

                    Text(tab.title)
                        .font(.system(size: 11.5, weight: isActive ? .semibold : .regular))
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("切换到 \(tab.title)")

            if model.canCloseTab {
                Button {
                    model.closeTab(id: tab.id)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 8, weight: .bold))
                        .frame(width: 18, height: 18)
                        .contentShape(RoundedRectangle(cornerRadius: 5, style: .continuous))
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("关闭页签")
                .accessibilityLabel("关闭页签")
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, 5)
        .frame(width: 154, height: 26)
        .background {
            if isActive {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .kiteGlass(.selection, cornerRadius: 8)
            } else if isHovering {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(Color.primary.opacity(0.055))
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .onHover { isHovering = $0 }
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
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Color.primary.opacity(0.045), in: Capsule())
    }
}
