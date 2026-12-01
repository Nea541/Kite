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
        let conflict = MindmapPathIdentity.firstMatchingPath(
            for: hardlink,
            among: [separate.path, source.path]
        )
        guard conflict == source.path else {
            fail("Save As open-document conflict did not match a hardlink alias")
        }
        print("Mindmap path identity smoke passed")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap path identity smoke failed: \(message)\n".utf8))
        exit(1)
    }
}
