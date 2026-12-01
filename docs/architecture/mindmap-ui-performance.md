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

### Instrumentation

Set `KITE_MINDMAP_PERF_TRACE=1` when launching the Windows app. JSON Lines are
written to stderr:

```json
{"event":"mindmap_ready","open_to_interactive_ms":123.4,"total_nodes":3019}
{"event":"mindmap_frame","interaction":"pan","total_ms":3.6,"rendered_nodes":42,"rendered_edges":41,"unfolded_nodes":3019,"total_nodes":3019}
```

- `mindmap_ready` is emitted from the frame after the first non-empty editor
  frame is submitted.
- Pan/zoom samples measure from the UI invalidation through GPUI's post-render
  frame callback, covering layout preparation, node construction, and painting.
- Frame samples are bounded to 600 entries, so a long interaction session cannot
  grow the metrics buffer without limit.
- The status bar displays first-frame time, rendered/unfolded node counts,
  rendered edge count, interaction p95, and sample count.

`scripts/performance/mindmap_ui_windows.py` launches the acceptance editor, sends
real drag and Ctrl+wheel input, parses the JSON trace, checks that the canvas did
not remain blank, records RSS before/after, and writes a report with fixture
hashes and the executable hash.

## macOS SwiftUI

The macOS canvas uses the same principle: it derives a visible node set from the
canvas viewport and overscan, then draws only intersecting nodes and connector
bounding boxes. The outline remains a `LazyVStack`. Search follows canonical
preorder and is capped at 40 rows.

With `KITE_MINDMAP_PERF_TRACE=1`, the macOS renderer writes the same
`mindmap_ready` and `mindmap_frame` JSON event names to stderr from the Canvas
draw callback.

## Budgets

| Scenario | Budget |
| --- | ---: |
| 3,019-topic fixture open to interactive | ≤ 2,000 ms |
| ~500 visible nodes pan/zoom p95 | ≤ 16.7 ms |
| ~2,000 visible nodes pan/zoom p95 | ≤ 33 ms |
| 5,000-topic synthetic tree | must render, remain interactive, and keep bounded memory |

The model benchmark verifies culling and search contracts on every PR. Physical
Windows and macOS UI evidence must come from the platform-specific driver on the
target machine; compile-only or Core-only timings are not accepted as native UI
evidence.
