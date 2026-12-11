# Arke runtime architecture analysis for Kite

> 专项报告：[runtime-matrix-100x-report.md](runtime-matrix-100x-report.md)。本文保留 Arke 架构对照和方法论背景。

Snapshot analyzed: `Koimsurai/Arke@588f330` (public `main` on 2026-12-10).
Arke is AGPL-3.0; Kite is MIT. This is an independent architectural review of
public behaviour and implementation ideas, not a source-porting guide. No Arke
code should be copied into Kite.

## What Arke does differently

### 1. Interactive queries operate on a prepared model

Arke's whole-disk name search keeps a compact index rather than walking the
filesystem for every keystroke. Its query path uses distinct-name storage,
character masks, bounded candidate scans, thread-local matcher scratch, a
persistent parallel scan pool and narrowing of the previous result set. Results
are ranked and capped instead of materializing the entire match set.

Kite already has Tantivy-backed name and content indexes, but several fast paths
still fall back to a full walk when an index is partial or unavailable. The
largest win is to make the index path authoritative, observable and rapidly
fresh, then reserve filesystem walking for index gaps or repair.

### 2. Scans are bounded, cancellable and priority-aware

Arke separates listing threads from content-reader threads and stops work when a
new query replaces the old one. Thumbnail and icon work uses a visible-first
loader with in-flight/delivered deduplication and idle worker shutdown. Long
lists are shared immutable slices and are virtualized instead of rebuilt per
frame.

Kite should apply the same control-plane rule across capabilities: every
long-running operation gets a generation/cancellation token, a bounded worker
pool and a queue ordered by user visibility. This matters more than adding
unlimited threads, which only increases contention.

### 3. Filesystem facts are cached as identity-validated state

Arke's index combines durable state with an overlay and a change journal. On
Windows it can consume the NTFS MFT for cold builds and the USN journal for
incremental changes. Cache entries are useful only while their identity is
valid; file/path changes invalidate or update them.

Kite has `usn_journal.rs`, `notify`-based watchers, a persisted name index and a
Tantivy content index. The intended architecture is already present. The main
work is to close the gap between watch events and query visibility, avoid
duplicate walks, and reuse the same validated snapshot across capability calls.

### 4. Expensive work leaves the render thread

Arke runs listing, sorting, thumbnails, indexing, preview decoding and file
operations off the UI thread. Rendering compares generation/revision counters
and shares data rather than copying large collections. Native lists are
virtualized and frame CPU is measured directly.

Kite's Core benchmarks currently miss several native UI metrics. The 100x
program must not treat a fast Core call as proof that the user-visible operation
is fast. Native first-content, frame stalls and interaction p95 remain separate
gates.

### 5. Destructive and bulk operations use operating-system bulk paths

Arke's measurable Recycle Bin advantage comes from a bulk path on local NTFS
volumes, with a fallback for unsupported locations. Its copy engine queues jobs,
limits concurrency and exposes progress/cancellation.

For Kite, the equivalent strategy is platform-specific but the rule is general:
use APFS clone/copyfile and Finder/NSWorkspace bulk services on macOS, Windows
shell/IOCP facilities on Windows, and keep the portable operation engine as the
correctness fallback. Naively opening more Rust threads around per-file system
calls will not reach 100x for I/O-bound scenarios.

## Capability mapping

| Kite capability | Arke idea worth applying | Kite-specific action | Main constraint |
| --- | --- | --- | --- |
| Startup and launch | defer noncritical work; persist indexes; keep first content independent of scans | lazy workspace hydration, cache first directory snapshot, parallel state read | process/link/loader startup floor |
| Column navigation | parallel listing, virtualized immutable list, cached sort keys | precompute normalized keys, cache directory snapshots by generation, parallel metadata fetches | filesystem metadata latency |
| Tabs/session | shared tab snapshots and background restoration | avoid repeated JSON parse, validate paths concurrently, persist off the main thread | fsync latency for durable save |
| Watch/refresh | batch events, bounded relists, journal replay | coalesce notify events; feed USN/FSEvents increments into indexes and snapshots | OS notification delivery latency |
| Column search | cancellable incremental filtering | use precomputed keys and indexed candidate sets, return first page early | result correctness while typing |
| Global name search | persistent compact index + ranked parallel scan | promote existing Tantivy name index, add hot cache and journal-backed freshness | cold index build I/O |
| Global content search | separate list/read threads, stop on newer query | cache snippets and candidate IDs, parallel index shards, avoid duplicate verification reads | disk throughput and tokenizer cost |
| Preview/editor | visible-first loader, off-thread decoding, caches | mmap read-only files, retain parsed line index, prewarm adjacent previews | decode/encoding cost |
| File operations | bounded parallel queue and OS bulk operations | APFS clone/NSFileManager/Windows shell fast paths with portable fallback | physical storage bandwidth |
| Archives | parallel ZIP members and split readers | safe parallel ZIP compression/extraction; streaming TAR.GZ stays bounded by codec order | DEFLATE/GZIP codec throughput |
| VCS/context menus | watch-driven cache and out-of-process shell work | validate Git status snapshot by index/mtime; batch status parsing; async menu discovery | Git process/filesystem traversal |
| Sidebar/devices | cached places/device state and change events | cache volume enumeration; update from mount/unmount notifications | platform API latency |
| Update path | background pipeline | mapped/chunked SHA-256 and cached verification receipt tied to artifact identity | storage bandwidth and cryptographic hashing |
| Git history/graph | paged model and retained virtual scene | reuse parsed commit graph, precompute layout increments, virtualize rows | Git object traversal |
| Agent ACP | bounded queues and background process I/O | avoid full-history copies, incremental event decode, framed backpressure | model/process latency |
| Mindmap UI | retained scene, culling, LOD | retain scene/edge buffers, dirty-region updates, aggressive viewport culling | GPU/SwiftUI/GPUI frame cost |

## 100x feasibility

The target is credible only when the baseline performs avoidable whole-root work
or uses an unoptimized portable fallback. Examples include a repeated global
search walking a prepared tree, repeated text decoding, or a directory listing
that can use cached validated metadata.

The target is not credible for operations whose runtime is dominated by
irreducible external work:

- A durable session save includes an atomic file sync; 0.087 ms p95 is below a
  normal local filesystem flush floor.
- SHA-256 over a fixed file is bounded by memory/storage bandwidth and the hash
  implementation; a cache can avoid repeating it only when artifact identity is
  independently established.
- Compressing incompressible data with one DEFLATE stream is bounded by codec
  throughput; 100x normally requires parallel members or a different container
  strategy, not merely a faster loop.
- Pointer/notification delivery has an OS scheduler floor.

These cases must be reported as bounded rather than made to pass by deleting
required work from the benchmark. The program can still deliver large gains by
caching verified results, parallelizing independent units and moving work off
the interaction path.

## Common implementation contract

Every capability patch should satisfy these rules:

1. Result semantics remain identical, including ordering, hidden/ignored rules,
   cancellation, errors and durable-write guarantees.
2. A cache key includes a cheap identity (`size`, `mtime`, file ID/content hash or
   journal cursor) and has a tested invalidation path.
3. Worker counts are bounded by available parallelism and memory pressure; work
   for off-screen or cancelled operations is dropped promptly.
4. Interactive paths yield a first useful result before exhaustive completion.
5. Before/after evidence includes p50, p95, throughput, memory and sample count
   on the same machine and fixture.
