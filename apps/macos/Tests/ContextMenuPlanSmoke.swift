import Foundation

@main
struct ContextMenuPlanSmoke {
    static func main() {
        let path = "/tmp/main.rs"
        let gitRepository = VcsMenuRepositoryDto(
            id: "git:/tmp",
            tool: .git,
            repositoryRoot: "/tmp",
            worktreeRoot: "/tmp",
            metadataDir: "/tmp/.git",
            commonDir: "/tmp/.git",
            displayName: "tmp",
            head: VcsHeadStateDto(kind: .branch, name: "main", oid: "abc", shortOid: "abc"),
            upstream: "origin/main",
            ahead: 0,
            behind: 0,
            changes: VcsChangeSummaryDto(
                staged: 1,
                unstaged: 1,
                untracked: 0,
                ignored: 0,
                conflicted: 0
            ),
            conflicts: [],
            operation: nil,
            svn: nil,
            stateRevision: "git-revision"
        )
        let svnRepository = VcsMenuRepositoryDto(
            id: "svn:/tmp",
            tool: .svn,
            repositoryRoot: "/tmp",
            worktreeRoot: "/tmp",
            metadataDir: nil,
            commonDir: nil,
            displayName: "tmp",
            head: VcsHeadStateDto(kind: .none, name: nil, oid: nil, shortOid: nil),
            upstream: nil,
            ahead: 0,
            behind: 0,
            changes: VcsChangeSummaryDto(
                staged: nil,
                unstaged: 1,
                untracked: 0,
                ignored: 0,
                conflicted: 0
            ),
            conflicts: [],
            operation: nil,
            svn: SvnWorkingCopyMenuStateDto(
                wcRoot: "/tmp",
                url: "https://example.test/trunk",
                revision: 1,
                switched: false,
                propertyModified: false,
                missing: 0,
                conflicted: 0,
                unversioned: 0,
                cleanupRequired: false
            ),
            stateRevision: "svn-revision"
        )
        let vcsMenu = VcsMenuSnapshotDto(
            schemaVersion: 1,
            observedAtUnixMs: 0,
            gitAvailable: true,
            svnAvailable: true,
            repositories: [gitRepository, svnRepository],
            targets: [
                VcsTargetMenuStateDto(
                    path: path,
                    links: [
                        VcsTargetLinkDto(
                            repositoryId: "git:/tmp",
                            tool: .git,
                            relativePath: "main.rs",
                            relation: .tracked,
                            staged: true,
                            unstaged: true,
                            conflicted: false,
                            switched: false,
                            propertyModified: false,
                            missing: false
                        ),
                        VcsTargetLinkDto(
                            repositoryId: "svn:/tmp",
                            tool: .svn,
                            relativePath: "main.rs",
                            relation: .svnVersioned,
                            staged: nil,
                            unstaged: true,
                            conflicted: false,
                            switched: false,
                            propertyModified: false,
                            missing: false
                        ),
                    ]
                )
            ],
            stateRevision: "snapshot-revision"
        )
        let request = ContextMenuRequestDto(
            surface: "browser.list",
            platform: "macos",
            primaryPath: "/tmp/main.rs",
            targets: [
                ContextMenuTargetDto(
                    path: "/tmp/main.rs",
                    displayName: "main.rs",
                    kind: "file",
                    exists: true,
                    readable: true
                )
            ],
            workingDirectory: "/tmp",
            containerPath: "/tmp",
            containerIsPrimaryTarget: false,
            loading: false,
            canPaste: true,
            canCreate: true,
            supportsTransferOps: true,
            supportsCut: true,
            supportsRename: true,
            supportsDelete: true,
            supportsFavorite: true,
            isFavorite: false,
            gitAvailable: true,
            svnAvailable: true,
            agentAvailable: true,
            quickLookAvailable: true,
            revealAvailable: true,
            shareAvailable: true,
            propertiesAvailable: true,
            textEditorAvailable: true,
            mindmapAvailable: false,
            mindmapImportAvailable: false,
            isShellNamespace: false,
            nativePlaneAvailable: true,
            openWith: OpenWithCatalogDto(
                status: .loading,
                applications: []
            ),
            tools: ToolCatalogDto(
                status: "unavailable",
                tools: []
            ),
            toolPolicy: ToolPolicyDto(
                pinnedToolIds: [],
                hiddenToolIds: [],
                userOrder: [],
                recentToolIds: []
            ),
            vcsMenu: vcsMenu,
            compact: true,
            hideUnavailable: true,
            confirmHighRisk: true
        )

        let plan = composeContextMenu(request: request)
        precondition(plan.schemaVersion == 1)
        precondition(plan.title == "main.rs")
        precondition(plan.groups.last?.id == "G99")
        precondition(plan.submenus.contains { $0.id == "file-actions" })
        precondition(plan.submenus.contains { $0.id == "git" })
        precondition(plan.submenus.contains { $0.id == "svn" })
        precondition(plan.submenus.contains { $0.id == "open-with" })

        let native = plan.groups.last?.entries.last?.action
        precondition(native?.actionId == "system.native-menu")
        precondition(native?.enabled == true)
        precondition(native?.targetKinds == ["file"])

        let gitActions = plan.submenus.first { $0.id == "git" }?
            .groups.flatMap(\.entries)
            .compactMap(\.action) ?? []
        precondition(gitActions.contains { $0.actionId == "git.commit" })
        precondition(gitActions.contains { $0.actionId == "git.log" })

        // Context-menu views start with an empty VCS snapshot and recompute
        // the plan after the lazy discovery result arrives.
        var pendingRequest = request
        pendingRequest.gitAvailable = false
        pendingRequest.svnAvailable = false
        pendingRequest.vcsMenu = VcsMenuSnapshotDto(
            schemaVersion: 1,
            observedAtUnixMs: 0,
            gitAvailable: false,
            svnAvailable: false,
            repositories: [],
            targets: [],
            stateRevision: ""
        )
        let pendingPlan = composeContextMenu(request: pendingRequest)
        let pendingActions = pendingPlan.submenus
            .flatMap(\.groups)
            .flatMap(\.entries)
            .compactMap(\.action)
        precondition(!pendingActions.contains { $0.actionId.hasPrefix("git.") })
        precondition(!pendingActions.contains { $0.actionId.hasPrefix("svn.") })

        var refreshedRequest = pendingRequest
        refreshedRequest.gitAvailable = true
        refreshedRequest.svnAvailable = true
        refreshedRequest.vcsMenu = vcsMenu
        let refreshedPlan = composeContextMenu(request: refreshedRequest)
        let refreshedActions = refreshedPlan.submenus
            .flatMap(\.groups)
            .flatMap(\.entries)
            .compactMap(\.action)
        precondition(refreshedActions.contains { $0.actionId == "git.commit" })
        precondition(refreshedActions.contains { $0.actionId == "svn.commit" })

        testSurfaceMatrix(base: request)
        testNativeOverflowIsCompleteAndLast(base: request)

        print("ContextMenuPlanSmoke passed")
    }

    private static func testSurfaceMatrix(base: ContextMenuRequestDto) {
        var file = base
        file.surface = "browser.list"
        file.targets = [target(path: "/tmp/main.rs", name: "main.rs", kind: "file")]
        file.primaryPath = "/tmp/main.rs"
        file.canCreate = true
        file.textEditorAvailable = true
        file.mindmapAvailable = false
        file.mindmapImportAvailable = false
        let filePlan = composeContextMenu(request: file)
        assertInvariants(filePlan, label: "file")
        let fileTopLevel = topLevelActions(filePlan)
        precondition(fileTopLevel.contains { $0.actionId == "open.default" })
        precondition(fileTopLevel.contains { $0.actionId == "open.quick-look" })
        let fileIDs = Set(allActions(filePlan).map(\.actionId))
        precondition(fileIDs.contains("clipboard.copy"))
        precondition(fileIDs.contains("clipboard.cut"))
        precondition(fileIDs.contains("clipboard.copy-path"))
        precondition(fileIDs.contains("file.rename"))
        precondition(fileIDs.contains("file.move-to-trash"))
        precondition(allActions(filePlan).contains { $0.actionId == "system.properties" })

        var folder = file
        folder.primaryPath = "/tmp/folder"
        folder.targets = [target(path: "/tmp/folder", name: "folder", kind: "directory")]
        folder.containerPath = "/tmp/folder"
        folder.propertiesAvailable = true
        let folderPlan = composeContextMenu(request: folder)
        assertInvariants(folderPlan, label: "folder")
        precondition(topLevelActions(folderPlan).contains { $0.actionId == "open.default" })
        precondition(allActions(folderPlan).contains { $0.actionId == "system.native-menu" })

        var multi = file
        multi.primaryPath = "/tmp/one.rs"
        multi.targets = [
            target(path: "/tmp/one.rs", name: "one.rs", kind: "file"),
            target(path: "/tmp/two.rs", name: "two.rs", kind: "file"),
        ]
        multi.openWith = OpenWithCatalogDto(status: .unavailable, applications: [])
        let multiPlan = composeContextMenu(request: multi)
        assertInvariants(multiPlan, label: "multi-selection")
        precondition(allActions(multiPlan).contains { $0.actionId == "clipboard.copy" })
        precondition(allActions(multiPlan).contains { $0.actionId == "file.move-to-trash" })
        precondition(!topLevelActions(multiPlan).contains { $0.actionId == "open.default" })

        var search = file
        search.surface = "search.results"
        let searchPlan = composeContextMenu(request: search)
        assertInvariants(searchPlan, label: "search-result")
        let searchIDs = Set(allActions(searchPlan).map(\.actionId))
        precondition(searchIDs.contains("open.default"))
        precondition(searchIDs.contains("system.reveal"))
        precondition(searchIDs.contains("system.native-menu"))
        precondition(!searchIDs.contains("clipboard.paste"))

        var sidebarLocation = folder
        sidebarLocation.surface = "sidebar.locations"
        sidebarLocation.primaryPath = "/Users/wyz/repo/kite"
        sidebarLocation.targets = [
            target(path: "/Users/wyz/repo/kite", name: "kite", kind: "directory")
        ]
        sidebarLocation.isFavorite = false
        let locationPlan = composeContextMenu(request: sidebarLocation)
        assertInvariants(locationPlan, label: "sidebar-location")
        let locationIDs = Set(allActions(locationPlan).map(\.actionId))
        precondition(locationIDs.contains("open.default"))
        precondition(locationIDs.contains("favorite.add") || locationIDs.contains("favorite.remove"))
        precondition(locationIDs.contains("system.native-menu"))

        var sidebarFavorite = sidebarLocation
        sidebarFavorite.surface = "sidebar.favorites"
        sidebarFavorite.isFavorite = true
        let favoritePlan = composeContextMenu(request: sidebarFavorite)
        assertInvariants(favoritePlan, label: "sidebar-favorite")
        let favoriteIDs = Set(allActions(favoritePlan).map(\.actionId))
        precondition(favoriteIDs.contains("open.default"))
        precondition(favoriteIDs.contains("favorite.remove"))
        precondition(favoriteIDs.contains("clipboard.copy-path"))

        var disk = sidebarLocation
        disk.surface = "sidebar.volumes"
        disk.primaryPath = "/Volumes/Kite"
        disk.targets = [target(path: "/Volumes/Kite", name: "Kite", kind: "directory")]
        disk.canCreate = false
        disk.canPaste = false
        disk.supportsTransferOps = false
        disk.supportsCut = false
        disk.supportsRename = false
        disk.supportsDelete = false
        let diskPlan = composeContextMenu(request: disk)
        assertInvariants(diskPlan, label: "disk")
        let diskIDs = Set(allActions(diskPlan).map(\.actionId))
        precondition(diskIDs.contains("open.default"))
        precondition(diskIDs.contains("system.properties"))
        precondition(!diskIDs.contains("clipboard.paste"))

        var background = folder
        background.surface = "background"
        background.primaryPath = nil
        background.targets = []
        background.containerPath = "/Users/wyz/repo/kite"
        background.containerIsPrimaryTarget = true
        let backgroundPlan = composeContextMenu(request: background)
        assertInvariants(backgroundPlan, label: "folder-background")
        let backgroundIDs = Set(allActions(backgroundPlan).map(\.actionId))
        precondition(backgroundIDs.contains("file.new-folder"))
        precondition(backgroundIDs.contains("file.new-file"))
        precondition(backgroundIDs.contains("clipboard.paste"))
        precondition(backgroundIDs.contains("system.native-menu"))
        precondition(!backgroundIDs.contains("open.default"))

        var agentDirectory = folder
        agentDirectory.surface = "browser.list"
        agentDirectory.agentAvailable = true
        agentDirectory.primaryPath = "/Users/wyz/repo/kite/design-system"
        agentDirectory.targets = [
            target(
                path: "/Users/wyz/repo/kite/design-system",
                name: "design-system",
                kind: "directory"
            )
        ]
        agentDirectory.containerPath = "/Users/wyz/repo/kite/design-system"
        let agentPlan = composeContextMenu(request: agentDirectory)
        assertInvariants(agentPlan, label: "agent-directory")
        let agentIDs = Set(allActions(agentPlan).map(\.actionId))
        precondition(agentIDs.contains("agent.ask"))
        precondition(agentIDs.contains("agent.summarize-folder"))
        precondition(agentIDs.contains("system.native-menu"))
        precondition(agentIDs.contains("open.default"))
        precondition(!agentIDs.contains("agent.explain-file"))

        var preview = file
        preview.surface = "preview"
        let previewPlan = composeContextMenu(request: preview)
        assertInvariants(previewPlan, label: "preview")
        let previewIDs = Set(allActions(previewPlan).map(\.actionId))
        precondition(previewIDs.contains("open.default"))
        precondition(previewIDs.contains("system.properties"))
        precondition(previewIDs.contains("system.native-menu"))

        var device = file
        device.surface = "device.namespace"
        device.primaryPath = "/device/item"
        device.targets = [target(path: "/device/item", name: "item", kind: "device-item")]
        device.propertiesAvailable = true
        let devicePlan = composeContextMenu(request: device)
        assertInvariants(devicePlan, label: "device-item")
        let deviceIDs = Set(allActions(devicePlan).map(\.actionId))
        precondition(deviceIDs.contains("system.native-menu"))
        precondition(deviceIDs.contains("system.properties") || deviceIDs.contains("clipboard.copy-path"))
    }

    private static func testNativeOverflowIsCompleteAndLast(base: ContextMenuRequestDto) {
        let plan = composeContextMenu(request: base)
        precondition(plan.groups.last?.id == "G99", "native overflow must be the final root group")
        let finalAction = plan.groups.last?.entries.last?.action
        precondition(finalAction?.actionId == "system.native-menu")
        precondition(finalAction?.enabled == true)
        precondition(plan.groups.allSatisfy { !$0.entries.isEmpty })
        for submenu in plan.submenus {
            precondition(!submenu.groups.flatMap(\.entries).isEmpty,
                         "submenu \(submenu.id) must not be a placeholder")
        }
        let labels = allActions(plan).map(\.label)
        precondition(!labels.contains { label in
            ["以下条目", "由 macOS", "冻结目标", "TargetSet", "实现细节"].contains {
                label.localizedCaseInsensitiveContains($0)
            }
        })
    }

    private static func assertInvariants(_ plan: ContextMenuPlanDto, label: String) {
        let submenuIDs = Set(plan.submenus.map(\.id))
        for group in plan.groups {
            precondition(!group.entries.isEmpty, "\(label): empty root group \(group.id)")
            for entry in group.entries {
                if let submenuID = entry.submenuId {
                    precondition(submenuIDs.contains(submenuID),
                                 "\(label): unresolved submenu \(submenuID)")
                }
                precondition(entry.action != nil || entry.submenuId != nil,
                             "\(label): inert menu entry")
            }
        }
        for submenu in plan.submenus {
            for group in submenu.groups {
                precondition(!group.entries.isEmpty,
                             "\(label): empty submenu group \(group.id)")
                for entry in group.entries {
                    precondition(entry.action != nil || entry.submenuId != nil,
                                 "\(label): inert submenu entry")
                }
            }
        }
        for action in allActions(plan) {
            precondition(action.targetKinds.count == action.targetPaths.count,
                         "\(label): \(action.actionId) target snapshot mismatch")
            if !action.enabled {
                precondition(action.disabledReason?.isEmpty == false,
                             "\(label): \(action.actionId) is disabled without a reason")
            }
        }
        precondition(plan.groups.last?.id == "G99",
                     "\(label): native overflow must remain last")
    }

    private static func allActions(_ plan: ContextMenuPlanDto) -> [ContextMenuActionDto] {
        topLevelActions(plan) + plan.submenus.flatMap { submenu in
            submenu.groups.flatMap(\.entries).compactMap(\.action)
        }
    }

    private static func topLevelActions(_ plan: ContextMenuPlanDto) -> [ContextMenuActionDto] {
        plan.groups.flatMap(\.entries).compactMap(\.action)
    }

    private static func target(path: String, name: String, kind: String) -> ContextMenuTargetDto {
        ContextMenuTargetDto(
            path: path,
            displayName: name,
            kind: kind,
            exists: true,
            readable: true
        )
    }

}
