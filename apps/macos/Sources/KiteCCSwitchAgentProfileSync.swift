import Foundation

@MainActor
enum KiteCCSwitchAgentProfileSync {
    static func synchronize(core: KiteCore) -> KiteCCSwitchCodexConfiguration? {
        guard let configuration = try? KiteCCSwitchCodexConfiguration.load() else {
            return nil
        }

        let snapshot = core.agentConfig()
        guard let base = snapshot.profiles.first(where: isCodexProfile)
            ?? core.agentPresetProfile(presetId: "codex-acp") else {
            return configuration
        }

        var environment = base.environment.filter {
            $0.name.caseInsensitiveCompare("CODEX_HOME") != .orderedSame
        }
        environment.append(AgentEnvironmentVariable(
            name: "CODEX_HOME",
            value: configuration.runtimeHome
        ))

        let updated = AgentProfile(
            id: base.id,
            name: base.name,
            transport: base.transport,
            executable: base.executable,
            endpoint: base.endpoint,
            arguments: base.arguments,
            environment: environment,
            model: configuration.modelID,
            workingDirectory: base.workingDirectory,
            permission: base.permission,
            timeoutSeconds: base.timeoutSeconds,
            outputLimitBytes: base.outputLimitBytes,
            credentialRef: base.credentialRef,
            credentialEnvVar: base.credentialEnvVar,
            capabilities: base.capabilities
        )

        if updated != base {
            _ = try? core.saveAgentProfile(
                profile: updated,
                credential: nil,
                clearCredential: false
            )
        }
        if snapshot.defaultProfileId != updated.id {
            _ = try? core.setDefaultAgentProfile(profileId: updated.id)
        }
        return configuration
    }

    private static func isCodexProfile(_ profile: AgentProfile) -> Bool {
        if profile.id.caseInsensitiveCompare("codex-acp") == .orderedSame {
            return true
        }
        let executable = URL(fileURLWithPath: profile.executable ?? "").lastPathComponent
        return executable.caseInsensitiveCompare("codex-acp") == .orderedSame
            || (profile.name.localizedCaseInsensitiveContains("codex")
                && profile.transport == .acpStdio)
    }
}
