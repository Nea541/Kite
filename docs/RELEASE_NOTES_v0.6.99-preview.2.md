# Kite v0.6.99 Preview 2

Combined macOS Apple Silicon and Windows x64 preview built from the latest `main`. This release is intentionally marked as a pre-release: the formal `v0.6.99` readiness gate is still blocked by the tracked macOS capability-debt checks (#251, #275, #276, #277), documented in `docs/RELEASE_NOTES_v0.6.99.md`. `v0.6.98` remains the stable latest release, and the in-app updater will not select this preview automatically.

## Highlights

- Add the GPUI Documents workspace with live Markdown editing instead of a split edit/preview flow.
- Complete Obsidian-style Markdown parity in the GPUI editor, including frontmatter, footnotes, math typesetting, ordered lists, block navigation, right-click actions, and native Mermaid diagram rendering.
- Align GPUI toolbar, inspector, harness icons, document navigation, and Markdown presentation with the macOS SwiftUI/AppKit implementation.
- Ship the latest macOS Mindmap editor improvements: direct `.xmind` opening, hierarchical navigation, multi-tab inspector organization, smooth Command-scroll zoom, and Apple HIG-aligned window chrome.
- Stabilize Preview and Agent panes with a shared glass backplate and unified geometry, and keep harness modes and descriptions available through hover tooltips.

## Release verification

The release workflow gates this preview on privacy scanning, the capability matrix, the UI capability boundary, release-critical Core/CLI/MCP/FFI/Workbench/Session contract tests, Agent redaction tests, Windows and macOS performance checks, the full Windows GPUI release test target, and the full macOS `apps/macos/verify.sh` build. Published assets include combined SHA-256 checksums.

## Known limitations

- The formal `v0.6.99` stable release gate remains blocked by macOS UI boundary business debt and the tracked capability-matrix rows listed above.
- The macOS archive is ad-hoc signed; Gatekeeper and rollout verification still require physical-machine acceptance.
- Windows physical-device, native-dialog, context-menu, and drag/upload smoke still require validation on target hardware.

## Install

- Windows: use `Kite-v0.6.99-preview.2-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.99-preview.2-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
