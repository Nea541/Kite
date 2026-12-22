# Kite Markdown acceptance

This directory contains the Obsidian-benchmarked acceptance matrix and regression record for the Kite Markdown editor.

- [Obsidian parity matrix](obsidian-parity-matrix.md)
- [2026-12-21 GPUI regression record](2026-12-21-gpui-live-regression.md)
- [2026-12-22 Mermaid regression record](2026-12-22-gpui-mermaid-regression.md)
- Fixture: [`tests/fixtures/markdown/obsidian-parity.md`](../../../tests/fixtures/markdown/obsidian-parity.md)
- Mermaid fixture: [`tests/fixtures/markdown/mermaid-diagrams.md`](../../../tests/fixtures/markdown/mermaid-diagrams.md)
- Regression wrapper: [`scripts/acceptance/markdown_live_regression.sh`](../../../scripts/acceptance/markdown_live_regression.sh)

## Scope boundary

CommonMark + GFM support and the Obsidian-style block live-editing model are P0/P1. Obsidian-only extensions such as wikilinks, embeds, callouts, full properties management, full MathJax, plugins and Canvas remain tracked explicitly as P2 gaps and must not be reported as parity passes; basic property panels and native TeX typesetting are covered by P0, and Mermaid diagram rendering is now covered by P2-008.

Current matrix result: **70 cases — 52 PASS, 1 PARTIAL, 13 FAIL, 4 UNVERIFIED**. P0 is **30/30 PASS**, P1 is **20/20 PASS**, and Mermaid rendering (`MD-P2-008`) is PASS; the remaining 13 FAIL cases are P2 Obsidian-only benchmark gaps, and the remaining PARTIAL/UNVERIFIED rows are P3 platform, persistence and performance checks.

## Automated entry point

```bash
bash scripts/acceptance/markdown_live_regression.sh
```

The suite currently executes 23 Markdown live-editor tests plus 6 Mermaid diagram-engine tests, verifies formatting/whitespace, and runs GPUI clippy.
