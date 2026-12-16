# macOS Mindmap editor lifecycle and capability matrix

- Feature: #186
- Scope: macOS editor shell only; Core/P0 storage work remains owned by the Core slice.
- Target app: XMind `27.01.05089` on macOS.
- 性能能力矩阵：[XMind 编辑器能力矩阵 1000x 性能专项](../performance/xmind-editor-capability-matrix-1000x.md)。

## Slice 2 status

| Capability | Status | Evidence / boundary |
|---|---|---|
| Independent editor window | Implemented | Each document has an `NSWindowController`; all controllers share one Kite Mindmap window tab group. |
| Multiple document tabs | Implemented | A content-scoped tab strip sits in the right column above the editor toolbar; the shared left directory tree stays outside the tab strip and native `NSWindow` tabbing is disabled. Duplicate opens match by canonical path plus device/inode identity, so symlink and hardlink aliases activate the existing tab instead of creating another document. |
| New document | Implemented | A save panel creates a new `.xmind` through the existing Rust Markdown conversion contract. |
| Open / Save / Save As | Implemented | Open uses `.xmind`; every structural edit auto-saves through Rust; Save As uses an atomic package copy and switches the tab to the new path. |
| External modification handling | Implemented | A 1.25 s monitor compares file size, modification date, and SHA-256. A banner blocks save/structural edit until Reload. |
| Recovery and window restoration | Partial | Every edit is atomically auto-saved, and the open tab set, per-tab sheet index, active tab, and window frame are restored. Restore canonicalizes paths, collapses aliases, removes missing paths, and surfaces the invalid paths in an explicit warning. Hard-kill recovery remains part of the Core/P0 gate. |
| Dirty scene projection | Implemented | Layout and document-level graph style project the in-memory `content_json`; projection failure is surfaced and the previous stable layout is retained. Detached roots, sheet state, anchors, and collapse state come from the same Core scene contract. |
| Undo / redo presentation | Implemented | A snapshot is validated as a complete document + scene before commit, then topics, styles, markers, TODO, dates, advanced objects, graph draft, Inspector, and layout are rebuilt from the restored content. Undo/redo no longer reloads the on-disk package. |
| Keyboard add/rename/delete/collapse/navigate | Implemented | Existing shortcut action table remains active, including native multi-line commit/cancel behavior. |
| Selection and search | Implemented | Canvas hit testing and outline search/selection are synchronized. |
| Drag to reparent | Implemented | Outline rows are draggable/droppable; the UI calls the stable-ID Core `ReparentTopic` command, which rejects cycles and validates the complete document before saving. |
| Multi-sheet switching | Implemented | Sheets can be discovered, switched, rendered, edited structurally and formatted through the sheet-aware Core edit contract. |
| Multi-line text | Implemented | `NSTextView` overlay supports Shift+Return line breaks and persists multi-line titles through the Rust edit command. |
| Native IME / marked text | Implemented in smoke coverage | A native AppKit `NSTextView` owns focus, selection, undo, marked text, and commit/cancel; SwiftUI only positions the overlay. `MindmapEditorLifecycleSmoke` exercises marked-text commit/cancel; no screenshot claims a completed real IME composition. |
| Basic rich text | Partial | Topic-level font family, size, weight, italic, underline, strike, color, alignment, line height, and letter spacing are editable. Per-run rich-text editing remains the principal text follow-up. |

## Slice 3 status

| Capability | Status | Evidence / boundary |
|---|---|---|
| Structures, connectors, topic styles | Implemented outside this slice | Covered by #203 and the existing Rust/Swift format UI. |
| Markers, TODO, dates, fonts | Implemented outside this slice | Covered by #203 and existing Rust/Swift format UI. |
| Images, attachments, notes, hyperlinks | Implemented | The Inspector edits note text, hyperlink URLs, image references, and attachment topics through lossless Core object commands. Binary resource import/copying remains a follow-up. |
| Relationships, boundaries, summaries | Implemented | The Inspector adds lossless Core objects and the canvas renders relationship curves, boundary outlines, and summary badges. |
| PNG export | Implemented | Full visible tree, connectors, multiline titles, markers, TODO state, and content badges are rendered to PNG. |
| SVG export | Implemented | Full tree and connectors are rendered as XML SVG with escaped text and multiline text elements. |
| Print | Implemented | The exported full tree is placed in an AppKit print operation with fit pagination. |
| Share | Implemented | A temporary PNG is offered through the native macOS sharing picker. |
| Functional compatibility matrix | Partial | This document records implemented/read-only/blocked boundaries; XMind-by-XMind visual parity remains tracked by #186. |
| XMind 27.01 bidirectional open | Partial external evidence | Fixture round-trip and prior physical readback exist; this PR adds programmatic physical-Mac screenshot states but does not close the Core/P0 or full parity gate. |

## Remaining editor work

1. Per-run rich text: a typed rich-text run model plus a `SetTopicRichText` edit that preserves unsupported runs verbatim.
2. Binary resource management: copy/open image and attachment bytes into `resources/` and verify XMind resource hashes.
4. Hard-kill/restart UI proof on top of the Core recovery journal; in-memory undo now writes the recovery journal, but process-death restoration still needs physical verification.
5. Full XMind 27.01 bidirectional visual matrix and Windows real-machine parity.

## Programmatic physical-Mac captures

`scripts/acceptance/mindmap_screenshots_macos.sh` captures these macOS-only states with `screencapture -l` when run on a physical Mac:

- `macos-mindmap-editor.png` — baseline editor.
- `macos-mindmap-tabs.png` — two documents in the content-scoped right-column tab strip.
- `macos-mindmap-sheets.png` — sheet switch to a generated two-sheet fixture.
- `macos-mindmap-native-text-overlay.png` — focused native `NSTextView` overlay. Real marked-text lifecycle is covered by the editor lifecycle smoke, not claimed from pixels.
- Existing conversion preview and low-confidence TXT preview captures.

These captures are UI evidence only. They do not substitute for XMind 27.01 readback, hard-kill recovery, or the Core/P0 gates.

## Issue #295 tab acceptance

`scripts/acceptance/mindmap_screenshots_macos.sh` additionally runs the
issue-specific acceptance modes when the debug app is available:

- `editor-tabs-3` opens three distinct `.xmind` documents in one content-scoped
  tab group, mutates dirty, undo, Inspector, and sheet state through each tab's
  model, then verifies the state stayed isolated. The same run opens a symlink
  and a hardlink to an existing document and requires both to activate the
  existing tab, and checks Save As conflict routing for symlink, hardlink,
  current-document, and fresh destinations.
- `editor-restore` replays the persisted-session restore plan with three valid
  paths and one missing path, checks per-tab sheet and active-tab restoration,
  and records the missing path for the warning surface.

Both modes emit a JSON report next to the screenshot. The capture script also
requires `documentTabCount == 3` (with legacy `tabbedWindowCount` fallback) and checks that every reported assertion
passed. These are macOS tab-lifecycle evidence; they do not close the remaining
Windows or physical release gates.
