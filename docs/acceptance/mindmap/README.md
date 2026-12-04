# Kite Mindmap release-gate evidence

Issue: [#299](https://github.com/wyz541/Kite/issues/299)
Parent: [#293](https://github.com/wyz541/Kite/issues/293)

This directory is the source of truth for Mindmap release-gate evidence. The
gate deliberately separates evidence classes:

| Class | Meaning | Can close #299? |
| --- | --- | --- |
| `physical-macos` | Local physical Mac, `kern.hv_vmm_present=0` | Yes, when all gates pass |
| `physical-windows` | Local physical Windows, no hosted/VM markers, operator attestation | Yes, when all gates pass |
| `hosted-macos` | GitHub-hosted macOS VM | No |
| `hosted-windows` | GitHub-hosted `windows-latest` VM | Never |

Every manifest now carries a top-level `evidence_class` and
`release_gate_eligible`. Legacy captures without physical-machine provenance are
conservatively classified as hosted/non-gate evidence. A CI run or a screenshot
from a VM is never silently promoted to physical evidence.

## Fixed release-gate inputs

| Role | Fixture | Required scale |
| --- | --- | --- |
| Capability / performance | `tests/fixtures/mindmap/kite-rust-gpui-capability.xmind` | 3,019 topics |
| Advanced objects | `tests/fixtures/mindmap/acceptance/kite-mindmap-advanced-objects.xmind` | notes, hyperlinks, images, attachment, relationship, boundary, summary |

The advanced fixture is derived from the MIT-licensed XMind 2026 compatibility
fixture and adds a stable boundary, attachment collection, attachment topic and
raw attachment entry. Its manifest pins the SHA-256 and object requirements.

XMind release-gate identity is fixed per platform:

| Platform | Version | Build | Artifact | SHA-256 |
| --- | --- | --- | --- | --- |
| macOS | `27.01.05089` | `2026111606400` | DMG | `c0e0b60650659ef5ebee67b9c76e8c7c94a822d730cb69d075f3af40a32a9382` |
| macOS | `27.01.05089` | `2026111606400` | `Xmind` app executable | `104accf266c705cbe99867cac1a61eaa49e52cc7297a1dc22a0186f67f4c5369` |
| Windows | `27.01.05089` | `202611160719` | signed x64 installer | `4aa219de610ba2040ff9f634afa8ec5b34dceecc8a728722f1409b2a1b21050c` |
| Windows | `27.01.05089` | `202611160719` | `Xmind.exe` | `f7ce67bbfbcaf3552197a1a1efd8671b66892b488056bb3e5fe766b3f72926e5` |

The Windows build identifier differs from macOS. The pinned Windows installer is
`Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe`; its signed payload has
file version `27.1.5089.202611160719`. Do not apply the macOS build `0640` to a
Windows executable.

## Executable infrastructure

### Static audit

```bash
python3 scripts/acceptance/mindmap_release_gate.py audit
```

This verifies committed fixture hashes, capture hashes, evidence classes, and
the canonical baseline presence. It scans both legacy `manifest.json` files and
generated `release-manifest.json` files. Schema-3 release manifests are checked
against `release-manifest.schema.json`, including artifact and capture hashes,
capture roles, native UI evidence, XMind readback bindings and contradiction
state. Schema-2 screenshot manifests are checked against
`screenshot-manifest.schema.json` and re-run structural, pixel, OCR-sidecar,
duplicate-hash, title, and file-hash assertions. It fails if a hosted Windows
manifest claims release-gate eligibility.

### Canonical baseline

```bash
python3 scripts/acceptance/mindmap_release_gate.py baseline --build-core
```

This runs the Rust UI-tree parser against both release fixtures and writes
`tests/fixtures/mindmap/acceptance/release-canonical.json`. The physical macOS
collector additionally compares that Rust hash with the macOS Swift parser.

### Physical macOS collection

```bash
python3 scripts/acceptance/mindmap_release_gate.py macos \
  --build \
  --build-core \
  --xmind-dmg "$HOME/Library/Caches/Homebrew/Cask/xmind--27.01.05089-202611160640.dmg" \
  --xmind-app /Applications/Xmind.app \
  --capture-xmind
```

The collector refuses to run on a VM/hosted runner. It launches the real
SwiftUI editor through `editor-full` and `editor-advanced` acceptance modes. It
requires live `screencapture -l` windows with owner PID/title provenance.
`--capture-xmind` then launches the pinned XMind app separately for each
Kite-written output, applies Apple Vision OCR and pixel checks, rejects first-run
overlays, writes OCR sidecars, and proves XMind did not mutate the input file.
Manual `--xmind-screenshot` inputs are diagnostic-only and cannot become
release-gate eligible. The collector requires a clean Git worktree and stops
with `release_gate_eligible: false` pending human review. After inspecting both
PNGs and OCR sidecars, apply the explicit attestation without recapturing:

```bash
python3 scripts/acceptance/mindmap_release_gate.py finalize-macos \
  --manifest target/mindmap-acceptance/macos-release/release-manifest.json \
  --visual-review-attestation \
    "I visually reviewed both XMind readbacks for markers, TODO, dates, fonts, connectors, advanced objects, and unknown fields."
```

The native UI scenario:

- Open the 3,019-topic capability fixture.
- Search and verify non-empty results.
- Collapse/expand and verify visible-topic counts change.
- Zoom in/out/reset and verify the state sequence.
- Pan and verify the viewport delta.
- Edit a leaf through the Core save path.
- Save, reload from disk, and verify the edited title.
- Restore the original title, save/reload, and verify canonical identity returns.
- Open the advanced-object fixture and verify all seven required object kinds.
- Compare Rust and Swift canonical hashes for both fixtures.

The full physical-macOS runbook is
`docs/acceptance/mindmap/physical-mac/README.md`.

If no XMind screenshot is supplied, the manifest is written with
`release_gate_eligible: false` and `missing` names the exact missing artifact.
The tool never substitutes the Kite screenshot for XMind readback.

### Physical Windows collection

The native Windows command is:

```powershell
.\scripts\acceptance\mindmap_windows_physical.ps1 `
  -KiteExe .\target\release\kite-explorer.exe `
  -NativeUIEvidence C:\evidence\native-ui-windows.json `
  -BuildCore `
  -XMindExe "$env:LOCALAPPDATA\Programs\Xmind\Xmind.exe"
```

The PowerShell wrapper:

1. Refuses `GITHUB_ACTIONS=true`/`CI=true`.
2. Requests explicit physical-machine attestation.
3. Runs Rust Core to produce two Kite-written `.xmind` outputs.
4. Opens those Kite-written outputs, not repository fixtures, for Kite and
   XMind screenshots. If XMind is already running as one window, the temporary
   readback file is opened as a tab, captured only after its title binds to the
   temporary stem, then closed and the original tab title is verified restored.
5. Keeps Rust Core evidence separate from native GPUI evidence. Core output can
   never stand in for a native keyboard, canvas or Inspector interaction.
6. Requires screenshot IDs, output-artifact hashes and the exact Kite executable
   hash in `native-ui-evidence.json`.
7. Records Windows XMind executable hash/version/build and binds each XMind
   screenshot to the corresponding Kite-written output hash.
8. Marks the manifest `physical-windows` only after physical provenance checks.

For a manual workflow, run:

```powershell
cargo build --locked --release --features windows-ui,mindmap-acceptance
cargo build --locked --bin kite-mindmap-acceptance

python scripts/acceptance/mindmap_screenshots.py `
  --repo-root "$PWD" `
  --kite-exe target\debug\kite-explorer.exe `
  --output-dir target\mindmap-acceptance\windows-release\screenshots `
  --capability-fixture target\mindmap-acceptance\windows-release\kite-capability-output.xmind `
  --advanced-fixture target\mindmap-acceptance\windows-release\kite-advanced-objects-output.xmind `
  --xmind-exe "$env:LOCALAPPDATA\Programs\Xmind\Xmind.exe" `
  --xmind-installer target\downloads\xmind\Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe `
  --xmind-version 27.01.05089 `
  --xmind-build 202611160719 `
  --xmind-overlay-attestation "I confirm XMind quick-start, repair, compatibility, and upgrade overlays were dismissed before every readback capture." `
  --xmind-capability-input target\mindmap-acceptance\windows-release\kite-capability-output.xmind `
  --xmind-advanced-input target\mindmap-acceptance\windows-release\kite-advanced-objects-output.xmind `
  --capture-mode acceptance `
  --capture-environment physical `
  --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner." `
  --ocr-command C:\tools\tesseract\tesseract.exe `
  --xmind-close-existing

python scripts/acceptance/mindmap_release_gate.py windows `
  --kite-exe target\release\kite-explorer.exe `
  --output target\mindmap-acceptance\windows-release `
  --reuse-core `
  --screenshots-dir target\mindmap-acceptance\windows-release\screenshots `
  --screenshots-manifest target\mindmap-acceptance\windows-release\screenshots\manifest.json `
  --native-ui-evidence C:\evidence\native-ui-windows.json `
  --xmind-exe "$env:LOCALAPPDATA\Programs\Xmind\Xmind.exe" `
  --xmind-installer target\downloads\xmind\Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe `
  --xmind-version 27.01.05089 `
  --xmind-build 202611160719 `
  --xmind-readback "kite-capability-output=C:\evidence\xmind27-capability.png" `
  --xmind-readback "kite-advanced-objects-output=C:\evidence\xmind27-advanced-objects.png" `
  --xmind-overlay-attestation "I confirm XMind quick-start, repair, compatibility, and upgrade overlays were dismissed before every readback capture." `
  --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner."
```

The exact physical Windows runbook is in
`docs/acceptance/mindmap/windows-physical/README.md`.

### Final validation

```bash
python3 scripts/acceptance/mindmap_release_gate.py validate \
  --macos-manifest docs/acceptance/mindmap/physical-macos/release-manifest.json \
  --windows-manifest docs/acceptance/mindmap/windows-physical/release-manifest.json
```

`validate` first applies the committed schema to both manifests. It then requires
both to be physical and release-gate eligible, with verified artifacts and
captures, native SwiftUI/GPUI evidence, round-trip-clean Core output, complete
advanced objects, platform-specific XMind executable evidence, and XMind
readback screenshots tied to both Kite-written outputs. Finally it requires the
two canonical hashes to equal each other and the committed baseline. Hosted
Windows evidence is rejected even if CI is green.

## Current evidence status

As of the hardened evidence audit:

- The required Windows XMind package is now available as version
  `27.01.05089`, build `202611160719`, and its executable SHA-256 is pinned in
  both the screenshot collector and release-gate collector. The official
  installer/build and SHA-256 are also pinned. The older local `27.01.05088`
  package remains diagnostic-only and cannot pass the gate.
- A hosted Windows diagnostic manifest using the pinned build/executable now
  records `executable_pin_status: pinned` and a matching executable hash. That
  is still not physical or XMind release acceptance and leaves
  `acceptance_validated: false`.
- Acceptance requires a clean worktree at the captured commit
  (`git.working_tree_dirty: false`).
- The legacy Windows captures are diagnostic-only. They used weak non-black
  pixel checks, contain a first-run XMind overlay, have no OCR/title binding,
  and are explicitly `acceptance_validated: false`.
- No hardened physical-Windows evidence exists.
- No independently validated physical-macOS XMind `27.01.05089` clean
  readback exists. Older physical-mac files are historical self-reported
  artifacts with `release_gate_eligible: false` and are not accepted by the
  current evidence contract.
- The repository therefore has no current manifest that can close #299.

## Gate closure rule

Do not close #299 or re-label Mindmap as XMind 1:1 complete until:

1. `audit` passes.
2. Physical macOS collector produces `release_gate_eligible: true`.
3. Physical Windows collector produces `release_gate_eligible: true`.
4. Both physical collectors use exactly XMind `27.01.05089`; macOS uses build
   `2026111606400` and Windows uses build `202611160719`. Each manifest records
   the platform-specific executable hash, pinned Windows installer identity, and
   clean readbacks for both Kite-written outputs.
5. Every screenshot passes OCR title/marker, structure, pixel, uniqueness,
   manifest-hash, DPI and provenance assertions.
6. `validate` reports `status: passed`.
7. Screenshots show the real OS and Kite/XMind builds with no first-run overlay.
