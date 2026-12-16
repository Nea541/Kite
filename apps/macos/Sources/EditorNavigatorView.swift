import AppKit
import QuickLookUI
import SwiftUI
import UniformTypeIdentifiers

private func editorNavigatorVcsColor(_ status: EditorVcsStatus) -> Color {
    switch status {
    case .added: return .green
    case .modified, .propertyModified: return .blue
    case .deleted, .missing: return .red
    case .renamed: return .orange
    case .untracked: return .teal
    case .conflicted: return .purple
    case .external: return .secondary
    }
}

struct EditorNavigatorView: View {
    @ObservedObject var model: EditorNavigatorModel

    var reservesTrafficLightSpace = true
    var showsWindowTitleBar = true
    var showsLocationBar = true
    var showsNavigatorStatusBar = true
    var showsFileTreeToolbar = false
    var showsFileTreeActionBar = false
    var showsDocumentChromeBar = true
    var documentChromeBarHeight: CGFloat = 36
    var fileTreeToolbarHeight: CGFloat = 0
    var fileTreeActionBarHeight: CGFloat = 30
    var reservesTrafficLightSpaceInFileTreeToolbar = false
    var showsStatusBarPath = true
    var usesUnifiedSidebarSurface = false
    var minWidth: CGFloat = 260
    var idealWidth: CGFloat = 300
    var maxWidth: CGFloat = 360
    var onToggleSidebar: (() -> Void)? = nil

    @FocusState private var focusedField: FocusedField?
    @State private var isEditingLocation = false
    @State private var pendingActiveFileScroll = true

    private enum FocusedField: Hashable {
        case search
        case location
    }

    var body: some View {
        VStack(spacing: 0) {
            if showsFileTreeToolbar {
                if showsDocumentChromeBar {
                    documentChromeBar
                }
                fileTreeToolbar
                if showsFileTreeActionBar {
                    fileTreeActionBar
                }
                if model.vcsSummary.total > 0 {
                    vcsSummaryBar
                }
                if showsLocationBar {
                    locationBar
                }
            } else {
                VStack(spacing: 0) {
                    if showsWindowTitleBar {
                        titleBar
                    }
                    searchBar
                    if showsLocationBar {
                        locationBar
                    }
                }
                .background(Color.primary.opacity(0.018))
                .overlay(alignment: .bottom) {
                    Rectangle()
                        .fill(Color.primary.opacity(0.075))
                        .frame(height: 0.5)
                }
            }

            navigatorContent
            if showsNavigatorStatusBar {
                Divider()
                statusBar
                    .background(
                        usesUnifiedSidebarSurface
                            ? Color.clear
                            : Color.primary.opacity(0.018)
                    )
            }
        }
        .frame(minWidth: minWidth, idealWidth: idealWidth, maxWidth: maxWidth)
        .frame(maxHeight: .infinity)
        .background {
            KiteNavigationSurface()
        }
        .onAppear {
            pendingActiveFileScroll = model.activeEntry != nil
            model.reloadIfNeeded()
        }
        .onChange(of: model.focusRequest) { request in
            handleFocusRequest(request)
        }
        .onChange(of: model.context.activeFile?.path) { _ in
            pendingActiveFileScroll = model.activeEntry != nil
        }
    }

    private var titleBar: some View {
        HStack(spacing: 8) {
            if reservesTrafficLightSpace {
                Color.clear
                    .frame(width: 62, height: 1)
                    .allowsHitTesting(false)
            }

            Image(systemName: model.context.tool.systemImage)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(width: 18)

            VStack(alignment: .leading, spacing: 1) {
                Text(model.context.windowTitle)
                    .font(.system(size: 12, weight: .semibold))
                    .lineLimit(1)
                    .truncationMode(.middle)

                Text(model.context.folderName)
                    .font(.system(size: 9.5, weight: .medium))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .layoutPriority(1)

            Spacer(minLength: 4)

            EditorNavigatorIconButton(
                title: "定位当前文件",
                systemImage: "scope",
                isDisabled: model.activeEntry == nil
            ) {
                model.locateActiveFile()
            }

            EditorNavigatorIconButton(
                title: "刷新当前目录",
                systemImage: "arrow.clockwise"
            ) {
                _ = model.refresh()
            }
        }
        .padding(.horizontal, 10)
        .frame(height: 48)
        .background(EditorNavigatorWindowDragRegion())
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(model.context.tool.title) 窗口导航")
    }

    private var searchControl: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.tertiary)

            TextField("搜索当前目录", text: $model.searchText)
                .textFieldStyle(.plain)
                .font(.system(size: 12))
                .focused($focusedField, equals: .search)
                .accessibilityLabel("搜索当前目录")
                .accessibilityHint("输入文件名、路径或类型进行筛选")

            if !model.searchText.isEmpty {
                Button {
                    model.searchText = ""
                    focusedField = .search
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 11))
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("清除搜索")
            }
        }
        .padding(.horizontal, 9)
        .frame(height: 29)
        .background {
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(Color.primary.opacity(0.055))
                .overlay {
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.5)
                }
        }
    }

    private var searchBar: some View {
        searchControl
            .padding(.horizontal, 10)
            .padding(.bottom, 7)
    }

    private var documentChromeBar: some View {
        HStack(spacing: 8) {
            Color.clear
                .frame(width: max(KiteTheme.trafficLightInset - 10, 0), height: 1)
                .allowsHitTesting(false)

            Spacer(minLength: 8)

            EditorNavigatorIconButton(
                title: "折叠导航栏",
                systemImage: "sidebar.left",
                isDisabled: onToggleSidebar == nil,
                size: 28
            ) {
                onToggleSidebar?()
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, 4)
        .frame(height: documentChromeBarHeight)
        .background(EditorNavigatorWindowDragRegion())
        .background(
            usesUnifiedSidebarSurface
                ? Color.clear
                : Color.primary.opacity(0.012)
        )
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.075))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("导航栏全局工具栏")
    }

    private var fileTreeToolbar: some View {
        let expanded = fileTreeToolbarHeight > 0
        return HStack(spacing: 6) {
            if reservesTrafficLightSpaceInFileTreeToolbar {
                Color.clear
                    .frame(width: max(KiteTheme.trafficLightInset - 10, 0), height: 1)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }

            searchControl
                .layoutPriority(1)

            if !showsFileTreeActionBar {
                EditorNavigatorIconButton(
                    title: "定位当前文件",
                    systemImage: "scope",
                    isDisabled: model.activeEntry == nil,
                    size: expanded ? 28 : 24
                ) {
                    model.locateActiveFile()
                }

                EditorNavigatorIconButton(
                    title: "刷新文件树",
                    systemImage: "arrow.clockwise",
                    size: expanded ? 28 : 24
                ) {
                    _ = model.refresh()
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, expanded ? 0 : 7)
        .frame(height: expanded ? fileTreeToolbarHeight : nil)
        .background(EditorNavigatorWindowDragRegion())
        .background {
            if usesUnifiedSidebarSurface {
                Color.clear
            } else if expanded {
                Rectangle().fill(.bar)
            } else {
                Color.primary.opacity(0.018)
            }
        }
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.075))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("文件树工具栏")
    }

    /// Secondary directory actions live below the search field so search keeps
    /// the full sidebar width instead of competing with navigation controls.
    private var fileTreeActionBar: some View {
        HStack(spacing: 6) {
            Text("工作区")
                .font(.system(size: 9.5, weight: .semibold))
                .foregroundStyle(.secondary.opacity(0.78))
                .textCase(.uppercase)
                .tracking(0.65)

            Spacer(minLength: 4)

            EditorNavigatorIconButton(
                title: "定位当前文件",
                systemImage: "scope",
                isDisabled: model.activeEntry == nil,
                size: 24
            ) {
                model.locateActiveFile()
            }

            EditorNavigatorIconButton(
                title: "刷新文件树",
                systemImage: "arrow.clockwise",
                size: 24
            ) {
                _ = model.refresh()
            }
        }
        .padding(.horizontal, 10)
        .frame(height: fileTreeActionBarHeight)
        .background(
            usesUnifiedSidebarSurface
                ? Color.clear
                : Color.primary.opacity(0.018)
        )
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.075))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("目录导航操作")
    }

    private var vcsSummaryBar: some View {
        HStack(spacing: 4) {
            Text("VCS")
                .font(.system(size: 7.5, weight: .bold, design: .monospaced))
                .foregroundStyle(.tertiary)

            vcsSummaryPill(.added, count: model.vcsSummary.added)
            vcsSummaryPill(.modified, count: model.vcsSummary.modified)
            vcsSummaryPill(.deleted, count: model.vcsSummary.deleted)
            vcsSummaryPill(.renamed, count: model.vcsSummary.renamed)
            vcsSummaryPill(.untracked, count: model.vcsSummary.untracked)
            vcsSummaryPill(.conflicted, count: model.vcsSummary.conflicted)

            Spacer(minLength: 3)

            Text("\(model.vcsSummary.total) 项变更")
                .font(.system(size: 7.5, weight: .medium, design: .monospaced))
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
        .padding(.horizontal, 8)
        .frame(height: 26)
        .background(
            usesUnifiedSidebarSurface
                ? Color.clear
                : Color.primary.opacity(0.018)
        )
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.075))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("版本变更")
    }

    @ViewBuilder
    private func vcsSummaryPill(_ status: EditorVcsStatus, count: Int) -> some View {
        if count > 0 {
            Text("\(status.rawValue) \(count)")
                .font(.system(size: 7.5, weight: .bold, design: .monospaced))
                .foregroundStyle(editorNavigatorVcsColor(status))
                .padding(.horizontal, 4)
                .frame(height: 17)
                .background(editorNavigatorVcsColor(status).opacity(0.12), in: RoundedRectangle(cornerRadius: 4))
                .help("\(status.label)：\(count)")
        }
    }

    private var locationBar: some View {
        VStack(spacing: 5) {
            if isEditingLocation {
                HStack(spacing: 5) {
                    Image(systemName: "location")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)

                    TextField("输入路径", text: $model.locationDraft)
                        .textFieldStyle(.plain)
                        .font(.system(size: 11.5, design: .monospaced))
                        .focused($focusedField, equals: .location)
                        .onSubmit {
                            model.submitLocation()
                            isEditingLocation = false
                            focusedField = nil
                        }

                    Button {
                        model.submitLocation()
                        isEditingLocation = false
                        focusedField = nil
                    } label: {
                        Image(systemName: "checkmark")
                            .font(.system(size: 10, weight: .bold))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("前往路径")

                    Button {
                        model.locationDraft = model.context.displayPath
                        isEditingLocation = false
                        focusedField = nil
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 9, weight: .bold))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("取消路径编辑")
                }
                .padding(.horizontal, 8)
                .frame(height: 27)
                .background {
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(Color.primary.opacity(0.055))
                }
            } else {
                HStack(spacing: 4) {
                    ScrollViewReader { breadcrumbProxy in
                        ScrollView(.horizontal) {
                            HStack(spacing: 3) {
                                ForEach(Array(model.context.breadcrumbs.enumerated()), id: \.element.id) { index, segment in
                                    if index > 0 {
                                        Image(systemName: "chevron.right")
                                            .font(.system(size: 7.5, weight: .semibold))
                                            .foregroundStyle(.quaternary)
                                    }

                                    Button {
                                        if segment.isFile {
                                            model.locate(.file(segment.path))
                                        } else {
                                            model.locate(.directory(segment.path))
                                        }
                                    } label: {
                                        Text(segment.title)
                                            .font(.system(
                                                size: 10.5,
                                                weight: segment.isFile || segment.isHome ? .semibold : .regular
                                            ))
                                            .foregroundStyle(
                                                segment.isFile || segment.path == model.context.workingDirectory
                                                    ? .primary
                                                    : .secondary
                                            )
                                            .lineLimit(1)
                                    }
                                    .buttonStyle(.plain)
                                    .id(segment.id)
                                    .help(segment.path)
                                    .accessibilityLabel(
                                        segment.isFile
                                            ? "定位打开文件 \(segment.path)"
                                            : "前往 \(segment.path)"
                                    )
                                    .contextMenu {
                                        if segment.isFile {
                                            entryContextMenu(
                                                for: model.activeEntry ?? model.context.activeFile
                                                    ?? EditorNavigatorEntry(path: segment.path, isDirectory: false)
                                            )
                                        } else {
                                            directoryContextMenu(
                                                path: segment.path,
                                                name: segment.title
                                            )
                                        }
                                    }
                                }
                            }
                        }
                        .scrollIndicators(.hidden)
                        .onAppear {
                            scrollBreadcrumbsToEnd(using: breadcrumbProxy)
                        }
                        .onChange(of: model.context.breadcrumbs.map(\.id)) { _ in
                            scrollBreadcrumbsToEnd(using: breadcrumbProxy)
                        }
                    }

                    EditorNavigatorIconButton(
                        title: "编辑位置路径",
                        systemImage: "pencil",
                        size: 22
                    ) {
                        model.focus(.location)
                    }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.top, showsFileTreeToolbar ? 5 : 0)
        .padding(.bottom, 7)
        .onExitCommand {
            isEditingLocation = false
            focusedField = nil
        }
    }

    private var navigatorContent: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if !model.treeIncludesRootDirectory {
                        currentDirectoryHeader
                            .contextMenu { currentDirectoryContextMenu }
                    }

                    if model.usesDirectoryTree {
                        if model.filteredTreeRows.isEmpty {
                            HStack(spacing: 6) {
                                Image(systemName: model.isLoading ? "hourglass" : "tray")
                                    .font(.system(size: 11))
                                Text(model.isLoading ? "正在读取项目目录…" : "没有匹配项目")
                                    .font(.system(size: 11))
                            }
                            .foregroundStyle(.tertiary)
                            .padding(.horizontal, 9)
                            .frame(height: 25)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        } else {
                            ForEach(model.filteredTreeRows) { row in
                                let isRootRow = model.treeIncludesRootDirectory
                                    && EditorPath.canonical(row.entry.path)
                                        == EditorPath.canonical(model.context.workingDirectory)
                                EditorNavigatorTreeRowView(
                                    row: row,
                                    isSelected: model.selectedEntryID == row.entry.id,
                                    isActive: model.context.isActive(row.entry),
                                    contextMenu: isRootRow
                                        ? currentDirectoryContextMenu
                                        : entryContextMenu(for: row.entry)
                                ) {
                                    if row.entry.isDirectory {
                                        model.toggleTreeDirectory(row.entry)
                                    } else {
                                        model.activate(row.entry)
                                    }
                                }
                                .id(row.id)
                            }
                        }
                    } else if model.filteredEntries.isEmpty {
                        HStack(spacing: 6) {
                            Image(systemName: model.isLoading ? "hourglass" : "tray")
                                .font(.system(size: 11))
                            Text(model.isLoading ? "正在读取…" : "没有匹配项目")
                                .font(.system(size: 11))
                        }
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 9)
                        .frame(height: 28)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        ForEach(model.filteredEntries) { entry in
                            EditorNavigatorEntryRow(
                                entry: entry,
                                isSelected: model.selectedEntryID == entry.id,
                                isActive: model.context.isActive(entry),
                                contextMenu: entryContextMenu(for: entry)
                            ) {
                                model.activate(entry)
                            }
                            .id(entry.id)
                        }
                    }

                    let sections = model.locationSections
                    if !sections.standard.isEmpty {
                        sectionTitle("位置")
                            .padding(.top, 14)
                        ForEach(sections.standard) { location in
                            EditorNavigatorLocationRow(
                                location: location,
                                isSelected: EditorPath.canonical(location.path) == model.context.workingDirectory,
                                contextMenu: locationContextMenu(for: location)
                            ) {
                                model.activate(location)
                            }
                        }
                    }

                    if !sections.volumes.isEmpty {
                        sectionTitle("磁盘与网络")
                            .padding(.top, 9)
                        ForEach(sections.volumes) { location in
                            EditorNavigatorLocationRow(
                                location: location,
                                isSelected: EditorPath.canonical(location.path) == model.context.workingDirectory,
                                contextMenu: locationContextMenu(for: location)
                            ) {
                                model.activate(location)
                            }
                        }
                    }
                }
                .padding(.horizontal, 7)
                .padding(.vertical, 7)
            }
            .scrollIndicators(.hidden)
            .contextMenu {
                currentDirectoryContextMenu
            }
            .onChange(of: model.focusRequest) { request in
                guard request.target == .activeFile else { return }
                pendingActiveFileScroll = true
                scrollToActiveFile(using: proxy)
            }
            .onChange(of: model.filteredEntries) { _ in
                guard pendingActiveFileScroll else { return }
                scrollToActiveFile(using: proxy)
            }
            .onChange(of: model.treeRows) { _ in
                guard pendingActiveFileScroll else { return }
                scrollToActiveFile(using: proxy)
            }
        }
    }

    private var currentDirectoryHeader: some View {
        HStack(spacing: 6) {
            Image(systemName: "chevron.down")
                .font(.system(size: 8, weight: .bold))
                .foregroundStyle(.tertiary)
                .frame(width: 10)

            Image(systemName: "folder.fill")
                .font(.system(size: 12, weight: .medium))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(Color.accentColor)

            Text(model.context.folderName)
                .font(.system(size: 10.5, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer(minLength: 4)

            Text("\(model.filteredEntries.count)")
                .font(.system(size: 9.5, weight: .medium, design: .rounded))
                .foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 7)
        .frame(height: 30)
        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 6.5))
        .help(model.context.displayPath)
        .accessibilityLabel("当前目录 \(model.context.folderName)，\(model.filteredEntries.count) 项")
    }

    private var statusBar: some View {
        HStack(spacing: 6) {
            if model.isLoading {
                ProgressView()
                    .controlSize(.mini)
                    .scaleEffect(0.65)
                    .frame(width: 12, height: 12)
            } else {
                Circle()
                    .fill(model.lastError == nil ? Color.secondary.opacity(0.45) : Color.orange)
                    .frame(width: 5, height: 5)
            }

            Text(model.statusText)
                .font(.system(size: 9.5, weight: .medium))
                .foregroundStyle(model.lastError == nil ? Color.secondary : Color.orange)
                .lineLimit(1)
                .truncationMode(.middle)
                .help(model.lastError ?? model.context.displayPath)

            Spacer(minLength: 4)

            if showsStatusBarPath {
                Text(model.context.activeDisplayPath)
                    .font(.system(size: 9, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(model.context.activeFile?.path ?? model.context.workingDirectory)
            }
        }
        .padding(.horizontal, 10)
        .frame(height: 28)
    }

    private func sectionTitle(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(.secondary.opacity(0.72))
            .textCase(.uppercase)
            .tracking(0.65)
            .padding(.horizontal, 7)
            .padding(.bottom, 2)
    }

    private func scrollBreadcrumbsToEnd(using proxy: ScrollViewProxy) {
        guard let lastID = model.context.breadcrumbs.last?.id else { return }
        DispatchQueue.main.async {
            proxy.scrollTo(lastID, anchor: .trailing)
        }
    }

    private func scrollToActiveFile(using proxy: ScrollViewProxy) {
        guard let activeEntry = model.activeEntry else { return }
        let isVisible = model.usesDirectoryTree
            ? model.filteredTreeRows.contains { $0.entry.id == activeEntry.id }
            : model.filteredEntries.contains { $0.id == activeEntry.id }
        guard isVisible else { return }
        pendingActiveFileScroll = false
        DispatchQueue.main.async {
            proxy.scrollTo(activeEntry.id, anchor: .center)
        }
    }

    private var currentDirectoryContextMenu: EditorNavigatorCanonicalContextMenu {
        let path = model.context.workingDirectory
        let name = URL(fileURLWithPath: path).lastPathComponent
        return directoryContextMenu(
            path: path,
            name: name.isEmpty ? path : name
        )
    }

    private func locationContextMenu(
        for location: EditorLocation
    ) -> EditorNavigatorCanonicalContextMenu {
        EditorNavigatorCanonicalContextMenu(
            target: .location(location, tool: model.context.tool),
            open: { model.activate(location) },
            refresh: { _ = model.reload(loadLocations: false) },
            openDirectory: { model.locate(.directory($0)) },
            requestRoute: { model.onRouteRequested?($0) }
        )
    }

    private func entryContextMenu(
        for entry: EditorNavigatorEntry
    ) -> EditorNavigatorCanonicalContextMenu {
        EditorNavigatorCanonicalContextMenu(
            target: .entry(
                entry,
                workingDirectory: model.context.workingDirectory,
                tool: model.context.tool
            ),
            open: { model.activate(entry) },
            refresh: { _ = model.reload(loadLocations: false) },
            openDirectory: { model.locate(.directory($0)) },
            requestRoute: { model.onRouteRequested?($0) }
        )
    }

    private func directoryContextMenu(
        path: String,
        name: String
    ) -> EditorNavigatorCanonicalContextMenu {
        EditorNavigatorCanonicalContextMenu(
            target: .directory(path: path, name: name, tool: model.context.tool),
            open: { model.locate(.directory(path)) },
            refresh: { _ = model.reload(loadLocations: false) },
            openDirectory: { model.locate(.directory($0)) },
            requestRoute: { model.onRouteRequested?($0) }
        )
    }

    private func handleFocusRequest(_ request: EditorNavigatorFocusRequest) {
        switch request.target {
        case .search:
            focusedField = .search
        case .location:
            isEditingLocation = true
            DispatchQueue.main.async {
                focusedField = .location
            }
        case .activeFile:
            break
        }
    }
}

struct EditorDocumentTopBarContext {
    let isSidebarVisible: Bool
    let toggleSidebar: () -> Void
}

/// Drop-in two-column window body. Tool-specific content stays entirely in `workspace`.
struct EditorNavigatorShell<Workspace: View>: View {
    @ObservedObject private var model: EditorNavigatorModel
    @State private var isSidebarVisible = true
    private let reservesTrafficLightSpace: Bool
    private let usesDocumentPathHeader: Bool
    private let documentTopBar: ((EditorDocumentTopBarContext) -> AnyView)?
    private let navigatorMinWidth: CGFloat
    private let navigatorIdealWidth: CGFloat
    private let navigatorMaxWidth: CGFloat
    private let workspace: Workspace

    init(
        model: EditorNavigatorModel,
        reservesTrafficLightSpace: Bool = true,
        usesDocumentPathHeader: Bool = false,
        documentTopBar: ((EditorDocumentTopBarContext) -> AnyView)? = nil,
        navigatorMinWidth: CGFloat = 260,
        navigatorIdealWidth: CGFloat = 300,
        navigatorMaxWidth: CGFloat = 360,
        @ViewBuilder workspace: () -> Workspace
    ) {
        _model = ObservedObject(wrappedValue: model)
        self.reservesTrafficLightSpace = reservesTrafficLightSpace
        self.usesDocumentPathHeader = usesDocumentPathHeader
        self.documentTopBar = documentTopBar
        self.navigatorMinWidth = navigatorMinWidth
        self.navigatorIdealWidth = navigatorIdealWidth
        self.navigatorMaxWidth = navigatorMaxWidth
        self.workspace = workspace()
    }

    var body: some View {
        HStack(spacing: 0) {
            if !usesDocumentPathHeader || isSidebarVisible {
                EditorNavigatorView(
                    model: model,
                    reservesTrafficLightSpace: usesDocumentPathHeader ? true : reservesTrafficLightSpace,
                    showsWindowTitleBar: !usesDocumentPathHeader,
                    showsLocationBar: !usesDocumentPathHeader,
                    showsNavigatorStatusBar: !usesDocumentPathHeader,
                    showsFileTreeToolbar: usesDocumentPathHeader,
                    minWidth: navigatorMinWidth,
                    idealWidth: navigatorIdealWidth,
                    maxWidth: navigatorMaxWidth,
                    onToggleSidebar: usesDocumentPathHeader
                        ? { withAnimation(.easeInOut(duration: 0.16)) { isSidebarVisible = false } }
                        : nil
                )

                Rectangle()
                    .fill(Color.primary.opacity(0.10))
                    .frame(width: 0.5)
                    .ignoresSafeArea()
            }

            if usesDocumentPathHeader {
                VStack(spacing: 0) {
                    if let documentTopBar {
                        documentTopBar(
                            EditorDocumentTopBarContext(
                                isSidebarVisible: isSidebarVisible,
                                toggleSidebar: {
                                    withAnimation(.easeInOut(duration: 0.16)) {
                                        isSidebarVisible.toggle()
                                    }
                                }
                            )
                        )
                    }
                    EditorDocumentPathHeader(
                        breadcrumbs: model.context.breadcrumbs,
                        showsSidebarToggle: false,
                        toggleSidebar: nil
                    )
                    Rectangle()
                        .fill(Color.primary.opacity(0.10))
                        .frame(height: 0.5)
                    workspace
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                workspace
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background {
            KiteGlassBackdrop()
        }
    }
}

private struct EditorDocumentPathHeader: View {
    let breadcrumbs: [EditorBreadcrumbSegment]
    var showsSidebarToggle = false
    var toggleSidebar: (() -> Void)? = nil

    var body: some View {
        HStack(spacing: 8) {
            if showsSidebarToggle, let toggleSidebar {
                Color.clear
                    .frame(width: 64, height: 1)
                    .allowsHitTesting(false)

                Button(action: toggleSidebar) {
                    Image(systemName: "sidebar.left")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 24, height: 24)
                        .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("展开导航栏")
                .accessibilityLabel("展开导航栏")
            } else {
                Image(systemName: "doc.text")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .frame(width: 16)
            }

            ScrollViewReader { proxy in
                ScrollView(.horizontal) {
                    HStack(spacing: 5) {
                        ForEach(Array(breadcrumbs.enumerated()), id: \.element.id) { index, segment in
                            if index > 0 {
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 7.5, weight: .semibold))
                                    .foregroundStyle(.quaternary)
                            }

                            Text(segment.title)
                                .font(.system(
                                    size: 10.5,
                                    weight: segment.isFile ? .semibold : .medium
                                ))
                                .foregroundStyle(segment.isFile ? Color.primary : Color.secondary)
                                .lineLimit(1)
                                .id(segment.id)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .scrollIndicators(.hidden)
                .onAppear {
                    scrollToEnd(using: proxy)
                }
                .onChange(of: breadcrumbs.map(\.id)) { _ in
                    scrollToEnd(using: proxy)
                }
            }
            .layoutPriority(1)
        }
        .padding(.horizontal, 8)
        .frame(height: 30)
        .background(EditorNavigatorWindowDragRegion())
        .background(Color.primary.opacity(0.018))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(
            breadcrumbs.map(\.title).joined(separator: " / ")
        )
    }

    private func scrollToEnd(using proxy: ScrollViewProxy) {
        guard let lastID = breadcrumbs.last?.id else { return }
        DispatchQueue.main.async {
            proxy.scrollTo(lastID, anchor: .trailing)
        }
    }
}

private struct EditorNavigatorIconButton: View {
    let title: String
    let systemImage: String
    var isDisabled = false
    var size: CGFloat = 24
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 10.5, weight: .semibold))
                .frame(width: size, height: size)
                .contentShape(Rectangle())
                .background {
                    RoundedRectangle(cornerRadius: 5.5, style: .continuous)
                        .fill(isHovering && !isDisabled ? Color.primary.opacity(0.075) : Color.clear)
                }
        }
        .buttonStyle(.plain)
        .foregroundStyle(Color.secondary.opacity(isDisabled ? 0.4 : 1))
        .disabled(isDisabled)
        .onHover { isHovering = $0 }
        .help(title)
        .accessibilityLabel(title)
    }
}

private struct EditorNavigatorLocationRow: View {
    let location: EditorLocation
    let isSelected: Bool
    let contextMenu: EditorNavigatorCanonicalContextMenu
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 7) {
                Image(systemName: location.systemImage)
                    .font(.system(size: 12, weight: .medium))
                    .symbolRenderingMode(.hierarchical)
                    .foregroundStyle(isSelected ? Color.accentColor : Color.secondary)
                    .frame(width: 17)

                Text(location.title)
                    .font(.system(size: 11.5, weight: isSelected ? .semibold : .regular))
                    .lineLimit(1)
                    .truncationMode(.middle)

                Spacer(minLength: 3)

                if let storage = location.storage {
                    if let fraction = storage.usedFraction {
                        ProgressView(value: fraction)
                            .progressViewStyle(.linear)
                            .controlSize(.mini)
                            .frame(width: 34)
                    }

                    if let capacityLabel {
                        Text(capacityLabel)
                            .font(.system(size: 9, weight: .medium, design: .rounded))
                            .foregroundStyle(.tertiary)
                            .lineLimit(1)
                    }
                }
            }
            .padding(.horizontal, 7)
            .frame(height: 27)
            .contentShape(RoundedRectangle(cornerRadius: 6.5, style: .continuous))
            .background {
                RoundedRectangle(cornerRadius: 6.5, style: .continuous)
                    .fill(
                        isSelected
                            ? Color.accentColor.opacity(0.14)
                            : (isHovering ? Color.primary.opacity(0.052) : Color.clear)
                    )
            }
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .help(location.path)
        .accessibilityLabel(location.title)
        .accessibilityValue(storageAccessibilityValue)
        .contextMenu { contextMenu }
    }

    private var capacityLabel: String? {
        guard let storage = location.storage else { return nil }
        if let available = storage.availableBytes {
            return "\(EditorNavigatorByteFormatter.string(available)) 可用"
        }
        return storage.totalBytes.map(EditorNavigatorByteFormatter.string)
    }

    private var storageAccessibilityValue: String {
        guard let storage = location.storage,
              let total = storage.totalBytes else {
            return location.path
        }
        let totalText = EditorNavigatorByteFormatter.string(total)
        if let available = storage.availableBytes {
            return "\(EditorNavigatorByteFormatter.string(available)) 可用，共 \(totalText)"
        }
        return totalText
    }
}

private struct EditorNavigatorFileIcon: View {
    let path: String

    var body: some View {
        Image(nsImage: NSWorkspace.shared.icon(forFile: path))
            .resizable()
            .interpolation(.high)
            .aspectRatio(contentMode: .fit)
            .accessibilityHidden(true)
    }
}

private struct EditorNavigatorEntryRow: View {
    let entry: EditorNavigatorEntry
    let isSelected: Bool
    let isActive: Bool
    let contextMenu: EditorNavigatorCanonicalContextMenu
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 7) {
                EditorNavigatorFileIcon(path: entry.path)
                    .frame(width: 18, height: 18)

                Text(entry.name)
                    .font(.system(size: 11.5, weight: isActive ? .semibold : .regular))
                    .foregroundStyle(isActive ? Color.primary : Color.primary.opacity(0.90))
                    .lineLimit(1)
                    .truncationMode(.middle)

                Spacer(minLength: 3)

                if !entry.isDirectory {
                    Text(EditorNavigatorByteFormatter.string(entry.size))
                        .font(.system(size: 8.5, weight: .medium, design: .rounded))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                }

                if isActive {
                    Image(systemName: "scope")
                        .font(.system(size: 9.5, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .accessibilityHidden(true)
                } else if entry.isDirectory {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 7.5, weight: .semibold))
                        .foregroundStyle(.quaternary)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 6)
            .frame(height: 26)
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .background {
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(
                        isSelected
                            ? Color.primary.opacity(0.082)
                            : (isHovering ? Color.primary.opacity(0.045) : Color.clear)
                    )
            }
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .help(entry.path)
        .accessibilityLabel(entry.name)
        .accessibilityValue(entry.isDirectory ? "文件夹" : entry.kindLabel)
        .accessibilityAddTraits(isActive ? .isSelected : [])
        .contextMenu { contextMenu }
    }
}

private struct EditorNavigatorTreeRowView: View {
    let row: EditorNavigatorTreeRow
    let isSelected: Bool
    let isActive: Bool
    let contextMenu: EditorNavigatorCanonicalContextMenu
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 0) {
                if row.depth > 0 {
                    ForEach(0..<row.depth, id: \.self) { _ in
                        Rectangle()
                            .fill(Color.primary.opacity(0.07))
                            .frame(width: 0.5)
                            .frame(width: 12, height: 26)
                    }
                }

                HStack(spacing: 6) {
                    Image(systemName: row.entry.isDirectory
                        ? (row.isExpanded ? "chevron.down" : "chevron.right")
                        : "chevron.right")
                        .font(.system(size: 8.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .frame(width: 12)
                        .opacity(row.entry.isDirectory ? 1 : 0)

                    EditorNavigatorFileIcon(path: row.entry.path)
                        .frame(width: 18, height: 18)

                    Text(row.entry.name)
                        .font(.system(
                            size: 11.5,
                            weight: (row.entry.isDirectory || isActive) ? .semibold : .regular
                        ))
                        .foregroundStyle(isActive ? Color.primary : Color.primary.opacity(0.90))
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .strikethrough(row.entry.vcsStatus == .deleted || row.entry.vcsStatus == .missing)

                    Spacer(minLength: 3)

                    trailingStatus
                        .frame(minWidth: 34, alignment: .trailing)
                        .padding(.trailing, 2)
                }
                .padding(.horizontal, 4)
                .frame(height: 26)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: 26)
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .background {
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(
                        isSelected
                            ? Color.primary.opacity(0.10)
                            : (isHovering ? Color.primary.opacity(0.045) : Color.clear)
                    )
            }
            .overlay {
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .strokeBorder(
                        isSelected ? Color.accentColor.opacity(0.16) : Color.clear,
                        lineWidth: 0.5
                    )
            }
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .help(row.entry.path)
        .accessibilityLabel(row.entry.name)
        .accessibilityValue(row.entry.vcsStatus?.label ?? (row.entry.isDirectory ? "文件夹" : row.entry.kindLabel))
        .accessibilityAddTraits(isActive ? .isSelected : [])
        .contextMenu { contextMenu }
    }

    @ViewBuilder
    private var trailingStatus: some View {
        if row.isLoading {
            ProgressView()
                .controlSize(.mini)
                .scaleEffect(0.55)
                .frame(width: 14, height: 14)
        } else if let status = row.entry.vcsStatus {
            if row.entry.isDirectory {
                Circle()
                    .fill(editorNavigatorVcsColor(status))
                    .frame(width: 5, height: 5)
                    .help(status.label)
            } else {
                Text(status.rawValue)
                    .font(.system(size: 7.5, weight: .bold, design: .monospaced))
                    .foregroundStyle(editorNavigatorVcsColor(status))
                    .frame(width: 16, height: 16)
                    .background(
                        editorNavigatorVcsColor(status).opacity(0.12),
                        in: RoundedRectangle(cornerRadius: 4)
                    )
                    .help(status.label)
            }
        } else if row.entry.isDirectory {
            if let childCount = row.childCount {
                Text("\(childCount)")
                    .font(.system(size: 9.5, weight: .medium, design: .rounded))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .help("\(childCount) 项")
            } else {
                Color.clear
                    .frame(width: 16, height: 16)
            }
        } else {
            Text(EditorNavigatorByteFormatter.string(row.entry.size))
                .font(.system(size: 9.5, weight: .medium, design: .rounded))
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }
}

enum EditorNavigatorContextMenuTarget {
    case location(EditorLocation, tool: EditorToolIdentity)
    case directory(path: String, name: String, tool: EditorToolIdentity)
    case entry(
        EditorNavigatorEntry,
        workingDirectory: String,
        tool: EditorToolIdentity
    )

    var tool: EditorToolIdentity {
        switch self {
        case .location(_, let tool), .directory(_, _, let tool), .entry(_, _, let tool):
            return tool
        }
    }

    var primaryEntry: EditorNavigatorEntry? {
        guard case .entry(let entry, _, _) = self else { return nil }
        return entry
    }

    var primaryPath: String? {
        switch self {
        case .location(let location, _):
            return location.path
        case .directory:
            return nil
        case .entry(let entry, _, _):
            return entry.path
        }
    }

    var containerPath: String {
        switch self {
        case .location(let location, _):
            return location.path
        case .directory(let path, _, _):
            return path
        case .entry(let entry, let workingDirectory, _):
            return entry.isDirectory
                ? entry.path
                : (entry.path as NSString).deletingLastPathComponent.isEmpty
                    ? workingDirectory
                    : (entry.path as NSString).deletingLastPathComponent
        }
    }

    var workingDirectory: String {
        switch self {
        case .location(let location, _):
            return location.path
        case .directory(let path, _, _):
            return path
        case .entry(_, let workingDirectory, _):
            return workingDirectory
        }
    }

    var containerIsPrimaryTarget: Bool {
        if case .directory = self { return true }
        return false
    }

    var surface: String {
        switch self {
        case .location(let location, _):
            return location.isVolume ? "sidebar.volumes" : "sidebar.locations"
        case .directory:
            return "background"
        case .entry:
            return "browser.list"
        }
    }
}

private enum EditorNavigatorContextMenuCopy {
    static let nativeMenuTitle = "系统服务（扩展菜单）…"
    static let nativeMenuHelp = "完整 responder-chain 原生菜单尚未接入；当前显示 macOS Services。"
}

@MainActor
enum EditorNavigatorContextMenuRequestBuilder {
    private static let archiveExtensions: Set<String> = [
        "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar",
    ]

    static func plan(for target: EditorNavigatorContextMenuTarget) -> ContextMenuPlanDto {
        EditorNavigatorContextMenuProjection.promote(
            composeContextMenu(request: request(for: target))
        )
    }

    static func request(for target: EditorNavigatorContextMenuTarget) -> ContextMenuRequestDto {
        let targetSnapshots = snapshots(for: target)
        let containerPath = target.containerPath
        let writableTargets = targetSnapshots.allSatisfy {
            FileManager.default.isWritableFile(atPath: $0.path)
        }
        let singleFile = targetSnapshots.count == 1 && targetSnapshots[0].kind == "file"
            ? targetSnapshots[0].path
            : nil
        let canModifyTargets = !targetSnapshots.isEmpty && writableTargets
        let canModifyContainer = FileManager.default.isWritableFile(atPath: containerPath)
        let hasFilePasteboardItems = !filePasteboardURLs().isEmpty
        let servicesAvailable = !(NSApp.servicesMenu?.items.isEmpty ?? true)

        return ContextMenuRequestDto(
            surface: target.surface,
            platform: "macos",
            primaryPath: target.primaryPath,
            targets: targetSnapshots,
            workingDirectory: target.workingDirectory,
            containerPath: containerPath,
            containerIsPrimaryTarget: target.containerIsPrimaryTarget,
            loading: false,
            canPaste: hasFilePasteboardItems,
            canCreate: canModifyContainer,
            supportsTransferOps: canModifyTargets,
            supportsCut: canModifyTargets,
            supportsRename: targetSnapshots.count == 1
                && FileManager.default.isWritableFile(atPath: targetSnapshots[0].path),
            supportsDelete: canModifyTargets,
            supportsFavorite: false,
            isFavorite: false,
            gitAvailable: false,
            svnAvailable: false,
            agentAvailable: target.tool == .agent,
            quickLookAvailable: targetSnapshots.contains { $0.kind != "directory" },
            revealAvailable: !targetSnapshots.isEmpty,
            shareAvailable: !targetSnapshots.isEmpty,
            propertiesAvailable: targetSnapshots.count == 1,
            textEditorAvailable: singleFile.map(isEditableText) == true,
            mindmapAvailable: singleFile.map(isMindmap) == true,
            mindmapImportAvailable: false,
            isShellNamespace: false,
            nativePlaneAvailable: servicesAvailable,
            openWith: OpenWithCatalogDto(
                status: .unavailable,
                applications: []
            ),
            tools: ToolCatalogDto(status: "unavailable", tools: []),
            toolPolicy: ToolPolicyDto(
                pinnedToolIds: [],
                hiddenToolIds: [],
                userOrder: [],
                recentToolIds: []
            ),
            vcsMenu: VcsMenuSnapshotDto(
                schemaVersion: 1,
                observedAtUnixMs: 0,
                gitAvailable: false,
                svnAvailable: false,
                repositories: [],
                targets: [],
                stateRevision: ""
            ),
            compact: true,
            hideUnavailable: false,
            confirmHighRisk: true
        )
    }

    private static func snapshots(
        for target: EditorNavigatorContextMenuTarget
    ) -> [ContextMenuTargetDto] {
        switch target {
        case .directory:
            return []
        case .location(let location, _):
            return [snapshot(path: location.path, name: location.title, isDirectory: true)]
        case .entry(let entry, _, _):
            return [snapshot(path: entry.path, name: entry.name, isDirectory: entry.isDirectory)]
        }
    }

    private static func snapshot(
        path: String,
        name: String,
        isDirectory: Bool
    ) -> ContextMenuTargetDto {
        ContextMenuTargetDto(
            path: path,
            displayName: name,
            kind: targetKind(path: path, isDirectory: isDirectory),
            exists: FileManager.default.fileExists(atPath: path),
            readable: FileManager.default.isReadableFile(atPath: path)
        )
    }

    private static func targetKind(path: String, isDirectory: Bool) -> String {
        if !isDirectory, archiveExtensions.contains(URL(fileURLWithPath: path).pathExtension.lowercased()) {
            return "archive"
        }
        return isDirectory ? "directory" : "file"
    }

    private static func isEditableText(_ path: String) -> Bool {
        let ext = URL(fileURLWithPath: path).pathExtension.lowercased()
        return [
            "", "txt", "log", "json", "jsonc", "toml", "yaml", "yml", "xml", "ini",
            "conf", "cfg", "properties", "env", "csv", "tsv", "svg", "md", "markdown",
            "mdx", "mk", "rs", "py", "pyw", "js", "mjs", "cjs", "jsx", "ts", "tsx",
            "html", "htm", "css", "scss", "less", "c", "h", "cc", "cpp", "cxx", "hpp",
            "hxx", "cs", "java", "go", "kt", "kts", "sh", "bash", "zsh", "bat", "cmd",
            "ps1", "psm1", "psd1", "sql", "swift", "lua", "rb", "php", "proto", "cmake",
            "diff", "patch",
        ].contains(ext)
    }

    private static func isMindmap(_ path: String) -> Bool {
        URL(fileURLWithPath: path).pathExtension.lowercased() == "xmind"
    }
}

private enum EditorNavigatorContextMenuProjection {
    private static let firstLevelActions: Set<String> = [
        "clipboard.copy",
        "clipboard.cut",
        "clipboard.copy-path",
        "file.new-folder",
        "file.new-file",
        "file.rename",
    ]

    static func promote(_ source: ContextMenuPlanDto) -> ContextMenuPlanDto {
        var plan = source
        var transferEntries: [ContextMenuEntryDto] = []
        var organizeEntries: [ContextMenuEntryDto] = []

        for submenuIndex in plan.submenus.indices {
            for groupIndex in plan.submenus[submenuIndex].groups.indices {
                let entries = plan.submenus[submenuIndex].groups[groupIndex].entries
                transferEntries.append(contentsOf: entries.filter {
                    ["clipboard.copy", "clipboard.cut", "clipboard.copy-path"]
                        .contains($0.action?.actionId ?? "")
                })
                organizeEntries.append(contentsOf: entries.filter {
                    ["file.new-folder", "file.new-file", "file.rename"]
                        .contains($0.action?.actionId ?? "")
                })
                plan.submenus[submenuIndex].groups[groupIndex].entries = entries.filter {
                    !firstLevelActions.contains($0.action?.actionId ?? "")
                }
            }
            plan.submenus[submenuIndex].groups.removeAll { $0.entries.isEmpty }
        }

        let emptySubmenuIDs = Set(plan.submenus.filter { $0.groups.isEmpty }.map(\.id))
        plan.submenus.removeAll { $0.groups.isEmpty }
        if !emptySubmenuIDs.isEmpty {
            plan.groups = plan.groups.compactMap { group in
                var group = group
                group.entries.removeAll { entry in
                    guard let submenuID = entry.submenuId else { return false }
                    return emptySubmenuIDs.contains(submenuID)
                }
                return group.entries.isEmpty ? nil : group
            }
        }

        appendUnique(transferEntries, toGroup: "G20", in: &plan.groups)
        appendUnique(organizeEntries, toGroup: "G30", in: &plan.groups)
        return plan
    }

    private static func appendUnique(
        _ entries: [ContextMenuEntryDto],
        toGroup groupID: String,
        in groups: inout [ContextMenuGroupDto]
    ) {
        guard !entries.isEmpty, let index = groups.firstIndex(where: { $0.id == groupID }) else {
            return
        }
        var existing = Set(groups[index].entries.compactMap { $0.action?.actionId })
        for entry in entries {
            guard let id = entry.action?.actionId else {
                groups[index].entries.append(entry)
                continue
            }
            guard existing.insert(id).inserted else { continue }
            groups[index].entries.append(entry)
        }
    }
}

private struct EditorNavigatorCanonicalContextMenu: View {
    let target: EditorNavigatorContextMenuTarget
    let open: () -> Void
    let refresh: () -> Void
    let openDirectory: (String) -> Void
    let requestRoute: (EditorWindowRouteRequest) -> Void

    var body: some View {
        let plan = EditorNavigatorContextMenuRequestBuilder.plan(for: target)
        EditorNavigatorContextMenuPlanView(
            groups: plan.groups,
            submenus: plan.submenus,
            perform: perform
        )
    }

    private var primaryPath: String? {
        target.primaryPath
    }

    private var selectedPaths: [String] {
        if let path = primaryPath { return [path] }
        return [target.containerPath]
    }

    private func perform(_ action: ContextMenuActionDto) {
        switch action.actionId {
        case "navigation.refresh":
            refresh()
        case "open.default":
            open()
        case "open.in":
            if let path = primaryPath {
                NSWorkspace.shared.open(URL(fileURLWithPath: path))
            }
        case "open.with", "open.with.choose-other":
            chooseApplicationAndOpen()
        case "open.quick-look":
            if let path = primaryPath {
                EditorNavigatorQuickLookHost.shared.show(path)
            }
        case "clipboard.copy":
            writeFilePasteboard(paths: selectedPaths, cut: false)
        case "clipboard.cut":
            writeFilePasteboard(paths: selectedPaths, cut: true)
        case "clipboard.copy-path":
            copyText(selectedPaths.joined(separator: "\n"))
        case "clipboard.paste":
            pasteIntoContainer()
        case "file.new-folder":
            createItem(directory: true)
        case "file.new-file":
            createItem(directory: false)
        case "file.rename":
            renamePrimaryTarget()
        case "file.move-to-trash":
            moveTargetsToTrash()
        case "system.reveal":
            NSWorkspace.shared.activateFileViewerSelecting(
                selectedPaths.map { URL(fileURLWithPath: $0) }
            )
        case "system.share":
            shareSelectedTargets()
        case "system.properties":
            showProperties()
        case "system.native-menu":
            showNativeServices()
        case let id where id.hasPrefix("agent."):
            openAgentWorkspace()
        case "tool.kite.text-editor":
            open()
        case "tool.kite.mindmap", "tool.kite.mindmap-import":
            if let path = primaryPath {
                NSWorkspace.shared.open(URL(fileURLWithPath: path))
            }
        default:
            showUnavailable(action)
        }
    }

    private func chooseApplicationAndOpen() {
        guard let path = primaryPath else { return }
        let panel = NSOpenPanel()
        panel.title = "选择用于打开“\(URL(fileURLWithPath: path).lastPathComponent)”的应用"
        panel.prompt = "打开"
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.application]
        guard panel.runModal() == .OK, let applicationURL = panel.url else { return }
        NSWorkspace.shared.open(
            [URL(fileURLWithPath: path)],
            withApplicationAt: applicationURL,
            configuration: NSWorkspace.OpenConfiguration()
        ) { _, error in
            guard let error else { return }
            DispatchQueue.main.async {
                showAlert(title: "无法打开文件", message: error.localizedDescription)
            }
        }
    }

    private func writeFilePasteboard(paths: [String], cut: Bool) {
        let urls = paths.map { URL(fileURLWithPath: $0) as NSURL }
        guard !urls.isEmpty else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.writeObjects(urls)
        if cut {
            pasteboard.setString("1", forType: NSPasteboard.PasteboardType("dev.kite.file-cut"))
        }
    }

    private func copyText(_ text: String) {
        guard !text.isEmpty else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }

    private func pasteIntoContainer() {
        let urls = EditorNavigatorContextMenuRequestBuilder.filePasteboardURLs()
        guard !urls.isEmpty else {
            showAlert(title: "没有可粘贴的文件", message: "剪贴板中没有文件 URL。")
            return
        }
        let cut = NSPasteboard.general.string(
            forType: NSPasteboard.PasteboardType("dev.kite.file-cut")
        ) == "1"
        let destination = URL(fileURLWithPath: target.containerPath, isDirectory: true)
        do {
            for source in urls where source.standardizedFileURL.path != destination.standardizedFileURL.path {
                let next = uniqueDestination(for: source, in: destination)
                if cut {
                    try FileManager.default.moveItem(at: source, to: next)
                } else {
                    try FileManager.default.copyItem(at: source, to: next)
                }
            }
            if cut { NSPasteboard.general.clearContents() }
            refresh()
        } catch {
            showAlert(title: "粘贴失败", message: error.localizedDescription)
        }
    }

    private func createItem(directory: Bool) {
        let title = directory ? "新建文件夹" : "新建文件"
        guard let name = promptForName(title: title, value: directory ? "新建文件夹" : "未命名") else {
            return
        }
        let destination = URL(fileURLWithPath: target.containerPath, isDirectory: true)
            .appendingPathComponent(name)
        do {
            if directory {
                try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: false)
            } else {
                guard FileManager.default.createFile(atPath: destination.path, contents: Data()) else {
                    throw CocoaError(.fileWriteUnknown)
                }
            }
            refresh()
        } catch {
            showAlert(title: "\(title)失败", message: error.localizedDescription)
        }
    }

    private func renamePrimaryTarget() {
        guard let path = primaryPath else { return }
        let source = URL(fileURLWithPath: path)
        guard let name = promptForName(title: "重命名", value: source.lastPathComponent),
              name != source.lastPathComponent else {
            return
        }
        let destination = source.deletingLastPathComponent().appendingPathComponent(name)
        do {
            try FileManager.default.moveItem(at: source, to: destination)
            refresh()
        } catch {
            showAlert(title: "重命名失败", message: error.localizedDescription)
        }
    }

    private func moveTargetsToTrash() {
        let paths = selectedPaths.filter { !$0.isEmpty }
        guard !paths.isEmpty,
              confirm(
                  title: paths.count == 1 ? "移到废纸篓？" : "将 \(paths.count) 个项目移到废纸篓？",
                  message: "可从废纸篓恢复这些项目。"
              ) else {
            return
        }
        do {
            for path in paths {
                try FileManager.default.trashItem(at: URL(fileURLWithPath: path), resultingItemURL: nil)
            }
            refresh()
        } catch {
            showAlert(title: "移到废纸篓失败", message: error.localizedDescription)
        }
    }

    private func shareSelectedTargets() {
        let items: [Any] = selectedPaths.map { URL(fileURLWithPath: $0) }
        guard !items.isEmpty, let anchor = NSApp.keyWindow?.contentView else { return }
        let picker = NSSharingServicePicker(items: items)
        picker.show(
            relativeTo: NSRect(x: 12, y: 12, width: 1, height: 1),
            of: anchor,
            preferredEdge: .minY
        )
    }

    private func showProperties() {
        guard let path = primaryPath else {
            if case .directory(let path, _, _) = target {
                requestRoute(
                    EditorWindowRouteRequest(
                        route: .resolved(tool: .directoryProperties, workingDirectory: path),
                        disposition: .openIfNeeded
                    )
                )
            }
            return
        }
        let isDirectory = (try? URL(fileURLWithPath: path).resourceValues(
            forKeys: [.isDirectoryKey]
        ).isDirectory) == true
        if isDirectory {
            requestRoute(
                EditorWindowRouteRequest(
                    route: .resolved(tool: .directoryProperties, workingDirectory: path),
                    disposition: .openIfNeeded
                )
            )
        } else {
            showFinderInfo(path: path)
        }
    }

    private func openAgentWorkspace() {
        let path: String
        if let entry = target.primaryEntry {
            path = entry.isDirectory
                ? entry.path
                : URL(fileURLWithPath: entry.path).deletingLastPathComponent().path
        } else {
            path = target.containerPath
        }
        requestRoute(
            EditorWindowRouteRequest(
                route: .resolved(tool: .agent, workingDirectory: path),
                disposition: .openIfNeeded
            )
        )
    }

    private func showNativeServices() {
        guard let services = NSApp.servicesMenu, !services.items.isEmpty else {
            showAlert(
                title: "系统服务不可用",
                message: EditorNavigatorContextMenuCopy.nativeMenuHelp
            )
            return
        }
        services.popUp(positioning: nil, at: NSEvent.mouseLocation, in: nil)
    }

    private func uniqueDestination(for source: URL, in directory: URL) -> URL {
        let direct = directory.appendingPathComponent(source.lastPathComponent)
        guard FileManager.default.fileExists(atPath: direct.path) else { return direct }
        let base = source.deletingPathExtension().lastPathComponent
        let ext = source.pathExtension
        var index = 2
        while true {
            let name = ext.isEmpty ? "\(base) \(index)" : "\(base) \(index).\(ext)"
            let candidate = directory.appendingPathComponent(name)
            if !FileManager.default.fileExists(atPath: candidate.path) {
                return candidate
            }
            index += 1
        }
    }

    private func promptForName(title: String, value: String) -> String? {
        let alert = NSAlert()
        alert.messageText = title
        alert.addButton(withTitle: "确定")
        alert.addButton(withTitle: "取消")
        let field = NSTextField(string: value)
        field.frame = NSRect(x: 0, y: 0, width: 320, height: 24)
        alert.accessoryView = field
        guard alert.runModal() == .alertFirstButtonReturn else { return nil }
        let name = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, !name.contains("/") else {
            showAlert(title: "名称无效", message: "请输入不包含“/”的名称。")
            return nil
        }
        return name
    }

    private func confirm(title: String, message: String) -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "继续")
        alert.addButton(withTitle: "取消")
        return alert.runModal() == .alertFirstButtonReturn
    }

    private func showFinderInfo(path: String) {
        let escaped = path
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        let source = """
        tell application "Finder"
            activate
            open information window of (POSIX file "\(escaped)" as alias)
        end tell
        """
        var error: NSDictionary?
        NSAppleScript(source: source)?.executeAndReturnError(&error)
        if let error {
            showAlert(
                title: "无法显示文件信息",
                message: error[NSAppleScript.errorMessage] as? String ?? "Finder 未能显示简介。"
            )
        }
    }

    private func showUnavailable(_ action: ContextMenuActionDto) {
        showAlert(
            title: "当前工作区暂不支持此操作",
            message: "“\(action.label)”需在主文件工作区中使用。"
        )
    }

    private func showAlert(title: String, message: String) {
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "好")
        alert.runModal()
    }
}

private struct EditorNavigatorContextMenuPlanView: View {
    let groups: [ContextMenuGroupDto]
    let submenus: [ContextMenuSubmenuDto]
    let perform: (ContextMenuActionDto) -> Void

    var body: some View {
        ForEach(Array(groups.enumerated()), id: \.offset) { groupIndex, group in
            if groupIndex > 0 {
                Divider()
            }
            ForEach(Array(group.entries.enumerated()), id: \.offset) { _, entry in
                EditorNavigatorContextMenuEntryView(
                    entry: entry,
                    submenus: submenus,
                    perform: perform
                )
            }
        }
    }
}

private struct EditorNavigatorContextMenuEntryView: View {
    let entry: ContextMenuEntryDto
    let submenus: [ContextMenuSubmenuDto]
    let perform: (ContextMenuActionDto) -> Void

    var body: some View {
        if let action = entry.action {
            if action.risk == "high" {
                Button(role: .destructive) {
                    perform(action)
                } label: {
                    Label(title(for: action), systemImage: iconName(action.iconKey))
                }
                .disabled(!action.enabled)
                .help(help(for: action))
            } else {
                Button {
                    perform(action)
                } label: {
                    Label(title(for: action), systemImage: iconName(action.iconKey))
                }
                .disabled(!action.enabled)
                .help(help(for: action))
            }
        } else if let submenuID = entry.submenuId,
                  let submenu = submenus.first(where: { $0.id == submenuID }) {
            Menu {
                EditorNavigatorContextMenuPlanView(
                    groups: submenu.groups,
                    submenus: submenus,
                    perform: perform
                )
            } label: {
                Label(submenu.label, systemImage: iconName(submenu.iconKey))
            }
        }
    }

    private func title(for action: ContextMenuActionDto) -> String {
        action.actionId == "system.native-menu"
            ? EditorNavigatorContextMenuCopy.nativeMenuTitle
            : action.label
    }

    private func help(for action: ContextMenuActionDto) -> String {
        if let reason = action.disabledReason, !reason.isEmpty {
            return reason
        }
        return action.actionId == "system.native-menu"
            ? EditorNavigatorContextMenuCopy.nativeMenuHelp
            : ""
    }

    private func iconName(_ key: String) -> String {
        switch key {
        case "refresh": return "arrow.clockwise"
        case "open": return "arrow.up.forward.app"
        case "open-with": return "square.grid.2x2"
        case "open-in": return "arrow.up.forward.app"
        case "compare-with": return "rectangle.split.2x1"
        case "quick-look": return "eye"
        case "copy": return "doc.on.doc"
        case "cut": return "scissors"
        case "copy-to": return "folder.badge.plus"
        case "copy-path": return "point.topleft.down.to.point.bottomright.curvepath"
        case "paste": return "doc.on.clipboard"
        case "new-folder": return "folder.badge.plus"
        case "new-file": return "doc.badge.plus"
        case "favorite": return "star.badge.plus"
        case "rename": return "pencil"
        case "trash": return "trash"
        case "reveal": return "folder"
        case "share": return "square.and.arrow.up"
        case "properties": return "info.circle"
        case "agent": return "sparkles"
        case "terminal": return "terminal"
        case "native": return "ellipsis.circle"
        default: return "circle"
        }
    }
}

private extension EditorNavigatorContextMenuRequestBuilder {
    static func filePasteboardURLs() -> [URL] {
        NSPasteboard.general.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [URL] ?? []
    }
}

private final class EditorNavigatorQuickLookHost: NSObject,
    QLPreviewPanelDataSource,
    QLPreviewPanelDelegate,
    @unchecked Sendable {
    static let shared = EditorNavigatorQuickLookHost()

    private nonisolated(unsafe) var currentURL: URL?

    @MainActor
    func show(_ path: String) {
        currentURL = URL(fileURLWithPath: path)
        guard let panel = QLPreviewPanel.shared() else { return }
        panel.dataSource = self
        panel.delegate = self
        panel.makeKeyAndOrderFront(nil)
    }

    nonisolated func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int {
        currentURL == nil ? 0 : 1
    }

    nonisolated func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> QLPreviewItem! {
        currentURL as NSURL?
    }
}

private enum EditorNavigatorByteFormatter {
    static func string(_ bytes: UInt64) -> String {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        formatter.allowedUnits = [.useGB, .useMB, .useKB]
        formatter.includesUnit = true
        formatter.isAdaptive = true
        return formatter.string(fromByteCount: Int64(min(bytes, UInt64(Int64.max))))
    }
}

/// Gives the transparent titlebar row a native drag surface without covering controls.
struct EditorNavigatorWindowDragRegion: NSViewRepresentable {
    func makeNSView(context: Context) -> EditorNavigatorWindowDragView {
        EditorNavigatorWindowDragView()
    }

    func updateNSView(_ nsView: EditorNavigatorWindowDragView, context: Context) {}
}

final class EditorNavigatorWindowDragView: NSView {
    override var mouseDownCanMoveWindow: Bool { true }
    override var acceptsFirstResponder: Bool { false }
}
