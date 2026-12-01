# File Operation Task Matrix

Kite routes every long-running file mutation through one observable task shape. This prevents individual menu, paste, drag, and delete entry points from silently falling back to blocking APIs.

## Shared contract

`src/file_operation.rs` defines:

- `FileOperationKind`: copy, move, recycle.
- `FileOperationPhase`: scanning, transferring, deleting source, recycling, finishing.
- `FileOperationProgress`: totals and completed items/bytes, current source/destination, and indeterminate state.
- `FileOperationItemResult`: a per-source completed, failed, or cancelled result.
- `FileOperationOutcome`: aggregate cancellation plus every item result.
- `FileOperationCancellation`: a cloneable cancellation token shared by the UI and worker.

The Windows GPUI window consumes this contract directly. macOS receives the same snapshot through `FileOperationProgressMonitor` and renders it in `KiteFileOperationWindow.swift`.

## Operation matrix

| Operation | Backend | Progress |
|---|---|---|
| Local copy | Rust chunked copy engine | Determinate items + bytes |
| Same-volume move | Direct rename | Immediate; item-level result |
| Cross-volume move | Scan, chunked copy, then source removal | Copy bytes plus deleting-source phase |
| Local recycle | Pre-scan, then OS recycle API | Scan progress plus indeterminate recycle phase |
| Windows Copy To / device namespace | Shell `IFileOperation` | Native Shell UI; capability checks remain platform-specific |
| Compress / extract | Existing archive engine | Existing archive progress window |

## Failure and cancellation rules

- A failed top-level source does not prevent later sources from being attempted.
- Copy failures and cancellations remove the partial destination created by that attempt.
- A cross-volume move does not remove the source until copying has completed.
- Cut-paste failure or cancellation rewrites the clipboard with unfinished sources only.
- Recycle cancellation keeps completed and unfinished items distinct in the outcome.
- The task result is authoritative over the last progress snapshot. A failed or cancelled task must not be rendered as 100% complete.

## Adding a new operation

1. Use the shared task contract instead of adding a new blocking helper to `src/app.rs`.
2. Emit phase changes synchronously and throttle byte/item updates.
3. Return one `FileOperationItemResult` per user-selected top-level source.
4. Preserve the documented partial-success and cancellation semantics.
5. Add unit coverage for success, partial failure, cancellation, and cleanup.