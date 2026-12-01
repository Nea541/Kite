import SwiftUI

@MainActor
struct KiteGitWorkspace: View {
    private enum Section: String, CaseIterable, Identifiable, Hashable {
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

    @ObservedObject private var model: KiteModel
    @StateObject private var logModel: KiteGitLogViewModel
    @State private var section: Section = .changes

    init(model: KiteModel) {
        self.model = model
        _logModel = StateObject(
            wrappedValue: KiteGitLogViewModel(
                model: model,
                repositoryPath: model.currentPath,
                scope: .repository
            )
        )
    }

    var body: some View {
        VStack(spacing: 0) {
            Picker("Git section", selection: $section) {
                ForEach(Section.allCases) { item in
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
                    model: model,
                    repositoryPath: model.currentPath,
                    embedsInWorkbench: true
                )
                .opacity(section == .changes ? 1 : 0)
                .allowsHitTesting(section == .changes)
                .accessibilityHidden(section != .changes)

                KiteGitLogWindowView(
                    viewModel: logModel,
                    embedsInWorkbench: true
                )
                .opacity(section == .log ? 1 : 0)
                .allowsHitTesting(section == .log)
                .accessibilityHidden(section != .log)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(nsColor: .windowBackgroundColor))
    }
}
