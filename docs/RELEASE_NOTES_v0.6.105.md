# Kite v0.6.105

This release stabilizes the GPUI experience on Windows and macOS, fixes several broken document, Git, Agent, and path-bar interactions, and aligns active controls and context menus more closely with macOS visual language.

## Documents and external opening

- Replace the Windows PowerShell external-open path with the native `ShellExecuteW` implementation through the shared filesystem capability layer.
- Stop unknown UTF-8 text extensions from being sent to an external application and opening a PowerShell error window; they now use Kite's built-in text editor.
- Handle UTF-8 probes truncated at top-level scalars without failing the document classification.
- Keep unknown binary formats on the external-open path, with clearer Windows error mapping when no default application is associated.
- Bound Documents error text so long failures no longer consume the sidebar or window.

## Git and Agent controls

- Keep the main-toolbar Git button actionable even when the current folder is not inside a repository.
- Open the Git client directly when a repository is detected, or show a native folder picker when the current folder is not a repository.
- Show an actionable error when the selected folder is not a Git repository, and clear transient notices when the picker is cancelled.
- Give the unconfigured Agent "Harness 与模型" menu real actions: add Claude Code, add Codex, or open Agent settings.
- Reuse existing runnable profiles before creating a preset, persist new built-in profiles as the default, and sync the updated profile snapshot back to the main window.
- Use the official Claude Code and Codex SVG marks for the new preset actions.

## Path bar and focus states

- Remove the hard-to-reach edit pencil from the far right of the path bar.
- Double-click the current path, breadcrumb, or blank path-bar area to enter path editing; the current full path is always populated before editing.
- Keep `Ctrl+L` and the existing "聚焦路径栏" command available.
- Replace the default gray focus ring with the system accent blue and use an elevated search surface while focused.
- Restore the quiet neutral search border immediately on blur, including when search text remains present.
- Change the inspector visibility button's selected state from gray to an accent-tinted active state.

## Context menu cleanup

- Remove the duplicate target-name header and the confusing `Show more options` hover shell-menu entry from the GPUI context menu.
- Hide unavailable actions on Windows as well as macOS, and remove the low-frequency `配置 Agent…` row from file and folder menus.
- Surface file actions and system actions directly instead of burying them under `文件操作` and `更多系统操作`.
- Keep submenus only where they contain genuinely related commands, such as Git, archives, Agent actions, and open-in tools.
- Map every command to its intended icon and stop rendering meaningless ellipsis placeholders for unknown icon keys.

## Maintenance

- Keep capture unit tests at the end of their module so current Clippy versions pass the `items_after_test_module` lint.
- Route UI calls to external file opening, Agent presets, and update-route validation through the UI capability facade, restoring the UI boundary check.

## Compatibility

- Windows: full GPUI release package, standalone `Kite.exe` update bootstrap, and version-pinned release archive.
- macOS: rebuilt arm64 SwiftUI/AppKit app with the updated shared Rust Core and version metadata.
- Existing stable update URLs and SHA-256 artifact verification rules remain compatible.

## Verification

- `cargo fmt --all -- --check` passed.
- `cargo clippy --locked --offline --lib -- -D warnings` passed.
- `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings` passed.
- `cargo xwin clippy --locked --offline --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer -- -D warnings` passed.
- `cargo test --locked --offline --lib` passed: 652 tests, 11 ignored.
- Capture long-screenshot tests passed after moving the test module: 7 tests.
- Windows CI passed on code commit `0549891`: 37-minute full GPUI validation on `windows-latest`.
- `.github/scripts/check-ui-boundary.py` passed after routing UI calls through the capability facade.
- The GPUI preview was launched locally to verify double-click path editing, populated address input, search focus/blur styling, inspector active styling, and background/item context menus.
- macOS release app build completed for arm64; `Info.plist` reports 0.6.105 and `codesign --verify --deep --strict` passed.
- Windows release package was built and packaged with the pinned Kensaku sidecars, and the standalone bootstrap was validated.

## Known limitations

- The formal release-readiness business-debt gate remains blocked by the repository's tracked capability rows; the UI capability-boundary gate now passes.
- Cold directory opening and sorting remain storage-bound; the 1000x improvements apply to warm cached revisits and coalesced hot requests as documented in v0.6.104.
- The local macOS GPUI test binary still hits a rustc/Gpui macro stack limit; production macOS and Windows targets, Core tests, and Windows CI cover the shipped binaries.
- The macOS archive is ad-hoc signed; Gatekeeper acceptance still requires verification on target hardware.

## Install

- Windows: use `Kite-v0.6.105-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.105-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
