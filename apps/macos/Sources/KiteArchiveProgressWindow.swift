import AppKit
import SwiftUI

enum KiteArchiveOperation: Sendable {
    case compress(format: String)
    case extract(directory: String?)

    var name: String {
        switch self {
        case .compress: "压缩"
        case .extract: "解压"
        }
    }

    func formatName(source: String) -> String {
        switch self {
        case .compress(let format): format.uppercased()
        case .extract: KitePlatform.archiveFormat(source)?.uppercased() ?? "归档"
        }
    }

    func initialDestination(source: String) -> String {
        if case .extract(let directory?) = self { return directory }
        return URL(fileURLWithPath: source).deletingLastPathComponent().path
    }

    fileprivate func start(
        capability: KiteCapabilityClient,
        source: String,
        idempotencyKey: String
    ) throws -> KiteOperationSnapshot {
        switch self {
        case .compress(let format):
            return try capability.archiveCreate(
                source: source,
                format: format,
                idempotencyKey: idempotencyKey
            )
        case .extract(let directory):
            return try capability.archiveExtract(
                source: source,
                destinationDirectory: directory,
                idempotencyKey: idempotencyKey
            )
        }
    }
}

@MainActor
final class KiteArchiveProgressState: ObservableObject {
    enum Outcome {
        case success(destination: String)
        case cancelled
        case failure(message: String)
    }

    let capability: KiteCapabilityClient
    let operation: KiteArchiveOperation
    let source: String
    private let startTime = ProcessInfo.processInfo.systemUptime
    private var endTime: TimeInterval?
    private var task: Task<Void, Never>?
    private var cancellationSent = false

    @Published private(set) var snapshot: KiteOperationSnapshot?
    @Published private(set) var outcome: Outcome?
    @Published private(set) var cancelRequested = false

    init(
        capability: KiteCapabilityClient,
        operation: KiteArchiveOperation,
        source: String
    ) {
        self.capability = capability
        self.operation = operation
        self.source = source
    }

    var elapsed: Int {
        Int((endTime ?? ProcessInfo.processInfo.systemUptime) - startTime)
    }

    var canCancel: Bool {
        outcome == nil && snapshot?.isTerminal != true
    }

    func start() {
        guard task == nil else { return }
        task = Task { [weak self] in
            guard let self else { return }
            do {
                let operation = self.operation
                let capability = self.capability
                let source = self.source
                let key = "archive-ui-" + UUID().uuidString
                var current = try await Task.detached(priority: .userInitiated) {
                    try operation.start(
                        capability: capability,
                        source: source,
                        idempotencyKey: key
                    )
                }.value
                self.apply(current)

                while !current.isTerminal {
                    if self.cancelRequested && !self.cancellationSent {
                        self.cancellationSent = true
                        current = try await Task.detached(priority: .userInitiated) {
                            try capability.archiveCancel(operationID: current.operationID)
                        }.value
                        self.apply(current)
                        if current.isTerminal { break }
                    }
                    try? await Task.sleep(for: .milliseconds(150))
                    guard !Task.isCancelled else { return }
                    let after = current.nextEventSeq
                    let operationID = current.operationID
                    current = try await Task.detached(priority: .userInitiated) {
                        try capability.archiveStatus(
                            operationID: operationID,
                            afterEventSeq: after,
                            waitMs: 1_000
                        )
                    }.value
                    self.apply(current)
                }
                self.finish(current)
            } catch {
                self.finish(error: error.localizedDescription)
            }
            self.task = nil
        }
    }

    func requestCancel() {
        guard canCancel else { return }
        cancelRequested = true
    }

    private func apply(_ snapshot: KiteOperationSnapshot) {
        self.snapshot = snapshot
    }

    private func finish(_ snapshot: KiteOperationSnapshot) {
        endTime = ProcessInfo.processInfo.systemUptime
        if snapshot.state == "cancelled" {
            outcome = .cancelled
        } else if snapshot.state == "succeeded",
           let destination = snapshot.destinationPath {
            outcome = .success(destination: destination)
        } else if let error = snapshot.error {
            outcome = .failure(message: error.recovery.map { "\(error.message)\n\($0)" } ?? error.message)
        } else {
            outcome = .failure(message: snapshot.state == "cancelled" ? "操作已取消" : "归档操作未完成")
        }
    }

    private func finish(error: String) {
        endTime = ProcessInfo.processInfo.systemUptime
        outcome = .failure(message: error)
    }
}

@MainActor
final class KiteArchiveProgressWindowController: NSWindowController, NSWindowDelegate {
    private static var openWindows: [UUID: KiteArchiveProgressWindowController] = [:]
    private let id = UUID()

    private init(state: KiteArchiveProgressState) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 560, height: 300),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Kite \(state.operation.name)进度"
        window.contentMinSize = NSSize(width: 480, height: 300)
        window.isReleasedWhenClosed = false
        super.init(window: window)
        window.delegate = self
        window.contentViewController = NSHostingController(
            rootView: KiteArchiveProgressView(state: state, close: { [weak self] in self?.close() })
        )
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    static func show(
        capability: KiteCapabilityClient,
        operation: KiteArchiveOperation,
        source: String
    ) -> KiteArchiveProgressState {
        let state = KiteArchiveProgressState(
            capability: capability,
            operation: operation,
            source: source
        )
        let controller = KiteArchiveProgressWindowController(state: state)
        openWindows[controller.id] = controller
        controller.window?.center()
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
        state.start()
        return state
    }

    func windowWillClose(_ notification: Notification) {
        Self.openWindows.removeValue(forKey: id)
    }
}

private struct KiteArchiveProgressView: View {
    @ObservedObject var state: KiteArchiveProgressState
    let close: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text(status).font(.headline)
                Spacer()
                Text(state.operation.formatName(source: state.source)).foregroundStyle(.secondary)
            }
            progressIndicator
            HStack {
                Text(amount).lineLimit(1)
                Spacer()
                Text("用时 \(String(format: "%02d:%02d", state.elapsed / 60, state.elapsed % 60))")
                    .fixedSize()
            }
            .font(.callout.monospacedDigit())
            .foregroundStyle(.secondary)

            Divider()

            pathRow("源项目", state.source)
            pathRow("目标", destination)

            if case .failure(let message) = state.outcome {
                ScrollView {
                    Text(message)
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(minHeight: 32, maxHeight: 80)
            }

            Spacer(minLength: 0)
            HStack {
                if state.canCancel {
                    Button("取消") { state.requestCancel() }
                        .disabled(state.cancelRequested)
                }
                Spacer()
                Button(state.outcome == nil ? "隐藏" : "关闭", action: close)
            }
        }
        .padding(20)
        .frame(minWidth: 480, minHeight: 280)
    }

    @ViewBuilder
    private var progressIndicator: some View {
        if let fraction = state.snapshot?.progress.fraction {
            ProgressView(value: fraction)
        } else if state.outcome != nil {
            ProgressView(value: 0)
        } else {
            ProgressView()
        }
    }

    private func pathRow(_ label: String, _ path: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(label).foregroundStyle(.secondary).frame(width: 50, alignment: .leading)
            Text(path)
                .lineLimit(1)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .help(path)
        }
        .font(.callout)
    }

    private var status: String {
        switch state.outcome {
        case .success: return "\(state.operation.name)完成"
        case .cancelled: return "\(state.operation.name)已取消"
        case .failure: return "\(state.operation.name)失败"
        case nil: break
        }
        if state.cancelRequested && state.snapshot?.state != "cancelled" {
            return "正在取消…"
        }
        switch state.snapshot?.phase {
        case "preparing", "queued": return "正在准备…"
        case "validating", "scanning": return "正在检查压缩包…"
        case "working": return "正在\(state.operation.name)…"
        case "finalizing", "committing", "cleanup": return "正在保存结果…"
        default: return "正在\(state.operation.name)…"
        }
    }

    private var amount: String {
        guard let progress = state.snapshot?.progress else { return "" }
        let processed = ByteCountFormatter.string(
            fromByteCount: Int64(clamping: progress.completed),
            countStyle: .file
        )
        guard let total = progress.total else { return "已处理 \(processed)" }
        let totalText = ByteCountFormatter.string(fromByteCount: Int64(clamping: total), countStyle: .file)
        let percent = progress.fraction.map { "\(Int(($0 * 100).rounded()))% · " } ?? ""
        return "\(percent)\(processed) / \(totalText)"
    }

    private var destination: String {
        if case .success(let destination) = state.outcome { return destination }
        if let destination = state.snapshot?.destinationPath { return destination }
        return state.operation.initialDestination(source: state.source)
    }
}
