# Mindmap native UI performance report (#297)

Status: implementation complete; physical Windows and physical macOS acceptance
runs remain required before #297 may close.

## Fixed data

| Data | SHA-256 |
| --- | --- |
| `tests/fixtures/mindmap/kite-rust-gpui-capability.xmind` | `46030710c6396bd99a322c67c1f048d1820dde2abdf751bfc9c4678ed1a93a8e` |
| 5,000-topic synthetic tree | Generated deterministically by `tests/mindmap_ui_performance.rs` and `scripts/performance/mindmap_ui_windows.py` |

## Evidence classes

1. `mindmap_ui_performance` validates model-side scene readiness, 3,019/5,000
   node handling, stable bounded search, collapsed descendant removal, and
   viewport culling at the 500/2,000 visible-node targets.
2. `scripts/performance/mindmap_ui_windows.py` records real Windows GPUI
   interaction frames. Its JSON includes the executable hash, fixture hash,
   rendered node/edge counts, RSS before/after, and pan/zoom p95.
3. The macOS Canvas emits the same JSON event names when
   `KITE_MINDMAP_PERF_TRACE=1`; a physical-Mac run must be attached before
   acceptance.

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
- macOS application compilation was started and then interrupted while blocked
on shared Cargo package-cache contention. No macOS UI trace is claimed.
