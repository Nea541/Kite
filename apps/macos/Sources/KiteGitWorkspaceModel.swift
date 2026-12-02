import SwiftUI

enum KiteGitWorkspaceSection: String, CaseIterable, Identifiable {
    case changes
    case log

    var id: Self { self }

    var title: String {
        switch self {
        case .changes: return "Changes & Diff"
        case .log: return "Git Log"
        }
    }
}

struct KiteGitLineSelectionKey: Hashable {
    let hunkIndex: UInt32
    let oldLine: UInt32?
    let newLine: UInt32?

    init(_ selection: GitLineSelectionDto) {
        hunkIndex = selection.hunkIndex
        oldLine = selection.oldLine
        newLine = selection.newLine
    }
}

@MainActor
final class KiteGitWorkspaceModel: ObservableObject {
    let model: KiteModel
    let repositoryRoot: String
    let logModel: KiteGitLogViewModel

    @Published var section: KiteGitWorkspaceSection
    @Published var changes: GitRepositoryChangesDto?
    @Published var selectedPath: String?
    @Published var selectedGroup: GitChangeGroupDto?
    @Published var selectedIsDirectory = false
    @Published var diff: GitFileChangesDiffDto?
    @Published var checkedLines: Set<KiteGitLineSelectionKey> = []
    @Published var filter = ""
    @Published var showIgnored = false
    @Published var treeMode = true
    @Published var loading = true
    @Published var loadingDiff = false
    @Published var operating = false
    @Published var statusMessage: String?
    @Published var errorMessage: String?
    @Published var commitMessage = ""
    @Published var consoleExpanded: Bool
    @Published var consoleLines = ["Git 客户端已就绪。"]
    @Published var busyTask: String?
    @Published var busyCancellation: VcsCancellation?

    var taskGeneration: UInt64 = 0
    var hasLoadedChanges = false

    init(
        model: KiteModel,
        repositoryRoot: String,
        initialScope: GitGraphScopeDto = .repository,
        savedState: GitClientWindowSessionDto? = nil
    ) {
        let canonicalRoot = canonicalKiteRepositoryRoot(repositoryRoot)
        self.model = model
        self.repositoryRoot = canonicalRoot
        self.logModel = KiteGitLogViewModel(
            model: model,
            repositoryPath: canonicalRoot,
            scope: initialScope
        )
        self.section = KiteGitWorkspaceSection(rawValue: savedState?.lastView ?? "") ?? .changes
        self.consoleExpanded = savedState?.consoleExpanded ?? true
    }
}

@MainActor
final class KiteGitWorkspaceRegistry {
    static let shared = KiteGitWorkspaceRegistry()

    private let instances = KiteRepositoryInstanceRegistry<KiteGitWorkspaceModel>()

    var count: Int { instances.count }

    func workspace(
        model: KiteModel,
        repositoryRoot: String,
        initialScope: GitGraphScopeDto = .repository,
        savedState: GitClientWindowSessionDto? = nil
    ) -> KiteGitWorkspaceModel {
        instances.instance(for: repositoryRoot) {
            KiteGitWorkspaceModel(
                model: model,
                repositoryRoot: repositoryRoot,
                initialScope: initialScope,
                savedState: savedState
            )
        }
    }

    func workspace(
        model: KiteModel,
        repositoryPath: String,
        initialScope: GitGraphScopeDto = .repository
    ) async -> KiteGitWorkspaceModel {
        let resolvedRoot = await model.gitRepositoryRoot(path: repositoryPath) ?? repositoryPath
        return workspace(
            model: model,
            repositoryRoot: resolvedRoot,
            initialScope: initialScope
        )
    }

    func existingWorkspace(repositoryRoot: String) -> KiteGitWorkspaceModel? {
        instances.existingInstance(for: repositoryRoot)
    }
}
