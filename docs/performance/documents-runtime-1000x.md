# Documents runtime: 1000x capability program

This document tracks the Documents workspace performance program for Kite GPUI
on macOS and Windows. The target is a **1000x reduction in avoidable work** for
each capability, not a claim that storage or OS codec latency can be reduced by
1000x. Cold file reads, SHA-256, disk flush, and OS thumbnail/media APIs have
hardware and platform floors; every row below states its actual bound.

## Capability matrix

| Capability | 1000x target | Before | After | Actual bound / status |
| --- | --- | --- | --- | --- |
| Restore a large Documents session | Make startup independent of restored tab count | `N` synchronous `document_open` reads/hashes plus `N` views created before first paint | Only the active tab hydrates at startup; inactive tabs are `Deferred` and hydrate on first activation | **O(N) → O(1)**. At the persisted-session cap of 64 tabs, up to 64 file opens collapse to 1 (up to 64x fewer file operations). First active read remains storage-bound. |
| Open a file already open in a tab | Avoid all disk and Core work | Resolve, open, read, and hash the same file again before discovering the existing tab | Compare tab identity/path first and activate the existing tab | **0 file reads/hashes**. Bounded by the open-tab scan; for the 8 MiB reference, a cold read is 31.7 ms on macOS and 19.1 ms on Windows. |
| Open a new text/Markdown file | Remove redundant full-file work | Resolve followed by `document_open`, then `preview_inspect`, then `document_read`: three full-file traversals | One `document_open(include_content=true)` returns the session; seed the PreviewWindow editor directly without resolving or loading again | **3x fewer full-file reads/hashes**. One storage read/hash remains the floor: 31.7 ms macOS / 19.1 ms Windows for 8 MiB. |
| Activate a deferred restored tab | Avoid loading every tab; make switching predictable | Eagerly opened every restored document | Open exactly one document on first activation and keep the hydrated view for subsequent switches | First activation is one file read; subsequent switches are O(1). |
| Edit dirty-state check | No full-document allocation per keystroke | `EditorState::value().to_string()` copied the entire document on every change | Share `SharedString`; dirty comparison uses the existing buffer and length fast path | The 8 MiB-per-keystroke copy is eliminated. Input handling and editor mutation remain proportional to the edited buffer. |
| Live Markdown frame source | No per-frame full-document copy | Render and live-block paths copied the whole editor buffer to `String` each frame/change | Clone the editor's `SharedString` and borrow it for parsing; frontmatter-free preview text reuses that buffer | Source acquisition is now O(1) pointer/buffer sharing; Markdown parsing is still O(document/block size) and debounced where appropriate. |
| Markdown preview refresh | Avoid duplicate work on rapid edits | Every change copied source and scheduled a new parse | Shared source plus the existing trailing-edge debounce; one current render task | The copy is gone; parse latency remains bounded by document size and the 150 ms debounce. |
| Image preview scroll direction | Match Windows GPUI wheel direction | Panning inverted vertical/horizontal scroll deltas | Pan follows GPUI's scroll-offset convention on both macOS and Windows | Correctness fix: wheel-up reveals the top/left edge, wheel-down reveals the bottom/right edge. |
| Video preview | Open and show a useful first-frame preview without reading/hashing the entire file | Videos fell through to unsupported/external handling | First-class `video` provider; asynchronous OS thumbnail (`IShellItemImageFactory` on Windows, Quick Look on macOS); play button hands off to the system player | Whole-file SHA-256 is explicitly skipped for video. First-frame latency is bounded by the OS thumbnail service; the card remains usable while the thumbnail is generated. |
| Video playback handoff | Immediate, non-blocking player launch | No Documents video path | `open::that(path)` handoff to the platform video player; scroll is never captured by the preview card | One shell launch; playback and codec performance are owned by the OS media stack. |

## Implementation notes

- `DocumentsWorkspace` uses `DOCUMENT_EAGER_RESTORE_LIMIT = 4`. Small sessions keep
  eager behavior for deterministic UI tests; larger restored sessions defer
  inactive views.
- `open_workbench_document` opens editable text/Markdown documents through a single
  Core request with `include_content=true` and an authoritative provider hint.
  `PreviewWindow::new_embedded_session` then seeds a tab from that session; it
  does not call `PreviewClient::load` again.
- `DocumentView::Deferred` carries a deterministic entity identity for routing and
  is replaced with a hydrated `Preview` or `Mindmap` view on activation.
- `perf_trace` markers added for reproducibility:
  `documents.workspace_ready`, `documents.view_hydrated`,
  `documents.document_opened`, `documents.document_reused`, and
  `documents.untitled_opened`.

## Validation

- `cargo check --locked --offline --features gpui-preview --bin kite-explorer`
- `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings`
- `cargo test --locked --offline --lib` (629 passed, 11 ignored)
- `KITE_BUILD_PROFILE=debug bash apps/macos/build.sh` (regenerated Swift bindings
  and built the native app after adding `PreviewKind.video`)
- Core preview/document tests cover video provider resolution and preview kind
  classification, including the no-hash video preview guarantee.
- `windows_capability_ui::tests::workbench_provider_routing_uses_document_resolve`
  verifies that reusable text sessions contain the file body and that dedicated
  image/video/mindmap views do not leak Core sessions.
- `documents_workspace::controller_tests::large_restored_sessions_defer_inactive_document_views`
  covers deferred restore and on-demand hydration.
- `preview_window::tests::image_scroll_matches_gpui_content_offset_convention`
  locks the cross-platform pan sign.
- Manual GPUI run on macOS verified the video preview card, OS thumbnail, and
  video document routing, plus the actual-size image scroll direction. A
  64-document restored session emitted one `documents.view_hydrated` marker and
  reached first window render without opening the 63 inactive documents.
  The Windows thumbnail path stays behind `cfg(target_os = "windows")` and was
  cross-checked locally with `cargo xwin check --target x86_64-pc-windows-msvc
  --features windows-ui --bin kite-explorer`.

## Explicit non-claims

A literal 1000x speedup for every disk, CPU, OS codec, or first-frame operation
is not physically possible. The matrix therefore separates:

- **eliminated work**: repeated opens, copies, hashes, and eager tab hydration;
- **bounded remaining work**: one storage read/hash, one Markdown parse, and OS
  thumbnail/player latency.

The release decision should use the per-row bound rather than a single headline
multiplier.
