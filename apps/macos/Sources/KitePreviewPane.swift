import AppKit
import QuickLookUI
import SwiftUI

@MainActor
final class KitePreviewContentModel: ObservableObject {
    @Published private(set) var inspection: KitePreviewInspection?
    @Published private(set) var image: NSImage?
    @Published private(set) var metadata: KiteInspectorMetadata?
    @Published private(set) var gitSummary: GitPathSummaryDto?
    @Published private(set) var loading = false
    @Published private(set) var errorMessage: String?
    private var generation: UInt64 = 0

    var canEdit: Bool {
        inspection?.descriptor.canEdit == true
    }

    func load(capability: KiteCapabilityClient, entry: BrowserEntry) {
        generation &+= 1
        let generation = generation
        let path = entry.path
        let isDirectory = entry.isDirectory
        let kindLabel = entry.kindLabel
        let size = entry.size
        let modifiedUnixMs = entry.modifiedUnixMs
        loading = true
        inspection = nil
        image = nil
        metadata = nil
        errorMessage = nil

        let metadataTask = Task.detached(priority: .utility) {
            KiteInspectorMetadataReader.read(
                path: path,
                isDirectory: isDirectory,
                fallbackKind: kindLabel,
                fallbackSize: size,
                fallbackModifiedUnixMs: modifiedUnixMs
            )
        }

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
                let metadata = await metadataTask.value
                guard let self, self.generation == generation else { return }
                self.inspection = inspection
                self.metadata = metadata
                if let encoded = inspection.imagePNGBase64,
                   let data = Data(base64Encoded: encoded) {
                    self.image = NSImage(data: data)
                }
                self.loading = false
            } catch {
                let metadata = await metadataTask.value
                guard let self, self.generation == generation else { return }
                self.inspection = nil
                self.image = nil
                self.metadata = metadata
                self.errorMessage = error.localizedDescription
                self.loading = false
            }
        }
    }

    func loadGit(model: KiteModel, entry: BrowserEntry) async {
        guard entry.gitStatus != nil || model.isGitAvailable(forEntryPath: entry.path) else {
            gitSummary = nil
            return
        }
        let summary = await model.gitPathSummary(path: entry.path)
        guard !Task.isCancelled else { return }
        gitSummary = summary
    }
}

@MainActor
struct KitePreviewPane: View {
    @ObservedObject var model: KiteModel
    let entry: BrowserEntry
    let onShowAgent: () -> Void
    let onClose: () -> Void
    @StateObject private var content = KitePreviewContentModel()
    @ObservedObject private var openWithCatalog = KiteOpenWithCatalogCache.shared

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
        VStack(spacing: 10) {
            header

            ScrollView {
                VStack(alignment: .leading, spacing: 11) {
                    previewSurface
                    identity
                    actionRow
                    metadata
                }
                .padding(.bottom, 4)
            }
            .scrollIndicators(.hidden)
        }
        .padding(10)
        .frame(width: KiteTheme.previewWidth)
        .frame(maxHeight: .infinity)
        .kiteGlass(.panel, cornerRadius: KiteTheme.panelRadius)
        .task(id: "\(entry.path):\(entry.modifiedUnixMs ?? 0)") {
            content.load(capability: model.capability, entry: entry)
        }
        .task(id: entry.path) {
            await content.loadGit(model: model, entry: entry)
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
                        .font(.system(size: 11.2, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(9)
                }
            } else if content.loading {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                KiteQuickLookPreview(url: URL(fileURLWithPath: entry.path))
            }
        }
        .frame(height: 208)
        .background(Color(nsColor: .controlBackgroundColor).opacity(0.46))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Color.white.opacity(0.09), lineWidth: 0.5)
        }
    }

    private var identity: some View {
        HStack(alignment: .top, spacing: 9) {
            KiteFileIcon(path: entry.path, isDirectory: entry.isDirectory, size: 32)

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(entry.name)
                        .font(.system(size: 14, weight: .semibold))
                        .lineLimit(2)
                        .truncationMode(.middle)
                        .textSelection(.enabled)

                    if let gitState {
                        KitePreviewGitBadge(state: gitState)
                    }
                }

                if let svn = entry.svnStatus {
                    Text(svn)
                        .font(.system(size: 9.5, weight: .medium))
                        .foregroundStyle(.secondary)
                        .help("SVN · \(svn)")
                }
            }

            Spacer(minLength: 0)
        }
    }

    private var actionRow: some View {
        HStack(spacing: KiteInspectorActionPolicy.buttonSpacing) {
            Button(action: openPrimaryTarget) {
                KitePreviewActionGlyph(
                    systemImage: primaryOpenSystemImage,
                    prominent: true
                )
            }
            .buttonStyle(.plain)
            .help(primaryOpenTitle)
            .accessibilityLabel(primaryOpenTitle)

            openWithControl

            Button {
                KiteInspectorWindowRouter.showProperties(
                    path: entry.path,
                    name: entry.name,
                    isDirectory: entry.isDirectory,
                    fallbackKind: entry.kindLabel,
                    metadata: content.metadata
                )
            } label: {
                KitePreviewActionGlyph(systemImage: "info.circle")
            }
            .buttonStyle(.plain)
            .help(entry.isDirectory ? "打开目录属性" : "显示文件属性")
            .accessibilityLabel(entry.isDirectory ? "打开目录属性" : "显示文件属性")
        }
        .frame(maxWidth: .infinity, alignment: .center)
        .padding(.vertical, 1)
    }

    @ViewBuilder
    private var openWithControl: some View {
        if entry.isDirectory {
            Button {} label: {
                KitePreviewActionGlyph(systemImage: "square.grid.2x2", disabled: true)
            }
            .buttonStyle(.plain)
            .disabled(true)
            .help("文件夹不支持外部应用")
            .accessibilityLabel("打开方式不可用")
        } else {
            let catalog = openWithCatalog.catalog(for: entry.path)
            Menu {
                if catalog.state == .loading {
                    Button("正在查找应用…") {}
                        .disabled(true)
                } else if catalog.applications.isEmpty {
                    Button("没有可用的应用") {}
                        .disabled(true)
                } else {
                    ForEach(catalog.applications, id: \.applicationID) { application in
                        Button {
                            launchOpenWith(application)
                        } label: {
                            Label(
                                application.isDefault
                                    ? "\(application.displayName)（默认）"
                                    : application.displayName,
                                systemImage: application.isDefault ? "checkmark.circle" : "app"
                            )
                        }
                        .disabled(!application.isAvailable)
                    }
                }
                Divider()
                Button("选择其他应用…") {
                    KiteOpenWithLauncher.chooseAndLaunch(path: entry.path) { error in
                        if let error {
                            model.errorMessage = error.localizedDescription
                        }
                    }
                }
            } label: {
                KitePreviewActionGlyph(systemImage: "square.grid.2x2")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("打开方式")
            .accessibilityLabel("打开方式")
        }
    }

    private var metadata: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("信息")
                .font(.system(size: 9.5, weight: .semibold))
                .foregroundStyle(.tertiary)
                .textCase(.uppercase)
                .tracking(0.7)
                .padding(.horizontal, 1)

            VStack(spacing: 0) {
                KiteMetadataRow(label: "类型", value: typeDescription)
                KiteMetadataDivider()
                KiteMetadataRow(
                    label: "大小",
                    value: sizeDescription,
                    monospaced: true
                )
                KiteMetadataDivider()
                KiteMetadataRow(label: "创建时间", value: createdDescription)
                KiteMetadataDivider()
                KiteMetadataRow(label: "修改时间", value: modifiedDescription)
                KiteMetadataDivider()
                KiteMetadataRow(
                    label: "位置",
                    value: locationDescription,
                    selectable: true,
                    monospaced: true
                )
                KiteMetadataDivider()
                KiteMetadataRow(label: "编码", value: encodingDescription)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 1)
            .background(
                Color(nsColor: .controlBackgroundColor).opacity(0.20),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.055), lineWidth: 0.5)
            }
        }
    }

    private var primaryOpenSystemImage: String {
        switch KiteInspectorRouting.openRoute(path: entry.path, isDirectory: entry.isDirectory) {
        case .browseDirectory: return "folder"
        case .document: return "doc.text"
        case .mindmap: return "point.3.connected.trianglepath.dotted"
        case .systemDefault: return "arrow.up.forward.app"
        }
    }

    private var primaryOpenTitle: String {
        switch KiteInspectorRouting.openRoute(path: entry.path, isDirectory: entry.isDirectory) {
        case .browseDirectory: return "打开文件夹"
        case .document: return "用 Document 打开"
        case .mindmap: return "用 Mindmap 打开"
        case .systemDefault: return "使用默认应用打开"
        }
    }

    private func openPrimaryTarget() {
        switch KiteInspectorRouting.openRoute(path: entry.path, isDirectory: entry.isDirectory) {
        case .browseDirectory:
            model.loadRoot(entry.path)
        case .document:
            if !KiteInteractionV2Integration.shared.openDocument(path: entry.path) {
                KitePlatform.openTextEditor(entry.path)
            }
        case .mindmap:
            KiteMindmapWindowController.open(path: entry.path)
        case .systemDefault:
            KitePlatform.open(entry.path)
        }
    }

    private func launchOpenWith(_ application: KiteOpenWithApplication) {
        openWithCatalog.recordUse(path: entry.path, applicationID: application.applicationID)
        KiteOpenWithLauncher.launch(
            path: entry.path,
            applicationID: application.applicationID
        ) { error in
            if let error {
                model.errorMessage = error.localizedDescription
            }
        }
    }

    private var gitState: KitePreviewGitState? {
        KitePreviewGitState(entry: entry, summary: content.gitSummary)
    }

    private var typeDescription: String {
        content.metadata?.typeDescription ?? entry.kindLabel
    }

    private var sizeDescription: String {
        if entry.isDirectory { return "—" }
        return KiteInspectorMetadataFormatter.size(
            content.metadata?.sizeBytes ?? entry.size
        )
    }

    private var createdDescription: String {
        KiteInspectorMetadataFormatter.date(content.metadata?.createdAt)
    }

    private var modifiedDescription: String {
        if let modifiedAt = content.metadata?.modifiedAt {
            return KiteInspectorMetadataFormatter.date(modifiedAt)
        }
        let fallback = entry.modifiedUnixMs.map {
            Date(timeIntervalSince1970: TimeInterval($0) / 1_000)
        }
        return KiteInspectorMetadataFormatter.date(fallback)
    }

    private var locationDescription: String {
        content.metadata?.location ?? KiteInspectorMetadataFormatter.location(for: entry.path)
    }

    private var encodingDescription: String {
        content.metadata?.encoding ?? (content.loading ? "读取中…" : "—")
    }

    private var previewInfoText: String {
        [
            "名称：\(entry.name)",
            "类型：\(typeDescription)",
            "大小：\(sizeDescription)",
            "创建时间：\(createdDescription)",
            "修改时间：\(modifiedDescription)",
            "位置：\(locationDescription)",
            "编码：\(encodingDescription)"
        ].joined(separator: "\n")
    }
}

private struct KitePreviewGitState {
    let label: String
    let code: String
    let detail: String

    init?(entry: BrowserEntry, summary: GitPathSummaryDto?) {
        let raw = entry.gitStatus
            ?? summary?.unstagedStatus
            ?? summary?.stagedStatus
            ?? (summary?.ignored == true ? "已忽略 (!)" : nil)
        guard let raw else { return nil }
        self.label = raw.components(separatedBy: " (").first ?? raw
        if let open = raw.lastIndex(of: "("),
           let close = raw.lastIndex(of: ")"),
           open < close {
            self.code = String(raw[raw.index(after: open)..<close])
        } else {
            self.code = String(raw.prefix(1))
        }

        var parts = ["Git"]
        if let summary {
            if let branch = summary.branch {
                parts.append(branch)
            }
            if let operation = summary.operation {
                parts.append(operation)
            }
            if let staged = summary.stagedStatus {
                parts.append("已暂存 \(staged)")
            }
            if let unstaged = summary.unstagedStatus {
                parts.append("工作区 \(unstaged)")
            }
            if summary.ignored {
                parts.append("已忽略")
            }
            if summary.stagedStatus == nil,
               summary.unstagedStatus == nil,
               !summary.ignored {
                parts.append("工作区无改动")
            }
            if summary.linesAdded > 0 || summary.linesRemoved > 0 {
                parts.append("+\(summary.linesAdded) −\(summary.linesRemoved)")
            }
        } else {
            parts.append(raw)
        }
        self.detail = parts.joined(separator: " · ")
    }
}

struct KiteInspectorSelectionType: Identifiable, Equatable {
    let label: String
    let count: Int
    let size: UInt64

    var id: String { label }
}

struct KiteInspectorSelectionSummary: Equatable {
    let count: Int
    let fileCount: Int
    let directoryCount: Int
    let totalSize: UInt64
    let types: [KiteInspectorSelectionType]

    init(entries: [BrowserEntry]) {
        count = entries.count
        fileCount = entries.filter { !$0.isDirectory }.count
        directoryCount = entries.filter(\.isDirectory).count
        totalSize = entries.reduce(UInt64(0)) { total, entry in
            total &+ (entry.isDirectory ? 0 : entry.size)
        }

        let grouped = Dictionary(grouping: entries) { entry in
            entry.isDirectory ? "文件夹" : entry.kindLabel
        }
        types = grouped.map { label, entries in
            KiteInspectorSelectionType(
                label: label.isEmpty ? "其他" : label,
                count: entries.count,
                size: entries.reduce(UInt64(0)) { $0 &+ $1.size }
            )
        }
        .sorted {
            if $0.count != $1.count { return $0.count > $1.count }
            if $0.size != $1.size { return $0.size > $1.size }
            return $0.label.localizedStandardCompare($1.label) == .orderedAscending
        }
    }
}

struct KiteMultiSelectionPreviewPane: View {
    @ObservedObject var model: KiteModel
    let entries: [BrowserEntry]
    let onShowAgent: () -> Void
    let onClose: () -> Void

    private var summary: KiteInspectorSelectionSummary {
        KiteInspectorSelectionSummary(entries: entries)
    }

    var body: some View {
        VStack(spacing: 10) {
            header

            ScrollView {
                VStack(alignment: .leading, spacing: 11) {
                    summaryCard
                    actionRow
                    typeDistribution
                }
                .padding(.bottom, 4)
            }
            .scrollIndicators(.hidden)
        }
        .padding(10)
        .frame(width: KiteTheme.previewWidth)
        .frame(maxHeight: .infinity)
        .kiteGlass(.panel, cornerRadius: KiteTheme.panelRadius)
        .contextMenu {
            KiteContextMenuView(
                model: model,
                target: .multiSelection(entries, surface: .browserList)
            )
        }
    }

    private var header: some View {
        HStack(spacing: 7) {
            Image(systemName: "square.stack.3d.up.fill")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)

            KiteRightPaneTabs(
                mode: .preview,
                onPreview: {},
                onAgent: onShowAgent
            )

            Spacer(minLength: 4)

            Menu {
                KiteContextMenuView(
                    model: model,
                    target: .multiSelection(entries, surface: .browserList)
                )
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: 11, weight: .semibold))
                    .frame(width: 22, height: 22)
                    .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("更多多选操作")
            .accessibilityLabel("更多多选操作")

            KiteToolbarIconButton(
                systemName: "xmark",
                title: "关闭预览",
                action: onClose
            )
            .scaleEffect(0.9)
        }
        .padding(.leading, 2)
    }

    private var summaryCard: some View {
        HStack(spacing: 0) {
            summaryMetric(
                value: "\(summary.count)",
                label: "项目",
                systemImage: "square.stack.3d.up"
            )
            summaryDivider
            summaryMetric(
                value: KiteInspectorMetadataFormatter.size(summary.totalSize),
                label: "文件大小",
                systemImage: "internaldrive"
            )
            summaryDivider
            summaryMetric(
                value: "\(summary.fileCount) / \(summary.directoryCount)",
                label: "文件 / 文件夹",
                systemImage: "doc.on.doc"
            )
        }
        .padding(.vertical, 10)
        .background(
            Color(nsColor: .controlBackgroundColor).opacity(0.24),
            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 11, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.065), lineWidth: 0.5)
        }
    }

    private var summaryDivider: some View {
        Rectangle()
            .fill(Color.primary.opacity(0.07))
            .frame(width: 0.5, height: 34)
    }

    private func summaryMetric(
        value: String,
        label: String,
        systemImage: String
    ) -> some View {
        VStack(spacing: 3) {
            Image(systemName: systemImage)
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(.tertiary)
            Text(value)
                .font(.system(size: 12, weight: .semibold, design: .rounded))
                .lineLimit(1)
                .minimumScaleFactor(0.78)
            Text(label)
                .font(.system(size: 8.5, weight: .medium))
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity)
    }

    private var actionRow: some View {
        HStack(spacing: KiteInspectorActionPolicy.buttonSpacing) {
            quickAction(
                systemImage: "eye",
                title: "快速查看第一项",
                prominent: true
            ) {
                if let first = entries.first {
                    KitePlatform.quickLook(first.path)
                }
            }
            quickAction(systemImage: "doc.on.doc", title: "拷贝所选项目") {
                model.copyFiles(entries.map(\.path))
            }
            quickAction(systemImage: "scissors", title: "剪切所选项目") {
                model.cutFiles(entries.map(\.path))
            }
            quickAction(
                systemImage: "point.topleft.down.to.point.bottomright.curvepath",
                title: "拷贝所选路径"
            ) {
                KitePlatform.copyText(entries.map(\.path).joined(separator: "\n"))
            }
            quickAction(systemImage: "folder", title: "在 Finder 中显示") {
                KitePlatform.revealInFinder(entries.map(\.path))
            }
            quickAction(systemImage: "tray.and.arrow.down", title: "加入暂存区") {
                _ = KiteInteractionV2Integration.shared.addSelectionToStaging()
            }
            quickAction(systemImage: "bubble.left.and.bubble.right", title: "询问 Agent") {
                onShowAgent()
            }
        }
        .frame(maxWidth: .infinity, alignment: .center)
        .padding(.vertical, 1)
    }

    private func quickAction(
        systemImage: String,
        title: String,
        prominent: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            KitePreviewActionGlyph(systemImage: systemImage, prominent: prominent)
        }
        .buttonStyle(.plain)
        .help(title)
        .accessibilityLabel(title)
    }

    private var typeDistribution: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack {
                Text("类型分布")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .textCase(.uppercase)
                Spacer()
                Text("\(summary.types.count) 类")
                    .font(.system(size: 9, weight: .medium))
                    .foregroundStyle(.tertiary)
            }

            VStack(spacing: 5) {
                ForEach(Array(summary.types.prefix(6))) { type in
                    typeRow(type)
                }
                if summary.types.count > 6 {
                    Text("另有 \(summary.types.count - 6) 类")
                        .font(.system(size: 9))
                        .foregroundStyle(.tertiary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.leading, 2)
                }
            }
            .padding(8)
            .background(
                Color(nsColor: .controlBackgroundColor).opacity(0.18),
                in: RoundedRectangle(cornerRadius: 9, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.05), lineWidth: 0.5)
            }
        }
    }

    private func typeRow(_ type: KiteInspectorSelectionType) -> some View {
        let share = summary.count > 0
            ? CGFloat(type.count) / CGFloat(summary.count)
            : 0
        return VStack(spacing: 3) {
            HStack(spacing: 6) {
                Text(type.label)
                    .font(.system(size: 10, weight: .medium))
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text("\(type.count)")
                    .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.secondary)
                Text(KiteInspectorMetadataFormatter.size(type.size))
                    .font(.system(size: 8.5, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                    .frame(minWidth: 54, alignment: .trailing)
            }
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(Color.primary.opacity(0.055))
                    Capsule()
                        .fill(Color.accentColor.opacity(0.68))
                        .frame(width: max(2, proxy.size.width * share))
                }
            }
            .frame(height: 3)
        }
        .frame(height: 20)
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

private struct KitePreviewActionGlyph: View {
    let systemImage: String
    var prominent = false
    var disabled = false
    @State private var isHovering = false

    var body: some View {
        Image(systemName: systemImage)
            .font(.system(size: 11.5, weight: .semibold))
            .foregroundStyle(
                disabled
                    ? Color.secondary.opacity(0.42)
                    : (prominent ? Color.white : Color.primary.opacity(0.82))
            )
            .frame(
                width: KiteInspectorActionPolicy.buttonSize,
                height: KiteInspectorActionPolicy.buttonSize
            )
            .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .background {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(backgroundColor)
            }
            .overlay {
                if prominent {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(Color.white.opacity(0.12), lineWidth: 0.5)
                }
            }
            .onHover { hovering in
                guard !disabled else { return }
                isHovering = hovering
            }
    }

    private var backgroundColor: Color {
        if disabled {
            return Color.primary.opacity(0.025)
        }
        if prominent {
            return Color.accentColor.opacity(isHovering ? 0.94 : 0.82)
        }
        return Color.primary.opacity(isHovering ? 0.10 : 0.055)
    }
}

private struct KitePreviewGitBadge: View {
    let state: KitePreviewGitState

    var body: some View {
        HStack(spacing: 4) {
            Circle()
                .fill(color)
                .frame(width: 5, height: 5)
            Text(state.label)
                .lineLimit(1)
        }
        .font(.system(size: 9, weight: .semibold))
        .foregroundStyle(color)
        .padding(.horizontal, 6)
        .frame(height: 18)
        .background(color.opacity(0.10), in: Capsule())
        .overlay {
            Capsule()
                .strokeBorder(color.opacity(0.18), lineWidth: 0.5)
        }
        .help(state.detail)
        .accessibilityLabel(state.detail)
    }

    private var color: Color {
        switch state.code {
        case "C", "!", "D": return .red
        case "R", "A": return .green
        case "P", "M": return .orange
        case "?": return .cyan
        case "X": return .gray
        default: return .secondary
        }
    }
}

private struct KiteMetadataRow: View {
    let label: String
    let value: String
    var selectable = false
    var monospaced = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 9) {
            Text(label)
                .font(.system(size: 9.8))
                .foregroundStyle(.tertiary)
                .frame(width: 54, alignment: .leading)

            Group {
                if selectable {
                    Text(value).textSelection(.enabled)
                } else {
                    Text(value)
                }
            }
            .font(.system(
                size: monospaced ? 9.7 : 10.7,
                design: monospaced ? .monospaced : .default
            ))
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.middle)
            .frame(maxWidth: .infinity, alignment: .trailing)
            .help(value)
        }
        .frame(height: 25)
    }
}

private struct KiteMetadataDivider: View {
    var body: some View {
        Rectangle()
            .fill(Color.primary.opacity(0.045))
            .frame(height: 0.5)
            .padding(.leading, 63)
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
