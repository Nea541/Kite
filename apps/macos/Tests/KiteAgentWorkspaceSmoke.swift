import Foundation

@main
@MainActor
struct KiteAgentWorkspaceSmoke {
    static func main() {
        let older = Date(timeIntervalSince1970: 100)
        let newer = Date(timeIntervalSince1970: 200)
        let folderA = "/tmp/kite-agent-a"
        let folderB = "/tmp/kite-agent-b"

        precondition(
            KiteAgentHarnessKind.allCases == [.claudeCode, .codex, .generic],
            "harness menu order should match the product picker"
        )
        precondition(KiteAgentHarnessKind.codex.supportsFastMode)
        precondition(!KiteAgentHarnessKind.claudeCode.supportsFastMode)
        precondition(
            KiteAgentHarnessKind.codex.accessOptions.map(\.title)
                == ["只读", "写入确认", "完全访问"]
        )
        precondition(
            KiteAgentHarnessKind.claudeCode.accessOptions.map(\.title)
                == ["只读", "逐次确认", "完全访问"]
        )
        precondition(
            KiteAgentModelChoice(
                profileID: "codex-acp",
                modelID: "deepseek-flash",
                title: "deepseek-flash",
                detail: "My Codex-dp",
                harness: .codex
            ).menuTitle == "Codex · deepseek-flash"
        )
        precondition(
            KiteAgentModelChoice(
                profileID: "codex-acp",
                modelID: "deepseek-flash",
                title: "deepseek-flash",
                detail: "My Codex-dp",
                harness: .codex
            ).detailLabel == "My Codex-dp"
        )
        precondition(
            KiteAgentModelChoice(
                profileID: "claude-code-acp",
                modelID: nil,
                title: "Claude Code",
                harness: .claudeCode
            ).menuTitle == "Claude Code"
        )

        let sessionAOld = KiteAgentWorkspaceSession(
            id: "a-old",
            folderPath: folderA,
            title: "旧会话",
            profileID: "profile-a",
            modelID: "profile-a",
            updatedAt: older
        )
        let sessionANew = KiteAgentWorkspaceSession(
            id: "a-new",
            folderPath: folderA,
            title: "最新会话",
            profileID: "profile-a",
            modelID: "profile-a",
            updatedAt: newer
        )
        let sessionB = KiteAgentWorkspaceSession(
            id: "b-only",
            folderPath: folderB,
            title: "其他目录",
            profileID: "profile-b",
            modelID: "profile-b"
        )

        let store = KiteAgentWorkspaceStore(
            sessions: [sessionAOld, sessionB, sessionANew],
            selectedFolderPath: folderA
        )
        precondition(store.activeSessionID == "a-new", "most recent folder session was not restored")
        precondition(store.filteredSessions.map(\.id) == ["a-new", "a-old"], "session rail was not folder scoped")
        precondition(
            store.workspaceGroups.map(\.folderPath) == [folderA, folderB],
            "workspace groups did not place the active workspace first"
        )
        precondition(store.workspaceGroups.first?.sessions.map(\.id) == ["a-new", "a-old"])

        let activeEmptyFolder = "/tmp/kite-agent-empty"
        let emptyWorkspaceStore = KiteAgentWorkspaceStore(
            sessions: [sessionB],
            selectedFolderPath: activeEmptyFolder
        )
        precondition(
            emptyWorkspaceStore.workspaceGroups.map(\.folderPath) == [activeEmptyFolder, folderB],
            "the active empty workspace was omitted from the workspace groups"
        )
        precondition(emptyWorkspaceStore.workspaceGroups.first?.sessions.isEmpty == true)
        emptyWorkspaceStore.selectFolder(folderB)
        precondition(
            emptyWorkspaceStore.workspaceGroups.contains { $0.folderPath == activeEmptyFolder },
            "visited empty workspaces were not retained during the window session"
        )
        precondition(
            emptyWorkspaceStore.workspaceGroups.prefix(2).map(\.folderPath)
                == [folderB, activeEmptyFolder],
            "recent workspaces were not ordered deterministically"
        )

        let archiveURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-agent-workspaces-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: archiveURL) }
        let archiveStore = KiteAgentWorkspaceStore(
            sessions: [sessionAOld, sessionB, sessionANew],
            selectedFolderPath: folderA,
            archiveFileURL: archiveURL
        )
        archiveStore.archiveWorkspace(folderB)
        precondition(
            !archiveStore.workspaceGroups.contains { $0.folderPath == folderB },
            "archived workspace remained in the active workspace list"
        )
        precondition(
            archiveStore.archivedWorkspaceGroups.map(\.folderPath) == [folderB],
            "archived workspace was not exposed through the archive list"
        )

        let reloadedArchiveStore = KiteAgentWorkspaceStore(
            sessions: [sessionAOld, sessionB, sessionANew],
            selectedFolderPath: folderA,
            archiveFileURL: archiveURL
        )
        precondition(
            reloadedArchiveStore.archivedWorkspacePaths == [folderB],
            "workspace archive state was not persisted"
        )
        reloadedArchiveStore.unarchiveWorkspace(folderB)
        precondition(
            reloadedArchiveStore.workspaceGroups.contains { $0.folderPath == folderB },
            "unarchived workspace did not return to the active workspace list"
        )
        reloadedArchiveStore.clearSelection()
        precondition(reloadedArchiveStore.selectedFolderPath.isEmpty)

        let queuedOne = KiteAgentQueuedPrompt(
            id: "queued-1",
            text: "第一条排队消息",
            thinkingEnabled: true,
            searchEnabled: false,
            interactionMode: .fast,
            attachments: []
        )
        let queuedTwo = KiteAgentQueuedPrompt(
            id: "queued-2",
            text: "第二条排队消息",
            thinkingEnabled: false,
            searchEnabled: true,
            interactionMode: .plan,
            attachments: []
        )
        var promptQueue = KiteAgentPromptQueue()
        promptQueue.enqueue(queuedOne)
        promptQueue.enqueue(queuedTwo)
        precondition(promptQueue.count == 2)
        precondition(promptQueue.first?.interactionMode == .fast)
        promptQueue.prioritize("queued-2")
        precondition(promptQueue.first?.id == "queued-2")
        precondition(promptQueue.first?.interactionMode == .plan)
        precondition(promptQueue.remove("queued-2")?.id == "queued-2")
        precondition(promptQueue.first?.id == "queued-1")
        precondition(promptQueue.takeFirst()?.id == "queued-1")
        precondition(promptQueue.isEmpty)
        promptQueue.prepend(queuedOne)
        promptQueue.removeAll()
        precondition(promptQueue.isEmpty)

        let mainWorktree = KiteAgentWorktreeEntry(
            path: folderA,
            branch: "main",
            headHash: "1234567890",
            isCurrent: true,
            isBare: false,
            isDetached: false,
            isNewDuringRun: false
        )
        let agentWorktree = KiteAgentWorktreeEntry(
            path: "/tmp/kite-agent-worktree",
            branch: "agent/task",
            headHash: "abcdef1234",
            isCurrent: false,
            isBare: false,
            isDetached: false,
            isNewDuringRun: true
        )
        let worktreeSnapshot = KiteAgentWorktreeSnapshot(
            openedPath: folderA + "/Sources",
            repositoryRoot: folderA,
            currentWorktreePath: folderA,
            headBranch: "main",
            headShortHash: "12345678",
            dirty: false,
            worktrees: [mainWorktree, agentWorktree]
        )
        precondition(worktreeSnapshot.newWorktreeCount == 1)
        precondition(worktreeSnapshot.currentWorktree?.path == folderA)
        precondition(agentWorktree.shortHeadHash == "abcdef12")

        store.selectFolder(folderB)
        precondition(store.activeSessionID == "b-only")
        precondition(store.filteredSessions.count == 1)
        store.selectFolder(folderA)
        precondition(store.activeSessionID == "a-new", "returning to a folder did not restore its latest session")

        let scopedA = KiteAgentWorkspaceStore(
            sessions: [sessionAOld, sessionANew],
            selectedFolderPath: folderA + "/./"
        )
        let scopedB = KiteAgentWorkspaceStore(
            sessions: [sessionB],
            selectedFolderPath: folderB
        )
        scopedA.setDraft("folder A draft")
        scopedB.setDraft("folder B draft")
        precondition(scopedA.selectedFolderPath == folderA)
        precondition(scopedB.selectedFolderPath == folderB)
        precondition(scopedA.activeSessionID == "a-new")
        precondition(scopedB.activeSessionID == "b-only")
        precondition(scopedA.draft == "folder A draft", "folder A state leaked into another scope")
        precondition(scopedB.draft == "folder B draft", "folder B state leaked into another scope")

        let created = store.createSession(
            id: "a-created",
            folderPath: folderA,
            profileID: "profile-c",
            modelID: "profile-c"
        )
        precondition(created.folderPath == folderA)
        precondition(store.activeSessionID == "a-created")
        let attachmentA = KiteAgentChatAttachment(path: folderA, isDirectory: true)
        let attachmentA2 = KiteAgentChatAttachment(path: folderA + "/", isDirectory: true)
        let attachmentB = KiteAgentChatAttachment(path: folderB, isDirectory: true)
        store.setAttachments([attachmentA, attachmentA2, attachmentB])
        precondition(store.attachments.count == 2, "attachments were not deduplicated")
        store.setThinkingEnabled(true)
        store.setSearchEnabled(true)
        store.setInteractionMode(.plan)
        store.setDraft("检查当前目录")
        precondition(store.activeSession?.thinkingEnabled == true)
        precondition(store.activeSession?.searchEnabled == true)
        precondition(store.activeSession?.interactionMode == .plan)
        precondition(store.activeSession?.draft == "检查当前目录")
        precondition(store.activeRunOptions.thinkingEnabled)
        precondition(store.activeRunOptions.searchEnabled)
        precondition(store.activeRunOptions.interactionMode == .plan)
        precondition(store.activeRunOptions.modelID == "profile-c")

        let user = KiteAgentChatMessage(role: .user, text: "检查当前目录")
        let assistant = KiteAgentChatMessage(role: .assistant, text: "", status: .streaming)
        store.appendMessage(user, to: created.id)
        store.appendMessage(assistant, to: created.id)
        precondition(store.messages.count == 2)
        store.updateMessage(
            sessionID: created.id,
            messageID: assistant.id,
            text: "正在分析",
            status: .streaming
        )
        precondition(store.messages.last?.text == "正在分析")
        store.updateMessage(
            sessionID: created.id,
            messageID: assistant.id,
            status: .cancelling
        )
        store.finishMessage(
            sessionID: created.id,
            messageID: assistant.id,
            text: "正在分析",
            status: .cancelled
        )
        precondition(store.messages.last?.status == .cancelled, "cancel did not settle deterministically")
        precondition(store.canSend, "a terminal stopped turn did not restore sendability")

        store.beginEditing(messageID: user.id)
        precondition(store.editingMessageID == user.id)
        precondition(store.draft == user.text)
        precondition(store.truncateForEditedMessage(user.id))
        precondition(store.messages.isEmpty, "editing prompt did not truncate the stale response")
        store.appendMessage(user, to: created.id)
        let regenerated = KiteAgentChatMessage(role: .assistant, text: "新回答", status: .complete)
        store.appendMessage(regenerated, to: created.id)

        let regeneratePrompt = store.prepareRegeneration()
        precondition(regeneratePrompt == user.text)
        precondition(store.draft == user.text)
        precondition(store.messages.isEmpty, "regeneration did not remove the previous turn")
        store.appendMessage(user, to: created.id)
        store.appendMessage(
            KiteAgentChatMessage(role: .assistant, text: "重新生成结果", status: .complete),
            to: created.id
        )
        precondition(store.messages.last?.text == "重新生成结果")

        store.selectFolder(folderB)
        precondition(store.activeSessionID == "b-only")
        store.selectFolder(folderA, preferredSessionID: "a-old")
        precondition(store.activeSessionID == "a-old", "explicit session restoration was ignored")
        store.deleteSession("a-old")
        precondition(store.activeSessionID != "a-old")

        let restored = KiteAgentWorkspaceSession(
            id: "restored",
            folderPath: folderB,
            title: "恢复会话",
            profileID: "profile-b",
            messages: [
                KiteAgentChatMessage(role: .user, text: "hello"),
                KiteAgentChatMessage(role: .assistant, text: "world", status: .complete),
            ],
            interactionMode: .fast,
            updatedAt: Date(timeIntervalSince1970: 300)
        )
        store.replaceSessions([restored])
        store.selectFolder(folderB)
        precondition(store.messages.map(\.text) == ["hello", "world"])
        precondition(store.interactionMode == .fast)
        precondition(store.revision > 0)
        precondition(store.transcriptRevision > 0)
        precondition(KiteAgentWorkspaceMetrics.windowMinWidth == 1_180)
        precondition(KiteAgentWorkspaceMetrics.windowMinHeight == 640)
        precondition(KiteAgentWorkspaceMetrics.navigatorMinWidth == 208)
        precondition(KiteAgentWorkspaceMetrics.navigatorIdealWidth == 220)
        precondition(KiteAgentWorkspaceMetrics.navigatorMaxWidth == 248)
        precondition(KiteAgentWorkspaceMetrics.workspaceRailMaxWidth == 256)
        precondition(KiteAgentWorkspaceMetrics.sessionRailMaxWidth == 300)
        precondition(KiteAgentWorkspaceMetrics.inspectorComposerMinHeight > 0)

        print("KiteAgentWorkspaceSmoke passed")
    }
}
