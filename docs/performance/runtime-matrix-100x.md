# Runtime performance matrix: 100x program

> 专项报告：[runtime-matrix-100x-report.md](runtime-matrix-100x-report.md)。本文保留矩阵定义和判定规则。

This document defines the shared performance matrix used by the 100x runtime
optimization program. It aligns Kite's measured runtime capabilities with the
public architecture and benchmark claims in
[Koimsurai/Arke](https://github.com/Koimsurai/Arke).

## Rules

- The primary target is a 100x p95 latency reduction, or a 100x throughput
  increase, for the representative scenario named below. Secondary scenarios
  in the same capability must not regress.
- Measurements use the same hardware, fixture, profile, release build and
  sample count before and after a change. The existing `kite-perf` JSON remains
  the source of truth.
- When a baseline is below 0.5 ms, the benchmark must amortize repeated work
  until one batch takes at least 50 ms. Comparing two timer-resolution samples
  is not evidence of a 100x improvement.
- Filesystem, archive, hash and process-startup results are accepted only when
  the work and durability semantics are unchanged. Caches must be invalidated by
  size/mtime/content identity or by the directory watcher; skipping required I/O
  is not an optimization.
- Arke is AGPL-3.0 while Kite is MIT. Arke is an architectural reference only:
  do not copy source code, tests, comments or other expression from Arke into
  Kite. Reimplement the public ideas independently in Kite's architecture.

## Matrix

| Capability | Kite representative metric | Baseline p95 | 100x target | Arke public reference | Owning subsystem |
| --- | --- | ---: | ---: | --- | --- |
| Startup and path launch | process start to first stable content | measure fresh | p95 / 100 | 100k-file folder in about 0.7 s; work stays off the UI thread | app entry, workspace bootstrap, persisted state |
| Column navigation | `load_directory_50000_name_sort` | 201.312 ms | 2.013 ms | parallel listing/sort and virtualized 100k-item lists | `src/fs.rs`, `src/table.rs` |
| Tabs and session restore | `save_session_20_tabs` plus amortized load | 8.747 ms | 0.087 ms | shared immutable tab state and lazy restoration | `src/session.rs`, `src/tabs.rs` |
| Directory watch and refresh | notification to refreshed directory | 50 ms budget | 0.5 ms | batched watch hub, bounded relists and journal replay | `src/file_watcher.rs`, `src/usn_journal.rs` |
| Column search | `search_directory_100000` | 53.776 ms | 0.538 ms | incremental filtering and cancellable background queries | `src/fs.rs` search path |
| Global name search | `global_name_search_100000` and warm index query | 92.460 ms | 0.925 ms | persistent whole-disk name index plus MFT/USN updates | `src/name_index.rs`, `src/global_name_search.rs` |
| Global content search | `warm_content_query` and cold index build | 14.879 ms / 4409.558 ms | 0.149 ms / 44.096 ms | parallel content readers and incremental index updates | `src/content_search.rs` |
| Preview and editor | `text_open_8mib` | 31.747 ms | 0.317 ms | priority loader, cache, off-thread decode, no UI blocking | `src/preview.rs`, `src/text_editor.rs` |
| File operations | `copy_small_file_tree` | 133.636 ms | 1.336 ms | bounded parallel copy, operation queue, native bulk delete | `src/files_capability.rs`, `src/file_operation.rs` |
| Archive operations | `compress_large_file_zip` | 5123.224 ms | 51.232 ms | split/parallel archive readers and writers | `src/archive.rs`, `src/archive_capability.rs` |
| VCS and context menus | `git_clean_status` | 127.725 ms | 1.277 ms | cached watch-driven state and out-of-process Shell work | `src/vcs.rs`, `src/git/status.rs`, `src/git/watch.rs` |
| Sidebar and devices | `volume_enumeration` | 25.111 ms | 0.251 ms | cached places/devices with change-driven refresh | `src/devices.rs` |
| Update path | `sha256_verify_large_file` | 775.892 ms | 7.759 ms | background download, verify and install pipeline | `src/updater.rs`, `src/updater_capability.rs` |
| Git history and graph | 100k-commit first page and graph layout | 93 ms | 0.93 ms | paged Git data and virtualized rendering | `src/git/log.rs`, `src/git_changes.rs` |
| Agent ACP runtime | start, RSS, prompt throughput and long output | `agent-v0.6.94.md` | all primary metrics / 100 | background process I/O, bounded event queues | `src/agent/*`, `src/bin/kite-agent-perf.rs` |
| Mindmap native UI | open to interactive, pan/zoom p95 | 111.5 ms / 12.3 ms | 1.115 ms / 0.123 ms | retained scene, viewport culling and level of detail | `src/mindmap_ui_model.rs`, `apps/macos`, Windows UI |

Historical Kite values in the table come from the v0.6.61 aggregate baseline.
The program must replace them with a fresh `standard` baseline from the branch
where the optimization lands before claiming a multiplier.

### Update path verification receipts

`sha256_verify_large_file` is a repeated-verification scenario. Kite may reuse a
SHA-256 receipt only when size, filesystem file identity, modification time and
change metadata all match an earlier successful streaming hash. A receipt hit
returns the already-computed digest and never marks an expected artifact as
verified by path alone: callers still compare size and digest to the release or
local artifact identity. Replacing, rewriting or concurrently changing the file
invalidates the receipt and forces a full streaming SHA-256 calculation.

### Directory watch and refresh batching

`DirectoryWatcher` now uses a leading-edge/trailing-edge coalescer. The first
event is delivered immediately, so a single change does not pay a fixed debounce
cost. Unique paths received during the following 8 ms window are deduplicated
and delivered once as a trailing batch. Path order is preserved, duplicate paths
are suppressed, and events are delayed rather than dropped when a refresh signal
is already in flight.

The Windows USN reader now requests only upsert/remove reasons, drains up to
16 MiB or 65,536 records per call, memoizes file-ID path resolution within that
batch, and collapses repeated changes to the final state for each path. Returned
changes remain ordered by USN. The larger batch bounds and cursor advancement
are page-safe: a page is fully parsed before the next cursor is committed.

A release-mode watcher-only microbenchmark used 40 single-file notifications and
one 500-file burst per trial on the current aarch64 macOS workstation. The
baseline was the pre-change watcher; the after values are from the coalescing
implementation.

| Trial | Before single p50 / p95 | After single p50 / p95 | Before burst callbacks | After burst callbacks |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 11.291 / 13.130 ms | 11.044 / 11.630 ms | 1552 | 7 |
| 2 | 11.447 / 11.754 ms | 11.279 / 11.535 ms | 1536 | 8 |
| 3 | 11.183 / 11.902 ms | 11.071 / 11.778 ms | 1546 | 7 |

The burst signal count fell by about 192x-259x while single-event latency stayed
at the platform notification floor. This removes redundant refresh work, but it
is not a 100x end-to-end latency result: the measured macOS FSEvents delivery
floor was 10.6-12.1 ms, above the matrix's 0.5 ms target. The historical Windows
watcher-boundary p95 was 1.215 ms.

Two additional latency floors remain outside this capability's allowed source
files. The GPUI column refresh path in `src/app.rs` currently adds a 180 ms
debounce before relisting, and the USN integration loop in `src/name_index.rs`
polls at 50-200 ms intervals. Meeting a 0.5 ms notification-to-refreshed-column
target therefore requires a separate UI/integration change that consumes the
coalesced batch directly and replaces polling with a blocking journal wait; the
watcher and journal layers alone cannot remove those delays.


## Shared optimization order

1. Remove whole-root work from interactive queries by maintaining an index or
   an identity-checked cache.
2. Move blocking work to bounded worker pools with visible-first priorities and
   cancellation.
3. Read immutable large files through mapped I/O and hash/compress in parallel
   chunks where the format permits it.
4. Persist expensive derived state and validate it with cheap identity data;
   invalidate through filesystem notifications or journal cursors.
5. Avoid copying entries and strings on every query/frame; share immutable
   snapshots and precompute normalized sort/search keys once.

## Evidence required per capability

- A reproducible before/after `kite-perf` report or dedicated native report.
- Unit/smoke coverage for cache invalidation, cancellation, errors and the
  unchanged user-visible result.
- A comparison table with p50, p95, throughput, peak RSS and sample count.
- A statement of any target that cannot reach 100x, including the measured
  lower bound and the external constraint (storage, codec, OS API or timer).
