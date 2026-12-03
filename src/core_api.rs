//! UI-independent Core API shared by the GUI, CLI, and MCP adapters.
//!
//! UI shells, the CLI, and MCP must call the same business API. This module
//! owns execution context, typed errors, idempotency, tool contracts, and
//! Agent session lifecycles. It deliberately has no GPUI or AppKit dependency.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::agent::{
    AgentPermissionDecision, AgentProfile, AgentProfileStore, AgentRuntime, AgentRuntimeSnapshot,
    AgentRuntimeState, AgentTransport, AgentWorkingDirectoryStatus, WorkingDirectoryPolicy,
    agent_presets, agent_session_path, agent_transport_capabilities, clear_agent_diagnostics,
    diagnose_agents, load_agent_sessions_at, new_agent_conversation_id, preset_profile,
    resolve_profile_working_directory, resolve_working_directory_for_context,
    save_agent_sessions_at, test_agent_connection,
};
use crate::archive_capability::ArchiveOperationRegistry;
use crate::context_menu_model::{ContextPlatform, ContextTarget, TargetKind, TargetSet};
use crate::document_capability::{DocumentCapability, UntitledDocumentRequest};
use crate::favorites::{add_favorite_at, favorites_path, load_favorites_at, remove_favorite_at};
use crate::files_capability::FilesOperationRegistry;
use crate::fs::{
    EntryKind, SortKey, SortSpec, create_file, create_folder, load_directory, open_file,
    validate_name,
};
use crate::search_capability::{SearchFiltersRequest, SearchOperationRegistry, SearchScopeRequest};
use crate::session::load_session;
use crate::settings_capability::SettingsCapability;
use crate::tool_registry::{
    DiscoveredTool, ToolAvailability, ToolCatalog, ToolCatalogStatus, ToolDefinition,
    ToolLaunchKind, ToolPlatform, ToolPolicy, ToolRole, available_tools, build_tool_invocation,
    builtin_tool_definitions,
};
use crate::ui_preferences::load_ui_preferences;
use crate::updater_capability::UpdaterCapability;
use crate::vcs_capability::VcsOperationRegistry;

const DEFAULT_READY_TIMEOUT_MS: u64 = 20_000;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 120_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 30 * 60 * 1_000;
const DEFAULT_MAX_READ_BYTES: u64 = 1024 * 1024;
const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const CLOSE_TIMEOUT_MS: u64 = 5_000;
pub const CORE_API_CONTRACT_VERSION: u32 = 11;
static NEXT_TRACE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Value,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSpec {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub mime_type: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreErrorKind {
    #[default]
    Internal,
    InvalidInput,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    PreconditionFailed,
    External,
    Timeout,
    Cancelled,
}

impl CoreErrorKind {
    pub const fn exit_code(self) -> u8 {
        match self {
            Self::Internal => 1,
            Self::InvalidInput => 2,
            Self::Unauthorized | Self::Forbidden => 3,
            Self::NotFound => 4,
            Self::Conflict | Self::PreconditionFailed => 5,
            Self::External => 6,
            Self::Timeout => 7,
            Self::Cancelled => 130,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CoreError {
    pub kind: CoreErrorKind,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Box<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<Value>>,
}

impl CoreError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        let kind = infer_error_kind(&code);
        Self {
            kind,
            code,
            message: message.into(),
            retryable: matches!(
                kind,
                CoreErrorKind::Conflict | CoreErrorKind::External | CoreErrorKind::Timeout
            ),
            recovery: None,
            details: None,
        }
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(Box::new(details));
        self
    }

    pub fn with_recovery(mut self, recovery: impl Into<String>) -> Self {
        self.recovery = Some(Box::from(recovery.into()));
        self
    }

    pub fn with_kind(mut self, kind: CoreErrorKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn invalid_args(message: impl Into<String>) -> Self {
        Self::new("invalid_arguments", message).with_kind(CoreErrorKind::InvalidInput)
    }

    pub fn forbidden(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, message).with_kind(CoreErrorKind::Forbidden)
    }

    pub fn not_found(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, message).with_kind(CoreErrorKind::NotFound)
    }

    pub fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, message).with_kind(CoreErrorKind::Conflict)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new("timeout", message)
            .with_kind(CoreErrorKind::Timeout)
            .retryable(true)
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}/{}: {}", self.kind, self.code, self.message)
    }
}

impl std::error::Error for CoreError {}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExecutionContext {
    pub actor: Option<String>,
    pub trace_id: String,
    pub deadline_unix_ms: Option<u64>,
    pub idempotency_key: Option<String>,
    pub read_only: bool,
    pub confirmed: bool,
}

impl Default for ExecutionContext {
    fn default() -> Self {
        Self {
            actor: std::env::var("KITE_ACTOR")
                .ok()
                .filter(|value| !value.is_empty()),
            trace_id: std::env::var("KITE_TRACE_ID")
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(new_trace_id),
            deadline_unix_ms: None,
            idempotency_key: None,
            read_only: std::env::var("KITE_READ_ONLY")
                .ok()
                .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes")),
            confirmed: std::env::var("KITE_CONFIRM")
                .ok()
                .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes")),
        }
    }
}

impl ExecutionContext {
    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.deadline_unix_ms = Some(unix_ms().saturating_add(timeout_ms));
        self
    }

    pub fn remaining_ms(&self, default_ms: u64) -> Result<u64, CoreError> {
        let Some(deadline) = self.deadline_unix_ms else {
            return Ok(default_ms);
        };
        let remaining = deadline.saturating_sub(unix_ms());
        if remaining == 0 {
            return Err(CoreError::timeout("execution deadline has expired"));
        }
        Ok(default_ms.min(remaining))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CoreResult {
    pub trace_id: String,
    pub data: Value,
    pub state: Option<Value>,
    pub changed: bool,
    pub idempotent_replay: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_point: Option<String>,
}

struct DispatchOutcome {
    data: Value,
    changed: bool,
    idempotent_replay: bool,
}

impl DispatchOutcome {
    fn unchanged(data: Value) -> Self {
        Self {
            data,
            changed: false,
            idempotent_replay: false,
        }
    }

    fn changed(data: Value) -> Self {
        Self {
            data,
            changed: true,
            idempotent_replay: false,
        }
    }

    fn after_event_drain(data: Value) -> Self {
        let changed = data
            .get("events")
            .and_then(Value::as_array)
            .is_some_and(|events| !events.is_empty());
        Self {
            data,
            changed,
            idempotent_replay: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "tool", content = "arguments", rename_all = "snake_case")]
pub enum CoreRequest {
    AgentProfilesList,
    AgentConnectionTest {
        #[serde(default)]
        profile_id: Option<String>,
        #[serde(default)]
        profile: Option<AgentProfile>,
        #[serde(default)]
        credential: Option<String>,
    },
    AgentProfileSave {
        profile: AgentProfile,
        #[serde(default)]
        credential: Option<String>,
        #[serde(default)]
        clear_credential: Option<bool>,
    },
    AgentProfileDelete {
        profile_id: String,
        #[serde(default)]
        replacement_default_id: Option<String>,
    },
    AgentProfileDuplicate {
        profile_id: String,
    },
    AgentProfileSetDefault {
        profile_id: String,
    },
    AgentProfilePresets,
    AgentProfileFromPreset {
        preset_id: String,
    },
    AgentProfileNew {
        transport: String,
    },
    AgentDiagnosticsClear,
    AgentConversationRestore,
    AgentConversationSave {
        conversation: crate::agent::AgentConversation,
    },
    FavoritesList,
    FavoritesAdd {
        path: String,
        name: String,
        is_directory: bool,
    },
    FavoritesRemove {
        path: String,
    },
    AgentWorkingDirectoryResolve {
        #[serde(default)]
        profile_id: Option<String>,
        primary_path: String,
        #[serde(default)]
        selected_working_directory: Option<String>,
    },
    AgentSessionStart {
        #[serde(default)]
        profile_id: Option<String>,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        context_paths: Vec<String>,
        #[serde(default)]
        restored_messages: Vec<crate::agent::AgentMessage>,
    },
    AgentSessionPrompt {
        session_id: String,
        prompt: String,
        #[serde(default)]
        context_paths: Option<Vec<String>>,
        #[serde(default)]
        wait_ready_ms: Option<u64>,
    },
    AgentSessionStatus {
        session_id: String,
    },
    AgentSessionEvents {
        session_id: String,
    },
    AgentSessionWait {
        session_id: String,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    AgentSessionCancel {
        session_id: String,
    },
    AgentSessionPermission {
        session_id: String,
        request_id: String,
        decision: String,
    },
    AgentSessionClose {
        session_id: String,
    },
    AgentRun {
        #[serde(default)]
        profile_id: Option<String>,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        context_paths: Vec<String>,
        prompt: String,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    AgentDiagnostics,
    FilesList {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        sort_by: Option<String>,
        #[serde(default)]
        ascending: Option<bool>,
    },
    FilesStat {
        path: String,
    },
    FilesReadText {
        path: String,
        #[serde(default)]
        max_bytes: Option<u64>,
        #[serde(default)]
        truncate: Option<bool>,
    },
    FilesCreate {
        parent: String,
        name: String,
        kind: String,
    },
    FilesOpen {
        path: String,
    },
    ToolDefinitions {
        #[serde(default)]
        platform: Option<String>,
    },
    ToolCatalog {
        platform: String,
        role: String,
        targets: Value,
        working_directory: String,
        catalog: Value,
        policy: Value,
    },
    ToolInvoke {
        platform: String,
        tool_id: String,
        role: String,
        targets: Value,
        working_directory: String,
        resolved_executable: String,
        #[serde(default)]
        repository_root: Option<String>,
    },
    ArchiveList {
        source: String,
        #[serde(default)]
        format: Option<String>,
        #[serde(default)]
        entry_path_prefix: Option<String>,
        #[serde(default)]
        max_entries: Option<u64>,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
        #[serde(default)]
        limits: Option<Value>,
    },
    ArchiveCreate {
        sources: Vec<String>,
        #[serde(default)]
        destination_mode: Option<String>,
        #[serde(default)]
        destination: Option<String>,
        format: String,
        #[serde(default)]
        path_mode: Option<String>,
        #[serde(default)]
        include_hidden: Option<bool>,
        #[serde(default)]
        overwrite: Option<String>,
        #[serde(default)]
        preserve_times: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
        #[serde(default)]
        limits: Option<Value>,
    },
    ArchiveExtract {
        source: String,
        #[serde(default)]
        format: Option<String>,
        destination_mode: String,
        #[serde(default)]
        destination_directory: Option<String>,
        #[serde(default)]
        overwrite: Option<String>,
        #[serde(default)]
        preserve_times: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
        #[serde(default)]
        limits: Option<Value>,
    },
    ArchiveStatus {
        operation_id: String,
        #[serde(default)]
        after_event_seq: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        include_events: Option<bool>,
    },
    ArchiveCancel {
        operation_id: String,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    FilesCopy {
        sources: Vec<String>,
        destination: String,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        recursive: Option<bool>,
        #[serde(default)]
        conflict_policy: Option<String>,
    },
    FilesMove {
        sources: Vec<String>,
        destination: String,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        recursive: Option<bool>,
        #[serde(default)]
        conflict_policy: Option<String>,
    },
    FilesDelete {
        paths: Vec<String>,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        recursive: Option<bool>,
    },
    FilesRename {
        source: String,
        new_name: String,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        conflict_policy: Option<String>,
    },
    FilesOperationStatus {
        operation_id: String,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        include_items: Option<bool>,
        #[serde(default)]
        item_offset: Option<u64>,
        #[serde(default)]
        item_limit: Option<u64>,
    },
    FilesOperationCancel {
        operation_id: String,
        #[serde(default)]
        reason: Option<String>,
    },
    SearchStatus {
        #[serde(default)]
        roots: Option<Vec<String>>,
        #[serde(default)]
        indices: Option<Vec<String>>,
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        include_request_result: Option<bool>,
    },
    SearchRebuild {
        roots: Vec<String>,
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        indices: Option<Vec<String>>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    SearchNames {
        #[serde(default)]
        request_id: Option<String>,
        scope: SearchScopeRequest,
        query: String,
        #[serde(default)]
        query_mode: Option<String>,
        #[serde(default)]
        case_sensitive: Option<bool>,
        #[serde(default)]
        filters: Option<SearchFiltersRequest>,
        #[serde(default)]
        limit: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    SearchContent {
        #[serde(default)]
        request_id: Option<String>,
        scope: SearchScopeRequest,
        query: String,
        #[serde(default)]
        query_mode: Option<String>,
        #[serde(default)]
        case_sensitive: Option<bool>,
        #[serde(default)]
        filters: Option<SearchFiltersRequest>,
        #[serde(default)]
        max_files: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    SearchEvents {
        request_id: String,
        #[serde(default)]
        after_sequence: Option<u64>,
        #[serde(default)]
        limit: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    SearchCancel {
        request_id: String,
    },
    SettingsGet {
        #[serde(default)]
        include_defaults: Option<bool>,
    },
    SettingsUpdate {
        #[serde(default)]
        expected_revision: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        settings: Value,
    },
    SettingsReset {
        #[serde(default)]
        expected_revision: Option<String>,
        groups: Vec<String>,
    },
    SessionGet {
        #[serde(default)]
        include_git_client_windows: Option<bool>,
    },
    SessionSave {
        #[serde(default)]
        expected_revision: Option<String>,
        session: Value,
    },
    SessionRestore {
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        missing_path_policy: Option<String>,
        #[serde(default)]
        path_replacements: std::collections::BTreeMap<String, String>,
        #[serde(default)]
        fallback_directory: Option<String>,
        #[serde(default)]
        include_git_client_windows: Option<bool>,
    },
    NavigationResolve {
        input: String,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        intent: Option<String>,
        #[serde(default)]
        allow_file: Option<bool>,
        #[serde(default)]
        must_exist: Option<bool>,
        #[serde(default)]
        fallback_paths: Vec<String>,
        #[serde(default)]
        allow_shell_namespace: Option<bool>,
    },
    WindowStateGet {
        window_key: String,
        #[serde(default)]
        surface: Option<String>,
        #[serde(default)]
        display_bounds: Option<Value>,
    },
    WindowStateUpdate {
        #[serde(default)]
        expected_revision: Option<String>,
        state: Value,
    },
    GitStatus {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        include_ignored: Option<bool>,
        #[serde(default)]
        include_untracked: Option<bool>,
        #[serde(default)]
        include_gitlinks: Option<bool>,
    },
    GitDiff {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        compare: Option<Value>,
        #[serde(default)]
        context_lines: Option<u64>,
        #[serde(default)]
        ignore_whitespace: Option<bool>,
        #[serde(default)]
        include_word_ranges: Option<bool>,
        #[serde(default)]
        max_bytes: Option<u64>,
        #[serde(default)]
        max_lines: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitHistory {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        filters: Option<Value>,
        #[serde(default)]
        include_graph: Option<bool>,
        #[serde(default)]
        limit: Option<u64>,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitStage {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        targets: Vec<Value>,
        #[serde(default)]
        expected_state_revision: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitUnstage {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        targets: Vec<Value>,
        #[serde(default)]
        expected_state_revision: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitCommit {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        message: String,
        #[serde(default)]
        amend: Option<bool>,
        #[serde(default)]
        signoff: Option<bool>,
        #[serde(default)]
        signing: Option<String>,
        #[serde(default)]
        skip_hooks: Option<bool>,
        #[serde(default)]
        author: Option<String>,
        #[serde(default)]
        expected_head_oid: Option<String>,
        #[serde(default)]
        push_after: Option<Value>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitFetch {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        remote: Option<String>,
        #[serde(default)]
        all_remotes: Option<bool>,
        #[serde(default)]
        prune: Option<bool>,
        #[serde(default)]
        include_tags: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitPull {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        strategy: Option<String>,
        #[serde(default)]
        auto_stash: Option<bool>,
        #[serde(default)]
        remote: Option<String>,
        #[serde(default)]
        branch: Option<String>,
        #[serde(default)]
        expected_head_oid: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitPush {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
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
        #[serde(default)]
        expected_local_oid: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    GitClean {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        include_ignored: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnStatus {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        include_unversioned: Option<bool>,
        #[serde(default)]
        include_ignored: Option<bool>,
        #[serde(default)]
        include_externals: Option<bool>,
    },
    SvnDiff {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        compare: Option<Value>,
        #[serde(default)]
        ignore_whitespace: Option<bool>,
        #[serde(default)]
        include_properties: Option<bool>,
        #[serde(default)]
        max_bytes: Option<u64>,
        #[serde(default)]
        max_lines: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnHistory {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        revision_range: Option<Value>,
        #[serde(default)]
        author: Option<String>,
        #[serde(default)]
        limit: Option<u64>,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        include_changed_paths: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnAdd {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        scope: Value,
        #[serde(default)]
        depth: Option<String>,
        #[serde(default)]
        no_ignore: Option<bool>,
        #[serde(default)]
        force: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnRevert {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        scope: Value,
        #[serde(default)]
        depth: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnCommit {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        scope: Value,
        message: String,
        #[serde(default)]
        expected_working_copy_revision: Option<u64>,
        #[serde(default)]
        include_unversioned: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnUpdate {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        scope: Option<Value>,
        #[serde(default)]
        revision: Option<Value>,
        #[serde(default)]
        depth: Option<String>,
        #[serde(default)]
        ignore_externals: Option<bool>,
        #[serde(default)]
        force: Option<bool>,
        #[serde(default)]
        conflict_policy: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnCleanup {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        #[serde(default)]
        remove_unversioned: Option<bool>,
        #[serde(default)]
        remove_ignored: Option<bool>,
        #[serde(default)]
        fix_recorded_timestamps: Option<bool>,
        #[serde(default)]
        vacuum_pristines: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnLock {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        scope: Value,
        #[serde(default)]
        comment: Option<String>,
        #[serde(default)]
        steal: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    SvnUnlock {
        #[serde(default)]
        schema_version: Option<u32>,
        repository: String,
        scope: Value,
        #[serde(default)]
        break_lock: Option<bool>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    VcsOperationStatus {
        #[serde(default)]
        schema_version: Option<u32>,
        operation_id: String,
        #[serde(default)]
        after_event_seq: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        include_events: Option<bool>,
    },
    VcsOperationCancel {
        #[serde(default)]
        schema_version: Option<u32>,
        operation_id: String,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    PreviewInspect {
        path: String,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        mime_hint: Option<String>,
        #[serde(default)]
        include_content: Option<bool>,
        #[serde(default)]
        max_text_chars: Option<u64>,
        #[serde(default)]
        max_image_width: Option<u64>,
        #[serde(default)]
        max_image_height: Option<u64>,
        #[serde(default)]
        include_image_data: Option<bool>,
    },
    DocumentResolve {
        path: String,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        mime_hint: Option<String>,
        #[serde(default)]
        provider_hint: Option<String>,
    },
    DocumentOpen {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        mime_hint: Option<String>,
        #[serde(default)]
        provider_hint: Option<String>,
        #[serde(default)]
        include_content: Option<bool>,
        #[serde(default)]
        untitled: Option<UntitledDocumentRequest>,
    },
    DocumentSave {
        document_id: String,
        expected_revision: String,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        destination_path: Option<String>,
        #[serde(default)]
        working_directory: Option<String>,
        content: String,
        content_sha256: String,
        #[serde(default)]
        change_token: Option<String>,
        #[serde(default)]
        expected_target_disk_sha256: Option<String>,
        #[serde(default)]
        overwrite: Option<bool>,
    },
    DocumentStatus {
        document_id: String,
        #[serde(default)]
        working_copy_sha256: Option<String>,
        #[serde(default)]
        check_external: Option<bool>,
    },
    DocumentRecover {
        document_id: String,
        expected_revision: String,
        action: String,
        #[serde(default)]
        change_token: Option<String>,
        #[serde(default)]
        working_copy_sha256: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        working_directory: Option<String>,
        #[serde(default)]
        include_content: Option<bool>,
    },
    DocumentClose {
        document_id: String,
        expected_revision: String,
        #[serde(default)]
        working_copy_sha256: Option<String>,
        #[serde(default)]
        dirty_policy: Option<String>,
    },
    UpdaterCheck {
        #[serde(default)]
        schema_version: Option<u32>,
        #[serde(default)]
        channel: Option<String>,
        #[serde(default)]
        target: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
        #[serde(default)]
        include_release_notes: Option<bool>,
    },
    UpdaterDownload {
        #[serde(default)]
        schema_version: Option<u32>,
        artifact: Value,
        #[serde(default)]
        resume_policy: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    UpdaterVerify {
        #[serde(default)]
        schema_version: Option<u32>,
        artifact_path: String,
        expected: Value,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    UpdaterInstall {
        #[serde(default)]
        schema_version: Option<u32>,
        artifact_path: String,
        artifact: Value,
        confirmed_version: String,
        restart: bool,
        #[serde(default)]
        wait_for_handoff_ms: Option<u64>,
        #[serde(default)]
        operation_timeout_ms: Option<u64>,
    },
    UpdaterStatus {
        #[serde(default)]
        schema_version: Option<u32>,
        operation_id: String,
        #[serde(default)]
        after_event_seq: Option<u64>,
        #[serde(default)]
        wait_ms: Option<u64>,
        #[serde(default)]
        include_events: Option<bool>,
    },
    UpdaterCancel {
        #[serde(default)]
        schema_version: Option<u32>,
        operation_id: String,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        wait_ms: Option<u64>,
    },
    AppState,
}

impl CoreRequest {
    pub fn into_parts(self) -> (&'static str, Value) {
        match self {
            Self::AgentProfilesList => ("agent_profiles_list", json!({})),
            Self::AgentConnectionTest {
                profile_id,
                profile,
                credential,
            } => (
                "agent_connection_test",
                json!({
                    "profile_id": profile_id,
                    "profile": profile,
                    "credential": credential,
                }),
            ),
            Self::AgentProfileSave {
                profile,
                credential,
                clear_credential,
            } => (
                "agent_profile_save",
                json!({
                    "profile": profile,
                    "credential": credential,
                    "clear_credential": clear_credential,
                }),
            ),
            Self::AgentProfileDelete {
                profile_id,
                replacement_default_id,
            } => (
                "agent_profile_delete",
                json!({
                    "profile_id": profile_id,
                    "replacement_default_id": replacement_default_id,
                }),
            ),
            Self::AgentProfileDuplicate { profile_id } => (
                "agent_profile_duplicate",
                json!({ "profile_id": profile_id }),
            ),
            Self::AgentProfileSetDefault { profile_id } => (
                "agent_profile_set_default",
                json!({ "profile_id": profile_id }),
            ),
            Self::AgentProfilePresets => ("agent_profile_presets", json!({})),
            Self::AgentProfileFromPreset { preset_id } => (
                "agent_profile_from_preset",
                json!({ "preset_id": preset_id }),
            ),
            Self::AgentProfileNew { transport } => {
                ("agent_profile_new", json!({ "transport": transport }))
            }
            Self::AgentDiagnosticsClear => ("agent_diagnostics_clear", json!({})),
            Self::AgentConversationRestore => ("agent_conversation_restore", json!({})),
            Self::AgentConversationSave { conversation } => (
                "agent_conversation_save",
                json!({ "conversation": conversation }),
            ),
            Self::FavoritesList => ("favorites_list", json!({})),
            Self::FavoritesAdd {
                path,
                name,
                is_directory,
            } => (
                "favorites_add",
                json!({ "path": path, "name": name, "is_directory": is_directory }),
            ),
            Self::FavoritesRemove { path } => ("favorites_remove", json!({ "path": path })),
            Self::AgentWorkingDirectoryResolve {
                profile_id,
                primary_path,
                selected_working_directory,
            } => (
                "agent_working_directory_resolve",
                json!({
                    "profile_id": profile_id,
                    "primary_path": primary_path,
                    "selected_working_directory": selected_working_directory,
                }),
            ),
            Self::AgentSessionStart {
                profile_id,
                working_directory,
                context_paths,
                restored_messages,
            } => (
                "agent_session_start",
                json!({
                    "profile_id": profile_id,
                    "working_directory": working_directory,
                    "context_paths": context_paths,
                    "restored_messages": restored_messages,
                }),
            ),
            Self::AgentSessionPrompt {
                session_id,
                prompt,
                context_paths,
                wait_ready_ms,
            } => (
                "agent_session_prompt",
                json!({
                    "session_id": session_id,
                    "prompt": prompt,
                    "context_paths": context_paths,
                    "wait_ready_ms": wait_ready_ms,
                }),
            ),
            Self::AgentSessionStatus { session_id } => {
                ("agent_session_status", json!({ "session_id": session_id }))
            }
            Self::AgentSessionEvents { session_id } => {
                ("agent_session_events", json!({ "session_id": session_id }))
            }
            Self::AgentSessionWait {
                session_id,
                timeout_ms,
            } => (
                "agent_session_wait",
                json!({ "session_id": session_id, "timeout_ms": timeout_ms }),
            ),
            Self::AgentSessionCancel { session_id } => {
                ("agent_session_cancel", json!({ "session_id": session_id }))
            }
            Self::AgentSessionPermission {
                session_id,
                request_id,
                decision,
            } => (
                "agent_session_permission",
                json!({
                    "session_id": session_id,
                    "request_id": request_id,
                    "decision": decision,
                }),
            ),
            Self::AgentSessionClose { session_id } => {
                ("agent_session_close", json!({ "session_id": session_id }))
            }
            Self::AgentRun {
                profile_id,
                working_directory,
                context_paths,
                prompt,
                timeout_ms,
            } => (
                "agent_run",
                json!({
                    "profile_id": profile_id,
                    "working_directory": working_directory,
                    "context_paths": context_paths,
                    "prompt": prompt,
                    "timeout_ms": timeout_ms,
                }),
            ),
            Self::AgentDiagnostics => ("agent_diagnostics", json!({})),
            Self::FilesList {
                path,
                sort_by,
                ascending,
            } => (
                "files_list",
                json!({ "path": path, "sort_by": sort_by, "ascending": ascending }),
            ),
            Self::FilesStat { path } => ("files_stat", json!({ "path": path })),
            Self::FilesReadText {
                path,
                max_bytes,
                truncate,
            } => (
                "files_read_text",
                json!({ "path": path, "max_bytes": max_bytes, "truncate": truncate }),
            ),
            Self::FilesCreate { parent, name, kind } => (
                "files_create",
                json!({ "parent": parent, "name": name, "kind": kind }),
            ),
            Self::FilesOpen { path } => ("files_open", json!({ "path": path })),
            Self::ToolDefinitions { platform } => {
                ("tool_definitions", json!({ "platform": platform }))
            }
            Self::ToolCatalog {
                platform,
                role,
                targets,
                working_directory,
                catalog,
                policy,
            } => (
                "tool_catalog",
                json!({
                    "platform": platform,
                    "role": role,
                    "targets": targets,
                    "working_directory": working_directory,
                    "catalog": catalog,
                    "policy": policy,
                }),
            ),
            Self::ToolInvoke {
                platform,
                tool_id,
                role,
                targets,
                working_directory,
                resolved_executable,
                repository_root,
            } => (
                "tool_invoke",
                json!({
                    "platform": platform,
                    "tool_id": tool_id,
                    "role": role,
                    "targets": targets,
                    "working_directory": working_directory,
                    "resolved_executable": resolved_executable,
                    "repository_root": repository_root,
                }),
            ),
            Self::ArchiveList {
                source,
                format,
                entry_path_prefix,
                max_entries,
                cursor,
                wait_ms,
                operation_timeout_ms,
                limits,
            } => (
                "archive_list",
                json!({
                    "source": source,
                    "format": format,
                    "entry_path_prefix": entry_path_prefix,
                    "max_entries": max_entries,
                    "cursor": cursor,
                    "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms,
                    "limits": limits,
                }),
            ),
            Self::ArchiveCreate {
                sources,
                destination_mode,
                destination,
                format,
                path_mode,
                include_hidden,
                overwrite,
                preserve_times,
                wait_ms,
                operation_timeout_ms,
                limits,
            } => (
                "archive_create",
                json!({
                    "sources": sources,
                    "destination_mode": destination_mode,
                    "destination": destination,
                    "format": format,
                    "path_mode": path_mode,
                    "include_hidden": include_hidden,
                    "overwrite": overwrite,
                    "preserve_times": preserve_times,
                    "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms,
                    "limits": limits,
                }),
            ),
            Self::ArchiveExtract {
                source,
                format,
                destination_mode,
                destination_directory,
                overwrite,
                preserve_times,
                wait_ms,
                operation_timeout_ms,
                limits,
            } => (
                "archive_extract",
                json!({
                    "source": source,
                    "format": format,
                    "destination_mode": destination_mode,
                    "destination_directory": destination_directory,
                    "overwrite": overwrite,
                    "preserve_times": preserve_times,
                    "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms,
                    "limits": limits,
                }),
            ),
            Self::ArchiveStatus {
                operation_id,
                after_event_seq,
                wait_ms,
                include_events,
            } => (
                "archive_status",
                json!({
                    "operation_id": operation_id,
                    "after_event_seq": after_event_seq,
                    "wait_ms": wait_ms,
                    "include_events": include_events,
                }),
            ),
            Self::ArchiveCancel {
                operation_id,
                wait_ms,
            } => (
                "archive_cancel",
                json!({ "operation_id": operation_id, "wait_ms": wait_ms }),
            ),
            Self::FilesCopy {
                sources,
                destination,
                working_directory,
                recursive,
                conflict_policy,
            } => (
                "files_copy",
                json!({
                    "sources": sources,
                    "destination": destination,
                    "working_directory": working_directory,
                    "recursive": recursive,
                    "conflict_policy": conflict_policy,
                }),
            ),
            Self::FilesMove {
                sources,
                destination,
                working_directory,
                recursive,
                conflict_policy,
            } => (
                "files_move",
                json!({
                    "sources": sources,
                    "destination": destination,
                    "working_directory": working_directory,
                    "recursive": recursive,
                    "conflict_policy": conflict_policy,
                }),
            ),
            Self::FilesDelete {
                paths,
                working_directory,
                mode,
                recursive,
            } => (
                "files_delete",
                json!({
                    "paths": paths,
                    "working_directory": working_directory,
                    "mode": mode,
                    "recursive": recursive,
                }),
            ),
            Self::FilesRename {
                source,
                new_name,
                working_directory,
                conflict_policy,
            } => (
                "files_rename",
                json!({
                    "source": source,
                    "new_name": new_name,
                    "working_directory": working_directory,
                    "conflict_policy": conflict_policy,
                }),
            ),
            Self::FilesOperationStatus {
                operation_id,
                wait_ms,
                include_items,
                item_offset,
                item_limit,
            } => (
                "files_operation_status",
                json!({
                    "operation_id": operation_id,
                    "wait_ms": wait_ms,
                    "include_items": include_items,
                    "item_offset": item_offset,
                    "item_limit": item_limit,
                }),
            ),
            Self::FilesOperationCancel {
                operation_id,
                reason,
            } => (
                "files_operation_cancel",
                json!({ "operation_id": operation_id, "reason": reason }),
            ),
            Self::SearchStatus {
                roots,
                indices,
                request_id,
                include_request_result,
            } => (
                "search_status",
                json!({
                    "roots": roots,
                    "indices": indices,
                    "request_id": request_id,
                    "include_request_result": include_request_result,
                }),
            ),
            Self::SearchRebuild {
                roots,
                request_id,
                indices,
                mode,
                wait_ms,
            } => (
                "search_rebuild",
                json!({
                    "roots": roots,
                    "request_id": request_id,
                    "indices": indices,
                    "mode": mode,
                    "wait_ms": wait_ms,
                }),
            ),
            Self::SearchNames {
                request_id,
                scope,
                query,
                query_mode,
                case_sensitive,
                filters,
                limit,
                wait_ms,
            } => (
                "search_names",
                json!({
                    "request_id": request_id,
                    "scope": scope,
                    "query": query,
                    "query_mode": query_mode,
                    "case_sensitive": case_sensitive,
                    "filters": filters,
                    "limit": limit,
                    "wait_ms": wait_ms,
                }),
            ),
            Self::SearchContent {
                request_id,
                scope,
                query,
                query_mode,
                case_sensitive,
                filters,
                max_files,
                wait_ms,
            } => (
                "search_content",
                json!({
                    "request_id": request_id,
                    "scope": scope,
                    "query": query,
                    "query_mode": query_mode,
                    "case_sensitive": case_sensitive,
                    "filters": filters,
                    "max_files": max_files,
                    "wait_ms": wait_ms,
                }),
            ),
            Self::SearchEvents {
                request_id,
                after_sequence,
                limit,
                wait_ms,
            } => (
                "search_events",
                json!({
                    "request_id": request_id,
                    "after_sequence": after_sequence,
                    "limit": limit,
                    "wait_ms": wait_ms,
                }),
            ),
            Self::SearchCancel { request_id } => {
                ("search_cancel", json!({ "request_id": request_id }))
            }
            Self::SettingsGet { include_defaults } => (
                "settings_get",
                json!({ "include_defaults": include_defaults }),
            ),
            Self::SettingsUpdate {
                expected_revision,
                mode,
                settings,
            } => (
                "settings_update",
                json!({
                    "expected_revision": expected_revision,
                    "mode": mode,
                    "settings": settings,
                }),
            ),
            Self::SettingsReset {
                expected_revision,
                groups,
            } => (
                "settings_reset",
                json!({ "expected_revision": expected_revision, "groups": groups }),
            ),
            Self::SessionGet {
                include_git_client_windows,
            } => (
                "session_get",
                json!({ "include_git_client_windows": include_git_client_windows }),
            ),
            Self::SessionSave {
                expected_revision,
                session,
            } => (
                "session_save",
                json!({ "expected_revision": expected_revision, "session": session }),
            ),
            Self::SessionRestore {
                mode,
                missing_path_policy,
                path_replacements,
                fallback_directory,
                include_git_client_windows,
            } => (
                "session_restore",
                json!({
                    "mode": mode,
                    "missing_path_policy": missing_path_policy,
                    "path_replacements": path_replacements,
                    "fallback_directory": fallback_directory,
                    "include_git_client_windows": include_git_client_windows,
                }),
            ),
            Self::NavigationResolve {
                input,
                working_directory,
                intent,
                allow_file,
                must_exist,
                fallback_paths,
                allow_shell_namespace,
            } => (
                "navigation_resolve",
                json!({
                    "input": input,
                    "working_directory": working_directory,
                    "intent": intent,
                    "allow_file": allow_file,
                    "must_exist": must_exist,
                    "fallback_paths": fallback_paths,
                    "allow_shell_namespace": allow_shell_namespace,
                }),
            ),
            Self::WindowStateGet {
                window_key,
                surface,
                display_bounds,
            } => (
                "window_state_get",
                json!({
                    "window_key": window_key,
                    "surface": surface,
                    "display_bounds": display_bounds,
                }),
            ),
            Self::WindowStateUpdate {
                expected_revision,
                state,
            } => (
                "window_state_update",
                json!({ "expected_revision": expected_revision, "state": state }),
            ),
            Self::GitStatus {
                schema_version,
                repository,
                scope,
                include_ignored,
                include_untracked,
                include_gitlinks,
            } => (
                "git_status",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "include_ignored": include_ignored, "include_untracked": include_untracked,
                    "include_gitlinks": include_gitlinks}),
            ),
            Self::GitDiff {
                schema_version,
                repository,
                scope,
                compare,
                context_lines,
                ignore_whitespace,
                include_word_ranges,
                max_bytes,
                max_lines,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_diff",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "compare": compare, "context_lines": context_lines,
                    "ignore_whitespace": ignore_whitespace, "include_word_ranges": include_word_ranges,
                    "max_bytes": max_bytes, "max_lines": max_lines, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitHistory {
                schema_version,
                repository,
                scope,
                filters,
                include_graph,
                limit,
                cursor,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_history",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "filters": filters, "include_graph": include_graph, "limit": limit,
                    "cursor": cursor, "wait_ms": wait_ms, "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitStage {
                schema_version,
                repository,
                targets,
                expected_state_revision,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_stage",
                json!({"schema_version": schema_version, "repository": repository, "targets": targets,
                    "expected_state_revision": expected_state_revision, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitUnstage {
                schema_version,
                repository,
                targets,
                expected_state_revision,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_unstage",
                json!({"schema_version": schema_version, "repository": repository, "targets": targets,
                    "expected_state_revision": expected_state_revision, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitCommit {
                schema_version,
                repository,
                message,
                amend,
                signoff,
                signing,
                skip_hooks,
                author,
                expected_head_oid,
                push_after,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_commit",
                json!({"schema_version": schema_version, "repository": repository, "message": message,
                    "amend": amend, "signoff": signoff, "signing": signing, "skip_hooks": skip_hooks,
                    "author": author, "expected_head_oid": expected_head_oid, "push_after": push_after,
                    "wait_ms": wait_ms, "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitFetch {
                schema_version,
                repository,
                remote,
                all_remotes,
                prune,
                include_tags,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_fetch",
                json!({"schema_version": schema_version, "repository": repository, "remote": remote,
                    "all_remotes": all_remotes, "prune": prune, "include_tags": include_tags,
                    "wait_ms": wait_ms, "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitPull {
                schema_version,
                repository,
                strategy,
                auto_stash,
                remote,
                branch,
                expected_head_oid,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_pull",
                json!({"schema_version": schema_version, "repository": repository, "strategy": strategy,
                    "auto_stash": auto_stash, "remote": remote, "branch": branch,
                    "expected_head_oid": expected_head_oid, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitPush {
                schema_version,
                repository,
                remote,
                branch,
                include_tags,
                force_with_lease,
                up_to_commit,
                set_upstream,
                expected_local_oid,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_push",
                json!({"schema_version": schema_version, "repository": repository, "remote": remote,
                    "branch": branch, "include_tags": include_tags, "force_with_lease": force_with_lease,
                    "up_to_commit": up_to_commit, "set_upstream": set_upstream,
                    "expected_local_oid": expected_local_oid, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::GitClean {
                schema_version,
                repository,
                scope,
                include_ignored,
                wait_ms,
                operation_timeout_ms,
            } => (
                "git_clean",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "include_ignored": include_ignored, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnStatus {
                schema_version,
                repository,
                scope,
                include_unversioned,
                include_ignored,
                include_externals,
            } => (
                "svn_status",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "include_unversioned": include_unversioned, "include_ignored": include_ignored,
                    "include_externals": include_externals}),
            ),
            Self::SvnDiff {
                schema_version,
                repository,
                scope,
                compare,
                ignore_whitespace,
                include_properties,
                max_bytes,
                max_lines,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_diff",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "compare": compare, "ignore_whitespace": ignore_whitespace,
                    "include_properties": include_properties, "max_bytes": max_bytes,
                    "max_lines": max_lines, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnHistory {
                schema_version,
                repository,
                scope,
                revision_range,
                author,
                limit,
                cursor,
                include_changed_paths,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_history",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "revision_range": revision_range, "author": author, "limit": limit,
                    "cursor": cursor, "include_changed_paths": include_changed_paths,
                    "wait_ms": wait_ms, "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnAdd {
                schema_version,
                repository,
                scope,
                depth,
                no_ignore,
                force,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_add",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "depth": depth, "no_ignore": no_ignore, "force": force, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnRevert {
                schema_version,
                repository,
                scope,
                depth,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_revert",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "depth": depth, "wait_ms": wait_ms, "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnCommit {
                schema_version,
                repository,
                scope,
                message,
                expected_working_copy_revision,
                include_unversioned,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_commit",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "message": message, "expected_working_copy_revision": expected_working_copy_revision,
                    "include_unversioned": include_unversioned, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnUpdate {
                schema_version,
                repository,
                scope,
                revision,
                depth,
                ignore_externals,
                force,
                conflict_policy,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_update",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "revision": revision, "depth": depth, "ignore_externals": ignore_externals,
                    "force": force, "conflict_policy": conflict_policy, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnCleanup {
                schema_version,
                repository,
                remove_unversioned,
                remove_ignored,
                fix_recorded_timestamps,
                vacuum_pristines,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_cleanup",
                json!({"schema_version": schema_version, "repository": repository,
                    "remove_unversioned": remove_unversioned, "remove_ignored": remove_ignored,
                    "fix_recorded_timestamps": fix_recorded_timestamps,
                    "vacuum_pristines": vacuum_pristines, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnLock {
                schema_version,
                repository,
                scope,
                comment,
                steal,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_lock",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "comment": comment, "steal": steal, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::SvnUnlock {
                schema_version,
                repository,
                scope,
                break_lock,
                wait_ms,
                operation_timeout_ms,
            } => (
                "svn_unlock",
                json!({"schema_version": schema_version, "repository": repository, "scope": scope,
                    "break_lock": break_lock, "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms}),
            ),
            Self::VcsOperationStatus {
                schema_version,
                operation_id,
                after_event_seq,
                wait_ms,
                include_events,
            } => (
                "vcs_operation_status",
                json!({"schema_version": schema_version, "operation_id": operation_id,
                    "after_event_seq": after_event_seq, "wait_ms": wait_ms,
                    "include_events": include_events}),
            ),
            Self::VcsOperationCancel {
                schema_version,
                operation_id,
                reason,
                wait_ms,
            } => (
                "vcs_operation_cancel",
                json!({"schema_version": schema_version, "operation_id": operation_id,
                    "reason": reason, "wait_ms": wait_ms}),
            ),
            Self::PreviewInspect {
                path,
                working_directory,
                mime_hint,
                include_content,
                max_text_chars,
                max_image_width,
                max_image_height,
                include_image_data,
            } => (
                "preview_inspect",
                json!({
                    "path": path,
                    "working_directory": working_directory,
                    "mime_hint": mime_hint,
                    "include_content": include_content,
                    "max_text_chars": max_text_chars,
                    "max_image_width": max_image_width,
                    "max_image_height": max_image_height,
                    "include_image_data": include_image_data,
                }),
            ),
            Self::DocumentResolve {
                path,
                working_directory,
                mime_hint,
                provider_hint,
            } => (
                "document_resolve",
                json!({
                    "path": path,
                    "working_directory": working_directory,
                    "mime_hint": mime_hint,
                    "provider_hint": provider_hint,
                }),
            ),
            Self::DocumentOpen {
                path,
                mode,
                working_directory,
                mime_hint,
                provider_hint,
                include_content,
                untitled,
            } => (
                "document_open",
                json!({
                    "path": path,
                    "mode": mode,
                    "working_directory": working_directory,
                    "mime_hint": mime_hint,
                    "provider_hint": provider_hint,
                    "include_content": include_content,
                    "untitled": untitled,
                }),
            ),
            Self::DocumentSave {
                document_id,
                expected_revision,
                mode,
                destination_path,
                working_directory,
                content,
                content_sha256,
                change_token,
                expected_target_disk_sha256,
                overwrite,
            } => (
                "document_save",
                json!({
                    "document_id": document_id,
                    "expected_revision": expected_revision,
                    "mode": mode,
                    "destination_path": destination_path,
                    "working_directory": working_directory,
                    "content": content,
                    "content_sha256": content_sha256,
                    "change_token": change_token,
                    "expected_target_disk_sha256": expected_target_disk_sha256,
                    "overwrite": overwrite,
                }),
            ),
            Self::DocumentStatus {
                document_id,
                working_copy_sha256,
                check_external,
            } => (
                "document_status",
                json!({
                    "document_id": document_id,
                    "working_copy_sha256": working_copy_sha256,
                    "check_external": check_external,
                }),
            ),
            Self::DocumentRecover {
                document_id,
                expected_revision,
                action,
                change_token,
                working_copy_sha256,
                path,
                working_directory,
                include_content,
            } => (
                "document_recover",
                json!({
                    "document_id": document_id,
                    "expected_revision": expected_revision,
                    "action": action,
                    "change_token": change_token,
                    "working_copy_sha256": working_copy_sha256,
                    "path": path,
                    "working_directory": working_directory,
                    "include_content": include_content,
                }),
            ),
            Self::DocumentClose {
                document_id,
                expected_revision,
                working_copy_sha256,
                dirty_policy,
            } => (
                "document_close",
                json!({
                    "document_id": document_id,
                    "expected_revision": expected_revision,
                    "working_copy_sha256": working_copy_sha256,
                    "dirty_policy": dirty_policy,
                }),
            ),
            Self::UpdaterCheck {
                schema_version,
                channel,
                target,
                timeout_ms,
                include_release_notes,
            } => (
                "updater_check",
                json!({
                    "schema_version": schema_version,
                    "channel": channel,
                    "target": target,
                    "timeout_ms": timeout_ms,
                    "include_release_notes": include_release_notes,
                }),
            ),
            Self::UpdaterDownload {
                schema_version,
                artifact,
                resume_policy,
                wait_ms,
                operation_timeout_ms,
            } => (
                "updater_download",
                json!({
                    "schema_version": schema_version,
                    "artifact": artifact,
                    "resume_policy": resume_policy,
                    "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms,
                }),
            ),
            Self::UpdaterVerify {
                schema_version,
                artifact_path,
                expected,
                wait_ms,
                operation_timeout_ms,
            } => (
                "updater_verify",
                json!({
                    "schema_version": schema_version,
                    "artifact_path": artifact_path,
                    "expected": expected,
                    "wait_ms": wait_ms,
                    "operation_timeout_ms": operation_timeout_ms,
                }),
            ),
            Self::UpdaterInstall {
                schema_version,
                artifact_path,
                artifact,
                confirmed_version,
                restart,
                wait_for_handoff_ms,
                operation_timeout_ms,
            } => (
                "updater_install",
                json!({
                    "schema_version": schema_version,
                    "artifact_path": artifact_path,
                    "artifact": artifact,
                    "confirmed_version": confirmed_version,
                    "restart": restart,
                    "wait_for_handoff_ms": wait_for_handoff_ms,
                    "operation_timeout_ms": operation_timeout_ms,
                }),
            ),
            Self::UpdaterStatus {
                schema_version,
                operation_id,
                after_event_seq,
                wait_ms,
                include_events,
            } => (
                "updater_status",
                json!({
                    "schema_version": schema_version,
                    "operation_id": operation_id,
                    "after_event_seq": after_event_seq,
                    "wait_ms": wait_ms,
                    "include_events": include_events,
                }),
            ),
            Self::UpdaterCancel {
                schema_version,
                operation_id,
                reason,
                wait_ms,
            } => (
                "updater_cancel",
                json!({
                    "schema_version": schema_version,
                    "operation_id": operation_id,
                    "reason": reason,
                    "wait_ms": wait_ms,
                }),
            ),
            Self::AppState => ("app_state", json!({})),
        }
    }
}

struct CoreSession {
    runtime: Arc<AgentRuntime>,
    profile_id: String,
    working_directory: String,
    context_paths: Vec<String>,
    actor: Option<String>,
    trace_id: String,
}

#[derive(Clone)]
struct IdempotentEntry {
    tool: String,
    fingerprint: String,
    result: CoreResult,
}

pub struct CoreApi {
    profiles: Arc<AgentProfileStore>,
    agent_session_path: Option<PathBuf>,
    favorites_path: Option<PathBuf>,
    sessions: HashMap<String, CoreSession>,
    idempotency: HashMap<String, IdempotentEntry>,
    archive: Arc<ArchiveOperationRegistry>,
    files: Arc<FilesOperationRegistry>,
    search: Arc<SearchOperationRegistry>,
    vcs: Arc<VcsOperationRegistry>,
    settings: SettingsCapability,
    document: DocumentCapability,
    updater: UpdaterCapability,
}

impl Default for CoreApi {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreApi {
    pub fn new() -> Self {
        Self {
            profiles: AgentProfileStore::new(),
            agent_session_path: None,
            favorites_path: None,
            sessions: HashMap::new(),
            idempotency: HashMap::new(),
            archive: Arc::new(ArchiveOperationRegistry::new()),
            files: Arc::new(FilesOperationRegistry::new()),
            search: Arc::new(SearchOperationRegistry::new()),
            vcs: Arc::new(VcsOperationRegistry::new()),
            settings: SettingsCapability::new(),
            document: DocumentCapability::new(),
            updater: UpdaterCapability::new(),
        }
    }

    pub fn with_profile_store(profiles: Arc<AgentProfileStore>) -> Self {
        Self {
            profiles,
            agent_session_path: None,
            favorites_path: None,
            sessions: HashMap::new(),
            idempotency: HashMap::new(),
            archive: Arc::new(ArchiveOperationRegistry::new()),
            files: Arc::new(FilesOperationRegistry::new()),
            search: Arc::new(SearchOperationRegistry::new()),
            vcs: Arc::new(VcsOperationRegistry::new()),
            settings: SettingsCapability::new(),
            document: DocumentCapability::new(),
            updater: UpdaterCapability::new(),
        }
    }

    pub fn with_agent_capabilities(
        profiles: Arc<AgentProfileStore>,
        agent_session_path: PathBuf,
    ) -> Self {
        Self {
            profiles,
            agent_session_path: Some(agent_session_path),
            favorites_path: None,
            sessions: HashMap::new(),
            idempotency: HashMap::new(),
            archive: Arc::new(ArchiveOperationRegistry::new()),
            files: Arc::new(FilesOperationRegistry::new()),
            search: Arc::new(SearchOperationRegistry::new()),
            vcs: Arc::new(VcsOperationRegistry::new()),
            settings: SettingsCapability::new(),
            document: DocumentCapability::new(),
            updater: UpdaterCapability::new(),
        }
    }

    pub fn with_settings_capability(settings: SettingsCapability) -> Self {
        Self {
            profiles: AgentProfileStore::new(),
            agent_session_path: None,
            favorites_path: None,
            sessions: HashMap::new(),
            idempotency: HashMap::new(),
            archive: Arc::new(ArchiveOperationRegistry::new()),
            files: Arc::new(FilesOperationRegistry::new()),
            search: Arc::new(SearchOperationRegistry::new()),
            vcs: Arc::new(VcsOperationRegistry::new()),
            settings,
            document: DocumentCapability::new(),
            updater: UpdaterCapability::new(),
        }
    }

    pub fn with_favorites_path(mut self, favorites_path: PathBuf) -> Self {
        self.favorites_path = Some(favorites_path);
        self
    }

    pub fn with_updater_capability(updater: UpdaterCapability) -> Self {
        Self {
            profiles: AgentProfileStore::new(),
            agent_session_path: None,
            favorites_path: None,
            sessions: HashMap::new(),
            idempotency: HashMap::new(),
            archive: Arc::new(ArchiveOperationRegistry::new()),
            files: Arc::new(FilesOperationRegistry::new()),
            search: Arc::new(SearchOperationRegistry::new()),
            vcs: Arc::new(VcsOperationRegistry::new()),
            settings: SettingsCapability::new(),
            document: DocumentCapability::new(),
            updater,
        }
    }
    /// Compatibility entry point for in-process trusted callers.
    pub fn execute(&mut self, tool: &str, arguments: Value) -> Result<Value, CoreError> {
        self.invoke(
            tool,
            arguments,
            ExecutionContext {
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map(|result| result.data)
    }

    /// Invoke one business operation through the stable Core API contract.
    pub fn invoke(
        &mut self,
        tool: &str,
        arguments: Value,
        context: ExecutionContext,
    ) -> Result<CoreResult, CoreError> {
        let spec = tool_spec(tool)?;
        let read_only = spec
            .annotations
            .get("readOnlyHint")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let destructive = spec
            .annotations
            .get("destructiveHint")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if context.read_only && !read_only {
            let code = if tool.starts_with("search_") {
                "read_only_violation"
            } else {
                "read_only_mode"
            };
            return Err(CoreError::forbidden(
                code,
                format!("{tool} changes state and is unavailable in read-only mode"),
            )
            .with_recovery("Retry without read-only mode after obtaining write authorization."));
        }
        if destructive && !matches!(tool, "git_commit" | "svn_unlock") && !context.confirmed {
            return Err(CoreError::forbidden(
                "confirmation_required",
                format!("{tool} requires explicit confirmation"),
            )
            .with_recovery("Repeat the call with a confirmed execution context."));
        }

        if requires_settings_idempotency(tool)
            && context
                .idempotency_key
                .as_deref()
                .is_none_or(|key| key.trim().is_empty())
        {
            return Err(CoreError::new(
                "idempotency_key_required",
                "idempotency_key is required for this write capability",
            )
            .with_kind(CoreErrorKind::InvalidInput)
            .with_recovery(
                "Provide a non-empty ExecutionContext.idempotency_key for this write capability.",
            ));
        }
        context.remaining_ms(MAX_WAIT_TIMEOUT_MS)?;
        let mut arguments = normalize_arguments(arguments)?;
        if (requires_document_idempotency(tool, &arguments) || tool == "mindmap_import_convert")
            && context
                .idempotency_key
                .as_deref()
                .is_none_or(|key| key.trim().is_empty())
        {
            return Err(CoreError::new(
                "idempotency_key_required",
                "idempotency_key is required for this write capability",
            )
            .with_kind(CoreErrorKind::InvalidInput)
            .with_recovery(
                "Provide a non-empty ExecutionContext.idempotency_key for this write capability.",
            ));
        }
        apply_context_timeout(tool, &mut arguments, &context)?;
        let registry_tool = tool.starts_with("archive_")
            || tool.starts_with("search_")
            || tool.starts_with("updater_")
            || tool.starts_with("git_")
            || tool.starts_with("svn_")
            || tool.starts_with("vcs_operation_")
            || matches!(
                tool,
                "files_copy"
                    | "files_move"
                    | "files_delete"
                    | "files_rename"
                    | "files_operation_status"
                    | "files_operation_cancel"
            );
        let request_fingerprint = serde_json::to_string(&arguments)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if !registry_tool
            && let Some(key) = context.idempotency_key.as_deref()
            && let Some(entry) = self.idempotency.get(key)
        {
            if entry.tool == tool && entry.fingerprint == request_fingerprint {
                let mut result = entry.result.clone();
                result.idempotent_replay = true;
                result.changed = false;
                return Ok(result);
            }
            return Err(CoreError::conflict(
                "idempotency_conflict",
                format!(
                    "idempotency key {key} was already used by {} with different arguments",
                    entry.tool
                ),
            ));
        }

        let outcome = self.dispatch(tool, &arguments, &context)?;
        let data = outcome.data;
        let state = data
            .get("snapshot")
            .cloned()
            .or_else(|| data.get("state").cloned())
            .or_else(|| data.get("operation").cloned());
        let recovery_point = data
            .get("restore_token")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                data.get("session_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                data.get("operation")
                    .and_then(|operation| operation.get("operation_id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                data.get("operation_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                data.get("request_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                data.get("document_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        let result = CoreResult {
            trace_id: context.trace_id.clone(),
            data,
            state,
            changed: outcome.changed,
            idempotent_replay: outcome.idempotent_replay,
            recovery_point,
        };
        if !registry_tool && let Some(key) = context.idempotency_key {
            self.idempotency.insert(
                key,
                IdempotentEntry {
                    tool: tool.to_string(),
                    fingerprint: request_fingerprint,
                    result: result.clone(),
                },
            );
        }
        Ok(result)
    }

    pub fn invoke_request(
        &mut self,
        request: CoreRequest,
        context: ExecutionContext,
    ) -> Result<CoreResult, CoreError> {
        let (tool, arguments) = request.into_parts();
        self.invoke(tool, arguments, context)
    }

    fn dispatch(
        &mut self,
        tool: &str,
        arguments: &Map<String, Value>,
        context: &ExecutionContext,
    ) -> Result<DispatchOutcome, CoreError> {
        match tool {
            "agent_profiles_list" => self.agent_profiles_list().map(DispatchOutcome::unchanged),
            "agent_connection_test" => self
                .agent_connection_test(arguments)
                .map(DispatchOutcome::unchanged),
            "agent_profile_save" => self
                .agent_profile_save(arguments)
                .map(DispatchOutcome::changed),
            "agent_profile_delete" => self
                .agent_profile_delete(arguments)
                .map(DispatchOutcome::changed),
            "agent_profile_duplicate" => self
                .agent_profile_duplicate(arguments)
                .map(DispatchOutcome::changed),
            "agent_profile_set_default" => self
                .agent_profile_set_default(arguments)
                .map(DispatchOutcome::changed),
            "agent_profile_presets" => self.agent_profile_presets().map(DispatchOutcome::unchanged),
            "agent_profile_from_preset" => self
                .agent_profile_from_preset(arguments)
                .map(DispatchOutcome::unchanged),
            "agent_profile_new" => self
                .agent_profile_new(arguments)
                .map(DispatchOutcome::unchanged),
            "agent_diagnostics_clear" => {
                self.agent_diagnostics_clear().map(DispatchOutcome::changed)
            }
            "agent_conversation_restore" => self
                .agent_conversation_restore()
                .map(DispatchOutcome::unchanged),
            "agent_conversation_save" => self
                .agent_conversation_save(arguments)
                .map(DispatchOutcome::changed),
            "favorites_list" => self.favorites_list().map(DispatchOutcome::unchanged),
            "favorites_add" => self.favorites_add(arguments).map(|data| DispatchOutcome {
                changed: data.get("added").and_then(Value::as_bool).unwrap_or(false),
                data,
                idempotent_replay: false,
            }),
            "favorites_remove" => self
                .favorites_remove(arguments)
                .map(|data| DispatchOutcome {
                    changed: data
                        .get("removed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    data,
                    idempotent_replay: false,
                }),
            "agent_working_directory_resolve" => self
                .agent_working_directory_resolve(arguments)
                .map(DispatchOutcome::unchanged),
            "agent_session_start" => self
                .agent_session_start(arguments, context)
                .map(DispatchOutcome::changed),
            "agent_session_prompt" => self
                .agent_session_prompt(arguments)
                .map(DispatchOutcome::changed),
            "agent_session_status" => self
                .agent_session_status(arguments)
                .map(DispatchOutcome::unchanged),
            "agent_session_events" => self
                .agent_session_events(arguments)
                .map(DispatchOutcome::after_event_drain),
            "agent_session_wait" => self
                .agent_session_wait(arguments)
                .map(DispatchOutcome::after_event_drain),
            "agent_session_cancel" => self
                .agent_session_cancel(arguments)
                .map(DispatchOutcome::changed),
            "agent_session_permission" => self
                .agent_session_permission(arguments)
                .map(DispatchOutcome::changed),
            "agent_session_close" => self
                .agent_session_close(arguments)
                .map(DispatchOutcome::changed),
            "agent_run" => self.agent_run(arguments).map(DispatchOutcome::changed),
            "agent_diagnostics" => self.agent_diagnostics().map(DispatchOutcome::unchanged),
            "files_list" => self.files_list(arguments).map(DispatchOutcome::unchanged),
            "files_stat" => self.files_stat(arguments).map(DispatchOutcome::unchanged),
            "files_read_text" => self
                .files_read_text(arguments)
                .map(DispatchOutcome::unchanged),
            "files_create" => self.files_create(arguments).map(DispatchOutcome::changed),
            "files_open" => self.files_open(arguments).map(DispatchOutcome::changed),
            "tool_definitions" => self
                .tool_definitions(arguments)
                .map(DispatchOutcome::unchanged),
            "tool_catalog" => self.tool_catalog(arguments).map(DispatchOutcome::unchanged),
            "tool_invoke" => self.tool_invoke(arguments).map(DispatchOutcome::changed),
            "archive_list" | "archive_create" | "archive_extract" | "archive_status"
            | "archive_cancel" => self
                .archive
                .invoke(
                    tool,
                    arguments,
                    &context.trace_id,
                    context.idempotency_key.as_deref(),
                )
                .map(|(data, changed, idempotent_replay)| DispatchOutcome {
                    data,
                    changed,
                    idempotent_replay,
                }),
            "files_copy"
            | "files_move"
            | "files_delete"
            | "files_rename"
            | "files_operation_status"
            | "files_operation_cancel" => self
                .files
                .invoke(
                    tool,
                    arguments,
                    &context.trace_id,
                    context.idempotency_key.as_deref(),
                    context.confirmed,
                    context.deadline_unix_ms,
                )
                .map(|(data, changed, idempotent_replay)| DispatchOutcome {
                    data,
                    changed,
                    idempotent_replay,
                }),
            "search_status" | "search_rebuild" | "search_names" | "search_content"
            | "search_events" | "search_cancel" => self
                .search
                .invoke(
                    tool,
                    arguments,
                    &context.trace_id,
                    context.idempotency_key.as_deref(),
                    context.deadline_unix_ms,
                )
                .map(|(data, changed, idempotent_replay)| DispatchOutcome {
                    data,
                    changed,
                    idempotent_replay,
                }),
            "settings_get"
            | "settings_update"
            | "settings_reset"
            | "session_get"
            | "session_save"
            | "session_restore"
            | "navigation_resolve"
            | "window_state_get"
            | "window_state_update" => {
                self.settings
                    .invoke(tool, arguments)
                    .map(|(data, changed)| DispatchOutcome {
                        data,
                        changed,
                        idempotent_replay: false,
                    })
            }
            tool if tool.starts_with("git_")
                || tool.starts_with("svn_")
                || tool.starts_with("vcs_operation_") =>
            {
                self.vcs
                    .invoke(
                        tool,
                        arguments,
                        &context.trace_id,
                        context.idempotency_key.as_deref(),
                        context.confirmed,
                        context.deadline_unix_ms,
                    )
                    .map(|(data, changed, idempotent_replay)| DispatchOutcome {
                        data,
                        changed,
                        idempotent_replay,
                    })
            }
            "mindmap_content" => {
                crate::mindmap_capability::content(arguments).map(DispatchOutcome::unchanged)
            }
            "mindmap_import_inspect" => {
                crate::mindmap_capability::import_inspect(arguments).map(DispatchOutcome::unchanged)
            }
            "mindmap_import_convert" => {
                crate::mindmap_capability::import_convert(arguments).map(DispatchOutcome::changed)
            }
            "preview_inspect"
            | "document_providers_list"
            | "document_resolve"
            | "document_open"
            | "document_save"
            | "document_status"
            | "document_recover"
            | "document_close" => self
                .document
                .invoke(tool, arguments, context.confirmed)
                .map(|(data, changed)| DispatchOutcome {
                    data,
                    changed,
                    idempotent_replay: false,
                }),
            "updater_check" | "updater_download" | "updater_verify" | "updater_install"
            | "updater_status" | "updater_cancel" => self
                .updater
                .invoke(
                    tool,
                    arguments,
                    &context.trace_id,
                    context.idempotency_key.as_deref(),
                )
                .map(|(data, changed, idempotent_replay)| DispatchOutcome {
                    data,
                    changed,
                    idempotent_replay,
                }),
            "app_state" => self.app_state().map(DispatchOutcome::unchanged),
            _ => Err(CoreError::not_found(
                "unknown_tool",
                format!("unknown control tool: {tool}"),
            )),
        }
    }

    pub fn read_resource(
        &mut self,
        uri: &str,
        context: ExecutionContext,
    ) -> Result<(ResourceSpec, String), CoreError> {
        let resource = resource_specs()
            .into_iter()
            .find(|resource| resource.uri == uri)
            .ok_or_else(|| {
                CoreError::not_found("resource_not_found", format!("unknown resource: {uri}"))
            })?;
        let tool = resource_tool(uri).ok_or_else(|| {
            CoreError::not_found(
                "resource_not_found",
                format!("resource has no reader: {uri}"),
            )
        })?;
        let result = self.invoke(tool, json!({}), context)?;
        let text = serde_json::to_string_pretty(&result.data)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        Ok((resource, text))
    }

    fn agent_profiles_list(&self) -> Result<Value, CoreError> {
        self.agent_profile_snapshot_value(self.profiles.snapshot())
    }

    fn agent_profile_snapshot_value(
        &self,
        snapshot: crate::agent::AgentProfileSnapshot,
    ) -> Result<Value, CoreError> {
        let mut value = serde_json::to_value(snapshot)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        let capabilities = serde_json::to_value(agent_transport_capabilities())
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if let Some(object) = value.as_object_mut() {
            object.insert("transport_capabilities".to_string(), capabilities);
        }
        Ok(value)
    }

    fn agent_profile_save(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let profile = serde_json::from_value::<AgentProfile>(
            arguments
                .get("profile")
                .cloned()
                .ok_or_else(|| CoreError::invalid_args("profile is required"))?,
        )
        .map_err(|error| CoreError::invalid_args(format!("invalid profile: {error}")))?;
        let credential = arguments
            .get("credential")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(ToOwned::to_owned);
        let clear_credential = optional_bool(arguments, "clear_credential")?.unwrap_or(false);
        let snapshot = self
            .profiles
            .save_profile_with_credential(profile, credential, clear_credential)
            .map_err(|error| CoreError::new("agent_profile_save", error.to_string()))?;
        self.agent_profile_snapshot_value(snapshot)
    }

    fn agent_profile_delete(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let profile_id = required_string(arguments, "profile_id")?.to_string();
        let replacement_default_id =
            optional_string(arguments, "replacement_default_id")?.map(ToOwned::to_owned);
        let snapshot = self
            .profiles
            .delete_profile_with_replacement(profile_id, replacement_default_id)
            .map_err(|error| CoreError::new("agent_profile_delete", error.to_string()))?;
        self.agent_profile_snapshot_value(snapshot)
    }

    fn agent_profile_duplicate(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let profile_id = required_string(arguments, "profile_id")?.to_string();
        let snapshot = self
            .profiles
            .duplicate_profile(profile_id)
            .map_err(|error| CoreError::new("agent_profile_duplicate", error.to_string()))?;
        self.agent_profile_snapshot_value(snapshot)
    }

    fn agent_profile_set_default(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Value, CoreError> {
        let profile_id = required_string(arguments, "profile_id")?.to_string();
        let snapshot = self
            .profiles
            .set_default_profile(profile_id)
            .map_err(|error| CoreError::new("agent_profile_set_default", error.to_string()))?;
        self.agent_profile_snapshot_value(snapshot)
    }

    fn agent_profile_presets(&self) -> Result<Value, CoreError> {
        serde_json::to_value(agent_presets())
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn agent_profile_from_preset(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Value, CoreError> {
        let preset_id = required_string(arguments, "preset_id")?;
        let Some(mut profile) = preset_profile(preset_id, crate::agent::new_profile_id()) else {
            return Err(CoreError::not_found(
                "agent_preset_not_found",
                format!("unknown Agent preset: {preset_id}"),
            ));
        };
        let snapshot = self.profiles.snapshot();
        let base_name = profile.name.clone();
        let mut suffix = 2;
        while snapshot
            .profiles
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&profile.name))
        {
            profile.name = format!("{base_name} ({suffix})");
            suffix += 1;
        }
        serde_json::to_value(profile)
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn agent_profile_new(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let transport = serde_json::from_value::<AgentTransport>(Value::String(
            required_string(arguments, "transport")?.to_string(),
        ))
        .map_err(|_| CoreError::invalid_args("transport must be acp_stdio, acp_http, or cli"))?;
        let profile = AgentProfile {
            id: crate::agent::new_profile_id(),
            transport,
            permission: if transport == AgentTransport::Cli {
                crate::agent::PermissionPolicy::AgentManaged
            } else {
                crate::agent::PermissionPolicy::ReadOnly
            },
            ..AgentProfile::default()
        };
        serde_json::to_value(profile)
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn agent_connection_test(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let profile = match arguments.get("profile") {
            Some(Value::Null) | None => {
                self.select_profile(optional_string(arguments, "profile_id")?)?
            }
            Some(value) => serde_json::from_value::<AgentProfile>(value.clone())
                .map_err(|error| CoreError::invalid_args(format!("invalid profile: {error}")))?,
        };
        let credential = arguments
            .get("credential")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let result = test_agent_connection(profile, credential);
        Ok(json!({
            "success": result.success,
            "status": result.status,
            "message": result.message,
            "agent_name": result.agent_name,
            "agent_version": result.agent_version,
            "protocol_version": result.protocol_version,
            "capabilities": result.capabilities,
            "auth_methods": result.auth_methods,
            "elapsed_ms": result.elapsed_ms,
            "session_supported": result.session_supported,
            "profile_save_supported": result.profile_save_supported,
        }))
    }

    fn agent_diagnostics_clear(&self) -> Result<Value, CoreError> {
        clear_agent_diagnostics()
            .map_err(|error| CoreError::new("agent_diagnostics_clear", error))?;
        self.agent_diagnostics()
    }

    fn agent_conversation_path(&self) -> PathBuf {
        self.agent_session_path
            .clone()
            .unwrap_or_else(agent_session_path)
    }

    fn agent_conversation_restore(&self) -> Result<Value, CoreError> {
        serde_json::to_value(load_agent_sessions_at(&self.agent_conversation_path()))
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn agent_conversation_save(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let conversation = serde_json::from_value::<crate::agent::AgentConversation>(
            arguments
                .get("conversation")
                .cloned()
                .ok_or_else(|| CoreError::invalid_args("conversation is required"))?,
        )
        .map_err(|error| CoreError::invalid_args(format!("invalid conversation: {error}")))?;
        let path = self.agent_conversation_path();
        let mut store = load_agent_sessions_at(&path).store;
        store.active_conversation_id = Some(conversation.id.clone());
        if let Some(existing) = store
            .conversations
            .iter_mut()
            .find(|existing| existing.id == conversation.id)
        {
            *existing = conversation;
        } else {
            store.conversations.push(conversation);
        }
        let store = save_agent_sessions_at(&path, store)
            .map_err(|error| CoreError::new("agent_conversation_save", error))?;
        serde_json::to_value(store)
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn resolved_favorites_path(&self) -> Result<PathBuf, CoreError> {
        self.favorites_path
            .clone()
            .or_else(favorites_path)
            .ok_or_else(|| CoreError::new("favorites_path", "favorites storage is unavailable"))
    }

    fn favorites_list(&self) -> Result<Value, CoreError> {
        let path = self.resolved_favorites_path()?;
        let entries = load_favorites_at(&path).unwrap_or_default();
        Ok(json!({ "entries": entries }))
    }

    fn favorites_add(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = PathBuf::from(required_string(arguments, "path")?);
        let name = optional_string(arguments, "name")?.unwrap_or_default();
        let is_directory = optional_bool(arguments, "is_directory")?.unwrap_or(false);
        let storage = self.resolved_favorites_path()?;
        let added = add_favorite_at(&storage, &path, name, is_directory)
            .map_err(|error| CoreError::new("favorites_add", error))?;
        let entries = load_favorites_at(&storage).unwrap_or_default();
        Ok(json!({ "added": added, "entries": entries }))
    }

    fn favorites_remove(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = PathBuf::from(required_string(arguments, "path")?);
        let storage = self.resolved_favorites_path()?;
        let removed = remove_favorite_at(&storage, &path)
            .map_err(|error| CoreError::new("favorites_remove", error))?;
        let entries = load_favorites_at(&storage).unwrap_or_default();
        Ok(json!({ "removed": removed, "entries": entries }))
    }

    fn agent_working_directory_resolve(
        &self,
        arguments: &Map<String, Value>,
    ) -> Result<Value, CoreError> {
        let profile = self.select_profile(optional_string(arguments, "profile_id")?)?;
        let primary_path = required_string(arguments, "primary_path")?;
        let selected_working_directory =
            optional_string(arguments, "selected_working_directory")?.map(PathBuf::from);
        let resolution = resolve_profile_working_directory(
            &profile,
            Path::new(primary_path),
            selected_working_directory.as_deref(),
        );
        serde_json::to_value(resolution)
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn agent_session_start(
        &mut self,
        arguments: &Map<String, Value>,
        execution: &ExecutionContext,
    ) -> Result<Value, CoreError> {
        let profile = self.select_profile(optional_string(arguments, "profile_id")?)?;
        ensure_profile_can_start_session(&profile)?;
        let mut requested_working_directory =
            optional_string(arguments, "working_directory")?.map(PathBuf::from);
        let context_paths = string_array(arguments, "context_paths")?;
        if requested_working_directory.is_none()
            && context_paths.is_empty()
            && !matches!(&profile.working_directory, WorkingDirectoryPolicy::Ask)
        {
            requested_working_directory = Some(
                std::env::current_dir()
                    .map_err(|error| CoreError::new("cwd", error.to_string()))?,
            );
        }
        let resolution = resolve_working_directory_for_context(
            &profile,
            &context_paths,
            requested_working_directory.as_deref(),
        );
        if resolution.status != AgentWorkingDirectoryStatus::Ready {
            return Err(CoreError::invalid_args(
                resolution
                    .message
                    .unwrap_or_else(|| "Agent 工作目录不可用".to_string()),
            )
            .with_details(json!({
                "status": resolution.status,
                "policy": resolution.policy,
            })));
        }
        let working_directory = resolution
            .path
            .ok_or_else(|| CoreError::invalid_args("Agent 工作目录解析失败"))?;
        let restored_messages = optional_agent_messages(arguments, "restored_messages")?;
        let runtime = AgentRuntime::start(
            profile.clone(),
            working_directory.clone(),
            context_paths.clone(),
            restored_messages,
        )
        .map_err(|error| CoreError::new("agent_start", error.to_string()))?;
        let session_id = new_agent_conversation_id();
        let snapshot = runtime.snapshot();
        self.sessions.insert(
            session_id.clone(),
            CoreSession {
                runtime,
                profile_id: profile.id.clone(),
                working_directory: working_directory.clone(),
                context_paths: context_paths.clone(),
                actor: execution.actor.clone(),
                trace_id: execution.trace_id.clone(),
            },
        );
        Ok(json!({
            "session_id": session_id,
            "profile_id": profile.id,
            "profile_name": profile.name,
            "working_directory": working_directory,
            "context_paths": context_paths,
            "snapshot": snapshot,
        }))
    }

    fn agent_session_prompt(&mut self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let prompt = required_string(arguments, "prompt")?;
        if prompt.trim().is_empty() {
            return Err(CoreError::invalid_args("prompt must not be empty"));
        }
        let context_paths = match optional_string_array(arguments, "context_paths")? {
            Some(paths) => paths,
            None => self.session(session_id)?.context_paths.clone(),
        };
        let wait_ready_ms =
            optional_u64(arguments, "wait_ready_ms")?.unwrap_or(DEFAULT_READY_TIMEOUT_MS);
        let session = self.session(session_id)?;
        let runtime = session.runtime.clone();
        ensure_ready(&runtime, wait_ready_ms)?;
        runtime
            .send_prompt(prompt.to_string(), context_paths)
            .map_err(|error| CoreError::new("agent_prompt", error.to_string()))?;
        thread::sleep(Duration::from_millis(80));
        Ok(json!({
            "session_id": session_id,
            "sent": true,
            "snapshot": runtime.snapshot(),
        }))
    }

    fn agent_session_status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let session = self.session(session_id)?;
        Ok(json!({
            "session_id": session_id,
            "profile_id": session.profile_id,
            "working_directory": session.working_directory,
            "context_paths": session.context_paths,
            "actor": session.actor,
            "trace_id": session.trace_id,
            "snapshot": session.runtime.snapshot(),
        }))
    }

    fn agent_session_events(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let session = self.session(session_id)?;
        let events = session.runtime.drain_events();
        Ok(json!({
            "session_id": session_id,
            "events": events,
            "snapshot": session.runtime.snapshot(),
        }))
    }

    fn agent_session_wait(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let timeout_ms = optional_u64(arguments, "timeout_ms")?
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
            .min(MAX_WAIT_TIMEOUT_MS);
        let session = self.session(session_id)?;
        let snapshot = wait_for_terminal(&session.runtime, timeout_ms)?;
        let events = session.runtime.drain_events();
        Ok(json!({
            "session_id": session_id,
            "snapshot": snapshot,
            "events": events,
        }))
    }

    fn agent_session_cancel(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let session = self.session(session_id)?;
        session
            .runtime
            .cancel()
            .map_err(|error| CoreError::new("agent_cancel", error.to_string()))?;
        Ok(json!({
            "session_id": session_id,
            "cancel_requested": true,
            "snapshot": session.runtime.snapshot(),
        }))
    }

    fn agent_session_permission(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let request_id = required_string(arguments, "request_id")?;
        let decision_text = required_string(arguments, "decision")?;
        let decision = match decision_text {
            "allow_once" => AgentPermissionDecision::AllowOnce,
            "allow_task" => AgentPermissionDecision::AllowTask,
            "reject_once" => AgentPermissionDecision::RejectOnce,
            "reject_always" => AgentPermissionDecision::RejectAlways,
            "cancel" => AgentPermissionDecision::Cancel,
            other => {
                return Err(CoreError::invalid_args(format!(
                    "decision must be allow_once, allow_task, reject_once, reject_always, or cancel; got {other}"
                )));
            }
        };
        let session = self.session(session_id)?;
        session
            .runtime
            .respond_permission(request_id.to_string(), decision)
            .map_err(|error| CoreError::new("agent_permission", error.to_string()))?;
        Ok(json!({
            "session_id": session_id,
            "request_id": request_id,
            "decision": decision_text,
            "snapshot": session.runtime.snapshot(),
        }))
    }

    fn agent_session_close(&mut self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let session_id = required_string(arguments, "session_id")?;
        let Some(session) = self.sessions.remove(session_id) else {
            return Err(session_not_found(session_id));
        };
        session.runtime.shutdown();
        let closed = wait_for_closed(&session.runtime, CLOSE_TIMEOUT_MS);
        Ok(json!({
            "session_id": session_id,
            "closed": closed,
            "snapshot": session.runtime.snapshot(),
        }))
    }

    fn agent_run(&mut self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let profile = self.select_profile(optional_string(arguments, "profile_id")?)?;
        ensure_profile_can_start_session(&profile)?;
        let mut requested_working_directory =
            optional_string(arguments, "working_directory")?.map(PathBuf::from);
        let context_paths = string_array(arguments, "context_paths")?;
        if requested_working_directory.is_none()
            && context_paths.is_empty()
            && !matches!(&profile.working_directory, WorkingDirectoryPolicy::Ask)
        {
            requested_working_directory = Some(
                std::env::current_dir()
                    .map_err(|error| CoreError::new("cwd", error.to_string()))?,
            );
        }
        let resolution = resolve_working_directory_for_context(
            &profile,
            &context_paths,
            requested_working_directory.as_deref(),
        );
        if resolution.status != AgentWorkingDirectoryStatus::Ready {
            return Err(CoreError::invalid_args(
                resolution
                    .message
                    .unwrap_or_else(|| "Agent 工作目录不可用".to_string()),
            )
            .with_details(json!({
                "status": resolution.status,
                "policy": resolution.policy,
            })));
        }
        let working_directory = resolution
            .path
            .ok_or_else(|| CoreError::invalid_args("Agent 工作目录解析失败"))?;
        let prompt = required_string(arguments, "prompt")?;
        if prompt.trim().is_empty() {
            return Err(CoreError::invalid_args("prompt must not be empty"));
        }
        let timeout_ms = optional_u64(arguments, "timeout_ms")?
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
            .min(MAX_WAIT_TIMEOUT_MS);
        let session_id = new_agent_conversation_id();
        let runtime = Arc::new(
            AgentRuntime::start(
                profile.clone(),
                working_directory.clone(),
                context_paths.clone(),
                Vec::new(),
            )
            .map_err(|error| CoreError::new("agent_start", error.to_string()))?,
        );

        let result = (|| {
            ensure_ready(&runtime, timeout_ms.clamp(1_000, DEFAULT_READY_TIMEOUT_MS))?;
            runtime
                .send_prompt(prompt.to_string(), context_paths.clone())
                .map_err(|error| CoreError::new("agent_prompt", error.to_string()))?;
            let snapshot = wait_for_terminal(&runtime, timeout_ms)?;
            let events = runtime.drain_events();
            if snapshot.state == AgentRuntimeState::Failed {
                return Err(CoreError::new(
                    "agent_failed",
                    snapshot
                        .error
                        .clone()
                        .unwrap_or_else(|| "agent run failed".to_string()),
                )
                .with_details(json!({
                    "session_id": session_id,
                    "snapshot": snapshot,
                    "events": events,
                })));
            }
            Ok((snapshot, events))
        })();

        runtime.shutdown();
        let closed = wait_for_closed(&runtime, CLOSE_TIMEOUT_MS);
        match result {
            Ok((mut snapshot, events)) => {
                snapshot.closed = closed;
                Ok(json!({
                    "session_id": session_id,
                    "profile_id": profile.id,
                    "working_directory": working_directory,
                    "context_paths": context_paths,
                    "snapshot": snapshot,
                    "events": events,
                }))
            }
            Err(error) => Err(error),
        }
    }

    fn agent_diagnostics(&self) -> Result<Value, CoreError> {
        serde_json::to_value(diagnose_agents())
            .map_err(|error| CoreError::new("serialization", error.to_string()))
    }

    fn files_list(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = match optional_string(arguments, "path")? {
            Some(path) => PathBuf::from(path),
            None => {
                std::env::current_dir().map_err(|error| CoreError::new("cwd", error.to_string()))?
            }
        };
        let sort = SortSpec {
            key: match optional_string(arguments, "sort_by")?.unwrap_or("name") {
                "name" => SortKey::Name,
                "modified" => SortKey::Modified,
                "kind" => SortKey::Kind,
                "size" => SortKey::Size,
                other => {
                    return Err(CoreError::invalid_args(format!(
                        "sort_by must be name, modified, kind, or size; got {other}"
                    )));
                }
            },
            ascending: optional_bool(arguments, "ascending")?.unwrap_or(true),
        };
        let snapshot =
            load_directory(&path, sort).map_err(|error| CoreError::new("files_list", error))?;
        let vcs = crate::vcs::load_vcs_snapshot(&snapshot.path);
        let mut entries = snapshot.entries;
        crate::vcs::apply_statuses(&mut entries, &snapshot.path, &vcs);
        let entries = entries.iter().map(file_entry_value).collect::<Vec<_>>();
        Ok(json!({
            "path": snapshot.path,
            "entries": entries,
            "skipped": snapshot.skipped,
            "git_available": vcs.git_available(),
            "svn_available": vcs.svn_available(),
        }))
    }

    fn files_stat(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = PathBuf::from(required_string(arguments, "path")?);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| CoreError::new("files_stat", error.to_string()))?;
        Ok(json!({
            "path": path,
            "exists": true,
            "is_file": metadata.is_file(),
            "is_dir": metadata.is_dir(),
            "is_symlink": metadata.file_type().is_symlink(),
            "len": metadata.len(),
            "readonly": metadata.permissions().readonly(),
            "modified_unix_ms": metadata.modified().ok().and_then(system_time_ms),
        }))
    }

    fn files_read_text(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = PathBuf::from(required_string(arguments, "path")?);
        let max_bytes = optional_u64(arguments, "max_bytes")?
            .unwrap_or(DEFAULT_MAX_READ_BYTES)
            .min(MAX_READ_BYTES);
        let truncate = optional_bool(arguments, "truncate")?.unwrap_or(false);
        let metadata = fs::metadata(&path)
            .map_err(|error| CoreError::new("files_read_text", error.to_string()))?;
        if !metadata.is_file() {
            return Err(CoreError::new(
                "not_a_file",
                format!("{} is not a regular file", path.display()),
            ));
        }
        let file = fs::File::open(&path)
            .map_err(|error| CoreError::new("files_read_text", error.to_string()))?;
        let read_limit = max_bytes.saturating_add(1);
        let mut bytes = Vec::new();
        file.take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(|error| CoreError::new("files_read_text", error.to_string()))?;
        let exceeded = bytes.len() as u64 > max_bytes;
        if exceeded {
            if !truncate {
                return Err(CoreError::new(
                    "file_too_large",
                    format!(
                        "{} is larger than the {} byte read limit",
                        path.display(),
                        max_bytes
                    ),
                )
                .with_details(json!({
                    "path": path,
                    "len": metadata.len(),
                    "max_bytes": max_bytes,
                })));
            }
            bytes.truncate(max_bytes as usize);
            while std::str::from_utf8(&bytes).is_err() && !bytes.is_empty() {
                bytes.pop();
            }
        }
        let text = String::from_utf8(bytes).map_err(|_| {
            CoreError::new(
                "not_utf8",
                format!("{} does not contain valid UTF-8 text", path.display()),
            )
        })?;
        Ok(json!({
            "path": path,
            "text": text,
            "truncated": exceeded,
            "bytes_read": text.len(),
            "len": metadata.len(),
        }))
    }

    fn files_create(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let parent = PathBuf::from(required_string(arguments, "parent")?);
        let name = required_string(arguments, "name")?;
        validate_name(name).map_err(CoreError::invalid_args)?;
        let kind = required_string(arguments, "kind")?;
        let path = match kind {
            "file" => {
                create_file(&parent, name).map_err(|error| CoreError::new("files_create", error))?
            }
            "directory" => create_folder(&parent, name)
                .map_err(|error| CoreError::new("files_create", error))?,
            other => {
                return Err(CoreError::invalid_args(format!(
                    "kind must be file or directory; got {other}"
                )));
            }
        };
        Ok(json!({ "path": path, "kind": kind }))
    }

    fn files_open(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = PathBuf::from(required_string(arguments, "path")?);
        open_file(&path).map_err(|error| CoreError::new("files_open", error))?;
        Ok(json!({ "path": path, "opened": true }))
    }

    fn tool_definitions(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let platform =
            ToolPlatform::parse(optional_string(arguments, "platform")?.unwrap_or("any"));
        let definitions = builtin_tool_definitions(platform)
            .iter()
            .map(tool_definition_value)
            .collect::<Vec<_>>();
        Ok(json!({ "platform": platform.as_str(), "tools": definitions }))
    }

    fn tool_catalog(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let platform = ContextPlatform::parse(required_string(arguments, "platform")?);
        let role = parse_tool_role(required_string(arguments, "role")?)?;
        let working_directory = required_string(arguments, "working_directory")?;
        let targets = parse_tool_targets(arguments, working_directory)?;
        let catalog = parse_tool_catalog(
            arguments
                .get("catalog")
                .ok_or_else(|| CoreError::invalid_args("catalog is required"))?,
        )?;
        let policy = parse_tool_policy(
            arguments
                .get("policy")
                .ok_or_else(|| CoreError::invalid_args("policy is required"))?,
        )?;
        let definitions = builtin_tool_definitions(ToolPlatform::from_context(platform));
        let tools = available_tools(platform, &definitions, &catalog, &policy, &targets, role)
            .into_iter()
            .map(|definition| {
                json!({
                    "tool_id": definition.tool_id,
                    "display_name": definition.display_name,
                    "description": definition.description,
                    "role": role.as_str(),
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "status": "ready", "tools": tools }))
    }

    fn tool_invoke(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let platform = ContextPlatform::parse(required_string(arguments, "platform")?);
        let tool_id = required_string(arguments, "tool_id")?;
        let role = parse_tool_role(required_string(arguments, "role")?)?;
        let working_directory = required_string(arguments, "working_directory")?;
        let targets = parse_tool_targets(arguments, working_directory)?;
        let resolved_executable = required_string(arguments, "resolved_executable")?;
        let repository_root = optional_string(arguments, "repository_root")?;
        let definition = builtin_tool_definitions(ToolPlatform::from_context(platform))
            .into_iter()
            .find(|definition| definition.tool_id.eq_ignore_ascii_case(tool_id))
            .ok_or_else(|| {
                CoreError::not_found("tool_not_found", format!("unknown tool: {tool_id}"))
            })?;
        if definition.launch_kind == ToolLaunchKind::KiteInternal {
            return Err(CoreError::invalid_args(format!(
                "Kite internal tool must be dispatched by the shell: {tool_id}"
            )));
        }
        let invocation = build_tool_invocation(&definition, role, &targets, repository_root)
            .map_err(CoreError::invalid_args)?;
        let mut command = Command::new(resolved_executable);
        command.args(&invocation.arguments);
        if let Some(directory) = invocation.working_directory {
            command.current_dir(directory);
        }
        let child = command.spawn().map_err(|error| {
            CoreError::new(
                "tool_launch_failed",
                format!("failed to launch {}: {error}", definition.display_name),
            )
        })?;
        let warning = self
            .record_tool_recent(&definition.tool_id)
            .err()
            .map(|error| error.to_string());
        Ok(json!({
            "tool_id": definition.tool_id,
            "pid": child.id(),
            "launched": true,
            "warning": warning,
        }))
    }

    fn record_tool_recent(&self, tool_id: &str) -> Result<(), CoreError> {
        let (data, _) = self.settings.invoke("settings_get", &Map::new())?;
        let settings = data
            .get("settings")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                CoreError::new("settings_invalid", "settings document is unavailable")
            })?;
        let revision = settings
            .get("revision")
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::new("settings_invalid", "settings revision is missing"))?;
        let tools = settings
            .get("tools")
            .ok_or_else(|| CoreError::new("settings_invalid", "tools settings are missing"))?;
        let mut policy = parse_tool_policy(tools)?;
        policy.record_recent(tool_id);
        let patch = json!({
            "tools": {
                "pinned": policy.pinned_tool_ids,
                "hidden": policy.hidden_tool_ids,
                "order": policy.user_order,
                "recent": policy.recent_tool_ids,
            }
        });
        let mut update = Map::new();
        update.insert("expected_revision".to_string(), json!(revision));
        update.insert("mode".to_string(), json!("merge"));
        update.insert("settings".to_string(), patch);
        self.settings.invoke("settings_update", &update).map(|_| ())
    }

    fn app_state(&self) -> Result<Value, CoreError> {
        let preferences = load_ui_preferences();
        Ok(json!({
            "session": load_session(),
            "ui_preferences": {
                "restore_session": preferences.restore_session,
                "appearance": preferences.appearance,
                "sidebar_visible": preferences.sidebar_visible,
                "preview_visible": preferences.preview_visible,
                "column_details_visible": preferences.column_details_visible,
                "date_column_visible": preferences.date_column_visible,
                "kind_column_visible": preferences.kind_column_visible,
                "size_column_visible": preferences.size_column_visible,
                "column_width": preferences.column_width,
                "git_auto_fetch": preferences.git_auto_fetch,
                "git_auto_fetch_minutes": preferences.git_auto_fetch_minutes,
                "default_column_rule": preferences.default_column_rule,
                "column_rules": preferences.column_rules,
                "git_branch_favorites": preferences.git_branch_favorites,
                "git_protected_patterns": preferences.git_protected_patterns,
            }
        }))
    }

    fn select_profile(&self, profile_id: Option<&str>) -> Result<AgentProfile, CoreError> {
        if let Some(profile_id) = profile_id {
            return self
                .profiles
                .get_profile(profile_id.to_string())
                .map_err(|error| CoreError::new("profile_store", error.to_string()))?
                .ok_or_else(|| {
                    CoreError::new(
                        "profile_not_found",
                        format!("profile not found: {profile_id}"),
                    )
                });
        }
        let snapshot = self.profiles.snapshot();
        snapshot.default_profile().cloned().ok_or_else(|| {
            CoreError::new(
                "profile_not_configured",
                "no runnable ACP / JSON-RPC stdio Agent profile is configured",
            )
            .with_recovery("Open Agent settings and save an ACP / JSON-RPC stdio profile.")
        })
    }

    pub fn session_snapshot(&self, session_id: &str) -> Result<AgentRuntimeSnapshot, CoreError> {
        Ok(self.session(session_id)?.runtime.snapshot())
    }

    fn session(&self, session_id: &str) -> Result<&CoreSession, CoreError> {
        self.sessions
            .get(session_id)
            .ok_or_else(|| session_not_found(session_id))
    }
}

#[derive(Clone)]
pub struct CoreClient {
    api: Arc<Mutex<CoreApi>>,
    context: ExecutionContext,
}

impl fmt::Debug for CoreClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("CoreClient").finish_non_exhaustive()
    }
}

impl Default for CoreClient {
    fn default() -> Self {
        Self::new()
    }
}

impl CoreClient {
    pub fn new() -> Self {
        Self {
            api: Arc::new(Mutex::new(CoreApi::new())),
            context: ExecutionContext {
                confirmed: true,
                ..ExecutionContext::default()
            },
        }
    }

    pub fn with_context(context: ExecutionContext) -> Self {
        Self {
            api: Arc::new(Mutex::new(CoreApi::new())),
            context,
        }
    }

    pub fn invoke(&self, tool: &str, arguments: Value) -> Result<CoreResult, CoreError> {
        self.invoke_with_context(tool, arguments, self.context.clone())
    }

    /// Invoke a registry tool with a caller-supplied execution context while
    /// retaining the client's shared capability registries.
    ///
    /// This is the bridge used by native shells that submit protocol-shaped
    /// capability payloads instead of rebuilding domain-specific state machines.
    pub fn invoke_with_context(
        &self,
        tool: &str,
        arguments: Value,
        context: ExecutionContext,
    ) -> Result<CoreResult, CoreError> {
        let mut api = self.api.lock().map_err(|_| {
            CoreError::new("core_client_poisoned", "Core API client lock is poisoned")
        })?;
        api.invoke(tool, arguments, context)
    }

    pub fn invoke_request(&self, request: CoreRequest) -> Result<CoreResult, CoreError> {
        self.invoke_request_with_context(request, self.context.clone())
    }

    /// Invoke a typed request with a caller-supplied execution context while
    /// retaining the client's shared CoreApi state and capability registries.
    pub fn invoke_request_with_context(
        &self,
        request: CoreRequest,
        context: ExecutionContext,
    ) -> Result<CoreResult, CoreError> {
        let mut api = self.api.lock().map_err(|_| {
            CoreError::new("core_client_poisoned", "Core API client lock is poisoned")
        })?;
        api.invoke_request(request, context)
    }

    pub fn session_snapshot(&self, session_id: &str) -> Result<AgentRuntimeSnapshot, CoreError> {
        let api = self.api.lock().map_err(|_| {
            CoreError::new("core_client_poisoned", "Core API client lock is poisoned")
        })?;
        api.session_snapshot(session_id)
    }
}

/// Return the versioned registry consumed by the CLI, MCP, and UI adapters.
///
/// The snapshot is intentionally independent of the package version so routine
/// releases do not invalidate the contract. Capability or schema changes must
/// update `CORE_API_CONTRACT_VERSION` and the committed snapshot.
pub fn contract_snapshot() -> Value {
    json!({
        "schemaVersion": CORE_API_CONTRACT_VERSION,
        "tools": tool_specs(),
    })
}

pub fn tool_specs() -> Vec<ToolSpec> {
    let mut specs = vec![
        spec(
            "agent_profiles_list",
            "List Agent profiles, the runnable default, and the shared transport capability matrix.",
            schema(json!({}), &[]),
            true,
            false,
            false,
        ),
        spec(
            "agent_connection_test",
            "Probe a saved or draft profile without starting a prompt. A successful result may be diagnostic-only when session_supported is false.",
            schema(
                json!({
                    "profile_id": { "type": "string", "description": "Saved profile id; uses the default when profile is omitted." },
                    "profile": { "type": "object", "description": "Unsaved profile draft." },
                    "credential": { "type": "string", "description": "Ephemeral credential used only for this probe." }
                }),
                &[],
            ),
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "agent_profile_save",
            "Create or update an Agent profile and optionally persist or clear its system credential.",
            schema(
                json!({
                    "profile": { "type": "object" },
                    "credential": { "type": ["string", "null"] },
                    "clear_credential": { "type": "boolean" }
                }),
                &["profile"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "agent_profile_delete",
            "Delete an Agent profile, optionally selecting a replacement default.",
            schema(
                json!({
                    "profile_id": { "type": "string" },
                    "replacement_default_id": { "type": ["string", "null"] }
                }),
                &["profile_id"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "agent_profile_duplicate",
            "Duplicate an Agent profile without copying its credential.",
            schema(
                json!({ "profile_id": { "type": "string" } }),
                &["profile_id"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "agent_profile_set_default",
            "Select a runnable Agent profile as the default.",
            schema(
                json!({ "profile_id": { "type": "string" } }),
                &["profile_id"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec(
            "agent_profile_presets",
            "List the canonical Agent profile presets and their installation metadata.",
            schema(json!({}), &[]),
            true,
            false,
            false,
        ),
        spec(
            "agent_profile_from_preset",
            "Build an unsaved Agent profile draft from a canonical preset with a unique name.",
            schema(json!({ "preset_id": { "type": "string" } }), &["preset_id"]),
            true,
            false,
            false,
        ),
        spec(
            "agent_profile_new",
            "Build an empty unsaved Agent profile draft for a transport.",
            schema(
                json!({ "transport": { "type": "string", "enum": ["acp_stdio", "acp_http", "cli"] } }),
                &["transport"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "agent_diagnostics_clear",
            "Clear persisted Agent diagnostic records and return the refreshed diagnostics snapshot.",
            schema(json!({}), &[]),
            false,
            true,
            false,
            true,
        ),
        spec(
            "agent_conversation_restore",
            "Restore persisted Agent conversation history and display state.",
            schema(json!({}), &[]),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "agent_conversation_save",
            "Persist one Agent conversation and mark it active.",
            schema(
                json!({ "conversation": { "type": "object" } }),
                &["conversation"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "favorites_list",
            "List persisted file and directory favorites.",
            schema(json!({}), &[]),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "favorites_add",
            "Add a path to the canonical favorites store.",
            schema(
                json!({
                    "path": { "type": "string" },
                    "name": { "type": "string" },
                    "is_directory": { "type": "boolean" }
                }),
                &["path"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "favorites_remove",
            "Remove a path from the canonical favorites store.",
            schema(json!({ "path": { "type": "string" } }), &["path"]),
            false,
            false,
            false,
            true,
        ),
        spec(
            "agent_working_directory_resolve",
            "Resolve a profile's WorkingDirectoryPolicy for a primary path without starting an Agent.",
            schema(
                json!({
                    "profile_id": { "type": "string" },
                    "primary_path": { "type": "string" },
                    "selected_working_directory": { "type": "string" }
                }),
                &["primary_path"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "agent_session_start",
            "Start a persistent ACP stdio Agent session. Connection-test-only transports return unsupported_transport.",
            schema(
                json!({
                    "profile_id": { "type": "string" },
                    "working_directory": { "type": "string" },
                    "context_paths": { "type": "array", "items": { "type": "string" } }
                }),
                &[],
            ),
            false,
            false,
            true,
        ),
        spec(
            "agent_session_prompt",
            "Wait for an Agent session to become ready, then send a prompt and optional context paths.",
            schema(
                json!({
                    "session_id": { "type": "string" },
                    "prompt": { "type": "string" },
                    "context_paths": { "type": "array", "items": { "type": "string" } },
                    "wait_ready_ms": { "type": "integer", "minimum": 1 }
                }),
                &["session_id", "prompt"],
            ),
            false,
            false,
            true,
        ),
        spec(
            "agent_session_status",
            "Read the current Agent runtime snapshot and session metadata.",
            schema(
                json!({ "session_id": { "type": "string" } }),
                &["session_id"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "agent_session_events",
            "Drain incremental Agent events since the previous poll.",
            schema(
                json!({ "session_id": { "type": "string" } }),
                &["session_id"],
            ),
            false,
            false,
            false,
        ),
        spec(
            "agent_session_wait",
            "Wait for an Agent session to reach a terminal state and return the remaining events.",
            schema(
                json!({
                    "session_id": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 1 }
                }),
                &["session_id"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "agent_session_cancel",
            "Request cancellation of the active Agent prompt.",
            schema(
                json!({ "session_id": { "type": "string" } }),
                &["session_id"],
            ),
            false,
            true,
            false,
        ),
        spec(
            "agent_session_permission",
            "Respond to an Agent permission request with allow_once, allow_task, reject_once, reject_always, or cancel.",
            schema(
                json!({
                    "session_id": { "type": "string" },
                    "request_id": { "type": "string" },
                    "decision": { "type": "string", "enum": ["allow_once", "allow_task", "reject_once", "reject_always", "cancel"] }
                }),
                &["session_id", "request_id", "decision"],
            ),
            false,
            true,
            true,
        ),
        spec(
            "agent_session_close",
            "Close an Agent session and terminate its complete child process tree.",
            schema(
                json!({ "session_id": { "type": "string" } }),
                &["session_id"],
            ),
            false,
            true,
            false,
        ),
        spec(
            "agent_run",
            "Start, prompt, wait for completion, and close an Agent session in one call. Best for CLI end-to-end debugging.",
            schema(
                json!({
                    "profile_id": { "type": "string" },
                    "working_directory": { "type": "string" },
                    "context_paths": { "type": "array", "items": { "type": "string" } },
                    "prompt": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 1 }
                }),
                &["prompt"],
            ),
            false,
            false,
            true,
        ),
        spec(
            "agent_diagnostics",
            "Return profile installation state, redacted recent logs, and Agent diagnostic records.",
            schema(json!({}), &[]),
            true,
            false,
            false,
        ),
        spec(
            "files_list",
            "List a directory using the same core reader as the Kite file browser.",
            schema(
                json!({
                    "path": { "type": "string" },
                    "sort_by": { "type": "string", "enum": ["name", "modified", "kind", "size"] },
                    "ascending": { "type": "boolean" }
                }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec(
            "files_stat",
            "Read filesystem metadata for one path.",
            schema(json!({ "path": { "type": "string" } }), &["path"]),
            true,
            false,
            false,
        ),
        spec(
            "files_read_text",
            "Read a bounded UTF-8 text file for Agent context or binary-free diagnostics.",
            schema(
                json!({
                    "path": { "type": "string" },
                    "max_bytes": { "type": "integer", "minimum": 1 },
                    "truncate": { "type": "boolean" }
                }),
                &["path"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "files_create",
            "Create one file or directory under an existing parent after validating its name.",
            schema(
                json!({
                    "parent": { "type": "string" },
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["file", "directory"] }
                }),
                &["parent", "name", "kind"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "files_open",
            "Open a regular file or directory with the platform default application.",
            schema(json!({ "path": { "type": "string" } }), &["path"]),
            false,
            false,
            true,
            true,
        ),
        spec(
            "tool_definitions",
            "List canonical tool definitions for one platform.",
            schema(
                json!({ "platform": { "type": ["string", "null"], "enum": ["windows", "macos", "any", null] } }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec(
            "tool_catalog",
            "Match discovered tools to canonical definitions, role, target set, and policy.",
            schema(
                json!({
                    "platform": { "type": "string", "enum": ["windows", "macos", "other"] },
                    "role": { "type": "string", "enum": ["open", "compare", "merge", "execute"] },
                    "targets": { "type": "array", "items": { "type": "object" } },
                    "working_directory": { "type": "string" },
                    "catalog": { "type": "object" },
                    "policy": { "type": "object" }
                }),
                &[
                    "platform",
                    "role",
                    "targets",
                    "working_directory",
                    "catalog",
                    "policy",
                ],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "tool_invoke",
            "Launch an external tool using a resolved executable and canonical argument recipe.",
            schema(
                json!({
                    "platform": { "type": "string", "enum": ["windows", "macos", "other"] },
                    "tool_id": { "type": "string" },
                    "role": { "type": "string", "enum": ["open", "compare", "merge", "execute"] },
                    "targets": { "type": "array", "items": { "type": "object" } },
                    "working_directory": { "type": "string" },
                    "resolved_executable": { "type": "string" },
                    "repository_root": { "type": ["string", "null"] }
                }),
                &[
                    "platform",
                    "tool_id",
                    "role",
                    "targets",
                    "working_directory",
                    "resolved_executable",
                ],
            ),
            false,
            false,
            true,
            true,
        ),
        spec(
            "archive_list",
            "Inspect a ZIP or TAR.GZ archive after full path, link, collision, and limit validation.",
            schema(
                json!({
                    "source": { "type": "string" },
                    "format": { "type": ["string", "null"], "enum": ["zip", "tar_gz", null] },
                    "entry_path_prefix": { "type": ["string", "null"] },
                    "max_entries": { "type": ["integer", "null"], "minimum": 1, "maximum": 5000 },
                    "cursor": { "type": ["string", "null"] },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000 },
                    "operation_timeout_ms": { "type": ["integer", "null"], "minimum": 1, "maximum": 604800000 },
                    "limits": archive_limits_schema()
                }),
                &["source"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "archive_create",
            "Create a deterministic ZIP or TAR.GZ through a cancellable operation with staged publication.",
            schema(
                json!({
                    "sources": { "type": "array", "minItems": 1, "items": { "type": "string" } },
                    "destination_mode": { "type": ["string", "null"], "enum": ["auto", "exact", null] },
                    "destination": { "type": ["string", "null"] },
                    "format": { "type": "string", "enum": ["zip", "tar_gz"] },
                    "path_mode": { "type": ["string", "null"], "enum": ["basename", "common_parent", null] },
                    "include_hidden": { "type": ["boolean", "null"] },
                    "overwrite": { "type": ["string", "null"], "enum": ["fail", "replace", "unique", null] },
                    "preserve_times": { "type": ["boolean", "null"] },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000 },
                    "operation_timeout_ms": { "type": ["integer", "null"], "minimum": 1, "maximum": 604800000 },
                    "limits": archive_limits_schema()
                }),
                &["sources", "format"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "archive_extract",
            "Validate and extract a ZIP or TAR.GZ through a cancellable staged operation.",
            schema(
                json!({
                    "source": { "type": "string" },
                    "format": { "type": ["string", "null"], "enum": ["zip", "tar_gz", null] },
                    "destination_mode": { "type": "string", "enum": ["auto_folder", "explicit_directory"] },
                    "destination_directory": { "type": ["string", "null"] },
                    "overwrite": { "type": ["string", "null"], "enum": ["fail", "replace", "unique", null] },
                    "preserve_times": { "type": ["boolean", "null"] },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000 },
                    "operation_timeout_ms": { "type": ["integer", "null"], "minimum": 1, "maximum": 604800000 },
                    "limits": archive_limits_schema()
                }),
                &["source", "destination_mode"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec(
            "archive_status",
            "Read archive operation state, incremental events, partial results, and recovery information.",
            schema(
                json!({
                    "operation_id": { "type": "string" },
                    "after_event_seq": { "type": ["integer", "null"], "minimum": 0 },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000 },
                    "include_events": { "type": ["boolean", "null"] }
                }),
                &["operation_id"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "archive_cancel",
            "Request cancellation of an archive operation and wait for a safe checkpoint.",
            schema(
                json!({
                    "operation_id": { "type": "string" },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000 }
                }),
                &["operation_id"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "files_copy",
            "Copy files or directories into an existing destination through a cancellable files operation.",
            schema(
                json!({
                    "sources": { "type": "array", "minItems": 1, "items": { "type": "string", "minLength": 1 } },
                    "destination": { "type": "string", "minLength": 1 },
                    "working_directory": { "type": "string" },
                    "recursive": { "type": "boolean", "default": true },
                    "conflict_policy": { "type": "string", "enum": ["error", "unique", "replace"], "default": "unique" }
                }),
                &["sources", "destination"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "files_move",
            "Move files or directories into an existing destination through a cancellable files operation.",
            schema(
                json!({
                    "sources": { "type": "array", "minItems": 1, "items": { "type": "string", "minLength": 1 } },
                    "destination": { "type": "string", "minLength": 1 },
                    "working_directory": { "type": "string" },
                    "recursive": { "type": "boolean", "default": true },
                    "conflict_policy": { "type": "string", "enum": ["error", "unique", "replace"], "default": "unique" }
                }),
                &["sources", "destination"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "files_delete",
            "Delete files or directories to trash or permanently through a cancellable files operation.",
            schema(
                json!({
                    "paths": { "type": "array", "minItems": 1, "items": { "type": "string", "minLength": 1 } },
                    "working_directory": { "type": "string" },
                    "mode": { "type": "string", "enum": ["trash", "permanent"], "default": "trash" },
                    "recursive": { "type": "boolean", "default": true }
                }),
                &["paths"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "files_rename",
            "Rename one item in its existing parent directory and return the shared operation snapshot.",
            schema(
                json!({
                    "source": { "type": "string", "minLength": 1 },
                    "new_name": { "type": "string", "minLength": 1 },
                    "working_directory": { "type": "string" },
                    "conflict_policy": { "type": "string", "enum": ["error", "unique", "replace"], "default": "error" }
                }),
                &["source", "new_name"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "files_operation_status",
            "Read a files operation snapshot, optionally waiting for a terminal state and paging item results.",
            schema(
                json!({
                    "operation_id": { "type": "string", "minLength": 1 },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 300000, "default": 0 },
                    "include_items": { "type": "boolean", "default": true },
                    "item_offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "item_limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 100 }
                }),
                &["operation_id"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "files_operation_cancel",
            "Request cooperative cancellation of a files operation and return its current snapshot.",
            schema(
                json!({
                    "operation_id": { "type": "string", "minLength": 1 },
                    "reason": { "type": "string", "maxLength": 1024 }
                }),
                &["operation_id"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "updater_check",
            "Read the fixed stable Kite Release, compare SemVer, and select the exact current-platform artifact.",
            schema(
                json!({
                    "schema_version": { "type": "integer", "enum": [1], "default": 1 },
                    "channel": { "type": "string", "enum": ["stable"], "default": "stable" },
                    "target": { "type": "string", "enum": ["auto", "windows-x86_64", "macos-aarch64"], "default": "auto" },
                    "timeout_ms": { "type": "integer", "minimum": 1000, "maximum": 120000, "default": 30000 },
                    "include_release_notes": { "type": "boolean", "default": true }
                }),
                &[],
            ),
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "updater_download",
            "Download one Release-bound artifact into Kite's cache with Range resume, progress, cancellation, and SHA-256 verification.",
            schema(
                json!({
                    "schema_version": { "type": "integer", "enum": [1], "default": 1 },
                    "artifact": updater_artifact_schema(true),
                    "resume_policy": { "type": "string", "enum": ["auto", "restart"], "default": "auto" },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 0 },
                    "operation_timeout_ms": { "type": "integer", "minimum": 1, "maximum": 21600000, "default": 1800000 }
                }),
                &["artifact"],
            ),
            false,
            false,
            true,
            true,
        ),
        spec(
            "updater_verify",
            "Hash a local artifact and compare its size and SHA-256 with Release-bound or local expected identity.",
            schema(
                json!({
                    "schema_version": { "type": "integer", "enum": [1], "default": 1 },
                    "artifact_path": { "type": "string", "minLength": 1 },
                    "expected": updater_artifact_expected_schema(),
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 0 },
                    "operation_timeout_ms": { "type": "integer", "minimum": 1, "maximum": 1800000, "default": 300000 }
                }),
                &["artifact_path", "expected"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "updater_install",
            "Re-verify a Release-bound artifact, require version-bound confirmation, write a durable helper journal, and hand off installation.",
            schema(
                json!({
                    "schema_version": { "type": "integer", "enum": [1], "default": 1 },
                    "artifact_path": { "type": "string", "minLength": 1 },
                    "artifact": updater_artifact_schema(true),
                    "confirmed_version": { "type": "string", "minLength": 1 },
                    "restart": { "type": "boolean", "const": true },
                    "wait_for_handoff_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 10000 },
                    "operation_timeout_ms": { "type": "integer", "minimum": 1, "maximum": 3600000, "default": 600000 }
                }),
                &["artifact_path", "artifact", "confirmed_version", "restart"],
            ),
            false,
            true,
            false,
        ),
        spec(
            "updater_status",
            "Read updater operation state, incremental events, progress, recovery data, or a durable install journal.",
            schema(
                json!({
                    "schema_version": { "type": "integer", "enum": [1], "default": 1 },
                    "operation_id": { "type": "string", "minLength": 1 },
                    "after_event_seq": { "type": "integer", "minimum": 0, "default": 0 },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 0 },
                    "include_events": { "type": "boolean", "default": true }
                }),
                &["operation_id"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "updater_cancel",
            "Request cooperative cancellation of a download or verify operation, or report that a handed-off install is no longer cancellable.",
            schema(
                json!({
                    "schema_version": { "type": "integer", "enum": [1], "default": 1 },
                    "operation_id": { "type": "string", "minLength": 1 },
                    "reason": { "type": "string", "maxLength": 1024 },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 30000, "default": 5000 }
                }),
                &["operation_id"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "search_status",
            "Read search index coverage, generations, active requests, or one request snapshot.",
            schema(
                json!({
                    "roots": { "type": ["array", "null"], "items": { "type": "string", "minLength": 1 } },
                    "indices": search_indices_schema(),
                    "request_id": { "type": ["string", "null"] },
                    "include_request_result": { "type": ["boolean", "null"] }
                }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "search_rebuild",
            "Build or calibrate the name/content derived indexes through a cancellable request.",
            schema(
                json!({
                    "roots": { "type": "array", "minItems": 1, "items": { "type": "string", "minLength": 1 } },
                    "request_id": { "type": ["string", "null"] },
                    "indices": search_indices_schema(),
                    "mode": { "type": ["string", "null"], "enum": ["incremental", "full", null], "default": "incremental" },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000, "default": 0 }
                }),
                &["roots"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "search_names",
            "Search file and folder names with deterministic ranking, filters, limits, and coverage.",
            schema(
                json!({
                    "request_id": { "type": ["string", "null"] },
                    "scope": search_scope_schema(),
                    "query": { "type": "string", "minLength": 1 },
                    "query_mode": { "type": ["string", "null"], "enum": ["literal", "regex", null], "default": "literal" },
                    "case_sensitive": { "type": ["boolean", "null"], "default": false },
                    "filters": search_filters_schema(),
                    "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 1000, "default": 1000 },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000, "default": 30000 }
                }),
                &["scope", "query"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "search_content",
            "Search UTF-8 and ASCII text content, returning verified file matches and snippets.",
            schema(
                json!({
                    "request_id": { "type": ["string", "null"] },
                    "scope": search_scope_schema(),
                    "query": { "type": "string", "minLength": 1 },
                    "query_mode": { "type": ["string", "null"], "enum": ["literal", "regex", null], "default": "literal" },
                    "case_sensitive": { "type": ["boolean", "null"], "default": false },
                    "filters": search_filters_schema(),
                    "max_files": { "type": ["integer", "null"], "minimum": 1, "maximum": 50, "default": 50 },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000, "default": 30000 }
                }),
                &["scope", "query"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "search_events",
            "Read ordered progress and terminal events for a search request, optionally long-polling.",
            schema(
                json!({
                    "request_id": { "type": "string", "minLength": 1 },
                    "after_sequence": { "type": ["integer", "null"], "minimum": 0, "default": 0 },
                    "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 1024, "default": 100 },
                    "wait_ms": { "type": ["integer", "null"], "minimum": 0, "maximum": 30000, "default": 0 }
                }),
                &["request_id"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "search_cancel",
            "Request cooperative cancellation of an active search or rebuild request.",
            schema(
                json!({
                    "request_id": { "type": "string", "minLength": 1 }
                }),
                &["request_id"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "preview_inspect",
            "Inspect a file provider and return a bounded text, Markdown, or image preview without creating a document session.",
            schema(
                json!({
                    "path": { "type": "string", "minLength": 1 },
                    "working_directory": { "type": ["string", "null"] },
                    "mime_hint": { "type": ["string", "null"] },
                    "include_content": { "type": "boolean", "default": true },
                    "max_text_chars": { "type": "integer", "minimum": 1, "maximum": 65536, "default": 6000 },
                    "max_image_width": { "type": "integer", "minimum": 1, "maximum": 8192, "default": 1920 },
                    "max_image_height": { "type": "integer", "minimum": 1, "maximum": 8192, "default": 1440 },
                    "include_image_data": { "type": "boolean", "default": false }
                }),
                &["path"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "document_providers_list",
            "List the authoritative EditorProvider capability declarations used for Workbench routing and document sessions.",
            schema(
                json!({
                    "include_extensions": { "type": "boolean", "default": true },
                    "include_mime_types": { "type": "boolean", "default": true }
                }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec(
            "document_resolve",
            "Resolve a file to the authoritative EditorProvider, view kind, and capabilities without creating a document session.",
            schema(
                json!({
                    "path": { "type": "string", "minLength": 1 },
                    "working_directory": { "type": ["string", "null"] },
                    "mime_hint": { "type": ["string", "null"] },
                    "provider_hint": { "type": ["string", "null"] }
                }),
                &["path"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "mindmap_content",
            "Project style/scene or apply a sheet or formatting edit to an in-memory Mindmap working copy; never writes files.",
            crate::mindmap_capability::schema::content(),
            true,
            false,
            false,
        ),
        spec(
            "mindmap_import_inspect",
            "List supported source formats, detect one source, or preview its conversion without writing files.",
            crate::mindmap_capability::schema::inspect(),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "mindmap_import_convert",
            "Convert a source matching the preview hash into an XMind package. Requires a non-empty execution idempotency key and explicit confirmation; overwrite defaults to false.",
            crate::mindmap_capability::schema::convert(),
            false,
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "document_open",
            "Open or reuse a process-scoped preview/edit document session with an authoritative provider/view kind, capabilities, revision, and hashes.",
            schema(
                json!({
                    "path": { "type": ["string", "null"], "minLength": 1 },
                    "mode": { "type": ["string", "null"], "enum": ["preview", "edit", null], "default": "preview" },
                    "working_directory": { "type": ["string", "null"] },
                    "mime_hint": { "type": ["string", "null"] },
                    "provider_hint": { "type": ["string", "null"] },
                    "include_content": { "type": "boolean", "default": true },
                    "untitled": untitled_document_schema()
                }),
                &[],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "document_save",
            "Atomically save, save-as, or explicitly overwrite an external change with revision, hash, and target conflict checks.",
            schema(
                json!({
                    "document_id": { "type": "string", "minLength": 1 },
                    "expected_revision": { "type": "string", "minLength": 1 },
                    "mode": { "type": ["string", "null"], "enum": ["save", "save_as", "overwrite_external", null], "default": "save" },
                    "destination_path": { "type": ["string", "null"] },
                    "working_directory": { "type": ["string", "null"] },
                    "content": { "type": "string" },
                    "content_sha256": { "type": "string", "pattern": "^[0-9a-fA-F]{64}$" },
                    "change_token": { "type": ["string", "null"] },
                    "expected_target_disk_sha256": { "type": ["string", "null"] },
                    "overwrite": { "type": "boolean", "default": false }
                }),
                &[
                    "document_id",
                    "expected_revision",
                    "content",
                    "content_sha256",
                ],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "document_status",
            "Read the authoritative document revision, dirty state, disk fingerprint, external change, and recovery options.",
            schema(
                json!({
                    "document_id": { "type": "string", "minLength": 1 },
                    "working_copy_sha256": { "type": ["string", "null"], "pattern": "^[0-9a-fA-F]{64}$" },
                    "check_external": { "type": "boolean", "default": true }
                }),
                &["document_id"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "document_recover",
            "Reload from disk, keep a working copy after external change, or rebind a missing document path.",
            schema(
                json!({
                    "document_id": { "type": "string", "minLength": 1 },
                    "expected_revision": { "type": "string", "minLength": 1 },
                    "action": { "type": "string", "enum": ["reload_from_disk", "keep_working_copy", "rebind_path"] },
                    "change_token": { "type": ["string", "null"] },
                    "working_copy_sha256": { "type": ["string", "null"], "pattern": "^[0-9a-fA-F]{64}$" },
                    "path": { "type": ["string", "null"] },
                    "working_directory": { "type": ["string", "null"] },
                    "include_content": { "type": "boolean", "default": true }
                }),
                &["document_id", "expected_revision", "action"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "document_close",
            "Close a clean document session, or discard a dirty working copy with explicit confirmation.",
            schema(
                json!({
                    "document_id": { "type": "string", "minLength": 1 },
                    "expected_revision": { "type": "string", "minLength": 1 },
                    "working_copy_sha256": { "type": ["string", "null"], "pattern": "^[0-9a-fA-F]{64}$" },
                    "dirty_policy": { "type": ["string", "null"], "enum": ["error", "discard", null], "default": "error" }
                }),
                &["document_id", "expected_revision"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "settings_get",
            "Read normalized UI-independent settings, schema migration state, and revision.",
            schema(
                json!({
                    "include_defaults": { "type": "boolean", "default": true }
                }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "settings_update",
            "Merge or replace normalized settings with revision, sensitive-value, and atomic-write protection.",
            schema(
                json!({
                    "expected_revision": { "type": ["string", "null"], "minLength": 1 },
                    "mode": { "type": ["string", "null"], "enum": ["merge", "replace", null], "default": "merge" },
                    "settings": settings_patch_schema()
                }),
                &["settings"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "settings_reset",
            "Reset selected settings groups to their normalized defaults after explicit confirmation.",
            schema(
                json!({
                    "expected_revision": { "type": ["string", "null"], "minLength": 1 },
                    "groups": {
                        "type": "array",
                        "minItems": 1,
                        "uniqueItems": true,
                        "items": { "type": "string", "enum": ["startup", "appearance", "layout", "columns", "git", "tools", "all"] }
                    }
                }),
                &["groups"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec(
            "session_get",
            "Read the persisted Workbench session envelope without repairing paths or rewriting the file.",
            schema(
                json!({
                    "include_git_client_windows": { "type": "boolean", "default": true }
                }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "session_save",
            "Validate and atomically save a complete Workbench v2 session envelope.",
            schema(
                json!({
                    "expected_revision": { "type": ["string", "null"], "minLength": 1 },
                    "session": session_document_schema(false)
                }),
                &["session"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "session_restore",
            "Migrate, validate, and repair paths into an in-memory Workbench restore plan without saving it.",
            schema(
                json!({
                    "mode": { "type": ["string", "null"], "enum": ["strict", "repair", null], "default": "repair" },
                    "missing_path_policy": { "type": ["string", "null"], "enum": ["skip", "parent", "fallback", "fail", null], "default": "parent" },
                    "path_replacements": {
                        "type": "object",
                        "additionalProperties": { "type": "string" }
                    },
                    "fallback_directory": { "type": ["string", "null"], "minLength": 1 },
                    "include_git_client_windows": { "type": "boolean", "default": true }
                }),
                &[],
            ),
            true,
            false,
            false,
        ),
        spec(
            "navigation_resolve",
            "Resolve a user path input into a normalized directory, file selection, fallback, or stable navigation error.",
            schema(
                json!({
                    "input": { "type": "string", "minLength": 1 },
                    "working_directory": { "type": ["string", "null"], "minLength": 1 },
                    "intent": { "type": ["string", "null"], "enum": ["open", "path_input", "back", "forward", "up", "refresh", "fallback", null], "default": "path_input" },
                    "allow_file": { "type": "boolean", "default": true },
                    "must_exist": { "type": "boolean", "default": true },
                    "fallback_paths": { "type": "array", "items": { "type": "string", "minLength": 1 } },
                    "allow_shell_namespace": { "type": "boolean", "default": false }
                }),
                &["input"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "window_state_get",
            "Read a stable window key and return display-validated, clamped geometry without writing it.",
            schema(
                json!({
                    "window_key": { "type": "string", "minLength": 1 },
                    "surface": { "type": ["string", "null"], "enum": ["main", "git_workspace", "document", "agent", "preview", "search", "other", null], "default": "main" },
                    "display_bounds": window_display_bounds_schema()
                }),
                &["window_key"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "window_state_update",
            "Atomically persist one stable window geometry while preserving other window keys.",
            schema(
                json!({
                    "expected_revision": { "type": ["string", "null"], "minLength": 1 },
                    "state": window_state_entry_schema()
                }),
                &["state"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "git_status",
            "Read Git repository, worktree, HEAD, upstream, index, worktree, conflict, and scoped status.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "include_ignored": {"type": ["boolean", "null"]},
                    "include_untracked": {"type": ["boolean", "null"]},
                    "include_gitlinks": {"type": ["boolean", "null"]}
                }),
                &["repository"],
            ),
            true,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "git_diff",
            "Read a bounded, parsed Git diff between treeish, index, and worktree endpoints.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "compare": vcs_compare_schema(),
                    "context_lines": {"type": ["integer", "null"], "minimum": 0, "maximum": 100},
                    "ignore_whitespace": {"type": ["boolean", "null"]},
                    "include_word_ranges": {"type": ["boolean", "null"]},
                    "max_bytes": {"type": ["integer", "null"], "minimum": 1},
                    "max_lines": {"type": ["integer", "null"], "minimum": 1},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            true,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "git_history",
            "Read paged Git history with graph topology, refs, paths, and stable stale-cursor checks.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "filters": vcs_history_filters_schema(),
                    "include_graph": {"type": ["boolean", "null"]},
                    "limit": {"type": ["integer", "null"], "minimum": 1, "maximum": 1000},
                    "cursor": {"type": ["string", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            true,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "git_stage",
            "Stage whole paths through a cancellable Git operation; partial selections return explicit unsupported errors.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "targets": vcs_targets_schema(),
                    "expected_state_revision": {"type": ["string", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 3600000}
                }),
                &["repository", "targets"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "git_unstage",
            "Unstage whole paths through a cancellable Git operation without modifying worktree content.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "targets": vcs_targets_schema(),
                    "expected_state_revision": {"type": ["string", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 3600000}
                }),
                &["repository", "targets"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "git_commit",
            "Create or amend a Git commit, with explicit confirmation required for amend and push-after.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "message": {"type": "string", "minLength": 1},
                    "amend": {"type": ["boolean", "null"]},
                    "signoff": {"type": ["boolean", "null"]},
                    "signing": {"type": ["string", "null"], "enum": ["git_config", "enabled", "disabled", null]},
                    "skip_hooks": {"type": ["boolean", "null"]},
                    "author": {"type": ["string", "null"]},
                    "expected_head_oid": {"type": ["string", "null"]},
                    "push_after": vcs_push_after_schema(),
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository", "message"],
            ),
            false,
            true,
            true,
            false,
        ),
        spec_with_idempotent(
            "git_fetch",
            "Fetch Git refs and optionally prune or include tags using non-interactive credentials.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "remote": {"type": ["string", "null"]},
                    "all_remotes": {"type": ["boolean", "null"]},
                    "prune": {"type": ["boolean", "null"]},
                    "include_tags": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            false,
            false,
            true,
            true,
        ),
        spec_with_idempotent(
            "git_pull",
            "Fetch and integrate upstream changes with merge, rebase, or fast-forward-only strategy.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "strategy": {"type": ["string", "null"], "enum": ["merge", "rebase", "fast_forward_only", null]},
                    "auto_stash": {"type": ["boolean", "null"]},
                    "remote": {"type": ["string", "null"]},
                    "branch": {"type": ["string", "null"]},
                    "expected_head_oid": {"type": ["string", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            false,
            false,
            true,
            false,
        ),
        spec_with_idempotent(
            "git_push",
            "Push Git refs after explicit confirmation, with protected-branch force checks.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "remote": {"type": ["string", "null"]},
                    "branch": {"type": ["string", "null"]},
                    "include_tags": {"type": ["boolean", "null"]},
                    "force_with_lease": {"type": ["boolean", "null"]},
                    "up_to_commit": {"type": ["string", "null"]},
                    "set_upstream": {"type": ["boolean", "null"]},
                    "expected_local_oid": {"type": ["string", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            false,
            true,
            true,
            false,
        ),
        spec_with_idempotent(
            "git_clean",
            "Permanently delete scoped untracked paths after a dry-run and explicit confirmation.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "include_ignored": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "svn_status",
            "Read SVN working-copy URL, revision, item/property status, locks, and scope without network access.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "include_unversioned": {"type": ["boolean", "null"]},
                    "include_ignored": {"type": ["boolean", "null"]},
                    "include_externals": {"type": ["boolean", "null"]}
                }),
                &["repository"],
            ),
            true,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "svn_diff",
            "Read a bounded SVN diff between BASE, working copy, HEAD, or revision endpoints.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "compare": vcs_compare_schema(),
                    "ignore_whitespace": {"type": ["boolean", "null"]},
                    "include_properties": {"type": ["boolean", "null"]},
                    "max_bytes": {"type": ["integer", "null"], "minimum": 1},
                    "max_lines": {"type": ["integer", "null"], "minimum": 1},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            true,
            false,
            true,
            true,
        ),
        spec_with_idempotent(
            "svn_history",
            "Read paged SVN revisions, authors, messages, and optional changed paths.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "revision_range": {"type": ["object", "null"]},
                    "author": {"type": ["string", "null"]},
                    "limit": {"type": ["integer", "null"], "minimum": 1, "maximum": 1000},
                    "cursor": {"type": ["string", "null"]},
                    "include_changed_paths": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            true,
            false,
            true,
            true,
        ),
        spec_with_idempotent(
            "svn_add",
            "Schedule unversioned paths for the next SVN commit.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": {"type": "object"},
                    "depth": {"type": ["string", "null"], "enum": ["empty", "files", "immediates", "infinity", null]},
                    "no_ignore": {"type": ["boolean", "null"]},
                    "force": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository", "scope"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "svn_revert",
            "Revert selected SVN paths and cancel scheduled changes after explicit confirmation.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": {"type": "object"},
                    "depth": {"type": ["string", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository", "scope"],
            ),
            false,
            true,
            false,
            true,
        ),
        spec_with_idempotent(
            "svn_commit",
            "Commit an exact SVN path set to the repository after explicit confirmation.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": {"type": "object"},
                    "message": {"type": "string", "minLength": 1},
                    "expected_working_copy_revision": {"type": ["integer", "null"], "minimum": 0},
                    "include_unversioned": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository", "scope", "message"],
            ),
            false,
            true,
            true,
            false,
        ),
        spec_with_idempotent(
            "svn_update",
            "Update an SVN working copy with postponed conflict handling and external control.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": vcs_scope_schema(),
                    "revision": {"type": ["object", "null"]},
                    "depth": {"type": ["string", "null"]},
                    "ignore_externals": {"type": ["boolean", "null"]},
                    "force": {"type": ["boolean", "null"]},
                    "conflict_policy": {"type": ["string", "null"], "enum": ["postpone", null]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            false,
            false,
            true,
            false,
        ),
        spec_with_idempotent(
            "svn_cleanup",
            "Clean SVN working-copy locks and transactions without deleting user files.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "remove_unversioned": {"type": ["boolean", "null"], "enum": [false, null]},
                    "remove_ignored": {"type": ["boolean", "null"], "enum": [false, null]},
                    "fix_recorded_timestamps": {"type": ["boolean", "null"]},
                    "vacuum_pristines": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "svn_lock",
            "Lock selected SVN paths using non-interactive credentials.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": {"type": "object"},
                    "comment": {"type": ["string", "null"]},
                    "steal": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository", "scope"],
            ),
            false,
            false,
            true,
            true,
        ),
        spec_with_idempotent(
            "svn_unlock",
            "Unlock selected SVN paths; breaking another lock requires explicit confirmation.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "repository": {"type": "string", "minLength": 1},
                    "scope": {"type": "object"},
                    "break_lock": {"type": ["boolean", "null"]},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "operation_timeout_ms": {"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}
                }),
                &["repository", "scope"],
            ),
            false,
            true,
            true,
            true,
        ),
        spec_with_idempotent(
            "vcs_operation_status",
            "Read the authoritative Git/SVN operation snapshot and incremental events.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "operation_id": {"type": "string", "minLength": 1},
                    "after_event_seq": {"type": ["integer", "null"], "minimum": 0},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000},
                    "include_events": {"type": ["boolean", "null"]}
                }),
                &["operation_id"],
            ),
            true,
            false,
            false,
            true,
        ),
        spec_with_idempotent(
            "vcs_operation_cancel",
            "Request cooperative cancellation of a Git/SVN operation and return its snapshot.",
            schema(
                json!({
                    "schema_version": {"type": ["integer", "null"], "enum": [1, null]},
                    "operation_id": {"type": "string", "minLength": 1},
                    "reason": {"type": ["string", "null"], "maxLength": 1024},
                    "wait_ms": {"type": ["integer", "null"], "minimum": 0, "maximum": 30000}
                }),
                &["operation_id"],
            ),
            false,
            false,
            false,
            true,
        ),
        spec(
            "app_state",
            "Read persisted Kite tabs and UI preferences without opening a window.",
            schema(json!({}), &[]),
            true,
            false,
            false,
        ),
    ];
    specs.extend(git_advanced_tool_specs());
    specs
}

fn git_diff_document_endpoint_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "string",
                "enum": ["index", "working_tree"]
            },
            {
                "type": "object",
                "properties": {
                    "revision": { "type": "string", "minLength": 1 }
                },
                "required": ["revision"],
                "additionalProperties": false
            }
        ]
    })
}

fn git_rebase_spec_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "upstream": { "type": "string", "minLength": 1 },
            "onto": { "type": "string", "minLength": 1 },
            "options": {
                "type": "object",
                "properties": {
                    "update_refs": { "type": "boolean", "default": false },
                    "autosquash": { "type": "boolean", "default": false },
                    "preserve_merges": { "type": "boolean", "default": false },
                    "allow_rewrite_pushed": { "type": "boolean", "default": false }
                },
                "additionalProperties": false
            },
            "todo": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "commit": { "type": "string", "minLength": 1 },
                        "action": { "type": "string", "enum": ["Pick", "Reword", "Edit", "Squash", "Fixup", "Drop"] },
                        "message": { "type": ["string", "null"] }
                    },
                    "required": ["commit", "action"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["upstream", "onto", "options", "todo"],
        "additionalProperties": false
    })
}

fn git_advanced_schema(mut properties: Value, required: &[&str]) -> Value {
    let Some(object) = properties.as_object_mut() else {
        return schema(properties, required);
    };
    object.insert(
        "schema_version".into(),
        json!({"type": ["integer", "null"], "enum": [1, null]}),
    );
    object.insert(
        "repository".into(),
        json!({"type": "string", "minLength": 1}),
    );
    schema(properties, required)
}

fn git_advanced_read_schema(properties: Value, required: &[&str]) -> Value {
    git_advanced_schema(properties, required)
}

fn git_advanced_write_schema(mut properties: Value, required: &[&str]) -> Value {
    if let Some(object) = properties.as_object_mut() {
        object.insert(
            "wait_ms".into(),
            json!({"type": ["integer", "null"], "minimum": 0, "maximum": 30000}),
        );
        object.insert(
            "operation_timeout_ms".into(),
            json!({"type": ["integer", "null"], "minimum": 1, "maximum": 86400000}),
        );
    }
    git_advanced_schema(properties, required)
}

fn git_advanced_tool_specs() -> Vec<ToolSpec> {
    vec![
        spec(
            "git_branch_snapshot",
            "Read canonical Git HEAD, local/remote branches, tags, merged state, and linked worktrees.",
            git_advanced_read_schema(json!({}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_compare_branches",
            "Compare two Git refs and return ahead/behind counts, commits, and changed-file statistics.",
            git_advanced_read_schema(
                json!({
                    "base": {"type": "string", "minLength": 1},
                    "head": {"type": "string", "minLength": 1}
                }),
                &["repository", "base", "head"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "git_operation_status",
            "Read the current Git operation, branch, conflict state, and stash count.",
            git_advanced_read_schema(json!({}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_commit_state",
            "Read staged changes, identity, templates, recent messages, conflicts, and signing defaults for the commit window.",
            git_advanced_read_schema(json!({}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_commit_check",
            "Validate a draft commit message with the same non-blocking subject warning used by the commit window.",
            git_advanced_read_schema(
                json!({"message": {"type": "string"}}),
                &["repository", "message"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "git_graph_context",
            "Resolve a Git log scope and return HEAD, branches, and refs for deterministic graph rendering.",
            git_advanced_read_schema(json!({"scope": vcs_scope_schema()}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_log",
            "Read a deterministic paged Git graph with repository, file, or directory scope and history filters.",
            git_advanced_read_schema(
                json!({
                    "scope": vcs_scope_schema(),
                    "filters": vcs_history_filters_schema(),
                    "limit": {"type": ["integer", "null"], "minimum": 1, "maximum": 1000},
                    "cursor": {"type": ["string", "null"]}
                }),
                &["repository"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "git_commit_details",
            "Read a commit body, signature, containing branches, changed files, and cherry-pick state.",
            git_advanced_read_schema(
                json!({
                    "scope": vcs_scope_schema(),
                    "commit": {"type": "string", "minLength": 1}
                }),
                &["repository", "commit"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "git_commit_tree",
            "Read the full tree of a Git commit with path, mode, object id, and byte size.",
            git_advanced_read_schema(
                json!({
                    "scope": vcs_scope_schema(),
                    "commit": {"type": "string", "minLength": 1}
                }),
                &["repository", "commit"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "git_rebase_plan",
            "Build an interactive rebase plan without rewriting history.",
            git_advanced_read_schema(json!({}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_rebase_status",
            "Read whether Kite or Git currently has a rebase in progress.",
            git_advanced_read_schema(json!({}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_diff_document",
            "Read a structured Git diff document for the standalone diff viewer, including rows, hunks, syntax spans, and images.",
            git_advanced_read_schema(
                json!({
                    "path": {"type": "string", "minLength": 1},
                    "old": git_diff_document_endpoint_schema(),
                    "new": git_diff_document_endpoint_schema(),
                    "ignore_whitespace": {"type": ["boolean", "null"]}
                }),
                &["repository", "path", "old", "new"],
            ),
            true,
            false,
            false,
        ),
        spec(
            "git_stash_list",
            "List Git stashes newest first with stable selectors and commit metadata.",
            git_advanced_read_schema(json!({}), &["repository"]),
            true,
            false,
            false,
        ),
        spec(
            "git_stash_diff",
            "Read a bounded patch for one Git stash.",
            git_advanced_read_schema(
                json!({"index": {"type": "integer", "minimum": 0}}),
                &["repository", "index"],
            ),
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_checkout",
            "Checkout a local/remote branch, tag, or commit with explicit dirty-worktree policy.",
            git_advanced_write_schema(
                json!({
                    "target": {"type": "string", "minLength": 1},
                    "kind": {"type": "string", "enum": ["local_branch", "remote_branch", "tag", "commit"]},
                    "dirty_policy": {"type": ["string", "null"], "enum": ["cancel", "stash", null], "default": "cancel"}
                }),
                &["repository", "target", "kind"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_branch_create",
            "Create a local Git branch from HEAD or a specified start point.",
            git_advanced_write_schema(
                json!({
                    "name": {"type": "string", "minLength": 1},
                    "start_point": {"type": ["string", "null"]}
                }),
                &["repository", "name"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_branch_rename",
            "Rename a local Git branch.",
            git_advanced_write_schema(
                json!({
                    "old_name": {"type": "string", "minLength": 1},
                    "new_name": {"type": "string", "minLength": 1}
                }),
                &["repository", "old_name", "new_name"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_branch_delete",
            "Delete one or more local Git branches; force requires explicit confirmation.",
            git_advanced_write_schema(
                json!({
                    "names": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                    "force": {"type": "boolean", "default": false}
                }),
                &["repository", "names"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_remote_branch_delete",
            "Delete a remote Git branch after explicit confirmation.",
            git_advanced_write_schema(
                json!({
                    "remote": {"type": "string", "minLength": 1},
                    "branch": {"type": "string", "minLength": 1}
                }),
                &["repository", "remote", "branch"],
            ),
            false,
            true,
            true,
            false,
        ),
        spec_with_idempotent(
            "git_branch_set_upstream",
            "Set or clear a local Git branch upstream.",
            git_advanced_write_schema(
                json!({
                    "branch": {"type": "string", "minLength": 1},
                    "upstream": {"type": ["string", "null"]}
                }),
                &["repository", "branch"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_tag_create",
            "Create a lightweight or annotated Git tag.",
            git_advanced_write_schema(
                json!({
                    "name": {"type": "string", "minLength": 1},
                    "target": {"type": "string", "minLength": 1},
                    "annotated": {"type": "boolean", "default": false},
                    "message": {"type": ["string", "null"]}
                }),
                &["repository", "name", "target"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_tag_delete",
            "Delete a local Git tag after explicit confirmation.",
            git_advanced_write_schema(
                json!({"name": {"type": "string", "minLength": 1}}),
                &["repository", "name"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_tag_push",
            "Push one Git tag to a remote.",
            git_advanced_write_schema(
                json!({
                    "remote": {"type": "string", "minLength": 1},
                    "name": {"type": "string", "minLength": 1}
                }),
                &["repository", "remote", "name"],
            ),
            false,
            false,
            true,
            false,
        ),
        spec_with_idempotent(
            "git_tag_delete_remote",
            "Delete one Git tag from a remote after explicit confirmation.",
            git_advanced_write_schema(
                json!({
                    "remote": {"type": "string", "minLength": 1},
                    "name": {"type": "string", "minLength": 1}
                }),
                &["repository", "remote", "name"],
            ),
            false,
            true,
            true,
            false,
        ),
        spec_with_idempotent(
            "git_worktree_create",
            "Create a linked Git worktree for an existing branch.",
            git_advanced_write_schema(
                json!({
                    "destination": {"type": "string", "minLength": 1},
                    "branch": {"type": "string", "minLength": 1}
                }),
                &["repository", "destination", "branch"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_operation_control",
            "Continue, skip, or abort the current merge/rebase/cherry-pick/revert operation.",
            git_advanced_write_schema(
                json!({"action": {"type": "string", "enum": ["continue", "skip", "abort"]}}),
                &["repository", "action"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_rebase_start",
            "Rewrite Git history using an explicit interactive rebase plan.",
            git_advanced_write_schema(
                json!({"spec": git_rebase_spec_schema()}),
                &["repository", "spec"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_rebase_control",
            "Continue, skip, or abort an in-progress Git rebase.",
            git_advanced_write_schema(
                json!({"action": {"type": "string", "enum": ["continue", "skip", "abort"]}}),
                &["repository", "action"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_rebase_fixup_worktree",
            "Fold current tracked worktree changes into a selected historical commit.",
            git_advanced_write_schema(
                json!({
                    "commit": {"type": "string", "minLength": 1},
                    "allow_rewrite_pushed": {"type": "boolean", "default": false}
                }),
                &["repository", "commit"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_stash_save",
            "Save all or selected Git worktree changes to a stash.",
            git_advanced_write_schema(
                json!({
                    "message": {"type": ["string", "null"]},
                    "include_untracked": {"type": "boolean", "default": false},
                    "keep_index": {"type": "boolean", "default": false},
                    "paths": {"type": "array", "items": {"type": "string", "minLength": 1}}
                }),
                &["repository"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_stash_apply",
            "Apply one Git stash without removing it.",
            git_advanced_write_schema(
                json!({"index": {"type": "integer", "minimum": 0}}),
                &["repository", "index"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_stash_pop",
            "Apply one Git stash and remove it when Git can do so safely.",
            git_advanced_write_schema(
                json!({"index": {"type": "integer", "minimum": 0}}),
                &["repository", "index"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_stash_drop",
            "Permanently drop one Git stash after explicit confirmation.",
            git_advanced_write_schema(
                json!({"index": {"type": "integer", "minimum": 0}}),
                &["repository", "index"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_stash_clear",
            "Permanently clear all Git stashes after explicit confirmation.",
            git_advanced_write_schema(json!({}), &["repository"]),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_stash_branch",
            "Create and checkout a new branch from one Git stash.",
            git_advanced_write_schema(
                json!({
                    "index": {"type": "integer", "minimum": 0},
                    "branch": {"type": "string", "minLength": 1}
                }),
                &["repository", "index", "branch"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_reset",
            "Reset the current Git branch using soft, mixed, hard, or keep mode.",
            git_advanced_write_schema(
                json!({
                    "mode": {"type": "string", "enum": ["soft", "mixed", "hard", "keep"]},
                    "target": {"type": "string", "minLength": 1}
                }),
                &["repository", "mode", "target"],
            ),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_revert",
            "Revert one or more commits in caller-supplied order.",
            git_advanced_write_schema(
                json!({"commits": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}}}),
                &["repository", "commits"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_revert_continue",
            "Continue an in-progress Git revert.",
            git_advanced_write_schema(json!({}), &["repository"]),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_revert_abort",
            "Abort an in-progress Git revert.",
            git_advanced_write_schema(json!({}), &["repository"]),
            false,
            true,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_cherry_pick",
            "Cherry-pick one or more commits in caller-supplied order.",
            git_advanced_write_schema(
                json!({"commits": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}}}),
                &["repository", "commits"],
            ),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_cherry_pick_continue",
            "Continue an in-progress Git cherry-pick.",
            git_advanced_write_schema(json!({}), &["repository"]),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_cherry_pick_skip",
            "Skip the current commit in an in-progress Git cherry-pick.",
            git_advanced_write_schema(json!({}), &["repository"]),
            false,
            false,
            false,
            false,
        ),
        spec_with_idempotent(
            "git_cherry_pick_abort",
            "Abort an in-progress Git cherry-pick.",
            git_advanced_write_schema(json!({}), &["repository"]),
            false,
            true,
            false,
            false,
        ),
    ]
}

fn tool_spec(name: &str) -> Result<ToolSpec, CoreError> {
    tool_specs()
        .into_iter()
        .find(|spec| spec.name == name)
        .ok_or_else(|| {
            CoreError::not_found("unknown_tool", format!("unknown core tool: {name}"))
                .with_recovery("Call list-tools or inspect the MCP tools/list response.")
        })
}

pub fn resource_specs() -> Vec<ResourceSpec> {
    vec![
        ResourceSpec {
            uri: "kite://agent/profiles".to_string(),
            name: "Agent profiles".to_string(),
            description: "Configured Agent profiles and the resolved default profile.".to_string(),
            mime_type: "application/json".to_string(),
        },
        ResourceSpec {
            uri: "kite://agent/diagnostics".to_string(),
            name: "Agent diagnostics".to_string(),
            description: "Redacted Agent installation, connection, log, and session diagnostics."
                .to_string(),
            mime_type: "application/json".to_string(),
        },
        ResourceSpec {
            uri: "kite://app/state".to_string(),
            name: "Kite app state".to_string(),
            description: "Persisted tabs and UI preferences without opening a UI shell."
                .to_string(),
            mime_type: "application/json".to_string(),
        },
    ]
}

fn resource_tool(uri: &str) -> Option<&'static str> {
    match uri {
        "kite://agent/profiles" => Some("agent_profiles_list"),
        "kite://agent/diagnostics" => Some("agent_diagnostics"),
        "kite://app/state" => Some("app_state"),
        _ => None,
    }
}

fn requires_settings_idempotency(tool: &str) -> bool {
    matches!(
        tool,
        "settings_update" | "settings_reset" | "session_save" | "window_state_update"
    )
}

fn requires_document_idempotency(tool: &str, arguments: &Map<String, Value>) -> bool {
    match tool {
        "document_save" | "document_recover" | "document_close" => true,
        "document_open" => arguments
            .get("path")
            .and_then(Value::as_str)
            .is_none_or(|value| value.trim().is_empty()),
        _ => false,
    }
}
fn apply_context_timeout(
    tool: &str,
    arguments: &mut Map<String, Value>,
    context: &ExecutionContext,
) -> Result<(), CoreError> {
    let Some(_) = context.deadline_unix_ms else {
        return Ok(());
    };
    let key = match tool {
        "agent_session_prompt" => "wait_ready_ms",
        "agent_session_wait" | "agent_run" => "timeout_ms",
        "updater_check" => "timeout_ms",
        "updater_install" => "wait_for_handoff_ms",
        "archive_list"
        | "archive_create"
        | "archive_extract"
        | "archive_status"
        | "archive_cancel"
        | "files_operation_status"
        | "search_rebuild"
        | "search_names"
        | "search_content"
        | "search_events"
        | "git_diff"
        | "git_history"
        | "svn_diff"
        | "svn_history"
        | "vcs_operation_status"
        | "vcs_operation_cancel"
        | "updater_download"
        | "updater_verify"
        | "updater_status"
        | "updater_cancel" => "wait_ms",
        _ => return Ok(()),
    };
    let remaining = context.remaining_ms(MAX_WAIT_TIMEOUT_MS)?;
    if key == "wait_ms" {
        let default_wait = if matches!(tool, "search_names" | "search_content") {
            MAX_WAIT_TIMEOUT_MS.min(30_000)
        } else {
            0
        };
        let existing = arguments
            .get(key)
            .and_then(Value::as_u64)
            .unwrap_or(default_wait);
        arguments.insert(key.to_string(), json!(existing.min(remaining)));
        return Ok(());
    }
    let existing = arguments
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(remaining);
    arguments.insert(key.to_string(), json!(existing.min(remaining)));
    Ok(())
}

fn ensure_profile_can_start_session(profile: &AgentProfile) -> Result<(), CoreError> {
    if profile.transport.supports_session() {
        return Ok(());
    }
    let capability = profile.transport.capabilities();
    Err(CoreError::new(
        "unsupported_transport",
        format!(
            "transport {label} is connection-test-only in this release; use ACP / JSON-RPC stdio to start an Agent session",
            label = profile.transport.label()
        ),
    )
    .with_kind(CoreErrorKind::PreconditionFailed)
    .with_recovery(
        capability
            .limitation
            .unwrap_or_else(|| "Choose ACP / JSON-RPC stdio in Agent settings.".to_string()),
    )
    .with_details(json!({
        "transport": profile.transport,
        "session_supported": capability.session_supported,
        "supported_transports": ["acp_stdio"],
    })))
}

fn infer_error_kind(code: &str) -> CoreErrorKind {
    let code = code.to_ascii_lowercase();
    if code.contains("invalid") || code.contains("unknown") || code == "not_utf8" {
        CoreErrorKind::InvalidInput
    } else if code.contains("not_found") || code.contains("not_configured") {
        CoreErrorKind::NotFound
    } else if code.contains("forbidden")
        || code.contains("read_only")
        || code.contains("confirmation")
        || code.contains("unauthorized")
    {
        CoreErrorKind::Forbidden
    } else if code.contains("timeout") {
        CoreErrorKind::Timeout
    } else if code.contains("busy")
        || code.contains("conflict")
        || code.contains("precondition")
        || code.contains("already")
    {
        CoreErrorKind::Conflict
    } else if code.contains("external")
        || code.contains("io")
        || code.contains("agent_")
        || code.contains("cwd")
        || code.contains("files_")
    {
        CoreErrorKind::External
    } else {
        CoreErrorKind::Internal
    }
}

fn new_trace_id() -> String {
    let sequence = NEXT_TRACE_ID.fetch_add(1, Ordering::Relaxed);
    format!(
        "kite-{:x}-{:x}-{:x}",
        std::process::id(),
        unix_ms(),
        sequence
    )
}

pub type ControlPlane = CoreApi;
pub type ControlError = CoreError;

fn search_indices_schema() -> Value {
    json!({
        "type": ["array", "null"],
        "items": { "type": "string", "enum": ["name", "content"] },
        "minItems": 1
    })
}

fn search_scope_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "roots": {
                "type": "array",
                "minItems": 1,
                "items": { "type": "string", "minLength": 1 }
            }
        },
        "required": ["roots"],
        "additionalProperties": false
    })
}

fn search_filters_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["all", "folders", "documents", "source_code", "markdown", "images", "media"],
                "default": "all"
            },
            "modified_within_seconds": {
                "type": ["integer", "null"],
                "minimum": 1
            }
        },
        "additionalProperties": false
    })
}

fn archive_limits_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "properties": {
            "max_entries": { "type": "integer", "minimum": 1 },
            "max_uncompressed_bytes": { "type": "integer", "minimum": 1 },
            "max_path_bytes": { "type": "integer", "minimum": 1 },
            "max_compression_ratio": { "type": "integer", "minimum": 1 }
        },
        "additionalProperties": false
    })
}

fn updater_artifact_schema(require_release_bound_true: bool) -> Value {
    json!({
        "type": "object",
        "properties": {
            "artifact_id": { "type": "string", "minLength": 1 },
            "release_tag": { "type": "string", "pattern": "^[vV][0-9]+\\.[0-9]+\\.[0-9]+(?:[-+].*)?$" },
            "version": { "type": "string", "minLength": 1 },
            "channel": { "type": "string", "enum": ["stable"] },
            "target": { "type": "string", "enum": ["windows-x86_64", "macos-aarch64"] },
            "asset_name": { "type": "string", "minLength": 1 },
            "asset_url": { "type": "string", "minLength": 1 },
            "size": { "type": "integer", "minimum": 1, "maximum": 268435456 },
            "sha256": { "type": "string", "pattern": "^[0-9a-fA-F]{64}$" },
            "release_bound": if require_release_bound_true { json!({ "type": "boolean", "const": true }) } else { json!({ "type": "boolean" }) }
        },
        "required": [
            "artifact_id",
            "release_tag",
            "version",
            "channel",
            "target",
            "asset_name",
            "asset_url",
            "size",
            "sha256",
            "release_bound"
        ],
        "additionalProperties": false,
    })
}

fn updater_artifact_expected_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "artifact_id": { "type": ["string", "null"] },
            "release_tag": { "type": ["string", "null"] },
            "version": { "type": ["string", "null"] },
            "channel": { "type": ["string", "null"], "enum": ["stable", null] },
            "target": { "type": "string", "enum": ["windows-x86_64", "macos-aarch64"] },
            "asset_name": { "type": "string", "minLength": 1 },
            "asset_url": { "type": ["string", "null"] },
            "size": { "type": "integer", "minimum": 1, "maximum": 268435456 },
            "sha256": { "type": "string", "pattern": "^[0-9a-fA-F]{64}$" },
            "release_bound": { "type": "boolean" }
        },
        "required": ["asset_name", "size", "sha256", "release_bound"],
        "additionalProperties": false,
    })
}

fn settings_document_properties() -> Value {
    json!({
        "schema_version": { "type": "integer", "enum": [1] },
        "revision": { "type": "string", "minLength": 1 },
        "updated_at_unix_ms": { "type": "integer", "minimum": 0 },
        "startup": settings_startup_schema(),
        "appearance": { "type": "string", "enum": ["system", "light", "dark"], "default": "system" },
        "layout": settings_layout_schema(),
        "columns": settings_columns_schema(),
        "git": settings_git_schema(),
        "tools": settings_tools_schema()
    })
}

fn settings_patch_schema() -> Value {
    json!({
        "type": "object",
        "properties": settings_document_properties(),
        "additionalProperties": false
    })
}

fn settings_startup_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "restore_session": { "type": "boolean", "default": true }
        },
        "additionalProperties": false
    })
}

fn settings_layout_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "sidebar_visible": { "type": "boolean", "default": true },
            "preview_visible": { "type": "boolean", "default": true },
            "column_details_visible": { "type": "boolean", "default": false },
            "date_column_visible": { "type": "boolean", "default": true },
            "kind_column_visible": { "type": "boolean", "default": true },
            "size_column_visible": { "type": "boolean", "default": true },
            "column_width": { "type": "integer", "minimum": 240, "maximum": 480, "default": 320 }
        },
        "additionalProperties": false
    })
}

fn settings_columns_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "default_rule": column_view_rule_schema(),
            "rules": {
                "type": "object",
                "maxProperties": 512,
                "additionalProperties": column_view_rule_schema()
            }
        },
        "additionalProperties": false
    })
}

fn column_view_rule_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "sort": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "enum": ["name", "vcs", "modified", "kind", "size"] },
                    "ascending": { "type": "boolean" }
                },
                "additionalProperties": false
            },
            "group": { "type": "string", "enum": ["none", "kind", "extension", "modified"] },
            "collapsed_groups": { "type": "array", "items": { "type": "string" } }
        },
        "additionalProperties": false
    })
}

fn settings_git_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "auto_fetch": { "type": "boolean", "default": false },
            "auto_fetch_minutes": { "type": "integer", "minimum": 5, "maximum": 240, "default": 15 },
            "branch_favorites": {
                "type": "object",
                "maxProperties": 128,
                "additionalProperties": { "type": "array", "items": { "type": "string" } }
            },
            "protected_patterns": {
                "type": "object",
                "maxProperties": 128,
                "additionalProperties": { "type": "array", "items": { "type": "string" } }
            }
        },
        "additionalProperties": false
    })
}

fn settings_tools_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pinned": { "type": "array", "items": { "type": "string" } },
            "hidden": { "type": "array", "items": { "type": "string" } },
            "order": { "type": "array", "items": { "type": "string" } },
            "recent": { "type": "array", "maxItems": 5, "items": { "type": "string" } },
            "recent_applications": { "type": "array", "maxItems": 5, "items": { "type": "string" } }
        },
        "additionalProperties": false
    })
}

fn session_document_schema(include_legacy: bool) -> Value {
    let mut properties = json!({
        "schema_version": { "type": "integer", "enum": [1, 2] },
        "revision": { "type": ["string", "null"] },
        "saved_at_unix_ms": { "type": "integer", "minimum": 0 },
        "active_workspace_id": { "type": "string", "minLength": 1 },
        "workspaces": {
            "type": "array",
            "minItems": 1,
            "maxItems": 64,
            "items": session_workspace_schema()
        },
        "git_client_windows": { "type": "array" },
        "active_tab": { "type": "integer", "minimum": 0 },
        "tabs": { "type": "array" },
        "workbench_tabs": { "type": "array" },
        "active_workbench_tab": { "type": ["string", "null"] }
    });
    if !include_legacy && let Some(object) = properties.as_object_mut() {
        object.remove("revision");
        object.remove("saved_at_unix_ms");
        object.remove("active_tab");
        object.remove("tabs");
        object.remove("workbench_tabs");
        object.remove("active_workbench_tab");
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": ["schema_version"],
        "additionalProperties": false
    })
}

fn session_workspace_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "workspace_id": { "type": "string", "minLength": 1 },
            "kind": { "type": "string", "enum": ["files", "git", "documents"] },
            "project_root": { "type": ["string", "null"] },
            "active_tab_id": { "type": ["string", "null"] },
            "tabs": {
                "type": "array",
                "maxItems": 64,
                "items": session_tab_schema()
            }
        },
        "required": ["workspace_id", "kind"],
        "additionalProperties": false
    })
}

fn session_tab_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "tab_id": { "type": "string", "minLength": 1 },
            "kind": { "type": "string", "enum": ["files", "git", "documents"] },
            "title": { "type": "string" },
            "context": { "type": "object" },
            "state": {
                "type": "object",
                "properties": {
                    "schema": {
                        "type": "string",
                        "enum": ["kite.files.tab", "kite.git.workspace", "kite.documents.workspace", "kite.document.tab", "kite.workbench.tab"]
                    },
                    "schema_version": { "type": "integer", "enum": [1] }
                },
                "required": ["schema", "schema_version"],
                "additionalProperties": true
            }
        },
        "required": ["tab_id", "kind", "state"],
        "additionalProperties": false
    })
}

fn window_display_bounds_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "properties": {
            "x": { "type": "integer" },
            "y": { "type": "integer" },
            "width": { "type": "integer", "minimum": 1 },
            "height": { "type": "integer", "minimum": 1 }
        },
        "required": ["x", "y", "width", "height"],
        "additionalProperties": false
    })
}

fn window_state_entry_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "window_key": { "type": "string", "minLength": 1 },
            "surface": { "type": "string", "enum": ["main", "git_workspace", "document", "agent", "preview", "search", "other"], "default": "main" },
            "geometry": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "width": { "type": "integer", "minimum": 1 },
                    "height": { "type": "integer", "minimum": 1 },
                    "maximized": { "type": "boolean", "default": false },
                    "fullscreen": { "type": "boolean", "default": false },
                    "display_id": { "type": ["string", "null"] }
                },
                "required": ["x", "y", "width", "height"],
                "additionalProperties": false
            }
        },
        "required": ["window_key", "geometry"],
        "additionalProperties": false
    })
}
fn vcs_scope_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["repository", "directory", "file", "paths"] },
            "path": { "type": "string", "minLength": 1 },
            "paths": { "type": "array", "items": { "type": "string", "minLength": 1 } }
        },
        "required": ["kind"],
        "additionalProperties": false
    })
}
fn vcs_endpoint_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["treeish", "index", "worktree", "merge_base", "base", "head", "number"] },
            "revision": { "type": "string", "minLength": 1 },
            "left": { "type": "string", "minLength": 1 },
            "right": { "type": "string", "minLength": 1 },
            "value": { "type": "integer", "minimum": 0 }
        },
        "required": ["kind"],
        "additionalProperties": false
    })
}
fn vcs_compare_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "old": vcs_endpoint_schema(), "new": vcs_endpoint_schema() },
        "required": ["old", "new"],
        "additionalProperties": false
    })
}
fn vcs_selection_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["all", "hunks", "lines"] },
            "selection_token": { "type": "string" },
            "hunks": { "type": "array", "items": { "type": "integer", "minimum": 0 } },
            "lines": { "type": "array", "items": { "type": "object" } }
        },
        "required": ["kind"],
        "additionalProperties": false
    })
}
fn vcs_targets_schema() -> Value {
    json!({
        "type": "array",
        "minItems": 1,
        "items": {
            "type": "object",
            "properties": {
                "path": { "type": "string", "minLength": 1 },
                "old_path": { "type": ["string", "null"] },
                "selection": vcs_selection_schema()
            },
            "required": ["path"],
            "additionalProperties": false
        }
    })
}
fn vcs_push_after_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "properties": {
            "remote": { "type": ["string", "null"] },
            "branch": { "type": ["string", "null"] },
            "include_tags": { "type": ["boolean", "null"] },
            "force_with_lease": { "type": ["boolean", "null"] },
            "up_to_commit": { "type": ["string", "null"] },
            "set_upstream": { "type": ["boolean", "null"] }
        },
        "additionalProperties": false
    })
}
fn vcs_history_filters_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "properties": {
            "branch": { "type": ["string", "null"] },
            "author": { "type": ["string", "null"] },
            "since": { "type": ["string", "null"] },
            "until": { "type": ["string", "null"] },
            "text": { "type": ["string", "null"] },
            "regex": { "type": ["boolean", "null"] },
            "path": { "type": ["string", "null"] },
            "hash": { "type": ["string", "null"] }
        },
        "additionalProperties": false
    })
}
fn untitled_document_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "properties": {
            "display_name": { "type": "string", "minLength": 1 },
            "content_class": { "type": "string", "enum": ["markdown", "code", "plain_text"] },
            "language": { "type": "string", "minLength": 1 },
            "initial_content": { "type": ["string", "null"] }
        },
        "required": ["display_name", "content_class", "language"],
        "additionalProperties": false
    })
}

fn spec(
    name: &str,
    description: &str,
    input_schema: Value,
    read_only: bool,
    destructive: bool,
    open_world: bool,
) -> ToolSpec {
    spec_with_idempotent(
        name,
        description,
        input_schema,
        read_only,
        destructive,
        open_world,
        read_only,
    )
}

fn spec_with_idempotent(
    name: &str,
    description: &str,
    input_schema: Value,
    read_only: bool,
    destructive: bool,
    open_world: bool,
    idempotent: bool,
) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        input_schema,
        annotations: json!({
            "title": name,
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": idempotent,
            "openWorldHint": open_world,
        }),
    }
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn normalize_arguments(arguments: Value) -> Result<Map<String, Value>, CoreError> {
    match arguments {
        Value::Null => Ok(Map::new()),
        Value::Object(arguments) => Ok(arguments),
        _ => Err(CoreError::invalid_args(
            "tool arguments must be a JSON object",
        )),
    }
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
        Some(value) => value
            .as_u64()
            .filter(|value| *value > 0)
            .map(Some)
            .ok_or_else(|| CoreError::invalid_args(format!("{key} must be a positive integer"))),
    }
}

fn optional_agent_messages(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Vec<crate::agent::AgentMessage>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            CoreError::invalid_args(format!(
                "{key} must contain valid AgentMessage records: {error}"
            ))
        }),
    }
}

fn string_array(arguments: &Map<String, Value>, key: &str) -> Result<Vec<String>, CoreError> {
    optional_string_array(arguments, key).map(Option::unwrap_or_default)
}

fn optional_string_array(
    arguments: &Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<String>>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value.as_str().map(str::to_string).ok_or_else(|| {
                    CoreError::invalid_args(format!("{key} must contain only strings"))
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(CoreError::invalid_args(format!(
            "{key} must be an array of strings"
        ))),
    }
}

fn ensure_ready(runtime: &AgentRuntime, timeout_ms: u64) -> Result<(), CoreError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.min(MAX_WAIT_TIMEOUT_MS));
    loop {
        let snapshot = runtime.snapshot();
        match snapshot.state {
            AgentRuntimeState::Ready
            | AgentRuntimeState::Completed
            | AgentRuntimeState::Cancelled => return Ok(()),
            AgentRuntimeState::Failed => {
                return Err(CoreError::new(
                    "agent_failed",
                    snapshot
                        .error
                        .clone()
                        .unwrap_or_else(|| "Agent failed before it became ready".to_string()),
                )
                .with_details(json!(snapshot)));
            }
            AgentRuntimeState::Running | AgentRuntimeState::WaitingPermission => {
                return Err(CoreError::new(
                    "agent_busy",
                    "Agent session is already running a prompt",
                )
                .with_details(json!(snapshot)));
            }
            AgentRuntimeState::Starting
            | AgentRuntimeState::Initializing
            | AgentRuntimeState::Cancelling
            | AgentRuntimeState::Closed => {}
        }
        if Instant::now() >= deadline {
            return Err(CoreError::new(
                "agent_ready_timeout",
                format!("Agent did not become ready within {timeout_ms} ms"),
            )
            .with_details(json!(snapshot)));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn wait_for_terminal(
    runtime: &AgentRuntime,
    timeout_ms: u64,
) -> Result<AgentRuntimeSnapshot, CoreError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.min(MAX_WAIT_TIMEOUT_MS));
    loop {
        let snapshot = runtime.snapshot();
        if matches!(
            snapshot.state,
            AgentRuntimeState::Completed
                | AgentRuntimeState::Failed
                | AgentRuntimeState::Cancelled
                | AgentRuntimeState::Closed
        ) {
            return Ok(snapshot);
        }
        if Instant::now() >= deadline {
            return Err(CoreError::new(
                "agent_wait_timeout",
                format!("Agent did not finish within {timeout_ms} ms"),
            )
            .with_details(json!(snapshot)));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn wait_for_closed(runtime: &AgentRuntime, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if runtime.is_closed() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn session_not_found(session_id: &str) -> CoreError {
    CoreError::not_found(
        "session_not_found",
        format!("Agent session not found: {session_id}"),
    )
    .with_recovery("List status for a live session id or start a new session.")
}

fn tool_definition_value(definition: &ToolDefinition) -> Value {
    json!({
        "tool_id": definition.tool_id,
        "display_name": definition.display_name,
        "description": definition.description,
        "platform": definition.platform.as_str(),
        "launch_kind": definition.launch_kind.as_str(),
        "category": definition.category.as_str(),
        "executable_identity": definition.executable_identity,
    })
}

fn parse_tool_role(value: &str) -> Result<ToolRole, CoreError> {
    match value {
        "open" => Ok(ToolRole::Open),
        "compare" => Ok(ToolRole::Compare),
        "merge" => Ok(ToolRole::Merge),
        "execute" => Ok(ToolRole::Execute),
        other => Err(CoreError::invalid_args(format!(
            "role must be open, compare, merge, or execute; got {other}"
        ))),
    }
}

fn parse_tool_targets(
    arguments: &Map<String, Value>,
    working_directory: &str,
) -> Result<TargetSet, CoreError> {
    let entries = arguments
        .get("targets")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::invalid_args("targets must be an array"))?;
    let targets = entries
        .iter()
        .map(|entry| {
            let path = entry
                .get("path")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| CoreError::invalid_args("target path is required"))?;
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or(path);
            let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("file");
            let kind = match kind {
                "file" => TargetKind::File,
                "directory" => TargetKind::Directory,
                "archive" => TargetKind::Archive,
                "repository-root" | "repository_root" => TargetKind::RepositoryRoot,
                "workspace-root" | "workspace_root" => TargetKind::WorkspaceRoot,
                other => {
                    return Err(CoreError::invalid_args(format!(
                        "unsupported tool target kind: {other}"
                    )));
                }
            };
            let mut target = ContextTarget::new(path, name, kind);
            target.exists = entry
                .get("exists")
                .and_then(Value::as_bool)
                .unwrap_or(target.exists);
            target.readable = entry
                .get("readable")
                .and_then(Value::as_bool)
                .unwrap_or(target.readable);
            target.writable = entry
                .get("writable")
                .and_then(Value::as_bool)
                .unwrap_or(target.writable);
            Ok(target)
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(TargetSet::new(
        targets.first().map(|target| target.id.clone()),
        targets,
        working_directory,
    ))
}

fn parse_tool_catalog(value: &Value) -> Result<ToolCatalog, CoreError> {
    let status = match value
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unavailable")
    {
        "ready" => ToolCatalogStatus::Ready,
        "loading" => ToolCatalogStatus::Loading,
        "unavailable" => ToolCatalogStatus::Unavailable,
        other => {
            return Err(CoreError::invalid_args(format!(
                "unsupported tool catalog status: {other}"
            )));
        }
    };
    let tools = value
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|tool| {
            let tool_id = tool
                .get("tool_id")
                .and_then(Value::as_str)
                .ok_or_else(|| CoreError::invalid_args("tool_id is required in catalog"))?;
            let status = match tool
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
            {
                "available" => ToolAvailability::Available,
                "not_installed" => ToolAvailability::NotInstalled,
                "invalidated" => ToolAvailability::Invalidated,
                "unsupported" => ToolAvailability::Unsupported,
                "denied" => ToolAvailability::Denied,
                "unknown" => ToolAvailability::Unknown,
                other => {
                    return Err(CoreError::invalid_args(format!(
                        "unsupported tool availability: {other}"
                    )));
                }
            };
            Ok(DiscoveredTool {
                tool_id: tool_id.to_string(),
                status,
                executable_or_bundle: tool
                    .get("executable_or_bundle")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                version: tool
                    .get("version")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            })
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(ToolCatalog { status, tools })
}

fn parse_tool_policy(value: &Value) -> Result<ToolPolicy, CoreError> {
    fn strings(value: &Value, key: &str) -> Result<Vec<String>, CoreError> {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        item.as_str().map(ToOwned::to_owned).ok_or_else(|| {
                            CoreError::invalid_args(format!(
                                "tool policy {key} must contain strings"
                            ))
                        })
                    })
                    .collect::<Result<Vec<_>, CoreError>>()
            })
            .unwrap_or_else(|| Ok(Vec::new()))
    }
    Ok(ToolPolicy {
        pinned_tool_ids: strings(value, "pinned")?,
        hidden_tool_ids: strings(value, "hidden")?,
        user_order: strings(value, "order")?,
        recent_tool_ids: strings(value, "recent")?,
    })
}

fn file_entry_value(entry: &crate::fs::FileEntry) -> Value {
    json!({
        "path": entry.path,
        "name": entry.name,
        "is_dir": entry.kind == EntryKind::Directory,
        "type": entry.type_label(),
        "size": entry.size,
        "modified_unix_ms": entry.modified.and_then(system_time_ms),
        "extension": entry.extension,
        "git_status": entry.git_status.map(|status| status.code()),
        "svn_status": entry.svn_status.map(|status| status.code()),
    })
}

fn system_time_ms(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_names_are_unique_and_have_object_schemas() {
        let specs = tool_specs();
        let mut names = std::collections::HashSet::new();
        for spec in &specs {
            assert!(names.insert(spec.name.clone()), "duplicate {}", spec.name);
            assert_eq!(spec.input_schema["type"], "object");
        }
        assert!(names.contains("agent_run"));
        assert!(names.contains("agent_session_prompt"));
        assert!(names.contains("files_read_text"));
        assert!(names.contains("files_copy"));
        assert!(names.contains("files_operation_status"));
        assert!(names.contains("updater_check"));
        assert!(names.contains("updater_install"));
        assert!(!resource_specs().is_empty());
    }

    #[test]
    fn read_only_context_rejects_mutating_tools() {
        let error = CoreApi::new()
            .invoke(
                "agent_session_start",
                json!({}),
                ExecutionContext {
                    read_only: true,
                    ..ExecutionContext::default()
                },
            )
            .expect_err("read-only mode must reject writes");
        assert_eq!(error.kind, CoreErrorKind::Forbidden);
        assert_eq!(error.code, "read_only_mode");
    }

    #[test]
    fn destructive_tools_require_confirmation() {
        let error = CoreApi::new()
            .invoke(
                "agent_session_close",
                json!({ "session_id": "missing" }),
                ExecutionContext::default(),
            )
            .expect_err("destructive tool must require confirmation");
        assert_eq!(error.code, "confirmation_required");
        assert!(error.recovery.is_some());
    }

    #[test]
    fn repeated_idempotency_key_replays_the_original_result() {
        let mut api = CoreApi::new();
        let context = ExecutionContext {
            idempotency_key: Some("core-api-test-read".to_string()),
            read_only: true,
            ..ExecutionContext::default()
        };
        let first = api
            .invoke(
                "files_stat",
                json!({ "path": "Cargo.toml" }),
                context.clone(),
            )
            .expect("first call");
        let second = api
            .invoke("files_stat", json!({ "path": "Cargo.toml" }), context)
            .expect("replay");
        assert!(!first.idempotent_replay);
        assert!(second.idempotent_replay);
        assert!(!first.changed);
        assert!(!second.changed);
        assert_eq!(first.data, second.data);
        assert_eq!(first.trace_id, second.trace_id);
    }

    #[test]
    fn dispatch_outcome_marks_only_consumed_events_as_changed() {
        let empty = DispatchOutcome::after_event_drain(json!({ "events": [] }));
        let consumed =
            DispatchOutcome::after_event_drain(json!({ "events": [{ "kind": "message" }] }));

        assert!(!empty.changed);
        assert!(consumed.changed);
    }

    #[test]
    fn typed_request_uses_the_same_core_contract() {
        let result = CoreApi::new()
            .invoke_request(
                CoreRequest::FilesStat {
                    path: "Cargo.toml".to_string(),
                },
                ExecutionContext {
                    trace_id: "typed-request".to_string(),
                    read_only: true,
                    ..ExecutionContext::default()
                },
            )
            .expect("typed request");
        assert_eq!(result.trace_id, "typed-request");
        assert_eq!(result.data["path"], "Cargo.toml");
        assert!(!result.changed);
    }

    #[test]
    fn expired_execution_deadline_fails_before_dispatch() {
        let error = CoreApi::new()
            .invoke(
                "files_stat",
                json!({ "path": "Cargo.toml" }),
                ExecutionContext {
                    deadline_unix_ms: Some(1),
                    ..ExecutionContext::default()
                },
            )
            .expect_err("expired context must fail");
        assert_eq!(error.kind, CoreErrorKind::Timeout);
    }
}
