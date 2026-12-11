import Darwin
import Foundation

@main
struct WorkspaceLoadingPolicySmoke {
    static func main() {
        expect(
            KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(columnLoadingStates: []),
            "an empty workspace should use the workspace loading surface"
        )
        expect(
            KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(columnLoadingStates: [true]),
            "the initial placeholder column should use the workspace loading surface"
        )
        expect(
            KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(columnLoadingStates: [true, true]),
            "an all-loading initial tab should use the workspace loading surface"
        )
        expect(
            !KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(
                columnLoadingStates: [false, true]
            ),
            "a new loading column must not replace the existing workspace"
        )
        expect(
            !KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(
                columnLoadingStates: [false, true, true]
            ),
            "multiple loading descendants must keep the existing workspace visible"
        )
        expect(
            !KiteWorkspaceLoadingPolicy.shouldUseWorkspaceLoading(
                columnLoadingStates: [false]
            ),
            "a loaded workspace must not show the workspace loading surface"
        )

        print("Workspace loading policy smoke passed")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        guard condition() else {
            FileHandle.standardError.write(Data("Workspace loading policy smoke failed: \(message)\n".utf8))
            exit(1)
        }
    }
}
