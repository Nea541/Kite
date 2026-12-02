import AppKit
import Combine
import SwiftUI

struct ContentView: View {
    @ObservedObject var model: KiteModel
    let embedsInWorkbench: Bool
    @ObservedObject private var gitService = KiteGitService.shared
    @StateObject private var agent = KiteAgentPanelModel()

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
    }

    var body: some View {
        ZStack {
            if embedsInWorkbench {
                Color.clear
            } else {
                KiteGlassBackdrop()
            }

            VStack(spacing: 0) {
                tabBarHeader
                header

                HStack(spacing: KiteTheme.contentGap) {
                    if showsSidebar {
                        KiteSidebar(model: model)
                            .transition(.move(edge: .leading).combined(with: .opacity))
                    }

                    VStack(spacing: KiteTheme.contentGap) {
                        KiteColumnBrowser(
                            model: model,
                            showsPreview: showsPreviewBinding,
                            rightPaneMode: $rightPaneMode
                        )
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                        statusBar
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                .padding(.horizontal, KiteTheme.windowContentInset)
                .padding(.bottom, 12)
            }
        }
        .frame(minWidth: embedsInWorkbench ? 0 : 1000, minHeight: embedsInWorkbench ? 0 : 660)
        .ignoresSafeArea(.container, edges: embedsInWorkbench ? Edge.Set() : .top)
        .background {
            KiteWindowConfigurator()
            KiteGlobalKeyboardMonitor { event in
                guard model.activeWorkbenchTabID == "files" else { return false }
                return model.handleGlobalKey(event)
            }
        }
        .onAppear {
            PerformanceTrace.markOnce("macos.content_view_appeared")
        }
        .onChange(of: model.focusedAddressRequest) { _ in
            beginAddressEditing()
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

    private var chromeLeadingInset: CGFloat {
        embedsInWorkbench ? 0 : KiteTheme.trafficLightInset
    }

    private var tabBarHeader: some View {
        HStack(spacing: 0) {
            Color.clear
                .frame(width: chromeLeadingInset, height: 38)
                .contentShape(Rectangle())

            tabBar
        }
        .padding(.horizontal, KiteTheme.windowContentInset)
        .padding(.bottom, 8)
        .frame(height: KiteTheme.windowChromeHeight)
    }

    private var header: some View {
        KiteGlassEffectContainer(spacing: KiteTheme.toolbarGap) {
            HStack(spacing: KiteTheme.toolbarGap) {
                toolbarLeadingControls
                addressBar
                actionControls
            }
            .padding(.horizontal, KiteTheme.windowContentInset)
            .frame(height: KiteTheme.windowChromeHeight)
        }
    }

    private var toolbarLeadingControls: some View {
        HStack(spacing: KiteTheme.toolbarGap) {
            Color.clear
                .frame(
                    width: chromeLeadingInset,
                    height: KiteTheme.toolbarControlHeight
                )
                .contentShape(Rectangle())

            KiteToolbarIconButton(
                systemName: "sidebar.left",
                title: showsSidebar ? "隐藏侧边栏" : "显示侧边栏",
                isActive: showsSidebar
            ) {
                withAnimation(.snappy(duration: 0.22)) {
                    showsSidebar.toggle()
                }
            }
            .padding(.horizontal, 4)
            .frame(width: 38, height: KiteTheme.toolbarControlHeight)
            .kiteGlass(.panel, cornerRadius: KiteTheme.controlRadius)

            KiteToolbarIconButton(
                systemName: "rectangle.split.3x1",
                title: "打开工作区编辑器"
            ) {
                KitePlatform.openWorkspaceEditor(model.currentPath, capability: model.capability)
            }
            .frame(width: 38, height: KiteTheme.toolbarControlHeight)
            .kiteGlass(.panel, cornerRadius: KiteTheme.controlRadius)

            navigationControls
            Spacer(minLength: 0)
        }
        .frame(width: KiteTheme.toolbarLeadingWidth)
        .frame(height: KiteTheme.toolbarControlHeight)
    }

    private var tabBar: some View {
        KiteGlassEffectContainer(spacing: 7) {
            HStack(spacing: 7) {
                ScrollView(.horizontal) {
                    HStack(spacing: 5) {
                        ForEach(model.tabs) { tab in
                            KiteTabItem(
                                model: model,
                                tab: tab,
                                isActive: model.activeTabID == tab.id
                            )
                        }
                    }
                    .padding(.vertical, 3)
                }
                .scrollIndicators(.hidden)

                KiteToolbarIconButton(
                    systemName: "plus",
                    title: "新建页签"
                ) {
                    model.newTab()
                }

                Rectangle()
                    .fill(Color.primary.opacity(0.08))
                    .frame(width: 0.5, height: 18)
                    .padding(.horizontal, 1)

                KiteToolbarIconButton(
                    systemName: "rectangle.righthalf.inset.filled",
                    title: showsPreview && rightPaneMode == .preview ? "隐藏预览" : "显示预览",
                    isActive: showsPreview && rightPaneMode == .preview
                ) {
                    if showsPreview && rightPaneMode == .preview {
                        showsPreview = false
                    } else {
                        showsPreview = true
                        rightPaneMode = .preview
                    }
                }

                KiteToolbarIconButton(
                    systemName: "sparkles",
                    title: showsPreview && rightPaneMode == .agent ? "隐藏 Agent" : "显示 Agent",
                    isActive: showsPreview && rightPaneMode == .agent
                ) {
                    if showsPreview && rightPaneMode == .agent {
                        showsPreview = false
                    } else {
                        showsPreview = true
                        rightPaneMode = .agent
                    }
                }
            }
            .padding(.horizontal, 6)
            .frame(height: 38)
            .kiteGlass(.panel, cornerRadius: 14)
        }
    }

    private var navigationControls: some View {
        HStack(spacing: 2) {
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
        .padding(.horizontal, 4)
        .frame(height: KiteTheme.toolbarControlHeight)
        .kiteGlass(.panel, cornerRadius: KiteTheme.controlRadius)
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

                KiteToolbarIconButton(
                    systemName: "pencil",
                    title: "编辑路径 (Command+L)"
                ) {
                    beginAddressEditing()
                }
                .scaleEffect(0.88)
            }
        }
        .padding(.horizontal, 5)
        .frame(maxWidth: .infinity)
        .frame(height: KiteTheme.toolbarControlHeight)
        .kiteGlass(.panel, cornerRadius: KiteTheme.controlRadius)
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
                systemName: "magnifyingglass",
                title: "全局搜索 (⌘⇧F)",
                isActive: KiteGlobalSearchWindowController.shared.isVisible
            ) {
                KiteGlobalSearchWindowController.shared.show(model: model)
            }

            KiteToolbarIconButton(
                systemName: "point.3.connected.trianglepath.dotted",
                title: "打开 Mindmap (⌘⇧M)"
            ) {
                KiteMindmapWindowController.chooseAndOpen()
            }

            if model.columns.last?.gitAvailable == true {
                KiteToolbarIconButton(
                    systemName: "point.3.connected.trianglepath.dotted",
                    title: "打开 Git Graph"
                ) {
                    model.openGitLog(path: model.currentPath, scope: .repository)
                }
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
        }
        .padding(.horizontal, 4)
        .frame(height: KiteTheme.toolbarControlHeight)
        .fixedSize(horizontal: true, vertical: false)
        .kiteGlass(.panel, cornerRadius: KiteTheme.controlRadius)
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
        .padding(.horizontal, 12)
        .frame(height: 30)
        .kiteGlass(.panel, cornerRadius: 12)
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
        .frame(width: 174, height: 28)
        .background {
            if isActive {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .kiteGlass(.selection, cornerRadius: 9)
            } else if isHovering {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(Color.primary.opacity(0.055))
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        .onHover { isHovering = $0 }
        // Auxiliary Surface: tab controls remain separate from the file context Composer.
        .contextMenu {
            Button("关闭页签") { model.closeTab(id: tab.id) }
                .disabled(!model.canCloseTab)
            Button("新建页签") { model.newTab() }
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
