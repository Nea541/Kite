import Foundation

@main
struct KiteInspectorMetadataSmoke {
    static func main() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-inspector-metadata-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let markdown = root.appendingPathComponent("README.md")
        let markdownText = String(repeating: "Kite macOS 交互 V2\n", count: 64)
        try Data(markdownText.utf8).write(to: markdown)
        let metadata = KiteInspectorMetadataReader.read(
            path: markdown.path,
            isDirectory: false,
            fallbackKind: "Markdown",
            fallbackSize: 0,
            fallbackModifiedUnixMs: nil
        )
        precondition(metadata.name == "README.md")
        precondition(metadata.location == root.path)
        precondition(metadata.sizeBytes == UInt64(markdownText.utf8.count))
        precondition(metadata.createdAt != nil)
        precondition(metadata.modifiedAt != nil)
        precondition(metadata.encoding == "UTF-8")

        let utf16 = root.appendingPathComponent("utf16.txt")
        var utf16Data = Data([0xFF, 0xFE])
        utf16Data.append("hello".data(using: .utf16LittleEndian)!)
        try utf16Data.write(to: utf16)
        precondition(KiteInspectorMetadataReader.encoding(for: utf16) == "UTF-16 LE")

        let binary = root.appendingPathComponent("image.png")
        try Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]).write(to: binary)
        precondition(KiteInspectorMetadataReader.encoding(for: binary) == "二进制")

        let directory = root.appendingPathComponent("folder", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let directoryMetadata = KiteInspectorMetadataReader.read(
            path: directory.path,
            isDirectory: true,
            fallbackKind: "Folder",
            fallbackSize: 0,
            fallbackModifiedUnixMs: nil
        )
        precondition(directoryMetadata.sizeBytes == nil)
        precondition(directoryMetadata.encoding == "—")
        precondition(directoryMetadata.location == root.path)

        precondition(KiteInspectorRouting.openRoute(path: directory.path, isDirectory: true) == .browseDirectory)
        precondition(KiteInspectorRouting.openRoute(path: markdown.path, isDirectory: false) == .document)
        precondition(KiteInspectorRouting.openRoute(path: "/tmp/map.xmind", isDirectory: false) == .mindmap)
        precondition(KiteInspectorRouting.openRoute(path: binary.path, isDirectory: false) == .systemDefault)
        precondition(KiteInspectorRouting.propertiesRoute(isDirectory: true) == .directoryInspector)
        precondition(KiteInspectorRouting.propertiesRoute(isDirectory: false) == .fileInspector)
        precondition(KiteInspectorActionPolicy.buttonSize == 28)
        precondition(KiteInspectorActionPolicy.centered)

        print("KiteInspectorMetadataSmoke passed")
    }
}
