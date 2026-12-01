# macOS Mindmap editor lifecycle and capability matrix

- Feature: #186
- Scope: macOS editor shell only; Core/P0 storage work remains owned by the Core slice.
- Target app: XMind `27.01.05089` on macOS.

## Slice 2 status

| Capability | Status | Evidence / boundary |
|---|---|---|
| Independent editor window | Implemented | Each document has an `NSWindowController`; all controllers share one Kite Mindmap window tab group. |
| Multiple document tabs | Implemented | Native macOS window tabs use `NSWindow.addTabbedWindow`, with an always-visible industrial tab strip; opening an already-open path activates its existing tab. |
| New document | Implemented | A save panel creates a new `.xmind` through the existing Rust Markdown conversion contract. |
| Open / Save / Save As | Implemented | Open uses `.xmind`; every structural edit auto-saves through Rust; Save As uses an atomic package copy and switches the tab to the new path. |
| External modification handling | Implemented | A 1.25 s monitor compares file size, modification date, and SHA-256. A banner blocks save/structural edit until Reload. |
| Recovery and window restoration | Partial | Every edit is atomically auto-saved, and open document paths plus window frame are restored. Hard-kill recovery remains part of the Core/P0 gate. |
| Keyboard add/rename/delete/collapse/navigate | Implemented | Existing shortcut action table remains active, including native multi-line commit/cancel behavior. |
| Selection and search | Implemented | Canvas hit testing and outline search/selection are synchronized. |
| Drag to reparent | Blocked | Requires the Core contract below; do not implement a UI-only JSON tree mutation that can break relationship IDs. |
| Multi-sheet switching | Partial | Sheets can be discovered, switched, rendered, and formatted. Structural topic edits on sheet 2+ are disabled because the Core edit DTO still targets sheet 0. |
| Multi-line text | Implemented | `NSTextView` overlay supports Shift+Return line breaks and persists multi-line titles through the Rust edit command. |
| Native IME / marked text | Implemented in smoke coverage | A native AppKit `NSTextView` owns focus, selection, undo, marked text, and commit/cancel; SwiftUI only positions the overlay. `MindmapEditorLifecycleSmoke` exercises marked-text commit/cancel; no screenshot claims a completed real IME composition. |
| Basic rich text | Partial | Topic-level font family, size, weight, italic, underline, strike, color, alignment, line height, and letter spacing are editable. Per-run rich-text editing remains blocked on a Core rich-text command. |

## Slice 3 status

| Capability | Status | Evidence / boundary |
|---|---|---|
| Structures, connectors, topic styles | Implemented outside this slice | Covered by #203 and the existing Rust/Swift format UI. |
| Markers, TODO, dates, fonts | Implemented outside this slice | Covered by #203 and existing Rust/Swift format UI. |
| Images, attachments, notes, hyperlinks | Read / preserve | Topic badges and inspector details show preserved XMind content. Editing these fields needs dedicated Core commands. |
| Relationships, boundaries, summaries | Read / preserve | Sheet counts are visible and unknown data remains round-tripped by Core. Canvas rendering/editing is not claimed. |
| PNG export | Implemented | Full visible tree, connectors, multiline titles, markers, TODO state, and content badges are rendered to PNG. |
| SVG export | Implemented | Full tree and connectors are rendered as XML SVG with escaped text and multiline text elements. |
| Print | Implemented | The exported full tree is placed in an AppKit print operation with fit pagination. |
| Share | Implemented | A temporary PNG is offered through the native macOS sharing picker. |
| Functional compatibility matrix | Partial | This document records implemented/read-only/blocked boundaries; XMind-by-XMind visual parity remains tracked by #186. |
| XMind 27.01 bidirectional open | Partial external evidence | Fixture round-trip and prior physical readback exist; this PR adds programmatic physical-Mac screenshot states but does not close the Core/P0 or full parity gate. |

## Required Core contracts for remaining macOS gaps

These are the exact contracts the Core owner should expose before the UI-side gaps can close:

1. Sheet-aware structural edits:
   `edit_mindmap_document(path, expected_source_sha256, sheet_index: u32, edit: MindmapEditDto)`.
   The command must mutate the selected sheet, not implicitly `sheets[0]`.
2. Stable reparent:
   `MindmapEditDto::Reparent { topic_id, new_parent_id, index }`.
   It must preserve topic and descendant IDs, reject cycles, and keep relationship/boundary endpoints valid.
3. Rich content edit DTOs:
   `SetTopicNote`, `SetTopicHyperlink`, `AddTopicImage`, `AddTopicAttachment`, `AddRelationship`, `SetBoundary`, `SetSummary`.
   Each command must be lossless for unknown fields and return a new source hash/document snapshot.
4. Per-run rich text:
   A typed rich-text run model plus a `SetTopicRichText` edit that preserves unsupported runs verbatim.
5. Crash recovery proof:
   Hard-kill/restart fixture automation at the package layer. The macOS shell already restores open paths and relies on atomic Core saves.

## Programmatic physical-Mac captures

`scripts/acceptance/mindmap_screenshots_macos.sh` captures these macOS-only states with `screencapture -l` when run on a physical Mac:

- `macos-mindmap-editor.png` — baseline editor.
- `macos-mindmap-tabs.png` — two documents in native window tabs.
- `macos-mindmap-sheets.png` — sheet switch to a generated two-sheet fixture.
- `macos-mindmap-native-text-overlay.png` — focused native `NSTextView` overlay. Real marked-text lifecycle is covered by the editor lifecycle smoke, not claimed from pixels.
- Existing conversion preview and low-confidence TXT preview captures.

These captures are UI evidence only. They do not substitute for XMind 27.01 readback, hard-kill recovery, or the Core/P0 gates.
