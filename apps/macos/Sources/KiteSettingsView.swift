import AppKit
import SwiftUI

enum KiteAppearance: String, CaseIterable, Identifiable {
    case system
    case light
    case dark

    var id: String { rawValue }

    var title: String {
        switch self {
        case .system: return "跟随系统"
        case .light: return "浅色"
        case .dark: return "深色"
        }
    }

    var colorScheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }
}

enum KiteSettingsPane: String, CaseIterable, Identifiable {
    case general
    case appearance
    case layout
    case fileHandling
    case agent
    case updates
    case about

    var id: String { rawValue }

    var title: String {
        switch self {
        case .general: return "通用"
        case .appearance: return "外观"
        case .layout: return "布局"
        case .fileHandling: return "文件处理"
        case .agent: return "Agent"
        case .updates: return "更新"
        case .about: return "关于"
        }
    }

    var subtitle: String {
        switch self {
        case .general: return "启动和窗口恢复"
        case .appearance: return "主题和界面外观"
        case .layout: return "侧边栏、预览和栏位"
        case .fileHandling: return "默认文件查看器"
        case .agent: return "连接、权限与默认 Agent"
        case .updates: return "版本、更新与诊断"
        case .about: return "Kite 版本信息"
        }
    }

    var systemImage: String {
        switch self {
        case .general: return "gearshape.fill"
        case .appearance: return "paintpalette.fill"
        case .layout: return "rectangle.split.3x1.fill"
        case .fileHandling: return "folder.fill"
        case .agent: return "sparkles"
        case .updates: return "arrow.triangle.2.circlepath"
        case .about: return "info.circle.fill"
        }
    }

    var tint: Color {
        switch self {
        case .general: return .secondary
        case .appearance: return KiteTheme.brandOrange
        case .layout: return .blue
        case .fileHandling: return .cyan
        case .agent: return KiteTheme.brandOrange
        case .updates: return .green
        case .about: return .purple
        }
    }
}

extension Notification.Name {
    static let kiteSelectSettingsPane = Notification.Name("KiteSelectSettingsPane")
}

enum KiteSettingsWindowController {
    private static var pendingPane: KiteSettingsPane?

    static func open(pane: KiteSettingsPane? = nil) {
        if let pane {
            pendingPane = pane
            NotificationCenter.default.post(name: .kiteSelectSettingsPane, object: nil)
        }
        NSApp.activate(ignoringOtherApps: true)

        if let appMenu = NSApp.mainMenu?.items.first?.submenu,
           let item = appMenu.items.first(where: {
               $0.title == "设置…" || $0.title == "Settings…" || $0.title == "Preferences…"
           }),
           let action = item.action {
            NSApp.sendAction(action, to: item.target, from: item)
            return
        }

        if NSApp.sendAction(Selector(("showSettingsWindow:")), to: nil, from: nil) {
            return
        }
        _ = NSApp.sendAction(Selector(("showPreferencesWindow:")), to: nil, from: nil)
    }

    static func consumePendingPane() -> KiteSettingsPane? {
        defer { pendingPane = nil }
        return pendingPane
    }
}

struct KiteSettingsView: View {
    @ObservedObject var model: KiteModel
    @ObservedObject private var toolPolicy = KiteToolPolicyStore.shared
    @State private var selection: KiteSettingsPane = .general

    var body: some View {
        HStack(spacing: 0) {
            settingsSidebar
            Divider()
            settingsDetail
        }
        .frame(minWidth: 760, idealWidth: 760, minHeight: 560, idealHeight: 560)
        .background {
            KiteGlassBackdrop()
        }
        .onAppear {
            applyPendingPane()
        }
        .onReceive(NotificationCenter.default.publisher(for: .kiteSelectSettingsPane)) { _ in
            applyPendingPane()
        }
    }

    private var settingsSidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 11) {
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 34, height: 34)

                VStack(alignment: .leading, spacing: 1) {
                    Text("Kite")
                        .font(.system(size: 14, weight: .semibold))
                    Text("设置")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 18)
            .padding(.top, 18)
            .padding(.bottom, 16)

            VStack(spacing: 4) {
                ForEach(KiteSettingsPane.allCases) { pane in
                    settingsSidebarRow(pane)
                }
            }
            .padding(.horizontal, 10)

            Spacer(minLength: 20)

            Text("Kite \(KiteSettingsView.appVersion)")
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
                .padding(.horizontal, 18)
                .padding(.bottom, 14)
        }
        .frame(width: 220)
        .frame(maxHeight: .infinity)
        .background {
            KiteNavigationSurface()
        }
    }

    private func settingsSidebarRow(_ pane: KiteSettingsPane) -> some View {
        Button {
            selection = pane
        } label: {
            HStack(spacing: 10) {
                ZStack {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(pane.tint.opacity(selection == pane ? 0.22 : 0.13))
                    Image(systemName: pane.systemImage)
                        .font(.system(size: 12.5, weight: .semibold))
                        .symbolRenderingMode(.hierarchical)
                        .foregroundStyle(pane.tint)
                }
                .frame(width: 24, height: 24)

                Text(pane.title)
                    .font(.system(size: 13, weight: selection == pane ? .semibold : .medium))
                    .foregroundStyle(.primary)

                Spacer(minLength: 0)
            }
            .padding(.horizontal, 9)
            .frame(height: 36)
            .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .background {
                if selection == pane {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(Color.accentColor.opacity(0.13))
                        .overlay {
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(Color.accentColor.opacity(0.12), lineWidth: 1)
                        }
                }
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(pane.title)
        .accessibilityAddTraits(selection == pane ? .isSelected : [])
    }

    @ViewBuilder
    private var settingsDetail: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                settingsHeader

                switch selection {
                case .general:
                    generalSettings
                case .appearance:
                    appearanceSettings
                case .layout:
                    layoutSettings
                case .fileHandling:
                    fileHandlingSettings
                case .agent:
                    KiteAgentSettingsView(model: model)
                case .updates:
                    updateSettings
                case .about:
                    aboutSettings
                }
            }
            .padding(.horizontal, 30)
            .padding(.top, 26)
            .padding(.bottom, 30)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(nsColor: .controlBackgroundColor).opacity(0.08))
    }

    private var settingsHeader: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(selection.title)
                .font(.system(size: 22, weight: .semibold))
            Text(selection.subtitle)
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
        }
    }

    private func applyPendingPane() {
        if let pane = KiteSettingsWindowController.consumePendingPane() {
            selection = pane
        }
    }

    private var generalSettings: some View {
        settingsSection("启动") {
            SettingsCard {
                SettingsRow(
                    title: "恢复上次会话",
                    detail: "重新打开 Kite 时恢复页签和目录。"
                ) {
                    Toggle("", isOn: restoreSessionBinding)
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .controlSize(.small)
                }
                SettingsDivider()
                SettingsRow(
                    title: "定时获取 Git 更新",
                    detail: "每 15 分钟在后台获取当前仓库，不会自动合并。"
                ) {
                    Toggle("", isOn: gitAutoFetchBinding)
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .controlSize(.small)
                }
            }
        } footer: {
            Text("关闭会话恢复后，Kite 下次启动时打开个人文件夹。定时获取默认关闭。")
        }
    }

    private var gitAutoFetchBinding: Binding<Bool> {
        Binding(
            get: { model.gitAutoFetchEnabled },
            set: { model.setGitAutoFetchEnabled($0) }
        )
    }

    private var appearanceSettings: some View {
        settingsSection("主题") {
            SettingsCard {
                SettingsRow(
                    title: "外观",
                    detail: "选择 Kite 窗口使用的明暗外观。"
                ) {
                    Picker("", selection: appearanceBinding) {
                        ForEach(KiteAppearance.allCases) { appearance in
                            Text(appearance.title).tag(appearance)
                        }
                    }
                    .labelsHidden()
                    .pickerStyle(.segmented)
                    .frame(width: 230)
                }
            }
        } footer: {
            Text("Kite 的所有窗口会立即应用相同外观。")
        }
    }

    private var layoutSettings: some View {
        VStack(alignment: .leading, spacing: 24) {
            settingsSection("窗口组件") {
                SettingsCard {
                    SettingsRow(
                        title: "显示侧边栏",
                        detail: "显示位置、收藏和磁盘。"
                    ) {
                        Toggle("", isOn: sidebarBinding)
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                    }
                    SettingsDivider()
                    SettingsRow(
                        title: "显示右侧栏",
                        detail: "显示预览或 Agent 上下文表面。"
                    ) {
                        Toggle("", isOn: previewBinding)
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                    }
                    SettingsDivider()
                    SettingsRow(
                        title: "显示详细信息列",
                        detail: "在活动栏显示日期、类型和大小。"
                    ) {
                        Toggle("", isOn: columnDetailsBinding)
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                    }
                }
            }

            settingsSection("导航") {
                SettingsCard {
                    SettingsRow(
                        title: "路径栏",
                        detail: "使用 Command+L 编辑当前路径。"
                    ) {
                        Text("⌘L")
                            .font(.system(size: 11, weight: .medium, design: .rounded))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6))
                    }
                }
            }
        }
    }

    private var fileHandlingSettings: some View {
        VStack(alignment: .leading, spacing: 24) {
            settingsSection("默认文件查看器") {
                SettingsCard {
                    SettingsRow(
                        title: KitePlatform.canSetDefaultFolderHandler
                            ? "使用 Kite 打开文件夹"
                            : "使用 Kite 处理 Finder 显示请求",
                        detail: KitePlatform.canSetDefaultFolderHandler
                            ? "Kite 成为文件夹的默认应用。"
                            : "macOS 26 及更高版本保留 Finder 作为默认文件夹应用。"
                    ) {
                        Button("设为默认…") {
                            model.setAsDefaultFileViewer()
                        }
                        .controlSize(.small)
                    }
                    SettingsDivider()
                    SettingsRow(
                        title: "恢复 Finder",
                        detail: "撤销 Kite 写入的默认文件查看器设置。"
                    ) {
                        Button("恢复…") {
                            model.restoreFinderAsDefaultFileViewer()
                        }
                        .controlSize(.small)
                    }
                }
            } footer: {
                Text("更改后，Finder 和 Kite 会继续处理各自负责的系统请求。")
            }

            settingsSection("工具") {
                SettingsCard {
                    ForEach(Array(KiteToolRegistry.shared.definitions.enumerated()), id: \.element.id) { index, tool in
                        if index > 0 {
                            SettingsDivider()
                        }
                        SettingsRow(
                            title: tool.displayName,
                            detail: "在工具中打开 · \(tool.category)"
                        ) {
                            HStack(spacing: 10) {
                                Toggle(
                                    "固定",
                                    isOn: Binding(
                                        get: { toolPolicy.policy.isPinned(tool.toolID) },
                                        set: { toolPolicy.setPinned(tool.toolID, pinned: $0) }
                                    )
                                )
                                .toggleStyle(.switch)
                                .controlSize(.mini)
                                Toggle(
                                    "隐藏",
                                    isOn: Binding(
                                        get: { toolPolicy.policy.isHidden(tool.toolID) },
                                        set: { toolPolicy.setHidden(tool.toolID, hidden: $0) }
                                    )
                                )
                                .toggleStyle(.switch)
                                .controlSize(.mini)
                                Button {
                                    toolPolicy.move(
                                        tool.toolID,
                                        delta: -1,
                                        considering: KiteToolRegistry.shared.definitions.map(\.toolID)
                                    )
                                } label: {
                                    Image(systemName: "arrow.up")
                                }
                                .buttonStyle(.borderless)
                                .controlSize(.mini)
                                Button {
                                    toolPolicy.move(
                                        tool.toolID,
                                        delta: 1,
                                        considering: KiteToolRegistry.shared.definitions.map(\.toolID)
                                    )
                                } label: {
                                    Image(systemName: "arrow.down")
                                }
                                .buttonStyle(.borderless)
                                .controlSize(.mini)
                            }
                        }
                    }
                }
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    Text("固定工具优先显示；最近使用只影响工具子菜单，不改变一级菜单顺序。")
                    HStack(spacing: 8) {
                        Button("清空最近使用") {
                            toolPolicy.clearRecent()
                        }
                        .controlSize(.mini)
                        Button("重新发现工具") {
                            KiteToolCatalogCache.shared.refresh()
                        }
                        .controlSize(.mini)
                    }
                }
            }
        }
    }

    private var updateSettings: some View {
        VStack(alignment: .leading, spacing: 24) {
            settingsSection("版本") {
                SettingsCard {
                    SettingsRow(
                        title: "当前版本",
                        detail: "Kite \(KiteSettingsView.appVersion)"
                    ) {
                        Button {
                            model.checkForUpdates()
                        } label: {
                            HStack(spacing: 6) {
                                if model.updateInProgress {
                                    ProgressView()
                                        .controlSize(.small)
                                } else {
                                    Image(systemName: "arrow.triangle.2.circlepath")
                                }
                                Text("检查更新…")
                            }
                        }
                        .controlSize(.small)
                        .disabled(model.updateInProgress)
                    }

                    if let latestVersion = model.updateLatestVersion {
                        SettingsDivider()
                        SettingsRow(
                            title: "Kite \(latestVersion) 可用",
                            detail: "当前版本：\(KiteSettingsView.appVersion)"
                        ) {
                            HStack(spacing: 8) {
                                Button("查看发布说明") {
                                    model.openAvailableUpdateReleaseNotes()
                                }
                                .controlSize(.small)

                                Button("下载并安装") {
                                    model.installAvailableUpdate()
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                                .disabled(model.updateInProgress)

                                if model.activeUpdateOperationID != nil {
                                    Button("取消") {
                                        model.cancelAvailableUpdate()
                                    }
                                    .controlSize(.small)
                                    .disabled(model.updateCancelRequested)
                                }
                            }
                        }

                        if let notes = model.updateReleaseNotes, !notes.isEmpty {
                            SettingsDivider()
                            VStack(alignment: .leading, spacing: 6) {
                                Text("更新内容")
                                    .font(.system(size: 12, weight: .medium))
                                Text(notes)
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            .padding(.horizontal, 16)
                            .padding(.vertical, 12)
                        }
                    }

                    if model.updateDownload != nil
                        || model.updateLatestVersion == nil
                        || model.errorMessage != nil,
                       let message = model.updateStatusMessage {
                        SettingsDivider()
                        if let download = model.updateDownload,
                           let fraction = download.fraction {
                            SettingsRow(title: message, detail: nil) {
                                VStack(alignment: .trailing, spacing: 4) {
                                    ProgressView(value: fraction)
                                        .frame(width: 150)
                                    Text(download.summaryText)
                                        .font(.system(size: 10.5, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                }
                            }
                        } else if let error = model.errorMessage,
                                  model.updateLatestVersion != nil {
                            SettingsRow(title: message, detail: error) {
                                EmptyView()
                            }
                        } else {
                            SettingsRow(title: message, detail: nil) {
                                if model.updateInProgress {
                                    ProgressView()
                                        .controlSize(.small)
                                }
                            }
                        }
                    }
                }
            }

            settingsSection("诊断") {
                SettingsCard {
                    SettingsRow(
                        title: "更新诊断日志",
                        detail: "查看下载、校验和安装记录。"
                    ) {
                        Button("在 Finder 中显示") {
                            revealUpdateLog()
                        }
                        .controlSize(.small)
                    }
                }
            } footer: {
                Text("Kite 只在用户选择“检查更新…”后访问更新服务。")
            }
        }
    }

    private var aboutSettings: some View {
        VStack(alignment: .leading, spacing: 24) {
            HStack(spacing: 18) {
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 76, height: 76)

                VStack(alignment: .leading, spacing: 5) {
                    Text("Kite")
                        .font(.system(size: 24, weight: .semibold))
                    Text("版本 \(KiteSettingsView.appVersion)")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                    Text("原生 macOS 文件导航器")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 4)

            settingsSection("产品") {
                SettingsCard {
                    SettingsRow(
                        title: "导航先于保管",
                        detail: "Kite 把文件系统显示为可牵引的层级路径。"
                    ) {
                        EmptyView()
                    }
                    SettingsDivider()
                    SettingsRow(
                        title: "系统集成",
                        detail: "Kite 支持 Finder 文件剪贴板、快速预览和分享菜单。"
                    ) {
                        EmptyView()
                    }
                    SettingsDivider()
                    SettingsRow(
                        title: "本地优先",
                        detail: "Kite 不上传文件内容，也不收集浏览记录。"
                    ) {
                        EmptyView()
                    }
                }
            }

            Text("MIT License · Kite \(KiteSettingsView.appVersion)")
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
        }
    }

    private func settingsSection<Content: View, Footer: View>(
        _ title: String,
        @ViewBuilder content: () -> Content,
        @ViewBuilder footer: () -> Footer
    ) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text(title)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
                .textCase(.uppercase)
                .tracking(0.5)
            content()
            footer()
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func settingsSection<Content: View>(
        _ title: String,
        @ViewBuilder content: () -> Content
    ) -> some View {
        settingsSection(title, content: content, footer: { EmptyView() })
    }

    private var restoreSessionBinding: Binding<Bool> {
        Binding(
            get: { model.preferences.restoreSession },
            set: { model.setRestoreSessionEnabled($0) }
        )
    }

    private var appearanceBinding: Binding<KiteAppearance> {
        Binding(
            get: { KiteAppearance(rawValue: model.preferences.appearance) ?? .system },
            set: { model.setAppearance($0) }
        )
    }

    private var sidebarBinding: Binding<Bool> {
        Binding(
            get: { model.preferences.sidebarVisible },
            set: { model.setSidebarVisible($0) }
        )
    }

    private var previewBinding: Binding<Bool> {
        Binding(
            get: { model.preferences.previewVisible },
            set: { model.setPreviewVisible($0) }
        )
    }

    private var columnDetailsBinding: Binding<Bool> {
        Binding(
            get: { model.preferences.columnDetailsVisible },
            set: { model.setColumnDetailsVisible($0) }
        )
    }

    private func revealUpdateLog() {
        let fileManager = FileManager.default
        guard let support = try? fileManager.url(
            for: .applicationSupportDirectory,
            in: .userDomainMask,
            appropriateFor: nil,
            create: true
        ) else {
            return
        }
        let updates = support
            .appendingPathComponent("Kite", isDirectory: true)
            .appendingPathComponent("updates", isDirectory: true)
        try? fileManager.createDirectory(at: updates, withIntermediateDirectories: true)
        let log = updates.appendingPathComponent("update.log")
        if fileManager.fileExists(atPath: log.path) {
            NSWorkspace.shared.activateFileViewerSelecting([log])
        } else {
            NSWorkspace.shared.open(updates)
        }
    }

    static var appVersion: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0"
    }
}

private struct SettingsCard<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: 0) {
            content()
        }
        .background(Color(nsColor: .controlBackgroundColor).opacity(0.52))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(Color.primary.opacity(0.075), lineWidth: 1)
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

private struct SettingsDivider: View {
    var body: some View {
        Divider()
            .padding(.leading, 16)
    }
}

private struct SettingsRow<Trailing: View>: View {
    let title: String
    let detail: String?
    @ViewBuilder let trailing: () -> Trailing

    init(
        title: String,
        detail: String?,
        @ViewBuilder trailing: @escaping () -> Trailing
    ) {
        self.title = title
        self.detail = detail
        self.trailing = trailing
    }

    var body: some View {
        HStack(alignment: .center, spacing: 18) {
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                if let detail {
                    Text(detail)
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 12)
            trailing()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(minHeight: 54)
    }
}
