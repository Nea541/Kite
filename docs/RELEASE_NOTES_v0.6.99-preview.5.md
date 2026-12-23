# Kite v0.6.99 Preview 5

Combined macOS Apple Silicon and Windows x64 preview built from the latest `main`. This release is intentionally marked as a pre-release: the formal `v0.6.99` readiness gate remains blocked by the tracked capability-matrix rows and macOS UI boundary debt documented in `docs/RELEASE_NOTES_v0.6.99.md`. `v0.6.98` remains the latest stable release, and Kite's automatic updater only selects stable releases.

## Highlights

- Fix the GPUI Git client freeze on open: read-only Git/SVN repository queries now bypass the shared `CoreApi` mutex, so background Git reads cannot block session persistence or UI work.
- Reduce Git subprocess orchestration: normal and linked-worktree discovery resolves from `.git` metadata, HEAD resolves from loose/packed refs with safe fallback, scoped status passes a pathspec to Git, and `git_status` uses one porcelain-v2 process instead of up to seven.
- Improve GPUI Git responsiveness on large repositories: the changes pane uses a virtualized uniform list, the diff pane uses a height-cached virtual list, directory status aggregation is linear, and commit history is created only when Log or Graph is opened.
- Preserve Git capability semantics while optimizing: scoped status keeps branch metadata, raw `T`/`C` columns remain `type_changed`/`copied`, and write operations retain cancellation, confirmation, progress, and idempotency behavior.
- Record the capability matrix and measured bounds in `docs/performance/git-client-runtime-1000x.md`.
- Preserve the Preview 4 Documents sidebar, video preview, selection polish, and Preview 3 automatic updater improvements.

## Verification

- macOS: `cargo test --locked --offline --lib` (631 passed, 11 ignored), `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings`, and release build passed.
- Windows: `cargo xwin clippy --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer -- -D warnings` passed; the release workflow runs the full Windows GPUI test target and package build.
- Git integration: all 7 Git cases in `tests/core_api_vcs.rs` passed, including status/diff/history/stage/unstage/commit, clean, local remote transfer, branches/stash/rebase, and VCS menu revision binding.
- Manifest benchmarks: 10,000 modified files produced all 10,000 changes in 79 ms through `git_status` (82 ms through `git_changes`).
- Manual GPUI checks on macOS: opening a 10,000-file repository reached `git.status_ready` in roughly 0.6 s without freezing, virtualized changes scrolled correctly, and a 16,005-line diff reached `git.diff_ready` 63 ms after status and scrolled smoothly.

## Parity

- macOS parity: not required. The Git client freeze fix and virtualization changes live in shared GPUI Rust code consumed by both macOS and Windows; no separate SwiftUI/AppKit implementation changed.

## Known limitations

- The formal `v0.6.99` stable release gate remains blocked by the tracked capability-matrix rows and macOS UI boundary business debt (#186, #251, #271, #275, #276, #277).
- A literal 1000x speedup for Git, disk I/O, or remote networks is not physically possible. The Git runtime matrix separates eliminated orchestration and rendering work from these irreducible floors.
- The macOS archive is ad-hoc signed; Gatekeeper and rollout verification still require physical-machine acceptance.
- Windows physical-device, native-dialog, context-menu, and drag/upload smoke still require validation on target hardware.

## Install

- Windows: use `Kite-v0.6.99-preview.5-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.99-preview.5-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
