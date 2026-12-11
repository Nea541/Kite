import Foundation

enum KiteDocumentWindowPath {
    /// The single identity used by Document window lookup, switching, and cleanup.
    static func canonical(_ path: String, relativeTo baseDirectory: String? = nil) -> String {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }

        let expanded = (trimmed as NSString).expandingTildeInPath
        let url: URL
        if expanded.hasPrefix("/") {
            url = URL(fileURLWithPath: expanded)
        } else if let baseDirectory, !baseDirectory.isEmpty {
            url = URL(fileURLWithPath: baseDirectory, isDirectory: true)
                .appendingPathComponent(expanded)
        } else {
            url = URL(fileURLWithPath: expanded)
        }
        return url.standardizedFileURL.resolvingSymlinksInPath().path
    }
}

/// Path-keyed window registry with one canonical entry per file, including symlink aliases.
struct KiteDocumentWindowRegistry<Value> {
    private var storage: [String: Value] = [:]

    var count: Int { storage.count }
    var allValues: [Value] { Array(storage.values) }
    var registeredPaths: Set<String> { Set(storage.keys) }

    func value(for path: String) -> Value? {
        guard let key = registryKey(for: path) else { return nil }
        return storage[key]
    }

    @discardableResult
    mutating func register(_ value: Value, for path: String) -> Value? {
        guard let key = registryKey(for: path) else { return nil }
        return storage.updateValue(value, forKey: key)
    }

    @discardableResult
    mutating func remove(
        for path: String,
        where shouldRemove: (Value) -> Bool
    ) -> Value? {
        guard let key = registryKey(for: path),
              let value = storage[key],
              shouldRemove(value) else {
            return nil
        }
        storage.removeValue(forKey: key)
        return value
    }

    private func registryKey(for path: String) -> String? {
        let key = KiteDocumentWindowPath.canonical(path)
        return key.isEmpty ? nil : key
    }
}

enum KiteDocumentViewMode: String, CaseIterable, Identifiable {
    case source
    case live
    case split
    case preview

    var id: Self { self }

    var title: String {
        switch self {
        case .source: return "源码"
        case .live: return "实时"
        case .split: return "分栏"
        case .preview: return "预览"
        }
    }

    var systemImage: String {
        switch self {
        case .source: return "chevron.left.forwardslash.chevron.right"
        case .live: return "pencil.line"
        case .split: return "rectangle.split.2x1"
        case .preview: return "eye"
        }
    }
}

enum KiteDocumentContentPane: String, Hashable {
    case source
    case live
    case preview
}

enum KiteDocumentModePolicy {
    static func panes(for mode: KiteDocumentViewMode) -> [KiteDocumentContentPane] {
        switch mode {
        case .source: return [.source]
        case .live: return [.live]
        case .split: return [.source, .preview]
        case .preview: return [.preview]
        }
    }

    static func normalizedMode(
        _ mode: KiteDocumentViewMode,
        isMarkdown: Bool
    ) -> KiteDocumentViewMode {
        isMarkdown ? mode : .source
    }

    static func allowsEditing(mode: KiteDocumentViewMode, isReadOnly: Bool) -> Bool {
        !isReadOnly && mode != .preview
    }
}

enum KiteMarkdownFormattingCommand: String, CaseIterable, Identifiable {
    case bold
    case italic
    case heading
    case inlineCode
    case link
    case bulletList
    case numberedList
    case blockquote
    case taskList
    case table

    var id: Self { self }

    var title: String {
        switch self {
        case .bold: return "粗体"
        case .italic: return "斜体"
        case .heading: return "二级标题"
        case .inlineCode: return "行内代码"
        case .link: return "链接"
        case .bulletList: return "无序列表"
        case .numberedList: return "有序列表"
        case .blockquote: return "引用"
        case .taskList: return "任务"
        case .table: return "表格"
        }
    }

    var systemImage: String {
        switch self {
        case .bold: return "bold"
        case .italic: return "italic"
        case .heading: return "textformat.size"
        case .inlineCode: return "chevron.left.forwardslash.chevron.right"
        case .link: return "link"
        case .bulletList: return "list.bullet"
        case .numberedList: return "list.number"
        case .blockquote: return "text.quote"
        case .taskList: return "checklist"
        case .table: return "tablecells"
        }
    }
}

struct KiteMarkdownFrontmatter: Equatable {
    let raw: String
    let body: String
}

struct KiteMarkdownOutlineItem: Identifiable, Equatable {
    let level: Int
    let title: String
    let line: Int

    var id: String { "\(line):\(level):\(title)" }
}

struct KiteMarkdownStatistics: Equatable {
    let characters: Int
    let words: Int
    let lines: Int
    let headings: Int
    let tasks: Int
    let readingMinutes: Int

    static let empty = KiteMarkdownStatistics(
        characters: 0,
        words: 0,
        lines: 1,
        headings: 0,
        tasks: 0,
        readingMinutes: 1
    )
}

enum KiteMarkdownDocumentAnalysis {
    private static let frontmatterExpression = try! NSRegularExpression(
        pattern: "\\A---[\\t ]*\\r?\\n([\\s\\S]*?)\\r?\\n---[\\t ]*(?:\\r?\\n|\\z)",
        options: []
    )
    private static let taskExpression = try! NSRegularExpression(
        pattern: "(?m)^[\\t ]*[-*+][\\t ]+\\[[ xX]\\]",
        options: []
    )

    static func splitFrontmatter(_ source: String) -> KiteMarkdownFrontmatter? {
        let range = NSRange(source.startIndex..<source.endIndex, in: source)
        guard let match = frontmatterExpression.firstMatch(in: source, range: range),
              let rawRange = Range(match.range, in: source) else {
            return nil
        }
        return KiteMarkdownFrontmatter(
            raw: String(source[rawRange]),
            body: String(source[rawRange.upperBound...])
        )
    }

    static func outline(from source: String) -> [KiteMarkdownOutlineItem] {
        var result: [KiteMarkdownOutlineItem] = []
        var inFence = false
        var fenceMarker: String?
        let frontmatter = splitFrontmatter(source)
        let content = frontmatter?.body ?? source
        let lineOffset = frontmatter?.raw.reduce(into: 0) { count, character in
            if character == "\n" { count += 1 }
        } ?? 0

        for (offset, line) in content.split(
            separator: "\n",
            omittingEmptySubsequences: false
        ).enumerated() {
            let value = String(line).trimmingCharacters(in: .whitespacesAndNewlines)
            if let marker = fenceMarker {
                if value.hasPrefix(marker) {
                    inFence = false
                    fenceMarker = nil
                }
                continue
            }
            if value.hasPrefix("```") || value.hasPrefix("~~~") {
                inFence = true
                fenceMarker = String(value.prefix(3))
                continue
            }
            guard !inFence,
                  let level = headingLevel(in: value) else {
                continue
            }
            let title = value.drop { $0 == "#" }
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .replacingOccurrences(
                    of: "\\s+#+\\s*$",
                    with: "",
                    options: .regularExpression
                )
            guard !title.isEmpty else { continue }
            result.append(KiteMarkdownOutlineItem(
                level: level,
                title: title,
                line: lineOffset + offset + 1
            ))
        }
        return result
    }

    static func statistics(from source: String) -> KiteMarkdownStatistics {
        let lines = source.split(separator: "\n", omittingEmptySubsequences: false).count
        let words = source.split(whereSeparator: \.isWhitespace).count
        let content = splitFrontmatter(source)?.body ?? source
        let range = NSRange(content.startIndex..<content.endIndex, in: content)
        let tasks = taskExpression.numberOfMatches(in: content, range: range)
        let headings = outline(from: source).count
        return KiteMarkdownStatistics(
            characters: source.count,
            words: words,
            lines: max(lines, 1),
            headings: headings,
            tasks: tasks,
            readingMinutes: words == 0 ? 1 : max(1, Int(ceil(Double(words) / 220.0)))
        )
    }

    static func escapedMarkdown(_ value: String) -> String {
        let characters = CharacterSet(charactersIn: "\\`*_{}[]<>()#+-.!|")
        return value.unicodeScalars.reduce(into: "") { result, scalar in
            if characters.contains(scalar) {
                result.append("\\")
            }
            result.unicodeScalars.append(scalar)
        }
    }

    private static func headingLevel(in value: String) -> Int? {
        let hashes = value.prefix { $0 == "#" }
        guard (1...6).contains(hashes.count),
              value.dropFirst(hashes.count).first?.isWhitespace == true else {
            return nil
        }
        return hashes.count
    }
}
