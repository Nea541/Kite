import SwiftUI

@MainActor
struct KiteGitWorkspaceHostView: View {
    @ObservedObject var workspace: KiteGitWorkspaceModel
    var embedsInWorkbench = false

    var body: some View {
        VStack(spacing: 0) {
            Picker("Git section", selection: $workspace.section) {
                ForEach(KiteGitWorkspaceSection.allCases) { item in
                    Text(item.title).tag(item)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 10)
            .padding(.vertical, 6)

            Divider()

            ZStack {
                KiteGitClientWindowView(
                    workspace: workspace,
                    embedsInWorkbench: embedsInWorkbench
                )
                .opacity(workspace.section == .changes ? 1 : 0)
                .allowsHitTesting(workspace.section == .changes)
                .accessibilityHidden(workspace.section != .changes)

                KiteGitLogWindowView(
                    viewModel: workspace.logModel,
                    embedsInWorkbench: embedsInWorkbench,
                    onShowChanges: {
                        workspace.section = .changes
                    }
                )
                .opacity(workspace.section == .log ? 1 : 0)
                .allowsHitTesting(workspace.section == .log)
                .accessibilityHidden(workspace.section != .log)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(nsColor: .windowBackgroundColor))
    }
}

@MainActor
struct KiteGitWorkspace: View {
    @ObservedObject private var model: KiteModel
    @State private var workspace: KiteGitWorkspaceModel?

    init(model: KiteModel) {
        self.model = model
    }

    var body: some View {
        Group {
            if let workspace {
                KiteGitWorkspaceHostView(
                    workspace: workspace,
                    embedsInWorkbench: true
                )
            } else {
                ProgressView("正在连接 Git 工作区…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: model.currentPath) {
            workspace = await KiteGitWorkspaceRegistry.shared.workspace(
                model: model,
                repositoryPath: model.currentPath
            )
        }
    }
}
