# macOS Capture Slice

This slice implements the macOS half of issues #266 and #267 without moving capture business rules into SwiftUI.

The current acceptance status is recorded in [Capture / Preview 双平台验收](capture-acceptance.md). Source presence and Swift syntax parsing do not constitute a macOS runtime pass.

## Architecture

```text
SwiftUI overlay/editor
        │
        ▼
KiteCaptureCoreClient
        │  invoke_capability_json / annotation_document_*_json
        ▼
Rust Core API
        │  target_os = "macos"
        ▼
kite-capture-macos (headless Swift helper)
        │
        ▼
ScreenCaptureKit / CoreGraphics / NSPasteboard
```

- `apps/macos/Sources/CaptureBackend` and `apps/macos/CaptureCLI` compile into one headless helper that is not linked into the SwiftUI app.
- `apps/macos/Sources/CaptureUI` contains only Core clients, SwiftUI views, AppKit window behavior, geometry, and keyboard routing.
- The app never imports `ScreenCaptureKit`. It calls `capture.sources`, `capture.image`, `annotation.apply`, and `output.*` through `KiteCore`.
- The Rust bridge is `src/capture/macos.rs`. It invokes the helper, converts helper image results into `CaptureAsset`, and owns the temporary asset lifecycle.
- The helper returns a temporary PNG path for `capture.image`; Core reads the bytes, persists the authoritative capture asset, and removes the helper file.

## CLI acceptance

Build the macOS helper and app first:

```bash
bash apps/macos/build.sh
```

The helper is written to `target/release/kite-capture-macos` and copied into `Kite.app/Contents/MacOS/kite-capture-macos`. While developing, `kite-cli` in the same target directory finds it as a sibling executable.

```bash
target/release/kite-cli call capture.sources --args '{"includeThumbnails":false}' --json
target/release/kite-cli call capture.image --args '{"sourceId":"display:1","includeCursor":false}' --json
target/release/kite-cli call capture.image --args '{"sourceId":"display:1","region":{"x":20,"y":30,"width":640,"height":360}}' --json
```

For an explicit helper location:

```bash
KITE_MACOS_CAPTURE_HELPER=/path/to/kite-capture-macos \
  target/release/kite-cli call capture.sources --args '{}' --json
```

## Coordinates and scale

- Capture-space rectangles use CoreGraphics global coordinates with the primary display's top-left origin and y increasing downward.
- `displayBounds` is the source bounds in capture-space points. The display snapshot is sized in pixels and records `scaleFactor`.
- Region coordinates passed to `capture.image` are source-local points with a top-left origin.
- The SwiftUI overlay uses top-left local coordinates. It maps windows by subtracting the active display's `displayBounds` origin.
- Each display is captured independently, so Retina, mixed-scale, and negative-origin layouts do not share a global pixel bitmap.
- Cross-display dragging is intentionally not represented as one region; the overlay switches active displays and captures the selected display independently.

## Permissions

`capture.sources` and `capture.image` return `screen_capture_permission_denied` when Screen Recording access is unavailable. The SwiftUI coordinator presents a recovery alert that opens:

`System Settings > Privacy & Security > Screen & System Audio Recording`

The helper calls `CGPreflightScreenCaptureAccess` and `CGRequestScreenCaptureAccess`. A granted permission may require restarting the app after changing the TCC setting.

## Continuous frames

`KiteScreenCaptureBackend.frames(sourceID:region:includeCursor:fps:)` exposes an `AsyncThrowingStream` of `CGImage` plus `CMTime` presentation timestamps. The `recording.gif` helper consumes this stream, performs FPS sampling and pause/stop/cancel control-file handling, writes PNG frames, and returns a frame manifest to Rust Core. Rust Core remains the only GIF encoder. Local TCC/runtime and Swift compile acceptance are still pending.

## Implemented UI slice

- Frozen full-display frames are captured before showing overlays, so the overlay excludes itself and the selection remains stable.
- Window and display source selection.
- Window hover highlighting and click-to-select.
- Display switching for multi-monitor setups.
- Eight-direction selection handles, moving, full-display selection, and keyboard nudge.
- Top-left-origin coordinates, pixel dimensions, sampled color, and a zoomed magnifier.
- Dedicated capture editor window.
- Core-backed rectangle, ellipse, arrow, line, pen, highlight, text, number, mosaic, blur, crop, undo, and redo.
- Clipboard and save actions call `output.copy` and `output.save`.
- The share action calls `output.share`; the helper contains the `NSSharingServicePicker` adapter, but picker behavior is unverified until macOS runtime acceptance.
- Minimal `MenuBarExtra` and Carbon global shortcut `Control-Command-Shift-4`.

## Verification status

Rust Core checks and tests run on the current Windows host. The Swift helper and SwiftUI files are designed for macOS 13+ and require local Xcode verification:

```bash
bash apps/macos/verify.sh
```

Known unverified items on a Windows-only host:

- ScreenCaptureKit API availability and runtime behavior.
- TCC prompts and System Settings recovery flow.
- Retina, mixed-scale, multi-display, and negative-origin runtime geometry.
- Clipboard helper behavior and Carbon global shortcut registration.
- Code signing of the nested `kite-capture-macos` helper.
