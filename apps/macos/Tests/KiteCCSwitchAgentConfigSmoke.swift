import Foundation

@main
struct KiteCCSwitchAgentConfigSmoke {
    static func main() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("kite-ccswitch-config-\(UUID().uuidString)", isDirectory: true)
        let codexHome = root.appendingPathComponent("codex", isDirectory: true)
        let runtimeHome = root.appendingPathComponent("runtime", isDirectory: true)
        try FileManager.default.createDirectory(at: codexHome, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let config = """
        model_provider = "custom"
        model = "deepseek-flash"
        model_reasoning_effort = "high"
        model_catalog_json = "cc-switch-model-catalog.json"

        [model_providers.custom]
        name = "My Codex-dp"
        base_url = "http://example.invalid/v1"
        wire_api = "responses"
        """
        try config.write(
            to: codexHome.appendingPathComponent("config.toml"),
            atomically: true,
            encoding: .utf8
        )
        let catalog = """
        {
          "models": [
            {
              "slug": "deepseek-flash",
              "display_name": "deepseek-flash",
              "supported_reasoning_levels": [
                {"effort": "low", "description": "Low"},
                {"effort": "high", "description": "High"},
                {"effort": "max", "description": "Max"}
              ],
              "reasoningLevels": ["low", "high", "max"]
            }
          ]
        }
        """
        try catalog.write(
            to: codexHome.appendingPathComponent("cc-switch-model-catalog.json"),
            atomically: true,
            encoding: .utf8
        )

        let loaded = try KiteCCSwitchCodexConfiguration.load(
            codexHome: codexHome,
            runtimeHome: runtimeHome
        )
        precondition(loaded.providerID == "custom")
        precondition(loaded.providerName == "My Codex-dp")
        precondition(loaded.modelID == "deepseek-flash")
        precondition(loaded.modelDisplayName == "deepseek-flash")
        precondition(loaded.mappingLabel == "Codex · deepseek-flash")
        precondition(loaded.models.map(\.id) == ["deepseek-flash"])

        let sanitized = try String(
            contentsOf: runtimeHome.appendingPathComponent("cc-switch-model-catalog.json"),
            encoding: .utf8
        )
        precondition(!sanitized.contains("\"max\""))
        let runtimeConfig = try String(
            contentsOf: runtimeHome.appendingPathComponent("config.toml"),
            encoding: .utf8
        )
        precondition(runtimeConfig.contains("model = \"deepseek-flash\""))
        precondition(runtimeConfig.contains("model_catalog_json = \"cc-switch-model-catalog.json\""))

        let runtimeAttributes = try FileManager.default.attributesOfItem(atPath: runtimeHome.path)
        precondition((runtimeAttributes[.posixPermissions] as? NSNumber)?.intValue == 0o700)
        let configAttributes = try FileManager.default.attributesOfItem(
            atPath: runtimeHome.appendingPathComponent("config.toml").path
        )
        precondition((configAttributes[.posixPermissions] as? NSNumber)?.intValue == 0o600)

        print("KiteCCSwitchAgentConfigSmoke passed")
    }
}
