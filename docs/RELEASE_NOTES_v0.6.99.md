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

The v0.6.99 release gate is currently **not ready** until the following release-blocking exceptions are resolved:

- Advanced Git/SVN operations that still call domain APIs directly: branch/tag/worktree, stash/reset/revert/cherry-pick, rebase, remote management, advanced diff/status projections, and VCS menu controls. Tracking: #275.
- Agent session/profile/settings paths that still use domain-shaped APIs and Agent review paths that still perform atomic apply, parse, reconfirm, permission, or audit calls outside canonical capabilities. Tracking: #275 and #276.
- Residual filesystem and tool/context-menu projections that still import or execute domain APIs directly. Tracking: #275.
- Mindmap provider lifecycle, save, external-change, recovery, and import paths that still call domain-shaped FFI/domain functions directly. Tracking: #251.
- Top-level compatibility re-exports and migration-matrix cleanup remain release-blocking boundary debt. Tracking: #277.

The UI boundary audit currently classifies 540 baseline fingerprints / 727 calls as:

- 44 UI-only fingerprints / 67 calls.
- 34 system-native fingerprints / 44 calls.
- 462 release-blocking business-debt fingerprints / 616 calls.

The migration matrix currently reports 7 release-blocking capability rows. This release note must not be read as a claim that #275, #276, or #277 can be closed.

## Verification and manual acceptance

- Core CI covers formatting, Clippy, privacy scanning, feature matrix, UI boundary audit, contract snapshot, CLI, MCP, FFI, Workbench, Session, archive, files, document, search, settings, VCS, updater, Agent fixture/session, and Agent redaction.
- Performance gates compare both platforms against committed CI baselines through `scripts/performance/gate-policy.json`: credible scenarios use a 50% p95 ratio, unstable historical scenarios use explicit absolute p95 budgets, and startup gates use platform-specific 100%/300% p95 ratios plus absolute budgets.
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
