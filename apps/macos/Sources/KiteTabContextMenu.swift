import AppKit

struct KiteTabContextMenuState: Equatable {
    let title: String
    let path: String
    let canClose: Bool
    let canCloseOthers: Bool
}

enum KiteTabContextMenuCommand: String, CaseIterable {
    case activate
    case close
    case closeOthers
    case duplicate
    case copyPath
    case reveal
    case systemNative
}

struct KiteTabContextMenuItem: Equatable {
    let command: KiteTabContextMenuCommand
    let title: String
    let shortcut: String?
    let enabled: Bool
}

struct KiteTabContextMenuGroup: Equatable {
    let title: String?
    let items: [KiteTabContextMenuItem]
}

enum KiteTabContextMenuPlanner {
    static func groups(for state: KiteTabContextMenuState) -> [KiteTabContextMenuGroup] {
        [
            KiteTabContextMenuGroup(
                title: "标签页",
                items: [
                    KiteTabContextMenuItem(
                        command: .activate,
                        title: "切换到此标签页",
                        shortcut: nil,
                        enabled: true
                    ),
                    KiteTabContextMenuItem(
                        command: .close,
                        title: "关闭标签页",
                        shortcut: "⌘W",
                        enabled: state.canClose
                    ),
                    KiteTabContextMenuItem(
                        command: .closeOthers,
                        title: "关闭其他标签页",
                        shortcut: "⌘⌥W",
                        enabled: state.canCloseOthers
                    ),
                    KiteTabContextMenuItem(
                        command: .duplicate,
                        title: "复制标签页",
                        shortcut: nil,
                        enabled: true
                    ),
                ]
            ),
            KiteTabContextMenuGroup(
                title: "路径",
                items: [
                    KiteTabContextMenuItem(
                        command: .copyPath,
                        title: "拷贝路径",
                        shortcut: "⌘⌥C",
                        enabled: true
                    ),
                    KiteTabContextMenuItem(
                        command: .reveal,
                        title: "在 Finder 中显示",
                        shortcut: nil,
                        enabled: true
                    ),
                ]
            ),
            KiteTabContextMenuGroup(
                title: nil,
                items: [
                    KiteTabContextMenuItem(
                        command: .systemNative,
                        title: "系统原生操作…",
                        shortcut: nil,
                        enabled: true
                    ),
                ]
            ),
        ]
    }
}

@MainActor
struct KiteTabContextMenuActions {
    let activate: () -> Void
    let close: () -> Void
    let closeOthers: () -> Void
    let duplicate: () -> Void
    let copyPath: () -> Void
    let reveal: () -> Void
    let systemNative: () -> Void
}

@MainActor
final class KiteTabContextMenuPresenter {
    static let shared = KiteTabContextMenuPresenter()
    private init() {}

    func show(state: KiteTabContextMenuState, actions: KiteTabContextMenuActions) {
        let dispatcher = KiteTabContextMenuDispatcher(actions: actions)
        let menu = NSMenu(title: state.title)
        menu.autoenablesItems = false

        for (index, group) in KiteTabContextMenuPlanner.groups(for: state).enumerated() {
            if index > 0 {
                menu.addItem(.separator())
            }
            if let title = group.title {
                let header = NSMenuItem(title: title, action: nil, keyEquivalent: "")
                header.isEnabled = false
                menu.addItem(header)
            }
            for item in group.items {
                let menuItem = NSMenuItem(
                    title: item.title,
                    action: #selector(KiteTabContextMenuDispatcher.perform(_:)),
                    keyEquivalent: item.shortcut.map(Self.keyEquivalent) ?? ""
                )
                if !menuItem.keyEquivalent.isEmpty {
                    menuItem.keyEquivalentModifierMask = item.shortcut?.contains("⌥") == true
                        ? [.command, .option]
                        : [.command]
                }
                menuItem.target = dispatcher
                menuItem.representedObject = item.command.rawValue
                menuItem.isEnabled = item.enabled
                menu.addItem(menuItem)
            }
        }

        menu.popUp(positioning: nil, at: NSEvent.mouseLocation, in: nil)
    }

    private static func keyEquivalent(_ display: String) -> String {
        guard let last = display.last else { return "" }
        return String(last).lowercased()
    }
}

@MainActor
private final class KiteTabContextMenuDispatcher: NSObject {
    private let actions: KiteTabContextMenuActions

    init(actions: KiteTabContextMenuActions) {
        self.actions = actions
    }

    @objc func perform(_ sender: NSMenuItem) {
        guard let rawValue = sender.representedObject as? String,
              let command = KiteTabContextMenuCommand(rawValue: rawValue) else {
            return
        }
        switch command {
        case .activate: actions.activate()
        case .close: actions.close()
        case .closeOthers: actions.closeOthers()
        case .duplicate: actions.duplicate()
        case .copyPath: actions.copyPath()
        case .reveal: actions.reveal()
        case .systemNative: actions.systemNative()
        }
    }
}
