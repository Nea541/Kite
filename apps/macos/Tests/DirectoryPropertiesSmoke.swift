import Foundation

@main
struct DirectoryPropertiesSmoke {
    static func main() throws {
        testResourceClassification()
        try testScanner()
        try testLedgerAndTriage()
        testSquarifiedLayout()
        testTypeColumnLayout()
        testPointerCenteredZoom()
        testWindowGeometry()
        print("Directory Properties smoke tests passed")
    }

    private static func testResourceClassification() {
        let expectations: [(String, KiteDirectoryResourceCategory)] = [
            ("main.swift", .codeAndBuild),
            ("build.log", .other),
            ("preview.png", .images),
            ("specification.pdf", .documents),
            ("release.zip", .archives),
            ("Kite.app", .applications),
            ("voice.m4a", .audio),
            ("fixture.bin", .other)
        ]
        for (name, expected) in expectations {
            let url = URL(fileURLWithPath: "/tmp/\(name)")
            let isDirectory = name.hasSuffix(".app")
            let actual = KiteDirectoryResourceClassifier.category(for: url, isDirectory: isDirectory)
            expect(actual == expected, "\(name) classified as \(actual), expected \(expected)")
        }

        expect(
            KiteDirectoryResourceClassifier.disposition(
                for: URL(fileURLWithPath: "/tmp/node_modules"),
                isDirectory: true
            ) == .renewable,
            "node_modules should be independently marked renewable"
        )
        expect(
            KiteDirectoryResourceClassifier.disposition(
                for: URL(fileURLWithPath: "/tmp/Downloads"),
                isDirectory: true
            ) == .reclaimable,
            "Downloads should be independently marked reclaimable"
        )
    }

    private static func testScanner() throws {
        let fileManager = FileManager.default
        let rootURL = fileManager.temporaryDirectory
            .appendingPathComponent("kite-directory-properties-\(UUID().uuidString)", isDirectory: true)
        defer { try? fileManager.removeItem(at: rootURL) }
        try fileManager.createDirectory(at: rootURL, withIntermediateDirectories: true)
        let sourceURL = rootURL.appendingPathComponent("Sources", isDirectory: true)
        let buildURL = rootURL.appendingPathComponent("build", isDirectory: true)
        let imageURL = rootURL.appendingPathComponent("Images", isDirectory: true)
        try fileManager.createDirectory(at: sourceURL, withIntermediateDirectories: true)
        try fileManager.createDirectory(at: buildURL, withIntermediateDirectories: true)
        try fileManager.createDirectory(at: imageURL, withIntermediateDirectories: true)
        try Data(repeating: 0x01, count: 2_048).write(to: sourceURL.appendingPathComponent("Main.swift"))
        try Data(repeating: 0x02, count: 1_024).write(to: buildURL.appendingPathComponent("cache.o"))
        try Data(repeating: 0x03, count: 1_536).write(to: imageURL.appendingPathComponent("preview.png"))

        let snapshot = try KiteDirectoryPropertiesScanner(
            configuration: .init(maximumEntryCount: 100, maximumDepth: 8)
        ).scan(directoryURL: rootURL)

        expect(snapshot.scannedEntryCount >= 6, "scanner should enumerate files and directories")
        expect(snapshot.root.byteSize > 0, "scanner should aggregate allocated bytes")
        expect(snapshot.root.fileCount == 3, "scanner should aggregate three files")
        expect(
            snapshot.root.node(withID: buildURL.standardizedFileURL.path)?.disposition == .renewable,
            "build output should preserve renewable disposition"
        )
        expect(
            snapshot.root.node(withID: imageURL.standardizedFileURL.path)?.category == .images,
            "directory category should be derived from dominant descendant type"
        )
        expect(
            snapshot.root.node(withID: buildURL.standardizedFileURL.path)?.category == .codeAndBuild,
            "build directory should derive code/build category from its contents"
        )
    }

    private static func testLedgerAndTriage() throws {
        let screenshots = file("Screenshots", size: 220, category: .images, disposition: .reclaimable)
        let icons = file("Icons", size: 80, category: .images, disposition: .keep)
        let images = directory("Images", children: [screenshots, icons])
        let source = file("Source", size: 400, category: .codeAndBuild, disposition: .keep)
        let archive = file("release.zip", size: 200, category: .archives, disposition: .review)
        let build = file("build", size: 100, category: .codeAndBuild, disposition: .renewable)
        let root = directory("Project", children: [images, source, archive, build])

        expect(root.byteSize == 1_000, "directory bytes should aggregate children")
        expect(root.fileCount == 5, "directory file count should aggregate leaves")

        let ledger = KiteDirectoryPropertiesTriage.ledger(
            focusedNode: root,
            selectedNode: images,
            depth: 1
        )
        expect(ledger.byteSize == 300, "selection ledger should report selected bytes")
        expect(abs(ledger.scopeShare - 0.3) < 0.0001, "selection share should use focused scope")
        expect(ledger.reclaimableBytes == 220, "reclaimable bytes should include nested candidates")
        expect(ledger.category == .images, "category must remain independent from disposition")

        let worth = KiteDirectoryPropertiesTriage.worthLooking(in: root, limit: 5)
        expect(worth.map(\.name) == ["Screenshots", "release.zip", "build"], "triage should rank maximal candidates by space")
        expect(worth.first?.reason == "可释放空间", "reclaimable candidate should explain its action")
        expect(worth.last?.reason == "可重建或重新生成", "renewable candidate should explain its action")

        let path = try require(root.path(to: images.id), "expected breadcrumb path")
        expect(path.map(\.name) == ["Project", "Images"], "breadcrumb should preserve hierarchy")
        expect(root.parentID(of: screenshots.id) == images.id, "parent lookup should resolve nested nodes")
    }

    private static func testSquarifiedLayout() {
        let leaves = [
            file("A", size: 100, category: .codeAndBuild),
            file("B", size: 90, category: .images),
            file("C", size: 80, category: .documents),
            file("D", size: 70, category: .archives),
            file("E", size: 60, category: .applications),
            file("F", size: 50, category: .audio),
            file("G", size: 40, category: .other),
            file("H", size: 30, category: .other)
        ]
        let container = CGRect(x: 0, y: 0, width: 800, height: 500)
        let placements = KiteTreemapSquarifier.place(nodes: leaves, in: container)
        expect(placements.count == leaves.count, "squarifier should place every positive node")
        let placementArea = placements.reduce(CGFloat(0)) { $0 + $1.rect.width * $1.rect.height }
        expect(abs(placementArea - container.width * container.height) < 1, "squarifier should fill the available area")
        for (index, placement) in placements.enumerated() {
            expect(container.insetBy(dx: -0.01, dy: -0.01).contains(placement.rect), "placement \(index) escaped its container")
        }
        let maximumAspect = KiteTreemapSquarifier.maximumAspectRatio(nodes: leaves, in: container)
        expect(maximumAspect < 8, "squarified blocks should avoid pathological full-width strips, got \(maximumAspect)")
        let firstTwoAreaRatio = placements[0].rect.width * placements[0].rect.height
            / (placements[1].rect.width * placements[1].rect.height)
        expect(abs(firstTwoAreaRatio - (100.0 / 90.0)) < 0.02, "block area should map byte size")

        let nestedA = directory("A", children: [
            file("A1", size: 60, category: .codeAndBuild),
            file("A2", size: 40, category: .codeAndBuild)
        ])
        let nestedB = directory("B", children: [
            file("B1", size: 150, category: .images)
        ])
        let root = directory("Root", children: [nestedA, nestedB])
        let render = KiteDirectoryTreemapLayout.render(
            root: root,
            focusedNodeID: root.id,
            mode: .squarified,
            visibleDepth: 3,
            in: container
        )
        expect(render.placements.contains { $0.nodeID == nestedA.id }, "nested layout should place first-level folders")
        expect(render.placements.contains { $0.nodeID == "A1" }, "nested layout should place descendants")
        let parent = try! require(render.placements.first { $0.nodeID == nestedA.id }, "missing nested parent")
        let child = try! require(render.placements.first { $0.nodeID == "A1" }, "missing nested child")
        expect(parent.rect.contains(child.rect), "child rectangles must stay inside their parent")
    }

    private static func testTypeColumnLayout() {
        let codeA = file("Compiler", size: 400, category: .codeAndBuild)
        let codeB = file("Build", size: 200, category: .codeAndBuild)
        let images = file("Assets", size: 300, category: .images)
        let documents = file("Docs", size: 100, category: .documents)
        let root = directory("Root", children: [codeA, codeB, images, documents])
        let render = KiteDirectoryTreemapLayout.render(
            root: root,
            focusedNodeID: root.id,
            mode: .typeColumns,
            visibleDepth: 3,
            in: CGRect(x: 0, y: 0, width: 700, height: 500)
        )

        expect(render.columns.map(\.category) == [.codeAndBuild, .images, .documents], "type columns should follow stable category order")
        expect(render.globalCapacity == 600, "type-column scale should be global across categories")
        let codeHeight = render.columns[0].rect.height
        let imageHeight = render.columns[1].rect.height
        let documentHeight = render.columns[2].rect.height
        expect(abs(codeHeight / imageHeight - 2) < 0.02, "code/image columns should share a 2:1 global scale")
        expect(abs(codeHeight / documentHeight - 6) < 0.05, "code/document columns should share a 6:1 global scale")
        expect(imageHeight < codeHeight * 0.51, "smaller categories must not independently saturate their columns")
        expect(render.axisTicks.last?.value == 600, "axis maximum should equal the shared global capacity")
        expect(render.placements.contains { $0.nodeID == codeB.id }, "type columns should contain stacked child blocks")
    }

    private static func testPointerCenteredZoom() {
        var state = KiteDirectoryTreemapNavigationState(rootID: "root")
        let changed = state.wheelZoom(
            delta: 1,
            pointer: CGPoint(x: 250, y: 100),
            viewport: CGSize(width: 500, height: 400),
            hitNodeID: "folder-a",
            hitHasChildren: true,
            parentID: nil,
            hitRect: CGRect(x: 50, y: 20, width: 400, height: 320),
            plotRect: CGRect(x: 10, y: 10, width: 480, height: 380)
        )
        expect(changed, "wheel-up over a folder should zoom in")
        expect(abs(state.viewportTranslation.width) < 0.001, "pointer zoom should keep the pointer X anchor stable")
        expect(abs(state.viewportTranslation.height + 5) < 0.001, "pointer zoom should shift the new focus toward the pointer Y anchor")
        expect(state.focusID == "folder-a" && state.selectedID == "folder-a", "zoom should synchronize focus and selection")
        expect(state.zoomLevel == 1, "zoom level should increase")
        expect(abs((state.pointerAnchor?.normalizedX ?? 0) - 0.5) < 0.0001, "zoom anchor should preserve pointer X")
        expect(abs((state.pointerAnchor?.normalizedY ?? 0) - 0.25) < 0.0001, "zoom anchor should preserve pointer Y")
        expect(state.visibleDepth > KiteDirectoryTreemapNavigationState.baseVisibleDepth, "zoom should expose deeper levels")
        let zoomTree = directory("root", children: [
            directory("folder-a", children: [file("leaf", size: 1, category: .other)])
        ])
        expect(zoomTree.path(to: state.focusID)?.last?.id == state.focusID, "breadcrumb derivation should follow zoomed focus")
        expect(state.selectedID == state.focusID, "wheel zoom should keep breadcrumb focus and selection synchronized")

        _ = state.wheelZoom(
            delta: -1,
            pointer: CGPoint(x: 10, y: 10),
            viewport: CGSize(width: 500, height: 400),
            hitNodeID: nil,
            hitHasChildren: false,
            parentID: "root"
        )
        expect(state.zoomLevel == 0 && state.focusID == "folder-a", "first wheel-down should reduce visible depth")
        _ = state.wheelZoom(
            delta: -1,
            pointer: CGPoint(x: 10, y: 10),
            viewport: CGSize(width: 500, height: 400),
            hitNodeID: nil,
            hitHasChildren: false,
            parentID: "root"
        )
        expect(state.focusID == "root" && state.selectedID == "root", "wheel-down at root of zoom should return to parent")
    }

    private static func testWindowGeometry() {
        let visible = CGRect(x: 0, y: 24, width: 1280, height: 800)
        let frame = KiteDirectoryPropertiesWindowGeometry.frame(
            preferredContentSize: CGSize(width: 1120, height: 740),
            minimumContentSize: CGSize(width: 860, height: 560),
            visibleFrame: visible
        )
        expect(visible.contains(frame), "preferred 1120×740 properties window must remain viewport-safe")
        expect(frame.width >= 860 && frame.height >= 560, "preferred window should preserve minimum readable size")

        let compact = KiteDirectoryPropertiesWindowGeometry.frame(
            preferredContentSize: CGSize(width: 1120, height: 740),
            minimumContentSize: CGSize(width: 860, height: 560),
            visibleFrame: CGRect(x: 0, y: 0, width: 1_000, height: 700),
            margin: 24
        )
        expect(CGRect(x: 0, y: 0, width: 1_000, height: 700).contains(compact), "compact display window must remain fully visible")
        expect(compact.width <= 952 && compact.height <= 652, "compact display should respect viewport margins")
    }

    private static func file(
        _ name: String,
        size: UInt64,
        category: KiteDirectoryResourceCategory,
        disposition: KiteDirectoryResourceDisposition = .keep
    ) -> KiteDirectoryResourceNode {
        KiteDirectoryResourceNode(
            id: name,
            url: URL(fileURLWithPath: "/tmp/\(name)"),
            name: name,
            isDirectory: false,
            byteSize: size,
            fileCount: 1,
            category: category,
            disposition: disposition
        )
    }

    private static func directory(
        _ name: String,
        children: [KiteDirectoryResourceNode]
    ) -> KiteDirectoryResourceNode {
        KiteDirectoryResourceNode(
            id: name,
            url: URL(fileURLWithPath: "/tmp/\(name)"),
            name: name,
            isDirectory: true,
            children: children
        )
    }

    private static func expect(_ condition: @autoclosure () -> Bool, _ message: String) {
        if !condition() {
            fputs("FAIL: \(message)\n", stderr)
            exit(1)
        }
    }

    private static func require<T>(_ value: T?, _ message: String) throws -> T {
        guard let value else {
            fputs("FAIL: \(message)\n", stderr)
            throw SmokeFailure.missingValue
        }
        return value
    }

    private enum SmokeFailure: Error {
        case missingValue
    }
}
