# Kite v0.6.99 Preview 4

Combined macOS Apple Silicon and Windows x64 preview built from the latest `main`. This release is intentionally marked as a pre-release: the formal `v0.6.99` readiness gate remains blocked by the tracked capability-matrix rows and macOS UI boundary debt documented in `docs/RELEASE_NOTES_v0.6.99.md`. `v0.6.98` remains the latest stable release, and Kite's automatic updater only selects stable releases.

## Highlights

- Add a horizontally resizable Documents sidebar in the GPUI app: the 236 pt default can be dragged between 180 pt and 420 pt with a native hover/drag handle, and the workspace reflows immediately.
- Bring GPUI column selection closer to the macOS SwiftUI browser: glass-style selection material, 20 pt file icons, 12.5 pt medium labels, compact chevrons, and aligned row geometry.
- Fix the GPUI New Tab button by moving it outside the horizontal tab scroller and using a proper accessible button, including when tabs overflow.
- Add first-class video previews to the GPUI Documents workspace on macOS and Windows: asynchronous Quick Look / `IShellItemImageFactory` thumbnails, a play handoff to the system player, thumbnail-failure fallback, and matched cross-platform image scroll direction.
- Improve the GPUI Documents runtime: restored sessions hydrate only the active document, editable text/Markdown reuses one Core session, dirty checks and Markdown rendering reuse `SharedString`, and video previews skip whole-file hashing. See `docs/performance/documents-runtime-1000x.md` for the capability matrix and honest hardware bounds.
- Preserve the Preview 3 automatic updater and the Preview 2 Documents, Markdown, Mermaid, and macOS Mindmap improvements.

## Verification

- macOS: `cargo check`, `cargo clippy -D warnings`, `cargo test --lib` (629 passed, 11 ignored), SwiftUI debug app build, and manual GPUI checks passed.
- Windows: `cargo xwin check` and `cargo xwin clippy -D warnings` passed; the Windows release workflow runs the full GPUI test target and package build.
- Manual GPUI checks covered sidebar resize at 180 pt, 236 pt, and 420 pt, folder selection styling, New Tab after overflow, video thumbnails, image scroll direction, and lazy hydration of a 64-document restored session.

## Known limitations

- The formal `v0.6.99` stable release gate remains blocked by the tracked capability-matrix rows and macOS UI boundary business debt (#186, #251, #271, #275, #276, #277).
- A literal 1000x speedup for disk, SHA-256, codecs, or OS thumbnail services is not physically possible; the Documents matrix records the eliminated redundant work separately from those floors.
- The macOS archive is ad-hoc signed; Gatekeeper and rollout verification still require physical-machine acceptance.
- Windows physical-device, native-dialog, context-menu, and drag/upload smoke still require validation on target hardware.

## Install

- Windows: use `Kite-v0.6.99-preview.4-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.99-preview.4-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
