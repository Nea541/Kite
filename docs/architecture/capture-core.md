# Capture / Preview Core Contract

This slice establishes the UI-independent contract and shared models for Kite Capture/Preview issues #262 and #264. The registry remains `core_api::tool_specs()`; the declarative capture contracts live in `src/capture/contracts.rs` and dispatch remains in `CoreApi`.

## Capability matrix

| Capability | Core status | Effects |
| --- | --- | --- |
| `capture.sources` | Implemented on Windows and macOS | read-only |
| `capture.image` | Implemented on Windows (WGC + BitBlt/PrintWindow fallback) and macOS (ScreenCaptureKit helper) | creates a temporary asset |
| `annotation.apply` | Implemented in Core | non-destructive render/export |
| `annotation.edit` | Implemented in Core | non-destructive document mutation |
| `ocr.recognize` | Implemented with Windows.Media.Ocr and macOS Vision helper | read-only |
| `ocr.languages` | Implemented from local OS OCR language inventories | read-only |
| `capture.long` | Implemented in Core with persistent operations; Windows/macOS live scroll/input requires runtime verification | cancellable long task |
| `recording.gif` | Implemented in Core; Windows WGC smoke passed, macOS helper/runtime acceptance pending | cancellable long task |
| `output.copy` | Implemented for image and text on Windows/macOS | external side effect |
| `output.save` | Implemented in Core | writes a new file, never overwrites |
| `output.saveText` | Implemented in Core | writes a new UTF-8 TXT file, never overwrites |
| `output.share` | Implemented on Windows (DataTransferManager) and macOS (NSSharingServicePicker helper; runtime unverified) | external side effect |
| `preview.inspect` | Implemented in Core | read-only |
| `document.read` | Implemented in Core | read-only |
| `document.save` | Implemented in Core with SHA-256 guard | destructive, confirmed |
Unavailable platform operations return `unsupported_platform_backend` with `CoreErrorKind::Unsupported`; they do not pretend to have completed capture, OCR, recording, clipboard, or share work.

## Models

- `CaptureAsset` records width/height in source pixels, scale factor, source kind/id, capture time, temporary path, image format, byte length, and SHA-256.
- `AnnotationDocument` stores the original asset dimensions and an ordered operation list: crop, rect, ellipse, arrow, line, pen, highlight, text, number, mosaic, and blur. Undo/redo is serialized through `operations` and `redoOperations`; the original asset is never modified.
- `OutputDestination` supports file, directory, current directory, clipboard, share, and pin kinds. `output.save` supports file/directory/current-directory output and resolves conflicts by appending `-1`, `-2`, etc. unless `conflictPolicy=error`.
- `CaptureHistoryConfig` / `CaptureHistoryEntry` enforce entry-count, total-byte, and age limits and support disabling history.
- `PinnedImageSessionState` records pinned-image geometry, opacity, layer, open/closed state, restore, resize, and close operations.
- `PreviewDocument` and `DocumentReadResult` expose provider capabilities, fingerprints, line endings, encoding metadata, and bounded text reads.
- `OcrRecognition` returns normalized text, lines, regions, nullable confidence, language, and `localOnly=true`. Region coordinates are relative to the original asset even when recognition uses a crop.

## OCR and forwarding

- OCR is local-only. Kite does not upload screenshot bytes and exposes no translation, summary, or rewrite capability.
- Requested language tags are validated and deduplicated. `ocr.languages` reports the local engine inventory; `ocr.recognize` returns the selected/requested language and a stable `ocr_language_unsupported` error when none are installed.
- `minimumConfidence` filters known Vision confidence values. Windows.Media.Ocr does not expose per-word confidence, so Windows returns `confidence: null` and retains unknown-confidence text rather than fabricating a score.
- OCR failures are isolated from capture, preview, image copy, and image save. The editor may continue without OCR.
- `output.copy` accepts exactly one of `assetPath` or `text`. Image copy writes the actual rendered MIME type; PNG bytes are required before advertising the native PNG clipboard format.
- `output.saveText` writes UTF-8 TXT with conflict-safe names. The editor uses it for OCR text export.
- Windows image copy opens the clipboard with a message-only owner HWND. The GPUI editor shares through `IDataTransferManagerInterop` and passes its real HWND; windowless CLI share calls return `unsupported_platform_backend`.

## Execution semantics

| `ocr.recognize` | Implemented with Windows.Media.Ocr and macOS Vision helper | read-only |
| `ocr.languages` | Implemented from local OS OCR language inventories | read-only |
| `capture.long` | Implemented in Core with persistent operations; Windows/macOS live scroll/input requires runtime verification | cancellable long task |
| `recording.gif` | Implemented in Core; Windows WGC smoke passed, macOS helper/runtime acceptance pending | cancellable long task |
| `output.copy` | Implemented for image and text on Windows/macOS | external side effect |

## macOS backend

The macOS helper and SwiftUI slice are documented in [macos-capture.md](macos-capture.md). The Rust Core remains the capability owner: `src/capture/macos.rs` launches `kite-capture-macos`, converts returned images into `CaptureAsset`, and removes helper temporary files. The SwiftUI target does not import ScreenCaptureKit.

The implementation is statically reviewed on Windows but still requires a local macOS/Xcode build and TCC/runtime verification.

## CLI baseline

```text
kite-cli list-tools --compact
kite-cli call capture.sources --args '{"includeThumbnails":false}'
kite-cli call capture.image --args '{"sourceId":"display:\\\\.\\DISPLAY1","region":{"x":0,"y":0,"width":640,"height":360}}' --json
kite-cli recording gif --frames frames.json --output recording.gif --fps 15
kite-cli call annotation.edit --args-file document-edit.json --json
kite-cli call annotation.apply --args-file request.json --json
kite-cli call ocr.languages --json
kite-cli call ocr.recognize --args '{"assetPath":"fixture.png","languages":["zh-Hans","en-US"],"minimumConfidence":0.5}' --json
kite-cli call output.copy --args '{"text":"recognized text"}' --json
kite-cli call output.saveText --args '{"text":"recognized text"}' --json
kite-cli call preview.inspect --args '{"path":"README.md"}' --json
kite-cli call document.read --args '{"path":"README.md"}' --json
kite-cli call capture.long --args-file long-capture.json --json
```

`kite-cli` and `kite-mcp` consume the same registry and dispatch path as native UI clients. The CLI is the primary headless acceptance surface for this slice.

## Windows implementation notes

- Source IDs are `display:<GDI device name>` and `window:<HWND hex>` for the current desktop topology. Window IDs are intentionally ephemeral and must be refreshed after focus/topology changes.
- Display and window bounds are returned in physical virtual-desktop pixels. `scaleFactor` is the monitor effective DPI divided by 96.
- Display capture prefers Windows Graphics Capture and falls back to desktop `BitBlt`. Window capture prefers WGC and falls back only to `PrintWindow`; it never substitutes desktop pixels, because those can contain occluding windows.
- `GetWindowDisplayAffinity` is checked before and after a WGC window attempt. `WDA_MONITOR`/`WDA_EXCLUDEFROMCAPTURE` returns `protected_content`, access denial returns `capture_permission_denied`, and missing windows return `capture_source_not_found`. Black or fully transparent startup frames do not imply protected content.
- WGC startup, first-frame waiting, and stop requests run behind bounded workers. `capture.image` uses the Core execution deadline so CLI/MCP/UI callers do not block indefinitely on `start_free_threaded`, `PrintWindow`, or `stop()`.
- Image clipboard copies always include `CF_DIB` plus a native format matching the encoded bytes: `PNG`, `JFIF`/`image/jpeg`, or `image/webp`. The owner is a real message-only HWND even in headless CLI use.
- Region coordinates are source-local physical pixels for display/window sources. `region:virtual-desktop` accepts signed virtual-desktop coordinates.
- The GPUI overlay captures frozen monitor frames before it is shown, so the overlay itself is excluded. The editor sends annotation mutations and undo/redo through `annotation.edit`, and renders/outputs through Core capabilities.
| `ocr.recognize` | Implemented with Windows.Media.Ocr and macOS Vision helper | read-only |
| `ocr.languages` | Implemented from local OS OCR language inventories | read-only |
| `capture.long` | Implemented in Core with persistent operations; Windows/macOS live scroll/input requires runtime verification | cancellable long task |
| `recording.gif` | Implemented in Core; Windows WGC smoke passed, macOS helper/runtime acceptance pending | cancellable long task |
| `output.copy` | Implemented for image and text on Windows/macOS | external side effect |

## Windows UI smoke test

```powershell
$env:KITE_CAPTURE_ACCEPTANCE = "1"
cargo run --locked --features windows-ui --bin kite-explorer
Remove-Item Env:KITE_CAPTURE_ACCEPTANCE
```

`KITE_CAPTURE_ACCEPTANCE=1` opens the capture overlay immediately after the main window starts. For the normal entry points, use `Ctrl+Alt+S`, the application menu `文件 → 截图…`, or the tray menu.


## Long capture

See [long-capture.md](long-capture.md) for the persistent operation, frame stitching, breakpoint, recovery, and platform permission contract.
