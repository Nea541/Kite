import Darwin
import Foundation

@main
struct MindmapPathIdentitySmoke {
    static func main() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-path-identity-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let source = root.appendingPathComponent("Source.xmind")
        let symlink = root.appendingPathComponent("Alias.xmind")
        let hardlink = root.appendingPathComponent("Hardlink.xmind")
        try Data("package".utf8).write(to: source)
        try FileManager.default.createSymbolicLink(at: symlink, withDestinationURL: source)
        try FileManager.default.linkItem(at: source, to: hardlink)
        guard MindmapPathIdentity.sameFile(source, symlink) else {
            fail("symlink identity was not detected")
        }
        guard MindmapPathIdentity.sameFile(source, hardlink) else {
            fail("hardlink identity was not detected")
        }

        let caseAlias = root.appendingPathComponent("source.xmind")
        if FileManager.default.fileExists(atPath: caseAlias.path) {
            guard MindmapPathIdentity.sameFile(source, caseAlias) else {
                fail("case-only filesystem alias was not detected")
            }
        }

        let separate = root.appendingPathComponent("Separate.xmind")
        try Data("other".utf8).write(to: separate)
        guard !MindmapPathIdentity.sameFile(source, separate) else {
            fail("different files were treated as identical")
        }

        // `/tmp` is a symlink to `/private/tmp` on macOS. Session/controller
        // identities must match Rust Core's `realpath` output so the same file
        // cannot appear twice in the document tab strip.
        let systemTemporaryAlias = "/tmp/kite-path-identity-\(UUID().uuidString).xmind"
        try Data("tmp".utf8).write(to: URL(fileURLWithPath: systemTemporaryAlias))
        defer { try? FileManager.default.removeItem(atPath: systemTemporaryAlias) }
        let canonicalSystemTemporaryAlias = MindmapPathIdentity.canonicalPath(systemTemporaryAlias)
        if FileManager.default.fileExists(atPath: "/private/tmp") {
            guard canonicalSystemTemporaryAlias.hasPrefix("/private/tmp/") else {
                fail("system temporary directory alias was not resolved consistently")
            }
        }
        guard MindmapPathIdentity.sameFile(
            URL(fileURLWithPath: systemTemporaryAlias),
            URL(fileURLWithPath: canonicalSystemTemporaryAlias)
        ) else {
            fail("system temporary directory alias lost file identity")
        }
        let conflict = MindmapPathIdentity.firstMatchingPath(
            for: hardlink,
            among: [separate.path, source.path]
        )
        guard conflict == source.path else {
            fail("Save As open-document conflict did not match a hardlink alias")
        }

        guard MindmapTabPolicy.duplicateOpenPath(
            for: symlink.path,
            among: [separate.path, source.path]
        ) == source.path else {
            fail("duplicate open did not match a symlink alias")
        }
        guard MindmapTabPolicy.resolveSaveAs(
            destination: symlink.path,
            currentPath: separate.path,
            openPaths: [source.path]
        ) == .openElsewhere(path: source.path) else {
            fail("Save As did not refuse a symlink target that is already open")
        }
        guard MindmapTabPolicy.resolveSaveAs(
            destination: hardlink.path,
            currentPath: separate.path,
            openPaths: [source.path]
        ) == .openElsewhere(path: source.path) else {
            fail("Save As did not refuse a hardlink target that is already open")
        }
        guard MindmapTabPolicy.resolveSaveAs(
            destination: source.path,
            currentPath: source.path,
            openPaths: [source.path]
        ) == .currentDocument else {
            fail("Save As to the current document did not use the guarded save path")
        }
        let fresh = root.appendingPathComponent("Fresh.xmind")
        guard MindmapTabPolicy.resolveSaveAs(
            destination: fresh.path,
            currentPath: source.path,
            openPaths: [source.path, separate.path]
        ) == .available else {
            fail("Save As to a fresh path was treated as a conflict")
        }
        print("Mindmap path identity smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap path identity smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
