import Foundation

@main
struct KiteTabContextMenuSmoke {
    static func main() {
        let state = KiteTabContextMenuState(
            title: "Design System",
            path: "/Users/wyz/repo/kite/design-system",
            canClose: true,
            canCloseOthers: true
        )
        let groups = KiteTabContextMenuPlanner.groups(for: state)
        precondition(groups.count == 3)
        precondition(groups[0].items.map(\.command) == [
            .activate, .close, .closeOthers, .duplicate,
        ])
        precondition(groups[1].items.map(\.command) == [.copyPath, .reveal])
        precondition(groups[2].items.map(\.command) == [.systemNative])
        precondition(groups.last?.items.last?.title == "系统原生操作…")
        precondition(groups.allSatisfy { !$0.items.isEmpty })
        precondition(groups.flatMap(\.items).allSatisfy(\.enabled))

        let single = KiteTabContextMenuState(
            title: "Kite",
            path: "/Users/wyz/repo/kite",
            canClose: false,
            canCloseOthers: false
        )
        let singleItems = KiteTabContextMenuPlanner.groups(for: single).flatMap(\.items)
        precondition(singleItems.first { $0.command == .close }?.enabled == false)
        precondition(singleItems.first { $0.command == .closeOthers }?.enabled == false)

        print("KiteTabContextMenuSmoke passed")
    }
}
