# Capture / Preview Core Contract

This slice establishes the UI-independent contract and shared models for Kite Capture/Preview issues #262 and #264. The registry remains `core_api::tool_specs()`; the declarative capture contracts live in `src/capture/contracts.rs` and dispatch remains in `CoreApi`.

## Capability matrix

| Capability | Core status | Effects |
| --- | --- | --- |
| `capture.sources` | Windows headless verified; macOS helper implemented but Xcode/TCC/runtime unverified | read-only |
| `capture.image` | Windows WGC + BitBlt/PrintWindow verified headlessly; macOS ScreenCaptureKit helper source only | creates a temporary asset |
| `annotation.apply` | Implemented and tested in Core | non-destructive render/export |
| `annotation.edit` | Implemented and tested in Core | non-destructive document mutation |
| `ocr.recognize` | Windows.Media.Ocr exercised locally; macOS Vision helper source only | read-only |
| `ocr.languages` | Implemented from local OS OCR language inventories | read-only |
| `capture.long` | Core operations and fixture stitching verified; live Windows/macOS scroll is pending desktop/runtime validation | cancellable long task |
| `recording.gif` | Core verified; Windows live WGC smoke passed in a long-lived MCP process; macOS helper/runtime pending | cancellable long task |
| `output.copy` | Windows image/text clipboard backend covered by tests; cross-app paste matrix pending; macOS helper source only | external side effect |
| `output.save` | Implemented and tested in Core | writes a new file, never overwrites |
| `output.saveText` | Implemented and tested in Core | writes a new UTF-8 TXT file, never overwrites |
| `output.share` | Windows editor path implemented; windowless CLI returns stable unsupported; macOS helper source only | external side effect |
| `preview.inspect` | Implemented and tested in Core | read-only |
| `document.read` | Implemented and tested in Core | read-only |
| `document.save` | Implemented and tested in Core with SHA-256 guard | destructive, confirmed |
| `pin.inspect` | Persisted pin sessions are queried through Core and assets are SHA-256 verified | read-only |
| `pin.session` | Create/update/restore/close are persisted through Core with cross-process CLI evidence | persistent state mutation |
Unavailable platform operations return `unsupported_platform_backend` with `CoreErrorKind::Unsupported`; they do not pretend to have completed capture, OCR, recording, clipboard, or share work.

## Models

- `CaptureAsset` records width/height in source pixels, scale factor, source kind/id, capture time, temporary path, image format, byte length, and SHA-256.
- `AnnotationDocument` stores the original asset dimensions and an ordered operation list: crop, rect, ellipse, arrow, line, pen, highlight, text, number, mosaic, and blur. Undo/redo is serialized through `operations` and `redoOperations`; the original asset is never modified.
- `OutputDestination` contains file, directory, current directory, clipboard, share, and pin kinds. `output.save` only writes file/directory/current-directory artifacts; Pin is a separate session lifecycle exposed by `pin.inspect` and `pin.session`.
- `CaptureHistoryConfig` / `CaptureHistoryEntry` enforce entry-count, total-byte, and age limits and support disabling history.
- `PinnedImageSessionState` records pinned-image geometry, opacity, layer, open/closed state, restore, resize, and close operations. `PinnedImageStore` copies assets into a persistent pin directory, verifies their SHA-256 before inspection/restore, and atomically updates `sessions.json`.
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

- `annotation.apply` always renders from the immutable source asset and the serialized operation list; the source pixels are never rewritten.
- `capture.long` and `recording.gif` return operation ids, progress, cancellation, and `recovery_point`. Long-capture manifests and staged frames survive a process exit; a live GIF worker is process-bound and must run inside one long-lived CLI batch, MCP, or UI process.
- Missing arguments are validated before platform backend availability. Unsupported platform work returns `unsupported_platform_backend` rather than a fabricated success.
- `document.save` requires the expected SHA-256 and rejects an external modification instead of overwriting it. The UI does not maintain a second conflict rule.
- `pin.session` is the only owner of persisted pin state. Windows creates a `WindowKind::PopUp` view only after Core returns the session; drag/resize updates are coalesced into `pin.session action=update`, and close persists `closed` before destroying the native window.
- The CLI reads `--content-file` through `document.read` instead of importing a document-domain hash helper. Capture/preview negative contracts are exercised through the shared registry for invalid arguments, read-only rejection, and expired deadlines.

## macOS backend

The macOS helper and SwiftUI slice are documented in [macos-capture.md](macos-capture.md). The Rust Core remains the capability owner: `src/capture/macos.rs` launches `kite-capture-macos`, converts returned images into `CaptureAsset`, and removes helper temporary files. The SwiftUI target does not import ScreenCaptureKit.

Rust Core and the macOS Swift sources are statically checked, but the implementation still requires a local macOS/Xcode build plus ScreenCaptureKit, TCC, Vision, sharing, and Accessibility runtime verification.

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
kite-cli call document.save --args '{"path":"README.md","text":"# Updated","expectedSha256":"..."}' --confirm --json
kite-cli call pin.session --args '{"action":"create","sessionId":"pin-1","asset":{...}}' --json
kite-cli call pin.inspect --args '{"action":"list","includeClosed":false}' --read-only --json
kite-cli call capture.long --args-file long-capture.json --json
```

`kite-cli` and `kite-mcp` consume the same registry and dispatch path as native UI clients. The CLI is the primary headless acceptance surface for this slice.

See [Capture / Preview 双平台验收](capture-acceptance.md) for the current Windows evidence, macOS pending status, and release-blocking manual test matrix.

## Windows implementation notes

- Source IDs are `display:<GDI device name>` and `window:<HWND hex>` for the current desktop topology. Window IDs are intentionally ephemeral and must be refreshed after focus/topology changes.
- Display and window bounds are returned in physical virtual-desktop pixels. `scaleFactor` is the monitor effective DPI divided by 96.
- Display capture prefers Windows Graphics Capture and falls back to desktop `BitBlt`. Window capture prefers WGC and falls back only to `PrintWindow`; it never substitutes desktop pixels, because those can contain occluding windows.
- `GetWindowDisplayAffinity` is checked before and after a WGC window attempt. `WDA_MONITOR`/`WDA_EXCLUDEFROMCAPTURE` returns `protected_content`, access denial returns `capture_permission_denied`, and missing windows return `capture_source_not_found`. Black or fully transparent startup frames do not imply protected content.
- WGC startup, first-frame waiting, and stop requests run behind bounded workers. `capture.image` uses the Core execution deadline so CLI/MCP/UI callers do not block indefinitely on `start_free_threaded`, `PrintWindow`, or `stop()`.
- Image clipboard copies always include `CF_DIB` plus a native format matching the encoded bytes: `PNG`, `JFIF`/`image/jpeg`, or `image/webp`. The owner is a real message-only HWND even in headless CLI use.
- Region coordinates are source-local physical pixels for display/window sources. `region:virtual-desktop` accepts signed virtual-desktop coordinates.
- The GPUI overlay captures frozen monitor frames before it is shown and explicitly sets `WDA_EXCLUDEFROMCAPTURE`. Region/full-display commits crop the frozen frame; highlighted-window commits call native `capture.image` with `window:` so occluders and cross-display intersections are not substituted from desktop pixels. The editor sends annotation mutations and undo/redo through `annotation.edit`, and renders/outputs through Core capabilities.
- The overlay and capture control windows cancel active long/GIF operations before closing when an operation is still cancellable. Failed long-capture sessions expose retry with the same `operationId`.

## Windows UI smoke test

```powershell
$env:KITE_CAPTURE_ACCEPTANCE = "1"
cargo run --locked --features windows-ui --bin kite-explorer
Remove-Item Env:KITE_CAPTURE_ACCEPTANCE
```

`KITE_CAPTURE_ACCEPTANCE=1` opens the capture overlay immediately after the main window starts. For the normal entry points, use `Ctrl+Alt+S`, the application menu `文件 → 截图…`, or the tray menu.


## Long capture

See [long-capture.md](long-capture.md) for the persistent operation, frame stitching, breakpoint, recovery, and platform permission contract.
