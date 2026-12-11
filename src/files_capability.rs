//! UI-independent file-operation capabilities with a process-scoped registry.
//!
//! Core API owns permission checks, schemas, and dispatch. This module owns
//! path validation, conflict policy, operation snapshots, cooperative
//! cancellation, timeout handling, retryable results, and filesystem effects.

// Filesystem item errors intentionally carry rich recovery metadata by value.
#![allow(clippy::result_large_err)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Map, Value, json};
use walkdir::WalkDir;

use crate::core_api::{CoreError, CoreErrorKind};

const MAX_STATUS_WAIT_MS: u64 = 300_000;
const OPERATION_RETENTION: Duration = Duration::from_secs(15 * 60);
const COPY_BUFFER_BYTES: usize = 256 * 1024;
const UNIQUE_NAME_LIMIT: usize = 10_000;
static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_BACKUP_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum FilesKind {
    Copy,
    Move,
    Delete,
    Rename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationState {
    Accepted,
    Scanning,
    Running,
    Cancelling,
    Completed,
    Partial,
    Failed,
    Cancelled,
}

impl OperationState {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Partial | Self::Failed | Self::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationPhase {
    Queued,
    Scanning,
    Transferring,
    DeletingSource,
    Recycling,
    Deleting,
    Renaming,
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ItemStatus {
    Pending,
    Running,
    Completed,
    Skipped,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ItemEffect {
    None,
    Partial,
    Complete,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConflictPolicy {
    Error,
    Unique,
    Replace,
}

impl ConflictPolicy {
    fn parse(value: Option<&str>, default: Self) -> Result<Self, CoreError> {
        match value.unwrap_or(match default {
            Self::Error => "error",
            Self::Unique => "unique",
            Self::Replace => "replace",
        }) {
            "error" => Ok(Self::Error),
            "unique" => Ok(Self::Unique),
            "replace" => Ok(Self::Replace),
            other => Err(files_error(
                "invalid_arguments",
                CoreErrorKind::InvalidInput,
                format!("conflict_policy must be error, unique, or replace; got {other}"),
                false,
                "Use error, unique, or replace.",
                Value::Null,
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeleteMode {
    Trash,
    Permanent,
}

impl DeleteMode {
    fn parse(value: Option<&str>) -> Result<Self, CoreError> {
        match value.unwrap_or("trash") {
            "trash" => Ok(Self::Trash),
            "permanent" => Ok(Self::Permanent),
            other => Err(files_error(
                "invalid_arguments",
                CoreErrorKind::InvalidInput,
                format!("mode must be trash or permanent; got {other}"),
                false,
                "Use trash or permanent.",
                Value::Null,
            )),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct FilesItemError {
    code: String,
    kind: CoreErrorKind,
    message: String,
    retryable: bool,
    recovery: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Box<Value>>,
}

#[derive(Clone, Debug, Serialize)]
struct FilesItem {
    source: String,
    destination: Option<String>,
    status: ItemStatus,
    effect: ItemEffect,
    reason: Option<String>,
    error: Option<FilesItemError>,
}

impl FilesItem {
    fn pending(source: &Path) -> Self {
        Self {
            source: source.to_string_lossy().into_owned(),
            destination: None,
            status: ItemStatus::Pending,
            effect: ItemEffect::None,
            reason: None,
            error: None,
        }
    }

    fn completed(source: &Path, destination: Option<&Path>) -> Self {
        Self {
            source: source.to_string_lossy().into_owned(),
            destination: destination.map(|path| path.to_string_lossy().into_owned()),
            status: ItemStatus::Completed,
            effect: ItemEffect::Complete,
            reason: None,
            error: None,
        }
    }

    fn skipped(source: &Path, destination: Option<&Path>, reason: &str) -> Self {
        Self {
            source: source.to_string_lossy().into_owned(),
            destination: destination.map(|path| path.to_string_lossy().into_owned()),
            status: ItemStatus::Skipped,
            effect: ItemEffect::None,
            reason: Some(reason.to_string()),
            error: None,
        }
    }

    fn failed(
        source: &Path,
        destination: Option<&Path>,
        effect: ItemEffect,
        error: FilesItemError,
    ) -> Self {
        Self {
            source: source.to_string_lossy().into_owned(),
            destination: destination.map(|path| path.to_string_lossy().into_owned()),
            status: ItemStatus::Failed,
            effect,
            reason: None,
            error: Some(error),
        }
    }

    fn cancelled(
        source: &Path,
        destination: Option<&Path>,
        effect: ItemEffect,
        error: FilesItemError,
    ) -> Self {
        Self {
            source: source.to_string_lossy().into_owned(),
            destination: destination.map(|path| path.to_string_lossy().into_owned()),
            status: ItemStatus::Cancelled,
            effect,
            reason: None,
            error: Some(error),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
struct OperationTotals {
    sources: u64,
    items: Option<u64>,
    bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
struct OperationProgress {
    completed_items: u64,
    completed_bytes: u64,
    current_source: Option<String>,
    current_destination: Option<String>,
    indeterminate: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
struct OperationSummary {
    completed: u64,
    skipped: u64,
    failed: u64,
    cancelled: u64,
    conflicts: u64,
    copied: u64,
    moved: u64,
    deleted: u64,
    renamed: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
struct OperationRecovery {
    retryable_sources: Vec<String>,
    completed_sources: Vec<String>,
    resumable: bool,
}

#[derive(Clone, Debug, Serialize)]
struct FilesOperationSnapshot {
    operation_id: String,
    kind: FilesKind,
    state: OperationState,
    phase: OperationPhase,
    cancel_requested: bool,
    created_at_unix_ms: u64,
    started_at_unix_ms: Option<u64>,
    updated_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
    totals: OperationTotals,
    progress: OperationProgress,
    summary: OperationSummary,
    items: Vec<FilesItem>,
    items_next_offset: Option<usize>,
    recovery: OperationRecovery,
}

struct OperationInner {
    state: OperationState,
    phase: OperationPhase,
    started_at_unix_ms: Option<u64>,
    updated_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
    cancel_requested: bool,
    totals: OperationTotals,
    progress: OperationProgress,
    conflicts: u64,
    items: Vec<FilesItem>,
}

struct FilesOperation {
    operation_id: String,
    kind: FilesKind,
    created_at_unix_ms: u64,
    cancel: AtomicBool,
    inner: Mutex<OperationInner>,
    changed: Condvar,
}

impl FilesOperation {
    fn new(operation_id: String, kind: FilesKind, sources: &[PathBuf]) -> Self {
        let now = unix_ms();
        Self {
            operation_id,
            kind,
            created_at_unix_ms: now,
            cancel: AtomicBool::new(false),
            inner: Mutex::new(OperationInner {
                state: OperationState::Accepted,
                phase: OperationPhase::Queued,
                started_at_unix_ms: None,
                updated_at_unix_ms: now,
                finished_at_unix_ms: None,
                cancel_requested: false,
                totals: OperationTotals {
                    sources: sources.len() as u64,
                    items: None,
                    bytes: None,
                },
                progress: OperationProgress::default(),
                conflicts: 0,
                items: sources
                    .iter()
                    .map(|source| FilesItem::pending(source))
                    .collect(),
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, OperationInner>, CoreError> {
        self.inner.lock().map_err(|_| {
            files_error(
                "files_internal_error",
                CoreErrorKind::Internal,
                "files operation state lock is poisoned",
                false,
                "Retry with a new operation.",
                Value::Null,
            )
        })
    }

    fn touch(&self, inner: &mut OperationInner) {
        inner.updated_at_unix_ms = unix_ms();
        self.changed.notify_all();
    }

    fn start(&self) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok(());
        }
        let now = unix_ms();
        inner.started_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.state = OperationState::Scanning;
        inner.phase = OperationPhase::Scanning;
        self.touch(&mut inner);
        Ok(())
    }

    fn set_phase(&self, phase: OperationPhase) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok(());
        }
        inner.phase = phase;
        inner.progress.indeterminate = matches!(
            phase,
            OperationPhase::DeletingSource | OperationPhase::Recycling | OperationPhase::Deleting
        );
        self.touch(&mut inner);
        Ok(())
    }

    fn set_totals(&self, items: u64, bytes: Option<u64>) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.totals.items = Some(items);
        inner.totals.bytes = bytes;
        inner.progress.indeterminate = false;
        if !inner.state.is_terminal() {
            inner.state = OperationState::Running;
            inner.phase = match self.kind {
                FilesKind::Copy | FilesKind::Move => OperationPhase::Transferring,
                FilesKind::Delete => OperationPhase::Recycling,
                FilesKind::Rename => OperationPhase::Renaming,
            };
        }
        self.touch(&mut inner);
        Ok(())
    }

    fn set_current(
        &self,
        source: Option<&Path>,
        destination: Option<&Path>,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.progress.current_source = source.map(|path| path.to_string_lossy().into_owned());
        inner.progress.current_destination =
            destination.map(|path| path.to_string_lossy().into_owned());
        self.touch(&mut inner);
        Ok(())
    }

    fn advance_bytes(&self, bytes: u64) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.progress.completed_bytes = inner.progress.completed_bytes.saturating_add(bytes);
        self.touch(&mut inner);
        Ok(())
    }

    fn complete_work_item(&self) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.progress.completed_items = inner.progress.completed_items.saturating_add(1);
        self.touch(&mut inner);
        Ok(())
    }

    fn complete_work(&self, items: u64, bytes: u64) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.progress.completed_items = inner.progress.completed_items.saturating_add(items);
        inner.progress.completed_bytes = inner.progress.completed_bytes.saturating_add(bytes);
        self.touch(&mut inner);
        Ok(())
    }

    fn add_conflict(&self) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.conflicts = inner.conflicts.saturating_add(1);
        self.touch(&mut inner);
        Ok(())
    }

    fn set_item(&self, index: usize, item: FilesItem) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if let Some(slot) = inner.items.get_mut(index) {
            *slot = item;
        }
        self.touch(&mut inner);
        Ok(())
    }

    fn set_pending_items_cancelled(
        &self,
        indices: &[usize],
        error: FilesItemError,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        for index in indices {
            if let Some(item) = inner.items.get_mut(*index)
                && item.status == ItemStatus::Pending
            {
                *item = FilesItem::cancelled(
                    Path::new(&item.source),
                    item.destination.as_deref().map(Path::new),
                    ItemEffect::None,
                    error.clone(),
                );
            }
        }
        self.touch(&mut inner);
        Ok(())
    }

    fn mark_running(&self, index: usize, destination: Option<&Path>) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if let Some(item) = inner.items.get_mut(index) {
            item.status = ItemStatus::Running;
            item.effect = ItemEffect::None;
            item.destination = destination.map(|path| path.to_string_lossy().into_owned());
        }
        self.touch(&mut inner);
        Ok(())
    }

    fn finish(&self, timed_out: bool) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let cancelled = inner
            .items
            .iter()
            .any(|item| item.status == ItemStatus::Cancelled);
        let completed = inner
            .items
            .iter()
            .any(|item| matches!(item.status, ItemStatus::Completed | ItemStatus::Skipped));
        let failed = inner
            .items
            .iter()
            .any(|item| item.status == ItemStatus::Failed);
        let interrupted_or_failed = timed_out || failed;
        inner.state = if cancelled {
            OperationState::Cancelled
        } else if interrupted_or_failed {
            if completed {
                OperationState::Partial
            } else {
                OperationState::Failed
            }
        } else {
            OperationState::Completed
        };
        if inner.state == OperationState::Completed {
            inner.progress.completed_items =
                inner.totals.items.unwrap_or(inner.progress.completed_items);
            inner.progress.completed_bytes =
                inner.totals.bytes.unwrap_or(inner.progress.completed_bytes);
        }
        inner.phase = OperationPhase::Finishing;
        inner.progress.current_source = None;
        inner.progress.current_destination = None;
        inner.progress.indeterminate = false;
        let now = unix_ms();
        inner.updated_at_unix_ms = now;
        inner.finished_at_unix_ms = Some(now);
        self.touch(&mut inner);
        Ok(())
    }

    fn fail_internal(&self, message: String) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let error = item_error(
            "files_internal_error",
            CoreErrorKind::Internal,
            message,
            true,
            "Retry with a new operation.",
            Value::Null,
        );
        for item in &mut inner.items {
            if !matches!(
                item.status,
                ItemStatus::Completed
                    | ItemStatus::Skipped
                    | ItemStatus::Failed
                    | ItemStatus::Cancelled
            ) {
                *item = FilesItem::failed(
                    Path::new(&item.source),
                    item.destination.as_deref().map(Path::new),
                    ItemEffect::Unknown,
                    error.clone(),
                );
            }
        }
        inner.state = OperationState::Failed;
        inner.phase = OperationPhase::Finishing;
        inner.progress.current_source = None;
        inner.progress.current_destination = None;
        inner.progress.indeterminate = false;
        let now = unix_ms();
        inner.updated_at_unix_ms = now;
        inner.finished_at_unix_ms = Some(now);
        self.touch(&mut inner);
        Ok(())
    }

    fn request_cancel(&self) -> Result<(bool, bool), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok((false, true));
        }
        if self.kind == FilesKind::Rename {
            return Err(files_error(
                "operation_not_cancellable",
                CoreErrorKind::PreconditionFailed,
                "rename operations are synchronous and cannot be cancelled",
                false,
                "Wait for the rename to finish.",
                Value::Null,
            ));
        }
        if inner.cancel_requested {
            return Ok((false, false));
        }
        self.cancel.store(true, Ordering::SeqCst);
        inner.cancel_requested = true;
        inner.state = OperationState::Cancelling;
        self.touch(&mut inner);
        Ok((true, false))
    }

    fn snapshot_value(
        &self,
        wait_ms: u64,
        include_items: bool,
        item_offset: usize,
        item_limit: usize,
    ) -> Result<Value, CoreError> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms.min(MAX_STATUS_WAIT_MS));
        let mut inner = self.lock()?;
        while !inner.state.is_terminal() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .changed
                .wait_timeout(inner, remaining.min(Duration::from_millis(25)))
                .map_err(|_| {
                    files_error(
                        "files_internal_error",
                        CoreErrorKind::Internal,
                        "files operation wait lock is poisoned",
                        false,
                        "Retry status polling.",
                        Value::Null,
                    )
                })?;
            inner = next;
        }

        let summary = summarize(self.kind, &inner.items, inner.conflicts);
        let recovery = recovery(&inner.items);
        let total_items = inner.items.len();
        let items = if include_items {
            inner
                .items
                .iter()
                .skip(item_offset)
                .take(item_limit)
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let next_offset = if include_items && item_offset.saturating_add(items.len()) < total_items
        {
            Some(item_offset.saturating_add(items.len()))
        } else {
            None
        };
        let snapshot = FilesOperationSnapshot {
            operation_id: self.operation_id.clone(),
            kind: self.kind,
            state: inner.state,
            phase: inner.phase,
            cancel_requested: inner.cancel_requested,
            created_at_unix_ms: self.created_at_unix_ms,
            started_at_unix_ms: inner.started_at_unix_ms,
            updated_at_unix_ms: inner.updated_at_unix_ms,
            finished_at_unix_ms: inner.finished_at_unix_ms,
            totals: inner.totals.clone(),
            progress: inner.progress.clone(),
            summary,
            items,
            items_next_offset: next_offset,
            recovery,
        };
        let mut value = serde_json::to_value(snapshot)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if !include_items && let Some(object) = value.as_object_mut() {
            object.remove("items");
        }
        Ok(value)
    }
}

#[derive(Clone)]
struct IdempotentStart {
    tool: String,
    fingerprint: String,
    operation_id: String,
    initial_snapshot: Value,
}

#[derive(Default)]
struct RegistryState {
    operations: HashMap<String, Arc<FilesOperation>>,
    starts: HashMap<String, IdempotentStart>,
}

#[derive(Default)]
pub struct FilesOperationRegistry {
    state: Mutex<RegistryState>,
}

impl FilesOperationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invoke(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        trace_id: &str,
        idempotency_key: Option<&str>,
        confirmed: bool,
        deadline_unix_ms: Option<u64>,
    ) -> Result<(Value, bool, bool), CoreError> {
        match tool {
            "files_copy" | "files_move" | "files_delete" | "files_rename" => self.start(
                tool,
                arguments,
                trace_id,
                idempotency_key,
                confirmed,
                deadline_unix_ms,
            ),
            "files_operation_status" => Ok((self.status(arguments)?, false, false)),
            "files_operation_cancel" => self
                .cancel(arguments)
                .map(|(value, changed)| (value, changed, false)),
            _ => Err(CoreError::not_found(
                "operation_not_found",
                format!("unknown files capability: {tool}"),
            )),
        }
    }

    fn start(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        trace_id: &str,
        idempotency_key: Option<&str>,
        confirmed: bool,
        deadline_unix_ms: Option<u64>,
    ) -> Result<(Value, bool, bool), CoreError> {
        let key = idempotency_key
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                files_error(
                    "invalid_arguments",
                    CoreErrorKind::InvalidInput,
                    "files start capabilities require a non-empty idempotency key",
                    false,
                    "Provide ExecutionContext.idempotency_key or use the CLI, which generates one.",
                    Value::Null,
                )
            })?;
        let request = StartRequest::parse(tool, arguments, confirmed)?;
        let fingerprint = fingerprint(arguments)?;
        let kind = request.kind();
        let sources = request.sources();

        {
            let mut state = lock_registry(&self.state)?;
            prune_locked(&mut state, unix_ms());
            if let Some(entry) = state.starts.get(key) {
                if entry.tool != tool || entry.fingerprint != fingerprint {
                    return Err(files_error(
                        "idempotency_conflict",
                        CoreErrorKind::Conflict,
                        format!(
                            "idempotency key {key} is already bound to a different files request"
                        ),
                        false,
                        "Use a new idempotency key for a different request.",
                        Value::Null,
                    ));
                }
                return Ok((entry.initial_snapshot.clone(), false, true));
            }
        }

        let operation_id = new_operation_id();
        let operation = Arc::new(FilesOperation::new(operation_id.clone(), kind, sources));
        let initial_snapshot = operation.snapshot_value(0, true, 0, 200)?;
        {
            let mut state = lock_registry(&self.state)?;
            if let Some(entry) = state.starts.get(key) {
                if entry.tool != tool || entry.fingerprint != fingerprint {
                    return Err(files_error(
                        "idempotency_conflict",
                        CoreErrorKind::Conflict,
                        format!(
                            "idempotency key {key} is already bound to a different files request"
                        ),
                        false,
                        "Use a new idempotency key for a different request.",
                        Value::Null,
                    ));
                }
                return Ok((entry.initial_snapshot.clone(), false, true));
            }
            state
                .operations
                .insert(operation_id.clone(), operation.clone());
            state.starts.insert(
                key.to_string(),
                IdempotentStart {
                    tool: tool.to_string(),
                    fingerprint,
                    operation_id: operation_id.clone(),
                    initial_snapshot: initial_snapshot.clone(),
                },
            );
        }

        if matches!(&request, StartRequest::Rename(_)) {
            let changed = run_rename(&operation, request)?;
            let snapshot = operation.snapshot_value(0, true, 0, 200)?;
            return Ok((snapshot, changed, false));
        }

        let worker_operation = operation.clone();
        thread::Builder::new()
            .name(format!("kite-files-{tool}-{operation_id}"))
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    run_long_operation(&worker_operation, request, deadline_unix_ms)
                }));
                if let Err(panic) = result {
                    let _ = worker_operation.fail_internal(panic_message(panic));
                }
            })
            .map_err(|error| {
                files_error(
                    "files_internal_error",
                    CoreErrorKind::Internal,
                    format!("failed to start files worker: {error}"),
                    true,
                    "Retry with a new operation.",
                    json!({ "operation_id": operation_id }),
                )
            })?;

        let _ = trace_id;
        Ok((initial_snapshot, false, false))
    }

    fn status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        validate_allowed_keys(
            arguments,
            &[
                "operation_id",
                "wait_ms",
                "include_items",
                "item_offset",
                "item_limit",
            ],
        )?;
        let operation_id = required_string(arguments, "operation_id")?;
        let wait_ms = optional_u64(arguments, "wait_ms")?
            .unwrap_or(0)
            .min(MAX_STATUS_WAIT_MS);
        let include_items = optional_bool(arguments, "include_items")?.unwrap_or(true);
        let item_offset = optional_u64(arguments, "item_offset")?.unwrap_or(0) as usize;
        let item_limit = optional_u64(arguments, "item_limit")?
            .unwrap_or(100)
            .clamp(1, 200) as usize;
        {
            let mut state = lock_registry(&self.state)?;
            prune_locked(&mut state, unix_ms());
        }
        let operation = self.operation(operation_id)?;
        operation.snapshot_value(wait_ms, include_items, item_offset, item_limit)
    }

    fn cancel(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        validate_allowed_keys(arguments, &["operation_id", "reason"])?;
        let operation_id = required_string(arguments, "operation_id")?;
        if let Some(reason) = arguments.get("reason").and_then(Value::as_str)
            && reason.len() > 1024
        {
            return Err(CoreError::invalid_args("reason must be at most 1024 bytes"));
        }
        let operation = self.operation(operation_id)?;
        let (changed, _already_terminal) = operation.request_cancel()?;
        Ok((operation.snapshot_value(0, true, 0, 200)?, changed))
    }

    fn operation(&self, operation_id: &str) -> Result<Arc<FilesOperation>, CoreError> {
        lock_registry(&self.state)?
            .operations
            .get(operation_id)
            .cloned()
            .ok_or_else(|| {
                files_error(
                    "operation_not_found",
                    CoreErrorKind::NotFound,
                    format!("files operation not found: {operation_id}"),
                    false,
                    "Start a new operation or confirm the 15-minute retention window.",
                    json!({ "operation_id": operation_id }),
                )
            })
    }
}

enum StartRequest {
    CopyMove(CopyMoveRequest),
    Delete(DeleteRequest),
    Rename(RenameRequest),
}

impl StartRequest {
    fn parse(
        tool: &str,
        arguments: &Map<String, Value>,
        confirmed: bool,
    ) -> Result<Self, CoreError> {
        match tool {
            "files_copy" => Ok(Self::CopyMove(parse_copy_move(
                FilesKind::Copy,
                arguments,
                confirmed,
            )?)),
            "files_move" => Ok(Self::CopyMove(parse_copy_move(
                FilesKind::Move,
                arguments,
                confirmed,
            )?)),
            "files_delete" => Ok(Self::Delete(parse_delete(arguments, confirmed)?)),
            "files_rename" => Ok(Self::Rename(parse_rename(arguments, confirmed)?)),
            _ => Err(CoreError::invalid_args(format!(
                "unknown files start capability: {tool}"
            ))),
        }
    }

    fn kind(&self) -> FilesKind {
        match self {
            Self::CopyMove(request) => request.kind,
            Self::Delete(_) => FilesKind::Delete,
            Self::Rename(_) => FilesKind::Rename,
        }
    }

    fn sources(&self) -> &[PathBuf] {
        match self {
            Self::CopyMove(request) => &request.sources,
            Self::Delete(request) => &request.paths,
            Self::Rename(request) => std::slice::from_ref(&request.source),
        }
    }
}

struct CopyMoveRequest {
    kind: FilesKind,
    sources: Vec<PathBuf>,
    destination: PathBuf,
    recursive: bool,
    conflict_policy: ConflictPolicy,
}

struct DeleteRequest {
    paths: Vec<PathBuf>,
    mode: DeleteMode,
    recursive: bool,
}

struct RenameRequest {
    source: PathBuf,
    new_name: String,
    conflict_policy: ConflictPolicy,
}

struct PreparedTransfer {
    index: usize,
    source: PathBuf,
    plan: TargetPlan,
    scan: ScanSummary,
}

struct TargetPlan {
    destination: PathBuf,
    replace: bool,
    fingerprint: Option<TargetFingerprint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TargetFingerprint {
    kind: &'static str,
    size: u64,
    modified_unix_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct ScanSummary {
    items: u64,
    bytes: u64,
}

enum EngineError {
    Cancelled(ItemEffect),
    Timeout(ItemEffect),
    Failed(FilesItemError, ItemEffect),
}

fn run_long_operation(
    operation: &FilesOperation,
    request: StartRequest,
    deadline_unix_ms: Option<u64>,
) {
    if operation.start().is_err() {
        return;
    }
    match request {
        StartRequest::CopyMove(request) => run_copy_move(operation, request, deadline_unix_ms),
        StartRequest::Delete(request) => run_delete(operation, request, deadline_unix_ms),
        StartRequest::Rename(_) => {}
    }
}

fn run_copy_move(
    operation: &FilesOperation,
    request: CopyMoveRequest,
    deadline_unix_ms: Option<u64>,
) {
    let mut prepared = Vec::new();
    let mut planned = HashSet::new();
    let mut total_items = 0u64;
    let mut total_bytes = 0u64;
    let mut timed_out = false;

    for (index, source) in request.sources.iter().enumerate() {
        if let Err(error) = checkpoint(operation, deadline_unix_ms) {
            let remaining = (index..request.sources.len()).collect::<Vec<_>>();
            mark_interrupted(operation, &remaining, error, &mut timed_out);
            break;
        }
        let metadata = match fs::symlink_metadata(source) {
            Ok(metadata) => metadata,
            Err(error) => {
                let item = FilesItem::failed(
                    source,
                    None,
                    ItemEffect::None,
                    io_item_error("read source metadata", source, &error),
                );
                let _ = operation.set_item(index, item);
                continue;
            }
        };
        if metadata.is_dir() && !request.recursive {
            let item = FilesItem::failed(
                source,
                None,
                ItemEffect::None,
                item_error(
                    "recursive_required",
                    CoreErrorKind::PreconditionFailed,
                    "source is a directory and recursive=false",
                    false,
                    "Enable recursive or select files only.",
                    json!({ "path": source.to_string_lossy() }),
                ),
            );
            let _ = operation.set_item(index, item);
            continue;
        }
        if request.kind == FilesKind::Move
            && source
                .parent()
                .is_some_and(|parent| paths_equal(parent, &request.destination))
        {
            let _ = operation.set_item(
                index,
                FilesItem::skipped(source, Some(source), "already_at_destination"),
            );
            continue;
        }
        let plan = match plan_target(
            operation,
            &planned,
            source,
            &request.destination,
            request.kind,
            request.conflict_policy,
        ) {
            Ok(plan) => plan,
            Err(error) => {
                let _ = operation.set_item(
                    index,
                    FilesItem::failed(source, None, ItemEffect::None, error),
                );
                continue;
            }
        };
        planned.insert(path_key(&plan.destination));
        let scan = match scan_source(source, operation, deadline_unix_ms) {
            Ok(scan) => scan,
            Err(EngineError::Cancelled(_)) => {
                let remaining = (index..request.sources.len()).collect::<Vec<_>>();
                mark_interrupted(
                    operation,
                    &remaining,
                    EngineError::Cancelled(ItemEffect::None),
                    &mut timed_out,
                );
                break;
            }
            Err(EngineError::Timeout(_)) => {
                let remaining = (index..request.sources.len()).collect::<Vec<_>>();
                mark_interrupted(
                    operation,
                    &remaining,
                    EngineError::Timeout(ItemEffect::None),
                    &mut timed_out,
                );
                break;
            }
            Err(EngineError::Failed(error, effect)) => {
                let _ = operation.set_item(
                    index,
                    FilesItem::failed(source, Some(&plan.destination), effect, error),
                );
                continue;
            }
        };
        total_items = total_items.saturating_add(scan.items);
        total_bytes = total_bytes.saturating_add(scan.bytes);
        prepared.push(PreparedTransfer {
            index,
            source: source.clone(),
            plan,
            scan,
        });
    }

    let _ = operation.set_totals(total_items, Some(total_bytes));
    let _ = operation.set_phase(match request.kind {
        FilesKind::Copy => OperationPhase::Transferring,
        FilesKind::Move => OperationPhase::Transferring,
        _ => OperationPhase::Transferring,
    });

    for (position, item) in prepared.iter().enumerate() {
        if let Err(error) = checkpoint(operation, deadline_unix_ms) {
            let remaining = prepared[position..]
                .iter()
                .map(|item| item.index)
                .collect::<Vec<_>>();
            mark_interrupted(operation, &remaining, error, &mut timed_out);
            break;
        }
        let _ = operation.mark_running(item.index, Some(&item.plan.destination));
        let result = transfer_one(
            operation,
            &item.source,
            &item.plan,
            request.kind,
            item.scan,
            deadline_unix_ms,
        );
        match result {
            Ok(()) => {
                let _ = operation.set_item(
                    item.index,
                    FilesItem::completed(&item.source, Some(&item.plan.destination)),
                );
            }
            Err(EngineError::Cancelled(effect)) => {
                let error = cancelled_item_error(effect);
                let _ = operation.set_item(
                    item.index,
                    FilesItem::cancelled(&item.source, Some(&item.plan.destination), effect, error),
                );
                let remaining = prepared[position + 1..]
                    .iter()
                    .map(|item| item.index)
                    .collect::<Vec<_>>();
                let _ = operation.set_pending_items_cancelled(
                    &remaining,
                    cancelled_item_error(ItemEffect::None),
                );
                break;
            }
            Err(EngineError::Timeout(effect)) => {
                timed_out = true;
                let error = timeout_item_error(effect);
                let _ = operation.set_item(
                    item.index,
                    FilesItem::failed(&item.source, Some(&item.plan.destination), effect, error),
                );
                let remaining = prepared[position + 1..]
                    .iter()
                    .map(|item| item.index)
                    .collect::<Vec<_>>();
                let _ = operation
                    .set_interrupted_failed(&remaining, timeout_item_error(ItemEffect::None));
                break;
            }
            Err(EngineError::Failed(error, effect)) => {
                let _ = operation.set_item(
                    item.index,
                    FilesItem::failed(&item.source, Some(&item.plan.destination), effect, error),
                );
            }
        }
    }
    let _ = operation.finish(timed_out);
}

fn run_delete(operation: &FilesOperation, request: DeleteRequest, deadline_unix_ms: Option<u64>) {
    let mut scans = Vec::<(usize, PathBuf, ScanSummary)>::new();
    let mut total_items = 0u64;
    let mut total_bytes = 0u64;
    let mut timed_out = false;

    for (index, path) in request.paths.iter().enumerate() {
        if let Err(error) = checkpoint(operation, deadline_unix_ms) {
            let remaining = (index..request.paths.len()).collect::<Vec<_>>();
            mark_interrupted(operation, &remaining, error, &mut timed_out);
            break;
        }
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                let _ = operation.set_item(
                    index,
                    FilesItem::failed(
                        path,
                        None,
                        ItemEffect::None,
                        io_item_error("read delete source", path, &error),
                    ),
                );
                continue;
            }
        };
        if metadata.is_dir() && !request.recursive {
            let _ = operation.set_item(
                index,
                FilesItem::failed(
                    path,
                    None,
                    ItemEffect::None,
                    item_error(
                        "recursive_required",
                        CoreErrorKind::PreconditionFailed,
                        "path is a directory and recursive=false",
                        false,
                        "Enable recursive or delete files only.",
                        json!({ "path": path.to_string_lossy() }),
                    ),
                ),
            );
            continue;
        }
        match scan_delete_source(path, operation, deadline_unix_ms) {
            Ok(scan) => {
                total_items = total_items.saturating_add(scan.items);
                total_bytes = total_bytes.saturating_add(scan.bytes);
                scans.push((index, path.clone(), scan));
            }
            Err(EngineError::Failed(error, effect)) => {
                let _ = operation.set_item(index, FilesItem::failed(path, None, effect, error));
            }
            Err(error) => {
                let remaining = (index..request.paths.len()).collect::<Vec<_>>();
                mark_interrupted(operation, &remaining, error, &mut timed_out);
                break;
            }
        }
    }

    let _ = operation.set_totals(total_items, Some(total_bytes));
    let _ = operation.set_phase(match request.mode {
        DeleteMode::Trash => OperationPhase::Recycling,
        DeleteMode::Permanent => OperationPhase::Deleting,
    });

    for (position, (index, path, _scan)) in scans.iter().enumerate() {
        if let Err(error) = checkpoint(operation, deadline_unix_ms) {
            let remaining = scans[position..]
                .iter()
                .map(|(index, _, _)| *index)
                .collect::<Vec<_>>();
            mark_interrupted(operation, &remaining, error, &mut timed_out);
            break;
        }
        let _ = operation.mark_running(*index, None);
        let result = match request.mode {
            DeleteMode::Trash => crate::fs::recycle_entry(path).map_err(|message| {
                EngineError::Failed(
                    item_error(
                        "recycle_unavailable",
                        CoreErrorKind::PreconditionFailed,
                        message,
                        false,
                        "Choose permanent deletion explicitly or use a filesystem with recycle-bin support.",
                        json!({ "path": path.to_string_lossy() }),
                    ),
                    ItemEffect::None,
                )
            }),
            DeleteMode::Permanent => permanent_delete(operation, path, deadline_unix_ms),
        };
        match result {
            Ok(()) => {
                let _ = operation.set_item(*index, FilesItem::completed(path, None));
            }
            Err(EngineError::Cancelled(effect)) => {
                let _ = operation.set_item(
                    *index,
                    FilesItem::cancelled(path, None, effect, cancelled_item_error(effect)),
                );
                let remaining = scans[position + 1..]
                    .iter()
                    .map(|(index, _, _)| *index)
                    .collect::<Vec<_>>();
                let _ = operation.set_pending_items_cancelled(
                    &remaining,
                    cancelled_item_error(ItemEffect::None),
                );
                break;
            }
            Err(EngineError::Timeout(effect)) => {
                timed_out = true;
                let _ = operation.set_item(
                    *index,
                    FilesItem::failed(path, None, effect, timeout_item_error(effect)),
                );
                let remaining = scans[position + 1..]
                    .iter()
                    .map(|(index, _, _)| *index)
                    .collect::<Vec<_>>();
                let _ = operation
                    .set_interrupted_failed(&remaining, timeout_item_error(ItemEffect::None));
                break;
            }
            Err(EngineError::Failed(error, effect)) => {
                let _ = operation.set_item(*index, FilesItem::failed(path, None, effect, error));
            }
        }
    }
    let _ = operation.finish(timed_out);
}

fn run_rename(operation: &FilesOperation, request: StartRequest) -> Result<bool, CoreError> {
    let StartRequest::Rename(request) = request else {
        return Ok(false);
    };
    let _ = operation.start();
    let _ = operation.set_totals(1, Some(0));
    let _ = operation.set_phase(OperationPhase::Renaming);
    let parent = request
        .source
        .parent()
        .ok_or_else(|| CoreError::invalid_args("root directories cannot be renamed"))?;
    match fs::symlink_metadata(&request.source) {
        Ok(_) => {}
        Err(error) => {
            let item = FilesItem::failed(
                &request.source,
                None,
                ItemEffect::None,
                io_item_error("read rename source", &request.source, &error),
            );
            let _ = operation.set_item(0, item);
            let _ = operation.finish(false);
            return Ok(false);
        }
    }

    let exact_target = parent.join(&request.new_name);
    if request
        .source
        .file_name()
        .is_some_and(|name| name == request.new_name.as_str())
    {
        let _ = operation.set_item(
            0,
            FilesItem::skipped(&request.source, Some(&exact_target), "unchanged_name"),
        );
        let _ = operation.finish(false);
        return Ok(false);
    }

    let mut planned = HashSet::new();
    let plan = match plan_rename_target(
        operation,
        &planned,
        &request.source,
        &exact_target,
        request.conflict_policy,
    ) {
        Ok(plan) => plan,
        Err(error) => {
            let _ = operation.set_item(
                0,
                FilesItem::failed(
                    &request.source,
                    Some(&exact_target),
                    ItemEffect::None,
                    error,
                ),
            );
            let _ = operation.finish(false);
            return Ok(false);
        }
    };
    planned.insert(path_key(&plan.destination));
    let result = rename_one(operation, &request.source, &plan);
    match result {
        Ok(()) => {
            let _ = operation.set_item(
                0,
                FilesItem::completed(&request.source, Some(&plan.destination)),
            );
            let _ = operation.finish(false);
            Ok(true)
        }
        Err(EngineError::Failed(error, effect)) => {
            let _ = operation.set_item(
                0,
                FilesItem::failed(&request.source, Some(&plan.destination), effect, error),
            );
            let _ = operation.finish(false);
            Ok(false)
        }
        Err(EngineError::Cancelled(effect)) | Err(EngineError::Timeout(effect)) => {
            let _ = operation.set_item(
                0,
                FilesItem::failed(
                    &request.source,
                    Some(&plan.destination),
                    effect,
                    item_error(
                        "filesystem_io",
                        CoreErrorKind::External,
                        "unexpected interruption during synchronous rename",
                        true,
                        "Inspect both source and destination, then retry with a new operation.",
                        Value::Null,
                    ),
                ),
            );
            let _ = operation.finish(false);
            Ok(false)
        }
    }
}

fn parse_copy_move(
    kind: FilesKind,
    arguments: &Map<String, Value>,
    confirmed: bool,
) -> Result<CopyMoveRequest, CoreError> {
    validate_allowed_keys(
        arguments,
        &[
            "sources",
            "destination",
            "working_directory",
            "recursive",
            "conflict_policy",
        ],
    )?;
    let working_directory = resolve_working_directory(arguments)?;
    let raw_sources = string_array(arguments, "sources")?;
    if raw_sources.is_empty() {
        return Err(CoreError::invalid_args("sources must not be empty"));
    }
    let destination_raw = required_string(arguments, "destination")?;
    let destination = resolve_input_path(destination_raw, working_directory.as_deref())?;
    let destination = dunce::canonicalize(&destination).map_err(|error| {
        files_error(
            "destination_not_found",
            CoreErrorKind::NotFound,
            format!("destination directory is unavailable: {error}"),
            false,
            "Choose an existing destination directory.",
            json!({ "destination": destination.to_string_lossy() }),
        )
    })?;
    if !destination.is_dir() {
        return Err(CoreError::invalid_args(
            "destination must be an existing directory",
        ));
    }
    let recursive = optional_bool(arguments, "recursive")?.unwrap_or(true);
    let conflict_policy = ConflictPolicy::parse(
        optional_string(arguments, "conflict_policy")?,
        ConflictPolicy::Unique,
    )?;
    if conflict_policy == ConflictPolicy::Replace && !confirmed {
        return Err(confirmation_required());
    }

    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for raw in raw_sources {
        let source = resolve_input_path(&raw, working_directory.as_deref())?;
        ensure_source_exists(&source)?;
        ensure_not_root(&source)?;
        let key = path_key(&source);
        if seen.insert(key) {
            sources.push(source);
        }
    }
    for source in &sources {
        if source.is_dir() && destination_inside_source(source, &destination) {
            return Err(files_error(
                "destination_inside_source",
                CoreErrorKind::Conflict,
                "destination may not be the source directory or one of its descendants",
                false,
                "Choose a destination outside the source tree.",
                json!({
                    "source": source.to_string_lossy(),
                    "destination": destination.to_string_lossy(),
                }),
            ));
        }
    }
    Ok(CopyMoveRequest {
        kind,
        sources,
        destination,
        recursive,
        conflict_policy,
    })
}

fn parse_delete(
    arguments: &Map<String, Value>,
    confirmed: bool,
) -> Result<DeleteRequest, CoreError> {
    validate_allowed_keys(
        arguments,
        &["paths", "working_directory", "mode", "recursive"],
    )?;
    if !confirmed {
        return Err(confirmation_required());
    }
    let working_directory = resolve_working_directory(arguments)?;
    let raw_paths = string_array(arguments, "paths")?;
    if raw_paths.is_empty() {
        return Err(CoreError::invalid_args("paths must not be empty"));
    }
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for raw in raw_paths {
        let path = resolve_input_path(&raw, working_directory.as_deref())?;
        ensure_source_exists(&path)?;
        ensure_not_root(&path)?;
        let key = path_key(&path);
        if seen.insert(key) {
            paths.push(path);
        }
    }
    Ok(DeleteRequest {
        paths,
        mode: DeleteMode::parse(optional_string(arguments, "mode")?)?,
        recursive: optional_bool(arguments, "recursive")?.unwrap_or(true),
    })
}

fn parse_rename(
    arguments: &Map<String, Value>,
    confirmed: bool,
) -> Result<RenameRequest, CoreError> {
    validate_allowed_keys(
        arguments,
        &["source", "new_name", "working_directory", "conflict_policy"],
    )?;
    let working_directory = resolve_working_directory(arguments)?;
    let source = resolve_input_path(
        required_string(arguments, "source")?,
        working_directory.as_deref(),
    )?;
    ensure_source_exists(&source)?;
    ensure_not_root(&source)?;
    let raw_name = required_string(arguments, "new_name")?;
    validate_new_name(raw_name)?;
    let conflict_policy = ConflictPolicy::parse(
        optional_string(arguments, "conflict_policy")?,
        ConflictPolicy::Error,
    )?;
    if conflict_policy == ConflictPolicy::Replace && !confirmed {
        return Err(confirmation_required());
    }
    Ok(RenameRequest {
        source,
        new_name: raw_name.to_string(),
        conflict_policy,
    })
}

fn plan_target(
    operation: &FilesOperation,
    planned: &HashSet<String>,
    source: &Path,
    destination_dir: &Path,
    _kind: FilesKind,
    policy: ConflictPolicy,
) -> Result<TargetPlan, FilesItemError> {
    let name = source.file_name().ok_or_else(|| {
        item_error(
            "path_is_root",
            CoreErrorKind::InvalidInput,
            "filesystem roots cannot be copied or moved",
            false,
            "Select a specific file or directory.",
            json!({ "path": source.to_string_lossy() }),
        )
    })?;
    let original = destination_dir.join(name);
    let exists = path_exists(&original);
    if !exists && !planned.contains(&path_key(&original)) {
        return Ok(TargetPlan {
            destination: original,
            replace: false,
            fingerprint: None,
        });
    }
    let _ = operation.add_conflict();
    match policy {
        ConflictPolicy::Error => Err(item_error(
            "target_exists",
            CoreErrorKind::Conflict,
            "destination already contains an item with the same name",
            true,
            "Choose unique, replace with explicit confirmation, or cancel.",
            json!({ "destination": original.to_string_lossy() }),
        )),
        ConflictPolicy::Unique => {
            let destination = unique_name(destination_dir, name, planned)?;
            Ok(TargetPlan {
                destination,
                replace: false,
                fingerprint: None,
            })
        }
        ConflictPolicy::Replace => {
            let fingerprint = target_fingerprint(&original)?;
            validate_replace_target(source, &original)?;
            Ok(TargetPlan {
                destination: original,
                replace: true,
                fingerprint: Some(fingerprint),
            })
        }
    }
}

fn plan_rename_target(
    operation: &FilesOperation,
    planned: &HashSet<String>,
    source: &Path,
    exact_target: &Path,
    policy: ConflictPolicy,
) -> Result<TargetPlan, FilesItemError> {
    let same_entry = paths_equal(source, exact_target);
    let exists = path_exists(exact_target);
    if !exists || same_entry {
        return Ok(TargetPlan {
            destination: exact_target.to_path_buf(),
            replace: false,
            fingerprint: None,
        });
    }
    let _ = operation.add_conflict();
    match policy {
        ConflictPolicy::Error => Err(item_error(
            "target_exists",
            CoreErrorKind::Conflict,
            "target name already exists",
            true,
            "Choose unique, replace with explicit confirmation, or cancel.",
            json!({ "target": exact_target.to_string_lossy() }),
        )),
        ConflictPolicy::Unique => {
            let parent = exact_target.parent().unwrap_or_else(|| Path::new("."));
            let name = exact_target.file_name().ok_or_else(|| {
                item_error(
                    "invalid_file_name",
                    CoreErrorKind::InvalidInput,
                    "new_name does not resolve to a file name",
                    false,
                    "Use a valid single file name.",
                    Value::Null,
                )
            })?;
            Ok(TargetPlan {
                destination: unique_name(parent, name, planned)?,
                replace: false,
                fingerprint: None,
            })
        }
        ConflictPolicy::Replace => {
            let fingerprint = target_fingerprint(exact_target)?;
            validate_replace_target(source, exact_target)?;
            Ok(TargetPlan {
                destination: exact_target.to_path_buf(),
                replace: true,
                fingerprint: Some(fingerprint),
            })
        }
    }
}

fn transfer_one(
    operation: &FilesOperation,
    source: &Path,
    plan: &TargetPlan,
    kind: FilesKind,
    scan: ScanSummary,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    let backup = if plan.replace {
        Some(backup_target(
            operation,
            source,
            &plan.destination,
            plan.fingerprint.as_ref(),
        )?)
    } else {
        None
    };
    let result = match kind {
        FilesKind::Copy => copy_tree(
            operation,
            source,
            &plan.destination,
            Some(scan),
            deadline_unix_ms,
        ),
        FilesKind::Move => move_tree(operation, source, &plan.destination, deadline_unix_ms),
        _ => unreachable!("copy/move request expected"),
    };
    finish_replace(operation, source, plan, backup, result)
}

fn finish_replace(
    operation: &FilesOperation,
    source: &Path,
    plan: &TargetPlan,
    backup: Option<PathBuf>,
    result: Result<(), EngineError>,
) -> Result<(), EngineError> {
    match result {
        Ok(()) => {
            if let Some(backup) = backup
                && let Err(error) = remove_path_permanent(&backup, operation)
            {
                return Err(EngineError::Failed(
                    item_error(
                        "cleanup_failed",
                        CoreErrorKind::External,
                        format!(
                            "replacement completed but the old target backup could not be removed: {error}"
                        ),
                        true,
                        "Inspect and remove the Kite backup path before retrying.",
                        json!({ "backup": backup.to_string_lossy() }),
                    ),
                    ItemEffect::Partial,
                ));
            }
            Ok(())
        }
        Err(error) => {
            if let Some(backup) = backup {
                let _ = cleanup_new_destination(&plan.destination, operation);
                let restore = fs::rename(&backup, &plan.destination);
                if restore.is_err() {
                    return Err(EngineError::Failed(
                        item_error(
                            "cleanup_failed",
                            CoreErrorKind::External,
                            "operation failed and the original target could not be restored",
                            true,
                            "Inspect the source, target, and Kite backup path manually.",
                            json!({
                                "source": source.to_string_lossy(),
                                "destination": plan.destination.to_string_lossy(),
                                "backup": backup.to_string_lossy(),
                            }),
                        ),
                        ItemEffect::Unknown,
                    ));
                }
            }
            Err(error)
        }
    }
}

fn backup_target(
    operation: &FilesOperation,
    source: &Path,
    target: &Path,
    expected: Option<&TargetFingerprint>,
) -> Result<PathBuf, EngineError> {
    if let Some(expected) = expected {
        let current = target_fingerprint(target)
            .map_err(|error| EngineError::Failed(error, ItemEffect::None))?;
        if &current != expected {
            return Err(EngineError::Failed(
                item_error(
                    "target_changed",
                    CoreErrorKind::Conflict,
                    "target changed after pre-scan",
                    true,
                    "Re-scan and confirm replace again.",
                    json!({ "target": target.to_string_lossy() }),
                ),
                ItemEffect::None,
            ));
        }
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let backup = parent.join(format!(
        ".kite-files-backup-{}-{}",
        std::process::id(),
        NEXT_BACKUP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::rename(target, &backup).map_err(|error| {
        EngineError::Failed(
            io_item_error("backup replace target", target, &error),
            ItemEffect::None,
        )
    })?;
    let _ = operation.set_current(Some(source), Some(target));
    Ok(backup)
}

fn copy_tree(
    operation: &FilesOperation,
    source: &Path,
    destination: &Path,
    scan: Option<ScanSummary>,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    checkpoint(operation, deadline_unix_ms)?;
    let metadata = fs::symlink_metadata(source).map_err(|error| {
        EngineError::Failed(
            io_item_error("read source metadata", source, &error),
            ItemEffect::None,
        )
    })?;
    if is_link_like(source, &metadata) {
        return Err(EngineError::Failed(
            item_error(
                "symlink_unsupported",
                CoreErrorKind::PreconditionFailed,
                "symbolic links, junctions, and reparse points cannot be copied",
                false,
                "Remove the link or use a platform tool for the link.",
                json!({ "path": source.to_string_lossy() }),
            ),
            ItemEffect::None,
        ));
    }
    if let Some(scan) = scan.filter(|scan| scan.items <= 4_096 && scan.bytes <= 512 * 1024 * 1024) {
        match crate::file_operation::try_fast_clone(source, destination) {
            crate::file_operation::FastCloneOutcome::Cloned => {
                if operation.cancel.load(Ordering::SeqCst) {
                    let _ = cleanup_new_destination(destination, operation);
                    return Err(EngineError::Cancelled(ItemEffect::None));
                }
                if deadline_unix_ms.is_some_and(|deadline| unix_ms() >= deadline) {
                    let _ = cleanup_new_destination(destination, operation);
                    return Err(EngineError::Timeout(ItemEffect::None));
                }
                let _ = operation.complete_work(scan.items, scan.bytes);
                return Ok(());
            }
            crate::file_operation::FastCloneOutcome::Unsupported => {}
            crate::file_operation::FastCloneOutcome::Failed(error) => {
                return Err(EngineError::Failed(
                    item_error(
                        "filesystem_io",
                        CoreErrorKind::External,
                        error,
                        true,
                        "Check filesystem support, free space, and permissions, then retry.",
                        json!({ "source": source.to_string_lossy() }),
                    ),
                    ItemEffect::None,
                ));
            }
        }
    }
    if metadata.is_file() {
        copy_file(operation, source, destination, &metadata, deadline_unix_ms)?;
        let _ = operation.complete_work_item();
        return Ok(());
    }
    if !metadata.is_dir() {
        return Err(EngineError::Failed(
            item_error(
                "filesystem_io",
                CoreErrorKind::External,
                "source is not a regular file or directory",
                false,
                "Choose a regular file or directory.",
                json!({ "path": source.to_string_lossy() }),
            ),
            ItemEffect::None,
        ));
    }
    fs::create_dir(destination).map_err(|error| {
        EngineError::Failed(
            io_item_error("create destination directory", destination, &error),
            ItemEffect::None,
        )
    })?;
    let result =
        copy_directory_contents(operation, source, destination, &metadata, deadline_unix_ms);
    if result.is_err()
        && let Err(cleanup) = cleanup_new_destination(destination, operation)
    {
        return Err(cleanup);
    }
    result
}

fn copy_directory_contents(
    operation: &FilesOperation,
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    let mut entries = fs::read_dir(source)
        .map_err(|error| {
            EngineError::Failed(
                io_item_error("read source directory", source, &error),
                ItemEffect::None,
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            EngineError::Failed(
                io_item_error("read source directory entry", source, &error),
                ItemEffect::None,
            )
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        checkpoint(operation, deadline_unix_ms)?;
        let child_source = entry.path();
        let child_destination = destination.join(entry.file_name());
        let child_metadata = fs::symlink_metadata(&child_source).map_err(|error| {
            EngineError::Failed(
                io_item_error("read nested metadata", &child_source, &error),
                ItemEffect::None,
            )
        })?;
        if is_link_like(&child_source, &child_metadata) {
            return Err(EngineError::Failed(
                item_error(
                    "symlink_unsupported",
                    CoreErrorKind::PreconditionFailed,
                    "source tree contains a symbolic link, junction, or reparse point",
                    false,
                    "Remove the link or use a platform tool for the link.",
                    json!({ "path": child_source.to_string_lossy() }),
                ),
                ItemEffect::None,
            ));
        }
        if child_metadata.is_dir() {
            copy_tree(
                operation,
                &child_source,
                &child_destination,
                None,
                deadline_unix_ms,
            )?;
        } else if child_metadata.is_file() {
            copy_file(
                operation,
                &child_source,
                &child_destination,
                &child_metadata,
                deadline_unix_ms,
            )?;
            let _ = operation.complete_work_item();
        } else {
            return Err(EngineError::Failed(
                item_error(
                    "filesystem_io",
                    CoreErrorKind::External,
                    "source tree contains a special file",
                    false,
                    "Choose a tree containing regular files and directories only.",
                    json!({ "path": child_source.to_string_lossy() }),
                ),
                ItemEffect::None,
            ));
        }
    }
    if let Err(error) = fs::set_permissions(destination, metadata.permissions()) {
        return Err(EngineError::Failed(
            io_item_error("preserve directory permissions", destination, &error),
            ItemEffect::Partial,
        ));
    }
    let _ = operation.complete_work_item();
    Ok(())
}

fn copy_file(
    operation: &FilesOperation,
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    let mut input = File::open(source).map_err(|error| {
        EngineError::Failed(
            io_item_error("open source file", source, &error),
            ItemEffect::None,
        )
    })?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)
        .map_err(|error| {
            EngineError::Failed(
                io_item_error("create destination file", destination, &error),
                ItemEffect::None,
            )
        })?;
    let result = (|| {
        let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
        loop {
            checkpoint(operation, deadline_unix_ms)?;
            let read = input.read(&mut buffer).map_err(|error| {
                EngineError::Failed(
                    io_item_error("read source file", source, &error),
                    ItemEffect::Partial,
                )
            })?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read]).map_err(|error| {
                EngineError::Failed(
                    io_item_error("write destination file", destination, &error),
                    ItemEffect::Partial,
                )
            })?;
            let _ = operation.advance_bytes(read as u64);
        }
        output.flush().map_err(|error| {
            EngineError::Failed(
                io_item_error("flush destination file", destination, &error),
                ItemEffect::Partial,
            )
        })?;
        let _ = fs::set_permissions(destination, metadata.permissions());
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

fn move_tree(
    operation: &FilesOperation,
    source: &Path,
    destination: &Path,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    checkpoint(operation, deadline_unix_ms)?;
    match fs::rename(source, destination) {
        Ok(()) => {
            let _ = operation.complete_work_item();
            Ok(())
        }
        Err(error) if is_cross_device(&error) => {
            let scan = scan_source(source, operation, deadline_unix_ms)?;
            copy_tree(operation, source, destination, Some(scan), deadline_unix_ms)?;
            verify_transfer(source, destination).map_err(|error| {
                let _ = cleanup_new_destination(destination, operation);
                EngineError::Failed(error, ItemEffect::Partial)
            })?;
            let _ = operation.set_phase(OperationPhase::DeletingSource);
            match remove_path_with_progress(operation, source, deadline_unix_ms) {
                Ok(()) => {
                    let _ = scan;
                    Ok(())
                }
                Err(EngineError::Failed(error, effect)) => Err(EngineError::Failed(
                    item_error(
                        "source_remove_failed",
                        CoreErrorKind::External,
                        format!(
                            "source removal failed after target was completed: {}",
                            error.message
                        ),
                        true,
                        "Verify the completed target first, then handle or retry the source separately.",
                        json!({
                            "source": source.to_string_lossy(),
                            "destination": destination.to_string_lossy(),
                            "target_complete": true,
                            "cause": error,
                        }),
                    ),
                    if effect == ItemEffect::None {
                        ItemEffect::Partial
                    } else {
                        effect
                    },
                )),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(EngineError::Failed(
            io_item_error("move source", source, &error),
            ItemEffect::None,
        )),
    }
}

fn verify_transfer(source: &Path, destination: &Path) -> Result<(), FilesItemError> {
    let source_meta = fs::symlink_metadata(source)
        .map_err(|error| io_item_error("verify source metadata", source, &error))?;
    let target_meta = fs::symlink_metadata(destination)
        .map_err(|error| io_item_error("verify completed target", destination, &error))?;
    if source_meta.is_file() && (!target_meta.is_file() || source_meta.len() != target_meta.len()) {
        return Err(item_error(
            "verification_failed",
            CoreErrorKind::External,
            "completed target does not match the source file size",
            true,
            "Remove the untrusted target and copy again; do not delete the source.",
            json!({
                "source": source.to_string_lossy(),
                "destination": destination.to_string_lossy(),
            }),
        ));
    }
    if source_meta.is_dir() && !target_meta.is_dir() {
        return Err(item_error(
            "verification_failed",
            CoreErrorKind::External,
            "completed target is not a directory",
            true,
            "Remove the untrusted target and copy again; do not delete the source.",
            json!({
                "source": source.to_string_lossy(),
                "destination": destination.to_string_lossy(),
            }),
        ));
    }
    Ok(())
}

fn permanent_delete(
    operation: &FilesOperation,
    path: &Path,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    checkpoint(operation, deadline_unix_ms)?;
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        EngineError::Failed(
            io_item_error("read delete metadata", path, &error),
            ItemEffect::None,
        )
    })?;
    if is_link_like(path, &metadata) || !metadata.is_dir() {
        let result = if metadata.is_dir() {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        };
        result.map_err(|error| {
            EngineError::Failed(io_item_error("delete link", path, &error), ItemEffect::None)
        })?;
        let _ = operation.complete_work_item();
        return Ok(());
    }
    let mut partial = false;
    let mut entries = fs::read_dir(path)
        .map_err(|error| {
            EngineError::Failed(
                io_item_error("read delete directory", path, &error),
                ItemEffect::None,
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            EngineError::Failed(
                io_item_error("read delete entry", path, &error),
                ItemEffect::None,
            )
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        match permanent_delete(operation, &entry.path(), deadline_unix_ms) {
            Ok(()) => {
                partial = true;
            }
            Err(EngineError::Cancelled(effect)) => {
                return Err(EngineError::Cancelled(
                    if partial || effect == ItemEffect::Partial {
                        ItemEffect::Partial
                    } else {
                        ItemEffect::None
                    },
                ));
            }
            Err(EngineError::Timeout(effect)) => {
                return Err(EngineError::Timeout(
                    if partial || effect == ItemEffect::Partial {
                        ItemEffect::Partial
                    } else {
                        ItemEffect::None
                    },
                ));
            }
            Err(EngineError::Failed(error, effect)) => {
                return Err(EngineError::Failed(
                    error,
                    if partial || effect == ItemEffect::Partial {
                        ItemEffect::Partial
                    } else {
                        effect
                    },
                ));
            }
        }
    }
    fs::remove_dir(path).map_err(|error| {
        EngineError::Failed(
            io_item_error("delete directory", path, &error),
            if partial {
                ItemEffect::Partial
            } else {
                ItemEffect::None
            },
        )
    })?;
    let _ = operation.complete_work_item();
    Ok(())
}

fn remove_path_with_progress(
    operation: &FilesOperation,
    path: &Path,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    permanent_delete(operation, path, deadline_unix_ms)
}

fn remove_path_permanent(path: &Path, _operation: &FilesOperation) -> Result<(), io::Error> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        fs::remove_file(path)
    } else {
        fs::remove_dir_all(path)
    }
}

fn cleanup_new_destination(path: &Path, operation: &FilesOperation) -> Result<(), EngineError> {
    if !path_exists(path) {
        return Ok(());
    }
    remove_path_permanent(path, operation).map_err(|error| {
        EngineError::Failed(
            item_error(
                "cleanup_failed",
                CoreErrorKind::External,
                format!("failed to clean partial destination: {error}"),
                true,
                "Inspect and remove the Kite-created partial destination manually.",
                json!({ "path": path.to_string_lossy() }),
            ),
            ItemEffect::Partial,
        )
    })
}

fn rename_one(
    operation: &FilesOperation,
    source: &Path,
    plan: &TargetPlan,
) -> Result<(), EngineError> {
    let backup = if plan.replace {
        Some(backup_target(
            operation,
            source,
            &plan.destination,
            plan.fingerprint.as_ref(),
        )?)
    } else {
        None
    };
    let case_only = paths_equal(source, &plan.destination);
    let result = if case_only {
        case_only_rename(source, &plan.destination)
    } else {
        fs::rename(source, &plan.destination).map_err(|error| {
            EngineError::Failed(
                io_item_error("rename source", source, &error),
                ItemEffect::None,
            )
        })
    };
    finish_replace(operation, source, plan, backup, result)
}

fn case_only_rename(source: &Path, destination: &Path) -> Result<(), EngineError> {
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let temporary = parent.join(format!(
        ".kite-files-case-{}-{}",
        std::process::id(),
        NEXT_BACKUP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    fs::rename(source, &temporary).map_err(|error| {
        EngineError::Failed(
            io_item_error("prepare case-only rename", source, &error),
            ItemEffect::None,
        )
    })?;
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::rename(&temporary, source);
        return Err(EngineError::Failed(
            io_item_error("complete case-only rename", destination, &error),
            ItemEffect::None,
        ));
    }
    Ok(())
}

fn scan_source(
    source: &Path,
    operation: &FilesOperation,
    deadline_unix_ms: Option<u64>,
) -> Result<ScanSummary, EngineError> {
    checkpoint(operation, deadline_unix_ms)?;
    let metadata = fs::symlink_metadata(source).map_err(|error| {
        EngineError::Failed(
            io_item_error("scan source", source, &error),
            ItemEffect::None,
        )
    })?;
    if is_link_like(source, &metadata) {
        return Err(EngineError::Failed(
            item_error(
                "symlink_unsupported",
                CoreErrorKind::PreconditionFailed,
                "symbolic links, junctions, and reparse points are not traversed",
                false,
                "Remove the link or use a platform tool for the link.",
                json!({ "path": source.to_string_lossy() }),
            ),
            ItemEffect::None,
        ));
    }
    if metadata.is_file() {
        return Ok(ScanSummary {
            items: 1,
            bytes: metadata.len(),
        });
    }
    if !metadata.is_dir() {
        return Ok(ScanSummary { items: 1, bytes: 0 });
    }
    let mut summary = ScanSummary::default();
    for entry in WalkDir::new(source).follow_links(false).sort_by_file_name() {
        checkpoint(operation, deadline_unix_ms)?;
        let entry = entry.map_err(|error| {
            EngineError::Failed(
                item_error(
                    "filesystem_io",
                    CoreErrorKind::External,
                    format!("failed to scan source tree: {error}"),
                    true,
                    "Check filesystem access and retry with a new operation.",
                    json!({ "source": source.to_string_lossy() }),
                ),
                ItemEffect::None,
            )
        })?;
        let entry_metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
            EngineError::Failed(
                io_item_error("read source tree metadata", entry.path(), &error),
                ItemEffect::None,
            )
        })?;
        if is_link_like(entry.path(), &entry_metadata) {
            return Err(EngineError::Failed(
                item_error(
                    "symlink_unsupported",
                    CoreErrorKind::PreconditionFailed,
                    "source tree contains a symbolic link, junction, or reparse point",
                    false,
                    "Remove the link or use a platform tool for the link.",
                    json!({ "path": entry.path().to_string_lossy() }),
                ),
                ItemEffect::None,
            ));
        }
        summary.items = summary.items.saturating_add(1);
        if entry_metadata.is_file() {
            summary.bytes = summary.bytes.saturating_add(entry_metadata.len());
        }
    }
    Ok(summary)
}

fn scan_delete_source(
    source: &Path,
    operation: &FilesOperation,
    deadline_unix_ms: Option<u64>,
) -> Result<ScanSummary, EngineError> {
    checkpoint(operation, deadline_unix_ms)?;
    let metadata = fs::symlink_metadata(source).map_err(|error| {
        EngineError::Failed(
            io_item_error("scan delete source", source, &error),
            ItemEffect::None,
        )
    })?;
    if is_link_like(source, &metadata) {
        return Ok(ScanSummary { items: 1, bytes: 0 });
    }
    if metadata.is_file() {
        return Ok(ScanSummary {
            items: 1,
            bytes: metadata.len(),
        });
    }
    if !metadata.is_dir() {
        return Ok(ScanSummary { items: 1, bytes: 0 });
    }
    let mut summary = ScanSummary::default();
    for entry in WalkDir::new(source).follow_links(false).sort_by_file_name() {
        checkpoint(operation, deadline_unix_ms)?;
        let entry = entry.map_err(|error| {
            EngineError::Failed(
                item_error(
                    "filesystem_io",
                    CoreErrorKind::External,
                    format!("failed to scan delete tree: {error}"),
                    true,
                    "Check filesystem access and retry with a new operation.",
                    json!({ "source": source.to_string_lossy() }),
                ),
                ItemEffect::None,
            )
        })?;
        let entry_metadata = fs::symlink_metadata(entry.path()).map_err(|error| {
            EngineError::Failed(
                io_item_error("read delete tree metadata", entry.path(), &error),
                ItemEffect::None,
            )
        })?;
        summary.items = summary.items.saturating_add(1);
        if entry_metadata.is_file() {
            summary.bytes = summary.bytes.saturating_add(entry_metadata.len());
        }
    }
    Ok(summary)
}

fn checkpoint(
    operation: &FilesOperation,
    deadline_unix_ms: Option<u64>,
) -> Result<(), EngineError> {
    if operation.cancel.load(Ordering::SeqCst) {
        return Err(EngineError::Cancelled(ItemEffect::None));
    }
    if deadline_unix_ms.is_some_and(|deadline| unix_ms() >= deadline) {
        return Err(EngineError::Timeout(ItemEffect::None));
    }
    Ok(())
}

fn mark_interrupted(
    operation: &FilesOperation,
    indices: &[usize],
    error: EngineError,
    timed_out: &mut bool,
) {
    match error {
        EngineError::Cancelled(effect) => {
            let _ = operation.set_pending_items_cancelled(indices, cancelled_item_error(effect));
        }
        EngineError::Timeout(effect) => {
            *timed_out = true;
            let _ = operation.set_interrupted_failed(indices, timeout_item_error(effect));
        }
        EngineError::Failed(error, _) => {
            let _ = operation.set_interrupted_failed(indices, error);
        }
    }
}

impl FilesOperation {
    fn set_interrupted_failed(
        &self,
        indices: &[usize],
        error: FilesItemError,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        for index in indices {
            if let Some(item) = inner.items.get_mut(*index)
                && item.status == ItemStatus::Pending
            {
                *item = FilesItem::failed(
                    Path::new(&item.source),
                    item.destination.as_deref().map(Path::new),
                    ItemEffect::None,
                    error.clone(),
                );
            }
        }
        self.touch(&mut inner);
        Ok(())
    }
}

fn validate_replace_target(source: &Path, target: &Path) -> Result<(), FilesItemError> {
    let source_meta = fs::symlink_metadata(source)
        .map_err(|error| io_item_error("read replace source", source, &error))?;
    let target_meta = fs::symlink_metadata(target)
        .map_err(|error| io_item_error("read replace target", target, &error))?;
    if source_meta.is_file() != target_meta.is_file()
        || source_meta.is_dir() != target_meta.is_dir()
    {
        return Err(item_error(
            "target_kind_mismatch",
            CoreErrorKind::PreconditionFailed,
            "replace requires matching source and target kinds",
            false,
            "Use a compatible target or choose unique.",
            json!({
                "source": source.to_string_lossy(),
                "target": target.to_string_lossy(),
            }),
        ));
    }
    if target_meta.is_dir() {
        let mut entries = fs::read_dir(target)
            .map_err(|error| io_item_error("inspect replace directory", target, &error))?;
        if entries.next().is_some() {
            return Err(item_error(
                "target_not_empty",
                CoreErrorKind::PreconditionFailed,
                "replace cannot merge or remove a non-empty directory",
                false,
                "Choose a new name; directory merge is unsupported.",
                json!({ "target": target.to_string_lossy() }),
            ));
        }
    }
    Ok(())
}

fn target_fingerprint(path: &Path) -> Result<TargetFingerprint, FilesItemError> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io_item_error("fingerprint target", path, &error))?;
    if is_link_like(path, &metadata) {
        return Err(item_error(
            "unsafe_replace",
            CoreErrorKind::PreconditionFailed,
            "replacing a symbolic link or reparse point is not supported",
            false,
            "Choose unique or remove the link explicitly.",
            json!({ "target": path.to_string_lossy() }),
        ));
    }
    Ok(TargetFingerprint {
        kind: if metadata.is_dir() {
            "directory"
        } else if metadata.is_file() {
            "file"
        } else {
            "other"
        },
        size: metadata.len(),
        modified_unix_ms: metadata.modified().ok().and_then(system_time_ms),
    })
}

fn ensure_source_exists(path: &Path) -> Result<(), CoreError> {
    if fs::symlink_metadata(path).is_err() {
        return Err(files_error(
            "source_not_found",
            CoreErrorKind::NotFound,
            format!("source does not exist: {}", path.display()),
            false,
            "Refresh the source list or remove unavailable items.",
            json!({ "path": path.to_string_lossy() }),
        ));
    }
    Ok(())
}

fn ensure_not_root(path: &Path) -> Result<(), CoreError> {
    if path.parent().is_none() {
        return Err(files_error(
            "path_is_root",
            CoreErrorKind::InvalidInput,
            "filesystem roots cannot be selected as operation sources",
            false,
            "Select a specific file or directory below the root.",
            json!({ "path": path.to_string_lossy() }),
        ));
    }
    Ok(())
}

fn destination_inside_source(source: &Path, destination: &Path) -> bool {
    let source = canonical_key(source);
    let destination = canonical_key(destination);
    let source = source.to_string_lossy();
    let destination = destination.to_string_lossy();
    if cfg!(any(windows, target_os = "macos")) {
        let source = source.to_lowercase();
        let destination = destination.to_lowercase();
        destination == source
            || destination.strip_prefix(&source).is_some_and(|suffix| {
                suffix.starts_with(std::path::MAIN_SEPARATOR)
                    || suffix.starts_with('/')
                    || suffix.starts_with('\\')
            })
    } else {
        destination == source
            || destination
                .strip_prefix(&*source)
                .is_some_and(|suffix| suffix.starts_with(std::path::MAIN_SEPARATOR))
    }
}

fn resolve_working_directory(arguments: &Map<String, Value>) -> Result<Option<PathBuf>, CoreError> {
    let Some(raw) = optional_string(arguments, "working_directory")?
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(files_error(
            "invalid_working_directory",
            CoreErrorKind::InvalidInput,
            "working_directory must be an absolute directory",
            false,
            "Provide an existing absolute directory.",
            json!({ "working_directory": raw }),
        ));
    }
    let path = dunce::canonicalize(&path).map_err(|error| {
        files_error(
            "invalid_working_directory",
            CoreErrorKind::InvalidInput,
            format!("working_directory is unavailable: {error}"),
            false,
            "Provide an existing accessible absolute directory.",
            json!({ "working_directory": raw }),
        )
    })?;
    if !path.is_dir() {
        return Err(files_error(
            "invalid_working_directory",
            CoreErrorKind::InvalidInput,
            "working_directory must be a directory",
            false,
            "Provide an existing directory.",
            json!({ "working_directory": raw }),
        ));
    }
    Ok(Some(path))
}

fn resolve_input_path(raw: &str, working_directory: Option<&Path>) -> Result<PathBuf, CoreError> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(CoreError::invalid_args(
            "paths must be non-empty and contain no NUL bytes",
        ));
    }
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let Some(working_directory) = working_directory else {
            return Err(CoreError::invalid_args(
                "relative paths require working_directory in Core API calls",
            ));
        };
        working_directory.join(path)
    };
    lexical_normalize(&absolute)
}

fn lexical_normalize(path: &Path) -> Result<PathBuf, CoreError> {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => output.push(prefix.as_os_str()),
            Component::RootDir => output.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    return Err(CoreError::invalid_args("path escapes the filesystem root"));
                }
            }
            Component::Normal(value) => output.push(value),
        }
    }
    Ok(output)
}

fn canonical_key(path: &Path) -> PathBuf {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => path
            .parent()
            .and_then(|parent| dunce::canonicalize(parent).ok())
            .and_then(|parent| path.file_name().map(|name| parent.join(name)))
            .unwrap_or_else(|| path.to_path_buf()),
        _ => dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

fn path_key(path: &Path) -> String {
    let key = canonical_key(path).to_string_lossy().replace('/', "\\");
    if cfg!(any(windows, target_os = "macos")) {
        key.to_lowercase()
    } else {
        key
    }
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    crate::platform::paths_equal(left, right) || path_key(left) == path_key(right)
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn unique_name(
    directory: &Path,
    name: &std::ffi::OsStr,
    planned: &HashSet<String>,
) -> Result<PathBuf, FilesItemError> {
    let original = directory.join(name);
    if !path_exists(&original) && !planned.contains(&path_key(&original)) {
        return Ok(original);
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string());
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().into_owned());
    for index in 1..UNIQUE_NAME_LIMIT {
        let suffix = if index == 1 {
            " - 副本".to_string()
        } else {
            format!(" - 副本 ({index})")
        };
        let filename = match &extension {
            Some(extension) => format!("{stem}{suffix}.{extension}"),
            None => format!("{stem}{suffix}"),
        };
        let candidate = directory.join(filename);
        if !path_exists(&candidate) && !planned.contains(&path_key(&candidate)) {
            return Ok(candidate);
        }
    }
    Err(item_error(
        "unique_name_exhausted",
        CoreErrorKind::Conflict,
        "could not allocate a unique destination name",
        false,
        "Clean conflicting names or choose a different destination.",
        json!({ "directory": directory.to_string_lossy() }),
    ))
}

fn validate_new_name(name: &str) -> Result<(), CoreError> {
    if name != name.trim()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(invalid_file_name());
    }
    crate::fs::validate_name(name).map_err(|_| invalid_file_name())
}

fn invalid_file_name() -> CoreError {
    files_error(
        "invalid_file_name",
        CoreErrorKind::InvalidInput,
        "new_name must be one valid platform file name",
        false,
        "Use a single file name without path separators.",
        Value::Null,
    )
}

fn confirmation_required() -> CoreError {
    files_error(
        "confirmation_required",
        CoreErrorKind::Forbidden,
        "this files request requires explicit confirmation",
        false,
        "Repeat the call with confirmed=true after showing the destructive effect.",
        Value::Null,
    )
}

fn validate_allowed_keys(
    arguments: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), CoreError> {
    for key in arguments.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(CoreError::invalid_args(format!(
                "unknown argument {key}; expected one of {}",
                allowed.join(", ")
            )));
        }
    }
    Ok(())
}

fn required_string<'a>(arguments: &'a Map<String, Value>, key: &str) -> Result<&'a str, CoreError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| CoreError::invalid_args(format!("{key} must be a non-empty string")))
}

fn optional_string<'a>(
    arguments: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.trim())),
        Some(_) => Err(CoreError::invalid_args(format!("{key} must be a string"))),
    }
}

fn optional_bool(arguments: &Map<String, Value>, key: &str) -> Result<Option<bool>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(CoreError::invalid_args(format!("{key} must be a boolean"))),
    }
}

fn optional_u64(arguments: &Map<String, Value>, key: &str) -> Result<Option<u64>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            CoreError::invalid_args(format!("{key} must be a non-negative integer"))
        }),
    }
}

fn string_array(arguments: &Map<String, Value>, key: &str) -> Result<Vec<String>, CoreError> {
    let Some(value) = arguments.get(key) else {
        return Err(CoreError::invalid_args(format!("{key} is required")));
    };
    let array = value
        .as_array()
        .ok_or_else(|| CoreError::invalid_args(format!("{key} must be an array of strings")))?;
    if array.is_empty() {
        return Err(CoreError::invalid_args(format!("{key} must not be empty")));
    }
    array
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    CoreError::invalid_args(format!("{key} must contain non-empty strings"))
                })
        })
        .collect()
}

fn lock_registry(
    state: &Mutex<RegistryState>,
) -> Result<std::sync::MutexGuard<'_, RegistryState>, CoreError> {
    state.lock().map_err(|_| {
        files_error(
            "files_internal_error",
            CoreErrorKind::Internal,
            "files registry lock is poisoned",
            false,
            "Restart the Core process and retry.",
            Value::Null,
        )
    })
}

fn prune_locked(state: &mut RegistryState, now: u64) {
    let retention_ms = OPERATION_RETENTION.as_millis() as u64;
    state.operations.retain(|_, operation| {
        let Ok(inner) = operation.inner.lock() else {
            return false;
        };
        inner
            .finished_at_unix_ms
            .is_none_or(|finished| now.saturating_sub(finished) <= retention_ms)
    });
    let operation_ids = state.operations.keys().cloned().collect::<HashSet<_>>();
    state
        .starts
        .retain(|_, entry| operation_ids.contains(&entry.operation_id));
}

fn fingerprint(arguments: &Map<String, Value>) -> Result<String, CoreError> {
    serde_json::to_string(&canonical_json(Value::Object(arguments.clone())))
        .map_err(|error| CoreError::new("serialization", error.to_string()))
}

fn canonical_json(value: Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.into_iter().map(canonical_json).collect()),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, canonical_json(value)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        value => value,
    }
}

fn new_operation_id() -> String {
    format!(
        "op_{:x}_{:x}_{:x}",
        std::process::id(),
        unix_ms(),
        NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn summarize(kind: FilesKind, items: &[FilesItem], conflicts: u64) -> OperationSummary {
    let mut summary = OperationSummary {
        conflicts,
        ..OperationSummary::default()
    };
    for item in items {
        match item.status {
            ItemStatus::Completed => {
                summary.completed = summary.completed.saturating_add(1);
                match kind {
                    FilesKind::Copy => summary.copied += 1,
                    FilesKind::Move => summary.moved += 1,
                    FilesKind::Delete => summary.deleted += 1,
                    FilesKind::Rename => summary.renamed += 1,
                }
            }
            ItemStatus::Skipped => summary.skipped = summary.skipped.saturating_add(1),
            ItemStatus::Failed => summary.failed = summary.failed.saturating_add(1),
            ItemStatus::Cancelled => summary.cancelled = summary.cancelled.saturating_add(1),
            ItemStatus::Pending | ItemStatus::Running => {}
        }
    }
    summary
}

fn recovery(items: &[FilesItem]) -> OperationRecovery {
    let mut recovery = OperationRecovery::default();
    for item in items {
        match item.status {
            ItemStatus::Completed | ItemStatus::Skipped => {
                recovery.completed_sources.push(item.source.clone());
            }
            ItemStatus::Failed | ItemStatus::Cancelled => {
                let retryable = item.error.as_ref().is_some_and(|error| error.retryable);
                if retryable || item.status == ItemStatus::Cancelled {
                    recovery.retryable_sources.push(item.source.clone());
                }
            }
            ItemStatus::Pending | ItemStatus::Running => {}
        }
    }
    recovery
}

fn item_error(
    code: &str,
    kind: CoreErrorKind,
    message: impl Into<String>,
    retryable: bool,
    recovery: &'static str,
    details: Value,
) -> FilesItemError {
    FilesItemError {
        code: code.to_string(),
        kind,
        message: message.into(),
        retryable,
        recovery,
        details: if details.is_null() {
            None
        } else {
            Some(Box::new(details))
        },
    }
}

fn cancelled_item_error(effect: ItemEffect) -> FilesItemError {
    let recovery = if effect == ItemEffect::Partial {
        "Inspect partial effects before starting a new operation."
    } else {
        "Start a new operation when ready."
    };
    item_error(
        "cancelled",
        CoreErrorKind::Cancelled,
        "operation was cancelled at a cooperative checkpoint",
        true,
        recovery,
        json!({ "effect": effect }),
    )
}

fn timeout_item_error(effect: ItemEffect) -> FilesItemError {
    item_error(
        "timeout",
        CoreErrorKind::Timeout,
        "operation exceeded the execution deadline",
        true,
        "Increase the deadline or reduce the batch size, then start a new operation.",
        json!({ "effect": effect }),
    )
}

fn io_item_error(action: &str, path: &Path, error: &io::Error) -> FilesItemError {
    let (code, kind, retryable, recovery) = classify_io_error(error);
    item_error(
        code,
        kind,
        format!("{action} failed for {}: {error}", path.display()),
        retryable,
        recovery,
        json!({
            "path": path.to_string_lossy(),
            "os_error": error.raw_os_error(),
        }),
    )
}

fn classify_io_error(error: &io::Error) -> (&'static str, CoreErrorKind, bool, &'static str) {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return (
            "permission_denied",
            CoreErrorKind::Forbidden,
            false,
            "Fix ACL or filesystem permissions, then start a new operation.",
        );
    }
    if error.kind() == io::ErrorKind::NotFound {
        return (
            "source_not_found",
            CoreErrorKind::NotFound,
            false,
            "Refresh the source list and retry with paths that still exist.",
        );
    }
    if error.kind() == io::ErrorKind::AlreadyExists {
        return (
            "target_exists",
            CoreErrorKind::Conflict,
            true,
            "Choose unique, replace with confirmation, or cancel.",
        );
    }
    if is_busy(error) {
        return (
            "source_busy",
            CoreErrorKind::Conflict,
            true,
            "Close programs using the item, then retry with a new operation.",
        );
    }
    if is_disk_full(error) {
        return (
            "disk_full",
            CoreErrorKind::External,
            true,
            "Free disk space, then retry failed sources with a new operation.",
        );
    }
    if is_quota_exceeded(error) {
        return (
            "quota_exceeded",
            CoreErrorKind::External,
            true,
            "Adjust the quota, then retry failed sources with a new operation.",
        );
    }
    (
        "filesystem_io",
        CoreErrorKind::External,
        true,
        "Check the volume, device connection, and system logs before retrying.",
    )
}

fn is_busy(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(32 | 33))
    }
    #[cfg(not(windows))]
    {
        matches!(error.raw_os_error(), Some(code) if code == 16 || code == 35 || code == 11)
    }
}

fn is_disk_full(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(39 | 112))
    }
    #[cfg(not(windows))]
    {
        matches!(error.raw_os_error(), Some(28))
    }
}

fn is_quota_exceeded(error: &io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(1816))
    }
    #[cfg(not(windows))]
    {
        matches!(error.raw_os_error(), Some(122))
    }
}

fn is_cross_device(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::CrossesDevices || {
        #[cfg(windows)]
        {
            false
        }
        #[cfg(not(windows))]
        {
            error.raw_os_error() == Some(18)
        }
    }
}

fn is_link_like(path: &Path, metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        let _ = path;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

fn files_error(
    code: &str,
    kind: CoreErrorKind,
    message: impl Into<String>,
    retryable: bool,
    recovery: &'static str,
    details: Value,
) -> CoreError {
    let error = CoreError::new(code, message)
        .with_kind(kind)
        .retryable(retryable)
        .with_recovery(recovery);
    if details.is_null() {
        error
    } else {
        error.with_details(details)
    }
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "files worker panicked".to_string()
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn system_time_ms(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "kite-files-capability-{name}-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir_all(&root).expect("create test root");
        root
    }

    #[test]
    fn copy_completes_scan_work_in_one_progress_batch() {
        let root = test_root("copy-work");
        let source = root.join("source");
        let destination = root.join("destination");
        fs::create_dir_all(source.join("nested")).expect("create source tree");
        fs::write(source.join("root.txt"), b"root").expect("write root file");
        fs::write(source.join("nested/child.txt"), b"child").expect("write child file");

        let operation = FilesOperation::new(
            "test-operation".to_string(),
            FilesKind::Copy,
            std::slice::from_ref(&source),
        );
        operation.start().expect("start operation");
        let scan = match scan_source(&source, &operation, None) {
            Ok(scan) => scan,
            Err(_) => panic!("scan source failed"),
        };
        operation
            .set_totals(scan.items, Some(scan.bytes))
            .expect("set totals");

        if copy_tree(&operation, &source, &destination, Some(scan), None).is_err() {
            panic!("copy source tree failed");
        }

        let inner = operation.lock().expect("operation state");
        assert_eq!(inner.progress.completed_items, scan.items);
        assert_eq!(inner.progress.completed_bytes, scan.bytes);
        assert_eq!(
            fs::read(destination.join("nested/child.txt")).expect("read copied child"),
            b"child"
        );
        drop(inner);
        fs::remove_dir_all(root).expect("clean test root");
    }
}
