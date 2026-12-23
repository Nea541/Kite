# Kite v0.6.99 Preview 6

Combined macOS Apple Silicon and Windows x64 preview built from the latest `main`. This release is intentionally marked as a pre-release: the formal `v0.6.99` readiness gate remains blocked by the tracked capability-matrix rows and macOS UI boundary debt documented in `docs/RELEASE_NOTES_v0.6.99.md`. `v0.6.98` remains the latest stable release, and Kite's automatic updater only selects releases on the channel allowed by the installed build.

## Highlights

- Align automatic updates with Arke's quiet-update experience: check shortly after launch and hourly, download and SHA-256 verify automatically when automatic updates are enabled, then install at a natural quit or when the app is idle without visible windows or unsaved documents.
- Fix release detection for preview builds by baking the full release version (for example `0.6.99-preview.6`) into the client and following the stable or preview channel derived from that build.
- Add preview release discovery through the fixed GitHub Releases list, skip releases that do not contain the current platform asset, and fall back to the GitHub Releases Atom feed plus `SHA256SUMS.txt` when the anonymous API is rate-limited.
- Make manual "Check for Updates" use the same automatic background download and verification flow as scheduled checks when automatic updates are enabled. Keep an explicit "Install and Restart Now" action and preserve manual confirmation when automatic updates are off.
- Keep automatic installation non-disruptive: a visible window or unsaved document prevents the idle restart, the platform helper waits for Kite to exit before replacing the app, and the updated build starts again through the existing install journal.
- Align the macOS and Windows update settings copy, sidebar state, current-version display, and update button labels with the new quiet-update flow.
- Preserve the Git client non-blocking reads, virtualized changes/diff views, Documents improvements, and automatic updater foundation from prior previews.

## Upgrade note

`v0.6.99-preview.5` and earlier were packaged before the full pre-release version was baked into the client, so they cannot automatically discover later previews. Install Preview 6 once manually; automatic preview/stable updates work from Preview 6 onward.

## Verification

- Rust: `cargo test --locked --offline --lib` (632 passed, 11 ignored), `core_api_updater` (13 passed), and `core_api_contract` (4 passed).
- Platform linting: macOS GPUI Clippy and Windows cross-target GPUI Clippy passed with `-D warnings`.
- macOS SwiftUI debug app build passed after the update lifecycle and settings changes.
- Build-version baking was verified with `KITE_RELEASE_TAG=v0.6.99-preview.4`, producing the full `0.6.99-preview.4` build identity in Core.
- Preview-channel selection, release-feed fallback, preview artifact download/verification/install, and stable-channel behavior are covered by deterministic updater fixtures.
- Privacy, feature-matrix, and UI capability-boundary checks passed for the preview release policy.
- The release workflow runs the full Windows GPUI test target and package build on Windows before publishing.

## Known limitations

- The formal `v0.6.99` stable release gate remains blocked by the tracked capability-matrix rows and macOS UI boundary business debt (#186, #251, #271, #275, #276, #277).
- Existing `v0.6.99-preview.5` clients require one manual upgrade as described above.
- GitHub's anonymous Release API can be rate-limited on shared networks; Preview 6 falls back to the Releases Atom feed and checksum-based asset validation, but live end-to-end installation remains dependent on the user's network and platform helper permissions.
- The macOS archive is ad-hoc signed; Gatekeeper and rollout verification still require physical-machine acceptance.
- Windows physical-device, native-dialog, context-menu, and drag/upload smoke still require validation on target hardware.

## Install

- Windows: use `Kite-v0.6.99-preview.6-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.99-preview.6-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
