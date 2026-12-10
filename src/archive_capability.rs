//! UI-independent archive capability with a process-scoped operation registry.
//!
//! The Core API owns permission checks, schemas, and idempotency routing. This
//! module owns ZIP/TAR.GZ validation, staging, progress, cancellation, and the
//! operation snapshots exposed by `archive_*`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, TimeZone, Timelike, Utc};
use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization;
use walkdir::WalkDir;
use zip::read::{ZipArchive, ZipFile};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::archive::{
    ArchiveFormat, StoredZipWriteError, write_single_file_stored_zip, zip_compression_for_file,
};
use crate::core_api::{CoreError, CoreErrorKind};

const MAX_WAIT_MS: u64 = 30_000;
const MAX_OPERATION_TIMEOUT_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
const DEFAULT_LIST_TIMEOUT_MS: u64 = 5 * 60 * 1_000;
const DEFAULT_ARCHIVE_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1_000;
const DEFAULT_MAX_ENTRIES: u64 = 100_000;
const DEFAULT_MAX_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024 * 1024;
const DEFAULT_MAX_PATH_BYTES: u64 = 16_384;
const DEFAULT_MAX_COMPRESSION_RATIO: u64 = 1_000;
const PROGRESS_EVENT_INTERVAL: Duration = Duration::from_millis(100);
const COPY_BUFFER_BYTES: usize = 256 * 1024;
static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationState {
    Queued,
    Running,
    Cancelling,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

impl OperationState {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationPhase {
    Preparing,
    Validating,
    Scanning,
    Working,
    Finalizing,
    Committing,
    Cleanup,
}

#[derive(Clone, Debug, Serialize)]
struct ArchiveProgressSnapshot {
    completed_entries: u64,
    total_entries: Option<u64>,
    processed_bytes: u64,
    total_bytes: Option<u64>,
    bytes_unit: &'static str,
    current_path: Option<String>,
    indeterminate: bool,
}

impl ArchiveProgressSnapshot {
    fn new(bytes_unit: &'static str) -> Self {
        Self {
            completed_entries: 0,
            total_entries: None,
            processed_bytes: 0,
            total_bytes: None,
            bytes_unit,
            current_path: None,
            indeterminate: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
struct ArchivePartial {
    as_of_event_seq: u64,
    completed_entries: u64,
    failed_entries: u64,
    processed_bytes: u64,
    committed_paths: Vec<String>,
    staging_paths: Vec<String>,
    residual_paths: Vec<String>,
    entries: Vec<Value>,
}

#[derive(Clone, Debug, Serialize)]
struct ArchiveRecovery {
    kind: &'static str,
    safe_to_retry: bool,
    resume_supported: bool,
    staging_path: Option<String>,
    last_committed_entry: Option<String>,
    guidance: &'static str,
}

impl ArchiveRecovery {
    fn retry() -> Self {
        Self {
            kind: "retry",
            safe_to_retry: true,
            resume_supported: false,
            staging_path: None,
            last_committed_entry: None,
            guidance: "Unfinished staging data is never a completed archive. Retry with a new idempotency key.",
        }
    }

    fn cleanup(staging_path: Option<String>) -> Self {
        Self {
            kind: "cleanup",
            safe_to_retry: true,
            resume_supported: false,
            staging_path,
            last_committed_entry: None,
            guidance: "Remove residual Kite-owned staging paths before retrying.",
        }
    }

    fn resume_commit(last_committed_entry: Option<String>) -> Self {
        Self {
            kind: "resume_commit",
            safe_to_retry: false,
            resume_supported: false,
            staging_path: None,
            last_committed_entry,
            guidance: "Inspect committed paths, then replace or choose a new destination; byte-level resume is unsupported.",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct ArchiveOperationSnapshot {
    operation_id: String,
    tool: String,
    state: OperationState,
    phase: OperationPhase,
    trace_id: String,
    created_at_unix_ms: u64,
    started_at_unix_ms: Option<u64>,
    updated_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
    cancel_requested: bool,
    progress: ArchiveProgressSnapshot,
    partial: ArchivePartial,
    result: Option<Value>,
    error: Option<CoreError>,
    warnings: Vec<Value>,
    recovery: ArchiveRecovery,
}

#[derive(Clone, Debug, Serialize)]
struct ArchiveEvent {
    seq: u64,
    at_unix_ms: u64,
    #[serde(rename = "type")]
    event_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<OperationPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<ArchiveProgressSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CoreError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    partial: Option<ArchivePartial>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clean: Option<bool>,
}

impl ArchiveEvent {
    fn new(event_type: &'static str) -> Self {
        Self {
            seq: 0,
            at_unix_ms: unix_ms(),
            event_type,
            phase: None,
            progress: None,
            code: None,
            details: None,
            result: None,
            error: None,
            partial: None,
            clean: None,
        }
    }
}

struct OperationInner {
    state: OperationState,
    phase: OperationPhase,
    started_at_unix_ms: Option<u64>,
    updated_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
    cancel_requested: bool,
    progress: ArchiveProgressSnapshot,
    partial: ArchivePartial,
    result: Option<Value>,
    error: Option<CoreError>,
    warnings: Vec<Value>,
    recovery: ArchiveRecovery,
    events: Vec<ArchiveEvent>,
    events_truncated: bool,
    last_progress_event: Option<Instant>,
}

struct ArchiveOperation {
    operation_id: String,
    tool: &'static str,
    trace_id: String,
    created_at_unix_ms: u64,
    cancel: AtomicBool,
    inner: Mutex<OperationInner>,
    changed: Condvar,
}

impl ArchiveOperation {
    fn new(
        operation_id: String,
        tool: &'static str,
        trace_id: String,
        bytes_unit: &'static str,
    ) -> Self {
        Self {
            operation_id,
            tool,
            trace_id,
            created_at_unix_ms: unix_ms(),
            cancel: AtomicBool::new(false),
            inner: Mutex::new(OperationInner {
                state: OperationState::Queued,
                phase: OperationPhase::Preparing,
                started_at_unix_ms: None,
                updated_at_unix_ms: unix_ms(),
                finished_at_unix_ms: None,
                cancel_requested: false,
                progress: ArchiveProgressSnapshot::new(bytes_unit),
                partial: ArchivePartial::default(),
                result: None,
                error: None,
                warnings: Vec::new(),
                recovery: ArchiveRecovery::retry(),
                events: Vec::new(),
                events_truncated: false,
                last_progress_event: None,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, OperationInner>, CoreError> {
        self.inner.lock().map_err(|_| {
            archive_error(
                "archive_internal_error",
                "archive operation state lock is poisoned",
            )
        })
    }

    fn record_event_locked(&self, inner: &mut OperationInner, mut event: ArchiveEvent) {
        let seq = inner
            .events
            .last()
            .map_or(1, |event| event.seq.saturating_add(1));
        event.seq = seq;
        event.at_unix_ms = unix_ms();
        inner.updated_at_unix_ms = event.at_unix_ms;
        inner.partial.as_of_event_seq = seq;
        inner.events.push(event);
        self.changed.notify_all();
    }

    fn mark_started(&self) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.started_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        if !inner.state.is_terminal() {
            inner.state = OperationState::Running;
        }
        self.record_event_locked(&mut inner, ArchiveEvent::new("started"));
        Ok(())
    }

    fn set_phase(&self, phase: OperationPhase) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok(());
        }
        if inner.phase != phase {
            inner.phase = phase;
            let mut event = ArchiveEvent::new("phase_changed");
            event.phase = Some(phase);
            self.record_event_locked(&mut inner, event);
        }
        Ok(())
    }

    fn update_progress(
        &self,
        progress: ArchiveProgressSnapshot,
        force_event: bool,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok(());
        }
        inner.progress = progress.clone();
        inner.partial.completed_entries = progress.completed_entries;
        inner.partial.processed_bytes = progress.processed_bytes;
        let now = Instant::now();
        if force_event
            || inner
                .last_progress_event
                .is_none_or(|last| now.duration_since(last) >= PROGRESS_EVENT_INTERVAL)
        {
            inner.last_progress_event = Some(now);
            let mut event = ArchiveEvent::new("progress");
            event.phase = Some(inner.phase);
            event.progress = Some(progress);
            self.record_event_locked(&mut inner, event);
        }
        Ok(())
    }

    fn set_staging_paths(&self, paths: Vec<String>) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.partial.staging_paths = paths;
        inner.recovery.staging_path = inner.partial.staging_paths.first().cloned();
        Ok(())
    }

    fn push_committed_path(&self, path: String) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.partial.committed_paths.push(path);
        Ok(())
    }

    fn add_warning(
        &self,
        warning: Value,
        recovery: Option<ArchiveRecovery>,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let code = warning
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("archive_warning")
            .to_string();
        let details = warning.get("details").cloned().unwrap_or(Value::Null);
        inner.warnings.push(warning);
        if let Some(recovery) = recovery {
            inner.recovery = recovery;
        }
        let mut event = ArchiveEvent::new("warning");
        event.code = Some(code);
        event.details = Some(details);
        self.record_event_locked(&mut inner, event);
        Ok(())
    }

    fn complete_success(&self, result: Value, warnings: Vec<Value>) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.phase = OperationPhase::Cleanup;
        inner.state = OperationState::Succeeded;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.result = Some(result.clone());
        inner.error = None;
        inner.warnings.extend(warnings);
        inner.progress.current_path = None;
        inner.progress.indeterminate = false;
        inner.partial.completed_entries = inner.progress.completed_entries;
        inner.partial.processed_bytes = inner.progress.processed_bytes;
        inner.partial.staging_paths.clear();
        if inner.partial.residual_paths.is_empty() {
            inner.recovery = ArchiveRecovery {
                kind: "retry",
                safe_to_retry: true,
                resume_supported: false,
                staging_path: None,
                last_committed_entry: inner.partial.committed_paths.last().cloned(),
                guidance: "Operation completed. Repeating a write requires a new idempotency key.",
            };
        } else {
            inner.recovery =
                ArchiveRecovery::cleanup(inner.partial.residual_paths.first().cloned());
        }
        let mut event = ArchiveEvent::new("completed");
        event.result = Some(result);
        self.record_event_locked(&mut inner, event);
        self.changed.notify_all();
        Ok(())
    }

    fn complete_failure(
        &self,
        mut error: CoreError,
        residual_paths: Vec<String>,
        cleanup_warnings: Vec<Value>,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.phase = OperationPhase::Cleanup;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.partial.residual_paths = residual_paths.clone();
        inner.warnings.extend(cleanup_warnings);
        inner.progress.current_path = None;
        inner.progress.indeterminate = false;
        inner.partial.completed_entries = inner.progress.completed_entries;
        inner.partial.processed_bytes = inner.progress.processed_bytes;

        if !inner.partial.committed_paths.is_empty()
            && error.code != "archive_partial_commit"
            && error.code != "archive_cancelled"
            && error.code != "archive_timeout"
        {
            error = archive_error(
                "archive_partial_commit",
                "archive failed after committing part of the destination",
            )
            .with_details(json!({
                "committed_paths": inner.partial.committed_paths,
                "staging_paths": inner.partial.staging_paths,
                "residual_paths": residual_paths,
                "cause": error,
            }));
        }

        inner.state = match error.code.as_str() {
            "archive_cancelled" => OperationState::Cancelled,
            "archive_timeout" => OperationState::TimedOut,
            _ => OperationState::Failed,
        };
        if !residual_paths.is_empty() {
            inner.recovery = ArchiveRecovery::cleanup(residual_paths.first().cloned());
        } else if !inner.partial.committed_paths.is_empty() {
            inner.recovery =
                ArchiveRecovery::resume_commit(inner.partial.committed_paths.last().cloned());
        } else {
            inner.recovery = ArchiveRecovery::retry();
        }
        inner.error = Some(error.clone());
        let event_type = match inner.state {
            OperationState::Cancelled => "cancelled",
            OperationState::TimedOut => "timed_out",
            _ => "failed",
        };
        let mut event = ArchiveEvent::new(event_type);
        event.error = Some(error);
        event.partial = Some(inner.partial.clone());
        self.record_event_locked(&mut inner, event);
        self.changed.notify_all();
        Ok(())
    }

    fn snapshot_locked(&self, inner: &OperationInner) -> ArchiveOperationSnapshot {
        ArchiveOperationSnapshot {
            operation_id: self.operation_id.clone(),
            tool: self.tool.to_string(),
            state: inner.state,
            phase: inner.phase,
            trace_id: self.trace_id.clone(),
            created_at_unix_ms: self.created_at_unix_ms,
            started_at_unix_ms: inner.started_at_unix_ms,
            updated_at_unix_ms: inner.updated_at_unix_ms,
            finished_at_unix_ms: inner.finished_at_unix_ms,
            cancel_requested: inner.cancel_requested,
            progress: inner.progress.clone(),
            partial: inner.partial.clone(),
            result: inner.result.clone(),
            error: inner.error.clone(),
            warnings: inner.warnings.clone(),
            recovery: inner.recovery.clone(),
        }
    }

    fn envelope(
        &self,
        after_event_seq: u64,
        include_events: bool,
        wait_ms: u64,
        wait_for_new_event: bool,
    ) -> Result<Value, CoreError> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        let mut inner = self.lock()?;
        loop {
            let has_new_event = inner.events.iter().any(|event| event.seq > after_event_seq);
            if inner.state.is_terminal()
                || (wait_for_new_event && has_new_event)
                || Instant::now() >= deadline
            {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .changed
                .wait_timeout(inner, remaining.min(Duration::from_millis(25)))
                .map_err(|_| {
                    archive_error(
                        "archive_internal_error",
                        "archive operation wait lock is poisoned",
                    )
                })?;
            inner = next;
        }
        let events = if include_events {
            inner
                .events
                .iter()
                .filter(|event| event.seq > after_event_seq)
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let next_event_seq = inner
            .events
            .last()
            .map_or(1, |event| event.seq.saturating_add(1));
        Ok(json!({
            "operation": self.snapshot_locked(&inner),
            "events": events,
            "next_event_seq": next_event_seq,
            "events_truncated": inner.events_truncated,
        }))
    }

    fn request_cancel(&self) -> Result<(bool, bool), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok((false, true));
        }
        if inner.cancel_requested {
            return Ok((false, false));
        }
        self.cancel.store(true, Ordering::SeqCst);
        inner.cancel_requested = true;
        inner.state = OperationState::Cancelling;
        self.record_event_locked(&mut inner, ArchiveEvent::new("cancellation_requested"));
        Ok((true, false))
    }

    fn wait_until_terminal(&self, wait_ms: u64) -> Result<(), CoreError> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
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
                    archive_error(
                        "archive_internal_error",
                        "archive operation wait lock is poisoned",
                    )
                })?;
            inner = next;
        }
        Ok(())
    }
}

#[derive(Clone)]
struct IdempotentStart {
    fingerprint: String,
    operation_id: String,
}

#[derive(Default)]
struct RegistryState {
    operations: HashMap<String, Arc<ArchiveOperation>>,
    starts: HashMap<String, IdempotentStart>,
}

#[derive(Default)]
pub struct ArchiveOperationRegistry {
    state: Mutex<RegistryState>,
}

impl ArchiveOperationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invoke(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        trace_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(Value, bool, bool), CoreError> {
        match tool {
            "archive_list" => self.start("archive_list", arguments, trace_id, idempotency_key),
            "archive_create" => self.start("archive_create", arguments, trace_id, idempotency_key),
            "archive_extract" => {
                self.start("archive_extract", arguments, trace_id, idempotency_key)
            }
            "archive_status" => Ok((self.status(arguments)?, false, false)),
            "archive_cancel" => self
                .cancel(arguments)
                .map(|(data, changed)| (data, changed, false)),
            _ => Err(CoreError::not_found(
                "archive_operation_not_found",
                format!("unknown archive capability: {tool}"),
            )),
        }
    }

    fn start(
        &self,
        tool: &'static str,
        arguments: &Map<String, Value>,
        trace_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(Value, bool, bool), CoreError> {
        let request = StartRequest::parse(tool, arguments)?;
        let wait_ms = request.wait_ms();
        let fingerprint = request.fingerprint()?;
        if let Some(key) = idempotency_key {
            let state = self.state.lock().map_err(|_| {
                archive_error(
                    "archive_internal_error",
                    "archive registry lock is poisoned",
                )
            })?;
            if let Some(entry) = state.starts.get(key) {
                if entry.fingerprint != fingerprint {
                    return Err(archive_error(
                        "idempotency_conflict",
                        format!(
                            "idempotency key {key} is already bound to a different archive request"
                        ),
                    ));
                }
                let operation = state
                    .operations
                    .get(&entry.operation_id)
                    .cloned()
                    .ok_or_else(|| {
                        archive_error(
                            "archive_operation_not_found",
                            "idempotent archive operation record is missing",
                        )
                    })?;
                drop(state);
                let envelope = operation.envelope(0, true, wait_ms, false)?;
                return Ok((envelope, false, true));
            }
        }

        let operation_id = new_operation_id();
        let operation = Arc::new(ArchiveOperation::new(
            operation_id.clone(),
            tool,
            trace_id.to_string(),
            request.bytes_unit(),
        ));
        {
            let mut state = self.state.lock().map_err(|_| {
                archive_error(
                    "archive_internal_error",
                    "archive registry lock is poisoned",
                )
            })?;
            state
                .operations
                .insert(operation_id.clone(), operation.clone());
            if let Some(key) = idempotency_key {
                state.starts.insert(
                    key.to_string(),
                    IdempotentStart {
                        fingerprint,
                        operation_id: operation_id.clone(),
                    },
                );
            }
        }

        let worker_operation = operation.clone();
        thread::Builder::new()
            .name(format!("kite-{tool}-{operation_id}"))
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    run_operation(&worker_operation, request)
                }));
                if let Err(panic) = outcome {
                    let message = panic_message(panic);
                    let (residual, warnings) = cleanup_staging(&worker_operation);
                    let _ = worker_operation.complete_failure(
                        archive_error("archive_internal_error", message)
                            .with_details(json!({ "operation_id": worker_operation.operation_id })),
                        residual,
                        warnings,
                    );
                }
            })
            .map_err(|error| {
                archive_error(
                    "archive_internal_error",
                    format!("failed to start archive worker: {error}"),
                )
            })?;

        let envelope = operation.envelope(0, true, wait_ms, false)?;
        let changed = tool != "archive_list";
        Ok((envelope, changed, false))
    }

    fn status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let operation_id = required_string(arguments, "operation_id")?;
        let after_event_seq = optional_u64(arguments, "after_event_seq")?.unwrap_or(0);
        let wait_ms = optional_wait_ms(arguments, 0)?;
        let include_events = optional_bool(arguments, "include_events")?.unwrap_or(true);
        let operation = self.operation(operation_id)?;
        operation.envelope(after_event_seq, include_events, wait_ms, true)
    }

    fn cancel(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        let operation_id = required_string(arguments, "operation_id")?;
        let wait_ms = optional_wait_ms(arguments, 5_000)?;
        let operation = self.operation(operation_id)?;
        let (changed, already_terminal) = operation.request_cancel()?;
        operation.wait_until_terminal(wait_ms)?;
        let mut envelope = operation.envelope(0, true, 0, false)?;
        if let Some(object) = envelope.as_object_mut() {
            object.insert(
                "cancel_result".to_string(),
                json!(if changed {
                    "requested"
                } else if already_terminal {
                    "already_terminal"
                } else {
                    "already_cancelling"
                }),
            );
            object.insert("already_terminal".to_string(), json!(already_terminal));
        }
        Ok((envelope, changed))
    }

    fn operation(&self, operation_id: &str) -> Result<Arc<ArchiveOperation>, CoreError> {
        self.state
            .lock()
            .map_err(|_| {
                archive_error(
                    "archive_internal_error",
                    "archive registry lock is poisoned",
                )
            })?
            .operations
            .get(operation_id)
            .cloned()
            .ok_or_else(|| {
                archive_error(
                    "archive_operation_not_found",
                    format!("archive operation not found: {operation_id}"),
                )
                .with_details(json!({ "operation_id": operation_id }))
            })
    }
}

enum StartRequest {
    List(ListRequest),
    Create(CreateRequest),
    Extract(ExtractRequest),
}

impl StartRequest {
    fn parse(tool: &str, arguments: &Map<String, Value>) -> Result<Self, CoreError> {
        match tool {
            "archive_list" => Ok(Self::List(ListRequest::parse(arguments)?)),
            "archive_create" => Ok(Self::Create(CreateRequest::parse(arguments)?)),
            "archive_extract" => Ok(Self::Extract(ExtractRequest::parse(arguments)?)),
            _ => Err(CoreError::invalid_args(format!(
                "unknown archive start capability: {tool}"
            ))),
        }
    }

    fn wait_ms(&self) -> u64 {
        match self {
            Self::List(request) => request.wait_ms,
            Self::Create(request) => request.wait_ms,
            Self::Extract(request) => request.wait_ms,
        }
    }

    fn bytes_unit(&self) -> &'static str {
        match self {
            Self::List(_) => "archive_input",
            Self::Create(_) => "source_payload",
            Self::Extract(_) => "extracted_payload",
        }
    }

    fn fingerprint(&self) -> Result<String, CoreError> {
        let value = match self {
            Self::List(request) => request.to_value(),
            Self::Create(request) => request.to_value(),
            Self::Extract(request) => request.to_value(),
        };
        serde_json::to_string(&canonical_json(value))
            .map_err(|error| archive_error("archive_internal_error", error.to_string()))
    }
}

fn new_operation_id() -> String {
    let sequence = NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed);
    format!(
        "arop_{:x}_{:x}_{:x}",
        std::process::id(),
        unix_ms(),
        sequence
    )
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "archive worker panicked".to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DestinationMode {
    Auto,
    Exact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtractDestinationMode {
    AutoFolder,
    ExplicitDirectory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathMode {
    Basename,
    CommonParent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OverwritePolicy {
    Fail,
    Replace,
    Unique,
}

impl OverwritePolicy {
    fn parse(arguments: &Map<String, Value>) -> Result<Self, CoreError> {
        match optional_string(arguments, "overwrite")? {
            None | Some("fail") => Ok(Self::Fail),
            Some("replace") => Ok(Self::Replace),
            Some("unique") => Ok(Self::Unique),
            Some(value) => Err(CoreError::invalid_args(format!(
                "overwrite must be fail, replace, or unique; got {value}"
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ArchiveLimits {
    max_entries: u64,
    max_uncompressed_bytes: u64,
    max_path_bytes: u64,
    max_compression_ratio: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ENTRIES,
            max_uncompressed_bytes: DEFAULT_MAX_UNCOMPRESSED_BYTES,
            max_path_bytes: DEFAULT_MAX_PATH_BYTES,
            max_compression_ratio: DEFAULT_MAX_COMPRESSION_RATIO,
        }
    }
}

impl ArchiveLimits {
    fn parse(arguments: &Map<String, Value>) -> Result<Self, CoreError> {
        let Some(value) = arguments.get("limits") else {
            return Ok(Self::default());
        };
        if value.is_null() {
            return Ok(Self::default());
        }
        let object = value
            .as_object()
            .ok_or_else(|| CoreError::invalid_args("limits must be an object or null"))?;
        ensure_allowed_keys(
            object,
            &[
                "max_entries",
                "max_uncompressed_bytes",
                "max_path_bytes",
                "max_compression_ratio",
            ],
            "limits",
        )?;
        let defaults = Self::default();
        let limits = Self {
            max_entries: limit_value(object, "max_entries", defaults.max_entries)?,
            max_uncompressed_bytes: limit_value(
                object,
                "max_uncompressed_bytes",
                defaults.max_uncompressed_bytes,
            )?,
            max_path_bytes: limit_value(object, "max_path_bytes", defaults.max_path_bytes)?,
            max_compression_ratio: limit_value(
                object,
                "max_compression_ratio",
                defaults.max_compression_ratio,
            )?,
        };
        for (limit, actual, deployment_limit) in [
            ("max_entries", limits.max_entries, defaults.max_entries),
            (
                "max_uncompressed_bytes",
                limits.max_uncompressed_bytes,
                defaults.max_uncompressed_bytes,
            ),
            (
                "max_path_bytes",
                limits.max_path_bytes,
                defaults.max_path_bytes,
            ),
            (
                "max_compression_ratio",
                limits.max_compression_ratio,
                defaults.max_compression_ratio,
            ),
        ] {
            if actual > deployment_limit {
                return Err(CoreError::invalid_args(format!(
                    "{limit} may only lower the deployment limit"
                ))
                .with_details(json!({
                    "limit": limit,
                    "requested": actual,
                    "deployment_limit": deployment_limit,
                })));
            }
        }
        Ok(limits)
    }
}

fn limit_value(arguments: &Map<String, Value>, key: &str, default: u64) -> Result<u64, CoreError> {
    match arguments.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|value| *value > 0)
            .ok_or_else(|| CoreError::invalid_args(format!("{key} must be a positive integer"))),
    }
}

struct ListRequest {
    source: String,
    format: Option<ArchiveFormat>,
    entry_path_prefix: String,
    max_entries: u64,
    cursor: Option<String>,
    wait_ms: u64,
    operation_timeout_ms: u64,
    limits: ArchiveLimits,
}

impl ListRequest {
    fn parse(arguments: &Map<String, Value>) -> Result<Self, CoreError> {
        ensure_allowed_keys(
            arguments,
            &[
                "source",
                "format",
                "entry_path_prefix",
                "max_entries",
                "cursor",
                "wait_ms",
                "operation_timeout_ms",
                "limits",
            ],
            "archive_list",
        )?;
        let source = required_string(arguments, "source")?.to_string();
        let format = optional_contract_format(arguments)?;
        let entry_path_prefix = optional_string(arguments, "entry_path_prefix")?
            .unwrap_or_default()
            .replace('\\', "/");
        if !entry_path_prefix.is_empty() {
            validate_archive_path(&entry_path_prefix, false, DEFAULT_MAX_PATH_BYTES)?;
        }
        let max_entries = arguments
            .get("max_entries")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|value| (1..=5_000).contains(value))
                    .ok_or_else(|| {
                        CoreError::invalid_args("max_entries must be an integer from 1 to 5000")
                    })
            })
            .transpose()?
            .unwrap_or(1_000);
        let cursor = optional_string(arguments, "cursor")?.map(str::to_string);
        Ok(Self {
            source,
            format,
            entry_path_prefix,
            max_entries,
            cursor,
            wait_ms: optional_wait_ms(arguments, 0)?,
            operation_timeout_ms: optional_operation_timeout_ms(
                arguments,
                DEFAULT_LIST_TIMEOUT_MS,
            )?,
            limits: ArchiveLimits::parse(arguments)?,
        })
    }

    fn to_value(&self) -> Value {
        json!({
            "tool": "archive_list",
            "source": self.source,
            "format": self.format.map(format_name),
            "entry_path_prefix": self.entry_path_prefix,
            "max_entries": self.max_entries,
            "cursor": self.cursor,
            "operation_timeout_ms": self.operation_timeout_ms,
            "limits": limits_value(self.limits),
        })
    }
}

struct CreateRequest {
    sources: Vec<String>,
    destination_mode: DestinationMode,
    destination: Option<String>,
    format: ArchiveFormat,
    path_mode: PathMode,
    include_hidden: bool,
    overwrite: OverwritePolicy,
    preserve_times: bool,
    wait_ms: u64,
    operation_timeout_ms: u64,
    limits: ArchiveLimits,
}

impl CreateRequest {
    fn parse(arguments: &Map<String, Value>) -> Result<Self, CoreError> {
        ensure_allowed_keys(
            arguments,
            &[
                "sources",
                "destination_mode",
                "destination",
                "format",
                "path_mode",
                "include_hidden",
                "overwrite",
                "preserve_times",
                "wait_ms",
                "operation_timeout_ms",
                "limits",
            ],
            "archive_create",
        )?;
        let sources = required_string_array(arguments, "sources")?;
        let destination_mode = match optional_string(arguments, "destination_mode")? {
            None | Some("exact") => DestinationMode::Exact,
            Some("auto") => DestinationMode::Auto,
            Some(value) => {
                return Err(CoreError::invalid_args(format!(
                    "destination_mode must be auto or exact; got {value}"
                )));
            }
        };
        let destination = optional_string(arguments, "destination")?.map(str::to_string);
        match (destination_mode, destination.as_ref(), sources.len()) {
            (DestinationMode::Exact, None, _) => {
                return Err(CoreError::invalid_args(
                    "destination is required when destination_mode=exact",
                ));
            }
            (DestinationMode::Auto, Some(_), _) => {
                return Err(CoreError::invalid_args(
                    "destination must be omitted when destination_mode=auto",
                ));
            }
            (DestinationMode::Auto, None, count) if count != 1 => {
                return Err(CoreError::invalid_args(
                    "destination_mode=auto requires exactly one source",
                ));
            }
            _ => {}
        }
        let format = required_contract_format(arguments)?;
        let path_mode = match optional_string(arguments, "path_mode")? {
            None | Some("basename") => PathMode::Basename,
            Some("common_parent") => PathMode::CommonParent,
            Some(value) => {
                return Err(CoreError::invalid_args(format!(
                    "path_mode must be basename or common_parent; got {value}"
                )));
            }
        };
        Ok(Self {
            sources,
            destination_mode,
            destination,
            format,
            path_mode,
            include_hidden: optional_bool(arguments, "include_hidden")?.unwrap_or(true),
            overwrite: OverwritePolicy::parse(arguments)?,
            preserve_times: optional_bool(arguments, "preserve_times")?.unwrap_or(true),
            wait_ms: optional_wait_ms(arguments, 0)?,
            operation_timeout_ms: optional_operation_timeout_ms(
                arguments,
                DEFAULT_ARCHIVE_TIMEOUT_MS,
            )?,
            limits: ArchiveLimits::parse(arguments)?,
        })
    }

    fn to_value(&self) -> Value {
        json!({
            "tool": "archive_create",
            "sources": self.sources,
            "destination_mode": match self.destination_mode {
                DestinationMode::Auto => "auto",
                DestinationMode::Exact => "exact",
            },
            "destination": self.destination,
            "format": format_name(self.format),
            "path_mode": match self.path_mode {
                PathMode::Basename => "basename",
                PathMode::CommonParent => "common_parent",
            },
            "include_hidden": self.include_hidden,
            "overwrite": self.overwrite,
            "preserve_times": self.preserve_times,
            "operation_timeout_ms": self.operation_timeout_ms,
            "limits": limits_value(self.limits),
        })
    }
}

struct ExtractRequest {
    source: String,
    format: Option<ArchiveFormat>,
    destination_mode: ExtractDestinationMode,
    destination_directory: Option<String>,
    overwrite: OverwritePolicy,
    preserve_times: bool,
    wait_ms: u64,
    operation_timeout_ms: u64,
    limits: ArchiveLimits,
}

impl ExtractRequest {
    fn parse(arguments: &Map<String, Value>) -> Result<Self, CoreError> {
        ensure_allowed_keys(
            arguments,
            &[
                "source",
                "format",
                "destination_mode",
                "destination_directory",
                "overwrite",
                "preserve_times",
                "wait_ms",
                "operation_timeout_ms",
                "limits",
            ],
            "archive_extract",
        )?;
        let source = required_string(arguments, "source")?.to_string();
        let destination_mode = match required_string(arguments, "destination_mode")? {
            "auto_folder" => ExtractDestinationMode::AutoFolder,
            "explicit_directory" => ExtractDestinationMode::ExplicitDirectory,
            value => {
                return Err(CoreError::invalid_args(format!(
                    "destination_mode must be auto_folder or explicit_directory; got {value}"
                )));
            }
        };
        let destination_directory =
            optional_string(arguments, "destination_directory")?.map(str::to_string);
        match destination_mode {
            ExtractDestinationMode::ExplicitDirectory if destination_directory.is_none() => {
                return Err(CoreError::invalid_args(
                    "destination_directory is required for explicit_directory",
                ));
            }
            ExtractDestinationMode::AutoFolder if destination_directory.is_some() => {
                return Err(CoreError::invalid_args(
                    "destination_directory must be omitted for auto_folder",
                ));
            }
            _ => {}
        }
        Ok(Self {
            source,
            format: optional_contract_format(arguments)?,
            destination_mode,
            destination_directory,
            overwrite: OverwritePolicy::parse(arguments)?,
            preserve_times: optional_bool(arguments, "preserve_times")?.unwrap_or(true),
            wait_ms: optional_wait_ms(arguments, 0)?,
            operation_timeout_ms: optional_operation_timeout_ms(
                arguments,
                DEFAULT_ARCHIVE_TIMEOUT_MS,
            )?,
            limits: ArchiveLimits::parse(arguments)?,
        })
    }

    fn to_value(&self) -> Value {
        json!({
            "tool": "archive_extract",
            "source": self.source,
            "format": self.format.map(format_name),
            "destination_mode": match self.destination_mode {
                ExtractDestinationMode::AutoFolder => "auto_folder",
                ExtractDestinationMode::ExplicitDirectory => "explicit_directory",
            },
            "destination_directory": self.destination_directory,
            "overwrite": self.overwrite,
            "preserve_times": self.preserve_times,
            "operation_timeout_ms": self.operation_timeout_ms,
            "limits": limits_value(self.limits),
        })
    }
}

fn limits_value(limits: ArchiveLimits) -> Value {
    json!({
        "max_entries": limits.max_entries,
        "max_uncompressed_bytes": limits.max_uncompressed_bytes,
        "max_path_bytes": limits.max_path_bytes,
        "max_compression_ratio": limits.max_compression_ratio,
    })
}

fn run_operation(operation: &Arc<ArchiveOperation>, request: StartRequest) {
    if operation.mark_started().is_err() {
        return;
    }
    let timeout_ms = match &request {
        StartRequest::List(request) => request.operation_timeout_ms,
        StartRequest::Create(request) => request.operation_timeout_ms,
        StartRequest::Extract(request) => request.operation_timeout_ms,
    };
    let control = OperationControl::new(operation.clone(), Duration::from_millis(timeout_ms));
    let outcome = match request {
        StartRequest::List(request) => run_list(&control, request),
        StartRequest::Create(request) => run_create(&control, request),
        StartRequest::Extract(request) => run_extract(&control, request),
    };

    let cleanup = cleanup_staging(operation);
    match outcome {
        Ok((result, mut warnings)) => {
            let (residual, cleanup_warnings) = cleanup;
            warnings.extend(cleanup_warnings);
            if !residual.is_empty() {
                let _ = operation.add_warning(
                    json!({
                        "code": "archive_cleanup_failed",
                        "details": { "residual_paths": residual },
                    }),
                    Some(ArchiveRecovery::cleanup(operation.lock().ok().and_then(
                        |inner| inner.partial.residual_paths.first().cloned(),
                    ))),
                );
            }
            let _ = operation.complete_success(result, warnings);
        }
        Err(error) => {
            let error =
                if operation.cancel.load(Ordering::SeqCst) && error.code != "archive_timeout" {
                    archive_error(
                        "archive_cancelled",
                        "archive operation stopped after cancellation was accepted",
                    )
                } else {
                    error
                };
            let (residual, cleanup_warnings) = cleanup;
            let _ = operation.complete_failure(error, residual, cleanup_warnings);
        }
    }
}

struct OperationControl {
    operation: Arc<ArchiveOperation>,
    deadline: Instant,
}

impl OperationControl {
    fn new(operation: Arc<ArchiveOperation>, timeout: Duration) -> Self {
        Self {
            operation,
            deadline: Instant::now() + timeout,
        }
    }

    fn checkpoint(&self) -> Result<(), CoreError> {
        if self.operation.cancel.load(Ordering::SeqCst) {
            return Err(archive_error(
                "archive_cancelled",
                "archive operation was cancelled at a safe checkpoint",
            ));
        }
        if Instant::now() >= self.deadline {
            self.operation.cancel.store(true, Ordering::SeqCst);
            return Err(archive_error(
                "archive_timeout",
                "archive operation exceeded its work timeout",
            ));
        }
        Ok(())
    }

    fn update_progress(
        &self,
        progress: ArchiveProgressSnapshot,
        force: bool,
    ) -> Result<(), CoreError> {
        self.operation.update_progress(progress, force)
    }
}

fn cleanup_staging(operation: &ArchiveOperation) -> (Vec<String>, Vec<Value>) {
    let paths = operation
        .lock()
        .map(|inner| inner.partial.staging_paths.clone())
        .unwrap_or_default();
    let mut residual = Vec::new();
    let mut warnings = Vec::new();
    for path in paths {
        let path_buf = PathBuf::from(&path);
        match remove_path_if_exists(&path_buf) {
            Ok(()) => {
                if let Ok(mut inner) = operation.lock() {
                    inner
                        .partial
                        .staging_paths
                        .retain(|candidate| candidate != &path);
                }
            }
            Err(error) => {
                residual.push(path);
                warnings.push(json!({
                    "code": "archive_cleanup_failed",
                    "details": { "path": error.to_string() },
                }));
            }
        }
    }
    if !residual.is_empty()
        && let Ok(mut inner) = operation.lock()
    {
        inner.partial.residual_paths = residual.clone();
        inner.recovery = ArchiveRecovery::cleanup(residual.first().cloned());
    }
    (residual, warnings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ArchiveEntryKind {
    File,
    Directory,
}

#[derive(Clone, Debug)]
struct ArchiveEntryMeta {
    index: usize,
    path: String,
    kind: ArchiveEntryKind,
    size: u64,
    compressed_size: Option<u64>,
    modified_at_unix_ms: Option<u64>,
    unix_mode: Option<u32>,
    crc32: Option<u32>,
}

impl ArchiveEntryMeta {
    fn to_value(&self) -> Value {
        json!({
            "path": self.path,
            "kind": self.kind,
            "size": self.size,
            "compressed_size": self.compressed_size,
            "modified_at_unix_ms": self.modified_at_unix_ms,
            "unix_mode": self.unix_mode,
            "crc32": self.crc32,
        })
    }
}

struct ScannedArchive {
    source: PathBuf,
    archive_bytes: u64,
    entries: Vec<ArchiveEntryMeta>,
}

fn run_list(
    control: &OperationControl,
    request: ListRequest,
) -> Result<(Value, Vec<Value>), CoreError> {
    let operation = &control.operation;
    operation.set_phase(OperationPhase::Validating)?;
    control.checkpoint()?;
    let source = resolve_existing_file(Path::new(&request.source), "archive_source_not_file")?;
    let format = resolve_format(request.format, &source)?;
    operation.set_phase(OperationPhase::Scanning)?;
    let scanned = scan_archive(control, &source, format, request.limits)?;
    control.checkpoint()?;

    let prefix = request.entry_path_prefix.trim_end_matches('/').to_string();
    let cursor = decode_cursor(request.cursor.as_deref(), &scanned, &prefix)?;
    let matched = scanned
        .entries
        .iter()
        .filter(|entry| {
            prefix.is_empty()
                || entry.path.trim_end_matches('/') == prefix
                || entry
                    .path
                    .trim_end_matches('/')
                    .strip_prefix(&prefix)
                    .is_some_and(|suffix| suffix.starts_with('/'))
        })
        .collect::<Vec<_>>();
    let start = cursor.offset.min(matched.len());
    let end = start
        .saturating_add(request.max_entries as usize)
        .min(matched.len());
    let entries = matched[start..end]
        .iter()
        .map(|entry| entry.to_value())
        .collect::<Vec<_>>();
    let truncated = end < matched.len();
    let next_cursor = if truncated {
        Some(encode_cursor(&scanned, end, &prefix)?)
    } else {
        None
    };
    let total_uncompressed_bytes = scanned
        .entries
        .iter()
        .filter(|entry| entry.kind == ArchiveEntryKind::File)
        .fold(0u64, |total, entry| total.saturating_add(entry.size));
    operation.set_phase(OperationPhase::Finalizing)?;
    control.update_progress(
        ArchiveProgressSnapshot {
            completed_entries: scanned.entries.len() as u64,
            total_entries: Some(scanned.entries.len() as u64),
            processed_bytes: scanned.archive_bytes,
            total_bytes: Some(scanned.archive_bytes),
            bytes_unit: "archive_input",
            current_path: None,
            indeterminate: false,
        },
        true,
    )?;
    Ok((
        json!({
            "source": source.to_string_lossy(),
            "format": format_name(format),
            "archive_bytes": scanned.archive_bytes,
            "entry_count": scanned.entries.len(),
            "matched_entry_count": matched.len(),
            "total_uncompressed_bytes": total_uncompressed_bytes,
            "entries": entries,
            "next_cursor": next_cursor,
            "truncated": truncated,
            "warnings": [],
        }),
        Vec::new(),
    ))
}

fn scan_archive(
    control: &OperationControl,
    source: &Path,
    format: ArchiveFormat,
    limits: ArchiveLimits,
) -> Result<ScannedArchive, CoreError> {
    let metadata = fs::metadata(source).map_err(|error| {
        archive_io_error(
            "archive_source_unreadable",
            format!("cannot read archive metadata: {error}"),
            json!({ "path": source.to_string_lossy() }),
        )
    })?;
    let entries = match format {
        ArchiveFormat::Zip => scan_zip(control, source, limits)?,
        ArchiveFormat::TarGz => scan_tar_gz(control, source, limits)?,
    };
    validate_entry_set(&entries, limits)?;
    Ok(ScannedArchive {
        source: source.to_path_buf(),
        archive_bytes: metadata.len(),
        entries,
    })
}

fn scan_zip(
    control: &OperationControl,
    source: &Path,
    limits: ArchiveLimits,
) -> Result<Vec<ArchiveEntryMeta>, CoreError> {
    let file = File::open(source).map_err(|error| {
        archive_io_error(
            "archive_source_unreadable",
            format!("cannot open ZIP archive: {error}"),
            json!({ "path": source.to_string_lossy() }),
        )
    })?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        archive_error(
            "archive_corrupt",
            format!("cannot parse ZIP archive: {error}"),
        )
    })?;
    if archive.len() as u64 > limits.max_entries {
        return Err(limit_error(
            "max_entries",
            archive.len() as u64,
            limits.max_entries,
            None,
        ));
    }
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        control.checkpoint()?;
        let entry = archive.by_index(index).map_err(|error| {
            archive_error(
                "archive_corrupt",
                format!("cannot read ZIP entry {index}: {error}"),
            )
        })?;
        if entry.encrypted() {
            return Err(archive_error(
                "archive_encrypted_unsupported",
                "encrypted ZIP entries are not supported",
            )
            .with_details(json!({ "entry_path": entry.name() })));
        }
        let mode = entry.unix_mode();
        if mode.is_some_and(|mode| mode & 0o170000 == 0o120000) {
            return Err(archive_error(
                "archive_symlink_unsupported",
                "ZIP symlink entries are not supported",
            )
            .with_details(json!({ "entry_path": entry.name() })));
        }
        let decoded = decode_zip_entry_name(&entry)?;
        let kind = if entry.is_dir() {
            ArchiveEntryKind::Directory
        } else {
            ArchiveEntryKind::File
        };
        let path = validate_archive_path(
            &decoded,
            kind == ArchiveEntryKind::Directory,
            limits.max_path_bytes,
        )?;
        let size = entry.size();
        let compressed_size = entry.compressed_size();
        check_entry_size_limits(size, compressed_size, limits, Some(&path))?;
        entries.push(ArchiveEntryMeta {
            index,
            path,
            kind,
            size,
            compressed_size: Some(compressed_size),
            modified_at_unix_ms: entry.last_modified().and_then(zip_datetime_ms),
            unix_mode: mode.map(|mode| mode & 0o7777),
            crc32: Some(entry.crc32()),
        });
    }
    Ok(entries)
}

fn scan_tar_gz(
    control: &OperationControl,
    source: &Path,
    limits: ArchiveLimits,
) -> Result<Vec<ArchiveEntryMeta>, CoreError> {
    let file = File::open(source).map_err(|error| {
        archive_io_error(
            "archive_source_unreadable",
            format!("cannot open TAR.GZ archive: {error}"),
            json!({ "path": source.to_string_lossy() }),
        )
    })?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let mut entries = Vec::new();
    let raw_entries = archive.entries().map_err(|error| {
        archive_error(
            "archive_corrupt",
            format!("cannot read TAR.GZ archive: {error}"),
        )
    })?;
    for (index, item) in raw_entries.enumerate() {
        control.checkpoint()?;
        let entry = item.map_err(|error| {
            archive_error(
                "archive_corrupt",
                format!("cannot read TAR.GZ entry {index}: {error}"),
            )
        })?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(archive_error(
                "archive_symlink_unsupported",
                "TAR.GZ link entries are not supported",
            )
            .with_details(json!({ "entry_path": String::from_utf8_lossy(&entry.path_bytes()) })));
        }
        if !entry_type.is_dir() && !entry_type.is_file() {
            return Err(archive_error(
                "archive_entry_unsupported",
                "TAR.GZ contains a non-file, non-directory entry",
            )
            .with_details(json!({ "entry_path": String::from_utf8_lossy(&entry.path_bytes()) })));
        }
        let path_bytes = entry.path_bytes();
        let raw_path = std::str::from_utf8(&path_bytes).map_err(|_| {
            archive_error(
                "archive_path_encoding_unsupported",
                "TAR.GZ entry path is not valid UTF-8",
            )
        })?;
        let kind = if entry_type.is_dir() {
            ArchiveEntryKind::Directory
        } else {
            ArchiveEntryKind::File
        };
        let path = validate_archive_path(
            raw_path,
            kind == ArchiveEntryKind::Directory,
            limits.max_path_bytes,
        )?;
        let size = entry.size();
        check_entry_size_limits(size, 0, limits, Some(&path))?;
        entries.push(ArchiveEntryMeta {
            index,
            path: path.clone(),
            kind,
            size,
            compressed_size: None,
            modified_at_unix_ms: entry
                .header()
                .mtime()
                .ok()
                .map(|seconds| seconds.saturating_mul(1_000)),
            unix_mode: entry.header().mode().ok().map(|mode| mode & 0o7777),
            crc32: None,
        });
        if entries.len() as u64 > limits.max_entries {
            return Err(limit_error(
                "max_entries",
                entries.len() as u64,
                limits.max_entries,
                Some(&path),
            ));
        }
    }
    Ok(entries)
}

fn validate_entry_set(
    entries: &[ArchiveEntryMeta],
    limits: ArchiveLimits,
) -> Result<(), CoreError> {
    if entries.len() as u64 > limits.max_entries {
        return Err(limit_error(
            "max_entries",
            entries.len() as u64,
            limits.max_entries,
            None,
        ));
    }
    let mut exact = HashSet::new();
    let mut folded: BTreeMap<String, (ArchiveEntryKind, String)> = BTreeMap::new();
    let mut total_uncompressed = 0u64;
    for entry in entries {
        let raw_without_slash = entry.path.trim_end_matches('/').to_string();
        if !exact.insert(raw_without_slash) {
            return Err(archive_error(
                "archive_duplicate_entry",
                "archive contains an exact duplicate path",
            )
            .with_details(json!({ "entry_path": entry.path })));
        }
        let key = normalized_collision_key(&entry.path);
        if let Some((_, previous)) = folded.get(&key) {
            return Err(archive_error(
                "archive_path_collision",
                "archive contains a case-insensitive or Unicode-normalized path collision",
            )
            .with_details(json!({
                "entry_path": entry.path,
                "collides_with": previous,
            })));
        }
        folded.insert(key, (entry.kind, entry.path.clone()));
        if entry.kind == ArchiveEntryKind::File {
            total_uncompressed = total_uncompressed.saturating_add(entry.size);
        }
        check_entry_size_limits(
            entry.size,
            entry.compressed_size.unwrap_or(0),
            limits,
            Some(&entry.path),
        )?;
    }
    if total_uncompressed > limits.max_uncompressed_bytes {
        return Err(limit_error(
            "max_uncompressed_bytes",
            total_uncompressed,
            limits.max_uncompressed_bytes,
            None,
        ));
    }
    for (key, (_kind, path)) in &folded {
        let mut parent = key.as_str();
        while let Some((candidate, _)) = parent.rsplit_once('/') {
            if let Some((ArchiveEntryKind::File, file_path)) = folded.get(candidate) {
                return Err(archive_error(
                    "archive_path_collision",
                    "archive path has a file used as a directory prefix",
                )
                .with_details(json!({
                    "entry_path": path,
                    "collides_with": file_path,
                })));
            }
            parent = candidate;
        }
    }
    Ok(())
}

fn normalized_collision_key(path: &str) -> String {
    path.trim_end_matches('/')
        .replace('\\', "/")
        .nfc()
        .collect::<String>()
        .to_lowercase()
}

fn validate_archive_path(
    raw: &str,
    is_dir: bool,
    max_path_bytes: u64,
) -> Result<String, CoreError> {
    let replaced = raw.replace('\\', "/");
    if replaced.starts_with('/')
        || replaced.starts_with("//")
        || replaced
            .as_bytes()
            .get(1)
            .is_some_and(|colon| *colon == b':' && replaced.as_bytes()[0].is_ascii_alphabetic())
    {
        return Err(
            archive_error("archive_unsafe_path", "archive entry path must be relative")
                .with_details(json!({ "entry_path": raw })),
        );
    }
    let without_trailing = replaced.trim_end_matches('/');
    if without_trailing.is_empty() {
        return Err(
            archive_error("archive_unsafe_path", "archive entry path is empty")
                .with_details(json!({ "entry_path": raw })),
        );
    }
    let mut components = Vec::new();
    for component in without_trailing.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(archive_error(
                "archive_unsafe_path",
                "archive entry path contains an unsafe component",
            )
            .with_details(json!({ "entry_path": raw })));
        }
        validate_portable_segment(component, raw)?;
        components.push(component);
    }
    let mut output = components.join("/");
    if is_dir {
        output.push('/');
    }
    if output.len() as u64 > max_path_bytes {
        return Err(limit_error(
            "max_path_bytes",
            output.len() as u64,
            max_path_bytes,
            Some(&output),
        ));
    }
    Ok(output)
}

fn validate_portable_segment(segment: &str, entry_path: &str) -> Result<(), CoreError> {
    if segment.contains(':')
        || segment.chars().any(|character| character.is_control())
        || segment.ends_with('.')
        || segment.ends_with(' ')
    {
        return Err(archive_error(
            "archive_unsafe_path",
            "archive entry path contains a non-portable segment",
        )
        .with_details(json!({ "entry_path": entry_path, "segment": segment })));
    }
    let stem = segment
        .split_once('.')
        .map_or(segment, |(stem, _)| stem)
        .trim_end_matches(['.', ' '])
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| number.len() == 1 && matches!(number.as_bytes()[0], b'1'..=b'9'));
    if reserved {
        return Err(archive_error(
            "archive_unsafe_path",
            "archive entry path contains a Windows reserved device name",
        )
        .with_details(json!({ "entry_path": entry_path, "segment": segment })));
    }
    Ok(())
}

fn check_entry_size_limits(
    size: u64,
    compressed_size: u64,
    limits: ArchiveLimits,
    entry_path: Option<&str>,
) -> Result<(), CoreError> {
    if size > limits.max_uncompressed_bytes {
        return Err(limit_error(
            "max_uncompressed_bytes",
            size,
            limits.max_uncompressed_bytes,
            entry_path,
        ));
    }
    if compressed_size > 0 && size > compressed_size.saturating_mul(limits.max_compression_ratio) {
        return Err(limit_error(
            "max_compression_ratio",
            size,
            compressed_size.saturating_mul(limits.max_compression_ratio),
            entry_path,
        ));
    }
    Ok(())
}

fn decode_zip_entry_name(entry: &ZipFile<'_>) -> Result<String, CoreError> {
    let raw = entry.name_raw();
    if let Ok(value) = std::str::from_utf8(raw) {
        return Ok(value.to_string());
    }
    let (decoded, had_errors) = encoding_rs::GBK.decode_without_bom_handling(raw);
    if !had_errors && decoded.chars().any(is_cjk) {
        return Ok(decoded.into_owned());
    }
    Err(archive_error(
        "archive_path_encoding_unsupported",
        "ZIP entry path cannot be decoded safely as UTF-8 or legacy GBK",
    )
    .with_details(json!({ "entry_path_bytes": raw })))
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xf900..=0xfaff
            | 0x20000..=0x2fa1f
            | 0x30000..=0x323af
    )
}

fn zip_datetime_ms(value: DateTime) -> Option<u64> {
    let naive = chrono::NaiveDate::from_ymd_opt(
        value.year().into(),
        value.month().into(),
        value.day().into(),
    )?
    .and_hms_opt(
        value.hour().into(),
        value.minute().into(),
        value.second().into(),
    )?;
    Some(naive.and_utc().timestamp_millis().max(0) as u64)
}

fn zip_datetime_from_ms(value: u64) -> Option<DateTime> {
    let datetime = Utc.timestamp_millis_opt(value as i64).single()?;
    DateTime::from_date_and_time(
        datetime.year().try_into().ok()?,
        datetime.month().try_into().ok()?,
        datetime.day().try_into().ok()?,
        datetime.hour().try_into().ok()?,
        datetime.minute().try_into().ok()?,
        datetime.second().try_into().ok()?,
    )
    .ok()
}

fn resolve_format(
    explicit: Option<ArchiveFormat>,
    path: &Path,
) -> Result<ArchiveFormat, CoreError> {
    let inferred = crate::archive::format_for_path(path);
    match (explicit, inferred) {
        (Some(explicit), Some(inferred)) if explicit != inferred => Err(archive_error(
            "archive_format_mismatch",
            "archive format does not match the path extension",
        )
        .with_details(json!({
            "path": path.to_string_lossy(),
            "expected": format_name(inferred),
            "actual": format_name(explicit),
        }))),
        (Some(explicit), _) => Ok(explicit),
        (None, Some(inferred)) => Ok(inferred),
        (None, None) => Err(archive_error(
            "archive_format_unsupported",
            "archive format cannot be inferred from the path extension",
        )
        .with_details(json!({ "path": path.to_string_lossy() }))),
    }
}

fn resolve_existing_file(path: &Path, wrong_type_code: &str) -> Result<PathBuf, CoreError> {
    let absolute = absolute_path(path)?;
    let metadata = fs::symlink_metadata(&absolute).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            archive_error(
                "archive_source_not_found",
                format!("archive source does not exist: {}", absolute.display()),
            )
            .with_details(json!({ "path": absolute.to_string_lossy() }))
        } else {
            archive_io_error(
                "archive_source_unreadable",
                format!("cannot inspect archive source: {error}"),
                json!({ "path": absolute.to_string_lossy() }),
            )
        }
    })?;
    if is_link_like(&absolute, &metadata) {
        return Err(archive_error(
            "archive_source_unreadable",
            "archive source may not be a symbolic link, junction, or reparse point",
        )
        .with_details(json!({ "path": absolute.to_string_lossy() })));
    }
    if !metadata.is_file() {
        return Err(
            archive_error(wrong_type_code, "archive source must be a regular file")
                .with_details(json!({ "path": absolute.to_string_lossy() })),
        );
    }
    dunce::canonicalize(&absolute).map_err(|error| {
        archive_io_error(
            "archive_source_unreadable",
            format!("cannot resolve archive source: {error}"),
            json!({ "path": absolute.to_string_lossy() }),
        )
    })
}

fn absolute_path(path: &Path) -> Result<PathBuf, CoreError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|error| archive_error("archive_io_error", error.to_string()))
    }
}

#[derive(Deserialize, Serialize)]
struct CursorPayload {
    version: u32,
    source: String,
    size: u64,
    modified_at_unix_ms: Option<u64>,
    prefix: String,
    offset: usize,
}

struct Cursor {
    offset: usize,
}

fn encode_cursor(
    scanned: &ScannedArchive,
    offset: usize,
    prefix: &str,
) -> Result<String, CoreError> {
    let modified = fs::metadata(&scanned.source)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(system_time_ms);
    let payload = CursorPayload {
        version: 1,
        source: scanned.source.to_string_lossy().to_string(),
        size: scanned.archive_bytes,
        modified_at_unix_ms: modified,
        prefix: prefix.to_string(),
        offset,
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|error| archive_error("archive_internal_error", error.to_string()))?;
    Ok(hex_encode(&bytes))
}

fn decode_cursor(
    cursor: Option<&str>,
    scanned: &ScannedArchive,
    prefix: &str,
) -> Result<Cursor, CoreError> {
    let Some(cursor) = cursor else {
        return Ok(Cursor { offset: 0 });
    };
    let bytes = hex_decode(cursor).ok_or_else(|| {
        archive_error(
            "archive_cursor_stale",
            "archive cursor is not a valid Kite cursor",
        )
    })?;
    let payload: CursorPayload = serde_json::from_slice(&bytes)
        .map_err(|_| archive_error("archive_cursor_stale", "archive cursor payload is invalid"))?;
    let modified = fs::metadata(&scanned.source)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(system_time_ms);
    if payload.version != 1
        || payload.source != scanned.source.to_string_lossy()
        || payload.size != scanned.archive_bytes
        || payload.modified_at_unix_ms != modified
        || payload.prefix != prefix
    {
        return Err(archive_error(
            "archive_cursor_stale",
            "archive source changed after the cursor was issued",
        ));
    }
    Ok(Cursor {
        offset: payload.offset,
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(value.len() / 2);
    for &[high_byte, low_byte] in value.as_bytes().as_chunks::<2>().0 {
        let high = hex_digit(high_byte)?;
        let low = hex_digit(low_byte)?;
        bytes.push((high << 4) | low);
    }
    Some(bytes)
}

fn hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn system_time_ms(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

struct ResolvedSource {
    path: PathBuf,
    metadata: fs::Metadata,
}

struct ScanEntry {
    source_path: PathBuf,
    archive_path: String,
    kind: ArchiveEntryKind,
    size: u64,
    mode: u32,
    modified_at_unix_ms: Option<u64>,
}

struct PreparedCreate {
    destination: PathBuf,
    format: ArchiveFormat,
    entries: Vec<ScanEntry>,
    top_level_entries: Vec<String>,
    source_bytes: u64,
    replaced_existing: bool,
}

fn run_create(
    control: &OperationControl,
    request: CreateRequest,
) -> Result<(Value, Vec<Value>), CoreError> {
    let operation = &control.operation;
    operation.set_phase(OperationPhase::Validating)?;
    control.checkpoint()?;
    let sources = resolve_create_sources(&request.sources)?;
    let destination = resolve_create_destination(&request, &sources)?;
    ensure_destination_outside_sources(&destination, &sources)?;
    operation.set_phase(OperationPhase::Scanning)?;
    let (entries, source_bytes) = scan_create_entries(control, &request, &sources, &destination)?;
    let top_level_entries = top_level_entries(&entries);
    let replaced_existing = fs::symlink_metadata(&destination).is_ok();
    let prepared = PreparedCreate {
        destination,
        format: request.format,
        entries,
        top_level_entries,
        source_bytes,
        replaced_existing,
    };
    control.checkpoint()?;

    let staging = create_staging_file_path(
        &prepared.destination,
        &operation.operation_id,
        prepared.format,
    )?;
    operation.set_staging_paths(vec![staging.to_string_lossy().to_string()])?;
    operation.set_phase(OperationPhase::Working)?;
    write_created_archive(control, &prepared, &staging, request.preserve_times)?;
    control.checkpoint()?;
    operation.set_phase(OperationPhase::Finalizing)?;
    let limits = request.limits;
    scan_archive(control, &staging, prepared.format, limits)?;
    control.checkpoint()?;
    operation.set_phase(OperationPhase::Committing)?;
    publish_archive_file(
        &staging,
        &prepared.destination,
        request.overwrite,
        &operation.operation_id,
    )?;

    let archive_bytes = fs::metadata(&prepared.destination)
        .map_err(|error| archive_io_error("archive_io_error", error.to_string(), Value::Null))?
        .len();
    let file_count = prepared
        .entries
        .iter()
        .filter(|entry| entry.kind == ArchiveEntryKind::File)
        .count();
    let directory_count = prepared
        .entries
        .iter()
        .filter(|entry| entry.kind == ArchiveEntryKind::Directory)
        .count();
    Ok((
        json!({
            "destination": prepared.destination.to_string_lossy(),
            "format": format_name(prepared.format),
            "top_level_entries": prepared.top_level_entries,
            "entry_count": prepared.entries.len(),
            "file_count": file_count,
            "directory_count": directory_count,
            "source_bytes": prepared.source_bytes,
            "archive_bytes": archive_bytes,
            "replaced_existing": prepared.replaced_existing,
        }),
        Vec::new(),
    ))
}

fn resolve_create_sources(values: &[String]) -> Result<Vec<ResolvedSource>, CoreError> {
    if values.is_empty() {
        return Err(CoreError::invalid_args("sources must not be empty"));
    }
    let mut sources = Vec::with_capacity(values.len());
    for value in values {
        let input = Path::new(value);
        let absolute = absolute_path(input)?;
        if absolute.parent().is_none() {
            return Err(archive_error(
                "archive_source_root_unsupported",
                "filesystem roots cannot be archived",
            )
            .with_details(json!({ "path": absolute.to_string_lossy() })));
        }
        let metadata = fs::symlink_metadata(&absolute).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                archive_error(
                    "archive_source_not_found",
                    format!("archive source does not exist: {}", absolute.display()),
                )
                .with_details(json!({ "path": absolute.to_string_lossy() }))
            } else {
                archive_io_error(
                    "archive_source_unreadable",
                    format!("cannot inspect archive source: {error}"),
                    json!({ "path": absolute.to_string_lossy() }),
                )
            }
        })?;
        if is_link_like(&absolute, &metadata) {
            return Err(archive_error(
                "archive_symlink_unsupported",
                "symbolic links, junctions, and reparse points cannot be archived",
            )
            .with_details(json!({ "path": absolute.to_string_lossy() })));
        }
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(archive_error(
                "archive_entry_unsupported",
                "archive source must be a regular file or directory",
            )
            .with_details(json!({ "path": absolute.to_string_lossy() })));
        }
        let path = dunce::canonicalize(&absolute).map_err(|error| {
            archive_io_error(
                "archive_source_unreadable",
                format!("cannot resolve archive source: {error}"),
                json!({ "path": absolute.to_string_lossy() }),
            )
        })?;
        sources.push(ResolvedSource { path, metadata });
    }
    Ok(sources)
}

fn resolve_create_destination(
    request: &CreateRequest,
    sources: &[ResolvedSource],
) -> Result<PathBuf, CoreError> {
    let candidate = match request.destination_mode {
        DestinationMode::Exact => absolute_path(Path::new(
            request
                .destination
                .as_deref()
                .expect("destination validated by CreateRequest::parse"),
        ))?,
        DestinationMode::Auto => {
            let source = &sources[0];
            let parent = source.path.parent().ok_or_else(|| {
                archive_error(
                    "archive_source_root_unsupported",
                    "filesystem roots cannot be archived",
                )
            })?;
            let name = if source.metadata.is_dir() {
                source.path.file_name()
            } else {
                source.path.file_stem()
            }
            .ok_or_else(|| {
                archive_error(
                    "archive_destination_invalid",
                    "cannot derive an automatic archive name from the source",
                )
            })?;
            parent.join(format!(
                "{}.{}",
                name.to_string_lossy(),
                request.format.extension()
            ))
        }
    };
    ensure_destination_format(&candidate, request.format)?;
    validate_destination_parent(&candidate)?;
    apply_overwrite_path(candidate, request.overwrite)
}

fn apply_overwrite_path(path: PathBuf, overwrite: OverwritePolicy) -> Result<PathBuf, CoreError> {
    match overwrite {
        OverwritePolicy::Fail => {
            if fs::symlink_metadata(&path).is_ok() {
                return Err(destination_conflict(&path));
            }
            Ok(path)
        }
        OverwritePolicy::Replace => Ok(path),
        OverwritePolicy::Unique => Ok(unique_destination_path(&path)),
    }
}

fn unique_destination_path(path: &Path) -> PathBuf {
    if fs::symlink_metadata(path).is_err() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let format = crate::archive::format_for_path(path);
    let (stem, extension) = match format {
        Some(ArchiveFormat::Zip) => (name.trim_end_matches(".zip"), "zip"),
        Some(ArchiveFormat::TarGz) if name.to_ascii_lowercase().ends_with(".tar.gz") => {
            (name.trim_end_matches(".tar.gz"), "tar.gz")
        }
        Some(ArchiveFormat::TarGz) => (name.trim_end_matches(".tgz"), "tgz"),
        None => (name.as_ref(), "zip"),
    };
    for index in 1u64.. {
        let candidate = parent.join(format!("{stem} ({index}).{extension}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!("unique archive destination counter is unbounded")
}

fn destination_conflict(path: &Path) -> CoreError {
    archive_error(
        "archive_destination_conflict",
        format!("destination already exists: {}", path.display()),
    )
    .with_details(json!({
        "path": path.to_string_lossy(),
        "existing_kind": path_kind(path),
    }))
}

fn path_kind(path: &Path) -> &'static str {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => "directory",
        Ok(_) => "file",
        Err(_) => "missing",
    }
}

fn ensure_destination_format(path: &Path, format: ArchiveFormat) -> Result<(), CoreError> {
    match crate::archive::format_for_path(path) {
        Some(inferred) if inferred == format => Ok(()),
        _ => Err(archive_error(
            "archive_format_mismatch",
            "destination extension does not match the requested archive format",
        )
        .with_details(json!({
            "path": path.to_string_lossy(),
            "format": format_name(format),
        }))),
    }
}

fn validate_destination_parent(path: &Path) -> Result<(), CoreError> {
    let parent = path.parent().ok_or_else(|| {
        archive_error(
            "archive_destination_invalid",
            "destination must have a parent directory",
        )
    })?;
    let metadata = fs::metadata(parent).map_err(|error| {
        archive_io_error(
            "archive_destination_invalid",
            format!("destination parent is unavailable: {error}"),
            json!({ "path": parent.to_string_lossy() }),
        )
    })?;
    if !metadata.is_dir() {
        return Err(archive_error(
            "archive_destination_invalid",
            "destination parent must be a directory",
        )
        .with_details(json!({ "path": parent.to_string_lossy() })));
    }
    Ok(())
}

fn ensure_destination_outside_sources(
    destination: &Path,
    sources: &[ResolvedSource],
) -> Result<(), CoreError> {
    let parent = destination.parent().ok_or_else(|| {
        archive_error(
            "archive_destination_invalid",
            "destination must have a parent directory",
        )
    })?;
    let canonical_parent = dunce::canonicalize(parent).map_err(|error| {
        archive_io_error(
            "archive_destination_invalid",
            format!("cannot resolve destination parent: {error}"),
            json!({ "path": parent.to_string_lossy() }),
        )
    })?;
    let candidate = canonical_parent.join(destination.file_name().unwrap_or_default());
    for source in sources {
        if source.metadata.is_dir() && candidate.starts_with(&source.path) {
            return Err(archive_error(
                "archive_destination_inside_source",
                "archive destination may not be inside a source directory",
            )
            .with_details(json!({
                "destination": candidate.to_string_lossy(),
                "source": source.path.to_string_lossy(),
            })));
        }
    }
    Ok(())
}

fn scan_create_entries(
    control: &OperationControl,
    request: &CreateRequest,
    sources: &[ResolvedSource],
    destination: &Path,
) -> Result<(Vec<ScanEntry>, u64), CoreError> {
    if request.path_mode == PathMode::CommonParent && !sources.is_empty() {
        let common = common_source_parent(sources)?;
        if common.parent().is_none() {
            return Err(archive_error(
                "archive_source_layout_invalid",
                "common_parent would resolve to a filesystem root",
            ));
        }
    }
    if request.path_mode == PathMode::Basename {
        let mut names = BTreeSet::new();
        for source in sources {
            let name = source.path.file_name().ok_or_else(|| {
                archive_error(
                    "archive_source_layout_invalid",
                    "source has no stable basename",
                )
            })?;
            if !names.insert(name.to_string_lossy().to_lowercase()) {
                return Err(archive_error(
                    "archive_source_name_collision",
                    "multiple sources share the same basename",
                )
                .with_details(json!({ "name": name.to_string_lossy() })));
            }
        }
    }
    let common = if request.path_mode == PathMode::CommonParent {
        Some(common_source_parent(sources)?)
    } else {
        None
    };
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;
    for source in sources {
        let root = common
            .as_deref()
            .unwrap_or_else(|| source.path.parent().unwrap_or_else(|| Path::new("")));
        let walker = WalkDir::new(&source.path)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| {
                request.include_hidden || !is_hidden_path(entry.path(), entry.file_type())
            });
        for item in walker {
            control.checkpoint()?;
            let entry = item.map_err(|error| {
                archive_io_error(
                    "archive_source_unreadable",
                    format!("cannot scan source tree: {error}"),
                    json!({ "source": source.path.to_string_lossy() }),
                )
            })?;
            let metadata = entry.metadata().map_err(|error| {
                archive_io_error(
                    "archive_source_unreadable",
                    format!("cannot read source metadata: {error}"),
                    json!({ "path": entry.path().to_string_lossy() }),
                )
            })?;
            if is_link_like(entry.path(), &metadata) || entry.path_is_symlink() {
                return Err(archive_error(
                    "archive_symlink_unsupported",
                    "source tree contains a symbolic link, junction, or reparse point",
                )
                .with_details(json!({ "path": entry.path().to_string_lossy() })));
            }
            if !metadata.is_file() && !metadata.is_dir() {
                return Err(archive_error(
                    "archive_entry_unsupported",
                    "source tree contains a special file",
                )
                .with_details(json!({ "path": entry.path().to_string_lossy() })));
            }
            let relative = entry.path().strip_prefix(root).map_err(|_| {
                archive_error(
                    "archive_source_layout_invalid",
                    "cannot derive a stable archive path from the source",
                )
            })?;
            if relative.as_os_str().is_empty() {
                continue;
            }
            let raw_relative = relative.to_str().ok_or_else(|| {
                archive_error(
                    "archive_path_not_utf8",
                    "source path cannot be represented as UTF-8",
                )
                .with_details(json!({ "path": entry.path().to_string_lossy() }))
            })?;
            let kind = if metadata.is_dir() {
                ArchiveEntryKind::Directory
            } else {
                ArchiveEntryKind::File
            };
            let archive_path = validate_archive_path(
                raw_relative,
                kind == ArchiveEntryKind::Directory,
                request.limits.max_path_bytes,
            )?;
            if entry.path() == destination {
                return Err(archive_error(
                    "archive_destination_inside_source",
                    "archive destination may not be part of the source tree",
                ));
            }
            let size = if kind == ArchiveEntryKind::File {
                metadata.len()
            } else {
                0
            };
            total_bytes = total_bytes.saturating_add(size);
            if total_bytes > request.limits.max_uncompressed_bytes {
                return Err(limit_error(
                    "max_uncompressed_bytes",
                    total_bytes,
                    request.limits.max_uncompressed_bytes,
                    Some(&archive_path),
                ));
            }
            maybe_mode_limits(&metadata, &archive_path)?;
            entries.push(ScanEntry {
                source_path: entry.path().to_path_buf(),
                archive_path,
                kind,
                size,
                mode: file_mode(&metadata),
                modified_at_unix_ms: metadata.modified().ok().and_then(system_time_ms),
            });
            if entries.len() as u64 > request.limits.max_entries {
                return Err(limit_error(
                    "max_entries",
                    entries.len() as u64,
                    request.limits.max_entries,
                    None,
                ));
            }
        }
    }
    entries.sort_by(|left, right| {
        normalized_collision_key(&left.archive_path)
            .cmp(&normalized_collision_key(&right.archive_path))
    });
    validate_create_entry_set(&entries)?;
    Ok((entries, total_bytes))
}

fn common_source_parent(sources: &[ResolvedSource]) -> Result<PathBuf, CoreError> {
    let Some(first) = sources.first() else {
        return Err(CoreError::invalid_args("sources must not be empty"));
    };
    let mut common = if first.metadata.is_dir() {
        first.path.clone()
    } else {
        first
            .path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf()
    };
    for source in &sources[1..] {
        while !source.path.starts_with(&common) {
            common = common
                .parent()
                .ok_or_else(|| {
                    archive_error(
                        "archive_source_layout_invalid",
                        "sources do not share an unambiguous common parent",
                    )
                })?
                .to_path_buf();
        }
    }
    Ok(common)
}

fn validate_create_entry_set(entries: &[ScanEntry]) -> Result<(), CoreError> {
    let mut exact = HashSet::new();
    let mut folded = BTreeMap::new();
    for entry in entries {
        let raw = entry.archive_path.trim_end_matches('/').to_string();
        if !exact.insert(raw) {
            return Err(archive_error(
                "archive_path_collision",
                "source tree produced a duplicate archive path",
            )
            .with_details(json!({ "entry_path": entry.archive_path })));
        }
        let key = normalized_collision_key(&entry.archive_path);
        if let Some(previous) = folded.insert(key, entry.archive_path.clone()) {
            return Err(archive_error(
                "archive_path_collision",
                "source tree produced a case-insensitive or Unicode-normalized collision",
            )
            .with_details(json!({
                "entry_path": entry.archive_path,
                "collides_with": previous,
            })));
        }
    }
    Ok(())
}

fn top_level_entries(entries: &[ScanEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| {
            entry
                .archive_path
                .trim_end_matches('/')
                .split('/')
                .next()
                .map(str::to_string)
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn create_staging_file_path(
    destination: &Path,
    operation_id: &str,
    format: ArchiveFormat,
) -> Result<PathBuf, CoreError> {
    let parent = destination.parent().ok_or_else(|| {
        archive_error(
            "archive_destination_invalid",
            "destination must have a parent directory",
        )
    })?;
    let name = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let path = parent.join(format!(
        ".{name}.kite-{operation_id}.{}",
        format.extension()
    ));
    if fs::symlink_metadata(&path).is_ok() {
        return Err(archive_io_error(
            "archive_io_error",
            "Kite staging path already exists",
            json!({ "path": path.to_string_lossy() }),
        ));
    }
    Ok(path)
}

fn write_created_archive(
    control: &OperationControl,
    prepared: &PreparedCreate,
    staging: &Path,
    preserve_times: bool,
) -> Result<(), CoreError> {
    let total_entries = prepared.entries.len() as u64;
    let mut progress = ArchiveProgressSnapshot {
        completed_entries: 0,
        total_entries: Some(total_entries),
        processed_bytes: 0,
        total_bytes: Some(prepared.source_bytes),
        bytes_unit: "source_payload",
        current_path: None,
        indeterminate: false,
    };
    control.update_progress(progress.clone(), true)?;
    match prepared.format {
        ArchiveFormat::Zip => {
            if let [entry] = prepared.entries.as_slice()
                && entry.kind == ArchiveEntryKind::File
                && zip_compression_for_file(&entry.source_path, entry.size)
                    .map_err(|message| archive_error("archive_io_error", message))?
                    == CompressionMethod::Stored
            {
                control.checkpoint()?;
                ensure_source_unchanged(&entry.source_path, entry)?;
                progress.current_path = Some(entry.archive_path.trim_end_matches('/').to_string());
                control.update_progress(progress.clone(), true)?;
                let datetime = entry
                    .modified_at_unix_ms
                    .filter(|_| preserve_times)
                    .and_then(zip_datetime_from_ms);
                let progress_error = Rc::new(RefCell::new(None));
                let progress_error_from_progress = Rc::clone(&progress_error);
                let progress_error_from_checkpoint = Rc::clone(&progress_error);
                let result = write_single_file_stored_zip(
                    &entry.source_path,
                    staging,
                    entry.archive_path.trim_end_matches('/'),
                    entry.size,
                    entry.mode,
                    datetime,
                    |bytes| {
                        progress.processed_bytes = bytes;
                        if let Err(error) = control.update_progress(progress.clone(), false) {
                            *progress_error_from_progress.borrow_mut() = Some(error);
                        }
                    },
                    || {
                        control.checkpoint()?;
                        match progress_error_from_checkpoint.borrow_mut().take() {
                            Some(error) => Err(error),
                            None => Ok(()),
                        }
                    },
                );
                match result {
                    Ok(()) => {
                        progress.completed_entries = 1;
                        progress.processed_bytes = entry.size;
                        control.update_progress(progress, true)?;
                    }
                    Err(StoredZipWriteError::Io { operation, source }) => {
                        let path = match operation {
                            crate::archive::StoredZipIoOperation::ReadSource => &entry.source_path,
                            crate::archive::StoredZipIoOperation::WriteArchive => staging,
                        };
                        return Err(archive_io_error(
                            "archive_io_error",
                            format!("{operation} failed while creating ZIP: {source}"),
                            json!({ "path": path.to_string_lossy() }),
                        ));
                    }
                    Err(StoredZipWriteError::Stopped(error)) => return Err(error),
                }
                return Ok(());
            }
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(staging)
                .map_err(|error| {
                    archive_io_error(
                        "archive_io_error",
                        error.to_string(),
                        json!({ "path": staging.to_string_lossy() }),
                    )
                })?;
            let mut writer = ZipWriter::new(file);
            for entry in &prepared.entries {
                control.checkpoint()?;
                progress.current_path = Some(entry.archive_path.trim_end_matches('/').to_string());
                let datetime = entry
                    .modified_at_unix_ms
                    .filter(|_| preserve_times)
                    .and_then(zip_datetime_from_ms);
                let mut options = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .unix_permissions(entry.mode);
                if let Some(datetime) = datetime {
                    options = options.last_modified_time(datetime);
                }
                match entry.kind {
                    ArchiveEntryKind::Directory => {
                        writer
                            .add_directory(entry.archive_path.trim_end_matches('/'), options)
                            .map_err(|error| {
                                archive_error(
                                    "archive_io_error",
                                    format!("cannot write ZIP directory: {error}"),
                                )
                            })?;
                    }
                    ArchiveEntryKind::File => {
                        ensure_source_unchanged(&entry.source_path, entry)?;
                        writer
                            .start_file(
                                entry.archive_path.trim_end_matches('/'),
                                options.large_file(entry.size >= u32::MAX as u64),
                            )
                            .map_err(|error| {
                                archive_error(
                                    "archive_io_error",
                                    format!("cannot write ZIP entry: {error}"),
                                )
                            })?;
                        let input = File::open(&entry.source_path).map_err(|error| {
                            archive_io_error(
                                "archive_source_unreadable",
                                format!("cannot open source file: {error}"),
                                json!({ "path": entry.source_path.to_string_lossy() }),
                            )
                        })?;
                        copy_with_control(
                            control,
                            input,
                            &mut writer,
                            &mut progress,
                            entry.size,
                            false,
                        )?;
                    }
                }
                progress.completed_entries = progress.completed_entries.saturating_add(1);
                control.update_progress(progress.clone(), false)?;
            }
            control.update_progress(progress, true)?;
            writer.finish().map_err(|error| {
                archive_error(
                    "archive_io_error",
                    format!("cannot finish ZIP archive: {error}"),
                )
            })?;
        }
        ArchiveFormat::TarGz => {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(staging)
                .map_err(|error| {
                    archive_io_error(
                        "archive_io_error",
                        error.to_string(),
                        json!({ "path": staging.to_string_lossy() }),
                    )
                })?;
            let encoder = GzBuilder::new()
                .mtime(0)
                .write(file, Compression::default());
            let mut builder = tar::Builder::new(encoder);
            builder.follow_symlinks(false);
            for entry in &prepared.entries {
                control.checkpoint()?;
                progress.current_path = Some(entry.archive_path.trim_end_matches('/').to_string());
                let mut header = tar::Header::new_gnu();
                header.set_mode(entry.mode);
                let mtime = entry
                    .modified_at_unix_ms
                    .filter(|_| preserve_times)
                    .unwrap_or(0)
                    / 1_000;
                header.set_mtime(mtime);
                match entry.kind {
                    ArchiveEntryKind::Directory => {
                        header.set_size(0);
                        header.set_entry_type(tar::EntryType::Directory);
                        header.set_path(&entry.archive_path).map_err(|error| {
                            archive_error(
                                "archive_path_not_utf8",
                                format!("cannot encode TAR path: {error}"),
                            )
                        })?;
                        header.set_cksum();
                        builder
                            .append_data(&mut header, &entry.archive_path, io::empty())
                            .map_err(|error| {
                                archive_error(
                                    "archive_io_error",
                                    format!("cannot write TAR directory: {error}"),
                                )
                            })?;
                    }
                    ArchiveEntryKind::File => {
                        ensure_source_unchanged(&entry.source_path, entry)?;
                        header.set_size(entry.size);
                        header.set_entry_type(tar::EntryType::Regular);
                        header.set_path(&entry.archive_path).map_err(|error| {
                            archive_error(
                                "archive_path_not_utf8",
                                format!("cannot encode TAR path: {error}"),
                            )
                        })?;
                        header.set_cksum();
                        let input = File::open(&entry.source_path).map_err(|error| {
                            archive_io_error(
                                "archive_source_unreadable",
                                format!("cannot open source file: {error}"),
                                json!({ "path": entry.source_path.to_string_lossy() }),
                            )
                        })?;
                        let mut counted =
                            CountedCopyReader::new(input, control, &mut progress, entry.size);
                        builder
                            .append_data(&mut header, &entry.archive_path, &mut counted)
                            .map_err(|error| {
                                archive_error(
                                    "archive_io_error",
                                    format!("cannot write TAR entry: {error}"),
                                )
                            })?;
                    }
                }
                progress.completed_entries = progress.completed_entries.saturating_add(1);
                control.update_progress(progress.clone(), false)?;
            }
            control.update_progress(progress, true)?;
            let encoder = builder.into_inner().map_err(|error| {
                archive_error(
                    "archive_io_error",
                    format!("cannot finish TAR archive: {error}"),
                )
            })?;
            encoder.finish().map_err(|error| {
                archive_error(
                    "archive_io_error",
                    format!("cannot finish TAR.GZ archive: {error}"),
                )
            })?;
        }
    }
    Ok(())
}

fn ensure_source_unchanged(path: &Path, expected: &ScanEntry) -> Result<(), CoreError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        archive_error(
            "archive_source_changed",
            format!("source changed after scanning: {error}"),
        )
        .with_details(json!({ "path": path.to_string_lossy() }))
    })?;
    if is_link_like(path, &metadata)
        || (expected.kind == ArchiveEntryKind::File && !metadata.is_file())
        || (expected.kind == ArchiveEntryKind::Directory && !metadata.is_dir())
        || (expected.kind == ArchiveEntryKind::File && metadata.len() != expected.size)
    {
        return Err(archive_error(
            "archive_source_changed",
            "source type or size changed after scanning",
        )
        .with_details(json!({
            "path": path.to_string_lossy(),
            "expected_size": expected.size,
            "actual_size": metadata.len(),
        })));
    }
    Ok(())
}

fn copy_with_control(
    control: &OperationControl,
    mut input: impl Read,
    output: &mut impl Write,
    progress: &mut ArchiveProgressSnapshot,
    expected_size: u64,
    count_bytes: bool,
) -> Result<(), CoreError> {
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    let mut copied = 0u64;
    loop {
        control.checkpoint()?;
        let read = input.read(&mut buffer).map_err(|error| {
            archive_io_error(
                "archive_source_unreadable",
                format!("cannot read source: {error}"),
                Value::Null,
            )
        })?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read]).map_err(|error| {
            archive_io_error(
                "archive_io_error",
                format!("cannot write archive data: {error}"),
                Value::Null,
            )
        })?;
        copied = copied.saturating_add(read as u64);
        if count_bytes {
            progress.processed_bytes = progress.processed_bytes.saturating_add(read as u64);
        }
        control.update_progress(progress.clone(), false)?;
    }
    if copied != expected_size {
        return Err(archive_error(
            "archive_source_changed",
            "source file size changed while archiving",
        )
        .with_details(json!({ "expected_size": expected_size, "actual_size": copied })));
    }
    if !count_bytes {
        progress.processed_bytes = progress.processed_bytes.saturating_add(copied);
    }
    Ok(())
}

struct CountedCopyReader<'a, R> {
    inner: R,
    control: &'a OperationControl,
    progress: &'a mut ArchiveProgressSnapshot,
    copied: u64,
}

impl<'a, R> CountedCopyReader<'a, R> {
    fn new(
        inner: R,
        control: &'a OperationControl,
        progress: &'a mut ArchiveProgressSnapshot,
        _expected: u64,
    ) -> Self {
        Self {
            inner,
            control,
            progress,
            copied: 0,
        }
    }
}

impl<R: Read> Read for CountedCopyReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.control
            .checkpoint()
            .map_err(|error| io::Error::other(error.message.clone()))?;
        let read = self.inner.read(buffer)?;
        if read > 0 {
            self.copied = self.copied.saturating_add(read as u64);
            self.progress.processed_bytes =
                self.progress.processed_bytes.saturating_add(read as u64);
            let _ = self.control.update_progress(self.progress.clone(), false);
        }
        Ok(read)
    }
}

fn publish_archive_file(
    staging: &Path,
    destination: &Path,
    overwrite: OverwritePolicy,
    operation_id: &str,
) -> Result<(), CoreError> {
    let exists = fs::symlink_metadata(destination).is_ok();
    match (exists, overwrite) {
        (false, _) | (true, OverwritePolicy::Unique) => {
            fs::rename(staging, destination).map_err(|error| {
                archive_io_error(
                    "archive_io_error",
                    format!("cannot publish archive: {error}"),
                    json!({ "path": destination.to_string_lossy() }),
                )
            })
        }
        (true, OverwritePolicy::Fail) => Err(destination_conflict(destination)),
        (true, OverwritePolicy::Replace) => {
            let backup = backup_path(destination, operation_id);
            fs::rename(destination, &backup).map_err(|error| {
                archive_io_error(
                    "archive_destination_locked",
                    format!("cannot move existing archive aside: {error}"),
                    json!({ "path": destination.to_string_lossy() }),
                )
            })?;
            match fs::rename(staging, destination) {
                Ok(()) => {
                    let _ = remove_path_if_exists(&backup);
                    Ok(())
                }
                Err(error) => {
                    let _ = fs::rename(&backup, destination);
                    Err(archive_io_error(
                        "archive_io_error",
                        format!("cannot publish replacement archive: {error}"),
                        json!({ "path": destination.to_string_lossy() }),
                    ))
                }
            }
        }
    }
}

fn backup_path(path: &Path, operation_id: &str) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    parent.join(format!(".{name}.kite-{operation_id}.backup"))
}

struct PreparedExtract {
    source: PathBuf,
    format: ArchiveFormat,
    destination: PathBuf,
    staging: PathBuf,
    entries: Vec<ArchiveEntryMeta>,
    mode: ExtractDestinationMode,
    overwrite: OverwritePolicy,
    preserve_times: bool,
}

fn run_extract(
    control: &OperationControl,
    request: ExtractRequest,
) -> Result<(Value, Vec<Value>), CoreError> {
    let operation = &control.operation;
    operation.set_phase(OperationPhase::Validating)?;
    control.checkpoint()?;
    let source = resolve_existing_file(Path::new(&request.source), "archive_source_not_file")?;
    let format = resolve_format(request.format, &source)?;
    operation.set_phase(OperationPhase::Scanning)?;
    let scanned = scan_archive(control, &source, format, request.limits)?;
    control.checkpoint()?;
    let destination = resolve_extract_destination(&request, &source, &scanned.entries)?;
    validate_extract_destination(&destination, request.destination_mode)?;
    preflight_explicit_destination(
        &destination,
        request.destination_mode,
        &scanned.entries,
        request.overwrite,
    )?;
    let staging = extract_staging_path(&destination, &operation.operation_id)?;
    operation.set_staging_paths(vec![staging.to_string_lossy().to_string()])?;
    fs::create_dir(&staging).map_err(|error| {
        archive_io_error(
            "archive_io_error",
            format!("cannot create extraction staging directory: {error}"),
            json!({ "path": staging.to_string_lossy() }),
        )
    })?;
    let prepared = PreparedExtract {
        source,
        format,
        destination,
        staging,
        entries: scanned.entries,
        mode: request.destination_mode,
        overwrite: request.overwrite,
        preserve_times: request.preserve_times,
    };

    operation.set_phase(OperationPhase::Working)?;
    let (mut created_directories, extracted_files, extracted_bytes) =
        extract_to_staging(control, &prepared)?;
    control.checkpoint()?;
    operation.set_phase(OperationPhase::Finalizing)?;
    validate_extracted_staging(control, &prepared)?;
    control.checkpoint()?;
    operation.set_phase(OperationPhase::Committing)?;
    let replaced_files = commit_extracted_tree(control, &prepared)?;
    created_directories = created_directories.max(
        prepared
            .entries
            .iter()
            .filter(|entry| entry.kind == ArchiveEntryKind::Directory)
            .count(),
    );
    Ok((
        json!({
            "source": prepared.source.to_string_lossy(),
            "destination_directory": prepared.destination.to_string_lossy(),
            "format": format_name(prepared.format),
            "created_directories": created_directories,
            "extracted_files": extracted_files,
            "extracted_bytes": extracted_bytes,
            "replaced_files": replaced_files,
            "preserved_unrelated_files": prepared.mode == ExtractDestinationMode::ExplicitDirectory,
        }),
        Vec::new(),
    ))
}

fn resolve_extract_destination(
    request: &ExtractRequest,
    source: &Path,
    _entries: &[ArchiveEntryMeta],
) -> Result<PathBuf, CoreError> {
    match request.destination_mode {
        ExtractDestinationMode::AutoFolder => {
            let parent = source.parent().ok_or_else(|| {
                archive_error(
                    "archive_destination_invalid",
                    "archive source has no parent directory",
                )
            })?;
            let name = archive_stem(
                source,
                request
                    .format
                    .or_else(|| crate::archive::format_for_path(source)),
            )?;
            let name = name.trim_end_matches(['.', ' ']);
            let name = if name.is_empty() { "archive" } else { name };
            let candidate = parent.join(name);
            match request.overwrite {
                OverwritePolicy::Fail => {
                    if fs::symlink_metadata(&candidate).is_ok() {
                        Err(destination_conflict(&candidate))
                    } else {
                        Ok(candidate)
                    }
                }
                OverwritePolicy::Unique => Ok(unique_extract_directory(&candidate)),
                OverwritePolicy::Replace => Ok(candidate),
            }
        }
        ExtractDestinationMode::ExplicitDirectory => {
            if request.overwrite == OverwritePolicy::Unique {
                return Err(CoreError::invalid_args(
                    "overwrite=unique is only valid with destination_mode=auto_folder",
                ));
            }
            absolute_path(Path::new(
                request
                    .destination_directory
                    .as_deref()
                    .expect("destination validated by ExtractRequest::parse"),
            ))
        }
    }
}

fn archive_stem(path: &Path, format: Option<ArchiveFormat>) -> Result<String, CoreError> {
    let name = path
        .file_name()
        .ok_or_else(|| {
            archive_error(
                "archive_destination_invalid",
                "archive source has no filename",
            )
        })?
        .to_string_lossy()
        .to_string();
    let lower = name.to_ascii_lowercase();
    let suffixes: &[&str] = match format {
        Some(ArchiveFormat::Zip) => &[".zip"],
        Some(ArchiveFormat::TarGz) => &[".tar.gz", ".tgz"],
        None => &[".zip", ".tar.gz", ".tgz"],
    };
    for suffix in suffixes {
        if lower.ends_with(suffix) {
            return Ok(name[..name.len() - suffix.len()].to_string());
        }
    }
    Err(archive_error(
        "archive_format_mismatch",
        "cannot derive an automatic extraction folder from the archive name",
    ))
}

fn unique_extract_directory(path: &Path) -> PathBuf {
    if fs::symlink_metadata(path).is_err() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for index in 1u64.. {
        let candidate = parent.join(format!("{name} ({index})"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!("unique extraction folder counter is unbounded")
}

fn validate_extract_destination(
    destination: &Path,
    mode: ExtractDestinationMode,
) -> Result<(), CoreError> {
    if let Ok(metadata) = fs::symlink_metadata(destination) {
        if is_link_like(destination, &metadata) {
            return Err(archive_error(
                "archive_destination_unsafe",
                "extraction destination may not be a symbolic link, junction, or reparse point",
            )
            .with_details(json!({ "path": destination.to_string_lossy() })));
        }
        if !metadata.is_dir() {
            return Err(archive_error(
                "archive_destination_invalid",
                "extraction destination must be a directory",
            )
            .with_details(json!({ "path": destination.to_string_lossy() })));
        }
    }
    if mode == ExtractDestinationMode::ExplicitDirectory {
        let parent = destination.parent().ok_or_else(|| {
            archive_error(
                "archive_destination_invalid",
                "explicit extraction destination has no parent directory",
            )
        })?;
        ensure_no_link_ancestors(parent)?;
    }
    Ok(())
}

fn preflight_explicit_destination(
    destination: &Path,
    mode: ExtractDestinationMode,
    entries: &[ArchiveEntryMeta],
    overwrite: OverwritePolicy,
) -> Result<(), CoreError> {
    if mode != ExtractDestinationMode::ExplicitDirectory {
        return Ok(());
    }
    for entry in entries {
        let relative = entry.path.trim_end_matches('/');
        let target = destination.join(relative);
        ensure_target_parents_safe(destination, relative)?;
        if let Ok(metadata) = fs::symlink_metadata(&target) {
            if is_link_like(&target, &metadata) {
                return Err(archive_error(
                    "archive_destination_unsafe",
                    "extraction target traverses an existing link",
                )
                .with_details(json!({ "entry_path": entry.path })));
            }
            match entry.kind {
                ArchiveEntryKind::File if metadata.is_dir() => {
                    return Err(destination_conflict(&target));
                }
                ArchiveEntryKind::Directory if !metadata.is_dir() => {
                    return Err(destination_conflict(&target));
                }
                ArchiveEntryKind::File if overwrite == OverwritePolicy::Fail => {
                    return Err(destination_conflict(&target));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn ensure_target_parents_safe(root: &Path, relative: &str) -> Result<(), CoreError> {
    let mut current = root.to_path_buf();
    for component in Path::new(relative).components() {
        if let Component::Normal(value) = component {
            current.push(value);
            if let Ok(metadata) = fs::symlink_metadata(&current)
                && is_link_like(&current, &metadata)
            {
                return Err(archive_error(
                    "archive_destination_unsafe",
                    "extraction destination contains a link in the target path",
                )
                .with_details(json!({ "path": current.to_string_lossy() })));
            }
        }
    }
    Ok(())
}

fn ensure_no_link_ancestors(path: &Path) -> Result<(), CoreError> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        if let Ok(metadata) = fs::symlink_metadata(&current)
            && is_link_like(&current, &metadata)
        {
            return Err(archive_error(
                "archive_destination_unsafe",
                "destination path contains a symbolic link, junction, or reparse point",
            )
            .with_details(json!({ "path": current.to_string_lossy() })));
        }
    }
    Ok(())
}

fn extract_staging_path(destination: &Path, operation_id: &str) -> Result<PathBuf, CoreError> {
    let parent = destination.parent().ok_or_else(|| {
        archive_error(
            "archive_destination_invalid",
            "extraction destination has no parent directory",
        )
    })?;
    fs::create_dir_all(parent).map_err(|error| {
        archive_io_error(
            "archive_destination_invalid",
            format!("cannot create extraction parent directory: {error}"),
            json!({ "path": parent.to_string_lossy() }),
        )
    })?;
    let name = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let path = parent.join(format!(".{name}.kite-{operation_id}.extract"));
    if fs::symlink_metadata(&path).is_ok() {
        return Err(archive_io_error(
            "archive_io_error",
            "Kite extraction staging path already exists",
            json!({ "path": path.to_string_lossy() }),
        ));
    }
    Ok(path)
}

fn extract_to_staging(
    control: &OperationControl,
    prepared: &PreparedExtract,
) -> Result<(usize, usize, u64), CoreError> {
    let total_entries = prepared.entries.len() as u64;
    let total_bytes = prepared
        .entries
        .iter()
        .filter(|entry| entry.kind == ArchiveEntryKind::File)
        .fold(0u64, |total, entry| total.saturating_add(entry.size));
    let mut progress = ArchiveProgressSnapshot {
        completed_entries: 0,
        total_entries: Some(total_entries),
        processed_bytes: 0,
        total_bytes: Some(total_bytes),
        bytes_unit: "extracted_payload",
        current_path: None,
        indeterminate: false,
    };
    control.update_progress(progress.clone(), true)?;
    let mut created_directories = 0usize;
    let mut extracted_files = 0usize;
    match prepared.format {
        ArchiveFormat::Zip => {
            let file = File::open(&prepared.source).map_err(|error| {
                archive_io_error(
                    "archive_source_unreadable",
                    error.to_string(),
                    json!({ "path": prepared.source.to_string_lossy() }),
                )
            })?;
            let mut archive = ZipArchive::new(file).map_err(|error| {
                archive_error(
                    "archive_corrupt",
                    format!("cannot reopen ZIP archive: {error}"),
                )
            })?;
            for entry_meta in &prepared.entries {
                control.checkpoint()?;
                let mut entry = archive.by_index(entry_meta.index).map_err(|error| {
                    archive_error("archive_corrupt", format!("cannot read ZIP entry: {error}"))
                })?;
                let target = prepared.staging.join(entry_meta.path.trim_end_matches('/'));
                progress.current_path = Some(entry_meta.path.trim_end_matches('/').to_string());
                match entry_meta.kind {
                    ArchiveEntryKind::Directory => {
                        fs::create_dir_all(&target).map_err(|error| {
                            archive_io_error(
                                "archive_io_error",
                                format!("cannot create extracted directory: {error}"),
                                json!({ "path": target.to_string_lossy() }),
                            )
                        })?;
                        created_directories = created_directories.saturating_add(1);
                        apply_extracted_metadata(
                            &target,
                            entry_meta,
                            prepared.preserve_times,
                            true,
                        )?;
                    }
                    ArchiveEntryKind::File => {
                        if let Some(parent) = target.parent() {
                            fs::create_dir_all(parent).map_err(|error| {
                                archive_io_error(
                                    "archive_io_error",
                                    format!("cannot create extracted parent: {error}"),
                                    json!({ "path": parent.to_string_lossy() }),
                                )
                            })?;
                        }
                        let mut output = OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&target)
                            .map_err(|error| {
                                archive_io_error(
                                    "archive_io_error",
                                    format!("cannot create extracted file: {error}"),
                                    json!({ "path": target.to_string_lossy() }),
                                )
                            })?;
                        copy_with_control(
                            control,
                            &mut entry,
                            &mut output,
                            &mut progress,
                            entry_meta.size,
                            true,
                        )?;
                        output.sync_all().map_err(|error| {
                            archive_io_error("archive_io_error", error.to_string(), Value::Null)
                        })?;
                        apply_extracted_metadata(
                            &target,
                            entry_meta,
                            prepared.preserve_times,
                            false,
                        )?;
                        extracted_files = extracted_files.saturating_add(1);
                    }
                }
                progress.completed_entries = progress.completed_entries.saturating_add(1);
                control.update_progress(progress.clone(), false)?;
            }
        }
        ArchiveFormat::TarGz => {
            let file = File::open(&prepared.source).map_err(|error| {
                archive_io_error(
                    "archive_source_unreadable",
                    error.to_string(),
                    json!({ "path": prepared.source.to_string_lossy() }),
                )
            })?;
            let mut archive = tar::Archive::new(GzDecoder::new(file));
            let raw_entries = archive.entries().map_err(|error| {
                archive_error(
                    "archive_corrupt",
                    format!("cannot reopen TAR.GZ archive: {error}"),
                )
            })?;
            for (index, item) in raw_entries.enumerate() {
                control.checkpoint()?;
                let mut entry = item.map_err(|error| {
                    archive_error(
                        "archive_corrupt",
                        format!("cannot read TAR.GZ entry: {error}"),
                    )
                })?;
                let entry_meta = prepared.entries.get(index).ok_or_else(|| {
                    archive_error(
                        "archive_source_changed",
                        "TAR.GZ entry count changed after validation",
                    )
                })?;
                let target = prepared.staging.join(entry_meta.path.trim_end_matches('/'));
                progress.current_path = Some(entry_meta.path.trim_end_matches('/').to_string());
                match entry_meta.kind {
                    ArchiveEntryKind::Directory => {
                        fs::create_dir_all(&target).map_err(|error| {
                            archive_io_error(
                                "archive_io_error",
                                format!("cannot create extracted directory: {error}"),
                                json!({ "path": target.to_string_lossy() }),
                            )
                        })?;
                        created_directories = created_directories.saturating_add(1);
                        apply_extracted_metadata(
                            &target,
                            entry_meta,
                            prepared.preserve_times,
                            true,
                        )?;
                    }
                    ArchiveEntryKind::File => {
                        if let Some(parent) = target.parent() {
                            fs::create_dir_all(parent).map_err(|error| {
                                archive_io_error(
                                    "archive_io_error",
                                    format!("cannot create extracted parent: {error}"),
                                    json!({ "path": parent.to_string_lossy() }),
                                )
                            })?;
                        }
                        let mut output = OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&target)
                            .map_err(|error| {
                                archive_io_error(
                                    "archive_io_error",
                                    format!("cannot create extracted file: {error}"),
                                    json!({ "path": target.to_string_lossy() }),
                                )
                            })?;
                        copy_with_control(
                            control,
                            &mut entry,
                            &mut output,
                            &mut progress,
                            entry_meta.size,
                            true,
                        )?;
                        output.sync_all().map_err(|error| {
                            archive_io_error("archive_io_error", error.to_string(), Value::Null)
                        })?;
                        apply_extracted_metadata(
                            &target,
                            entry_meta,
                            prepared.preserve_times,
                            false,
                        )?;
                        extracted_files = extracted_files.saturating_add(1);
                    }
                }
                progress.completed_entries = progress.completed_entries.saturating_add(1);
                control.update_progress(progress.clone(), false)?;
            }
        }
    }
    control.update_progress(progress, true)?;
    Ok((created_directories, extracted_files, total_bytes))
}

fn apply_extracted_metadata(
    path: &Path,
    entry: &ArchiveEntryMeta,
    preserve_times: bool,
    is_directory: bool,
) -> Result<(), CoreError> {
    #[cfg(unix)]
    if let Some(mode) = entry.unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let permissions = fs::Permissions::from_mode(mode & 0o777);
        fs::set_permissions(path, permissions).map_err(|error| {
            archive_io_error(
                "archive_io_error",
                format!("cannot set extracted permissions: {error}"),
                json!({ "path": path.to_string_lossy() }),
            )
        })?;
    }
    if preserve_times && let Some(modified) = entry.modified_at_unix_ms {
        let time = UNIX_EPOCH + Duration::from_millis(modified);
        let file = if is_directory {
            fs::File::open(path)
        } else {
            OpenOptions::new().read(true).write(true).open(path)
        };
        if let Ok(file) = file {
            let mut times = fs::FileTimes::new().set_accessed(time);
            times = times.set_modified(time);
            let _ = file.set_times(times);
        }
    }
    Ok(())
}

fn commit_extracted_tree(
    control: &OperationControl,
    prepared: &PreparedExtract,
) -> Result<usize, CoreError> {
    match prepared.mode {
        ExtractDestinationMode::AutoFolder => {
            publish_extract_directory(
                &prepared.staging,
                &prepared.destination,
                prepared.overwrite,
                &control.operation.operation_id,
            )?;
            Ok(0)
        }
        ExtractDestinationMode::ExplicitDirectory => commit_explicit_tree(control, prepared),
    }
}

fn publish_extract_directory(
    staging: &Path,
    destination: &Path,
    overwrite: OverwritePolicy,
    operation_id: &str,
) -> Result<(), CoreError> {
    let exists = fs::symlink_metadata(destination).is_ok();
    match (exists, overwrite) {
        (false, _) | (true, OverwritePolicy::Unique) => {
            fs::rename(staging, destination).map_err(|error| {
                archive_io_error(
                    "archive_io_error",
                    format!("cannot publish extracted directory: {error}"),
                    json!({ "path": destination.to_string_lossy() }),
                )
            })
        }
        (true, OverwritePolicy::Fail) => Err(destination_conflict(destination)),
        (true, OverwritePolicy::Replace) => {
            let backup = backup_path(destination, operation_id);
            fs::rename(destination, &backup).map_err(|error| {
                archive_io_error(
                    "archive_destination_locked",
                    format!("cannot move existing extraction directory aside: {error}"),
                    json!({ "path": destination.to_string_lossy() }),
                )
            })?;
            match fs::rename(staging, destination) {
                Ok(()) => {
                    let _ = remove_path_if_exists(&backup);
                    Ok(())
                }
                Err(error) => {
                    let _ = fs::rename(&backup, destination);
                    Err(archive_io_error(
                        "archive_io_error",
                        format!("cannot publish extracted directory: {error}"),
                        json!({ "path": destination.to_string_lossy() }),
                    ))
                }
            }
        }
    }
}

fn commit_explicit_tree(
    control: &OperationControl,
    prepared: &PreparedExtract,
) -> Result<usize, CoreError> {
    fs::create_dir_all(&prepared.destination).map_err(|error| {
        archive_io_error(
            "archive_destination_invalid",
            format!("cannot create explicit extraction destination: {error}"),
            json!({ "path": prepared.destination.to_string_lossy() }),
        )
    })?;
    let mut replaced_files = 0usize;
    for entry in &prepared.entries {
        control.checkpoint()?;
        let relative = entry.path.trim_end_matches('/');
        let source = prepared.staging.join(relative);
        let target = prepared.destination.join(relative);
        ensure_target_parents_safe(&prepared.destination, relative)?;
        match entry.kind {
            ArchiveEntryKind::Directory => {
                fs::create_dir_all(&target).map_err(|error| {
                    archive_io_error(
                        "archive_io_error",
                        format!("cannot create destination directory: {error}"),
                        json!({ "path": target.to_string_lossy() }),
                    )
                })?;
            }
            ArchiveEntryKind::File => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|error| {
                        archive_io_error(
                            "archive_io_error",
                            format!("cannot create destination parent: {error}"),
                            json!({ "path": parent.to_string_lossy() }),
                        )
                    })?;
                }
                if fs::symlink_metadata(&target).is_ok() {
                    if prepared.overwrite != OverwritePolicy::Replace {
                        return Err(destination_conflict(&target));
                    }
                    let backup = backup_path(&target, &control.operation.operation_id);
                    fs::rename(&target, &backup).map_err(|error| {
                        archive_io_error(
                            "archive_destination_locked",
                            format!("cannot replace existing file: {error}"),
                            json!({ "path": target.to_string_lossy() }),
                        )
                    })?;
                    match fs::rename(&source, &target) {
                        Ok(()) => {
                            let _ = remove_path_if_exists(&backup);
                            replaced_files = replaced_files.saturating_add(1);
                        }
                        Err(error) => {
                            let _ = fs::rename(&backup, &target);
                            return Err(archive_io_error(
                                "archive_io_error",
                                format!("cannot commit extracted file: {error}"),
                                json!({ "path": target.to_string_lossy() }),
                            ));
                        }
                    }
                } else {
                    fs::rename(&source, &target).map_err(|error| {
                        archive_io_error(
                            "archive_io_error",
                            format!("cannot commit extracted file: {error}"),
                            json!({ "path": target.to_string_lossy() }),
                        )
                    })?;
                }
            }
        }
        control
            .operation
            .push_committed_path(relative.to_string())?;
    }
    remove_path_if_exists(&prepared.staging).map_err(|error| {
        archive_io_error(
            "archive_cleanup_failed",
            format!("cannot remove extraction staging directory: {error}"),
            json!({ "path": prepared.staging.to_string_lossy() }),
        )
    })?;
    Ok(replaced_files)
}

fn validate_extracted_staging(
    control: &OperationControl,
    prepared: &PreparedExtract,
) -> Result<(), CoreError> {
    for entry in &prepared.entries {
        control.checkpoint()?;
        let path = prepared.staging.join(entry.path.trim_end_matches('/'));
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            archive_io_error(
                "archive_io_error",
                format!("extracted staging entry is missing: {error}"),
                json!({ "entry_path": entry.path }),
            )
        })?;
        if is_link_like(&path, &metadata) {
            return Err(archive_error(
                "archive_destination_unsafe",
                "extracted staging tree contains a link",
            )
            .with_details(json!({ "entry_path": entry.path })));
        }
        match entry.kind {
            ArchiveEntryKind::Directory if !metadata.is_dir() => {
                return Err(archive_error(
                    "archive_corrupt",
                    "extracted staging directory has the wrong type",
                )
                .with_details(json!({ "entry_path": entry.path })));
            }
            ArchiveEntryKind::File if !metadata.is_file() || metadata.len() != entry.size => {
                return Err(archive_error(
                    "archive_corrupt",
                    "extracted staging file does not match the validated archive entry",
                )
                .with_details(json!({
                    "entry_path": entry.path,
                    "expected_size": entry.size,
                    "actual_size": metadata.len(),
                })));
            }
            _ => {}
        }
    }
    Ok(())
}

fn ensure_allowed_keys(
    arguments: &Map<String, Value>,
    allowed: &[&str],
    tool: &str,
) -> Result<(), CoreError> {
    if let Some(key) = arguments
        .keys()
        .find(|key| !allowed.iter().any(|allowed| allowed == key))
    {
        return Err(CoreError::invalid_args(format!(
            "{tool} does not accept argument {key}"
        )));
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
        Some(_) => Err(CoreError::invalid_args(format!(
            "{key} must be a string or null"
        ))),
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

fn optional_wait_ms(arguments: &Map<String, Value>, default: u64) -> Result<u64, CoreError> {
    let wait_ms = optional_u64(arguments, "wait_ms")?.unwrap_or(default);
    if wait_ms > MAX_WAIT_MS {
        return Err(CoreError::invalid_args(
            "wait_ms must be an integer from 0 to 30000",
        ));
    }
    Ok(wait_ms)
}

fn optional_operation_timeout_ms(
    arguments: &Map<String, Value>,
    default: u64,
) -> Result<u64, CoreError> {
    let timeout = optional_u64(arguments, "operation_timeout_ms")?.unwrap_or(default);
    if !(1..=MAX_OPERATION_TIMEOUT_MS).contains(&timeout) {
        return Err(CoreError::invalid_args(
            "operation_timeout_ms must be an integer from 1 to 604800000",
        ));
    }
    Ok(timeout)
}

fn required_string_array(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, CoreError> {
    let values = arguments
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::invalid_args(format!("{key} must be an array of strings")))?;
    if values.is_empty() {
        return Err(CoreError::invalid_args(format!("{key} must not be empty")));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    CoreError::invalid_args(format!("{key} entries must be non-empty strings"))
                })
        })
        .collect()
}

fn optional_contract_format(
    arguments: &Map<String, Value>,
) -> Result<Option<ArchiveFormat>, CoreError> {
    match optional_string(arguments, "format")? {
        None | Some("") => Ok(None),
        Some("zip") => Ok(Some(ArchiveFormat::Zip)),
        Some("tar_gz") => Ok(Some(ArchiveFormat::TarGz)),
        Some(value) => Err(CoreError::invalid_args(format!(
            "format must be zip or tar_gz; got {value}"
        ))),
    }
}

fn required_contract_format(arguments: &Map<String, Value>) -> Result<ArchiveFormat, CoreError> {
    optional_contract_format(arguments)?
        .ok_or_else(|| CoreError::invalid_args("format is required and must be zip or tar_gz"))
}

fn format_name(format: ArchiveFormat) -> &'static str {
    match format {
        ArchiveFormat::Zip => "zip",
        ArchiveFormat::TarGz => "tar_gz",
    }
}

fn canonical_json(value: Value) -> Value {
    match value {
        Value::Array(values) => Value::Array(values.into_iter().map(canonical_json).collect()),
        Value::Object(values) => {
            let sorted = values
                .into_iter()
                .map(|(key, value)| (key, canonical_json(value)))
                .collect::<BTreeMap<_, _>>();
            Value::Object(sorted.into_iter().collect())
        }
        value => value,
    }
}

fn archive_io_error(code: &str, message: impl Into<String>, details: Value) -> CoreError {
    let error = archive_error(code, message);
    if details.is_null() {
        error
    } else {
        error.with_details(details)
    }
}

fn limit_error(limit: &str, actual: u64, maximum: u64, entry_path: Option<&str>) -> CoreError {
    let mut details = json!({
        "limit": limit,
        "actual": actual,
        "maximum": maximum,
    });
    if let Some(entry_path) = entry_path
        && let Some(object) = details.as_object_mut()
    {
        object.insert("entry_path".to_string(), json!(entry_path));
    }
    archive_error(
        "archive_limit_exceeded",
        format!("archive limit {limit} exceeded"),
    )
    .with_details(details)
}

fn archive_error(code: &str, message: impl Into<String>) -> CoreError {
    let (kind, retryable, recovery) = match code {
        "archive_internal_error" => (
            CoreErrorKind::Internal,
            false,
            "Collect trace_id and operation_id and report the implementation defect.",
        ),
        "read_only_mode" => (
            CoreErrorKind::Forbidden,
            false,
            "Obtain write authorization and retry without read-only mode.",
        ),
        "confirmation_required" => (
            CoreErrorKind::Forbidden,
            false,
            "Ask the user to confirm, then retry with confirmed=true.",
        ),
        "idempotency_conflict" => (
            CoreErrorKind::Conflict,
            false,
            "Use a new idempotency key or repeat the exact original request.",
        ),
        "archive_source_not_found" => (
            CoreErrorKind::NotFound,
            false,
            "Choose an existing source path.",
        ),
        "archive_source_unreadable" => (
            CoreErrorKind::Forbidden,
            false,
            "Check read permissions, locks, and cloud placeholder state.",
        ),
        "archive_source_layout_invalid"
        | "archive_source_name_collision"
        | "archive_source_root_unsupported"
        | "archive_source_not_file"
        | "archive_format_unsupported"
        | "archive_format_mismatch"
        | "archive_destination_invalid"
        | "archive_destination_inside_source"
        | "archive_destination_unsafe"
        | "archive_unsafe_path"
        | "archive_path_collision"
        | "archive_symlink_unsupported"
        | "archive_path_encoding_unsupported"
        | "archive_path_not_utf8"
        | "archive_duplicate_entry"
        | "archive_entry_unsupported"
        | "archive_encrypted_unsupported"
        | "archive_corrupt"
        | "archive_limit_exceeded" => (
            CoreErrorKind::InvalidInput,
            false,
            "Correct the source, archive content, or requested arguments and retry.",
        ),
        "archive_source_changed"
        | "archive_destination_conflict"
        | "archive_destination_locked" => (
            CoreErrorKind::Conflict,
            true,
            "Wait for the conflicting resource to stabilize or choose another target.",
        ),
        "archive_cursor_stale" => (
            CoreErrorKind::Conflict,
            true,
            "Discard the cursor and restart listing from the current archive.",
        ),
        "archive_operation_not_found" => (
            CoreErrorKind::NotFound,
            false,
            "Check operation_id; operations do not persist across Core processes.",
        ),
        "archive_io_error" | "archive_cleanup_failed" => (
            CoreErrorKind::External,
            true,
            "Check disk space, permissions, and paths, then retry.",
        ),
        "archive_partial_commit" => (
            CoreErrorKind::External,
            false,
            "Inspect committed_paths and finish recovery with replace or a new destination.",
        ),
        "archive_timeout" => (
            CoreErrorKind::Timeout,
            true,
            "Increase operation_timeout_ms or split the work and retry.",
        ),
        "archive_cancelled" => (
            CoreErrorKind::Cancelled,
            true,
            "Check partial paths, then restart the work with a new idempotency key.",
        ),
        _ => (
            CoreErrorKind::InvalidInput,
            false,
            "Correct the archive request and retry.",
        ),
    };
    CoreError::new(code, message)
        .with_kind(kind)
        .retryable(retryable)
        .with_recovery(recovery)
}

fn is_link_like(path: &Path, metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    let _ = path;
    false
}

fn file_mode(metadata: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        if metadata.is_dir() { 0o755 } else { 0o644 }
    }
}

fn maybe_mode_limits(metadata: &fs::Metadata, archive_path: &str) -> Result<(), CoreError> {
    if metadata.file_type().is_symlink() {
        return Err(archive_error(
            "archive_symlink_unsupported",
            "source tree contains a symbolic link",
        )
        .with_details(json!({ "entry_path": archive_path })));
    }
    Ok(())
}

fn is_hidden_path(path: &Path, file_type: std::fs::FileType) -> bool {
    let name_hidden = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'));
    if name_hidden {
        return true;
    }
    let _ = file_type;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        if let Ok(metadata) = fs::symlink_metadata(path) {
            return metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0;
        }
    }
    false
}

fn remove_path_if_exists(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir_all(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
