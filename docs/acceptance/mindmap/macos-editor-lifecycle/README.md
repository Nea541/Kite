# macOS Mindmap editor lifecycle captures

Programmatic physical-Mac captures for the macOS Slice 2/3 editor work in #186.
They were produced by `scripts/acceptance/mindmap_screenshots_macos.sh` using
the debug `KiteMindmapDev` app and `screencapture -l`.

- Date: 2026-11-30
- Host: MacBook Pro `MacBookPro18,2`, Apple M1 Max, 64 GB
- OS: macOS 27.0.1 build `26A434`
- Hypervisor marker: `kern.hv_vmm_present = 0` (physical Mac)
- Source: working tree based on `8915306`

## Captures

- `macos-mindmap-editor.png`: baseline editor with native AppKit text overlay
  support, current sheet, document graph inspector, markers, TODO and dates.
- `macos-mindmap-tabs.png`: two documents in the right-column Mindmap document
  tab strip. The acceptance readiness record also requires `documentTabCount >= 2`.
- `macos-mindmap-sheets.png`: switched to sheet 2 of a generated two-sheet
  `.xmind`; the sheet picker shows `Delivery`. Structural tree controls are
  visibly disabled because the current Core edit DTO only targets sheet 0.
- `macos-mindmap-native-text-overlay.png`: focused native `NSTextView`
  overlay for multi-line title editing. Marked-text/IME commit/cancel behavior
  is covered by `MindmapEditorLifecycleSmoke`; the screenshot itself is not
  claimed as proof of a completed IME composition.
- `macos-mindmap-content-editor.png`: advanced content inspector for note,
  hyperlink, image reference, attachment, relationship, boundary, and summary
  editing through the sheet-aware Core object commands.
- `macos-mindmap-relationships.png`: relationship, boundary, and summary
  overlays rendered on the canvas after editing.

`manifest.json` records the host, physical-Mac marker, app hash, image hashes and
pixel dimensions.

These screenshots do not replace the remaining XMind 27.01 readback, hard-kill
recovery, per-run rich-text, relationship/boundary rendering, or Core/P0 gates.
