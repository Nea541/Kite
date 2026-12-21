# GPUI Markdown Live Editor Regression — 2026-12-21

## Environment

- Host: macOS arm64
- Worktree: `_worktrees/kite/gpui-split-toolbar`
- Branch: `fix/gpui-split-toolbar-parity`
- Base commit: `4cb9888`
- Application: latest local GPUI Preview build
- Benchmark: Obsidian Live Preview / Markdown editor

## Automated results

| Check | Command | Result |
| --- | --- | --- |
| Markdown engine unit tests | `cargo test --locked --offline --lib markdown_live` | PASS — 23 passed, 0 failed |
| GPUI clippy | `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings` | PASS |
| GPUI build | `cargo build --locked --offline --features gpui-preview --bin kite-explorer` | PASS |
| Formatting | `cargo fmt --all -- --check` | PASS |
| Diff hygiene | `git diff --check` | PASS |

The 23 tests in `src/markdown_live.rs` cover:

- block splitting and source-range round-trip
- ATX headings and incomplete markers
- Setext headings
- loose ordered lists and frontmatter stability
- ordered/unordered/task-list continuation
- blockquote continuation and nested quotes
- table separator/row continuation
- fenced code detection and indented code detection
- reference/footnote definition extraction
- multi-block paste cursor mapping
- click-to-source line/column and wrapping mapping
- rich table cell offsets and column alignment
- list-only Tab indentation and Shift+Tab outdentation with selection mapping
- Frontmatter scalar / boolean / list parsing and in-place boolean toggling
- footnote reference ordering and definition lookup
- script, fraction, root, symbol and line-break math parsing
- 64-line exhaustive block-boundary navigation
- Markdown parser panic regression for live blocks with footnote context
- all 14 formatting commands and toggles
- the committed `obsidian-parity.md` fixture, aligned table, inline math/HTML, footnotes and local image asset

## Manual product checks

| Scenario | Result | Notes |
| --- | --- | --- |
| Comprehensive Markdown document | PASS | H1–H6, emphasis, links, quote, lists, tasks, rule, table, code, HTML and footnotes rendered |
| Ordered list `1. → 2. → 3.` | PASS | Enter continues numbering; empty item exits list |
| Task list | PASS | Enter continues `- [ ] ` |
| Blockquote | PASS | Enter continues `> `; empty quote exits |
| Fenced code block | PASS | Opening fence auto-inserts closing fence |
| Table toolbar + Enter | PASS | Header/data rows preserved; new row appended and first cell selected |
| Frontmatter properties | PASS | Live / Preview render title, boolean and list properties; boolean toggles in place and property rows jump into the matching YAML line |
| Footnotes — superscript and panel | PASS | `[^1]` renders as clickable superscript; definition renders once; click opens a footnote panel in Live and Preview |
| Footnote jump | PASS | “跳转到定义” activates the matching definition block and reveals it in the Live editor |
| Inline and block math | PASS | `a² + b² = c²`, stacked fractions, square roots, symbols and aligned line breaks render natively; block math is no longer literal code |
| Data URL image | PASS | PNG renders with correct RGB channels |
| Local relative image | PASS | `assets/kite.png` resolves from the document directory and renders in Live and Preview |
| GFM table alignment | PASS | Left / center / right columns render on their declared alignments |
| Raw inline HTML | PASS | `<span>` and `<strong>` render content instead of exposing tags |
| Hard break | PASS | `Shift+Enter` renders as two lines after blur |
| Indented code | PASS | Four-space block renders as code |
| Autolinks / escapes / entities | PASS | Bare URL, `<url>`, `\*` and `&amp;`/`&copy;` checked |
| Block focus and render | PASS | Focused block shows source; other blocks render |
| Up/down/left/right block navigation | PASS | Arrow keys cross block boundaries |
| Click-to-place caret | PASS | Paragraph line/column fallback plus source-bound table-cell, Frontmatter-row, inline-math and footnote hit regions; inserting `X` landed in the clicked table cell/property/formula source location |
| Blur / blank canvas | PASS | Clicking the scroll canvas exits the active block; format-bar clicks do not dismiss it accidentally |
| List Tab / Shift+Tab | PASS | `Tab` adds two-space list indentation; `Shift+Tab` restores the top-level item |
| Live typing undo / redo | PASS | Typing, `⌘Z`, and `⌘⇧Z` restore the expected block content |
| Toolbar command undo / redo | PASS | Bold toolbar action and multi-block code-block shortcut survive undo/redo; multi-block formatting no longer resets history |
| Markdown shortcuts | PASS | `⌘B`, `⌘I`, `⌘K`, and `⌘⇧K` invoke the shared Markdown formatting pipeline |
| Scroll position retention | PASS | Live and Preview scroll handles persist on the tab; scrolling no longer snaps back after re-render |
| Multi-line block arrow traversal | PASS | 64-line quote/list boundary matrix is automated; UI cross-block and within-block behavior verified |
| CJK IME composition | PASS | Real Simplified Pinyin composition showed underlined `ni hao`, committed `你好` on Space, and undid as one group with `⌘Z` |
| Markdown context menu | PASS | Right-click shows all 14 grouped Markdown actions; Bold executed from the menu and undid cleanly without dismissing the active block |

## Observed gaps

These gaps are recorded in the matrix and are not hidden by a green P0 run:

1. Obsidian-only P2 extensions remain incomplete: wikilinks, embeds, callouts, tags, block refs/comments, Mermaid, plugins and Canvas.
2. The properties panel covers display, boolean toggling and YAML editing, but direct add/remove/reorder/type switching in the panel is not implemented.
3. Native math typesetting covers a broad TeX subset, but not the full MathJax macro package, equation numbering or visual formula editor.
4. Large-document live-mode performance, Windows GPUI, SwiftUI parity, save-conflict recovery and external file-change recovery were not part of this macOS run.

## Fixture

`tests/fixtures/markdown/obsidian-parity.md` is the canonical manual and automated fixture for this matrix. During this round, a `markdown-rs` panic caused by appending footnote definitions to the thematic-break block (`---`) was reproduced, fixed by injecting definitions only into blocks that actually contain a footnote reference, and locked down by a regression test. Any change to the live Markdown editor must preserve these parser and fixture invariants.
