import AppKit
import SwiftUI

enum KiteFolderAccessProbe {
    static func hasFullDiskAccess() -> Bool {
        let candidates = [
            "/Library/Application Support/com.apple.TCC/TCC.db",
            "/Library/Preferences/com.apple.TimeMachine.plist",
            NSHomeDirectory() + "/Library/Safari/Bookmarks.plist",
        ]
        return candidates.contains { path in
            FileManager.default.fileExists(atPath: path)
                && FileManager.default.isReadableFile(atPath: path)
        }
    }
}

@MainActor
final class KitePermissionsOnboardingWindowController: NSWindowController, NSWindowDelegate {
    static let completionDefaultsKey = "kite.macos.folder-access-onboarding.completed.v1"

    private static var sharedController: KitePermissionsOnboardingWindowController?

    private init() {
        let rootView = KitePermissionsOnboardingView {
            KitePermissionsOnboardingWindowController.finish()
        }
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 760, height: 660),
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "Kite 文件访问权限"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.isMovableByWindowBackground = true
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 700, height: 600)
        window.contentViewController = NSHostingController(rootView: rootView)
        super.init(window: window)
        window.delegate = self
        window.center()
    }

    required init?(coder: NSCoder) {
        fatalError("KitePermissionsOnboardingWindowController is created in code")
    }

    static func presentIfNeeded() {
        let environment = ProcessInfo.processInfo.environment
        guard environment["KITE_MINDMAP_ACCEPTANCE"] == nil,
              environment["KITE_SKIP_PERMISSIONS_ONBOARDING"] != "1",
              !UserDefaults.standard.bool(forKey: completionDefaultsKey) else {
            return
        }
        show(force: false)
    }

    static func show(force: Bool) {
        if let sharedController {
            sharedController.showWindow(nil)
            sharedController.window?.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        guard force || !UserDefaults.standard.bool(forKey: completionDefaultsKey) else {
            return
        }
        let controller = KitePermissionsOnboardingWindowController()
        sharedController = controller
        controller.showWindow(nil)
        controller.window?.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    static func finish() {
        UserDefaults.standard.set(true, forKey: completionDefaultsKey)
        sharedController?.close()
        sharedController = nil
    }

    func windowWillClose(_ notification: Notification) {
        UserDefaults.standard.set(true, forKey: Self.completionDefaultsKey)
        if Self.sharedController === self {
            Self.sharedController = nil
        }
    }
}

private struct KitePermissionsOnboardingView: View {
    let onFinish: () -> Void

    @State private var status: AccessStatus = .waiting
    @State private var openedSystemSettings = false

    private enum AccessStatus {
        case waiting
        case granted
    }

    var body: some View {
        ZStack {
            KiteGlassBackdrop()

            VStack(spacing: 0) {
                ScrollView {
                    VStack(spacing: 22) {
                        illustration

                        VStack(spacing: 8) {
                            Text("一次授权，访问所有文件夹")
                                .font(.system(size: 24, weight: .semibold))
                            Text("macOS 默认会对文稿、桌面、外部磁盘等位置逐项询问。启用“完全磁盘访问权限”后，Kite 可以稳定浏览整个文件系统，减少重复弹窗。")
                                .font(.system(size: 12.5))
                                .foregroundStyle(.secondary)
                                .multilineTextAlignment(.center)
                                .lineSpacing(2)
                                .frame(maxWidth: 560)
                        }

                        steps

                        permissionStatus

                        HStack(spacing: 10) {
                            Button("在 Finder 中显示 Kite") {
                                NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
                            }
                            .buttonStyle(.bordered)

                            Button("稍后设置") {
                                onFinish()
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.horizontal, 30)
                    .padding(.top, 42)
                    .padding(.bottom, 24)
                }

                Divider()

                HStack(spacing: 10) {
                    Button("重新检测") {
                        refreshStatus()
                    }
                    .buttonStyle(.bordered)

                    Spacer(minLength: 12)

                    Button("重新启动 Kite") {
                        restartApplication()
                    }
                    .buttonStyle(.bordered)

                    Button(status == .granted ? "完成" : "打开系统设置") {
                        if status == .granted {
                            onFinish()
                        } else {
                            openFullDiskAccessSettings()
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
                    .keyboardShortcut(.defaultAction)
                }
                .padding(.horizontal, 24)
                .padding(.vertical, 14)
                .background(.ultraThinMaterial)
            }
        }
        .frame(minWidth: 700, minHeight: 600)
        .onAppear(perform: refreshStatus)
    }

    private var illustration: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .fill(.thinMaterial)
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)

            HStack(spacing: 18) {
                VStack(spacing: 7) {
                    Image(nsImage: NSApp.applicationIconImage)
                        .resizable()
                        .interpolation(.high)
                        .frame(width: 54, height: 54)
                    Text("Kite")
                        .font(.system(size: 11, weight: .semibold))
                }
                .frame(width: 82)

                Image(systemName: "arrow.right")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(.tertiary)

                systemSettingsMock

                Image(systemName: "arrow.right")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(.tertiary)

                VStack(spacing: 8) {
                    ZStack {
                        Circle()
                            .fill(Color.green.opacity(0.16))
                            .frame(width: 56, height: 56)
                        Image(systemName: "checkmark.shield.fill")
                            .font(.system(size: 26, weight: .semibold))
                            .foregroundStyle(.green)
                    }
                    Text("允许访问")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                }
                .frame(width: 82)
            }
            .padding(.horizontal, 20)
        }
        .frame(maxWidth: .infinity)
        .frame(height: 190)
    }

    private var systemSettingsMock: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Circle().fill(Color.red).frame(width: 7, height: 7)
                Circle().fill(Color.yellow).frame(width: 7, height: 7)
                Circle().fill(Color.green).frame(width: 7, height: 7)
                Spacer()
                Text("系统设置")
                    .font(.system(size: 8, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
            }
            .padding(.horizontal, 10)
            .frame(height: 24)

            Divider()

            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: 7) {
                    Label("通用", systemImage: "gearshape")
                    Label("隐私与安全性", systemImage: "hand.raised.fill")
                        .foregroundStyle(Color.accentColor)
                    Label("桌面与程序坞", systemImage: "desktopcomputer")
                }
                .font(.system(size: 8))
                .padding(8)
                .frame(width: 104, alignment: .leading)
                .background(Color.primary.opacity(0.035))

                Divider()

                VStack(alignment: .leading, spacing: 10) {
                    Text("完全磁盘访问权限")
                        .font(.system(size: 9, weight: .semibold))
                    HStack(spacing: 7) {
                        Image(nsImage: NSApp.applicationIconImage)
                            .resizable()
                            .frame(width: 20, height: 20)
                        Text("Kite")
                            .font(.system(size: 9, weight: .medium))
                        Spacer()
                        Capsule()
                            .fill(Color.accentColor)
                            .frame(width: 27, height: 16)
                            .overlay(alignment: .trailing) {
                                Circle()
                                    .fill(.white)
                                    .frame(width: 12, height: 12)
                                    .padding(2)
                            }
                    }
                    Text("允许 App 访问所有受保护的文件。")
                        .font(.system(size: 7.5))
                        .foregroundStyle(.tertiary)
                }
                .padding(10)
            }
        }
        .frame(width: 330, height: 138)
        .background(
            Color(nsColor: .windowBackgroundColor).opacity(0.90),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.8)
        }
        .shadow(color: .black.opacity(0.08), radius: 12, y: 4)
    }

    private var steps: some View {
        HStack(spacing: 10) {
            permissionStep(
                number: "1",
                title: "打开系统设置",
                detail: "点击下方按钮直接进入隐私页面。",
                systemImage: "gearshape.fill"
            )
            permissionStep(
                number: "2",
                title: "打开 Kite 开关",
                detail: "在“完全磁盘访问权限”中启用 Kite。",
                systemImage: "switch.2"
            )
            permissionStep(
                number: "3",
                title: "重新启动",
                detail: "让新的文件访问权限立即生效。",
                systemImage: "arrow.clockwise"
            )
        }
    }

    private func permissionStep(
        number: String,
        title: String,
        detail: String,
        systemImage: String
    ) -> some View {
        HStack(alignment: .top, spacing: 9) {
            ZStack {
                Circle()
                    .fill(Color.accentColor.opacity(0.12))
                    .frame(width: 25, height: 25)
                Text(number)
                    .font(.system(size: 10, weight: .bold, design: .rounded))
                    .foregroundStyle(Color.accentColor)
            }

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Image(systemName: systemImage)
                        .font(.system(size: 9.5, weight: .semibold))
                    Text(title)
                        .font(.system(size: 11, weight: .semibold))
                }
                Text(detail)
                    .font(.system(size: 9.5))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(11)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.028), in: RoundedRectangle(cornerRadius: 12))
        .overlay {
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(Color.primary.opacity(0.06), lineWidth: 0.7)
        }
    }

    private var permissionStatus: some View {
        HStack(spacing: 10) {
            Image(systemName: status == .granted ? "checkmark.circle.fill" : "lock.shield")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(status == .granted ? Color.green : Color.orange)

            VStack(alignment: .leading, spacing: 2) {
                Text(status == .granted ? "已检测到完全磁盘访问权限" : "等待在系统设置中授权")
                    .font(.system(size: 11.5, weight: .semibold))
                Text(status == .granted
                    ? "建议重新启动 Kite，确保所有目录访问立即使用新权限。"
                    : "授权后返回此窗口，点击“重新检测”。")
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }

            Spacer(minLength: 12)

            if openedSystemSettings && status != .granted {
                Text("系统设置已打开")
                    .font(.system(size: 9.5, weight: .medium))
                    .foregroundStyle(.tertiary)
            }
        }
        .padding(.horizontal, 13)
        .frame(minHeight: 50)
        .background(
            (status == .granted ? Color.green : Color.orange).opacity(0.07),
            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
        )
    }

    private func openFullDiskAccessSettings() {
        openedSystemSettings = true
        let urls = [
            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
            "x-apple.systempreferences:com.apple.preference.security",
        ]
        for value in urls {
            if let url = URL(string: value), NSWorkspace.shared.open(url) {
                return
            }
        }
    }

    private func refreshStatus() {
        status = KiteFolderAccessProbe.hasFullDiskAccess() ? .granted : .waiting
    }

    private func restartApplication() {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        NSWorkspace.shared.openApplication(
            at: Bundle.main.bundleURL,
            configuration: configuration
        ) { _, error in
            guard error == nil else { return }
            DispatchQueue.main.async {
                NSApp.terminate(nil)
            }
        }
    }
}
