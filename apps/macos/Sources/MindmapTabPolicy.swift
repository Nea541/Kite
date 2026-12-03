import Foundation

/// Pure routing rules shared by the Mindmap window controller and native smokes.
enum MindmapTabPolicy {
    enum SaveAsResolution: Equatable {
        case currentDocument
        case openElsewhere(path: String)
        case available
    }

    static func duplicateOpenPath(for candidate: String, among openPaths: [String]) -> String? {
        let normalized = MindmapPathIdentity.canonicalPath(candidate)
        guard !normalized.isEmpty else { return nil }
        return openPaths.first { openPath in
            MindmapPathIdentity.sameFile(
                URL(fileURLWithPath: openPath),
                URL(fileURLWithPath: normalized)
            )
        }
    }

    static func resolveSaveAs(
        destination: String,
        currentPath: String,
        openPaths: [String]
    ) -> SaveAsResolution {
        let destinationURL = URL(fileURLWithPath: destination)
        if MindmapPathIdentity.sameFile(
            URL(fileURLWithPath: currentPath),
            destinationURL
        ) {
            return .currentDocument
        }
        if let conflict = duplicateOpenPath(for: destination, among: openPaths) {
            return .openElsewhere(path: conflict)
        }
        return .available
    }
}
