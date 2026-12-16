import AppKit
import SwiftUI

private let mindmapDocumentTabWidth: CGFloat = 260
private let mindmapDocumentTabSpacing: CGFloat = 2
private let mindmapDocumentTabBarHeight: CGFloat = 38

/// Content-scoped document tab strip for the standalone Mindmap window.
///
/// The buttons reuse `KiteTabButton` from the main Kite window so selection,
/// hover, typography, and close affordances stay identical across windows.
@MainActor
struct MindmapDocumentTabBar: View {
    let tabs: [MindmapDocumentTab]
    let activePath: String
    var reservesTrafficLightSpace = false
    var showsSidebarToggle = false
    var toggleSidebar: () -> Void = {}
    let activate: (String) -> Void
    let close: (String) -> Void
    let add: () -> Void

    var body: some View {
        GeometryReader { proxy in
            let addWidth: CGFloat = 27
            let minimumDragWidth: CGFloat = 72
            let horizontalPadding: CGFloat = 14
            let trafficLightWidth: CGFloat = reservesTrafficLightSpace
                ? max(KiteTheme.trafficLightInset - 8, 0)
                : 0
            let sidebarToggleWidth: CGFloat = showsSidebarToggle ? 25 : 0
            let sidebarToggleGap: CGFloat = showsSidebarToggle ? 6 : 0
            let leadingChromeWidth = trafficLightWidth + sidebarToggleWidth + sidebarToggleGap
            let tabsContentWidth = CGFloat(tabs.count) * mindmapDocumentTabWidth
                + CGFloat(max(tabs.count - 1, 0)) * mindmapDocumentTabSpacing
            let availableTabWidth = max(
                0,
                proxy.size.width - horizontalPadding - leadingChromeWidth
                    - addWidth - minimumDragWidth
            )
            let scrollWidth = min(tabsContentWidth, availableTabWidth)

            HStack(spacing: 0) {
                if reservesTrafficLightSpace {
                    Color.clear
                        .frame(width: trafficLightWidth, height: 1)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }

                if showsSidebarToggle {
                    MindmapSidebarToggleButton(action: toggleSidebar)
                        .padding(.trailing, sidebarToggleGap)
                }

                ScrollViewReader { scrollProxy in
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: mindmapDocumentTabSpacing) {
                            ForEach(tabs) { tab in
                                KiteTabButton(
                                    title: tab.title,
                                    systemImage: "point.3.connected.trianglepath.dotted",
                                    isActive: isActive(tab),
                                    isDirty: tab.isDirty,
                                    isReadOnly: tab.isReadOnly,
                                    width: mindmapDocumentTabWidth,
                                    closeHelp: "关闭标签页 (⌘W)",
                                    tabAccessibilityLabel: tab.title,
                                    accessibilityValue: tab.isDirty
                                        ? "有未保存更改"
                                        : (tab.isReadOnly ? "只读" : "已保存"),
                                    activate: { activate(tab.path) },
                                    close: { close(tab.path) }
                                )
                                .id(tab.id)
                            }
                        }
                    }
                    .frame(width: scrollWidth, alignment: .leading)
                    .onAppear { scrollToActive(using: scrollProxy) }
                    .onChange(of: activePath) { _ in scrollToActive(using: scrollProxy) }
                }

                KiteTabAddButton(
                    action: add,
                    help: "打开新文档标签页 (⌘T)",
                    accessibilityLabel: "打开新文档标签页"
                )
                .accessibilityIdentifier("mindmap.tabs.add")
                .padding(.leading, 2)

                // Empty space outside the scroll viewport is a real titlebar
                // drag surface, never a hit-testing dead zone.
                Spacer(minLength: minimumDragWidth)
                    .frame(height: mindmapDocumentTabBarHeight)
                    .allowsHitTesting(false)
            }
            .padding(.leading, 6)
            .padding(.trailing, 8)
            .frame(width: proxy.size.width, height: mindmapDocumentTabBarHeight, alignment: .leading)
        }
        .frame(height: mindmapDocumentTabBarHeight)
        .background(EditorNavigatorWindowDragRegion())
        .background(.bar)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.085))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("文档标签页")
    }

    private func isActive(_ tab: MindmapDocumentTab) -> Bool {
        tab.path == activePath || (tabs.count == 1 && tab.isActive)
    }

    private func scrollToActive(using proxy: ScrollViewProxy) {
        guard let target = tabs.first(where: isActive)?.id else { return }
        DispatchQueue.main.async {
            proxy.scrollTo(target, anchor: .center)
        }
    }
}

@MainActor
private struct MindmapSidebarToggleButton: View {
    let action: () -> Void
    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: "sidebar.left")
                .font(.system(size: 10.5, weight: .semibold))
                .frame(width: 25, height: 25)
                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                .background(
                    isHovering ? Color.primary.opacity(0.09) : Color.clear,
                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                )
        }
        .buttonStyle(.plain)
        .foregroundStyle(.secondary)
        .onHover { isHovering = $0 }
        .help("展开导航栏")
        .accessibilityLabel("展开导航栏")
        .accessibilityIdentifier("mindmap.navigator.expand")
    }
}
