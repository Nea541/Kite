# Git client runtime: 1000x capability program

This document tracks the GPUI Git client runtime program on macOS and Windows.
The target is a **1000x reduction in avoidable orchestration work**: repeated
repository discovery, duplicate Git child processes, UI-thread lock contention,
and work for views that are not visible. It is not a claim that Git itself,
the filesystem, or remote networks can be accelerated by 1000x; those remain
hardware and protocol floors.

## Root cause of the open freeze

All GPUI capabilities shared one `CoreApi` mutex. Opening the Git workspace
started background `git_status`, graph-context, and history reads while the UI
thread immediately saved the workbench session. The session save waited behind
the Git read lock, so the UI appeared frozen for the full duration of those Git
commands. The same open also eagerly created the commit-history view even when
the default Changes view was active.

## Capability matrix

| Capability | 1000x target | Before | After | Actual bound / status |
| --- | --- | --- | --- | --- |
| Open Git client / Changes view | Never block UI on repository reads | Background status (discovery + 5 auxiliary commands + status), eager graph context + log page; all shared the UI Core mutex; session persistence could stall behind them | Lock-free read-only VCS path, filesystem `.git` discovery, one porcelain-v2 status process, lazy history construction | **UI wait: eliminated.** Default open launches one Git status process instead of roughly 13 read processes; status stays asynchronous. The Git status process itself remains storage-bound. |
| Refresh changed files | Remove repeated process launches and lock queues | Up to seven Git subprocesses per refresh (discovery, HEAD, branch, upstream, ahead/behind, operation, status), serialized with every other UI capability | Filesystem discovery plus one `git status --porcelain=v2 --branch -z`; read executor is not behind the `CoreApi` mutex | **7 → 1 Git process.** Large status output is no longer cut by the old 64 KiB `vcs_capability` capture path. Hot-cache macOS measurement with 10,000 modified files: 79 ms through `git_status` (82 ms for the direct `git_changes` benchmark), and all 10,000 entries retained. |
| Render a large changes list | Make first paint independent of changed-file count | Every frame eagerly converted every row to GPUI elements; directory status used an O(directories × files) scan and repeated path lowercasing | `uniform_list` renders only the visible row range; filtered files are prepared once; directory status is aggregated in one `BTreeMap` pass | **O(F) GPUI elements per frame → O(visible rows).** Row model construction is O(F + D) with stable 32 pt rows; 10,000 changed files no longer block frame construction on the UI thread. |
| Render a large diff | Keep diff scrolling and selection independent of line count | Every hunk and every diff line was rebuilt as a GPUI element on each frame | Hunk headers and lines are flattened into a compact row index; GPUI `list` caches varying heights and materializes only the visible viewport | **O(diff lines) GPUI elements per frame → O(visible diff rows).** A 16,005-line fixture diff became ready 63 ms after status and scrolled without a frame stall. |
| Open selected file diff | Remove duplicate repository probe | `git rev-parse` discovery followed by `git diff`; read blocked other capability calls | Filesystem repository discovery followed by one scoped `git diff` on the lock-free read path | **2 → 1 Git process.** Diff content remains bounded by the existing `max_bytes` / `max_lines` limits. |
| History / Graph first open | Do not pay history cost until the view is opened | GitLogWindow was created eagerly with the client; graph context and first log page started during Git client open; history also spawned a separate `git rev-parse` to resolve HEAD | GitLogWindow is materialized on first Log/Graph selection; its existing paged, virtualized data path runs asynchronously; HEAD is resolved directly from `.git/HEAD` and refs, with Git command fallback | **Zero history processes on the default Changes view.** First history page is one `git log` process rather than two; traversal remains bounded by Git history (existing 100k-commit baseline: 493 ms Windows). |
| Concurrent status/diff/history reads | Remove head-of-line UI blocking | One shared `CoreApi` mutex serialized every read and write capability | Read-only VCS requests use `vcs_capability::invoke_read` without the shared `CoreApi` mutex; writes keep the stateful registry | Concurrent repository reads no longer block session/settings/document writes. Each Git command remains a process-level floor. |
| Branch / commit metadata / stash reads | Avoid repeated repository probing | Every read could rediscover the repository and queue behind the global Core mutex; HEAD resolution spawned `git rev-parse` | Filesystem discovery for normal and linked worktrees; direct loose/packed-ref HEAD resolution with safe reftable fallback; repository reads stay lock-free | Repository discovery and HEAD lookup no longer add child processes in normal repositories; Git output and filesystem latency remain. |
| Stage / unstage / commit / fetch / pull / push | Preserve responsiveness under long operations | Discovery repeated per operation; UI callers could contend on the same Core mutex | Operations still use the cancellable Core VCS worker and progress/event registry, but reuse filesystem discovery; read-only status/diff no longer hold that registry lock | Git hooks, index writes, network transfer, and remote side effects are irreducible. Cancellation, progress, idempotency, and confirmation semantics are preserved. |
| Read-command wait | Remove artificial polling floor | Read-only child commands polled every 25 ms | Read-only commands poll at 2 ms; write operations retain 25 ms progress/cancellation polling | Small commands no longer pay a 25 ms minimum wait per process. Git process startup remains. |

## Implementation notes

- `vcs_capability::invoke_read` validates that a tool is a read-only repository
  request and executes it through `execute_read_request` without acquiring the
  shared `CoreApi` mutex.
- `windows_capability_ui` routes read-only Git/SVN tools through that path;
  stateful operations and `vcs_operation_status` remain on the shared registry.
- `git::discover_repository_fast` resolves normal `.git` directories and linked
  worktree `.git` files from filesystem metadata, falling back to `git rev-parse`
  for bare repositories and unusual environment layouts.
- `git_status_fast` projects the existing single-process `git_changes` status
  parser into the `git_status` capability schema, preserving scope filtering,
  ignored/untracked switches, head/upstream/ahead/behind, and operation state.
  Scoped requests pass the scope as a pathspec to the same status process.
- `read_head_oid_fast` resolves detached and symbolic HEADs from loose refs or
  `packed-refs`; linked worktrees share the common ref directory, and reftable or
  unusual layouts fall back to `git rev-parse`.
- `GitWorkspace` now stores history as `Option<Entity<GitLogWindow>>` and creates
  it only when Log or Graph is selected.
- The Git changes pane uses `UniformListScrollHandle` and `uniform_list`; rows have
  stable 32 pt height, rename metadata stays inline, and only the visible range is
  materialized per frame.
- The Git diff pane flattens each hunk into a `GitDiffRow` and uses GPUI `ListState`
  so measured row heights are cached; hunk controls and diff lines are built only
  for the visible range.
- `GitChangeFile` keeps the raw porcelain-v2 status column for `T`/`C` so the
  optimized `git_status` path preserves `type_changed` and `copied` instead of
  collapsing them into the smaller UI enum.
- VCS read-command capture is raised from 64 KiB to 16 MiB for large diff/history
  pages; the optimized status path uses the full-output `git_changes` parser,
  and error presentation remains separately capped at 64 KiB.
- Reproducibility markers: `git.workspace_ready`, `git.status_ready`,
  `git.diff_ready`, `git.history_opened`, and `git.history_ready`.

## Validation

- `cargo check --locked --offline --features gpui-preview --bin kite-explorer`
- `cargo clippy --locked --offline --features gpui-preview --bin kite-explorer -- -D warnings`
- `cargo xwin check --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer`
- `cargo xwin clippy --target x86_64-pc-windows-msvc --features windows-ui --bin kite-explorer -- -D warnings`
- `cargo test --locked --offline --lib` (631 passed, 11 ignored).
- Core library tests cover Git status, diff, history, staging, commit, branch,
  stash, rebase, menu, and repository discovery paths. Integration Git tests
  in `tests/core_api_vcs.rs` pass; the separate SVN fixture requires `svnadmin`.
- Manual GPUI verification covers opening the Git client from a repository,
  status selection, scoped diff, lazy Log/Graph creation, and responsive UI
  while background reads are in flight.
- A 10,000-file repository on macOS opened to `git.status_ready` in 580 ms of
  end-to-end click-to-trace time (including the automation click script); the
  virtualized changes list stayed responsive while scrolling through directory
  and file rows.
- An 8,000-line edited file produced a 16,005-line diff. On the same path,
  `git.diff_ready` followed `git.status_ready` by 63 ms, scrolling stayed
  responsive, and the process settled at 1.6% CPU instead of building all
  16,005 GPUI elements.

## Explicit non-claims

A literal 1000x speedup for every Git operation is not physically possible:
`git status` must inspect the worktree, `git log` must traverse history, and
fetch/pull/push are bounded by Git and the network. The matrix separates:

- **eliminated work**: duplicate discovery, auxiliary processes, eager hidden
  views, global lock queues, and polling floors;
- **bounded remaining work**: one Git process per actual query, index/worktree
  I/O, history traversal, hooks, and network transfer.

Release decisions should use the per-row bound rather than a single headline
multiplier.
