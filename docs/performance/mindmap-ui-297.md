# Mindmap native UI performance report (#297)

Status: physical macOS performance acceptance passed on 2026-12-03; physical
Windows acceptance remains required before #297 may close.

## Fixed data

| Data | SHA-256 |
| --- | --- |
| `tests/fixtures/mindmap/kite-rust-gpui-capability.xmind` | `46030710c6396bd99a322c67c1f048d1820dde2abdf751bfc9c4678ed1a93a8e` |
| Dense 5,000-topic native-UI tree | Generated deterministically by `scripts/performance/mindmap_ui_perf_contract.py` for both native drivers; the Rust model test uses its own flat synthetic tree |

## Evidence classes

1. `mindmap_ui_performance` validates model-side scene readiness, 3,019/5,000
   node handling, stable bounded search, collapsed descendant removal, and
   viewport culling at the 500/2,000 visible-node targets.
2. `scripts/performance/mindmap_ui_windows.py` records real Windows GPUI
   interaction frames. Its JSON includes the executable hash, fixture hash,
   rendered node/edge counts, RSS before/after, pan/zoom p95, per-scenario
   status, and validation errors.
3. The macOS Canvas emits the same JSON event names when
   `KITE_MINDMAP_PERF_TRACE=1`; `scripts/performance/mindmap_ui_macos.sh`
   drives real CoreGraphics pan/zoom input, applies the same hard gates, and
   must be run on a physical Mac before acceptance.

## Hard acceptance gates

Both platform drivers write a report even on failure and return non-zero when
any gate fails:

- a `mindmap_ready` event with positive open/interactive time and node count;
- at least one native frame plus at least 20 pan and 20 zoom samples;
- a passing 500-visible-node scenario at p95 `≤ 16.7 ms`;
- a passing 2,000-visible-node scenario at p95 `≤ 33 ms`;
- positive rendered node/edge peaks, with the node peak meeting the scenario tier.

The scripts test pan and zoom p95 separately. A single pan event or a blank trace
cannot pass. Full acceptance requires both tiers; partial mode must be explicitly
requested for local debugging.

## Recorded results

### 2026-12-01 macOS model path

Command:

```bash
cargo test --locked --test mindmap_ui_performance -- --test-threads=1 --nocapture
```

| Measurement | Observed |
| --- | ---: |
| 3,019-topic fixture parse + layout | 35.463 ms |
| 500-target culling peak | 504 nodes |
| 500-target culling p95 | 0.0112 ms |
| 2,000-target culling peak | 2,004 nodes |
| 2,000-target culling p95 | 0.0113 ms |

These are model-path numbers and do not satisfy the physical native UI budget by
themselves. The 5,000-node synthetic test also asserted a non-empty initial
canvas and completed in under ten seconds.

### 2026-12-03 physical macOS release acceptance

Host: MacBook Pro `MacBookPro18,2`, Apple M1 Max, 64 GB, macOS 27.0.1
(`26A434`), `kern.hv_vmm_present=0`. App: optimized release build,
SHA-256 `e3a5e4dd8592acf62cba33ee0ff4525b20f85f83b097f645896ea32c44afce5e`.
The final report is `target/mindmap-performance/macos/mindmap-ui-macos.json`
(SHA-256 `9531a66fd595cb3ee16ad474f33565e08631d531ac409c72d3bf926def0d96e8`).

| Scenario | Open to interactive | Visible-node peak | Pan p95 | Zoom p95 | Samples (pan/zoom) | Result |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| capability 3,019 | 111.5 ms | 563 | 7.4 ms | 12.3 ms | 400 / 226 | PASS |
| synthetic 5,000 | 162.2 ms | 5,000 | 30.2 ms | 20.2 ms | 336 / 226 | PASS |
| synthetic 5,000 @ 2,000 target | — | 5,000 | 30.2 ms | 20.2 ms | 336 / 226 | PASS (≤33 ms) |

At 5% or lower zoom, the native Canvas switches to a semantic overview LOD:
batched nodes/edges, no per-topic text resolution, and simplified extreme-scale
rectangles. The normal editor restores full text, markers, TODO and connector
rendering above that threshold.

### Native UI

- Windows GPUI cross-check passed, but the Windows UI driver was not executed on
  a physical Windows host in this work session.
- The macOS driver performs automated native input through a small Swift
  CGEvent helper. A physical-Mac trace now passes both visibility tiers with
  the strict sample and p95 budgets.
- The measured run uses the same release binary hash recorded above. It does
  not claim physical Windows coverage.

## macOS automated input

Run the driver after building the release app:

```bash
KITE_BUILD_PROFILE=release bash apps/macos/build.sh
KITE_MINDMAP_PERF_DRIVER=native \
KITE_MINDMAP_ACCEPTANCE_APP="$PWD/apps/macos/build/Kite.app/Contents/MacOS/Kite" \
  bash scripts/performance/mindmap_ui_macos.sh
```

`KITE_MINDMAP_PERF_INPUT_FRAMES` controls the pan-event target (minimum 30,
default 400). `KITE_MINDMAP_PERF_DRIVER=auto` is the default: it uses CGEvent, and
falls back to the manual prompt only when an interactive terminal is available
and Accessibility permission is missing. Use `native` to make missing permission
a hard failure, or `manual` to bypass CGEvent entirely.

Grant **System Settings → Privacy & Security → Accessibility** to the terminal,
IDE, or agent host that invokes the script. `CGEvent` posting also requires the
process to post events; `CGPreflightPostEventAccess()` must return true. No
Screen Recording permission is required for window-number lookup used by this
driver. The compile-only self-test never posts input:

```bash
bash scripts/performance/test_mindmap_macos_input_driver.sh
```
