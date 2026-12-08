import AppKit
import SwiftUI

@MainActor
enum KiteInspectorWindowRouter {
    /// ContentView or the Directory Properties owner can install the real
    /// Nested Treemap window here without coupling it to the preview pane.
    static var directoryPropertiesPresenter: ((String, String) -> Bool)?

    static func showProperties(
        path: String,
        name: String,
        isDirectory: Bool,
        fallbackKind: String,
        metadata: KiteInspectorMetadata? = nil
    ) {
        if isDirectory {
            if let directoryPropertiesPresenter,
               directoryPropertiesPresenter(path, name) {
                return
            }
            KiteDirectoryPropertiesWindowController.show(
                location: URL(fileURLWithPath: path)
            )
            return
        }
        KiteFilePropertiesWindowController.show(
            path: path,
            name: name,
            isDirectory: isDirectory,
            fallbackKind: fallbackKind,
            metadata: metadata
        )
    }
}

@MainActor
final class KiteFilePropertiesWindowController: NSWindowController, NSWindowDelegate {
    private static var controllers: [String: KiteFilePropertiesWindowController] = [:]

    private let cacheKey: String

    private init(
        path: String,
        name: String,
        isDirectory: Bool,
        fallbackKind: String,
        metadata: KiteInspectorMetadata?
    ) {
        self.cacheKey = "\(isDirectory ? "d" : "f"):\(path)"
        let root = KiteFilePropertiesView(
            path: path,
            name: name,
            isDirectory: isDirectory,
            fallbackKind: fallbackKind,
            initialMetadata: metadata
        )
        let hostingController = NSHostingController(rootView: root)
        let window = NSWindow(contentViewController: hostingController)
        window.title = isDirectory ? "目录属性" : "文件属性"
        window.styleMask = [.titled, .closable, .miniaturizable]
        window.setContentSize(NSSize(width: 420, height: 470))
        window.minSize = NSSize(width: 380, height: 390)
        window.isReleasedWhenClosed = false
        window.center()
        super.init(window: window)
        window.delegate = self
    }

    required init?(coder: NSCoder) {
        fatalError("KiteFilePropertiesWindowController is created in code")
    }

    static func show(
        path: String,
        name: String,
        isDirectory: Bool,
        fallbackKind: String,
        metadata: KiteInspectorMetadata?
    ) {
        let key = "\(isDirectory ? "d" : "f"):\(path)"
        if let existing = controllers[key] {
            existing.window?.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        let controller = KiteFilePropertiesWindowController(
            path: path,
            name: name,
            isDirectory: isDirectory,
            fallbackKind: fallbackKind,
            metadata: metadata
        )
        controllers[key] = controller
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowWillClose(_ notification: Notification) {
        Self.controllers.removeValue(forKey: cacheKey)
    }
}

private struct KiteFilePropertiesView: View {
    let path: String
    let name: String
    let isDirectory: Bool
    let fallbackKind: String
    let initialMetadata: KiteInspectorMetadata?

    @State private var metadata: KiteInspectorMetadata?
    @State private var copiedPath = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Divider()
            metadataRows
                .padding(.top, 4)
            Spacer(minLength: 12)
            actionBar
        }
        .padding(18)
        .background(Color(nsColor: .windowBackgroundColor))
        .task(id: path) {
            metadata = initialMetadata
            let value = await Task.detached(priority: .utility) {
                KiteInspectorMetadataReader.read(
                    path: path,
                    isDirectory: isDirectory,
                    fallbackKind: fallbackKind,
                    fallbackSize: 0,
                    fallbackModifiedUnixMs: nil
                )
            }.value
            guard !Task.isCancelled else { return }
            metadata = value
        }
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 12) {
            KiteFileIcon(path: path, isDirectory: isDirectory, size: 42)
            VStack(alignment: .leading, spacing: 3) {
                Text(name)
                    .font(.system(size: 16, weight: .semibold))
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                Text(metadata?.typeDescription ?? fallbackKind)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Text(path)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .help(path)
            }
            Spacer(minLength: 0)
        }
        .padding(.bottom, 14)
    }

    private var metadataRows: some View {
        VStack(spacing: 0) {
            propertyRow("类型", metadata?.typeDescription ?? fallbackKind)
            propertyDivider
            propertyRow(
                "大小",
                metadata?.sizeBytes.map { KiteInspectorMetadataFormatter.size($0) } ?? "—",
                monospaced: true
            )
            propertyDivider
            propertyRow("创建时间", KiteInspectorMetadataFormatter.date(metadata?.createdAt))
            propertyDivider
            propertyRow("修改时间", KiteInspectorMetadataFormatter.date(metadata?.modifiedAt))
            propertyDivider
            propertyRow(
                "位置",
                metadata?.location ?? KiteInspectorMetadataFormatter.location(for: path),
                monospaced: true,
                selectable: true
            )
            propertyDivider
            propertyRow("编码", metadata?.encoding ?? "读取中…")
        }
    }

    private var propertyDivider: some View {
        Rectangle()
            .fill(Color.primary.opacity(0.07))
            .frame(height: 0.5)
    }

    private func propertyRow(
        _ label: String,
        _ value: String,
        monospaced: Bool = false,
        selectable: Bool = false
    ) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(label)
                .font(.system(size: 10.5))
                .foregroundStyle(.tertiary)
                .frame(width: 64, alignment: .leading)
            Group {
                if selectable {
                    Text(value).textSelection(.enabled)
                } else {
                    Text(value)
                }
            }
            .font(.system(
                size: monospaced ? 10.5 : 11.5,
                design: monospaced ? .monospaced : .default
            ))
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .truncationMode(.middle)
            .frame(maxWidth: .infinity, alignment: .trailing)
            .help(value)
        }
        .frame(height: 34)
    }

    private var actionBar: some View {
        HStack(spacing: 8) {
            Button {
                let pasteboard = NSPasteboard.general
                pasteboard.clearContents()
                pasteboard.setString(path, forType: .string)
                copiedPath = true
                Task {
                    try? await Task.sleep(for: .seconds(1.2))
                    copiedPath = false
                }
            } label: {
                Label(copiedPath ? "已拷贝" : "拷贝路径", systemImage: "doc.on.doc")
            }

            Button {
                KitePlatform.revealInFinder(path)
            } label: {
                Label("在 Finder 中显示", systemImage: "folder")
            }

            Spacer()

            if !isDirectory {
                Button {
                    KiteOpenWithLauncher.chooseAndLaunch(path: path) { error in
                        if let error {
                            NSAlert(error: error).runModal()
                        }
                    }
                } label: {
                    Label("打开方式", systemImage: "square.grid.2x2")
                }
            }
        }
    }
}
