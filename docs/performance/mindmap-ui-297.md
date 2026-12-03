# Mindmap native UI performance report (#297)

Status: implementation complete; physical Windows and physical macOS acceptance
runs remain required before #297 may close.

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

### Native UI

- Windows GPUI cross-check passed, but the Windows UI driver was not executed on
  a physical Windows host in this work session.
- The macOS driver now performs automated native input through a small Swift
  CGEvent helper. The helper validates its deterministic input plan without
  launching a GUI app; a physical-Mac trace is still required for acceptance.
- No macOS native UI trace is claimed until both visibility tiers complete with
  the strict sample and p95 budgets.

## macOS automated input

Run the driver after building the debug app:

```bash
KITE_BUILD_PROFILE=debug bash apps/macos/build.sh
KITE_MINDMAP_PERF_DRIVER=native \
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
