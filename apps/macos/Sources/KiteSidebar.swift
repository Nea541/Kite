import AppKit
import SwiftUI

struct KiteSidebar: View {
    @ObservedObject var model: KiteModel

    @State private var selection: String?
    @State private var isSettingsButtonHovering = false

    private var locations: [KiteSidebarLocation] {
        let fileManager = FileManager.default
        let home = fileManager.homeDirectoryForCurrentUser.path

        return [
            KiteSidebarLocation(
                id: "home",
                title: "个人",
                path: home,
                systemImage: "house"
            ),
            KiteSidebarLocation(
                id: "desktop",
                title: "桌面",
                path: fileManager.urls(for: .desktopDirectory, in: .userDomainMask).first?.path,
                systemImage: "rectangle.on.rectangle"
            ),
            KiteSidebarLocation(
                id: "documents",
                title: "文稿",
                path: fileManager.urls(for: .documentDirectory, in: .userDomainMask).first?.path,
                systemImage: "doc.text"
            ),
            KiteSidebarLocation(
                id: "downloads",
                title: "下载",
                path: fileManager.urls(for: .downloadsDirectory, in: .userDomainMask).first?.path,
                systemImage: "arrow.down.circle"
            ),
        ].filter { $0.path != nil }
    }

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    KiteSidebarSectionHeader("位置")
                        .padding(.horizontal, 16)
                        .padding(.bottom, 4)

                    ForEach(locations) { location in
                        if let path = location.path {
                            sidebarRow(
                                title: location.title,
                                systemImage: location.systemImage,
                                id: itemID(.location, path: path)
                            ) {
                                performSelection(itemID(.location, path: path))
                            }
                            .padding(.horizontal, 8)
                            .contextMenu {
                                KiteContextMenuView(
                                    model: model,
                                    target: .sidebar(
                                        path: path,
                                        name: location.title,
                                        isDirectory: true,
                                        surface: .sidebarLocations
                                    )
                                )
                            }
                        }
                    }

                    KiteSidebarSectionHeader("收藏")
                        .padding(.horizontal, 16)
                        .padding(.top, 16)
                        .padding(.bottom, 4)

                    if model.favorites.isEmpty {
                        Text("暂无收藏")
                            .font(.system(size: 11))
                            .foregroundStyle(.tertiary)
                            .padding(.horizontal, 16)
                            .padding(.vertical, 4)
                    } else {
                        ForEach(model.favorites, id: \.path) { favorite in
                            sidebarRow(
                                title: favorite.name,
                                systemImage: favorite.isDirectory ? "folder" : "doc",
                                id: itemID(.favorite, path: favorite.path)
                            ) {
                                performSelection(itemID(.favorite, path: favorite.path))
                            }
                            .padding(.horizontal, 8)
                            .contextMenu {
                                KiteContextMenuView(
                                    model: model,
                                    target: .sidebar(
                                        path: favorite.path,
                                        name: favorite.name,
                                        isDirectory: favorite.isDirectory,
                                        surface: .sidebarFavorites
                                    )
                                )
                            }
                        }
                    }

                    KiteSidebarSectionHeader("磁盘")
                        .padding(.horizontal, 16)
                        .padding(.top, 16)
                        .padding(.bottom, 4)

                    if visibleVolumes.isEmpty {
                        Text("未发现可用磁盘")
                            .font(.system(size: 11))
                            .foregroundStyle(.tertiary)
                            .padding(.horizontal, 16)
                            .padding(.vertical, 4)
                    } else {
                        ForEach(visibleVolumes, id: \.path) { volume in
                            KiteVolumeSidebarRow(
                                volume: volume,
                                isSelected: selection == itemID(.volume, path: volume.path)
                            ) {
                                performSelection(itemID(.volume, path: volume.path))
                            }
                            .padding(.horizontal, 8)
                            .help(volume.path)
                            .contextMenu {
                                KiteContextMenuView(
                                    model: model,
                                    target: .sidebar(
                                        path: volume.path,
                                        name: volumeTitle(volume),
                                        isDirectory: true,
                                        surface: .sidebarVolumes
                                    )
                                )
                            }
                        }
                    }
                }
                .padding(.top, 4)
                .padding(.bottom, 10)
            }
            .scrollIndicators(.hidden)

            Divider()
                .opacity(0.55)

            settingsBar
                .padding(.horizontal, 8)
                .padding(.vertical, 7)
        }
        .frame(width: KiteTheme.sidebarWidth)
        .frame(maxHeight: .infinity)
        .background(Color.clear)
        .onAppear(perform: synchronizeSelection)
        .onChange(of: model.currentPath) { _ in
            synchronizeSelection()
        }
    }

    private func sidebarRow(
        title: String,
        systemImage: String,
        id: String,
        action: @escaping () -> Void
    ) -> some View {
        KiteSidebarNavigationRow(
            title: title,
            systemImage: systemImage,
            isSelected: selection == id,
            action: action
        )
    }

    private var settingsBar: some View {
        Button {
            let showsUpdates = model.updateReadyForInstall
                || (!model.preferences.autoUpdate && model.updateLatestVersion != nil)
            KiteSettingsWindowController.open(pane: showsUpdates ? .updates : nil)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "gearshape")
                    .font(.system(size: 15, weight: .medium))
                    .symbolRenderingMode(.monochrome)
                    .frame(width: 20)

                Text("设置")
                    .font(.system(size: 13.5))

                Spacer(minLength: 0)

                if model.updateReadyForInstall {
                    Text("更新")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(
                            Capsule()
                                .fill(Color.accentColor.opacity(0.16))
                        )
                        .help("新版本已准备好，将在退出或空闲时自动安装")
                } else if !model.preferences.autoUpdate,
                          let download = model.updateDownload,
                          let fraction = download.fraction {
                    ProgressView(value: fraction)
                        .progressViewStyle(.linear)
                        .frame(width: 52)
                } else if !model.preferences.autoUpdate, model.updateInProgress {
                    ProgressView()
                        .controlSize(.mini)
                } else if !model.preferences.autoUpdate, model.updateLatestVersion != nil {
                    Image(systemName: "arrow.down.circle.fill")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Color.accentColor)
                        .help("发现 Kite 新版本")
                }
            }
            .foregroundStyle(.secondary)
            .padding(.horizontal, 7)
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: 28)
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .background {
                if isSettingsButtonHovering {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(Color.primary.opacity(0.06))
                }
            }
        }
        .buttonStyle(.plain)
        .onHover { isSettingsButtonHovering = $0 }
        .help("Kite 设置")
        .accessibilityLabel("Kite 设置")
        .accessibilityHint("打开设置窗口")
    }

    private func synchronizeSelection() {
        let current = canonicalPath(model.currentPath)
        if let location = locations.first(where: {
            $0.path.map(canonicalPath) == current
        }), let path = location.path {
            setSelection(itemID(.location, path: path))
            return
        }
        if let favorite = model.favorites.first(where: {
            canonicalPath($0.path) == current
        }) {
            setSelection(itemID(.favorite, path: favorite.path))
            return
        }
        if let volume = visibleVolumes.first(where: {
            canonicalPath($0.path) == current
        }) {
            setSelection(itemID(.volume, path: volume.path))
            return
        }
        setSelection(nil)
    }

    private func setSelection(_ value: String?) {
        guard selection != value else { return }
        selection = value
    }

    private func performSelection(_ value: String?) {
        guard let value,
              let parsed = parseItemID(value) else {
            return
        }
        setSelection(value)

        switch parsed.kind {
        case .location:
            navigate(to: parsed.path)
        case .favorite:
            guard let favorite = model.favorites.first(where: {
                canonicalPath($0.path) == canonicalPath(parsed.path)
            }) else {
                return
            }
            model.openFavorite(favorite)
        case .volume:
            navigate(to: parsed.path)
        }
    }

    private func navigate(to path: String) {
        guard canonicalPath(path) != canonicalPath(model.currentPath) else { return }
        model.loadRoot(path)
    }

    private func itemID(_ kind: KiteSidebarItemKind, path: String) -> String {
        "\(kind.rawValue):\(canonicalPath(path))"
    }

    private func parseItemID(_ value: String) -> (kind: KiteSidebarItemKind, path: String)? {
        guard let separator = value.firstIndex(of: ":"),
              let kind = KiteSidebarItemKind(rawValue: String(value[..<separator])) else {
            return nil
        }
        let path = String(value[value.index(after: separator)...])
        guard !path.isEmpty else { return nil }
        return (kind, path)
    }

    private func canonicalPath(_ path: String) -> String {
        URL(fileURLWithPath: path).standardizedFileURL.path
    }

    private func volumeTitle(_ volume: VolumeDto) -> String {
        if let name = volume.name, !name.isEmpty {
            return name
        }
        if let deviceName = volume.deviceName, !deviceName.isEmpty {
            return deviceName
        }
        let fallback = URL(fileURLWithPath: volume.path).lastPathComponent
        return fallback.isEmpty ? volume.path : fallback
    }

    private var visibleVolumes: [VolumeDto] {
        model.volumes.filter { volume in
            !volume.path.hasPrefix("/System/Volumes/")
        }
    }
}

private enum KiteSidebarItemKind: String {
    case location
    case favorite
    case volume
}

struct KiteSidebarSectionHeader: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(title)
            .font(.system(size: 12.5, weight: .semibold))
            .foregroundStyle(.secondary)
            .textCase(nil)
            .accessibilityAddTraits(.isHeader)
    }
}

struct KiteSidebarNavigationRow: View {
    let title: String
    let systemImage: String
    let isSelected: Bool
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: systemImage)
                    .font(.system(size: 17, weight: .medium))
                    .symbolRenderingMode(.monochrome)
                    .foregroundStyle(isSelected ? Color.accentColor : Color.secondary)
                    .frame(width: 23)

                Text(title)
                    .font(.system(size: 14.5, weight: isSelected ? .medium : .regular))
                    .foregroundStyle(isSelected ? Color.accentColor : Color.primary)
                    .lineLimit(1)
                    .truncationMode(.middle)

                Spacer(minLength: 0)
            }
            .padding(.horizontal, 10)
            .frame(height: 36)
            .contentShape(Capsule())
            .background {
                if isSelected {
                    Capsule()
                        .fill(Color.primary.opacity(0.09))
                } else if isHovering {
                    Capsule()
                        .fill(Color.primary.opacity(0.05))
                }
            }
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .accessibilityLabel(title)
    }
}

private struct KiteSidebarLocation: Identifiable {
    let id: String
    let title: String
    let path: String?
    let systemImage: String
}

private struct KiteVolumeSidebarRow: View {
    let volume: VolumeDto
    let isSelected: Bool
    let action: () -> Void

    @State private var isHovering = false

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 10) {
                    Image(systemName: systemImage)
                        .font(.system(size: 17, weight: .medium))
                        .symbolRenderingMode(.monochrome)
                        .foregroundStyle(isSelected ? Color.accentColor : Color.secondary)
                        .frame(width: 23)

                    Text(title)
                        .font(.system(size: 14.5, weight: isSelected ? .medium : .regular))
                        .foregroundStyle(isSelected ? Color.accentColor : Color.primary)
                        .lineLimit(1)
                        .truncationMode(.middle)

                    Spacer(minLength: 0)
                }

                if let storageText {
                    Text(storageText)
                        .font(.system(size: 11.25))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .padding(.leading, 33)
                }

                if let usedFraction {
                    ProgressView(value: usedFraction)
                        .progressViewStyle(.linear)
                        .controlSize(.mini)
                        .padding(.leading, 33)
                        .padding(.trailing, 2)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .contentShape(Capsule())
            .background {
                if isSelected {
                    Capsule()
                        .fill(Color.primary.opacity(0.09))
                } else if isHovering {
                    Capsule()
                        .fill(Color.primary.opacity(0.05))
                }
            }
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .accessibilityLabel(title)
    }

    private var title: String {
        if let name = volume.name, !name.isEmpty {
            return name
        }
        if let deviceName = volume.deviceName, !deviceName.isEmpty {
            return deviceName
        }
        let fallback = URL(fileURLWithPath: volume.path).lastPathComponent
        return fallback.isEmpty ? volume.path : fallback
    }

    private var storageText: String? {
        if let free = volume.freeBytes, let total = volume.totalBytes {
            let formatter = ByteCountFormatter()
            formatter.countStyle = .file
            let freeText = formatter.string(fromByteCount: Int64(free))
            let totalText = formatter.string(fromByteCount: Int64(total))
            return "\(freeText) 可用 / \(totalText)"
        }
        return volume.deviceName
    }

    private var usedFraction: Double? {
        guard let free = volume.freeBytes,
              let total = volume.totalBytes,
              total > 0 else {
            return nil
        }
        return Double(total - min(free, total)) / Double(total)
    }

    private var systemImage: String {
        switch volume.kind {
        case "usb", "removable":
            return "externaldrive"
        case "network":
            return "network"
        case "optical":
            return "opticaldiscdrive"
        default:
            return "internaldrive"
        }
    }
}
