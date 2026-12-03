# Physical macOS release-gate collection

Issue: [#299](https://github.com/wyz541/Kite/issues/299)

This directory contains historical captures only. They remain
`release_gate_eligible: false`; do not cite them as current acceptance proof.

Current acceptance evidence must be generated after the collector commit is
clean and pushed. The collector refuses hosted runners and VMs by requiring
`sysctl -n kern.hv_vmm_present = 0`.

## Prerequisites

- A logged-in physical Mac with the display unlocked.
- XMind `27.01.05089` build `2026111606400` installed at a stable path, for
  example `/Applications/Xmind.app`.
- The pinned XMind DMG:
  `$HOME/Library/Caches/Homebrew/Cask/xmind--27.01.05089-202611160640.dmg`.
- Screen Recording permission for the terminal running the collector.
- Automation permission for `System Events`/`osascript` if macOS requests it.
- XMind first-run, sign-in, and onboarding overlays dismissed before this run.
- A clean Git worktree at the exact commit being accepted.
- Pillow available to the collector Python. The repository Python environment
  currently provides it; otherwise install `pillow` into the same interpreter.

## One-command collection

From the repository root:

```bash
python3 scripts/acceptance/mindmap_release_gate.py macos \
  --build \
  --build-core \
  --xmind-dmg "$HOME/Library/Caches/Homebrew/Cask/xmind--27.01.05089-202611160640.dmg" \
  --xmind-app /Applications/Xmind.app \
  --capture-xmind
```

The command performs these checks:

1. Confirms the physical-host marker, pinned DMG, pinned XMind executable hash,
   and exact XMind version/build.
2. Builds and runs the Rust Core acceptance binary against both fixed fixtures.
3. Opens both Kite-written outputs in the SwiftUI acceptance modes and requires
   `screencapture -l`, a live owner PID, a matching live window title, and
   non-flat pixels.
4. Refuses to reuse an already-running XMind process.
5. Launches XMind separately for each Kite-written output, verifies the live
   window belongs to the launched PID and artifact filename, and requires
   `screencapture -l` plus Apple Vision OCR.
6. Rejects first-run/sign-in overlay markers and missing fixture-specific OCR
   terms.
7. Checks that XMind did not modify the opened Kite output, stores an OCR
   sidecar, screenshot hash, window metadata, DPI/scale, and source-artifact
   binding in the manifest.
8. Leaves visual review blocked until the operator has inspected the generated
   PNGs and OCR sidecars.

Intermediate XMind/Kite windows are terminated by the collector. If any
permission or cleanup prompt blocks capture, the command fails instead of
falling back to an in-process bitmap.

## Expected output

```text
target/mindmap-acceptance/macos-release/release-manifest.json
target/mindmap-acceptance/macos-release/xmind27-kite-capability-output-1.png
target/mindmap-acceptance/macos-release/xmind27-kite-advanced-objects-output-2.png
target/mindmap-acceptance/macos-release/ocr/*.txt
```

The capture command exits `2` with `release_gate_eligible: false` while the
human visual-review gate is pending. Inspect both PNGs and their `ocr/*.txt`
sidecars for markers, TODO, dates, fonts, connectors, advanced objects, and
unknown-field preservation. Only after that review, finalize the same captured
manifest without recapturing screenshots:

```bash
python3 scripts/acceptance/mindmap_release_gate.py finalize-macos \
  --manifest target/mindmap-acceptance/macos-release/release-manifest.json \
  --visual-review-attestation \
    "I visually reviewed both XMind readbacks for markers, TODO, dates, fonts, connectors, advanced objects, and unknown fields."
```

`finalize-macos` preserves the reviewed capture hashes and exits `0` only if
every remaining release-gate check passes. It also requires the exact commit
recorded by the collector and a clean worktree. Never edit a blocked manifest
by hand.

## Validation

```bash
python3 scripts/acceptance/mindmap_release_gate.py audit
python3 scripts/acceptance/mindmap_release_gate.py validate \
  --macos-manifest target/mindmap-acceptance/macos-release/release-manifest.json \
  --windows-manifest target/mindmap-acceptance/windows-release/release-manifest.json
```

`validate` still requires the independent physical Windows manifest and exact
cross-platform canonical equality. A successful physical macOS run does not
close #299 by itself.
