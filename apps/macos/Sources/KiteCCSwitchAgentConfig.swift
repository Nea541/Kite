import CryptoKit
import Foundation

struct KiteCCSwitchCodexModel: Identifiable, Equatable, Sendable {
    let id: String
    let displayName: String
}

struct KiteCCSwitchCodexConfiguration: Equatable, Sendable {
    let providerID: String
    let providerName: String
    let modelID: String
    let modelDisplayName: String
    let models: [KiteCCSwitchCodexModel]
    let runtimeHome: String
    let fingerprint: String

    var mappingLabel: String {
        modelDisplayName.isEmpty ? providerName : "Codex · \(modelDisplayName)"
    }

    static func load(
        codexHome: URL = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent(".codex", isDirectory: true),
        runtimeHome: URL = defaultRuntimeHome()
    ) throws -> KiteCCSwitchCodexConfiguration {
        let configURL = codexHome.appendingPathComponent("config.toml")
        guard FileManager.default.fileExists(atPath: configURL.path) else {
            throw KiteCCSwitchAgentConfigError.missingConfig(configURL.path)
        }

        let configText = try String(contentsOf: configURL, encoding: .utf8)
        let parsed = try KiteCCSwitchTomlParser.parse(configText)
        guard let modelID = parsed.topLevel["model"]?.nonEmpty else {
            throw KiteCCSwitchAgentConfigError.missingModel(configURL.path)
        }
        let providerID = parsed.topLevel["model_provider"]?.nonEmpty ?? "custom"
        let providerSection = parsed.sections["model_providers.\(providerID)"] ?? [:]
        let providerName = providerSection["name"]?.nonEmpty ?? providerID

        let catalogPath = parsed.topLevel["model_catalog_json"]?.nonEmpty
        let catalogURL = catalogPath.map {
            resolvePath($0, relativeTo: codexHome)
        }
        let sanitizedCatalogData: Data?
        if let catalogURL,
           FileManager.default.fileExists(atPath: catalogURL.path) {
            let data = try Data(contentsOf: catalogURL)
            sanitizedCatalogData = try sanitizeModelCatalog(data)
        } else {
            sanitizedCatalogData = nil
        }

        let models = sanitizedCatalogData.flatMap(parseModels) ?? []
        let modelDisplayName = models.first(where: { $0.id == modelID })?.displayName ?? modelID
        let catalogFileName = catalogURL?.lastPathComponent.nonEmpty ?? "cc-switch-model-catalog.json"
        let runtimeConfigText = rewriteCatalogPath(configText, fileName: catalogFileName)
        try prepareRuntimeHome(
            runtimeHome: runtimeHome,
            configText: runtimeConfigText,
            catalogFileName: catalogFileName,
            catalogData: sanitizedCatalogData,
            sourceCodexHome: codexHome
        )

        var fingerprintInput = Data(runtimeConfigText.utf8)
        if let sanitizedCatalogData {
            fingerprintInput.append(sanitizedCatalogData)
        }
        let fingerprint = SHA256.hash(data: fingerprintInput)
            .map { String(format: "%02x", $0) }
            .joined()

        return KiteCCSwitchCodexConfiguration(
            providerID: providerID,
            providerName: providerName,
            modelID: modelID,
            modelDisplayName: modelDisplayName,
            models: models,
            runtimeHome: runtimeHome.path,
            fingerprint: fingerprint
        )
    }

    static func defaultRuntimeHome() -> URL {
        let support = FileManager.default.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        ).first ?? FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support", isDirectory: true)
        return support
            .appendingPathComponent("Kite", isDirectory: true)
            .appendingPathComponent("agent-runtime", isDirectory: true)
            .appendingPathComponent("cc-switch-codex", isDirectory: true)
    }

    private static func prepareRuntimeHome(
        runtimeHome: URL,
        configText: String,
        catalogFileName: String,
        catalogData: Data?,
        sourceCodexHome: URL
    ) throws {
        let fileManager = FileManager.default
        try fileManager.createDirectory(
            at: runtimeHome,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        try? fileManager.setAttributes(
            [.posixPermissions: 0o700],
            ofItemAtPath: runtimeHome.path
        )

        let configData = Data(configText.utf8)
        let fingerprintInput = catalogData.map { configData + $0 } ?? configData
        let fingerprint = SHA256.hash(data: fingerprintInput)
            .map { String(format: "%02x", $0) }
            .joined()
        let markerURL = runtimeHome.appendingPathComponent(".kite-config-sha256")
        let currentMarker = try? String(contentsOf: markerURL, encoding: .utf8)
        let catalogURL = runtimeHome.appendingPathComponent(catalogFileName)

        if currentMarker != fingerprint || !fileManager.fileExists(atPath: catalogURL.path) {
            try writePrivate(configData, to: runtimeHome.appendingPathComponent("config.toml"))
            if let catalogData {
                try writePrivate(catalogData, to: catalogURL)
            }
            try writePrivate(Data(fingerprint.utf8), to: markerURL)
        }

        let authURL = sourceCodexHome.appendingPathComponent("auth.json")
        let runtimeAuthURL = runtimeHome.appendingPathComponent("auth.json")
        if fileManager.fileExists(atPath: authURL.path) {
            try? fileManager.removeItem(at: runtimeAuthURL)
            try fileManager.copyItem(at: authURL, to: runtimeAuthURL)
            try? fileManager.setAttributes([.posixPermissions: 0o600], ofItemAtPath: runtimeAuthURL.path)
        }
    }

    private static func writePrivate(_ data: Data, to url: URL) throws {
        try data.write(to: url, options: .atomic)
        try? FileManager.default.setAttributes(
            [.posixPermissions: 0o600],
            ofItemAtPath: url.path
        )
    }

    private static func resolvePath(_ raw: String, relativeTo home: URL) -> URL {
        let expanded = (raw as NSString).expandingTildeInPath
        if expanded.hasPrefix("/") {
            return URL(fileURLWithPath: expanded)
        }
        return home.appendingPathComponent(expanded)
    }

    private static func rewriteCatalogPath(_ configText: String, fileName: String) -> String {
        let lines = configText.components(separatedBy: .newlines)
        var replaced = false
        let output = lines.map { line -> String in
            let assignment = KiteCCSwitchTomlParser.assignment(from: line)
            guard assignment?.key == "model_catalog_json" else { return line }
            replaced = true
            return "model_catalog_json = \"\(escapeTomlString(fileName))\""
        }
        if !replaced {
            return "model_catalog_json = \"\(escapeTomlString(fileName))\"\n" + output.joined(separator: "\n")
        }
        return output.joined(separator: "\n")
    }

    private static func escapeTomlString(_ value: String) -> String {
        value
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
    }

    private static func sanitizeModelCatalog(_ data: Data) throws -> Data {
        let object = try JSONSerialization.jsonObject(with: data)
        let sanitized = sanitizeJSON(object, reasoningContext: false)
        return try JSONSerialization.data(
            withJSONObject: sanitized,
            options: [.prettyPrinted, .sortedKeys]
        )
    }

    private static func sanitizeJSON(_ value: Any, reasoningContext: Bool) -> Any {
        if let dictionary = value as? [String: Any] {
            var result: [String: Any] = [:]
            for (key, child) in dictionary {
                let isReasoning = reasoningContext || key.lowercased().contains("reasoning")
                if isReasoning, key.lowercased() == "effort", (child as? String) == "max" {
                    result[key] = "xhigh"
                } else {
                    result[key] = sanitizeJSON(child, reasoningContext: isReasoning)
                }
            }
            return result
        }
        if let array = value as? [Any] {
            return array.compactMap { child -> Any? in
                if reasoningContext, let string = child as? String, string == "max" {
                    return nil
                }
                if reasoningContext,
                   let dictionary = child as? [String: Any],
                   (dictionary["effort"] as? String) == "max" {
                    return nil
                }
                return sanitizeJSON(child, reasoningContext: reasoningContext)
            }
        }
        if reasoningContext, let string = value as? String, string == "max" {
            return "xhigh"
        }
        return value
    }

    private static func parseModels(_ data: Data) -> [KiteCCSwitchCodexModel] {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let rawModels = root["models"] as? [[String: Any]] else {
            return []
        }
        var seen = Set<String>()
        return rawModels.compactMap { item in
            let id = (item["slug"] as? String)
                ?? (item["model"] as? String)
                ?? (item["id"] as? String)
            guard let id = id?.nonEmpty, seen.insert(id).inserted else { return nil }
            let displayName = (item["display_name"] as? String)
                ?? (item["displayName"] as? String)
                ?? id
            return KiteCCSwitchCodexModel(id: id, displayName: displayName)
        }
    }
}

enum KiteCCSwitchAgentConfigError: LocalizedError {
    case missingConfig(String)
    case missingModel(String)

    var errorDescription: String? {
        switch self {
        case .missingConfig(let path):
            return "找不到 CC Switch Codex 配置：\(path)"
        case .missingModel(let path):
            return "CC Switch Codex 配置缺少 model：\(path)"
        }
    }
}

private struct KiteCCSwitchTomlDocument {
    var topLevel: [String: String] = [:]
    var sections: [String: [String: String]] = [:]
}

private enum KiteCCSwitchTomlParser {
    static func parse(_ text: String) throws -> KiteCCSwitchTomlDocument {
        var document = KiteCCSwitchTomlDocument()
        var section: String?
        for rawLine in text.components(separatedBy: .newlines) {
            let line = stripComment(rawLine).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { continue }
            if line.hasPrefix("["), line.hasSuffix("]") {
                let name = String(line.dropFirst().dropLast())
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                section = name
                document.sections[name] = document.sections[name] ?? [:]
                continue
            }
            guard let assignment = assignment(from: line) else { continue }
            if let section {
                document.sections[section, default: [:]][assignment.key] = assignment.value
            } else {
                document.topLevel[assignment.key] = assignment.value
            }
        }
        return document
    }

    static func assignment(from rawLine: String) -> (key: String, value: String)? {
        let line = stripComment(rawLine).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !line.isEmpty,
              !line.hasPrefix("["),
              let separator = line.firstIndex(of: "=") else {
            return nil
        }
        let key = String(line[..<separator]).trimmingCharacters(in: .whitespacesAndNewlines)
        let rawValue = String(line[line.index(after: separator)...])
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return nil }
        return (key, unquote(rawValue))
    }

    private static func stripComment(_ line: String) -> String {
        var quote: Character?
        var escaped = false
        for index in line.indices {
            let character = line[index]
            if escaped {
                escaped = false
                continue
            }
            if character == "\\", quote == "\"" {
                escaped = true
                continue
            }
            if character == "\"" || character == "'" {
                if quote == character {
                    quote = nil
                } else if quote == nil {
                    quote = character
                }
                continue
            }
            if character == "#", quote == nil {
                return String(line[..<index])
            }
        }
        return line
    }

    private static func unquote(_ value: String) -> String {
        guard value.count >= 2 else { return value }
        if value.first == "\"", value.last == "\"" {
            let inner = String(value.dropFirst().dropLast())
            return inner
                .replacingOccurrences(of: "\\\"", with: "\"")
                .replacingOccurrences(of: "\\\\", with: "\\")
        }
        if value.first == "'", value.last == "'" {
            return String(value.dropFirst().dropLast())
        }
        return value
    }
}

private extension String {
    var nonEmpty: String? {
        let value = trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }
}
