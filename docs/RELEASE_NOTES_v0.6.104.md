# Kite v0.6.104

This release focuses on directory-loading performance across the shared Rust Core, GPUI, and FFI: directory snapshots are now cached as bounded immutable views, duplicate enumeration and VCS work are removed, and concurrent loads for the same folder are coalesced.

## Directory loading performance

- Add a bounded, watcher-invalidated directory snapshot cache (128 directories / 1,000,000 entries) with root identity checks and 750 ms fallback TTL when watching is unavailable.
- Coalesce concurrent requests for the same `(path, sort)` through in-flight snapshots so only one real enumeration runs.
- Share `Arc<Vec<FileEntry>>` snapshots across the filesystem layer, typed directory views, column panes, file tables, Documents sidebar, and FFI instead of copying the full list on every navigation.
- Add a VCS-aware directory view cache keyed by both directory revision and VCS revision, with single-flight coalescing and a 64-view bound.
- Remove the GPUI directory JSON round-trip (`CoreRequest::FilesList`) and avoid repeated VCS scans during column loading and post-navigation refresh.
- Reuse repository-scoped VCS cache entries across subdirectories, add a bounded negative cache for non-repository folders, and coalesce concurrent misses.
- Invalidate typed directory and VCS caches once per coalesced watcher batch, and refresh only the pane affected by a change.
- Add native Windows directory enumeration via `FindFirstFileExW` with `FindExInfoBasic` and `FIND_FIRST_EX_LARGE_FETCH`, reading metadata directly from `WIN32_FIND_DATAW`, with portable fallback for unsupported volumes and long paths.
- Extend `kite-perf` with warm raw-snapshot, warm typed-view, and 8-caller coalescing scenarios.

## Measured results

Apple M1 Max / macOS 27 / APFS SSD, release build, `kite-perf --profile ci` plus the same-shape UI production-path A/B harness:

| Scenario | Baseline | Candidate | Improvement |
| --- | ---: | ---: | ---: |
| 1K directory, UI production path, cache revisit p50 | 21.896 ms | 0.0137 ms | **1,602x** |
| 10K directory, UI production path, cache revisit p50 | 54.317 ms | 0.0136 ms | **3,999x** |
| 1K directory, cache revisit p95 | 23.416 ms | 0.0163 ms | **1,437x** |
| 10K directory, cache revisit p95 | 57.653 ms | 0.0175 ms | **3,294x** |
| 10K directory, 8 concurrent warm requests p50 | 408.548 ms | 0.285 ms | **1,436x** |
| 10K cold enumeration p50 (`kite-perf ci`) | 13.096 ms | 12.475 ms | 1.05x |

Cold directory opening remains bounded by real filesystem enumeration, metadata, and sorting; the 1000x improvement applies to warm cache revisits and coalesced hot requests. The full capability and benchmark matrices are committed in:

- `docs/performance/arke-directory-loading-matrix.md`
- `docs/performance/directory-performance-benchmark-matrix.md`

## Compatibility

- Windows: full GPUI release package, standalone `Kite.exe` update bootstrap, and version-pinned release archive.
- macOS: rebuilt arm64 SwiftUI/AppKit app with the updated shared Rust Core and version metadata.
- Existing stable update URLs and SHA-256 artifact verification rules remain compatible.

## Verification

- `cargo fmt --all -- --check` passed.
- `cargo clippy --locked --offline --lib -- -D warnings` passed.
- `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings` passed.
- `cargo xwin clippy --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer -- -D warnings` passed.
- `cargo test --locked --offline --lib` passed: 651 tests, 11 ignored.
- `cargo test --locked --offline --test core_api_ffi` passed: 4 tests.
- `cargo xwin check --target x86_64-pc-windows-msvc --tests --lib` passed.
- `kite-perf --profile ci` and final release `kite-perf --profile smoke` completed with the data above.
- macOS release app build completed for arm64; `Info.plist` reports 0.6.104 and `codesign --verify --deep --strict` passed.
- Windows release package is produced by the repository Windows CI release workflow.

## Known limitations

- The formal release-readiness gate remains blocked by the seven pre-existing capability-contract rows and the three pre-existing `update_route` UI boundary entries; the same blockers exist on the v0.6.103 baseline.
- Cold directory opening and sorting remain O(n) and storage-bound; they are not claimed as 1000x improvements.
- The 1K warm 8-way concurrency case measured 692x, below the 1000x target; the 10K case measured 1,436x.
- VCS-key sort p95 showed an approximately 13% variance and is tracked as an observation item for future release gates.
- Windows physical-machine 100K cold enumeration and native GPUI/SwiftUI frame-stall acceptance still require dedicated runners.
- The macOS archive is ad-hoc signed; Gatekeeper acceptance still requires verification on target hardware.

## Install

- Windows: use `Kite-v0.6.104-windows-x64.zip` or the standalone `Kite.exe`.
- macOS: use `Kite-v0.6.104-macOS-arm64.zip` on Apple Silicon.
- Verify downloads with `SHA256SUMS.txt`.
