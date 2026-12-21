# Kite Markdown acceptance

This directory contains the Obsidian-benchmarked acceptance matrix and regression record for the Kite Markdown editor.

- [Obsidian parity matrix](obsidian-parity-matrix.md)
- [2026-12-21 GPUI regression record](2026-12-21-gpui-live-regression.md)
- Fixture: [`tests/fixtures/markdown/obsidian-parity.md`](../../../tests/fixtures/markdown/obsidian-parity.md)
- Regression wrapper: [`scripts/acceptance/markdown_live_regression.sh`](../../../scripts/acceptance/markdown_live_regression.sh)

## Scope boundary

CommonMark + GFM support and the Obsidian-style block live-editing model are P0/P1. Obsidian-only extensions such as wikilinks, embeds, callouts, full properties management, Mermaid, full MathJax, plugins and Canvas remain tracked explicitly as P2 gaps and must not be reported as parity passes; basic property panels and native TeX typesetting are covered by P0.

Current matrix result: **70 cases — 51 PASS, 1 PARTIAL, 14 FAIL, 4 UNVERIFIED**. P0 is **30/30 PASS**, P1 is **20/20 PASS**; all 14 FAIL cases are P2 Obsidian-only benchmark gaps, and the remaining PARTIAL/UNVERIFIED rows are P3 platform, persistence and performance checks.

## Automated entry point

```bash
bash scripts/acceptance/markdown_live_regression.sh
```

The suite currently executes 23 pure Rust regression tests in `src/markdown_live.rs`, verifies formatting/whitespace, and runs GPUI clippy.
