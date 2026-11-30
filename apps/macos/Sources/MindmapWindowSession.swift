import Foundation

struct MindmapWindowTabSession: Codable, Equatable {
    var path: String
    var sheetIndex: Int
}

struct MindmapWindowSession: Codable, Equatable {
    var tabs: [MindmapWindowTabSession] = []
    var activePath: String?

    mutating func addTab(path: String, sheetIndex: Int = 0) {
        if let index = tabs.firstIndex(where: { $0.path == path }) {
            tabs[index].sheetIndex = sheetIndex
        } else {
            tabs.append(MindmapWindowTabSession(path: path, sheetIndex: sheetIndex))
        }
    }

    mutating func removeTab(path: String) {
        guard let index = tabs.firstIndex(where: { $0.path == path }) else { return }
        tabs.remove(at: index)
        if activePath == path {
            activePath = tabs.indices.contains(index)
                ? tabs[index].path
                : tabs.last?.path
        }
    }

    mutating func replacePath(from oldPath: String, to newPath: String, sheetIndex: Int) {
        if let index = tabs.firstIndex(where: { $0.path == oldPath }) {
            tabs[index] = MindmapWindowTabSession(path: newPath, sheetIndex: sheetIndex)
        } else {
            addTab(path: newPath, sheetIndex: sheetIndex)
        }
        if activePath == oldPath { activePath = newPath }
    }

    mutating func setSheet(path: String, sheetIndex: Int) {
        guard let index = tabs.firstIndex(where: { $0.path == path }) else { return }
        tabs[index].sheetIndex = max(0, sheetIndex)
    }

    mutating func activate(path: String) {
        guard tabs.contains(where: { $0.path == path }) else { return }
        activePath = path
    }

    func tab(for path: String) -> MindmapWindowTabSession? {
        tabs.first { $0.path == path }
    }
}
