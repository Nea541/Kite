# Physical Windows acceptance runbook

Issue: [#299](https://github.com/wyz541/Kite/issues/299)

This run must happen on physical Windows hardware. UTM, Parallels, VMware,
Hyper-V, VirtualBox, QEMU and GitHub-hosted `windows-latest` are not acceptable
for `physical-windows` evidence.

## Evidence status

The advanced-object controls for relationships, boundaries, summaries, notes,
hyperlinks, image references, and attachments are implemented in the Windows GPUI
editor and have automated Core/controller coverage. They are not current Windows
UI gaps.

Automated coverage is not physical acceptance. Physical Windows interaction
captures and clean XMind `27.01.05089` readback still have not been accepted.
Keep this runbook and the release gate open until every collection, readback,
cross-platform equality, and manual visual check below passes.

## 1. Prerequisites

- Windows 10/11 x64 with a local interactive desktop session.
- Rust stable and Visual Studio C++ build tools.
- Python 3.11+.
- XMind desktop exactly `27.01.05089`, build `202611160719` (signed Windows x64 installer/executable pins are recorded in the acceptance README).
- Official installer `Xmind-for-Windows-x64bit-27.01.05089-202611160719.exe`
  with SHA-256
  `4aa219de610ba2040ff9f634afa8ec5b34dceecc8a728722f1409b2a1b21050c`.
- The first-run XMind license/quick-start overlay has been dismissed once.
- Tesseract OCR on `PATH` or supplied with `--ocr-command`.

> The current development machine has XMind `27.01.05088`
> (`27.1.5088.202611110744`). It is not acceptable release evidence. The
> capture script fails closed when the detected version or build does not
> match exactly. A declared `--xmind-version` never substitutes for missing
> executable detection.
>
> The installer hash, FileVersion and installed executable version/build are
> all fail-closed checks. The 05088/`202611110744` installation is rejected.
- Checkout of the exact PR commit under review with a clean worktree
  (`git status --porcelain` empty) when acceptance is attempted.

Verify the machine is not virtual:

```powershell
Get-CimInstance Win32_ComputerSystem |
  Select-Object Manufacturer, Model, NumberOfLogicalProcessors, TotalPhysicalMemory
Get-CimInstance Win32_BIOS | Select-Object SerialNumber
```

Stop if the model/manufacturer contains `Virtual`, `VMware`, `VirtualBox`,
`Parallels`, `QEMU`, `KVM`, `Hyper-V` or `UTM`.

## 2. Build

```powershell
cargo fmt --all -- --check
cargo test --locked --lib mindmap -- --test-threads=1
cargo clippy --locked --all-targets --features windows-ui,mindmap-acceptance -- -D warnings
cargo build --locked --release --features windows-ui,mindmap-acceptance
cargo build --locked --bin kite-mindmap-acceptance
```

The full GPUI keyboard test binary is intentionally not a per-PR Windows CI gate:
it compiles the entire application as a test binary and exceeds the hosted runner
budget. Run it on physical Windows through the acceptance script with
`-RunGpuNativeTests`, or explicitly with:

```powershell
$env:CARGO_PROFILE_TEST_DEBUG = "0"
$env:CARGO_PROFILE_TEST_OPT_LEVEL = "0"
$env:RUST_MIN_STACK = "33554432"
cargo test --locked --features windows-ui --bin kite-explorer mindmap_window::keyboard_tests -- --test-threads=1
```

Run the strict native performance gate on the same physical machine after building
the release binary:

```powershell
python scripts/performance/mindmap_ui_windows.py `
  --repo-root "$PWD" `
  --kite-exe target\release\kite-explorer.exe `
  --output-dir target\mindmap-performance\windows-release `
  --frames 120
```

## 3. Keyboard and native-input acceptance

Issue #296 is covered by a repository-owned driver that sends real Win32
messages to the GPUI HWND and inspects controls through UI Automation. It also
requires an opt-in JSONL trace from the acceptance build, so a model/unit test
or a screenshot-only claim cannot pass the gate.

```powershell
python -m pip install --disable-pip-version-check pillow psutil pywin32 pywinauto

python scripts/acceptance/mindmap_windows_keyboard.py `
  --repo-root "$PWD" `
  --kite-exe target\debug\kite-explorer.exe `
  --fixture tests\fixtures\mindmap\xmind-zen-multisheet.xmind `
  --output-dir target\mindmap-acceptance\windows-keyboard `
  --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner."
```

Run this on a physical Windows desktop with an interactive session. The driver
uses foreground OS key events only for modifier combinations (`Alt+Up/Down` and
`Ctrl+O/N/Shift+S`), and restores the previous foreground window when it exits.
It writes:

- `mindmap-windows-keyboard.json` with per-step status, window dimensions,
  commit, executable SHA-256, trace SHA-256, UIA dialog records and screenshot
  hashes;
- `screenshots/*.png` for initial focus, keyboard chain, reorder, inline edit,
  search, Inspector date input, IME and final window;
- `mindmap-keyboard.trace.jsonl` containing the actual GPUI focus, navigation,
  edit and dialog events.

The IME step injects the Win32 `WM_IME_COMPOSITION` path and fails closed unless
the installed input method produces a fresh post-completion result and the
Chinese text is committed through the inline input. `pywinauto` UIA is required
for the Inspector control probe. A failed run exits non-zero and retains the
failed evidence; do not relabel it as acceptance.

## 4. Capture Kite screenshots

Generate both Kite-written `.xmind` artifacts before opening them in either
editor. The physical wrapper does this automatically; for a manual run:

```powershell
target\debug\kite-mindmap-acceptance.exe `
  tests\fixtures\mindmap\kite-rust-gpui-capability.xmind `
  target\mindmap-acceptance\windows-release\kite-capability-output.xmind `
  --output target\mindmap-acceptance\windows-release\core\capability.core.json `
  --expected-topics 3019

target\debug\kite-mindmap-acceptance.exe `
  tests\fixtures\mindmap\acceptance\kite-mindmap-advanced-objects.xmind `
  target\mindmap-acceptance\windows-release\kite-advanced-objects-output.xmind `
  --output target\mindmap-acceptance\windows-release\core\advanced.core.json `
  --advanced-required
```

```powershell
python -m pip install pillow psutil pywin32
# Install Tesseract separately and replace this path as needed.
python scripts/acceptance/mindmap_screenshots.py `
  --repo-root "$PWD" `
  --kite-exe target\release\kite-explorer.exe `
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
```

Required screenshots:

- `windows-capability-editor.png`: 3,019-topic capability fixture.
- `windows-advanced-objects-editor.png`: advanced-object fixture.
- Conversion preview screenshots remain useful CI regression evidence.

Do not crop or retouch screenshots. Record native dimensions and SHA-256. The
capture script writes OCR sidecars, uniqueness checks, structural/pixel metrics,
and a false manifest to a sibling `*.rejected-*` directory if any acceptance
assertion fails. A rejected run never replaces previously published evidence.

## 5. Verify XMind 27.01 readback

The screenshot command above opens the two **Kite-written outputs** in XMind
27.01 and records `windows-xmind-capability.png` and
`windows-xmind-advanced-objects.png` in the screenshot manifest. Verify those
captures show:

1. `target/mindmap-acceptance/windows-release/kite-capability-output.xmind`
2. `target/mindmap-acceptance/windows-release/kite-advanced-objects-output.xmind`

Do not use the repository fixtures for this step. Opening a fixture only proves
that XMind can read repository input; it does not prove that Kite's writer
produced a file that XMind can read.

For each screenshot:

- Close the quick-start overlay.
- Fit the canvas so the topic hierarchy and connectors are visible.
- Include the XMind version/build in the evidence note.
- Save as PNG without image editing.
- Record SHA-256 with `Get-FileHash -Algorithm SHA256`.

The capture tool supports the common single-window/tab case: it waits for the
temporary file stem in the existing XMind window title, captures that window,
sends `Ctrl+W` only to the temporary tab, then verifies the original window title
is restored. A failed restoration rejects the run. Manual `--xmind-readback`
images have no title/session provenance and therefore cannot produce an eligible
physically attested manifest; use them only for diagnosis.

Suggested filenames:

```text
C:\evidence\xmind27-capability.png
C:\evidence\xmind27-advanced-objects.png
```

## 6. Produce native UI interaction evidence

The Windows collector deliberately does not treat Rust Core output as native UI
evidence. Supply a JSON file conforming to
[`native-ui-evidence.schema.json`](../native-ui-evidence.schema.json) and
containing one passed observation for open, search, collapse, zoom, pan, edit,
save, reopen and advanced objects. The `advanced_objects` observation must cover
the implemented relationship, boundary, summary, note, hyperlink, image-reference
and attachment surfaces, including the resulting editor state. Every
observation must reference the physical Windows Kite screenshot IDs from the
screenshot manifest, use
physical Windows Kite screenshot IDs from the screenshot manifest, use
`observed_via: gpui-interaction`, and use this exact attestation:

```text
I confirm these observations came from the native Kite UI, not Rust Core output.
```

The evidence file must contain the SHA-256 of the exact `kite-explorer.exe`
under test. Evidence copied or relabelled from a Rust Core report is rejected.

## 7. Produce the physical manifest

```powershell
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

The command refuses hosted/VM environments and prints the manifest path. A
non-zero exit with `release_gate_eligible: false` means the gate is still open;
never edit the manifest by hand to make it pass.

## 8. Commit evidence

Copy the generated manifest and screenshots into:

```text
docs/acceptance/mindmap/windows-physical/
```

Run:

```powershell
python scripts/acceptance/mindmap_release_gate.py audit
python .github/scripts/check-privacy.py
```

Then run the cross-platform final validation on either platform:

```bash
python3 scripts/acceptance/mindmap_release_gate.py validate \
  --macos-manifest docs/acceptance/mindmap/physical-macos/release-manifest.json \
  --windows-manifest docs/acceptance/mindmap/windows-physical/release-manifest.json
```

## 9. Manual visual checklist

The automated report covers model state and hashes. The operator must also
visually confirm on the physical Windows screenshots:

- 3,019-topic file opens and remains responsive.
- Search narrows the outline.
- Collapse/expand, zoom, pan and selection work.
- Inline edit, save and reopen preserve the edit.
- Markers, TODO completion, dates, fonts, connectors and styles render in the
  implemented editor surface.
- Relationship lines, boundaries, summaries, notes, hyperlinks, image
  references, and attachments can be created or edited through the Inspector,
  remain visible after save/reopen, and preserve the intended target topics.
- XMind `27.01.05089` displays the same hierarchy and does not show a
  compatibility warning or repair prompt.

Relationship, boundary, summary, rich-note, hyperlink, image-reference, and
attachment behavior is implemented and has automated coverage, but it is not yet
physically verified. Do not mark these surfaces as accepted until the physical
Windows native interaction evidence and the clean XMind `27.01.05089` readback
are captured and pass the release gate.
