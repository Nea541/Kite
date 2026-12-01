# Physical Windows acceptance runbook

Issue: [#299](https://github.com/wyz541/Kite/issues/299)

This run must happen on physical Windows hardware. UTM, Parallels, VMware,
Hyper-V, VirtualBox, QEMU and GitHub-hosted `windows-latest` are not acceptable
for `physical-windows` evidence.

## 1. Prerequisites

- Windows 10/11 x64 with a local interactive desktop session.
- Rust stable and Visual Studio C++ build tools.
- Python 3.11+.
- XMind desktop `27.01.05089`, build `2026111606400`.
- The first-run XMind license/quick-start overlay has been dismissed once.
- Checkout of the exact PR commit under review.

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

## 3. Capture Kite screenshots

```powershell
python -m pip install pillow psutil pywin32
python scripts/acceptance/mindmap_screenshots.py `
  --repo-root "$PWD" `
  --kite-exe target\release\kite-explorer.exe `
  --output-dir target\mindmap-acceptance\windows-release\screenshots `
  --evidence-class physical-windows `
  --skip-xmind
```

Required screenshots:

- `windows-capability-editor.png`: 3,019-topic capability fixture.
- `windows-advanced-objects-editor.png`: advanced-object fixture.
- Conversion preview screenshots remain useful CI regression evidence.

Do not crop or retouch screenshots. Record native dimensions and SHA-256.

## 4. Capture XMind 27.01 readback

Open copies of both generated fixtures in XMind 27.01:

1. `tests/fixtures/mindmap/kite-rust-gpui-capability.xmind`
2. `tests/fixtures/mindmap/acceptance/kite-mindmap-advanced-objects.xmind`

For each screenshot:

- Close the quick-start overlay.
- Fit the canvas so the topic hierarchy and connectors are visible.
- Include the XMind version/build in the evidence note.
- Save as PNG without image editing.
- Record SHA-256 with `Get-FileHash -Algorithm SHA256`.

Suggested filenames:

```text
C:\evidence\xmind27-capability.png
C:\evidence\xmind27-advanced-objects.png
```

## 5. Produce the physical manifest

```powershell
python scripts/acceptance/mindmap_release_gate.py windows `
  --kite-exe target\release\kite-explorer.exe `
  --output target\mindmap-acceptance\windows-release `
  --screenshots-dir target\mindmap-acceptance\windows-release\screenshots `
  --xmind-screenshot C:\evidence\xmind27-capability.png `
  --xmind-screenshot C:\evidence\xmind27-advanced-objects.png `
  --physical-attestation "I confirm this is physical hardware, not a VM or hosted runner."
```

The command refuses hosted/VM environments and prints the manifest path. A
non-zero exit with `release_gate_eligible: false` means the gate is still open;
never edit the manifest by hand to make it pass.

## 6. Commit evidence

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

## 7. Manual visual checklist

The automated report covers model state and hashes. The operator must also
visually confirm on the physical Windows screenshots:

- 3,019-topic file opens and remains responsive.
- Search narrows the outline.
- Collapse/expand, zoom, pan and selection work.
- Inline edit, save and reopen preserve the edit.
- Markers, TODO completion, dates, fonts, connectors and styles render.
- Note, hyperlink, image badge, attachment badge, relationship curve, boundary
  and summary badge are visible.
- XMind 27.01 displays the same hierarchy and does not show a compatibility
  warning or repair prompt.
