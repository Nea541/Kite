import Foundation

@main
struct KiteDocumentPresentationSmoke {
    static func main() {
        expect(KiteDocumentViewMode.allCases == [.source, .live, .split, .preview])
        expect(KiteDocumentModePolicy.panes(for: .source) == [.source])
        expect(KiteDocumentModePolicy.panes(for: .live) == [.live])
        expect(KiteDocumentModePolicy.panes(for: .split) == [.source, .preview])
        expect(KiteDocumentModePolicy.panes(for: .preview) == [.preview])
        expect(
            !KiteDocumentModePolicy.panes(for: .live).contains(.source),
            "live mode must be one rendered canvas, not a source split"
        )
        expect(
            !KiteDocumentModePolicy.allowsEditing(mode: .preview, isReadOnly: false),
            "preview must remain read-only"
        )
        expect(
            !KiteDocumentModePolicy.allowsEditing(mode: .live, isReadOnly: true),
            "read-only documents must not edit in live mode"
        )
        expect(
            KiteDocumentModePolicy.allowsEditing(mode: .live, isReadOnly: false),
            "writable documents must edit in live mode"
        )
        expect(
            KiteDocumentModePolicy.normalizedMode(.preview, isMarkdown: false) == .source,
            "non-Markdown documents must stay in source mode"
        )

        let registryRoot = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-document-registry-\(UUID().uuidString)", isDirectory: true)
        let targetDirectory = registryRoot.appendingPathComponent("target", isDirectory: true)
        let aliasDirectory = registryRoot.appendingPathComponent("alias", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: registryRoot) }
        try! FileManager.default.createDirectory(
            at: targetDirectory,
            withIntermediateDirectories: true
        )
        let targetFile = targetDirectory.appendingPathComponent("notes.md")
        expect(FileManager.default.createFile(atPath: targetFile.path, contents: Data("# Notes".utf8)))
        try! FileManager.default.createSymbolicLink(
            at: aliasDirectory,
            withDestinationURL: targetDirectory
        )
        let aliasFile = aliasDirectory.appendingPathComponent("notes.md")
        let canonicalTarget = KiteDocumentWindowPath.canonical(targetFile.path)
        let canonicalAlias = KiteDocumentWindowPath.canonical(aliasFile.path)
        expect(canonicalAlias == canonicalTarget, "symlink aliases must share one Document key")
        expect(
            KiteDocumentWindowPath.canonical(
                "target/notes.md",
                relativeTo: registryRoot.path
            ) == canonicalTarget,
            "relative paths must resolve to the canonical Document key"
        )

        var registry = KiteDocumentWindowRegistry<String>()
        registry.register("first", for: targetFile.path)
        expect(registry.value(for: aliasFile.path) == "first")
        let replaced = registry.register("second", for: aliasFile.path)
        expect(replaced == "first")
        expect(registry.count == 1, "one canonical file must have one registry entry")
        expect(
            registry.remove(for: targetFile.path) { $0 == "different" } == nil,
            "registry cleanup must not remove another controller's entry"
        )
        expect(registry.count == 1)
        expect(registry.remove(for: aliasFile.path) { $0 == "second" } == "second")
        expect(registry.count == 0, "closing the controller must clear its canonical key")
        registry.register("reopened", for: targetFile.path)
        expect(
            registry.value(for: aliasFile.path) == "reopened",
            "the same path must be reopenable after registry cleanup"
        )

        let source = """
        ---
        title: "# Document"
        ---

        # Heading

        Paragraph with a [link](https://example.com).

        ## Tasks

        - [ ] One
        - [x] Two

        ```swift
        # not an outline heading
        ```
        """
        let frontmatter = KiteMarkdownDocumentAnalysis.splitFrontmatter(source)
        expect(frontmatter?.raw == "---\ntitle: \"# Document\"\n---\n")
        expect(frontmatter?.body.hasPrefix("\n# Heading") == true)
        let outline = KiteMarkdownDocumentAnalysis.outline(from: source)
        expect(outline.map(\.title) == ["Heading", "Tasks"])
        expect(outline.map(\.level) == [1, 2])
        expect(outline.map(\.line) == [5, 9])
        let stats = KiteMarkdownDocumentAnalysis.statistics(from: source)
        expect(stats.headings == 2)
        expect(stats.tasks == 2)
        expect(stats.lines >= 14)
        expect(stats.characters == source.count)
        expect(KiteMarkdownDocumentAnalysis.escapedMarkdown("a*b") == "a\\*b")

        print("Kite document presentation smoke passed")
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String = "") {
        guard condition() else {
            FileHandle.standardError.write(
                Data("Kite document presentation smoke failed: \(message)\n".utf8)
            )
            exit(1)
        }
    }
}
