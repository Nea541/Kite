//! UI-independent Git/SVN capabilities with a process-scoped operation registry.
//!
//! The module owns repository discovery, command execution, non-interactive
//! environment, path scoping, status/diff/history projection, operation
//! snapshots, progress events, cooperative cancellation, and stable errors.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::core_api::{CoreError, CoreErrorKind};
use crate::diff::{DiffEndpoint as DomainDiffEndpoint, GitDiffRequest as DomainGitDiffRequest};
use crate::git::GitOperationAction;
use crate::git_branches::{GitDirtyPolicy, GitRefKind, compare_branches, git_branch_snapshot};
use crate::git_ops::{
    GitResetMode, GitStashSaveOptions, git_cherry_pick, git_cherry_pick_abort,
    git_cherry_pick_continue, git_cherry_pick_skip, git_operation_status, git_reset, git_revert,
    git_revert_abort, git_revert_continue, git_stash_apply, git_stash_branch, git_stash_clear,
    git_stash_diff, git_stash_drop, git_stash_list, git_stash_pop, git_stash_save,
};
use crate::git_rebase::{self, GitRebaseSpec, GitRebaseState};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SCHEMA_VERSION: u64 = 1;
const MAX_STATUS_WAIT_MS: u64 = 30_000;
const OPERATION_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_EVENTS: usize = 1_024;
const MAX_COMMAND_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_ERROR_OUTPUT_BYTES: usize = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const READ_POLL_INTERVAL: Duration = Duration::from_millis(2);
const DEFAULT_DIFF_MAX_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_DIFF_MAX_LINES: u64 = 20_000;
const DEFAULT_HISTORY_LIMIT: u64 = 200;
const MAX_HISTORY_LIMIT: u64 = 1_000;
const MAX_OPERATION_TIMEOUT_MS: u64 = 24 * 60 * 60 * 1_000;

static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VcsKind {
    Git,
    Svn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationState {
    Queued,
    Running,
    Cancelling,
    Succeeded,
    Partial,
    Failed,
    Cancelled,
    TimedOut,
}

impl OperationState {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Partial | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationPhase {
    Queued,
    Preparing,
    Discovering,
    Validating,
    CheckingOut,
    Reading,
    Comparing,
    Graphing,
    Scanning,
    Staging,
    Unstaging,
    Committing,
    Fetching,
    Pulling,
    Merging,
    Rebasing,
    Pushing,
    Cleaning,
    Updating,
    Reverting,
    Locking,
    Unlocking,
    Finalizing,
    Cleanup,
}

impl OperationPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Preparing => "preparing",
            Self::Discovering => "discovering",
            Self::Validating => "validating",
            Self::CheckingOut => "checking_out",
            Self::Reading => "reading",
            Self::Comparing => "comparing",
            Self::Graphing => "graphing",
            Self::Scanning => "scanning",
            Self::Staging => "staging",
            Self::Unstaging => "unstaging",
            Self::Committing => "committing",
            Self::Fetching => "fetching",
            Self::Pulling => "pulling",
            Self::Merging => "merging",
            Self::Rebasing => "rebasing",
            Self::Pushing => "pushing",
            Self::Cleaning => "cleaning",
            Self::Updating => "updating",
            Self::Reverting => "reverting",
            Self::Locking => "locking",
            Self::Unlocking => "unlocking",
            Self::Finalizing => "finalizing",
            Self::Cleanup => "cleanup",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
struct OperationProgress {
    completed_units: Option<u64>,
    total_units: Option<u64>,
    unit: Option<String>,
    processed_bytes: Option<u64>,
    total_bytes: Option<u64>,
    current_step: Option<String>,
    current_path: Option<String>,
    indeterminate: bool,
    percent: Option<f64>,
}

#[derive(Clone, Debug, Default)]
struct OperationRecovery {
    kind: String,
    safe_to_retry: bool,
    resume_supported: bool,
    requires_manual_action: bool,
    operation_phase_hint: Option<String>,
}

impl OperationRecovery {
    fn request_scoped() -> Self {
        Self {
            kind: "retry".into(),
            safe_to_retry: false,
            resume_supported: false,
            requires_manual_action: false,
            operation_phase_hint: None,
        }
    }
    fn refresh_status() -> Self {
        Self {
            kind: "refresh_status".into(),
            safe_to_retry: true,
            resume_supported: false,
            requires_manual_action: false,
            operation_phase_hint: Some("status".into()),
        }
    }
    fn retry(safe_to_retry: bool) -> Self {
        Self {
            kind: "retry".into(),
            safe_to_retry,
            resume_supported: false,
            requires_manual_action: false,
            operation_phase_hint: None,
        }
    }
    fn inspect_partial() -> Self {
        Self {
            kind: "inspect_partial_result".into(),
            safe_to_retry: false,
            resume_supported: false,
            requires_manual_action: true,
            operation_phase_hint: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
struct OperationEvent {
    seq: u64,
    #[serde(rename = "type")]
    kind: String,
    at_unix_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<OperationProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CoreError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    partial: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

struct OperationInner {
    state: OperationState,
    phase: OperationPhase,
    started_at_unix_ms: Option<u64>,
    updated_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
    cancel_requested: bool,
    progress: OperationProgress,
    result: Option<Value>,
    error: Option<CoreError>,
    partial: Option<Value>,
    warnings: Vec<Value>,
    recovery: OperationRecovery,
    changed: bool,
    events: VecDeque<OperationEvent>,
    next_sequence: u64,
    events_truncated: bool,
}

struct VcsOperation {
    operation_id: String,
    tool: String,
    vcs: VcsKind,
    repository_root: PathBuf,
    trace_id: String,
    created_at_unix_ms: u64,
    cancel: AtomicBool,
    inner: Mutex<OperationInner>,
    changed: Condvar,
}

impl VcsOperation {
    fn new(
        operation_id: String,
        tool: String,
        vcs: VcsKind,
        repository_root: PathBuf,
        trace_id: String,
    ) -> Self {
        let now = unix_ms();
        Self {
            operation_id,
            tool,
            vcs,
            repository_root,
            trace_id,
            created_at_unix_ms: now,
            cancel: AtomicBool::new(false),
            inner: Mutex::new(OperationInner {
                state: OperationState::Queued,
                phase: OperationPhase::Queued,
                started_at_unix_ms: None,
                updated_at_unix_ms: now,
                finished_at_unix_ms: None,
                cancel_requested: false,
                progress: OperationProgress {
                    indeterminate: true,
                    ..Default::default()
                },
                result: None,
                error: None,
                partial: None,
                warnings: Vec::new(),
                recovery: OperationRecovery::request_scoped(),
                changed: false,
                events: VecDeque::new(),
                next_sequence: 1,
                events_truncated: false,
            }),
            changed: Condvar::new(),
        }
    }

    fn begin(&self) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.state = OperationState::Running;
        inner.started_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        self.push_event_locked(&mut inner, "started", |event| {
            event.phase = Some(OperationPhase::Preparing.as_str().into());
        });
        self.touch(&mut inner);
        Ok(())
    }

    fn phase(
        &self,
        phase: OperationPhase,
        step: &str,
        path: Option<&str>,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.terminal() {
            return Ok(());
        }
        inner.phase = phase;
        inner.progress.current_step = Some(step.into());
        inner.progress.current_path = path.map(str::to_string);
        inner.progress.indeterminate = true;
        inner.updated_at_unix_ms = unix_ms();
        let phase_name = phase.as_str().to_string();
        let progress = inner.progress.clone();
        self.push_event_locked(&mut inner, "phase_changed", |event| {
            event.phase = Some(phase_name);
            event.progress = Some(progress);
        });
        self.touch(&mut inner);
        Ok(())
    }

    fn progress(
        &self,
        completed: Option<u64>,
        total: Option<u64>,
        unit: &str,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.terminal() {
            return Ok(());
        }
        inner.progress.completed_units = completed;
        inner.progress.total_units = total;
        inner.progress.unit = Some(unit.into());
        inner.progress.indeterminate = total.is_none();
        inner.progress.percent = match (completed, total) {
            (Some(done), Some(total)) if total > 0 => {
                Some((done as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
            }
            _ => None,
        };
        inner.updated_at_unix_ms = unix_ms();
        let progress = inner.progress.clone();
        let phase = inner.phase.as_str().to_string();
        self.push_event_locked(&mut inner, "progress", |event| {
            event.phase = Some(phase);
            event.progress = Some(progress);
        });
        self.touch(&mut inner);
        Ok(())
    }

    fn finish_succeeded(
        &self,
        result: Value,
        changed: bool,
        warnings: Vec<Value>,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.state = OperationState::Succeeded;
        inner.phase = OperationPhase::Finalizing;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.progress.current_step = Some("completed".into());
        inner.progress.current_path = None;
        inner.progress.indeterminate = false;
        inner.result = Some(result.clone());
        inner.warnings = warnings;
        inner.changed = changed;
        inner.recovery = OperationRecovery::request_scoped();
        self.push_event_locked(&mut inner, "completed", |event| {
            event.phase = Some("finalizing".into());
            event.result = Some(result);
        });
        self.touch(&mut inner);
        Ok(())
    }

    fn finish_partial(&self, result: Value, error: CoreError) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.state = OperationState::Partial;
        inner.phase = OperationPhase::Finalizing;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.progress.current_step = Some("partial".into());
        inner.progress.indeterminate = false;
        inner.result = Some(result.clone());
        inner.error = Some(error.clone());
        inner.changed = true;
        inner.recovery = OperationRecovery::inspect_partial();
        self.push_event_locked(&mut inner, "failed", |event| {
            event.phase = Some("finalizing".into());
            event.result = Some(result.clone());
            event.error = Some(error.clone());
        });
        self.touch(&mut inner);
        Ok(())
    }

    fn finish_failed(&self, error: CoreError) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if matches!(
            inner.state,
            OperationState::Cancelled | OperationState::TimedOut
        ) {
            return Ok(());
        }
        let now = unix_ms();
        let state = match error.kind {
            CoreErrorKind::Cancelled => OperationState::Cancelled,
            CoreErrorKind::Timeout => OperationState::TimedOut,
            _ => OperationState::Failed,
        };
        inner.state = state;
        inner.phase = OperationPhase::Finalizing;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.progress.current_step = Some(state_name(state).into());
        inner.progress.indeterminate = false;
        inner.error = Some(error.clone());
        inner.recovery = recovery_for_error(&error);
        let event_kind = match state {
            OperationState::Cancelled => "cancelled",
            OperationState::TimedOut => "timed_out",
            _ => "failed",
        };
        let partial = inner.partial.clone();
        self.push_event_locked(&mut inner, event_kind, |event| {
            event.phase = Some("finalizing".into());
            event.error = Some(error);
            event.partial = partial;
        });
        self.touch(&mut inner);
        Ok(())
    }

    fn request_cancel(
        &self,
        reason: Option<&str>,
    ) -> Result<(bool, bool, &'static str), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.terminal() {
            return Ok((false, true, "already_terminal"));
        }
        if inner.cancel_requested {
            return Ok((false, false, "already_cancelling"));
        }
        self.cancel.store(true, Ordering::SeqCst);
        inner.cancel_requested = true;
        inner.state = OperationState::Cancelling;
        inner.updated_at_unix_ms = unix_ms();
        let text = reason
            .map(sanitize_output)
            .filter(|value| !value.is_empty());
        let phase = inner.phase.as_str().to_string();
        self.push_event_locked(&mut inner, "cancellation_requested", |event| {
            event.phase = Some(phase);
            event.text = text;
        });
        self.touch(&mut inner);
        Ok((true, false, "requested"))
    }

    fn snapshot(
        &self,
        after_seq: u64,
        include_events: bool,
        wait_ms: u64,
    ) -> Result<Value, CoreError> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms.min(MAX_STATUS_WAIT_MS));
        let mut inner = self.lock()?;
        while !inner.state.terminal() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .changed
                .wait_timeout(inner, remaining.min(POLL_INTERVAL))
                .map_err(|_| vcs_internal("VCS operation wait lock is poisoned"))?;
            inner = next;
        }
        let events = if include_events {
            inner
                .events
                .iter()
                .filter(|event| event.seq > after_seq)
                .cloned()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let operation = json!({
            "operation_id": self.operation_id, "tool": self.tool, "vcs": self.vcs,
            "repository_root": display_path(&self.repository_root), "state": state_name(inner.state),
            "phase": inner.phase.as_str(), "trace_id": self.trace_id,
            "created_at_unix_ms": self.created_at_unix_ms,
            "started_at_unix_ms": inner.started_at_unix_ms,
            "updated_at_unix_ms": inner.updated_at_unix_ms,
            "finished_at_unix_ms": inner.finished_at_unix_ms,
            "cancel_requested": inner.cancel_requested, "progress": inner.progress,
            "partial": inner.partial, "result": inner.result, "error": inner.error,
            "warnings": inner.warnings,
            "recovery": {
                "kind": inner.recovery.kind, "safe_to_retry": inner.recovery.safe_to_retry,
                "resume_supported": inner.recovery.resume_supported,
                "requires_manual_action": inner.recovery.requires_manual_action,
                "operation_phase_hint": inner.recovery.operation_phase_hint,
            },
            "changed": inner.changed,
        });
        Ok(json!({"operation": operation, "events": events,
            "next_event_seq": inner.next_sequence, "events_truncated": inner.events_truncated}))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, OperationInner>, CoreError> {
        self.inner
            .lock()
            .map_err(|_| vcs_internal("VCS operation state lock is poisoned"))
    }
    fn touch(&self, inner: &mut OperationInner) {
        inner.updated_at_unix_ms = inner.updated_at_unix_ms.max(unix_ms());
        self.changed.notify_all();
    }
    fn push_event_locked(
        &self,
        inner: &mut OperationInner,
        kind: &str,
        apply: impl FnOnce(&mut OperationEvent),
    ) {
        let mut event = OperationEvent {
            seq: inner.next_sequence,
            kind: kind.into(),
            at_unix_ms: unix_ms(),
            ..Default::default()
        };
        inner.next_sequence = inner.next_sequence.saturating_add(1);
        apply(&mut event);
        inner.events.push_back(event);
        while inner.events.len() > MAX_EVENTS {
            inner.events.pop_front();
            inner.events_truncated = true;
        }
    }
}

#[derive(Clone)]
struct IdempotentStart {
    tool: String,
    fingerprint: String,
    operation_id: String,
}

#[derive(Default)]
struct RegistryState {
    operations: HashMap<String, Arc<VcsOperation>>,
    starts: HashMap<String, IdempotentStart>,
}

#[derive(Default)]
pub struct VcsOperationRegistry {
    state: Mutex<RegistryState>,
}

impl VcsOperationRegistry {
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
            "vcs_operation_status" => Ok((self.status(arguments)?, false, false)),
            "vcs_operation_cancel" => self
                .cancel(arguments)
                .map(|(value, changed)| (value, changed, false)),
            "git_status"
            | "git_diff"
            | "git_history"
            | "git_branch_snapshot"
            | "git_compare_branches"
            | "git_operation_status"
            | "git_commit_state"
            | "git_commit_check"
            | "git_graph_context"
            | "git_log"
            | "git_commit_details"
            | "git_commit_tree"
            | "git_rebase_plan"
            | "git_rebase_status"
            | "git_diff_document"
            | "git_stash_list"
            | "git_stash_diff"
            | "svn_status"
            | "svn_diff"
            | "svn_history" => {
                let request = parse_request(tool, arguments)?;
                self.execute_read(request, deadline_unix_ms)
                    .map(|value| (value, false, false))
            }
            _ => self.start(
                tool,
                arguments,
                trace_id,
                idempotency_key,
                confirmed,
                deadline_unix_ms,
            ),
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
        let request = parse_request(tool, arguments)?;
        let key = idempotency_key
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                vcs_error(
                    "invalid_arguments",
                    CoreErrorKind::InvalidInput,
                    format!("{tool} requires a non-empty idempotency key"),
                    false,
                    "Provide ExecutionContext.idempotency_key or use the CLI, which generates one.",
                    Value::Null,
                )
            })?;
        if request.requires_confirmation() && !confirmed {
            return Err(vcs_error(
                "confirmation_required",
                CoreErrorKind::Forbidden,
                format!("{tool} requires explicit confirmation for this request"),
                false,
                "Review the operation scope and retry with confirmed=true.",
                json!({"capability": tool}),
            ));
        }
        let prepared = request.prepare()?;
        let fingerprint = serde_json::to_string(arguments)
            .map_err(|error| vcs_internal(format!("serialize VCS request fingerprint: {error}")))?;
        {
            let mut state = lock_registry(&self.state)?;
            prune_locked(&mut state, unix_ms());
            if let Some(entry) = state.starts.get(key) {
                if entry.tool != tool || entry.fingerprint != fingerprint {
                    return Err(idempotency_conflict(key));
                }
                let operation = state
                    .operations
                    .get(&entry.operation_id)
                    .cloned()
                    .ok_or_else(operation_expired)?;
                return Ok((operation.snapshot(0, true, 0)?, false, true));
            }
        }
        let operation_id = new_operation_id();
        let operation = Arc::new(VcsOperation::new(
            operation_id.clone(),
            request.tool().into(),
            request.vcs(),
            prepared.root.clone(),
            trace_id.into(),
        ));
        let timeout_ms = request.operation_timeout_ms().min(MAX_OPERATION_TIMEOUT_MS);
        let initial_snapshot = operation.snapshot(0, true, 0)?;
        {
            let mut state = lock_registry(&self.state)?;
            if let Some(entry) = state.starts.get(key) {
                if entry.tool != tool || entry.fingerprint != fingerprint {
                    return Err(idempotency_conflict(key));
                }
                let operation = state
                    .operations
                    .get(&entry.operation_id)
                    .cloned()
                    .ok_or_else(operation_expired)?;
                return Ok((operation.snapshot(0, true, 0)?, false, true));
            }
            state
                .operations
                .insert(operation_id.clone(), operation.clone());
            state.starts.insert(
                key.into(),
                IdempotentStart {
                    tool: tool.into(),
                    fingerprint,
                    operation_id: operation_id.clone(),
                },
            );
        }
        let worker = operation.clone();
        thread::Builder::new()
            .name(format!("kite-vcs-{tool}-{operation_id}"))
            .spawn(move || {
                let _ = worker.begin();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_operation(&worker, request, prepared, timeout_ms, deadline_unix_ms)
                }));
                if result.is_err() {
                    let _ = worker.finish_failed(vcs_internal("VCS worker panicked"));
                }
            })
            .map_err(|error| {
                vcs_error(
                    "vcs_internal_error",
                    CoreErrorKind::Internal,
                    format!("failed to start VCS worker: {error}"),
                    true,
                    "Retry with a new operation.",
                    json!({"operation_id": operation_id}),
                )
            })?;
        Ok((initial_snapshot, false, false))
    }

    fn status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        validate_allowed_keys(
            arguments,
            &[
                "schema_version",
                "operation_id",
                "after_event_seq",
                "wait_ms",
                "include_events",
            ],
        )?;
        let request: OperationStatusRequest = parse_value(Value::Object(arguments.clone()))?;
        validate_schema_version(request.schema_version)?;
        let operation =
            self.operation(required_nonempty(&request.operation_id, "operation_id")?)?;
        operation.snapshot(
            request.after_event_seq.unwrap_or(0),
            request.include_events.unwrap_or(true),
            request.wait_ms.unwrap_or(0),
        )
    }

    fn cancel(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        validate_allowed_keys(
            arguments,
            &["schema_version", "operation_id", "reason", "wait_ms"],
        )?;
        let request: OperationCancelRequest = parse_value(Value::Object(arguments.clone()))?;
        let operation =
            self.operation(required_nonempty(&request.operation_id, "operation_id")?)?;
        let (changed, terminal, cancel_result) =
            operation.request_cancel(request.reason.as_deref())?;
        let mut snapshot = operation.snapshot(0, true, request.wait_ms.unwrap_or(0))?;
        if let Some(object) = snapshot.as_object_mut() {
            object.insert("cancel_result".into(), json!(cancel_result));
            object.insert("already_terminal".into(), json!(terminal));
        }
        Ok((snapshot, changed))
    }

    fn operation(&self, id: &str) -> Result<Arc<VcsOperation>, CoreError> {
        let mut state = lock_registry(&self.state)?;
        prune_locked(&mut state, unix_ms());
        state
            .operations
            .get(id)
            .cloned()
            .ok_or_else(operation_expired)
    }

    fn execute_read(
        &self,
        request: VcsRequest,
        deadline_unix_ms: Option<u64>,
    ) -> Result<Value, CoreError> {
        execute_read_request(request, deadline_unix_ms)
    }
}

/// Execute a read-only VCS capability without going through the shared CoreApi
/// mutex. Read requests only inspect repository state, so they can run
/// concurrently with document/session writes and with each other.
pub fn invoke_read(
    tool: &str,
    arguments: &Map<String, Value>,
    deadline_unix_ms: Option<u64>,
) -> Result<Value, CoreError> {
    let request = match tool {
        "git_status"
        | "git_diff"
        | "git_history"
        | "git_branch_snapshot"
        | "git_compare_branches"
        | "git_operation_status"
        | "git_commit_state"
        | "git_commit_check"
        | "git_graph_context"
        | "git_log"
        | "git_commit_details"
        | "git_commit_tree"
        | "git_rebase_plan"
        | "git_rebase_status"
        | "git_diff_document"
        | "git_stash_list"
        | "git_stash_diff"
        | "svn_status"
        | "svn_diff"
        | "svn_history" => parse_request(tool, arguments)?,
        _ => {
            return Err(vcs_internal(format!(
                "VCS capability {tool} is not a read-only repository request"
            )));
        }
    };
    execute_read_request(request, deadline_unix_ms)
}

fn execute_read_request(
    request: VcsRequest,
    deadline_unix_ms: Option<u64>,
) -> Result<Value, CoreError> {
    let prepared = request.prepare()?;
    let deadline = command_deadline(deadline_unix_ms, request.operation_timeout_ms());
    let cancel = AtomicBool::new(false);
    match request {
        VcsRequest::GitStatus(request) => git_status(&request, &prepared, &cancel, deadline),
        VcsRequest::GitDiff(request) => git_diff(&request, &prepared, &cancel, deadline),
        VcsRequest::GitHistory(request) => git_history(&request, &prepared, &cancel, deadline),
        VcsRequest::GitBranchSnapshot(request) => git_branch_snapshot_read(&request, &prepared),
        VcsRequest::GitCompareBranches(request) => git_compare_branches_read(&request, &prepared),
        VcsRequest::GitOperationStatus(request) => git_operation_status_read(&request, &prepared),
        VcsRequest::GitCommitState(request) => git_commit_state_read(&request, &prepared),
        VcsRequest::GitCommitCheck(request) => git_commit_check_read(&request, &prepared),
        VcsRequest::GitGraphContext(request) => git_graph_context_read(&request, &prepared),
        VcsRequest::GitLog(request) => git_log_read(&request, &prepared),
        VcsRequest::GitCommitDetails(request) => git_commit_details_read(&request, &prepared),
        VcsRequest::GitCommitTree(request) => git_commit_tree_read(&request, &prepared),
        VcsRequest::GitRebasePlan(request) => git_rebase_plan_read(&request, &prepared),
        VcsRequest::GitRebaseStatus(request) => git_rebase_status_read(&request, &prepared),
        VcsRequest::GitDiffDocument(request) => git_diff_document_read(&request, &prepared),
        VcsRequest::GitStashList(request) => git_stash_list_read(&request, &prepared),
        VcsRequest::GitStashDiff(request) => git_stash_diff_read(&request, &prepared),
        VcsRequest::SvnStatus(request) => svn_status(&request, &prepared, &cancel, deadline),
        VcsRequest::SvnDiff(request) => svn_diff(&request, &prepared, &cancel, deadline),
        VcsRequest::SvnHistory(request) => svn_history(&request, &prepared, &cancel, deadline),
        _ => Err(vcs_internal("non-read VCS request reached read executor")),
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VcsMenuSnapshotRequest {
    #[serde(default)]
    schema_version: Option<u64>,
    target_paths: Vec<String>,
    working_directory: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VcsMenuRevalidateRequest {
    #[serde(default)]
    schema_version: Option<u64>,
    path: String,
    tool: String,
    expected_state_revision: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VcsMenuControlRequest {
    #[serde(default)]
    schema_version: Option<u64>,
    path: String,
    tool: String,
    control: String,
    expected_state_revision: String,
}

pub fn vcs_menu_snapshot(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    validate_allowed_keys(
        arguments,
        &["schema_version", "target_paths", "working_directory"],
    )?;
    let request: VcsMenuSnapshotRequest = parse_value(Value::Object(arguments.clone()))?;
    validate_schema_version(request.schema_version)?;
    if request.target_paths.is_empty() {
        return Err(CoreError::invalid_args(
            "target_paths must contain at least one path",
        ));
    }
    let target_paths = request
        .target_paths
        .into_iter()
        .map(|path| required_nonempty(&path, "target_paths[]").map(PathBuf::from))
        .collect::<Result<Vec<_>, _>>()?;
    let working_directory = PathBuf::from(required_nonempty(
        &request.working_directory,
        "working_directory",
    )?);
    let snapshot = crate::vcs_menu::load_vcs_menu_snapshot(&target_paths, &working_directory);
    serde_json::to_value(snapshot)
        .map_err(|error| vcs_internal(format!("serialize VCS menu snapshot: {error}")))
}

pub fn vcs_menu_revalidate(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    validate_allowed_keys(
        arguments,
        &["schema_version", "path", "tool", "expected_state_revision"],
    )?;
    let request: VcsMenuRevalidateRequest = parse_value(Value::Object(arguments.clone()))?;
    validate_schema_version(request.schema_version)?;
    let tool = parse_vcs_menu_tool(&request.tool)?;
    let repository = revalidate_vcs_menu_repository(
        Path::new(required_nonempty(&request.path, "path")?),
        tool,
        required_nonempty(&request.expected_state_revision, "expected_state_revision")?,
    )?;
    Ok(json!({
        "valid": true,
        "repository_id": repository.id,
        "tool": tool,
        "state_revision": repository.state_revision,
    }))
}

pub fn vcs_menu_control(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    validate_allowed_keys(
        arguments,
        &[
            "schema_version",
            "path",
            "tool",
            "control",
            "expected_state_revision",
        ],
    )?;
    let request: VcsMenuControlRequest = parse_value(Value::Object(arguments.clone()))?;
    validate_schema_version(request.schema_version)?;
    let tool = parse_vcs_menu_tool(&request.tool)?;
    let path = PathBuf::from(required_nonempty(&request.path, "path")?);
    let expected_revision =
        required_nonempty(&request.expected_state_revision, "expected_state_revision")?;
    let control = parse_vcs_menu_control(&request.control)?;
    if tool != crate::vcs_menu::VcsMenuTool::Git {
        return Err(vcs_error(
            "vcs_menu_control_unsupported",
            CoreErrorKind::InvalidInput,
            "VCS menu execution controls are currently defined for Git only",
            false,
            "Use the dedicated SVN capability for SVN working-copy operations.",
            json!({"tool": tool}),
        ));
    }
    // Revalidation must happen before any control command can mutate the
    // repository. A changed index/worktree revision returns vcs_state_stale
    // with no command dispatched.
    let repository = revalidate_vcs_menu_repository(&path, tool, expected_revision)?;
    let message = crate::vcs_menu::run_git_menu_control(&path, control).map_err(|message| {
        vcs_error(
            "vcs_menu_control_failed",
            CoreErrorKind::External,
            message.clone(),
            true,
            "Refresh the VCS menu, inspect the repository state, then retry.",
            json!({"repository_id": repository.id, "control": request.control}),
        )
    })?;
    let refreshed = crate::vcs_menu::load_vcs_menu_snapshot(
        std::slice::from_ref(&path),
        path.parent().unwrap_or(&path),
    );
    Ok(json!({
        "message": message,
        "repository_id": repository.id,
        "tool": tool,
        "control": request.control,
        "state_revision": refreshed.state_revision,
        "repository_state_revision": refreshed
            .repository(&repository.id)
            .map(|repository| repository.state_revision.clone()),
    }))
}

fn parse_vcs_menu_tool(value: &str) -> Result<crate::vcs_menu::VcsMenuTool, CoreError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "git" => Ok(crate::vcs_menu::VcsMenuTool::Git),
        "svn" => Ok(crate::vcs_menu::VcsMenuTool::Svn),
        _ => Err(CoreError::invalid_args("tool must be git or svn")),
    }
}

fn parse_vcs_menu_control(value: &str) -> Result<crate::vcs_menu::VcsOperationControl, CoreError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "continue" => Ok(crate::vcs_menu::VcsOperationControl::Continue),
        "skip" => Ok(crate::vcs_menu::VcsOperationControl::Skip),
        "abort" => Ok(crate::vcs_menu::VcsOperationControl::Abort),
        _ => Err(CoreError::invalid_args(
            "control must be continue, skip, or abort",
        )),
    }
}

fn revalidate_vcs_menu_repository(
    path: &Path,
    tool: crate::vcs_menu::VcsMenuTool,
    expected_revision: &str,
) -> Result<crate::vcs_menu::VcsMenuRepository, CoreError> {
    let snapshot = crate::vcs_menu::load_vcs_menu_snapshot(
        &[path.to_path_buf()],
        path.parent().unwrap_or(path),
    );
    let repository = snapshot
        .repositories
        .iter()
        .find(|repository| repository.tool == tool)
        .cloned()
        .ok_or_else(|| {
            vcs_error(
                "vcs_menu_target_not_versioned",
                CoreErrorKind::NotFound,
                "the selected path has no matching VCS repository state",
                false,
                "Refresh the menu and select a path inside a Git work tree.",
                json!({"path": display_path(path), "tool": tool}),
            )
        })?;
    if repository.state_revision != expected_revision {
        return Err(vcs_error(
            "vcs_state_stale",
            CoreErrorKind::Conflict,
            "the repository changed after this menu snapshot was created",
            true,
            "Refresh the VCS menu and retry the action against the current revision.",
            json!({
                "expected_state_revision": expected_revision,
                "actual_state_revision": repository.state_revision,
                "repository_id": repository.id,
            }),
        ));
    }
    Ok(repository)
}

fn lock_registry(
    state: &Mutex<RegistryState>,
) -> Result<std::sync::MutexGuard<'_, RegistryState>, CoreError> {
    state
        .lock()
        .map_err(|_| vcs_internal("VCS operation registry lock is poisoned"))
}

fn prune_locked(state: &mut RegistryState, now_ms: u64) {
    let retention = OPERATION_RETENTION.as_millis() as u64;
    let mut expired = Vec::new();
    for (id, operation) in &state.operations {
        let Ok(inner) = operation.lock() else {
            continue;
        };
        if inner.state.terminal()
            && inner
                .finished_at_unix_ms
                .is_some_and(|finished| now_ms.saturating_sub(finished) > retention)
        {
            expired.push(id.clone());
        }
    }
    for id in expired {
        state.operations.remove(&id);
        state.starts.retain(|_, start| start.operation_id != id);
    }
}

fn new_operation_id() -> String {
    let seq = NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed);
    format!("vcop_{:x}{:x}{:x}", std::process::id(), unix_ms(), seq)
}

fn state_name(state: OperationState) -> &'static str {
    match state {
        OperationState::Queued => "queued",
        OperationState::Running => "running",
        OperationState::Cancelling => "cancelling",
        OperationState::Succeeded => "succeeded",
        OperationState::Partial => "partial",
        OperationState::Failed => "failed",
        OperationState::Cancelled => "cancelled",
        OperationState::TimedOut => "timed_out",
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn recovery_for_error(error: &CoreError) -> OperationRecovery {
    match error.code.as_str() {
        "git_identity_missing" => OperationRecovery {
            kind: "configure_identity".into(),
            safe_to_retry: true,
            resume_supported: false,
            requires_manual_action: true,
            operation_phase_hint: None,
        },
        "git_authentication_required"
        | "svn_authentication_required"
        | "vcs_authentication_required" => OperationRecovery {
            kind: "authenticate".into(),
            safe_to_retry: true,
            resume_supported: false,
            requires_manual_action: true,
            operation_phase_hint: None,
        },
        "git_conflict_unresolved" | "svn_conflict" | "svn_property_conflict" => OperationRecovery {
            kind: "resolve_conflicts".into(),
            safe_to_retry: true,
            resume_supported: false,
            requires_manual_action: true,
            operation_phase_hint: None,
        },
        "svn_cleanup_required" | "svn_locked_local" => OperationRecovery {
            kind: "run_cleanup".into(),
            safe_to_retry: true,
            resume_supported: false,
            requires_manual_action: true,
            operation_phase_hint: Some("cleanup".into()),
        },
        "git_push_rejected" | "svn_commit_rejected" | "svn_out_of_date" => {
            OperationRecovery::refresh_status()
        }
        "vcs_outcome_unknown" => OperationRecovery {
            kind: "verify_remote".into(),
            safe_to_retry: false,
            resume_supported: false,
            requires_manual_action: true,
            operation_phase_hint: None,
        },
        "vcs_cancelled" | "vcs_timeout" => OperationRecovery::refresh_status(),
        _ => OperationRecovery::retry(error.retryable),
    }
}

fn vcs_error(
    code: impl Into<String>,
    kind: CoreErrorKind,
    message: impl Into<String>,
    retryable: bool,
    recovery: impl Into<String>,
    details: Value,
) -> CoreError {
    let mut error = CoreError::new(code, message)
        .with_kind(kind)
        .retryable(retryable)
        .with_recovery(recovery);
    if !details.is_null() {
        error = error.with_details(details);
    }
    error
}
fn vcs_internal(message: impl Into<String>) -> CoreError {
    vcs_error(
        "vcs_internal_error",
        CoreErrorKind::Internal,
        message,
        false,
        "Collect the trace_id and operation_id and report this defect.",
        Value::Null,
    )
}
fn idempotency_conflict(key: &str) -> CoreError {
    vcs_error(
        "idempotency_conflict",
        CoreErrorKind::Conflict,
        format!("idempotency key {key} is already bound to a different VCS request"),
        false,
        "Use a new idempotency key for a different request.",
        Value::Null,
    )
}
fn operation_expired() -> CoreError {
    vcs_error(
        "vcs_operation_not_found",
        CoreErrorKind::NotFound,
        "VCS operation not found or expired",
        false,
        "Start a new operation or confirm the 24-hour retention window.",
        Value::Null,
    )
}
fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn sanitize_output(value: &str) -> String {
    let mut output = value.replace('\0', "");
    if output.len() > MAX_ERROR_OUTPUT_BYTES {
        output.truncate(MAX_ERROR_OUTPUT_BYTES);
    }
    while let Some(start) = output.find("://") {
        let Some(offset) = output[start + 3..].find('@') else {
            break;
        };
        let at = start + 3 + offset;
        let cred_start = output[..start]
            .rfind(|ch: char| ch.is_whitespace() || matches!(ch, '\'' | '"' | '='))
            .map_or(0, |index| index + 1);
        if cred_start < start {
            output.replace_range(cred_start..at, "***");
        } else {
            break;
        }
    }
    output
        .lines()
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            if lower.contains("password=")
                || lower.contains("passphrase=")
                || lower.contains("token=")
                || lower.contains("authorization:")
            {
                "[redacted credential output]".to_string()
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn validate_allowed_keys(
    arguments: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), CoreError> {
    for key in arguments.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(CoreError::invalid_args(format!("unknown argument: {key}")));
        }
    }
    Ok(())
}
fn required_nonempty<'a>(value: &'a str, field: &str) -> Result<&'a str, CoreError> {
    let value = value.trim();
    if value.is_empty() {
        Err(CoreError::invalid_args(format!(
            "{field} must be non-empty"
        )))
    } else {
        Ok(value)
    }
}
fn parse_request(tool: &str, arguments: &Map<String, Value>) -> Result<VcsRequest, CoreError> {
    let value = Value::Object(arguments.clone());
    match tool {
        "git_status" => parse_value(value).map(VcsRequest::GitStatus),
        "git_diff" => parse_value(value).map(VcsRequest::GitDiff),
        "git_history" => parse_value(value).map(VcsRequest::GitHistory),
        "git_stage" => parse_value(value).map(VcsRequest::GitStage),
        "git_unstage" => parse_value(value).map(VcsRequest::GitUnstage),
        "git_commit" => parse_value(value).map(VcsRequest::GitCommit),
        "git_fetch" => parse_value(value).map(VcsRequest::GitFetch),
        "git_pull" => parse_value(value).map(VcsRequest::GitPull),
        "git_push" => parse_value(value).map(VcsRequest::GitPush),
        "git_clean" => parse_value(value).map(VcsRequest::GitClean),
        "git_branch_snapshot" => parse_value(value).map(VcsRequest::GitBranchSnapshot),
        "git_compare_branches" => parse_value(value).map(VcsRequest::GitCompareBranches),
        "git_checkout" => parse_value(value).map(VcsRequest::GitCheckout),
        "git_branch_create" => parse_value(value).map(VcsRequest::GitBranchCreate),
        "git_branch_rename" => parse_value(value).map(VcsRequest::GitBranchRename),
        "git_branch_delete" => parse_value(value).map(VcsRequest::GitBranchDelete),
        "git_remote_branch_delete" => parse_value(value).map(VcsRequest::GitRemoteBranchDelete),
        "git_branch_set_upstream" => parse_value(value).map(VcsRequest::GitBranchSetUpstream),
        "git_tag_create" => parse_value(value).map(VcsRequest::GitTagCreate),
        "git_tag_delete" => parse_value(value).map(VcsRequest::GitTagDelete),
        "git_tag_push" => parse_value(value).map(VcsRequest::GitTagPush),
        "git_tag_delete_remote" => parse_value(value).map(VcsRequest::GitTagDeleteRemote),
        "git_worktree_create" => parse_value(value).map(VcsRequest::GitWorktreeCreate),
        "git_operation_control" => parse_value(value).map(VcsRequest::GitOperationControl),
        "git_operation_status" => parse_value(value).map(VcsRequest::GitOperationStatus),
        "git_commit_state" => parse_value(value).map(VcsRequest::GitCommitState),
        "git_commit_check" => parse_value(value).map(VcsRequest::GitCommitCheck),
        "git_graph_context" => parse_value(value).map(VcsRequest::GitGraphContext),
        "git_log" => parse_value(value).map(VcsRequest::GitLog),
        "git_commit_details" => parse_value(value).map(VcsRequest::GitCommitDetails),
        "git_commit_tree" => parse_value(value).map(VcsRequest::GitCommitTree),
        "git_rebase_plan" => parse_value(value).map(VcsRequest::GitRebasePlan),
        "git_rebase_status" => parse_value(value).map(VcsRequest::GitRebaseStatus),
        "git_rebase_start" => parse_value(value).map(VcsRequest::GitRebaseStart),
        "git_rebase_control" => parse_value(value).map(VcsRequest::GitRebaseControl),
        "git_rebase_fixup_worktree" => parse_value(value).map(VcsRequest::GitRebaseFixupWorktree),
        "git_diff_document" => parse_value(value).map(VcsRequest::GitDiffDocument),
        "git_stash_list" => parse_value(value).map(VcsRequest::GitStashList),
        "git_stash_diff" => parse_value(value).map(VcsRequest::GitStashDiff),
        "git_stash_save" => parse_value(value).map(VcsRequest::GitStashSave),
        "git_stash_apply" => parse_value(value).map(VcsRequest::GitStashApply),
        "git_stash_pop" => parse_value(value).map(VcsRequest::GitStashPop),
        "git_stash_drop" => parse_value(value).map(VcsRequest::GitStashDrop),
        "git_stash_clear" => parse_value(value).map(VcsRequest::GitStashClear),
        "git_stash_branch" => parse_value(value).map(VcsRequest::GitStashBranch),
        "git_reset" => parse_value(value).map(VcsRequest::GitReset),
        "git_revert" => parse_value(value).map(VcsRequest::GitRevert),
        "git_revert_continue" => parse_value(value).map(VcsRequest::GitRevertContinue),
        "git_revert_abort" => parse_value(value).map(VcsRequest::GitRevertAbort),
        "git_cherry_pick" => parse_value(value).map(VcsRequest::GitCherryPick),
        "git_cherry_pick_continue" => parse_value(value).map(VcsRequest::GitCherryPickContinue),
        "git_cherry_pick_skip" => parse_value(value).map(VcsRequest::GitCherryPickSkip),
        "git_cherry_pick_abort" => parse_value(value).map(VcsRequest::GitCherryPickAbort),
        "svn_status" => parse_value(value).map(VcsRequest::SvnStatus),
        "svn_diff" => parse_value(value).map(VcsRequest::SvnDiff),
        "svn_history" => parse_value(value).map(VcsRequest::SvnHistory),
        "svn_add" => parse_value(value).map(VcsRequest::SvnAdd),
        "svn_revert" => parse_value(value).map(VcsRequest::SvnRevert),
        "svn_commit" => parse_value(value).map(VcsRequest::SvnCommit),
        "svn_update" => parse_value(value).map(VcsRequest::SvnUpdate),
        "svn_cleanup" => parse_value(value).map(VcsRequest::SvnCleanup),
        "svn_lock" => parse_value(value).map(VcsRequest::SvnLock),
        "svn_unlock" => parse_value(value).map(VcsRequest::SvnUnlock),
        _ => Err(CoreError::not_found(
            "unknown_tool",
            format!("unknown VCS capability: {tool}"),
        )),
    }
}
fn parse_value<T: DeserializeOwned>(value: Value) -> Result<T, CoreError> {
    serde_json::from_value(value)
        .map_err(|error| CoreError::invalid_args(format!("invalid VCS arguments: {error}")))
}
fn validate_schema_version(version: Option<u64>) -> Result<(), CoreError> {
    if version.is_some_and(|value| value != SCHEMA_VERSION) {
        return Err(CoreError::invalid_args(format!(
            "schema_version must be {SCHEMA_VERSION}"
        )));
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum VcsRequest {
    GitStatus(GitStatusRequest),
    GitDiff(GitDiffRequest),
    GitHistory(GitHistoryRequest),
    GitStage(GitStageRequest),
    GitUnstage(GitStageRequest),
    GitCommit(GitCommitRequest),
    GitFetch(GitFetchRequest),
    GitPull(GitPullRequest),
    GitPush(GitPushRequest),
    GitClean(GitCleanRequest),
    GitBranchSnapshot(GitRepositoryRequest),
    GitCompareBranches(GitCompareBranchesRequest),
    GitCheckout(GitCheckoutRequest),
    GitBranchCreate(GitBranchCreateRequest),
    GitBranchRename(GitBranchRenameRequest),
    GitBranchDelete(GitBranchDeleteRequest),
    GitRemoteBranchDelete(GitRemoteBranchDeleteRequest),
    GitBranchSetUpstream(GitBranchUpstreamRequest),
    GitTagCreate(GitTagCreateRequest),
    GitTagDelete(GitTagNameRequest),
    GitTagPush(GitTagRemoteRequest),
    GitTagDeleteRemote(GitTagRemoteRequest),
    GitWorktreeCreate(GitWorktreeCreateRequest),
    GitOperationControl(GitOperationControlRequest),
    GitOperationStatus(GitRepositoryRequest),
    GitCommitState(GitRepositoryRequest),
    GitCommitCheck(GitCommitCheckRequest),
    GitGraphContext(GitGraphRequest),
    GitLog(GitLogRequest),
    GitCommitDetails(GitCommitRefRequest),
    GitCommitTree(GitCommitRefRequest),
    GitRebasePlan(GitRepositoryRequest),
    GitRebaseStatus(GitRepositoryRequest),
    GitRebaseStart(GitRebaseStartRequest),
    GitRebaseControl(GitRebaseControlRequest),
    GitRebaseFixupWorktree(GitRebaseFixupRequest),
    GitDiffDocument(GitDiffDocumentRequest),
    GitStashList(GitRepositoryRequest),
    GitStashDiff(GitStashDiffRequest),
    GitStashSave(GitStashSaveRequest),
    GitStashApply(GitStashIndexRequest),
    GitStashPop(GitStashIndexRequest),
    GitStashDrop(GitStashIndexRequest),
    GitStashClear(GitStashClearRequest),
    GitStashBranch(GitStashBranchRequest),
    GitReset(GitResetRequest),
    GitRevert(GitCommitsRequest),
    GitRevertContinue(GitSimpleOperationRequest),
    GitRevertAbort(GitSimpleOperationRequest),
    GitCherryPick(GitCommitsRequest),
    GitCherryPickContinue(GitSimpleOperationRequest),
    GitCherryPickSkip(GitSimpleOperationRequest),
    GitCherryPickAbort(GitSimpleOperationRequest),
    SvnStatus(SvnStatusRequest),
    SvnDiff(SvnDiffRequest),
    SvnHistory(SvnHistoryRequest),
    SvnAdd(SvnAddRequest),
    SvnRevert(SvnRevertRequest),
    SvnCommit(SvnCommitRequest),
    SvnUpdate(SvnUpdateRequest),
    SvnCleanup(SvnCleanupRequest),
    SvnLock(SvnLockRequest),
    SvnUnlock(SvnUnlockRequest),
}

impl VcsRequest {
    fn tool(&self) -> &'static str {
        match self {
            Self::GitStatus(_) => "git_status",
            Self::GitDiff(_) => "git_diff",
            Self::GitHistory(_) => "git_history",
            Self::GitStage(_) => "git_stage",
            Self::GitUnstage(_) => "git_unstage",
            Self::GitCommit(_) => "git_commit",
            Self::GitFetch(_) => "git_fetch",
            Self::GitPull(_) => "git_pull",
            Self::GitPush(_) => "git_push",
            Self::GitClean(_) => "git_clean",
            Self::GitBranchSnapshot(_) => "git_branch_snapshot",
            Self::GitCompareBranches(_) => "git_compare_branches",
            Self::GitCheckout(_) => "git_checkout",
            Self::GitBranchCreate(_) => "git_branch_create",
            Self::GitBranchRename(_) => "git_branch_rename",
            Self::GitBranchDelete(_) => "git_branch_delete",
            Self::GitRemoteBranchDelete(_) => "git_remote_branch_delete",
            Self::GitBranchSetUpstream(_) => "git_branch_set_upstream",
            Self::GitTagCreate(_) => "git_tag_create",
            Self::GitTagDelete(_) => "git_tag_delete",
            Self::GitTagPush(_) => "git_tag_push",
            Self::GitTagDeleteRemote(_) => "git_tag_delete_remote",
            Self::GitWorktreeCreate(_) => "git_worktree_create",
            Self::GitOperationControl(_) => "git_operation_control",
            Self::GitOperationStatus(_) => "git_operation_status",
            Self::GitCommitState(_) => "git_commit_state",
            Self::GitCommitCheck(_) => "git_commit_check",
            Self::GitGraphContext(_) => "git_graph_context",
            Self::GitLog(_) => "git_log",
            Self::GitCommitDetails(_) => "git_commit_details",
            Self::GitCommitTree(_) => "git_commit_tree",
            Self::GitRebasePlan(_) => "git_rebase_plan",
            Self::GitRebaseStatus(_) => "git_rebase_status",
            Self::GitRebaseStart(_) => "git_rebase_start",
            Self::GitRebaseControl(_) => "git_rebase_control",
            Self::GitRebaseFixupWorktree(_) => "git_rebase_fixup_worktree",
            Self::GitDiffDocument(_) => "git_diff_document",
            Self::GitStashList(_) => "git_stash_list",
            Self::GitStashDiff(_) => "git_stash_diff",
            Self::GitStashSave(_) => "git_stash_save",
            Self::GitStashApply(_) => "git_stash_apply",
            Self::GitStashPop(_) => "git_stash_pop",
            Self::GitStashDrop(_) => "git_stash_drop",
            Self::GitStashClear(_) => "git_stash_clear",
            Self::GitStashBranch(_) => "git_stash_branch",
            Self::GitReset(_) => "git_reset",
            Self::GitRevert(_) => "git_revert",
            Self::GitRevertContinue(_) => "git_revert_continue",
            Self::GitRevertAbort(_) => "git_revert_abort",
            Self::GitCherryPick(_) => "git_cherry_pick",
            Self::GitCherryPickContinue(_) => "git_cherry_pick_continue",
            Self::GitCherryPickSkip(_) => "git_cherry_pick_skip",
            Self::GitCherryPickAbort(_) => "git_cherry_pick_abort",
            Self::SvnStatus(_) => "svn_status",
            Self::SvnDiff(_) => "svn_diff",
            Self::SvnHistory(_) => "svn_history",
            Self::SvnAdd(_) => "svn_add",
            Self::SvnRevert(_) => "svn_revert",
            Self::SvnCommit(_) => "svn_commit",
            Self::SvnUpdate(_) => "svn_update",
            Self::SvnCleanup(_) => "svn_cleanup",
            Self::SvnLock(_) => "svn_lock",
            Self::SvnUnlock(_) => "svn_unlock",
        }
    }

    fn vcs(&self) -> VcsKind {
        match self {
            Self::SvnStatus(_)
            | Self::SvnDiff(_)
            | Self::SvnHistory(_)
            | Self::SvnAdd(_)
            | Self::SvnRevert(_)
            | Self::SvnCommit(_)
            | Self::SvnUpdate(_)
            | Self::SvnCleanup(_)
            | Self::SvnLock(_)
            | Self::SvnUnlock(_) => VcsKind::Svn,
            _ => VcsKind::Git,
        }
    }

    fn repository(&self) -> &str {
        match self {
            Self::GitStatus(request) => &request.repository,
            Self::GitDiff(request) => &request.repository,
            Self::GitHistory(request) => &request.repository,
            Self::GitStage(request) | Self::GitUnstage(request) => &request.repository,
            Self::GitCommit(request) => &request.repository,
            Self::GitFetch(request) => &request.repository,
            Self::GitPull(request) => &request.repository,
            Self::GitPush(request) => &request.repository,
            Self::GitClean(request) => &request.repository,
            Self::GitBranchSnapshot(request) | Self::GitOperationStatus(request) => {
                &request.repository
            }
            Self::GitCompareBranches(request) => &request.repository,
            Self::GitCheckout(request) => &request.repository,
            Self::GitBranchCreate(request) => &request.repository,
            Self::GitBranchRename(request) => &request.repository,
            Self::GitBranchDelete(request) => &request.repository,
            Self::GitRemoteBranchDelete(request) => &request.repository,
            Self::GitBranchSetUpstream(request) => &request.repository,
            Self::GitTagCreate(request) => &request.repository,
            Self::GitTagDelete(request) => &request.repository,
            Self::GitTagPush(request) | Self::GitTagDeleteRemote(request) => &request.repository,
            Self::GitWorktreeCreate(request) => &request.repository,
            Self::GitOperationControl(request) => &request.repository,
            Self::GitCommitState(request) => &request.repository,
            Self::GitCommitCheck(request) => &request.repository,
            Self::GitGraphContext(request) => &request.repository,
            Self::GitLog(request) => &request.repository,
            Self::GitCommitDetails(request) | Self::GitCommitTree(request) => &request.repository,
            Self::GitRebasePlan(request) | Self::GitRebaseStatus(request) => &request.repository,
            Self::GitRebaseStart(request) => &request.repository,
            Self::GitRebaseControl(request) => &request.repository,
            Self::GitRebaseFixupWorktree(request) => &request.repository,
            Self::GitDiffDocument(request) => &request.repository,
            Self::GitStashList(request) => &request.repository,
            Self::GitStashDiff(request) => &request.repository,
            Self::GitStashSave(request) => &request.repository,
            Self::GitStashApply(request)
            | Self::GitStashPop(request)
            | Self::GitStashDrop(request) => &request.repository,
            Self::GitStashClear(request) => &request.repository,
            Self::GitStashBranch(request) => &request.repository,
            Self::GitReset(request) => &request.repository,
            Self::GitRevert(request) | Self::GitCherryPick(request) => &request.repository,
            Self::GitRevertContinue(request)
            | Self::GitRevertAbort(request)
            | Self::GitCherryPickContinue(request)
            | Self::GitCherryPickSkip(request)
            | Self::GitCherryPickAbort(request) => &request.repository,
            Self::SvnStatus(request) => &request.repository,
            Self::SvnDiff(request) => &request.repository,
            Self::SvnHistory(request) => &request.repository,
            Self::SvnAdd(request) => &request.repository,
            Self::SvnRevert(request) => &request.repository,
            Self::SvnCommit(request) => &request.repository,
            Self::SvnUpdate(request) => &request.repository,
            Self::SvnCleanup(request) => &request.repository,
            Self::SvnLock(request) => &request.repository,
            Self::SvnUnlock(request) => &request.repository,
        }
    }

    fn operation_timeout_ms(&self) -> u64 {
        match self {
            Self::GitStatus(_)
            | Self::GitBranchSnapshot(_)
            | Self::GitCompareBranches(_)
            | Self::GitOperationStatus(_)
            | Self::GitCommitState(_)
            | Self::GitCommitCheck(_)
            | Self::GitGraphContext(_)
            | Self::GitLog(_)
            | Self::GitCommitDetails(_)
            | Self::GitCommitTree(_)
            | Self::GitRebasePlan(_)
            | Self::GitRebaseStatus(_)
            | Self::GitDiffDocument(_)
            | Self::GitStashList(_)
            | Self::GitStashDiff(_)
            | Self::SvnStatus(_) => 120_000,
            Self::GitDiff(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitHistory(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitStage(request) | Self::GitUnstage(request) => {
                request.operation_timeout_ms.unwrap_or(300_000)
            }
            Self::GitCommit(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitFetch(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::GitPull(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::GitPush(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::GitClean(request) => request.operation_timeout_ms.unwrap_or(3_600_000),
            Self::GitCheckout(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitBranchCreate(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitBranchRename(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitBranchDelete(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitRemoteBranchDelete(request) => {
                request.operation_timeout_ms.unwrap_or(1_800_000)
            }
            Self::GitBranchSetUpstream(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitTagCreate(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitTagDelete(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::GitTagPush(request) | Self::GitTagDeleteRemote(request) => {
                request.operation_timeout_ms.unwrap_or(1_800_000)
            }
            Self::GitWorktreeCreate(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitOperationControl(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::GitRebaseStart(request) => request.operation_timeout_ms.unwrap_or(3_600_000),
            Self::GitRebaseControl(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::GitRebaseFixupWorktree(request) => {
                request.operation_timeout_ms.unwrap_or(1_800_000)
            }
            Self::GitStashSave(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitStashApply(request) | Self::GitStashPop(request) => {
                request.operation_timeout_ms.unwrap_or(600_000)
            }
            Self::GitStashDrop(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitStashClear(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitStashBranch(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitReset(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::GitRevert(request) | Self::GitCherryPick(request) => {
                request.operation_timeout_ms.unwrap_or(1_800_000)
            }
            Self::GitRevertContinue(request)
            | Self::GitRevertAbort(request)
            | Self::GitCherryPickContinue(request)
            | Self::GitCherryPickSkip(request)
            | Self::GitCherryPickAbort(request) => {
                request.operation_timeout_ms.unwrap_or(1_800_000)
            }
            Self::SvnDiff(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::SvnHistory(request) => request.operation_timeout_ms.unwrap_or(120_000),
            Self::SvnAdd(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::SvnRevert(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::SvnCommit(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::SvnUpdate(request) => request.operation_timeout_ms.unwrap_or(1_800_000),
            Self::SvnCleanup(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::SvnLock(request) => request.operation_timeout_ms.unwrap_or(600_000),
            Self::SvnUnlock(request) => request.operation_timeout_ms.unwrap_or(600_000),
        }
    }

    fn requires_confirmation(&self) -> bool {
        match self {
            Self::GitCommit(request) => {
                request.amend.unwrap_or(false) || request.push_after.is_some()
            }
            Self::GitPush(_) | Self::GitClean(_) => true,
            Self::GitRemoteBranchDelete(_)
            | Self::GitTagDelete(_)
            | Self::GitTagDeleteRemote(_)
            | Self::GitStashDrop(_)
            | Self::GitStashClear(_)
            | Self::GitRebaseStart(_)
            | Self::GitRebaseFixupWorktree(_) => true,
            Self::GitBranchDelete(request) => request.force.unwrap_or(false),
            Self::GitReset(request) => request.mode == GitResetMode::Hard,
            Self::GitOperationControl(request) => {
                request.action.trim().eq_ignore_ascii_case("abort")
            }
            Self::SvnRevert(_) | Self::SvnCommit(_) => true,
            Self::SvnUnlock(request) => request.break_lock.unwrap_or(false),
            _ => false,
        }
    }

    fn prepare(&self) -> Result<PreparedRepository, CoreError> {
        let path = PathBuf::from(required_nonempty(self.repository(), "repository")?);
        match self.vcs() {
            VcsKind::Git => prepare_git(&path),
            VcsKind::Svn => prepare_svn(&path),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ScopeRequest {
    Repository,
    Directory { path: String },
    File { path: String },
    Paths { paths: Vec<String> },
}

impl ScopeRequest {
    fn paths(&self) -> Vec<&str> {
        match self {
            Self::Repository => Vec::new(),
            Self::Directory { path } | Self::File { path } => vec![path.as_str()],
            Self::Paths { paths } => paths.iter().map(String::as_str).collect(),
        }
    }
    fn output_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum DiffEndpoint {
    Treeish { revision: String },
    Index,
    Worktree,
    MergeBase { left: String, right: String },
    Base,
    Head,
    Number { value: u64 },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareRequest {
    old: DiffEndpoint,
    new: DiffEndpoint,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetRequest {
    path: String,
    #[serde(default)]
    old_path: Option<String>,
    #[serde(default)]
    selection: Option<SelectionRequest>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[allow(dead_code)]
enum SelectionRequest {
    All,
    Hunks {
        selection_token: String,
        hunks: Vec<u64>,
    },
    Lines {
        selection_token: String,
        lines: Vec<LineSelection>,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct LineSelection {
    hunk_index: u64,
    #[serde(default)]
    old_line: Option<u64>,
    #[serde(default)]
    new_line: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Serialize)]
struct GitHistoryFilters {
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    regex: Option<bool>,
    #[serde(default)]
    hash: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PushAfterRequest {
    #[serde(default)]
    remote: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    include_tags: Option<bool>,
    #[serde(default)]
    force_with_lease: Option<bool>,
    #[serde(default)]
    up_to_commit: Option<String>,
    #[serde(default)]
    set_upstream: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStatusRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    include_ignored: Option<bool>,
    include_untracked: Option<bool>,
    include_gitlinks: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitDiffRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    compare: Option<CompareRequest>,
    context_lines: Option<u64>,
    ignore_whitespace: Option<bool>,
    include_word_ranges: Option<bool>,
    max_bytes: Option<u64>,
    max_lines: Option<u64>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitHistoryRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    filters: Option<GitHistoryFilters>,
    include_graph: Option<bool>,
    limit: Option<u64>,
    cursor: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStageRequest {
    schema_version: Option<u64>,
    repository: String,
    targets: Vec<TargetRequest>,
    expected_state_revision: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCommitRequest {
    schema_version: Option<u64>,
    repository: String,
    message: String,
    amend: Option<bool>,
    signoff: Option<bool>,
    signing: Option<String>,
    skip_hooks: Option<bool>,
    author: Option<String>,
    expected_head_oid: Option<String>,
    push_after: Option<PushAfterRequest>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitFetchRequest {
    schema_version: Option<u64>,
    repository: String,
    remote: Option<String>,
    all_remotes: Option<bool>,
    prune: Option<bool>,
    include_tags: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitPullRequest {
    schema_version: Option<u64>,
    repository: String,
    strategy: Option<String>,
    auto_stash: Option<bool>,
    remote: Option<String>,
    branch: Option<String>,
    expected_head_oid: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitPushRequest {
    schema_version: Option<u64>,
    repository: String,
    remote: Option<String>,
    branch: Option<String>,
    include_tags: Option<bool>,
    force_with_lease: Option<bool>,
    up_to_commit: Option<String>,
    set_upstream: Option<bool>,
    expected_local_oid: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCleanRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    include_ignored: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitRepositoryRequest {
    schema_version: Option<u64>,
    repository: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCompareBranchesRequest {
    schema_version: Option<u64>,
    repository: String,
    base: String,
    head: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCheckoutRequest {
    schema_version: Option<u64>,
    repository: String,
    target: String,
    kind: String,
    dirty_policy: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitBranchCreateRequest {
    schema_version: Option<u64>,
    repository: String,
    name: String,
    start_point: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitBranchRenameRequest {
    schema_version: Option<u64>,
    repository: String,
    old_name: String,
    new_name: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitBranchDeleteRequest {
    schema_version: Option<u64>,
    repository: String,
    names: Vec<String>,
    force: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitRemoteBranchDeleteRequest {
    schema_version: Option<u64>,
    repository: String,
    remote: String,
    branch: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitBranchUpstreamRequest {
    schema_version: Option<u64>,
    repository: String,
    branch: String,
    upstream: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitTagCreateRequest {
    schema_version: Option<u64>,
    repository: String,
    name: String,
    target: String,
    annotated: Option<bool>,
    message: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitTagNameRequest {
    schema_version: Option<u64>,
    repository: String,
    name: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitTagRemoteRequest {
    schema_version: Option<u64>,
    repository: String,
    remote: String,
    name: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitWorktreeCreateRequest {
    schema_version: Option<u64>,
    repository: String,
    destination: String,
    branch: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitOperationControlRequest {
    schema_version: Option<u64>,
    repository: String,
    action: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitGraphRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitLogRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    filters: Option<GitHistoryFilters>,
    limit: Option<u64>,
    cursor: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCommitRefRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    commit: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCommitCheckRequest {
    schema_version: Option<u64>,
    repository: String,
    message: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GitDiffDocumentRequest {
    #[serde(default)]
    schema_version: Option<u64>,
    repository: String,
    path: String,
    old: DomainDiffEndpoint,
    new: DomainDiffEndpoint,
    #[serde(default)]
    ignore_whitespace: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStashSaveRequest {
    schema_version: Option<u64>,
    repository: String,
    message: Option<String>,
    include_untracked: Option<bool>,
    keep_index: Option<bool>,
    paths: Vec<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStashIndexRequest {
    schema_version: Option<u64>,
    repository: String,
    index: u32,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStashDiffRequest {
    schema_version: Option<u64>,
    repository: String,
    index: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStashBranchRequest {
    schema_version: Option<u64>,
    repository: String,
    index: u32,
    branch: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitStashClearRequest {
    schema_version: Option<u64>,
    repository: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitResetRequest {
    schema_version: Option<u64>,
    repository: String,
    mode: GitResetMode,
    target: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitCommitsRequest {
    schema_version: Option<u64>,
    repository: String,
    commits: Vec<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitSimpleOperationRequest {
    schema_version: Option<u64>,
    repository: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GitRebaseStartRequest {
    #[serde(default)]
    schema_version: Option<u64>,
    repository: String,
    spec: GitRebaseSpec,
    #[allow(dead_code)]
    #[serde(default)]
    wait_ms: Option<u64>,
    #[serde(default)]
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitRebaseControlRequest {
    schema_version: Option<u64>,
    repository: String,
    action: String,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GitRebaseFixupRequest {
    schema_version: Option<u64>,
    repository: String,
    commit: String,
    allow_rewrite_pushed: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnStatusRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    include_unversioned: Option<bool>,
    include_ignored: Option<bool>,
    include_externals: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnDiffRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    compare: Option<CompareRequest>,
    ignore_whitespace: Option<bool>,
    include_properties: Option<bool>,
    max_bytes: Option<u64>,
    max_lines: Option<u64>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Serialize)]
struct SvnRevisionRange {
    #[serde(default)]
    from: Option<u64>,
    #[serde(default)]
    to: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnHistoryRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    revision_range: Option<SvnRevisionRange>,
    author: Option<String>,
    limit: Option<u64>,
    cursor: Option<String>,
    include_changed_paths: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnAddRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    depth: Option<String>,
    no_ignore: Option<bool>,
    force: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnRevertRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    depth: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnCommitRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    message: String,
    expected_working_copy_revision: Option<u64>,
    include_unversioned: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnUpdateRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    revision: Option<DiffEndpoint>,
    depth: Option<String>,
    ignore_externals: Option<bool>,
    force: Option<bool>,
    conflict_policy: Option<String>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnCleanupRequest {
    schema_version: Option<u64>,
    repository: String,
    remove_unversioned: Option<bool>,
    remove_ignored: Option<bool>,
    fix_recorded_timestamps: Option<bool>,
    vacuum_pristines: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnLockRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    comment: Option<String>,
    steal: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SvnUnlockRequest {
    schema_version: Option<u64>,
    repository: String,
    scope: Option<ScopeRequest>,
    break_lock: Option<bool>,
    wait_ms: Option<u64>,
    operation_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct OperationStatusRequest {
    schema_version: Option<u64>,
    operation_id: String,
    after_event_seq: Option<u64>,
    wait_ms: Option<u64>,
    include_events: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct OperationCancelRequest {
    schema_version: Option<u64>,
    operation_id: String,
    reason: Option<String>,
    wait_ms: Option<u64>,
}

#[derive(Clone, Debug)]
struct PreparedRepository {
    root: PathBuf,
    metadata: Option<PathBuf>,
    git_dir: Option<PathBuf>,
    common_dir: Option<PathBuf>,
}

struct CommandOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    cancelled: bool,
    timed_out: bool,
}

impl CommandOutput {
    fn success(&self) -> bool {
        self.status.success()
    }
    fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

fn command_deadline(execution_deadline: Option<u64>, timeout_ms: u64) -> Instant {
    let now = Instant::now() + Duration::from_millis(timeout_ms.min(MAX_OPERATION_TIMEOUT_MS));
    if let Some(deadline_ms) = execution_deadline {
        let remaining = deadline_ms.saturating_sub(unix_ms());
        if remaining > 0 {
            return now.min(Instant::now() + Duration::from_millis(remaining));
        }
    }
    now
}

fn prepare_git(path: &Path) -> Result<PreparedRepository, CoreError> {
    let cwd = repository_cwd(path)?;
    if let Some(repository) = crate::git::discover_repository_fast(&cwd) {
        return Ok(PreparedRepository {
            metadata: Some(repository.work_tree.join(".git")),
            root: repository.work_tree,
            git_dir: Some(repository.git_dir),
            common_dir: Some(repository.common_dir),
        });
    }
    let output = run_command(
        "git",
        &cwd,
        &[
            OsString::from("rev-parse"),
            OsString::from("--show-toplevel"),
            OsString::from("--absolute-git-dir"),
            OsString::from("--git-common-dir"),
        ],
        &AtomicBool::new(false),
        Instant::now() + Duration::from_secs(20),
        None,
    )?;
    if !output.success() {
        return Err(classify_command_error(
            VcsKind::Git,
            "repository discovery",
            &output,
        ));
    }
    let root_text = output.stdout_text().trim().to_string();
    if root_text.is_empty() {
        return Err(vcs_error(
            "vcs_not_repository",
            CoreErrorKind::NotFound,
            "Git did not report a worktree root",
            false,
            "Select a path inside a Git worktree.",
            Value::Null,
        ));
    }
    let mut lines = root_text.lines();
    let root = lines
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| vcs_internal("Git did not report a worktree root"))?;
    let git_dir = lines
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let common_dir = lines
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let root = dunce::canonicalize(root).unwrap_or_else(|_| PathBuf::from(root));
    let git_dir = git_dir.map(|value| resolve_git_path(&root, value));
    let common_dir = common_dir
        .map(|value| resolve_git_path(&root, value))
        .or_else(|| git_dir.clone());
    let metadata = Some(root.join(".git"));
    Ok(PreparedRepository {
        root,
        metadata,
        git_dir,
        common_dir,
    })
}

fn resolve_git_path(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    let path = if path.is_absolute() {
        path
    } else {
        base.join(path)
    };
    dunce::canonicalize(&path).unwrap_or(path)
}

fn prepare_svn(path: &Path) -> Result<PreparedRepository, CoreError> {
    let cwd = repository_cwd(path)?;
    let args = svn_base_args(["info", "--show-item", "wc-root"]);
    let output = run_command(
        "svn",
        &cwd,
        &args,
        &AtomicBool::new(false),
        Instant::now() + Duration::from_secs(20),
        None,
    )?;
    if !output.success() {
        return Err(classify_command_error(
            VcsKind::Svn,
            "repository discovery",
            &output,
        ));
    }
    let root_text = output.stdout_text().trim().to_string();
    if root_text.is_empty() {
        return Err(vcs_error(
            "vcs_not_repository",
            CoreErrorKind::NotFound,
            "SVN did not report a working copy root",
            false,
            "Select a path inside an SVN working copy.",
            Value::Null,
        ));
    }
    let root = dunce::canonicalize(&root_text).unwrap_or_else(|_| PathBuf::from(root_text));
    Ok(PreparedRepository {
        metadata: Some(root.join(".svn")),
        root,
        git_dir: None,
        common_dir: None,
    })
}

fn repository_cwd(path: &Path) -> Result<PathBuf, CoreError> {
    if path.exists() {
        let canonical = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if canonical.is_dir() {
            Ok(canonical)
        } else {
            canonical.parent().map(Path::to_path_buf).ok_or_else(|| {
                vcs_error(
                    "vcs_invalid_repository_path",
                    CoreErrorKind::InvalidInput,
                    "repository file has no parent directory",
                    false,
                    "Select a directory inside a repository.",
                    Value::Null,
                )
            })
        }
    } else {
        Err(vcs_error(
            "vcs_path_not_found",
            CoreErrorKind::NotFound,
            format!("repository path does not exist: {}", display_path(path)),
            false,
            "Refresh the directory or choose an existing repository path.",
            json!({"path": display_path(path)}),
        ))
    }
}

fn svn_base_args<const N: usize>(args: [&str; N]) -> Vec<OsString> {
    let mut values = args.into_iter().map(OsString::from).collect::<Vec<_>>();
    values.push(OsString::from("--non-interactive"));
    values.push(OsString::from("--no-auth-cache"));
    values
}

fn run_command(
    program: &str,
    cwd: &Path,
    args: &[OsString],
    cancel: &AtomicBool,
    deadline: Instant,
    operation: Option<&VcsOperation>,
) -> Result<CommandOutput, CoreError> {
    let mut command = Command::new(program);
    command
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("LC_ALL", "C");
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            vcs_error(
                "vcs_tool_not_installed",
                CoreErrorKind::External,
                format!("{program} is not installed or is not on PATH"),
                true,
                "Install the VCS command-line tool and ensure it is available on PATH.",
                json!({"program": program}),
            )
        } else {
            vcs_error(
                "vcs_io_error",
                CoreErrorKind::External,
                format!("failed to start {program}: {error}"),
                true,
                "Check command permissions and retry.",
                json!({"program": program}),
            )
        }
    })?;
    let stdin = child.stdin.take();
    drop(stdin);
    let stdout = child
        .stdout
        .take()
        .map(|stream| thread::spawn(move || read_capped(stream)));
    let stderr = child
        .stderr
        .take()
        .map(|stream| thread::spawn(move || read_capped(stream)));
    if let Some(operation) = operation {
        let _ = operation.progress(None, None, "steps");
    }
    let mut cancelled = false;
    let mut timed_out = false;
    let poll_interval = if operation.is_some() {
        POLL_INTERVAL
    } else {
        READ_POLL_INTERVAL
    };
    let final_status = loop {
        if cancel.load(Ordering::SeqCst) {
            cancelled = true;
            let _ = child.kill();
            break child.wait().map_err(process_wait_error)?;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait().map_err(process_wait_error)?;
        }
        match child.try_wait().map_err(process_wait_error)? {
            Some(status) => break status,
            None => thread::sleep(poll_interval),
        }
    };
    let stdout = stdout
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = stderr
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    Ok(CommandOutput {
        status: final_status,
        stdout,
        stderr,
        cancelled,
        timed_out,
    })
}

fn process_wait_error(error: std::io::Error) -> CoreError {
    vcs_error(
        "vcs_io_error",
        CoreErrorKind::External,
        format!("failed to wait for VCS process: {error}"),
        true,
        "Check for a blocked process and retry.",
        Value::Null,
    )
}

fn read_capped(mut reader: impl Read) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() < MAX_COMMAND_OUTPUT_BYTES {
                    let remaining = MAX_COMMAND_OUTPUT_BYTES - kept.len();
                    kept.extend_from_slice(&buffer[..read.min(remaining)]);
                }
            }
            Err(_) => break,
        }
    }
    kept
}

fn checked_output(
    kind: VcsKind,
    label: &str,
    output: CommandOutput,
) -> Result<CommandOutput, CoreError> {
    if output.cancelled {
        return Err(vcs_error(
            "vcs_cancelled",
            CoreErrorKind::Cancelled,
            format!("{label} was cancelled"),
            true,
            "Refresh status before retrying.",
            Value::Null,
        ));
    }
    if output.timed_out {
        return Err(vcs_error(
            "vcs_timeout",
            CoreErrorKind::Timeout,
            format!("{label} timed out"),
            true,
            "Increase the operation timeout or reduce the scope.",
            Value::Null,
        ));
    }
    if !output.success() {
        return Err(classify_command_error(kind, label, &output));
    }
    Ok(output)
}

fn classify_command_error(kind: VcsKind, label: &str, output: &CommandOutput) -> CoreError {
    let stderr = sanitize_output(&output.stderr_text());
    let lower = stderr.to_ascii_lowercase();
    let (code, error_kind, message, retryable, recovery) = if lower.contains("not a git repository")
        || lower.contains("is not a working copy")
        || lower.contains("e155007")
    {
        (
            "vcs_not_repository",
            CoreErrorKind::NotFound,
            "the selected path is not inside a supported repository",
            false,
            "Select a path inside a Git worktree or SVN working copy",
        )
    } else if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("permission denied (publickey")
        || lower.contains("authorization failed")
        || lower.contains("authentication required")
        || lower.contains("e170001")
    {
        (
            "vcs_authentication_required",
            CoreErrorKind::Forbidden,
            "the repository requires credentials",
            true,
            "Configure a credential helper, SSH agent, or signing agent and retry",
        )
    } else if lower.contains("could not resolve host")
        || lower.contains("unable to access")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("network is unreachable")
        || lower.contains("e670002")
    {
        (
            "vcs_network_unreachable",
            CoreErrorKind::External,
            "the remote repository is unreachable",
            true,
            "Check the network, proxy, and remote URL, then retry",
        )
    } else if lower.contains("non-fast-forward") || lower.contains("[rejected]") {
        (
            "git_push_rejected",
            CoreErrorKind::Conflict,
            "the remote rejected the push",
            true,
            "Fetch and integrate remote changes, then push again",
        )
    } else if lower.contains("please tell me who you are")
        || lower.contains("author identity unknown")
        || lower.contains("unable to auto-detect email address")
    {
        (
            "git_identity_missing",
            CoreErrorKind::PreconditionFailed,
            "Git author identity is not configured",
            false,
            "Configure user.name and user.email",
        )
    } else if lower.contains("unmerged files") || lower.contains("needs merge") {
        (
            "git_conflict_unresolved",
            CoreErrorKind::Conflict,
            "the repository still has unresolved conflicts",
            true,
            "Resolve all unmerged paths and retry",
        )
    } else if lower.contains("hook declined") || lower.contains("hook failed") {
        (
            "git_hook_failed",
            CoreErrorKind::External,
            "a Git hook rejected the operation",
            true,
            "Inspect the hook output, fix the hook condition, and retry",
        )
    } else if lower.contains("gpg failed")
        || lower.contains("signing failed")
        || lower.contains("failed to write commit object") && lower.contains("sign")
    {
        (
            "git_signing_failed",
            CoreErrorKind::External,
            "Git signing failed",
            true,
            "Fix GPG or SSH signing configuration and retry",
        )
    } else if lower.contains("out of date")
        || lower.contains("e160028")
        || lower.contains("e155011")
    {
        (
            "svn_out_of_date",
            CoreErrorKind::Conflict,
            "the SVN working copy is out of date",
            true,
            "Update the working copy and review changes before retrying",
        )
    } else if lower.contains("conflict")
        || lower.contains("conflicted")
        || lower.contains("e155015")
    {
        (
            "svn_conflict",
            CoreErrorKind::Conflict,
            "SVN reported an unresolved conflict",
            true,
            "Resolve item or property conflicts and retry",
        )
    } else if lower.contains("cleanup")
        || lower.contains("working copy locked")
        || lower.contains("e155004")
    {
        (
            "svn_cleanup_required",
            CoreErrorKind::Conflict,
            "SVN requires working-copy cleanup",
            true,
            "Run svn_cleanup and retry",
        )
    } else if lower.contains("locked") {
        (
            "svn_locked",
            CoreErrorKind::Conflict,
            "an SVN path is locked",
            true,
            "Wait for the lock to be released or explicitly break it",
        )
    } else {
        (
            "vcs_io_error",
            CoreErrorKind::External,
            match kind {
                VcsKind::Git => "Git command failed",
                VcsKind::Svn => "SVN command failed",
            },
            true,
            "Inspect command_output and the repository state, then retry",
        )
    };
    vcs_error(
        code,
        error_kind,
        format!("{label}: {message}"),
        retryable,
        recovery,
        json!({"command_output": stderr, "exit_code": output.status.code()}),
    )
}

fn run_git(
    args: impl IntoIterator<Item = impl Into<OsString>>,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
    operation: Option<&VcsOperation>,
) -> Result<CommandOutput, CoreError> {
    let args = args.into_iter().map(Into::into).collect::<Vec<OsString>>();
    run_command("git", &prepared.root, &args, cancel, deadline, operation)
}

fn run_svn(
    args: impl IntoIterator<Item = impl Into<OsString>>,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
    operation: Option<&VcsOperation>,
) -> Result<CommandOutput, CoreError> {
    let mut args = args.into_iter().map(Into::into).collect::<Vec<OsString>>();
    let insert_at = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    args.splice(
        insert_at..insert_at,
        [
            OsString::from("--non-interactive"),
            OsString::from("--no-auth-cache"),
        ],
    );
    run_command("svn", &prepared.root, &args, cancel, deadline, operation)
}

fn normalise_scope(
    prepared: &PreparedRepository,
    scope: Option<&ScopeRequest>,
) -> Result<Vec<String>, CoreError> {
    let Some(scope) = scope else {
        return Ok(Vec::new());
    };
    let paths = scope.paths();
    if matches!(scope, ScopeRequest::Paths { paths } if paths.is_empty()) {
        return Err(vcs_error(
            "vcs_scope_empty",
            CoreErrorKind::InvalidInput,
            "scope.paths must not be empty",
            false,
            "Provide at least one repository-relative path.",
            Value::Null,
        ));
    }
    paths
        .into_iter()
        .map(|value| safe_relative_path(&prepared.root, value))
        .collect()
}

fn safe_relative_path(root: &Path, value: &str) -> Result<String, CoreError> {
    let value = required_nonempty(value, "path")?;
    if value.contains('\0') {
        return Err(invalid_vcs_path(value));
    }
    let candidate = Path::new(value);
    let relative = if candidate.is_absolute() {
        candidate.strip_prefix(root).map_err(|_| {
            vcs_error(
                "vcs_path_outside_repository",
                CoreErrorKind::InvalidInput,
                format!("path is outside repository: {value}"),
                false,
                "Use a path inside the selected repository.",
                json!({"path": value}),
            )
        })?
    } else {
        candidate
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(invalid_vcs_path(value));
            }
        }
    }
    if parts.is_empty() {
        Ok(".".to_string())
    } else {
        Ok(parts.join("/"))
    }
}

fn invalid_vcs_path(value: &str) -> CoreError {
    vcs_error(
        "vcs_invalid_path",
        CoreErrorKind::InvalidInput,
        format!("invalid repository-relative path: {value}"),
        false,
        "Remove absolute prefixes, parent components, and NUL bytes.",
        json!({"path": value}),
    )
}

fn scope_output(prepared: &PreparedRepository, scope: Option<&ScopeRequest>) -> Value {
    scope
        .map(ScopeRequest::output_value)
        .unwrap_or_else(|| json!({"kind": "repository", "root": display_path(&prepared.root)}))
}

#[derive(Clone, Debug, Default)]
struct GitStatusEntry {
    path: String,
    old_path: Option<String>,
    status: String,
    mode: Option<String>,
    submodule: bool,
    staged: bool,
}

fn git_status(
    request: &GitStatusRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    required_nonempty(&request.repository, "repository")?;
    if let (Some(git_dir), Some(common_dir)) = (&prepared.git_dir, &prepared.common_dir) {
        return git_status_fast(request, prepared, git_dir, common_dir);
    }
    let paths = normalise_scope(prepared, request.scope.as_ref())?;
    let head_oid = git_head_oid(prepared, cancel, deadline)?;
    let branch = git_branch_name(prepared, cancel, deadline)?;
    let upstream = git_upstream(prepared, cancel, deadline)?;
    let (ahead, behind) = upstream
        .as_deref()
        .map(|upstream| git_ahead_behind(prepared, upstream, cancel, deadline).unwrap_or((0, 0)))
        .unwrap_or((0, 0));
    let operation = git_operation_state(prepared, cancel, deadline)?;

    let mut args = vec![
        "status".to_string(),
        "--porcelain=v1".to_string(),
        "-z".to_string(),
    ];
    args.push(if request.include_untracked.unwrap_or(true) {
        "--untracked-files=all".to_string()
    } else {
        "--untracked-files=no".to_string()
    });
    args.push(if request.include_ignored.unwrap_or(false) {
        "--ignored=matching".to_string()
    } else {
        "--ignored=no".to_string()
    });
    args.push("--".to_string());
    args.extend(paths.iter().cloned());
    let output = checked_output(
        VcsKind::Git,
        "git status",
        run_git(args, prepared, cancel, deadline, None)?,
    )?;
    let mut changes = parse_git_status_entries(&output.stdout);
    if !request.include_untracked.unwrap_or(true) {
        changes.retain(|entry| !matches!(entry.status.as_str(), "untracked" | "ignored"));
    }
    if !request.include_ignored.unwrap_or(false) {
        changes.retain(|entry| entry.status != "ignored");
    }
    let (staged, unstaged, untracked, conflicted, ignored) = group_git_changes(&changes);
    let state_revision = revision_id(
        "gitrev",
        &[
            head_oid.as_deref().unwrap_or("unborn").as_bytes(),
            upstream.as_deref().unwrap_or("").as_bytes(),
            &output.stdout,
        ],
    );
    let head = match (branch.as_deref(), head_oid.as_deref()) {
        (Some(name), Some(oid)) => json!({"kind": "branch", "name": name,
            "oid": oid, "short_oid": short_oid(oid)}),
        (Some(name), None) => json!({"kind": "unborn", "name": name,
            "oid": null, "short_oid": null}),
        (None, Some(oid)) => json!({"kind": "detached", "name": null,
            "oid": oid, "short_oid": short_oid(oid)}),
        (None, None) => json!({"kind": "unborn", "name": null, "oid": null, "short_oid": null}),
    };
    const GITLINK_WARNING: &str = "Gitlinks are reported as ordinary path entries in this slice.";
    let mut warnings = Vec::new();
    if request.include_gitlinks.unwrap_or(true)
        && output.stdout.windows(2).any(|pair| pair == b" S")
    {
        warnings.push(json!({"code": "gitlink_summary_only", "message": GITLINK_WARNING}));
    }
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "repository": {
            "vcs": "git", "root": display_path(&prepared.root),
            "work_tree": display_path(&prepared.root),
            "metadata_dir": prepared.metadata.as_ref().map(|value| display_path(value)),
            "common_dir": prepared.metadata.as_ref().map(|value| display_path(value)),
            "worktree_kind": if prepared.metadata.as_ref().is_some_and(|value| value.is_file()) {"linked"} else {"main"},
            "worktree_id": prepared.root.file_name().map(|v| v.to_string_lossy().into_owned()).unwrap_or_else(|| "main".into()),
            "head": head, "upstream": upstream, "ahead": ahead, "behind": behind,
            "operation": operation, "state_revision": state_revision,
        },
        "changes": {
            "staged": staged, "unstaged": unstaged, "untracked": untracked,
            "conflicted": conflicted, "ignored": ignored,
        },
        "counts": {
            "staged": staged.len(), "unstaged": unstaged.len(), "untracked": untracked.len(),
            "conflicted": conflicted.len(), "ignored": ignored.len(),
        },
        "conflicts": conflicted,
        "warnings": warnings,
    }))
}

fn git_status_fast(
    request: &GitStatusRequest,
    prepared: &PreparedRepository,
    git_dir: &Path,
    common_dir: &Path,
) -> Result<Value, CoreError> {
    let repository = crate::git::GitRepository {
        work_tree: prepared.root.clone(),
        git_dir: git_dir.to_path_buf(),
        common_dir: common_dir.to_path_buf(),
    };
    let scope_paths = normalise_scope(prepared, request.scope.as_ref())?;
    let (changes, raw_status) = crate::git_changes::repository_changes_for_menu_scoped(
        &repository,
        request.include_ignored.unwrap_or(false),
        &scope_paths,
    )
    .map_err(|error| domain_error("Git status", error))?;
    let in_scope = |path: &str| {
        scope_paths.is_empty()
            || scope_paths.iter().any(|scope| {
                scope == "."
                    || path == scope
                    || path
                        .strip_prefix(scope)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
    };
    let include_untracked = request.include_untracked.unwrap_or(true);
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let mut conflicted = Vec::new();
    let mut ignored = Vec::new();
    for file in changes.files.iter() {
        if !in_scope(&file.path)
            || (!include_untracked
                && matches!(file.group, crate::git_changes::GitChangeGroup::Untracked))
        {
            continue;
        }
        let value = json!({
            "path": file.path,
            "old_path": file.old_path,
            "status": git_changes_status_name(file.status, file.raw_status_code),
            "mode": Value::Null,
            "submodule": false,
        });
        match file.group {
            crate::git_changes::GitChangeGroup::Staged => staged.push(value),
            crate::git_changes::GitChangeGroup::Unstaged => unstaged.push(value),
            crate::git_changes::GitChangeGroup::Untracked => untracked.push(value),
            crate::git_changes::GitChangeGroup::Conflicted => conflicted.push(value),
            crate::git_changes::GitChangeGroup::Ignored => ignored.push(value),
        }
    }
    let head_oid = match changes.head.as_ref() {
        Some(crate::git::GitHead::Branch { oid, .. }) => oid.as_deref(),
        Some(crate::git::GitHead::Detached { oid }) => Some(oid.as_str()),
        Some(crate::git::GitHead::Unborn { .. }) | None => None,
    };
    let state_revision = revision_id(
        "gitrev",
        &[
            head_oid.unwrap_or("unborn").as_bytes(),
            changes.upstream.as_deref().unwrap_or("").as_bytes(),
            &raw_status,
        ],
    );
    let head = match changes.head.as_ref() {
        Some(crate::git::GitHead::Branch { name, oid }) => match oid {
            Some(oid) => json!({
                "kind": "branch", "name": name, "oid": oid, "short_oid": short_oid(oid)
            }),
            None => json!({"kind": "unborn", "name": name, "oid": null, "short_oid": null}),
        },
        Some(crate::git::GitHead::Detached { oid }) => json!({
            "kind": "detached", "name": null, "oid": oid, "short_oid": short_oid(oid)
        }),
        Some(crate::git::GitHead::Unborn { name }) => {
            json!({"kind": "unborn", "name": name, "oid": null, "short_oid": null})
        }
        None => json!({"kind": "unborn", "name": null, "oid": null, "short_oid": null}),
    };
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "repository": {
            "vcs": "git", "root": display_path(&prepared.root),
            "work_tree": display_path(&prepared.root),
            "metadata_dir": prepared.metadata.as_ref().map(|value| display_path(value)),
            "common_dir": prepared.common_dir.as_ref().map(|value| display_path(value)),
            "worktree_kind": if prepared.metadata.as_ref().is_some_and(|value| value.is_file()) {
                "linked"
            } else {
                "main"
            },
            "worktree_id": prepared.root.file_name().map(|v| v.to_string_lossy().into_owned())
                .unwrap_or_else(|| "main".into()),
            "head": head, "upstream": changes.upstream, "ahead": changes.ahead,
            "behind": changes.behind, "operation": git_operation_state_name(changes.operation),
            "state_revision": state_revision,
        },
        "changes": {
            "staged": staged, "unstaged": unstaged, "untracked": untracked,
            "conflicted": conflicted, "ignored": ignored,
        },
        "counts": {
            "staged": staged.len(), "unstaged": unstaged.len(), "untracked": untracked.len(),
            "conflicted": conflicted.len(), "ignored": ignored.len(),
        },
        "conflicts": conflicted,
        "warnings": [],
    }))
}

fn git_changes_status_name(status: crate::fs::VcsStatus, raw_code: Option<char>) -> &'static str {
    match raw_code {
        Some('T') => return "type_changed",
        Some('C') => return "copied",
        _ => {}
    }
    match status {
        crate::fs::VcsStatus::Modified => "modified",
        crate::fs::VcsStatus::Added => "added",
        crate::fs::VcsStatus::Deleted => "deleted",
        crate::fs::VcsStatus::Renamed => "renamed",
        crate::fs::VcsStatus::Untracked => "untracked",
        crate::fs::VcsStatus::Ignored => "ignored",
        crate::fs::VcsStatus::Conflicted => "conflicted",
        crate::fs::VcsStatus::PropertyModified => "property_modified",
        crate::fs::VcsStatus::Missing => "missing",
        crate::fs::VcsStatus::External => "external",
    }
}

fn git_operation_state_name(state: Option<crate::git::GitOperationState>) -> Option<&'static str> {
    match state? {
        crate::git::GitOperationState::Rebasing => Some("rebase"),
        crate::git::GitOperationState::Merging => Some("merge"),
        crate::git::GitOperationState::CherryPicking => Some("cherry-pick"),
        crate::git::GitOperationState::Reverting => Some("revert"),
        crate::git::GitOperationState::Bisecting => Some("bisect"),
    }
}

fn git_head_oid(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Option<String>, CoreError> {
    if let Some(oid) = read_head_oid_fast(prepared) {
        return Ok(oid);
    }
    let output = run_git(
        ["rev-parse", "--verify", "HEAD"],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    if !output.success() {
        return Ok(None);
    }
    Ok(Some(output.stdout_text().trim().to_string()).filter(|value| !value.is_empty()))
}

fn read_head_oid_fast(prepared: &PreparedRepository) -> Option<Option<String>> {
    let git_dir = prepared.git_dir.as_deref()?;
    let common_dir = prepared.common_dir.as_deref().unwrap_or(git_dir);
    if common_dir.join("reftable").is_dir() {
        return None;
    }
    let mut value = std::fs::read_to_string(git_dir.join("HEAD"))
        .ok()?
        .trim()
        .to_string();
    for _ in 0..8 {
        if valid_git_oid(&value) {
            return Some(Some(value));
        }
        let refname = value.strip_prefix("ref:")?.trim();
        if !safe_git_refname(refname) {
            return None;
        }
        let Some(next) = read_ref_fast(git_dir, common_dir, refname) else {
            return Some(None);
        };
        value = next;
    }
    None
}

fn read_ref_fast(git_dir: &Path, common_dir: &Path, refname: &str) -> Option<String> {
    for base in [git_dir, common_dir] {
        if let Ok(value) = std::fs::read_to_string(base.join(refname)) {
            return Some(value.trim().to_string());
        }
    }
    let packed = std::fs::read_to_string(common_dir.join("packed-refs")).ok()?;
    packed.lines().find_map(|line| {
        if line.starts_with('#') || line.starts_with('^') {
            return None;
        }
        let (oid, name) = line.split_once(' ')?;
        (name.trim_end() == refname).then(|| oid.trim().to_string())
    })
}

fn safe_git_refname(refname: &str) -> bool {
    refname.starts_with("refs/")
        && !refname.contains('\0')
        && !refname.contains('\\')
        && refname
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | ".."))
}

fn valid_git_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn git_branch_name(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Option<String>, CoreError> {
    let output = run_git(
        ["symbolic-ref", "--quiet", "--short", "HEAD"],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    Ok(output
        .success()
        .then(|| output.stdout_text().trim().to_string())
        .filter(|value| !value.is_empty()))
}
fn git_upstream(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Option<String>, CoreError> {
    let output = run_git(
        ["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    Ok(output
        .success()
        .then(|| output.stdout_text().trim().to_string())
        .filter(|value| !value.is_empty()))
}
fn git_ahead_behind(
    prepared: &PreparedRepository,
    upstream: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(u64, u64), CoreError> {
    let output = run_git(
        [
            "rev-list",
            "--left-right",
            "--count",
            &format!("HEAD...{upstream}"),
        ],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    if !output.success() {
        return Ok((0, 0));
    }
    let text = output.stdout_text();
    let mut values = text.split_whitespace();
    Ok((
        values.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        values.next().and_then(|v| v.parse().ok()).unwrap_or(0),
    ))
}
fn git_operation_state(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Option<String>, CoreError> {
    let git_dir = if let Some(git_dir) = prepared.git_dir.clone() {
        git_dir
    } else {
        let output = run_git(["rev-parse", "--git-dir"], prepared, cancel, deadline, None)?;
        if !output.success() {
            return Ok(None);
        }
        prepared.root.join(output.stdout_text().trim())
    };
    let checks = [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ];
    for (name, label) in checks {
        if git_dir.join(name).exists() {
            return Ok(Some(label.to_string()));
        }
    }
    Ok(None)
}

fn parse_git_status_entries(bytes: &[u8]) -> Vec<GitStatusEntry> {
    let mut entries = Vec::new();
    let mut records = bytes.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if record.len() < 4 || record.get(2) != Some(&b' ') {
            continue;
        }
        let x = record[0] as char;
        let y = record[1] as char;
        let path = String::from_utf8_lossy(&record[3..]).replace('\\', "/");
        let mut old_path = None;
        if matches!(x, 'R' | 'C') {
            old_path = records
                .next()
                .map(|value| String::from_utf8_lossy(value).replace('\\', "/"));
        }
        let conflict = matches!(
            (x, y),
            ('D', 'D')
                | ('A', 'U')
                | ('U', 'D')
                | ('U', 'A')
                | ('D', 'U')
                | ('A', 'A')
                | ('U', 'U')
        );
        if conflict {
            entries.push(GitStatusEntry {
                path,
                old_path,
                status: "conflicted".into(),
                mode: None,
                submodule: false,
                staged: true,
            });
            continue;
        }
        if x == '?' && y == '?' {
            entries.push(GitStatusEntry {
                path,
                old_path,
                status: "untracked".into(),
                mode: None,
                submodule: false,
                staged: false,
            });
            continue;
        }
        if x == '!' && y == '!' {
            entries.push(GitStatusEntry {
                path,
                old_path,
                status: "ignored".into(),
                mode: None,
                submodule: false,
                staged: false,
            });
            continue;
        }
        if x != ' ' {
            entries.push(GitStatusEntry {
                path: path.clone(),
                old_path: old_path.clone(),
                status: git_status_name(x),
                mode: None,
                submodule: false,
                staged: true,
            });
        }
        if y != ' ' {
            entries.push(GitStatusEntry {
                path,
                old_path,
                status: git_status_name(y),
                mode: None,
                submodule: false,
                staged: false,
            });
        }
    }
    entries
}

fn git_status_name(code: char) -> String {
    match code {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "type_changed",
        'U' => "conflicted",
        '?' => "untracked",
        '!' => "ignored",
        _ => "modified",
    }
    .to_string()
}

type GitGroups = (Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>);
fn group_git_changes(entries: &[GitStatusEntry]) -> GitGroups {
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let mut conflicted = Vec::new();
    let mut ignored = Vec::new();
    for entry in entries {
        let value = json!({"path": entry.path, "old_path": entry.old_path,
            "status": entry.status, "mode": entry.mode, "submodule": entry.submodule});
        match entry.status.as_str() {
            "untracked" => untracked.push(value),
            "ignored" => ignored.push(value),
            "conflicted" => conflicted.push(value),
            _ if entry.staged => staged.push(value),
            _ => unstaged.push(value),
        }
    }
    (staged, unstaged, untracked, conflicted, ignored)
}
fn git_diff(
    request: &GitDiffRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let paths = normalise_scope(prepared, request.scope.as_ref())?;
    let max_bytes = request.max_bytes.unwrap_or(DEFAULT_DIFF_MAX_BYTES).max(1);
    let max_lines = request.max_lines.unwrap_or(DEFAULT_DIFF_MAX_LINES).max(1);
    let mut args = vec![
        "diff".to_string(),
        "--no-ext-diff".to_string(),
        "--no-textconv".to_string(),
        "--no-color".to_string(),
        "--find-renames".to_string(),
        format!("--unified={}", request.context_lines.unwrap_or(3).min(100)),
    ];
    if request.ignore_whitespace.unwrap_or(false) {
        args.push("-w".into());
    }
    let (old_value, new_value) = append_git_diff_endpoints(
        &mut args,
        request.compare.as_ref(),
        prepared,
        cancel,
        deadline,
    )?;
    args.push("--".into());
    args.extend(paths.iter().cloned());
    let output = checked_output(
        VcsKind::Git,
        "git diff",
        run_git(args, prepared, cancel, deadline, None)?,
    )?;
    let mut parsed = parse_unified_diff(&output.stdout, max_bytes, max_lines);
    for file in &mut parsed.files {
        let token_basis = format!(
            "{}:{}:{}:{}",
            display_path(&prepared.root),
            old_value,
            new_value,
            file.get("path").and_then(Value::as_str).unwrap_or("")
        );
        file.as_object_mut().expect("diff file object").insert(
            "selection_token".into(),
            json!(revision_id(
                "gdiff",
                &[token_basis.as_bytes(), &output.stdout]
            )),
        );
    }
    Ok(json!({
        "schema_version": SCHEMA_VERSION, "repository_root": display_path(&prepared.root),
        "old": old_value, "new": new_value, "files": parsed.files, "totals": parsed.totals,
        "warnings": parsed.warnings,
    }))
}

fn append_git_diff_endpoints(
    args: &mut Vec<String>,
    compare: Option<&CompareRequest>,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(Value, Value), CoreError> {
    let Some(compare) = compare else {
        args.push("HEAD".into());
        return Ok((
            json!({"kind": "treeish", "revision": "HEAD", "display": "HEAD"}),
            json!({"kind": "worktree", "display": "Working tree"}),
        ));
    };
    let old = endpoint_value(&compare.old, true)?;
    let new = endpoint_value(&compare.new, false)?;
    match (&compare.old, &compare.new) {
        (DiffEndpoint::Treeish { revision }, DiffEndpoint::Worktree) => args.push(revision.clone()),
        (DiffEndpoint::Treeish { revision }, DiffEndpoint::Index) => {
            args.push("--cached".into());
            args.push(revision.clone());
        }
        (DiffEndpoint::Index, DiffEndpoint::Worktree) => {}
        (DiffEndpoint::Treeish { revision: old }, DiffEndpoint::Treeish { revision: new }) => {
            args.push(old.clone());
            args.push(new.clone());
        }
        (DiffEndpoint::MergeBase { left, right }, DiffEndpoint::Treeish { revision }) => {
            let base = checked_output(
                VcsKind::Git,
                "git merge-base",
                run_git(
                    ["merge-base", left, right],
                    prepared,
                    cancel,
                    deadline,
                    None,
                )?,
            )?;
            args.push(base.stdout_text().trim().to_string());
            args.push(revision.clone());
        }
        (DiffEndpoint::Treeish { revision }, DiffEndpoint::Head) => {
            args.push(revision.clone());
            args.push("HEAD".into());
        }
        (_, DiffEndpoint::Head) => args.push("HEAD".into()),
        (DiffEndpoint::Base, DiffEndpoint::Worktree) => {}
        _ => {
            return Err(CoreError::invalid_args(
                "unsupported Git diff endpoint pair",
            ));
        }
    }
    Ok((old, new))
}
fn endpoint_value(endpoint: &DiffEndpoint, old: bool) -> Result<Value, CoreError> {
    match endpoint {
        DiffEndpoint::Treeish { revision } => {
            Ok(json!({"kind": "treeish", "revision": revision, "display": revision}))
        }
        DiffEndpoint::Index => Ok(json!({"kind": "index", "display": "Index"})),
        DiffEndpoint::Worktree => Ok(json!({"kind": "worktree", "display": "Working tree"})),
        DiffEndpoint::MergeBase { left, right } => {
            Ok(json!({"kind": "merge_base", "left": left, "right": right,
            "display": format!("{left}...{right}")}))
        }
        DiffEndpoint::Base => {
            if old {
                Ok(json!({"kind": "base", "display": "BASE"}))
            } else {
                Err(CoreError::invalid_args(
                    "BASE is only valid as the old endpoint",
                ))
            }
        }
        DiffEndpoint::Head => Ok(json!({"kind": "head", "display": "HEAD"})),
        DiffEndpoint::Number { value } => {
            Ok(json!({"kind": "number", "revision": value, "display": value.to_string()}))
        }
    }
}

struct ParsedDiff {
    files: Vec<Value>,
    totals: Value,
    warnings: Vec<Value>,
}

fn parse_unified_diff(bytes: &[u8], max_bytes: u64, max_lines: u64) -> ParsedDiff {
    let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    let mut files = Vec::new();
    let mut current: Option<Value> = None;
    let mut current_hunks = Vec::new();
    let mut current_hunk: Option<Value> = None;
    let mut old_line_cursor = 0_u64;
    let mut new_line_cursor = 0_u64;
    let mut added = 0_u64;
    let mut removed = 0_u64;
    let mut binary = 0_u64;
    let mut output_bytes = 0_u64;
    let mut output_lines = 0_u64;
    let mut truncated = false;
    let push_current =
        |files: &mut Vec<Value>, current: &mut Option<Value>, hunks: &mut Vec<Value>| {
            if let Some(mut file) = current.take() {
                if let Some(object) = file.as_object_mut() {
                    object.insert("hunks".into(), json!(std::mem::take(hunks)));
                }
                files.push(file);
            }
        };
    for line in text.lines() {
        output_bytes = output_bytes.saturating_add(line.len() as u64 + 1);
        output_lines = output_lines.saturating_add(1);
        if output_bytes > max_bytes || output_lines > max_lines {
            truncated = true;
            break;
        }
        if let Some(path) = line.strip_prefix("Index: ") {
            if let Some(hunk) = current_hunk.take() {
                current_hunks.push(hunk);
            }
            push_current(&mut files, &mut current, &mut current_hunks);
            current = Some(json!({"path": path.replace('\\', "/"), "old_path": null,
                "status": "modified", "binary": false, "truncated": false,
                "selection_token": null, "hunks": []}));
            continue;
        }
        if let Some(_path) = line.strip_prefix("--- ") {
            if line.starts_with("--- /dev/null")
                && let Some(file) = current.as_mut().and_then(Value::as_object_mut)
            {
                file.insert("status".into(), json!("added"));
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("+++ ") {
            if line.starts_with("+++ /dev/null") {
                if let Some(file) = current.as_mut().and_then(Value::as_object_mut) {
                    file.insert("status".into(), json!("deleted"));
                }
            } else if let Some(file) = current.as_mut().and_then(Value::as_object_mut) {
                let path = path
                    .split('\t')
                    .next()
                    .unwrap_or(path)
                    .trim_start_matches("b/");
                file.insert("path".into(), json!(path));
            }
            continue;
        }
        if line.starts_with("diff --git ") {
            if let Some(hunk) = current_hunk.take() {
                current_hunks.push(hunk);
            }
            push_current(&mut files, &mut current, &mut current_hunks);
            let (old_path, new_path) = parse_diff_git_paths(line);
            current = Some(json!({"path": new_path.or(old_path).unwrap_or_default(),
                "old_path": null, "status": "modified", "binary": false, "truncated": false,
                "selection_token": null, "hunks": []}));
            continue;
        }
        let Some(file) = current.as_mut() else {
            continue;
        };
        let object = file.as_object_mut().expect("diff file object");
        if line.starts_with("new file mode") {
            object.insert("status".into(), json!("added"));
        } else if line.starts_with("deleted file mode") {
            object.insert("status".into(), json!("deleted"));
        } else if let Some(value) = line.strip_prefix("rename from ") {
            object.insert("old_path".into(), json!(value));
            object.insert("status".into(), json!("renamed"));
        } else if let Some(value) = line.strip_prefix("rename to ") {
            object.insert("path".into(), json!(value));
        } else if let Some(value) = line.strip_prefix("copy from ") {
            object.insert("old_path".into(), json!(value));
            object.insert("status".into(), json!("copied"));
        } else if let Some(value) = line.strip_prefix("copy to ") {
            object.insert("path".into(), json!(value));
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            object.insert("binary".into(), json!(true));
            binary += 1;
        } else if let Some(header) = line.strip_prefix("@@ ") {
            if let Some(hunk) = current_hunk.take() {
                current_hunks.push(hunk);
            }
            let (old_start, old_count, new_start, new_count) = parse_hunk_header(header);
            old_line_cursor = old_start;
            new_line_cursor = new_start;
            current_hunk = Some(
                json!({"index": current_hunks.len(), "header": format!("@@ {header}"),
                "old_start": old_start, "old_count": old_count, "new_start": new_start,
                "new_count": new_count, "lines": []}),
            );
        } else if let Some(hunk) = current_hunk.as_mut()
            && (line.starts_with('+') || line.starts_with('-') || line.starts_with(' '))
        {
            let kind = if line.starts_with('+') {
                "added"
            } else if line.starts_with('-') {
                "removed"
            } else {
                "context"
            };
            if kind == "added" {
                added += 1;
            }
            if kind == "removed" {
                removed += 1;
            }
            let (old_line, new_line) = match kind {
                "context" => {
                    let lines = (Some(old_line_cursor), Some(new_line_cursor));
                    old_line_cursor = old_line_cursor.saturating_add(1);
                    new_line_cursor = new_line_cursor.saturating_add(1);
                    lines
                }
                "removed" => {
                    let lines = (Some(old_line_cursor), None);
                    old_line_cursor = old_line_cursor.saturating_add(1);
                    lines
                }
                _ => {
                    let lines = (None, Some(new_line_cursor));
                    new_line_cursor = new_line_cursor.saturating_add(1);
                    lines
                }
            };
            let hunk_object = hunk.as_object_mut().expect("hunk object");
            let lines = hunk_object
                .get_mut("lines")
                .and_then(Value::as_array_mut)
                .expect("hunk lines");
            lines.push(json!({"kind": kind, "text": line.get(1..).unwrap_or(""),
                "old_line": old_line, "new_line": new_line, "word_ranges": []}));
        }
    }
    if let Some(hunk) = current_hunk.take() {
        current_hunks.push(hunk);
    }
    push_current(&mut files, &mut current, &mut current_hunks);
    let warnings = if truncated {
        vec![json!({"code": "diff_truncated",
        "message": "Diff output exceeded max_bytes or max_lines and was truncated."})]
    } else {
        Vec::new()
    };
    let file_count = files.len();
    ParsedDiff {
        files,
        totals: json!({"files": file_count, "added_lines": added,
        "removed_lines": removed, "binary_files": binary, "truncated": truncated}),
        warnings,
    }
}

fn parse_diff_git_paths(line: &str) -> (Option<String>, Option<String>) {
    let rest = line.trim_start_matches("diff --git ");
    let Some(split) = rest.find(" b/") else {
        return (None, None);
    };
    let old = rest.get(2..split).map(str::to_string);
    let new = rest.get(split + 3..).map(str::to_string);
    (unquote_git_path(old), unquote_git_path(new))
}
fn unquote_git_path(value: Option<String>) -> Option<String> {
    value.map(|value| {
        value
            .trim_matches('"')
            .trim_start_matches("a/")
            .trim_start_matches("b/")
            .to_string()
    })
}
fn parse_hunk_header(value: &str) -> (u64, u64, u64, u64) {
    let mut parts = value.split_whitespace();
    let old = parts.next().unwrap_or("-0,0").trim_start_matches('-');
    let new = parts.next().unwrap_or("+0,0").trim_start_matches('+');
    let parse = |value: &str| {
        let mut split = value.split(',');
        (
            split.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            split.next().and_then(|v| v.parse().ok()).unwrap_or(1),
        )
    };
    let (old_start, old_count) = parse(old);
    let (new_start, new_count) = parse(new);
    (old_start, old_count, new_start, new_count)
}

fn short_oid(oid: &str) -> String {
    oid.chars().take(7).collect()
}
fn revision_id(prefix: &str, parts: &[&[u8]]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part);
        digest.update([0]);
    }
    format!("{prefix}_{}", hex_prefix(&digest.finalize(), 16))
}
fn hex_prefix(bytes: &[u8], chars: usize) -> String {
    let mut value = String::new();
    for byte in bytes {
        value.push_str(&format!("{byte:02x}"));
        if value.len() >= chars {
            break;
        }
    }
    value.truncate(chars);
    value
}

fn git_history(
    request: &GitHistoryRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let mut paths = normalise_scope(prepared, request.scope.as_ref())?;
    let filters = request.filters.clone().unwrap_or_default();
    if let Some(path) = filters
        .path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        paths.push(safe_relative_path(&prepared.root, path)?);
    }
    let head = git_head_oid(prepared, cancel, deadline)?;
    let limit = request
        .limit
        .unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, MAX_HISTORY_LIMIT) as usize;
    let scope_basis = serde_json::to_string(&request.scope).unwrap_or_default();
    let filter_basis = serde_json::to_string(&filters).unwrap_or_default();
    let cursor_basis = revision_id(
        "vch",
        &[
            display_path(&prepared.root).as_bytes(),
            head.as_deref().unwrap_or("unborn").as_bytes(),
            scope_basis.as_bytes(),
            filter_basis.as_bytes(),
        ],
    );
    let offset = decode_cursor(request.cursor.as_deref(), &cursor_basis)?;
    let mut args = vec![
        "log".to_string(),
        format!("--max-count={}", limit.saturating_add(1)),
        "--date=unix".to_string(),
        "--decorate=short".to_string(),
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%s%x1f%D%x1e".to_string(),
    ];
    if let Some(branch) = filters.branch.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(branch.into());
    }
    if let Some(author) = filters.author.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(format!("--author={author}"));
    }
    if let Some(since) = filters.since.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(format!("--since={since}"));
    }
    if let Some(until) = filters.until.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(format!("--until={until}"));
    }
    if let Some(text) = filters.text.as_deref().filter(|v| !v.trim().is_empty()) {
        if filters.regex.unwrap_or(false) {
            regex::Regex::new(text).map_err(|error| {
                CoreError::invalid_args(format!("invalid history regex: {error}"))
            })?;
            args.push("--extended-regexp".into());
        }
        args.push(format!("--grep={text}"));
    }
    if let Some(hash) = filters.hash.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(hash.into());
    }
    args.push("--".into());
    args.extend(paths);
    let output = checked_output(
        VcsKind::Git,
        "git history",
        run_git(args, prepared, cancel, deadline, None)?,
    )?;
    let mut commits = parse_git_log(&output.stdout, request.include_graph.unwrap_or(true));
    let has_more = commits.len() > limit;
    commits.truncate(limit);
    let next_cursor = has_more.then(|| encode_cursor(&cursor_basis, offset + commits.len()));
    Ok(json!({
        "schema_version": SCHEMA_VERSION, "repository_root": display_path(&prepared.root),
        "scope": scope_output(prepared, request.scope.as_ref()), "snapshot_head": head,
        "commits": commits, "has_more": has_more, "next_cursor": next_cursor,
        "loaded_count": commits.len(), "warnings": [],
    }))
}

fn parse_git_log(bytes: &[u8], include_graph: bool) -> Vec<Value> {
    let text = String::from_utf8_lossy(bytes);
    let mut commits = Vec::new();
    for record in text.split('\u{1e}') {
        let record = record.trim_matches(|c| c == '\n' || c == '\r');
        if record.is_empty() {
            continue;
        }
        let fields = record.split('\u{1f}').collect::<Vec<_>>();
        if fields.len() < 10 {
            continue;
        }
        let parents = fields[1]
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let refs = parse_git_refs(fields[9]);
        let graph = if include_graph {
            json!({"lane": 0, "lane_count": 1,
            "color_index": 0, "edges": parents.iter().enumerate().map(|(index, parent)| json!({
                "from": fields[0], "to": parent, "lane": index,
            })).collect::<Vec<_>>()})
        } else {
            Value::Null
        };
        commits.push(json!({
            "hash": fields[0], "short_hash": short_oid(fields[0]), "parents": parents,
            "author": {"name": fields[2], "email": fields[3],
                "authored_at_unix_ms": fields[4].parse::<u64>().ok().map(|v| v * 1000)},
            "committer": {"name": fields[5], "email": fields[6],
                "committed_at_unix_ms": fields[7].parse::<u64>().ok().map(|v| v * 1000)},
            "subject": fields[8], "refs": refs, "graph": graph,
        }));
    }
    commits
}
fn parse_git_refs(value: &str) -> Vec<Value> {
    value
        .split(',')
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() {
                return None;
            }
            let is_head = item.starts_with("HEAD -> ");
            let name = item
                .trim_start_matches("HEAD -> ")
                .trim_start_matches("tag: ")
                .to_string();
            let kind = if item.contains("tag: ") {
                "tag"
            } else if item.contains("origin/") {
                "remote_branch"
            } else {
                "local_branch"
            };
            let full_name = if kind == "tag" {
                format!("refs/tags/{name}")
            } else if kind == "remote_branch" {
                format!("refs/remotes/{name}")
            } else {
                format!("refs/heads/{name}")
            };
            Some(json!({"name": name, "full_name": full_name, "kind": kind, "is_head": is_head}))
        })
        .collect()
}
fn encode_cursor(basis: &str, offset: usize) -> String {
    format!("vcursor_{basis}_{offset}")
}
fn decode_cursor(cursor: Option<&str>, basis: &str) -> Result<usize, CoreError> {
    let Some(cursor) = cursor else { return Ok(0) };
    let prefix = format!("vcursor_{basis}_");
    let Some(value) = cursor.strip_prefix(&prefix) else {
        return Err(vcs_error(
            "vcs_cursor_stale",
            CoreErrorKind::Conflict,
            "history cursor no longer matches the repository, scope, filters, or HEAD",
            true,
            "Discard the cursor and read history from the first page.",
            Value::Null,
        ));
    };
    value.parse::<usize>().map_err(|_| {
        vcs_error(
            "vcs_cursor_stale",
            CoreErrorKind::Conflict,
            "history cursor is malformed",
            true,
            "Discard the cursor and start again.",
            Value::Null,
        )
    })
}

#[derive(Default)]
struct OperationRunResult {
    result: Value,
    changed: bool,
    warnings: Vec<Value>,
}

enum FinishOutcome {
    Success(OperationRunResult),
    Partial(Value, CoreError, Vec<Value>),
}

fn run_operation(
    operation: &Arc<VcsOperation>,
    request: VcsRequest,
    prepared: PreparedRepository,
    timeout_ms: u64,
    execution_deadline: Option<u64>,
) {
    let deadline = command_deadline(execution_deadline, timeout_ms);
    let cancel = &operation.cancel;
    let result = match request {
        VcsRequest::GitStage(request) => {
            git_stage(operation, &request, &prepared, false, cancel, deadline)
        }
        VcsRequest::GitUnstage(request) => {
            git_stage(operation, &request, &prepared, true, cancel, deadline)
        }
        VcsRequest::GitCommit(request) => {
            git_commit(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitFetch(request) => {
            git_fetch(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitPull(request) => git_pull(operation, &request, &prepared, cancel, deadline),
        VcsRequest::GitPush(request) => git_push(operation, &request, &prepared, cancel, deadline),
        VcsRequest::GitClean(request) => {
            git_clean(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitCheckout(request) => {
            git_checkout_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitBranchCreate(request) => {
            git_branch_create_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitBranchRename(request) => {
            git_branch_rename_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitBranchDelete(request) => {
            git_branch_delete_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitRemoteBranchDelete(request) => {
            git_remote_branch_delete_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitBranchSetUpstream(request) => {
            git_branch_upstream_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitTagCreate(request) => {
            git_tag_create_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitTagDelete(request) => {
            git_tag_delete_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitTagPush(request) => {
            git_tag_push_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitTagDeleteRemote(request) => {
            git_tag_delete_remote_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitWorktreeCreate(request) => {
            git_worktree_create_operation(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::GitOperationControl(request) => {
            git_operation_control_operation(operation, &request, &prepared)
        }
        VcsRequest::GitRebaseStart(request) => {
            git_rebase_start_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitRebaseControl(request) => {
            git_rebase_control_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitRebaseFixupWorktree(request) => {
            git_rebase_fixup_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitStashSave(request) => {
            git_stash_save_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitStashApply(request) => {
            git_stash_index_operation(operation, &request, &prepared, StashAction::Apply, cancel)
        }
        VcsRequest::GitStashPop(request) => {
            git_stash_index_operation(operation, &request, &prepared, StashAction::Pop, cancel)
        }
        VcsRequest::GitStashDrop(request) => {
            git_stash_index_operation(operation, &request, &prepared, StashAction::Drop, cancel)
        }
        VcsRequest::GitStashClear(request) => {
            git_stash_clear_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitStashBranch(request) => {
            git_stash_branch_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitReset(request) => {
            git_reset_operation(operation, &request, &prepared, cancel)
        }
        VcsRequest::GitRevert(request) => {
            git_revert_operation(operation, &request, &prepared, false, cancel)
        }
        VcsRequest::GitCherryPick(request) => {
            git_revert_operation(operation, &request, &prepared, true, cancel)
        }
        VcsRequest::GitRevertContinue(request) => git_sequence_control_operation(
            operation,
            &request,
            &prepared,
            SequenceControl::RevertContinue,
            cancel,
        ),
        VcsRequest::GitRevertAbort(request) => git_sequence_control_operation(
            operation,
            &request,
            &prepared,
            SequenceControl::RevertAbort,
            cancel,
        ),
        VcsRequest::GitCherryPickContinue(request) => git_sequence_control_operation(
            operation,
            &request,
            &prepared,
            SequenceControl::CherryPickContinue,
            cancel,
        ),
        VcsRequest::GitCherryPickSkip(request) => git_sequence_control_operation(
            operation,
            &request,
            &prepared,
            SequenceControl::CherryPickSkip,
            cancel,
        ),
        VcsRequest::GitCherryPickAbort(request) => git_sequence_control_operation(
            operation,
            &request,
            &prepared,
            SequenceControl::CherryPickAbort,
            cancel,
        ),
        VcsRequest::SvnAdd(request) => svn_add(operation, &request, &prepared, cancel, deadline),
        VcsRequest::SvnRevert(request) => {
            svn_revert(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::SvnCommit(request) => {
            svn_commit(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::SvnUpdate(request) => {
            svn_update(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::SvnCleanup(request) => {
            svn_cleanup(operation, &request, &prepared, cancel, deadline)
        }
        VcsRequest::SvnLock(request) => {
            svn_lock(operation, &request, &prepared, false, cancel, deadline)
        }
        VcsRequest::SvnUnlock(request) => {
            svn_unlock(operation, &request, &prepared, cancel, deadline)
        }
        _ => Err(vcs_internal("read capability reached operation executor")),
    };
    match result {
        Ok(FinishOutcome::Success(result)) => {
            let _ = operation.finish_succeeded(result.result, result.changed, result.warnings);
        }
        Ok(FinishOutcome::Partial(result, error, warnings)) => {
            let _ = operation.finish_partial(result, error);
            let _ = warnings;
        }
        Err(error) => {
            let _ = operation.finish_failed(error);
        }
    }
}

fn git_stage(
    operation: &VcsOperation,
    request: &GitStageRequest,
    prepared: &PreparedRepository,
    unstage: bool,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    let phase = if unstage {
        OperationPhase::Unstaging
    } else {
        OperationPhase::Staging
    };
    operation.phase(
        phase,
        if unstage {
            "unstaging paths"
        } else {
            "staging paths"
        },
        None,
    )?;
    if request.targets.is_empty() {
        return Err(CoreError::invalid_args(
            "targets must contain at least one path",
        ));
    }
    let expected = request.expected_state_revision.as_deref();
    if let Some(expected) = expected {
        let current = current_git_state_revision(prepared, cancel, deadline)?;
        if expected != current {
            return Err(vcs_error(
                "vcs_state_stale",
                CoreErrorKind::Conflict,
                "repository state changed since the caller read it",
                true,
                "Refresh git_status or git_diff, then retry.",
                json!({"expected": expected, "actual": current}),
            ));
        }
    }
    for target in &request.targets {
        let path = safe_relative_path(&prepared.root, &target.path)?;
        if let Some(selection) = &target.selection
            && !matches!(selection, SelectionRequest::All)
        {
            return Err(vcs_error(
                "git_partial_selection_unsupported",
                CoreErrorKind::InvalidInput,
                "hunk and line staging is not implemented in this first usable slice",
                false,
                "Use kind=all for this path; partial selection remains a follow-up capability.",
                json!({"path": path}),
            ));
        }
    }
    let mut applied = Vec::new();
    for target in &request.targets {
        operation.progress(
            Some(applied.len() as u64),
            Some(request.targets.len() as u64),
            "paths",
        )?;
        let path = safe_relative_path(&prepared.root, &target.path)?;
        let mut args = if unstage {
            vec![
                "reset".to_string(),
                "--quiet".to_string(),
                "HEAD".to_string(),
                "--".to_string(),
                path.clone(),
            ]
        } else {
            vec![
                "add".to_string(),
                "-A".to_string(),
                "--".to_string(),
                path.clone(),
            ]
        };
        if let Some(old_path) = target.old_path.as_deref() {
            let old_path = safe_relative_path(&prepared.root, old_path)?;
            args.push(old_path);
        }
        let output = checked_output(
            VcsKind::Git,
            if unstage { "git unstage" } else { "git stage" },
            run_git(args, prepared, cancel, deadline, Some(operation))?,
        )?;
        let _ = output;
        applied.push(path);
    }
    let state_revision = current_git_state_revision(prepared, cancel, deadline)?;
    let status = git_status(
        &GitStatusRequest {
            repository: display_path(&prepared.root),
            ..Default::default()
        },
        prepared,
        cancel,
        deadline,
    )?;
    let changed = !applied.is_empty();
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"repository_root": display_path(&prepared.root), "applied_targets": applied,
            "skipped_targets": [], "state_revision": state_revision,
            "remaining_changes": status.get("counts").cloned().unwrap_or(Value::Null)}),
        changed,
        warnings: Vec::new(),
    }))
}

fn current_git_state_revision(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<String, CoreError> {
    let status = run_git(
        ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    let head = git_head_oid(prepared, cancel, deadline)?.unwrap_or_default();
    Ok(revision_id("gitrev", &[&status.stdout, head.as_bytes()]))
}

fn git_commit(
    operation: &VcsOperation,
    request: &GitCommitRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Validating, "validating commit", None)?;
    let message = required_nonempty(&request.message, "message")?;
    let amend = request.amend.unwrap_or(false);
    let expected_head = request
        .expected_head_oid
        .as_deref()
        .filter(|v| !v.trim().is_empty());
    let current_head = git_head_oid(prepared, cancel, deadline)?;
    if let Some(expected) = expected_head
        && current_head.as_deref() != Some(expected)
    {
        return Err(vcs_error(
            "vcs_state_stale",
            CoreErrorKind::Conflict,
            "HEAD changed before the commit started",
            true,
            "Refresh history and status, then retry.",
            json!({"expected": expected, "actual": current_head}),
        ));
    }
    if amend && current_head.is_none() {
        return Err(vcs_error(
            "git_nothing_to_commit",
            CoreErrorKind::Conflict,
            "cannot amend because HEAD does not exist",
            false,
            "Create an initial commit first.",
            Value::Null,
        ));
    }
    if !amend {
        let involved = run_git(["ls-files", "-u"], prepared, cancel, deadline, None)?;
        if involved.success() && !involved.stdout.is_empty() {
            return Err(vcs_error(
                "git_conflict_unresolved",
                CoreErrorKind::Conflict,
                "cannot commit while conflicts remain",
                true,
                "Resolve all unmerged paths and retry.",
                Value::Null,
            ));
        }
        let staged = run_git(
            ["diff", "--cached", "--quiet", "--exit-code"],
            prepared,
            cancel,
            deadline,
            None,
        )?;
        if staged.success() {
            return Err(vcs_error(
                "git_nothing_to_commit",
                CoreErrorKind::Conflict,
                "there are no staged changes to commit",
                false,
                "Stage at least one change before committing.",
                Value::Null,
            ));
        }
    }
    for key in ["user.name", "user.email"] {
        let identity = run_git(["config", "--get", key], prepared, cancel, deadline, None)?;
        if !identity.success() || identity.stdout_text().trim().is_empty() {
            return Err(vcs_error(
                "git_identity_missing",
                CoreErrorKind::PreconditionFailed,
                format!("Git identity {key} is not configured"),
                false,
                "Configure user.name and user.email and retry.",
                json!({"missing": key}),
            ));
        }
    }
    let signing = request.signing.as_deref().unwrap_or("git_config");
    if !matches!(signing, "git_config" | "enabled" | "disabled") {
        return Err(CoreError::invalid_args(
            "signing must be git_config, enabled, or disabled",
        ));
    }
    operation.phase(OperationPhase::Committing, "creating commit", None)?;
    let mut args = vec!["commit".to_string(), "-m".to_string(), message.to_string()];
    if amend {
        args.push("--amend".into());
    }
    if request.signoff.unwrap_or(false) {
        args.push("--signoff".into());
    }
    match signing {
        "enabled" => args.push("--gpg-sign".into()),
        "disabled" => args.push("--no-gpg-sign".into()),
        _ => {}
    }
    if request.skip_hooks.unwrap_or(false) {
        args.push("--no-verify".into());
    }
    if let Some(author) = request.author.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(format!("--author={author}"));
    }
    operation.progress(Some(0), Some(1), "steps")?;
    let output = checked_output(
        VcsKind::Git,
        "git commit",
        run_git(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    operation.progress(Some(1), Some(1), "steps")?;
    let hash = git_head_oid(prepared, cancel, deadline)?.unwrap_or_default();
    let subject = git_subject(prepared, &hash, cancel, deadline)
        .unwrap_or_else(|_| message.lines().next().unwrap_or("").to_string());
    let mut warnings = Vec::new();
    if amend {
        warnings.push(
            json!({"code": "history_rewritten", "message": "The current commit was amended."}),
        );
    }
    if request.skip_hooks.unwrap_or(false) {
        warnings.push(json!({"code": "hooks_skipped", "message": "Git hooks were skipped."}));
    }
    if signing == "enabled" {
        warnings
            .push(json!({"code": "signing_requested", "message": "Git signing was requested."}));
    }
    let mut push_value = json!({"attempted": false, "succeeded": false, "remote": null, "branch": null, "error": null});
    if let Some(push_after) = &request.push_after {
        let push_request = GitPushRequest {
            schema_version: Some(SCHEMA_VERSION),
            repository: display_path(&prepared.root),
            remote: push_after.remote.clone(),
            branch: push_after.branch.clone(),
            include_tags: push_after.include_tags,
            force_with_lease: push_after.force_with_lease,
            up_to_commit: push_after.up_to_commit.clone(),
            set_upstream: push_after.set_upstream,
            expected_local_oid: None,
            wait_ms: None,
            operation_timeout_ms: None,
        };
        match git_push_once(operation, &push_request, prepared, cancel, deadline) {
            Ok((value, _changed)) => {
                push_value = json!({"attempted": true, "succeeded": true,
                    "remote": value.get("remote"), "branch": value.get("branch"), "error": null});
            }
            Err(error) => {
                let result = json!({"hash": hash, "short_hash": short_oid(&hash), "subject": subject,
                    "amended": amend, "signing_mode": signing,
                    "signed": signing != "disabled", "hook_output": bounded_output(&output),
                    "push": {"attempted": true, "succeeded": false,
                        "remote": push_request.remote, "branch": push_request.branch,
                        "error": error}});
                let error = vcs_error(
                    "git_commit_created_push_failed",
                    CoreErrorKind::External,
                    "the commit was created but push_after failed",
                    true,
                    "Keep the commit and retry git_push separately.",
                    Value::Null,
                );
                return Ok(FinishOutcome::Partial(result, error, warnings));
            }
        }
    }
    let state_revision = current_git_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"hash": hash, "short_hash": short_oid(&hash), "subject": subject,
            "amended": amend, "signing_mode": signing, "signed": signing != "disabled",
            "hook_output": bounded_output(&output), "push": push_value, "state_revision": state_revision}),
        changed: true,
        warnings,
    }))
}

fn git_subject(
    prepared: &PreparedRepository,
    hash: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<String, CoreError> {
    let output = run_git(
        ["log", "-1", "--format=%s", hash],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    Ok(output.stdout_text().trim().to_string())
}
fn bounded_output(output: &CommandOutput) -> Option<String> {
    let value = sanitize_output(&format!("{}{}", output.stdout_text(), output.stderr_text()));
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn git_fetch(
    operation: &VcsOperation,
    request: &GitFetchRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Discovering, "discovering remotes", None)?;
    let remotes_output = checked_output(
        VcsKind::Git,
        "git remote",
        run_git(["remote"], prepared, cancel, deadline, None)?,
    )?;
    let remotes = remotes_output
        .stdout_text()
        .lines()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    if request.remote.is_some() && request.all_remotes.unwrap_or(false) {
        return Err(CoreError::invalid_args(
            "remote and all_remotes=true are mutually exclusive",
        ));
    }
    if let Some(remote) = request.remote.as_deref().filter(|v| !v.trim().is_empty())
        && !remotes.iter().any(|value| value == remote)
    {
        return Err(vcs_error(
            "git_remote_not_found",
            CoreErrorKind::NotFound,
            format!("Git remote not found: {remote}"),
            false,
            "Choose a configured remote or add the remote first.",
            json!({"remote": remote}),
        ));
    }
    operation.phase(OperationPhase::Fetching, "fetching remote refs", None)?;
    let mut args = vec!["fetch".to_string(), "--progress".to_string()];
    if request.all_remotes.unwrap_or(false) {
        args.push("--all".into());
    } else if let Some(remote) = request.remote.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(remote.into());
    }
    if request.prune.unwrap_or(false) {
        args.push("--prune".into());
    }
    if request.include_tags.unwrap_or(false) {
        args.push("--tags".into());
    }
    let output = checked_output(
        VcsKind::Git,
        "git fetch",
        run_git(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    operation.progress(Some(1), Some(1), "steps")?;
    let updated_refs = output
        .stderr_text()
        .lines()
        .filter_map(|line| {
            line.split_whitespace()
                .find(|part| part.starts_with("refs/remotes/"))
                .map(str::to_string)
        })
        .collect::<Vec<_>>();
    let state_revision = current_git_state_revision(prepared, cancel, deadline)?;
    let effective_remotes = if request.all_remotes.unwrap_or(false) {
        remotes
    } else if let Some(remote) = request.remote.clone() {
        vec![remote]
    } else {
        remotes
    };
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"remotes": effective_remotes, "updated_refs": updated_refs,
            "pruned_refs": [], "tags_updated": 0, "credential_used": false,
            "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_pull(
    operation: &VcsOperation,
    request: &GitPullRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(
        OperationPhase::Fetching,
        "checking pull preconditions",
        None,
    )?;
    let strategy = request.strategy.as_deref().unwrap_or("merge");
    if !matches!(strategy, "merge" | "rebase" | "fast_forward_only") {
        return Err(CoreError::invalid_args(
            "strategy must be merge, rebase, or fast_forward_only",
        ));
    }
    let old_head = git_head_oid(prepared, cancel, deadline)?;
    if let Some(expected) = request
        .expected_head_oid
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        && old_head.as_deref() != Some(expected)
    {
        return Err(vcs_error(
            "vcs_state_stale",
            CoreErrorKind::Conflict,
            "HEAD changed before pull started",
            true,
            "Refresh status and retry.",
            Value::Null,
        ));
    }
    let status = run_git(
        ["status", "--porcelain=v1", "--untracked-files=normal"],
        prepared,
        cancel,
        deadline,
        None,
    )?;
    let dirty = !status.stdout.is_empty();
    let auto_stash = request.auto_stash.unwrap_or(true);
    if dirty && !auto_stash {
        return Err(vcs_error(
            "git_working_tree_dirty",
            CoreErrorKind::Conflict,
            "working tree has uncommitted changes",
            true,
            "Commit, stash, or enable auto_stash before pulling.",
            Value::Null,
        ));
    }
    let mut auto_stashed = false;
    if dirty {
        operation.phase(OperationPhase::Pulling, "stashing local changes", None)?;
        checked_output(
            VcsKind::Git,
            "git auto-stash",
            run_git(
                ["stash", "push", "-u", "-m", "kite-vcs-auto-stash"],
                prepared,
                cancel,
                deadline,
                Some(operation),
            )?,
        )?;
        auto_stashed = true;
    }
    operation.phase(
        if strategy == "rebase" {
            OperationPhase::Rebasing
        } else {
            OperationPhase::Merging
        },
        "pulling remote changes",
        None,
    )?;
    let mut args = vec!["pull".to_string(), "--no-edit".to_string()];
    match strategy {
        "rebase" => args.push("--rebase".into()),
        "fast_forward_only" => args.push("--ff-only".into()),
        _ => {}
    }
    if let Some(remote) = request.remote.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(remote.into());
    }
    if let Some(branch) = request.branch.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(branch.into());
    }
    let pull_output = run_git(args, prepared, cancel, deadline, Some(operation))?;
    if !pull_output.success() {
        let error = classify_command_error(VcsKind::Git, "git pull", &pull_output);
        if auto_stashed {
            let result = json!({"old_head_oid": old_head, "auto_stashed": true,
                "stash_restored": false, "stash_selector": "stash@{0}", "conflicts": [],
                "error": error});
            return Ok(FinishOutcome::Partial(
                result,
                error,
                vec![json!({"code": "stash_preserved",
                "message": "Local changes remain in stash@{0}."})],
            ));
        }
        return Err(error);
    }
    let new_head = git_head_oid(prepared, cancel, deadline)?;
    let stash_restored = true;
    let warnings = Vec::new();
    if auto_stashed {
        operation.phase(
            OperationPhase::Finalizing,
            "restoring stashed changes",
            None,
        )?;
        let pop = run_git(
            ["stash", "pop", "--index"],
            prepared,
            cancel,
            deadline,
            Some(operation),
        )?;
        if !pop.success() {
            let error = classify_command_error(VcsKind::Git, "git stash pop", &pop);
            let result = json!({"old_head_oid": old_head, "new_head_oid": new_head,
                "strategy": strategy, "auto_stashed": true, "stash_restored": false,
                "stash_selector": "stash@{0}", "conflicts": []});
            return Ok(FinishOutcome::Partial(
                result,
                error,
                vec![json!({"code": "stash_restore_conflict",
                "message": "Resolve the restored changes and drop stash@{0} deliberately."})],
            ));
        }
    }
    let fast_forward = match (old_head.as_deref(), new_head.as_deref()) {
        (Some(old), Some(new)) if old != new => run_git(
            ["merge-base", "--is-ancestor", old, new],
            prepared,
            cancel,
            deadline,
            None,
        )
        .map(|value| value.success())
        .unwrap_or(false),
        _ => false,
    };
    let state_revision = current_git_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"remote": request.remote, "branch": request.branch, "strategy": strategy,
            "old_head_oid": old_head, "new_head_oid": new_head, "fast_forward": fast_forward,
            "auto_stashed": auto_stashed, "stash_restored": stash_restored,
            "conflicts": [], "state_revision": state_revision}),
        changed: old_head != new_head || auto_stashed,
        warnings,
    }))
}

fn git_push(
    operation: &VcsOperation,
    request: &GitPushRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    let (value, changed) = git_push_once(operation, request, prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: value,
        changed,
        warnings: Vec::new(),
    }))
}

fn git_push_once(
    operation: &VcsOperation,
    request: &GitPushRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(Value, bool), CoreError> {
    operation.phase(OperationPhase::Validating, "validating push target", None)?;
    let local_oid = git_head_oid(prepared, cancel, deadline)?.ok_or_else(|| {
        vcs_error(
            "git_upstream_missing",
            CoreErrorKind::NotFound,
            "cannot push an unborn branch",
            false,
            "Create a commit first.",
            Value::Null,
        )
    })?;
    if let Some(expected) = request
        .expected_local_oid
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        && expected != local_oid
    {
        return Err(vcs_error(
            "vcs_state_stale",
            CoreErrorKind::Conflict,
            "local HEAD changed before push",
            true,
            "Refresh status and retry.",
            Value::Null,
        ));
    }
    let remotes_output = checked_output(
        VcsKind::Git,
        "git remote",
        run_git(["remote"], prepared, cancel, deadline, None)?,
    )?;
    let remotes = remotes_output
        .stdout_text()
        .lines()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let remote = request
        .remote
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| remotes.iter().find(|v| v.as_str() == "origin").cloned())
        .or_else(|| remotes.first().cloned())
        .ok_or_else(|| {
            vcs_error(
                "git_remote_not_found",
                CoreErrorKind::NotFound,
                "no Git remote is configured",
                false,
                "Add a remote before pushing.",
                Value::Null,
            )
        })?;
    let branch = request
        .branch
        .clone()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| git_branch_name(prepared, cancel, deadline).ok().flatten())
        .ok_or_else(|| {
            vcs_error(
                "git_upstream_missing",
                CoreErrorKind::NotFound,
                "cannot determine the branch to push",
                false,
                "Specify a branch explicitly.",
                Value::Null,
            )
        })?;
    let force = request.force_with_lease.unwrap_or(false);
    if force && is_protected_branch(&branch) {
        return Err(vcs_error(
            "git_protected_branch",
            CoreErrorKind::Forbidden,
            format!("force push is blocked for protected branch {branch}"),
            false,
            "Cancel force push or choose an unprotected branch.",
            json!({"branch": branch}),
        ));
    }
    let remote_ref = format!("refs/heads/{branch}");
    operation.phase(OperationPhase::Pushing, "pushing refs", None)?;
    let mut args = vec!["push".to_string(), "--progress".to_string()];
    if force {
        args.push(format!("--force-with-lease={remote_ref}"));
    }
    if request.set_upstream.unwrap_or(false) {
        args.push("--set-upstream".into());
    }
    if request.include_tags.unwrap_or(false) {
        args.push("--tags".into());
    }
    args.push(remote.clone());
    let source = request
        .up_to_commit
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(local_oid.clone());
    args.push(format!("{source}:{remote_ref}"));
    let output = checked_output(
        VcsKind::Git,
        "git push",
        run_git(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    operation.progress(Some(1), Some(1), "steps")?;
    let state_revision = current_git_state_revision(prepared, cancel, deadline)?;
    let value = json!({"remote": remote, "branch": branch, "source_oid": local_oid,
        "remote_ref": remote_ref, "up_to_commit": request.up_to_commit,
        "force_with_lease": force,
        "tags_pushed": if request.include_tags.unwrap_or(false) { vec!["all configured tags".to_string()] } else { Vec::<String>::new() },
        "upstream_set": request.set_upstream.unwrap_or(false), "outcome_unknown": false,
        "state_revision": state_revision});
    let _ = output;
    Ok((value, true))
}

fn is_protected_branch(branch: &str) -> bool {
    matches!(branch, "main" | "master" | "trunk")
        || branch.starts_with("release/")
        || branch.starts_with("hotfix/")
}

fn git_clean(
    operation: &VcsOperation,
    request: &GitCleanRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Scanning, "scanning untracked paths", None)?;
    let paths = normalise_scope(prepared, request.scope.as_ref())?;
    let include_ignored = request.include_ignored.unwrap_or(false);
    let mut dry_args = vec![
        "clean".to_string(),
        if include_ignored {
            "-ndx".to_string()
        } else {
            "-nd".to_string()
        },
    ];
    dry_args.push("--".into());
    dry_args.extend(paths.clone());
    let dry = checked_output(
        VcsKind::Git,
        "git clean dry-run",
        run_git(dry_args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let mut candidates = Vec::new();
    let mut deleted_bytes = 0_u64;
    for line in dry.stdout_text().lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let path_text = line
            .strip_prefix("Would remove ")
            .unwrap_or(line)
            .to_string();
        let absolute = prepared.root.join(&path_text);
        if absolute.is_file() {
            deleted_bytes = deleted_bytes
                .saturating_add(std::fs::metadata(&absolute).map(|m| m.len()).unwrap_or(0));
        }
        candidates.push(path_text);
    }
    operation.progress(Some(0), Some(candidates.len() as u64), "paths")?;
    operation.phase(OperationPhase::Cleaning, "deleting untracked paths", None)?;
    let mut delete_args = vec![
        "clean".to_string(),
        if include_ignored {
            "-fdx".to_string()
        } else {
            "-fd".to_string()
        },
    ];
    delete_args.push("--".into());
    delete_args.extend(paths);
    let output = run_git(delete_args, prepared, cancel, deadline, Some(operation))?;
    if output.cancelled || output.timed_out {
        let error = classify_command_error(VcsKind::Git, "git clean", &output);
        let result = json!({"scope": scope_output(prepared, request.scope.as_ref()),
            "deleted_paths": candidates, "deleted_files": 0, "deleted_directories": 0,
            "deleted_bytes": deleted_bytes, "included_ignored": include_ignored});
        return Ok(FinishOutcome::Partial(
            result,
            error,
            vec![json!({"code": "clean_partial",
            "message": "Cancellation may leave only a prefix of the candidate list deleted."})],
        ));
    }
    if !output.success() {
        return Err(classify_command_error(VcsKind::Git, "git clean", &output));
    }
    operation.progress(
        Some(candidates.len() as u64),
        Some(candidates.len() as u64),
        "paths",
    )?;
    let state_revision = current_git_state_revision(prepared, cancel, deadline)?;
    let deleted_directories = candidates
        .iter()
        .filter(|path| {
            let parts = path.split('/').collect::<Vec<_>>();
            parts.len() > 1 || !prepared.root.join(path).extension().is_some()
        })
        .count() as u64;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"scope": scope_output(prepared, request.scope.as_ref()),
            "deleted_paths": candidates, "deleted_files": candidates.len().saturating_sub(deleted_directories as usize),
            "deleted_directories": deleted_directories, "deleted_bytes": deleted_bytes,
            "included_ignored": include_ignored, "state_revision": state_revision}),
        changed: !candidates.is_empty(),
        warnings: Vec::new(),
    }))
}

fn svn_info(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    let output = checked_output(
        VcsKind::Svn,
        "svn info",
        run_svn(["info", "--xml"], prepared, cancel, deadline, None)?,
    )?;
    let text = output.stdout_text();
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| vcs_internal(format!("parse svn info XML: {error}")))?;
    let entry = document
        .descendants()
        .find(|node| node.has_tag_name("entry"))
        .ok_or_else(|| vcs_internal("svn info returned no entry"))?;
    let revision = entry
        .attribute("revision")
        .and_then(|v| v.parse::<u64>().ok());
    let url = entry
        .children()
        .find(|node| node.has_tag_name("url"))
        .and_then(|node| node.text())
        .unwrap_or("")
        .to_string();
    let relative_url = entry
        .children()
        .find(|node| node.has_tag_name("relative-url"))
        .and_then(|node| node.text())
        .unwrap_or("")
        .to_string();
    let repository = entry
        .children()
        .find(|node| node.has_tag_name("repository"))
        .and_then(|node| node.children().find(|child| child.has_tag_name("root")))
        .and_then(|node| node.text())
        .unwrap_or("")
        .to_string();
    let uuid = entry
        .children()
        .find(|node| node.has_tag_name("repository"))
        .and_then(|node| node.children().find(|child| child.has_tag_name("uuid")))
        .and_then(|node| node.text())
        .unwrap_or("")
        .to_string();
    let wc_root_abspath = entry
        .children()
        .find(|node| node.has_tag_name("wc-info"))
        .and_then(|node| {
            node.children()
                .find(|child| child.has_tag_name("wc-root-abspath"))
        })
        .and_then(|node| node.text())
        .unwrap_or("")
        .to_string();
    Ok(
        json!({"revision": revision, "url": url, "relative_url": relative_url,
        "repository_root": repository, "repository_uuid": uuid, "wc_root_abspath": wc_root_abspath}),
    )
}

fn svn_status(
    request: &SvnStatusRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let paths = normalise_scope(prepared, request.scope.as_ref())?;
    let info = svn_info(prepared, cancel, deadline)?;
    let mut args = vec!["status".to_string(), "--xml".to_string()];
    if !request.include_ignored.unwrap_or(false) {
        args.push("--no-ignore".into());
    }
    if !request.include_externals.unwrap_or(false) {
        args.push("--ignore-externals".into());
    }
    if !paths.is_empty() {
        args.push("--".into());
        args.extend(paths);
    }
    let output = checked_output(
        VcsKind::Svn,
        "svn status",
        run_svn(args, prepared, cancel, deadline, None)?,
    )?;
    let text = output.stdout_text();
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| vcs_internal(format!("parse svn status XML: {error}")))?;
    let mut changes = Vec::new();
    let mut counts = json!({"modified": 0, "added": 0, "deleted": 0, "replaced": 0,
        "conflicted": 0, "missing": 0, "obstructed": 0, "unversioned": 0,
        "ignored": 0, "external": 0});
    for entry in document
        .descendants()
        .filter(|node| node.has_tag_name("entry"))
    {
        let path = entry.attribute("path").unwrap_or("").replace('\\', "/");
        let Some(status) = entry.children().find(|node| node.has_tag_name("wc-status")) else {
            continue;
        };
        let item = status.attribute("item").unwrap_or("none");
        let props = status.attribute("props").unwrap_or("none");
        let conflicted = matches!(item, "conflicted") || matches!(props, "conflicted");
        let revision = status
            .attribute("revision")
            .and_then(|v| v.parse::<u64>().ok());
        if !request.include_unversioned.unwrap_or(true) && item == "unversioned" {
            continue;
        }
        if !request.include_ignored.unwrap_or(false) && item == "ignored" {
            continue;
        }
        let lock = status.children().find(|node| node.has_tag_name("lock")).map(|lock| {
            json!({"owner": lock.children().find(|n| n.has_tag_name("owner")).and_then(|n| n.text()),
                "comment": lock.children().find(|n| n.has_tag_name("comment")).and_then(|n| n.text()),
                "created_at": lock.children().find(|n| n.has_tag_name("created")).and_then(|n| n.text()),
                "token_present": lock.children().any(|n| n.has_tag_name("token"))})
        });
        let value = json!({"path": path, "item_status": svn_item_status(item),
            "property_status": if props == "none" { "none" } else if props == "conflicted" { "conflicted" } else { "modified" },
            "revision": revision, "conflicted": conflicted, "missing": item == "missing",
            "obstructed": item == "obstructed", "switched": status.attribute("switched") == Some("true"),
            "lock": lock});
        increment_svn_count(&mut counts, svn_item_status(item));
        changes.push(value);
    }
    let state_revision = revision_id(
        "svnrev",
        &[
            display_path(&prepared.root).as_bytes(),
            info["revision"].to_string().as_bytes(),
            text.as_bytes(),
        ],
    );
    Ok(json!({"schema_version": SCHEMA_VERSION,
        "working_copy": {"root": display_path(&prepared.root), "url": info["url"],
            "relative_url": info["relative_url"], "revision": info["revision"],
            "repository_uuid": info["repository_uuid"], "cleanup_required": false,
            "state_revision": state_revision},
        "changes": changes, "counts": counts, "warnings": []}))
}
fn svn_item_status(value: &str) -> &str {
    match value {
        "none" | "modified" | "added" | "deleted" | "replaced" | "conflicted" | "unversioned"
        | "missing" | "obstructed" | "ignored" | "external" | "incomplete" => value,
        _ => "modified",
    }
}
fn increment_svn_count(counts: &mut Value, key: &str) {
    if let Some(object) = counts.as_object_mut() {
        let current = object.get(key).and_then(Value::as_u64).unwrap_or(0);
        object.insert(key.to_string(), json!(current.saturating_add(1)));
    }
}

fn svn_diff(
    request: &SvnDiffRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let paths = normalise_scope(prepared, request.scope.as_ref())?;
    let (old_value, new_value, revision_args) = svn_diff_endpoints(request.compare.as_ref())?;
    let mut args = vec!["diff".to_string(), "--internal-diff".to_string()];
    if request.ignore_whitespace.unwrap_or(false) {
        args.push("--ignore-whitespace".into());
    }
    if request.include_properties.unwrap_or(true) {
        args.push("--notice-ancestry".into());
    }
    if !revision_args.is_empty() {
        args.push("--change".into());
        args.extend(revision_args);
    }
    if !paths.is_empty() {
        args.push("--".into());
        args.extend(paths);
    }
    let output = checked_output(
        VcsKind::Svn,
        "svn diff",
        run_svn(args, prepared, cancel, deadline, None)?,
    )?;
    let max_bytes = request.max_bytes.unwrap_or(DEFAULT_DIFF_MAX_BYTES).max(1);
    let max_lines = request.max_lines.unwrap_or(DEFAULT_DIFF_MAX_LINES).max(1);
    let mut parsed = parse_unified_diff(&output.stdout, max_bytes, max_lines);
    for file in &mut parsed.files {
        if let Some(object) = file.as_object_mut() {
            object.insert("property_changes".into(), json!([]));
        }
    }
    Ok(json!({"schema_version": SCHEMA_VERSION,
        "working_copy_root": display_path(&prepared.root), "old": old_value, "new": new_value,
        "files": parsed.files, "totals": parsed.totals, "warnings": parsed.warnings}))
}
fn svn_diff_endpoints(
    compare: Option<&CompareRequest>,
) -> Result<(Value, Value, Vec<String>), CoreError> {
    let Some(compare) = compare else {
        return Ok((
            json!({"kind": "base", "display": "BASE"}),
            json!({"kind": "worktree", "display": "Working copy"}),
            Vec::new(),
        ));
    };
    match (&compare.old, &compare.new) {
        (DiffEndpoint::Base, DiffEndpoint::Worktree) => Ok((
            json!({"kind": "base", "display": "BASE"}),
            json!({"kind": "worktree", "display": "Working copy"}),
            Vec::new(),
        )),
        (DiffEndpoint::Number { value: old }, DiffEndpoint::Number { value: new }) => Ok((
            json!({"kind": "number", "revision": old, "display": old.to_string()}),
            json!({"kind": "number", "revision": new, "display": new.to_string()}),
            vec![format!("{old}:{new}")],
        )),
        (DiffEndpoint::Number { value }, DiffEndpoint::Worktree) => Ok((
            json!({"kind": "number", "revision": value,
            "display": value.to_string()}),
            json!({"kind": "worktree", "display": "Working copy"}),
            vec![value.to_string()],
        )),
        (DiffEndpoint::Head, DiffEndpoint::Worktree) => Ok((
            json!({"kind": "head", "display": "HEAD"}),
            json!({"kind": "worktree", "display": "Working copy"}),
            vec!["HEAD".into()],
        )),
        _ => Err(CoreError::invalid_args(
            "unsupported SVN diff endpoint pair",
        )),
    }
}

fn svn_history(
    request: &SvnHistoryRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let paths = normalise_scope(prepared, request.scope.as_ref())?;
    let info = svn_info(prepared, cancel, deadline)?;
    let limit = request.limit.unwrap_or(100).clamp(1, MAX_HISTORY_LIMIT) as usize;
    let scope_basis = serde_json::to_string(&request.scope).unwrap_or_default();
    let revision_basis = serde_json::to_string(&request.revision_range).unwrap_or_default();
    let cursor_basis = revision_id(
        "vch",
        &[
            display_path(&prepared.root).as_bytes(),
            info["url"].to_string().as_bytes(),
            info["revision"].to_string().as_bytes(),
            scope_basis.as_bytes(),
            revision_basis.as_bytes(),
        ],
    );
    let offset = decode_cursor(request.cursor.as_deref(), &cursor_basis)?;
    let mut args = vec![
        "log".to_string(),
        "--xml".to_string(),
        "-v".to_string(),
        format!("--limit={}", limit.saturating_add(1)),
    ];
    let mut has_revision_range = false;
    if let Some(range) = &request.revision_range
        && let (Some(from), Some(to)) = (range.from, range.to)
    {
        args.push(format!("--revision={from}:{to}"));
        has_revision_range = true;
    }
    if !has_revision_range {
        args.push("--revision=HEAD:1".to_string());
    }
    if let Some(author) = request.author.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(format!("--search={author}"));
    }
    if !paths.is_empty() {
        args.push("--".into());
        args.extend(paths);
    }
    let output = checked_output(
        VcsKind::Svn,
        "svn history",
        run_svn(args, prepared, cancel, deadline, None)?,
    )?;
    let text = output.stdout_text();
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| vcs_internal(format!("parse svn log XML: {error}")))?;
    let mut revisions = Vec::new();
    for entry in document
        .descendants()
        .filter(|node| node.has_tag_name("logentry"))
    {
        let revision = entry
            .attribute("revision")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let author = entry
            .children()
            .find(|node| node.has_tag_name("author"))
            .and_then(|node| node.text())
            .unwrap_or("")
            .to_string();
        let message = entry
            .children()
            .find(|node| node.has_tag_name("msg"))
            .and_then(|node| node.text())
            .unwrap_or("")
            .to_string();
        let date = entry
            .children()
            .find(|node| node.has_tag_name("date"))
            .and_then(|node| node.text())
            .unwrap_or("");
        let changed_paths = if request.include_changed_paths.unwrap_or(true) {
            entry.children().filter(|node| node.has_tag_name("paths")).flat_map(|paths| paths.children())
                .filter(|node| node.has_tag_name("path")).map(|path| json!({
                    "action": path.attribute("action").unwrap_or("M"),
                    "kind": path.attribute("kind").unwrap_or("file"), "path": path.text().unwrap_or(""),
                    "copy_from_path": path.attribute("copyfrom-path"),
                    "copy_from_revision": path.attribute("copyfrom-rev").and_then(|v| v.parse::<u64>().ok()),
                })).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        revisions.push(json!({"revision": revision, "author": author,
            "committed_at_unix_ms": parse_rfc3339_ms(date), "message": message,
            "changed_paths": changed_paths}));
    }
    let has_more = revisions.len() > limit;
    revisions.truncate(limit);
    let next_cursor = has_more.then(|| encode_cursor(&cursor_basis, offset + revisions.len()));
    Ok(json!({"schema_version": SCHEMA_VERSION,
        "working_copy_root": display_path(&prepared.root), "url": info["url"],
        "latest_revision": info["revision"], "revisions": revisions,
        "has_more": has_more, "next_cursor": next_cursor}))
}
fn parse_rfc3339_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.timestamp_millis())
}

fn svn_add(
    operation: &VcsOperation,
    request: &SvnAddRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Validating, "validating SVN add", None)?;
    let paths = svn_required_paths(prepared, request.scope.as_ref())?;
    let depth = request.depth.as_deref().unwrap_or("infinity");
    if !matches!(depth, "empty" | "files" | "immediates" | "infinity") {
        return Err(CoreError::invalid_args(
            "depth must be empty, files, immediates, or infinity",
        ));
    }
    operation.phase(OperationPhase::Staging, "scheduling paths for add", None)?;
    let mut args = vec![
        "add".to_string(),
        "--parents".to_string(),
        format!("--depth={depth}"),
    ];
    if request.no_ignore.unwrap_or(false) {
        args.push("--no-ignore".into());
    }
    if request.force.unwrap_or(false) {
        args.push("--force".into());
    }
    args.push("--".into());
    args.extend(paths.clone());
    checked_output(
        VcsKind::Svn,
        "svn add",
        run_svn(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"scheduled_paths": paths, "already_versioned": [],
            "skipped_ignored": [], "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn svn_revert(
    operation: &VcsOperation,
    request: &SvnRevertRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Validating, "validating SVN revert", None)?;
    let paths = svn_required_paths(prepared, request.scope.as_ref())?;
    let depth = request.depth.as_deref().unwrap_or("infinity");
    operation.phase(OperationPhase::Reverting, "reverting selected paths", None)?;
    let mut args = vec!["revert".to_string(), format!("--depth={depth}")];
    args.push("--".into());
    args.extend(paths.clone());
    checked_output(
        VcsKind::Svn,
        "svn revert",
        run_svn(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"reverted_paths": paths, "unscheduled_paths": [],
            "conflicted_paths_resolved": 0, "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn svn_commit(
    operation: &VcsOperation,
    request: &SvnCommitRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Validating, "validating SVN commit", None)?;
    let message = required_nonempty(&request.message, "message")?;
    let paths = svn_required_paths(prepared, request.scope.as_ref())?;
    if request.include_unversioned.unwrap_or(false) {
        return Err(vcs_error(
            "svn_not_versioned",
            CoreErrorKind::InvalidInput,
            "include_unversioned cannot bypass svn_add in a core commit",
            false,
            "Run svn_add for intended unversioned paths, then commit the exact paths.",
            Value::Null,
        ));
    }
    let info = svn_info(prepared, cancel, deadline)?;
    if let Some(expected) = request.expected_working_copy_revision
        && info["revision"].as_u64() != Some(expected)
    {
        return Err(vcs_error(
            "vcs_state_stale",
            CoreErrorKind::Conflict,
            "working-copy revision changed before commit",
            true,
            "Refresh svn_status and retry.",
            json!({"expected": expected, "actual": info["revision"]}),
        ));
    }
    operation.phase(
        OperationPhase::Committing,
        "committing selected paths",
        None,
    )?;
    let mut args = vec![
        "commit".to_string(),
        "--message".to_string(),
        message.to_string(),
    ];
    args.push("--".into());
    args.extend(paths.clone());
    let output = checked_output(
        VcsKind::Svn,
        "svn commit",
        run_svn(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let revision = parse_svn_commit_revision(&output.stdout_text())
        .or_else(|| {
            paths
                .first()
                .and_then(|path| svn_path_revision(prepared, path, cancel, deadline).ok())
        })
        .or_else(|| {
            svn_info(prepared, cancel, deadline)
                .ok()
                .and_then(|info| info["revision"].as_u64())
        });
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"revision": revision, "url": info["url"], "committed_paths": paths,
            "outcome_unknown": false, "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}
fn svn_path_revision(
    prepared: &PreparedRepository,
    path: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<u64, CoreError> {
    let output = checked_output(
        VcsKind::Svn,
        "svn info path revision",
        run_svn(
            ["info", "--show-item", "revision", "--", path],
            prepared,
            cancel,
            deadline,
            None,
        )?,
    )?;
    output
        .stdout_text()
        .trim()
        .parse::<u64>()
        .map_err(|error| vcs_internal(format!("parse svn path revision: {error}")))
}
fn parse_svn_commit_revision(output: &str) -> Option<u64> {
    output
        .split("Committed revision ")
        .nth(1)
        .and_then(|value| {
            value
                .trim_end_matches('.')
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
        })
}

fn svn_update(
    operation: &VcsOperation,
    request: &SvnUpdateRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Validating, "validating SVN update", None)?;
    let conflict_policy = request.conflict_policy.as_deref().unwrap_or("postpone");
    if conflict_policy != "postpone" {
        return Err(vcs_error(
            "svn_conflict",
            CoreErrorKind::InvalidInput,
            "only conflict_policy=postpone is supported",
            false,
            "Use postpone and resolve conflicts explicitly.",
            Value::Null,
        ));
    }
    let old_info = svn_info(prepared, cancel, deadline)?;
    let paths = svn_required_paths_or_root(prepared, request.scope.as_ref())?;
    operation.phase(OperationPhase::Updating, "updating working copy", None)?;
    let mut args = vec![
        "update".to_string(),
        "--accept".to_string(),
        "postpone".to_string(),
    ];
    if request.ignore_externals.unwrap_or(true) {
        args.push("--ignore-externals".into());
    }
    if request.force.unwrap_or(false) {
        args.push("--force".into());
    }
    if let Some(depth) = request.depth.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push(format!("--depth={depth}"));
    }
    if let Some(DiffEndpoint::Number { value }) = request.revision {
        args.push(format!("--revision={value}"));
    } else if matches!(request.revision, Some(DiffEndpoint::Head)) {
        args.push("--revision=HEAD".into());
    }
    args.push("--".into());
    args.extend(paths);
    let output = run_svn(args, prepared, cancel, deadline, Some(operation))?;
    if !output.success() {
        let error = classify_command_error(VcsKind::Svn, "svn update", &output);
        let new_info = svn_info(prepared, cancel, deadline)?;
        let result = json!({"old_revision": old_info["revision"], "new_revision": new_info["revision"],
            "updated_paths": [], "added_paths": [], "deleted_paths": [],
            "conflicted_paths": [], "skipped_paths": []});
        return Ok(FinishOutcome::Partial(
            result,
            error,
            vec![json!({
            "code": "svn_update_partial", "message": "Refresh svn_status and cleanup if needed."})],
        ));
    }
    let new_info = svn_info(prepared, cancel, deadline)?;
    let updated_paths = output
        .stdout_text()
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            (trimmed.starts_with('U')
                || trimmed.starts_with('A')
                || trimmed.starts_with('D')
                || trimmed.starts_with('G'))
            .then(|| trimmed.get(1..).unwrap_or("").trim().to_string())
        })
        .collect::<Vec<_>>();
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"old_revision": old_info["revision"], "new_revision": new_info["revision"],
            "updated_paths": updated_paths, "added_paths": [], "deleted_paths": [],
            "conflicted_paths": [], "skipped_paths": [], "state_revision": state_revision}),
        changed: old_info["revision"] != new_info["revision"],
        warnings: Vec::new(),
    }))
}

fn svn_cleanup(
    operation: &VcsOperation,
    request: &SvnCleanupRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Cleanup, "cleaning working copy", None)?;
    if request.remove_unversioned.unwrap_or(false) || request.remove_ignored.unwrap_or(false) {
        return Err(CoreError::invalid_args(
            "svn_cleanup does not delete unversioned or ignored files; use a files capability",
        ));
    }
    let mut args = vec!["cleanup".to_string()];
    if request.fix_recorded_timestamps.unwrap_or(false) {
        args.push("--fix-recorded-timestamps".into());
    }
    if request.vacuum_pristines.unwrap_or(false) {
        args.push("--vacuum-pristines".into());
    }
    checked_output(
        VcsKind::Svn,
        "svn cleanup",
        run_svn(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"cleaned": true, "locks_removed": 0, "unversioned_removed": 0,
            "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn svn_lock(
    operation: &VcsOperation,
    request: &SvnLockRequest,
    prepared: &PreparedRepository,
    steal: bool,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Locking, "locking paths", None)?;
    let paths = svn_required_paths(prepared, request.scope.as_ref())?;
    let mut args = vec!["lock".to_string()];
    if steal || request.steal.unwrap_or(false) {
        args.push("--force".into());
    }
    if let Some(comment) = request.comment.as_deref().filter(|v| !v.trim().is_empty()) {
        args.push("--message".into());
        args.push(comment.into());
    }
    args.push("--".into());
    args.extend(paths.clone());
    checked_output(
        VcsKind::Svn,
        "svn lock",
        run_svn(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"locked_paths": paths, "unlocked_paths": [],
            "stolen_paths": if steal || request.steal.unwrap_or(false) { paths } else { Vec::<String>::new() },
            "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn svn_unlock(
    operation: &VcsOperation,
    request: &SvnUnlockRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    operation.phase(OperationPhase::Unlocking, "unlocking paths", None)?;
    let paths = svn_required_paths(prepared, request.scope.as_ref())?;
    let mut args = vec!["unlock".to_string()];
    if request.break_lock.unwrap_or(false) {
        args.push("--force".into());
    }
    args.push("--".into());
    args.extend(paths.clone());
    checked_output(
        VcsKind::Svn,
        "svn unlock",
        run_svn(args, prepared, cancel, deadline, Some(operation))?,
    )?;
    let state_revision = current_svn_state_revision(prepared, cancel, deadline)?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"locked_paths": [], "unlocked_paths": paths,
            "stolen_paths": [], "state_revision": state_revision}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn svn_required_paths(
    prepared: &PreparedRepository,
    scope: Option<&ScopeRequest>,
) -> Result<Vec<String>, CoreError> {
    let paths = normalise_scope(prepared, scope)?;
    if paths.is_empty() {
        return Err(vcs_error(
            "vcs_scope_empty",
            CoreErrorKind::InvalidInput,
            "SVN write operations require an explicit path scope",
            false,
            "Provide scope.paths with at least one path.",
            Value::Null,
        ));
    }
    Ok(paths)
}
fn svn_required_paths_or_root(
    prepared: &PreparedRepository,
    scope: Option<&ScopeRequest>,
) -> Result<Vec<String>, CoreError> {
    let paths = normalise_scope(prepared, scope)?;
    Ok(if paths.is_empty() {
        vec![".".to_string()]
    } else {
        paths
    })
}
fn current_svn_state_revision(
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<String, CoreError> {
    let output = run_svn(["status", "--xml"], prepared, cancel, deadline, None)?;
    let info = svn_info(prepared, cancel, deadline)?;
    Ok(revision_id(
        "svnrev",
        &[&output.stdout, info["revision"].to_string().as_bytes()],
    ))
}

fn domain_json<T: serde::Serialize>(label: &str, value: T) -> Result<Value, CoreError> {
    serde_json::to_value(value).map_err(|error| vcs_internal(format!("serialize {label}: {error}")))
}

fn domain_error(label: &str, error: String) -> CoreError {
    let detail = sanitize_output(&error);
    let lower = detail.to_ascii_lowercase();
    let (code, kind, retryable, recovery) = if lower.contains("not a git repository")
        || lower.contains("不在 git")
    {
        (
            "vcs_not_repository",
            CoreErrorKind::NotFound,
            false,
            "Select a path inside a Git worktree.",
        )
    } else if lower.contains("冲突") || lower.contains("conflict") || lower.contains("未合并")
    {
        (
            "git_operation_conflict",
            CoreErrorKind::Conflict,
            true,
            "Resolve conflicts or refresh the repository state, then retry.",
        )
    } else if lower.contains("尚未配置") || lower.contains("没有可") || lower.contains("没有进行中")
    {
        (
            "git_operation_precondition",
            CoreErrorKind::PreconditionFailed,
            false,
            "Refresh the Git workspace and choose an operation that is currently valid.",
        )
    } else if lower.contains("确认") {
        (
            "confirmation_required",
            CoreErrorKind::Forbidden,
            false,
            "Review the operation scope and retry with explicit confirmation.",
        )
    } else {
        (
            "git_operation_failed",
            CoreErrorKind::External,
            true,
            "Inspect the repository state and command output, then retry.",
        )
    };
    vcs_error(
        code,
        kind,
        format!("{label} failed: {detail}"),
        retryable,
        recovery,
        Value::Null,
    )
}

fn graph_scope(scope: Option<&ScopeRequest>) -> Result<crate::git::log::GitGraphScope, CoreError> {
    match scope {
        None | Some(ScopeRequest::Repository) => Ok(crate::git::log::GitGraphScope::Repository),
        Some(ScopeRequest::Directory { path }) => Ok(crate::git::log::GitGraphScope::directory(
            PathBuf::from(path),
        )),
        Some(ScopeRequest::File { path }) => {
            Ok(crate::git::log::GitGraphScope::file(PathBuf::from(path)))
        }
        Some(ScopeRequest::Paths { .. }) => Err(CoreError::invalid_args(
            "git graph/log scope must be repository, directory, or file",
        )),
    }
}

fn git_branch_snapshot_read(
    request: &GitRepositoryRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let snapshot = git_branch_snapshot(&prepared.root)
        .map_err(|error| domain_error("Git branch snapshot", error))?;
    domain_json("Git branch snapshot", snapshot)
}

fn git_compare_branches_read(
    request: &GitCompareBranchesRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let base = required_nonempty(&request.base, "base")?;
    let head = required_nonempty(&request.head, "head")?;
    let result = compare_branches(&prepared.root, base, head)
        .map_err(|error| domain_error("Git branch compare", error))?;
    domain_json("Git branch compare", result)
}

fn git_operation_status_read(
    request: &GitRepositoryRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let status = git_operation_status(&prepared.root)
        .map_err(|error| domain_error("Git operation status", error))?;
    domain_json("Git operation status", status)
}

fn git_commit_state_read(
    request: &GitRepositoryRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let state = crate::git::git_commit_state(&prepared.root)
        .map_err(|error| domain_error("Git commit state", error))?;
    domain_json("Git commit state", state)
}

fn git_commit_check_read(
    request: &GitCommitCheckRequest,
    _prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let message = request.message.as_str();
    let subject = message.lines().next().unwrap_or_default().trim_end();
    Ok(json!({
        "warning": crate::git::commit_subject_warning(message),
        "subject_chars": subject.chars().count(),
        "empty": message.trim().is_empty(),
    }))
}

fn git_graph_context_read(
    request: &GitGraphRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let scope = graph_scope(request.scope.as_ref())?;
    let context = crate::git::log::git_graph_context(&prepared.root, &scope)
        .map_err(|error| domain_error("Git graph context", error.to_string()))?;
    domain_json("Git graph context", context)
}

fn git_log_read(
    request: &GitLogRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let scope = graph_scope(request.scope.as_ref())?;
    let filters = request.filters.clone().unwrap_or_default();
    let filter = crate::git::log::GitLogFilter {
        branch: filters.branch,
        author: filters.author,
        since: filters.since,
        until: filters.until,
        path: filters.path,
        text: filters.text,
        regex: filters.regex.unwrap_or(false),
        hash: filters.hash,
    };
    let page = crate::git::log::git_graph_page(
        &prepared.root,
        &scope,
        filter,
        request.cursor.as_deref(),
        request
            .limit
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .clamp(1, MAX_HISTORY_LIMIT) as u32,
    )
    .map_err(|error| domain_error("Git log page", error.to_string()))?;
    domain_json("Git log page", page)
}

fn git_commit_details_read(
    request: &GitCommitRefRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let scope = graph_scope(request.scope.as_ref())?;
    let hash = required_nonempty(&request.commit, "commit")?;
    let details = crate::git::log::git_graph_commit_details(&prepared.root, &scope, hash)
        .map_err(|error| domain_error("Git commit details", error.to_string()))?;
    domain_json("Git commit details", details)
}

fn git_commit_tree_read(
    request: &GitCommitRefRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let scope = graph_scope(request.scope.as_ref())?;
    let hash = required_nonempty(&request.commit, "commit")?;
    let entries = crate::git::log::git_graph_commit_tree(&prepared.root, &scope, hash)
        .map_err(|error| domain_error("Git commit tree", error.to_string()))?;
    domain_json("Git commit tree", entries)
}

fn git_rebase_plan_read(
    request: &GitRepositoryRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let plan = git_rebase::git_rebase_plan(&prepared.root)
        .map_err(|error| domain_error("Git rebase plan", error))?;
    domain_json("Git rebase plan", plan)
}

fn git_rebase_status_read(
    request: &GitRepositoryRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let status = git_rebase::git_rebase_status(&prepared.root)
        .map_err(|error| domain_error("Git rebase status", error))?;
    Ok(json!({ "state": status }))
}

fn git_diff_document_read(
    request: &GitDiffDocumentRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let relative = safe_relative_path(&prepared.root, &request.path)?;
    let document = crate::diff::git_diff(&DomainGitDiffRequest {
        path: prepared.root.join(relative),
        old: request.old.clone(),
        new: request.new.clone(),
        ignore_whitespace: request.ignore_whitespace.unwrap_or(false),
    })
    .map_err(|error| domain_error("Git diff document", error))?;
    domain_json("Git diff document", document)
}

fn git_stash_list_read(
    request: &GitRepositoryRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let entries =
        git_stash_list(&prepared.root).map_err(|error| domain_error("Git stash list", error))?;
    domain_json("Git stash list", entries)
}

fn git_stash_diff_read(
    request: &GitStashDiffRequest,
    prepared: &PreparedRepository,
) -> Result<Value, CoreError> {
    validate_schema_version(request.schema_version)?;
    let lines = git_stash_diff(&prepared.root, request.index)
        .map_err(|error| domain_error("Git stash diff", error))?;
    domain_json("Git stash diff", lines)
}

fn cancelled_error() -> CoreError {
    vcs_error(
        "vcs_cancelled",
        CoreErrorKind::Cancelled,
        "VCS operation was cancelled",
        true,
        "Refresh status before retrying.",
        Value::Null,
    )
}

fn ensure_not_cancelled(cancel: &AtomicBool) -> Result<(), CoreError> {
    if cancel.load(Ordering::SeqCst) {
        Err(cancelled_error())
    } else {
        Ok(())
    }
}

fn run_git_success(
    operation: &VcsOperation,
    label: &str,
    phase: OperationPhase,
    args: impl IntoIterator<Item = impl Into<OsString>>,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<CommandOutput, CoreError> {
    operation.phase(phase, label, None)?;
    ensure_not_cancelled(cancel)?;
    checked_output(
        VcsKind::Git,
        label,
        run_git(args, prepared, cancel, deadline, Some(operation))?,
    )
}

fn finish_message(message: String) -> FinishOutcome {
    FinishOutcome::Success(OperationRunResult {
        result: json!({ "message": message }),
        changed: true,
        warnings: Vec::new(),
    })
}

fn git_checkout_kind(value: &str) -> Result<GitRefKind, CoreError> {
    match value.trim() {
        "local_branch" => Ok(GitRefKind::LocalBranch),
        "remote_branch" => Ok(GitRefKind::RemoteBranch),
        "tag" => Ok(GitRefKind::Tag),
        "commit" => Ok(GitRefKind::Commit),
        _ => Err(CoreError::invalid_args(
            "kind must be local_branch, remote_branch, tag, or commit",
        )),
    }
}

fn git_checkout_operation(
    operation: &VcsOperation,
    request: &GitCheckoutRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let target = required_nonempty(&request.target, "target")?;
    let kind = git_checkout_kind(&request.kind)?;
    let dirty_policy = match request.dirty_policy.as_deref().unwrap_or("cancel") {
        "cancel" => GitDirtyPolicy::Cancel,
        "stash" => GitDirtyPolicy::Stash,
        _ => {
            return Err(CoreError::invalid_args(
                "dirty_policy must be cancel or stash",
            ));
        }
    };
    operation.phase(OperationPhase::Validating, "checking worktree state", None)?;
    let status = checked_output(
        VcsKind::Git,
        "git checkout status",
        run_git(
            ["status", "--porcelain=v1", "--untracked-files=normal"],
            prepared,
            cancel,
            deadline,
            Some(operation),
        )?,
    )?;
    if !status.stdout_text().trim().is_empty() && dirty_policy == GitDirtyPolicy::Cancel {
        return Err(vcs_error(
            "git_worktree_dirty",
            CoreErrorKind::Conflict,
            "the worktree has uncommitted changes",
            true,
            "Commit, stage, or choose the stash dirty policy before checkout.",
            Value::Null,
        ));
    }
    if !status.stdout_text().trim().is_empty() {
        let message = crate::git_branches::git_checkout(&prepared.root, target, kind, dirty_policy)
            .map_err(|error| domain_error("Git checkout", error))?;
        return Ok(finish_message(message));
    }
    let mut args = vec!["checkout".to_string()];
    match kind {
        GitRefKind::LocalBranch => {}
        GitRefKind::RemoteBranch => args.push("--track".into()),
        GitRefKind::Tag | GitRefKind::Commit => args.push("--detach".into()),
    }
    args.push(target.to_string());
    run_git_success(
        operation,
        "git checkout",
        OperationPhase::CheckingOut,
        args,
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已切换到 {target}")))
}

fn git_branch_create_operation(
    operation: &VcsOperation,
    request: &GitBranchCreateRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let name = required_nonempty(&request.name, "name")?;
    let start = request.start_point.as_deref().unwrap_or("HEAD").trim();
    let mut args = vec!["branch".to_string(), name.to_string()];
    if !start.is_empty() && start != "HEAD" {
        args.push(start.to_string());
    }
    run_git_success(
        operation,
        "git branch create",
        OperationPhase::Finalizing,
        args,
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已创建分支 {name}")))
}

fn git_branch_rename_operation(
    operation: &VcsOperation,
    request: &GitBranchRenameRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let old = required_nonempty(&request.old_name, "old_name")?;
    let new = required_nonempty(&request.new_name, "new_name")?;
    run_git_success(
        operation,
        "git branch rename",
        OperationPhase::Finalizing,
        ["branch", "-m", old, new],
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已将分支 {old} 重命名为 {new}")))
}

fn git_branch_delete_operation(
    operation: &VcsOperation,
    request: &GitBranchDeleteRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    if request.names.is_empty() {
        return Err(CoreError::invalid_args(
            "names must contain at least one branch",
        ));
    }
    let flag = if request.force.unwrap_or(false) {
        "-D"
    } else {
        "-d"
    };
    let total = request.names.len();
    let mut deleted = Vec::new();
    for (index, name) in request.names.iter().enumerate() {
        operation.progress(Some(index as u64), Some(total as u64), "branches")?;
        let name = required_nonempty(name, "branch name")?;
        match run_git_success(
            operation,
            "git branch delete",
            OperationPhase::Finalizing,
            ["branch", flag, name],
            prepared,
            cancel,
            deadline,
        ) {
            Ok(_) => deleted.push(name.to_string()),
            Err(error) => {
                let result = json!({
                    "deleted_branches": deleted,
                    "failed_branch": name,
                    "force": request.force.unwrap_or(false),
                });
                return Ok(FinishOutcome::Partial(
                    result,
                    error,
                    vec![json!({
                        "code": "git_branch_delete_partial",
                        "message": "Some branches were deleted before the command failed."
                    })],
                ));
            }
        }
    }
    operation.progress(Some(total as u64), Some(total as u64), "branches")?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({"deleted_branches": deleted, "force": request.force.unwrap_or(false)}),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_remote_branch_delete_operation(
    operation: &VcsOperation,
    request: &GitRemoteBranchDeleteRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let remote = required_nonempty(&request.remote, "remote")?;
    let branch = required_nonempty(&request.branch, "branch")?;
    run_git_success(
        operation,
        "git remote branch delete",
        OperationPhase::Pushing,
        ["push", "--force-with-lease", "--delete", remote, branch],
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已删除远程分支 {remote}/{branch}")))
}

fn git_branch_upstream_operation(
    operation: &VcsOperation,
    request: &GitBranchUpstreamRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let branch = required_nonempty(&request.branch, "branch")?;
    let mut args = vec!["branch".to_string()];
    match request
        .upstream
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(upstream) => args.push(format!("--set-upstream-to={upstream}")),
        None => args.push("--unset-upstream".into()),
    }
    args.push(branch.to_string());
    run_git_success(
        operation,
        "git branch upstream",
        OperationPhase::Finalizing,
        args,
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已更新 {branch} 的上游")))
}

fn git_tag_create_operation(
    operation: &VcsOperation,
    request: &GitTagCreateRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let name = required_nonempty(&request.name, "name")?;
    let target = required_nonempty(&request.target, "target")?;
    let annotated = request.annotated.unwrap_or(false);
    let message = request.message.as_deref().unwrap_or("").trim();
    if annotated && message.is_empty() {
        return Err(CoreError::invalid_args("annotated tags require a message"));
    }
    let args = if annotated {
        vec![
            "tag".to_string(),
            "-a".into(),
            name.into(),
            target.into(),
            "-m".into(),
            message.into(),
        ]
    } else {
        vec!["tag".to_string(), name.into(), target.into()]
    };
    run_git_success(
        operation,
        "git tag create",
        OperationPhase::Finalizing,
        args,
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已创建标签 {name}")))
}

fn git_tag_delete_operation(
    operation: &VcsOperation,
    request: &GitTagNameRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let name = required_nonempty(&request.name, "name")?;
    run_git_success(
        operation,
        "git tag delete",
        OperationPhase::Finalizing,
        ["tag", "-d", name],
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已删除标签 {name}")))
}

fn git_tag_push_operation(
    operation: &VcsOperation,
    request: &GitTagRemoteRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let remote = required_nonempty(&request.remote, "remote")?;
    let name = required_nonempty(&request.name, "name")?;
    run_git_success(
        operation,
        "git tag push",
        OperationPhase::Pushing,
        ["push", remote, &format!("refs/tags/{name}")],
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已推送标签 {name}")))
}

fn git_tag_delete_remote_operation(
    operation: &VcsOperation,
    request: &GitTagRemoteRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let remote = required_nonempty(&request.remote, "remote")?;
    let name = required_nonempty(&request.name, "name")?;
    run_git_success(
        operation,
        "git remote tag delete",
        OperationPhase::Pushing,
        ["push", remote, &format!(":refs/tags/{name}")],
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已删除远程标签 {name}")))
}

fn git_worktree_create_operation(
    operation: &VcsOperation,
    request: &GitWorktreeCreateRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    let destination = required_nonempty(&request.destination, "destination")?;
    let branch = required_nonempty(&request.branch, "branch")?;
    run_git_success(
        operation,
        "git worktree create",
        OperationPhase::Finalizing,
        ["worktree", "add", destination, branch],
        prepared,
        cancel,
        deadline,
    )?;
    Ok(finish_message(format!("已创建 worktree {destination}")))
}

fn git_operation_control_operation(
    operation: &VcsOperation,
    request: &GitOperationControlRequest,
    prepared: &PreparedRepository,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    operation.phase(
        OperationPhase::Finalizing,
        "controlling Git operation",
        None,
    )?;
    let action = match request.action.trim() {
        "continue" => GitOperationAction::Continue,
        "skip" => GitOperationAction::Skip,
        "abort" => GitOperationAction::Abort,
        _ => {
            return Err(CoreError::invalid_args(
                "action must be continue, skip, or abort",
            ));
        }
    };
    let message = crate::git::run_git_operation_control(&prepared.root, action)
        .map_err(|error| domain_error("Git operation control", error))?;
    Ok(finish_message(message))
}

fn git_rebase_start_operation(
    operation: &VcsOperation,
    request: &GitRebaseStartRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(OperationPhase::Rebasing, "rewriting selected history", None)?;
    let state = git_rebase::git_rebase(&prepared.root, &request.spec)
        .map_err(|error| domain_error("Git rebase", error))?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: domain_json("Git rebase state", state)?,
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_rebase_control_operation(
    operation: &VcsOperation,
    request: &GitRebaseControlRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(OperationPhase::Rebasing, "controlling rebase", None)?;
    let state: GitRebaseState = match request.action.trim() {
        "continue" => git_rebase::git_rebase_continue(&prepared.root),
        "skip" => git_rebase::git_rebase_skip(&prepared.root),
        "abort" => git_rebase::git_rebase_abort(&prepared.root),
        _ => {
            return Err(CoreError::invalid_args(
                "action must be continue, skip, or abort",
            ));
        }
    }
    .map_err(|error| domain_error("Git rebase control", error))?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: domain_json("Git rebase state", state)?,
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_rebase_fixup_operation(
    operation: &VcsOperation,
    request: &GitRebaseFixupRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(
        OperationPhase::Rebasing,
        "folding worktree into history",
        None,
    )?;
    let commit = required_nonempty(&request.commit, "commit")?;
    let state = git_rebase::git_rebase_fixup_worktree(
        &prepared.root,
        commit,
        request.allow_rewrite_pushed.unwrap_or(false),
    )
    .map_err(|error| domain_error("Git rebase fixup", error))?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: domain_json("Git rebase state", state)?,
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_stash_save_operation(
    operation: &VcsOperation,
    request: &GitStashSaveRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(OperationPhase::Staging, "saving stash", None)?;
    let paths = request
        .paths
        .iter()
        .map(|path| safe_relative_path(&prepared.root, path).map(PathBuf::from))
        .collect::<Result<Vec<_>, _>>()?;
    let message = git_stash_save(
        &prepared.root,
        GitStashSaveOptions {
            message: request.message.clone(),
            include_untracked: request.include_untracked.unwrap_or(false),
            keep_index: request.keep_index.unwrap_or(false),
            paths,
        },
    )
    .map_err(|error| domain_error("Git stash save", error))?;
    Ok(finish_message(message))
}

enum StashAction {
    Apply,
    Pop,
    Drop,
}

fn git_stash_index_operation(
    operation: &VcsOperation,
    request: &GitStashIndexRequest,
    prepared: &PreparedRepository,
    action: StashAction,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    let phase = match action {
        StashAction::Apply => "applying stash",
        StashAction::Pop => "popping stash",
        StashAction::Drop => "dropping stash",
    };
    operation.phase(OperationPhase::Staging, phase, None)?;
    let result = match action {
        StashAction::Apply => git_stash_apply(&prepared.root, request.index)
            .map_err(|error| domain_error("Git stash apply", error))?,
        StashAction::Pop => git_stash_pop(&prepared.root, request.index)
            .map_err(|error| domain_error("Git stash pop", error))?,
        StashAction::Drop => {
            let message = git_stash_drop(&prepared.root, request.index, true)
                .map_err(|error| domain_error("Git stash drop", error))?;
            return Ok(finish_message(message));
        }
    };
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({
            "message": result.message,
            "operation": result.operation,
            "has_conflicts": result.has_conflicts,
        }),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_stash_clear_operation(
    operation: &VcsOperation,
    request: &GitStashClearRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(OperationPhase::Cleanup, "clearing stashes", None)?;
    let message = git_stash_clear(&prepared.root, true)
        .map_err(|error| domain_error("Git stash clear", error))?;
    Ok(finish_message(message))
}

fn git_stash_branch_operation(
    operation: &VcsOperation,
    request: &GitStashBranchRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(OperationPhase::Staging, "creating branch from stash", None)?;
    let branch = required_nonempty(&request.branch, "branch")?;
    let result = git_stash_branch(&prepared.root, request.index, branch)
        .map_err(|error| domain_error("Git stash branch", error))?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({
            "message": result.message,
            "operation": result.operation,
            "has_conflicts": result.has_conflicts,
        }),
        changed: true,
        warnings: Vec::new(),
    }))
}

fn git_reset_operation(
    operation: &VcsOperation,
    request: &GitResetRequest,
    prepared: &PreparedRepository,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(OperationPhase::Rebasing, "resetting branch", None)?;
    let message = git_reset(&prepared.root, request.mode, &request.target, true)
        .map_err(|error| domain_error("Git reset", error))?;
    Ok(finish_message(message))
}

fn git_revert_operation(
    operation: &VcsOperation,
    request: &GitCommitsRequest,
    prepared: &PreparedRepository,
    cherry_pick: bool,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    if request.commits.is_empty() {
        return Err(CoreError::invalid_args(
            "commits must contain at least one commit",
        ));
    }
    let phase = if cherry_pick {
        "cherry-picking commits"
    } else {
        "reverting commits"
    };
    operation.phase(OperationPhase::Rebasing, phase, None)?;
    let result = if cherry_pick {
        git_cherry_pick(&prepared.root, &request.commits)
    } else {
        git_revert(&prepared.root, &request.commits)
    }
    .map_err(|error| domain_error("Git history operation", error))?;
    Ok(FinishOutcome::Success(OperationRunResult {
        result: json!({
            "message": result.message,
            "operation": result.operation,
            "has_conflicts": result.has_conflicts,
        }),
        changed: true,
        warnings: Vec::new(),
    }))
}

enum SequenceControl {
    RevertContinue,
    RevertAbort,
    CherryPickContinue,
    CherryPickSkip,
    CherryPickAbort,
}

fn git_sequence_control_operation(
    operation: &VcsOperation,
    request: &GitSimpleOperationRequest,
    prepared: &PreparedRepository,
    control: SequenceControl,
    cancel: &AtomicBool,
) -> Result<FinishOutcome, CoreError> {
    validate_schema_version(request.schema_version)?;
    ensure_not_cancelled(cancel)?;
    operation.phase(
        OperationPhase::Rebasing,
        "controlling history operation",
        None,
    )?;
    let message = match control {
        SequenceControl::RevertContinue => {
            git_revert_continue(&prepared.root).map(|outcome| outcome.message)
        }
        SequenceControl::RevertAbort => git_revert_abort(&prepared.root),
        SequenceControl::CherryPickContinue => {
            git_cherry_pick_continue(&prepared.root).map(|outcome| outcome.message)
        }
        SequenceControl::CherryPickSkip => {
            git_cherry_pick_skip(&prepared.root).map(|outcome| outcome.message)
        }
        SequenceControl::CherryPickAbort => git_cherry_pick_abort(&prepared.root),
    }
    .map_err(|error| domain_error("Git operation control", error))?;
    Ok(finish_message(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn invoke_read_runs_repository_reads_and_rejects_writes() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "kite-vcs-read-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create fixture");
        git(&root, &["init", "--quiet"]);
        git(&root, &["config", "user.email", "kite@example.com"]);
        git(&root, &["config", "user.name", "Kite"]);
        std::fs::write(root.join("tracked.txt"), "base\n").expect("write tracked");
        git(&root, &["add", "tracked.txt"]);
        git(&root, &["commit", "-qm", "initial"]);
        std::fs::write(root.join("tracked.txt"), "changed\n").expect("modify tracked");
        std::fs::write(root.join("new.txt"), "new\n").expect("write untracked");

        let status_args = json!({
            "schema_version": 1,
            "repository": root.to_string_lossy(),
            "include_untracked": true,
        })
        .as_object()
        .expect("status args")
        .clone();
        let status = invoke_read("git_status", &status_args, None).expect("read status");
        assert_eq!(status["repository"]["vcs"], "git");
        assert_eq!(status["counts"]["unstaged"], 1);
        assert_eq!(status["counts"]["untracked"], 1);

        let mut scoped_args = status_args.clone();
        scoped_args.insert(
            "scope".into(),
            json!({"kind": "paths", "paths": ["tracked.txt"]}),
        );
        let scoped = invoke_read("git_status", &scoped_args, None).expect("scoped status");
        assert_eq!(scoped["repository"]["head"]["kind"], "branch");
        assert_eq!(scoped["counts"]["unstaged"], 1);
        assert_eq!(scoped["counts"]["untracked"], 0);

        let diff_args = json!({
            "schema_version": 1,
            "repository": root.to_string_lossy(),
            "scope": {"kind": "paths", "paths": ["tracked.txt"]},
            "compare": {
                "old": {"kind": "index"},
                "new": {"kind": "worktree"}
            }
        })
        .as_object()
        .expect("diff args")
        .clone();
        let diff = invoke_read("git_diff", &diff_args, None).expect("read diff");
        assert_eq!(diff["files"][0]["path"], "tracked.txt");

        let mut write_args = status_args;
        write_args.insert("message".into(), json!("must stay blocked"));
        let error = invoke_read("git_commit", &write_args, None).expect_err("write must fail");
        assert_eq!(error.code, "vcs_internal_error");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn head_oid_fast_path_handles_loose_packed_unborn_and_detached_refs() {
        let root = std::env::temp_dir().join(format!(
            "kite-vcs-head-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let git_dir = root.join(".git");
        std::fs::create_dir_all(git_dir.join("refs/heads")).expect("create git dir");
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").expect("write HEAD");
        let prepared = PreparedRepository {
            root: root.clone(),
            metadata: Some(git_dir.clone()),
            git_dir: Some(git_dir.clone()),
            common_dir: Some(git_dir.clone()),
        };
        assert_eq!(read_head_oid_fast(&prepared), Some(None));

        let loose = "a".repeat(40);
        std::fs::write(git_dir.join("refs/heads/main"), format!("{loose}\n"))
            .expect("write loose ref");
        assert_eq!(read_head_oid_fast(&prepared), Some(Some(loose.clone())));

        std::fs::remove_file(git_dir.join("refs/heads/main")).expect("remove loose ref");
        let packed = "b".repeat(40);
        std::fs::write(
            git_dir.join("packed-refs"),
            format!("# pack-refs with: peeled fully-peeled sorted\n{packed} refs/heads/main\n"),
        )
        .expect("write packed refs");
        assert_eq!(read_head_oid_fast(&prepared), Some(Some(packed)));

        let detached = "c".repeat(40);
        std::fs::write(git_dir.join("HEAD"), format!("{detached}\n")).expect("write detached");
        assert_eq!(read_head_oid_fast(&prepared), Some(Some(detached)));

        let _ = std::fs::remove_dir_all(root);
    }
}
