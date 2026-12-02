# Long Capture Core Design

Issue: [#268](https://github.com/wyz541/Kite/issues/268)

## Boundary

`capture.long` is a persistent Core API operation. The UI, CLI, and MCP are clients of the same state machine. They must not implement overlap detection, gap handling, stitching, cancellation, or recovery themselves.

The platform layer only supplies:

- ordered frames with capture timestamps;
- scroll input when automatic mode is requested;
- a stable platform error/permission result.

Core owns operation manifests, staged frame files, cancellation markers, progress, breakpoint records, partial assets, and final stitching.

## Operation model

Actions:

- `start`: create or resume an operation. Fixture frames are ingested immediately. For live mode, the first frame is captured.
- `append`: add the next ordered frame. Automatic mode injects one platform scroll first; manual mode captures after the user has scrolled.
- `status`: read current progress without changing the operation.
- `cancel`: set the cancellation marker, retain captured frames, and stitch the best partial asset.
- `finish`: stitch all accepted frames and mark the operation finished.

An operation is recoverable through `operationId`. `recoveryPoint` points to the persisted manifest. `start` with the same `operationId` resumes a failed, cancelled, paused, or running operation; a finished operation cannot be resumed.

Default state root:

```text
KITE_CAPTURE_LONG_STATE_DIR
  <operationId>.json
  <operationId>/frames/*.png
  <operationId>/cancelled
```

If the environment variable is absent, the state root is the capture temp root under `long-operations`.

## Stitching rules

- `direction=vertical` joins frames by row overlap.
- `direction=horizontal` joins frames by column overlap.
- Fixed leading/trailing pixels can exclude a static header/footer or sidebar.
- A duplicate content frame is recorded but skipped.
- Unreliable overlap creates a breakpoint record. `breakpointPolicy=append` keeps the frame and records a crop/retake point; `breakpointPolicy=fail` preserves completed frames and marks the operation failed.
- Frame timestamps and content hashes are retained in the manifest and result.
- Dynamic content, lazy loading, flicker, games, video, and remote desktops are not guaranteed to produce an exact overlap. The recorded breakpoint is the explicit degradation path.

Core currently caps each stitched edge at `MAX_CAPTURE_EDGE` and enforces the existing RGBA decode budget. Oversized requests fail without deleting staged frames.

## Platform behavior

Windows automatic append uses `SendInput` mouse-wheel input and Graphics Capture/fallback frames. The Windows frame-stream interface remains the preferred source when available; Core consumes its timestamped frames through the same ingest path. Real-app focus, protected windows, dynamic pages, and mixed-DPI scenarios still require manual verification.

macOS automatic append calls the helper's accessibility-gated CoreGraphics scroll event and samples frames through the capture backend. A missing Accessibility grant returns `accessibility_permission_denied` with a System Settings recovery path. macOS Xcode build, TCC, and runtime behavior remain unverified on the Windows development host.

Unsupported platforms return `unsupported_platform_backend`; they never report a fake successful scroll or stitch.

## CLI acceptance

The CLI can create fixture frames and stitch them without a display:

```powershell
$env:KITE_CAPTURE_LONG_STATE_DIR = "$env:TEMP\kite-long-state"
kite-cli call capture.long --args-file start.json --json
kite-cli call capture.long --args-file finish.json --json
```

`start.json` shape:

```json
{
  "action": "start",
  "operationId": "long-demo",
  "direction": "vertical",
  "mode": "automatic",
  "minOverlapPixels": 2,
  "fixture": {
    "frames": [
      { "path": "frame-0.png", "capturedAtUnixMs": 1000 },
      { "path": "frame-1.png", "capturedAtUnixMs": 1500 }
    ]
  }
}
```

`finish.json`:

```json
{ "action": "finish", "operationId": "long-demo" }
```

The returned `asset.tempPath` is the stitched PNG. The result also includes frame timestamps, duplicate/overlap metadata, breakpoints, progress, failure details, and the manifest recovery point.
