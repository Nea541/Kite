# Kite v0.6.99 Preview 3

Combined macOS Apple Silicon and Windows x64 preview built from the latest `main`. This release is intentionally marked as a pre-release: the formal `v0.6.99` readiness gate remains blocked by the tracked capability-matrix rows and macOS UI boundary debt documented in `docs/RELEASE_NOTES_v0.6.99.md`. `v0.6.98` remains the latest stable release, and Kite's automatic updater only selects stable releases.

## Highlights

- Add automatic client update checks to the GPUI and SwiftUI clients: Kite checks 15 seconds after launch and then hourly, compares SemVer against the latest stable GitHub Release, downloads and SHA-256-verifies installable updates in the background, and waits for an explicit "Install and restart" confirmation.
- Add an automatic-update setting, update progress and status, cancellation, sidebar update indicators, and a direct path from the sidebar to the Updates settings pane.
- Keep update decisions in the shared Rust Core updater capability, including stable-channel selection, release-bound artifact identity, resume support, and platform helper handoff.
- Resolve the canonical `Nea541/Kite` Release source while retaining validated compatibility for historical `wyz541/kite` asset URLs.
- Preserve the combined Preview 2 capabilities, including the GPUI Documents workspace with live Markdown editing, Obsidian-style Markdown parity, native Mermaid rendering, and the latest macOS Mindmap editor improvements.

## Verification

- `apps/macos/verify.sh`: formatting, 629 Rust tests passed (11 intentionally ignored), Clippy, all macOS Swift/AppKit smoke suites, release app build, ad-hoc code signing, and updater capability smoke passed locally.
- Updater unit and capability fixtures cover canonical/legacy asset URLs, version comparison, background download eligibility, SHA-256 verification, cancellation, resumable downloads, and install handoff.
- Settings contract tests cover default-on automatic updates, merge/update, replace-mode completeness, reset, and legacy fallback behavior.
- Release publishing combines the macOS Release workflow artifact with the verified Windows CI `windows-release` artifact, then verifies the combined `SHA256SUMS.txt` before uploading.

## Known limitations

- The formal `v0.6.99` stable release gate remains blocked by the tracked capability-matrix rows and macOS UI boundary business debt (#186, #251, #271, #275, #276, #277).
- The macOS archive is ad-hoc signed; Gatekeeper and rollout verification still require physical-machine acceptance.
- Windows physical-device, native-dialog, context-menu, and drag/upload smoke still require validation on target hardware.

## Install

- Windows: use `Kite-v0.6.99-preview.3-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.99-preview.3-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
