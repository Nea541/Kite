# Capture / Preview Core Contract

This slice establishes the UI-independent contract and shared models for Kite Capture/Preview issues #262 and #264. The registry remains `core_api::tool_specs()`; the declarative capture contracts live in `src/capture/contracts.rs` and dispatch remains in `CoreApi`.

## Capability matrix

| Capability | Core status | Effects |
| --- | --- | --- |
| `capture.sources` | macOS ScreenCaptureKit helper implemented; Windows pending | read-only |
| `capture.image` | macOS ScreenCaptureKit helper implemented; Windows pending | creates a temporary asset |
| `annotation.apply` | Implemented in Core | non-destructive render/export |
| `ocr.recognize` | Contract only; local OS engine pending | read-only |
| `capture.long` | Contract only; cancellable long-task shape | cancellable |
| `recording.gif` | Contract only; recorder/encoder pending | cancellable |
| `output.copy` | macOS NSPasteboard helper implemented; Windows pending | external side effect |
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

Every capture capability has an input schema, output schema, read-only/destructive/idempotent/cancellable effects, stable error codes, trace support, timeout, and recovery-point metadata. `capture.long` and `recording.gif` declare `operationId` recovery points. `document.save` requires the current `expectedSha256` before writing.

## macOS backend

The macOS helper and SwiftUI slice are documented in [macos-capture.md](macos-capture.md). The Rust Core remains the capability owner: `src/capture/macos.rs` launches `kite-capture-macos`, converts returned images into `CaptureAsset`, and removes helper temporary files. The SwiftUI target does not import ScreenCaptureKit.

The implementation is statically reviewed on Windows but still requires a local macOS/Xcode build and TCC/runtime verification.

## CLI baseline

```text
kite-cli list-tools --compact
kite-cli call capture.sources --args '{"includeThumbnails":false}'
kite-cli call annotation.apply --args-file request.json --json
kite-cli call preview.inspect --args '{"path":"README.md"}' --json
kite-cli call document.read --args '{"path":"README.md"}' --json
```

`kite-cli` and `kite-mcp` consume the same registry and dispatch path as native UI clients. The CLI is the primary headless acceptance surface for this slice.
