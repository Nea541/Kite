import AppKit
import Combine
import SwiftUI

enum KiteCaptureSelectionHandle {
    case topLeft, top, topRight, right, bottomRight, bottom, bottomLeft, left, move, new
}

struct KiteCaptureSelectionResult {
    let displaySource: KiteCaptureSource
    let snapshot: KiteCaptureSnapshot
    let localRect: CGRect
    let windowSource: KiteCaptureSource?
}

@MainActor
final class KiteCaptureOverlaySession: ObservableObject {
    let snapshots: [UInt32: KiteCaptureSnapshot]
    let displaySources: [KiteCaptureSource]
    let windowSources: [KiteCaptureSource]

    @Published var activeDisplayID: UInt32
    @Published var selection: CGRect?
    @Published var cursorLocation: CGPoint?
    @Published var hoverWindow: KiteCaptureSource?
    @Published var sampledColor: NSColor?

    private var gestureStart: CGPoint?
    private var gestureSelection: CGRect?
    private var gestureHandle: KiteCaptureSelectionHandle = .new
    private var isGestureActive = false

    init(displaySources: [KiteCaptureSource], windowSources: [KiteCaptureSource], snapshots: [KiteCaptureSnapshot]) {
        var lookup: [UInt32: KiteCaptureSnapshot] = [:]
        for snapshot in snapshots {
            if let id = snapshot.source.displayID {
                lookup[id] = snapshot
            }
        }
        self.snapshots = lookup
        self.displaySources = displaySources.sorted { lhs, rhs in
            if lhs.displayBounds.x != rhs.displayBounds.x {
                return lhs.displayBounds.x < rhs.displayBounds.x
            }
            return lhs.displayBounds.y < rhs.displayBounds.y
        }
        self.windowSources = windowSources
        self.activeDisplayID = self.displaySources.first?.displayID ?? 0
    }

    var activeSnapshot: KiteCaptureSnapshot? {
        snapshots[activeDisplayID]
    }

    var activeDisplaySource: KiteCaptureSource? {
        displaySources.first { $0.displayID == activeDisplayID }
    }

    var activeDisplaySize: CGSize {
        activeSnapshot.map { CGSize(width: $0.source.displayBounds.width, height: $0.source.displayBounds.height) } ?? .zero
    }

    func activate(displayID: UInt32) {
        guard displayID != activeDisplayID else { return }
        activeDisplayID = displayID
        selection = nil
        hoverWindow = nil
        cursorLocation = nil
        sampledColor = nil
    }

    func setSelection(_ rect: CGRect?) {
        guard let rect else {
            selection = nil
            return
        }
        selection = clamp(rect.standardized)
    }

    func selectFullDisplay() {
        selection = CGRect(origin: .zero, size: activeDisplaySize)
    }

    func updateHover(localPoint: CGPoint, displayID: UInt32) {
        guard displayID == activeDisplayID else { return }
        cursorLocation = localPoint
        sampledColor = activeSnapshot?.color(at: localPoint)
        hoverWindow = window(at: localPoint)
    }

    func beginGesture(at point: CGPoint) {
        gestureStart = point
        isGestureActive = true
        if let hoverWindow,
           let rect = localRect(for: hoverWindow),
           rect.contains(point),
           selection == nil {
            selection = clamp(rect)
            gestureSelection = selection
            gestureHandle = .move
            return
        }
        gestureSelection = selection
        gestureHandle = hitHandle(point)
        if gestureHandle == .new {
            selection = CGRect(x: point.x, y: point.y, width: 0, height: 0)
        }
    }

    func updateGesture(at point: CGPoint) {
        guard isGestureActive, let start = gestureStart else { return }
        switch gestureHandle {
        case .new:
            selection = clamp(rect(from: start, to: point))
        case .move:
            guard let original = gestureSelection else { return }
            let dx = point.x - start.x
            let dy = point.y - start.y
            selection = clamp(original.offsetBy(dx: dx, dy: dy))
        default:
            guard let original = gestureSelection else { return }
            selection = clamp(resized(original, handle: gestureHandle, to: point))
        }
    }

    func endGesture() {
        if let selection {
            if selection.width < 3 || selection.height < 3 {
                self.selection = nil
            } else {
                self.selection = clamp(selection.standardized)
            }
        }
        gestureStart = nil
        gestureSelection = nil
        isGestureActive = false
    }

    func nudgeSelection(dx: CGFloat, dy: CGFloat) {
        guard let selection else { return }
        self.selection = clamp(selection.offsetBy(dx: dx, dy: dy))
    }

    func completeSelection() -> KiteCaptureSelectionResult? {
        guard let displaySource = activeDisplaySource, let snapshot = activeSnapshot else {
            return nil
        }
        let rect = selection ?? hoverWindow.flatMap(localRect(for:))
            ?? CGRect(origin: .zero, size: activeDisplaySize)
        guard rect.width >= 1, rect.height >= 1 else { return nil }
        let clamped = rect.standardized.intersection(CGRect(origin: .zero, size: activeDisplaySize))
        let matchingWindow = windowSources.first { source in
            guard let windowRect = localRect(for: source) else { return false }
            return abs(windowRect.minX - clamped.minX) <= 1
                && abs(windowRect.minY - clamped.minY) <= 1
                && abs(windowRect.width - clamped.width) <= 1
                && abs(windowRect.height - clamped.height) <= 1
        }
        return KiteCaptureSelectionResult(
            displaySource: displaySource,
            snapshot: snapshot,
            localRect: clamped,
            windowSource: matchingWindow
        )
    }

    func localRect(for source: KiteCaptureSource) -> CGRect? {
        guard let display = activeDisplaySource else { return nil }
        return CGRect(
            x: source.displayBounds.x - display.displayBounds.x,
            y: source.displayBounds.y - display.displayBounds.y,
            width: source.displayBounds.width,
            height: source.displayBounds.height
        )
    }

    private func window(at point: CGPoint) -> KiteCaptureSource? {
        guard let display = activeDisplaySource else { return nil }
        let global = CGPoint(
            x: display.displayBounds.x + point.x,
            y: display.displayBounds.y + point.y
        )
        return windowSources
            .filter { $0.isWindow && $0.displayBounds.cgRect.contains(global) }
            .sorted {
                let lhs = $0.displayBounds.width * $0.displayBounds.height
                let rhs = $1.displayBounds.width * $1.displayBounds.height
                return lhs < rhs
            }
            .first
    }

    private func hitHandle(_ point: CGPoint) -> KiteCaptureSelectionHandle {
        guard let selection else { return .new }
        let tolerance: CGFloat = 10
        let points: [(KiteCaptureSelectionHandle, CGPoint)] = [
            (.topLeft, CGPoint(x: selection.minX, y: selection.minY)),
            (.top, CGPoint(x: selection.midX, y: selection.minY)),
            (.topRight, CGPoint(x: selection.maxX, y: selection.minY)),
            (.right, CGPoint(x: selection.maxX, y: selection.midY)),
            (.bottomRight, CGPoint(x: selection.maxX, y: selection.maxY)),
            (.bottom, CGPoint(x: selection.midX, y: selection.maxY)),
            (.bottomLeft, CGPoint(x: selection.minX, y: selection.maxY)),
            (.left, CGPoint(x: selection.minX, y: selection.midY))
        ]
        if let match = points.first(where: { hypot($0.1.x - point.x, $0.1.y - point.y) <= tolerance }) {
            return match.0
        }
        return selection.contains(point) ? .move : .new
    }

    private func resized(_ rect: CGRect, handle: KiteCaptureSelectionHandle, to point: CGPoint) -> CGRect {
        var minX = rect.minX
        var maxX = rect.maxX
        var minY = rect.minY
        var maxY = rect.maxY
        switch handle {
        case .topLeft:
            minX = point.x; minY = point.y
        case .top:
            minY = point.y
        case .topRight:
            maxX = point.x; minY = point.y
        case .right:
            maxX = point.x
        case .bottomRight:
            maxX = point.x; maxY = point.y
        case .bottom:
            maxY = point.y
        case .bottomLeft:
            minX = point.x; maxY = point.y
        case .left:
            minX = point.x
        case .move, .new:
            return rect
        }
        return CGRect(x: minX, y: minY, width: maxX - minX, height: maxY - minY).standardized
    }

    private func rect(from start: CGPoint, to end: CGPoint) -> CGRect {
        CGRect(
            x: min(start.x, end.x),
            y: min(start.y, end.y),
            width: abs(end.x - start.x),
            height: abs(end.y - start.y)
        )
    }

    private func clamp(_ rect: CGRect) -> CGRect {
        let intersection = rect.intersection(CGRect(origin: .zero, size: activeDisplaySize))
        return intersection.isNull ? .zero : intersection
    }
}

@MainActor
final class KiteCaptureOverlayController {
    private var windows: [UInt32: KiteCaptureOverlayWindow] = [:]
    private var session: KiteCaptureOverlaySession?
    private var eventMonitor: Any?
    private var displayCancellable: AnyCancellable?
    private var screenObserver: NSObjectProtocol?
    private var onCapture: ((KiteCaptureSelectionResult) -> Void)?
    private var onCancel: (() -> Void)?

    var isActive: Bool { !windows.isEmpty }

    func present(
        session: KiteCaptureOverlaySession,
        onCapture: @escaping (KiteCaptureSelectionResult) -> Void,
        onCancel: @escaping () -> Void
    ) {
        dismiss(notify: false)
        self.session = session
        self.onCapture = onCapture
        self.onCancel = onCancel

        for display in session.displaySources {
            guard let displayID = display.displayID,
                  let screen = screen(for: displayID) else {
                continue
            }
            let window = KiteCaptureOverlayWindow(
                contentRect: screen.frame,
                styleMask: [.borderless],
                backing: .buffered,
                defer: false
            )
            window.setFrame(screen.frame, display: true)
            window.level = .screenSaver
            window.collectionBehavior = [.canJoinAllSpaces, .stationary, .ignoresCycle, .fullScreenAuxiliary]
            window.isOpaque = false
            window.backgroundColor = .clear
            window.hasShadow = false
            window.isReleasedWhenClosed = false
            window.acceptsMouseMovedEvents = true
            window.contentView = NSHostingView(
                rootView: KiteCaptureOverlayView(
                    session: session,
                    displayID: displayID,
                    screen: screen,
                    onCancel: { [weak self] in self?.cancel() }
                )
            )
            window.onCancel = { [weak self] in self?.cancel() }
            window.onComplete = { [weak self] in self?.complete() }
            windows[displayID] = window
            window.orderFrontRegardless()
        }

        displayCancellable = session.$activeDisplayID
            .dropFirst()
            .sink { [weak self] displayID in
                self?.windows[displayID]?.makeKeyAndOrderFront(nil)
            }

        eventMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self else { return event }
            return self.handle(event) ? nil : event
        }
        screenObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                self?.cancel()
            }
        }

        NSApp.activate(ignoringOtherApps: true)
        windows[session.activeDisplayID]?.makeKeyAndOrderFront(nil)
    }

    func cancel() {
        dismiss(notify: true)
    }

    func complete() {
        guard let result = session?.completeSelection() else { return }
        let callback = onCapture
        dismiss(notify: false)
        callback?(result)
    }

    private func handle(_ event: NSEvent) -> Bool {
        switch event.keyCode {
        case 53:
            cancel()
            return true
        case 36, 76:
            complete()
            return true
        case 123, 124, 125, 126:
            let step: CGFloat = event.modifierFlags.contains(.shift) ? 10 : 1
            let dx: CGFloat = event.keyCode == 123 ? -step : (event.keyCode == 124 ? step : 0)
            let dy: CGFloat = event.keyCode == 125 ? step : (event.keyCode == 126 ? -step : 0)
            session?.nudgeSelection(dx: dx, dy: dy)
            return true
        default:
            return false
        }
    }

    private func dismiss(notify: Bool) {
        if let eventMonitor {
            NSEvent.removeMonitor(eventMonitor)
            self.eventMonitor = nil
        }
        displayCancellable?.cancel()
        displayCancellable = nil
        if let screenObserver {
            NotificationCenter.default.removeObserver(screenObserver)
            self.screenObserver = nil
        }
        for window in windows.values {
            window.orderOut(nil)
            window.close()
        }
        windows.removeAll()
        session = nil
        let callback = notify ? onCancel : nil
        onCapture = nil
        onCancel = nil
        callback?()
    }

    private func screen(for displayID: UInt32) -> NSScreen? {
        NSScreen.screens.first { screen in
            guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else {
                return false
            }
            return number.uint32Value == displayID
        }
    }
}

final class KiteCaptureOverlayWindow: NSWindow {
    var onCancel: (() -> Void)?
    var onComplete: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }

    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 53:
            onCancel?()
        case 36, 76:
            onComplete?()
        default:
            super.keyDown(with: event)
        }
    }
}

private struct KiteCaptureOverlayView: View {
    @ObservedObject var session: KiteCaptureOverlaySession
    let displayID: UInt32
    let screen: NSScreen
    let onCancel: () -> Void

    @State private var gestureActive = false

    private var snapshot: KiteCaptureSnapshot? { session.snapshots[displayID] }
    private var size: CGSize {
        CGSize(width: screen.frame.width, height: screen.frame.height)
    }

    var body: some View {
        ZStack {
            if let snapshot {
                Image(nsImage: snapshot.image)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: size.width, height: size.height)
                    .clipped()
                    .contentShape(Rectangle())
                    .gesture(dragGesture)
                    .onContinuousHover { phase in
                        switch phase {
                        case .active(let point):
                            session.activate(displayID: displayID)
                            session.updateHover(localPoint: point, displayID: displayID)
                        case .ended:
                            break
                        }
                    }
            } else {
                Color.black
            }

            dimmingLayer
            hoverHighlight
            selectionOverlay
            hud
            magnifier
            hint
        }
        .frame(width: size.width, height: size.height)
        .background(Color.black)
        .onExitCommand(perform: onCancel)
    }

    private var dragGesture: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                if !gestureActive {
                    gestureActive = true
                    session.activate(displayID: displayID)
                    session.beginGesture(at: value.startLocation)
                }
                session.updateGesture(at: value.location)
            }
            .onEnded { value in
                session.updateGesture(at: value.location)
                session.endGesture()
                gestureActive = false
            }
    }

    private var dimmingLayer: some View {
        Path { path in
            path.addRect(CGRect(origin: .zero, size: size))
            if let selection = session.selection {
                path.addRect(selection)
            }
        }
        .fill(Color.black.opacity(0.46), style: FillStyle(eoFill: true))
        .allowsHitTesting(false)
    }

    @ViewBuilder
    private var hoverHighlight: some View {
        if let hover = session.hoverWindow,
           session.selection == nil || gestureActive == false,
           let rect = session.localRect(for: hover) {
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .stroke(Color.accentColor.opacity(0.95), lineWidth: 2)
                .background(
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(Color.accentColor.opacity(0.10))
                )
                .frame(width: max(1, rect.width), height: max(1, rect.height))
                .position(x: rect.midX, y: rect.midY)
                .overlay(alignment: .topLeading) {
                    Text(hover.name)
                        .font(.system(size: 11, weight: .semibold))
                        .lineLimit(1)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 4)
                        .background(.regularMaterial, in: Capsule())
                        .position(x: rect.midX, y: max(14, rect.minY - 16))
                }
                .allowsHitTesting(false)
        }
    }

    @ViewBuilder
    private var selectionOverlay: some View {
        if let selection = session.selection {
            ZStack {
                Rectangle()
                    .stroke(Color.white, lineWidth: 1.5)
                    .frame(width: selection.width, height: selection.height)
                    .position(x: selection.midX, y: selection.midY)
                Rectangle()
                    .stroke(Color.black.opacity(0.7), lineWidth: 0.5)
                    .frame(width: max(0, selection.width - 2), height: max(0, selection.height - 2))
                    .position(x: selection.midX, y: selection.midY)

                ForEach(Array(handlePoints(selection).enumerated()), id: \.offset) { item in
                    Rectangle()
                        .fill(Color.white)
                        .frame(width: 7, height: 7)
                        .overlay(Rectangle().stroke(Color.black.opacity(0.55), lineWidth: 0.5))
                        .position(item.element)
                }
            }
            .allowsHitTesting(false)
        }
    }

    private var hud: some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "viewfinder")
                    .foregroundStyle(.white.opacity(0.92))
                Text(sizeText)
                    .font(.system(size: 12, weight: .semibold, design: .monospaced))
                    .foregroundStyle(.white)
                Text(coordinateText)
                    .font(.system(size: 11, weight: .medium, design: .monospaced))
                    .foregroundStyle(.white.opacity(0.72))

                Divider().frame(height: 16)

                Menu {
                    ForEach(displayMenuSources) { source in
                        Button(source.name) {
                            if let id = source.displayID {
                                session.activate(displayID: id)
                            }
                        }
                    }
                } label: {
                    Label(activeDisplayName, systemImage: "display")
                        .font(.system(size: 11, weight: .medium))
                }
                .menuStyle(.borderlessButton)
                .fixedSize()

                Button("全屏") {
                    session.selectFullDisplay()
                }
                .buttonStyle(.borderless)

                Spacer(minLength: 20)

                Text("ENTER 完成 · ESC 取消")
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(.white.opacity(0.62))
            }
            .padding(.horizontal, 14)
            .frame(height: 42)
            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(Color.white.opacity(0.12), lineWidth: 0.5)
            )
        }
        .frame(maxWidth: min(760, size.width - 40))
        .position(x: size.width / 2, y: 54)
        .allowsHitTesting(true)
    }

    @ViewBuilder
    private var magnifier: some View {
        if let cursor = session.cursorLocation, let snapshot = snapshot {
            VStack(spacing: 6) {
                ZStack {
                    Circle().fill(.regularMaterial)
                    Image(nsImage: snapshot.image)
                        .resizable()
                        .interpolation(.none)
                        .frame(width: size.width * 4, height: size.height * 4)
                        .offset(
                            x: -cursor.x * 4 + 56,
                            y: -cursor.y * 4 + 56
                        )
                        .frame(width: 112, height: 112)
                        .clipShape(Circle())
                    Circle().stroke(Color.white.opacity(0.8), lineWidth: 1.5)
                    Crosshair()
                        .stroke(Color.red.opacity(0.9), lineWidth: 1)
                }
                .frame(width: 112, height: 112)
                .shadow(color: .black.opacity(0.35), radius: 12, y: 5)

                HStack(spacing: 5) {
                    Circle()
                        .fill(sampledColor)
                        .frame(width: 10, height: 10)
                        .overlay(Circle().stroke(Color.white.opacity(0.8), lineWidth: 0.5))
                    Text(hexColor)
                        .font(.system(size: 10, weight: .medium, design: .monospaced))
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(.ultraThinMaterial, in: Capsule())
            }
            .position(
                x: min(max(76, cursor.x + 96), size.width - 76),
                y: min(max(76, cursor.y + 96), size.height - 76)
            )
            .allowsHitTesting(false)
        }
    }

    private var hint: some View {
        Text("拖动框选；单击窗口选择窗口；方向键微调")
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(.white.opacity(0.66))
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(.ultraThinMaterial, in: Capsule())
            .position(x: size.width / 2, y: size.height - 28)
            .allowsHitTesting(false)
    }

    private var sampledColor: Color {
        guard let color = session.sampledColor?.usingColorSpace(.sRGB) else { return .clear }
        return Color(red: color.redComponent, green: color.greenComponent, blue: color.blueComponent)
    }

    private var hexColor: String {
        guard let color = session.sampledColor?.usingColorSpace(.sRGB) else { return "#------" }
        return String(
            format: "#%02X%02X%02X",
            Int((color.redComponent * 255).rounded()),
            Int((color.greenComponent * 255).rounded()),
            Int((color.blueComponent * 255).rounded())
        )
    }

    private var sizeText: String {
        guard let selection = session.selection else { return "拖动选择区域" }
        let scale = snapshot?.source.scaleFactor ?? 1
        return "\(Int((selection.width * scale).rounded())) × \(Int((selection.height * scale).rounded())) px"
    }

    private var coordinateText: String {
        if let selection = session.selection {
            return "@ \(Int(selection.minX.rounded())), \(Int(selection.minY.rounded()))"
        }
        if let cursor = session.cursorLocation {
            return "@ \(Int(cursor.x.rounded())), \(Int(cursor.y.rounded()))"
        }
        return ""
    }

    private var displayMenuSources: [KiteCaptureSource] {
        session.displaySources
    }

    private var activeDisplayName: String {
        session.displaySources.first { $0.displayID == displayID }?.name ?? "显示器"
    }

    private func handlePoints(_ rect: CGRect) -> [CGPoint] {
        [
            CGPoint(x: rect.minX, y: rect.minY),
            CGPoint(x: rect.midX, y: rect.minY),
            CGPoint(x: rect.maxX, y: rect.minY),
            CGPoint(x: rect.maxX, y: rect.midY),
            CGPoint(x: rect.maxX, y: rect.maxY),
            CGPoint(x: rect.midX, y: rect.maxY),
            CGPoint(x: rect.minX, y: rect.maxY),
            CGPoint(x: rect.minX, y: rect.midY)
        ]
    }
}

private struct Crosshair: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.midX, y: rect.midY - 7))
        path.addLine(to: CGPoint(x: rect.midX, y: rect.midY + 7))
        path.move(to: CGPoint(x: rect.midX - 7, y: rect.midY))
        path.addLine(to: CGPoint(x: rect.midX + 7, y: rect.midY))
        return path
    }
}
