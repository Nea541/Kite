
# Kite Mindmap programmatic acceptance captures

These screenshots are generated on Windows by
`scripts/acceptance/mindmap_screenshots.py`. The script uses `PrintWindow`
against native HWNDs; it does not use accessibility automation, mouse-coordinate
clicking, or Computer Use.

On macOS, `scripts/acceptance/mindmap_screenshots_macos.sh` launches the
debug app through a deterministic acceptance environment, waits for the
SwiftUI model to become ready, reads the native window number from a JSON
handoff, and captures it with `screencapture -l`. It also uses no
accessibility automation, mouse-coordinate clicking, or Computer Use. The
macOS runner is a hosted macOS VM, so its artifact is CI platform evidence,
not physical-hardware evidence.

Build prerequisites:

```powershell
cargo build --locked --features windows-ui,mindmap-acceptance
py -m pip install pillow psutil pywin32
python scripts/acceptance/mindmap_screenshots.py `
  --repo-root <repo> `
  --kite-exe <repo>/target/debug/kite-explorer.exe `
  --output-dir <output>
```

The script writes:

- `windows-conversion-preview.png`: the real conversion window after preview
  analysis, including rules, counts, warnings, sample tree, and overwrite option.
- `windows-text-preview.png`: the low-confidence TXT path, including inferred
  structure, warnings, and skipped/flattened content.
- `windows-mindmap-editor.png`: the real Windows editor rendering the acceptance
  XMind package, including outline, canvas nodes/connectors, markers, TODO state,
  and the format inspector.
- `xmind27-readback.png`: historical Windows capture of XMind 27.1 opening
  the same package independently. The first-run quick-start overlay is
  visible. The clean full-canvas release-gate capture is
  `../physical-mac/xmind27-clean-readback.png`; it shows the completed
  `task-done` marker, whose state is synchronized with the modern 27.1 task
  fields and checked by the fixture integrity test.

The sample package is `tests/fixtures/mindmap/acceptance/kite-mindmap-format-v1.xmind`.
It includes markers, modern XMind task fields with the synchronized completed
`task-done` marker, styled nodes, a rounded dashed connector, dates, and
preserved unknown package data.

The exact capture hashes, executable/file hashes, platform metadata, and
fixture hashes are recorded in `manifest.json`. The XMind entry may be supplied
with `--xmind-image` after a manual first-run dismissal; that path is marked as
`capture_source: prebuilt` and remains a PrintWindow capture, not a fabricated
or accessibility-derived image.
