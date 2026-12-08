import Foundation
import UniformTypeIdentifiers


enum KiteInspectorOpenRoute: Equatable {
    case browseDirectory
    case document
    case mindmap
    case systemDefault
}

enum KiteInspectorPropertiesRoute: Equatable {
    case fileInspector
    case directoryInspector
}

enum KiteInspectorRouting {
    static func openRoute(path: String, isDirectory: Bool) -> KiteInspectorOpenRoute {
        if isDirectory {
            return .browseDirectory
        }
        let extensionName = URL(fileURLWithPath: path).pathExtension.lowercased()
        if extensionName == "xmind" {
            return .mindmap
        }
        let sourceExtensions: Set<String> = [
            "", "txt", "log", "json", "jsonc", "toml", "yaml", "yml", "xml", "ini",
            "conf", "cfg", "properties", "env", "csv", "tsv", "svg", "md", "markdown",
            "mdx", "mk", "rs", "py", "pyw", "js", "mjs", "cjs", "jsx", "ts", "tsx",
            "html", "htm", "css", "scss", "less", "c", "h", "cc", "cpp", "cxx", "hpp",
            "hxx", "cs", "java", "go", "kt", "kts", "sh", "bash", "zsh", "bat", "cmd",
            "ps1", "psm1", "psd1", "sql", "swift", "lua", "rb", "php", "proto", "cmake",
            "diff", "patch"
        ]
        return sourceExtensions.contains(extensionName) ? .document : .systemDefault
    }

    static func propertiesRoute(isDirectory: Bool) -> KiteInspectorPropertiesRoute {
        isDirectory ? .directoryInspector : .fileInspector
    }
}

enum KiteInspectorActionPolicy {
    static let buttonSize: CGFloat = 28
    static let buttonSpacing: CGFloat = 6
    static let centered = true
}

struct KiteInspectorMetadata: Equatable, Sendable {
    let path: String
    let name: String
    let typeDescription: String
    let sizeBytes: UInt64?
    let createdAt: Date?
    let modifiedAt: Date?
    let location: String
    let encoding: String
}

enum KiteInspectorMetadataReader {
    private static let maximumEncodingProbeBytes = 65_536
    private static let textExtensions: Set<String> = [
        "", "txt", "log", "json", "jsonc", "toml", "yaml", "yml", "xml", "ini", "conf",
        "cfg", "properties", "env", "csv", "tsv", "svg", "md", "markdown", "mdx", "mk",
        "rs", "py", "pyw", "js", "mjs", "cjs", "jsx", "ts", "tsx", "html", "htm",
        "css", "scss", "less", "c", "h", "cc", "cpp", "cxx", "hpp", "hxx", "cs",
        "java", "go", "kt", "kts", "sh", "bash", "zsh", "bat", "cmd", "ps1", "psm1",
        "psd1", "sql", "swift", "lua", "rb", "php", "proto", "cmake", "diff", "patch"
    ]

    static func read(
        path: String,
        isDirectory: Bool,
        fallbackKind: String,
        fallbackSize: UInt64,
        fallbackModifiedUnixMs: Int64?
    ) -> KiteInspectorMetadata {
        let url = URL(fileURLWithPath: path).standardizedFileURL
        let values = try? url.resourceValues(forKeys: [
            .isDirectoryKey,
            .fileSizeKey,
            .creationDateKey,
            .contentModificationDateKey,
            .localizedTypeDescriptionKey,
            .contentTypeKey
        ])
        let directory = values?.isDirectory ?? isDirectory
        let name = url.lastPathComponent.isEmpty ? path : url.lastPathComponent
        let typeDescription = values?.localizedTypeDescription?.trimmingCharacters(
            in: .whitespacesAndNewlines
        ).nilIfEmpty ?? fallbackKind
        let size = directory
            ? nil
            : values?.fileSize.map(UInt64.init) ?? fallbackSize
        let modifiedAt = values?.contentModificationDate
            ?? fallbackModifiedUnixMs.map {
                Date(timeIntervalSince1970: TimeInterval($0) / 1_000)
            }
        let location = url.deletingLastPathComponent().path
        return KiteInspectorMetadata(
            path: path,
            name: name,
            typeDescription: typeDescription,
            sizeBytes: size,
            createdAt: values?.creationDate,
            modifiedAt: modifiedAt,
            location: location,
            encoding: directory
                ? "—"
                : encoding(for: url, contentType: values?.contentType)
        )
    }

    static func encoding(for url: URL, contentType: UTType? = nil) -> String {
        guard let probe = readProbe(url) else { return "—" }
        if probe.isEmpty {
            return isTextLike(url: url, contentType: contentType) ? "UTF-8" : "二进制"
        }
        if probe.starts(with: [0xEF, 0xBB, 0xBF]) {
            return "UTF-8 with BOM"
        }
        if probe.starts(with: [0xFF, 0xFE]) {
            return "UTF-16 LE"
        }
        if probe.starts(with: [0xFE, 0xFF]) {
            return "UTF-16 BE"
        }
        guard isTextLike(url: url, contentType: contentType) else {
            return "二进制"
        }
        let utf8Probe = utf8Prefix(from: probe)
        if !utf8Probe.contains(0),
           String(data: utf8Probe, encoding: .utf8) != nil {
            return "UTF-8"
        }

        var converted: NSString?
        var usedLossyConversion = ObjCBool(false)
        let rawEncoding = NSString.stringEncoding(
            for: probe,
            encodingOptions: nil,
            convertedString: &converted,
            usedLossyConversion: &usedLossyConversion
        )
        guard rawEncoding != 0, converted != nil else { return "未知" }
        return encodingLabel(String.Encoding(rawValue: rawEncoding))
    }

    private static func readProbe(_ url: URL) -> Data? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        return try? handle.read(upToCount: maximumEncodingProbeBytes)
    }

    private static func utf8Prefix(from data: Data) -> Data {
        guard data.count > 1 else { return data }
        var end = data.endIndex
        var continuationCount = 0
        while end > data.startIndex, continuationCount < 4 {
            let byte = data[data.index(before: end)]
            guard byte & 0b1100_0000 == 0b1000_0000 else { break }
            continuationCount += 1
            end = data.index(before: end)
        }
        return data.prefix(upTo: end)
    }

    private static func isTextLike(url: URL, contentType: UTType?) -> Bool {
        if let contentType, contentType.conforms(to: .text) {
            return true
        }
        return textExtensions.contains(url.pathExtension.lowercased())
    }

    private static func encodingLabel(_ encoding: String.Encoding) -> String {
        switch encoding {
        case .utf8: return "UTF-8"
        case .ascii: return "ASCII"
        case .utf16: return "UTF-16"
        case .utf16LittleEndian: return "UTF-16 LE"
        case .utf16BigEndian: return "UTF-16 BE"
        case .isoLatin1: return "ISO-8859-1"
        case .macOSRoman: return "macOS Roman"
        case .shiftJIS: return "Shift-JIS"
        case .windowsCP1252: return "Windows-1252"
        default:
            switch encoding.rawValue {
            case 0x8000_0632: return "GB18030"
            case 0x8000_0633: return "Big5"
            default: return "Text"
            }
        }
    }
}

enum KiteInspectorMetadataFormatter {
    static func size(_ bytes: UInt64?) -> String {
        guard let bytes else { return "—" }
        return ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }

    static func date(_ date: Date?) -> String {
        guard let date else { return "—" }
        return date.formatted(date: .abbreviated, time: .shortened)
    }

    static func location(for path: String) -> String {
        URL(fileURLWithPath: path).deletingLastPathComponent().path
    }
}

private extension String {
    var nilIfEmpty: String? {
        isEmpty ? nil : self
    }
}
