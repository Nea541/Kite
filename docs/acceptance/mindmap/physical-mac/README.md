# Physical Mac and XMind 27.01 release-gate evidence

Captured on 2026-11-29 from a local physical Mac, not a GitHub-hosted
`macos-26-arm64` runner and not a VM.

- Host: MacBook Pro `MacBookPro18,2`
- CPU: Apple M1 Max, 10 cores
- Memory: 64 GB
- OS: macOS 27.0.1, build `26A434`
- Hypervisor marker: `kern.hv_vmm_present = 0`
- Original Kite captures: `b632d3d2850e5a1db45ca23d08c62abff7e1a8dc`
- Acceptance base for the synchronized TODO fixture and clean readback:
  `c00b6c6cf21d414ac398f2e95c2d44785d1109b6`
- Kite app: debug `KiteMindmapDev`, version `0.6.98`
- XMind: `27.01.05089`, build `2026111606400`

The three Kite captures were produced by
`scripts/acceptance/mindmap_screenshots_macos.sh` with `screencapture -l`.
The fixture copies were placed under a temporary directory before capture so
the evidence does not expose a personal home-directory path. The script
verified that each resulting image is at least 600x400 pixels and recorded the
capture backend; all three captures used `screencapture`, not the
`cacheDisplay` fallback.

The XMind readback was captured from the official XMind `27.01.05089` DMG
(`Xmind-for-macOS-27.01.05089-202611160640.dmg`). The first-run license and
quick-start prompts were completed manually once, then the acceptance package
was opened and the canvas was captured with `screencapture -l`. No quick-start
overlay is visible.

## Captures

- `macos-mindmap-editor.png`: native SwiftUI Mindmap editor on physical Mac
  hardware, including the outline, canvas, graph/connector inspector, TODO
  controls, markers, dates, and Rust Core status.
- `macos-conversion-preview.png`: Markdown conversion preview with rules,
  counts, warnings, sample tree, and output controls.
- `macos-text-preview.png`: low-confidence TXT preview with the explicit
  confidence warning and inferred tree.
- `xmind27-clean-readback.png`: XMind 27.01 opening
  `kite-mindmap-format-v1.xmind` with the whole canvas visible. The marker row,
  completed TODO marker, date-labeled topic, styled/highlighted root and child,
  and rounded dashed connectors are visible.

The fixture includes both XMind 27.1 top-level task fields and Kite's canonical
`task-done` marker. XMind 27.01 renders the marker as a completed check, while
`tests/mindmap_ffi_format.rs` verifies that both representations resolve to the
same completed TODO state and survive save/reopen.

Hashes, dimensions, app/fixture hashes, and validation text are recorded in
`manifest.json`.

## Reproduction

```bash
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
KITE_BUILD_PROFILE=debug bash apps/macos/build.sh
bash scripts/acceptance/mindmap_screenshots_macos.sh
```

For a privacy-safe physical capture, run the same script with fixture copies
under a temporary root and set `KITE_MINDMAP_ACCEPTANCE_APP` to the built debug
app. The XMind readback requires opening the fixture in the installed or
mounted XMind 27.01 app and dismissing the first-run prompts.
