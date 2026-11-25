# Kite × Plico Windows Shell Lab

Standalone Windows prototype for evaluating [SunDoge/plico](https://github.com/SunDoge/plico) as a shader-backed Liquid Glass shell for Kite.

This prototype is intentionally isolated from the production `Kite.exe` and from the macOS SwiftUI/AppKit shell. **Stable GPUI remains the production Windows shell.** Plico is an independent experiment; it does not share the production window lifecycle, does not become a production dependency, and does not imply a GPUI → Plico migration.

Plico is pinned to commit `8fb5f79d59e8da46bb818d507ed23ceafb2a63c1`.

## What this prototype demonstrates

- Continuous navigation band: tabs, breadcrumb/path, search, actions, and glass mode switch in one `LiquidGlass` surface.
- Multi-island comparison layout via `--islands`.
- Sidebar structure surface with regular/clear glass and elevation.
- Four-column file browser at 1920px, three columns at 1280px.
- Max Glass experimental mode: column cards, column headers, preview panel, status bar, path strip, selected rows, navigation items, and action buttons all use `LiquidGlass` materials.
- Preview panel and its floating control both use glass materials.
- Bottom status bar also uses glass; the earlier function-layer-only prototype constraint is intentionally removed.
- Regular / Clear, light / dark, compact density, opaque fallback, 100% / 200% capture scale, and narrow-window states.
- Real top-level directory data from the repository, with a fallback fixture when the directory is unavailable.

## Implementation note

Plico's `Layout` is a consuming builder and does **not** have a `Drop`-based commit path. A childless background layer written as `column(cx).background(...);` is never declared. The prototype therefore calls `.end()` on every background blob/line; otherwise the glass shader samples a flat base and looks like a plain tinted panel. This was the first cause of the earlier "no Liquid Glass" appearance, not a lack of Plico material support.

## Run

From the repository root:

```powershell
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml -- --clear
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml -- --dark
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml -- --dark --compact
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml -- --islands
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml -- --opaque
```

The first build fetches Plico from the pinned commit in `Cargo.toml`.

### Real directory fixture

By default the file columns read the repository root through `CARGO_MANIFEST_DIR/../..`. To review a different directory:

```powershell
$env:KITE_PLICO_FIXTURE_ROOT = "D:\some\real\directory"
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml
```

## Reproducible captures

The capture path uses Plico's offscreen wgpu renderer, not `MainWindowHandle`/`PrintWindow`, so it is deterministic and does not depend on window creation timing.

```powershell
powershell -ExecutionPolicy Bypass -File prototypes/plico-shell-windows/scripts/capture-windows.ps1
```

The script writes twelve review artifacts under `reports/`:

| State | Purpose |
| --- | --- |
| `regular-light.png` | 1920×1080, Regular glass, light |
| `clear-light.png` | 1920×1080, Clear glass, light |
| `regular-dark.png` | 1920×1080, Regular glass, dark |
| `clear-dark.png` | 1920×1080, Clear glass, dark |
| `regular-light-200.png` | 200% scale, light |
| `regular-dark-200.png` | 200% scale, dark |
| `compact-dark.png` | Compact density |
| `islands-light.png` | Multi-glass-island navigation comparison |
| `islands-dark.png` | Multi-glass-island navigation comparison, dark |
| `opaque-light.png` | Opaque fallback / glass disabled |
| `narrow-light.png` | 1280×800 narrow window |
| `narrow-dark.png` | 1280×800 narrow window, dark |
| `glass-bench-regular.png` | Isolated Plico glass capability bench |

Individual captures can also be produced directly:

```powershell
cargo run --manifest-path prototypes/plico-shell-windows/Cargo.toml -- `
  --capture prototypes/plico-shell-windows/reports/regular-light.png `
  --width 1920 --height 1080
```

## Review checklist

- The first screen makes navigation, content, selection, preview, and status layers distinguishable.
- Four file columns and Preview remain visible at 1920×1080.
- Three file columns and Preview remain usable at 1280×800.
- Selected row, hover, focus, and drag-target semantics remain readable even with glass applied.
- Regular vs. Clear is visible without relying on color alone.
- Opaque fallback preserves hierarchy.
- The floating clear control remains readable over the preview surface.
- 200% capture scale has no clipping or layout collapse.
- The status bar is visible and does not overlap the content area.

## Current verification

Passed locally on Windows:

```powershell
cargo fmt --manifest-path prototypes/plico-shell-windows/Cargo.toml -- --check
cargo check --manifest-path prototypes/plico-shell-windows/Cargo.toml
cargo clippy --manifest-path prototypes/plico-shell-windows/Cargo.toml -- -D warnings
powershell -ExecutionPolicy Bypass -File prototypes/plico-shell-windows/scripts/capture-windows.ps1
```

The capture script validates every output file is non-trivial and reports its byte size.

## Known limitations

- Plico is alpha / 0.1.0; APIs and rendering behavior may change.
- This is application-internal WGSL glass, not macOS `NSGlassEffectView` or another system-native material.
- Plico cannot sample other windows or the desktop; the prototype uses an in-window backdrop.
- Input method composition, Narrator/accessibility, keyboard focus order, mixed-DPI monitor transitions, Windows 10 fallback, packaging, signing, and long-running performance are not yet accepted.
- The prototype does not implement file operations, persistence, Agent, Git, settings, or production shell integration.
- The repository's generated PNGs are review artifacts and are ignored by Git.

## Decision boundary

This prototype answers whether Plico's shader-backed glass has enough expressive range to justify continuing the independent experiment. It does **not** answer whether Plico should replace GPUI. A production ADR is allowed only after the hard gates in [Discussion #170](https://github.com/wyz541/Kite/discussions/170) and [Issue #168](https://github.com/wyz541/Kite/issues/168) are satisfied.

For this prototype, the earlier function-layer-only application constraint is removed: glass is applied aggressively across Kite × Plico surfaces. Production GPUI remains a separate, stable boundary and is not changed by this experiment.
