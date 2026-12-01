import AppKit
import SwiftUI

enum KiteFileOperationRequest: Sendable {
    case copy(paths: [String], destination: String)
    case move(paths: [String], destination: String)
    case recycle(paths: [String])

    var name: String {
        switch self {
        case .copy: "复制"
        case .move: "移动"
        case .recycle: "移到回收站"
        }
    }

    var paths: [String] {
        switch self {
        case .copy(let paths, _), .move(let paths, _), .recycle(let paths): paths
        }
    }

    var destination: String? {
        switch self {
        case .copy(_, let destination), .move(_, let destination): destination
        case .recycle: nil
        }
    }

    func run(core: KiteCore, monitor: FileOperationProgressMonitor) -> FileOperationResultDto {
        switch self {
        case .copy(let paths, let destination):
            return core.copyPathsWithProgress(
                sources: paths,
                destinationDirectory: destination,
                monitor: monitor
            )
        case .move(let paths, let destination):
            return core.movePathsWithProgress(
                sources: paths,
                destinationDirectory: destination,
                monitor: monitor
            )
        case .recycle(let paths):
            return core.recyclePathsWithProgress(sources: paths, monitor: monitor)
        }
    }
}

@MainActor
final class KiteFileOperationProgressState: ObservableObject {
    enum Outcome {
        case success(FileOperationResultDto)
        case failure(message: String)
    }

    let monitor = FileOperationProgressMonitor()
    let request: KiteFileOperationRequest
    private let startTime = ProcessInfo.processInfo.systemUptime
    @Published private(set) var outcome: Outcome?
    private var endTime: TimeInterval?

    init(request: KiteFileOperationRequest) {
        self.request = request
    }

    var elapsed: Int {
        Int((endTime ?? ProcessInfo.processInfo.systemUptime) - startTime)
    }

    func finish(_ outcome: Outcome) {
        endTime = ProcessInfo.processInfo.systemUptime
        self.outcome = outcome
    }
}

@MainActor
final class KiteFileOperationWindowController: NSWindowController, NSWindowDelegate {
    private static var openWindows: [UUID: KiteFileOperationWindowController] = [:]
    private let id = UUID()

    private init(state: KiteFileOperationProgressState) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 600, height: 320),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Kite \(state.request.name)进度"
        window.contentMinSize = NSSize(width: 520, height: 300)
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        window.contentViewController = NSHostingController(
            rootView: KiteFileOperationProgressView(
                state: state,
                close: { [weak self] in self?.close() }
            )
        )
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func show(request: KiteFileOperationRequest) -> KiteFileOperationProgressState {
        let state = KiteFileOperationProgressState(request: request)
        let controller = KiteFileOperationWindowController(state: state)
        openWindows[controller.id] = controller
        controller.window?.center()
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
        return state
    }

    func windowWillClose(_ notification: Notification) {
        Self.openWindows.removeValue(forKey: id)
    }
}

private struct KiteFileOperationProgressView: View {
    @ObservedObject var state: KiteFileOperationProgressState
    let close: () -> Void

    var body: some View {
        if state.outcome == nil {
            TimelineView(.periodic(from: .now, by: 0.15)) { _ in
                content(state.monitor.snapshot())
            }
        } else {
            content(state.monitor.snapshot())
        }
    }

    private func content(_ progress: FileOperationProgressDto) -> some View {
        let percent = percentage(progress)
        let running = state.outcome == nil
        return VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text(status(progress)).font(.headline)
                Spacer()
                Text(state.request.name)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(.quaternary, in: Capsule())
                    .font(.callout)
            }
            progressIndicator(percent, running: running)
            HStack {
                Text(amount(progress, percent: percent)).lineLimit(1)
                Spacer()
                Text("用时 \(String(format: "%02d:%02d", state.elapsed / 60, state.elapsed % 60))")
                    .fixedSize()
            }
            .font(.callout.monospacedDigit())
            .foregroundStyle(.secondary)

            Divider()

            pathRow(sourceLabel, currentSource(progress))
            pathRow("目标", state.request.destination ?? "系统回收站")

            if let message = outcomeMessage(progress) {
                ScrollView {
                    Text(message)
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(minHeight: 32, maxHeight: 96)
            }

            Spacer(minLength: 0)
            HStack {
                Spacer()
                if running {
                    Button("取消") {
                        state.monitor.cancel()
                    }
                }
                Button(running ? "隐藏" : "关闭", action: close)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(minWidth: 520, minHeight: 300)
    }

    @ViewBuilder
    private func progressIndicator(_ percent: Int?, running: Bool) -> some View {
        Group {
            if let percent {
                ProgressView(value: Double(percent), total: 100)
            } else if running || failureMessage != nil {
                ProgressView()
            } else {
                ProgressView(value: 0)
            }
        }
        .progressViewStyle(.linear)
        .accessibilityLabel(Text("\(state.request.name)进度"))
    }

    private var sourceLabel: String {
        state.request.paths.count > 1
            ? "源项目（共 \(state.request.paths.count) 项）"
            : "源项目"
    }

    private var failureMessage: String? {
        guard case .success(let result) = state.outcome else { return nil }
        let failed = result.items.filter { $0.status == .failed }
        guard !failed.isEmpty else { return nil }
        return failed.first?.error ?? "文件操作失败"
    }

    private func outcomeMessage(_ progress: FileOperationProgressDto) -> String? {
        switch state.outcome {
        case .failure(let message):
            return message
        case .success(let result):
            if result.cancelled {
                return "操作已取消。未完成的剪贴板项目会保留。"
            }
            let failed = result.items.filter { $0.status == .failed }
            guard !failed.isEmpty else { return nil }
            let first = failed.first?.error ?? "文件操作失败"
            return "\(failed.count) 项失败。首个错误：\(first)"
        case nil:
            return nil
        }
    }

    private func status(_ progress: FileOperationProgressDto) -> String {
        switch state.outcome {
        case .success(let result):
            if result.cancelled {
                return "\(state.request.name)已取消"
            }
            if result.items.allSatisfy({ $0.status == .completed }) {
                return "\(state.request.name)完成"
            }
            return "\(state.request.name)未完成"
        case .failure:
            return "\(state.request.name)失败"
        case nil:
            break
        }
        switch progress.phase {
        case .scanning: return "正在统计项目与大小…"
        case .transferring: return "正在\(state.request.name)…"
        case .deletingSource: return "正在完成移动并删除源项目…"
        case .recycling: return "正在移到回收站…"
        case .finishing: return "正在完成…"
        }
    }

    private func currentSource(_ progress: FileOperationProgressDto) -> String {
        progress.currentSource ?? state.request.paths.first ?? "正在确定…"
    }

    private func percentage(_ progress: FileOperationProgressDto) -> Int? {
        if case .success(let result) = state.outcome,
           result.items.allSatisfy({ $0.status == .completed }) {
            return 100
        }
        guard !progress.indeterminate else { return nil }
        if let total = progress.totalBytes, total > 0 {
            return Int(min(99, Double(progress.completedBytes) / Double(total) * 100))
        }
        if let total = progress.totalItems, total > 0 {
            return Int(min(99, Double(progress.completedItems) / Double(total) * 100))
        }
        return nil
    }

    private func amount(_ progress: FileOperationProgressDto, percent: Int?) -> String {
        let percentageText = percent.map { "\($0)%" }
        let itemsText: String? = if let total = progress.totalItems {
            "\(progress.completedItems) / \(total) 项"
        } else if progress.completedItems > 0 {
            "已处理 \(progress.completedItems) 项"
        } else {
            nil
        }
        let bytesText: String? = if let total = progress.totalBytes, total > 0 {
            "\(byteText(progress.completedBytes)) / \(byteText(total))"
        } else if progress.completedBytes > 0 {
            "已处理 \(byteText(progress.completedBytes))"
        } else {
            nil
        }
        let details = [itemsText, bytesText].compactMap { $0 }.joined(separator: " · ")
        if details.isEmpty {
            return percentageText ?? "正在获取进度…"
        }
        return percentageText.map { "\($0) · \(details)" } ?? details
    }

    private func byteText(_ value: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .file)
    }

    private func pathRow(_ label: String, _ path: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(label).foregroundStyle(.secondary).frame(width: 88, alignment: .leading)
            Text(path)
                .lineLimit(1)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .help(path)
        }
        .font(.callout)
    }
}