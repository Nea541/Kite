import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct KiteColumnBrowser: View {
    @ObservedObject var model: KiteModel
    @Binding var showsPreview: Bool
    @Binding var rightPaneMode: KiteRightPaneMode
    @Binding var focusedEntryPath: String?
    @EnvironmentObject private var agent: KiteAgentPanelModel
    private var showsColumnDetails: Bool {
        get { model.preferences.columnDetailsVisible }
        nonmutating set { model.setColumnDetailsVisible(newValue) }
    }

    private var showsDateColumn: Bool {
        get { model.preferences.dateColumnVisible }
        nonmutating set { model.setDateColumnVisible(newValue) }
    }

    private var showsKindColumn: Bool {
        get { model.preferences.kindColumnVisible }
        nonmutating set { model.setKindColumnVisible(newValue) }
    }

    private var showsSizeColumn: Bool {
        get { model.preferences.sizeColumnVisible }
        nonmutating set { model.setSizeColumnVisible(newValue) }
    }

    private var preferredColumnWidth: Double {
        get { Double(model.preferences.columnWidth) }
        nonmutating set { model.setPreferredColumnWidth(newValue) }
    }

    private var dateColumnBinding: Binding<Bool> {
        Binding(get: { showsDateColumn }, set: { showsDateColumn = $0 })
    }

    private var kindColumnBinding: Binding<Bool> {
        Binding(get: { showsKindColumn }, set: { showsKindColumn = $0 })
    }

    private var sizeColumnBinding: Binding<Bool> {
        Binding(get: { showsSizeColumn }, set: { showsSizeColumn = $0 })
    }

    private var preferredColumnWidthBinding: Binding<Double> {
        Binding(get: { preferredColumnWidth }, set: { preferredColumnWidth = $0 })
    }
    @State private var detailedColumnWidth = KiteTheme.detailedColumnWidth

    var body: some View {
        GeometryReader { geometry in
            let fusedColumnCount = min(2, model.columns.count)
            let standaloneColumns = Array(
                model.columns.dropLast(fusedColumnCount).enumerated()
            )
            let fusedColumns = Array(model.columns.suffix(2))
            HStack(spacing: KiteColumnBrowserMetrics.paneSpacing) {
                GeometryReader { columnViewport in
                    ScrollViewReader { proxy in
                        ScrollView(.horizontal) {
                            HStack(
                                alignment: .top,
                                spacing: KiteColumnBrowserMetrics.columnSpacing
                            ) {
                                ForEach(standaloneColumns, id: \.element.id) { item in
                                    browserColumn(
                                        item.element,
                                        index: item.offset,
                                        isActive: item.offset == model.columns.count - 1,
                                        joinsFusedGlassSurface: false
                                    )
                                }

                                if fusedColumns.count == 2 {
                                    fusedColumnPair(fusedColumns)
                                } else if let column = fusedColumns.first {
                                    browserColumn(
                                        column,
                                        index: 0,
                                        isActive: true,
                                        joinsFusedGlassSurface: false
                                    )
                                }
                            }
                            .padding(.vertical, 1)
                            // Keep short column sets at the leading edge instead of the trailing anchor.
                            .frame(minWidth: columnViewport.size.width, alignment: .leading)
                            .background(KiteShiftWheelHorizontalScroller())
                        }
                        .scrollIndicators(.hidden)
                        .kiteDefaultTrailingAnchor()
                        .onAppear {
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: false
                            )
                            model.syncColumnDirectoryWatchers()
                            PerformanceTrace.markOnce("macos.first_interactive")
                            model.markFirstContentIfStable()
                            markContentReadyIfNeeded()
                        }
                        .onChange(of: model.columns.map(\.id)) { _ in
                            // Directory navigation commits the active column in one frame. Animating
                            // this scroll competes with the scroll view's trailing anchor and makes
                            // the target column visibly over-travel before settling.
                            model.syncColumnDirectoryWatchers()
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: false
                            )
                            markContentReadyIfNeeded()
                        }
                        .onChange(of: model.firstContentGeneration) { _ in
                            model.markFirstContentIfStable()
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: false
                            )
                            markContentReadyIfNeeded()
                        }
                        .onChange(of: model.columns.map(\.isLoading)) { loadingStates in
                            // Warm the scroll-backed list after content arrives. Switching containers
                            // on hover changes the tree immediately before a click and causes a flash.
                            if loadingStates.contains(false) {
                                model.prepareInteractiveColumnRendering()
                            }
                            markContentReadyIfNeeded()
                        }
                        .onChange(of: showsPreview) { _ in
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: false
                            )
                        }
                        .onChange(of: model.selectedColumnEntry?.path) { _ in
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: false
                            )
                        }
                        .onChange(of: model.selectedColumnEntries.map(\.path)) { _ in
                            agent.updateFollowedSelection(
                                entries: model.selectedColumnEntries
                            )
                        }
                        .onChange(of: agent.contextMode) { _ in
                            agent.updateFollowedSelection(
                                entries: model.selectedColumnEntries
                            )
                        }
                        .onChange(of: showsColumnDetails) { _ in
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: true
                            )
                        }
                        .onChange(of: detailedColumnWidth) { _ in
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: columnViewport.size.width,
                                animated: false
                            )
                        }
                        .onChange(of: showsDateColumn) { _ in
                            scrollToActiveColumn(proxy, viewportWidth: columnViewport.size.width, animated: true)
                        }
                        .onChange(of: showsKindColumn) { _ in
                            scrollToActiveColumn(proxy, viewportWidth: columnViewport.size.width, animated: true)
                        }
                        .onChange(of: showsSizeColumn) { _ in
                            scrollToActiveColumn(proxy, viewportWidth: columnViewport.size.width, animated: true)
                        }
                        .onChange(of: columnViewport.size.width) { width in
                            scrollToActiveColumn(
                                proxy,
                                viewportWidth: width,
                                animated: false
                            )
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .clipped()

                if showsPreview {
                    let paneShape = RoundedRectangle(
                        cornerRadius: KiteTheme.panelRadius,
                        style: .continuous
                    )
                    rightPaneView
                        .frame(width: resolvedRightPaneWidth(availableWidth: geometry.size.width))
                        .frame(maxHeight: .infinity)
                        .clipShape(paneShape)
                        .kiteGlass(.panel, cornerRadius: KiteTheme.panelRadius)
                        .layoutPriority(1)
                }
            }
        }
        .animation(.snappy(duration: 0.22), value: showsColumnDetails)
        .task(id: detailsMeasurementKey) {
            await measureDetailedColumnWidth()
        }
    }

    private func browserColumn(
        _ column: BrowserColumn,
        index: Int,
        isActive: Bool,
        joinsFusedGlassSurface: Bool
    ) -> some View {
        KiteBrowserColumn(
            model: model,
            column: column,
            index: index,
            isActive: isActive,
            focusedEntryPath: $focusedEntryPath,
            showsDetails: showsColumnDetails && isActive,
            showsDateColumn: dateColumnBinding,
            showsKindColumn: kindColumnBinding,
            showsSizeColumn: sizeColumnBinding,
            preferredColumnWidth: preferredColumnWidthBinding,
            columnWidth: showsColumnDetails && isActive
                ? detailedColumnWidth
                : KiteTheme.columnWidth,
            usesLazyRendering: model.usesInteractiveColumnRendering,
            joinsFusedGlassSurface: joinsFusedGlassSurface,
            onToggleDetails: {
                withAnimation(.snappy(duration: 0.22)) {
                    showsColumnDetails.toggle()
                }
            },
            onShowDetails: {
                withAnimation(.snappy(duration: 0.22)) {
                    showsColumnDetails = true
                }
            }
        )
    }

    private func fusedColumnPair(_ columns: [BrowserColumn]) -> some View {
        let firstIndex = max(model.columns.count - 2, 0)
        return KiteFusedGlassColumnPair {
            browserColumn(
                columns[0],
                index: firstIndex,
                isActive: false,
                joinsFusedGlassSurface: true
            )
            .id(columns[0].id)

            KiteFusedGlassDivider()

            browserColumn(
                columns[1],
                index: firstIndex + 1,
                isActive: true,
                joinsFusedGlassSurface: true
            )
            .id(columns[1].id)
        }
    }

    private func markContentReadyIfNeeded() {
        guard !model.columns.isEmpty,
              model.columns.allSatisfy({ !$0.isLoading }) else {
            return
        }
        PerformanceTrace.markOnce("macos.first_content")
    }

    private func resolvedRightPaneWidth(availableWidth: CGFloat) -> CGFloat {
        let proportionalMaximum = availableWidth * 0.46
        let workspaceConstrainedMaximum = availableWidth - 220
        let maximumPaneWidth = max(240, min(proportionalMaximum, workspaceConstrainedMaximum))
        return min(KiteTheme.rightPaneWidth, maximumPaneWidth)
    }

    @ViewBuilder
    private var rightPaneView: some View {
        switch rightPaneMode {
        case .agent:
            KiteAgentPane(model: model) {
                rightPaneMode = .preview
            } onClose: {
                showsPreview = false
            }
        case .preview:
            let selectedEntries = model.selectedEntriesForInspector(
                focusedPath: focusedEntryPath
            )
            if selectedEntries.count > 1 {
                KiteMultiSelectionPreviewPane(
                    model: model,
                    entries: selectedEntries,
                    onShowAgent: {
                        rightPaneMode = .agent
                    },
                    onClose: {
                        showsPreview = false
                    }
                )
            } else if let selectedEntry = selectedEntries.first {
                KitePreviewPane(
                    model: model,
                    entry: selectedEntry,
                    onShowAgent: {
                        rightPaneMode = .agent
                    },
                    onClose: {
                        showsPreview = false
                    }
                )
            } else {
                KitePreviewEmptyPane(
                    onShowAgent: {
                        rightPaneMode = .agent
                    },
                    onClose: {
                        showsPreview = false
                    }
                )
            }
        }
    }

    private var detailsMeasurementKey: ColumnDetailsMeasurementKey {
        ColumnDetailsMeasurementKey(
            showsDetails: showsColumnDetails,
            showsDateColumn: showsDateColumn,
            showsKindColumn: showsKindColumn,
            showsSizeColumn: showsSizeColumn,
            preferredColumnWidth: preferredColumnWidth,
            columnID: model.columns.last?.id,
            entryCount: model.columns.last?.entries.count ?? 0,
            firstEntryPath: model.columns.last?.entries.first?.path,
            lastEntryPath: model.columns.last?.entries.last?.path
        )
    }

    private func measureDetailedColumnWidth() async {
        guard showsColumnDetails,
              let entries = model.columns.last?.entries else {
            detailedColumnWidth = KiteTheme.detailedColumnWidth
            return
        }

        let names = entries.map(\.name)
        let dateVisible = showsDateColumn
        let kindVisible = showsKindColumn
        let sizeVisible = showsSizeColumn
        let preferredWidth = CGFloat(preferredColumnWidth)
        let measuredWidth = await Task.detached(priority: .userInitiated) {
            KiteColumnDetailsLayout.columnWidth(
                for: names,
                showsDateColumn: dateVisible,
                showsKindColumn: kindVisible,
                showsSizeColumn: sizeVisible,
                preferredWidth: preferredWidth
            )
        }.value
        guard !Task.isCancelled else { return }
        detailedColumnWidth = measuredWidth
    }

    private func scrollToActiveColumn(
        _ proxy: ScrollViewProxy,
        viewportWidth: CGFloat,
        animated: Bool
    ) {
        guard let activeColumnID = model.columns.last?.id else { return }
        let activeColumnWidth = showsColumnDetails
            ? detailedColumnWidth
            : KiteTheme.columnWidth
        let anchor: UnitPoint = activeColumnWidth > viewportWidth ? .leading : .trailing
        DispatchQueue.main.async {
            if animated {
                withAnimation(.snappy(duration: 0.22)) {
                    proxy.scrollTo(activeColumnID, anchor: anchor)
                }
            } else {
                proxy.scrollTo(activeColumnID, anchor: anchor)
            }
        }
    }
}

private struct ColumnDetailsMeasurementKey: Equatable {
    let showsDetails: Bool
    let showsDateColumn: Bool
    let showsKindColumn: Bool
    let showsSizeColumn: Bool
    let preferredColumnWidth: Double
    let columnID: String?
    let entryCount: Int
    let firstEntryPath: String?
    let lastEntryPath: String?
}

private struct KiteShiftWheelHorizontalScroller: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView {
        KiteShiftWheelHorizontalScrollerView()
    }

    func updateNSView(_ nsView: NSView, context: Context) {}
}

private final class KiteShiftWheelHorizontalScrollerView: NSView {
    private weak var scrollView: NSScrollView?
    private var eventMonitor: Any?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        removeEventMonitor()
        scrollView = nil

        guard window != nil else { return }
        DispatchQueue.main.async { [weak self] in
            self?.installEventMonitorIfNeeded()
        }
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        nil
    }

    deinit {
        removeEventMonitor()
    }

    private func installEventMonitorIfNeeded() {
        guard eventMonitor == nil,
              let enclosingScrollView = enclosingScrollView else { return }
        scrollView = enclosingScrollView
        eventMonitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) {
            [weak self] event in
            self?.handleWheel(event) ?? event
        }
    }

    private func removeEventMonitor() {
        guard let eventMonitor else { return }
        NSEvent.removeMonitor(eventMonitor)
        self.eventMonitor = nil
    }

    private func handleWheel(_ event: NSEvent) -> NSEvent? {
        guard let scrollView,
              event.window === scrollView.window else { return event }

        let location = scrollView.convert(event.locationInWindow, from: nil)
        guard scrollView.bounds.contains(location),
              abs(event.scrollingDeltaY) > abs(event.scrollingDeltaX),
              event.scrollingDeltaY != 0 else { return event }

        if event.modifierFlags.contains(.shift) {
            let clipView = scrollView.contentView
            let documentWidth = scrollView.documentView?.frame.width ?? 0
            let maxX = max(0, documentWidth - clipView.bounds.width)
            let scale: CGFloat = event.hasPreciseScrollingDeltas ? 1 : 24
            let targetX = (clipView.bounds.origin.x - event.scrollingDeltaY * scale)
                .clamped(to: 0...maxX)

            clipView.scroll(to: NSPoint(x: targetX, y: clipView.bounds.origin.y))
            scrollView.reflectScrolledClipView(clipView)
            return nil
        }

        if let innerScrollView = verticalScrollView(
            at: event.locationInWindow,
            inside: scrollView
        ), innerScrollView.canScrollVertically(for: event.scrollingDeltaY) {
            return event
        }

        // Do not let the horizontal container map remaining vertical wheel
        // input onto horizontal scrolling after the inner list reaches an edge.
        return nil
    }

    private func verticalScrollView(
        at windowLocation: NSPoint,
        inside horizontalScrollView: NSScrollView
    ) -> NSScrollView? {
        guard let contentView = horizontalScrollView.window?.contentView else {
            return nil
        }
        let location = contentView.convert(windowLocation, from: nil)
        guard let hitView = contentView.hitTest(location) else { return nil }

        var current: NSView? = hitView
        while let view = current, view !== horizontalScrollView {
            if let scrollView = view as? NSScrollView,
               scrollView !== horizontalScrollView {
                return scrollView
            }
            current = view.superview
        }
        return nil
    }
}

private extension NSScrollView {
    func canScrollVertically(for deltaY: CGFloat) -> Bool {
        guard let documentView else { return false }
        let visibleHeight = contentView.bounds.height
        let documentHeight = documentView.bounds.height
        let maxY = max(0, documentHeight - visibleHeight)
        guard maxY > 0.5 else { return false }

        let y = contentView.bounds.origin.y
        let atTop = documentView.isFlipped ? y <= 0.5 : y >= maxY - 0.5
        let atBottom = documentView.isFlipped ? y >= maxY - 0.5 : y <= 0.5
        return deltaY > 0 ? !atTop : !atBottom
    }
}

private extension Comparable {
    func clamped(to range: ClosedRange<Self>) -> Self {
        min(max(self, range.lowerBound), range.upperBound)
    }
}

private extension View {
    @ViewBuilder
    func kiteDefaultTrailingAnchor() -> some View {
        if #available(macOS 14.0, *) {
            // Set the initial edge only. Re-anchoring on every size change fights
            // the explicit active-column scroll performed above.
            defaultScrollAnchor(.trailing)
        } else {
            self
        }
    }
}

private enum KiteColumnDetailsLayout {
    static let spacing: CGFloat = 8
    static let dateWidth: CGFloat = 84
    static let kindWidth: CGFloat = 70
    static let sizeWidth: CGFloat = 64
    private static let nameFontSize: CGFloat = 12.5
    private static let rowFixedWidth: CGFloat = 150
    private static let minimumColumnWidth: CGFloat = 250
    private static let maximumColumnWidth: CGFloat = 640

    static func columnWidth(
        for names: [String],
        showsDateColumn: Bool,
        showsKindColumn: Bool,
        showsSizeColumn: Bool,
        preferredWidth: CGFloat
    ) -> CGFloat {
        let font = NSFont.systemFont(ofSize: nameFontSize, weight: .medium)
        let textWidth = names.reduce(CGFloat.zero) { width, name in
            let nameWidth = (name as NSString).size(withAttributes: [.font: font]).width
            return max(width, ceil(nameWidth))
        }
        let details = [
            (showsDateColumn, dateWidth),
            (showsKindColumn, kindWidth),
            (showsSizeColumn, sizeWidth)
        ]
        let detailsWidth = details
            .filter { $0.0 }
            .reduce(CGFloat.zero) { $0 + $1.1 }
        let gapWidth = CGFloat(max(details.filter { $0.0 }.count - 1, 0)) * spacing
        let desiredWidth = max(
            preferredWidth,
            ceil(rowFixedWidth + detailsWidth + gapWidth + textWidth)
        )
        return min(max(desiredWidth, minimumColumnWidth), maximumColumnWidth)
    }
}

private enum KiteColumnBrowserMetrics {
    static let columnSpacing: CGFloat = 4
    static let paneSpacing: CGFloat = 6
}

private struct KiteFusedGlassColumnPair<Content: View>: View {
    @Environment(\.colorScheme) private var colorScheme

    private let content: Content
    private let cornerRadius: CGFloat = 20

    init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        KiteGlassEffectContainer(spacing: 0) {
            HStack(alignment: .top, spacing: 0) {
                content
            }
            .frame(maxHeight: .infinity)
            .kiteGlass(.panel, cornerRadius: cornerRadius)
            .overlay {
                shape
                    .strokeBorder(
                        LinearGradient(
                            colors: [
                                Color.white.opacity(colorScheme == .dark ? 0.20 : 0.52),
                                Color.primary.opacity(0.08),
                                Color.white.opacity(colorScheme == .dark ? 0.08 : 0.20),
                            ],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        ),
                        lineWidth: 0.8
                    )
                    .allowsHitTesting(false)
            }
            .overlay {
                shape
                    .fill(
                        LinearGradient(
                            colors: [
                                Color.white.opacity(colorScheme == .dark ? 0.05 : 0.12),
                                Color.clear,
                                Color.white.opacity(colorScheme == .dark ? 0.02 : 0.05),
                            ],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        )
                    )
                    .blendMode(.plusLighter)
                    .allowsHitTesting(false)
            }
            .shadow(color: .black.opacity(0.09), radius: 14, y: 4)
        }
    }
}

private struct KiteFusedGlassDivider: View {
    var body: some View {
        Rectangle()
            .fill(
                LinearGradient(
                    colors: [
                        Color.primary.opacity(0.025),
                        Color.primary.opacity(0.13),
                        Color.white.opacity(0.16),
                        Color.primary.opacity(0.04),
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                )
            )
            .frame(width: 0.6)
            .frame(maxHeight: .infinity)
            .allowsHitTesting(false)
    }
}

private struct KiteBrowserColumnSurfaceModifier: ViewModifier {
    let isActive: Bool
    let joinsFusedGlassSurface: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if joinsFusedGlassSurface {
            content
        } else {
            let shape = RoundedRectangle(cornerRadius: 20, style: .continuous)
            content
                .background(
                    Color(nsColor: .controlBackgroundColor).opacity(0.42),
                    in: shape
                )
                .background(.ultraThinMaterial, in: shape)
                .overlay {
                    shape.strokeBorder(
                        isActive
                            ? Color.accentColor.opacity(0.22)
                            : Color.primary.opacity(0.07),
                        lineWidth: 0.7
                    )
                }
                .shadow(color: .black.opacity(0.08), radius: 12, y: 3)
        }
    }
}

private struct KiteBrowserColumn: View {
    @ObservedObject var model: KiteModel
    let column: BrowserColumn
    let index: Int
    let isActive: Bool
    @Binding var focusedEntryPath: String?
    let showsDetails: Bool
    @Binding var showsDateColumn: Bool
    @Binding var showsKindColumn: Bool
    @Binding var showsSizeColumn: Bool
    @Binding var preferredColumnWidth: Double
    let columnWidth: CGFloat
    let usesLazyRendering: Bool
    let joinsFusedGlassSurface: Bool
    let onToggleDetails: () -> Void
    let onShowDetails: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            header
            Rectangle()
                .fill(Color.primary.opacity(0.06))
                .frame(height: 0.5)
                .padding(.horizontal, 10)

            if showsDetails {
                detailsHeader
                    .transition(.move(edge: .top).combined(with: .opacity))
            }

            if let loadError = column.loadError {
                directoryErrorState(loadError)
            } else if column.isLoading {
                loadingState
            } else if column.entries.isEmpty {
                emptyState
            } else {
                ScrollViewReader { proxy in
                    Group {
                        if usesLazyRendering {
                            interactiveColumnScroll(proxy)
                        } else {
                            virtualizedColumnList(proxy)
                        }
                    }
                    .onChange(of: column.searchQuery) { _ in
                        let firstMatchID = column.entries.first?.id
                        guard let firstMatchID else { return }
                        DispatchQueue.main.async {
                            proxy.scrollTo(firstMatchID, anchor: .top)
                        }
                    }
                    .onChange(of: model.columnSearchSelectionPath) { selected in
                        guard let selected,
                              column.entries.contains(where: { $0.path == selected }) else {
                            return
                        }
                        DispatchQueue.main.async {
                            proxy.scrollTo(selected, anchor: .center)
                        }
                    }
                }
            }
        }
        .frame(width: columnWidth)
        .frame(maxHeight: .infinity)
        .contentShape(Rectangle())
        .modifier(
            KiteBrowserColumnSurfaceModifier(
                isActive: isActive,
                joinsFusedGlassSurface: joinsFusedGlassSurface
            )
        )
        .animation(.snappy(duration: 0.22), value: showsDetails)
        .animation(.snappy(duration: 0.18), value: model.activeColumnSearchPath)
        .onHover { hovered in
            if hovered {
                let path = column.path
                model.markColumnHovered(index: index)
                model.noteColumnHover(path: path)
            }
        }
        .modifier(
            KiteFileDropModifier(
                destination: column.path,
                cornerRadius: 20
            ) { providers in
                model.handleFileDrop(providers, destination: column.path)
                return true
            }
        )
        .contextMenu {
            KiteContextMenuView(
                model: model,
                target: .background(path: column.path, title: column.title)
            )
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(column.title)，\(column.totalEntries) 个项目")
    }

    private var header: some View {
        HStack(spacing: 8) {
            Image(systemName: isActive ? "folder.fill" : "folder")
                .font(.system(size: 12, weight: .semibold))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(isActive ? Color.accentColor : Color.secondary)

            Text(column.title)
                .font(.system(size: 11.5, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer(minLength: 4)

            if isActive {
                Button(action: onToggleDetails) {
                    Image(systemName: showsDetails ? "rectangle.grid.2x2.fill" : "rectangle.grid.2x2")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(showsDetails ? Color.accentColor : Color.secondary)
                        .frame(width: 22, height: 22)
                        .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .buttonStyle(.plain)
                .help(showsDetails ? "隐藏详细信息" : "显示详细信息")
                .accessibilityLabel(showsDetails ? "隐藏详细信息" : "显示详细信息")
            }

            columnRulesMenu
        }
        .padding(.leading, 10)
        .padding(.trailing, 6)
        .frame(height: 39)
        .overlay(alignment: .bottomLeading) {
            if isActive {
                Capsule()
                    .fill(
                        LinearGradient(
                            colors: [KiteTheme.brandOrange, Color.accentColor],
                            startPoint: .leading,
                            endPoint: .trailing
                        )
                    )
                    .frame(width: 28, height: 2)
                    .padding(.leading, 13)
                    .padding(.bottom, -1)
            }
        }
    }

    private func interactiveColumnScroll(_ proxy: ScrollViewProxy) -> some View {
        ScrollView {
            LazyVStack(spacing: 2) {
                columnRows
                pagingFooter
            }
            .padding(.horizontal, 3)
            .padding(.vertical, 5)
        }
        .scrollIndicators(.hidden)
    }

    private func virtualizedColumnList(_ proxy: ScrollViewProxy) -> some View {
        List {
            columnRows
                .listRowInsets(EdgeInsets())
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
            pagingFooter
                .listRowInsets(EdgeInsets())
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .scrollIndicators(.hidden)
    }

    @ViewBuilder
    private var columnRows: some View {
        if column.group == .none {
            ForEach(column.entries) { entry in
                columnRow(.entry(entry))
            }
        } else {
            ForEach(column.displayRows) { row in
                columnRow(row)
            }
        }
    }

    @ViewBuilder
    private var pagingFooter: some View {
        if column.isLoadingMore {
            HStack(spacing: 6) {
                ProgressView()
                    .controlSize(.mini)
                Text("加载更多…")
                    .font(.system(size: 9.5))
                    .foregroundStyle(.tertiary)
            }
            .frame(maxWidth: .infinity, alignment: .center)
            .padding(.vertical, 6)
        } else {
            Color.clear
                .frame(height: 1)
                .onAppear {
                    model.loadMoreEntries(columnIndex: index)
                }
        }
    }

    private var isSearchOpen: Bool {
        model.activeColumnSearchPath == column.path
    }

    @ViewBuilder
    private func columnRow(_ row: BrowserColumnRow) -> some View {
        switch row {
        case .group(let title, let count, let isCollapsed):
            Button {
                model.toggleColumnGroup(index: index, title: title)
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                        .font(.system(size: 8, weight: .bold))
                        .foregroundStyle(.tertiary)
                        .frame(width: 10)

                    Text(title)
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.secondary)

                    Spacer(minLength: 0)

                    Text("\(count)")
                        .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.tertiary)
                }
                .padding(.horizontal, 6)
                .frame(height: 24)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
                .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 7))
            }
            .buttonStyle(.plain)
            .help(isCollapsed ? "展开 \(title)" : "折叠 \(title)")
            .accessibilityLabel(
                "\(title)，\(count) 个项目，\(isCollapsed ? "已折叠" : "已展开")"
            )
        case .entry(let entry):
            KiteBrowserRow(
                model: model,
                entry: entry,
                columnIndex: index,
                columnPath: column.path,
                isSelected: column.selectedPaths.contains(entry.path),
                focusedEntryPath: $focusedEntryPath,
                searchQuery: column.searchQuery,
                showsDetails: showsDetails,
                showsDateColumn: showsDateColumn,
                showsKindColumn: showsKindColumn,
                showsSizeColumn: showsSizeColumn
            )
        }
    }

    private var columnRulesMenu: some View {
        Menu {
            Menu {
                ForEach(BrowserColumnSortKey.allCases) { key in
                    Button {
                        model.toggleColumnSort(index: index, key: key)
                    } label: {
                        HStack {
                            Text(key.title)
                            Spacer()
                            if column.sortKey == key {
                                Image(systemName: column.sortAscending ? "arrow.up" : "arrow.down")
                            }
                        }
                    }
                }
            } label: {
                Label("排序", systemImage: "arrow.up.arrow.down")
            }

            Menu {
                ForEach(BrowserColumnFilter.allCases) { filter in
                    Button {
                        model.setColumnFilter(index: index, filter: filter)
                    } label: {
                        ruleLabel(filter.title, selected: column.filter == filter)
                    }
                }
            } label: {
                Label("筛选", systemImage: "line.3.horizontal.decrease.circle")
            }

            Menu {
                ForEach(BrowserColumnGroup.allCases) { group in
                    Button {
                        model.setColumnGroup(index: index, group: group)
                    } label: {
                        ruleLabel(group.title, selected: column.group == group)
                    }
                }
            } label: {
                Label("分组", systemImage: "rectangle.3.group")
            }

            Menu {
                Toggle("显示修改日期列", isOn: columnVisibilityBinding($showsDateColumn))
                Toggle("显示类型列", isOn: columnVisibilityBinding($showsKindColumn))
                Toggle("显示大小列", isOn: columnVisibilityBinding($showsSizeColumn))

                Divider()

                Button {
                    preferredColumnWidth = 260
                } label: {
                    ruleLabel("紧凑宽度", selected: preferredColumnWidth == 260)
                }
                Button {
                    preferredColumnWidth = 416
                } label: {
                    ruleLabel("标准宽度", selected: preferredColumnWidth == 416)
                }
                Button {
                    preferredColumnWidth = 520
                } label: {
                    ruleLabel("宽列", selected: preferredColumnWidth == 520)
                }

                Divider()

                Button("重置列与布局") {
                    showsDateColumn = true
                    showsKindColumn = true
                    showsSizeColumn = true
                    preferredColumnWidth = 416
                    onShowDetails()
                }
            } label: {
                Label("列与布局", systemImage: "tablecells")
            }

            Divider()

            Button {
                model.resetColumnView(index: index)
            } label: {
                Label("重置分栏显示规则", systemImage: "arrow.counterclockwise")
            }
            .disabled(column.isDefaultView)
        } label: {
            Image(systemName: "slider.horizontal.3")
                .font(.system(size: 11, weight: .semibold))
                .frame(width: 22, height: 22)
                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .help("分栏显示规则")
        .accessibilityLabel("分栏显示规则")
    }

    private func ruleLabel(_ title: String, selected: Bool) -> some View {
        HStack {
            Text(title)
            Spacer()
            if selected {
                Image(systemName: "checkmark")
            }
        }
    }

    private func columnVisibilityBinding(_ binding: Binding<Bool>) -> Binding<Bool> {
        Binding(
            get: { binding.wrappedValue },
            set: { visible in
                binding.wrappedValue = visible
                if visible, !showsDetails {
                    onShowDetails()
                }
            }
        )
    }

    private var detailsHeader: some View {
        HStack(spacing: KiteColumnDetailsLayout.spacing) {
            sortHeaderButton(
                "名称",
                key: .name,
                alignment: .leading,
                leadingPadding: 29
            )

            if showsDateColumn {
                sortHeaderButton(
                    "日期",
                    key: .modified,
                    width: KiteColumnDetailsLayout.dateWidth
                )
            }

            if showsKindColumn {
                sortHeaderButton(
                    "类型",
                    key: .kind,
                    width: KiteColumnDetailsLayout.kindWidth
                )
            }

            if showsSizeColumn {
                sortHeaderButton(
                    "大小",
                    key: .size,
                    width: KiteColumnDetailsLayout.sizeWidth,
                    alignment: .trailing
                )
            }
        }
        .font(.system(size: 9.5, weight: .semibold))
        .foregroundStyle(.tertiary)
        .padding(.horizontal, 6)
        .frame(height: 24)
        .background(Color.primary.opacity(0.025))
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(Color.primary.opacity(0.045))
                .frame(height: 0.5)
        }
    }

    private func sortHeaderButton(
        _ title: String,
        key: BrowserColumnSortKey,
        width: CGFloat? = nil,
        alignment: Alignment = .leading,
        leadingPadding: CGFloat = 0
    ) -> some View {
        let isSorted = column.sortKey == key
        return Button {
            model.toggleColumnSort(index: index, key: key)
        } label: {
            // Keep the title before the sort indicator to match the Windows table headers.
            HStack(spacing: 3) {
                Text(title)
                if isSorted {
                    Image(systemName: column.sortAscending ? "arrow.up" : "arrow.down")
                        .font(.system(size: 7.5, weight: .bold))
                }
            }
            .font(.system(size: 9.5, weight: .semibold))
            .padding(.leading, leadingPadding)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: alignment)
            .contentShape(Rectangle())
        }
        .frame(width: width)
        .buttonStyle(.plain)
        .foregroundStyle(isSorted ? Color.secondary : Color.secondary.opacity(0.68))
        .help(sortHeaderHelp(title, key: key))
        .accessibilityLabel(sortHeaderHelp(title, key: key))
    }

    private func sortHeaderHelp(_ title: String, key: BrowserColumnSortKey) -> String {
        guard column.sortKey == key else {
            return "按\(title)排序"
        }
        return column.sortAscending
            ? "当前按\(title)升序，点击改为降序"
            : "当前按\(title)降序，点击改为升序"
    }

    private var emptyState: some View {
        VStack(spacing: 10) {
            ZStack {
                Circle()
                    .fill(Color.primary.opacity(0.045))
                    .frame(width: 54, height: 54)

                Image(
                    systemName: column.searchQuery != nil
                        ? "magnifyingglass"
                        : (column.filter == .all ? "wind" : "line.3.horizontal.decrease")
                )
                .font(.system(size: 22, weight: .light))
                .foregroundStyle(.tertiary)
            }

            Text(isSearchOpen && model.columnSearchLoading ? "搜索中…" : column.emptyLabel)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)

            if column.searchQuery == nil && column.filter == .all {
                Button("新建文件夹…") {
                    model.createFolder(in: column.path)
                }
                .buttonStyle(.plain)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(Color.accentColor)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
    }

    private var loadingState: some View {
        VStack(spacing: 10) {
            ProgressView()
                .controlSize(.small)

            Text("正在加载…")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("正在加载 \(column.title)")
    }

    private func directoryErrorState(_ message: String) -> some View {
        VStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 24, weight: .medium))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(.orange)

            Text("无法打开文件夹")
                .font(.system(size: 13, weight: .semibold))

            Text(message)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .lineLimit(4)

            HStack(spacing: 8) {
                Button("重试") {
                    model.retryDirectoryColumn(index)
                }
                .buttonStyle(.borderedProminent)

                Button("在 Finder 中显示") {
                    NSWorkspace.shared.activateFileViewerSelecting([
                        URL(fileURLWithPath: column.path)
                    ])
                }
                .buttonStyle(.bordered)
            }
            .controlSize(.small)

            if message.contains("拒绝访问") || message.contains("系统保护") {
                Button("打开权限设置") {
                    KitePermissionsOnboardingWindowController.show(force: true)
                }
                .buttonStyle(.plain)
                .font(.system(size: 10.5, weight: .medium))
                .foregroundStyle(Color.accentColor)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("无法打开文件夹 \(column.title)：\(message)")
    }
}

private struct KiteFileDropModifier: ViewModifier {
    let destination: String?
    let cornerRadius: CGFloat
    let handleDrop: ([NSItemProvider]) -> Bool

    @State private var isTargeted = false

    @ViewBuilder
    func body(content: Content) -> some View {
        if let destination {
            content
                .onDrop(
                    of: [KitePlatform.fileDragContentType, .fileURL],
                    isTargeted: $isTargeted
                ) { providers in
                    handleDrop(providers)
                }
                .overlay {
                    if isTargeted {
                        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                            .strokeBorder(Color.accentColor, lineWidth: 1.5)
                            .allowsHitTesting(false)
                    }
                }
                .accessibilityHint("可将文件或文件夹拖到这里：\(destination)")
        } else {
            content
        }
    }
}

private struct KiteBrowserRow: View {
    let model: KiteModel
    let entry: BrowserEntry
    let columnIndex: Int
    let columnPath: String
    let isSelected: Bool
    @Binding var focusedEntryPath: String?
    let searchQuery: String?
    let showsDetails: Bool
    let showsDateColumn: Bool
    let showsKindColumn: Bool
    let showsSizeColumn: Bool

    @State private var isHovering = false
    @State private var directoryPrefetchTask: Task<Void, Never>?

    var body: some View {
        Button {
            // A plain SwiftUI button click does not resign a focused search
            // field on macOS. End text editing first so keyboard focus belongs
            // to the selected browser row again.
            NSApp.keyWindow?.makeFirstResponder(nil)
            model.select(
                column: columnIndex,
                entry: entry,
                modifiers: NSEvent.modifierFlags
            )
            focusedEntryPath = entry.path
        } label: {
            HStack(spacing: showsDetails ? KiteColumnDetailsLayout.spacing : 7) {
                nameCell

                if showsDetails && showsDateColumn {
                    Text(metadataDate)
                        .font(.system(size: 10.5, design: .rounded))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .frame(width: KiteColumnDetailsLayout.dateWidth, alignment: .leading)

                }

                if showsDetails && showsKindColumn {
                    Text(metadataKind)
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(width: KiteColumnDetailsLayout.kindWidth, alignment: .leading)

                }

                if showsDetails && showsSizeColumn {
                    Text(metadataSize)
                        .font(.system(size: 10.5, design: .rounded))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .monospacedDigit()
                        .frame(width: KiteColumnDetailsLayout.sizeWidth, alignment: .trailing)
                }
            }
            .padding(.horizontal, 6)
            .frame(height: 32)
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
            .background {
                if isSelected {
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .kiteGlass(.selection, cornerRadius: 9)
                } else if isHovering {
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(Color.primary.opacity(0.055))
                }
            }
        }
        .buttonStyle(.plain)
        .onHover { hovered in
            isHovering = hovered
            directoryPrefetchTask?.cancel()
            directoryPrefetchTask = nil
            guard hovered, entry.isDirectory else { return }
            let path = entry.path
            directoryPrefetchTask = Task {
                try? await Task.sleep(for: .milliseconds(70))
                guard !Task.isCancelled else { return }
                model.prefetchDirectory(path: path)
            }
        }
        .onDisappear {
            directoryPrefetchTask?.cancel()
            directoryPrefetchTask = nil
        }
        .onDrag {
            KitePlatform.fileDragItemProvider(
                paths: model.dragPaths(column: columnIndex, entry: entry),
                primaryPath: entry.path
            )
        }
        .modifier(
            KiteFileDropModifier(
                destination: entry.isDirectory ? entry.path : nil,
                cornerRadius: 9
            ) { providers in
                model.handleFileDrop(providers, destination: entry.path)
                return true
            }
        )
        .simultaneousGesture(
            TapGesture(count: 2).onEnded {
                if !entry.isDirectory {
                    KitePlatform.openPreviewEntry(entry.path)
                }
            }
        )
        .contextMenu {
            KiteContextMenuView(
                model: model,
                target: .entries(
                    entry,
                    columnIndex: columnIndex,
                    surface: searchQuery == nil ? .browserColumns : .searchColumn
                )
            )
        }
        .help(entry.path)
        .accessibilityLabel(accessibilityLabel)
    }

    private var nameCell: some View {
        HStack(spacing: 9) {
            ZStack(alignment: .bottomTrailing) {
                KiteFileIcon(path: entry.path, isDirectory: entry.isDirectory, size: 20)

                if let badge = vcsBadge {
                    Text(badge.code)
                        .font(.system(size: 7.5, weight: .bold, design: .rounded))
                        .foregroundStyle(badge.color)
                        .frame(width: 11, height: 11)
                        .background(
                            Color(nsColor: .windowBackgroundColor),
                            in: RoundedRectangle(
                                cornerRadius: badge.isSvn ? 3 : 5,
                                style: .continuous
                            )
                        )
                        .overlay {
                            RoundedRectangle(
                                cornerRadius: badge.isSvn ? 3 : 5,
                                style: .continuous
                            )
                            .strokeBorder(badge.color.opacity(0.85), lineWidth: 0.7)
                        }
                        .offset(x: 2, y: 2)
                }
            }
            .frame(width: 22, height: 22)
            .accessibilityHidden(true)

            highlightedName
                .font(.system(size: 12.5, weight: isSelected ? .medium : .regular))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)

            if let relativeParent {
                Text(relativeParent + "/")
                    .font(.system(size: 9.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            Spacer(minLength: 4)

            if entry.isDirectory {
                Image(systemName: "chevron.right")
                    .font(.system(size: 8.5, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .padding(.trailing, 3)
            } else if isHovering {
                Image(systemName: "arrow.up.forward")
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(.tertiary)
                    .padding(.trailing, 3)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var metadataDate: String {
        guard let modifiedUnixMs = entry.modifiedUnixMs else { return "—" }
        let date = Date(timeIntervalSince1970: TimeInterval(modifiedUnixMs) / 1_000)
        return date.formatted(date: .numeric, time: .omitted)
    }

    private var relativeParent: String? {
        guard searchQuery != nil else { return nil }
        let parent = (entry.path as NSString).deletingLastPathComponent
        guard !parent.isEmpty, parent != columnPath else { return nil }
        guard parent.lowercased().hasPrefix(columnPath.lowercased()) else { return nil }
        var relative = String(parent.dropFirst(columnPath.count))
        while relative.hasPrefix("/") || relative.hasPrefix("\\") {
            relative.removeFirst()
        }
        return relative.isEmpty ? nil : relative
    }

    private var highlightedName: Text {
        guard let query = searchQuery?.trimmingCharacters(in: .whitespacesAndNewlines),
              !query.isEmpty else {
            return Text(entry.name)
        }

        var result = Text("")
        var cursor = entry.name.startIndex
        while let range = entry.name.range(
            of: query,
            options: [.caseInsensitive],
            range: cursor..<entry.name.endIndex
        ) {
            result = result + Text(String(entry.name[cursor..<range.lowerBound]))
            result = result + Text(String(entry.name[range]))
                .foregroundColor(Color.accentColor)
                .bold()
            cursor = range.upperBound
            if cursor == entry.name.endIndex {
                break
            }
        }
        return result + Text(String(entry.name[cursor...]))
    }

    private var metadataKind: String {
        entry.isDirectory ? "文件夹" : entry.kindLabel
    }

    private var metadataSize: String {
        guard !entry.isDirectory else { return "—" }
        return ByteCountFormatter.string(
            fromByteCount: Int64(clamping: entry.size),
            countStyle: .file
        )
    }

    private var accessibilityLabel: String {
        var parts = [entry.name, entry.isDirectory ? "文件夹" : entry.kindLabel]
        if let git = entry.gitStatus {
            parts.append("Git \(git)")
        }
        if let svn = entry.svnStatus {
            parts.append("SVN \(svn)")
        }
        return parts.joined(separator: "，")
    }

    private var vcsBadge: KiteVcsBadge? {
        let git = KiteVcsBadge(value: entry.gitStatus, isSvn: false)
        let svn = KiteVcsBadge(value: entry.svnStatus, isSvn: true)
        if let git, let svn {
            return svn.rank > git.rank ? svn : git
        }
        return git ?? svn
    }
}

struct KiteVcsBadge {
    let code: String
    let color: Color
    let isSvn: Bool
    let rank: Int

    init?(value: String?, isSvn: Bool) {
        guard let value else { return nil }

        let code: String
        if let open = value.lastIndex(of: "("),
           let close = value.lastIndex(of: ")"),
           open < close {
            code = String(value[value.index(after: open)..<close])
        } else {
            code = String(value.prefix(1))
        }

        let color: Color
        let rank: Int
        switch code {
        case "C", "!", "D":
            color = .red
            rank = code == "C" ? 10 : (code == "!" ? 9 : 8)
        case "R", "A":
            color = .green
            rank = code == "R" ? 7 : 6
        case "P", "M":
            color = .orange
            rank = code == "P" ? 5 : 4
        case "?":
            color = .cyan
            rank = 3
        case "X":
            color = .gray
            rank = 2
        default:
            color = .gray
            rank = 1
        }

        self.code = code
        self.color = color
        self.isSvn = isSvn
        self.rank = rank
    }
}

struct KiteContentSearchResults: View {
    @ObservedObject var model: KiteModel
    @Environment(\.colorScheme) private var colorScheme
    @State private var selectedPath: String?

    private var primaryTextColor: Color {
        colorScheme == .dark ? .white : .black.opacity(0.88)
    }

    private var secondaryTextColor: Color {
        colorScheme == .dark ? .white.opacity(0.64) : .black.opacity(0.58)
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "text.magnifyingglass")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Color.accentColor)

                if let search = model.contentSearch {
                    Text("“\(search.query)”的内容结果")
                        .font(.system(size: 12, weight: .semibold))
                    Text("\(search.files.count) 个文件")
                        .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color.primary.opacity(0.055), in: Capsule())
                    Text("\(search.totalMatches) 处匹配")
                        .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.tertiary)
                    if let summary = model.globalSearchFilterSummary {
                        Text(summary)
                            .font(.system(size: 9.5, weight: .medium))
                            .foregroundStyle(.tertiary)
                    }
                    if search.partial {
                        Text("索引更新中")
                            .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                            .foregroundStyle(.orange)
                    } else if search.truncated {
                        Text("部分结果")
                            .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                            .foregroundStyle(.tertiary)
                    }
                } else {
                    Text("正在搜索文件内容…")
                        .font(.system(size: 12, weight: .semibold))
                    ProgressView()
                        .controlSize(.small)
                }

                Spacer(minLength: 8)

                Text(model.currentSearchScopeTitle)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }
            .padding(.horizontal, 14)
            .frame(height: 40)

            Rectangle()
                .fill(Color.primary.opacity(0.06))
                .frame(height: 0.5)
                .padding(.horizontal, 10)

            if let search = model.contentSearch, search.files.isEmpty {
                VStack(spacing: 10) {
                    Image(systemName: "text.magnifyingglass")
                        .font(.system(size: 30, weight: .light))
                        .foregroundStyle(.tertiary)
                    Text("没有找到匹配的文件内容")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(secondaryTextColor)
                    if search.partial {
                        Text("索引仍在后台更新")
                            .font(.system(size: 10))
                            .foregroundStyle(.tertiary)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let search = model.contentSearch {
                ScrollView {
                    LazyVStack(spacing: 8) {
                        ForEach(search.files) { file in
                            contentFileRow(file, search: search)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 8)
                }
                .scrollIndicators(.hidden)
            } else {
                ProgressView()
                    .controlSize(.small)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(
            Color(nsColor: .controlBackgroundColor).opacity(0.42),
            in: RoundedRectangle(cornerRadius: 20, style: .continuous)
        )
        .background(
            .ultraThinMaterial,
            in: RoundedRectangle(cornerRadius: 20, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(Color.accentColor.opacity(0.2), lineWidth: 0.7)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onChange(of: model.contentSearch?.query) { _ in
            selectedPath = nil
        }
    }

    private func contentFileRow(
        _ file: BrowserContentFileMatch,
        search: BrowserContentSearchState
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                selectedPath = file.path
            } label: {
                HStack(spacing: 9) {
                    KiteFileIcon(path: file.path, isDirectory: false, size: 22)
                        .frame(width: 24, height: 24)

                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(file.name)
                                .font(.system(size: 12.5, weight: .semibold))
                                .foregroundStyle(primaryTextColor)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Text("\(file.matchCount) 处")
                                .font(.system(size: 9.5, weight: .medium, design: .rounded))
                                .foregroundStyle(secondaryTextColor)
                        }
                        Text(file.relativePath)
                            .font(.system(size: 9.5, design: .monospaced))
                            .foregroundStyle(secondaryTextColor)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }

                    Spacer(minLength: 8)

                    VStack(alignment: .trailing, spacing: 2) {
                        Text(file.kindLabel)
                        Text(ByteCountFormatter.string(
                            fromByteCount: Int64(clamping: file.size),
                            countStyle: .file
                        ))
                        if let modified = file.modifiedUnixMs {
                            Text(Date(timeIntervalSince1970: TimeInterval(modified) / 1_000)
                                .formatted(date: .numeric, time: .shortened))
                        }
                    }
                    .font(.system(size: 9.5))
                    .foregroundStyle(secondaryTextColor)
                    .lineLimit(1)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 7)
                .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .background {
                    if selectedPath == file.path {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .kiteGlass(.selection, cornerRadius: 10)
                    }
                }
            }
            .buttonStyle(.plain)
            .simultaneousGesture(
                TapGesture(count: 2).onEnded {
                    KitePlatform.openPreviewEntry(file.path)
                }
            )
            .contextMenu {
                KiteContextMenuView(
                    model: model,
                    target: .entries(
                        BrowserEntry(contentMatch: file),
                        columnIndex: nil,
                        surface: .searchContent
                    )
                )
            }
            .help(file.path)
            .accessibilityLabel("\(file.name)，\(file.matchCount) 处内容匹配")

            VStack(alignment: .leading, spacing: 4) {
                ForEach(file.matches) { line in
                    HStack(alignment: .top, spacing: 9) {
                        Text("\(line.lineNumber)")
                            .font(.system(size: 9.5, design: .monospaced))
                            .foregroundStyle(secondaryTextColor)
                            .frame(width: 42, alignment: .trailing)
                        contentLineText(line)
                            .font(.system(size: 10.5, design: .monospaced))
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .textSelection(.enabled)
                        Spacer(minLength: 0)
                    }
                }
                if file.matchCount > UInt64(file.matches.count) {
                    Text("还有 \(file.matchCount - UInt64(file.matches.count)) 处匹配")
                        .font(.system(size: 9.5))
                        .foregroundStyle(.tertiary)
                        .padding(.leading, 51)
                }
            }
            .padding(.horizontal, 8)
            .padding(.bottom, 5)
        }
        .padding(.vertical, 2)
        .background(
            Color(nsColor: .windowBackgroundColor).opacity(0.72),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.055), lineWidth: 0.5)
        }
        .help("索引状态：\(search.indexState)")
    }

    private func contentLineText(_ line: BrowserContentLineMatch) -> Text {
        guard let start = line.columnStart,
              let end = line.columnEnd,
              start > 0,
              end > start else {
            return Text(line.text).foregroundColor(primaryTextColor.opacity(0.82))
        }
        let startOffset = Int(clamping: start - 1)
        let endOffset = Int(clamping: end - 1)
        guard let startIndex = line.text.index(
            line.text.startIndex,
            offsetBy: startOffset,
            limitedBy: line.text.endIndex
        ), let endIndex = line.text.index(
            line.text.startIndex,
            offsetBy: endOffset,
            limitedBy: line.text.endIndex
        ), startIndex < endIndex else {
            return Text(line.text).foregroundColor(primaryTextColor.opacity(0.82))
        }
        return Text(String(line.text[..<startIndex]))
            .foregroundColor(primaryTextColor.opacity(0.82))
            + Text(String(line.text[startIndex..<endIndex]))
                .bold()
                .foregroundColor(Color.accentColor)
            + Text(String(line.text[endIndex...]))
                .foregroundColor(primaryTextColor.opacity(0.82))
    }
}

struct KiteGlobalSearchResults: View {
    @ObservedObject var model: KiteModel
    @State private var selectedPath: String?
    @State private var expandedGroups: Set<String> = []

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Color.accentColor)

                if let search = model.globalSearch {
                    Text("“\(search.query)”的搜索结果")
                        .font(.system(size: 12, weight: .semibold))
                    Text("\(search.entries.count) 项")
                        .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Color.primary.opacity(0.055), in: Capsule())
                    if let summary = model.globalSearchFilterSummary {
                        Text(summary)
                            .font(.system(size: 9.5, weight: .medium))
                            .foregroundStyle(.tertiary)
                    }
                    if search.partial {
                        Text("索引结果，正在核对全部文件…")
                            .font(.system(size: 9.5, weight: .medium))
                            .foregroundStyle(.tertiary)
                    }
                    if search.truncated {
                        Text("结果不完整")
                            .font(.system(size: 9.5, weight: .medium))
                            .foregroundStyle(.tertiary)
                    }
                } else {
                    Text("正在搜索…")
                        .font(.system(size: 12, weight: .semibold))
                    ProgressView()
                        .controlSize(.small)
                }

                Spacer(minLength: 8)

                Text(model.currentSearchScopeTitle)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .padding(.horizontal, 14)
            .frame(height: 40)

            Rectangle()
                .fill(Color.primary.opacity(0.06))
                .frame(height: 0.5)
                .padding(.horizontal, 10)

            if let search = model.globalSearch, search.entries.isEmpty {
                VStack(spacing: 10) {
                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 30, weight: .light))
                        .foregroundStyle(.tertiary)
                    Text("无搜索结果")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.globalSearch != nil {
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(model.globalSearch?.groups ?? []) { group in
                            let visible = expandedGroups.contains(group.key)
                                ? group.entries
                                : Array(group.entries.prefix(1))
                            ForEach(visible) { entry in
                                searchRow(entry, groupCount: group.entries.count)
                            }
                            if group.entries.count > 1 {
                                Button {
                                    if expandedGroups.contains(group.key) {
                                        expandedGroups.remove(group.key)
                                    } else {
                                        expandedGroups.insert(group.key)
                                    }
                                } label: {
                                    Text(expandedGroups.contains(group.key)
                                        ? "收起其他位置"
                                        : "展开另外 \(group.entries.count - 1) 个位置")
                                        .font(.system(size: 10, weight: .medium))
                                        .foregroundStyle(.secondary)
                                        .padding(.leading, 39)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                    .padding(.horizontal, 6)
                    .padding(.vertical, 6)
                }
                .scrollIndicators(.hidden)
            } else {
                ProgressView()
                    .controlSize(.small)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(
            Color(nsColor: .controlBackgroundColor).opacity(0.42),
            in: RoundedRectangle(cornerRadius: 20, style: .continuous)
        )
        .background(
            .ultraThinMaterial,
            in: RoundedRectangle(cornerRadius: 20, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(Color.accentColor.opacity(0.2), lineWidth: 0.7)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onChange(of: model.globalSearch?.query) { _ in
            selectedPath = nil
            expandedGroups = []
        }
    }

    private func searchRow(_ entry: BrowserEntry, groupCount: Int) -> some View {
        Button {
            selectedPath = entry.path
        } label: {
            HStack(alignment: .center, spacing: 10) {
                KiteFileIcon(path: entry.path, isDirectory: entry.isDirectory, size: 18)
                    .opacity(0.58)
                    .frame(width: 22, height: 22)

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(entry.name)
                            .font(.system(size: 12.5, weight: .semibold))
                            .lineLimit(1)
                            .truncationMode(.middle)
                        if groupCount > 1 {
                            Text("\(groupCount) 个位置")
                                .font(.system(size: 9, weight: .semibold, design: .rounded))
                                .foregroundStyle(Color.accentColor)
                                .padding(.horizontal, 5)
                                .padding(.vertical, 1)
                                .background(Color.accentColor.opacity(0.12), in: Capsule())
                        }
                    }

                    Text(relativeLocation(for: entry))
                        .font(.system(size: 10.5, design: .monospaced))
                        .foregroundStyle(Color.primary.opacity(0.68))
                        .lineLimit(1)
                        .truncationMode(.middle)

                    HStack(spacing: 7) {
                        Text(entry.kindLabel)
                        if !entry.isDirectory {
                            Text(ByteCountFormatter.string(
                                fromByteCount: Int64(clamping: entry.size),
                                countStyle: .file
                            ))
                        }
                        if let modified = entry.modifiedUnixMs {
                            Text(Date(timeIntervalSince1970: TimeInterval(modified) / 1_000)
                                .formatted(date: .numeric, time: .shortened))
                        }
                    }
                    .font(.system(size: 9.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                }

                Spacer(minLength: 4)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
            .background {
                if selectedPath == entry.path {
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .kiteGlass(.selection, cornerRadius: 9)
                }
            }
        }
        .buttonStyle(.plain)
        .simultaneousGesture(
            TapGesture(count: 2).onEnded {
                if entry.isDirectory {
                    model.loadRoot(entry.path)
                } else {
                    KitePlatform.openPreviewEntry(entry.path)
                }
            }
        )
        .contextMenu {
            KiteContextMenuView(
                model: model,
                target: .entries(entry, columnIndex: nil, surface: .searchGlobal)
            )
        }
        .help(entry.path)
        .accessibilityLabel("\(entry.name)，\(entry.isDirectory ? "文件夹" : entry.kindLabel)")
    }

    private func relativeLocation(for entry: BrowserEntry) -> String {
        URL(fileURLWithPath: entry.path)
            .deletingLastPathComponent()
            .standardizedFileURL
            .path
    }
}
