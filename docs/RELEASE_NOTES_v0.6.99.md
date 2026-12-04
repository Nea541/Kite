# Kite v0.6.99

## Capability contract release gate

- Add a machine-readable UI boundary exception registry covering every retained fingerprint with category, owner, reason, acceptance method, release-blocking status, and owning issue.
- Expand Core CI to run CLI, MCP, FFI, Workbench, Session, contract-snapshot, and Agent redaction tests against the same Core API registry.
- Refuse contract snapshot writes in CI; snapshots must be reviewed and regenerated locally before a deliberate version bump.
- Add release-readiness audits for release-blocking UI exceptions, release-blocking capability matrix rows, and open `parity:required` pull requests.
- Add explicit performance regression gates: 50% p95 ratio or explicit per-scenario absolute p95 budgets against the committed CI baselines, plus startup ratio and absolute p95 budgets.
- Publish a Windows/macOS capability matrix that distinguishes migrated capability paths from direct UI domain access.

## Migrated capabilities

- Files copy/move/delete/rename and operation status/cancel use `files_*` capability IDs on Windows and macOS.
- Search, settings, sessions, navigation, window state, archive, preview/document, Workbench/EditorProvider routing, updater, and the currently supported Git/SVN operations use shared Core capabilities.
- CLI and MCP expose the same registry snapshot as the UI clients; no second business implementation is introduced by this release.

## Release blockers

Windows release-blocking UI business-debt is now zero (#352); advanced Windows Git remote/clone operations and Agent review parse/audit/permission handling are centralized in `windows_capability_ui` adapters without adding Windows exceptions. The v0.6.99 release gate is still **not ready** because macOS remains blocked:

- macOS advanced Git/SVN, Agent session/profile/settings/review, filesystem/context-menu, Mindmap, preview/document, updater, and platform-integration paths still retain direct domain or FFI calls. Tracking: #251, #275, #276, and #277.

The UI boundary audit currently classifies 160 baseline fingerprints / 191 calls as:

- 34 UI-only fingerprints / 51 calls.
- 20 system-native fingerprints / 24 calls.
- 106 release-blocking business-debt fingerprints / 116 calls (all macOS).

The migration matrix still contains macOS release-blocking rows. This release note must not be read as a claim that #275, #276, or #277 can be closed.

## Verification and manual acceptance

- Core CI covers formatting, Clippy, privacy scanning, feature matrix, UI boundary audit, contract snapshot, CLI, MCP, FFI, Workbench, Session, archive, files, document, search, settings, VCS, updater, Agent fixture/session, and Agent redaction.
- PR performance workflows audit both platforms against committed CI baselines through `scripts/performance/gate-policy.json`; the release performance workflow reuses the same policy with `--fail-on-regression`, credible 50% p95 ratios, platform-scoped absolute budgets, and minimum sample checks.
- Windows full GPUI test/build and macOS `apps/macos/verify.sh` remain release-build gates.
- Physical macOS acceptance still needs updater app replacement, Gatekeeper, rollback, and post-restart journal validation.
- Windows physical acceptance still needs WPD/MTP device paths, native file pickers/dialogs, context menus, and drag/upload smoke on target hardware.
- Performance results remain runner-specific; they are regression evidence, not cross-platform scores.

## Known limitations

- The UI boundary checker is static and symbol-based; code review remains required for indirect dispatch and dynamic invocation.
- The performance threshold uses explicit CI-baseline ratios because hosted-runner noise cannot be eliminated; high-variance scenarios must be rerun before a release decision.
- Some platform integrations are system-native exceptions and intentionally do not expose CLI/MCP semantics.

## Install

- Windows: use `Kite-v0.6.99-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.99-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
