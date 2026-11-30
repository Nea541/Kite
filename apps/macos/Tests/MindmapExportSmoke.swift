import AppKit
import Darwin
import Foundation

@main
struct MindmapExportSmoke {
    static func main() throws {
        let root = MindmapExportNode(
            id: "root",
            parentID: nil,
            title: "Root & <Plan>",
            rect: CGRect(x: 0, y: 0, width: 180, height: 44),
            fillHex: "#1B1D20",
            borderHex: "#111111",
            textHex: "#FFFFFF",
            fontSize: 15,
            cornerRadius: 5,
            isRoot: true,
            isComplete: false,
            markerLabels: ["P1"],
            contentBadges: ["NOTE"]
        )
        let child = MindmapExportNode(
            id: "child",
            parentID: "root",
            title: "Line one\nLine two",
            rect: CGRect(x: 260, y: 70, width: 220, height: 62),
            fillHex: "#FBFAF2",
            borderHex: "#AEB2AC",
            textHex: "#1F201E",
            fontSize: 12,
            cornerRadius: 4,
            isRoot: false,
            isComplete: true,
            markerLabels: ["✓"],
            contentBadges: ["ATT", "LINK"]
        )
        let snapshot = MindmapExportSnapshot(
            documentTitle: "Smoke",
            sheetTitle: "Sheet",
            nodes: [root, child],
            order: ["root", "child"],
            bounds: CGRect(x: -40, y: -40, width: 560, height: 220),
            connector: .roundedElbow,
            connectorRadius: 12
        )

        let svg = MindmapExportRenderer.svgData(snapshot: snapshot)
        let svgText = try String(data: svg, encoding: .utf8).unwrap()
        guard svgText.contains("Root &amp; &lt;Plan&gt;"),
              svgText.contains("<path d=\"M"),
              svgText.contains("<rect"),
              svgText.contains("Line one"),
              svgText.contains("Line two") else {
            fail("SVG export lost escaping, connectors, nodes, or multiline text")
        }

        guard let png = MindmapExportRenderer.pngData(snapshot: snapshot, scale: 1),
              png.count > 8,
              Array(png.prefix(8)) == [137, 80, 78, 71, 13, 10, 26, 10] else {
            fail("PNG export did not produce a valid PNG signature")
        }

        let work = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-mindmap-lifecycle-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: work, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: work) }
        let source = work.appendingPathComponent("source.xmind")
        let destination = work.appendingPathComponent("destination.xmind")
        try Data("new-package".utf8).write(to: source)
        try Data("old-package".utf8).write(to: destination)
        try MindmapFileLifecycle.atomicallyCopy(from: source, to: destination)
        guard try Data(contentsOf: destination) == Data("new-package".utf8) else {
            fail("atomic save-as replacement did not write the source package")
        }
        let digest = try MindmapFileLifecycle.sha256(path: destination.path)
        guard digest == "d45c0c71f875d39b1e2c4c44f753f9f996fe3c0fecdcb5fe1538e5fe10dc6487" else {
            fail("document SHA-256 helper drifted")
        }

        print("Mindmap export/lifecycle smoke passed: SVG \(svg.count) bytes, PNG \(png.count) bytes, SHA \(digest.prefix(10))")
    }

    private static func fail(_ message: String) -> Never {
        FileHandle.standardError.write(Data("Mindmap export smoke failed: \(message)\n".utf8))
        exit(1)
    }
}

private extension Optional {
    func unwrap() throws -> Wrapped {
        guard let self else { throw NSError(domain: "Smoke", code: 1) }
        return self
    }
}
