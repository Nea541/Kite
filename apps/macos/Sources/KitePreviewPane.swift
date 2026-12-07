import AppKit
import QuickLookUI
import SwiftUI

struct KitePreviewPane: View {
    @ObservedObject var model: KiteModel
    let entry: BrowserEntry
    let onClose: () -> Void
    @State private var gitSummary: GitPreviewSummaryDto?
    @State private var gitSummaryEntryPath: String?

    var body: some View {
        VStack(spacing: 12) {
            header

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    previewSurface
                    gitSummarySection
                    identity
                    actionGrid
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
        .task(id: entry.path) {
            await loadGitSummary()
        }
    }

    private var header: some View {
        KitePreviewHeader(
            onCopy: {
                KitePlatform.copyText(previewInfoText)
            },
            onClose: onClose
        )
    }

    private var previewSurface: some View {
        KiteQuickLookPreview(url: URL(fileURLWithPath: entry.path))
            .frame(height: 224)
            .background(Color(nsColor: .controlBackgroundColor).opacity(0.55))
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(Color.white.opacity(0.10), lineWidth: 0.5)
            }
    }

    @ViewBuilder
    private var gitSummarySection: some View {
        if gitSummaryEntryPath == entry.path, let summary = gitSummary {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.triangle.branch")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)

                    Text(summary.branch.isEmpty ? "Git" : summary.branch)
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(Color.accentColor.opacity(0.11), in: Capsule())
                        .lineLimit(1)

                    Spacer(minLength: 0)

                    Text("+\(summary.addedLines)")
                        .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.green)
                    Text("-\(summary.deletedLines)")
                        .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.red)
                }

                HStack(spacing: 5) {
                    Text(upstreamLabel(for: summary))
                        .font(.system(size: 9.5, design: .rounded))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)

                    if let operation = summary.operation {
                        Text(operationLabel(operation))
                            .font(.system(size: 9.5, weight: .semibold))
                            .foregroundStyle(.orange)
                            .lineLimit(1)
                    }

                    Spacer(minLength: 0)
                }

                if summary.isDirectory {
                    gitChangeSummary(for: summary)
                        .font(.system(size: 9.5, design: .rounded))
                        .lineLimit(2)
                } else {
                    HStack(spacing: 5) {
                        gitFileStatusPills(for: summary)
                        Spacer(minLength: 0)
                    }
                }

                if let commit = summary.lastCommit {
                    VStack(alignment: .leading, spacing: 1) {
                        HStack(spacing: 5) {
                            Image(systemName: "clock")
                                .font(.system(size: 8.5, weight: .semibold))
                                .foregroundStyle(.tertiary)
                            Text(commit.subject)
                                .font(.system(size: 10.5, weight: .medium))
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                        Text("\(commit.author) · \(formattedGitDate(commit.timestampUnixMs)) · \(commit.shortHash)")
                            .font(.system(size: 9.5, design: .rounded))
                            .foregroundStyle(.tertiary)
                            .lineLimit(1)
                            .padding(.leading, 13)
                    }
                } else {
                    Text("此路径尚无提交")
                        .font(.system(size: 9.5))
                        .foregroundStyle(.tertiary)
                }

                Text(summary.repoRoot)
                    .font(.system(size: 9.5, design: .monospaced))
                    .foregroundStyle(.quaternary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(summary.repoRoot)
            }
            .padding(10)
            .background(
                Color(nsColor: .controlBackgroundColor).opacity(0.25),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.06), lineWidth: 0.5)
            }
            .transition(.opacity.combined(with: .move(edge: .top)))
            .accessibilityElement(children: .combine)
            .accessibilityLabel("Git \(summary.branch)，\(upstreamLabel(for: summary))")
        }
    }

    @ViewBuilder
    private func gitFileStatusPills(for summary: GitPreviewSummaryDto) -> some View {
        if let staged = summary.stagedStatus,
           let badge = KiteVcsBadge(value: staged, isSvn: false) {
            KiteGitStatusPill(label: "暂存", badge: badge)
        }
        if let unstaged = summary.unstagedStatus,
           let badge = KiteVcsBadge(value: unstaged, isSvn: false) {
            KiteGitStatusPill(label: "工作区", badge: badge)
        }
        if summary.stagedStatus == nil && summary.unstagedStatus == nil {
            Text("工作区干净")
                .font(.system(size: 9.5))
                .foregroundStyle(.tertiary)
        }
    }

    private func gitChangeSummary(for summary: GitPreviewSummaryDto) -> Text {
        var parts: [Text] = []
        if summary.changes.modified > 0 {
            parts.append(Text("修改 \(summary.changes.modified)").foregroundColor(.orange))
        }
        if summary.changes.added > 0 {
            parts.append(Text("新增 \(summary.changes.added)").foregroundColor(.green))
        }
        if summary.changes.deleted > 0 {
            parts.append(Text("删除 \(summary.changes.deleted)").foregroundColor(.red))
        }
        if summary.changes.renamed > 0 {
            parts.append(Text("重命名 \(summary.changes.renamed)").foregroundColor(.green))
        }
        if summary.changes.untracked > 0 {
            parts.append(Text("未跟踪 \(summary.changes.untracked)").foregroundColor(.cyan))
        }
        if summary.changes.conflicted > 0 {
            parts.append(Text("冲突 \(summary.changes.conflicted)").foregroundColor(.red))
        }
        guard !parts.isEmpty else {
            return Text("工作区干净").foregroundColor(.secondary)
        }
        return parts.enumerated().reduce(Text("")) { result, item in
            let separator = item.offset == 0 ? Text("") : Text("  ")
            return result + separator + item.element
        }
    }

    private func upstreamLabel(for summary: GitPreviewSummaryDto) -> String {
        guard let upstream = summary.upstream, !upstream.isEmpty else {
            return "未设置上游"
        }
        return "\(upstream)  ↑\(summary.ahead) ↓\(summary.behind)"
    }

    private func operationLabel(_ operation: String) -> String {
        let label: String
        switch operation {
        case "rebase": label = "Rebase"
        case "merge": label = "Merge"
        case "cherry-pick": label = "Cherry-pick"
        case "revert": label = "Revert"
        case "bisect": label = "Bisect"
        default: label = operation
        }
        return "\(label) 进行中"
    }

    @MainActor
    private func loadGitSummary() async {
        gitSummaryEntryPath = entry.path
        gitSummary = nil
        let summary = await model.gitPreviewSummary(for: entry.path)
        guard !Task.isCancelled else { return }
        gitSummary = summary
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
            KitePreviewAction(title: "打开", systemImage: "arrow.up.forward.app", prominent: true) {
                KitePlatform.open(entry.path)
            }

            KitePreviewAction(title: "快速查看", systemImage: "eye") {
                KitePlatform.quickLook(entry.path)
            }

            if KitePlatform.isEditableTextFile(entry.path) {
                KitePreviewAction(
                    title: KitePlatform.isMarkdownFile(entry.path) ? "编辑与预览" : "编辑",
                    systemImage: "square.and.pencil"
                ) {
                    KitePlatform.openTextEditor(entry.path)
                }
            } else {
                KitePreviewAction(title: "分享", systemImage: "square.and.arrow.up") {
                    KitePlatform.share(entry.path)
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
        if gitSummaryEntryPath == entry.path, let summary = gitSummary {
            lines.append("Git 分支：\(summary.branch)")
            lines.append("Git 上游：\(upstreamLabel(for: summary))")
            if let staged = summary.stagedStatus {
                lines.append("Git 暂存：\(staged)")
            }
            if let unstaged = summary.unstagedStatus {
                lines.append("Git 工作区：\(unstaged)")
            }
            if let commit = summary.lastCommit {
                lines.append(
                    "最近提交：\(commit.shortHash) \(commit.author) "
                        + "\(formattedGitDate(commit.timestampUnixMs)) \(commit.subject)"
                )
            }
            lines.append("Git 差异：+\(summary.addedLines) -\(summary.deletedLines)")
            lines.append("Git 仓库：\(summary.repoRoot)")
        }
        if let svn = entry.svnStatus {
            lines.append("SVN：\(svn)")
        }
        return lines.joined(separator: "\n")
    }

    private func formattedGitDate(_ unixMs: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(unixMs) / 1_000)
        return date.formatted(date: .abbreviated, time: .shortened)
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
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 12) {
            KitePreviewHeader(onClose: onClose)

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
    var onCopy: (() -> Void)?
    let onClose: () -> Void

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: "rectangle.righthalf.inset.filled")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)

            Text("预览")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)

            Spacer()

            if let onCopy {
                KiteToolbarIconButton(
                    systemName: "doc.on.doc",
                    title: "复制预览信息",
                    action: onCopy
                )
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

private struct KiteGitStatusPill: View {
    let label: String
    let badge: KiteVcsBadge

    var body: some View {
        HStack(spacing: 3) {
            Text(badge.code)
                .fontWeight(.semibold)
                .foregroundStyle(badge.color)
            Text(label)
                .foregroundStyle(.secondary)
        }
        .font(.system(size: 9.5))
        .padding(.horizontal, 7)
        .padding(.vertical, 2)
        .background(badge.color.opacity(0.11), in: Capsule())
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
