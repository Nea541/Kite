## Summary

<!-- What changed, and why? Link the issue or discussion when applicable. -->

## Scope

- [ ] Core / Core API
- [ ] `kite-cli`
- [ ] `kite-mcp`
- [ ] Windows GPUI
- [ ] macOS SwiftUI / AppKit
- [ ] Documentation only
- [ ] UI-only presentation or platform behavior

## Capability contract

> Required for every new or changed business capability. UI-only presentation work may mark the first item only when it has no business state, file side effect, persistent setting, or external process call.

- [ ] This PR does not add or change a business capability.
- [ ] The capability is registered in the shared Core API registry with a stable name and schema.
- [ ] `kite-cli` can complete the successful path without a UI.
- [ ] Deterministic fixture tests cover success and relevant error, read-only, confirmation, cancellation, or timeout paths.
- [ ] `kite-mcp` exposes the capability, or the PR explains why MCP is not applicable.
- [ ] Windows and macOS UI call the same capability instead of maintaining separate business logic.
- [ ] UI-only exceptions keep no business rules or long-lived business state and have a documented shell acceptance method.
- [ ] Documentation and the capability migration matrix are updated when status changes.
- [ ] The Core API Schema snapshot is updated intentionally when the registry changes.

## Verification

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo test --locked --lib`
- [ ] `cargo test --locked --test core_api_cli --test core_api_mcp --test core_api_ffi --test core_api_workbench --test core_api_session --test core_api_contract` when Core API or adapters are affected
- [ ] `cargo test --locked --test agent_redaction` when logs, credentials, settings, VCS, document content, or MCP output are affected
- [ ] `python .github/scripts/check-ui-boundary.py` and the exception registry remain complete
- [ ] `bash .github/scripts/check-feature-matrix.sh` validates capability/CLI/MCP/UI status
- [ ] Windows full GPUI test/build
- [ ] macOS `apps/macos/verify.sh`
- [ ] UI screenshots or recordings, when relevant, are supplemental to the capability tests

## Documentation

- [ ] README, architecture docs, capability migration matrix, and release notes are updated where behavior or boundaries changed.
- [ ] Release notes list every remaining release-blocking exception and cannot imply #275/#276/#277 are complete.
- [ ] Security, privacy, redaction, and permission implications are described when applicable.
