//! UI-independent search capabilities with deterministic provider fallback and
//! process-scoped request/index state.
//!
//! Core API owns permission checks and registry metadata. This module owns
//! query validation, root normalization, filtering, ranking, snippets, index
//! rebuilds, progress events, cooperative cancellation, and stable errors.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ignore::WalkBuilder;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::core_api::{CoreError, CoreErrorKind};
use crate::fs::{
    EntryKind, FileEntry, file_entry_from_metadata, has_generated_parent,
    is_generated_search_directory, is_hidden, search_path_quality_rank,
};
use crate::search_filters::{
    DOCUMENT_EXTENSIONS, IMAGE_EXTENSIONS, MARKDOWN_EXTENSIONS, MEDIA_EXTENSIONS,
    SOURCE_EXTENSIONS, SearchKindFilter,
};

const SCHEMA_VERSION: u64 = 1;
const MAX_WAIT_MS: u64 = 30_000;
const MAX_NAME_RESULTS: usize = 1_000;
const MAX_CONTENT_FILES: usize = 50;
const MAX_CONTENT_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SNIPPETS_PER_FILE: usize = 3;
const MAX_SNIPPET_CHARS: usize = 400;
const MAX_MATCHES_PER_FILE: u64 = 10_000;
const MAX_INDEX_FILES: usize = 250_000;
const MAX_CANDIDATES: usize = 10_000;
const MAX_EVENTS: usize = 1_024;
const EVENT_RETENTION_MS: u64 = 120_000;
const PROGRESS_INTERVAL: u64 = 256;

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchScopeRequest {
    pub roots: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchFiltersRequest {
    pub kind: Option<String>,
    pub modified_within_seconds: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum IndexKind {
    Name,
    Content,
}

impl IndexKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Content => "content",
        }
    }

    fn parse(value: &str) -> Result<Self, CoreError> {
        match value {
            "name" => Ok(Self::Name),
            "content" => Ok(Self::Content),
            other => Err(search_error(
                "SEARCH_INVALID_FILTER",
                CoreErrorKind::InvalidInput,
                format!("indices must contain name or content; got {other}"),
                false,
                "Use name and/or content.",
                Value::Null,
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OperationKind {
    Rebuild,
    Names,
    Content,
}

impl OperationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Rebuild => "rebuild",
            Self::Names => "names",
            Self::Content => "content",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestState {
    Queued,
    Running,
    Cancelling,
    Completed,
    Cancelled,
    Failed,
}

impl RequestState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }
}

#[derive(Clone, Debug, Serialize)]
struct SearchProgress {
    phase: String,
    processed: u64,
    total: Option<u64>,
    unit: String,
    indeterminate: bool,
}

impl SearchProgress {
    fn queued(unit: &str) -> Self {
        Self {
            phase: "queued".to_string(),
            processed: 0,
            total: None,
            unit: unit.to_string(),
            indeterminate: true,
        }
    }

    fn running(unit: &str) -> Self {
        Self {
            phase: "discovering".to_string(),
            processed: 0,
            total: None,
            unit: unit.to_string(),
            indeterminate: true,
        }
    }

    fn ready(unit: &str, processed: u64) -> Self {
        Self {
            phase: "ready".to_string(),
            processed,
            total: Some(processed),
            unit: unit.to_string(),
            indeterminate: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct SearchEvent {
    sequence: u64,
    at_unix_ms: u64,
    kind: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<SearchProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CoreError>,
}

struct RequestInner {
    operation: OperationKind,
    fingerprint: String,
    state: RequestState,
    progress: SearchProgress,
    result: Option<Value>,
    error: Option<CoreError>,
    events: VecDeque<SearchEvent>,
    next_sequence: u64,
    oldest_sequence: u64,
    updated_at_unix_ms: u64,
}

struct SearchRequest {
    request_id: String,
    cancel: AtomicBool,
    inner: Mutex<RequestInner>,
    changed: Condvar,
}

impl SearchRequest {
    fn new(
        request_id: String,
        operation: OperationKind,
        fingerprint: String,
        unit: &str,
    ) -> Arc<Self> {
        let now = unix_ms();
        Arc::new(Self {
            request_id,
            cancel: AtomicBool::new(false),
            inner: Mutex::new(RequestInner {
                operation,
                fingerprint,
                state: RequestState::Queued,
                progress: SearchProgress::queued(unit),
                result: None,
                error: None,
                events: VecDeque::new(),
                next_sequence: 0,
                oldest_sequence: 1,
                updated_at_unix_ms: now,
            }),
            changed: Condvar::new(),
        })
    }

    fn request_id(&self) -> &str {
        &self.request_id
    }

    fn fingerprint(&self) -> String {
        self.inner
            .lock()
            .map(|inner| inner.fingerprint.clone())
            .unwrap_or_default()
    }

    fn operation(&self) -> OperationKind {
        self.inner
            .lock()
            .map(|inner| inner.operation)
            .unwrap_or(OperationKind::Names)
    }

    fn state(&self) -> RequestState {
        self.inner
            .lock()
            .map(|inner| inner.state)
            .unwrap_or(RequestState::Failed)
    }

    fn terminal(&self) -> bool {
        self.state().terminal()
    }

    fn error(&self) -> Option<CoreError> {
        self.inner.lock().ok().and_then(|inner| inner.error.clone())
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn mark_running(&self) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        if inner.state.terminal() || inner.state == RequestState::Cancelling {
            return;
        }
        inner.state = RequestState::Running;
        inner.progress = SearchProgress::running(match inner.operation {
            OperationKind::Rebuild | OperationKind::Names => "files",
            OperationKind::Content => "documents",
        });
        let kind = if inner.operation == OperationKind::Rebuild {
            "index_started"
        } else {
            "search_started"
        };
        let progress = inner.progress.clone();
        push_event_locked(&mut inner, kind, "running", Some(progress), None);
        self.changed.notify_all();
    }

    fn emit_progress(
        &self,
        kind: &str,
        phase: &str,
        processed: u64,
        total: Option<u64>,
        unit: &str,
    ) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        if inner.state.terminal() {
            return;
        }
        if inner.state == RequestState::Queued {
            inner.state = RequestState::Running;
        }
        inner.progress = SearchProgress {
            phase: phase.to_string(),
            processed,
            total,
            unit: unit.to_string(),
            indeterminate: total.is_none(),
        };
        let state = inner.state.as_str().to_string();
        let progress = inner.progress.clone();
        push_event_locked(&mut inner, kind, &state, Some(progress), None);
        self.changed.notify_all();
    }

    fn finish_completed(&self, result: Value, progress: SearchProgress) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        if inner.state.terminal() {
            return;
        }
        inner.state = RequestState::Completed;
        inner.progress = progress;
        inner.result = Some(result);
        let progress = inner.progress.clone();
        push_event_locked(&mut inner, "completed", "completed", Some(progress), None);
        self.changed.notify_all();
    }

    fn finish_cancelled(&self) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        if inner.state.terminal() {
            return;
        }
        inner.state = RequestState::Cancelled;
        inner.progress.phase = "cancelling".to_string();
        inner.progress.indeterminate = true;
        let progress = inner.progress.clone();
        push_event_locked(&mut inner, "cancelled", "cancelled", Some(progress), None);
        self.changed.notify_all();
    }

    fn finish_failed(&self, error: CoreError) {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return,
        };
        if inner.state.terminal() {
            return;
        }
        inner.state = RequestState::Failed;
        inner.progress.phase = "error".to_string();
        inner.progress.indeterminate = true;
        inner.error = Some(error.clone());
        let progress = inner.progress.clone();
        push_event_locked(&mut inner, "failed", "error", Some(progress), Some(error));
        self.changed.notify_all();
    }

    fn request_cancel(&self) -> bool {
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return false,
        };
        if inner.state.terminal() {
            return false;
        }
        let changed = inner.state != RequestState::Cancelling;
        self.cancel.store(true, Ordering::Relaxed);
        if changed {
            inner.state = RequestState::Cancelling;
            inner.progress.phase = "cancelling".to_string();
            inner.progress.indeterminate = true;
            let progress = inner.progress.clone();
            push_event_locked(
                &mut inner,
                "search_progress",
                "cancelling",
                Some(progress),
                None,
            );
            self.changed.notify_all();
        }
        changed
    }

    fn wait_until_terminal(&self, wait_ms: u64) -> bool {
        if wait_ms == 0 {
            return self.terminal();
        }
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return true,
        };
        while !inner.state.terminal() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match self
                .changed
                .wait_timeout(inner, deadline.saturating_duration_since(now))
            {
                Ok((guard, _)) => inner = guard,
                Err(_) => return true,
            }
        }
        inner.state.terminal()
    }

    fn wait_for_events(&self, after_sequence: u64, wait_ms: u64) -> Result<Value, CoreError> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        let mut inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => return Err(request_not_found(&self.request_id)),
        };
        loop {
            check_cursor_locked(&mut inner, after_sequence, &self.request_id)?;
            let has_events = inner
                .events
                .iter()
                .any(|event| event.sequence > after_sequence);
            if has_events || inner.state.terminal() || wait_ms == 0 || Instant::now() >= deadline {
                return Ok(events_value_locked(
                    &inner,
                    after_sequence,
                    &self.request_id,
                ));
            }
            match self
                .changed
                .wait_timeout(inner, deadline.saturating_duration_since(Instant::now()))
            {
                Ok((guard, _)) => inner = guard,
                Err(_) => return Err(request_not_found(&self.request_id)),
            }
        }
    }

    fn execution_value(&self, include_result: bool, deduplicated: bool) -> Value {
        let inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => {
                return json!({
                    "schema_version": SCHEMA_VERSION,
                    "request_id": self.request_id,
                    "operation": self.operation().as_str(),
                    "state": "failed",
                    "deduplicated": deduplicated,
                    "result": null,
                    "progress": SearchProgress::queued("files"),
                    "latest_event_sequence": 0,
                });
            }
        };
        let mut value = json!({
            "schema_version": SCHEMA_VERSION,
            "request_id": self.request_id,
            "operation": inner.operation.as_str(),
            "state": inner.state.as_str(),
            "deduplicated": deduplicated,
            "result": if include_result { inner.result.clone() } else { None },
            "progress": inner.progress,
            "latest_event_sequence": inner.next_sequence,
        });
        if let Some(error) = inner.error.clone()
            && let Some(object) = value.as_object_mut()
        {
            object.insert(
                "error".to_string(),
                serde_json::to_value(error).unwrap_or(Value::Null),
            );
        }
        value
    }

    fn cancel_value(&self) -> Value {
        let inner = match self.inner.lock() {
            Ok(inner) => inner,
            Err(_) => {
                return json!({
                    "schema_version": SCHEMA_VERSION,
                    "request_id": self.request_id,
                    "state": "failed",
                    "cancelled": false,
                    "terminal": true,
                });
            }
        };
        json!({
            "schema_version": SCHEMA_VERSION,
            "request_id": self.request_id,
            "state": inner.state.as_str(),
            "cancelled": inner.state == RequestState::Cancelling,
            "terminal": inner.state.terminal(),
        })
    }
}

fn push_event_locked(
    inner: &mut RequestInner,
    kind: &str,
    state: &str,
    progress: Option<SearchProgress>,
    error: Option<CoreError>,
) {
    let now = unix_ms();
    inner.next_sequence = inner.next_sequence.saturating_add(1);
    inner.events.push_back(SearchEvent {
        sequence: inner.next_sequence,
        at_unix_ms: now,
        kind: kind.to_string(),
        state: state.to_string(),
        progress,
        error,
    });
    while inner.events.len() > MAX_EVENTS {
        if let Some(removed) = inner.events.pop_front() {
            inner.oldest_sequence = removed.sequence.saturating_add(1);
        }
    }
    inner.updated_at_unix_ms = now;
}

fn check_cursor_locked(
    inner: &mut RequestInner,
    after_sequence: u64,
    request_id: &str,
) -> Result<(), CoreError> {
    prune_expired_events_locked(inner);
    if after_sequence.saturating_add(1) < inner.oldest_sequence {
        return Err(search_error(
            "SEARCH_EVENT_CURSOR_EXPIRED",
            CoreErrorKind::Conflict,
            format!("event cursor {after_sequence} is older than the retained event buffer"),
            false,
            "Use search_status to obtain the latest execution state.",
            json!({ "request_id": request_id, "after_sequence": after_sequence }),
        ));
    }
    Ok(())
}

fn prune_expired_events_locked(inner: &mut RequestInner) {
    if !inner.state.terminal() {
        return;
    }
    let cutoff = unix_ms().saturating_sub(EVENT_RETENTION_MS);
    while inner
        .events
        .front()
        .is_some_and(|event| event.at_unix_ms < cutoff)
    {
        if let Some(removed) = inner.events.pop_front() {
            inner.oldest_sequence = removed.sequence.saturating_add(1);
        }
    }
}

fn events_value_locked(inner: &RequestInner, after_sequence: u64, request_id: &str) -> Value {
    let events = inner
        .events
        .iter()
        .filter(|event| event.sequence > after_sequence)
        .cloned()
        .collect::<Vec<_>>();
    let next_sequence = events
        .last()
        .map(|event| event.sequence)
        .unwrap_or(after_sequence);
    json!({
        "schema_version": SCHEMA_VERSION,
        "request_id": request_id,
        "events": events,
        "next_sequence": next_sequence,
        "terminal": inner.state.terminal(),
        "gap": false,
    })
}

#[derive(Clone)]
struct IndexSnapshot {
    root: PathBuf,
    state: String,
    coverage: String,
    providers: Vec<String>,
    documents: u64,
    generation: Option<String>,
    progress: SearchProgress,
    updated_at_unix_ms: u64,
    catalog: Arc<Vec<IndexedEntry>>,
}

#[derive(Clone)]
struct IndexedEntry {
    root: PathBuf,
    entry: FileEntry,
}

#[derive(Clone, Debug)]
struct ParsedFilters {
    kind: SearchKindFilter,
    modified_after_unix_ms: Option<i64>,
}

impl ParsedFilters {
    fn kind_name(&self) -> &'static str {
        match self.kind {
            SearchKindFilter::All => "all",
            SearchKindFilter::Folders => "folders",
            SearchKindFilter::Documents => "documents",
            SearchKindFilter::SourceCode => "source_code",
            SearchKindFilter::Markdown => "markdown",
            SearchKindFilter::Images => "images",
            SearchKindFilter::Media => "media",
        }
    }
}

#[derive(Clone, Debug)]
struct RootCoverage {
    root: PathBuf,
    state: String,
    providers: Vec<String>,
    reason: Option<String>,
}

#[derive(Clone, Debug)]
struct NameMatchInfo {
    kind: &'static str,
    rank: u8,
}

#[derive(Clone, Debug)]
struct NameCandidate {
    root: PathBuf,
    entry: FileEntry,
    match_info: NameMatchInfo,
}

#[derive(Clone, Debug)]
struct ContentSnippet {
    line_number: u64,
    column_start: Option<u64>,
    column_end: Option<u64>,
    text: String,
}

#[derive(Clone, Debug)]
struct ContentCandidate {
    root: PathBuf,
    entry: FileEntry,
    match_count: u64,
    match_count_exact: bool,
    snippets: Vec<ContentSnippet>,
    snippet_length_limited: bool,
}

#[derive(Clone)]
struct RebuildPlan {
    roots: Vec<PathBuf>,
    indices: Vec<IndexKind>,
    mode: String,
    wait_ms: u64,
    request_id: Option<String>,
    fingerprint: String,
}

#[derive(Clone)]
struct NamePlan {
    roots: Vec<PathBuf>,
    coverage: Vec<RootCoverage>,
    query: String,
    regex: bool,
    case_sensitive: bool,
    filters: ParsedFilters,
    limit: usize,
    wait_ms: u64,
    request_id: Option<String>,
    fingerprint: String,
}

#[derive(Clone)]
struct ContentPlan {
    roots: Vec<PathBuf>,
    coverage: Vec<RootCoverage>,
    query: String,
    regex: bool,
    case_sensitive: bool,
    filters: ParsedFilters,
    max_files: usize,
    wait_ms: u64,
    request_id: Option<String>,
    fingerprint: String,
}

enum ParsedOperation {
    Rebuild(RebuildPlan),
    Names(NamePlan),
    Content(ContentPlan),
}

impl ParsedOperation {
    fn operation(&self) -> OperationKind {
        match self {
            Self::Rebuild(_) => OperationKind::Rebuild,
            Self::Names(_) => OperationKind::Names,
            Self::Content(_) => OperationKind::Content,
        }
    }

    fn fingerprint(&self) -> &str {
        match self {
            Self::Rebuild(plan) => &plan.fingerprint,
            Self::Names(plan) => &plan.fingerprint,
            Self::Content(plan) => &plan.fingerprint,
        }
    }

    fn unit(&self) -> &'static str {
        match self {
            Self::Rebuild(_) | Self::Names(_) => "files",
            Self::Content(_) => "documents",
        }
    }

    fn wait_ms(&self) -> u64 {
        match self {
            Self::Rebuild(plan) => plan.wait_ms,
            Self::Names(plan) => plan.wait_ms,
            Self::Content(plan) => plan.wait_ms,
        }
    }

    fn request_id(&self) -> Option<String> {
        match self {
            Self::Rebuild(plan) => plan.request_id.clone(),
            Self::Names(plan) => plan.request_id.clone(),
            Self::Content(plan) => plan.request_id.clone(),
        }
    }

    fn clone_for_spawn(&self) -> Self {
        match self {
            Self::Rebuild(plan) => Self::Rebuild(plan.clone()),
            Self::Names(plan) => Self::Names(plan.clone()),
            Self::Content(plan) => Self::Content(plan.clone()),
        }
    }
}

impl RebuildPlan {
    fn keys(&self) -> Vec<(String, IndexKind)> {
        let mut keys = Vec::new();
        for root in &self.roots {
            for kind in &self.indices {
                keys.push((path_key(root), *kind));
            }
        }
        keys
    }
}

struct IdempotentRequest {
    tool: String,
    fingerprint: String,
    request_id: String,
}

#[derive(Default)]
struct RegistryState {
    requests: HashMap<String, Arc<SearchRequest>>,
    fingerprints: HashMap<String, String>,
    active_rebuilds: HashMap<String, String>,
    active_writers: HashSet<(String, IndexKind)>,
    indexes: HashMap<(String, IndexKind), IndexSnapshot>,
    idempotency: HashMap<String, IdempotentRequest>,
}

#[derive(Clone, Default)]
pub struct SearchOperationRegistry {
    state: Arc<Mutex<RegistryState>>,
}

impl SearchOperationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invoke(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        _trace_id: &str,
        idempotency_key: Option<&str>,
        deadline_unix_ms: Option<u64>,
    ) -> Result<(Value, bool, bool), CoreError> {
        match tool {
            "search_status" => Ok((self.status(arguments)?, false, false)),
            "search_events" => Ok((self.events(arguments)?, false, false)),
            "search_cancel" => self
                .cancel(arguments)
                .map(|(value, changed)| (value, changed, false)),
            "search_rebuild" => self.start(
                ParsedOperation::Rebuild(parse_rebuild(arguments)?),
                idempotency_key,
                deadline_unix_ms,
            ),
            "search_names" => self.start(
                ParsedOperation::Names(parse_names(arguments)?),
                idempotency_key,
                deadline_unix_ms,
            ),
            "search_content" => self.start(
                ParsedOperation::Content(parse_content(arguments)?),
                idempotency_key,
                deadline_unix_ms,
            ),
            _ => Err(search_error(
                "unknown_tool",
                CoreErrorKind::NotFound,
                format!("unknown search capability: {tool}"),
                false,
                "Call list-tools or inspect the MCP tools/list response.",
                Value::Null,
            )),
        }
    }

    fn start(
        &self,
        parsed: ParsedOperation,
        idempotency_key: Option<&str>,
        deadline_unix_ms: Option<u64>,
    ) -> Result<(Value, bool, bool), CoreError> {
        let operation = parsed.operation();
        let fingerprint = parsed.fingerprint().to_string();
        let unit = parsed.unit();
        let wait_ms = parsed.wait_ms();
        let explicit_id = parsed.request_id();
        let (request, deduplicated, idempotent_replay) = {
            let mut state = lock_registry(&self.state)?;
            prune_requests_locked(&mut state);
            if let Some(existing_id) = explicit_id.as_deref()
                && let Some(existing) = state.requests.get(existing_id).cloned()
            {
                if existing.fingerprint() != fingerprint {
                    return Err(search_error(
                        "SEARCH_REQUEST_ID_CONFLICT",
                        CoreErrorKind::Conflict,
                        format!(
                            "request_id {existing_id} is already bound to a different search request"
                        ),
                        false,
                        "Use a unique request id or omit request_id.",
                        json!({ "request_id": existing_id }),
                    ));
                }
                (existing, true, false)
            } else if operation == OperationKind::Rebuild {
                if let Some(key) = idempotency_key
                    && let Some(entry) = state.idempotency.get(key)
                {
                    if entry.tool != operation_tool(operation) || entry.fingerprint != fingerprint {
                        return Err(search_error(
                            "SEARCH_REQUEST_ID_CONFLICT",
                            CoreErrorKind::Conflict,
                            format!(
                                "idempotency key {key} is already bound to a different search request"
                            ),
                            false,
                            "Use a new idempotency key for a different request.",
                            json!({ "idempotency_key": key }),
                        ));
                    }
                    let existing = state
                        .requests
                        .get(&entry.request_id)
                        .cloned()
                        .ok_or_else(|| request_not_found(&entry.request_id))?;
                    (existing, false, true)
                } else if let Some(existing_id) = state.active_rebuilds.get(&fingerprint).cloned()
                    && let Some(existing) = state.requests.get(&existing_id).cloned()
                {
                    (existing, true, false)
                } else {
                    self.create_request_locked(
                        &mut state,
                        &parsed,
                        &fingerprint,
                        unit,
                        idempotency_key,
                    )?
                }
            } else if let Some(key) = idempotency_key {
                if let Some(entry) = state.idempotency.get(key) {
                    if entry.tool != operation_tool(operation) || entry.fingerprint != fingerprint {
                        return Err(search_error(
                            "SEARCH_REQUEST_ID_CONFLICT",
                            CoreErrorKind::Conflict,
                            format!(
                                "idempotency key {key} is already bound to a different search request"
                            ),
                            false,
                            "Use a new idempotency key for a different request.",
                            json!({ "idempotency_key": key }),
                        ));
                    }
                    let existing = state
                        .requests
                        .get(&entry.request_id)
                        .cloned()
                        .ok_or_else(|| request_not_found(&entry.request_id))?;
                    (existing, false, true)
                } else {
                    self.create_request_locked(
                        &mut state,
                        &parsed,
                        &fingerprint,
                        unit,
                        idempotency_key,
                    )?
                }
            } else {
                self.create_request_locked(
                    &mut state,
                    &parsed,
                    &fingerprint,
                    unit,
                    idempotency_key,
                )?
            }
        };

        let new_request = !deduplicated && !idempotent_replay;
        if new_request {
            let registry = self.clone();
            let worker_request = request.clone();
            let worker_parsed = parsed.clone_for_spawn();
            thread::Builder::new()
                .name(format!(
                    "kite-search-{}-{}",
                    operation.as_str(),
                    request.request_id()
                ))
                .spawn(move || match worker_parsed {
                    ParsedOperation::Rebuild(plan) => {
                        run_rebuild(registry, worker_request, plan, deadline_unix_ms)
                    }
                    ParsedOperation::Names(plan) => {
                        run_name_search(registry, worker_request, plan, deadline_unix_ms)
                    }
                    ParsedOperation::Content(plan) => {
                        run_content_search(registry, worker_request, plan, deadline_unix_ms)
                    }
                })
                .map_err(|error| {
                    search_error(
                        "SEARCH_INDEX_WRITE_FAILED",
                        CoreErrorKind::External,
                        format!("failed to start search worker: {error}"),
                        true,
                        "Retry the search request or restart Kite Core.",
                        json!({ "request_id": request.request_id() }),
                    )
                })?;
        }

        request.wait_until_terminal(wait_ms);
        if deadline_unix_ms.is_some_and(|deadline| unix_ms() >= deadline) && !request.terminal() {
            request.request_cancel();
            return Err(search_error(
                "SEARCH_DEADLINE_EXCEEDED",
                CoreErrorKind::Timeout,
                "search execution deadline has expired",
                true,
                "Increase the deadline or narrow the search scope.",
                json!({ "request_id": request.request_id() }),
            ));
        }
        if request.terminal()
            && let Some(error) = request.error()
        {
            return Err(error);
        }
        let data = request.execution_value(true, deduplicated);
        Ok((
            data,
            operation == OperationKind::Rebuild && new_request,
            idempotent_replay,
        ))
    }

    fn create_request_locked(
        &self,
        state: &mut RegistryState,
        parsed: &ParsedOperation,
        fingerprint: &str,
        unit: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(Arc<SearchRequest>, bool, bool), CoreError> {
        let operation = parsed.operation();
        let request_id = parsed.request_id().unwrap_or_else(generate_request_id);
        if state.requests.contains_key(&request_id) {
            return Err(search_error(
                "SEARCH_REQUEST_ID_CONFLICT",
                CoreErrorKind::Conflict,
                format!("request_id {request_id} is already in use"),
                false,
                "Use a unique request id or omit request_id.",
                json!({ "request_id": request_id }),
            ));
        }
        if operation == OperationKind::Rebuild {
            if let ParsedOperation::Rebuild(plan) = parsed {
                let keys = plan.keys();
                if keys.iter().any(|key| state.active_writers.contains(key)) {
                    return Err(search_error(
                        "SEARCH_INDEX_BUSY",
                        CoreErrorKind::Conflict,
                        "another search index writer is active for the selected roots",
                        true,
                        "Wait for the active writer to finish or reuse its request id.",
                        json!({ "request_id": request_id }),
                    ));
                }
                for key in &keys {
                    state.active_writers.insert(key.clone());
                }
                state
                    .active_rebuilds
                    .insert(fingerprint.to_string(), request_id.clone());
                self.mark_indexes_indexing_locked(state, plan);
            }
        }
        let request =
            SearchRequest::new(request_id.clone(), operation, fingerprint.to_string(), unit);
        state.requests.insert(request_id.clone(), request.clone());
        state
            .fingerprints
            .insert(fingerprint.to_string(), request_id.clone());
        if let Some(key) = idempotency_key {
            state.idempotency.insert(
                key.to_string(),
                IdempotentRequest {
                    tool: operation_tool(operation).to_string(),
                    fingerprint: fingerprint.to_string(),
                    request_id,
                },
            );
        }
        Ok((request, false, false))
    }

    fn mark_indexes_indexing_locked(&self, state: &mut RegistryState, plan: &RebuildPlan) {
        for root in &plan.roots {
            for kind in &plan.indices {
                let key = (path_key(root), *kind);
                let previous = state.indexes.get(&key).cloned();
                let catalog = if plan.mode == "full" {
                    Arc::new(Vec::new())
                } else {
                    previous
                        .as_ref()
                        .map(|snapshot| Arc::clone(&snapshot.catalog))
                        .unwrap_or_else(|| Arc::new(Vec::new()))
                };
                let documents = if plan.mode == "full" {
                    0
                } else {
                    previous.as_ref().map_or(0, |snapshot| snapshot.documents)
                };
                state.indexes.insert(
                    key,
                    IndexSnapshot {
                        root: root.clone(),
                        state: "indexing".to_string(),
                        coverage: "partial".to_string(),
                        providers: vec![kind_provider(*kind).to_string()],
                        documents,
                        generation: previous.and_then(|snapshot| snapshot.generation),
                        progress: SearchProgress::running(if *kind == IndexKind::Name {
                            "files"
                        } else {
                            "documents"
                        }),
                        updated_at_unix_ms: unix_ms(),
                        catalog,
                    },
                );
            }
        }
    }

    fn status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        validate_allowed_keys(
            arguments,
            &["roots", "indices", "request_id", "include_request_result"],
        )?;
        let roots = optional_string_array(arguments, "roots")?;
        let indices = parse_indices_optional(
            arguments.get("indices"),
            &[IndexKind::Name, IndexKind::Content],
        )?;
        let request_id = optional_string(arguments, "request_id")?;
        let include_request_result =
            optional_bool(arguments, "include_request_result")?.unwrap_or(false);
        let request = if let Some(request_id) = request_id {
            Some(self.request(request_id)?)
        } else {
            None
        };
        let state = lock_registry(&self.state)?;
        let observed_at = unix_ms();
        let mut indices_value = Map::new();
        let mut index_states = Vec::new();
        for kind in &indices {
            let snapshot = aggregate_index_status(&state, kind, roots.as_deref(), observed_at);
            index_states.push(snapshot.state.clone());
            indices_value.insert(kind.as_str().to_string(), snapshot.value);
        }
        let global_state = if index_states.iter().all(|state| state == "indexing") {
            "indexing"
        } else if index_states.iter().all(|state| state == "ready") {
            "ready"
        } else if index_states.iter().all(|state| state == "unavailable") {
            "unavailable"
        } else {
            "mixed"
        };
        let mut active_requests = state
            .requests
            .values()
            .filter(|request| !request.terminal())
            .map(|request| request.request_id.clone())
            .collect::<Vec<_>>();
        active_requests.sort();
        let request_value =
            request.map(|request| request.execution_value(include_request_result, false));
        Ok(json!({
            "schema_version": SCHEMA_VERSION,
            "observed_at_unix_ms": observed_at,
            "state": global_state,
            "indices": indices_value,
            "active_requests": active_requests,
            "request": request_value,
        }))
    }

    fn events(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        validate_allowed_keys(
            arguments,
            &["request_id", "after_sequence", "limit", "wait_ms"],
        )?;
        let request_id = required_string(arguments, "request_id")?;
        let after_sequence = optional_u64(arguments, "after_sequence")?.unwrap_or(0);
        let limit = optional_u64(arguments, "limit")?
            .unwrap_or(100)
            .clamp(1, MAX_EVENTS as u64) as usize;
        let wait_ms = optional_u64(arguments, "wait_ms")?
            .unwrap_or(0)
            .min(MAX_WAIT_MS);
        let request = self.request(request_id)?;
        let mut value = request.wait_for_events(after_sequence, wait_ms)?;
        if let Some(events) = value.get_mut("events").and_then(Value::as_array_mut) {
            events.truncate(limit);
            if let Some(last) = events.last() {
                let next = last
                    .get("sequence")
                    .and_then(Value::as_u64)
                    .unwrap_or(after_sequence);
                if let Some(object) = value.as_object_mut() {
                    object.insert("next_sequence".to_string(), json!(next));
                }
            }
        }
        Ok(value)
    }

    fn cancel(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        validate_allowed_keys(arguments, &["request_id"])?;
        let request_id = required_string(arguments, "request_id")?;
        let request = self.request(request_id)?;
        let changed = request.request_cancel();
        Ok((request.cancel_value(), changed))
    }

    fn request(&self, request_id: &str) -> Result<Arc<SearchRequest>, CoreError> {
        lock_registry(&self.state)?
            .requests
            .get(request_id)
            .cloned()
            .ok_or_else(|| request_not_found(request_id))
    }

    fn complete_catalog(
        &self,
        roots: &[PathBuf],
        kind: IndexKind,
    ) -> Result<Option<Vec<IndexedEntry>>, CoreError> {
        let state = lock_registry(&self.state)?;
        let mut entries = Vec::new();
        for root in roots {
            let Some(snapshot) = state.indexes.get(&(path_key(root), kind)) else {
                return Ok(None);
            };
            if snapshot.state != "ready" || snapshot.coverage != "complete" {
                return Ok(None);
            }
            entries.extend(snapshot.catalog.iter().cloned());
        }
        Ok(Some(entries))
    }

    fn mark_indexes_partial(&self, plan: &RebuildPlan, error: Option<&CoreError>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        for root in &plan.roots {
            for kind in &plan.indices {
                let key = (path_key(root), *kind);
                if let Some(snapshot) = state.indexes.get_mut(&key) {
                    snapshot.state = if error.is_some() { "error" } else { "partial" }.to_string();
                    snapshot.coverage = "partial".to_string();
                    snapshot.updated_at_unix_ms = unix_ms();
                }
                state.active_writers.remove(&key);
            }
        }
    }

    fn commit_rebuild(
        &self,
        plan: &RebuildPlan,
        built: Vec<BuiltIndex>,
    ) -> Result<Vec<Value>, CoreError> {
        let mut state = lock_registry(&self.state)?;
        let mut summaries = Vec::new();
        for index in built {
            let key = (path_key(&index.root), index.kind);
            let generation = format!(
                "{}-{}",
                index.kind.as_str(),
                NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
            );
            let documents = index.catalog.len() as u64;
            state.indexes.insert(
                key.clone(),
                IndexSnapshot {
                    root: index.root.clone(),
                    state: "ready".to_string(),
                    coverage: "complete".to_string(),
                    providers: vec![kind_provider(index.kind).to_string()],
                    documents,
                    generation: Some(generation.clone()),
                    progress: SearchProgress::ready(
                        if index.kind == IndexKind::Name {
                            "files"
                        } else {
                            "documents"
                        },
                        documents,
                    ),
                    updated_at_unix_ms: unix_ms(),
                    catalog: Arc::new(index.catalog),
                },
            );
            state.active_writers.remove(&key);
            summaries.push(json!({
                "index": index.kind.as_str(),
                "root": index.root,
                "state": "ready",
                "coverage": "complete",
                "documents": documents,
                "generation": generation,
            }));
        }
        state.active_rebuilds.remove(&plan.fingerprint);
        Ok(summaries)
    }

    fn remove_active_rebuild(&self, plan: &RebuildPlan) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.active_rebuilds.remove(&plan.fingerprint);
        for root in &plan.roots {
            for kind in &plan.indices {
                state.active_writers.remove(&(path_key(root), *kind));
            }
        }
    }
}

struct BuiltIndex {
    root: PathBuf,
    kind: IndexKind,
    catalog: Vec<IndexedEntry>,
}

fn operation_tool(operation: OperationKind) -> &'static str {
    match operation {
        OperationKind::Rebuild => "search_rebuild",
        OperationKind::Names => "search_names",
        OperationKind::Content => "search_content",
    }
}

fn kind_provider(kind: IndexKind) -> &'static str {
    match kind {
        IndexKind::Name => "name_index",
        IndexKind::Content => "content_index",
    }
}

fn generate_request_id() -> String {
    format!(
        "search-req-{}-{}-{}",
        std::process::id(),
        unix_ms(),
        NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn parse_rebuild(arguments: &Map<String, Value>) -> Result<RebuildPlan, CoreError> {
    validate_allowed_keys(
        arguments,
        &["roots", "request_id", "indices", "mode", "wait_ms"],
    )?;
    let roots_text = required_string_array(arguments, "roots")?;
    let indices = parse_indices_optional(
        arguments.get("indices"),
        &[IndexKind::Name, IndexKind::Content],
    )?;
    if indices.is_empty() {
        return Err(search_error(
            "SEARCH_INVALID_FILTER",
            CoreErrorKind::InvalidInput,
            "indices must contain at least one index",
            false,
            "Use name and/or content.",
            Value::Null,
        ));
    }
    let mode = optional_string(arguments, "mode")?
        .unwrap_or("incremental")
        .to_string();
    if !matches!(mode.as_str(), "incremental" | "full") {
        return Err(search_error(
            "SEARCH_INVALID_FILTER",
            CoreErrorKind::InvalidInput,
            format!("mode must be incremental or full; got {mode}"),
            false,
            "Use incremental or full.",
            Value::Null,
        ));
    }
    let wait_ms = optional_u64(arguments, "wait_ms")?
        .unwrap_or(0)
        .min(MAX_WAIT_MS);
    let request_id = optional_request_id(arguments)?;
    let (roots, _coverage) = resolve_roots(&roots_text, false)?;
    let fingerprint = canonical_fingerprint("search_rebuild", arguments)?;
    Ok(RebuildPlan {
        roots,
        indices,
        mode,
        wait_ms,
        request_id,
        fingerprint,
    })
}

fn parse_names(arguments: &Map<String, Value>) -> Result<NamePlan, CoreError> {
    validate_allowed_keys(
        arguments,
        &[
            "request_id",
            "scope",
            "query",
            "query_mode",
            "case_sensitive",
            "filters",
            "limit",
            "wait_ms",
        ],
    )?;
    let scope: SearchScopeRequest = serde_json::from_value(
        arguments
            .get("scope")
            .cloned()
            .ok_or_else(|| invalid_arguments("scope is required"))?,
    )
    .map_err(|error| invalid_arguments(format!("invalid scope: {error}")))?;
    if scope.roots.is_empty() {
        return Err(search_error(
            "SEARCH_SCOPE_EMPTY",
            CoreErrorKind::InvalidInput,
            "scope.roots must contain at least one root",
            false,
            "Select at least one valid root directory.",
            Value::Null,
        ));
    }
    let query = required_string(arguments, "query")?.trim().to_string();
    if query.is_empty() {
        return Err(search_error(
            "SEARCH_INVALID_QUERY",
            CoreErrorKind::InvalidInput,
            "query must not be empty",
            false,
            "Provide a non-empty search query.",
            Value::Null,
        ));
    }
    let query_mode = optional_string(arguments, "query_mode")?.unwrap_or("literal");
    let regex = parse_query_mode(query_mode)?;
    let case_sensitive = optional_bool(arguments, "case_sensitive")?.unwrap_or(false);
    validate_query(&query, regex, case_sensitive)?;
    let filters = parse_filters(arguments.get("filters"))?;
    let limit = optional_u64(arguments, "limit")?.unwrap_or(MAX_NAME_RESULTS as u64) as usize;
    if !(1..=MAX_NAME_RESULTS).contains(&limit) {
        return Err(search_error(
            "SEARCH_INVALID_LIMIT",
            CoreErrorKind::InvalidInput,
            format!("limit must be between 1 and {MAX_NAME_RESULTS}"),
            false,
            "Use a limit between 1 and 1000.",
            json!({ "limit": limit }),
        ));
    }
    let wait_ms = optional_u64(arguments, "wait_ms")?
        .unwrap_or(MAX_WAIT_MS)
        .min(MAX_WAIT_MS);
    let request_id = optional_request_id(arguments)?;
    let (roots, coverage) = resolve_roots(&scope.roots, true)?;
    let fingerprint = canonical_fingerprint("search_names", arguments)?;
    Ok(NamePlan {
        roots,
        coverage,
        query,
        regex,
        case_sensitive,
        filters,
        limit,
        wait_ms,
        request_id,
        fingerprint,
    })
}

fn parse_content(arguments: &Map<String, Value>) -> Result<ContentPlan, CoreError> {
    validate_allowed_keys(
        arguments,
        &[
            "request_id",
            "scope",
            "query",
            "query_mode",
            "case_sensitive",
            "filters",
            "max_files",
            "wait_ms",
        ],
    )?;
    let scope: SearchScopeRequest = serde_json::from_value(
        arguments
            .get("scope")
            .cloned()
            .ok_or_else(|| invalid_arguments("scope is required"))?,
    )
    .map_err(|error| invalid_arguments(format!("invalid scope: {error}")))?;
    if scope.roots.is_empty() {
        return Err(search_error(
            "SEARCH_SCOPE_EMPTY",
            CoreErrorKind::InvalidInput,
            "scope.roots must contain at least one root",
            false,
            "Select at least one valid root directory.",
            Value::Null,
        ));
    }
    let query = required_string(arguments, "query")?.trim().to_string();
    if query.is_empty() {
        return Err(search_error(
            "SEARCH_INVALID_QUERY",
            CoreErrorKind::InvalidInput,
            "query must not be empty",
            false,
            "Provide a non-empty search query.",
            Value::Null,
        ));
    }
    let query_mode = optional_string(arguments, "query_mode")?.unwrap_or("literal");
    let regex = parse_query_mode(query_mode)?;
    let case_sensitive = optional_bool(arguments, "case_sensitive")?.unwrap_or(false);
    validate_query(&query, regex, case_sensitive)?;
    let filters = parse_filters(arguments.get("filters"))?;
    let max_files =
        optional_u64(arguments, "max_files")?.unwrap_or(MAX_CONTENT_FILES as u64) as usize;
    if !(1..=MAX_CONTENT_FILES).contains(&max_files) {
        return Err(search_error(
            "SEARCH_INVALID_LIMIT",
            CoreErrorKind::InvalidInput,
            format!("max_files must be between 1 and {MAX_CONTENT_FILES}"),
            false,
            "Use max_files between 1 and 50.",
            json!({ "max_files": max_files }),
        ));
    }
    let wait_ms = optional_u64(arguments, "wait_ms")?
        .unwrap_or(MAX_WAIT_MS)
        .min(MAX_WAIT_MS);
    let request_id = optional_request_id(arguments)?;
    let (roots, coverage) = resolve_roots(&scope.roots, true)?;
    let fingerprint = canonical_fingerprint("search_content", arguments)?;
    Ok(ContentPlan {
        roots,
        coverage,
        query,
        regex,
        case_sensitive,
        filters,
        max_files,
        wait_ms,
        request_id,
        fingerprint,
    })
}

fn parse_query_mode(value: &str) -> Result<bool, CoreError> {
    match value {
        "literal" => Ok(false),
        "regex" => Ok(true),
        other => Err(search_error(
            "SEARCH_INVALID_QUERY",
            CoreErrorKind::InvalidInput,
            format!("query_mode must be literal or regex; got {other}"),
            false,
            "Use literal or regex.",
            json!({ "query_mode": other }),
        )),
    }
}

fn validate_query(query: &str, regex: bool, case_sensitive: bool) -> Result<(), CoreError> {
    if !regex {
        return Ok(());
    }
    RegexBuilder::new(query)
        .case_insensitive(!case_sensitive)
        .build()
        .map(|_| ())
        .map_err(|error| {
            search_error(
                "SEARCH_INVALID_REGEX",
                CoreErrorKind::InvalidInput,
                format!("invalid regular expression: {error}"),
                false,
                "Fix the regular expression or use query_mode=literal.",
                json!({ "query": query }),
            )
        })
}

fn parse_filters(value: Option<&Value>) -> Result<ParsedFilters, CoreError> {
    let request = match value {
        None | Some(Value::Null) => SearchFiltersRequest::default(),
        Some(Value::Object(_)) => {
            serde_json::from_value::<SearchFiltersRequest>(value.cloned().unwrap_or(Value::Null))
                .map_err(|error| {
                    search_error(
                        "SEARCH_INVALID_FILTER",
                        CoreErrorKind::InvalidInput,
                        format!("invalid filters: {error}"),
                        false,
                        "Use a documented kind and modified_within_seconds.",
                        Value::Null,
                    )
                })?
        }
        Some(_) => {
            return Err(search_error(
                "SEARCH_INVALID_FILTER",
                CoreErrorKind::InvalidInput,
                "filters must be an object",
                false,
                "Use a documented kind and modified_within_seconds.",
                Value::Null,
            ));
        }
    };
    let kind = match request.kind.as_deref().unwrap_or("all") {
        "all" => SearchKindFilter::All,
        "folders" => SearchKindFilter::Folders,
        "documents" => SearchKindFilter::Documents,
        "source_code" => SearchKindFilter::SourceCode,
        "markdown" => SearchKindFilter::Markdown,
        "images" => SearchKindFilter::Images,
        "media" => SearchKindFilter::Media,
        other => {
            return Err(search_error(
                "SEARCH_INVALID_FILTER",
                CoreErrorKind::InvalidInput,
                format!("unknown filter kind: {other}"),
                false,
                "Use all, folders, documents, source_code, markdown, images, or media.",
                json!({ "kind": other }),
            ));
        }
    };
    if request.modified_within_seconds == Some(0) {
        return Err(search_error(
            "SEARCH_INVALID_FILTER",
            CoreErrorKind::InvalidInput,
            "modified_within_seconds must be a positive integer or null",
            false,
            "Use a positive integer or null.",
            Value::Null,
        ));
    }
    let modified_after_unix_ms = request
        .modified_within_seconds
        .map(|seconds| unix_ms().saturating_sub(seconds.saturating_mul(1_000)) as i64);
    Ok(ParsedFilters {
        kind,
        modified_after_unix_ms,
    })
}

fn parse_indices_optional(
    value: Option<&Value>,
    defaults: &[IndexKind],
) -> Result<Vec<IndexKind>, CoreError> {
    let Some(value) = value else {
        return Ok(defaults.to_vec());
    };
    let values = value
        .as_array()
        .ok_or_else(|| invalid_arguments("indices must be an array"))?;
    let mut indices = Vec::new();
    let mut seen = HashSet::new();
    for value in values {
        let text = value
            .as_str()
            .ok_or_else(|| invalid_arguments("indices entries must be strings"))?;
        let kind = IndexKind::parse(text)?;
        if seen.insert(kind) {
            indices.push(kind);
        }
    }
    Ok(indices)
}

fn resolve_roots(
    raw: &[String],
    allow_partial: bool,
) -> Result<(Vec<PathBuf>, Vec<RootCoverage>), CoreError> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for raw_root in raw {
        if raw_root.trim().is_empty() {
            continue;
        }
        let path = PathBuf::from(raw_root);
        if !path.is_absolute() {
            return Err(invalid_arguments(format!(
                "search root must be absolute: {}",
                path.display()
            )));
        }
        let normalized = normalize_root(&path);
        if seen.insert(path_key(&normalized)) {
            candidates.push(normalized);
        }
    }
    if candidates.is_empty() {
        return Err(search_error(
            "SEARCH_SCOPE_EMPTY",
            CoreErrorKind::InvalidInput,
            "no non-empty search roots were provided",
            false,
            "Select at least one valid root directory.",
            Value::Null,
        ));
    }

    let mut valid = Vec::new();
    let mut coverage = Vec::new();
    let mut first_error = None;
    for root in candidates {
        match fs::symlink_metadata(&root) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                coverage.push(RootCoverage {
                    root: root.clone(),
                    state: "unavailable".to_string(),
                    providers: Vec::new(),
                    reason: Some("symlink_root".to_string()),
                });
                first_error.get_or_insert_with(|| {
                    search_error(
                        "SEARCH_ROOT_ACCESS_DENIED",
                        CoreErrorKind::Forbidden,
                        format!("search root is a symbolic link: {}", root.display()),
                        false,
                        "Select the real directory instead.",
                        json!({ "root": root }),
                    )
                });
            }
            Ok(metadata) if !metadata.is_dir() => {
                coverage.push(RootCoverage {
                    root: root.clone(),
                    state: "unavailable".to_string(),
                    providers: Vec::new(),
                    reason: Some("not_directory".to_string()),
                });
                first_error.get_or_insert_with(|| {
                    search_error(
                        "SEARCH_ROOT_NOT_DIRECTORY",
                        CoreErrorKind::InvalidInput,
                        format!("search root is not a directory: {}", root.display()),
                        false,
                        "Use a directory root.",
                        json!({ "root": root }),
                    )
                });
            }
            Ok(_) => match fs::read_dir(&root) {
                Ok(_) => valid.push(root),
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    coverage.push(RootCoverage {
                        root: root.clone(),
                        state: "unavailable".to_string(),
                        providers: Vec::new(),
                        reason: Some("access_denied".to_string()),
                    });
                    first_error.get_or_insert_with(|| {
                        search_error(
                            "SEARCH_ROOT_ACCESS_DENIED",
                            CoreErrorKind::Forbidden,
                            format!("cannot read search root {}: {error}", root.display()),
                            false,
                            "Grant access or select another root.",
                            json!({ "root": root }),
                        )
                    });
                }
                Err(error) => {
                    coverage.push(RootCoverage {
                        root: root.clone(),
                        state: "unavailable".to_string(),
                        providers: Vec::new(),
                        reason: Some("access_denied".to_string()),
                    });
                    first_error.get_or_insert_with(|| {
                        search_error(
                            "SEARCH_ROOT_ACCESS_DENIED",
                            CoreErrorKind::Forbidden,
                            format!("cannot read search root {}: {error}", root.display()),
                            false,
                            "Grant access or select another root.",
                            json!({ "root": root }),
                        )
                    });
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                coverage.push(RootCoverage {
                    root: root.clone(),
                    state: "unavailable".to_string(),
                    providers: Vec::new(),
                    reason: Some("not_found".to_string()),
                });
                first_error.get_or_insert_with(|| {
                    search_error(
                        "SEARCH_ROOT_NOT_FOUND",
                        CoreErrorKind::NotFound,
                        format!("search root not found: {}", root.display()),
                        false,
                        "Restore the path or select another root.",
                        json!({ "root": root }),
                    )
                });
            }
            Err(error) => {
                coverage.push(RootCoverage {
                    root: root.clone(),
                    state: "unavailable".to_string(),
                    providers: Vec::new(),
                    reason: Some("access_denied".to_string()),
                });
                first_error.get_or_insert_with(|| {
                    search_error(
                        "SEARCH_ROOT_ACCESS_DENIED",
                        CoreErrorKind::Forbidden,
                        format!("cannot access search root {}: {error}", root.display()),
                        false,
                        "Grant access or select another root.",
                        json!({ "root": root }),
                    )
                });
            }
        }
    }

    if valid.is_empty() {
        return Err(first_error.unwrap_or_else(|| {
            search_error(
                "SEARCH_SCOPE_EMPTY",
                CoreErrorKind::InvalidInput,
                "no valid search roots were provided",
                false,
                "Select at least one valid root directory.",
                Value::Null,
            )
        }));
    }
    if !allow_partial && coverage.iter().any(|root| root.state != "complete") {
        return Err(first_error.unwrap_or_else(|| {
            search_error(
                "SEARCH_SCOPE_EMPTY",
                CoreErrorKind::InvalidInput,
                "all search roots must be valid for an index rebuild",
                false,
                "Select only valid root directories.",
                Value::Null,
            )
        }));
    }

    let mut effective = Vec::new();
    for root in valid {
        if effective
            .iter()
            .any(|parent: &PathBuf| root != *parent && root.starts_with(parent))
        {
            continue;
        }
        effective.retain(|parent: &PathBuf| !(parent != &root && parent.starts_with(&root)));
        effective.push(root);
    }
    for root in &effective {
        coverage.retain(|entry| entry.root != *root);
        coverage.push(RootCoverage {
            root: root.clone(),
            state: "complete".to_string(),
            providers: vec!["live_walk".to_string()],
            reason: None,
        });
    }
    Ok((effective, coverage))
}

fn normalize_root(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn path_key(path: &Path) -> String {
    let value = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        value.replace('/', "\\").to_lowercase()
    } else {
        value
    }
}

fn canonical_fingerprint(tool: &str, arguments: &Map<String, Value>) -> Result<String, CoreError> {
    let canonical = canonical_json(&Value::Object(arguments.clone()));
    serde_json::to_string(&json!({ "tool": tool, "arguments": canonical }))
        .map_err(|error| CoreError::new("serialization", error.to_string()))
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys = object.keys().cloned().collect::<Vec<_>>();
            keys.sort();
            let mut result = Map::new();
            for key in keys {
                if let Some(value) = object.get(&key) {
                    result.insert(key, canonical_json(value));
                }
            }
            Value::Object(result)
        }
        Value::Array(values) => Value::Array(values.iter().map(canonical_json).collect()),
        _ => value.clone(),
    }
}

fn run_rebuild(
    registry: SearchOperationRegistry,
    request: Arc<SearchRequest>,
    plan: RebuildPlan,
    deadline_unix_ms: Option<u64>,
) {
    request.emit_progress("index_queued", "queued", 0, None, "files");
    request.mark_running();
    let mut built = Vec::new();
    for root in &plan.roots {
        if let Err(error) = check_search_control(&request, deadline_unix_ms) {
            finish_search_error(&request, error.clone());
            registry.mark_indexes_partial(&plan, Some(&error));
            registry.remove_active_rebuild(&plan);
            return;
        }
        match scan_index_root(&request, root, &plan.indices, deadline_unix_ms) {
            Ok(scan) => {
                request.emit_progress(
                    "index_progress",
                    "committing",
                    scan.processed,
                    Some(scan.processed),
                    "files",
                );
                for kind in &plan.indices {
                    let catalog = if *kind == IndexKind::Name {
                        scan.name_entries.clone()
                    } else {
                        scan.content_entries.clone()
                    };
                    built.push(BuiltIndex {
                        root: root.clone(),
                        kind: *kind,
                        catalog,
                    });
                }
            }
            Err(error) => {
                finish_search_error(&request, error.clone());
                registry.mark_indexes_partial(&plan, Some(&error));
                registry.remove_active_rebuild(&plan);
                return;
            }
        }
    }
    match registry.commit_rebuild(&plan, built) {
        Ok(summaries) => {
            let processed = summaries
                .iter()
                .filter_map(|summary| summary.get("documents").and_then(Value::as_u64))
                .max()
                .unwrap_or(0);
            request.finish_completed(
                json!({ "indices": summaries }),
                SearchProgress::ready("files", processed),
            );
        }
        Err(error) => {
            request.finish_failed(error.clone());
            registry.mark_indexes_partial(&plan, Some(&error));
            registry.remove_active_rebuild(&plan);
        }
    }
}

struct IndexScan {
    processed: u64,
    name_entries: Vec<IndexedEntry>,
    content_entries: Vec<IndexedEntry>,
}

fn scan_index_root(
    request: &SearchRequest,
    root: &Path,
    indices: &[IndexKind],
    deadline_unix_ms: Option<u64>,
) -> Result<IndexScan, CoreError> {
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(false)
        .hidden(true)
        .follow_links(false)
        .threads(1);
    builder.filter_entry(|entry| {
        entry.depth() == 0
            || !entry
                .file_type()
                .is_some_and(|file_type| file_type.is_dir())
            || !is_generated_search_directory(entry.path())
    });

    let want_names = indices.contains(&IndexKind::Name);
    let want_content = indices.contains(&IndexKind::Content);
    let mut name_entries = Vec::new();
    let mut content_entries = Vec::new();
    let mut processed = 0u64;

    for result in builder.build() {
        check_search_control(request, deadline_unix_ms)?;
        let Ok(entry) = result else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_hidden_path_name(&name) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if is_hidden(&metadata, &name) || metadata.file_type().is_symlink() {
            continue;
        }
        if has_generated_parent(entry.path(), root) {
            continue;
        }
        processed = processed.saturating_add(1);
        if processed % PROGRESS_INTERVAL == 0 {
            request.emit_progress(
                "index_progress",
                if want_content && metadata.is_file() {
                    "extracting"
                } else {
                    "scanning"
                },
                processed,
                None,
                "files",
            );
        }
        if processed as usize > MAX_INDEX_FILES {
            return Err(search_error(
                "SEARCH_PROVIDER_OUTPUT_LIMIT",
                CoreErrorKind::External,
                format!("index scan exceeded {MAX_INDEX_FILES} entries"),
                false,
                "Narrow the root scope or filter project directories.",
                json!({ "root": root }),
            ));
        }
        let file_entry = file_entry_from_metadata(entry.path().to_path_buf(), name, &metadata);
        if want_names {
            name_entries.push(IndexedEntry {
                root: root.to_path_buf(),
                entry: file_entry.clone(),
            });
        }
        if want_content
            && metadata.is_file()
            && metadata.len() <= MAX_CONTENT_FILE_BYTES
            && read_searchable_text(entry.path()).is_some()
        {
            content_entries.push(IndexedEntry {
                root: root.to_path_buf(),
                entry: file_entry,
            });
        }
    }
    Ok(IndexScan {
        processed,
        name_entries,
        content_entries,
    })
}

fn run_name_search(
    registry: SearchOperationRegistry,
    request: Arc<SearchRequest>,
    plan: NamePlan,
    deadline_unix_ms: Option<u64>,
) {
    request.mark_running();
    let matcher = match build_matcher(&plan.query, plan.regex, plan.case_sensitive) {
        Ok(matcher) => matcher,
        Err(error) => {
            request.finish_failed(error);
            return;
        }
    };
    let indexed = registry
        .complete_catalog(&plan.roots, IndexKind::Name)
        .ok()
        .flatten();
    let started = Instant::now();
    let mut provider_roots = plan.coverage.clone();
    let mut partial = provider_roots.iter().any(|root| root.state != "complete");
    let mut candidates = Vec::new();
    let mut processed = 0u64;
    let mut provider_limit_hit = false;

    if let Some(entries) = indexed {
        mark_provider(&mut provider_roots, &plan.roots, "name_index", "complete");
        for indexed in entries {
            if let Err(error) = check_search_control(&request, deadline_unix_ms) {
                finish_search_error(&request, error);
                return;
            }
            processed = processed.saturating_add(1);
            if processed % PROGRESS_INTERVAL == 0 {
                request.emit_progress("search_progress", "scanning", processed, None, "files");
            }
            if filter_matches(
                plan.filters.kind,
                plan.filters.modified_after_unix_ms,
                &indexed.entry,
            ) && let Some(match_info) =
                classify_name_match(&indexed.entry, &plan.query, &matcher, plan.case_sensitive)
            {
                candidates.push(NameCandidate {
                    root: indexed.root,
                    entry: indexed.entry,
                    match_info,
                });
            }
        }
    } else {
        mark_provider(&mut provider_roots, &plan.roots, "live_walk", "complete");
        for root in &plan.roots {
            let mut builder = WalkBuilder::new(root);
            builder
                .standard_filters(false)
                .hidden(true)
                .follow_links(false)
                .threads(1);
            builder.filter_entry(|entry| {
                entry.depth() == 0
                    || !entry
                        .file_type()
                        .is_some_and(|file_type| file_type.is_dir())
                    || !is_generated_search_directory(entry.path())
            });
            for result in builder.build() {
                if let Err(error) = check_search_control(&request, deadline_unix_ms) {
                    finish_search_error(&request, error);
                    return;
                }
                let Ok(entry) = result else {
                    continue;
                };
                if entry.depth() == 0 {
                    continue;
                }
                processed = processed.saturating_add(1);
                if processed % PROGRESS_INTERVAL == 0 {
                    request.emit_progress("search_progress", "scanning", processed, None, "files");
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_hidden_path_name(&name) {
                    continue;
                }
                let metadata = match entry.metadata() {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if is_hidden(&metadata, &name) || metadata.file_type().is_symlink() {
                    continue;
                }
                if has_generated_parent(entry.path(), root) {
                    continue;
                }
                let file_entry =
                    file_entry_from_metadata(entry.path().to_path_buf(), name, &metadata);
                if !filter_matches(
                    plan.filters.kind,
                    plan.filters.modified_after_unix_ms,
                    &file_entry,
                ) {
                    continue;
                }
                if let Some(match_info) =
                    classify_name_match(&file_entry, &plan.query, &matcher, plan.case_sensitive)
                {
                    candidates.push(NameCandidate {
                        root: root.clone(),
                        entry: file_entry,
                        match_info,
                    });
                    if candidates.len() >= MAX_CANDIDATES {
                        provider_limit_hit = true;
                        break;
                    }
                }
            }
            if provider_limit_hit {
                break;
            }
        }
    }

    deduplicate_name_candidates(&mut candidates);
    candidates.sort_by(compare_name_candidates);
    let matched = candidates.len();
    let truncated_by_limit = matched > plan.limit;
    if truncated_by_limit {
        candidates.truncate(plan.limit);
    }
    let mut truncation_reasons = Vec::new();
    if truncated_by_limit {
        truncation_reasons.push("result_limit");
    }
    if provider_limit_hit {
        truncation_reasons.push("provider_output_limit");
        partial = true;
    }
    if partial {
        mark_incomplete_provider_roots(&mut provider_roots, &plan.roots);
    }
    let entries = candidates
        .iter()
        .map(|candidate| {
            json!({
                "path": candidate.entry.path,
                "root": candidate.root,
                "relative_path": relative_path(&candidate.entry.path, &candidate.root),
                "name": candidate.entry.name,
                "kind": if candidate.entry.kind == EntryKind::Directory { "folder" } else { "file" },
                "extension": candidate.entry.extension,
                "size_bytes": candidate.entry.size,
                "modified_at_unix_ms": candidate.entry.modified.and_then(system_time_ms),
                "match": {
                    "kind": candidate.match_info.kind,
                    "rank": candidate.match_info.rank,
                }
            })
        })
        .collect::<Vec<_>>();
    let complete = coverage_complete(&provider_roots, &plan.roots);
    let result = json!({
        "query": plan.query,
        "query_mode": if plan.regex { "regex" } else { "literal" },
        "effective_scope": { "roots": plan.roots },
        "effective_filters": {
            "kind": plan.filters.kind_name(),
            "modified_after_unix_ms": plan.filters.modified_after_unix_ms,
        },
        "entries": entries,
        "returned": entries.len(),
        "limit": plan.limit,
        "truncated": !truncation_reasons.is_empty(),
        "truncation_reasons": truncation_reasons,
        "partial": !complete,
        "coverage": {
            "complete": complete,
            "roots": coverage_value(&provider_roots),
        },
        "duration_ms": started.elapsed().as_millis() as u64,
    });
    request.finish_completed(result, SearchProgress::ready("files", processed));
}

fn run_content_search(
    registry: SearchOperationRegistry,
    request: Arc<SearchRequest>,
    plan: ContentPlan,
    deadline_unix_ms: Option<u64>,
) {
    request.mark_running();
    let matcher = match build_matcher(&plan.query, plan.regex, plan.case_sensitive) {
        Ok(matcher) => matcher,
        Err(error) => {
            request.finish_failed(error);
            return;
        }
    };
    let started = Instant::now();
    let mut provider_roots = plan.coverage.clone();
    let mut partial = provider_roots.iter().any(|root| root.state != "complete");
    if plan.filters.kind == SearchKindFilter::Folders {
        let result = content_result_value(
            &plan,
            Vec::new(),
            0,
            Vec::new(),
            partial,
            &provider_roots,
            started,
        );
        request.finish_completed(result, SearchProgress::ready("documents", 0));
        return;
    }

    let indexed = registry
        .complete_catalog(&plan.roots, IndexKind::Content)
        .ok()
        .flatten();
    let entries = if let Some(entries) = indexed {
        mark_provider(
            &mut provider_roots,
            &plan.roots,
            "content_index",
            "complete",
        );
        entries
    } else {
        mark_provider(&mut provider_roots, &plan.roots, "live_preview", "complete");
        let mut entries = Vec::new();
        'roots: for root in &plan.roots {
            let mut builder = WalkBuilder::new(root);
            builder
                .standard_filters(false)
                .hidden(true)
                .follow_links(false)
                .threads(1);
            builder.filter_entry(|entry| {
                entry.depth() == 0
                    || !entry
                        .file_type()
                        .is_some_and(|file_type| file_type.is_dir())
                    || !is_generated_search_directory(entry.path())
            });
            for result in builder.build() {
                if let Err(error) = check_search_control(&request, deadline_unix_ms) {
                    finish_search_error(&request, error);
                    return;
                }
                let Ok(entry) = result else {
                    continue;
                };
                if entry.depth() == 0 || !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_hidden_path_name(&name) {
                    continue;
                }
                let metadata = match entry.metadata() {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if is_hidden(&metadata, &name)
                    || metadata.file_type().is_symlink()
                    || metadata.len() > MAX_CONTENT_FILE_BYTES
                    || has_generated_parent(entry.path(), root)
                    || is_cloud_placeholder(entry.path(), &metadata)
                {
                    continue;
                }
                let file_entry =
                    file_entry_from_metadata(entry.path().to_path_buf(), name, &metadata);
                if !filter_matches(
                    plan.filters.kind,
                    plan.filters.modified_after_unix_ms,
                    &file_entry,
                ) {
                    continue;
                }
                entries.push(IndexedEntry {
                    root: root.clone(),
                    entry: file_entry,
                });
                if entries.len() >= MAX_CANDIDATES {
                    partial = true;
                    break 'roots;
                }
            }
        }
        entries
    };

    let mut files = Vec::new();
    let mut processed = 0u64;
    for indexed in entries {
        if let Err(error) = check_search_control(&request, deadline_unix_ms) {
            finish_search_error(&request, error);
            return;
        }
        processed = processed.saturating_add(1);
        if processed % PROGRESS_INTERVAL == 0 {
            request.emit_progress(
                "search_progress",
                "extracting",
                processed,
                None,
                "documents",
            );
        }
        let Ok(metadata) = fs::metadata(&indexed.entry.path) else {
            continue;
        };
        if !metadata.is_file()
            || metadata.len() > MAX_CONTENT_FILE_BYTES
            || is_cloud_placeholder(&indexed.entry.path, &metadata)
        {
            continue;
        }
        let current_entry = file_entry_from_metadata(
            indexed.entry.path.clone(),
            indexed.entry.name.clone(),
            &metadata,
        );
        if !filter_matches(
            plan.filters.kind,
            plan.filters.modified_after_unix_ms,
            &current_entry,
        ) {
            continue;
        }
        let Some(text) = read_searchable_text(&current_entry.path) else {
            continue;
        };
        let text_match = match_text(&text, &matcher);
        if text_match.match_count == 0 {
            continue;
        }
        files.push(ContentCandidate {
            root: indexed.root,
            entry: current_entry,
            match_count: text_match.match_count,
            match_count_exact: text_match.match_count_exact,
            snippets: text_match.snippets,
            snippet_length_limited: text_match.snippet_length_limited,
        });
    }
    files.sort_by(compare_content_candidates);
    deduplicate_content_candidates(&mut files);
    let matched_files = files.len();
    let truncated_by_limit = matched_files > plan.max_files;
    if truncated_by_limit {
        files.truncate(plan.max_files);
    }
    let mut truncation_reasons = Vec::new();
    if truncated_by_limit {
        truncation_reasons.push("result_limit");
    }
    if files
        .iter()
        .any(|file| file.match_count > file.snippets.len() as u64)
    {
        truncation_reasons.push("snippet_limit");
    }
    if files.iter().any(|file| file.snippet_length_limited) {
        truncation_reasons.push("snippet_length");
    }
    if files.iter().any(|file| !file.match_count_exact) {
        truncation_reasons.push("match_count_limit");
    }
    if partial {
        mark_incomplete_provider_roots(&mut provider_roots, &plan.roots);
    }
    let total_matches = files.iter().map(|file| file.match_count).sum();
    let result = content_result_value(
        &plan,
        files,
        total_matches,
        truncation_reasons,
        partial,
        &provider_roots,
        started,
    );
    request.finish_completed(result, SearchProgress::ready("documents", processed));
}

fn finish_search_error(request: &SearchRequest, error: CoreError) {
    if error.kind == CoreErrorKind::Cancelled {
        request.finish_cancelled();
    } else {
        request.finish_failed(error);
    }
}

fn content_result_value(
    plan: &ContentPlan,
    files: Vec<ContentCandidate>,
    total_matches: u64,
    truncation_reasons: Vec<&str>,
    partial: bool,
    coverage: &[RootCoverage],
    started: Instant,
) -> Value {
    let file_values = files
        .iter()
        .map(|file| {
            json!({
                "path": file.entry.path,
                "root": file.root,
                "relative_path": relative_path(&file.entry.path, &file.root),
                "name": file.entry.name,
                "size_bytes": file.entry.size,
                "modified_at_unix_ms": file.entry.modified.and_then(system_time_ms),
                "match_count": file.match_count,
                "match_count_exact": file.match_count_exact,
                "snippets": file.snippets.iter().map(|snippet| json!({
                    "line_number": snippet.line_number,
                    "column_start": snippet.column_start,
                    "column_end": snippet.column_end,
                    "text": snippet.text,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    let complete = coverage_complete(coverage, &plan.roots);
    json!({
        "query": plan.query,
        "query_mode": if plan.regex { "regex" } else { "literal" },
        "effective_scope": { "roots": plan.roots },
        "effective_filters": {
            "kind": plan.filters.kind_name(),
            "modified_after_unix_ms": plan.filters.modified_after_unix_ms,
        },
        "files": file_values,
        "returned_files": file_values.len(),
        "total_matches": total_matches,
        "limits": {
            "max_files": plan.max_files,
            "snippets_per_file": MAX_SNIPPETS_PER_FILE,
            "snippet_chars": MAX_SNIPPET_CHARS,
            "matches_counted_per_file": MAX_MATCHES_PER_FILE,
            "max_file_bytes": MAX_CONTENT_FILE_BYTES,
        },
        "truncated": !truncation_reasons.is_empty(),
        "truncation_reasons": truncation_reasons,
        "partial": partial || !complete,
        "coverage": {
            "complete": complete,
            "roots": coverage_value(coverage),
        },
        "duration_ms": started.elapsed().as_millis() as u64,
    })
}

fn build_matcher(query: &str, regex: bool, case_sensitive: bool) -> Result<Regex, CoreError> {
    let pattern = if regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .build()
        .map_err(|error| {
            search_error(
                "SEARCH_INVALID_REGEX",
                CoreErrorKind::InvalidInput,
                format!("invalid regular expression: {error}"),
                false,
                "Fix the regular expression or use query_mode=literal.",
                json!({ "query": query }),
            )
        })
}

fn classify_name_match(
    entry: &FileEntry,
    query: &str,
    matcher: &Regex,
    case_sensitive: bool,
) -> Option<NameMatchInfo> {
    let name = if case_sensitive {
        entry.name.clone()
    } else {
        entry.name.to_lowercase()
    };
    let query_cmp = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    let stem = Path::new(&name)
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.clone());
    let found = matcher.find(&entry.name)?;
    let (kind, rank) = if name == query_cmp {
        ("name_exact", 4)
    } else if stem == query_cmp {
        ("stem_exact", 4)
    } else if found.start() == 0 {
        ("prefix", 3)
    } else if name
        .split(|character: char| !character.is_alphanumeric())
        .any(|token| token == query_cmp)
    {
        ("token_exact", 2)
    } else {
        ("substring", 1)
    };
    Some(NameMatchInfo { kind, rank })
}

fn filter_matches(
    kind: SearchKindFilter,
    modified_after_unix_ms: Option<i64>,
    entry: &FileEntry,
) -> bool {
    let kind_matches = match kind {
        SearchKindFilter::All => true,
        SearchKindFilter::Folders => entry.kind == EntryKind::Directory,
        _ if entry.kind == EntryKind::Directory => false,
        _ => kind_extensions(kind).is_some_and(|extensions| {
            extensions
                .iter()
                .any(|extension| extension.eq_ignore_ascii_case(&entry.extension))
        }),
    };
    if !kind_matches {
        return false;
    }
    let Some(threshold) = modified_after_unix_ms else {
        return true;
    };
    entry
        .modified
        .and_then(system_time_ms)
        .is_some_and(|modified| modified as i64 >= threshold)
}

fn kind_extensions(kind: SearchKindFilter) -> Option<&'static [&'static str]> {
    match kind {
        SearchKindFilter::Documents => Some(DOCUMENT_EXTENSIONS),
        SearchKindFilter::SourceCode => Some(SOURCE_EXTENSIONS),
        SearchKindFilter::Markdown => Some(MARKDOWN_EXTENSIONS),
        SearchKindFilter::Images => Some(IMAGE_EXTENSIONS),
        SearchKindFilter::Media => Some(MEDIA_EXTENSIONS),
        SearchKindFilter::All | SearchKindFilter::Folders => None,
    }
}

fn compare_name_candidates(left: &NameCandidate, right: &NameCandidate) -> std::cmp::Ordering {
    right
        .match_info
        .rank
        .cmp(&left.match_info.rank)
        .then_with(|| {
            (left.entry.kind == EntryKind::Directory)
                .cmp(&(right.entry.kind == EntryKind::Directory))
                .reverse()
        })
        .then_with(|| {
            search_path_quality_rank(&right.entry.path)
                .cmp(&search_path_quality_rank(&left.entry.path))
        })
        .then_with(|| {
            left.entry
                .path
                .components()
                .count()
                .cmp(&right.entry.path.components().count())
        })
        .then_with(|| right.entry.modified.cmp(&left.entry.modified))
        .then_with(|| {
            left.entry
                .name
                .to_lowercase()
                .cmp(&right.entry.name.to_lowercase())
        })
        .then_with(|| left.entry.path.cmp(&right.entry.path))
}

fn deduplicate_name_candidates(candidates: &mut Vec<NameCandidate>) {
    let mut seen = HashSet::new();
    candidates.retain(|candidate| seen.insert(path_key(&candidate.entry.path)));
}

fn compare_content_candidates(
    left: &ContentCandidate,
    right: &ContentCandidate,
) -> std::cmp::Ordering {
    right
        .match_count
        .cmp(&left.match_count)
        .then_with(|| {
            search_path_quality_rank(&right.entry.path)
                .cmp(&search_path_quality_rank(&left.entry.path))
        })
        .then_with(|| right.entry.modified.cmp(&left.entry.modified))
        .then_with(|| {
            relative_path(&left.entry.path, &left.root)
                .cmp(&relative_path(&right.entry.path, &right.root))
        })
}

fn deduplicate_content_candidates(files: &mut Vec<ContentCandidate>) {
    let mut seen = HashSet::new();
    files.retain(|candidate| seen.insert(path_key(&candidate.entry.path)));
}

struct TextMatch {
    match_count: u64,
    match_count_exact: bool,
    snippets: Vec<ContentSnippet>,
    snippet_length_limited: bool,
}

fn match_text(text: &str, matcher: &Regex) -> TextMatch {
    let mut count = 0u64;
    let mut exact = true;
    let mut snippets = Vec::new();
    let mut snippet_length_limited = false;
    for (line_index, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        let Some(found) = matcher.find(line) else {
            continue;
        };
        count = count.saturating_add(1);
        if snippets.len() < MAX_SNIPPETS_PER_FILE {
            let (snippet, trimmed) = clip_line(line, found.start(), found.end());
            snippet_length_limited |= trimmed;
            snippets.push(ContentSnippet {
                line_number: line_index as u64 + 1,
                column_start: Some(unicode_char_count(&line[..found.start()]) as u64 + 1),
                column_end: Some(unicode_char_count(&line[..found.end()]) as u64),
                text: snippet,
            });
        }
        if count >= MAX_MATCHES_PER_FILE {
            exact = false;
            break;
        }
    }
    TextMatch {
        match_count: count,
        match_count_exact: exact,
        snippets,
        snippet_length_limited,
    }
}

fn clip_line(line: &str, match_start: usize, _match_end: usize) -> (String, bool) {
    let total_chars = unicode_char_count(line);
    if total_chars <= MAX_SNIPPET_CHARS {
        return (line.to_string(), false);
    }
    let start_chars = unicode_char_count(&line[..match_start]);
    let context = MAX_SNIPPET_CHARS / 5;
    let clip_start = start_chars.saturating_sub(context);
    let clip_end = (clip_start + MAX_SNIPPET_CHARS).min(total_chars);
    let prefix = clip_start > 0;
    let suffix = clip_end < total_chars;
    let mut text = line
        .chars()
        .skip(clip_start)
        .take(clip_end.saturating_sub(clip_start))
        .collect::<String>();
    if prefix {
        text.insert(0, '…');
    }
    if suffix {
        text.push('…');
    }
    if unicode_char_count(&text) > MAX_SNIPPET_CHARS {
        text = text.chars().take(MAX_SNIPPET_CHARS).collect();
    }
    (text, true)
}

fn unicode_char_count(value: &str) -> usize {
    value.chars().count()
}

fn read_searchable_text(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() as u64 > MAX_CONTENT_FILE_BYTES || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn is_hidden_path_name(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("desktop.ini")
        || name.eq_ignore_ascii_case("thumbs.db")
}

#[cfg(target_os = "windows")]
fn is_cloud_placeholder(_path: &Path, metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    let attributes = metadata.file_attributes();
    attributes & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN) != 0
}

#[cfg(not(target_os = "windows"))]
fn is_cloud_placeholder(path: &Path, _metadata: &fs::Metadata) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("icloud"))
}

fn check_search_control(
    request: &SearchRequest,
    deadline_unix_ms: Option<u64>,
) -> Result<(), CoreError> {
    if request.cancelled() {
        return Err(search_error(
            "SEARCH_CANCELLED",
            CoreErrorKind::Cancelled,
            "search request was cancelled",
            false,
            "Start a new search request.",
            json!({ "request_id": request.request_id() }),
        ));
    }
    if deadline_unix_ms.is_some_and(|deadline| unix_ms() >= deadline) {
        return Err(search_error(
            "SEARCH_DEADLINE_EXCEEDED",
            CoreErrorKind::Timeout,
            "search execution deadline has expired",
            true,
            "Increase the deadline or narrow the search scope.",
            json!({ "request_id": request.request_id() }),
        ));
    }
    Ok(())
}

fn mark_provider(
    roots: &mut [RootCoverage],
    effective_roots: &[PathBuf],
    provider: &str,
    state: &str,
) {
    for root in roots {
        if effective_roots.contains(&root.root) {
            root.state = state.to_string();
            root.providers = vec![provider.to_string()];
        }
    }
}

fn mark_incomplete_provider_roots(roots: &mut [RootCoverage], effective_roots: &[PathBuf]) {
    for root in roots {
        if effective_roots.contains(&root.root) && root.state == "complete" {
            root.state = "partial".to_string();
        }
    }
}

fn coverage_complete(coverage: &[RootCoverage], effective_roots: &[PathBuf]) -> bool {
    effective_roots.iter().all(|root| {
        coverage
            .iter()
            .any(|entry| entry.root == *root && entry.state == "complete")
    })
}

fn coverage_value(coverage: &[RootCoverage]) -> Vec<Value> {
    coverage
        .iter()
        .map(|root| {
            let mut value = json!({
                "root": root.root,
                "state": root.state,
                "providers": root.providers,
            });
            if let Some(reason) = &root.reason
                && let Some(object) = value.as_object_mut()
            {
                object.insert("reason".to_string(), json!(reason));
            }
            value
        })
        .collect()
}

fn aggregate_index_status(
    state: &RegistryState,
    kind: &IndexKind,
    roots: Option<&[String]>,
    observed_at: u64,
) -> AggregatedIndexStatus {
    let normalized_roots = roots.map(|roots| {
        roots
            .iter()
            .map(|root| normalize_root(Path::new(root)))
            .collect::<Vec<_>>()
    });
    let mut snapshots = state
        .indexes
        .iter()
        .filter(|((_, index_kind), _)| index_kind == kind)
        .filter(|(_, snapshot)| {
            normalized_roots.as_ref().is_none_or(|roots| {
                roots.iter().any(|root| {
                    snapshot.root == *root
                        || snapshot.root.starts_with(root)
                        || root.starts_with(&snapshot.root)
                })
            })
        })
        .map(|(_, snapshot)| snapshot.clone())
        .collect::<Vec<_>>();
    snapshots.sort_by(|left, right| left.root.cmp(&right.root));
    let missing_requested_root = normalized_roots.as_ref().is_some_and(|roots| {
        roots.iter().any(|root| {
            !snapshots.iter().any(|snapshot| {
                snapshot.root == *root
                    || snapshot.root.starts_with(root)
                    || root.starts_with(&snapshot.root)
            })
        })
    });
    if snapshots.is_empty() {
        return AggregatedIndexStatus {
            state: "unavailable".to_string(),
            value: json!({
                "state": "unavailable",
                "coverage": "unavailable",
                "providers": [],
                "roots": roots.unwrap_or(&[]),
                "documents": 0,
                "generation": null,
                "progress": SearchProgress::queued(if *kind == IndexKind::Name { "files" } else { "documents" }),
                "observed_at_unix_ms": observed_at,
            }),
        };
    }
    let state_name = if missing_requested_root {
        "partial"
    } else if snapshots.iter().all(|snapshot| snapshot.state == "ready") {
        "ready"
    } else if snapshots
        .iter()
        .any(|snapshot| snapshot.state == "indexing")
    {
        "indexing"
    } else if snapshots.iter().any(|snapshot| snapshot.state == "error") {
        "error"
    } else {
        "partial"
    };
    let coverage = if missing_requested_root {
        "partial"
    } else if snapshots
        .iter()
        .all(|snapshot| snapshot.coverage == "complete")
    {
        "complete"
    } else if snapshots
        .iter()
        .all(|snapshot| snapshot.coverage == "unavailable")
    {
        "unavailable"
    } else {
        "partial"
    };
    let mut providers = snapshots
        .iter()
        .flat_map(|snapshot| snapshot.providers.iter().cloned())
        .collect::<Vec<_>>();
    providers.sort();
    providers.dedup();
    let documents = snapshots.iter().map(|snapshot| snapshot.documents).sum();
    let progress = SearchProgress {
        phase: snapshots
            .iter()
            .find(|snapshot| snapshot.state == "indexing")
            .map(|snapshot| snapshot.progress.phase.clone())
            .unwrap_or_else(|| {
                if state_name == "ready" {
                    "ready".to_string()
                } else {
                    "error".to_string()
                }
            }),
        processed: documents,
        total: if state_name == "ready" {
            Some(documents)
        } else {
            None
        },
        unit: "documents".to_string(),
        indeterminate: state_name != "ready",
    };
    let generations = snapshots
        .iter()
        .filter_map(|snapshot| snapshot.generation.clone())
        .collect::<Vec<_>>();
    AggregatedIndexStatus {
        state: state_name.to_string(),
        value: json!({
            "state": state_name,
            "coverage": coverage,
            "providers": providers,
            "roots": snapshots.iter().map(|snapshot| snapshot.root.clone()).collect::<Vec<_>>(),
            "documents": documents,
            "generation": generations.last(),
            "progress": progress,
            "observed_at_unix_ms": observed_at,
        }),
    }
}

struct AggregatedIndexStatus {
    state: String,
    value: Value,
}

fn relative_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn lock_registry(
    state: &Arc<Mutex<RegistryState>>,
) -> Result<std::sync::MutexGuard<'_, RegistryState>, CoreError> {
    state.lock().map_err(|_| {
        search_error(
            "SEARCH_PROVIDER_OUTPUT_LIMIT",
            CoreErrorKind::External,
            "search registry lock is poisoned",
            true,
            "Restart Kite Core and retry.",
            Value::Null,
        )
    })
}

fn prune_requests_locked(state: &mut RegistryState) {
    let cutoff = unix_ms().saturating_sub(EVENT_RETENTION_MS);
    let stale = state
        .requests
        .iter()
        .filter(|(_, request)| {
            request
                .inner
                .lock()
                .map(|inner| inner.state.terminal() && inner.updated_at_unix_ms < cutoff)
                .unwrap_or(false)
        })
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for id in stale {
        if let Some(request) = state.requests.remove(&id) {
            let fingerprint = request.fingerprint();
            state.fingerprints.remove(&fingerprint);
            state.active_rebuilds.retain(|_, value| value != &id);
            state.idempotency.retain(|_, entry| entry.request_id != id);
        }
    }
}

fn request_not_found(request_id: &str) -> CoreError {
    search_error(
        "SEARCH_REQUEST_NOT_FOUND",
        CoreErrorKind::NotFound,
        format!("search request not found: {request_id}"),
        false,
        "Use a live request id or start a new search request.",
        json!({ "request_id": request_id }),
    )
}

fn search_error(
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

fn invalid_arguments(message: impl Into<String>) -> CoreError {
    search_error(
        "invalid_arguments",
        CoreErrorKind::InvalidInput,
        message,
        false,
        "Inspect the tool schema and retry with valid arguments.",
        Value::Null,
    )
}

fn validate_allowed_keys(
    arguments: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), CoreError> {
    for key in arguments.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid_arguments(format!("unknown argument: {key}")));
        }
    }
    Ok(())
}

fn required_string<'a>(arguments: &'a Map<String, Value>, key: &str) -> Result<&'a str, CoreError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_arguments(format!("{key} must be a string")))
}

fn optional_string<'a>(
    arguments: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(invalid_arguments(format!("{key} must be a string or null"))),
    }
}

fn optional_bool(arguments: &Map<String, Value>, key: &str) -> Result<Option<bool>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(invalid_arguments(format!("{key} must be a boolean"))),
    }
}

fn optional_u64(arguments: &Map<String, Value>, key: &str) -> Result<Option<u64>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) if value.is_u64() => Ok(value.as_u64()),
        Some(_) => Err(invalid_arguments(format!(
            "{key} must be a non-negative integer"
        ))),
    }
}

fn required_string_array(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, CoreError> {
    let values = arguments
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| invalid_arguments(format!("{key} must be an array of strings")))?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| invalid_arguments(format!("{key} entries must be strings")))
        })
        .collect()
}

fn optional_string_array(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<String>>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => required_string_array(arguments, key).map(Some),
    }
}

fn optional_request_id(arguments: &Map<String, Value>) -> Result<Option<String>, CoreError> {
    let request_id = optional_string(arguments, "request_id")?.map(str::to_string);
    if let Some(request_id) = request_id.as_deref() {
        if request_id.is_empty()
            || request_id.len() > 128
            || !request_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(invalid_arguments(
                "request_id must be 1..=128 ASCII letters, digits, '-', '_', or '.'",
            ));
        }
    }
    Ok(request_id)
}

fn system_time_ms(value: SystemTime) -> Option<u64> {
    value
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
