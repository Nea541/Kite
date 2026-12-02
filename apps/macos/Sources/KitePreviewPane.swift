import AppKit
import QuickLookUI
import SwiftUI

@MainActor
final class KitePreviewContentModel: ObservableObject {
    @Published private(set) var inspection: KitePreviewInspection?
    @Published private(set) var image: NSImage?
    @Published private(set) var loading = false
    @Published private(set) var errorMessage: String?
    private var generation: UInt64 = 0

    var canEdit: Bool {
        inspection?.descriptor.canEdit == true
    }

    func load(capability: KiteCapabilityClient, path: String) {
        generation &+= 1
        let generation = generation
        loading = true
        inspection = nil
        image = nil
        errorMessage = nil
        Task { [weak self] in
            do {
                let inspection = try await Task.detached(priority: .userInitiated) {
                    try capability.previewInspect(
                        path: path,
                        includeContent: true,
                        includeImageData: true,
                        maxTextChars: 6_000,
                        maxImageWidth: 1_920,
                        maxImageHeight: 1_440
                    )
                }.value
                guard let self, self.generation == generation else { return }
                self.inspection = inspection
                if let encoded = inspection.imagePNGBase64,
                   let data = Data(base64Encoded: encoded) {
                    self.image = NSImage(data: data)
                }
                self.loading = false
            } catch {
                guard let self, self.generation == generation else { return }
                self.inspection = nil
                self.image = nil
                self.errorMessage = error.localizedDescription
                self.loading = false
            }
        }
    }
}

@MainActor
struct KitePreviewPane: View {
    @ObservedObject var model: KiteModel
    let entry: BrowserEntry
    let onShowAgent: () -> Void
    let onClose: () -> Void
    @StateObject private var content = KitePreviewContentModel()

    init(
        model: KiteModel,
        entry: BrowserEntry,
        onShowAgent: @escaping () -> Void,
        onClose: @escaping () -> Void
    ) {
        self.model = model
        self.entry = entry
        self.onShowAgent = onShowAgent
        self.onClose = onClose
    }

    var body: some View {
        VStack(spacing: 12) {
            header

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    previewSurface
                    identity
                    actionGrid
                    KiteGitPreviewSection(model: model, entry: entry)
                    metadata
                }
                .padding(.bottom, 4)
            }
            .scrollIndicators(.hidden)
        }
        .padding(12)
        .frame(width: KiteTheme.previewWidth)
        .frame(maxHeight: .infinity)
        .kiteGlass(.panel, cornerRadius: KiteTheme.panelRadius)
        .task(id: "\(entry.path):\(entry.modifiedUnixMs ?? 0)") {
            content.load(capability: model.capability, path: entry.path)
        }
    }

    private var header: some View {
        KitePreviewHeader(
            model: model,
            entry: entry,
            onCopy: {
                KitePlatform.copyText(previewInfoText)
            },
            onShowAgent: onShowAgent,
            onClose: onClose
        )
    }

    @ViewBuilder
    private var previewSurface: some View {
        Group {
            if let image = content.image {
                Image(nsImage: image)
                    .resizable()
                    .interpolation(.high)
                    .aspectRatio(contentMode: .fit)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(8)
            } else if let text = content.inspection?.text,
                      content.inspection.map({ ["text", "markdown"].contains($0.mode) }) == true {
                ScrollView {
                    Text(text)
                        .font(.system(size: 11.5, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                }
            } else if content.loading {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                KiteQuickLookPreview(url: URL(fileURLWithPath: entry.path))
            }
        }
        .frame(height: 224)
        .background(Color(nsColor: .controlBackgroundColor).opacity(0.55))
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(Color.white.opacity(0.10), lineWidth: 0.5)
        }
    }

    private var identity: some View {
        HStack(alignment: .top, spacing: 10) {
            KiteFileIcon(path: entry.path, isDirectory: entry.isDirectory, size: 36)

            VStack(alignment: .leading, spacing: 3) {
                Text(entry.name)
                    .font(.system(size: 15, weight: .semibold))
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .textSelection(.enabled)

                Text(entry.kindLabel)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)

                if let git = entry.gitStatus {
                    KiteVcsLabel(text: git, systemImage: "arrow.triangle.branch")
                }
                if let svn = entry.svnStatus {
                    KiteVcsLabel(text: svn, systemImage: "arrow.triangle.branch")
                }
            }

            Spacer(minLength: 0)
        }
    }

    private var actionGrid: some View {
        LazyVGrid(
            columns: [GridItem(.flexible()), GridItem(.flexible())],
            spacing: 8
        ) {
            KitePreviewAction(
                title: entry.isDirectory ? "打开" : "独立预览",
                systemImage: entry.isDirectory ? "arrow.up.forward.app" : "rectangle.righthalf.inset.filled",
                prominent: true
            ) {
                if entry.isDirectory {
                    KitePlatform.open(entry.path)
                } else {
                    KitePlatform.openPreview(entry.path)
                }
            }

            KitePreviewAction(
                title: entry.isDirectory ? "快速查看" : "系统打开",
                systemImage: entry.isDirectory ? "eye" : "arrow.up.forward.app"
            ) {
                if entry.isDirectory {
                    KitePlatform.quickLook(entry.path)
                } else {
                    KitePlatform.open(entry.path)
                }
            }

            if !entry.isDirectory {
                KitePreviewAction(title: "快速查看", systemImage: "eye") {
                    KitePlatform.quickLook(entry.path)
                }
            }

            if content.canEdit {
                KitePreviewAction(
                    title: content.inspection?.descriptor.contentClass == "markdown" ? "编辑与预览" : "编辑",
                    systemImage: "square.and.pencil"
                ) {
                    KitePlatform.openTextEditor(entry.path)
                }
            } else {
                KitePreviewAction(title: "分享", systemImage: "square.and.arrow.up") {
                    KitePlatform.share(entry.path)
                }
            }

            if entry.gitStatus != nil || model.isGitAvailable(forEntryPath: entry.path) {
                KitePreviewAction(title: "Git 客户端", systemImage: "arrow.triangle.branch") {
                    KiteGitClientWindowController.show(model: model, repositoryPath: entry.path)
                }
            }
            KitePreviewAction(title: "Finder", systemImage: "folder") {
                KitePlatform.revealInFinder(entry.path)
            }
        }
    }

    private var metadata: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("信息")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .textCase(.uppercase)
                    .tracking(0.7)

                Spacer()
            }
            .padding(.horizontal, 2)

            VStack(spacing: 0) {
                if !entry.isDirectory {
                    KiteMetadataRow(label: "大小", value: formattedSize(entry.size))
                    KiteMetadataDivider()
                }
                KiteMetadataRow(label: "修改日期", value: formattedDate(entry.modifiedUnixMs))
                KiteMetadataDivider()
                KiteMetadataRow(label: "位置", value: entry.path, selectable: true, wraps: true)

                if let git = entry.gitStatus {
                    KiteMetadataDivider()
                    KiteMetadataRow(label: "Git", value: git)
                }
                if let svn = entry.svnStatus {
                    KiteMetadataDivider()
                    KiteMetadataRow(label: "SVN", value: svn)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(
                Color(nsColor: .controlBackgroundColor).opacity(0.28),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.06), lineWidth: 0.5)
            }
        }
    }

    private var previewInfoText: String {
        var lines = [
            "名称：\(entry.name)",
            "类型：\(entry.kindLabel)",
            "修改日期：\(formattedDate(entry.modifiedUnixMs))",
            "位置：\(entry.path)",
        ]
        if !entry.isDirectory {
            lines.insert("大小：\(formattedSize(entry.size))", at: 2)
        }
        if let git = entry.gitStatus {
            lines.append("Git：\(git)")
        }
        if let svn = entry.svnStatus {
            lines.append("SVN：\(svn)")
        }
        return lines.joined(separator: "\n")
    }

    private func formattedSize(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }

    private func formattedDate(_ unixMs: Int64?) -> String {
        guard let unixMs else { return "未知" }
        let date = Date(timeIntervalSince1970: TimeInterval(unixMs) / 1_000)
        return date.formatted(date: .abbreviated, time: .shortened)
    }
}

struct KitePreviewEmptyPane: View {
    let onShowAgent: () -> Void
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 12) {
            KitePreviewHeader(onShowAgent: onShowAgent, onClose: onClose)

            Spacer(minLength: 0)

            VStack(spacing: 10) {
                ZStack {
                    Circle()
                        .fill(Color.primary.opacity(0.045))
                        .frame(width: 58, height: 58)

                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 23, weight: .light))
                        .foregroundStyle(.tertiary)
                }

                Text("选择一个项目")
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundStyle(.secondary)

                Text("在最后一栏选择文件后，这里会显示预览。")
                    .font(.system(size: 10.5))
                    .foregroundStyle(.tertiary)
                    .multilineTextAlignment(.center)
            }
            .padding(.horizontal, 20)

            Spacer(minLength: 0)
        }
        .padding(12)
        .frame(width: KiteTheme.previewWidth)
        .frame(maxHeight: .infinity)
        .kiteGlass(.panel, cornerRadius: KiteTheme.panelRadius)
    }
}

private struct KitePreviewHeader: View {
    var model: KiteModel? = nil
    var entry: BrowserEntry? = nil
    var onCopy: (() -> Void)?
    let onShowAgent: () -> Void
    let onClose: () -> Void

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: "rectangle.righthalf.inset.filled")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)

            KiteRightPaneTabs(
                mode: .preview,
                onPreview: {},
                onAgent: onShowAgent
            )

            Spacer()

            if let onCopy {
                KiteToolbarIconButton(
                    systemName: "doc.on.doc",
                    title: "复制预览信息",
                    action: onCopy
                )
            }

            if let model, let entry {
                Menu {
                    KiteContextMenuView(model: model, target: .preview(entry))
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 22, height: 22)
                        .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .help("更多预览选项")
                .accessibilityLabel("更多预览选项")
            }

            KiteToolbarIconButton(
                systemName: "xmark",
                title: "关闭预览",
                action: onClose
            )
            .scaleEffect(0.9)
        }
        .padding(.leading, 2)
    }
}

private struct KitePreviewAction: View {
    let title: String
    let systemImage: String
    var prominent = false
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: systemImage)
                .font(.system(size: 11.5, weight: .medium))
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 10)
                .frame(height: 32)
                .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        }
        .buttonStyle(.plain)
        .foregroundStyle(prominent ? Color.white : Color.primary)
        .background {
            if prominent {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .kiteGlass(.prominent, cornerRadius: 10)
            } else {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(Color.primary.opacity(isHovering ? 0.075 : 0.045))
            }
        }
        .onHover { isHovering = $0 }
        .help(title)
        .accessibilityLabel(title)
    }
}

private struct KiteVcsLabel: View {
    let text: String
    let systemImage: String

    var body: some View {
        Label(text, systemImage: systemImage)
            .font(.system(size: 9.5, weight: .medium))
            .foregroundStyle(.secondary)
            .lineLimit(1)
    }
}

private struct KiteMetadataRow: View {
    let label: String
    let value: String
    var selectable = false
    var wraps = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(label)
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
                .frame(width: 52, alignment: .leading)

            Group {
                if selectable {
                    Text(value).textSelection(.enabled)
                } else {
                    Text(value)
                }
            }
            .font(.system(size: 11.5))
            .foregroundStyle(.secondary)
            .lineLimit(wraps ? nil : 2)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 7)
    }
}

private struct KiteMetadataDivider: View {
    var body: some View {
        Rectangle()
            .fill(Color.primary.opacity(0.055))
            .frame(height: 0.5)
            .padding(.leading, 62)
    }
}

struct KiteQuickLookPreview: NSViewRepresentable {
    let url: URL

    func makeNSView(context: Context) -> QLPreviewView {
        let view = QLPreviewView(frame: .zero, style: .normal)!
        view.previewItem = url as NSURL
        return view
    }

    func updateNSView(_ view: QLPreviewView, context: Context) {
        view.previewItem = url as NSURL
    }
}