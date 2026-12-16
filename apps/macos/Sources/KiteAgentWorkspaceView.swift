import AppKit
import SwiftUI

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

private struct KiteAgentModelMenuGroup: Identifiable {
    let harness: KiteAgentHarnessKind
    let choices: [KiteAgentModelChoice]

    var id: KiteAgentHarnessKind { harness }
}

struct KiteAgentChatSurface: View {
    @ObservedObject var agent: KiteAgentPanelModel
    let presentation: KiteAgentChatPresentation

    @FocusState private var composerFocused: Bool
    @State private var hoveredMessageID: String?
    @State private var isQueueExpanded = false
    @State private var openComposerMenu: KiteAgentComposerMenu?

    private var session: KiteAgentWorkspaceSession? {
        agent.activeSession
    }

    private var isCompactComposer: Bool {
        presentation == .inspector
    }

    private var composerControlSize: CGFloat {
        isCompactComposer ? 22 : 23
    }

    private var modelMenuGroups: [KiteAgentModelMenuGroup] {
        KiteAgentHarnessKind.allCases.compactMap { harness in
            let choices = agent.modelChoices.filter { $0.harness == harness }
            guard !choices.isEmpty else { return nil }
            return KiteAgentModelMenuGroup(harness: harness, choices: choices)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            if presentation == .inspector {
                scopeStrip
                Divider()
            }
            transcript
            Divider()
            composer
        }
        .background {
            if presentation == .window {
                Color(nsColor: .windowBackgroundColor)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .clipped()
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
        HStack(spacing: 4) {
            ForEach(Array(agent.runtimeActivities.suffix(8))) { activity in
                ZStack {
                    Circle()
                        .fill(toolActivityColor(activity).opacity(0.11))
                    Image(systemName: toolActivityIcon(activity.toolName))
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(toolActivityColor(activity))
                }
                .frame(width: 22, height: 22)
                .help("\(activity.toolName) · \(activity.status)")
                .accessibilityLabel(activity.toolName)
                .accessibilityValue(activity.status)
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Agent 工具调用")
    }

    private func toolActivityIcon(_ toolName: String) -> String {
        let name = toolName.lowercased()
        if name.contains("pwd") || name.contains("shell") || name.contains("command") || name.contains("终端") {
            return "terminal.fill"
        }
        if name.contains("search") || name.contains("搜索") || name.contains("grep") {
            return "magnifyingglass"
        }
        if name.contains("read") || name.contains("file") || name.contains("文件") {
            return "doc.text.magnifyingglass"
        }
        if name.contains("write") || name.contains("edit") || name.contains("patch") || name.contains("修改") {
            return "pencil"
        }
        return "wrench.and.screwdriver.fill"
    }

    private func toolActivityColor(_ activity: KiteAgentRuntimeActivity) -> Color {
        if activity.status.caseInsensitiveCompare("failed") == .orderedSame {
            return .red
        }
        return activity.isCompleted ? .green : .accentColor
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

    private var agentOutputHelpNote: String {
        "内容可能不准确，请核对重要信息"
    }

    private var composerHelpText: String {
        switch agent.interactionMode {
        case .standard:
            return agentOutputHelpNote
        case .fast, .plan:
            return "\(agent.interactionMode.title)模式：\(agent.interactionMode.summary) · \(agentOutputHelpNote)"
        }
    }

    private var composer: some View {
        VStack(spacing: 6) {
            if !agent.queuedPrompts.isEmpty {
                queuedPromptStack
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            if !agent.workspace.attachments.isEmpty {
                composerContextStrip
            }

            VStack(spacing: 0) {
                ZStack(alignment: .topLeading) {
                    if agent.prompt.isEmpty {
                        Text(agent.phase.isRunning
                            ? "继续输入，⌘↩ 加入发送队列"
                            : "向 Agent 询问当前目录，⌘↩ 发送")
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
                    .help(composerHelpText)
                }
                .frame(
                    minHeight: presentation.composerMinHeight,
                    maxHeight: presentation.composerMinHeight + 24
                )

                Divider()
                    .opacity(0.55)

                HStack(spacing: isCompactComposer ? 1.5 : 4) {
                    composerIcon("plus", title: "添加文件或文件夹到上下文") {
                        let paths = KitePlatform.chooseContextPaths(prompt: "添加到 Agent 上下文")
                        agent.addPaths(paths)
                    }

                    modelMenu

                    reasoningMenu

                    accessMenu

                    if agent.availableInteractionModes.contains(.fast) {
                        interactionModeButton(.fast)
                    }
                    interactionModeButton(.plan)

                    composerToggleIcon(
                        "magnifyingglass",
                        title: agent.workspace.searchEnabled ? "关闭搜索能力" : "开启搜索能力",
                        isOn: agent.workspace.searchEnabled,
                        accessibilityIdentifier: "agent-search-toggle"
                    ) {
                        agent.toggleSearch()
                    }

                    Spacer(minLength: isCompactComposer ? 0 : 3)

                    sendControl
                }
                .padding(.horizontal, isCompactComposer ? 3 : 6)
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
        }
        .padding(.horizontal, presentation.horizontalInset)
        .padding(.top, 8)
        .padding(.bottom, presentation == .inspector ? 7 : 9)
        .background {
            if presentation == .window {
                Color(nsColor: .windowBackgroundColor)
            }
        }
    }

    private var queuedPromptStack: some View {
        Group {
            if isQueueExpanded {
                expandedQueueView
                    .transition(.opacity.combined(with: .scale(scale: 0.98, anchor: .bottom)))
            } else {
                collapsedQueueView
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.spring(response: 0.36, dampingFraction: 0.82), value: isQueueExpanded)
        .animation(.spring(response: 0.36, dampingFraction: 0.80), value: agent.queuedPrompts)
        .onChange(of: agent.queuedPrompts.count) { count in
            if count <= 1, isQueueExpanded {
                withAnimation(.spring(response: 0.34, dampingFraction: 0.84)) {
                    isQueueExpanded = false
                }
            }
        }
    }

    private var collapsedQueueView: some View {
        let visibleDepth = min(max(agent.queuedPrompts.count - 1, 0), 2)
        return ZStack(alignment: .bottom) {
            ForEach(Array((1...2).reversed()), id: \.self) { depth in
                if depth <= visibleDepth {
                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                        .fill(Color.primary.opacity(0.035))
                        .overlay {
                            RoundedRectangle(cornerRadius: 11, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.055), lineWidth: 0.5)
                        }
                        .frame(height: 48)
                        .padding(.horizontal, CGFloat(depth) * 7)
                        .offset(y: -CGFloat(depth) * 6)
                        .opacity(1 - Double(depth) * 0.16)
                }
            }

            if let first = agent.queuedPrompts.first {
                collapsedQueueCard(first)
                    .zIndex(10)
            }
        }
        .frame(height: 52 + CGFloat(visibleDepth) * 6, alignment: .bottom)
        .accessibilityIdentifier("agent-queue-stack")
    }

    private func collapsedQueueCard(_ prompt: KiteAgentQueuedPrompt) -> some View {
        let queuePaused = !agent.phase.isRunning
        let isNext = agent.queuedPrompts.first?.id == prompt.id
        return HStack(spacing: 5) {
            Button {
                withAnimation(.spring(response: 0.34, dampingFraction: 0.82)) {
                    isQueueExpanded = true
                }
            } label: {
                HStack(spacing: 7) {
                    Image(systemName: "clock.fill")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .frame(width: 16)

                    VStack(alignment: .leading, spacing: 1) {
                        Text(prompt.text)
                            .font(.system(size: 10.5, weight: .semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                        Text(queueMetadata(prompt))
                            .font(.system(size: 8.5))
                            .foregroundStyle(.tertiary)
                            .lineLimit(1)
                    }

                    Spacer(minLength: 4)

                    Text("\(agent.queuedPrompts.count)")
                        .font(.system(size: 8.5, weight: .bold, design: .rounded))
                        .foregroundStyle(Color.accentColor)
                        .padding(.horizontal, 5)
                        .frame(height: 17)
                        .background(Color.accentColor.opacity(0.12), in: Capsule())

                    Image(systemName: "chevron.up")
                        .font(.system(size: 8, weight: .bold))
                        .foregroundStyle(.secondary)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("展开发送队列")

            queueActionButton("pencil", title: "编辑排队消息") {
                agent.editQueuedPrompt(prompt.id)
            }

            queueActionButton(
                queuePaused ? "play.fill" : (isNext ? "checkmark.circle.fill" : "arrow.up.circle.fill"),
                title: queuePaused ? "继续发送队列" : (isNext ? "下一条执行" : "提升到队首"),
                isDisabled: !queuePaused && isNext
            ) {
                if queuePaused {
                    agent.resumeQueuedPrompts()
                } else {
                    agent.prioritizeQueuedPrompt(prompt.id)
                }
            }
        }
        .padding(.horizontal, 8)
        .frame(height: 48)
        .background(
            Color(nsColor: .controlBackgroundColor).opacity(0.78),
            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 11, style: .continuous)
                .strokeBorder(Color.accentColor.opacity(0.22), lineWidth: 0.7)
        }
        .shadow(color: .black.opacity(0.08), radius: 8, y: 3)
        .contextMenu {
            Button("展开发送队列") {
                withAnimation(.spring(response: 0.34, dampingFraction: 0.82)) {
                    isQueueExpanded = true
                }
            }
            Button("清空发送队列", role: .destructive) {
                agent.clearQueuedPrompts()
            }
        }
        .accessibilityLabel("\(agent.queuedPrompts.count) 条排队消息")
        .accessibilityValue(prompt.text)
    }

    private var expandedQueueView: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Image(systemName: "list.bullet.rectangle.portrait.fill")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                Text("发送队列")
                    .font(.system(size: 10, weight: .semibold))
                Text("\(agent.queuedPrompts.count)")
                    .font(.system(size: 8.5, weight: .bold, design: .rounded))
                    .foregroundStyle(Color.accentColor)
                    .padding(.horizontal, 5)
                    .frame(height: 17)
                    .background(Color.accentColor.opacity(0.12), in: Capsule())
                Spacer(minLength: 4)
                if !agent.phase.isRunning {
                    Button("继续") {
                        agent.resumeQueuedPrompts()
                    }
                    .buttonStyle(.plain)
                    .font(.system(size: 8.5, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                }
                Button("清空") {
                    agent.clearQueuedPrompts()
                }
                .buttonStyle(.plain)
                .font(.system(size: 8.5, weight: .medium))
                .foregroundStyle(.secondary)
                queueActionButton("chevron.down", title: "折叠发送队列") {
                    withAnimation(.spring(response: 0.34, dampingFraction: 0.82)) {
                        isQueueExpanded = false
                    }
                }
            }
            .padding(.horizontal, 8)
            .frame(height: 30)

            ScrollView {
                LazyVStack(spacing: 5) {
                    ForEach(agent.queuedPrompts) { prompt in
                        expandedQueueCard(prompt)
                    }
                }
                .padding(.horizontal, 6)
                .padding(.bottom, 6)
            }
            .frame(maxHeight: 180)
        }
        .background(
            Color(nsColor: .controlBackgroundColor).opacity(0.62),
            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 11, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.6)
        }
        .accessibilityIdentifier("agent-queue-expanded")
    }

    private func expandedQueueCard(_ prompt: KiteAgentQueuedPrompt) -> some View {
        let queuePaused = !agent.phase.isRunning
        let isNext = agent.queuedPrompts.first?.id == prompt.id
        return HStack(alignment: .top, spacing: 7) {
            Image(systemName: "text.bubble.fill")
                .font(.system(size: 9.5, weight: .semibold))
                .foregroundStyle(Color.accentColor)
                .frame(width: 15)
                .padding(.top, 2)

            VStack(alignment: .leading, spacing: 3) {
                Text(prompt.text)
                    .font(.system(size: 10.5, weight: .medium))
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                Text(queueMetadata(prompt))
                    .font(.system(size: 8.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }

            Spacer(minLength: 4)

            queueActionButton("pencil", title: "编辑排队消息") {
                agent.editQueuedPrompt(prompt.id)
            }
            queueActionButton(
                queuePaused ? "play.fill" : (isNext ? "checkmark.circle.fill" : "arrow.up.circle.fill"),
                title: queuePaused ? "继续发送队列" : (isNext ? "下一条执行" : "提升到队首"),
                isDisabled: !queuePaused && isNext
            ) {
                if queuePaused {
                    agent.resumeQueuedPrompts()
                } else {
                    agent.prioritizeQueuedPrompt(prompt.id)
                }
            }
            queueActionButton("xmark", title: "移除排队消息") {
                agent.removeQueuedPrompt(prompt.id)
            }
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("排队消息")
        .accessibilityValue(prompt.text)
        .accessibilityIdentifier("agent-queue-item-\(prompt.id)")
    }

    private func queueMetadata(_ prompt: KiteAgentQueuedPrompt) -> String {
        var parts: [String] = []
        if prompt.thinkingEnabled { parts.append("思考") }
        if prompt.searchEnabled { parts.append("搜索") }
        if !prompt.attachments.isEmpty { parts.append("\(prompt.attachments.count) 个上下文") }
        parts.append(agent.phase.isRunning ? "等待当前任务完成" : "队列已暂停")
        return parts.joined(separator: " · ")
    }

    private func queueActionButton(
        _ systemImage: String,
        title: String,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 24, height: 24)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(isDisabled ? Color.secondary.opacity(0.35) : Color.secondary)
        .disabled(isDisabled)
        .help(title)
        .accessibilityLabel(title)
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
        KiteAgentMenuButton(
            menu: .model,
            openMenu: $openComposerMenu,
            accessibilityLabel: "选择 Harness 与模型",
            accessibilityValue: "\(agent.selectedHarnessKind.title)，\(agent.selectedModelDisplayLabel)",
            accessibilityIdentifier: "agent-model-menu",
            help: agent.phase.isRunning
                ? "停止当前生成后可切换 Harness 或模型"
                : "切换 Harness 与模型 · \(agent.selectedHarnessKind.title) · \(agent.selectedHarnessKind.description)",
            isDisabled: agent.phase.isRunning
        ) {
            HStack(spacing: isCompactComposer ? 2.5 : 4) {
                KiteAgentHarnessIcon(
                    harness: agent.selectedHarnessKind,
                    size: isCompactComposer ? 10 : 11
                )
                .foregroundStyle(Color.primary.opacity(0.78))
                Text(agent.selectedModelDisplayLabel)
                    .font(.system(size: isCompactComposer ? 9.5 : 10, weight: .semibold))
                    .foregroundStyle(Color.primary.opacity(0.86))
                    .lineLimit(1)
                    .truncationMode(.middle)
                Image(systemName: "chevron.down")
                    .font(.system(size: 8, weight: .semibold))
                    .foregroundStyle(Color.secondary.opacity(0.72))
                    .frame(width: 8, height: 8)
                    .rotationEffect(.degrees(openComposerMenu == .model ? 180 : 0))
            }
            .padding(.horizontal, 3)
            .frame(height: composerControlSize)
            .background(
                openComposerMenu == .model ? Color.primary.opacity(0.055) : Color.clear,
                in: Capsule()
            )
            .animation(.easeOut(duration: 0.12), value: openComposerMenu)
        } content: {
            KiteAgentMenuHeader(
                title: "Harness 与模型",
                subtitle: "不同 Harness 会在对话栏展示各自支持的能力"
            )
            if modelMenuGroups.isEmpty {
                Text("未配置模型")
                    .font(.system(size: 10.5))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 6)
            } else if agent.modelChoices.count > 7 {
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        modelMenuRows
                    }
                }
                .frame(maxHeight: 340)
            } else {
                modelMenuRows
            }
        }
    }

    @ViewBuilder
    private var modelMenuRows: some View {
        ForEach(modelMenuGroups.indices, id: \.self) { index in
            let group = modelMenuGroups[index]
            if index > 0 {
                Divider()
                    .padding(.horizontal, 4)
            }
            ForEach(group.choices) { choice in
                KiteAgentMenuRow(
                    title: choice.menuTitle,
                    subtitle: choice.detailLabel,
                    selected: agent.isSelectedModelChoice(choice),
                    action: {
                        openComposerMenu = nil
                        agent.selectModel(choice)
                    }
                ) {
                    KiteAgentHarnessIcon(harness: group.harness, size: 13)
                }
            }
        }
    }

    private var reasoningMenu: some View {
        let deepReasoning = agent.workspace.thinkingEnabled
        return KiteAgentMenuButton(
            menu: .reasoning,
            openMenu: $openComposerMenu,
            accessibilityLabel: "推理强度",
            accessibilityValue: deepReasoning ? "深入" : "标准",
            accessibilityIdentifier: "agent-reasoning-menu",
            help: deepReasoning
                ? "推理强度：深入 · 先充分分析，再给出结论"
                : "推理强度：标准 · 更快响应，适合明确的执行任务"
        ) {
            HStack(spacing: 3) {
                HStack(spacing: 2.5) {
                    Image(systemName: "brain")
                        .font(.system(size: 9.5, weight: .medium))
                    Text(deepReasoning ? "深入" : "标准")
                        .font(.system(size: 9, weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(deepReasoning ? Color.primary.opacity(0.82) : Color.secondary)
                Image(systemName: "chevron.down")
                    .font(.system(size: 8, weight: .semibold))
                    .foregroundStyle(Color.secondary.opacity(0.72))
                    .frame(width: 8, height: 8)
                    .rotationEffect(.degrees(openComposerMenu == .reasoning ? 180 : 0))
            }
            .padding(.horizontal, 3)
            .frame(height: composerControlSize)
            .background(
                openComposerMenu == .reasoning ? Color.primary.opacity(0.055) : Color.clear,
                in: Capsule()
            )
            .animation(.easeOut(duration: 0.12), value: openComposerMenu)
        } content: {
            KiteAgentMenuHeader(
                title: "推理强度",
                subtitle: "决定 Agent 回答前的分析深度"
            )
            KiteAgentMenuRow(
                title: "标准",
                subtitle: "更快响应，适合明确的执行任务",
                selected: !deepReasoning,
                action: {
                    agent.workspace.setThinkingEnabled(false)
                    openComposerMenu = nil
                }
            ) {
                Image(systemName: "bolt")
                    .font(.system(size: 11.5, weight: .medium))
            }
            KiteAgentMenuRow(
                title: "深入",
                subtitle: "先充分分析，再给出结论",
                selected: deepReasoning,
                action: {
                    agent.workspace.setThinkingEnabled(true)
                    openComposerMenu = nil
                }
            ) {
                Image(systemName: "brain.fill")
                    .font(.system(size: 11.5, weight: .medium))
            }
        }
        .fixedSize(horizontal: true, vertical: false)
    }

    private var accessMenu: some View {
        let option = agent.selectedAccessOption
        return KiteAgentMenuButton(
            menu: .access,
            openMenu: $openComposerMenu,
            accessibilityLabel: "访问权限",
            accessibilityValue: option.title,
            accessibilityIdentifier: "agent-access-menu",
            help: agent.phase.isRunning
                ? "运行中的会话不能切换访问权限"
                : "\(option.title)：\(option.summary)",
            isDisabled: agent.phase.isRunning
        ) {
            HStack(spacing: 3) {
                HStack(spacing: 2.5) {
                    Image(systemName: option.systemImage)
                        .font(.system(size: 9, weight: .semibold))
                    Text(isCompactComposer ? option.compactTitle : option.title)
                        .font(.system(size: 9, weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(option.policy == .readOnly
                    ? Color.secondary
                    : Color.primary.opacity(0.82))
                Image(systemName: "chevron.down")
                    .font(.system(size: 8, weight: .semibold))
                    .foregroundStyle(Color.secondary.opacity(0.72))
                    .frame(width: 8, height: 8)
                    .rotationEffect(.degrees(openComposerMenu == .access ? 180 : 0))
            }
            .padding(.horizontal, isCompactComposer ? 4 : 5)
            .frame(height: composerControlSize)
            .background(
                Color.primary.opacity(openComposerMenu == .access ? 0.10 : 0.08),
                in: Capsule()
            )
            .overlay {
                Capsule()
                    .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.5)
            }
            .animation(.easeOut(duration: 0.12), value: openComposerMenu)
        } content: {
            KiteAgentMenuHeader(
                title: "访问权限",
                subtitle: "由当前 Harness 与 Kite 安全策略共同决定"
            )
            ForEach(agent.selectedHarnessKind.accessOptions) { item in
                KiteAgentMenuRow(
                    title: item.title,
                    subtitle: item.summary,
                    selected: item.policy == KiteAgentAccessLevel(agent.accessPolicy),
                    destructive: item.isDangerous,
                    action: {
                        openComposerMenu = nil
                        agent.selectPermissionPolicy(item.policy.permissionPolicy)
                    }
                ) {
                    Image(systemName: item.systemImage)
                        .font(.system(size: 11.5, weight: .medium))
                }
            }
            Text("更改会保存到当前 Harness 配置。")
                .font(.system(size: 8.5))
                .foregroundStyle(.tertiary)
                .padding(.horizontal, 7)
                .padding(.top, 2)
        }
        .fixedSize(horizontal: true, vertical: false)
    }

    private func interactionModeButton(_ mode: KiteAgentInteractionMode) -> some View {
        let isActive = agent.interactionMode == mode
        let systemImage: String = switch mode {
        case .fast: isActive ? "bolt.fill" : "bolt"
        case .plan: "checklist"
        case .standard: mode.systemImage
        }
        return Button {
            agent.setInteractionMode(isActive ? .standard : mode)
        } label: {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: composerControlSize, height: composerControlSize)
                .background(
                    isActive ? modeTint(mode).opacity(0.14) : Color.clear,
                    in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(isActive ? modeTint(mode) : Color.secondary)
        .help(interactionModeHelp(mode))
        .accessibilityLabel("\(mode.title)模式")
        .accessibilityValue(isActive ? "开启" : "关闭")
        .accessibilityAddTraits(isActive ? .isSelected : [])
        .accessibilityIdentifier("agent-mode-\(mode.rawValue)")
    }

    private func interactionModeHelp(_ mode: KiteAgentInteractionMode) -> String {
        let detail: String = switch mode {
        case .standard:
            mode.summary
        case .fast:
            "快速模式（仅 Codex）：\(mode.summary)"
        case .plan:
            "计划模式：\(mode.summary)"
        }
        return "\(detail) · \(agentOutputHelpNote)"
    }

    private func modeTint(_ mode: KiteAgentInteractionMode) -> Color {
        switch mode {
        case .standard: return .secondary
        case .fast: return Color(red: 0.84, green: 0.51, blue: 0.06)
        case .plan: return .accentColor
        }
    }

    @ViewBuilder
    private var sendControl: some View {
        if agent.phase.isRunning {
            HStack(spacing: 4) {
                if agent.canSend {
                    Button {
                        agent.sendPrompt()
                    } label: {
                        Image(systemName: "arrow.up")
                            .font(.system(size: 10.5, weight: .bold))
                            .frame(width: composerControlSize + 2, height: composerControlSize + 2)
                            .background(Color.accentColor, in: Circle())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Color.white)
                    .keyboardShortcut(.return, modifiers: .command)
                    .help("加入发送队列（⌘↩）")
                    .accessibilityLabel("加入发送队列")
                    .accessibilityIdentifier("agent-queue-send")
                }

                Button {
                    agent.cancelTask()
                } label: {
                    Image(systemName: agent.canCancel ? "stop.fill" : "hourglass")
                        .font(.system(size: 10, weight: .bold))
                        .frame(width: composerControlSize + 2, height: composerControlSize + 2)
                        .background(Color.red.opacity(0.12), in: Circle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.red)
                .disabled(!agent.canCancel)
                .help("停止生成")
                .accessibilityLabel("停止生成")
                .accessibilityIdentifier("agent-stop")
            }
        } else {
            Button {
                agent.sendPrompt()
            } label: {
                Image(systemName: agent.workspace.editingMessageID == nil ? "arrow.up" : "arrow.clockwise")
                    .font(.system(size: 10.5, weight: .bold))
                    .frame(width: composerControlSize + 2, height: composerControlSize + 2)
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
                .font(.system(size: 10.5, weight: .semibold))
                .frame(width: composerControlSize, height: composerControlSize)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(.secondary)
        .help(title)
        .accessibilityLabel(title)
        .accessibilityIdentifier("agent-attachment-add")
    }

    private func composerToggleIcon(
        _ systemImage: String,
        title: String,
        isOn: Bool,
        accessibilityIdentifier: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: composerControlSize, height: composerControlSize)
                .background(
                    isOn ? Color.accentColor.opacity(0.12) : Color.clear,
                    in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(isOn ? Color.accentColor : Color.secondary)
        .fixedSize()
        .accessibilityLabel(title)
        .accessibilityValue(isOn ? "开启" : "关闭")
        .accessibilityAddTraits(isOn ? .isSelected : [])
        .accessibilityIdentifier(accessibilityIdentifier)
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
        EditorNavigatorShell(
            model: navigator,
            usesDocumentPathHeader: true,
            documentTopBar: { context in
                AnyView(agentWindowTopBar(context))
            },
            navigatorMinWidth: KiteAgentWorkspaceMetrics.navigatorMinWidth,
            navigatorIdealWidth: KiteAgentWorkspaceMetrics.navigatorIdealWidth,
            navigatorMaxWidth: KiteAgentWorkspaceMetrics.navigatorMaxWidth
        ) {
            HSplitView {
                KiteAgentWorkspaceRail(agent: agent)
                    .frame(
                        minWidth: KiteAgentWorkspaceMetrics.workspaceRailMinWidth,
                        idealWidth: KiteAgentWorkspaceMetrics.workspaceRailIdealWidth,
                        maxWidth: KiteAgentWorkspaceMetrics.workspaceRailMaxWidth
                    )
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
        .onAppear(perform: configureNavigator)
        .onChange(of: agent.workspace.selectedFolderPath) { path in
            synchronizeNavigator(to: path)
        }
    }

    private func agentWindowTopBar(_ context: EditorDocumentTopBarContext) -> some View {
        HStack(spacing: 8) {
            if !context.isSidebarVisible {
                Color.clear
                    .frame(width: 62, height: 1)
                    .allowsHitTesting(false)
            }

            Image(systemName: "sparkles")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Color.accentColor)

            Text(agent.workspace.folderName.isEmpty ? "Agent" : agent.workspace.folderName)
                .font(.system(size: 12.5, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)

            Text("›")
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(.quaternary)

            Text(agent.activeSession?.displayTitle ?? "新会话")
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer(minLength: 8)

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

            if !context.isSidebarVisible {
                Button(action: context.toggleSidebar) {
                    Image(systemName: "sidebar.left")
                        .font(.system(size: 10.5, weight: .semibold))
                        .frame(width: 25, height: 25)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("显示导航栏")
                .accessibilityLabel("显示导航栏")
            }
        }
        .padding(.horizontal, 10)
        .frame(height: 38)
        .background(.bar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Agent 工作区工具栏")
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
            switchWorkspace(to: entry.path)
        }
        navigator.onOpenLocation = { location in
            switchWorkspace(to: location.path)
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

    private func switchWorkspace(to path: String) {
        let destination = KiteAgentWorkspacePath.canonical(path)
        guard !destination.isEmpty, destination != folderPath else { return }
        let previous = agent.selectedFolderPath
        agent.selectWorkspace(destination)
        if agent.selectedFolderPath == previous {
            synchronizeNavigator(to: folderPath)
        }
    }
}

struct KiteAgentWorkspaceRail: View {
    @ObservedObject var agent: KiteAgentPanelModel
    @State private var showsArchivedWorkspaces = false
    @State private var showsWorktreeManager = false

    private var groups: [KiteAgentWorkspaceGroup] {
        agent.workspace.workspaceGroups
    }

    private var archivedGroups: [KiteAgentWorkspaceGroup] {
        agent.workspace.archivedWorkspaceGroups
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Text("工作区")
                    .font(.system(size: 11, weight: .semibold))

                Text("\(groups.count)")
                    .font(.system(size: 8.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.tertiary)
                    .padding(.horizontal, 5)
                    .frame(height: 17)
                    .background(Color.primary.opacity(0.055), in: Capsule())

                Spacer(minLength: 0)

                Menu {
                    Button {
                        openNewProject()
                    } label: {
                        Label("打开新项目…", systemImage: "folder.badge.plus")
                    }

                    Button {
                        showsWorktreeManager = true
                    } label: {
                        Label("管理路径与 Worktree…", systemImage: "square.stack.3d.up")
                    }

                    Divider()

                    Toggle(isOn: $showsArchivedWorkspaces) {
                        Label("显示已归档工作区", systemImage: "archivebox")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 23, height: 23)
                        .contentShape(Rectangle())
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .foregroundStyle(.secondary)
                .help("工作区操作")
                .accessibilityLabel("工作区操作")
            }
            .padding(.horizontal, 10)
            .frame(height: 38)
            .background(Color(nsColor: .windowBackgroundColor).opacity(0.34))
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(Color.primary.opacity(0.075))
                    .frame(height: 0.5)
            }

            ScrollView {
                LazyVStack(spacing: 3) {
                    if groups.isEmpty {
                        Button {
                            openNewProject()
                        } label: {
                            VStack(spacing: 6) {
                                Image(systemName: "folder.badge.plus")
                                    .font(.system(size: 17, weight: .light))
                                    .foregroundStyle(.tertiary)
                                Text("暂无工作区")
                                    .font(.system(size: 10.5, weight: .medium))
                                    .foregroundStyle(.secondary)
                                Text("打开一个项目目录")
                                    .font(.system(size: 8.5))
                                    .foregroundStyle(.tertiary)
                            }
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 18)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    } else {
                        ForEach(groups) { group in
                            workspaceRow(group)
                        }
                    }

                    if showsArchivedWorkspaces, !archivedGroups.isEmpty {
                        HStack(spacing: 5) {
                            Image(systemName: "archivebox")
                                .font(.system(size: 8.5, weight: .semibold))
                            Text("已归档")
                                .font(.system(size: 8.5, weight: .semibold))
                            Spacer(minLength: 0)
                        }
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 7)
                        .padding(.top, 8)
                        .padding(.bottom, 2)

                        ForEach(archivedGroups) { group in
                            workspaceRow(group, isArchived: true)
                        }
                    }
                }
                .padding(.horizontal, 6)
                .padding(.vertical, 6)
            }

            Divider()

            HStack(spacing: 5) {
                Image(systemName: "square.stack.3d.up")
                    .font(.system(size: 8.5, weight: .medium))
                Text(footerText)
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
        .accessibilityLabel("Agent 工作区")
        .sheet(isPresented: $showsWorktreeManager) {
            KiteAgentWorktreeManagerView(agent: agent) {
                showsWorktreeManager = false
            }
        }
    }

    private func workspaceRow(
        _ group: KiteAgentWorkspaceGroup,
        isArchived: Bool = false
    ) -> some View {
        let isActive = !isArchived && group.folderPath == agent.workspace.selectedFolderPath
        let isAvailable = FileManager.default.fileExists(atPath: group.folderPath)
        return Button {
            if isArchived {
                agent.unarchiveWorkspace(group.folderPath)
            } else {
                agent.selectWorkspace(group.folderPath)
            }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: isArchived
                    ? "archivebox.fill"
                    : (!isAvailable
                        ? "folder.badge.questionmark"
                        : (isActive ? "folder.fill" : "folder")))
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(
                        !isAvailable
                            ? Color.orange
                            : (isActive ? Color.accentColor : Color.secondary)
                    )
                    .frame(width: 17)

                VStack(alignment: .leading, spacing: 2) {
                    Text(group.folderName)
                        .font(.system(size: 10.5, weight: isActive ? .semibold : .medium))
                        .foregroundStyle(isActive ? Color.primary : Color.primary.opacity(0.88))
                        .lineLimit(1)
                        .truncationMode(.middle)

                    Text(group.displayPath)
                        .font(.system(size: 8.5))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }

                Spacer(minLength: 3)

                if !isAvailable {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 8, weight: .semibold))
                        .foregroundStyle(.orange)
                        .help("目录不可用")
                }

                Text("\(group.sessions.count)")
                    .font(.system(size: 8, weight: .semibold, design: .rounded))
                    .foregroundStyle(.tertiary)
                    .padding(.horizontal, 4)
                    .frame(height: 16)
                    .background(Color.primary.opacity(0.055), in: Capsule())
            }
            .padding(.horizontal, 7)
            .frame(height: 46)
            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .background(
                isActive ? Color.accentColor.opacity(0.12) : Color.clear,
                in: RoundedRectangle(cornerRadius: 7, style: .continuous)
            )
        }
        .buttonStyle(.plain)
        .disabled(
            (!isAvailable && !isArchived)
                || (agent.phase.isRunning && (isArchived || !isActive))
        )
        .opacity(isArchived ? 0.68 : (isAvailable ? 1 : 0.58))
        .help(isAvailable ? group.displayPath : "目录不可用：\(group.displayPath)")
        .contextMenu {
            if isArchived {
                Button {
                    agent.unarchiveWorkspace(group.folderPath)
                } label: {
                    Label("恢复工作区", systemImage: "arrow.uturn.backward")
                }
            } else {
                Button {
                    agent.archiveWorkspace(group.folderPath)
                } label: {
                    Label("归档工作区", systemImage: "archivebox")
                }
                .disabled(agent.phase.isRunning && isActive)
            }

            Divider()

            Button {
                openNewProject()
            } label: {
                Label("打开新项目…", systemImage: "folder.badge.plus")
            }

            Button {
                NSWorkspace.shared.activateFileViewerSelecting([
                    URL(fileURLWithPath: group.folderPath)
                ])
            } label: {
                Label("在 Finder 中显示", systemImage: "folder")
            }
            .disabled(!isAvailable)
        }
        .accessibilityLabel("工作区 \(group.folderName)")
        .accessibilityValue(
            "\(group.sessions.count) 个会话，\(group.displayPath)\(isAvailable ? "" : "，目录不可用")\(isArchived ? "，已归档" : "")"
        )
        .accessibilityIdentifier("agent-workspace-\(group.folderPath)")
    }

    private var footerText: String {
        var parts: [String] = []
        if showsArchivedWorkspaces, !archivedGroups.isEmpty {
            parts.append("\(groups.count) 个活跃")
            parts.append("\(archivedGroups.count) 个已归档")
        } else {
            parts.append("\(groups.count) 个工作区")
        }
        if let worktreeCount = agent.worktreeSnapshot?.worktrees.count {
            parts.append("\(worktreeCount) 个 worktree")
        }
        if let newCount = agent.worktreeSnapshot?.newWorktreeCount, newCount > 0 {
            parts.append("\(newCount) 个新增")
        }
        return parts.joined(separator: " · ")
    }

    private func openNewProject() {
        let panel = NSOpenPanel()
        panel.title = "打开新项目"
        panel.message = "选择目录作为新的 Agent 工作区"
        panel.prompt = "打开工作区"
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = true
        panel.resolvesAliases = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        agent.selectWorkspace(url.path)
    }
}

struct KiteAgentWorktreeManagerView: View {
    @ObservedObject var agent: KiteAgentPanelModel
    let dismissManager: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "square.stack.3d.up.fill")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                VStack(alignment: .leading, spacing: 1) {
                    Text("路径与 Worktree")
                        .font(.system(size: 14, weight: .semibold))
                    Text("比较当前打开路径与 Agent 运行时创建的工作树")
                        .font(.system(size: 9.5))
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 10)
                if agent.isRefreshingWorktrees {
                    ProgressView()
                        .controlSize(.small)
                }
                Button {
                    agent.refreshWorktrees()
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 10.5, weight: .semibold))
                        .frame(width: 26, height: 26)
                }
                .buttonStyle(.plain)
                .help("重新扫描 Worktree")
                Button(action: dismissManager) {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .semibold))
                        .frame(width: 26, height: 26)
                }
                .buttonStyle(.plain)
                .help("关闭")
            }
            .padding(.horizontal, 16)
            .frame(height: 54)
            .background(.bar)

            Divider()

            if let snapshot = agent.worktreeSnapshot {
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        currentPathCard(snapshot)
                        summaryCards(snapshot)
                        worktreeList(snapshot)
                    }
                    .padding(16)
                }
            } else if let error = agent.worktreeSnapshotError {
                VStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 22))
                        .foregroundStyle(.orange)
                    Text("无法读取 Worktree")
                        .font(.system(size: 12, weight: .semibold))
                    Text(error)
                        .font(.system(size: 9.5))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(24)
            } else {
                ProgressView("正在读取当前路径…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 720, minHeight: 560)
        .background(Color(nsColor: .windowBackgroundColor))
        .onAppear { agent.refreshWorktrees() }
        .accessibilityLabel("路径与 Worktree 管理")
    }

    private func currentPathCard(_ snapshot: KiteAgentWorktreeSnapshot) -> some View {
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("当前打开路径")
                    .font(.system(size: 10, weight: .semibold))
                Spacer(minLength: 8)
                badge(snapshot.dirty ? "有未提交修改" : "工作区干净", color: snapshot.dirty ? .orange : .green)
            }
            Text(snapshot.openedPath)
                .font(.system(size: 10.5, design: .monospaced))
                .textSelection(.enabled)
                .lineLimit(2)
            HStack(spacing: 8) {
                if let branch = snapshot.headBranch, !branch.isEmpty {
                    badge(branch, icon: "arrow.triangle.branch", color: .accentColor)
                }
                if let hash = snapshot.headShortHash {
                    badge(hash, icon: "number", color: .secondary)
                }
                Text("所属 Worktree：\(URL(fileURLWithPath: snapshot.currentWorktreePath).lastPathComponent)")
                    .font(.system(size: 8.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }
        }
        .padding(12)
        .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 11, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.6)
        }
    }

    private func summaryCards(_ snapshot: KiteAgentWorktreeSnapshot) -> some View {
        HStack(spacing: 8) {
            metricCard(
                title: "仓库根目录",
                value: URL(fileURLWithPath: snapshot.repositoryRoot).lastPathComponent,
                detail: KiteAgentWorkspacePath.display(snapshot.repositoryRoot),
                color: .accentColor
            )
            metricCard(
                title: "Linked Worktrees",
                value: "\(snapshot.worktrees.count)",
                detail: "当前目录与所有关联工作树",
                color: .blue
            )
            metricCard(
                title: "运行期间新增",
                value: "\(snapshot.newWorktreeCount)",
                detail: snapshot.newWorktreeCount > 0 ? "需要检查并决定是否保留" : "本轮未检测到新工作树",
                color: snapshot.newWorktreeCount > 0 ? .orange : .secondary
            )
        }
    }

    private func worktreeList(_ snapshot: KiteAgentWorktreeSnapshot) -> some View {
        let orderedWorktrees = snapshot.worktrees.sorted { lhs, rhs in
            let lhsRank = lhs.path == snapshot.currentWorktreePath ? 0 : (lhs.isNewDuringRun ? 1 : 2)
            let rhsRank = rhs.path == snapshot.currentWorktreePath ? 0 : (rhs.isNewDuringRun ? 1 : 2)
            if lhsRank != rhsRank { return lhsRank < rhsRank }
            return lhs.displayName.localizedStandardCompare(rhs.displayName) == .orderedAscending
        }
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Worktree 列表")
                    .font(.system(size: 11, weight: .semibold))
                Spacer()
                Text("按路径打开为 Agent 工作区")
                    .font(.system(size: 8.5))
                    .foregroundStyle(.tertiary)
            }

            ForEach(orderedWorktrees) { worktree in
                worktreeRow(worktree, currentPath: snapshot.currentWorktreePath)
            }
        }
    }

    private func worktreeRow(
        _ worktree: KiteAgentWorktreeEntry,
        currentPath: String
    ) -> some View {
        let isCurrent = worktree.path == currentPath
        return HStack(alignment: .top, spacing: 9) {
            Image(systemName: isCurrent ? "square.stack.3d.up.fill" : "arrow.triangle.branch")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(isCurrent ? Color.accentColor : Color.secondary)
                .frame(width: 18, height: 20)

            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 5) {
                    Text(worktree.displayName)
                        .font(.system(size: 11, weight: .semibold))
                        .lineLimit(1)
                    if isCurrent { badge("当前", color: .accentColor) }
                    if worktree.isNewDuringRun {
                        badge("运行期间新增", icon: "sparkles", color: .orange)
                    }
                    if worktree.isDetached { badge("Detached", color: .purple) }
                    if worktree.isBare { badge("Bare", color: .secondary) }
                }
                Text(worktree.path)
                    .font(.system(size: 9, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .lineLimit(1)
                HStack(spacing: 8) {
                    Text(worktree.branch ?? "分离 HEAD")
                    if let hash = worktree.shortHeadHash { Text(hash) }
                }
                .font(.system(size: 8.5, design: .monospaced))
                .foregroundStyle(.tertiary)
            }

            Spacer(minLength: 8)

            if !isCurrent {
                Button("打开") {
                    agent.selectWorkspace(worktree.path)
                    dismissManager()
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
            Button {
                NSWorkspace.shared.activateFileViewerSelecting([
                    URL(fileURLWithPath: worktree.path)
                ])
            } label: {
                Image(systemName: "folder")
            }
            .buttonStyle(.plain)
            .help("在 Finder 中显示")
            Button {
                KitePlatform.copyText(worktree.path)
            } label: {
                Image(systemName: "doc.on.doc")
            }
            .buttonStyle(.plain)
            .help("复制路径")
        }
        .padding(9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            isCurrent ? Color.accentColor.opacity(0.08) : Color.primary.opacity(0.025),
            in: RoundedRectangle(cornerRadius: 9, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(
                    worktree.isNewDuringRun ? Color.orange.opacity(0.3) : Color.primary.opacity(0.06),
                    lineWidth: 0.6
                )
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Worktree \(worktree.displayName)")
        .accessibilityValue("\(worktree.branch ?? "分离 HEAD")，\(worktree.path)")
        .accessibilityIdentifier("agent-worktree-\(worktree.path)")
    }

    private func metricCard(
        title: String,
        value: String,
        detail: String,
        color: Color
    ) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
                .font(.system(size: 8, weight: .semibold))
                .foregroundStyle(.tertiary)
                .textCase(.uppercase)
            Text(value)
                .font(.system(size: 15, weight: .semibold, design: .rounded))
                .foregroundStyle(color)
                .lineLimit(1)
            Text(detail)
                .font(.system(size: 8))
                .foregroundStyle(.secondary)
                .lineLimit(2)
        }
        .padding(9)
        .frame(maxWidth: .infinity, minHeight: 68, alignment: .leading)
        .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
    }

    private func badge(
        _ text: String,
        icon: String? = nil,
        color: Color
    ) -> some View {
        HStack(spacing: 3) {
            if let icon {
                Image(systemName: icon)
                    .font(.system(size: 7.5, weight: .semibold))
            }
            Text(text)
                .lineLimit(1)
        }
        .font(.system(size: 8, weight: .semibold))
        .foregroundStyle(color)
        .padding(.horizontal, 5)
        .frame(height: 17)
        .background(color.opacity(0.10), in: Capsule())
    }
}

struct KiteAgentSessionRail: View {
    @ObservedObject var agent: KiteAgentPanelModel

    private var sessions: [KiteAgentWorkspaceSession] {
        agent.filteredSessions
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                VStack(alignment: .leading, spacing: 1) {
                    Text("会话")
                        .font(.system(size: 11, weight: .semibold))
                    Text(agent.workspace.folderName)
                        .font(.system(size: 8.5, weight: .medium))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                }

                Text("\(sessions.count)")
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
                .help("在当前工作区新建会话")
                .accessibilityLabel("新建 Agent 会话")
                .accessibilityIdentifier("agent-new-session-window")
                .disabled(agent.phase.isRunning)
            }
            .padding(.horizontal, 10)
            .frame(height: 38)
            .background(Color(nsColor: .windowBackgroundColor).opacity(0.26))
            .overlay(alignment: .bottom) {
                Rectangle()
                    .fill(Color.primary.opacity(0.075))
                    .frame(height: 0.5)
            }

            if sessions.isEmpty {
                Button {
                    _ = agent.createSession()
                } label: {
                    VStack(spacing: 6) {
                        Image(systemName: "bubble.left.and.bubble.right")
                            .font(.system(size: 18, weight: .light))
                            .foregroundStyle(.tertiary)
                        Text("当前工作区暂无会话")
                            .font(.system(size: 10.5, weight: .medium))
                            .foregroundStyle(.secondary)
                        Text("点击新建第一个会话")
                            .font(.system(size: 8.5))
                            .foregroundStyle(.tertiary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(agent.phase.isRunning)
            } else {
                ScrollView {
                    LazyVStack(spacing: 3) {
                        ForEach(sessions) { session in
                            sessionRow(session)
                        }
                    }
                    .padding(.horizontal, 6)
                    .padding(.vertical, 6)
                }
            }

            Divider()

            HStack(spacing: 5) {
                Image(systemName: "sparkles")
                    .font(.system(size: 8.5, weight: .medium))
                Text("当前工作区 \(sessions.count) 个会话")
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
            KiteNavigationSurface(layer: .base)
        }
        .overlay(alignment: .trailing) {
            Rectangle()
                .fill(Color.primary.opacity(0.10))
                .frame(width: 0.5)
        }
        .accessibilityLabel("Agent 会话")
    }

    private func sessionRow(_ session: KiteAgentWorkspaceSession) -> some View {
        let isSelected = session.id == agent.activeSession?.id
        return Button {
            agent.selectSession(session.id)
        } label: {
            HStack(alignment: .top, spacing: 7) {
                Image(systemName: isSelected ? "bubble.left.fill" : "bubble.left")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(isSelected ? Color.accentColor : Color.secondary)
                    .frame(width: 14)
                    .padding(.top, 2)

                VStack(alignment: .leading, spacing: 2) {
                    Text(session.displayTitle)
                        .font(.system(size: 10.5, weight: isSelected ? .semibold : .medium))
                        .foregroundStyle(isSelected ? Color.primary : Color.primary.opacity(0.88))
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    HStack(spacing: 4) {
                        Text(relativeTime(session.updatedAt))
                        Text("·")
                        Text("\(session.messages.count) 条")
                    }
                    .font(.system(size: 8.5))
                    .foregroundStyle(.tertiary)
                }

                Spacer(minLength: 2)
            }
            .padding(.horizontal, 7)
            .padding(.vertical, 5)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .background(
                isSelected ? Color.accentColor.opacity(0.14) : Color.clear,
                in: RoundedRectangle(cornerRadius: 7, style: .continuous)
            )
        }
        .buttonStyle(.plain)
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
