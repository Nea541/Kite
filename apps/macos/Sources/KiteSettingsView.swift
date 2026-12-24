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
        case .general: return .blue
        case .appearance: return .orange
        case .layout: return .indigo
        case .fileHandling: return .teal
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
    @State private var updateRouteDraft = ""
    @FocusState private var updateRouteFocused: Bool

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
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    settingsSidebarSection(
                        "应用",
                        panes: [.general, .appearance, .layout]
                    )
                    settingsSidebarSection(
                        "工作流",
                        panes: [.fileHandling, .agent]
                    )
                    .padding(.top, 16)
                    settingsSidebarSection(
                        "系统",
                        panes: [.updates, .about]
                    )
                    .padding(.top, 16)
                }
                .padding(.top, 4)
                .padding(.bottom, 10)
            }
            .scrollIndicators(.hidden)
            .accessibilityIdentifier("settings.sidebar")

            Divider()

            Text("Kite \(KiteSettingsView.appVersion)")
                .font(.system(size: 10))
                .foregroundStyle(.tertiary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
        }
        .frame(width: KiteTheme.sidebarWidth)
        .frame(maxHeight: .infinity)
        .background {
            KiteNavigationSurface()
        }
    }

    private func settingsSidebarSection(
        _ title: String,
        panes: [KiteSettingsPane]
    ) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            KiteSidebarSectionHeader(title)
                .padding(.horizontal, 16)
                .padding(.bottom, 4)

            ForEach(panes) { pane in
                KiteSidebarNavigationRow(
                    title: pane.title,
                    systemImage: pane.systemImage,
                    isSelected: selection == pane
                ) {
                    selection = pane
                }
                .padding(.horizontal, 8)
            }
        }
    }

    @ViewBuilder
    private var settingsDetail: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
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
            .padding(.horizontal, 24)
            .padding(.top, 20)
            .padding(.bottom, 24)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(nsColor: .controlBackgroundColor).opacity(0.08))
    }

    private var settingsHeader: some View {
        HStack(spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(
                        LinearGradient(
                            colors: [selection.tint.opacity(0.78), selection.tint],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        )
                    )
                Image(systemName: selection.systemImage)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(.white)
            }
            .frame(width: 30, height: 30)

            Text(selection.title)
                .font(.system(size: 22, weight: .semibold))
        }
    }

    private func applyPendingPane() {
        if let pane = KiteSettingsWindowController.consumePendingPane() {
            selection = pane
        }
    }

    private var generalSettings: some View {
        VStack(alignment: .leading, spacing: 20) {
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
            }

            settingsSection("文件访问") {
                SettingsCard {
                    SettingsRow(
                        title: "完全磁盘访问权限",
                        detail: "一次授权，避免在访问不同目录时反复弹窗。"
                    ) {
                        Button("查看引导…") {
                            KitePermissionsOnboardingWindowController.show(force: true)
                        }
                        .controlSize(.small)
                    }
                }
            }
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
                .padding(.leading, 4)
            }
        }
    }

    private var updateSettings: some View {
        VStack(alignment: .leading, spacing: 24) {
            settingsSection("版本") {
                SettingsCard {
                    SettingsRow(
                        title: "自动更新",
                        detail: "启动后及每小时检查当前发布通道，自动下载并校验新版本；下载完成后在退出或空闲时自动安装，也可随时立即重启更新。关闭后仅在手动检查时访问更新服务。"
                    ) {
                        Toggle("", isOn: autoUpdateBinding)
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                            .accessibilityLabel("自动更新")
                    }

                    SettingsDivider()

                    SettingsRow(
                        title: "更新通道",
                        detail: "跟随当前构建会沿用稳定版或预览版；也可手动固定要检查的发布通道。"
                    ) {
                        Picker("", selection: Binding(
                            get: { model.preferences.updateChannel },
                            set: { model.setUpdateChannel($0) }
                        )) {
                            Text("跟随当前").tag("auto")
                            Text("稳定版").tag("stable")
                            Text("预览版").tag("preview")
                        }
                        .labelsHidden()
                        .pickerStyle(.segmented)
                        .frame(width: 230)
                    }

                    SettingsDivider()

                    SettingsRow(
                        title: "下载路线",
                        detail: "可选；仅用于更新检查与下载。HTTPS 镜像会拼接 GitHub 地址，host:port 作为 HTTP 代理；留空直连 GitHub。"
                    ) {
                        TextField(
                            "https://mirror.example.com/ 或 127.0.0.1:7890",
                            text: $updateRouteDraft
                        )
                        .textFieldStyle(.roundedBorder)
                        .frame(width: 270)
                        .focused($updateRouteFocused)
                        .onSubmit { commitUpdateRoute() }
                        .onChange(of: updateRouteFocused) { focused in
                            if !focused { commitUpdateRoute() }
                        }
                    }

                    if let routeNotice = updateRouteNotice {
                        SettingsDivider()
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: routeNotice.warning
                                  ? "exclamationmark.triangle.fill"
                                  : "info.circle.fill")
                                .foregroundStyle(routeNotice.warning ? Color.orange : Color.secondary)
                            Text(routeNotice.message)
                                .font(.system(size: 11))
                                .foregroundStyle(routeNotice.warning ? Color.primary : Color.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                    }

                    SettingsDivider()

                    SettingsRow(
                        title: "当前版本",
                        detail: "Kite \(KiteSettingsView.appVersion)"
                    ) {
                        Button {
                            model.checkForUpdates()
                        } label: {
                            HStack(spacing: 6) {
                                if updateCheckInProgress {
                                    ProgressView()
                                        .controlSize(.small)
                                    Text("正在检查…")
                                } else {
                                    Image(systemName: "arrow.triangle.2.circlepath")
                                    Text("检查更新…")
                                }
                            }
                        }
                        .controlSize(.small)
                        .disabled(model.updateInProgress || model.automaticUpdateCheckInProgress || model.updateReadyForInstall)
                    }

                    if let latestVersion = model.updateLatestVersion {
                        SettingsDivider()
                        SettingsRow(
                            title: model.updateReadyForInstall
                                ? (model.preferences.autoUpdate
                                    ? "Kite \(latestVersion) 已准备好，将在退出或空闲时自动安装"
                                    : "Kite \(latestVersion) 已准备好")
                                : "Kite \(latestVersion) 可用",
                            detail: "当前版本：\(KiteSettingsView.appVersion)"
                        ) {
                            HStack(spacing: 8) {
                                Button("查看发布说明") {
                                    model.openAvailableUpdateReleaseNotes()
                                }
                                .controlSize(.small)

                                Button(
                                    model.updateReadyForInstall
                                        ? (model.preferences.autoUpdate ? "立即重启更新" : "安装并重启")
                                        : "下载更新"
                                ) {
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
                        || shouldShowUpdateStatus,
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
            }
        }
        .onAppear {
            updateRouteDraft = model.preferences.downloadRoute
        }
        .onDisappear {
            commitUpdateRoute()
        }
    }

    private func commitUpdateRoute() {
        let normalized = updateRouteDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if updateRouteDraft != normalized {
            updateRouteDraft = normalized
        }
        if model.preferences.downloadRoute != normalized {
            model.setUpdateDownloadRoute(normalized)
        }
    }

    private var updateRouteNotice: (message: String, warning: Bool)? {
        if let error = KiteSettingsView.updateRouteValidationError(updateRouteDraft) {
            return ("下载路线无效：\(error)", true)
        }
        if let route = model.updateRouteUsed {
            if route.fellBack {
                let reason = route.fallbackReason ?? "路线不可用"
                return ("下载路线 \(route.host) 不可用，已自动回退到 GitHub 直连：\(reason)", true)
            }
            return ("上次更新通过 \(route.host) 完成", false)
        }
        return nil
    }

    private static func updateRouteValidationError(_ raw: String) -> String? {
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return nil }
        let lower = text.lowercased()
        if lower.hasPrefix("socks") {
            return "更新路线不支持 SOCKS 代理，请填写 HTTP 代理，例如 127.0.0.1:7890"
        }
        if lower.hasPrefix("https://") {
            guard !text.contains(where: \.isWhitespace),
                  let url = URL(string: text),
                  url.scheme?.lowercased() == "https",
                  let host = url.host,
                  !host.isEmpty,
                  url.query == nil,
                  url.fragment == nil else {
                return "请输入 HTTPS 镜像地址或 HTTP 代理 host:port"
            }
            return nil
        }
        if lower.contains("://") {
            return "镜像地址必须以 https:// 开头"
        }
        guard !text.contains(where: \.isWhitespace),
              let url = URL(string: "http://\(text)"),
              let host = url.host,
              !host.isEmpty,
              let port = url.port,
              (1...65535).contains(port),
              url.user == nil,
              url.password == nil,
              url.path.isEmpty else {
            return "请输入 HTTPS 镜像地址或 HTTP 代理 host:port"
        }
        return nil
    }

    private var updateCheckInProgress: Bool {
        model.updateInProgress && model.updateDownload == nil
    }

    private var shouldShowUpdateStatus: Bool {
        !model.updateInProgress
            && (model.updateLatestVersion == nil
                || model.errorMessage != nil
                || model.updateReadyForInstall)
    }

    private var aboutSettings: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 18) {
                Image(nsImage: NSApp.applicationIconImage)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 64, height: 64)

                VStack(alignment: .leading, spacing: 4) {
                    Text("Kite")
                        .font(.system(size: 24, weight: .semibold))
                    Text("版本 \(KiteSettingsView.appVersion)")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                }
            }

            Text("MIT License · Kite \(KiteSettingsView.appVersion)")
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
        }
    }

    private func settingsSection<Content: View>(
        _ title: String,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text(title)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
                .textCase(.uppercase)
                .tracking(0.5)
            content()
        }
    }

    private var autoUpdateBinding: Binding<Bool> {
        Binding(
            get: { model.preferences.autoUpdate },
            set: { model.setAutoUpdateEnabled($0) }
        )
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
        Bundle.main.object(forInfoDictionaryKey: "KiteBuildVersion") as? String
            ?? Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
            ?? "0.0.0"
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
