# GPUI Mermaid Diagram Regression — 2026-12-22

## Environment

- Host: macOS arm64
- Worktree: `_worktrees/kite/gpui-split-toolbar`
- Branch: `feat/markdown-diagram-parity`
- Base commit: `bb477a4` (`main`)
- Application: latest local GPUI Preview build
- Renderer: `mermaid-svg 0.8.0` (pure Rust, no Node.js/JVM dependency)
- Benchmark: Obsidian Live Preview + Mermaid diagrams

## Automated results

| Check | Command | Result |
| --- | --- | --- |
| Markdown live-engine tests | `cargo test --locked --offline --lib markdown_live` | PASS — 23 passed, 0 failed |
| Mermaid diagram-engine tests | `cargo test --locked --offline --lib markdown_diagram` | PASS — 6 passed, 0 failed |
| GPUI clippy | `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings` | PASS |
| GPUI build | `cargo build --locked --offline --features gpui-preview --bin kite-explorer` | PASS |
| Formatting | `cargo fmt --all -- --check` | PASS |
| Diff hygiene | `git diff --check` | PASS |

The 6 Mermaid tests cover:

- flowchart, sequence, state and class rendering to SVG
- invalid and empty source returning a diagnostic instead of panicking
- light/dark palette selection while preserving valid diagram dimensions
- a 90-node graph rendering within the 5-second budget and reusing the cached SVG on the second render
- Mermaid header/kind detection
- the committed `mermaid-diagrams.md` fixture: four valid diagram types plus one syntax-error fallback case

## Manual product checks

| Scenario | Result | Notes |
| --- | --- | --- |
| Flowchart rendering | PASS | `flowchart LR` renders nodes, decisions, labeled edges and subpaths as native SVG inside the Live/Preview card |
| Sequence rendering | PASS | Participants, lifelines, messages and return arrows render as SVG |
| State rendering | PASS | `stateDiagram-v2` states, transitions, self/terminal nodes render as SVG |
| Class rendering | PASS | `classDiagram` classes, members and inheritance relationships render as SVG |
| Invalid syntax fallback | PASS | Broken Mermaid block shows a visible error card with diagnostic and fenced source instead of crashing the editor |
| Mermaid live editing redraw | PASS | Editing the diagram source from `Open document` to `Open live` and blurring replaces the rendered SVG with the updated flowchart; fixture restored afterward |
| Dark/light theme selection | PASS | Automated assertions verify the light palette (`#ECECFF`) and dark palette (`#3B3B5B`) are selected through the GPUI theme state |
| Large graph cache/performance | PASS | 90-node graph renders successfully below the budget; second render returns the same cached `Arc` |

## Regression matrix

- Matrix: **70 cases**
- Overall: **52 PASS, 1 PARTIAL, 13 FAIL, 4 UNVERIFIED**
- P0: **30/30 PASS**
- P1: **20/20 PASS**
- P2: **1 PASS, 13 FAIL** — `MD-P2-008 Mermaid diagrams` is now PASS; the remaining 13 rows are other Obsidian-only extensions
- P3: **1 PASS, 1 PARTIAL, 4 UNVERIFIED**

The earlier Markdown editor regression record remains at [`2026-12-21-gpui-live-regression.md`](2026-12-21-gpui-live-regression.md).

## Observed gaps

1. Mermaid diagrams are rendered as static SVG images. Mermaid JavaScript click callbacks, animated links, and in-diagram pan/zoom are not implemented; click-to-edit the fenced source is provided through Live Preview.
2. Remaining Obsidian-only P2 gaps: wikilinks, embeds, callouts, tags, block refs/comments, full properties management, full MathJax macro support, plugins and Canvas.
3. Large-document live-mode performance, Windows GPUI, SwiftUI parity and external file-conflict recovery remain P3 follow-ups.

## Fixtures

- `tests/fixtures/markdown/mermaid-diagrams.md`
- `tests/fixtures/markdown/obsidian-parity.md`

Any change to the Mermaid plugin, theme handling, cache or code-fence parsing must rerun both the `markdown_live` and `markdown_diagram` test groups plus GPUI clippy.
