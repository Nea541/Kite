import AppKit
import SwiftUI

/// Workspace-level breadcrumb shown directly beneath the Mindmap toolbar.
@MainActor
struct MindmapDocumentPathBar: View {
    let documentPath: String
    let navigator: EditorNavigatorModel

    private var segments: [EditorBreadcrumbSegment] {
        let url = URL(fileURLWithPath: documentPath)
        let breadcrumbs = EditorPath.breadcrumbs(
            for: url.deletingLastPathComponent().path,
            activeFile: documentPath,
            home: EditorPath.homePath
        )
        guard !breadcrumbs.isEmpty else { return [] }
        if let homeIndex = breadcrumbs.firstIndex(where: \.isHome) {
            let remaining = Array(breadcrumbs.dropFirst(homeIndex + 1))
            if !remaining.isEmpty { return remaining }
        }
        if let first = breadcrumbs.first, first.isVolumeRoot, breadcrumbs.count > 1 {
            return Array(breadcrumbs.dropFirst())
        }
        return breadcrumbs
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 2) {
                    ForEach(Array(segments.enumerated()), id: \.element.id) { index, segment in
                        if index > 0 {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 8, weight: .semibold))
                                .foregroundStyle(.tertiary)
                                .accessibilityHidden(true)
                        }
                        MindmapPathSegmentButton(segment: segment) {
                            if segment.isFile {
                                navigator.locate(.file(segment.path))
                            } else {
                                navigator.locate(.directory(segment.path))
                            }
                        }
                        .id(segment.id)
                    }
                }
                .padding(.horizontal, 12)
                .frame(height: 32)
            }
            .onAppear { scrollToEnd(proxy) }
            .onChange(of: segments.map(\.id)) { _ in scrollToEnd(proxy) }
        }
        .frame(height: 32)
        .background(Color.primary.opacity(0.018))
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.075))
                .frame(height: 0.5)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("文档路径")
    }

    private func scrollToEnd(_ proxy: ScrollViewProxy) {
        guard let lastID = segments.last?.id else { return }
        DispatchQueue.main.async {
            proxy.scrollTo(lastID, anchor: .trailing)
        }
    }
}

private struct MindmapPathSegmentButton: View {
    let segment: EditorBreadcrumbSegment
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            Text(segment.title)
                .font(.system(size: 10.5, weight: segment.isFile ? .semibold : .regular))
                .foregroundStyle(segment.isFile ? Color.primary : Color.secondary)
                .lineLimit(1)
                .padding(.horizontal, 5)
                .frame(height: 24)
                .background(
                    isHovering
                        ? Color.primary.opacity(0.075)
                        : Color.clear,
                    in: RoundedRectangle(cornerRadius: 5, style: .continuous)
                )
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .help(segment.path)
        .accessibilityLabel(
            segment.isFile ? "定位打开文件 \(segment.path)" : "前往 \(segment.path)"
        )
        .contextMenu {
            Button("在 Finder 中显示") {
                KitePlatform.revealInFinder(segment.path)
            }
            Button("复制路径") {
                let board = NSPasteboard.general
                board.clearContents()
                board.setString(segment.path, forType: .string)
            }
        }
    }
}
