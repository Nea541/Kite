# Mindmap native UI performance and virtualization

Tracking issue: #297
Parent feature: #293

## Scope

This slice makes the native Mindmap editor usable with the 3,019-topic
`kite-rust-gpui-capability.xmind` fixture and a 5,000-topic synthetic tree. It
does not change the XMind package contract: scene geometry and layout still come
from Rust Core where available, and edits remain lossless through the existing
XMind writer.

## Windows GPUI

### Outline

- The outline is materialized as a bounded `Vec<MindmapOutlineRow>` snapshot only
  when the document, title, collapse state, or search query changes.
- GPUI `uniform_list` creates only the visible rows plus its built-in overscan.
- Search traverses canonical preorder, materializes at most 80 rows, and exposes
  the total match count and truncation state in the header.
- Search no longer rebuilds the canvas layout.
- Topic selection and inspector hydration use the already parsed `MindmapTree`;
  they do not reopen the XMind ZIP for every click.

### Canvas

- Nodes are culled in layout space against the canvas viewport plus an 80 px
  overscan before any GPUI element is constructed.
- Scene edges are culled by their connector bounding box before path creation.
- Collapsed descendants are absent from the Core scene and therefore cannot
  create nodes or edges.
- The renderer borrows layout nodes and topics directly. It no longer clones the
  full layout or every visible topic on each frame.
- Fallback edge generation indexes nodes once instead of scanning the complete
  layout twice per child.
- Connector style data is hoisted out of the per-edge render records.
- At 12% zoom or below, or whenever more than 160 nodes intersect the culled
  viewport, the canvas switches to a dense overview path that paints visible node
  rectangles and edges directly in the GPUI paint pass instead of building a full
  interactive element tree per topic. This keeps 500/2,000-node overview panning
  bounded while normal editing zoom retains full node controls.
- The supported zoom range is 5%-250%, allowing the fixed 3,019/5,000-topic
  scenarios to form their required 500/2,000-node viewports on normal displays.

### Instrumentation

Set `KITE_MINDMAP_PERF_TRACE=1` when launching the Windows app. JSON Lines are
written to stderr:

```json
{"event":"mindmap_ready","open_to_interactive_ms":123.4,"total_nodes":3019}
{"event":"mindmap_frame","interaction":"pan","total_ms":3.6,"input_to_render_start_ms":1.1,"render_build_ms":1.8,"render_cycle_ms":3.1,"zoom":0.05,"canvas_width":1536,"canvas_height":960,"rendered_nodes":519,"rendered_edges":546,"unfolded_nodes":3019,"total_nodes":3019}
```

- `mindmap_ready` is emitted from the frame after the first non-empty editor
  frame is submitted.
- Pan/zoom `total_ms` measures from UI invalidation through the next GPUI frame
  callback; it therefore includes frame-scheduler/input-queue wait as well as UI
  preparation and paint work. `input_to_render_start_ms` exposes that wait, while
  `render_build_ms` covers UI preparation and `render_cycle_ms` also includes the
  submitted paint. The hard p95 budget uses `render_cycle_ms`, so scheduler delay
  is not attributed to renderer cost. `pan_total_p95_ms` /
  `zoom_total_p95_ms` remain in reports as end-to-end interaction diagnostics.
- Frame samples are bounded to 600 entries, so a long interaction session cannot
  grow the metrics buffer without limit.
- The status bar displays first-frame time, rendered/unfolded node counts,
  rendered edge count, interaction p95, and sample count.

`scripts/performance/mindmap_ui_windows.py` launches the acceptance editor,
zooms to the supported minimum, performs multiple independent pan gestures, and
records separate zoom cycles. It parses only native GPUI frame events and writes
a report with fixture hashes and the executable hash.

The Windows run contains two hard scenarios:

- `capability-3019`, requiring at least 500 rendered nodes and the 16.7 ms p95 budget.
- `synthetic-5000`, requiring at least 2,000 rendered nodes and the 33 ms p95 budget.

The synthetic fixture uses long sibling chains rather than a flat child list so
minimum-zoom panning can expose a dense multi-thousand-node viewport.

## macOS SwiftUI

The macOS canvas uses the same principle: it derives a visible node set from the
canvas viewport and overscan, then draws only intersecting nodes and connector
bounding boxes. The outline remains a `LazyVStack`. Search follows canonical
preorder and is capped at 40 rows.

With `KITE_MINDMAP_PERF_TRACE=1`, the macOS renderer writes the same
`mindmap_ready` and `mindmap_frame` JSON event names to stderr from the Canvas
draw callback. `scripts/performance/mindmap_ui_macos.sh` runs the same
500-visible and 2,000-visible scenarios and applies the same hard sample,
visibility, and p95 gates.

The script locates the acceptance window by pid/window number, posts native
CoreGraphics mouse drags for pan, and posts Command-minus/equal key events for
zoom. `scripts/performance/macos_mindmap_input_driver.swift` first resets scale,
zooms to the minimum, performs at least 12 pan gestures, then alternates in/out
at the minimum so every zoom sample represents a real Canvas invalidation. The
driver report records the window, input counts, and permission state next to the
traced frame evidence.

The terminal or agent host that launches the script needs macOS Accessibility
permission to post events. If `CGPreflightPostEventAccess()` fails, `auto` mode
falls back to the documented manual pan/zoom prompt only in an interactive
terminal; noninteractive automation fails rather than passing with empty input.
Set `KITE_MINDMAP_PERF_DRIVER=manual` to request the manual path explicitly, or
`KITE_MINDMAP_PERF_DRIVER=native` to require the automated path.

Once the executable and fixtures have been validated, both drivers write their
report even when app launch or a hard gate fails, then return a non-zero exit
status. This keeps failed JSON and logs available as CI artifacts instead of
passing with absent evidence.

## Budgets

| Scenario | Hard gate |
| --- | ---: |
| Fixed capability fixture | capability report SHA-256 must equal `46030710c6396bd99a322c67c1f048d1820dde2abdf751bfc9c4678ed1a93a8e` |
| 3,019-topic fixture open to interactive | ready event present, `0 < open_to_interactive_ms ≤ 2,000` |
| 500-visible scenario | peak `rendered_nodes ≥ 500`; pan and zoom p95 each `≤ 16.7 ms` |
| 2,000-visible scenario | peak `rendered_nodes ≥ 2,000`; pan and zoom p95 each `≤ 33 ms` |
| Native interaction samples | at least 20 pan and 20 zoom frame samples per scenario |
| Frame evidence | at least one `mindmap_frame` sample with positive rendered edge count |

Only finite, nonnegative pan/zoom frame timings count as samples, and rendered
node/edge peaks are taken from those measured interaction frames. Malformed,
untimed, or unknown-interaction frames cannot satisfy the visibility or edge
evidence gates.

Pan/zoom p95 is evaluated for a tier only after that case reaches the required
rendered-node peak. A trace that never reaches 500 or 2,000 rendered nodes fails
for missing visibility evidence; its lower-tier timing is diagnostic and must
not be reported as a target-tier performance failure.

The report also records raw `ready`, `frame_count`, pan/zoom p95, rendered node
and edge peaks, required visibility tier, effective budget, per-case status, and
all validation errors. Both a passing 500 tier and a passing 2,000 tier are
required for full acceptance. `--allow-partial` on Windows or
`KITE_MINDMAP_PERF_ALLOW_PARTIAL=1` on macOS lets a local run exit zero only with
an explicit `status: partial` report and `full_acceptance: false`; CI and release
evidence must use the default full mode. GitHub-hosted Windows CI runs with
`--diagnostic`: it records native samples and budget gaps but cannot pass the
release gate, even when all budgets happen to pass. Physical Windows must run the
default strict mode.

The model benchmark verifies culling and search contracts on every PR. Physical
Windows and macOS UI evidence must come from the platform-specific driver on the
target machine; compile-only or Core-only timings are not accepted as native UI
evidence.
