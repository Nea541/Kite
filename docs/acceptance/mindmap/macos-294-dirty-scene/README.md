# Mindmap #294 physical macOS captures

These captures were taken from the native macOS app on a physical Mac with
`screencapture -l` against the live Mindmap window. They are scoped to #294 and
are not a release-gate attestation.

Fixture: `tests/fixtures/mindmap/xmind-zen-multisheet.xmind` (SHA-256
`839c9a3caa8e3e4ff6a21ea3fc334d0ff4bfb85a89ce9a8ce56999bcb6fbf8b0`).

- `macos-mindmap-294-zen-sheet0-detached.png` shows the detached `Floating Topic` and its attached children on sheet 1.
- `macos-mindmap-294-zen-sheet0-dirty-detached.png` shows an inline dirty edit while the detached subtree remains on the canvas.
- `macos-mindmap-294-zen-sheet1.png` shows the second sheet after switching sheets.

The manifest records the physical-host marker, live window sizes, hashes, app
binary hash, fixture hash, and literal `screencapture` backend.
