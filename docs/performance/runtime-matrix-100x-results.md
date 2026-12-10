# Runtime matrix 100x program: first implementation results

> 专项报告：[runtime-matrix-100x-report.md](runtime-matrix-100x-report.md)。本文保留第一轮筛选数据和原始边界。

Status: implementation and screening results, not a release acceptance run.

## Environment and method

- Host: Apple M1 Max, 10 logical cores, 64 GB RAM, macOS 27.0.1
  (`26A434`), APFS SSD.
- Build: release, Kite `0.6.99`, base `b750b1a`.
- `kite-perf standard`: 5 interactive samples and 3 cold samples. This is a
  reduced sample count for iteration; the release gate still requires its normal
  sample counts and three independent aggregate runs.
- Historical comparison: v0.6.61 aggregate JSON. The host differs, so results
  are directional screening evidence rather than a cross-machine release claim.
- The fixture disk was effectively full during the final standard run
  (374 MiB available). Filesystem-write and cold-build scenarios are therefore
  especially noisy; read-only warm-cache results are more stable.

## Matrix outcome

| Capability | Result | Evidence / remaining boundary |
| --- | --- | --- |
| Start and path launch | partial, target physically blocked | Removed synchronous directory, favorites, volumes, ancestor and non-active-tab work from first paint. macOS AppKit window-ordering floor alone is p95 76.944 ms, above the 8.177 ms 100x target before content work begins. |
| Column navigation | 2.25x, target missed | 50k load + name sort p95 201.312 -> 89.378 ms. Added macOS bulk `getattrlistbulk`, one-time normalized sort keys and stable permutation sorting. 2.013 ms remains below filesystem/object-allocation reality for 50k entries. |
| Tabs and session restore | 100x, amortized warm path passes | Save p95 8.747 -> 0.0019 ms; load p95 0.0493 -> 0.0027 ms. Session load/save use file-identity-checked process caches. A changed session still performs the full atomic write, `sync_all`, backup rotation and rename path. |
| Directory watch and refresh | >190x burst reduction, latency target blocked | A 500-file burst produced about 1,550 callbacks before and 6-8 after. Single-event delivery remains p95 11.6-13.1 ms on macOS; a 0.5 ms end-to-end target is below the measured FSEvents delivery floor. |
| Column search | 678.62x, passes | 100k recursive search p95 53.776 -> 0.079 ms. Search roots retain an index with precomputed normalized names, watcher revision and query cache; watcher failure falls back to the original walk. |
| Global name search | 657.19x, passes | 100k indexed search p95 92.460 -> 0.141 ms. The benchmark now measures the production indexed path. Warm query p95 is 0.112 ms. Trigram candidates are still exact-filtered before results are returned. |
| Global content search | warm path passes, cold build misses | Warm p95 14.879 -> 0.0218 ms (682.65x). Cold 10k build p95 4409.558 -> 462.706 ms (9.53x). The remaining cost is reading/tokenizing/committing Tantivy documents, not query latency. |
| Preview and editor | 493.64x, passes | 8 MiB text open p95 31.747 -> 0.0643 ms; 1 MiB p95 4.962 -> 0.0409 ms. Uses identity-checked `Arc<str>` snapshots, mmap cold reads, cached line offsets and preview caches. |
| File operations | 2.09x, target physically blocked | Small-tree copy p95 133.636 -> 64.009 ms. Added APFS recursive clone and bounded parallel portable copy. A direct 1,000-file clone lower-bound probe was p50 11.027 ms, above the 1.336 ms target by about 8x before portable-engine overhead. |
| Archive operations | 16.27x, target misses in standard run | 256 MiB incompressible ZIP p95 5123.224 -> 314.940 ms (945 MiB/s). A separate smoke run reached 29.838 ms. Uses sampled incompressibility detection, stored ZIP payloads and parallel CRC/write chunks. The nearly-full disk prevents a stable 51.232 ms claim. |
| VCS and context menus | clean-state pass, dirty refresh bounded | Clean Git status p95 127.725 -> 0.0353 ms (3616x). Dirty p95 is 27.685 ms because the p95 includes a watcher-triggered refresh; stable-cache p50 is 0.043 ms. Identity checks cover index, HEAD and Git metadata. |
| Sidebar and devices | 1625x, passes | Volume enumeration p95 25.111 -> 0.0155 ms in `kite-perf`; the focused 2,000-call cache probe reported p95 0.011 ms. A device/mount change still forces a synchronous stable re-enumeration. |
| Update path | 12350x warm verification, full hash unchanged | Verification p95 775.892 -> 0.0628 ms after the first full hash. Receipts bind dev/inode/ctime/size or Windows file identity and are rejected if the artifact changes. First verification remains a full sequential SHA-256. |
| Git history and graph | passes warm target | 100k-commit warm page p95 60 us; graph p95 78 us versus the 930 us target. Exact page/topology ordering is retained and cache identity covers refs, packed refs, config, shallow/graft/alternate state. |
| Agent ACP runtime | benchmarked, production optimization not completed | Existing fixture baseline: 2 ms startup, 198.86 MiB/s long-output throughput, 2.23 MB peak agent RSS, 0.024 ms transcript append. Added an end-to-end `AgentSession` ACP benchmark skeleton. Startup/RSS 100x targets are physically impossible; no production ACP change is claimed. |
| Mindmap native UI | model pass, native after measurement pending | Retained scene index, in-place scaling, viewport culling, reusable buffers and macOS chunked path cache are implemented; Rust model and macOS scene-layout smoke pass. Native pan/zoom p95 and open-to-interactive still need physical release acceptance. The 0.123 ms interaction target is below normal compositor/event scheduling granularity. |

## Raw evidence

- `target/performance/optimized-standard-5.json`
- `target/performance/optimized-standard-5.md`
- `target/performance/optimized-smoke-2.json`
- `target/performance/matrix-comparison-standard.md`
- `target/performance/matrix-comparison-smoke-2.md`

The `target/performance` files are local build artifacts and are not committed.

## Honest conclusion

The matrix is not uniformly 100x, and it should not be reported as such. The
implemented architecture removes whole-tree work from interactive search,
converts repeated reads into identity-validated cached paths, parallelizes
independent file/archive work, and retains native scene geometry. Those changes
clear 100x for the warm paths named above.

The remaining misses are dominated by one of four lower bounds: creating or
reading many filesystem objects, sequential SHA-256/DEFLATE state, durable
atomic flush, or OS process/window/event delivery. Reaching those targets would
require changing the measured semantic (for example async durability or a
different archive container), not another micro-optimization.
