# Capture / Preview Core Contract

This slice establishes the UI-independent contract and shared models for Kite Capture/Preview issues #262 and #264. The registry remains `core_api::tool_specs()`; the declarative capture contracts live in `src/capture/contracts.rs` and dispatch remains in `CoreApi`.

## Capability matrix

| Capability | Core status | Effects |
| --- | --- | --- |
| `capture.sources` | Implemented on Windows and macOS | read-only |
| `capture.image` | Implemented on Windows (WGC + BitBlt/PrintWindow fallback) and macOS (ScreenCaptureKit helper) | creates a temporary asset |
| `annotation.apply` | Implemented in Core | non-destructive render/export |
| `annotation.edit` | Implemented in Core | non-destructive document mutation |
| `ocr.recognize` | Contract only; local OS engine pending | read-only |
| `capture.long` | Contract only; cancellable long-task shape | cancellable |
| `recording.gif` | Implemented in Core; Windows WGC smoke passed, macOS helper/runtime acceptance pending | cancellable long task |
| `output.copy` | Implemented on Windows (CF_DIB + PNG) and macOS (NSPasteboard helper) | external side effect |
| `output.save` | Implemented in Core | writes a new file, never overwrites |
| `output.share` | Contract only; native share adapter pending | external side effect |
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

## Execution semantics

Every capture capability has an input schema, output schema, read-only/destructive/idempotent/cancellable effects, stable error codes, trace support, timeout, and recovery-point metadata. `capture.long` and `recording.gif` declare `operationId` recovery points. `recording.gif` persists operation status, pauses without counting paused time, cancels and removes partial output, samples by active timestamp, and enforces width, height, frame-count, duration, and encoded-byte limits in Core. `document.save` requires the current `expectedSha256` before writing.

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
kite-cli call preview.inspect --args '{"path":"README.md"}' --json
kite-cli call document.read --args '{"path":"README.md"}' --json
```

`kite-cli` and `kite-mcp` consume the same registry and dispatch path as native UI clients. The CLI is the primary headless acceptance surface for this slice.

## Windows implementation notes

- Source IDs are `display:<GDI device name>` and `window:<HWND hex>` for the current desktop topology. Window IDs are intentionally ephemeral and must be refreshed after focus/topology changes.
- Display and window bounds are returned in physical virtual-desktop pixels. `scaleFactor` is the monitor effective DPI divided by 96.
- Display capture prefers Windows Graphics Capture and falls back to `BitBlt`; window capture prefers WGC and falls back to `PrintWindow`/`BitBlt`.
- `GetWindowDisplayAffinity` is checked before window capture. Protected/DRM windows return `protected_content`; missing sources return `capture_source_not_found`.
- Region coordinates are source-local physical pixels for display/window sources. `region:virtual-desktop` accepts signed virtual-desktop coordinates.
- The GPUI overlay captures frozen monitor frames before it is shown, so the overlay itself is excluded. The editor sends annotation mutations and undo/redo through `annotation.edit`, and renders/outputs through Core capabilities.
- The current Windows slice supports Ctrl+Alt+S and a tray menu entry. GIF recording uses `start_frame_stream` (WGC content-driven frames with a 4s first-frame deadline) and the shared Core sampler/encoder. Local smoke passed for 320x240 capture, pause/resume, automatic stop, cancellation, persisted status, and GIF decoding; full DPI/permission/window matrices and UI status presentation remain pending. Long capture and system sharing remain explicitly unsupported.

## Windows UI smoke test

```powershell
$env:KITE_CAPTURE_ACCEPTANCE = "1"
cargo run --locked --features windows-ui --bin kite-explorer
Remove-Item Env:KITE_CAPTURE_ACCEPTANCE
```

`KITE_CAPTURE_ACCEPTANCE=1` opens the capture overlay immediately after the main window starts. For the normal entry points, use `Ctrl+Alt+S`, the application menu `文件 → 截图…`, or the tray menu.
