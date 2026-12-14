import AppKit
import SwiftUI
import UniformTypeIdentifiers

enum KiteExtensionWorkspaceDropPolicy {
    static var acceptedContentTypes: [UTType] {
        [
            KiteFileDragProvider.contentType,
            .fileURL,
            .url
        ]
    }

    static func loadPaths(from providers: [NSItemProvider]) async -> [String] {
        guard !providers.isEmpty else { return [] }
        var orderedPaths = Array<[String]>(repeating: [], count: providers.count)
        let resultLock = NSLock()
        let group = DispatchGroup()

        for (index, provider) in providers.enumerated() {
            group.enter()
            if provider.hasItemConformingToTypeIdentifier(
                KiteFileDragProvider.contentType.identifier
            ) {
                KiteFileDragProvider.loadInternalPaths(from: provider) { paths in
                    resultLock.lock()
                    orderedPaths[index] = paths ?? []
                    resultLock.unlock()
                    group.leave()
                }
            } else if provider.hasItemConformingToTypeIdentifier(
                UTType.fileURL.identifier
            ) {
                loadPath(
                    from: provider,
                    typeIdentifier: UTType.fileURL.identifier
                ) { path in
                    resultLock.lock()
                    orderedPaths[index] = path.map { [$0] } ?? []
                    resultLock.unlock()
                    group.leave()
                }
            } else if provider.hasItemConformingToTypeIdentifier(
                UTType.url.identifier
            ) {
                loadPath(
                    from: provider,
                    typeIdentifier: UTType.url.identifier
                ) { path in
                    resultLock.lock()
                    orderedPaths[index] = path.map { [$0] } ?? []
                    resultLock.unlock()
                    group.leave()
                }
            } else {
                group.leave()
            }
        }

        return await withCheckedContinuation {
            (continuation: CheckedContinuation<[String], Never>) in
            group.notify(queue: .main) {
                var seen = Set<String>()
                let paths = orderedPaths.flatMap { $0 }.filter {
                    seen.insert($0).inserted
                }
                continuation.resume(returning: paths)
            }
        }
    }

    private static func loadPath(
        from provider: NSItemProvider,
        typeIdentifier: String,
        completion: @escaping (String?) -> Void
    ) {
        provider.loadItem(forTypeIdentifier: typeIdentifier, options: nil) { item, _ in
            if let url = item as? URL {
                completion(url.standardizedFileURL.path)
            } else if let url = item as? NSURL {
                completion((url as URL).standardizedFileURL.path)
            } else if let data = item as? Data,
                      let url = URL(dataRepresentation: data, relativeTo: nil) {
                completion(url.standardizedFileURL.path)
            } else if let string = item as? String {
                completion(
                    URL(fileURLWithPath: (string as NSString).expandingTildeInPath)
                        .standardizedFileURL.path
                )
            } else {
                completion(nil)
            }
        }
    }
}

struct KiteExtensionWorkspaceView: View {
    @ObservedObject var model: KiteExtensionWorkspaceModel
    @State private var isDropTargeted = false

    var body: some View {
        Group {
            if model.isExpanded {
                column
                    .transition(.opacity)
            }
        }
        .frame(width: model.effectiveWidth, alignment: .trailing)
        .clipped()
        .animation(KiteWorkspaceExpansionMotion.animation, value: model.isExpanded)
    }

    private var column: some View {
        VStack(spacing: 0) {
            header
            Divider()
            content
            if model.hasItems {
                Divider()
                bulkActions
            }
        }
        .frame(width: KiteExtensionWorkspaceMetrics.idealWidth)
        .frame(maxHeight: .infinity, alignment: .topLeading)
        .background {
            KiteNavigationSurface()
        }
        .overlay(alignment: .trailing) {
            Rectangle()
                .fill(Color(nsColor: .separatorColor).opacity(0.65))
                .frame(width: 0.5)
        }
        .overlay {
            if isDropTargeted {
                RoundedRectangle(
                    cornerRadius: KiteExtensionWorkspaceMetrics.cornerRadius,
                    style: .continuous
                )
                .strokeBorder(Color.accentColor, lineWidth: 1)
                .padding(2)
                .allowsHitTesting(false)
            }
        }
        .kiteExtensionWorkspaceDropTarget(for: model, isTargeted: $isDropTargeted)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("extension.workspace")
        .accessibilityLabel("暂存扩展工作区")
    }

    private var header: some View {
        HStack(spacing: 5) {
            Image(systemName: model.systemImage)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(width: 16)

            Text(model.title)
                .font(.system(size: 11, weight: .semibold))
                .lineLimit(1)

            Text(String(model.count))
                .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 5)
                .padding(.vertical, 1)
                .background(Color.primary.opacity(0.06), in: Capsule())

            Spacer(minLength: 0)

            Button {
                model.addCurrentSelection()
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 10.5, weight: .semibold))
                    .frame(width: 25, height: 25)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!model.canAddCurrentSelection || model.isBusy)
            .help("添加当前选择")
            .accessibilityLabel("添加当前选择")
            .accessibilityIdentifier("extension.staging.add")

            Button {
                model.collapse()
            } label: {
                Image(systemName: "chevron.left")
                    .font(.system(size: 10, weight: .semibold))
                    .frame(width: 25, height: 25)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("收起扩展工作区")
            .accessibilityLabel("收起扩展工作区")
            .accessibilityIdentifier("extension.workspace.collapse")
        }
        .padding(.horizontal, 6)
        .frame(height: 40)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.07))
                .frame(height: 0.5)
        }
    }

    @ViewBuilder
    private var content: some View {
        if model.hasItems {
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(model.items) { item in
                        KiteExtensionWorkspaceRow(
                            item: item,
                            isBusy: model.isBusy,
                            remove: { model.remove(id: item.id) }
                        )
                    }
                }
                .padding(6)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .accessibilityIdentifier("extension.staging.items")
        } else {
            emptyState
        }
    }

    private var emptyState: some View {
        VStack(spacing: 6) {
            Image(systemName: isDropTargeted ? "tray.and.arrow.down.fill" : "tray")
                .font(.system(size: 20, weight: .light))
                .foregroundStyle(isDropTargeted ? Color.accentColor : Color.secondary)

            Text(isDropTargeted ? "松开以加入暂存" : "暂无暂存项目")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)

            Text("拖入项目，或从文件区添加当前选择")
                .font(.system(size: 9.5))
                .foregroundStyle(.tertiary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 14)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(12)
        .background {
            if isDropTargeted {
                RoundedRectangle(
                    cornerRadius: KiteExtensionWorkspaceMetrics.cornerRadius,
                    style: .continuous
                )
                .strokeBorder(Color.accentColor.opacity(0.9), lineWidth: 1)
                .padding(7)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("暂无暂存项。拖入项目，或添加当前选择。")
    }

    private var bulkActions: some View {
        VStack(spacing: 0) {
            if let error = model.lastActionError {
                Text(error)
                    .font(.system(size: 9))
                    .foregroundStyle(.red)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 8)
                    .padding(.top, 3)
            }

            HStack(spacing: 2) {
                bulkButton(
                    title: "复制",
                    systemImage: "doc.on.doc",
                    action: .copy,
                    isEnabled: model.hasDestination
                ) {
                    Task { await model.copyAll() }
                }

                bulkButton(
                    title: "移动",
                    systemImage: "arrow.right",
                    action: .move,
                    isEnabled: model.hasDestination
                ) {
                    Task { await model.moveAll() }
                }

                Spacer(minLength: 0)

                Button {
                    Task { await model.clear() }
                } label: {
                    if model.actionInProgress == .clear {
                        ProgressView()
                            .controlSize(.mini)
                            .frame(width: 24, height: 25)
                    } else {
                        Image(systemName: "trash")
                            .font(.system(size: 10.5, weight: .medium))
                            .frame(width: 24, height: 25)
                    }
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .disabled(model.isBusy)
                .help("清空暂存区")
                .accessibilityLabel("清空暂存区")
                .accessibilityIdentifier("extension.staging.clear")
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 4)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("extension.staging.actions")
    }

    private func bulkButton(
        title: String,
        systemImage: String,
        action: KiteExtensionWorkspaceAction,
        isEnabled: Bool,
        perform: @escaping () -> Void
    ) -> some View {
        Button(action: perform) {
            HStack(spacing: 4) {
                if model.actionInProgress == action {
                    ProgressView()
                        .controlSize(.mini)
                        .frame(width: 12, height: 12)
                } else {
                    Image(systemName: systemImage)
                        .font(.system(size: 9.5, weight: .medium))
                }
                Text(title)
                    .font(.system(size: 9.5, weight: .medium))
                    .lineLimit(1)
            }
            .padding(.horizontal, 5)
            .frame(height: 25)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(isEnabled ? AnyShapeStyle(.secondary) : AnyShapeStyle(.tertiary))
        .disabled(!isEnabled || model.isBusy)
        .help(model.hasDestination ? "\(title)到当前目录" : "请先选择目标文件夹")
        .accessibilityLabel("\(title)全部暂存项")
        .accessibilityIdentifier("extension.staging.\(action.rawValue)")
    }
}

struct KiteExtensionWorkspaceLayout<Navigation: View, FileWorkspace: View>: View {
    @ObservedObject var model: KiteExtensionWorkspaceModel
    private let navigation: Navigation
    private let fileWorkspace: FileWorkspace

    init(
        model: KiteExtensionWorkspaceModel,
        @ViewBuilder navigation: () -> Navigation,
        @ViewBuilder fileWorkspace: () -> FileWorkspace
    ) {
        self.model = model
        self.navigation = navigation()
        self.fileWorkspace = fileWorkspace()
    }

    var body: some View {
        HStack(spacing: 0) {
            navigation
            KiteExtensionWorkspaceView(model: model)
            fileWorkspace
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct KiteExtensionWorkspaceToggle: View {
    @ObservedObject var model: KiteExtensionWorkspaceModel

    var body: some View {
        Button {
            model.toggleExpanded()
        } label: {
            Image(systemName: model.isExpanded ? "tray.full" : "tray")
                .font(.system(size: 13, weight: .semibold))
                .symbolRenderingMode(.hierarchical)
                .frame(width: 30, height: 30)
                .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        }
        .buttonStyle(.plain)
        .foregroundStyle(model.isExpanded ? AnyShapeStyle(.primary) : AnyShapeStyle(.secondary))
        .background {
            if model.isExpanded {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(Color.primary.opacity(0.08))
            }
        }
        .help(model.isExpanded ? "隐藏暂存扩展工作区" : "显示暂存扩展工作区")
        .accessibilityLabel(model.isExpanded ? "隐藏暂存扩展工作区" : "显示暂存扩展工作区")
        .accessibilityIdentifier("extension.workspace.toggle")
    }
}

private struct KiteExtensionWorkspaceRow: View {
    let item: KiteExtensionWorkspaceItem
    let isBusy: Bool
    let remove: () -> Void

    @State private var isHovering = false

    var body: some View {
        HStack(alignment: .top, spacing: 6) {
            Image(systemName: item.isDirectory ? "folder.fill" : "doc.fill")
                .font(.system(size: 12, weight: .medium))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(item.isDirectory ? Color.accentColor : Color.secondary)
                .frame(
                    width: KiteExtensionWorkspaceMetrics.rowIconSize,
                    height: KiteExtensionWorkspaceMetrics.rowIconSize
                )

            VStack(alignment: .leading, spacing: 2) {
                Text(item.name)
                    .font(.system(size: 10.5, weight: .medium))
                    .lineLimit(KiteExtensionWorkspaceMetrics.filenameLineLimit)
                    .fixedSize(horizontal: false, vertical: true)
                    .multilineTextAlignment(.leading)

                HStack(spacing: 3) {
                    Text(item.kindLabel)
                        .font(.system(size: 8.5, weight: .medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(KiteExtensionWorkspaceMetrics.metadataLineLimit)
                        .layoutPriority(1)

                    Text("·")
                        .font(.system(size: 8.5))
                        .foregroundStyle(.tertiary)

                    Text(item.displayParentPath)
                        .font(.system(size: 8.5, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .lineLimit(KiteExtensionWorkspaceMetrics.metadataLineLimit)
                        .truncationMode(.middle)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button(action: remove) {
                Image(systemName: "xmark")
                    .font(.system(size: 8.5, weight: .bold))
                    .frame(width: 20, height: 20)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .opacity(isHovering ? 1 : 0.5)
            .disabled(isBusy)
            .help("从暂存区移除")
            .accessibilityLabel("从暂存区移除 \(item.name)")
        }
        .padding(.leading, 5)
        .padding(.trailing, 3)
        .padding(.vertical, 5)
        .background {
            if isHovering {
                RoundedRectangle(
                    cornerRadius: KiteExtensionWorkspaceMetrics.cornerRadius,
                    style: .continuous
                )
                .fill(Color.primary.opacity(0.055))
            }
        }
        .contentShape(
            RoundedRectangle(
                cornerRadius: KiteExtensionWorkspaceMetrics.cornerRadius,
                style: .continuous
            )
        )
        .onHover { isHovering = $0 }
        .onDrag {
            KiteFileDragProvider.makeProvider(
                paths: [item.path],
                primaryPath: item.path
            )
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(item.name)，\(item.kindLabel)，\(item.displayParentPath)")
        .accessibilityHint("可拖移到文件工作区；使用移除按钮从暂存区删除")
    }
}

extension View {
    func kiteExtensionWorkspaceDropTarget(
        for model: KiteExtensionWorkspaceModel,
        isTargeted: Binding<Bool>
    ) -> some View {
        onDrop(
            of: KiteExtensionWorkspaceDropPolicy.acceptedContentTypes,
            isTargeted: isTargeted
        ) { providers in
            let pasteboard = NSPasteboard(name: .drag)
            let immediatePaths = KiteFileDragProvider.paths(from: pasteboard)
            if !immediatePaths.isEmpty {
                model.expand()
                _ = model.add(paths: immediatePaths)
                return true
            }

            guard !providers.isEmpty else { return false }
            Task { @MainActor in
                let paths = await KiteExtensionWorkspaceDropPolicy.loadPaths(from: providers)
                guard !paths.isEmpty else { return }
                model.expand()
                _ = model.add(paths: paths)
            }
            return true
        }
    }
}
