# Mindmap Windows GPUI parity slice

Tracking issue: #230

## Product boundary

The Windows renderer is a real `.xmind` editor, not a preview-only surface. XMind
`content.json` remains authoritative. Every title edit, structural edit, graph
style, marker, TODO, date, and topic style operation passes through the shared
Rust Core functions used by macOS and preserves unknown JSON fields and unknown
ZIP entries.

## Delivered surface

### Entry points

- Main toolbar `Mindmap` button.
- File menu `打开 Mindmap…`.
- Mindmap menu `打开 XMind…`.
- `Ctrl+Shift+M` opens an XMind picker.
- Double-clicking `.xmind` in Kite routes to the Mindmap editor instead of the
  Windows shell.
- `.xmind` context menu exposes `使用 Mindmap 编辑`.
- Supported Markdown, DOCX, TXT, HTML, and OPML files expose
  `转换为 Mindmap…`.
- Toolbar document conversion action and File/Mindmap menu conversion action.

### Editor

- Documents workbench tab by default; a standalone GPUI window remains available for acceptance/debug entry points.
- Searchable outline with collapse markers and marker/TODO summaries. Search
  results use stable document preorder rather than opaque topic-map UUID order.
- Canvas with selection, practical pan/zoom, fit, center, inspector toggle, and
  Zen mode.
- The canvas owns keyboard focus after load and after canvas, node, or outline
  selection. Inline edit, search, date, time, and inspector inputs retain their
  own `Input` keymap so arrows and editing keys never mutate the topic tree.
- Inline title input with IME-capable GPUI `Input`.
- Create sibling, child, preceding sibling, and parent.
- Delete, move up/down, copy/cut/paste topic subtrees, and paste plain text as a
  child topic.
- Undo/redo snapshots restore the in-memory document and rebuild the Core scene,
  graph, style, markers, TODO, date, advanced-object overlays and Inspector state
  atomically without reading historical state from disk.
- Atomic Core save after each mutation; `Ctrl+S` performs an explicit package
  save check.

### Format controls

- Mind map, logic right/left, org chart, and tree layout.
- Curved, straight, elbow, and rounded-elbow connector rendering.
- Connector corner radius.
- Priority P1-P3 and clear.
- Task progress start/25/50/75/100 percent and clear.
- Flag, star, and tag generic markers.
- TODO completion toggle and completed styling.
- Date inserted into the topic title or note with ISO/Chinese/English/System display modes.
- System font discovery, size, bold, italic, underline, strike, text/fill/border
  colors, border width/pattern, node corner radius, alignment, line height, and
  letter-spacing controls. Missing fonts remain persisted while the canvas falls
  back to a system font and shows a warning.
- Copy and paste topic style in addition to whole-subtree clipboard operation.
- XMind 27.1 top-level task fields are consumed alongside legacy `task-*`
  markers; TODO edits keep both representations synchronized while retaining
  unknown task fields.

### Conversion flow

- Detects supported source format before opening.
- Selects structure-first, expanded-content, strict-outline, or sentence-split
  presets.
- Controls body splitting, paragraph-note preservation, short-fragment merging,
  table/code/image strategies.
- Shows node/structure/content counts, maximum depth, notes, warnings, split and
  merge statistics, skipped items, TXT structure confidence, and a bounded sample
  tree.
- `RowsAsTopics` creates one child topic per table data row while retaining
  caption/header context.
- Uses a platform save dialog for output, exposes an explicit overwrite option,
  validates the preview's source SHA-256 before generating, and opens the
  generated XMind.
- Cancellation does not write a partial `.xmind`; failed generation preserves an
  existing target.

## Shared keyboard map

Context: `KiteMindmap`.

| Action | Windows |
| --- | --- |
| New sibling | `Enter` |
| New child | `Tab` |
| Insert preceding sibling | `Shift+Enter` |
| New parent | `Ctrl+Shift+Enter` |
| Inline edit | `F2`, `Space` |
| Delete | `Delete`, `Backspace` |
| Reorder | `Alt+Up`, `Alt+Down` |
| Previous/next sibling | `Up`, `Down` |
| Parent topic | `Left` |
| First child, then next sibling fallback | `Right` |
| Copy/cut/paste subtree | `Ctrl+C`, `Ctrl+X`, `Ctrl+V` |
| Paste plain text as topic | `Ctrl+Shift+V` |
| Copy/paste style | `Ctrl+Alt+C`, `Ctrl+Alt+V` |
| Zoom/reset/fit | `Ctrl++`, `Ctrl+-`, `Ctrl+0`, `Ctrl+F5` |
| Center root | `Ctrl+Home` |
| Toggle/expand branch | `/`, `Shift+8` |
| Zen mode | `F8` |
| Toggle inspector | `Ctrl+Alt+F` |
| Search outline | `Ctrl+F` |
| Open / new / Save As | `Ctrl+O`, `Ctrl+N`, `Ctrl+Shift+S` |
| Save/undo/redo | `Ctrl+S`, `Ctrl+Z`, `Ctrl+Y` / `Ctrl+Shift+Z` |

Relation, boundary, summary, note, hyperlink, image-reference and attachment
controls are available from the Inspector. Relation/boundary/summary edits are
multi-selection aware; content edits operate on the primary topic.

## Verification status

### Implemented and automated

- Relation lines, boundaries, summaries, notes, hyperlinks, image references and
  attachment controls are implemented in the Windows Inspector. Relation,
  boundary, and summary edits are multi-selection aware; content edits operate on
  the primary topic.
- Rust Core persistence/unknown-field tests and controller coverage for those
  surfaces are present in the repository. This automated coverage establishes
  implementation behavior only; it is not physical Windows acceptance.
- Parent-TODO progress aggregation and dynamic date tokens remain separate future
  implementation work.

### Physically unverified release gates

- The Windows captures under `docs/acceptance/mindmap/v1/` are diagnostic only.
  They were produced with XMind `27.01.05088`, include the first-run overlay, and
  were accepted by a weak non-black pixel check. They are not evidence for the
  required XMind `27.01.05089` clean readback.
- The macOS screenshot workflow records hosted-runner captures under
  `docs/acceptance/mindmap/macos/`. This is hosted-VM evidence, not
  physical-hardware evidence.
- **No current, hardened physical-Windows evidence exists.**
- **No current, independently validated physical-macOS XMind `27.01.05089`
  clean readback exists.** Historical physical-mac files are self-reported and
  remain `acceptance_validated: false` until recollected by the current gate.
- Physical Windows interaction and clean XMind `27.01.05089` visual readback for
  the implemented advanced-object surfaces remain unverified and required before
  acceptance.

### Known product limitations

- GPUI does not expose native letter-spacing or dotted border primitives; current
  rendering is an explicit visual approximation while persisted semantics remain.
- XMind 27.1 did not expose confirmed `fo:line-height` or `fo:letter-spacing`
  handling in static resource inspection, so those fields are marked experimental.

Do not treat automated coverage, fixture round-trip, or historical screenshots as
native UI acceptance.

## Validation

The native keyboard routing suite uses real headless GPUI windows, focused
`Input` entities, and dispatched keystrokes rather than model-only assertions:

```powershell
cargo test --locked --features windows-ui `
  --bin kite-explorer mindmap_window::keyboard_tests -- --test-threads=1
```

It covers load-time canvas focus, arrow navigation, the
`Tab -> Enter -> arrows -> F2 -> Alt+Up` chain, input-owned text navigation, and
the `Ctrl+O`, `Ctrl+N`, and `Ctrl+Shift+S` dialogs. The suite is available through
manual Windows dispatch and physical-Windows acceptance, but a run counts only
when the tests actually execute and pass. A skipped step, compile-only result, or
build aborted before the tests start is blocked evidence, not acceptance.
Validation status is recorded in the PR and issue; none of these results may be
described as physical or XMind visual acceptance.

For physical acceptance, run
`scripts/acceptance/mindmap_windows_keyboard.py`. It drives the real GPUI HWND,
uses UIA for input controls, and requires the feature-gated
`KITE_MINDMAP_ACCEPTANCE_TRACE` JSONL emitted by the acceptance build. The
driver fails closed on missing focus/navigation/edit/IME/dialog evidence and
records screenshot hashes with the manifest.
