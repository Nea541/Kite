# Kite v0.6.103

This patch release fixes UI freezes in Settings and new tabs, restores GPUI session autosave, and completes the GPUI settings navigation redesign to match the macOS SwiftUI app.

## Settings stability

- Isolate updater network work, settings persistence, and session snapshots into separate Core clients so a slow update check cannot hold the UI client lock.
- Make the GPUI Settings window responsive immediately, including update checking, page switching, and Agent settings loading.
- Retry Settings saves when an automatic update check advances the persisted revision, and preserve the latest last-check timestamp.
- Replace raw updater protocol failures with actionable user-facing messages in both GPUI and SwiftUI.

## New tabs and session persistence

- Open GPUI file tabs through a lightweight deferred startup path instead of repeating full application startup.
- Reuse the active tab's layout preferences and Agent profile snapshot, then load directories, favorites, preferences, Agent metadata, and devices asynchronously.
- Move tab-triggered session writes onto a dedicated Core client so opening a tab never waits behind file, preview, or updater work.
- Preserve the canonical on-disk session revision when an unchanged legacy payload is saved, eliminating false revision conflicts that prevented later autosaves and new tabs from being persisted.

## Settings navigation parity

- Remove the GPUI-only **其他 → 更多** detour and expose the same direct navigation groups as macOS SwiftUI:
  - 应用：通用、外观、布局
  - 工作流：文件处理、Agent
  - 系统：更新、关于
- Match the SwiftUI sidebar width, navigation material, section header typography, capsule hit targets, icon alignment, selected/hover states, and page-header icon treatment.
- Keep appearance controls visually consistent in light and dark modes.

## Compatibility

- Windows: full GPUI release package, standalone `Kite.exe` update bootstrap, and version-pinned release archive.
- macOS: rebuilt SwiftUI/AppKit app with the updated shared Rust Core and version metadata.
- Existing stable and preview update URLs and SHA-256 artifact verification rules remain compatible.

## Verification

- `cargo fmt --all -- --check` passed.
- Rust Clippy passed for the shared library, GPUI production target, and Windows `x86_64-pc-windows-msvc` production target.
- Core session and settings suites passed: 2 session tests and 14 settings tests.
- GPUI validation with a real four-tab session: new tab reached ready state in approximately 13 ms and persisted as the fifth tab.
- Settings navigation was verified in light and dark appearance, with all seven pages switching without blocking.
- macOS release app build and bundle verification completed.
- Windows release package was built and packaged through the repository's Windows CI workflow.

## Known limitations

- The formal release-readiness gate remains blocked by the repository's seven tracked release-blocking capability-contract rows, as documented in previous releases.
- The full local GPUI test binary is not runnable on the macOS release host because the test-only macro expansion hits a rustc stack limit; production macOS/Windows targets, Core tests, and Windows CI cover the shipped binaries.
- The macOS archive is ad-hoc signed; Gatekeeper acceptance still requires verification on target hardware.

## Install

- Windows: use `Kite-v0.6.103-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.103-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
