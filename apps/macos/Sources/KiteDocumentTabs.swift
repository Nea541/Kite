import AppKit
import Combine
import SwiftUI

@MainActor
final class KiteStandaloneDocumentTab: ObservableObject, Identifiable {
    let id = UUID()
    let model: TextEditorDocumentModel
    @Published private(set) var path: String

    private var cancellables: Set<AnyCancellable> = []

    init(path: String, model: TextEditorDocumentModel) {
        self.path = KiteDocumentWindowPath.canonical(path)
        self.model = model
        model.objectWillChange
            .receive(on: RunLoop.main)
            .sink { [weak self] _ in
                guard let self else { return }
                self.objectWillChange.send()
                DispatchQueue.main.async { [weak self] in
                    guard let self else { return }
                    let nextPath = KiteDocumentWindowPath.canonical(self.model.document.path)
                    if !nextPath.isEmpty, nextPath != self.path {
                        self.path = nextPath
                    }
                }
            }
            .store(in: &cancellables)
    }

    var title: String { model.fileName }
    var isDirty: Bool { model.isDirty }
    var isReadOnly: Bool { model.isReadOnly }
}

@MainActor
struct KiteDocumentTabBar: View {
    let tabs: [KiteStandaloneDocumentTab]
    let activeTabID: UUID?
    let reservesTrafficLightSpace: Bool
    let showsSidebarToggle: Bool
    let toggleSidebar: () -> Void
    let activate: (UUID) -> Void
    let close: (UUID) -> Void
    let add: () -> Void

    var body: some View {
        HStack(spacing: 4) {
            if reservesTrafficLightSpace {
                Color.clear
                    .frame(width: max(KiteTheme.trafficLightInset - 8, 0), height: 1)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }

            if showsSidebarToggle {
                Button(action: toggleSidebar) {
                    Image(systemName: "sidebar.left")
                        .font(.system(size: 10.5, weight: .semibold))
                        .frame(width: 24, height: 24)
                        .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("展开导航栏")
                .accessibilityLabel("展开导航栏")
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 2) {
                    ForEach(tabs) { tab in
                        KiteDocumentTabButton(
                            tab: tab,
                            isActive: activeTabID == tab.id,
                            activate: { activate(tab.id) },
                            close: { close(tab.id) }
                        )
                    }
                }
            }
            .layoutPriority(1)

            Button(action: add) {
                Image(systemName: "plus")
                    .font(.system(size: 10.5, weight: .semibold))
                    .frame(width: 24, height: 24)
                    .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("打开新文档标签页")
            .accessibilityLabel("打开新文档标签页")
        }
        .padding(.horizontal, 8)
        .frame(height: 34)
        .background(Color.primary.opacity(0.018))
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.075))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("文档标签页")
    }
}

@MainActor
private struct KiteDocumentTabButton: View {
    @ObservedObject var tab: KiteStandaloneDocumentTab
    let isActive: Bool
    let activate: () -> Void
    let close: () -> Void

    @State private var isHovering = false

    var body: some View {
        HStack(spacing: 3) {
            Button(action: activate) {
                HStack(spacing: 5) {
                    Image(systemName: "doc.text")
                        .font(.system(size: 9.5, weight: .medium))
                    Text(tab.title)
                        .font(.system(size: 9.5, weight: isActive ? .semibold : .regular))
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if tab.isDirty {
                        Circle()
                            .fill(Color.secondary)
                            .frame(width: 5, height: 5)
                    } else if tab.isReadOnly {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 7.5, weight: .semibold))
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.leading, 8)
                .padding(.trailing, 4)
                .frame(height: 27)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(tab.title)
            .accessibilityValue(tab.isDirty ? "未保存" : "已保存")
            .accessibilityAddTraits(isActive ? .isSelected : [])

            Button(action: close) {
                Image(systemName: "xmark")
                    .font(.system(size: 7.5, weight: .bold))
                    .frame(width: 15, height: 15)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(isActive ? Color.secondary : Color.secondary.opacity(0.55))
            .help("关闭 \(tab.title)")
            .accessibilityLabel("关闭 \(tab.title)")
        }
        .padding(.trailing, 3)
        .background {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(
                    isActive
                        ? Color.primary.opacity(0.085)
                        : (isHovering ? Color.primary.opacity(0.04) : Color.clear)
                )
        }
        .overlay {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .strokeBorder(
                    isActive ? Color.accentColor.opacity(0.14) : Color.clear,
                    lineWidth: 0.5
                )
        }
        .onHover { isHovering = $0 }
    }
}
