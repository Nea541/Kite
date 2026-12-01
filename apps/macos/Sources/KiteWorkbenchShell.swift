import SwiftUI

enum KiteWorkbenchMode: String, CaseIterable, Identifiable, Hashable {
    case files
    case git
    case documents

    var id: Self { self }

    var title: String {
        switch self {
        case .files: return "Files"
        case .git: return "Git"
        case .documents: return "Documents"
        }
    }

    var systemImage: String {
        switch self {
        case .files: return "folder"
        case .git: return "arrow.triangle.branch"
        case .documents: return "doc.text"
        }
    }
}

@MainActor
final class KiteWorkbenchShellModel: ObservableObject {
    @Published private(set) var mode: KiteWorkbenchMode
    private weak var model: KiteModel?

    init(model: KiteModel) {
        self.model = model
        self.mode = KiteWorkbenchMode(rawValue: model.activeWorkbenchTabID) ?? .files
    }

    func selectMode(_ mode: KiteWorkbenchMode) {
        guard self.mode != mode else { return }
        self.mode = mode
        model?.setActiveWorkbenchTab(mode.rawValue)
    }
}

@MainActor
struct KiteWorkbenchShell<Files: View, Git: View, Documents: View>: View {
    @ObservedObject private var model: KiteModel
    @StateObject private var shell: KiteWorkbenchShellModel

    private let files: Files
    private let git: Git
    private let documents: Documents

    init(
        model: KiteModel,
        @ViewBuilder files: () -> Files,
        @ViewBuilder git: () -> Git,
        @ViewBuilder documents: () -> Documents
    ) {
        self.model = model
        self.files = files()
        self.git = git()
        self.documents = documents()
        _shell = StateObject(wrappedValue: KiteWorkbenchShellModel(model: model))
    }

    var body: some View {
        VStack(spacing: 0) {
            modeBar
            Divider()
            workspaceStack
            Divider()
            contextBar
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .background(KiteWorkbenchWindowBridge())
        .onAppear {
            KiteWorkbenchCommandRouter.shared.register(
                model: model,
                shellModel: shell
            )
        }
    }

    private var modeBar: some View {
        HStack(spacing: 4) {
            ForEach(KiteWorkbenchMode.allCases) { item in
                Button {
                    shell.selectMode(item)
                } label: {
                    Label(item.title, systemImage: item.systemImage)
                        .labelStyle(.titleAndIcon)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .background(
                            RoundedRectangle(cornerRadius: 6)
                                .fill(shell.mode == item ? Color.accentColor.opacity(0.16) : Color.clear)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(shell.mode == item ? Color.accentColor : Color.primary)
                .accessibilityAddTraits(shell.mode == item ? .isSelected : [])
            }
        }
        .padding(6)
    }

    private var workspaceStack: some View {
        ZStack {
            files
                .opacity(shell.mode == .files ? 1 : 0)
                .allowsHitTesting(shell.mode == .files)
                .accessibilityHidden(shell.mode != .files)

            git
                .opacity(shell.mode == .git ? 1 : 0)
                .allowsHitTesting(shell.mode == .git)
                .accessibilityHidden(shell.mode != .git)

            documents
                .opacity(shell.mode == .documents ? 1 : 0)
                .allowsHitTesting(shell.mode == .documents)
                .accessibilityHidden(shell.mode != .documents)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var contextBar: some View {
        HStack(spacing: 8) {
            Text(shell.mode.title)
                .font(.caption.weight(.semibold))
            Text(model.currentPath)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 8)
            Text("Workbench v2")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 10)
        .frame(height: 26)
        .background(Color(nsColor: .controlBackgroundColor))
    }
}
