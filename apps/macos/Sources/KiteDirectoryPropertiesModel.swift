import CoreGraphics
import Foundation

// MARK: - Shared location context

/// A small, dependency-free location value that can be adapted by the shared
/// Editor Navigator without creating a compile-time dependency on it.
struct KiteDirectoryPropertiesLocation: Equatable {
    let url: URL
    let displayName: String
    let symbolName: String

    init(url: URL, displayName: String? = nil, symbolName: String = "folder") {
        let standardizedURL = url.standardizedFileURL
        self.url = standardizedURL
        self.displayName = displayName ?? standardizedURL.lastPathComponent
        self.symbolName = symbolName
    }
}

/// The future shared Editor Navigator can conform by translating its current
/// location and recents into these local values.
protocol KiteDirectoryPropertiesLocationContext {
    var propertiesLocation: KiteDirectoryPropertiesLocation { get }
    var propertiesRecentLocations: [KiteDirectoryPropertiesLocation] { get }
}

struct KiteDirectoryPropertiesLocalContext: KiteDirectoryPropertiesLocationContext {
    let propertiesLocation: KiteDirectoryPropertiesLocation
    let propertiesRecentLocations: [KiteDirectoryPropertiesLocation]

    init(
        location: KiteDirectoryPropertiesLocation,
        recentLocations: [KiteDirectoryPropertiesLocation] = []
    ) {
        propertiesLocation = location
        propertiesRecentLocations = recentLocations
    }
}

// MARK: - Domain

enum KiteDirectoryResourceCategory: String, CaseIterable, Identifiable {
    case codeAndBuild
    case images
    case documents
    case archives
    case applications
    case audio
    case other

    var id: String { rawValue }

    var title: String {
        switch self {
        case .codeAndBuild: return "代码与构建"
        case .images: return "图片"
        case .documents: return "文档"
        case .archives: return "压缩包"
        case .applications: return "应用程序"
        case .audio: return "音频"
        case .other: return "其他"
        }
    }

    var symbolName: String {
        switch self {
        case .codeAndBuild: return "chevron.left.forwardslash.chevron.right"
        case .images: return "photo"
        case .documents: return "doc.text"
        case .archives: return "archivebox"
        case .applications: return "app"
        case .audio: return "waveform"
        case .other: return "square.grid.2x2"
        }
    }
}

/// Disposition is deliberately orthogonal to resource category. Two files in
/// the same category can have different cleanup or regeneration guidance.
enum KiteDirectoryResourceDisposition: String, CaseIterable {
    case keep
    case reclaimable
    case renewable
    case review

    var title: String {
        switch self {
        case .keep: return "保留"
        case .reclaimable: return "可释放"
        case .renewable: return "可重新生成"
        case .review: return "待复核"
        }
    }

    var isCandidate: Bool {
        self != .keep
    }
}

enum KiteDirectoryPropertiesLayoutMode: String, CaseIterable, Identifiable {
    case squarified
    case typeColumns

    var id: String { rawValue }

    var title: String {
        switch self {
        case .squarified: return "块状堆叠"
        case .typeColumns: return "类型列"
        }
    }
}

struct KiteDirectoryResourceNode: Identifiable, Equatable {
    let id: String
    let url: URL
    let name: String
    let isDirectory: Bool
    let byteSize: UInt64
    let fileCount: Int
    let modifiedAt: Date?
    let category: KiteDirectoryResourceCategory
    let disposition: KiteDirectoryResourceDisposition
    let children: [KiteDirectoryResourceNode]

    init(
        id: String? = nil,
        url: URL,
        name: String? = nil,
        isDirectory: Bool,
        byteSize: UInt64? = nil,
        fileCount: Int? = nil,
        modifiedAt: Date? = nil,
        category: KiteDirectoryResourceCategory? = nil,
        disposition: KiteDirectoryResourceDisposition = .keep,
        children: [KiteDirectoryResourceNode] = []
    ) {
        let sortedChildren = children.sorted {
            if $0.byteSize != $1.byteSize { return $0.byteSize > $1.byteSize }
            return $0.name.localizedStandardCompare($1.name) == .orderedAscending
        }
        let aggregateSize = sortedChildren.reduce(UInt64(0)) { $0 + $1.byteSize }
        let aggregateFiles = sortedChildren.reduce(0) { $0 + $1.fileCount }
        let dominantCategory = KiteDirectoryResourceClassifier.dominantCategory(in: sortedChildren)
        let resolvedCategory = category ?? (isDirectory ? dominantCategory : .other)

        self.id = id ?? url.standardizedFileURL.path
        self.url = url.standardizedFileURL
        self.name = name ?? url.lastPathComponent
        self.isDirectory = isDirectory
        self.byteSize = byteSize ?? aggregateSize
        self.fileCount = fileCount ?? (isDirectory ? aggregateFiles : max(aggregateFiles, 1))
        self.modifiedAt = modifiedAt ?? sortedChildren.compactMap(\.modifiedAt).max()
        self.category = resolvedCategory
        self.disposition = disposition
        self.children = sortedChildren
    }

    var hasChildren: Bool { !children.isEmpty }

    func node(withID soughtID: String) -> KiteDirectoryResourceNode? {
        if id == soughtID { return self }
        for child in children {
            if let found = child.node(withID: soughtID) { return found }
        }
        return nil
    }

    func path(to soughtID: String, trail: [KiteDirectoryResourceNode] = []) -> [KiteDirectoryResourceNode]? {
        let next = trail + [self]
        if id == soughtID { return next }
        for child in children {
            if let path = child.path(to: soughtID, trail: next) { return path }
        }
        return nil
    }

    func parentID(of soughtID: String) -> String? {
        guard soughtID != id else { return nil }
        for child in children {
            if child.id == soughtID { return id }
            if let parent = child.parentID(of: soughtID) { return parent }
        }
        return nil
    }

    func descendants(includingSelf: Bool = false) -> [KiteDirectoryResourceNode] {
        var nodes: [KiteDirectoryResourceNode] = includingSelf ? [self] : []
        for child in children {
            nodes.append(child)
            nodes.append(contentsOf: child.descendants())
        }
        return nodes
    }

    /// A parent candidate intentionally owns all nested recoverable space so
    /// triage never duplicates the same bytes across multiple suggestions.
    var recoverableBytes: UInt64 {
        if disposition.isCandidate { return byteSize }
        return children.reduce(UInt64(0)) { $0 + $1.recoverableBytes }
    }

    var reclaimableBytes: UInt64 {
        if disposition == .reclaimable { return byteSize }
        return children.reduce(UInt64(0)) { $0 + $1.reclaimableBytes }
    }

    var renewableBytes: UInt64 {
        if disposition == .renewable { return byteSize }
        return children.reduce(UInt64(0)) { $0 + $1.renewableBytes }
    }
}

enum KiteDirectoryResourceClassifier {
    private static let imageExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "heic", "heif", "webp", "tif", "tiff",
        "bmp", "svg", "ico", "icns", "psd", "ai", "sketch", "fig", "raw", "dng"
    ]
    private static let documentExtensions: Set<String> = [
        "md", "markdown", "txt", "rtf", "pdf", "doc", "docx", "pages", "odt",
        "csv", "tsv", "xls", "xlsx", "numbers", "ppt", "pptx", "key", "epub"
    ]
    private static let archiveExtensions: Set<String> = [
        "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "dmg", "iso", "pkg", "xip"
    ]
    private static let applicationExtensions: Set<String> = [
        "app", "framework", "bundle", "xpc", "appex", "kext", "plugin"
    ]
    private static let audioExtensions: Set<String> = [
        "mp3", "wav", "wave", "aif", "aiff", "aac", "m4a", "flac", "ogg", "opus", "caf"
    ]
    private static let codeExtensions: Set<String> = [
        "swift", "m", "mm", "h", "hpp", "c", "cc", "cpp", "cxx", "rs", "go",
        "py", "pyi", "rb", "php", "java", "kt", "kts", "scala", "cs", "fs",
        "js", "jsx", "mjs", "cjs", "ts", "tsx", "vue", "svelte", "dart", "lua",
        "sh", "zsh", "bash", "fish", "ps1", "sql", "html", "htm", "css", "scss",
        "less", "json", "jsonc", "yaml", "yml", "toml", "xml", "plist", "gradle",
        "lock", "pbxproj", "xcconfig", "entitlements", "modulemap", "strings",
        "metal", "glsl", "vert", "frag", "wasm", "o", "obj", "class", "pyc"
    ]

    private static let renewableDirectoryNames: Set<String> = [
        "build", ".build", "deriveddata", "target", "dist", "out", "output",
        "node_modules", "vendor", "pods", ".gradle", ".next", ".nuxt", ".cache",
        ".swiftpm", "coverage", ".tox", ".venv", "venv", "cmake-build-debug",
        "cmake-build-release", "generated", "generated sources"
    ]
    private static let reclaimableDirectoryNames: Set<String> = [
        "tmp", "temp", "temporary", "cache", "caches", "logs", "log",
        "crash reports", "diagnostics", "trash", ".trash", "downloads"
    ]
    private static let reviewDirectoryNames: Set<String> = [
        "screenshots", "recordings", "exports", "backup", "backups", "archive", "archives"
    ]

    static func category(for url: URL, isDirectory: Bool) -> KiteDirectoryResourceCategory {
        let ext = url.pathExtension.lowercased()
        if isDirectory {
            if applicationExtensions.contains(ext) { return .applications }
            if ext == "xcodeproj" || ext == "xcworkspace" { return .codeAndBuild }
            return .other
        }
        if codeExtensions.contains(ext) { return .codeAndBuild }
        if imageExtensions.contains(ext) { return .images }
        if documentExtensions.contains(ext) { return .documents }
        if archiveExtensions.contains(ext) { return .archives }
        if applicationExtensions.contains(ext) { return .applications }
        if audioExtensions.contains(ext) { return .audio }
        return .other
    }

    static func disposition(for url: URL, isDirectory: Bool) -> KiteDirectoryResourceDisposition {
        let name = url.lastPathComponent.lowercased()
        if isDirectory {
            if reclaimableDirectoryNames.contains(name) || name.hasPrefix(".") && name.contains("cache") {
                return .reclaimable
            }
            if renewableDirectoryNames.contains(name) {
                return .renewable
            }
            if reviewDirectoryNames.contains(name) {
                return .review
            }
        }
        let ext = url.pathExtension.lowercased()
        if ["tmp", "temp", "log", "crash", "diagnostic"].contains(ext) {
            return .reclaimable
        }
        if ["pyc", "o", "obj", "class", "dsym"].contains(ext) {
            return .renewable
        }
        return .keep
    }

    static func dominantCategory(in nodes: [KiteDirectoryResourceNode]) -> KiteDirectoryResourceCategory {
        var totals: [KiteDirectoryResourceCategory: UInt64] = [:]
        for node in nodes {
            totals[node.category, default: 0] += max(node.byteSize, 1)
        }
        return totals.max {
            if $0.value != $1.value { return $0.value < $1.value }
            return categoryOrder($0.key) > categoryOrder($1.key)
        }?.key ?? .other
    }

    private static func categoryOrder(_ category: KiteDirectoryResourceCategory) -> Int {
        KiteDirectoryResourceCategory.allCases.firstIndex(of: category) ?? Int.max
    }
}

// MARK: - Scan snapshot

struct KiteDirectoryPropertiesSnapshot: Equatable {
    let root: KiteDirectoryResourceNode
    let scannedEntryCount: Int
    let skippedEntryCount: Int
    let isTruncated: Bool
    let generatedAt: Date
}

struct KiteDirectoryPropertiesScanConfiguration {
    let maximumEntryCount: Int
    let maximumDepth: Int

    init(maximumEntryCount: Int = 80_000, maximumDepth: Int = 16) {
        self.maximumEntryCount = max(1_000, maximumEntryCount)
        self.maximumDepth = max(1, maximumDepth)
    }
}

enum KiteDirectoryPropertiesScanError: LocalizedError {
    case notDirectory(String)
    case cannotEnumerate(String)

    var errorDescription: String? {
        switch self {
        case .notDirectory(let path): return "所选位置不是可读取的目录：\(path)"
        case .cannotEnumerate(let path): return "无法枚举目录：\(path)"
        }
    }
}

struct KiteDirectoryPropertiesScanner {
    let configuration: KiteDirectoryPropertiesScanConfiguration

    init(configuration: KiteDirectoryPropertiesScanConfiguration = .init()) {
        self.configuration = configuration
    }

    func scan(directoryURL: URL) throws -> KiteDirectoryPropertiesSnapshot {
        let rootURL = directoryURL.standardizedFileURL
        let rootValues = try rootURL.resourceValues(forKeys: [
            .isDirectoryKey, .contentModificationDateKey, .fileSizeKey,
            .fileAllocatedSizeKey, .totalFileAllocatedSizeKey
        ])
        guard rootValues.isDirectory == true else {
            throw KiteDirectoryPropertiesScanError.notDirectory(rootURL.path)
        }

        let rootNode = MutableDirectoryNode(
            url: rootURL,
            name: rootURL.lastPathComponent.isEmpty ? rootURL.path : rootURL.lastPathComponent,
            isDirectory: true,
            modifiedAt: rootValues.contentModificationDate,
            category: .other,
            disposition: .keep
        )

        let keys: Set<URLResourceKey> = [
            .isDirectoryKey, .isSymbolicLinkKey, .isPackageKey,
            .contentModificationDateKey, .fileSizeKey, .fileAllocatedSizeKey,
            .totalFileAllocatedSizeKey, .nameKey
        ]
        guard let enumerator = FileManager.default.enumerator(
            at: rootURL,
            includingPropertiesForKeys: Array(keys),
            options: [],
            errorHandler: { _, _ in true }
        ) else {
            throw KiteDirectoryPropertiesScanError.cannotEnumerate(rootURL.path)
        }

        let rootPath = rootURL.path.hasSuffix("/") ? rootURL.path : rootURL.path + "/"
        var nodesByPath: [String: MutableDirectoryNode] = [rootURL.path: rootNode]
        var scanned = 0
        var skipped = 0
        var truncated = false

        while let itemURL = enumerator.nextObject() as? URL {
            if scanned >= configuration.maximumEntryCount {
                truncated = true
                break
            }
            if scanned.isMultiple(of: 512) {
                try Task.checkCancellation()
            }

            let standardizedURL = itemURL.standardizedFileURL
            guard standardizedURL.path.hasPrefix(rootPath) else {
                skipped += 1
                continue
            }

            let relativePath = String(standardizedURL.path.dropFirst(rootPath.count))
            let depth = relativePath.split(separator: "/").count
            if depth > configuration.maximumDepth {
                enumerator.skipDescendants()
                skipped += 1
                continue
            }

            let values: URLResourceValues
            do {
                values = try standardizedURL.resourceValues(forKeys: keys)
            } catch {
                skipped += 1
                continue
            }

            if values.isSymbolicLink == true {
                skipped += 1
                continue
            }

            let parentURL = standardizedURL.deletingLastPathComponent().standardizedFileURL
            guard let parent = nodesByPath[parentURL.path] else {
                skipped += 1
                continue
            }

            let isDirectory = values.isDirectory == true
            let requestCategory = KiteDirectoryResourceClassifier.category(
                for: standardizedURL,
                isDirectory: isDirectory
            )
            let disposition = KiteDirectoryResourceClassifier.disposition(
                for: standardizedURL,
                isDirectory: isDirectory
            )
            let node = MutableDirectoryNode(
                url: standardizedURL,
                name: values.name ?? standardizedURL.lastPathComponent,
                isDirectory: isDirectory,
                modifiedAt: values.contentModificationDate,
                category: requestCategory,
                disposition: disposition
            )

            if isDirectory {
                parent.directoryChildren.append(node)
                nodesByPath[standardizedURL.path] = node
            } else {
                let allocated = values.totalFileAllocatedSize
                    ?? values.fileAllocatedSize
                    ?? values.fileSize
                    ?? 0
                node.fileBytes = UInt64(max(0, allocated))
                node.fileCount = 1
                parent.directoryChildren.append(node)
            }
            scanned += 1
        }

        let root = freeze(node: rootNode)
        return KiteDirectoryPropertiesSnapshot(
            root: root,
            scannedEntryCount: scanned,
            skippedEntryCount: skipped,
            isTruncated: truncated,
            generatedAt: Date()
        )
    }

    private func freeze(node: MutableDirectoryNode) -> KiteDirectoryResourceNode {
        let frozenChildren = node.directoryChildren
            .map(freeze(node:))
            .sorted {
                if $0.byteSize != $1.byteSize { return $0.byteSize > $1.byteSize }
                return $0.name.localizedStandardCompare($1.name) == .orderedAscending
            }
        let aggregateSize = frozenChildren.reduce(UInt64(0)) { $0 + $1.byteSize }
        let aggregateFiles = frozenChildren.reduce(0) { $0 + $1.fileCount }
        let dominantCategory = KiteDirectoryResourceClassifier.dominantCategory(in: frozenChildren)
        let category = node.category == .other ? dominantCategory : node.category
        let modifiedAt = ([node.modifiedAt].compactMap { $0 } + frozenChildren.compactMap(\.modifiedAt)).max()

        return KiteDirectoryResourceNode(
            id: node.url.path,
            url: node.url,
            name: node.name,
            isDirectory: node.isDirectory,
            byteSize: node.isDirectory ? aggregateSize : node.fileBytes,
            fileCount: node.isDirectory ? aggregateFiles : node.fileCount,
            modifiedAt: modifiedAt,
            category: category,
            disposition: node.disposition,
            children: frozenChildren
        )
    }
}

private final class MutableDirectoryNode {
    let url: URL
    let name: String
    let isDirectory: Bool
    let modifiedAt: Date?
    let category: KiteDirectoryResourceCategory
    let disposition: KiteDirectoryResourceDisposition
    var directoryChildren: [MutableDirectoryNode] = []
    var fileBytes: UInt64 = 0
    var fileCount: Int = 0

    init(
        url: URL,
        name: String,
        isDirectory: Bool,
        modifiedAt: Date?,
        category: KiteDirectoryResourceCategory,
        disposition: KiteDirectoryResourceDisposition
    ) {
        self.url = url
        self.name = name
        self.isDirectory = isDirectory
        self.modifiedAt = modifiedAt
        self.category = category
        self.disposition = disposition
    }
}

// MARK: - Ledger and triage

struct KiteDirectorySelectionLedger: Equatable {
    let byteSize: UInt64
    let fileCount: Int
    let scopeShare: Double
    let reclaimableBytes: UInt64
    let renewableBytes: UInt64
    let depth: Int
    let childCount: Int
    let modifiedAt: Date?
    let category: KiteDirectoryResourceCategory
    let disposition: KiteDirectoryResourceDisposition
}

struct KiteDirectoryWorthLookingEntry: Identifiable, Equatable {
    let id: String
    let name: String
    let path: String
    let category: KiteDirectoryResourceCategory
    let disposition: KiteDirectoryResourceDisposition
    let byteSize: UInt64
    let reason: String
}

enum KiteDirectoryPropertiesTriage {
    static func ledger(
        focusedNode: KiteDirectoryResourceNode,
        selectedNode: KiteDirectoryResourceNode,
        depth: Int
    ) -> KiteDirectorySelectionLedger {
        let share: Double
        if focusedNode.byteSize > 0 {
            share = min(1, Double(selectedNode.byteSize) / Double(focusedNode.byteSize))
        } else {
            share = selectedNode.id == focusedNode.id ? 1 : 0
        }
        return KiteDirectorySelectionLedger(
            byteSize: selectedNode.byteSize,
            fileCount: selectedNode.fileCount,
            scopeShare: share,
            reclaimableBytes: selectedNode.reclaimableBytes,
            renewableBytes: selectedNode.renewableBytes,
            depth: depth,
            childCount: selectedNode.children.count,
            modifiedAt: selectedNode.modifiedAt,
            category: selectedNode.category,
            disposition: selectedNode.disposition
        )
    }

    static func worthLooking(
        in focusedNode: KiteDirectoryResourceNode,
        limit: Int = 6
    ) -> [KiteDirectoryWorthLookingEntry] {
        var candidates: [KiteDirectoryResourceNode] = []

        func collect(_ node: KiteDirectoryResourceNode) {
            for child in node.children {
                if child.disposition.isCandidate {
                    candidates.append(child)
                } else {
                    collect(child)
                }
            }
        }
        collect(focusedNode)

        return candidates
            .sorted {
                if $0.byteSize != $1.byteSize { return $0.byteSize > $1.byteSize }
                return $0.name.localizedStandardCompare($1.name) == .orderedAscending
            }
            .prefix(max(0, limit))
            .map { node in
                let reason: String
                switch node.disposition {
                case .reclaimable: reason = "可释放空间"
                case .renewable: reason = "可重建或重新生成"
                case .review: reason = "建议复核用途"
                case .keep: reason = ""
                }
                return KiteDirectoryWorthLookingEntry(
                    id: node.id,
                    name: node.name,
                    path: node.url.path,
                    category: node.category,
                    disposition: node.disposition,
                    byteSize: node.byteSize,
                    reason: reason
                )
            }
    }
}

// MARK: - Treemap geometry

struct KiteTreemapPlacement: Equatable {
    let nodeID: String
    let parentID: String?
    let name: String
    let rect: CGRect
    let depth: Int
    let byteSize: UInt64
    let fileCount: Int
    let category: KiteDirectoryResourceCategory
    let disposition: KiteDirectoryResourceDisposition
    let hasChildren: Bool
}

struct KiteTreemapColumn: Equatable {
    let category: KiteDirectoryResourceCategory
    let byteSize: UInt64
    let rect: CGRect
}

struct KiteTreemapAxisTick: Equatable {
    let value: UInt64
    let y: CGFloat
}

struct KiteDirectoryTreemapRenderModel: Equatable {
    let mode: KiteDirectoryPropertiesLayoutMode
    let plotRect: CGRect
    let placements: [KiteTreemapPlacement]
    let columns: [KiteTreemapColumn]
    let axisTicks: [KiteTreemapAxisTick]
    let globalCapacity: UInt64
}

enum KiteTreemapSquarifier {
    private struct WorkItem {
        let node: KiteDirectoryResourceNode
        let area: CGFloat
    }

    static func place(
        nodes: [KiteDirectoryResourceNode],
        in rect: CGRect
    ) -> [(node: KiteDirectoryResourceNode, rect: CGRect)] {
        let source = nodes
            .filter { $0.byteSize > 0 }
            .sorted {
                if $0.byteSize != $1.byteSize { return $0.byteSize > $1.byteSize }
                return $0.name.localizedStandardCompare($1.name) == .orderedAscending
            }
        guard !source.isEmpty, rect.width > 0, rect.height > 0 else { return [] }

        let total = source.reduce(UInt64(0)) { $0 + $1.byteSize }
        guard total > 0 else { return [] }
        let scale = rect.width * rect.height / CGFloat(total)
        var remaining = source.map {
            WorkItem(node: $0, area: max(0.0001, CGFloat($0.byteSize) * scale))
        }
        var x = rect.minX
        var y = rect.minY
        var width = rect.width
        var height = rect.height
        var output: [(node: KiteDirectoryResourceNode, rect: CGRect)] = []

        while !remaining.isEmpty, width > 0.0001, height > 0.0001 {
            let shortSide = min(width, height)
            var row = [remaining.removeFirst()]
            while let candidate = remaining.first {
                let currentRatio = worstAspectRatio(row: row, shortSide: shortSide)
                let candidateRatio = worstAspectRatio(row: row + [candidate], shortSide: shortSide)
                if candidateRatio > currentRatio { break }
                row.append(remaining.removeFirst())
            }

            let rowArea = row.reduce(CGFloat(0)) { $0 + $1.area }
            if width >= height {
                let rowWidth = min(width, rowArea / height)
                var cursorY = y
                for (index, item) in row.enumerated() {
                    let itemHeight: CGFloat
                    if index == row.count - 1 {
                        itemHeight = max(0, y + height - cursorY)
                    } else {
                        itemHeight = rowWidth > 0 ? item.area / rowWidth : 0
                    }
                    output.append((
                        item.node,
                        CGRect(x: x, y: cursorY, width: rowWidth, height: itemHeight)
                    ))
                    cursorY += itemHeight
                }
                x += rowWidth
                width = max(0, width - rowWidth)
            } else {
                let rowHeight = min(height, rowArea / width)
                var cursorX = x
                for (index, item) in row.enumerated() {
                    let itemWidth: CGFloat
                    if index == row.count - 1 {
                        itemWidth = max(0, x + width - cursorX)
                    } else {
                        itemWidth = rowHeight > 0 ? item.area / rowHeight : 0
                    }
                    output.append((
                        item.node,
                        CGRect(x: cursorX, y: y, width: itemWidth, height: rowHeight)
                    ))
                    cursorX += itemWidth
                }
                y += rowHeight
                height = max(0, height - rowHeight)
            }
        }
        return output
    }

    static func maximumAspectRatio(
        nodes: [KiteDirectoryResourceNode],
        in rect: CGRect
    ) -> CGFloat {
        place(nodes: nodes, in: rect)
            .map { placement in
                let width = max(placement.rect.width, 0.0001)
                let height = max(placement.rect.height, 0.0001)
                return max(width / height, height / width)
            }
            .max() ?? 0
    }

    private static func worstAspectRatio(row: [WorkItem], shortSide: CGFloat) -> CGFloat {
        guard !row.isEmpty, shortSide > 0 else { return .infinity }
        let sum = row.reduce(CGFloat(0)) { $0 + $1.area }
        guard sum > 0 else { return .infinity }
        let maxArea = row.map(\.area).max() ?? 0
        let minArea = row.map(\.area).min() ?? 0
        guard minArea > 0 else { return .infinity }
        return max(
            shortSide * shortSide * maxArea / (sum * sum),
            sum * sum / (shortSide * shortSide * minArea)
        )
    }
}

enum KiteDirectoryTreemapLayout {
    static func render(
        root: KiteDirectoryResourceNode,
        focusedNodeID: String,
        mode: KiteDirectoryPropertiesLayoutMode,
        visibleDepth: Int,
        in rect: CGRect
    ) -> KiteDirectoryTreemapRenderModel {
        let focus = root.node(withID: focusedNodeID) ?? root
        switch mode {
        case .squarified:
            return squarified(focus: focus, visibleDepth: visibleDepth, in: rect)
        case .typeColumns:
            return typeColumns(focus: focus, visibleDepth: visibleDepth, in: rect)
        }
    }

    private static func squarified(
        focus: KiteDirectoryResourceNode,
        visibleDepth: Int,
        in rect: CGRect
    ) -> KiteDirectoryTreemapRenderModel {
        let safeRect = rect.standardized
        guard safeRect.width > 0, safeRect.height > 0 else {
            return KiteDirectoryTreemapRenderModel(
                mode: .squarified,
                plotRect: safeRect,
                placements: [],
                columns: [],
                axisTicks: [],
                globalCapacity: max(focus.byteSize, 1)
            )
        }

        var placements: [KiteTreemapPlacement] = [
            KiteTreemapPlacement(
                nodeID: focus.id,
                parentID: nil,
                name: focus.name,
                rect: safeRect,
                depth: 0,
                byteSize: focus.byteSize,
                fileCount: focus.fileCount,
                category: focus.category,
                disposition: focus.disposition,
                hasChildren: focus.hasChildren
            )
        ]
        let maximumDepth = max(1, min(visibleDepth, 8))

        func recurse(_ node: KiteDirectoryResourceNode, rect: CGRect, depth: Int) {
            guard depth < maximumDepth,
                  !node.children.isEmpty,
                  rect.width > 42,
                  rect.height > 30 else { return }
            let header: CGFloat = depth == 0 ? 17 : (rect.height > 90 ? 18 : 13)
            let content = CGRect(
                x: rect.minX + 2,
                y: rect.minY + header,
                width: max(1, rect.width - 4),
                height: max(1, rect.height - header - 4)
            )
            for childPlacement in KiteTreemapSquarifier.place(nodes: node.children, in: content) {
                let child = childPlacement.node
                let childRect = childPlacement.rect
                placements.append(
                    KiteTreemapPlacement(
                        nodeID: child.id,
                        parentID: node.id,
                        name: child.name,
                        rect: childRect,
                        depth: depth + 1,
                        byteSize: child.byteSize,
                        fileCount: child.fileCount,
                        category: child.category,
                        disposition: child.disposition,
                        hasChildren: child.hasChildren
                    )
                )
                recurse(child, rect: childRect, depth: depth + 1)
            }
        }

        recurse(focus, rect: safeRect, depth: 0)
        return KiteDirectoryTreemapRenderModel(
            mode: .squarified,
            plotRect: safeRect,
            placements: placements,
            columns: [],
            axisTicks: [],
            globalCapacity: max(focus.byteSize, 1)
        )
    }

    private static func typeColumns(
        focus: KiteDirectoryResourceNode,
        visibleDepth: Int,
        in rect: CGRect
    ) -> KiteDirectoryTreemapRenderModel {
        let safeRect = rect.standardized
        guard safeRect.width > 0, safeRect.height > 0 else {
            return KiteDirectoryTreemapRenderModel(
                mode: .typeColumns,
                plotRect: safeRect,
                placements: [],
                columns: [],
                axisTicks: [],
                globalCapacity: max(focus.byteSize, 1)
            )
        }

        let axisWidth: CGFloat = min(64, max(48, safeRect.width * 0.1))
        let labelHeight: CGFloat = 22
        let plotRect = CGRect(
            x: safeRect.minX + axisWidth,
            y: safeRect.minY,
            width: max(1, safeRect.width - axisWidth),
            height: max(1, safeRect.height - labelHeight)
        )

        let groups = Dictionary(grouping: focus.children, by: \.category)
            .map { category, nodes in
                (category: category, nodes: nodes, total: nodes.reduce(UInt64(0)) { $0 + $1.byteSize })
            }
            .filter { $0.total > 0 }
            .sorted {
                let lhs = KiteDirectoryResourceCategory.allCases.firstIndex(of: $0.category) ?? 0
                let rhs = KiteDirectoryResourceCategory.allCases.firstIndex(of: $1.category) ?? 0
                return lhs < rhs
            }

        guard !groups.isEmpty else {
            let placement = KiteTreemapPlacement(
                nodeID: focus.id,
                parentID: nil,
                name: focus.name,
                rect: plotRect,
                depth: 0,
                byteSize: focus.byteSize,
                fileCount: focus.fileCount,
                category: focus.category,
                disposition: focus.disposition,
                hasChildren: false
            )
            return KiteDirectoryTreemapRenderModel(
                mode: .typeColumns,
                plotRect: plotRect,
                placements: [placement],
                columns: [],
                axisTicks: axisTicks(maximum: max(focus.byteSize, 1), in: plotRect),
                globalCapacity: max(focus.byteSize, 1)
            )
        }

        let globalMaximum = max(groups.map(\.total).max() ?? 1, 1)
        let gap: CGFloat = 5
        let columnWidth = max(1, (plotRect.width - gap * CGFloat(groups.count - 1)) / CGFloat(groups.count))
        let maximumDepth = max(1, min(visibleDepth, 8))
        var placements: [KiteTreemapPlacement] = []
        var columns: [KiteTreemapColumn] = []

        for (index, group) in groups.enumerated() {
            let ratio = CGFloat(group.total) / CGFloat(globalMaximum)
            let height = max(2, plotRect.height * ratio)
            let columnRect = CGRect(
                x: plotRect.minX + CGFloat(index) * (columnWidth + gap),
                y: plotRect.maxY - height,
                width: columnWidth,
                height: height
            )
            columns.append(KiteTreemapColumn(category: group.category, byteSize: group.total, rect: columnRect))

            func stack(_ node: KiteDirectoryResourceNode, rect: CGRect, depth: Int) {
                let eligible = node.children.filter { $0.byteSize > 0 }
                guard depth < maximumDepth,
                      !eligible.isEmpty,
                      rect.width > 24,
                      rect.height > 14 else { return }
                let header: CGFloat = rect.height > 42 ? 12 : 5
                let stackRect = CGRect(
                    x: rect.minX + 1.5,
                    y: rect.minY + header + 1,
                    width: max(1, rect.width - 3),
                    height: max(1, rect.height - header - 3)
                )
                let total = eligible.reduce(UInt64(0)) { $0 + $1.byteSize }
                guard total > 0 else { return }
                var cursorY = stackRect.minY
                for (childIndex, child) in eligible.enumerated() {
                    let childHeight: CGFloat
                    if childIndex == eligible.count - 1 {
                        childHeight = max(0, stackRect.maxY - cursorY)
                    } else {
                        childHeight = stackRect.height * CGFloat(child.byteSize) / CGFloat(total)
                    }
                    let childRect = CGRect(
                        x: stackRect.minX,
                        y: cursorY,
                        width: stackRect.width,
                        height: max(0.5, childHeight)
                    )
                    placements.append(
                        KiteTreemapPlacement(
                            nodeID: child.id,
                            parentID: node.id,
                            name: child.name,
                            rect: childRect,
                            depth: depth + 1,
                            byteSize: child.byteSize,
                            fileCount: child.fileCount,
                            category: child.category,
                            disposition: child.disposition,
                            hasChildren: child.hasChildren
                        )
                    )
                    stack(child, rect: childRect, depth: depth + 1)
                    cursorY += childHeight
                }
            }

            var childCursorY = columnRect.minY
            for (childIndex, child) in group.nodes.enumerated() {
                let childHeight: CGFloat
                if childIndex == group.nodes.count - 1 {
                    childHeight = max(0, columnRect.maxY - childCursorY)
                } else {
                    childHeight = columnRect.height * CGFloat(child.byteSize) / CGFloat(max(group.total, 1))
                }
                let childRect = CGRect(
                    x: columnRect.minX,
                    y: childCursorY,
                    width: columnRect.width,
                    height: max(0.5, childHeight)
                )
                childCursorY += childHeight
                // The first-level stack is represented by the child node itself;
                // nested stacks keep hierarchy visible inside a type column.
                placements.append(
                    KiteTreemapPlacement(
                        nodeID: child.id,
                        parentID: focus.id,
                        name: child.name,
                        rect: childRect,
                        depth: 1,
                        byteSize: child.byteSize,
                        fileCount: child.fileCount,
                        category: child.category,
                        disposition: child.disposition,
                        hasChildren: child.hasChildren
                    )
                )
                stack(child, rect: childRect, depth: 1)
            }
        }

        return KiteDirectoryTreemapRenderModel(
            mode: .typeColumns,
            plotRect: plotRect,
            placements: placements,
            columns: columns,
            axisTicks: axisTicks(maximum: globalMaximum, in: plotRect),
            globalCapacity: globalMaximum
        )
    }

    private static func axisTicks(maximum: UInt64, in rect: CGRect) -> [KiteTreemapAxisTick] {
        [0.0, 0.25, 0.5, 0.75, 1.0].map { ratio in
            KiteTreemapAxisTick(
                value: UInt64(Double(maximum) * ratio),
                y: rect.maxY - rect.height * CGFloat(ratio)
            )
        }
    }
}

// MARK: - Pointer-centered zoom navigation

struct KiteDirectoryTreemapPointerAnchor: Equatable {
    let normalizedX: Double
    let normalizedY: Double
    let nodeID: String?

    init(point: CGPoint, viewport: CGSize, nodeID: String?) {
        let safeWidth = max(Double(viewport.width), 1)
        let safeHeight = max(Double(viewport.height), 1)
        normalizedX = min(1, max(0, Double(point.x) / safeWidth))
        normalizedY = min(1, max(0, Double(point.y) / safeHeight))
        self.nodeID = nodeID
    }
}

struct KiteDirectoryTreemapNavigationState: Equatable {
    var rootID: String
    var focusID: String
    var selectedID: String
    var zoomLevel: Int = 0
    var pointerAnchor: KiteDirectoryTreemapPointerAnchor?
    var viewportTranslation: CGSize = .zero

    static let baseVisibleDepth = 3
    static let maximumZoomLevel = 5

    init(rootID: String) {
        self.rootID = rootID
        focusID = rootID
        selectedID = rootID
    }

    var visibleDepth: Int {
        min(8, Self.baseVisibleDepth + zoomLevel)
    }

    var zoomScale: Double {
        1 + Double(zoomLevel) * 0.5
    }

    mutating func select(_ nodeID: String) {
        selectedID = nodeID
    }

    mutating func drillDown(_ nodeID: String) {
        focusID = nodeID
        selectedID = nodeID
        viewportTranslation = .zero
    }

    mutating func drillUp(parentID: String?) {
        guard let parentID else { return }
        focusID = parentID
        selectedID = parentID
        viewportTranslation = .zero
    }

    @discardableResult
    mutating func wheelZoom(
        delta: CGFloat,
        pointer: CGPoint,
        viewport: CGSize,
        hitNodeID: String?,
        hitHasChildren: Bool,
        parentID: String?,
        hitRect: CGRect? = nil,
        plotRect: CGRect? = nil
    ) -> Bool {
        let step = delta > 0 ? 1 : (delta < 0 ? -1 : 0)
        guard step != 0 else { return false }
        pointerAnchor = KiteDirectoryTreemapPointerAnchor(
            point: pointer,
            viewport: viewport,
            nodeID: hitNodeID
        )

        if step > 0 {
            guard let hitNodeID, hitNodeID != focusID, hitHasChildren else { return false }
            let targetPlot = plotRect ?? CGRect(origin: .zero, size: viewport)
            if let hitRect, hitRect.width > 0, hitRect.height > 0 {
                let relativeX = min(1, max(0, (pointer.x - hitRect.minX) / hitRect.width))
                let relativeY = min(1, max(0, (pointer.y - hitRect.minY) / hitRect.height))
                let targetPoint = CGPoint(
                    x: targetPlot.minX + relativeX * targetPlot.width,
                    y: targetPlot.minY + relativeY * targetPlot.height
                )
                viewportTranslation = CGSize(
                    width: pointer.x - targetPoint.x,
                    height: pointer.y - targetPoint.y
                )
            } else {
                viewportTranslation = .zero
            }
            focusID = hitNodeID
            selectedID = hitNodeID
            zoomLevel = min(Self.maximumZoomLevel, zoomLevel + 1)
        } else if zoomLevel > 0 {
            zoomLevel -= 1
            viewportTranslation = .zero
        } else {
            guard let parentID else { return false }
            focusID = parentID
            selectedID = parentID
            viewportTranslation = .zero
        }
        return true
    }

    mutating func reset(rootID: String) {
        self.rootID = rootID
        focusID = rootID
        selectedID = rootID
        zoomLevel = 0
        pointerAnchor = nil
        viewportTranslation = .zero
    }
}

// MARK: - Observable window model

@MainActor
final class KiteDirectoryPropertiesModel: ObservableObject {
    let location: KiteDirectoryPropertiesLocation
    let recentLocations: [KiteDirectoryPropertiesLocation]

    @Published private(set) var root: KiteDirectoryResourceNode?
    @Published private(set) var navigation: KiteDirectoryTreemapNavigationState
    @Published var layoutMode: KiteDirectoryPropertiesLayoutMode = .squarified
    @Published private(set) var isLoading = false
    @Published private(set) var scanSummary: String?
    @Published private(set) var errorMessage: String?

    private let scanner: KiteDirectoryPropertiesScanner
    private var scanTask: Task<Void, Never>?
    private var scanWorkerTask: Task<KiteDirectoryPropertiesSnapshot, Error>?
    private var scanGeneration = 0

    init(
        context: KiteDirectoryPropertiesLocationContext,
        scanner: KiteDirectoryPropertiesScanner = .init(),
        initialSnapshot: KiteDirectoryPropertiesSnapshot? = nil
    ) {
        location = context.propertiesLocation
        recentLocations = context.propertiesRecentLocations
        self.scanner = scanner
        navigation = KiteDirectoryTreemapNavigationState(rootID: location.url.path)

        if let initialSnapshot {
            apply(initialSnapshot)
        } else {
            reload()
        }
    }

    var focusedNode: KiteDirectoryResourceNode? {
        guard let root else { return nil }
        return root.node(withID: navigation.focusID) ?? root
    }

    var selectedNode: KiteDirectoryResourceNode? {
        guard let root else { return nil }
        return root.node(withID: navigation.selectedID) ?? focusedNode
    }

    var breadcrumb: [KiteDirectoryResourceNode] {
        guard let root else { return [] }
        return root.path(to: navigation.focusID) ?? [root]
    }

    var selectedDepth: Int {
        max(0, breadcrumb.count - 1)
    }

    var selectionLedger: KiteDirectorySelectionLedger? {
        guard let focusedNode, let selectedNode else { return nil }
        return KiteDirectoryPropertiesTriage.ledger(
            focusedNode: focusedNode,
            selectedNode: selectedNode,
            depth: selectedDepth
        )
    }

    var worthLooking: [KiteDirectoryWorthLookingEntry] {
        guard let focusedNode else { return [] }
        return KiteDirectoryPropertiesTriage.worthLooking(in: focusedNode)
    }

    var totalRecoverableBytes: UInt64 {
        focusedNode?.recoverableBytes ?? 0
    }

    var statusSummary: String {
        guard let focusedNode else { return "正在读取目录…" }
        var parts = [
            KiteDirectoryByteFormatter.string(focusedNode.byteSize),
            "\(focusedNode.fileCount.formatted()) 个文件",
            "\(KiteDirectoryByteFormatter.string(totalRecoverableBytes)) 可恢复"
        ]
        if let scanSummary { parts.append(scanSummary) }
        return parts.joined(separator: " · ")
    }

    func reload() {
        scanTask?.cancel()
        scanWorkerTask?.cancel()
        scanGeneration += 1
        let generation = scanGeneration
        errorMessage = nil
        scanSummary = nil
        isLoading = true
        let directoryURL = location.url
        let scanner = scanner
        let worker = Task.detached(priority: .userInitiated) {
            try scanner.scan(directoryURL: directoryURL)
        }
        scanWorkerTask = worker
        scanTask = Task { [weak self] in
            do {
                let snapshot = try await worker.value
                guard !Task.isCancelled,
                      let self,
                      self.scanGeneration == generation else { return }
                self.apply(snapshot)
                self.scanTask = nil
                self.scanWorkerTask = nil
            } catch is CancellationError {
                guard let self, self.scanGeneration == generation else { return }
                self.scanTask = nil
                self.scanWorkerTask = nil
            } catch {
                guard !Task.isCancelled,
                      let self,
                      self.scanGeneration == generation else { return }
                self.isLoading = false
                self.errorMessage = error.localizedDescription
                self.scanTask = nil
                self.scanWorkerTask = nil
            }
        }
    }

    func cancelScan() {
        scanGeneration += 1
        scanTask?.cancel()
        scanWorkerTask?.cancel()
        scanTask = nil
        scanWorkerTask = nil
        isLoading = false
    }

    func select(nodeID: String) {
        guard root?.node(withID: nodeID) != nil else { return }
        navigation.select(nodeID)
    }

    func drillDown(nodeID: String) {
        guard let node = root?.node(withID: nodeID), node.hasChildren else { return }
        navigation.drillDown(nodeID)
    }

    func drillUp() {
        guard let root else { return }
        let parentID = root.parentID(of: navigation.focusID)
        navigation.drillUp(parentID: parentID)
    }

    func resetZoom() {
        navigation.reset(rootID: root?.id ?? location.url.path)
    }

    func zoomOut() {
        guard let root else { return }
        navigation.viewportTranslation = .zero
        if navigation.zoomLevel > 0 {
            navigation.zoomLevel -= 1
        } else if let parentID = root.parentID(of: navigation.focusID) {
            navigation.drillUp(parentID: parentID)
        }
    }

    func zoomInOnSelection() {
        guard let selectedNode,
              selectedNode.id != navigation.focusID,
              selectedNode.hasChildren else { return }
        navigation.drillDown(selectedNode.id)
        navigation.viewportTranslation = .zero
        navigation.zoomLevel = min(
            KiteDirectoryTreemapNavigationState.maximumZoomLevel,
            navigation.zoomLevel + 1
        )
    }

    func zoom(
        step: Int,
        pointer: CGPoint,
        viewport: CGSize,
        hitNodeID: String?,
        hitRect: CGRect? = nil,
        plotRect: CGRect? = nil
    ) {
        guard let root else { return }
        let hitNode = hitNodeID.flatMap { root.node(withID: $0) }
        _ = navigation.wheelZoom(
            delta: step > 0 ? 1 : -1,
            pointer: pointer,
            viewport: viewport,
            hitNodeID: hitNodeID,
            hitHasChildren: hitNode?.hasChildren == true,
            parentID: root.parentID(of: navigation.focusID),
            hitRect: hitRect,
            plotRect: plotRect
        )
    }

    func zoomInAtCenter(viewport: CGSize) {
        guard let focusedNode, focusedNode.hasChildren else { return }
        let planned = KiteDirectoryTreemapLayout.render(
            root: focusedNode,
            focusedNodeID: focusedNode.id,
            mode: layoutMode,
            visibleDepth: navigation.visibleDepth,
            in: CGRect(origin: .zero, size: viewport)
        )
        let selectedID = navigation.selectedID
        let candidate = planned.placements
            .filter { $0.nodeID != focusedNode.id && $0.hasChildren }
            .min { lhs, rhs in
                if lhs.nodeID == selectedID { return true }
                if rhs.nodeID == selectedID { return false }
                return lhs.byteSize > rhs.byteSize
            }
        let center = CGPoint(x: viewport.width / 2, y: viewport.height / 2)
        zoom(step: 1, pointer: center, viewport: viewport, hitNodeID: candidate?.nodeID)
    }

    func renderModel(in rect: CGRect) -> KiteDirectoryTreemapRenderModel? {
        guard let root else { return nil }
        let render = KiteDirectoryTreemapLayout.render(
            root: root,
            focusedNodeID: navigation.focusID,
            mode: layoutMode,
            visibleDepth: navigation.visibleDepth,
            in: rect
        )
        let offset = navigation.viewportTranslation
        guard offset.width != 0 || offset.height != 0 else { return render }
        return KiteDirectoryTreemapRenderModel(
            mode: render.mode,
            plotRect: render.plotRect,
            placements: render.placements.map {
                KiteTreemapPlacement(
                    nodeID: $0.nodeID,
                    parentID: $0.parentID,
                    name: $0.name,
                    rect: $0.rect.offsetBy(dx: offset.width, dy: offset.height),
                    depth: $0.depth,
                    byteSize: $0.byteSize,
                    fileCount: $0.fileCount,
                    category: $0.category,
                    disposition: $0.disposition,
                    hasChildren: $0.hasChildren
                )
            },
            columns: render.columns.map {
                KiteTreemapColumn(
                    category: $0.category,
                    byteSize: $0.byteSize,
                    rect: $0.rect.offsetBy(dx: offset.width, dy: offset.height)
                )
            },
            axisTicks: render.axisTicks.map {
                KiteTreemapAxisTick(value: $0.value, y: $0.y + offset.height)
            },
            globalCapacity: render.globalCapacity
        )
    }

    func hitTest(_ point: CGPoint, in rect: CGRect) -> KiteTreemapPlacement? {
        renderModel(in: rect)?
            .placements
            .filter { $0.rect.contains(point) }
            .max {
                if $0.depth != $1.depth { return $0.depth < $1.depth }
                return $0.rect.width * $0.rect.height > $1.rect.width * $1.rect.height
            }
    }

    private func apply(_ snapshot: KiteDirectoryPropertiesSnapshot) {
        root = snapshot.root
        navigation = KiteDirectoryTreemapNavigationState(rootID: snapshot.root.id)
        errorMessage = nil
        isLoading = false
        var summary = "已扫描 \(snapshot.scannedEntryCount.formatted()) 项"
        if snapshot.skippedEntryCount > 0 { summary += " · 跳过 \(snapshot.skippedEntryCount.formatted()) 项" }
        if snapshot.isTruncated { summary += " · 已达到扫描上限" }
        scanSummary = summary
    }
}

enum KiteDirectoryByteFormatter {
    static func string(_ bytes: UInt64) -> String {
        let value = Double(bytes)
        if bytes >= 1_073_741_824 {
            return String(format: "%.1f GB", value / 1_073_741_824)
        }
        if bytes >= 1_048_576 {
            let megabytes = value / 1_048_576
            return megabytes >= 10
                ? String(format: "%.0f MB", megabytes)
                : String(format: "%.1f MB", megabytes)
        }
        if bytes >= 1_024 {
            return String(format: "%.0f KB", value / 1_024)
        }
        return "\(bytes) B"
    }
}

// MARK: - Window geometry

enum KiteDirectoryPropertiesWindowGeometry {
    static func frame(
        preferredContentSize: CGSize,
        minimumContentSize: CGSize,
        visibleFrame: CGRect,
        margin: CGFloat = 24
    ) -> CGRect {
        let availableWidth = max(320, visibleFrame.width - margin * 2)
        let availableHeight = max(320, visibleFrame.height - margin * 2)
        let width = min(max(preferredContentSize.width, minimumContentSize.width), availableWidth)
        let height = min(max(preferredContentSize.height, minimumContentSize.height), availableHeight)
        return CGRect(
            x: visibleFrame.midX - width / 2,
            y: visibleFrame.midY - height / 2,
            width: width,
            height: height
        )
    }
}
