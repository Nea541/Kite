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

struct MindmapWindowRestorePlan: Equatable {
    var session: MindmapWindowSession
    var missingPaths: [String]
    var duplicatePaths: [String]
}

extension MindmapWindowSession {
    /// Canonicalizes remembered tabs, removes missing paths, and collapses
    /// symlink/hardlink aliases before the controller reopens any window.
    func restorePlan(
        canonicalPath: (String) -> String,
        pathExists: (String) -> Bool,
        sameFile: (String, String) -> Bool
    ) -> MindmapWindowRestorePlan {
        var kept: [MindmapWindowTabSession] = []
        var missing: [String] = []
        var duplicates: [String] = []
        for tab in tabs {
            let canonical = canonicalPath(tab.path)
            guard !canonical.isEmpty, pathExists(canonical) else {
                missing.append(tab.path)
                continue
            }
            if kept.contains(where: { sameFile($0.path, canonical) }) {
                duplicates.append(tab.path)
                continue
            }
            kept.append(
                MindmapWindowTabSession(
                    path: canonical,
                    sheetIndex: max(0, tab.sheetIndex)
                )
            )
        }

        var resolvedActivePath: String?
        if let activePath {
            resolvedActivePath = kept.first(where: { sameFile($0.path, activePath) })?.path
            if resolvedActivePath == nil {
                let canonicalActive = canonicalPath(activePath)
                resolvedActivePath = kept.first(where: { $0.path == canonicalActive })?.path
            }
        }
        if resolvedActivePath == nil {
            resolvedActivePath = kept.last?.path
        }
        return MindmapWindowRestorePlan(
            session: MindmapWindowSession(
                tabs: kept,
                activePath: resolvedActivePath
            ),
            missingPaths: missing,
            duplicatePaths: duplicates
        )
    }
}
