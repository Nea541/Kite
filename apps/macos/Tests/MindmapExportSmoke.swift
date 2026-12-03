import AppKit
import Darwin
import Foundation

@main
struct MindmapExportSmoke {
    static func main() throws {
        let root = MindmapExportNode(
            id: "root",
            title: "Root & <Plan>",
            rect: CGRect(x: 0, y: 0, width: 180, height: 44),
            fillHex: "#1B1D20",
            borderHex: "#111111",
            textHex: "#FFFFFF",
            accentHex: "#C05524",
            fontFamily: "Avenir Next",
            fontSize: 15,
            fontWeight: "bold",
            italic: true,
            underline: true,
            strike: false,
            alignment: "center",
            borderWidth: 2.4,
            cornerRadius: 5,
            isRoot: true,
            isComplete: false,
            markerLabels: ["P1"],
            contentBadges: ["NOTE"]
        )
        let child = MindmapExportNode(
            id: "child",
            title: "Line one\nLine two",
            rect: CGRect(x: 260, y: 70, width: 220, height: 62),
            fillHex: "#FBFAF2",
            borderHex: "#AEB2AC",
            textHex: "#1F201E",
            accentHex: "#2F6E4B",
            fontFamily: "Menlo",
            fontSize: 12,
            fontWeight: "300",
            italic: false,
            underline: false,
            strike: true,
            alignment: "right",
            borderWidth: 1.2,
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
            connectorRadius: 12,
            connectorColorHex: "#C05524",
            connectorWidth: 3,
            connectorPattern: .dashDot,
            edgeAnchors: ["child": .init(start: CGPoint(x: 150, y: 25), end: CGPoint(x: 275, y: 85), vertical: false)]
        )

        let svg = try MindmapExportRenderer.svgData(snapshot: snapshot).unwrap()
        let svgText = try String(data: svg, encoding: .utf8).unwrap()
        guard svgText.contains("Root &amp; &lt;Plan&gt;"),
              svgText.contains("<path d=\"M 150.00 25.00"),
              svgText.contains("<rect"),
              svgText.contains("Line one"),
              svgText.contains("Line two"),
              svgText.contains("stroke=\"#C05524\""),
              svgText.contains("stroke-width=\"3.00\""),
              svgText.contains("stroke-dasharray=\"8 4 2 4\""),
              svgText.contains("font-style=\"italic\""),
              svgText.contains("font-weight=\"700\""),
              svgText.contains("text-decoration=\"underline\""),
              svgText.contains("text-decoration=\"line-through\""),
              svgText.contains("text-anchor=\"end\""),
              svgText.contains("stroke-opacity=\"0.28\"") else {
            fail("SVG export lost connector, font, decoration, alignment, or completion styling")
        }

        let rendered = DispatchQueue.global(qos: .userInitiated).sync {
            () -> (Data?, Double) in
            var progress = 0.0
            let data = MindmapExportRenderer.pngData(
                snapshot: snapshot,
                scale: 1,
                progress: { progress = $0 }
            )
            return (data, progress)
        }
        guard let png = rendered.0,
              png.count > 8,
              rendered.1 == 1,
              Array(png.prefix(8)) == [137, 80, 78, 71, 13, 10, 26, 10] else {
            fail("background PNG export did not produce a valid PNG signature or progress")
        }
        let cancelled = MindmapExportCancellationToken()
        cancelled.cancel()
        guard MindmapExportRenderer.pngData(snapshot: snapshot, cancellation: cancelled) == nil else {
            fail("cancelled export still produced PNG data")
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

        let recoveryRoot = work.appendingPathComponent("recovery", isDirectory: true)
        let recoveryStore = MindmapRecoveryStore(baseDirectory: recoveryRoot)
        let recoverySnapshot = try recoveryStore.writeSnapshot(from: destination, for: "document.xmind")
        let restored = try MindmapFileLifecycle.validatedSourceForSaveAs(
            source: work.appendingPathComponent("deleted.xmind"),
            expectedSourceSHA256: digest,
            recovery: recoverySnapshot
        )
        guard try Data(contentsOf: restored) == Data("new-package".utf8) else {
            fail("deleted-source recovery snapshot was not usable for Save As")
        }
        do {
            _ = try MindmapFileLifecycle.validatedSourceForSaveAs(
                source: source,
                expectedSourceSHA256: String(repeating: "0", count: 64),
                recovery: recoverySnapshot
            )
            fail("changed source passed Save As revalidation")
        } catch MindmapFileLifecycleError.sourceChanged {
            // Expected.
        }

        let sameMetadata = work.appendingPathComponent("same-metadata.xmind")
        try Data("AAAA".utf8).write(to: sameMetadata)
        let initialDigest = try MindmapFileLifecycle.sha256(path: sameMetadata.path)
        let originalDate = try FileManager.default.attributesOfItem(
            atPath: sameMetadata.path
        )[.modificationDate] as? Date
        try Data("BBBB".utf8).write(to: sameMetadata)
        if let originalDate {
            try FileManager.default.setAttributes(
                [.modificationDate: originalDate],
                ofItemAtPath: sameMetadata.path
            )
        }
        guard MindmapFileLifecycle.sourceState(
            path: sameMetadata,
            expectedSourceSHA256: initialDigest
        ) == .changed else {
            fail("same-size/same-mtime source change bypassed SHA-256 detection")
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
