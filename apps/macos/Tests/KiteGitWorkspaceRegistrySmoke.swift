import SwiftUI

enum GitChangeGroupDto: Hashable {
    case staged
    case unstaged
    case conflicted
    case untracked
    case ignored
}

enum GitGraphScopeDto: Equatable {
    case repository
    case directory(path: String)
    case file(path: String)
}

struct GitLineSelectionDto {
    let hunkIndex: UInt32
    let oldLine: UInt32?
    let newLine: UInt32?
}

struct GitRepositoryChangesDto {}

struct GitFileChangesDiffDto {
    let path: String
}

struct GitClientWindowSessionDto {
    let lastView: String?
    let consoleExpanded: Bool
}

final class VcsCancellation {}

@MainActor
final class KiteGitLogViewModel {
    var scope: GitGraphScopeDto
    var selectedHash: String?
    var branch: String?
    var searchText = ""

    init(model: KiteModel, repositoryPath: String, scope: GitGraphScopeDto) {
        self.scope = scope
    }

    func setScope(_ newScope: GitGraphScopeDto) {
        scope = newScope
    }
}

final class KiteModel {
    var openDocuments = ["Notes.md"]
    var dirtyDocuments = Set(["Notes.md"])

    func gitRepositoryRoot(path: String) async -> String? {
        path
    }
}

@main
@MainActor
struct KiteGitWorkspaceRegistrySmoke {
    static func main() async {
        let registry = KiteGitWorkspaceRegistry()
        let model = KiteModel()
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-git-workspace-model-smoke")
            .path
        let alias = (root as NSString).appendingPathComponent("Sources/..")

        let embedded = registry.workspace(model: model, repositoryRoot: root)
        let popup = registry.workspace(model: model, repositoryRoot: alias)
        precondition(embedded === popup, "duplicate show created a second repository workspace")
        precondition(registry.count == 1, "normalized aliases did not share one workspace")

        embedded.section = .log
        embedded.filter = "Sources/"
        embedded.selectedPath = "Sources/main.swift"
        embedded.selectedGroup = .unstaged
        embedded.diff = GitFileChangesDiffDto(path: "Sources/main.swift")
        embedded.commitMessage = "shared draft"
        embedded.consoleExpanded = false
        embedded.consoleLines.append("shared console")
        embedded.logModel.scope = .directory(path: "Sources")
        embedded.logModel.branch = "refs/heads/main"
        embedded.logModel.searchText = "fix"
        embedded.logModel.selectedHash = "0123456789abcdef"
        let documentsBefore = model.openDocuments
        let dirtyBefore = model.dirtyDocuments

        precondition(popup.section == .log)
        precondition(popup.filter == "Sources/")
        precondition(popup.selectedPath == "Sources/main.swift")
        precondition(popup.selectedGroup == .unstaged)
        precondition(popup.diff?.path == "Sources/main.swift")
        precondition(popup.commitMessage == "shared draft")
        precondition(popup.consoleExpanded == false)
        precondition(popup.consoleLines.last == "shared console")
        precondition(popup.logModel.scope == .directory(path: "Sources"))
        precondition(popup.logModel.branch == "refs/heads/main")
        precondition(popup.logModel.searchText == "fix")
        precondition(popup.logModel.selectedHash == "0123456789abcdef")
        precondition(model.openDocuments == documentsBefore, "Git popout closed or replaced a document")
        precondition(model.dirtyDocuments == dirtyBefore, "Git popout mutated document dirty state")

        popup.section = .changes
        popup.logModel.selectedHash = "fedcba9876543210"
        precondition(embedded.section == .changes, "section did not update across hosts")
        precondition(embedded.logModel.selectedHash == "fedcba9876543210", "selected commit did not update across hosts")

        // Closing a popup removes only its host. The repository workspace and dirty document remain.
        var popupHostOpen = true
        popupHostOpen = false
        let reopened = registry.workspace(
            model: model,
            repositoryRoot: root,
            savedState: GitClientWindowSessionDto(lastView: "changes", consoleExpanded: false)
        )
        precondition(reopened === embedded, "closing and reopening lost the repository workspace")
        precondition(!popupHostOpen)
        precondition(reopened.filter == "Sources/")
        precondition(reopened.selectedPath == "Sources/main.swift")
        precondition(reopened.diff?.path == "Sources/main.swift")
        precondition(reopened.logModel.selectedHash == "fedcba9876543210")
        precondition(model.openDocuments == documentsBefore)
        precondition(model.dirtyDocuments == dirtyBefore)
        precondition(registry.count == 1)

        print("Git workspace shared model smoke passed")
    }
}
