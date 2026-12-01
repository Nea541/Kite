import AppKit
import Combine
import SwiftUI

enum KiteWorkbenchDocumentRoute: Equatable {
    case text
    case mindmap
    case external

    static func resolve(
        _ resolution: EditorResolution,
        preferredProviderID: String? = nil
    ) -> KiteWorkbenchDocumentRoute {
        let resolvedProvider = resolution.providerId.value
        let preferred = preferredProviderID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let provider: String
        if let preferred,
           ["markdown", "text", "xmind"].contains(preferred) {
            provider = preferred
        } else {
            provider = resolvedProvider
        }

        switch provider {
        case "markdown", "text":
            return .text
        case "xmind":
            return .mindmap
        default:
            return .external
        }
    }
}

@MainActor
final class KiteWorkbenchDocumentTab: ObservableObject, Identifiable {
    let id = UUID()
    let documentID: String
    let route: KiteWorkbenchDocumentRoute
    let providerID: String
    @Published private(set) var path: String
    let textModel: TextEditorDocumentModel?
    let mindmapModel: MindmapEditorModel?

    private var cancellables: Set<AnyCancellable> = []

    init(
        path: String,
        resolution: EditorResolution,
        route: KiteWorkbenchDocumentRoute,
        documentID: String?,
        core: KiteCore
    ) throws {
        self.path = path
        self.documentID = documentID ?? resolution.descriptor.documentId
        self.route = route
        self.providerID = resolution.providerId.value

        switch route {
        case .text:
            let model = try TextEditorDocumentModel(path: path, core: core)
            textModel = model
            mindmapModel = nil
            model.objectWillChange
                .receive(on: RunLoop.main)
                .sink { [weak self] _ in self?.objectWillChange.send() }
                .store(in: &cancellables)
        case .mindmap:
            let model = try MindmapEditorModel(path: path)
            textModel = nil
            mindmapModel = model
            model.objectWillChange
                .receive(on: RunLoop.main)
                .sink { [weak self] _ in self?.objectWillChange.send() }
                .store(in: &cancellables)
        case .external:
            textModel = nil
            mindmapModel = nil
        }
    }

    var title: String {
        URL(fileURLWithPath: path).lastPathComponent
    }

    var isDirty: Bool {
        textModel?.isDirty == true || mindmapModel?.hasUnsavedChanges == true
    }

    @discardableResult
    func save() -> Bool {
        let saved: Bool
        if let textModel {
            saved = textModel.save()
        } else if let mindmapModel {
            mindmapModel.saveCurrentContent()
            saved = !mindmapModel.hasUnsavedChanges
        } else {
            saved = false
        }
        objectWillChange.send()
        return saved
    }

    @discardableResult
    func saveAs(to destination: URL) -> Bool {
        if let textModel {
            guard textModel.saveAs(to: destination) else { return false }
            path = destination.standardizedFileURL.path
        } else if let mindmapModel {
            guard let savedURL = mindmapModel.saveAs(to: destination) else {
                return false
            }
            path = savedURL.path
        } else {
            return false
        }
        objectWillChange.send()
        return true
    }

    func showFind(replace: Bool) {
        if let textModel {
            if replace {
                textModel.showReplacePanel()
            } else {
                textModel.showFindPanel()
            }
        } else if let mindmapModel {
            mindmapModel.searchFocusRequest += 1
        }
    }
}

@MainActor
final class KiteDocumentsWorkspaceModel: ObservableObject {
    @Published private(set) var tabs: [KiteWorkbenchDocumentTab] = []
    @Published private(set) var activeTabID: UUID?
    @Published var pendingCloseTab: KiteWorkbenchDocumentTab?
    @Published var showingCloseConfirmation = false

    private let model: KiteModel

    init(model: KiteModel) {
        self.model = model
        restoreDocuments()
    }

    var activeTab: KiteWorkbenchDocumentTab? {
        guard let activeTabID else { return nil }
        return tabs.first { $0.id == activeTabID }
    }

    var activeDocumentID: String? {
        activeTab?.documentID
    }

    func open(
        path: String,
        preferredProviderID: String? = nil,
        documentID: String? = nil,
        synchronizeSession: Bool = true
    ) {
        let canonicalPath = URL(fileURLWithPath: path)
            .standardizedFileURL
            .resolvingSymlinksInPath()
            .path
        if let existing = tabs.first(where: {
            URL(fileURLWithPath: $0.path)
                .standardizedFileURL
                .resolvingSymlinksInPath()
                .path == canonicalPath
        }) {
            activeTabID = existing.id
            if synchronizeSession {
                syncSession()
            }
            return
        }

        do {
            let resolution = try model.core.resolveEditor(
                path: canonicalPath,
                mimeHint: nil,
                probe: nil
            )
            let route = KiteWorkbenchDocumentRoute.resolve(
                resolution,
                preferredProviderID: preferredProviderID
            )
            guard route != .external else {
                NSWorkspace.shared.open(URL(fileURLWithPath: canonicalPath))
                return
            }
            let tab = try KiteWorkbenchDocumentTab(
                path: canonicalPath,
                resolution: resolution,
                route: route,
                documentID: documentID,
                core: model.core
            )
            tabs.append(tab)
            activeTabID = tab.id
            if synchronizeSession {
                syncSession()
            }
        } catch {
            model.errorMessage = error.localizedDescription
        }
    }

    func chooseDocument() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Open"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        open(path: url.path)
    }

    func activate(_ id: UUID) {
        guard tabs.contains(where: { $0.id == id }) else { return }
        activeTabID = id
        syncSession()
    }

    func requestClose(_ tab: KiteWorkbenchDocumentTab) {
        guard tabs.contains(where: { $0.id == tab.id }) else { return }
        if tab.isDirty {
            pendingCloseTab = tab
            showingCloseConfirmation = true
        } else {
            close(tab)
        }
    }

    func confirmClose(save: Bool) {
        guard let tab = pendingCloseTab else { return }
        if save && !tab.save() {
            return
        }
        pendingCloseTab = nil
        close(tab)
    }

    func cancelClose() {
        pendingCloseTab = nil
    }

    func saveActive() {
        activeTab?.save()
        syncSession()
    }

    @discardableResult
    func saveAsActive() -> Bool {
        guard let activeTab else { return false }
        let panel = NSSavePanel()
        panel.canCreateDirectories = true
        panel.nameFieldStringValue = activeTab.title
        guard panel.runModal() == .OK, let url = panel.url else { return false }
        guard activeTab.saveAs(to: url) else { return false }
        syncSession()
        return true
    }

    func showFindInActive(replace: Bool) {
        activeTab?.showFind(replace: replace)
    }

    func nextTab() {
        guard tabs.count > 1,
              let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID }) else {
            return
        }
        self.activeTabID = tabs[(index + 1) % tabs.count].id
        syncSession()
    }

    func previousTab() {
        guard tabs.count > 1,
              let activeTabID,
              let index = tabs.firstIndex(where: { $0.id == activeTabID }) else {
            return
        }
        self.activeTabID = tabs[(index + tabs.count - 1) % tabs.count].id
        syncSession()
    }

    func closeActive() {
        guard let activeTab else { return }
        requestClose(activeTab)
    }

    private func restoreDocuments() {
        for document in model.workbenchDocuments {
            open(
                path: document.path,
                preferredProviderID: document.providerID,
                documentID: document.documentID,
                synchronizeSession: false
            )
        }
        if let activeDocumentID = model.activeWorkbenchDocumentID,
           let tab = tabs.first(where: { $0.documentID == activeDocumentID }) {
            activeTabID = tab.id
        } else {
            activeTabID = tabs.first?.id
        }
        syncSession()
    }

    private func close(_ tab: KiteWorkbenchDocumentTab) {
        guard let index = tabs.firstIndex(where: { $0.id == tab.id }) else { return }
        tabs.remove(at: index)
        if activeTabID == tab.id {
            if tabs.indices.contains(index) {
                activeTabID = tabs[index].id
            } else {
                activeTabID = tabs.last?.id
            }
        }
        syncSession()
    }

    private func syncSession() {
        model.setWorkbenchDocuments(
            tabs.map {
                KiteWorkbenchDocumentSession(
                    documentID: $0.documentID,
                    path: $0.path,
                    providerID: $0.providerID
                )
            },
            activeDocumentID: activeDocumentID
        )
    }
}

@MainActor
struct KiteDocumentsWorkspace: View {
    @ObservedObject private var model: KiteModel
    @StateObject private var workspace: KiteDocumentsWorkspaceModel

    init(model: KiteModel) {
        self.model = model
        _workspace = StateObject(wrappedValue: KiteDocumentsWorkspaceModel(model: model))
    }

    var body: some View {
        VStack(spacing: 0) {
            tabStrip
            Divider()
            if workspace.tabs.isEmpty {
                emptyState
            } else {
                ZStack {
                    ForEach(workspace.tabs) { tab in
                        KiteWorkbenchDocumentView(tab: tab)
                            .opacity(workspace.activeTabID == tab.id ? 1 : 0)
                            .allowsHitTesting(workspace.activeTabID == tab.id)
                            .accessibilityHidden(workspace.activeTabID != tab.id)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .alert("Close document?", isPresented: $workspace.showingCloseConfirmation) {
            Button("Save") {
                workspace.confirmClose(save: true)
            }
            Button("Don't Save", role: .destructive) {
                workspace.confirmClose(save: false)
            }
            Button("Cancel", role: .cancel) {
                workspace.cancelClose()
            }
        } message: {
            Text("Save changes to \(workspace.pendingCloseTab?.title ?? "this document") before closing?")
        }
        .onAppear {
            KiteWorkbenchCommandRouter.shared.register(documentsWorkspace: workspace)
        }
    }

    private var tabStrip: some View {
        HStack(spacing: 2) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 2) {
                    ForEach(workspace.tabs) { tab in
                        KiteWorkbenchDocumentTabButton(
                            tab: tab,
                            isActive: workspace.activeTabID == tab.id,
                            activate: { workspace.activate(tab.id) },
                            close: { workspace.requestClose(tab) }
                        )
                    }
                }
            }
            Spacer(minLength: 0)
            Button {
                workspace.chooseDocument()
            } label: {
                Image(systemName: "plus")
            }
            .buttonStyle(.borderless)
            .help("Open document")
        }
        .padding(.horizontal, 8)
        .frame(height: 34)
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private var emptyState: some View {
        VStack(spacing: 12) {
            Image(systemName: "doc.text")
                .font(.system(size: 34, weight: .light))
                .foregroundStyle(.secondary)
            Text("No documents open")
                .font(.headline)
            Text("Markdown and XMind open in tabs. Other formats open externally.")
                .font(.caption)
                .foregroundStyle(.secondary)
            Button("Open Document…") {
                workspace.chooseDocument()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct KiteWorkbenchDocumentTabButton: View {
    @ObservedObject var tab: KiteWorkbenchDocumentTab
    let isActive: Bool
    let activate: () -> Void
    let close: () -> Void

    var body: some View {
        HStack(spacing: 5) {
            Button(action: activate) {
                HStack(spacing: 5) {
                    Image(systemName: tab.route == .mindmap ? "point.3.connected.trianglepath.dotted" : "doc.text")
                    Text(tab.title)
                        .lineLimit(1)
                    if tab.isDirty {
                        Circle()
                            .fill(Color.secondary)
                            .frame(width: 5, height: 5)
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Button(action: close) {
                Image(systemName: "xmark")
                    .font(.system(size: 9, weight: .semibold))
            }
            .buttonStyle(.plain)
        }
        .background(
            RoundedRectangle(cornerRadius: 6)
                .fill(isActive ? Color.accentColor.opacity(0.14) : Color.clear)
        )
    }
}

private struct KiteWorkbenchDocumentView: View {
    @ObservedObject var tab: KiteWorkbenchDocumentTab

    @ViewBuilder
    var body: some View {
        if let textModel = tab.textModel {
            TextEditorWindowView(model: textModel, embedsInWorkbench: true)
        } else if let mindmapModel = tab.mindmapModel {
            KiteMindmapEditorView(model: mindmapModel, embedsInWorkbench: true)
        } else {
            Color.clear
        }
    }
}
