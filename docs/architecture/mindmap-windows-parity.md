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

- Independent GPUI window.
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
- Undo/redo snapshots replayed through `save_mindmap_content`, retaining the
  same external-change checks as normal edits.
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
- Date inserted into title or note with ISO/Chinese/English/System display modes.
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

Relation, boundary, summary, note, and hyperlink shortcuts are bound to explicit
status messages. The current Windows slice does not claim these editing surfaces
are implemented.

## Current gaps

- Windows runtime screenshots and an XMind 27.1 PrintWindow readback are
  recorded under `docs/acceptance/mindmap/v1/`. XMind's first-run quick-start
  overlay obscures part of that capture. The clean physical-Mac readback shows
  the completed `task-done` marker, and fixture/round-trip tests keep it
  synchronized with the modern 27.1 task fields.
- The macOS screenshot workflow builds the app and records hosted-runner UI
  captures under `docs/acceptance/mindmap/macos/`. This is hosted-VM evidence,
  not physical-hardware evidence.
- Relation lines, boundaries, summaries, rich note editing, and hyperlink editing.
- GPUI does not expose native letter-spacing or dotted border primitives; current
  rendering is an explicit visual approximation while persisted semantics remain.
- XMind 27.1 did not expose confirmed `fo:line-height` or `fo:letter-spacing`
  handling in static resource inspection, so those fields are marked experimental.
- Parent-TODO progress aggregation and dynamic date tokens.

The relation, boundary, summary, rich-note, hyperlink, parent-progress, and
dynamic-date items above remain outside this slice. The #210, #211, and
#213-#217 acceptance gates otherwise have recorded evidence.

## Validation

The native keyboard routing suite uses real headless GPUI windows, focused
`Input` entities, and dispatched keystrokes rather than model-only assertions:

```powershell
cargo test --locked --features windows-ui `
  --bin kite-explorer mindmap_window::keyboard_tests -- --test-threads=1
```

It covers load-time canvas focus, arrow navigation, the
`Tab -> Enter -> arrows -> F2 -> Alt+Up` chain, input-owned text navigation, and
the `Ctrl+O`, `Ctrl+N`, and `Ctrl+Shift+S` dialogs. Windows CI runs the same
entry point. Validation status is recorded in the PR and issue; a compile-only
Windows result must not be described as runtime or XMind visual acceptance.
