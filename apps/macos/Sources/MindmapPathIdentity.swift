import Darwin
import Foundation

enum MindmapPathIdentity {
    static func canonicalURL(_ url: URL) -> URL {
        let standardized = url.standardizedFileURL
        var probe = standardized
        var missingComponents: [String] = []
        while true {
            if let resolved = realPath(probe.path) {
                var result = URL(fileURLWithPath: resolved)
                for component in missingComponents.reversed() {
                    result.appendPathComponent(component)
                }
                return result
            }
            let parent = probe.deletingLastPathComponent()
            if parent.path == probe.path { break }
            missingComponents.append(probe.lastPathComponent)
            probe = parent
        }
        return standardized.resolvingSymlinksInPath()
    }

    /// POSIX `realpath` resolves aliases such as `/tmp -> /private/tmp`
    /// consistently with the Rust Core. Foundation's
    /// `resolvingSymlinksInPath()` leaves those system aliases unresolved.
    private static func realPath(_ path: String) -> String? {
        guard let resolved = realpath(path, nil) else { return nil }
        defer { free(resolved) }
        return String(cString: resolved)
    }

    static func canonicalPath(_ path: String) -> String {
        canonicalURL(URL(fileURLWithPath: path)).path
    }

    static func sameFile(_ lhs: URL, _ rhs: URL) -> Bool {
        let left = canonicalURL(lhs)
        let right = canonicalURL(rhs)
        if let leftID = fileIdentity(left), let rightID = fileIdentity(right) {
            return leftID.device == rightID.device && leftID.inode == rightID.inode
        }
        guard !FileManager.default.fileExists(atPath: left.path),
              !FileManager.default.fileExists(atPath: right.path) else {
            return false
        }
        if caseInsensitiveVolume(at: left.deletingLastPathComponent()) {
            return left.path.compare(
                right.path,
                options: [.caseInsensitive, .diacriticInsensitive],
                locale: Locale(identifier: "en_US_POSIX")
            ) == .orderedSame
        }
        return left.path == right.path
    }

    static func firstMatchingPath(for candidate: URL, among openPaths: [String]) -> String? {
        openPaths.first { openPath in
            sameFile(candidate, URL(fileURLWithPath: openPath))
        }
    }

    private struct FileIdentity {
        let device: dev_t
        let inode: ino_t
    }

    private static func fileIdentity(_ url: URL) -> FileIdentity? {
        var value = stat()
        guard stat(url.path, &value) == 0 else { return nil }
        return FileIdentity(device: value.st_dev, inode: value.st_ino)
    }

    private static func caseInsensitiveVolume(at directory: URL) -> Bool {
        let values = try? directory.resourceValues(
            forKeys: [.volumeSupportsCaseSensitiveNamesKey]
        )
        return values?.volumeSupportsCaseSensitiveNames == false
    }
}
