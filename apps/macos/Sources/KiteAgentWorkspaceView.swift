import AppKit
import SwiftUI

struct KiteAgentWindowAddress: Hashable, Sendable {
    let folderPath: String

    init(folderPath: String) {
        self.folderPath = KiteAgentWorkspacePath.canonical(folderPath)
    }

    var stableKey: String {
        "path:\(folderPath)"
    }

    var frameAutosaveName: String {
        let encoded = Data(folderPath.utf8)
            .base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return "KiteAgentWindow.\(encoded)"
    }

    var windowTitle: String {
        let name = URL(fileURLWithPath: folderPath).lastPathComponent
        return name.isEmpty ? "Kite Agent" : "Kite Agent — \(name)"
    }
}

enum KiteAgentChatPresentation: Equatable {
    case inspector
    case window

    var composerMinHeight: CGFloat {
        switch self {
        case .inspector: return KiteAgentWorkspaceMetrics.inspectorComposerMinHeight
        case .window: return KiteAgentWorkspaceMetrics.windowComposerMinHeight
        }
    }

    var messageFontSize: CGFloat {
        switch self {
        case .inspector: return 11.5
        case .window: return 12.5
        }
    }

    var horizontalInset: CGFloat {
        switch self {
        case .inspector: return 10
        case .window: return 24
        }
    }
}

struct KiteAgentChatSurface: View {
    @ObservedObject var agent: KiteAgentPanelModel
    let presentation: KiteAgentChatPresentation

    @FocusState private var composerFocused: Bool
    @State private var hoveredMessageID: String?

    private var session: KiteAgentWorkspaceSession? {
        agent.activeSession
    }

    var body: some View {
        VStack(spacing: 0) {
            if presentation == .inspector {
                scopeStrip
                Divider()
            } else {
                windowHeader
                Divider()
            }
            transcript
            Divider()
            composer
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .clipped()
    }

    private var windowHeader: some View {
        HStack(spacing: 8) {
            Image(systemName: "folder.fill")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Color.accentColor)

            VStack(alignment: .leading, spacing: 1) {
                Text(agent.workspace.folderName.isEmpty ? "未选择目录" : agent.workspace.folderName)
                    .font(.system(size: 10.5, weight: .semibold))
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text("AGENT WORKSPACE")
                    .font(.system(size: 7.5, weight: .bold))
                    .tracking(0.55)
                    .foregroundStyle(.tertiary)
            }
            .frame(minWidth: 120, maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 8)
            .frame(height: 30)
            .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))

        }
        .padding(.horizontal, 12)
        .frame(height: 42)
        .background(.bar)
    }

    private var scopeStrip: some View {
        HStack(spacing: 6) {
            Image(systemName: "folder.fill")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Color.accentColor)
            Text(agent.workspace.folderName.isEmpty ? "选择目录开始" : agent.workspace.folderName)
                .font(.system(size: 10.5, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
            if agent.profile != nil {
                Text(agent.selectedModelLabel)
                    .font(.system(size: 9, weight: .medium, design: .rounded))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(agent.ccswitchCodex?.providerName ?? agent.selectedModelLabel)
            }
            Spacer(minLength: 4)
            if let session {
                Text("\(session.messages.count) 条")
                    .font(.system(size: 9, weight: .medium, design: .rounded))
                    .foregroundStyle(.tertiary)
            }
            Circle()
                .fill(statusColor)
                .frame(width: 5, height: 5)
                .help(agent.statusLabel)
        }
        .padding(.horizontal, presentation.horizontalInset)
        .frame(height: 29)
        .help(agent.selectedFolderPath)
    }

    private var transcript: some View {
        GeometryReader { geometry in
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        if agent.messages.isEmpty,
                           agent.permissionRequests.isEmpty,
                           agent.errorMessage == nil {
                            emptyConversation
                                .frame(maxWidth: .infinity)
                                .frame(
                                    minHeight: max(220, geometry.size.height - 32),
                                    alignment: .center
                                )
                        } else {
                            ForEach(agent.messages) { message in
                                messageRow(message)
                                    .id(message.id)
                            }
                            if !agent.runtimeActivities.isEmpty {
                                runtimeActivitySection
                            }
                            if !agent.permissionRequests.isEmpty {
                                permissionSection
                            }
                            if let error = agent.errorMessage {
                                errorBanner(error)
                            }
                        }
                        Color.clear
                            .frame(height: 1)
                            .id("agent-bottom")
                    }
                    .padding(.horizontal, presentation.horizontalInset)
                    .padding(.vertical, KiteAgentWorkspaceMetrics.messageVerticalInset)
                }
                .scrollIndicators(.hidden)
                .onAppear {
                    scrollToBottom(proxy, animated: false)
                }
                .onChange(of: agent.workspace.transcriptRevision) { _ in
                    guard agent.autoFollow else { return }
                    scrollToBottom(proxy, animated: true)
                }
                .onChange(of: agent.workspace.activeSessionID) { _ in
                    scrollToBottom(proxy, animated: false)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .clipped()
    }

    private var emptyConversation: some View {
        VStack(spacing: 8) {
            Image(systemName: "sparkles")
                .font(.system(size: 21, weight: .light))
                .foregroundStyle(Color.accentColor)
            Text(agent.hasContext ? "向当前目录提问" : "选择文件夹开始")
                .font(.system(size: 12, weight: .semibold))
            Text(agent.hasContext
                ? "会话、附件与模型配置会绑定到 \(agent.workspace.folderName)。"
                : "Agent 会根据所选文件夹建立独立会话。")
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 34)
        .padding(.horizontal, 20)
    }

    private var runtimeActivitySection: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text("工具调用")
                .font(.system(size: 8.5, weight: .bold))
                .foregroundStyle(.tertiary)
                .textCase(.uppercase)
                .tracking(0.5)
            ForEach(agent.runtimeActivities) { activity in
                HStack(alignment: .top, spacing: 7) {
                    Image(systemName: "wrench.and.screwdriver.fill")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .frame(width: 13)
                    Text(activity.text)
                        .font(.system(size: 9.5, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(
                    Color.primary.opacity(0.035),
                    in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                )
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Agent 工具调用")
    }

    private func messageRow(_ message: KiteAgentChatMessage) -> some View {
        let isUser = message.role == .user
        return HStack(alignment: .top, spacing: 0) {
            if isUser { Spacer(minLength: 30) }
            VStack(alignment: isUser ? .trailing : .leading, spacing: 5) {
                if !isUser && message.thinkingEnabled {
                    Label("深度思考", systemImage: "sparkles")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(.secondary)
                }
                Text(message.text.isEmpty && message.status == .streaming ? " " : message.text)
                    .font(.system(size: presentation.messageFontSize))
                    .foregroundStyle(message.status == .failed ? Color.red : Color.primary)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, isUser ? 10 : 0)
                    .padding(.vertical, isUser ? 7 : 0)
                    .background {
                        if isUser {
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .fill(Color.accentColor.opacity(0.13))
                        }
                    }

                if message.status == .streaming || message.status == .cancelling {
                    HStack(spacing: 5) {
                        ProgressView()
                            .controlSize(.mini)
                            .scaleEffect(0.7)
                            .frame(width: 12, height: 12)
                        Text(message.status == .cancelling ? "正在停止" : "正在生成")
                            .font(.system(size: 9))
                            .foregroundStyle(.secondary)
                    }
                } else if message.status == .cancelled {
                    Text("已停止")
                        .font(.system(size: 9))
                        .foregroundStyle(.tertiary)
                } else if !message.sourceTitles.isEmpty {
                    HStack(spacing: 4) {
                        ForEach(message.sourceTitles, id: \.self) { source in
                            Text(source)
                                .font(.system(size: 8.5, weight: .medium))
                                .padding(.horizontal, 5)
                                .frame(height: 17)
                                .background(Color.primary.opacity(0.05), in: Capsule())
                        }
                    }
                }

                if hoveredMessageID == message.id && message.status.isTerminal {
                    messageActions(message)
                }
            }
            .frame(maxWidth: isUser ? 480 : .infinity, alignment: isUser ? .trailing : .leading)
            if !isUser { Spacer(minLength: 20) }
        }
        .contentShape(Rectangle())
        .onHover { hoveredMessageID = $0 ? message.id : (hoveredMessageID == message.id ? nil : hoveredMessageID) }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(isUser ? "你的消息" : "Agent 回复")
    }

    private func messageActions(_ message: KiteAgentChatMessage) -> some View {
        HStack(spacing: 3) {
            agentMessageAction("doc.on.doc", title: "复制") {
                agent.copyMessage(message.id)
            }
            if message.role == .user {
                agentMessageAction("pencil", title: "编辑提问") {
                    agent.editPrompt(messageID: message.id)
                }
            } else {
                agentMessageAction("arrow.clockwise", title: "重新生成") {
                    agent.regenerate()
                }
            }
        }
        .transition(.opacity)
    }

    private func agentMessageAction(
        _ systemImage: String,
        title: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 9.5, weight: .medium))
                .frame(width: 21, height: 19)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.secondary)
        .help(title)
        .accessibilityLabel(title)
    }

    private var permissionSection: some View {
        VStack(alignment: .leading, spacing: 7) {
            Text("需要权限")
                .font(.system(size: 9.5, weight: .semibold))
                .foregroundStyle(.orange)
            ForEach(agent.permissionRequests, id: \.requestId) { request in
                VStack(alignment: .leading, spacing: 6) {
                    Text(request.title)
                        .font(.system(size: 10.5, weight: .semibold))
                    if !request.description.isEmpty {
                        Text(request.description)
                            .font(.system(size: 9.5))
                            .foregroundStyle(.secondary)
                    }
                    HStack(spacing: 5) {
                        ForEach(KiteAgentPermissionPresentation.actions(for: request)) { action in
                            Button(action.title) {
                                agent.respondPermission(request, decision: action.decision)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.mini)
                            .disabled(!action.enabled)
                        }
                    }
                }
                .padding(8)
                .background(Color.orange.opacity(0.07), in: RoundedRectangle(cornerRadius: 8))
            }
        }
    }

    private func errorBanner(_ error: String) -> some View {
        HStack(alignment: .top, spacing: 6) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.red)
            Text(error)
                .font(.system(size: 9.5))
                .foregroundStyle(.red)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            Button {
                agent.dismissError()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 8, weight: .bold))
            }
            .buttonStyle(.plain)
        }
        .padding(8)
        .background(Color.red.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
    }

    private var composer: some View {
        VStack(spacing: 6) {
            if !agent.workspace.attachments.isEmpty {
                composerContextStrip
            }

            VStack(spacing: 0) {
                ZStack(alignment: .topLeading) {
                    if agent.prompt.isEmpty {
                        Text("向 Agent 询问当前目录，⌘↩ 发送")
                            .font(.system(size: 11))
                            .foregroundStyle(.tertiary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 6)
                            .allowsHitTesting(false)
                    }
                    TextEditor(text: Binding(
                        get: { agent.prompt },
                        set: { agent.prompt = $0 }
                    ))
                    .font(.system(size: 11.5))
                    .scrollContentBackground(.hidden)
                    .focused($composerFocused)
                    .padding(.horizontal, 3)
                    .padding(.vertical, 2)
                    .accessibilityLabel("Agent 问题或指令")
                    .accessibilityIdentifier("agent-composer")
                    .kiteAgentWritingToolsDisabled()
                }
                .frame(
                    minHeight: presentation.composerMinHeight,
                    maxHeight: presentation.composerMinHeight + 24
                )

                Divider()
                    .opacity(0.55)

                HStack(spacing: 4) {
                    composerIcon("paperclip", title: "添加附件") {
                        let paths = KitePlatform.chooseContextPaths(prompt: "添加到 Agent 上下文")
                        agent.addPaths(paths)
                    }
                    toggleButton(
                        title: "思考",
                        systemImage: "sparkles",
                        isOn: agent.workspace.thinkingEnabled
                    ) {
                        agent.toggleThinking()
                    }
                    toggleButton(
                        title: "搜索",
                        systemImage: "magnifyingglass",
                        isOn: agent.workspace.searchEnabled
                    ) {
                        agent.toggleSearch()
                    }

                    Spacer(minLength: 4)

                    if presentation == .inspector {
                        modelMenu
                    }
                    sendControl
                }
                .padding(.horizontal, 5)
                .frame(height: 31)
            }
            .background(
                Color.primary.opacity(0.035),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(
                        composerFocused ? Color.accentColor.opacity(0.45) : Color.primary.opacity(0.075),
                        lineWidth: 0.7
                    )
            }

            Text("内容可能不准确，请核对重要信息")
                .font(.system(size: 8))
                .foregroundStyle(.tertiary)
                .frame(maxWidth: .infinity, alignment: .center)
        }
        .padding(.horizontal, presentation.horizontalInset)
        .padding(.top, 8)
        .padding(.bottom, presentation == .inspector ? 7 : 9)
        .background(Color(nsColor: .windowBackgroundColor))
    }

    private var composerContextStrip: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 4) {
                ForEach(agent.workspace.attachments) { attachment in
                    contextChip(
                        icon: attachment.isDirectory ? "folder.fill" : "doc.fill",
                        title: attachment.displayName,
                        removable: true
                    ) {
                        agent.removePath(attachment.path)
                    }
                }
            }
        }
        .scrollIndicators(.hidden)
        .frame(height: 21)
        .accessibilityLabel("Agent 上下文")
    }

    private func contextChip(
        icon: String,
        title: String,
        removable: Bool,
        remove: @escaping () -> Void = {}
    ) -> some View {
        HStack(spacing: 4) {
            Image(systemName: icon)
                .font(.system(size: 8.5, weight: .medium))
            Text(title)
                .lineLimit(1)
            if removable {
                Button(action: remove) {
                    Image(systemName: "xmark")
                        .font(.system(size: 7, weight: .bold))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("移除 \(title)")
            }
        }
        .font(.system(size: 9, weight: .medium))
        .padding(.horizontal, 6)
        .frame(height: 21)
        .background(Color.primary.opacity(0.055), in: Capsule())
    }

    private var modelMenu: some View {
        Menu {
            if agent.modelChoices.isEmpty {
                Text("未配置模型")
            } else {
                ForEach(agent.modelChoices) { choice in
                    Button {
                        agent.selectModel(choice)
                    } label: {
                        if choice.profileID == agent.profile?.id {
                            Label(choice.title, systemImage: "checkmark")
                        } else {
                            Text(choice.title)
                        }
                    }
                }
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: "cpu")
                    .font(.system(size: 8.5, weight: .semibold))
                Text(agent.selectedModelLabel)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "chevron.down")
                    .font(.system(size: 7, weight: .bold))
            }
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(Color.accentColor)
            .padding(.horizontal, 7)
            .frame(height: 22)
            .background(Color.accentColor.opacity(0.10), in: Capsule())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .frame(width: 136, alignment: .trailing)
        .help(agent.ccswitchCodex?.providerName ?? "选择 Agent / 模型")
        .accessibilityLabel("选择模型")
        .accessibilityIdentifier("agent-model-menu")
    }

    @ViewBuilder
    private var sendControl: some View {
        if agent.phase.isRunning {
            Button {
                agent.cancelTask()
            } label: {
                Image(systemName: agent.canCancel ? "stop.fill" : "hourglass")
                    .font(.system(size: 10, weight: .bold))
                    .frame(width: 25, height: 25)
                    .background(Color.red.opacity(0.12), in: Circle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.red)
            .disabled(!agent.canCancel)
            .help("停止生成")
            .accessibilityLabel("停止生成")
            .accessibilityIdentifier("agent-stop")
        } else {
            Button {
                agent.sendPrompt()
            } label: {
                Image(systemName: agent.workspace.editingMessageID == nil ? "arrow.up" : "arrow.clockwise")
                    .font(.system(size: 10.5, weight: .bold))
                    .frame(width: 25, height: 25)
                    .background(
                        agent.canSend ? Color.accentColor : Color.primary.opacity(0.07),
                        in: Circle()
                    )
            }
            .buttonStyle(.plain)
            .foregroundStyle(agent.canSend ? Color.white : Color.secondary)
            .disabled(!agent.canSend)
            .keyboardShortcut(.return, modifiers: .command)
            .help(agent.workspace.editingMessageID == nil ? "发送（⌘↩）" : "保存并重新发送")
            .accessibilityLabel("发送")
            .accessibilityIdentifier("agent-send")
        }
    }


    private func composerIcon(
        _ systemImage: String,
        title: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 10.5, weight: .medium))
                .frame(width: 23, height: 23)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.secondary)
        .help(title)
        .accessibilityLabel(title)
        .accessibilityIdentifier("agent-attachment-add")
    }

    private func toggleButton(
        title: String,
        systemImage: String,
        isOn: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 3) {
                Image(systemName: systemImage)
                    .font(.system(size: 8.5, weight: .medium))
                Text(title)
                    .font(.system(size: 9, weight: .medium))
            }
            .padding(.horizontal, 6)
            .frame(height: 22)
            .background(
                isOn ? Color.accentColor.opacity(0.13) : Color.clear,
                in: Capsule()
            )
        }
        .buttonStyle(.plain)
        .foregroundStyle(isOn ? Color.accentColor : Color.secondary)
        .accessibilityLabel(title)
        .accessibilityValue(isOn ? "开启" : "关闭")
        .accessibilityAddTraits(isOn ? .isSelected : [])
        .accessibilityIdentifier(title == "思考" ? "agent-thinking-toggle" : "agent-search-toggle")
    }

    private func scrollToBottom(_ proxy: ScrollViewProxy, animated: Bool) {
        let action = {
            proxy.scrollTo("agent-bottom", anchor: .bottom)
        }
        if animated {
            withAnimation(.easeOut(duration: 0.14), action)
        } else {
            action()
        }
    }

    private var statusColor: Color {
        if agent.errorMessage != nil { return .red }
        if agent.phase.isRunning { return .accentColor }
        return .secondary.opacity(0.55)
    }
}

struct KiteAgentWindowWorkspace: View {
    @ObservedObject var model: KiteModel
    @ObservedObject var agent: KiteAgentPanelModel
    let folderPath: String
    @StateObject private var navigator: EditorNavigatorModel
    @State private var isSynchronizingNavigator = false

    init(
        model: KiteModel,
        agent: KiteAgentPanelModel,
        folderPath: String,
        navigatorDataSource: (any EditorNavigatorDataSource)? = nil
    ) {
        self.model = model
        self.agent = agent
        let folder = KiteAgentWorkspacePath.canonical(
            folderPath.isEmpty ? model.currentPath : folderPath
        )
        self.folderPath = folder
        let folderTitle = URL(fileURLWithPath: folder).lastPathComponent
        let context = EditorNavigatorContext(
            tool: .agent,
            windowTitle: folderTitle.isEmpty ? "Agent" : folderTitle,
            workingDirectory: folder
        )
        _navigator = StateObject(
            wrappedValue: EditorNavigatorModel(
                context: context,
                dataSource: navigatorDataSource ?? FileSystemEditorNavigatorDataSource()
            )
        )
    }

    var body: some View {
        EditorNavigatorShell(model: navigator) {
            VStack(spacing: 0) {
                agentWindowChrome
                Divider()

                HSplitView {
                    KiteAgentSessionRail(agent: agent)
                        .frame(
                            minWidth: KiteAgentWorkspaceMetrics.sessionRailMinWidth,
                            idealWidth: KiteAgentWorkspaceMetrics.sessionRailIdealWidth,
                            maxWidth: KiteAgentWorkspaceMetrics.sessionRailMaxWidth
                        )
                    KiteAgentChatSurface(agent: agent, presentation: .window)
                        .frame(minWidth: 520, maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .onAppear(perform: configureNavigator)
        .onChange(of: agent.workspace.selectedFolderPath) { path in
            synchronizeNavigator(to: path)
        }
    }

    private var agentWindowChrome: some View {
        HStack(spacing: 8) {
            Image(systemName: "sparkles")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Color.accentColor)

            Text("Agent — \(agent.activeSession?.displayTitle ?? "新会话")")
                .font(.system(size: 12.5, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer(minLength: 12)

            windowModelMenu

            Text("Path-scoped session")
                .font(.system(size: 8.5, weight: .semibold))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 8)
                .frame(height: 21)
                .background(Color.primary.opacity(0.055), in: Capsule())

            Button {
                KiteSettingsWindowController.open(pane: .agent)
            } label: {
                Image(systemName: "gearshape")
                    .font(.system(size: 12, weight: .medium))
                    .frame(width: 25, height: 25)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("Agent 设置")
            .accessibilityLabel("Agent 设置")
        }
        .padding(.horizontal, 12)
        .frame(height: 48)
        .background(.bar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Agent 工作区")
    }

    private var windowModelMenu: some View {
        Menu {
            if agent.modelChoices.isEmpty {
                Text("未配置模型")
            } else {
                ForEach(agent.modelChoices) { choice in
                    Button {
                        agent.selectModel(choice)
                    } label: {
                        if choice.profileID == agent.profile?.id {
                            Label(choice.title, systemImage: "checkmark")
                        } else {
                            Text(choice.title)
                        }
                    }
                }
            }
        } label: {
            HStack(spacing: 3) {
                Text(agent.selectedModelLabel)
                    .lineLimit(1)
                Image(systemName: "chevron.down")
                    .font(.system(size: 7, weight: .bold))
            }
            .font(.system(size: 9.5, weight: .semibold))
            .foregroundStyle(Color.accentColor)
            .padding(.horizontal, 7)
            .frame(width: 112, height: 22)
            .background(Color.accentColor.opacity(0.10), in: Capsule())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .help("选择 Agent / 模型")
        .accessibilityLabel("选择模型")
    }

    private func configureNavigator() {
        navigator.onContextChanged = { context in
            guard !isSynchronizingNavigator else { return }
            guard KiteAgentWorkspacePath.canonical(context.workingDirectory) == folderPath else {
                return
            }
            agent.selectFolderPath(context.workingDirectory)
            if let file = context.activeFile, !file.isDirectory {
                agent.addAttachment(path: file.path)
            }
        }
        navigator.onOpenEntry = { entry in
            if !entry.isDirectory {
                agent.addAttachment(path: entry.path)
            }
        }
        navigator.onOpenDirectory = { entry in
            openAgentWindow(for: entry.path)
        }
        navigator.onOpenLocation = { location in
            openAgentWindow(for: location.path)
        }
        agent.selectFolderPath(folderPath)
        navigator.locate(.directory(folderPath), notifyHost: false)
    }

    private func synchronizeNavigator(to path: String) {
        guard !path.isEmpty,
              KiteAgentWorkspacePath.canonical(path) == folderPath,
              EditorPath.canonical(path) != EditorPath.canonical(navigator.context.workingDirectory) else {
            return
        }
        isSynchronizingNavigator = true
        navigator.locate(.directory(path), notifyHost: false)
        DispatchQueue.main.async {
            isSynchronizingNavigator = false
        }
    }

    private func openAgentWindow(for path: String) {
        let destination = KiteAgentWorkspacePath.canonical(path)
        guard !destination.isEmpty, destination != folderPath else { return }
        _ = KiteInteractionV2Integration.shared.openAgentWindow(folderPath: destination)
        synchronizeNavigator(to: folderPath)
    }
}

struct KiteAgentSessionRail: View {
    @ObservedObject var agent: KiteAgentPanelModel

    private var selection: Binding<String?> {
        Binding(
            get: { agent.activeSession?.id },
            set: { id in
                if let id { agent.selectSession(id) }
            }
        )
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Text("会话")
                    .font(.system(size: 11, weight: .semibold))

                Text("\(agent.filteredSessions.count)")
                    .font(.system(size: 8.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.tertiary)
                    .padding(.horizontal, 5)
                    .frame(height: 17)
                    .background(Color.primary.opacity(0.055), in: Capsule())

                Spacer(minLength: 4)

                Button {
                    _ = agent.createSession()
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 23, height: 23)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("新建会话")
                .accessibilityLabel("新建 Agent 会话")
                .accessibilityIdentifier("agent-new-session-window")
            }
            .padding(.horizontal, 10)
            .frame(height: 38)
            .background(Color(nsColor: .windowBackgroundColor).opacity(0.34))
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(Color.primary.opacity(0.075))
                    .frame(height: 0.5)
            }

            HStack(spacing: 5) {
                Image(systemName: "folder.fill")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                Text(agent.workspace.folderName)
                    .font(.system(size: 9.5, weight: .semibold))
                    .lineLimit(1)
                Spacer(minLength: 3)
                Text("SESSION FOLDER")
                    .font(.system(size: 7, weight: .bold))
                    .tracking(0.45)
                    .foregroundStyle(.tertiary)
            }
            .padding(.horizontal, 7)
            .frame(height: 26)
            .background(Color(nsColor: .windowBackgroundColor).opacity(0.48), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.055), lineWidth: 0.5)
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 5)

            if agent.filteredSessions.isEmpty {
                VStack(spacing: 6) {
                    Image(systemName: "bubble.left.and.bubble.right")
                        .font(.system(size: 18, weight: .light))
                        .foregroundStyle(.tertiary)
                    Text("暂无会话")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                    Text("发送第一条消息时会自动创建")
                        .font(.system(size: 8.5))
                        .foregroundStyle(.tertiary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                List(selection: selection) {
                    ForEach(agent.filteredSessions) { session in
                        sessionRow(session)
                            .tag(session.id)
                    }
                }
                .listStyle(.sidebar)
                .scrollContentBackground(.hidden)
                .environment(\.defaultMinListRowHeight, 30)
            }

            Divider()

            HStack(spacing: 5) {
                Image(systemName: "sparkles")
                    .font(.system(size: 8.5, weight: .medium))
                Text("当前目录的 Agent 会话")
                    .font(.system(size: 8.5, weight: .medium))
                Spacer(minLength: 3)
            }
            .foregroundStyle(.tertiary)
            .padding(.horizontal, 8)
            .frame(height: 28)
            .background(Color.primary.opacity(0.018))
            .overlay(alignment: .top) {
                Rectangle()
                    .fill(Color.primary.opacity(0.07))
                    .frame(height: 0.5)
            }
        }
        .frame(maxHeight: .infinity)
        .background {
            KiteNavigationSurface(layer: .raised)
        }
        .overlay(alignment: .trailing) {
            Rectangle()
                .fill(Color.primary.opacity(0.10))
                .frame(width: 0.5)
        }
        .accessibilityLabel("Agent 会话")
    }

    private func sessionRow(_ session: KiteAgentWorkspaceSession) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "bubble.left")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
                .frame(width: 16)
                .padding(.top, 1)

            VStack(alignment: .leading, spacing: 2) {
                Text(session.displayTitle)
                    .font(.system(size: 12, weight: .medium))
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                HStack(spacing: 4) {
                    Text(relativeTime(session.updatedAt))
                    Text("·")
                    Text("\(session.messages.count) 条")
                }
                .font(.system(size: 9))
                .foregroundStyle(.tertiary)
            }

            Spacer(minLength: 2)
        }
        .padding(.vertical, 3)
        .contentShape(Rectangle())
        .contextMenu {
            Button("删除会话", role: .destructive) {
                agent.deleteSession(session.id)
            }
            .disabled(session.id == agent.activeSession?.id && agent.phase.isRunning)
        }
        .accessibilityLabel(session.displayTitle)
        .accessibilityValue("\(session.folderPath)，\(session.messages.count) 条消息")
        .accessibilityIdentifier("agent-session-\(session.id)")
    }

    private func relativeTime(_ date: Date) -> String {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .short
        return formatter.localizedString(for: date, relativeTo: Date())
    }
}


private extension View {
    @ViewBuilder
    func kiteAgentWritingToolsDisabled() -> some View {
        if #available(macOS 15.0, *) {
            writingToolsBehavior(.disabled)
        } else {
            self
        }
    }
}
