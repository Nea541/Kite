import AppKit
import SwiftUI

// MARK: - Window routing

@MainActor
final class KiteDirectoryPropertiesWindowController: NSWindowController, NSWindowDelegate {
    private static var controllers: [String: KiteDirectoryPropertiesWindowController] = [:]
    private let model: KiteDirectoryPropertiesModel
    private let locationKey: String

    static func show(
        context: KiteDirectoryPropertiesLocationContext,
        sharedNavigation: AnyView? = nil,
        navigator: EditorNavigatorModel? = nil
    ) {
        let location = context.propertiesLocation
        let key = EditorPath.canonical(location.url.path)
        if let existing = controllers[key] {
            existing.showWindow(nil)
            existing.window?.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }

        let controller = KiteDirectoryPropertiesWindowController(
            context: context,
            sharedNavigation: sharedNavigation,
            navigator: navigator
        )
        controllers[key] = controller
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    static func show(location: URL, recentLocations: [URL] = []) {
        let value = KiteDirectoryPropertiesLocation(url: location)
        let context = KiteDirectoryPropertiesLocalContext(
            location: value,
            recentLocations: recentLocations.map { KiteDirectoryPropertiesLocation(url: $0) }
        )
        show(context: context)
    }

    private init(
        context: KiteDirectoryPropertiesLocationContext,
        sharedNavigation: AnyView?,
        navigator: EditorNavigatorModel?
    ) {
        let model = KiteDirectoryPropertiesModel(context: context)
        self.model = model
        locationKey = EditorPath.canonical(context.propertiesLocation.url.path)

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1120, height: 740),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "目录属性 — \(context.propertiesLocation.displayName)"
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 860, height: 560)
        let workspace = KiteDirectoryPropertiesView(
            model: model,
            context: context,
            sharedNavigation: navigator == nil ? sharedNavigation : nil,
            includesOwnNavigation: navigator == nil
        )
        window.contentViewController = NSHostingController(
            rootView: Group {
                if let navigator {
                    EditorNavigatorShell(model: navigator) { workspace }
                } else {
                    workspace
                }
            }
        )

        super.init(window: window)
        window.delegate = self

        if let screen = NSScreen.main {
            window.setFrame(
                KiteDirectoryPropertiesWindowGeometry.frame(
                    preferredContentSize: CGSize(width: 1120, height: 740),
                    minimumContentSize: CGSize(width: 860, height: 560),
                    visibleFrame: screen.visibleFrame
                ),
                display: false
            )
        } else {
            window.center()
        }
    }

    required init?(coder: NSCoder) {
        fatalError("KiteDirectoryPropertiesWindowController is created in code")
    }

    func windowWillClose(_ notification: Notification) {
        model.cancelScan()
        Self.controllers.removeValue(forKey: locationKey)
    }
}

// MARK: - Main view

private struct KiteDirectoryPropertiesView: View {
    @ObservedObject var model: KiteDirectoryPropertiesModel
    let context: KiteDirectoryPropertiesLocationContext
    let sharedNavigation: AnyView?
    let includesOwnNavigation: Bool

    var body: some View {
        Group {
            if includesOwnNavigation {
                HStack(spacing: 0) {
                    navigation
                        .frame(minWidth: 168, idealWidth: 186, maxWidth: 214)
                        .background(Color(nsColor: .underPageBackgroundColor))
                    Divider()
                    workspaceContent
                }
            } else {
                workspaceContent
            }
        }
        .frame(minWidth: includesOwnNavigation ? 840 : 0, minHeight: includesOwnNavigation ? 540 : 0)
        .background(Color(nsColor: .windowBackgroundColor))
        .overlay {
            if model.isLoading, model.root == nil {
                KiteDirectoryPropertiesLoadingView(location: model.location)
            } else if let errorMessage = model.errorMessage, model.root == nil {
                KiteDirectoryPropertiesErrorView(
                    message: errorMessage,
                    retry: model.reload
                )
            }
        }
    }

    private var workspaceContent: some View {
        VStack(spacing: 0) {
            toolbar
            Divider()
            legend
            Divider()

            HStack(spacing: 0) {
                treemapWorkspace
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                Divider()
                inspector
                    .frame(minWidth: 252, idealWidth: 276, maxWidth: 310)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            Divider()
            statusBar
        }
    }

    @ViewBuilder
    private var navigation: some View {
        if let sharedNavigation {
            sharedNavigation
        } else {
            KiteDirectoryPropertiesFallbackNavigation(
                context: context,
                breadcrumb: model.breadcrumb
            )
        }
    }

    private var toolbar: some View {
        HStack(spacing: 10) {
            HStack(spacing: 7) {
                Image(systemName: "chart.bar.doc.horizontal")
                    .foregroundStyle(.secondary)
                Text("目录属性")
                    .font(.system(size: 12, weight: .semibold))
            }
            .fixedSize()

            Divider()
                .frame(height: 18)

            breadcrumb
                .frame(maxWidth: .infinity, alignment: .leading)

            Picker("布局", selection: $model.layoutMode) {
                ForEach(KiteDirectoryPropertiesLayoutMode.allCases) { mode in
                    Text(mode.title).tag(mode)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: 168)
            .accessibilityLabel("Treemap 布局模式")
        }
        .padding(.horizontal, 12)
        .frame(height: 44)
        .background(Color(nsColor: .windowBackgroundColor))
    }

    private var breadcrumb: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 2) {
                let nodes = model.breadcrumb
                ForEach(Array(nodes.enumerated()), id: \.element.id) { index, node in
                    if index > 0 {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 8, weight: .semibold))
                            .foregroundStyle(.tertiary)
                    }
                    Button {
                        model.drillDown(nodeID: node.id)
                    } label: {
                        Text(node.name)
                            .font(.system(size: 11, weight: index == nodes.count - 1 ? .semibold : .regular))
                            .lineLimit(1)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(index == nodes.count - 1 ? .primary : .secondary)
                    .help(node.url.path)
                }
            }
            .frame(height: 28)
        }
        .accessibilityLabel("当前目录路径")
    }

    private var legend: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 12) {
                ForEach(KiteDirectoryResourceCategory.allCases) { category in
                    HStack(spacing: 5) {
                        RoundedRectangle(cornerRadius: 2)
                            .fill(category.kiteColor)
                            .frame(width: 8, height: 8)
                        Text(category.title)
                    }
                }

                HStack(spacing: 9) {
                    KiteDirectoryDispositionLegend(
                        title: "可释放",
                        kind: .reclaimable
                    )
                    KiteDirectoryDispositionLegend(
                        title: "可重建",
                        kind: .renewable
                    )
                }
                .padding(.leading, 4)

                Spacer(minLength: 8)

                HStack(spacing: 4) {
                    Text(model.navigation.zoomLabel)
                        .font(.system(size: 10, weight: .medium, design: .monospaced))
                        .foregroundStyle(.secondary)
                    if model.navigation.pointerAnchor != nil {
                        Image(systemName: "cursorarrow.rays")
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                            .help("滚轮以指针所在块为下钻目标")
                    }
                }
                .fixedSize()
            }
            .font(.system(size: 9.5))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 12)
            .frame(height: 32)
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .accessibilityLabel("资源类别与处置图例")
    }

    private var treemapWorkspace: some View {
        ZStack(alignment: .bottomTrailing) {
            KiteDirectoryTreemapRepresentable(model: model)
                .background(Color(nsColor: .textBackgroundColor).opacity(0.45))

            HStack(spacing: 2) {
                zoomButton(systemName: "minus", help: "缩小可见层级") {
                    model.zoomOut()
                }
                Text(model.navigation.zoomLabel)
                    .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .frame(minWidth: 82)
                zoomButton(systemName: "plus", help: "放大所选范围") {
                    model.zoomInOnSelection()
                }
                Divider()
                    .frame(height: 15)
                zoomButton(systemName: "arrow.up.left.and.arrow.down.right", help: "回到根目录") {
                    model.resetZoom()
                }
            }
            .padding(3)
            .background(.regularMaterial)
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .stroke(Color(nsColor: .separatorColor).opacity(0.7), lineWidth: 0.5)
            }
            .padding(10)
        }
        .clipped()
    }

    private func zoomButton(
        systemName: String,
        help: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 23, height: 22)
        }
        .buttonStyle(.plain)
        .contentShape(RoundedRectangle(cornerRadius: 5))
        .help(help)
    }

    private var inspector: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    selectionSection
                    Divider()
                    worthLookingSection
                }
            }
            Divider()
            actionsSection
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .accessibilityLabel("目录属性检查器")
    }

    @ViewBuilder
    private var selectionSection: some View {
        if let selected = model.selectedNode,
           let ledger = model.selectionLedger {
            VStack(alignment: .leading, spacing: 10) {
                sectionHeading("选择")
                Text(selected.name)
                    .font(.system(size: 14, weight: .semibold))
                    .lineLimit(2)
                Text(selected.url.path)
                    .font(.system(size: 9.5, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .textSelection(.enabled)

                HStack(alignment: .firstTextBaseline) {
                    Text(KiteDirectoryByteFormatter.string(ledger.byteSize))
                        .font(.system(size: 17, weight: .semibold, design: .rounded))
                    Text(String(format: "占当前范围 %.1f%%", ledger.scopeShare * 100))
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                }

                GeometryReader { proxy in
                    ZStack(alignment: .leading) {
                        Capsule()
                            .fill(Color(nsColor: .separatorColor).opacity(0.45))
                        Capsule()
                            .fill(selected.category.kiteColor)
                            .frame(width: max(2, proxy.size.width * ledger.scopeShare))
                    }
                }
                .frame(height: 4)

                VStack(spacing: 0) {
                    ledgerRow("文件", ledger.fileCount.formatted())
                    ledgerRow("修改", ledger.modifiedAt?.kitePropertiesDate ?? "—")
                    ledgerRow("类型", ledger.category.title)
                    ledgerRow("层级", "\(ledger.depth) 层 · \(ledger.childCount) 个子项")
                    ledgerRow("可释放", KiteDirectoryByteFormatter.string(ledger.reclaimableBytes))
                    ledgerRow("可重建", KiteDirectoryByteFormatter.string(ledger.renewableBytes))
                }

                HStack(spacing: 6) {
                    KiteDirectoryAttributePill(
                        title: ledger.category.title,
                        color: ledger.category.kiteColor
                    )
                    KiteDirectoryAttributePill(
                        title: ledger.disposition.title,
                        color: ledger.disposition.kiteColor
                    )
                }

                if ledger.reclaimableBytes + ledger.renewableBytes > 0 {
                    VStack(alignment: .leading, spacing: 5) {
                        HStack {
                            Text("可恢复构成")
                                .font(.system(size: 9.5, weight: .medium))
                                .foregroundStyle(.secondary)
                            Spacer()
                            Text(KiteDirectoryByteFormatter.string(ledger.reclaimableBytes + ledger.renewableBytes))
                                .font(.system(size: 9.5, weight: .semibold, design: .monospaced))
                        }
                        KiteDirectoryCompositionBar(
                            reclaimable: ledger.reclaimableBytes,
                            renewable: ledger.renewableBytes
                        )
                    }
                }
            }
            .padding(14)
        } else {
            KiteDirectoryPropertiesEmptyInspector()
        }
    }

    private var worthLookingSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                sectionHeading("Worth a Look")
                Spacer()
                Text("按可恢复空间")
                    .font(.system(size: 9))
                    .foregroundStyle(.tertiary)
            }

            if model.worthLooking.isEmpty {
                Text("当前范围没有可释放或待复核项目。")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .padding(.vertical, 8)
            } else {
                VStack(spacing: 2) {
                    ForEach(model.worthLooking) { entry in
                        Button {
                            model.select(nodeID: entry.id)
                        } label: {
                            HStack(spacing: 7) {
                                RoundedRectangle(cornerRadius: 2)
                                    .fill(entry.category.kiteColor)
                                    .frame(width: 7, height: 7)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(entry.name)
                                        .font(.system(size: 10.5, weight: .medium))
                                        .lineLimit(1)
                                    Text("\(entry.reason) · \(entry.category.title)")
                                        .font(.system(size: 8.5))
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                                Spacer(minLength: 4)
                                Text(KiteDirectoryByteFormatter.string(entry.byteSize))
                                    .font(.system(size: 9, weight: .semibold, design: .monospaced))
                                    .foregroundStyle(.secondary)
                            }
                            .contentShape(Rectangle())
                            .padding(.horizontal, 5)
                            .frame(height: 34)
                        }
                        .buttonStyle(KiteDirectoryPropertiesRowButtonStyle())
                        .help(entry.path)
                    }
                }
            }
        }
        .padding(14)
    }

    private var actionsSection: some View {
        HStack(spacing: 5) {
            actionButton(systemName: "folder", title: "在 Finder 中显示") {
                guard let selected = model.selectedNode else { return }
                NSWorkspace.shared.activateFileViewerSelecting([selected.url])
            }
            actionButton(systemName: "doc.on.doc", title: "复制路径") {
                guard let selected = model.selectedNode else { return }
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(selected.url.path, forType: .string)
            }
            actionButton(systemName: "arrow.clockwise", title: "重新扫描") {
                model.reload()
            }
        }
        .padding(14)
    }

    private func actionButton(
        systemName: String,
        title: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 11, weight: .medium))
                .frame(maxWidth: .infinity, minHeight: 27)
        }
        .buttonStyle(.bordered)
        .help(title)
        .accessibilityLabel(title)
    }

    private var statusBar: some View {
        HStack(spacing: 8) {
            Text(model.statusSummary)
                .lineLimit(1)
            Spacer()
            if model.isLoading {
                ProgressView()
                    .controlSize(.small)
                    .scaleEffect(0.7)
            }
            if model.navigation.focusID != model.navigation.rootID {
                Button("返回上级") {
                    model.drillUp()
                }
                .buttonStyle(.plain)
                .font(.system(size: 9.5, weight: .medium))
            }
        }
        .font(.system(size: 9.5, design: .monospaced))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 12)
        .frame(height: 27)
        .background(Color(nsColor: .windowBackgroundColor))
        .accessibilityLabel("目录属性状态栏")
    }

    private func sectionHeading(_ title: String) -> some View {
        Text(title.uppercased())
            .font(.system(size: 8.5, weight: .semibold))
            .tracking(0.7)
            .foregroundStyle(.tertiary)
    }

    private func ledgerRow(_ title: String, _ value: String) -> some View {
        HStack {
            Text(title)
                .foregroundStyle(.secondary)
            Spacer()
            Text(value)
                .foregroundStyle(.primary)
                .lineLimit(1)
        }
        .font(.system(size: 9.5))
        .padding(.vertical, 4)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color(nsColor: .separatorColor).opacity(0.28))
                .frame(height: 0.5)
        }
    }
}

// MARK: - Fallback navigation

private struct KiteDirectoryPropertiesFallbackNavigation: View {
    let context: KiteDirectoryPropertiesLocationContext
    let breadcrumb: [KiteDirectoryResourceNode]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // Full-size content leaves the native macOS traffic-light controls visible.
            Color.clear
                .frame(height: 40)

            Divider()

            VStack(alignment: .leading, spacing: 8) {
                Text("位置")
                    .font(.system(size: 8.5, weight: .semibold))
                    .tracking(0.7)
                    .foregroundStyle(.tertiary)

                locationRow(
                    context.propertiesLocation,
                    active: true
                )

                if !context.propertiesRecentLocations.isEmpty {
                    Text("最近")
                        .font(.system(size: 8.5, weight: .semibold))
                        .tracking(0.7)
                        .foregroundStyle(.tertiary)
                        .padding(.top, 5)

                    ForEach(context.propertiesRecentLocations, id: \.url) { location in
                        locationRow(
                            location,
                            active: location.url == context.propertiesLocation.url
                        )
                    }
                }
            }
            .padding(12)

            Divider()

            VStack(alignment: .leading, spacing: 5) {
                Text("当前路径")
                    .font(.system(size: 8.5, weight: .semibold))
                    .tracking(0.7)
                    .foregroundStyle(.tertiary)
                Text(breadcrumb.last?.url.path ?? context.propertiesLocation.url.path)
                    .font(.system(size: 9, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(4)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
            }
            .padding(12)

            Spacer()
        }
    }

    private func locationRow(_ location: KiteDirectoryPropertiesLocation, active: Bool) -> some View {
        HStack(spacing: 7) {
            Image(systemName: location.symbolName)
                .font(.system(size: 11))
                .foregroundStyle(active ? Color.accentColor : .secondary)
                .frame(width: 14)
            Text(location.displayName)
                .font(.system(size: 10.5, weight: active ? .semibold : .regular))
                .lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 7)
        .frame(height: 27)
        .background(active ? Color.accentColor.opacity(0.12) : Color.clear)
        .clipShape(RoundedRectangle(cornerRadius: 6))
        .help(location.url.path)
    }
}

// MARK: - Small presentation components

private struct KiteDirectoryDispositionLegend: View {
    let title: String
    let kind: KiteDirectoryResourceDisposition

    var body: some View {
        HStack(spacing: 3) {
            Rectangle()
                .fill(kind.kiteColor)
                .frame(width: 8, height: 8)
                .overlay {
                    if kind == .reclaimable || kind == .renewable {
                        KiteDirectoryHatchShape()
                            .stroke(Color.white.opacity(0.45), lineWidth: 0.6)
                    }
                }
            Text(title)
        }
    }
}

private struct KiteDirectoryAttributePill: View {
    let title: String
    let color: Color

    var body: some View {
        HStack(spacing: 4) {
            Circle()
                .fill(color)
                .frame(width: 5, height: 5)
            Text(title)
        }
        .font(.system(size: 8.5, weight: .medium))
        .foregroundStyle(.secondary)
        .padding(.horizontal, 6)
        .frame(height: 19)
        .background(color.opacity(0.09))
        .clipShape(Capsule())
    }
}

private struct KiteDirectoryCompositionBar: View {
    let reclaimable: UInt64
    let renewable: UInt64

    var body: some View {
        GeometryReader { proxy in
            let total = max(Double(reclaimable + renewable), 1)
            HStack(spacing: 1) {
                if reclaimable > 0 {
                    Rectangle()
                        .fill(KiteDirectoryResourceDisposition.reclaimable.kiteColor)
                        .frame(width: proxy.size.width * CGFloat(Double(reclaimable) / total))
                }
                if renewable > 0 {
                    Rectangle()
                        .fill(KiteDirectoryResourceDisposition.renewable.kiteColor)
                        .frame(width: proxy.size.width * CGFloat(Double(renewable) / total))
                }
            }
            .clipShape(Capsule())
        }
        .frame(height: 5)
    }
}

private struct KiteDirectoryPropertiesRowButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Color.accentColor.opacity(0.12) : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 6))
    }
}

private struct KiteDirectoryHatchShape: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        var x = -rect.height
        while x < rect.width + rect.height {
            path.move(to: CGPoint(x: x, y: rect.maxY))
            path.addLine(to: CGPoint(x: x + rect.height, y: rect.minY))
            x += 6
        }
        return path
    }
}

private struct KiteDirectoryPropertiesLoadingView: View {
    let location: KiteDirectoryPropertiesLocation

    var body: some View {
        VStack(spacing: 10) {
            ProgressView()
                .controlSize(.small)
            Text("正在建立 \(location.displayName) 的空间索引…")
                .font(.system(size: 11, weight: .medium))
            Text(location.url.path)
                .font(.system(size: 9, design: .monospaced))
                .foregroundStyle(.secondary)
                .lineLimit(2)
                .truncationMode(.middle)
        }
        .padding(22)
        .frame(maxWidth: 420)
        .background(.regularMaterial)
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .padding(30)
    }
}

private struct KiteDirectoryPropertiesErrorView: View {
    let message: String
    let retry: () -> Void

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle")
                .font(.system(size: 20))
                .foregroundStyle(.orange)
            Text("无法读取目录属性")
                .font(.system(size: 13, weight: .semibold))
            Text(message)
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 360)
            Button("重试", action: retry)
        }
        .padding(22)
        .background(.regularMaterial)
        .clipShape(RoundedRectangle(cornerRadius: 12))
    }
}

private struct KiteDirectoryPropertiesEmptyInspector: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Text("选择")
                .font(.system(size: 8.5, weight: .semibold))
                .tracking(0.7)
                .foregroundStyle(.tertiary)
            Text("选择一个矩形块查看容量账本。")
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
    }
}

// MARK: - AppKit treemap canvas

private struct KiteDirectoryTreemapRepresentable: NSViewRepresentable {
    @ObservedObject var model: KiteDirectoryPropertiesModel

    func makeNSView(context: Context) -> KiteDirectoryTreemapCanvasView {
        let view = KiteDirectoryTreemapCanvasView()
        view.model = model
        return view
    }

    func updateNSView(_ nsView: KiteDirectoryTreemapCanvasView, context: Context) {
        nsView.model = model
        nsView.invalidateTreemapLayout()
        nsView.needsDisplay = true
    }
}

@MainActor
private final class KiteDirectoryTreemapCanvasView: NSView {
    weak var model: KiteDirectoryPropertiesModel? {
        didSet { invalidateTreemapLayout() }
    }
    private var trackingArea: NSTrackingArea?
    private var hoveredNodeID: String?
    private var cachedRenderModel: KiteDirectoryTreemapRenderModel?
    private var cachedLayoutKey: LayoutKey?

    private struct LayoutKey: Equatable {
        let width: CGFloat
        let height: CGFloat
        let mode: KiteDirectoryPropertiesLayoutMode
        let focusID: String
        let visibleDepth: Int
    }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.masksToBounds = true
        setAccessibilityRole(.group)
        setAccessibilityLabel("Nested Treemap 目录容量图")
        setAccessibilityHelp("单击选择，双击下钻；向上滚动放大指针所在范围，向下滚动返回上级。")
    }

    required init?(coder: NSCoder) {
        fatalError("KiteDirectoryTreemapCanvasView is created in code")
    }

    override func updateTrackingAreas() {
        if let trackingArea { removeTrackingArea(trackingArea) }
        let area = NSTrackingArea(
            rect: bounds,
            options: [.activeInKeyWindow, .mouseMoved, .mouseEnteredAndExited, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        trackingArea = area
        super.updateTrackingAreas()
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        NSColor.textBackgroundColor.withAlphaComponent(0.28).setFill()
        bounds.fill()

        let plot = bounds.insetBy(dx: 10, dy: 10)
        guard let renderModel = treemapRenderModel(in: plot) else {
            drawEmptyState(in: plot)
            return
        }

        context.saveGState()
        context.clip(to: bounds)
        drawAxis(renderModel)
        drawColumns(renderModel)

        for placement in renderModel.placements.sorted(by: { $0.depth < $1.depth }) {
            drawPlacement(placement, selectedID: model?.navigation.selectedID)
        }
        for placement in renderModel.placements.sorted(by: { $0.depth < $1.depth }) {
            drawLabel(placement)
        }
        drawSelectionOutline(for: renderModel, selectedID: model?.navigation.selectedID)
        context.restoreGState()
    }

    override func mouseMoved(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        let hit = hitTest(point, in: bounds.insetBy(dx: 10, dy: 10))?.nodeID
        if hit != hoveredNodeID {
            hoveredNodeID = hit
            needsDisplay = true
        }
        if let hit, let node = model?.root?.node(withID: hit) {
            toolTip = "\(node.name)\n\(KiteDirectoryByteFormatter.string(node.byteSize)) · \(node.fileCount.formatted()) 个文件"
        } else {
            toolTip = nil
        }
    }

    override func mouseExited(with event: NSEvent) {
        hoveredNodeID = nil
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let point = convert(event.locationInWindow, from: nil)
        guard let hit = hitTest(point, in: bounds.insetBy(dx: 10, dy: 10)) else { return }
        model?.select(nodeID: hit.nodeID)
        if event.clickCount >= 2, hit.hasChildren {
            model?.drillDown(nodeID: hit.nodeID)
        }
        needsDisplay = true
    }

    override func scrollWheel(with event: NSEvent) {
        guard abs(event.scrollingDeltaY) > 0.01 else { return }
        let point = convert(event.locationInWindow, from: nil)
        let plot = bounds.insetBy(dx: 10, dy: 10)
        let hit = model?.hitTest(point, in: plot)
        model?.zoom(
            step: event.scrollingDeltaY > 0 ? 1 : -1,
            pointer: point,
            viewport: bounds.size,
            hitNodeID: hit?.nodeID,
            hitRect: hit?.rect,
            plotRect: plot
        )
        invalidateTreemapLayout()
        needsDisplay = true
    }

    override func accessibilityChildren() -> [Any]? {
        guard let renderModel = treemapRenderModel(in: bounds.insetBy(dx: 10, dy: 10)) else {
            return nil
        }
        return renderModel.placements.map { placement in
            let element = NSAccessibilityElement()
            element.setAccessibilityRole(.button)
            element.setAccessibilityLabel(
                "\(placement.name)，\(KiteDirectoryByteFormatter.string(placement.byteSize))，\(placement.category.title)"
            )
            element.setAccessibilityParent(self)
            return element
        }
    }

    func invalidateTreemapLayout() {
        cachedRenderModel = nil
        cachedLayoutKey = nil
    }

    private func renderKey(for plotRect: CGRect) -> LayoutKey? {
        guard let model else { return nil }
        return LayoutKey(
            width: plotRect.width,
            height: plotRect.height,
            mode: model.layoutMode,
            focusID: model.navigation.focusID,
            visibleDepth: model.navigation.visibleDepth
        )
    }

    private func treemapRenderModel(in plotRect: CGRect) -> KiteDirectoryTreemapRenderModel? {
        guard let key = renderKey(for: plotRect) else { return nil }
        if cachedLayoutKey == key, let cachedRenderModel {
            return cachedRenderModel
        }
        let renderModel = model?.renderModel(in: plotRect)
        cachedRenderModel = renderModel
        cachedLayoutKey = key
        return renderModel
    }

    private func hitTest(_ point: CGPoint, in plotRect: CGRect) -> KiteTreemapPlacement? {
        treemapRenderModel(in: plotRect)?
            .placements
            .filter { $0.rect.contains(point) }
            .max {
                if $0.depth != $1.depth { return $0.depth < $1.depth }
                return $0.rect.width * $0.rect.height > $1.rect.width * $1.rect.height
            }
    }

    private func drawAxis(_ renderModel: KiteDirectoryTreemapRenderModel) {
        guard renderModel.mode == .typeColumns else { return }
        let gutter = CGRect(
            x: renderModel.plotRect.minX - min(64, max(48, renderModel.plotRect.width * 0.1)),
            y: renderModel.plotRect.minY,
            width: min(64, max(48, renderModel.plotRect.width * 0.1)) - 4,
            height: renderModel.plotRect.height
        )
        NSColor.black.withAlphaComponent(0.08).setFill()
        NSBezierPath(roundedRect: gutter, xRadius: 4, yRadius: 4).fill()

        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 8.5, weight: .medium),
            .foregroundColor: NSColor.secondaryLabelColor
        ]
        for tick in renderModel.axisTicks {
            let line = NSBezierPath()
            line.move(to: CGPoint(x: renderModel.plotRect.minX, y: tick.y))
            line.line(to: CGPoint(x: renderModel.plotRect.maxX, y: tick.y))
            line.lineWidth = 0.5
            NSColor.separatorColor.withAlphaComponent(0.45).setStroke()
            line.stroke()

            let value = KiteDirectoryByteFormatter.string(tick.value) as NSString
            let size = value.size(withAttributes: attributes)
            value.draw(
                at: CGPoint(x: gutter.maxX - size.width - 3, y: tick.y - size.height / 2),
                withAttributes: attributes
            )
        }
    }

    private func drawColumns(_ renderModel: KiteDirectoryTreemapRenderModel) {
        guard renderModel.mode == .typeColumns else { return }
        for column in renderModel.columns {
            column.category.kiteNSColor.withAlphaComponent(0.07).setFill()
            NSBezierPath(roundedRect: column.rect.insetBy(dx: -1, dy: -1), xRadius: 3, yRadius: 3).fill()

            let title = column.category.title as NSString
            let attributes: [NSAttributedString.Key: Any] = [
                .font: NSFont.systemFont(ofSize: 8, weight: .medium),
                .foregroundColor: NSColor.secondaryLabelColor
            ]
            let size = title.size(withAttributes: attributes)
            title.draw(
                at: CGPoint(
                    x: column.rect.midX - size.width / 2,
                    y: renderModel.plotRect.maxY + 5
                ),
                withAttributes: attributes
            )
        }
    }

    private func drawPlacement(_ placement: KiteTreemapPlacement, selectedID: String?) {
        let rect = placement.rect.insetBy(dx: 0.45, dy: 0.45)
        guard rect.width > 0.5, rect.height > 0.5 else { return }
        let baseColor = placement.category.kiteNSColor
        let depthAlpha = max(0.34, 0.82 - CGFloat(placement.depth) * 0.07)
        let isHovered = hoveredNodeID == placement.nodeID
        baseColor.withAlphaComponent(isHovered ? min(0.98, depthAlpha + 0.08) : depthAlpha).setFill()
        let path = NSBezierPath(
            roundedRect: rect,
            xRadius: placement.depth == 0 ? 5 : 2.5,
            yRadius: placement.depth == 0 ? 5 : 2.5
        )
        path.fill()

        if placement.disposition == .reclaimable || placement.disposition == .renewable {
            drawHatch(in: rect, disposition: placement.disposition)
        }

        let strokeColor: NSColor
        if placement.nodeID == selectedID {
            strokeColor = .white
        } else if isHovered {
            strokeColor = NSColor.white.withAlphaComponent(0.65)
        } else {
            strokeColor = NSColor.white.withAlphaComponent(0.15)
        }
        strokeColor.setStroke()
        path.lineWidth = placement.nodeID == selectedID ? 1.7 : (isHovered ? 1.1 : 0.55)
        path.stroke()
    }

    private func drawHatch(in rect: CGRect, disposition: KiteDirectoryResourceDisposition) {
        guard rect.width > 12, rect.height > 12 else { return }
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(rect: rect).addClip()
        let path = NSBezierPath()
        var x = rect.minX - rect.height
        while x < rect.maxX + rect.height {
            path.move(to: CGPoint(x: x, y: rect.maxY))
            path.line(to: CGPoint(x: x + rect.height, y: rect.minY))
            x += disposition == .reclaimable ? 6 : 8
        }
        NSColor.white.withAlphaComponent(disposition == .reclaimable ? 0.22 : 0.14).setStroke()
        path.lineWidth = disposition == .reclaimable ? 1.1 : 0.7
        path.stroke()
        NSGraphicsContext.restoreGraphicsState()
    }

    private func drawLabel(_ placement: KiteTreemapPlacement) {
        let rect = placement.rect
        guard rect.width >= 54, rect.height >= 19 else { return }
        let inset = rect.insetBy(dx: 5, dy: 3)
        guard inset.width > 12, inset.height > 8 else { return }

        let paragraph = NSMutableParagraphStyle()
        paragraph.lineBreakMode = .byTruncatingTail
        let titleAttributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: placement.depth <= 1 ? 9 : 8, weight: .semibold),
            .foregroundColor: NSColor.white.withAlphaComponent(0.95),
            .paragraphStyle: paragraph
        ]
        let titleHeight: CGFloat = placement.depth <= 1 ? 12 : 10
        let title = placement.name as NSString
        title.draw(
            with: CGRect(x: inset.minX, y: inset.minY, width: inset.width, height: titleHeight),
            options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
            attributes: titleAttributes
        )

        guard rect.width >= 92, rect.height >= 34 else { return }
        let metaAttributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 7.5, weight: .medium),
            .foregroundColor: NSColor.white.withAlphaComponent(0.66),
            .paragraphStyle: paragraph
        ]
        let meta = "\(KiteDirectoryByteFormatter.string(placement.byteSize)) · \(placement.fileCount.formatted()) files" as NSString
        meta.draw(
            with: CGRect(x: inset.minX, y: inset.minY + titleHeight, width: inset.width, height: 10),
            options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
            attributes: metaAttributes
        )
    }

    private func drawSelectionOutline(
        for renderModel: KiteDirectoryTreemapRenderModel,
        selectedID: String?
    ) {
        guard let selectedID,
              let placement = renderModel.placements.first(where: { $0.nodeID == selectedID }) else {
            return
        }
        let outline = NSBezierPath(
            roundedRect: placement.rect.insetBy(dx: 1, dy: 1),
            xRadius: 3,
            yRadius: 3
        )
        NSColor.white.setStroke()
        outline.lineWidth = 2
        outline.stroke()
    }

    private func drawEmptyState(in rect: CGRect) {
        let text = "目录为空，或尚未建立索引。" as NSString
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 11),
            .foregroundColor: NSColor.secondaryLabelColor
        ]
        let size = text.size(withAttributes: attributes)
        text.draw(
            at: CGPoint(x: rect.midX - size.width / 2, y: rect.midY - size.height / 2),
            withAttributes: attributes
        )
    }
}

// MARK: - Palette and formatting

private extension KiteDirectoryResourceCategory {
    var kiteColor: Color {
        switch self {
        case .codeAndBuild: return Color(red: 0.36, green: 0.55, blue: 0.91)
        case .images: return Color(red: 0.66, green: 0.51, blue: 0.90)
        case .documents: return Color(red: 0.33, green: 0.76, blue: 0.78)
        case .archives: return Color(red: 0.84, green: 0.71, blue: 0.37)
        case .applications: return Color(red: 0.35, green: 0.73, blue: 0.55)
        case .audio: return Color(red: 0.84, green: 0.48, blue: 0.72)
        case .other: return Color(red: 0.50, green: 0.54, blue: 0.59)
        }
    }

    var kiteNSColor: NSColor {
        switch self {
        case .codeAndBuild: return NSColor(calibratedRed: 0.36, green: 0.55, blue: 0.91, alpha: 1)
        case .images: return NSColor(calibratedRed: 0.66, green: 0.51, blue: 0.90, alpha: 1)
        case .documents: return NSColor(calibratedRed: 0.33, green: 0.76, blue: 0.78, alpha: 1)
        case .archives: return NSColor(calibratedRed: 0.84, green: 0.71, blue: 0.37, alpha: 1)
        case .applications: return NSColor(calibratedRed: 0.35, green: 0.73, blue: 0.55, alpha: 1)
        case .audio: return NSColor(calibratedRed: 0.84, green: 0.48, blue: 0.72, alpha: 1)
        case .other: return NSColor(calibratedRed: 0.50, green: 0.54, blue: 0.59, alpha: 1)
        }
    }
}

private extension KiteDirectoryResourceDisposition {
    var kiteColor: Color {
        switch self {
        case .keep: return .secondary
        case .reclaimable: return Color(red: 0.90, green: 0.43, blue: 0.46)
        case .renewable: return Color(red: 0.93, green: 0.64, blue: 0.29)
        case .review: return Color(red: 0.55, green: 0.62, blue: 0.72)
        }
    }
}

private extension KiteDirectoryTreemapNavigationState {
    var zoomLabel: String {
        "\(Int(zoomScale * 100))% · 层级 \(visibleDepth)"
    }
}

private extension Date {
    var kitePropertiesDate: String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter.string(from: self)
    }
}

