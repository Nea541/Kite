enum KiteWorkspaceLoadingPolicy {
    /// A workspace-level loading surface is only appropriate when there is no usable column yet,
    /// or when every visible column is still an initial placeholder. Navigation inside an existing
    /// workspace must remain a column-local loading state.
    static func shouldUseWorkspaceLoading(columnLoadingStates: [Bool]) -> Bool {
        columnLoadingStates.isEmpty || columnLoadingStates.allSatisfy { $0 }
    }
}
