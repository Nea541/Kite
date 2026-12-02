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
        KiteWorkbenchFocus.releaseSoon()
        self.mode = mode
        model?.setActiveWorkbenchTab(mode.rawValue)
    }
}

@MainActor
struct KiteWorkbenchShell<Files: View, Git: View, Documents: View>: View {
    @ObservedObject private var model: KiteModel
    @ObservedObject private var commandRouter = KiteWorkbenchCommandRouter.shared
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
            contextBar
            Divider()
            workspaceStack
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .background(KiteWorkbenchWindowBridge())
        .onAppear {
            KiteWorkbenchCommandRouter.shared.register(
                model: model,
                shellModel: shell
            )
            if shell.mode != .documents {
                KiteWorkbenchFocus.releaseSoon()
            }
        }
        .onChange(of: shell.mode) { _ in
            KiteWorkbenchFocus.releaseSoon()
        }
    }

    private var modeBar: some View {
        HStack(spacing: 4) {
            Color.clear
                .frame(width: KiteTheme.trafficLightInset, height: 1)
                .contentShape(Rectangle())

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
                .accessibilityIdentifier("workbench.mode.\(item.rawValue)")
                .accessibilityLabel(item.title)
                .accessibilityValue(shell.mode == item ? "selected" : "not selected")
                .accessibilityAddTraits(shell.mode == item ? .isSelected : [])
            }
        }
        .padding(6)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Workbench modes")
    }

    private var workspaceStack: some View {
        ZStack {
            files
                .opacity(shell.mode == .files ? 1 : 0)
                .allowsHitTesting(shell.mode == .files)
                .disabled(shell.mode != .files)
                .accessibilityHidden(shell.mode != .files)

            git
                .opacity(shell.mode == .git ? 1 : 0)
                .allowsHitTesting(shell.mode == .git)
                .disabled(shell.mode != .git)
                .accessibilityHidden(shell.mode != .git)

            documents
                .opacity(shell.mode == .documents ? 1 : 0)
                .allowsHitTesting(shell.mode == .documents)
                .disabled(shell.mode != .documents)
                .accessibilityHidden(shell.mode != .documents)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var contextBar: some View {
        HStack(spacing: 8) {
            Text(shell.mode.title)
                .font(.caption.weight(.semibold))
                .accessibilityIdentifier("workbench.context.mode")

            Text(model.currentPath.isEmpty ? "No current path" : model.currentPath)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(0)
                .accessibilityIdentifier("workbench.context.path")

            Divider()
                .frame(height: 12)

            Text(commandRouter.documentContextTitle ?? "No active document")
                .font(.caption)
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
                .accessibilityIdentifier("workbench.context.document")

            Text(commandRouter.documentContextIsDirty ? "Unsaved" : "Saved")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(commandRouter.documentContextIsDirty ? Color.orange : Color.secondary)
                .accessibilityIdentifier("workbench.context.dirty")
        }
        .padding(.horizontal, 10)
        .frame(height: 26)
        .background(Color(nsColor: .controlBackgroundColor))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Workbench context")
    }
}
