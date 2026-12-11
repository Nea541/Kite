# v0.6.99 macOS runtime directory navigation evidence

Experiment date: 2026-12-09

## Method

- Platform: macOS 27.0.1, arm64
- CPU: Apple M1 Max
- Memory: 64 GB
- Fixture: root directory with 10,000 files and one `child` directory
- Action: move pointer to `child`, dwell 220 ms, click once
- Startup preparation: wait for `macos.first_content`, then settle 350 ms
- KPI: click timestamp → `macos.directory_navigation_end`
- Samples: 10 baseline, 10 optimized
- Baseline app SHA-256: `5dba58367dabaeab240853746b4e1ba7c929ba287e79ff6715f9b94120c8ee8a`
- Optimized app SHA-256: `d105a21da03cb412dc523422e33c3068744e1e93ae0642f71631608ab5602bfb`

Both versions use the same `scripts/performance/runtime_navigation.py` driver. The driver resolves the window, verifies the row accessibility label, sends real CoreGraphics mouse events, and reads event times from the application trace.

## Files

| File | Description |
| --- | --- |
| `baseline-10x.json` | Pre-optimization 10-sample runtime report |
| `optimized-10x.json` | Final 10-sample runtime report |
| `pagination-trace.jsonl` | Trace showing lazy page loads after scrolling (5 pages observed) |
| `startup-regression-check-10x.json` | Final 10-sample startup audit after runtime changes |
| `startup-regression-check-10x.md` | Human-readable startup audit summary |
| `SHA256SUMS` | Checksums for all captured evidence |

## Important metric boundary

Before optimization, `directory_navigation_end` meant a complete 10k-entry column had been installed. After optimization, it means the first usable page is ready with the true total count; additional pages load on scroll.

The comparison therefore measures **click to first usable directory content**, which is the runtime interaction users experience. It does not claim that 10k rows are all materialized in memory at that timestamp.

## Pagination check

The pagination trace contains two `macos.column_page_loaded` events after repeated scrolling. This verifies that the 160-row first page is not a permanent truncation.

## Accessibility permission

The driver uses macOS Accessibility hit-testing to verify the target row. The terminal host must have Accessibility permission for the click driver to work.
