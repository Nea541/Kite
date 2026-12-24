//! Windows-only presentation adapter over the shared Core API.
//!
//! GPUI windows own focus, dialogs, layout, and native pickers. Business state
//! and persistence are read and written through typed `CoreRequest`s here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, Local};
pub use kite_core::agent::{
    AgentCapabilities, AgentConnectionResult, AgentConnectionStatus, AgentContext,
    AgentContextMode, AgentConversation, AgentDiagnostics, AgentEnvironmentVariable,
    AgentLaunchRequest, AgentMenuCommand, AgentMessage, AgentMessageRole, AgentPath,
    AgentPermissionDecision, AgentPreset, AgentProfile, AgentProfileSnapshot, AgentRuntimeSnapshot,
    AgentRuntimeState, AgentSessionPhase, AgentSessionRestore, AgentSessionStore, AgentTransport,
    AgentWorkingDirectoryStatus, PermissionPolicy, WorkingDirectoryPolicy,
};
pub use kite_core::agent_review::{
    AgentAuditOutcome, AgentFileChange, AgentPermissionDecision as AgentReviewPermissionDecision,
    AgentPermissionRequest, AgentReview, AgentTransport as AgentReviewTransport,
    MAX_AGENT_RESULT_JSON_BYTES,
};
pub use kite_core::core_api::CoreErrorKind;
use kite_core::core_api::{
    CoreClient, CoreError, CoreRequest, CoreResult, ExecutionContext, MindmapConnectorKindDto,
    MindmapConversionOptionsDto, MindmapConversionPreviewDto, MindmapConversionResultDto,
    MindmapCoreDocumentDto, MindmapDocumentDto, MindmapGraphStructureDto, MindmapImportSourceDto,
    MindmapSceneDto, MindmapSheetSummaryDto,
};
pub use kite_core::devices::{DeviceSnapshot, PortableDevice, StorageVolume, VolumeKind};
pub use kite_core::document::{
    EditorRegistry, PROVIDER_IMAGE, PROVIDER_MARKDOWN, PROVIDER_TEXT, PROVIDER_VIDEO,
    PROVIDER_XMIND,
};
use kite_core::document_capability::logical_content_sha256;
pub use kite_core::favorites::FavoriteEntryDto;
pub use kite_core::fs::{
    DirectorySnapshot, EntryKind, FileEntry, SearchSnapshot, SortKey, sort_entries,
    sort_entries_if_needed, worse_status,
};
pub use kite_core::git::remote::{
    GitCredentials, GitFailure, GitFailureKind, GitFileChange as RemoteGitFileChange,
    GitOperationMonitor, GitOperationProgress, GitPullOptions, GitPullStrategy, GitPushOptions,
    GitPushPreview, GitRemote,
};
use kite_core::mindmap::MindmapDocument;
pub use kite_core::preview::is_video_preview_path;
use kite_core::search_capability::{SearchFiltersRequest, SearchScopeRequest};
#[cfg(windows)]
pub use kite_core::tool_registry::{DiscoveredTool, ToolAvailability, ToolCatalogStatus};
pub use kite_core::tool_registry::{ToolCatalog, ToolPolicy, ToolRole};
pub use kite_core::workbench::{
    DocumentTab, WORKBENCH_TAB_DOCUMENTS, WORKBENCH_TAB_FILES, WORKBENCH_TAB_GIT, WorkbenchTab,
    WorkbenchTabKind, document_paths_equal, plan_restored_files_tabs,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use kite_core::diff::{
    DiffContentKind, DiffEndpoint, DiffLine, DiffRow, DiffRowKind, DiffSyntaxKind, DiffSyntaxSpan,
    DiffWordRange, GitDiffDocument,
};
#[cfg(test)]
pub use kite_core::fs::VcsStatus;
pub use kite_core::fs::{SortSpec, VcsStatus as FileVcsStatus};
pub use kite_core::git::log::{
    GitCommitDetails, GitGraphContext, GitGraphEdge, GitGraphRow, GitGraphScope, GitLogCommit,
    GitLogFilter, GitLogPage, GitRef, GitRefKind, GitTreeEntry,
};
pub use kite_core::git::{
    GitChangeCounts, GitCommitState, GitCommitSummary, GitDiffLine, GitDiffLineKind,
    GitPathSummary, GitSigningMode,
};
pub use kite_core::git_branches::{
    GitBranch, GitBranchSnapshot, GitCompareResult, GitDirtyPolicy, GitHeadSummary,
    GitRefKind as GitBranchRefKind, GitTag, GitWorktree,
};
pub use kite_core::git_ops::{GitResetMode, GitStashEntry, GitStashSaveOptions};
pub use kite_core::git_rebase::{
    GitRebaseAction, GitRebaseCommit, GitRebaseOptions, GitRebasePlan, GitRebaseSpec,
    GitRebaseState, GitRebaseStatus, GitRebaseTodo,
};
pub use kite_core::platform::{
    HostPlatform, default_root_path, host_platform, paths_equal, root_directory,
};
pub use kite_core::text_editor;
pub use kite_core::ui_preferences::{AppearancePreference, ColumnGroupPreference, ColumnViewRule};
pub use kite_core::update_notes;
pub use kite_core::vcs_menu::{VcsMenuSnapshot, VcsMenuTool, VcsOperationControl};

#[cfg(windows)]
pub mod capture_window_ui {
    pub use kite_core::capture::{
        AnnotationColor, AnnotationDocument, AnnotationOperation, AnnotationOperationKind,
        AnnotationPoint, AnnotationRect, AnnotationStyle, CaptureAsset, CaptureRect, CaptureSource,
        CaptureSourceDescriptor, CaptureSourceKind, persist_temp_image,
    };
    pub use kite_core::preview::PreviewImageData;
}

pub mod preview_window_ui {
    pub use kite_core::capture::{
        DocumentReadResult, PreviewCapabilities, PreviewDocument, PreviewKind,
    };
    pub use kite_core::preview::PreviewImageData;
    pub use kite_core::preview_client::{
        LoadedPreview, PreviewClient, PreviewClientError, SaveDocumentAsRequest,
    };
    pub use kite_core::session::{
        PreviewTabSessionDto, PreviewWindowBoundsDto, PreviewWindowSessionDto,
    };

    pub const MAX_PREVIEW_WINDOW_TABS: usize = kite_core::session::MAX_PREVIEW_WINDOW_TABS;

    pub fn load_preview_window_state() -> Option<PreviewWindowSessionDto> {
        kite_core::session::load_preview_window_state()
    }

    pub fn save_preview_window_state(state: &PreviewWindowSessionDto) -> Result<(), String> {
        kite_core::session::save_preview_window_state(state)
    }

    pub fn clear_preview_window_state() {
        kite_core::session::clear_preview_window_state();
    }
}

static UI_CORE: OnceLock<CoreClient> = OnceLock::new();
// Updater checks and downloads can block on the network for up to tens of
// seconds. Keep them off the shared UI Core client so opening or editing
// Settings never waits behind a background update request.
static UPDATE_CORE: OnceLock<CoreClient> = OnceLock::new();
// Settings reads/writes are tiny local operations and must stay responsive
// even while file, preview, or update work is using the main UI client.
static SETTINGS_CORE: OnceLock<CoreClient> = OnceLock::new();
// Session snapshots are written on tab changes. Keep that synchronous write off
// the shared file/preview client so a busy background operation cannot make a
// new tab appear frozen.
static SESSION_CORE: OnceLock<CoreClient> = OnceLock::new();
static NEXT_UI_REQUEST: AtomicU64 = AtomicU64::new(1);

fn core() -> &'static CoreClient {
    UI_CORE.get_or_init(CoreClient::new)
}

fn update_core() -> &'static CoreClient {
    UPDATE_CORE.get_or_init(CoreClient::new)
}

fn settings_core() -> &'static CoreClient {
    SETTINGS_CORE.get_or_init(CoreClient::new)
}

fn session_core() -> &'static CoreClient {
    SESSION_CORE.get_or_init(CoreClient::new)
}
fn next_id(prefix: &str) -> String {
    let sequence = NEXT_UI_REQUEST.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{sequence}", std::process::id())
}
fn error_text(error: CoreError) -> String {
    match error.recovery.as_deref() {
        Some(recovery) if !recovery.trim().is_empty() => {
            format!("{}：{}（{}）", error.code, error.message, recovery)
        }
        _ => format!("{}：{}", error.code, error.message),
    }
}
fn read_core(request: CoreRequest) -> Result<Value, CoreError> {
    core()
        .invoke_request_with_context(
            request,
            ExecutionContext {
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map(|result| result.data)
}
fn read(request: CoreRequest) -> Result<Value, String> {
    read_core(request).map_err(error_text)
}
fn read_core_tool(tool: &str, arguments: Value) -> Result<Value, CoreError> {
    if is_vcs_repository_read_tool(tool) {
        return read_vcs_core_tool(tool, arguments);
    }
    core()
        .invoke_with_context(
            tool,
            arguments,
            ExecutionContext {
                read_only: true,
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map(|result| result.data)
}

fn is_vcs_repository_read_tool(tool: &str) -> bool {
    matches!(
        tool,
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
            | "svn_history"
    )
}

fn read_vcs_core_tool(tool: &str, arguments: Value) -> Result<Value, CoreError> {
    let arguments = arguments
        .as_object()
        .ok_or_else(|| CoreError::invalid_args("VCS tool arguments must be a JSON object"))?;
    kite_core::vcs_capability::invoke_read(tool, arguments, None)
}

fn read_vcs_core_request(request: CoreRequest) -> Result<Value, CoreError> {
    let (tool, arguments) = request.into_parts();
    read_vcs_core_tool(tool, arguments)
}

fn read_vcs_tool(tool: &str, arguments: Value) -> Result<Value, String> {
    read_vcs_core_tool(tool, arguments).map_err(error_text)
}

fn read_vcs_request(request: CoreRequest) -> Result<Value, String> {
    read_vcs_core_request(request).map_err(error_text)
}
fn write_on(client: &CoreClient, request: CoreRequest) -> Result<CoreResult, String> {
    client
        .invoke_request_with_context(
            request,
            ExecutionContext {
                trace_id: next_id("windows-ui"),
                idempotency_key: Some(next_id("windows-ui-write")),
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map_err(error_text)
}
fn write(request: CoreRequest) -> Result<CoreResult, String> {
    write_on(core(), request)
}
fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn timestamp_label(value: Option<u64>) -> String {
    value
        .and_then(|value| UNIX_EPOCH.checked_add(Duration::from_millis(value)))
        .map(|value| {
            let value: DateTime<Local> = value.into();
            value.format("%Y/%m/%d %H:%M").to_string()
        })
        .unwrap_or_else(|| "未知".to_string())
}
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0usize;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}
fn extension_for(path: &Path) -> String {
    path.extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}
fn type_label(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "文件夹".to_string();
    }
    let extension = extension_for(path);
    if extension.is_empty() {
        "文件".to_string()
    } else {
        format!("{} 文件", extension.to_uppercase())
    }
}
fn json_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}
fn json_u64(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchKindFilter {
    #[default]
    All,
    Folders,
    Documents,
    SourceCode,
    Markdown,
    Images,
    Media,
}
impl SearchKindFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Folders => "folders",
            Self::Documents => "documents",
            Self::SourceCode => "source_code",
            Self::Markdown => "markdown",
            Self::Images => "images",
            Self::Media => "media",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部项目",
            Self::Folders => "文件夹",
            Self::Documents => "文档",
            Self::SourceCode => "源代码",
            Self::Markdown => "Markdown",
            Self::Images => "图片",
            Self::Media => "媒体",
        }
    }
    pub fn compact_label(self) -> &'static str {
        match self {
            Self::All => "类型",
            Self::Folders => "文件夹",
            Self::Documents => "文档",
            Self::SourceCode => "代码",
            Self::Markdown => "MD",
            Self::Images => "图片",
            Self::Media => "媒体",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchTimeFilter {
    #[default]
    Any,
    Last24Hours,
    Last7Days,
    Last30Days,
}
impl SearchTimeFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "任意时间",
            Self::Last24Hours => "最近 24 小时",
            Self::Last7Days => "最近 7 天",
            Self::Last30Days => "最近 30 天",
        }
    }
    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Any => "时间",
            Self::Last24Hours => "24小时",
            Self::Last7Days => "7天",
            Self::Last30Days => "30天",
        }
    }
    fn seconds(self) -> Option<u64> {
        match self {
            Self::Any => None,
            Self::Last24Hours => Some(86400),
            Self::Last7Days => Some(604800),
            Self::Last30Days => Some(2592000),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchFilters {
    pub kind: SearchKindFilter,
    pub modified: SearchTimeFilter,
}
impl SearchFilters {
    pub fn is_default(self) -> bool {
        self.kind == SearchKindFilter::All && self.modified == SearchTimeFilter::Any
    }
    pub fn summary(self) -> Option<String> {
        (!self.is_default()).then(|| format!("{} · {}", self.kind.label(), self.modified.label()))
    }
    fn request(self) -> SearchFiltersRequest {
        SearchFiltersRequest {
            kind: Some(self.kind.as_str().to_string()),
            modified_within_seconds: self.modified.seconds(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct SearchFileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix_ms: Option<u64>,
}
impl SearchFileEntry {
    pub fn size_label(&self) -> String {
        if self.is_dir {
            String::new()
        } else {
            format_size(self.size)
        }
    }
    pub fn modified_label(&self) -> String {
        timestamp_label(self.modified_unix_ms)
    }
    pub fn type_label(&self) -> String {
        type_label(&self.path, self.is_dir)
    }
}
#[derive(Clone, Debug, Default)]
pub struct SearchNameResults {
    pub query: String,
    pub entries: Vec<SearchFileEntry>,
    pub truncated: bool,
    pub partial: bool,
}
#[derive(Clone, Debug)]
pub struct ContentSnippet {
    pub line_number: u64,
    pub column_start: Option<u64>,
    pub column_end: Option<u64>,
    pub text: String,
}
#[derive(Clone, Debug)]
pub struct ContentFileMatch {
    pub path: PathBuf,
    pub name: String,
    pub relative_path: String,
    pub size: u64,
    pub kind_label: String,
    pub match_count: u64,
    pub snippets: Vec<ContentSnippet>,
}
#[derive(Clone, Debug, Default)]
pub struct ContentSearchResults {
    pub query: String,
    pub files: Vec<ContentFileMatch>,
    pub total_matches: u64,
    pub partial: bool,
    pub truncated: bool,
}

pub fn search_names(
    request_id: &str,
    roots: Vec<PathBuf>,
    query: &str,
    filters: SearchFilters,
) -> Result<SearchNameResults, String> {
    let data = read(CoreRequest::SearchNames {
        request_id: Some(request_id.to_string()),
        scope: SearchScopeRequest {
            roots: roots
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        },
        query: query.to_string(),
        query_mode: Some("literal".to_string()),
        case_sensitive: Some(false),
        filters: Some(filters.request()),
        limit: Some(1000),
        wait_ms: Some(30_000),
    })?;
    parse_name_results(&data)
}
pub fn search_content(
    request_id: &str,
    roots: Vec<PathBuf>,
    query: &str,
    filters: SearchFilters,
) -> Result<ContentSearchResults, String> {
    let data = read(CoreRequest::SearchContent {
        request_id: Some(request_id.to_string()),
        scope: SearchScopeRequest {
            roots: roots
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        },
        query: query.to_string(),
        query_mode: Some("literal".to_string()),
        case_sensitive: Some(false),
        filters: Some(filters.request()),
        max_files: Some(50),
        wait_ms: Some(30_000),
    })?;
    parse_content_results(&data)
}
pub fn format_size_label(bytes: u64) -> String {
    format_size(bytes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolDefinitionView {
    pub tool_id: String,
    pub display_name: String,
    pub description: String,
    pub platform: String,
    pub launch_kind: String,
    pub executable_identity: Option<String>,
}

fn core_vcs_status(code: &str) -> Option<FileVcsStatus> {
    match code {
        "M" => Some(FileVcsStatus::Modified),
        "A" => Some(FileVcsStatus::Added),
        "D" => Some(FileVcsStatus::Deleted),
        "R" => Some(FileVcsStatus::Renamed),
        "?" => Some(FileVcsStatus::Untracked),
        "!" => Some(FileVcsStatus::Ignored),
        "C" => Some(FileVcsStatus::Conflicted),
        "P" => Some(FileVcsStatus::PropertyModified),
        "X" => Some(FileVcsStatus::External),
        _ => None,
    }
}

fn file_entry_from_capability(value: &Value) -> Option<FileEntry> {
    let path = PathBuf::from(json_string(value, "path")?);
    let is_dir = value.get("is_dir").and_then(Value::as_bool)?;
    let modified = value
        .get("modified_unix_ms")
        .and_then(Value::as_u64)
        .and_then(|value| UNIX_EPOCH.checked_add(Duration::from_millis(value)));
    Some(FileEntry {
        name: json_string(value, "name")?,
        kind: if is_dir {
            EntryKind::Directory
        } else {
            EntryKind::File
        },
        size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
        modified,
        extension: json_string(value, "extension").unwrap_or_default(),
        git_status: value
            .get("git_status")
            .and_then(Value::as_str)
            .and_then(core_vcs_status),
        svn_status: value
            .get("svn_status")
            .and_then(Value::as_str)
            .and_then(core_vcs_status),
        path,
    })
}

pub fn list_directory(path: &Path, sort: SortSpec) -> Result<DirectorySnapshot, String> {
    let sort_by = match sort.key {
        SortKey::Modified => "modified",
        SortKey::Kind => "kind",
        SortKey::Size => "size",
        SortKey::Name | SortKey::Vcs => "name",
    };
    let data = read(CoreRequest::FilesList {
        path: Some(path.to_string_lossy().into_owned()),
        sort_by: Some(sort_by.to_string()),
        ascending: Some(sort.ascending),
    })?;
    let entries = data
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(file_entry_from_capability)
        .collect::<Vec<_>>();
    Ok(DirectorySnapshot {
        path: PathBuf::from(
            json_string(&data, "path").unwrap_or_else(|| path.display().to_string()),
        ),
        entries,
        skipped: data.get("skipped").and_then(Value::as_u64).unwrap_or(1) as usize,
    })
}

pub fn search_directory_view(
    root: &Path,
    query: &str,
    sort: SortSpec,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Option<SearchSnapshot>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let results = search_names(
        &next_id("windows-directory-search"),
        vec![root.to_path_buf()],
        query,
        SearchFilters::default(),
    )?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let mut entries = results
        .entries
        .into_iter()
        .map(|entry| FileEntry {
            name: entry.name,
            kind: if entry.is_dir {
                EntryKind::Directory
            } else {
                EntryKind::File
            },
            size: entry.size,
            modified: entry
                .modified_unix_ms
                .and_then(|value| UNIX_EPOCH.checked_add(Duration::from_millis(value))),
            extension: entry
                .path
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            git_status: None,
            svn_status: None,
            path: entry.path,
        })
        .collect::<Vec<_>>();
    sort_entries(&mut entries, sort);
    Ok(Some(SearchSnapshot {
        root: root.to_path_buf(),
        query: results.query,
        entries,
        truncated: results.truncated,
    }))
}

pub fn validate_file_name(name: &str) -> Result<(), String> {
    kite_core::fs::validate_name(name).map_err(|error| error.to_string())
}

pub fn create_file(parent: &Path, name: &str) -> Result<PathBuf, String> {
    create_file_or_directory(parent, name, "file")
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    create_file_or_directory(parent, name, "directory")
}

fn create_file_or_directory(parent: &Path, name: &str, kind: &str) -> Result<PathBuf, String> {
    let result = write(CoreRequest::FilesCreate {
        parent: parent.to_string_lossy().into_owned(),
        name: name.to_string(),
        kind: kind.to_string(),
    })?;
    result
        .data
        .get("path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| "files_create 未返回路径".to_string())
}

pub fn open_file(path: &Path) -> Result<(), String> {
    write(CoreRequest::FilesOpen {
        path: path.to_string_lossy().into_owned(),
    })
    .map(|_| ())
}

pub fn tool_definitions() -> Result<Vec<ToolDefinitionView>, String> {
    let data = read(CoreRequest::ToolDefinitions {
        platform: Some("windows".to_string()),
    })?;
    data.get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|tool| {
            Some(ToolDefinitionView {
                tool_id: json_string(tool, "tool_id")?,
                display_name: json_string(tool, "display_name")?,
                description: json_string(tool, "description")?,
                platform: json_string(tool, "platform")?,
                launch_kind: json_string(tool, "launch_kind")?,
                executable_identity: tool
                    .get("executable_identity")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "tool_definitions 返回了无效工具".to_string())
}

#[cfg(windows)]
pub fn tool_catalog(
    role: ToolRole,
    paths: &[PathBuf],
    working_directory: &Path,
    catalog: &ToolCatalog,
    policy: &ToolPolicy,
) -> Result<ToolCatalog, String> {
    let targets = paths
        .iter()
        .map(|path| {
            let kind = if path.is_dir() {
                "directory"
            } else if kite_core::archive::is_supported_archive(path) {
                "archive"
            } else {
                "file"
            };
            json!({
                "path": path.to_string_lossy(),
                "name": path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()),
                "kind": kind,
            })
        })
        .collect::<Vec<_>>();
    let data = read(CoreRequest::ToolCatalog {
        platform: "windows".to_string(),
        role: role.as_str().to_string(),
        targets: Value::Array(targets),
        working_directory: working_directory.to_string_lossy().into_owned(),
        catalog: tool_catalog_value(catalog),
        policy: json!({
            "pinned": policy.pinned_tool_ids,
            "hidden": policy.hidden_tool_ids,
            "order": policy.user_order,
            "recent": policy.recent_tool_ids,
        }),
    })?;
    let mut tools = Vec::new();
    for result in data
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(tool_id) = json_string(result, "tool_id") else {
            continue;
        };
        let discovered = catalog
            .tools
            .iter()
            .find(|tool| tool.tool_id.eq_ignore_ascii_case(&tool_id));
        tools.push(DiscoveredTool {
            tool_id,
            status: ToolAvailability::Available,
            executable_or_bundle: discovered.and_then(|tool| tool.executable_or_bundle.clone()),
            version: discovered.and_then(|tool| tool.version.clone()),
        });
    }
    Ok(ToolCatalog {
        status: ToolCatalogStatus::Ready,
        tools,
    })
}

#[cfg(windows)]
pub fn tool_catalog_union(
    paths: &[PathBuf],
    working_directory: &Path,
    catalog: &ToolCatalog,
    policy: &ToolPolicy,
) -> Result<ToolCatalog, String> {
    let mut tools = BTreeMap::<String, DiscoveredTool>::new();
    for role in [
        ToolRole::Open,
        ToolRole::Compare,
        ToolRole::Merge,
        ToolRole::Execute,
    ] {
        let role_catalog = tool_catalog(role, paths, working_directory, catalog, policy)?;
        for tool in role_catalog.tools {
            tools
                .entry(tool.tool_id.to_ascii_lowercase())
                .or_insert(tool);
        }
    }
    Ok(ToolCatalog {
        status: ToolCatalogStatus::Ready,
        tools: tools.into_values().collect(),
    })
}

#[cfg(windows)]
fn tool_catalog_value(catalog: &ToolCatalog) -> Value {
    json!({
        "status": match catalog.status {
            ToolCatalogStatus::Ready => "ready",
            ToolCatalogStatus::Loading => "loading",
            ToolCatalogStatus::Unavailable => "unavailable",
        },
        "tools": catalog.tools.iter().map(|tool| json!({
            "tool_id": tool.tool_id,
            "status": tool.status.as_str(),
            "executable_or_bundle": tool.executable_or_bundle,
            "version": tool.version,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(windows)]
pub fn invoke_tool(
    tool_id: &str,
    role: ToolRole,
    paths: &[PathBuf],
    working_directory: &Path,
    resolved_executable: &Path,
) -> Result<(), String> {
    let targets = paths
        .iter()
        .map(|path| {
            json!({
                "path": path.to_string_lossy(),
                "name": path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()),
                "kind": if path.is_dir() { "directory" } else if kite_core::archive::is_supported_archive(path) { "archive" } else { "file" },
            })
        })
        .collect::<Vec<_>>();
    write(CoreRequest::ToolInvoke {
        platform: "windows".to_string(),
        tool_id: tool_id.to_string(),
        role: role.as_str().to_string(),
        targets: Value::Array(targets),
        working_directory: working_directory.to_string_lossy().into_owned(),
        resolved_executable: resolved_executable.to_string_lossy().into_owned(),
        repository_root: None,
    })
    .map(|_| ())
}

pub fn load_agent_profiles() -> Result<AgentProfileSnapshot, String> {
    read(CoreRequest::AgentProfilesList)
        .and_then(|data| serde_json::from_value(data).map_err(|error| error.to_string()))
}

pub fn agent_profile_default(snapshot: &AgentProfileSnapshot) -> Option<AgentProfile> {
    snapshot.default_profile().cloned()
}

pub fn load_default_agent_profile() -> Option<AgentProfile> {
    load_agent_profiles()
        .ok()
        .and_then(|snapshot| agent_profile_default(&snapshot))
}

pub fn new_agent_conversation_id() -> String {
    kite_core::agent::new_agent_conversation_id()
}

pub fn save_agent_profile(
    profile: AgentProfile,
    credential: Option<String>,
    clear_credential: bool,
) -> Result<AgentProfileSnapshot, String> {
    write(CoreRequest::AgentProfileSave {
        profile,
        credential,
        clear_credential: Some(clear_credential),
    })
    .and_then(|result| serde_json::from_value(result.data).map_err(|error| error.to_string()))
}

pub fn delete_agent_profile(
    profile_id: String,
    replacement_default_id: Option<String>,
) -> Result<AgentProfileSnapshot, String> {
    write(CoreRequest::AgentProfileDelete {
        profile_id,
        replacement_default_id,
    })
    .and_then(|result| serde_json::from_value(result.data).map_err(|error| error.to_string()))
}

pub fn duplicate_agent_profile(profile_id: String) -> Result<AgentProfileSnapshot, String> {
    write(CoreRequest::AgentProfileDuplicate { profile_id })
        .and_then(|result| serde_json::from_value(result.data).map_err(|error| error.to_string()))
}

pub fn set_default_agent_profile(profile_id: String) -> Result<AgentProfileSnapshot, String> {
    write(CoreRequest::AgentProfileSetDefault { profile_id })
        .and_then(|result| serde_json::from_value(result.data).map_err(|error| error.to_string()))
}

pub fn load_agent_presets() -> Result<Vec<AgentPreset>, String> {
    read(CoreRequest::AgentProfilePresets)
        .and_then(|data| serde_json::from_value(data).map_err(|error| error.to_string()))
}

pub fn agent_profile_from_preset(preset_id: &str) -> Result<AgentProfile, String> {
    read(CoreRequest::AgentProfileFromPreset {
        preset_id: preset_id.to_string(),
    })
    .and_then(|data| serde_json::from_value(data).map_err(|error| error.to_string()))
}

pub fn new_agent_profile(transport: AgentTransport) -> Result<AgentProfile, String> {
    let transport = serde_json::to_value(transport)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .ok_or_else(|| "Agent 接入方式无效".to_string())?;
    read(CoreRequest::AgentProfileNew { transport })
        .and_then(|data| serde_json::from_value(data).map_err(|error| error.to_string()))
}

pub fn empty_agent_diagnostics() -> AgentDiagnostics {
    AgentDiagnostics {
        generated_unix_ms: 0,
        config_path: String::new(),
        log_path: String::new(),
        profiles: Vec::new(),
        recent_entries: Vec::new(),
    }
}

pub fn load_agent_diagnostics() -> Result<AgentDiagnostics, String> {
    read(CoreRequest::AgentDiagnostics)
        .and_then(|data| serde_json::from_value(data).map_err(|error| error.to_string()))
}

pub fn clear_agent_diagnostics() -> Result<AgentDiagnostics, String> {
    write(CoreRequest::AgentDiagnosticsClear)
        .and_then(|result| serde_json::from_value(result.data).map_err(|error| error.to_string()))
}

pub fn test_agent_profile(
    profile: AgentProfile,
    credential: Option<String>,
) -> AgentConnectionResult {
    match read(CoreRequest::AgentConnectionTest {
        profile_id: None,
        profile: Some(profile),
        credential,
    }) {
        Ok(data) => serde_json::from_value(data).unwrap_or_else(|error| AgentConnectionResult {
            success: false,
            status: AgentConnectionStatus::Other,
            message: format!("Agent 连接测试结果无效：{error}"),
            agent_name: None,
            agent_version: None,
            protocol_version: None,
            capabilities: Vec::new(),
            auth_methods: Vec::new(),
            elapsed_ms: 0,
            session_supported: false,
            profile_save_supported: false,
        }),
        Err(error) => AgentConnectionResult {
            success: false,
            status: AgentConnectionStatus::Other,
            message: error,
            agent_name: None,
            agent_version: None,
            protocol_version: None,
            capabilities: Vec::new(),
            auth_methods: Vec::new(),
            elapsed_ms: 0,
            session_supported: false,
            profile_save_supported: false,
        },
    }
}

pub fn restore_agent_conversations() -> Result<AgentSessionRestore, String> {
    read(CoreRequest::AgentConversationRestore)
        .and_then(|data| serde_json::from_value(data).map_err(|error| error.to_string()))
}

pub fn restore_agent_conversations_or_default() -> AgentSessionRestore {
    restore_agent_conversations().unwrap_or_else(|error| AgentSessionRestore {
        store: AgentSessionStore::default(),
        session_path: String::new(),
        missing_paths: Vec::new(),
        profile_missing: false,
        working_directory_missing: false,
        warning: Some(error),
    })
}

pub fn save_agent_conversation(
    conversation: AgentConversation,
) -> Result<AgentSessionStore, String> {
    write(CoreRequest::AgentConversationSave { conversation })
        .and_then(|result| serde_json::from_value(result.data).map_err(|error| error.to_string()))
}

pub fn agent_path(path: impl Into<PathBuf>, is_dir: bool) -> AgentPath {
    let path = path.into();
    AgentPath::new(path, is_dir)
}

pub fn resolve_agent_context(
    profile_id: &str,
    primary_path: PathBuf,
    paths: Vec<AgentPath>,
    selected_working_directory: Option<&Path>,
) -> Result<AgentContext, String> {
    let data = read(CoreRequest::AgentWorkingDirectoryResolve {
        profile_id: Some(profile_id.to_string()),
        primary_path: primary_path.to_string_lossy().into_owned(),
        selected_working_directory: selected_working_directory
            .map(|path| path.to_string_lossy().into_owned()),
    })?;
    let status = data
        .get("status")
        .cloned()
        .ok_or_else(|| "agent_working_directory_resolve 未返回状态".to_string())
        .and_then(|value| {
            serde_json::from_value::<AgentWorkingDirectoryStatus>(value)
                .map_err(|error| error.to_string())
        })?;
    let working_directory = data.get("path").and_then(Value::as_str).map(PathBuf::from);
    let mut context = AgentContext::new(primary_path, paths, working_directory.clone())?;
    context.working_directory = working_directory.unwrap_or_default();
    context.working_directory_status = status;
    context.working_directory_message = data
        .get("message")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    Ok(context)
}

pub fn agent_launch_request(
    command: kite_core::agent::AgentMenuCommand,
    primary_path: PathBuf,
    paths: Vec<AgentPath>,
    profile_id: &str,
) -> Result<AgentLaunchRequest, String> {
    let context = resolve_agent_context(profile_id, primary_path, paths, None)?;
    Ok(AgentLaunchRequest {
        command,
        prompt: command.prompt().to_string(),
        context,
    })
}

pub fn load_favorites() -> Vec<FavoriteEntryDto> {
    read(CoreRequest::FavoritesList)
        .ok()
        .and_then(|data| data.get("entries").cloned())
        .and_then(|entries| serde_json::from_value(entries).ok())
        .unwrap_or_default()
}

pub fn add_favorite(path: &Path, name: &str, is_directory: bool) -> Result<bool, String> {
    write(CoreRequest::FavoritesAdd {
        path: path.to_string_lossy().into_owned(),
        name: name.to_string(),
        is_directory,
    })
    .map(|result| {
        result
            .data
            .get("added")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    })
}

pub fn remove_favorite(path: &Path) -> Result<bool, String> {
    write(CoreRequest::FavoritesRemove {
        path: path.to_string_lossy().into_owned(),
    })
    .map(|result| {
        result
            .data
            .get("removed")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    })
}

#[cfg(windows)]
pub fn load_open_with_recent_application_ids() -> Vec<String> {
    load_ui_preferences().open_with_recent_application_ids
}

#[cfg(windows)]
pub fn record_open_with_recent_application(application_id: &str) -> Result<(), String> {
    let application_id = application_id.to_string();
    update_ui_preferences(move |preferences| {
        preferences
            .open_with_recent_application_ids
            .retain(|existing| existing != &application_id);
        preferences
            .open_with_recent_application_ids
            .insert(0, application_id.clone());
        preferences.open_with_recent_application_ids.truncate(5);
    })
}

#[cfg(windows)]
pub fn save_open_with_recent_application_ids(application_ids: &[String]) -> Result<(), String> {
    let application_ids = application_ids.iter().take(5).cloned().collect::<Vec<_>>();
    update_ui_preferences(move |preferences| {
        preferences.open_with_recent_application_ids = application_ids.clone();
    })
}

pub fn rebuild_search_index(roots: Vec<PathBuf>) -> Result<(), String> {
    let request_id = next_id("windows-search-rebuild");
    let result = write(CoreRequest::SearchRebuild {
        roots: roots
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        request_id: Some(request_id.clone()),
        indices: Some(vec!["name".to_string(), "content".to_string()]),
        mode: Some("incremental".to_string()),
        wait_ms: Some(0),
    })?;
    let _ = result;
    Ok(())
}

pub fn cancel_search(request_id: &str) -> Result<(), String> {
    write(CoreRequest::SearchCancel {
        request_id: request_id.to_string(),
    })
    .map(|_| ())
}
pub fn search_progress_summary(request_id: &str) -> Option<String> {
    let data = read(CoreRequest::SearchStatus {
        roots: None,
        indices: None,
        request_id: Some(request_id.to_string()),
        include_request_result: Some(false),
    })
    .ok()?;
    let progress = data.get("request")?.get("progress")?;
    Some(format!(
        "{} · {}",
        json_string(progress, "phase").unwrap_or_else(|| "running".into()),
        json_u64(progress, "processed").unwrap_or(0)
    ))
}
fn parse_name_results(data: &Value) -> Result<SearchNameResults, String> {
    let state = json_string(data, "state").unwrap_or_default();
    if state == "failed" {
        return Err(
            json_string(data.get("error").unwrap_or(&Value::Null), "message")
                .unwrap_or_else(|| "搜索失败".into()),
        );
    }
    let result = data
        .get("result")
        .ok_or_else(|| "搜索尚未完成".to_string())?;
    let entries = result
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = PathBuf::from(json_string(entry, "path")?);
            Some(SearchFileEntry {
                name: json_string(entry, "name")?,
                is_dir: json_string(entry, "kind").as_deref() == Some("directory"),
                size: json_u64(entry, "size_bytes").unwrap_or(0),
                modified_unix_ms: entry
                    .get("modified_at_unix_ms")
                    .and_then(Value::as_i64)
                    .and_then(|v| u64::try_from(v).ok()),
                path,
            })
        })
        .collect::<Vec<_>>();
    Ok(SearchNameResults {
        query: json_string(result, "query").unwrap_or_default(),
        truncated: result
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        partial: result
            .get("partial")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        entries,
    })
}
fn parse_content_results(data: &Value) -> Result<ContentSearchResults, String> {
    let state = json_string(data, "state").unwrap_or_default();
    if state == "failed" {
        return Err(
            json_string(data.get("error").unwrap_or(&Value::Null), "message")
                .unwrap_or_else(|| "内容搜索失败".into()),
        );
    }
    let result = data
        .get("result")
        .ok_or_else(|| "内容搜索尚未完成".to_string())?;
    let files = result
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let path = PathBuf::from(json_string(file, "path")?);
            let name = json_string(file, "name").unwrap_or_else(|| {
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            let snippets = file
                .get("snippets")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|snippet| {
                    Some(ContentSnippet {
                        line_number: json_u64(snippet, "line_number")?,
                        column_start: json_u64(snippet, "column_start"),
                        column_end: json_u64(snippet, "column_end"),
                        text: json_string(snippet, "text")?,
                    })
                })
                .collect();
            Some(ContentFileMatch {
                kind_label: type_label(&path, false),
                size: json_u64(file, "size_bytes").unwrap_or(0),
                match_count: json_u64(file, "match_count").unwrap_or(0),
                relative_path: json_string(file, "relative_path").unwrap_or_default(),
                name,
                path,
                snippets,
            })
        })
        .collect::<Vec<_>>();
    Ok(ContentSearchResults {
        query: json_string(result, "query").unwrap_or_default(),
        total_matches: json_u64(result, "total_matches").unwrap_or(0),
        partial: result
            .get("partial")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        truncated: result
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        files,
    })
}

// ---------------------------------------------------------------------------
// Preview and document capabilities
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiCapabilityError {
    pub code: String,
    pub message: String,
    pub recovery: Option<String>,
}

impl std::fmt::Display for UiCapabilityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.recovery.as_deref() {
            Some(recovery) if !recovery.trim().is_empty() => {
                write!(formatter, "{}：{}（{}）", self.code, self.message, recovery)
            }
            _ => write!(formatter, "{}：{}", self.code, self.message),
        }
    }
}

impl std::error::Error for UiCapabilityError {}

impl UiCapabilityError {
    pub fn is_code(&self, code: &str) -> bool {
        self.code == code
    }
}

fn capability_error(error: CoreError) -> UiCapabilityError {
    UiCapabilityError {
        code: error.code,
        message: error.message,
        recovery: error.recovery.map(Into::into),
    }
}

fn local_capability_error(code: &str, message: impl Into<String>) -> UiCapabilityError {
    UiCapabilityError {
        code: code.to_string(),
        message: message.into(),
        recovery: None,
    }
}

fn invoke_read_on(client: &CoreClient, request: CoreRequest) -> Result<Value, UiCapabilityError> {
    client
        .invoke_request_with_context(
            request,
            ExecutionContext {
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map(|result| result.data)
        .map_err(capability_error)
}

fn invoke_write_on(
    client: &CoreClient,
    request: CoreRequest,
    confirmed: bool,
) -> Result<CoreResult, UiCapabilityError> {
    client
        .invoke_request_with_context(
            request,
            ExecutionContext {
                trace_id: next_id("windows-content-ui"),
                idempotency_key: Some(next_id("windows-content-ui-write")),
                confirmed,
                ..ExecutionContext::default()
            },
        )
        .map_err(capability_error)
}

fn invoke_read_value(request: CoreRequest) -> Result<Value, UiCapabilityError> {
    invoke_read_on(core(), request)
}

fn invoke_write_value(
    request: CoreRequest,
    confirmed: bool,
) -> Result<CoreResult, UiCapabilityError> {
    invoke_write_on(core(), request, confirmed)
}

fn invoke_update_read(request: CoreRequest) -> Result<Value, UiCapabilityError> {
    invoke_read_on(update_core(), request)
}

fn invoke_update_write(
    request: CoreRequest,
    confirmed: bool,
) -> Result<CoreResult, UiCapabilityError> {
    invoke_write_on(update_core(), request, confirmed)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentUiState {
    pub revision: String,
    pub read_only: bool,
    pub dirty: bool,
    pub external_changed: bool,
    pub save_failed: bool,
    pub external_change_acknowledged: bool,
    pub baseline_logical_sha256: String,
    pub baseline_disk_sha256: String,
    pub disk_sha256: Option<String>,
    pub working_copy_sha256: Option<String>,
    pub change_token: Option<String>,
    pub external_change_kind: Option<String>,
    pub recovery_options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentUiDescriptor {
    pub document_id: String,
    pub path: Option<PathBuf>,
    pub display_name: String,
    pub content_class: String,
    pub language: String,
    pub provider_id: String,
    pub view_kind: String,
    pub can_edit: bool,
    pub can_save_as: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentUiContent {
    pub text: String,
    pub line_ending: String,
    pub has_bom: bool,
    pub logical_sha256: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentUiSession {
    pub descriptor: DocumentUiDescriptor,
    pub state: DocumentUiState,
    pub content: Option<DocumentUiContent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentUiOpenOutcome {
    Opened(Box<DocumentUiSession>),
    ExternalRequired(DocumentUiDescriptor),
}

#[derive(Clone, Debug)]
pub struct MindmapUiContent {
    pub content_json: String,
    pub source_sha256: String,
    pub content_sha256: String,
    pub document: MindmapDocumentDto,
    pub core_document: MindmapCoreDocumentDto,
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

#[derive(Clone, Debug)]
pub struct MindmapUiSession {
    pub descriptor: DocumentUiDescriptor,
    pub state: DocumentUiState,
    pub content: MindmapUiContent,
    pub recovery_pending: bool,
}

fn mindmap_document_dto(
    descriptor: &DocumentUiDescriptor,
    content_json: &str,
    source_sha256: &str,
    entry_count: usize,
) -> Result<(MindmapDocumentDto, MindmapCoreDocumentDto), UiCapabilityError> {
    let document = MindmapDocument::from_content_json(content_json)
        .map_err(|error| local_capability_error("mindmap_response_invalid", error.to_string()))?;
    let core_document = MindmapCoreDocumentDto {
        source_sha256: source_sha256.to_string(),
        sheet_count: u32::try_from(document.sheets.len()).unwrap_or(u32::MAX),
        topic_count: u32::try_from(document.topic_count()).unwrap_or(u32::MAX),
        max_depth: u32::try_from(document.max_depth()).unwrap_or(u32::MAX),
        sheets: document
            .sheets
            .iter()
            .map(|sheet| MindmapSheetSummaryDto {
                index: u32::try_from(sheet.index).unwrap_or(u32::MAX),
                id: sheet.id.clone(),
                title: sheet.title.clone(),
                root_topic_id: sheet.root_topic_id.clone(),
                topic_count: u32::try_from(sheet.topics.len()).unwrap_or(u32::MAX),
                max_depth: u32::try_from(
                    sheet
                        .topics
                        .values()
                        .map(|topic| topic.depth)
                        .max()
                        .unwrap_or(0),
                )
                .unwrap_or(u32::MAX),
            })
            .collect(),
    };
    let dto = MindmapDocumentDto {
        path: descriptor
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        content_json: content_json.to_string(),
        source_sha256: source_sha256.to_string(),
        sheet_count: core_document.sheet_count,
        entry_count: u32::try_from(entry_count).unwrap_or(u32::MAX),
    };
    Ok((dto, core_document))
}

fn parse_mindmap_content(
    value: &Value,
    descriptor: &DocumentUiDescriptor,
    state: &DocumentUiState,
) -> Result<MindmapUiContent, UiCapabilityError> {
    if json_string(value, "kind").as_deref() != Some("mindmap") {
        return Err(local_capability_error(
            "mindmap_response_invalid",
            "Mindmap 响应缺少 content.kind=mindmap",
        ));
    }
    let content_json = json_string(value, "content_json").ok_or_else(|| {
        local_capability_error("mindmap_response_invalid", "Mindmap 响应缺少 content_json")
    })?;
    let source_sha256 = state.baseline_disk_sha256.clone();
    let entry_count = json_u64(value, "entry_count").unwrap_or(0) as usize;
    let history = value.get("history").unwrap_or(&Value::Null);
    let (document, core_document) =
        mindmap_document_dto(descriptor, &content_json, &source_sha256, entry_count)?;
    Ok(MindmapUiContent {
        content_sha256: logical_content_sha256(&content_json),
        content_json,
        source_sha256,
        document,
        core_document,
        can_undo: history
            .get("can_undo")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        can_redo: history
            .get("can_redo")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        undo_depth: json_u64(history, "undo_depth").unwrap_or(0) as usize,
        redo_depth: json_u64(history, "redo_depth").unwrap_or(0) as usize,
    })
}

fn parse_mindmap_session(data: &Value) -> Result<MindmapUiSession, UiCapabilityError> {
    let descriptor = parse_document_descriptor(data.get("document").ok_or_else(|| {
        local_capability_error("mindmap_response_invalid", "Mindmap 响应缺少 document")
    })?)?;
    let state = parse_document_state(data.get("state").ok_or_else(|| {
        local_capability_error("mindmap_response_invalid", "Mindmap 响应缺少 state")
    })?)?;
    let content_value = data.get("content").ok_or_else(|| {
        local_capability_error("mindmap_response_invalid", "Mindmap 响应缺少 content")
    })?;
    let content = parse_mindmap_content(content_value, &descriptor, &state)?;
    Ok(MindmapUiSession {
        descriptor,
        state,
        content,
        recovery_pending: false,
    })
}

fn merge_mindmap_session(
    session: &MindmapUiSession,
    data: &Value,
) -> Result<MindmapUiSession, UiCapabilityError> {
    let descriptor = parse_document_descriptor(data.get("document").ok_or_else(|| {
        local_capability_error("mindmap_response_invalid", "Mindmap 响应缺少 document")
    })?)?;
    let state = parse_document_state(data.get("state").ok_or_else(|| {
        local_capability_error("mindmap_response_invalid", "Mindmap 响应缺少 state")
    })?)?;
    let content = if let Some(value) = data
        .get("content")
        .filter(|value| value.get("kind").and_then(Value::as_str) == Some("mindmap"))
    {
        parse_mindmap_content(value, &descriptor, &state)?
    } else {
        let source_sha256 = state.baseline_disk_sha256.clone();
        let (document, core_document) = mindmap_document_dto(
            &descriptor,
            &session.content.content_json,
            &source_sha256,
            session.content.document.entry_count as usize,
        )?;
        MindmapUiContent {
            content_json: session.content.content_json.clone(),
            content_sha256: logical_content_sha256(&session.content.content_json),
            source_sha256,
            document,
            core_document,
            can_undo: session.content.can_undo,
            can_redo: session.content.can_redo,
            undo_depth: session.content.undo_depth,
            redo_depth: session.content.redo_depth,
        }
    };
    Ok(MindmapUiSession {
        recovery_pending: session.recovery_pending && state.dirty,
        descriptor,
        state,
        content,
    })
}

pub fn open_mindmap_document(path: &Path) -> Result<MindmapUiSession, UiCapabilityError> {
    let result = invoke_write_value(
        CoreRequest::DocumentOpen {
            path: Some(path.to_string_lossy().into_owned()),
            mode: Some("edit".into()),
            working_directory: None,
            mime_hint: None,
            provider_hint: Some("xmind".into()),
            include_content: Some(true),
            untitled: None,
        },
        true,
    )?;
    if json_string(&result.data, "outcome").as_deref() == Some("external_required") {
        return Err(local_capability_error(
            "mindmap_provider_unavailable",
            "XMind 文档被解析为非 Mindmap Provider",
        ));
    }
    let mut session = parse_mindmap_session(&result.data)?;
    session.recovery_pending = mindmap_recovery_pending(&mindmap_recovery_path(path));
    Ok(session)
}

pub fn mindmap_status(session: &MindmapUiSession) -> Result<DocumentUiSession, UiCapabilityError> {
    document_status(
        &session.descriptor.document_id,
        Some(session.content.content_sha256.as_str()),
    )
}

pub fn save_mindmap_document(
    session: &MindmapUiSession,
) -> Result<MindmapUiSession, UiCapabilityError> {
    let result = invoke_write_value(
        CoreRequest::DocumentSave {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            mode: Some("save".into()),
            destination_path: None,
            working_directory: None,
            content: session.content.content_json.clone(),
            content_sha256: session.content.content_sha256.clone(),
            change_token: None,
            expected_target_disk_sha256: None,
            overwrite: None,
        },
        true,
    )?;
    merge_mindmap_session(session, &result.data)
}

pub fn save_mindmap_document_as(
    session: &MindmapUiSession,
    destination: &Path,
    overwrite_confirmed: bool,
) -> Result<MindmapUiSession, UiCapabilityError> {
    let expected_target_disk_sha256 = if destination.exists() {
        Some(
            inspect_preview(destination, false, false, 1, 1, 1)?
                .disk_sha256
                .ok_or_else(|| {
                    local_capability_error("document_target_changed", "无法读取目标文件指纹")
                })?,
        )
    } else {
        None
    };
    let exists = expected_target_disk_sha256.is_some();
    let result = invoke_write_value(
        CoreRequest::DocumentSave {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            mode: Some("save_as".into()),
            destination_path: Some(destination.to_string_lossy().into_owned()),
            working_directory: None,
            content: session.content.content_json.clone(),
            content_sha256: session.content.content_sha256.clone(),
            change_token: None,
            expected_target_disk_sha256,
            overwrite: Some(exists && overwrite_confirmed),
        },
        overwrite_confirmed,
    )?;
    merge_mindmap_session(session, &result.data)
}

pub fn mindmap_edit(
    session: &MindmapUiSession,
    sheet_index: u32,
    request: Value,
) -> Result<MindmapUiSession, UiCapabilityError> {
    let result = invoke_write_value(
        CoreRequest::MindmapContent {
            content_json: session.content.content_json.clone(),
            sheet_index,
            request,
        },
        true,
    )?;
    let content_json = json_string(&result.data, "content_json").ok_or_else(|| {
        local_capability_error(
            "mindmap_response_invalid",
            "Mindmap content 响应缺少 content_json",
        )
    })?;
    let content_sha256 = logical_content_sha256(&content_json);
    let status = document_status(&session.descriptor.document_id, Some(&content_sha256))?;
    let source_sha256 = status.state.baseline_disk_sha256.clone();
    let (document, core_document) = mindmap_document_dto(
        &status.descriptor,
        &content_json,
        &source_sha256,
        session.content.document.entry_count as usize,
    )?;
    Ok(MindmapUiSession {
        descriptor: status.descriptor,
        state: status.state,
        content: MindmapUiContent {
            content_json,
            source_sha256,
            content_sha256,
            document,
            core_document,
            can_undo: session.content.can_undo,
            can_redo: session.content.can_redo,
            undo_depth: session.content.undo_depth,
            redo_depth: session.content.redo_depth,
        },
        recovery_pending: false,
    })
}

pub fn mindmap_working_copy(
    session: &MindmapUiSession,
    content_json: String,
) -> Result<MindmapUiSession, UiCapabilityError> {
    let content_sha256 = logical_content_sha256(&content_json);
    let status = document_status(&session.descriptor.document_id, Some(&content_sha256))?;
    let source_sha256 = status.state.baseline_disk_sha256.clone();
    let (document, core_document) = mindmap_document_dto(
        &status.descriptor,
        &content_json,
        &source_sha256,
        session.content.document.entry_count as usize,
    )?;
    Ok(MindmapUiSession {
        descriptor: status.descriptor,
        state: status.state,
        content: MindmapUiContent {
            content_json,
            source_sha256,
            content_sha256,
            document,
            core_document,
            can_undo: session.content.can_undo,
            can_redo: session.content.can_redo,
            undo_depth: session.content.undo_depth,
            redo_depth: session.content.redo_depth,
        },
        recovery_pending: false,
    })
}

pub fn mindmap_scene(
    session: &MindmapUiSession,
    sheet_index: u32,
    collapsed_topic_ids: Vec<String>,
    structure: MindmapGraphStructureDto,
    connector_kind: MindmapConnectorKindDto,
    zoom: f64,
) -> Result<MindmapSceneDto, UiCapabilityError> {
    let result = invoke_read_value(CoreRequest::MindmapContent {
        content_json: session.content.content_json.clone(),
        sheet_index,
        request: json!({
            "operation": "scene",
            "collapsed_topic_ids": collapsed_topic_ids,
            "structure": structure,
            "connector_kind": connector_kind,
            "zoom": zoom,
        }),
    })?;
    let scene_json = json_string(&result, "scene_json").ok_or_else(|| {
        local_capability_error(
            "mindmap_response_invalid",
            "Mindmap scene 响应缺少 scene_json",
        )
    })?;
    let scene: Value = serde_json::from_str(&scene_json)
        .map_err(|error| local_capability_error("mindmap_response_invalid", error.to_string()))?;
    let sheet = session
        .content
        .core_document
        .sheets
        .get(sheet_index as usize)
        .ok_or_else(|| {
            local_capability_error("mindmap_response_invalid", "Mindmap sheet 不存在")
        })?;
    Ok(MindmapSceneDto {
        schema_version: json_u64(&scene, "schemaVersion").unwrap_or(1) as u32,
        sheet_index,
        sheet_id: sheet.id.clone(),
        sheet_title: sheet.title.clone(),
        structure,
        connector_kind,
        zoom,
        node_count: scene
            .get("nodes")
            .and_then(Value::as_array)
            .map_or(0, |nodes| nodes.len() as u32),
        edge_count: scene
            .get("edges")
            .and_then(Value::as_array)
            .map_or(0, |edges| edges.len() as u32),
        scene_json,
    })
}

pub fn mindmap_resource(
    session: &MindmapUiSession,
    resource_href: &str,
) -> Result<Option<Vec<u8>>, UiCapabilityError> {
    let data = invoke_read_value(CoreRequest::MindmapContent {
        content_json: session.content.content_json.clone(),
        sheet_index: 0,
        request: json!({
            "operation": "resource",
            "source_path": session.descriptor.path.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "expected_source_sha256": session.content.source_sha256,
            "resource_href": resource_href,
        }),
    })?;
    if data.get("found").and_then(Value::as_bool) != Some(true) {
        return Ok(None);
    }
    let encoded = json_string(&data, "bytes_base64").ok_or_else(|| {
        local_capability_error(
            "mindmap_response_invalid",
            "Mindmap resource 缺少 bytes_base64",
        )
    })?;
    BASE64.decode(encoded).map(Some).map_err(|error| {
        local_capability_error("mindmap_resource_decode_failed", error.to_string())
    })
}

pub fn mindmap_recovery_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled.xmind".to_string());
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{file_name}.recovery.json"))
}

pub fn mindmap_recovery_pending(journal_path: &Path) -> bool {
    mindmap_recovery_read(journal_path)
        .ok()
        .and_then(|recovery| recovery.get("has_unsaved_changes").and_then(Value::as_bool))
        .unwrap_or(false)
}

pub fn mindmap_recovery_write(
    source_path: &Path,
    expected_source_sha256: &str,
    content_json: &str,
    journal_path: &Path,
) -> Result<Value, UiCapabilityError> {
    invoke_write_value(
        CoreRequest::MindmapContent {
            content_json: content_json.to_string(),
            sheet_index: 0,
            request: json!({
                "operation": "recovery_write",
                "source_path": source_path.to_string_lossy(),
                "expected_source_sha256": expected_source_sha256,
                "content_json": content_json,
                "journal_path": journal_path.to_string_lossy(),
            }),
        },
        true,
    )
    .map(|result| result.data)
}

pub fn mindmap_recovery_read(journal_path: &Path) -> Result<Value, UiCapabilityError> {
    invoke_read_value(CoreRequest::MindmapContent {
        content_json: "[]".to_string(),
        sheet_index: 0,
        request: json!({
            "operation": "recovery_read",
            "journal_path": journal_path.to_string_lossy(),
        }),
    })
}

pub fn mindmap_recovery_discard(
    journal_path: &Path,
    content_json: String,
) -> Result<(), UiCapabilityError> {
    invoke_write_value(
        CoreRequest::MindmapContent {
            content_json,
            sheet_index: 0,
            request: json!({
                "operation": "recovery_discard",
                "journal_path": journal_path.to_string_lossy(),
            }),
        },
        true,
    )?;
    Ok(())
}

pub fn mindmap_import_source(
    source_path: &Path,
) -> Result<MindmapImportSourceDto, UiCapabilityError> {
    let data = invoke_read_value(CoreRequest::MindmapImportInspect {
        operation: "detect".into(),
        source_path: Some(source_path.to_string_lossy().into_owned()),
        options: None,
    })?;
    let source = data.get("source").cloned().unwrap_or(Value::Null);
    if source.is_null() {
        return Err(local_capability_error(
            "mindmap_import_unsupported",
            "该文件类型没有可用的 Mindmap 转换适配器",
        ));
    }
    serde_json::from_value(source)
        .map_err(|error| local_capability_error("mindmap_response_invalid", error.to_string()))
}

pub fn mindmap_import_preview(
    source_path: &Path,
    options: MindmapConversionOptionsDto,
) -> Result<MindmapConversionPreviewDto, UiCapabilityError> {
    let data = invoke_read_value(CoreRequest::MindmapImportInspect {
        operation: "preview".into(),
        source_path: Some(source_path.to_string_lossy().into_owned()),
        options: Some(options),
    })?;
    serde_json::from_value(data)
        .map_err(|error| local_capability_error("mindmap_response_invalid", error.to_string()))
}

pub fn mindmap_import_convert(
    source_path: &Path,
    expected_source_sha256: &str,
    output_path: &Path,
    overwrite: bool,
    options: MindmapConversionOptionsDto,
) -> Result<MindmapConversionResultDto, UiCapabilityError> {
    let result = invoke_write_value(
        CoreRequest::MindmapImportConvert {
            source_path: source_path.to_string_lossy().into_owned(),
            expected_source_sha256: expected_source_sha256.to_string(),
            output_path: output_path.to_string_lossy().into_owned(),
            overwrite: Some(overwrite),
            options: Some(options),
        },
        overwrite,
    )?;
    serde_json::from_value(result.data)
        .map_err(|error| local_capability_error("mindmap_response_invalid", error.to_string()))
}

#[cfg(test)]
pub fn test_apply_mindmap_sheet_edit_content(
    content_json: String,
    sheet_index: u32,
    edit: kite_core::core_api::MindmapSheetEditDto,
) -> Result<String, String> {
    let arguments = serde_json::json!({
        "content_json": content_json,
        "sheet_index": sheet_index,
        "request": {
            "operation": "sheet_edit",
            "edit": edit,
        }
    });
    let arguments = arguments
        .as_object()
        .cloned()
        .ok_or_else(|| "invalid arguments".to_string())?;
    let value =
        kite_core::mindmap_capability::content(&arguments).map_err(|error| error.to_string())?;
    value
        .get("content_json")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| "mindmap content response missing content_json".to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewUiImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewUiBody {
    Markdown {
        content: String,
        truncated: bool,
    },
    Text {
        content: String,
        truncated: bool,
    },
    Image {
        image: Option<PreviewUiImage>,
        source_width: u32,
        source_height: u32,
    },
    Video,
    Unsupported {
        reason: String,
    },
    External {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewUiInspection {
    pub descriptor: DocumentUiDescriptor,
    pub disk_sha256: Option<String>,
    pub body: PreviewUiBody,
    pub warnings: Vec<String>,
}

fn parse_document_descriptor(value: &Value) -> Result<DocumentUiDescriptor, UiCapabilityError> {
    let document_id = json_string(value, "document_id").ok_or_else(|| {
        local_capability_error("document_response_invalid", "文档响应缺少 document_id")
    })?;
    let display_name = json_string(value, "display_name").unwrap_or_else(|| "Untitled".into());
    let path = json_string(value, "path").map(PathBuf::from);
    Ok(DocumentUiDescriptor {
        document_id,
        path,
        display_name,
        content_class: json_string(value, "content_class").unwrap_or_else(|| "external".into()),
        language: json_string(value, "language").unwrap_or_else(|| "text".into()),
        provider_id: json_string(value, "provider_id").unwrap_or_else(|| "external".into()),
        view_kind: json_string(value, "view_kind").unwrap_or_else(|| "external".into()),
        can_edit: value
            .get("capabilities")
            .and_then(|capabilities| capabilities.get("can_edit"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        can_save_as: value
            .get("capabilities")
            .and_then(|capabilities| capabilities.get("can_save_as"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_document_state(value: &Value) -> Result<DocumentUiState, UiCapabilityError> {
    let baseline = value.get("baseline").unwrap_or(&Value::Null);
    let disk = value.get("disk").unwrap_or(&Value::Null);
    let external_change = value.get("external_change").unwrap_or(&Value::Null);
    Ok(DocumentUiState {
        revision: json_string(value, "revision").unwrap_or_default(),
        read_only: value
            .get("read_only")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        dirty: value.get("dirty").and_then(Value::as_bool).unwrap_or(false),
        external_changed: value
            .get("external_changed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        save_failed: value
            .get("save_failed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        external_change_acknowledged: value
            .get("external_change_acknowledged")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        baseline_logical_sha256: json_string(baseline, "logical_sha256").unwrap_or_default(),
        baseline_disk_sha256: json_string(baseline, "disk_sha256").unwrap_or_default(),
        disk_sha256: json_string(disk, "disk_sha256"),
        working_copy_sha256: json_string(value, "working_copy_sha256"),
        change_token: json_string(external_change, "change_token"),
        external_change_kind: json_string(external_change, "kind"),
        recovery_options: value
            .get("recovery_options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect(),
    })
}

fn parse_document_content(value: &Value) -> Option<DocumentUiContent> {
    if value.is_null() || json_string(value, "kind").as_deref() != Some("text") {
        return None;
    }
    Some(DocumentUiContent {
        text: json_string(value, "text").unwrap_or_default(),
        line_ending: json_string(value, "line_ending").unwrap_or_else(|| "lf".into()),
        has_bom: value
            .get("has_bom")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        logical_sha256: json_string(value, "logical_sha256").unwrap_or_default(),
        truncated: value
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_document_session(data: &Value) -> Result<DocumentUiSession, UiCapabilityError> {
    let descriptor = parse_document_descriptor(data.get("document").ok_or_else(|| {
        local_capability_error("document_response_invalid", "文档响应缺少 document")
    })?)?;
    let state = parse_document_state(data.get("state").ok_or_else(|| {
        local_capability_error("document_response_invalid", "文档响应缺少 state")
    })?)?;
    Ok(DocumentUiSession {
        descriptor,
        state,
        content: data.get("content").and_then(parse_document_content),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkbenchDocumentResolution {
    pub descriptor: DocumentUiDescriptor,
    pub external_required: bool,
    pub session: Option<DocumentUiSession>,
}

pub fn resolve_workbench_document(
    path: &Path,
    provider_hint: Option<&str>,
) -> Result<WorkbenchDocumentResolution, UiCapabilityError> {
    let data = invoke_read_value(CoreRequest::DocumentResolve {
        path: path.to_string_lossy().into_owned(),
        working_directory: None,
        mime_hint: None,
        provider_hint: provider_hint.map(ToOwned::to_owned),
    })?;
    Ok(WorkbenchDocumentResolution {
        descriptor: parse_document_descriptor(data.get("document").ok_or_else(|| {
            local_capability_error("document_response_invalid", "文档解析响应缺少 document")
        })?)?,
        external_required: data
            .get("external_required")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        session: None,
    })
}

pub fn open_workbench_document(
    path: &Path,
    provider_hint: Option<&str>,
) -> Result<WorkbenchDocumentResolution, UiCapabilityError> {
    // Non-editable and dedicated editors are resolved first because their views
    // own their lifecycle. Text and Markdown documents go straight through one
    // Core open request with content included, avoiding a second probe/read.
    let resolve_only = provider_hint.is_some_and(|provider| {
        [PROVIDER_IMAGE, PROVIDER_VIDEO, PROVIDER_XMIND].contains(&provider)
    }) || (provider_hint.is_none()
        && (text_editor::is_mind_map_path(path) || text_editor::is_packaged_document_path(path)));
    if resolve_only {
        return resolve_workbench_document(path, provider_hint);
    }

    match open_document_with_provider_hint(path, "edit", true, provider_hint) {
        Ok(DocumentUiOpenOutcome::Opened(session)) => {
            let descriptor = session.descriptor.clone();
            let external_required = descriptor.view_kind == "external";
            if matches!(descriptor.view_kind.as_str(), "mindmap" | "image" | "video") {
                // Dedicated views own their Core lifecycle. Close the probe
                // session so opening a restored tab cannot leak it.
                let _ = close_document(&session, false);
                return Ok(WorkbenchDocumentResolution {
                    descriptor,
                    external_required,
                    session: None,
                });
            }
            Ok(WorkbenchDocumentResolution {
                descriptor,
                external_required,
                session: (!external_required).then_some(*session),
            })
        }
        Ok(DocumentUiOpenOutcome::ExternalRequired(descriptor)) => {
            Ok(WorkbenchDocumentResolution {
                descriptor,
                external_required: true,
                session: None,
            })
        }
        Err(error) if error.code == "document_read_only" => {
            // Image/video providers reject edit mode. Resolve them through the
            // read-only preview path without creating a document session.
            resolve_workbench_document(path, provider_hint)
        }
        Err(error) => Err(error),
    }
}

pub fn inspect_preview(
    path: &Path,
    include_content: bool,
    include_image_data: bool,
    max_text_chars: u64,
    max_image_width: u64,
    max_image_height: u64,
) -> Result<PreviewUiInspection, UiCapabilityError> {
    inspect_preview_with_extension(
        path,
        None,
        include_content,
        include_image_data,
        max_text_chars,
        max_image_width,
        max_image_height,
    )
}

pub fn inspect_preview_for_entry(
    path: &Path,
    extension_hint: Option<&str>,
    include_content: bool,
    include_image_data: bool,
    max_text_chars: u64,
    max_image_width: u64,
    max_image_height: u64,
) -> Result<PreviewUiInspection, UiCapabilityError> {
    inspect_preview_with_extension(
        path,
        extension_hint,
        include_content,
        include_image_data,
        max_text_chars,
        max_image_width,
        max_image_height,
    )
}

fn inspect_preview_with_extension(
    path: &Path,
    extension_hint: Option<&str>,
    include_content: bool,
    include_image_data: bool,
    max_text_chars: u64,
    max_image_width: u64,
    max_image_height: u64,
) -> Result<PreviewUiInspection, UiCapabilityError> {
    if crate::shell_fs::is_shell_namespace_path(path) {
        let temporary = crate::shell_fs::materialize_file(path, extension_hint, 256 * 1024 * 1024)
            .map_err(|error| local_capability_error("preview_shell_read_failed", error))?;
        let result = inspect_preview_inner(
            &temporary,
            include_content,
            include_image_data,
            max_text_chars,
            max_image_width,
            max_image_height,
        );
        let _ = std::fs::remove_file(&temporary);
        return result;
    }
    inspect_preview_inner(
        path,
        include_content,
        include_image_data,
        max_text_chars,
        max_image_width,
        max_image_height,
    )
}

fn inspect_preview_inner(
    path: &Path,
    include_content: bool,
    include_image_data: bool,
    max_text_chars: u64,
    max_image_width: u64,
    max_image_height: u64,
) -> Result<PreviewUiInspection, UiCapabilityError> {
    let data = invoke_read_value(CoreRequest::PreviewInspect {
        path: path.to_string_lossy().into_owned(),
        working_directory: None,
        mime_hint: None,
        include_content: Some(include_content),
        max_text_chars: Some(max_text_chars),
        max_image_width: Some(max_image_width),
        max_image_height: Some(max_image_height),
        include_image_data: Some(include_image_data),
    })?;
    let descriptor = parse_document_descriptor(data.get("document").ok_or_else(|| {
        local_capability_error("preview_response_invalid", "预览响应缺少 document")
    })?)?;
    let disk_sha256 = data
        .get("file")
        .and_then(|file| file.get("disk_sha256"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let raw_preview = data.get("preview").unwrap_or(&Value::Null);
    let body = match json_string(raw_preview, "mode").as_deref() {
        Some("markdown") | Some("text") => {
            let content = raw_preview.get("content").unwrap_or(&Value::Null);
            let text = json_string(content, "text").unwrap_or_default();
            let truncated = content
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if json_string(raw_preview, "mode").as_deref() == Some("markdown") {
                PreviewUiBody::Markdown {
                    content: text,
                    truncated,
                }
            } else {
                PreviewUiBody::Text {
                    content: text,
                    truncated,
                }
            }
        }
        Some("image") => {
            let image = raw_preview.get("image").unwrap_or(&Value::Null);
            let source_width = json_u64(image, "source_width").unwrap_or(0) as u32;
            let source_height = json_u64(image, "source_height").unwrap_or(0) as u32;
            let decoded = if include_image_data {
                json_string(image, "data_png_base64")
                    .filter(|value| !value.is_empty())
                    .map(|encoded| decode_preview_png(&encoded))
                    .transpose()?
            } else {
                None
            };
            PreviewUiBody::Image {
                image: decoded,
                source_width,
                source_height,
            }
        }
        Some("video") => PreviewUiBody::Video,
        Some("unsupported") => PreviewUiBody::Unsupported {
            reason: json_string(raw_preview, "reason")
                .unwrap_or_else(|| "decoder_unavailable".into()),
        },
        _ => PreviewUiBody::External {
            reason: json_string(raw_preview, "reason")
                .unwrap_or_else(|| "unsupported_format".into()),
        },
    };
    let warnings = data
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect();
    Ok(PreviewUiInspection {
        descriptor,
        disk_sha256,
        body,
        warnings,
    })
}

fn decode_preview_png(encoded: &str) -> Result<PreviewUiImage, UiCapabilityError> {
    let bytes = BASE64.decode(encoded).map_err(|error| {
        local_capability_error("preview_image_decode_failed", error.to_string())
    })?;
    let decoded =
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|error| {
            local_capability_error("preview_image_decode_failed", error.to_string())
        })?;
    let mut rgba = decoded.into_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(PreviewUiImage {
        width: rgba.width(),
        height: rgba.height(),
        bgra: rgba.into_raw(),
    })
}

pub fn open_document(
    path: &Path,
    mode: &str,
    include_content: bool,
) -> Result<DocumentUiOpenOutcome, UiCapabilityError> {
    open_document_with_provider_hint(path, mode, include_content, None)
}

fn open_document_with_provider_hint(
    path: &Path,
    mode: &str,
    include_content: bool,
    provider_hint: Option<&str>,
) -> Result<DocumentUiOpenOutcome, UiCapabilityError> {
    let result = invoke_write_value(
        CoreRequest::DocumentOpen {
            path: Some(path.to_string_lossy().into_owned()),
            mode: Some(mode.to_string()),
            working_directory: None,
            mime_hint: None,
            provider_hint: provider_hint.map(ToOwned::to_owned),
            include_content: Some(include_content),
            untitled: None,
        },
        true,
    )?;
    parse_document_open_result(&result.data)
}

pub fn open_untitled_document(
    provider_id: &str,
    display_name: &str,
    initial_content: &str,
) -> Result<DocumentUiSession, UiCapabilityError> {
    let (content_class, language) = match provider_id {
        PROVIDER_MARKDOWN => ("markdown", "markdown"),
        PROVIDER_TEXT => ("plain_text", "text"),
        _ => {
            return Err(local_capability_error(
                "document_provider_mismatch",
                "未命名文档仅支持 Markdown 或纯文本 Provider",
            ));
        }
    };
    let result = invoke_write_value(
        CoreRequest::DocumentOpen {
            path: None,
            mode: Some("edit".into()),
            working_directory: None,
            mime_hint: None,
            provider_hint: Some(provider_id.to_string()),
            include_content: Some(true),
            untitled: Some(kite_core::document_capability::UntitledDocumentRequest {
                display_name: display_name.to_string(),
                content_class: content_class.into(),
                language: language.into(),
                initial_content: Some(initial_content.to_string()),
            }),
        },
        true,
    )?;
    match parse_document_open_result(&result.data)? {
        DocumentUiOpenOutcome::Opened(session) => Ok(*session),
        DocumentUiOpenOutcome::ExternalRequired(_) => Err(local_capability_error(
            "document_open_failed",
            "未命名文档被解析为外部打开",
        )),
    }
}

fn parse_document_open_result(data: &Value) -> Result<DocumentUiOpenOutcome, UiCapabilityError> {
    if json_string(data, "outcome").as_deref() == Some("external_required") {
        return Ok(DocumentUiOpenOutcome::ExternalRequired(
            parse_document_descriptor(data.get("document").ok_or_else(|| {
                local_capability_error("document_response_invalid", "外部打开响应缺少 document")
            })?)?,
        ));
    }
    Ok(DocumentUiOpenOutcome::Opened(Box::new(
        parse_document_session(data)?,
    )))
}

#[allow(dead_code)]
pub fn document_status(
    document_id: &str,
    working_copy_sha256: Option<&str>,
) -> Result<DocumentUiSession, UiCapabilityError> {
    let data = invoke_read_value(CoreRequest::DocumentStatus {
        document_id: document_id.to_string(),
        working_copy_sha256: working_copy_sha256.map(ToOwned::to_owned),
        check_external: Some(true),
    })?;
    parse_document_session(&data)
}

#[allow(dead_code)]
pub fn document_logical_sha256(text: &str) -> String {
    logical_content_sha256(text)
}

pub fn markdown_preview_source(source: &str) -> &str {
    kite_core::preview::markdown_preview_source(source)
}

pub fn save_document(
    session: &DocumentUiSession,
    text: &str,
) -> Result<DocumentUiSession, UiCapabilityError> {
    let content_sha256 = logical_content_sha256(text);
    let result = invoke_write_value(
        CoreRequest::DocumentSave {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            mode: Some("save".into()),
            destination_path: None,
            working_directory: None,
            content: text.to_string(),
            content_sha256,
            change_token: None,
            expected_target_disk_sha256: None,
            overwrite: None,
        },
        true,
    )?;
    parse_document_session(&result.data)
}

pub fn save_document_as(
    session: &DocumentUiSession,
    text: &str,
    destination: &Path,
    overwrite_confirmed: bool,
) -> Result<DocumentUiSession, UiCapabilityError> {
    let expected_target_disk_sha256 = if destination.exists() {
        Some(
            inspect_preview(destination, false, false, 1, 1, 1)?
                .disk_sha256
                .ok_or_else(|| {
                    local_capability_error("document_target_changed", "无法读取目标文件指纹")
                })?,
        )
    } else {
        None
    };
    let exists = expected_target_disk_sha256.is_some();
    let result = invoke_write_value(
        CoreRequest::DocumentSave {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            mode: Some("save_as".into()),
            destination_path: Some(destination.to_string_lossy().into_owned()),
            working_directory: None,
            content: text.to_string(),
            content_sha256: logical_content_sha256(text),
            change_token: None,
            expected_target_disk_sha256,
            overwrite: Some(exists && overwrite_confirmed),
        },
        overwrite_confirmed,
    )?;
    parse_document_session(&result.data)
}

#[allow(dead_code)]
pub fn overwrite_external_document(
    session: &DocumentUiSession,
    text: &str,
) -> Result<DocumentUiSession, UiCapabilityError> {
    let change_token = session.state.change_token.clone().ok_or_else(|| {
        local_capability_error(
            "document_change_token_stale",
            "外部修改 token 缺失，请先刷新状态",
        )
    })?;
    let result = invoke_write_value(
        CoreRequest::DocumentSave {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            mode: Some("overwrite_external".into()),
            destination_path: None,
            working_directory: None,
            content: text.to_string(),
            content_sha256: logical_content_sha256(text),
            change_token: Some(change_token),
            expected_target_disk_sha256: None,
            overwrite: None,
        },
        true,
    )?;
    parse_document_session(&result.data)
}

#[allow(dead_code)]
pub fn recover_document(
    session: &DocumentUiSession,
    action: &str,
    path: Option<&Path>,
    include_content: bool,
) -> Result<DocumentUiSession, UiCapabilityError> {
    let result = invoke_write_value(
        CoreRequest::DocumentRecover {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            action: action.to_string(),
            change_token: session.state.change_token.clone(),
            working_copy_sha256: session.state.working_copy_sha256.clone(),
            path: path.map(|path| path.to_string_lossy().into_owned()),
            working_directory: None,
            include_content: Some(include_content),
        },
        true,
    )?;
    parse_document_session(&result.data)
}

pub fn close_document(
    session: &DocumentUiSession,
    discard_dirty: bool,
) -> Result<(), UiCapabilityError> {
    invoke_write_value(
        CoreRequest::DocumentClose {
            document_id: session.descriptor.document_id.clone(),
            expected_revision: session.state.revision.clone(),
            working_copy_sha256: session.state.working_copy_sha256.clone(),
            dirty_policy: Some(if discard_dirty { "discard" } else { "error" }.into()),
        },
        discard_dirty,
    )?;
    Ok(())
}

fn untitled_provider(destination: &Path) -> (&'static str, &'static str, &'static str) {
    if destination
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdx" | "mk"
            )
        })
    {
        ("markdown", "markdown", "markdown")
    } else {
        ("text", "plain_text", "text")
    }
}

fn save_text_as_capability(
    text: &str,
    destination: &Path,
    overwrite_confirmed: bool,
) -> Result<PathBuf, UiCapabilityError> {
    let display_name = destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled.txt".into());
    let (provider_hint, content_class, language) = untitled_provider(destination);
    let open = invoke_write_value(
        CoreRequest::DocumentOpen {
            path: None,
            mode: Some("edit".into()),
            working_directory: None,
            mime_hint: None,
            provider_hint: Some(provider_hint.into()),
            include_content: Some(true),
            untitled: Some(kite_core::document_capability::UntitledDocumentRequest {
                display_name,
                content_class: content_class.into(),
                language: language.into(),
                initial_content: Some(String::new()),
            }),
        },
        true,
    )?;
    let DocumentUiOpenOutcome::Opened(session) = parse_document_open_result(&open.data)? else {
        return Err(local_capability_error(
            "document_open_failed",
            "无法创建未命名文档会话",
        ));
    };
    let saved = save_document_as(&session, text, destination, overwrite_confirmed)?;
    let _ = close_document(&saved, false);
    Ok(destination.to_path_buf())
}

pub fn agent_apply_file_changes(
    changes: &[AgentFileChange],
) -> Result<Vec<PathBuf>, UiCapabilityError> {
    let mut written = Vec::new();
    for change in changes {
        if change.requires_reconfirmation {
            return Err(local_capability_error(
                "agent_review_file_changed",
                format!("{} 在审核后发生变化，请重新审核", change.relative_path),
            ));
        }
        if change.target_exists {
            let DocumentUiOpenOutcome::Opened(session) =
                open_document(&change.target_path, "edit", true)?
            else {
                return Err(local_capability_error(
                    "document_provider_external",
                    "Agent 修改目标不是可编辑文档",
                ));
            };
            if change
                .current_sha256
                .as_deref()
                .is_some_and(|expected| session.state.disk_sha256.as_deref() != Some(expected))
            {
                let _ = close_document(&session, false);
                return Err(local_capability_error(
                    "agent_review_file_changed",
                    format!("{} 在审核后发生变化，请重新审核", change.relative_path),
                ));
            }
            let saved = save_document(&session, &change.proposed_text)?;
            let _ = close_document(&saved, false);
        } else {
            save_text_as_capability(&change.proposed_text, &change.target_path, false)?;
        }
        written.push(change.target_path.clone());
    }
    Ok(written)
}

pub fn agent_save_file_change_as(
    change: &AgentFileChange,
    destination: &Path,
    overwrite_confirmed: bool,
) -> Result<PathBuf, UiCapabilityError> {
    save_text_as_capability(&change.proposed_text, destination, overwrite_confirmed)
}

pub fn agent_save_answer_as(
    answer: &str,
    destination: &Path,
    overwrite_confirmed: bool,
) -> Result<PathBuf, UiCapabilityError> {
    save_text_as_capability(answer, destination, overwrite_confirmed)
}

pub fn agent_materialize_draft(
    text: &str,
    directory: &Path,
    suggested_name: &str,
) -> Result<PathBuf, UiCapabilityError> {
    std::fs::create_dir_all(directory)
        .map_err(|error| local_capability_error("agent_draft_write_failed", error.to_string()))?;
    let target = unique_draft_path(directory, suggested_name);
    save_text_as_capability(text, &target, false)
}

fn unique_draft_path(directory: &Path, suggested_name: &str) -> PathBuf {
    let candidate = directory.join(suggested_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(suggested_name);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("agent-result");
    let extension = path.extension().and_then(|value| value.to_str());
    for index in 2..10_000u32 {
        let name = match extension {
            Some(extension) => format!("{stem}-{index}.{extension}"),
            None => format!("{stem}-{index}"),
        };
        let candidate = directory.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    directory.join(format!("{stem}-{}.txt", unix_ms_now()))
}

pub fn agent_reconfirm_file_change(
    change: &AgentFileChange,
) -> Result<AgentFileChange, UiCapabilityError> {
    kite_core::agent_review::reconfirm_file_change(change).map_err(|error| {
        local_capability_error("agent_review_reconfirm_failed", error.redacted_message())
    })
}

// ---------------------------------------------------------------------------
// Updater capabilities
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdaterRouteUi {
    pub kind: String,
    pub host: String,
    pub fell_back: bool,
    pub fallback_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdaterCheckUi {
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub release_notes: String,
    pub update_available: bool,
    pub reason: String,
    pub source: String,
    pub route_used: Option<UpdaterRouteUi>,
    pub artifact: Option<Value>,
    pub install_supported: bool,
    pub install_target_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdaterOperationUi {
    pub operation_id: String,
    pub tool: String,
    pub state: String,
    pub phase: String,
    pub current_step: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub artifact_path: Option<PathBuf>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub recovery: Option<String>,
    pub helper_log_path: Option<PathBuf>,
    pub install_journal_path: Option<PathBuf>,
    pub route_used: Option<UpdaterRouteUi>,
}

impl UpdaterOperationUi {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "succeeded" | "failed" | "cancelled" | "timed_out" | "handed_off"
        )
    }

    pub fn is_success(&self) -> bool {
        matches!(self.state.as_str(), "succeeded" | "handed_off")
    }

    pub fn fraction(&self) -> Option<f64> {
        (self.total_bytes > 0).then(|| {
            (self.downloaded_bytes.min(self.total_bytes) as f64 / self.total_bytes as f64)
                .clamp(0.0, 1.0)
        })
    }
}

pub fn check_for_update(
    channel: &str,
    download_route: &str,
) -> Result<UpdaterCheckUi, UiCapabilityError> {
    let data = invoke_update_read(CoreRequest::UpdaterCheck {
        schema_version: Some(1),
        channel: Some(channel.to_string()),
        download_route: Some(download_route.to_string()),
        target: Some("auto".into()),
        timeout_ms: Some(30_000),
        include_release_notes: Some(true),
    })?;
    let current = data.get("current").unwrap_or(&Value::Null);
    let latest = data.get("latest").unwrap_or(&Value::Null);
    let install_support = data.get("install_support").unwrap_or(&Value::Null);
    Ok(UpdaterCheckUi {
        current_version: json_string(current, "version").unwrap_or_default(),
        latest_version: json_string(latest, "version").unwrap_or_default(),
        release_url: json_string(latest, "release_url").unwrap_or_default(),
        release_notes: json_string(latest, "release_notes").unwrap_or_default(),
        update_available: data
            .get("update_available")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        reason: json_string(&data, "reason").unwrap_or_default(),
        source: json_string(&data, "source").unwrap_or_default(),
        route_used: parse_updater_route(data.get("route_used")),
        artifact: data
            .get("artifact")
            .cloned()
            .filter(|value| !value.is_null()),
        install_supported: install_support
            .get("supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        install_target_path: json_string(install_support, "target_path").map(PathBuf::from),
    })
}

pub fn start_updater_download(
    artifact: Value,
    download_route: &str,
) -> Result<UpdaterOperationUi, UiCapabilityError> {
    let result = invoke_update_write(
        CoreRequest::UpdaterDownload {
            schema_version: Some(1),
            artifact,
            download_route: Some(download_route.to_string()),
            resume_policy: Some("auto".into()),
            wait_ms: Some(0),
            operation_timeout_ms: None,
        },
        true,
    )?;
    parse_updater_operation(&result.data)
}

pub fn verify_updater_artifact(
    artifact_path: &Path,
    artifact: Value,
) -> Result<UpdaterOperationUi, UiCapabilityError> {
    let result = invoke_update_write(
        CoreRequest::UpdaterVerify {
            schema_version: Some(1),
            artifact_path: artifact_path.to_string_lossy().into_owned(),
            expected: artifact,
            wait_ms: Some(0),
            operation_timeout_ms: None,
        },
        true,
    )?;
    parse_updater_operation(&result.data)
}

pub fn install_updater_artifact(
    artifact_path: &Path,
    artifact: Value,
    confirmed_version: &str,
) -> Result<UpdaterOperationUi, UiCapabilityError> {
    let result = invoke_update_write(
        CoreRequest::UpdaterInstall {
            schema_version: Some(1),
            artifact_path: artifact_path.to_string_lossy().into_owned(),
            artifact,
            confirmed_version: confirmed_version.to_string(),
            restart: true,
            wait_for_handoff_ms: Some(30_000),
            operation_timeout_ms: None,
        },
        true,
    )?;
    parse_updater_operation(&result.data)
}

pub fn updater_operation_status(
    operation_id: &str,
    wait_ms: u64,
) -> Result<UpdaterOperationUi, UiCapabilityError> {
    let data = invoke_update_read(CoreRequest::UpdaterStatus {
        schema_version: Some(1),
        operation_id: operation_id.to_string(),
        after_event_seq: Some(0),
        wait_ms: Some(wait_ms),
        include_events: Some(false),
    })?;
    parse_updater_operation(&data)
}

pub fn cancel_updater_operation(
    operation_id: &str,
) -> Result<UpdaterOperationUi, UiCapabilityError> {
    let result = invoke_update_write(
        CoreRequest::UpdaterCancel {
            schema_version: Some(1),
            operation_id: operation_id.to_string(),
            reason: Some("windows-ui-cancel".into()),
            wait_ms: Some(5_000),
        },
        true,
    )?;
    parse_updater_operation(&result.data)
}

fn parse_updater_operation(data: &Value) -> Result<UpdaterOperationUi, UiCapabilityError> {
    let operation = data.get("operation").ok_or_else(|| {
        local_capability_error("updater_response_invalid", "更新响应缺少 operation")
    })?;
    let progress = operation.get("progress").unwrap_or(&Value::Null);
    let unit = json_string(progress, "unit").unwrap_or_default();
    let downloaded_bytes = if unit == "bytes" {
        json_u64(progress, "completed").unwrap_or(0)
    } else {
        0
    };
    let total_bytes = if unit == "bytes" {
        json_u64(progress, "total").unwrap_or(0)
    } else {
        0
    };
    let partial = operation.get("partial").unwrap_or(&Value::Null);
    let result = operation.get("result").unwrap_or(&Value::Null);
    let error = operation.get("error").unwrap_or(&Value::Null);
    let recovery = operation.get("recovery").unwrap_or(&Value::Null);
    Ok(UpdaterOperationUi {
        operation_id: json_string(operation, "operation_id").unwrap_or_default(),
        tool: json_string(operation, "tool").unwrap_or_default(),
        state: json_string(operation, "state").unwrap_or_default(),
        phase: json_string(operation, "phase").unwrap_or_default(),
        current_step: json_string(progress, "current_step").unwrap_or_default(),
        downloaded_bytes,
        total_bytes,
        artifact_path: json_string(partial, "artifact_path")
            .or_else(|| json_string(result, "artifact_path"))
            .map(PathBuf::from),
        error_code: json_string(error, "code"),
        error_message: json_string(error, "message"),
        recovery: json_string(recovery, "guidance"),
        helper_log_path: json_string(partial, "helper_log_path").map(PathBuf::from),
        install_journal_path: json_string(partial, "install_journal_path").map(PathBuf::from),
        route_used: parse_updater_route(result.get("route_used")),
    })
}

fn parse_updater_route(value: Option<&Value>) -> Option<UpdaterRouteUi> {
    let value = value.filter(|value| value.is_object());
    let value = value?;
    Some(UpdaterRouteUi {
        kind: json_string(value, "kind")?,
        host: json_string(value, "host")?,
        fell_back: value
            .get("fell_back")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        fallback_reason: json_string(value, "fallback_reason"),
    })
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiPreferences {
    pub revision: String,
    pub open_with_recent_application_ids: Vec<String>,
    pub restore_session: bool,
    pub appearance: AppearancePreference,
    pub sidebar_visible: bool,
    pub preview_visible: bool,
    pub column_details_visible: bool,
    pub date_column_visible: bool,
    pub kind_column_visible: bool,
    pub size_column_visible: bool,
    pub column_width: u16,
    pub git_auto_fetch: bool,
    pub git_auto_fetch_minutes: u32,
    pub default_column_rule: ColumnViewRule,
    pub column_rules: BTreeMap<String, ColumnViewRule>,
    pub git_branch_favorites: BTreeMap<String, BTreeSet<String>>,
    pub git_protected_patterns: BTreeMap<String, BTreeSet<String>>,
    pub tool_policy: ToolPolicy,
    pub updates_auto_update: bool,
    pub updates_channel: String,
    pub updates_download_route: String,
    pub updates_last_checked_at_unix_ms: u64,
    pub warnings: Vec<String>,
}
impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            revision: "rev_default".to_string(),
            open_with_recent_application_ids: Vec::new(),
            restore_session: true,
            appearance: AppearancePreference::System,
            sidebar_visible: true,
            preview_visible: true,
            column_details_visible: false,
            date_column_visible: true,
            kind_column_visible: true,
            size_column_visible: true,
            column_width: 320,
            git_auto_fetch: false,
            git_auto_fetch_minutes: 15,
            default_column_rule: ColumnViewRule::default(),
            column_rules: BTreeMap::new(),
            git_branch_favorites: BTreeMap::new(),
            git_protected_patterns: BTreeMap::new(),
            tool_policy: ToolPolicy::default(),
            updates_auto_update: true,
            updates_channel: "auto".to_string(),
            updates_download_route: String::new(),
            updates_last_checked_at_unix_ms: 0,
            warnings: Vec::new(),
        }
    }
}
impl UiPreferences {
    pub fn column_view_rule(&self, path: &Path) -> ColumnViewRule {
        self.column_rules
            .get(&preference_path_key(path))
            .cloned()
            .unwrap_or_else(|| {
                let mut rule = self.default_column_rule.clone();
                rule.collapsed_groups.clear();
                rule
            })
    }
    fn settings_value(&self) -> Value {
        json!({
            "startup": { "restore_session": self.restore_session }, "appearance": self.appearance,
            "layout": { "sidebar_visible": self.sidebar_visible, "preview_visible": self.preview_visible, "column_details_visible": self.column_details_visible, "date_column_visible": self.date_column_visible, "kind_column_visible": self.kind_column_visible, "size_column_visible": self.size_column_visible, "column_width": self.column_width },
            "columns": { "default_rule": self.default_column_rule, "rules": self.column_rules },
            "git": { "auto_fetch": self.git_auto_fetch, "auto_fetch_minutes": self.git_auto_fetch_minutes, "branch_favorites": self.git_branch_favorites, "protected_patterns": self.git_protected_patterns },
            "tools": { "pinned": self.tool_policy.pinned_tool_ids, "hidden": self.tool_policy.hidden_tool_ids, "order": self.tool_policy.user_order, "recent": self.tool_policy.recent_tool_ids, "recent_applications": self.open_with_recent_application_ids },
            "updates": { "auto_update": self.updates_auto_update, "channel": self.updates_channel, "download_route": self.updates_download_route, "last_checked_at_unix_ms": self.updates_last_checked_at_unix_ms },
        })
    }
}
#[derive(Deserialize)]
struct SettingsWire {
    #[serde(default)]
    revision: String,
    #[serde(default)]
    startup: StartupWire,
    #[serde(default)]
    appearance: AppearancePreference,
    #[serde(default)]
    layout: LayoutWire,
    #[serde(default)]
    columns: ColumnsWire,
    #[serde(default)]
    git: GitWire,
    #[serde(default)]
    tools: ToolsWire,
    #[serde(default)]
    updates: UpdatesWire,
}
#[derive(Default, Deserialize)]
struct StartupWire {
    #[serde(default = "default_true")]
    restore_session: bool,
}
#[derive(Deserialize)]
struct LayoutWire {
    #[serde(default = "default_true")]
    sidebar_visible: bool,
    #[serde(default = "default_true")]
    preview_visible: bool,
    #[serde(default)]
    column_details_visible: bool,
    #[serde(default = "default_true")]
    date_column_visible: bool,
    #[serde(default = "default_true")]
    kind_column_visible: bool,
    #[serde(default = "default_true")]
    size_column_visible: bool,
    #[serde(default = "default_column_width")]
    column_width: u16,
}
impl Default for LayoutWire {
    fn default() -> Self {
        Self {
            sidebar_visible: true,
            preview_visible: true,
            column_details_visible: false,
            date_column_visible: true,
            kind_column_visible: true,
            size_column_visible: true,
            column_width: 320,
        }
    }
}
#[derive(Default, Deserialize)]
struct ColumnsWire {
    #[serde(default)]
    default_rule: ColumnViewRule,
    #[serde(default)]
    rules: BTreeMap<String, ColumnViewRule>,
}
#[derive(Deserialize)]
struct GitWire {
    #[serde(default)]
    auto_fetch: bool,
    #[serde(default = "default_git_minutes")]
    auto_fetch_minutes: u32,
    #[serde(default)]
    branch_favorites: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    protected_patterns: BTreeMap<String, BTreeSet<String>>,
}
impl Default for GitWire {
    fn default() -> Self {
        Self {
            auto_fetch: false,
            auto_fetch_minutes: 15,
            branch_favorites: BTreeMap::new(),
            protected_patterns: BTreeMap::new(),
        }
    }
}
#[derive(Default, Deserialize)]
struct ToolsWire {
    #[serde(default)]
    pinned: Vec<String>,
    #[serde(default)]
    hidden: Vec<String>,
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    recent: Vec<String>,
    #[serde(default)]
    recent_applications: Vec<String>,
}
#[derive(Deserialize)]
struct UpdatesWire {
    #[serde(default = "default_true")]
    auto_update: bool,
    #[serde(default = "default_update_channel")]
    channel: String,
    #[serde(default)]
    download_route: String,
    #[serde(default)]
    last_checked_at_unix_ms: u64,
}
impl Default for UpdatesWire {
    fn default() -> Self {
        Self {
            auto_update: true,
            channel: default_update_channel(),
            download_route: String::new(),
            last_checked_at_unix_ms: 0,
        }
    }
}
fn default_update_channel() -> String {
    "auto".to_string()
}
fn default_true() -> bool {
    true
}
fn default_column_width() -> u16 {
    320
}
fn default_git_minutes() -> u32 {
    15
}
fn preferences_from_value(data: &Value) -> Result<UiPreferences, String> {
    let settings = data
        .get("settings")
        .cloned()
        .ok_or_else(|| "settings_get 未返回设置文档".to_string())?;
    let wire: SettingsWire =
        serde_json::from_value(settings).map_err(|error| format!("设置文档无效：{error}"))?;
    let warnings = data
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect();
    Ok(UiPreferences {
        revision: wire.revision,
        open_with_recent_application_ids: wire.tools.recent_applications,
        restore_session: wire.startup.restore_session,
        appearance: wire.appearance,
        sidebar_visible: wire.layout.sidebar_visible,
        preview_visible: wire.layout.preview_visible,
        column_details_visible: wire.layout.column_details_visible,
        date_column_visible: wire.layout.date_column_visible,
        kind_column_visible: wire.layout.kind_column_visible,
        size_column_visible: wire.layout.size_column_visible,
        column_width: wire.layout.column_width,
        git_auto_fetch: wire.git.auto_fetch,
        git_auto_fetch_minutes: wire.git.auto_fetch_minutes,
        default_column_rule: wire.columns.default_rule,
        column_rules: wire.columns.rules,
        git_branch_favorites: wire.git.branch_favorites,
        git_protected_patterns: wire.git.protected_patterns,
        tool_policy: ToolPolicy {
            pinned_tool_ids: wire.tools.pinned,
            hidden_tool_ids: wire.tools.hidden,
            user_order: wire.tools.order,
            recent_tool_ids: wire.tools.recent,
        },
        updates_auto_update: wire.updates.auto_update,
        updates_channel: wire.updates.channel,
        updates_download_route: wire.updates.download_route,
        updates_last_checked_at_unix_ms: wire.updates.last_checked_at_unix_ms,
        warnings,
    })
}
pub fn try_load_ui_preferences() -> Result<UiPreferences, String> {
    invoke_read_on(
        settings_core(),
        CoreRequest::SettingsGet {
            include_defaults: Some(true),
        },
    )
    .map_err(|error| error.to_string())
    .and_then(|data| preferences_from_value(&data))
}

pub fn load_ui_preferences() -> UiPreferences {
    try_load_ui_preferences().unwrap_or_default()
}
pub fn save_ui_preferences(preferences: &mut UiPreferences) -> Result<(), String> {
    let result = invoke_write_on(
        settings_core(),
        CoreRequest::SettingsUpdate {
            expected_revision: Some(preferences.revision.clone()),
            mode: Some("merge".to_string()),
            settings: preferences.settings_value(),
        },
        true,
    )
    .map_err(|error| error.to_string())?;
    if let Ok(updated) = preferences_from_value(&result.data) {
        *preferences = updated;
    }
    Ok(())
}

/// Save a full settings snapshot, retrying if a background check advanced the
/// revision by persisting its last-check timestamp. The update timestamp is
/// preserved from the latest document so saving another setting cannot move it
/// backwards.
pub fn save_ui_preferences_with_retry(preferences: &mut UiPreferences) -> Result<(), String> {
    for attempt in 0..3 {
        match save_ui_preferences(preferences) {
            Ok(()) => return Ok(()),
            Err(error)
                if attempt < 2
                    && error.contains("settings_revision_conflict")
                    && let Ok(latest) = try_load_ui_preferences() =>
            {
                preferences.revision = latest.revision;
                preferences.updates_last_checked_at_unix_ms =
                    latest.updates_last_checked_at_unix_ms;
            }
            Err(error) => return Err(error),
        }
    }
    Err("设置版本持续变化，请重试".to_string())
}

/// Applies a mutation against the latest settings document and retries once
/// another Kite process advances the revision between the read and write.
pub fn update_ui_preferences<F>(mut update: F) -> Result<(), String>
where
    F: FnMut(&mut UiPreferences),
{
    for attempt in 0..3 {
        let mut preferences = load_ui_preferences();
        update(&mut preferences);
        match save_ui_preferences(&mut preferences) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < 2 && error.contains("settings_revision_conflict") => {}
            Err(error) => return Err(error),
        }
    }
    Err("settings revision changed repeatedly; please retry".to_string())
}
fn preference_path_key(path: &Path) -> String {
    let key = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}
pub fn save_column_view_rule(path: &Path, rule: ColumnViewRule) -> Result<(), String> {
    let key = preference_path_key(path);
    let mut default_rule = rule.clone();
    default_rule.collapsed_groups.clear();
    update_ui_preferences(move |preferences| {
        preferences.default_column_rule = default_rule.clone();
        preferences.column_rules.insert(key.clone(), rule.clone());
    })
}
pub fn save_default_column_sort(sort: SortSpec) -> Result<(), String> {
    update_ui_preferences(move |preferences| {
        preferences.default_column_rule.sort = sort;
    })
}
#[derive(Clone, Debug, Default)]
pub struct GitRepositoryPreferences {
    pub favorites: BTreeSet<String>,
    pub protected_patterns: BTreeSet<String>,
}
pub fn load_git_repository_preferences(path: &Path) -> GitRepositoryPreferences {
    let preferences = load_ui_preferences();
    let key = canonical_preference_key(path);
    GitRepositoryPreferences {
        favorites: preferences
            .git_branch_favorites
            .get(&key)
            .cloned()
            .unwrap_or_default(),
        protected_patterns: preferences
            .git_protected_patterns
            .get(&key)
            .cloned()
            .unwrap_or_default(),
    }
}
pub fn save_git_branch_favorite(
    repository_root: &Path,
    name: &str,
    favorite: bool,
) -> Result<(), String> {
    let key = canonical_preference_key(repository_root);
    let name = name.to_string();
    update_ui_preferences(move |preferences| {
        if favorite {
            preferences
                .git_branch_favorites
                .entry(key.clone())
                .or_default()
                .insert(name.clone());
        } else if let Some(favorites) = preferences.git_branch_favorites.get_mut(&key) {
            favorites.remove(&name);
            if favorites.is_empty() {
                preferences.git_branch_favorites.remove(&key);
            }
        }
    })
}
pub fn save_git_protected_pattern(
    repository_root: &Path,
    pattern: &str,
    protected: bool,
) -> Result<(), String> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Err("受保护分支规则不能为空".to_string());
    }
    let key = canonical_preference_key(repository_root);
    let pattern = pattern.to_string();
    update_ui_preferences(move |preferences| {
        if protected {
            preferences
                .git_protected_patterns
                .entry(key.clone())
                .or_default()
                .insert(pattern.clone());
        } else if let Some(patterns) = preferences.git_protected_patterns.get_mut(&key) {
            patterns.remove(&pattern);
            if patterns.is_empty() {
                preferences.git_protected_patterns.remove(&key);
            }
        }
    })
}
fn canonical_preference_key(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}
// ---------------------------------------------------------------------------
// Session, navigation, and window state
// ---------------------------------------------------------------------------

pub const SESSION_SCHEMA_VERSION: u32 = 2;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTab {
    pub current_directory: String,
    pub view_mode: String,
    pub show_path_bar: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitClientWindowState {
    pub repository_root: String,
    pub width: u32,
    pub height: u32,
    pub changes_ratio_bp: u16,
    pub details_ratio_bp: u16,
    pub console_ratio_bp: u16,
    pub console_expanded: bool,
    pub last_view: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionState {
    pub revision: Option<String>,
    pub active_tab: u32,
    pub tabs: Vec<SessionTab>,
    pub workbench_tabs: Vec<WorkbenchTab>,
    pub active_workbench_tab: Option<String>,
    pub git_client_windows: Vec<GitClientWindowState>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredSession {
    pub state: SessionState,
    pub warnings: Vec<String>,
}
pub fn restore_session(fallback_directory: PathBuf) -> Result<Option<SessionState>, String> {
    Ok(restore_session_with_diagnostics(fallback_directory)?.map(|restored| restored.state))
}
pub fn restore_session_with_diagnostics(
    fallback_directory: PathBuf,
) -> Result<Option<RestoredSession>, String> {
    let data = read(CoreRequest::SessionRestore {
        mode: Some("repair".to_string()),
        missing_path_policy: Some("parent".to_string()),
        path_replacements: BTreeMap::new(),
        fallback_directory: Some(fallback_directory.to_string_lossy().into_owned()),
        include_git_client_windows: Some(true),
    })?;
    let warnings = restore_session_warnings(&data);
    let Some(session) = data.get("session").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let state = parse_session_state(session)?;
    Ok(state.map(|state| RestoredSession { state, warnings }))
}
fn restore_session_warnings(data: &Value) -> Vec<String> {
    let mut warnings = Vec::new();
    for warning in data
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(warning) = warning.as_str() else {
            continue;
        };
        let message = match warning {
            "session_default_workspace" => "未找到会话，已恢复默认工作区".to_string(),
            "session_fallback_workspace" => "会话路径不可用，已恢复默认工作区".to_string(),
            other => format!("会话恢复警告：{other}"),
        };
        warnings.push(message);
    }
    for skipped in data
        .get("skipped")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let kind = skipped
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("item");
        let label = match kind {
            "workspace" => "工作区",
            "tab" => "标签页",
            "git_client_window" => "Git 窗口",
            other => other,
        };
        let path = skipped
            .get("path")
            .or_else(|| skipped.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("未知路径");
        let reason = skipped
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("unavailable");
        warnings.push(format!("未恢复{label}：{path}（{reason}）"));
    }
    warnings.sort();
    warnings.dedup();
    warnings
}
pub fn restore_warning_message(warnings: &[String]) -> Option<String> {
    if warnings.is_empty() {
        return None;
    }
    Some(format!(
        "会话恢复时发现 {} 项未恢复：{}",
        warnings.len(),
        warnings.join("；")
    ))
}
pub fn save_session(state: &mut SessionState) -> Result<(), String> {
    let value = json!({ "schema_version": SESSION_SCHEMA_VERSION, "active_tab": state.active_tab, "tabs": state.tabs, "workbench_tabs": state.workbench_tabs, "active_workbench_tab": state.active_workbench_tab, "git_client_windows": state.git_client_windows });
    let result = write_on(
        session_core(),
        CoreRequest::SessionSave {
            expected_revision: state.revision.clone(),
            session: value,
        },
    )?;
    state.revision = result
        .data
        .get("session")
        .and_then(|session| session.get("revision"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    Ok(())
}
fn parse_session_state(session: &Value) -> Result<Option<SessionState>, String> {
    let revision = json_string(session, "revision");
    let active_workspace = json_string(session, "active_workspace_id");
    let mut tabs = Vec::new();
    let mut active_tab = 0u32;
    let mut workbench_tabs = Vec::new();
    let mut active_workbench_tab = None;
    for workspace in session
        .get("workspaces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let kind = json_string(workspace, "kind").unwrap_or_default();
        let workspace_id = json_string(workspace, "workspace_id").unwrap_or_default();
        if active_workspace.as_deref() == Some(workspace_id.as_str()) {
            active_workbench_tab = Some(kind.clone());
        }
        match kind.as_str() {
            "files" => {
                let active_id = json_string(workspace, "active_tab_id");
                for (index, tab) in workspace
                    .get("tabs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let tab_id = json_string(tab, "tab_id").unwrap_or_default();
                    let state = tab.get("state").unwrap_or(&Value::Null);
                    if active_id.as_deref() == Some(tab_id.as_str()) {
                        active_tab = index as u32;
                    }
                    tabs.push(SessionTab {
                        current_directory: json_string(state, "current_directory")
                            .unwrap_or_default(),
                        view_mode: json_string(state, "view_mode")
                            .unwrap_or_else(|| "columns".into()),
                        show_path_bar: state
                            .get("show_path_bar")
                            .and_then(Value::as_bool)
                            .unwrap_or(true),
                    });
                }
            }
            "documents" => {
                let mut documents = Vec::new();
                for tab in workspace
                    .get("tabs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let state = tab.get("state").unwrap_or(&Value::Null);
                    let Some(path) = json_string(state, "path") else {
                        continue;
                    };
                    documents.push(DocumentTab {
                        document_id: json_string(tab, "tab_id").unwrap_or(path.clone()),
                        path,
                        provider_id: json_string(state, "provider_id")
                            .unwrap_or_else(|| "text".into()),
                        view_state: json_string(state, "view_state"),
                    });
                }
                let active_document_id = json_string(workspace, "active_tab_id");
                let mut workbench = WorkbenchTab::new(WorkbenchTabKind::Documents);
                workbench.active_document_tab = active_document_id
                    .filter(|id| documents.iter().any(|document| document.document_id == *id))
                    .or_else(|| documents.first().map(|doc| doc.document_id.clone()));
                workbench.documents = documents;
                workbench_tabs.push(workbench);
            }
            "git" => workbench_tabs.push(WorkbenchTab::new(WorkbenchTabKind::Git)),
            _ => {}
        }
    }
    if !workbench_tabs
        .iter()
        .any(|tab| tab.kind == WorkbenchTabKind::Files)
    {
        workbench_tabs.insert(0, WorkbenchTab::new(WorkbenchTabKind::Files));
    }
    if !workbench_tabs
        .iter()
        .any(|tab| tab.kind == WorkbenchTabKind::Documents)
    {
        workbench_tabs.push(WorkbenchTab::new(WorkbenchTabKind::Documents));
    }
    let git_client_windows: Vec<GitClientWindowState> = session
        .get("git_client_windows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|window| {
            Some(GitClientWindowState {
                repository_root: json_string(window, "repository_root")?,
                width: json_u64(window, "width")? as u32,
                height: json_u64(window, "height")? as u32,
                changes_ratio_bp: json_u64(window, "changes_ratio_bp")? as u16,
                details_ratio_bp: json_u64(window, "details_ratio_bp")? as u16,
                console_ratio_bp: json_u64(window, "console_ratio_bp")? as u16,
                console_expanded: window
                    .get("console_expanded")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                last_view: json_string(window, "last_view").unwrap_or_else(|| "changes".into()),
            })
        })
        .collect();
    if tabs.is_empty() && git_client_windows.is_empty() {
        return Ok(None);
    }
    Ok(Some(SessionState {
        revision,
        active_tab,
        tabs,
        workbench_tabs,
        active_workbench_tab,
        git_client_windows,
    }))
}
pub fn load_git_client_window_state(repository_root: &Path) -> Option<GitClientWindowState> {
    let state = restore_session(
        repository_root
            .parent()
            .unwrap_or(repository_root)
            .to_path_buf(),
    )
    .ok()
    .flatten()?;
    let mut window = state
        .git_client_windows
        .iter()
        .find(|window| same_path_text(&window.repository_root, repository_root))
        .cloned()?;
    if let Ok(data) = read_window_state(&git_window_key(repository_root))
        && let Some(geometry) = data.get("state").and_then(|state| state.get("geometry"))
    {
        window.width = json_u64(geometry, "width").unwrap_or(window.width as u64) as u32;
        window.height = json_u64(geometry, "height").unwrap_or(window.height as u64) as u32;
    }
    Some(window)
}
pub fn save_git_client_window_state(window: &GitClientWindowState) -> Result<(), String> {
    let root = PathBuf::from(&window.repository_root);
    let mut state = restore_session(root.parent().unwrap_or(&root).to_path_buf())
        .ok()
        .flatten()
        .unwrap_or_else(|| SessionState {
            revision: None,
            active_tab: 0,
            tabs: Vec::new(),
            workbench_tabs: Vec::new(),
            active_workbench_tab: None,
            git_client_windows: Vec::new(),
        });
    if let Some(existing) = state
        .git_client_windows
        .iter_mut()
        .find(|existing| same_path_text(&existing.repository_root, &root))
    {
        *existing = window.clone();
    } else {
        state.git_client_windows.push(window.clone());
    }
    save_session(&mut state)?;
    save_window_state(
        &git_window_key(&root),
        "git_workspace",
        window.width,
        window.height,
    )
}
fn git_window_key(repository_root: &Path) -> String {
    format!("git:{}", canonical_preference_key(repository_root))
}
fn same_path_text(left: &str, right: &Path) -> bool {
    let left = canonical_preference_key(Path::new(left));
    let right = canonical_preference_key(right);
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}
#[derive(Clone, Debug)]
pub struct NavigationTarget {
    pub resolved_directory: PathBuf,
    pub selected_file: Option<PathBuf>,
}
pub fn resolve_navigation(
    input: String,
    working_directory: PathBuf,
    allow_file: bool,
) -> Result<NavigationTarget, String> {
    let data = read(CoreRequest::NavigationResolve {
        input,
        working_directory: Some(working_directory.to_string_lossy().into_owned()),
        intent: Some("path_input".into()),
        allow_file: Some(allow_file),
        must_exist: Some(true),
        fallback_paths: Vec::new(),
        allow_shell_namespace: Some(false),
    })?;
    let resolved_directory = json_string(&data, "resolved_directory")
        .map(PathBuf::from)
        .ok_or_else(|| "navigation_resolve 未返回目录".to_string())?;
    Ok(NavigationTarget {
        resolved_directory,
        selected_file: json_string(&data, "selected_file").map(PathBuf::from),
    })
}
fn read_window_state(window_key: &str) -> Result<Value, String> {
    read(CoreRequest::WindowStateGet {
        window_key: window_key.to_string(),
        surface: Some("git_workspace".into()),
        display_bounds: None,
    })
}
pub fn save_window_state(
    window_key: &str,
    surface: &str,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let previous = read(CoreRequest::WindowStateGet {
        window_key: window_key.to_string(),
        surface: Some(surface.to_string()),
        display_bounds: None,
    })
    .ok();
    let revision = previous
        .as_ref()
        .and_then(|data| data.get("revision"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let existing = previous
        .as_ref()
        .and_then(|data| data.get("state"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let state = json!({"window_key":window_key,"surface":surface,"geometry":{"x":existing.pointer("/geometry/x").and_then(Value::as_i64).unwrap_or(100),"y":existing.pointer("/geometry/y").and_then(Value::as_i64).unwrap_or(100),"width":width,"height":height,"maximized":existing.pointer("/geometry/maximized").and_then(Value::as_bool).unwrap_or(false),"fullscreen":existing.pointer("/geometry/fullscreen").and_then(Value::as_bool).unwrap_or(false),"display_id":existing.pointer("/geometry/display_id").cloned().unwrap_or(Value::Null)}});
    write(CoreRequest::WindowStateUpdate {
        expected_revision: revision,
        state,
    })
    .map(|_| ())
}

// ---------------------------------------------------------------------------
// Git/SVN
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitChangeGroup {
    Staged,
    Unstaged,
    Conflicted,
    Untracked,
    Ignored,
}
impl GitChangeGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Staged => "已暂存",
            Self::Unstaged => "工作区",
            Self::Conflicted => "冲突",
            Self::Untracked => "未跟踪",
            Self::Ignored => "已忽略",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiVcsStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflicted,
    PropertyModified,
    Missing,
    External,
    TypeChanged,
    Copied,
}
impl UiVcsStatus {
    fn from_core(value: &str) -> Self {
        match value {
            "added" => Self::Added,
            "deleted" => Self::Deleted,
            "renamed" => Self::Renamed,
            "untracked" => Self::Untracked,
            "ignored" => Self::Ignored,
            "conflicted" => Self::Conflicted,
            "property_modified" => Self::PropertyModified,
            "missing" => Self::Missing,
            "external" => Self::External,
            "type_changed" => Self::TypeChanged,
            "copied" => Self::Copied,
            _ => Self::Modified,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Ignored => "!",
            Self::Conflicted => "C",
            Self::PropertyModified => "P",
            Self::Missing => "!",
            Self::External => "X",
            Self::TypeChanged => "T",
            Self::Copied => "C",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOperationState {
    Rebasing,
    Merging,
    CherryPicking,
    Reverting,
    Bisecting,
}
impl GitOperationState {
    fn from_core(value: &str) -> Option<Self> {
        match value {
            "rebase" | "rebasing" => Some(Self::Rebasing),
            "merge" | "merging" => Some(Self::Merging),
            "cherry_pick" | "cherry-picking" | "cherry_picking" => Some(Self::CherryPicking),
            "revert" | "reverting" => Some(Self::Reverting),
            "bisect" | "bisecting" => Some(Self::Bisecting),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Rebasing => "变基",
            Self::Merging => "合并",
            Self::CherryPicking => "拣选",
            Self::Reverting => "还原",
            Self::Bisecting => "二分查找",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepositoryStatus {
    pub repository_root: PathBuf,
    pub branch: Option<String>,
    pub operation: Option<GitOperationState>,
    pub has_conflicts: bool,
    pub stash_count: u32,
}

#[derive(Clone, Debug)]
pub struct GitFileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub status: UiVcsStatus,
    pub group: GitChangeGroup,
}
#[derive(Clone, Debug)]
pub struct GitRepositoryChanges {
    pub repository_root: PathBuf,
    pub branch: Option<String>,
    pub head_short_hash: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub operation: Option<GitOperationState>,
    pub files: Vec<GitFileChange>,
    pub crlf_warning: Option<String>,
}
impl GitRepositoryChanges {
    pub fn count(&self, group: GitChangeGroup) -> usize {
        self.files.iter().filter(|file| file.group == group).count()
    }
    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }
}
pub fn git_status(
    repository: &Path,
    include_ignored: bool,
) -> Result<GitRepositoryChanges, String> {
    let data = read_vcs_request(CoreRequest::GitStatus {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope: None,
        include_ignored: Some(include_ignored),
        include_untracked: Some(true),
        include_gitlinks: Some(true),
    })?;
    let repository_value = data.get("repository").unwrap_or(&Value::Null);
    let changes = data.get("changes").unwrap_or(&Value::Null);
    let mut files = Vec::new();
    for (group_name, group) in [
        ("staged", GitChangeGroup::Staged),
        ("unstaged", GitChangeGroup::Unstaged),
        ("conflicted", GitChangeGroup::Conflicted),
        ("untracked", GitChangeGroup::Untracked),
        ("ignored", GitChangeGroup::Ignored),
    ] {
        for entry in changes
            .get(group_name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(path) = json_string(entry, "path") else {
                continue;
            };
            files.push(GitFileChange {
                path,
                old_path: json_string(entry, "old_path"),
                status: UiVcsStatus::from_core(&json_string(entry, "status").unwrap_or_default()),
                group,
            });
        }
    }
    let head = repository_value.get("head").unwrap_or(&Value::Null);
    Ok(GitRepositoryChanges {
        repository_root: PathBuf::from(
            json_string(repository_value, "work_tree").unwrap_or_default(),
        ),
        branch: json_string(head, "name"),
        head_short_hash: json_string(head, "short_oid"),
        ahead: json_u64(repository_value, "ahead").unwrap_or(0) as u32,
        behind: json_u64(repository_value, "behind").unwrap_or(0) as u32,
        operation: json_string(repository_value, "operation")
            .as_deref()
            .and_then(GitOperationState::from_core),
        files,
        crlf_warning: data
            .get("warnings")
            .and_then(Value::as_array)
            .and_then(|w| w.first())
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}
#[derive(Clone, Debug, Default)]
pub struct VcsStatusSnapshot {
    git_available: bool,
    svn_available: bool,
    git: Vec<(PathBuf, FileVcsStatus)>,
    svn: Vec<(PathBuf, FileVcsStatus)>,
}

impl VcsStatusSnapshot {
    pub fn git_available(&self) -> bool {
        self.git_available
    }

    pub fn svn_available(&self) -> bool {
        self.svn_available
    }
}

fn vcs_status_from_core(value: &str) -> Option<FileVcsStatus> {
    match value {
        "modified" | "type_changed" | "obstructed" | "incomplete" => Some(FileVcsStatus::Modified),
        "added" | "replaced" => Some(FileVcsStatus::Added),
        "deleted" => Some(FileVcsStatus::Deleted),
        "renamed" | "copied" => Some(FileVcsStatus::Renamed),
        "untracked" | "unversioned" => Some(FileVcsStatus::Untracked),
        "ignored" => Some(FileVcsStatus::Ignored),
        "conflicted" => Some(FileVcsStatus::Conflicted),
        "property_modified" => Some(FileVcsStatus::PropertyModified),
        "missing" => Some(FileVcsStatus::Missing),
        "external" => Some(FileVcsStatus::External),
        _ => None,
    }
}

fn push_core_status(
    statuses: &mut Vec<(PathBuf, FileVcsStatus)>,
    root: &Path,
    path: &str,
    status: &str,
) {
    let Some(status) = vcs_status_from_core(status) else {
        return;
    };
    let path = PathBuf::from(path);
    let path = if path.is_absolute() {
        path
    } else {
        root.join(path)
    };
    statuses.push((path, status));
}

pub fn load_vcs_status_snapshot(view_root: &Path) -> VcsStatusSnapshot {
    let status_root = view_root.to_string_lossy().into_owned();
    let mut snapshot = VcsStatusSnapshot::default();
    match read_vcs_core_request(CoreRequest::GitStatus {
        schema_version: Some(1),
        repository: status_root.clone(),
        scope: None,
        include_ignored: Some(true),
        include_untracked: Some(true),
        include_gitlinks: Some(true),
    }) {
        Ok(data) => {
            snapshot.git_available = true;
            let root = data
                .get("repository")
                .and_then(|repository| json_string(repository, "work_tree"))
                .map(PathBuf::from)
                .unwrap_or_else(|| view_root.to_path_buf());
            for group in ["staged", "unstaged", "untracked", "ignored", "conflicted"] {
                for entry in data
                    .get("changes")
                    .and_then(|changes| changes.get(group))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Some(path) = json_string(entry, "path") else {
                        continue;
                    };
                    let core_status = json_string(entry, "status");
                    let status = if group == "untracked" {
                        "untracked"
                    } else if group == "ignored" {
                        "ignored"
                    } else if group == "conflicted" {
                        "conflicted"
                    } else {
                        core_status.as_deref().unwrap_or("modified")
                    };
                    push_core_status(&mut snapshot.git, &root, &path, status);
                }
            }
        }
        Err(error)
            if matches!(
                error.code.as_str(),
                "vcs_not_repository" | "vcs_executable_not_found"
            ) => {}
        Err(_) => snapshot.git_available = true,
    }
    match read_vcs_core_request(CoreRequest::SvnStatus {
        schema_version: Some(1),
        repository: status_root,
        scope: None,
        include_unversioned: Some(true),
        include_ignored: Some(true),
        include_externals: Some(false),
    }) {
        Ok(data) => {
            snapshot.svn_available = true;
            let root = data
                .get("working_copy")
                .and_then(|working_copy| json_string(working_copy, "root"))
                .map(PathBuf::from)
                .unwrap_or_else(|| view_root.to_path_buf());
            for entry in data
                .get("changes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(path) = json_string(entry, "path") else {
                    continue;
                };
                let core_status = json_string(entry, "item_status");
                let status = if entry
                    .get("conflicted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "conflicted"
                } else if entry
                    .get("property_status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| status == "modified")
                {
                    "property_modified"
                } else {
                    core_status.as_deref().unwrap_or("modified")
                };
                push_core_status(&mut snapshot.svn, &root, &path, status);
            }
        }
        Err(error)
            if matches!(
                error.code.as_str(),
                "vcs_not_repository" | "vcs_executable_not_found"
            ) => {}
        Err(_) => snapshot.svn_available = true,
    }
    snapshot
}

fn status_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn index_vcs_statuses(
    statuses: &[(PathBuf, FileVcsStatus)],
    view_root: &Path,
) -> (
    BTreeMap<String, FileVcsStatus>,
    BTreeMap<String, FileVcsStatus>,
) {
    let mut exact = BTreeMap::new();
    let mut directories = BTreeMap::new();
    for (path, status) in statuses {
        let Ok(relative) = path.strip_prefix(view_root) else {
            continue;
        };
        let mut components = relative.components();
        let Some(first) = components.next() else {
            continue;
        };
        if !matches!(first, std::path::Component::Normal(_)) {
            continue;
        }
        let key = status_key(path);
        if let Some(merged) = worse_status(exact.get(&key).copied(), Some(*status)) {
            exact.insert(key, merged);
        }
        if components.next().is_some() {
            let directory = view_root.join(first.as_os_str());
            let key = status_key(&directory);
            if let Some(merged) = worse_status(directories.get(&key).copied(), Some(*status)) {
                directories.insert(key, merged);
            }
        }
    }
    (exact, directories)
}

pub fn apply_vcs_statuses(
    entries: &mut [FileEntry],
    view_root: &Path,
    snapshot: &VcsStatusSnapshot,
) {
    let (git_exact, git_directories) = index_vcs_statuses(&snapshot.git, view_root);
    let (svn_exact, svn_directories) = index_vcs_statuses(&snapshot.svn, view_root);
    for entry in entries {
        let key = status_key(&entry.path);
        let git_aggregate = entry
            .is_dir()
            .then(|| git_directories.get(&key).copied())
            .flatten();
        let svn_aggregate = entry
            .is_dir()
            .then(|| svn_directories.get(&key).copied())
            .flatten();
        entry.git_status = worse_status(git_exact.get(&key).copied(), git_aggregate);
        entry.svn_status = worse_status(svn_exact.get(&key).copied(), svn_aggregate);
    }
}

pub fn git_head_summary(path: &Path) -> Result<Option<GitHeadSummary>, String> {
    let data = match read_core_tool(
        "git_branch_snapshot",
        json!({"schema_version": 1, "repository": path.to_string_lossy()}),
    ) {
        Ok(data) => data,
        Err(error)
            if matches!(
                error.code.as_str(),
                "vcs_not_repository" | "vcs_path_not_found" | "vcs_executable_not_found"
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error_text(error)),
    };
    let snapshot: GitBranchSnapshot = serde_json::from_value(data)
        .map_err(|error| format!("invalid git_branch_snapshot response: {error}"))?;
    Ok(Some(GitHeadSummary {
        repository_root: snapshot.repository_root,
        branch: snapshot.head_branch,
        detached: snapshot.detached,
        short_hash: snapshot.head_short_hash,
        upstream: snapshot.upstream,
        ahead: snapshot.ahead,
        behind: snapshot.behind,
        dirty: snapshot.dirty,
    }))
}

pub fn git_path_summary(path: &Path) -> Result<Option<GitPathSummary>, String> {
    let operation = match read_core_tool(
        "git_operation_status",
        json!({"schema_version": 1, "repository": path.to_string_lossy()}),
    ) {
        Ok(data) => data,
        Err(error)
            if matches!(
                error.code.as_str(),
                "vcs_not_repository" | "vcs_path_not_found" | "vcs_executable_not_found"
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error_text(error)),
    };
    let root = operation
        .get("repository_root")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| "Git operation status did not return repository_root".to_string())?;
    let is_directory = path.is_dir();
    let scope = scope_for_path(path, &root);
    let status = read_capability(
        "git_status",
        json!({
            "schema_version": 1,
            "repository": root.to_string_lossy(),
            "scope": scope,
            "include_ignored": true,
            "include_untracked": true,
            "include_gitlinks": true
        }),
    )?;
    let repository = status.get("repository").unwrap_or(&Value::Null);
    let head = repository.get("head").unwrap_or(&Value::Null);
    let changes = status.get("changes").unwrap_or(&Value::Null);
    let mut counts = GitChangeCounts::default();
    for (group, entries) in [
        ("staged", changes.get("staged")),
        ("unstaged", changes.get("unstaged")),
        ("untracked", changes.get("untracked")),
        ("conflicted", changes.get("conflicted")),
    ] {
        for entry in entries.and_then(Value::as_array).into_iter().flatten() {
            let status = if group == "untracked" {
                FileVcsStatus::Untracked
            } else if group == "conflicted" {
                FileVcsStatus::Conflicted
            } else {
                vcs_status_from_core(
                    json_string(entry, "status")
                        .as_deref()
                        .unwrap_or("modified"),
                )
                .unwrap_or(FileVcsStatus::Modified)
            };
            match status {
                FileVcsStatus::Modified | FileVcsStatus::PropertyModified => counts.modified += 1,
                FileVcsStatus::Added => counts.added += 1,
                FileVcsStatus::Deleted | FileVcsStatus::Missing => counts.deleted += 1,
                FileVcsStatus::Renamed => counts.renamed += 1,
                FileVcsStatus::Untracked => counts.untracked += 1,
                FileVcsStatus::Conflicted => counts.conflicted += 1,
                FileVcsStatus::Ignored | FileVcsStatus::External => {}
            }
        }
    }
    let relative_path = path
        .strip_prefix(&root)
        .ok()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| ".".to_string());
    let ignored = changes
        .get("ignored")
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| json_string(entry, "path").as_deref() == Some(relative_path.as_str()))
        });
    let mut staged_status = None;
    let mut unstaged_status = None;
    for (group, target) in [
        ("staged", &mut staged_status),
        ("unstaged", &mut unstaged_status),
    ] {
        for entry in changes
            .get(group)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if json_string(entry, "path").as_deref() != Some(relative_path.as_str()) {
                continue;
            }
            let status = json_string(entry, "status")
                .as_deref()
                .and_then(vcs_status_from_core);
            *target = worse_status(*target, status);
        }
    }
    let diff = read_capability(
        "git_diff",
        json!({
            "schema_version": 1,
            "repository": root.to_string_lossy(),
            "scope": scope_for_path(path, &root),
            "context_lines": 3,
            "include_word_ranges": false,
            "wait_ms": 30000
        }),
    )
    .unwrap_or(Value::Null);
    let totals = diff.get("totals").unwrap_or(&Value::Null);
    let last_commit = read_capability(
        "git_history",
        json!({
            "schema_version": 1,
            "repository": root.to_string_lossy(),
            "scope": scope_for_path(path, &root),
            "include_graph": false,
            "limit": 1,
            "wait_ms": 30000
        }),
    )
    .ok()
    .and_then(|history| history.get("commits").and_then(Value::as_array).cloned())
    .and_then(|commits| commits.first().cloned())
    .and_then(|commit| {
        let author = commit
            .get("author")
            .and_then(|author| json_string(author, "name"))
            .unwrap_or_default();
        Some(GitCommitSummary {
            hash: json_string(&commit, "hash")?,
            short_hash: json_string(&commit, "short_hash")?,
            author,
            unix_seconds: commit
                .get("committer")
                .and_then(|committer| json_u64(committer, "committed_at_unix_ms"))
                .unwrap_or(0) as i64
                / 1000,
            subject: json_string(&commit, "subject").unwrap_or_default(),
        })
    });
    Ok(Some(GitPathSummary {
        repository_root: root,
        relative_path,
        branch: json_string(head, "name"),
        head_short_hash: json_string(head, "short_oid"),
        upstream: json_string(repository, "upstream"),
        ahead: json_u64(repository, "ahead").unwrap_or(0) as u32,
        behind: json_u64(repository, "behind").unwrap_or(0) as u32,
        operation: json_string(repository, "operation")
            .as_deref()
            .and_then(core_git_operation_state),
        staged_status,
        unstaged_status,
        ignored,
        last_commit,
        lines_added: json_u64(totals, "added_lines").unwrap_or(0) as u32,
        lines_removed: json_u64(totals, "deleted_lines").unwrap_or(0) as u32,
        changes: counts,
        is_directory,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitDiffScope {
    Staged,
    Unstaged,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GitLineSelection {
    pub hunk_index: u32,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHunkLineKind {
    Context,
    Added,
    Removed,
}
#[derive(Clone, Debug)]
pub struct GitHunkLine {
    pub kind: GitHunkLineKind,
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}
#[derive(Clone, Debug)]
pub struct GitDiffHunk {
    pub index: u32,
    pub header: String,
    pub lines: Vec<GitHunkLine>,
}
#[derive(Clone, Debug)]
pub struct GitFileChangesDiff {
    pub path: String,
    pub scope: GitDiffScope,
    pub binary: bool,
    pub truncated: bool,
    pub selection_token: Option<String>,
    pub hunks: Vec<GitDiffHunk>,
    pub line_ending_warning: Option<String>,
}
impl GitFileChangesDiff {
    pub fn selection_units_for_hunk(&self, hunk_index: u32) -> Vec<GitLineSelection> {
        self.hunks
            .iter()
            .find(|hunk| hunk.index == hunk_index)
            .map(|hunk| {
                hunk.lines
                    .iter()
                    .filter(|line| line.kind != GitHunkLineKind::Context)
                    .map(|line| GitLineSelection {
                        hunk_index,
                        old_line: line.old_line,
                        new_line: line.new_line,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn all_selection_units(&self) -> Vec<GitLineSelection> {
        self.hunks
            .iter()
            .flat_map(|hunk| self.selection_units_for_hunk(hunk.index))
            .collect()
    }
}
pub fn git_diff(
    repository: &Path,
    path: &str,
    scope: GitDiffScope,
) -> Result<GitFileChangesDiff, String> {
    let compare = match scope {
        GitDiffScope::Staged => {
            json!({"old":{"kind":"treeish","revision":"HEAD"},"new":{"kind":"index"}})
        }
        GitDiffScope::Unstaged => json!({"old":{"kind":"index"},"new":{"kind":"worktree"}}),
    };
    let data = read_vcs_request(CoreRequest::GitDiff {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope: Some(json!({"kind":"paths","paths":[path]})),
        compare: Some(compare),
        context_lines: Some(3),
        ignore_whitespace: Some(false),
        include_word_ranges: Some(false),
        max_bytes: None,
        max_lines: None,
        wait_ms: Some(30_000),
        operation_timeout_ms: None,
    })?;
    let file = data
        .get("files")
        .and_then(Value::as_array)
        .and_then(|files| files.first())
        .ok_or_else(|| "没有可显示的差异".to_string())?;
    let hunks = file
        .get("hunks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|hunk| GitDiffHunk {
            index: json_u64(hunk, "index").unwrap_or(0) as u32,
            header: json_string(hunk, "header").unwrap_or_default(),
            lines: hunk
                .get("lines")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|line| GitHunkLine {
                    kind: match json_string(line, "kind").as_deref() {
                        Some("added") => GitHunkLineKind::Added,
                        Some("removed") => GitHunkLineKind::Removed,
                        _ => GitHunkLineKind::Context,
                    },
                    text: json_string(line, "text").unwrap_or_default(),
                    old_line: json_u64(line, "old_line").map(|v| v as u32),
                    new_line: json_u64(line, "new_line").map(|v| v as u32),
                })
                .collect(),
        })
        .collect();
    Ok(GitFileChangesDiff {
        path: json_string(file, "path").unwrap_or_else(|| path.to_string()),
        scope,
        binary: file.get("binary").and_then(Value::as_bool).unwrap_or(false),
        truncated: file
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        selection_token: json_string(file, "selection_token"),
        hunks,
        line_ending_warning: data
            .get("warnings")
            .and_then(Value::as_array)
            .and_then(|w| w.first())
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}
#[derive(Clone, Debug)]
pub struct VcsOperationTicket {
    pub operation_id: String,
}
fn start_vcs(request: CoreRequest) -> Result<VcsOperationTicket, String> {
    let result = write(request)?;
    let operation_id = result
        .data
        .get("operation")
        .and_then(|o| o.get("operation_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "VCS 能力未返回 operation_id".to_string())?
        .to_string();
    Ok(VcsOperationTicket { operation_id })
}
pub fn start_git_stage(
    repository: &Path,
    targets: Vec<Value>,
) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitStage {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        targets,
        expected_state_revision: None,
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_git_unstage(
    repository: &Path,
    targets: Vec<Value>,
) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitUnstage {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        targets,
        expected_state_revision: None,
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_git_fetch(repository: &Path, all_remotes: bool) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitFetch {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        remote: None,
        all_remotes: Some(all_remotes),
        prune: Some(true),
        include_tags: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_git_pull(repository: &Path) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitPull {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        strategy: Some("fast_forward_only".into()),
        auto_stash: Some(true),
        remote: None,
        branch: None,
        expected_head_oid: None,
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_git_push(repository: &Path) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitPush {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        remote: None,
        branch: None,
        include_tags: Some(false),
        force_with_lease: Some(false),
        up_to_commit: None,
        set_upstream: Some(false),
        expected_local_oid: None,
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_git_commit(repository: &Path, message: String) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitCommit {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        message,
        amend: Some(false),
        signoff: Some(false),
        signing: None,
        skip_hooks: Some(false),
        author: None,
        expected_head_oid: None,
        push_after: None,
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_git_clean(repository: &Path, scope: Value) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::GitClean {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope: Some(scope),
        include_ignored: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}

pub fn start_git_stash_save(repository: &Path) -> Result<VcsOperationTicket, String> {
    let result = write_capability(
        "git_stash_save",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "message": null,
            "include_untracked": true,
            "keep_index": false,
            "paths": [],
            "wait_ms": 0
        }),
    )?;
    let operation_id = result
        .get("operation")
        .and_then(|operation| operation.get("operation_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "VCS capability did not return operation_id".to_string())?;
    Ok(VcsOperationTicket {
        operation_id: operation_id.to_string(),
    })
}

pub fn start_svn_add(repository: &Path, scope: Value) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnAdd {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope,
        depth: None,
        no_ignore: Some(true),
        force: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_svn_revert(repository: &Path, scope: Value) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnRevert {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope,
        depth: None,
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_svn_commit(
    repository: &Path,
    scope: Value,
    message: String,
) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnCommit {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope,
        message,
        expected_working_copy_revision: None,
        include_unversioned: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_svn_update(repository: &Path) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnUpdate {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope: None,
        revision: None,
        depth: None,
        ignore_externals: Some(true),
        force: Some(false),
        conflict_policy: Some("postpone".into()),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_svn_cleanup(repository: &Path) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnCleanup {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        remove_unversioned: Some(false),
        remove_ignored: Some(false),
        fix_recorded_timestamps: Some(true),
        vacuum_pristines: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_svn_lock(repository: &Path, scope: Value) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnLock {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope,
        comment: None,
        steal: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn start_svn_unlock(repository: &Path, scope: Value) -> Result<VcsOperationTicket, String> {
    start_vcs(CoreRequest::SvnUnlock {
        schema_version: Some(1),
        repository: repository.to_string_lossy().into_owned(),
        scope,
        break_lock: Some(false),
        wait_ms: Some(0),
        operation_timeout_ms: None,
    })
}
pub fn cancel_vcs_operation(operation_id: &str) -> Result<(), String> {
    write(CoreRequest::VcsOperationCancel {
        schema_version: Some(1),
        operation_id: operation_id.to_string(),
        reason: Some("windows-ui-cancel".into()),
        wait_ms: Some(250),
    })
    .map(|_| ())
}
pub fn wait_vcs_operation(operation_id: &str) -> Result<String, String> {
    loop {
        let data = read(CoreRequest::VcsOperationStatus {
            schema_version: Some(1),
            operation_id: operation_id.to_string(),
            after_event_seq: None,
            wait_ms: Some(1_000),
            include_events: Some(false),
        })?;
        let operation = data
            .get("operation")
            .ok_or_else(|| "VCS 操作快照缺失".to_string())?;
        let state = json_string(operation, "state").unwrap_or_default();
        match state.as_str() {
            "succeeded" => {
                let result = operation.get("result").cloned().unwrap_or(Value::Null);
                return Ok(if result.is_null() {
                    "操作已完成".into()
                } else {
                    result.to_string()
                });
            }
            "partial" | "failed" | "cancelled" | "timed_out" => {
                let error = operation
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("VCS 操作未成功");
                return Err(format!("{state}：{error}"));
            }
            _ => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}
pub fn run_git_fetch(repository: &Path, all_remotes: bool) -> Result<String, String> {
    let ticket = start_git_fetch(repository, all_remotes)?;
    wait_vcs_operation(&ticket.operation_id)
}
pub fn run_git_pull(repository: &Path) -> Result<String, String> {
    let ticket = start_git_pull(repository)?;
    wait_vcs_operation(&ticket.operation_id)
}
pub fn run_git_push(repository: &Path) -> Result<String, String> {
    let ticket = start_git_push(repository)?;
    wait_vcs_operation(&ticket.operation_id)
}
pub fn run_git_commit(repository: &Path, message: String) -> Result<String, String> {
    let ticket = start_git_commit(repository, message)?;
    wait_vcs_operation(&ticket.operation_id)
}
pub fn scope_for_path(path: &Path, root: &Path) -> Value {
    let relative = path
        .strip_prefix(root)
        .ok()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .filter(|path| !path.is_empty());
    match relative {
        Some(path) => json!({"kind":"paths","paths":[path]}),
        None => json!({"kind":"repository"}),
    }
}

pub fn load_vcs_menu_snapshot(
    target_paths: &[PathBuf],
    working_directory: &Path,
) -> VcsMenuSnapshot {
    let target_paths = target_paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    read_core(CoreRequest::VcsMenuSnapshot {
        schema_version: Some(1),
        target_paths,
        working_directory: working_directory.to_string_lossy().into_owned(),
    })
    .ok()
    .and_then(|data| serde_json::from_value(data).ok())
    .unwrap_or_default()
}

fn core_git_operation_state(value: &str) -> Option<kite_core::git::GitOperationState> {
    match value {
        "rebase" | "rebasing" => Some(kite_core::git::GitOperationState::Rebasing),
        "merge" | "merging" => Some(kite_core::git::GitOperationState::Merging),
        "cherry_pick" | "cherry-picking" | "cherry_picking" => {
            Some(kite_core::git::GitOperationState::CherryPicking)
        }
        "revert" | "reverting" => Some(kite_core::git::GitOperationState::Reverting),
        "bisect" | "bisecting" => Some(kite_core::git::GitOperationState::Bisecting),
        _ => None,
    }
}

pub fn revalidate_vcs_revision(
    path: &Path,
    tool: VcsMenuTool,
    expected_revision: &str,
) -> Result<(), String> {
    let tool = match tool {
        VcsMenuTool::Git => "git",
        VcsMenuTool::Svn => "svn",
    };
    read(CoreRequest::VcsMenuRevalidate {
        schema_version: Some(1),
        path: path.to_string_lossy().into_owned(),
        tool: tool.to_string(),
        expected_state_revision: expected_revision.to_string(),
    })
    .map(|_| ())
}

pub fn run_git_menu_control(
    path: &Path,
    control: VcsOperationControl,
    expected_revision: &str,
) -> Result<String, String> {
    let control = match control {
        VcsOperationControl::Continue => "continue",
        VcsOperationControl::Skip => "skip",
        VcsOperationControl::Abort => "abort",
    };
    write(CoreRequest::VcsMenuControl {
        schema_version: Some(1),
        path: path.to_string_lossy().into_owned(),
        tool: "git".to_string(),
        control: control.to_string(),
        expected_state_revision: expected_revision.to_string(),
    })
    .and_then(|result| {
        result
            .data
            .get("message")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "vcs_menu_control did not return a message".to_string())
    })
}

pub fn device_snapshot() -> DeviceSnapshot {
    #[cfg(target_os = "macos")]
    let mut snapshot = kite_core::devices::snapshot();
    #[cfg(not(target_os = "macos"))]
    let snapshot = kite_core::devices::snapshot();
    #[cfg(target_os = "macos")]
    {
        // APFS exposes the writable Data volume alongside `/` with identical
        // branding and capacity. Keep the root volume so the preview does not
        // show the same Macintosh HD row twice.
        if let Some(root) = snapshot
            .volumes
            .iter()
            .find(|volume| volume.path == Path::new("/"))
            .cloned()
        {
            snapshot.volumes.retain(|volume| {
                let is_apfs_data_volume = volume.path.starts_with("/System/Volumes/");
                !(is_apfs_data_volume
                    && volume.volume_name == root.volume_name
                    && volume.total_bytes == root.total_bytes)
            });
        }
    }
    snapshot
}

pub fn device_is_network_path(path: &Path) -> bool {
    kite_core::devices::is_network_path(path)
}

#[cfg(windows)]
pub fn unique_destination(parent: &Path, name: &std::ffi::OsStr) -> PathBuf {
    kite_core::fs::unique_destination(parent, name)
}

pub fn archive_supported_path(path: &Path) -> bool {
    kite_core::archive::format_for_path(path).is_some()
}

pub fn mindmap_import_supported_path(path: &Path) -> bool {
    read_capability(
        "mindmap_import_inspect",
        json!({
            "operation": "detect",
            "source_path": path.to_string_lossy(),
        }),
    )
    .ok()
    .and_then(|data| {
        data.get("source")
            .and_then(|source| source.get("format"))
            .and_then(|format| format.get("supported"))
            .and_then(Value::as_bool)
    })
    .unwrap_or(false)
}

pub fn run_svn_add(repository: &Path, scope: Value) -> Result<String, String> {
    let t = start_svn_add(repository, scope)?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_svn_revert(repository: &Path, scope: Value) -> Result<String, String> {
    let t = start_svn_revert(repository, scope)?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_svn_commit(repository: &Path, scope: Value, message: String) -> Result<String, String> {
    let t = start_svn_commit(repository, scope, message)?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_svn_update(repository: &Path) -> Result<String, String> {
    let t = start_svn_update(repository)?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_svn_cleanup(repository: &Path) -> Result<String, String> {
    let t = start_svn_cleanup(repository)?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_svn_lock(repository: &Path, scope: Value) -> Result<String, String> {
    let t = start_svn_lock(repository, scope)?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_svn_unlock(repository: &Path, scope: Value) -> Result<String, String> {
    let t = start_svn_unlock(repository, scope)?;
    wait_vcs_operation(&t.operation_id)
}
fn all_path_target(path: String) -> Value {
    json!({"path":path,"selection":{"kind":"all"}})
}
pub fn run_git_stage_all(repository: &Path, path: &Path) -> Result<String, String> {
    let t = start_git_stage(
        repository,
        vec![all_path_target(path.to_string_lossy().replace('\\', "/"))],
    )?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_git_unstage_all(repository: &Path, path: &Path) -> Result<String, String> {
    let t = start_git_unstage(
        repository,
        vec![all_path_target(path.to_string_lossy().replace('\\', "/"))],
    )?;
    wait_vcs_operation(&t.operation_id)
}
pub fn run_git_clean_path(repository: &Path, path: &Path) -> Result<String, String> {
    let t = start_git_clean(repository, scope_for_path(path, repository))?;
    wait_vcs_operation(&t.operation_id)
}
pub fn vcs_diff_text(tool: &str, repository: &Path, path: &Path) -> Result<String, String> {
    let scope = Some(scope_for_path(path, repository));
    let data = match tool {
        "git" => read_vcs_request(CoreRequest::GitDiff {
            schema_version: Some(1),
            repository: repository.to_string_lossy().into_owned(),
            scope,
            compare: None,
            context_lines: Some(3),
            ignore_whitespace: Some(false),
            include_word_ranges: Some(false),
            max_bytes: None,
            max_lines: None,
            wait_ms: Some(30_000),
            operation_timeout_ms: None,
        })?,
        "svn" => read_vcs_request(CoreRequest::SvnDiff {
            schema_version: Some(1),
            repository: repository.to_string_lossy().into_owned(),
            scope,
            compare: None,
            ignore_whitespace: Some(false),
            include_properties: Some(true),
            max_bytes: None,
            max_lines: None,
            wait_ms: Some(30_000),
            operation_timeout_ms: None,
        })?,
        _ => return Err("unsupported VCS".into()),
    };
    Ok(data.to_string())
}
pub fn vcs_history_text(tool: &str, repository: &Path, path: &Path) -> Result<String, String> {
    let scope = Some(scope_for_path(path, repository));
    let data = match tool {
        "git" => read_vcs_request(CoreRequest::GitHistory {
            schema_version: Some(1),
            repository: repository.to_string_lossy().into_owned(),
            scope,
            filters: None,
            include_graph: Some(false),
            limit: Some(200),
            cursor: None,
            wait_ms: Some(30_000),
            operation_timeout_ms: None,
        })?,
        "svn" => read_vcs_request(CoreRequest::SvnHistory {
            schema_version: Some(1),
            repository: repository.to_string_lossy().into_owned(),
            scope,
            revision_range: None,
            author: None,
            limit: Some(200),
            cursor: None,
            include_changed_paths: Some(true),
            wait_ms: Some(30_000),
            operation_timeout_ms: None,
        })?,
        _ => return Err("unsupported VCS".into()),
    };
    Ok(data.to_string())
}

pub fn current_unix_ms() -> u64 {
    unix_ms_now()
}

fn read_capability(tool: &str, arguments: Value) -> Result<Value, String> {
    if is_vcs_repository_read_tool(tool) {
        return read_vcs_tool(tool, arguments);
    }
    core()
        .invoke_with_context(
            tool,
            arguments,
            ExecutionContext {
                read_only: true,
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map(|result| result.data)
        .map_err(error_text)
}

fn write_capability(tool: &str, arguments: Value) -> Result<Value, String> {
    core()
        .invoke_with_context(
            tool,
            arguments,
            ExecutionContext {
                trace_id: next_id("windows-vcs"),
                idempotency_key: Some(next_id("windows-vcs-write")),
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .map(|result| result.data)
        .map_err(error_text)
}

fn wait_capability_result(operation_id: &str) -> Result<Value, String> {
    loop {
        let data = read_capability(
            "vcs_operation_status",
            json!({
                "schema_version": 1,
                "operation_id": operation_id,
                "wait_ms": 1000,
                "include_events": true
            }),
        )?;
        let operation = data
            .get("operation")
            .ok_or_else(|| "VCS operation snapshot missing".to_string())?;
        let state = json_string(operation, "state").unwrap_or_default();
        match state.as_str() {
            "succeeded" => {
                return Ok(operation.get("result").cloned().unwrap_or(Value::Null));
            }
            "partial" | "failed" | "cancelled" | "timed_out" => {
                let message = operation
                    .get("error")
                    .and_then(|error| error.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("VCS operation did not succeed");
                let code = operation
                    .get("error")
                    .and_then(|error| error.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or(state.as_str());
                let recovery = operation
                    .get("error")
                    .and_then(|error| error.get("recovery"))
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty());
                return Err(match recovery {
                    Some(recovery) => format!("{state}/{code}: {message}（{recovery}）"),
                    None => format!("{state}/{code}: {message}"),
                });
            }
            _ => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}

fn run_vcs_capability(tool: &str, arguments: Value) -> Result<Value, String> {
    let started = write_capability(tool, arguments)?;
    let operation_id = started
        .get("operation")
        .and_then(|operation| operation.get("operation_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "VCS capability did not return operation_id".to_string())?;
    wait_capability_result(operation_id)
}

fn completion_message(result: Value) -> Result<String, String> {
    result
        .get("message")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            result
                .get("subject")
                .and_then(Value::as_str)
                .map(|subject| format!("已创建提交 {subject}"))
        })
        .ok_or_else(|| "VCS operation completed without a display message".to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOperationAction {
    Continue,
    Skip,
    Abort,
}

impl GitOperationAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Skip => "skip",
            Self::Abort => "abort",
        }
    }
}

pub fn git_repository_root(path: &Path) -> Result<PathBuf, String> {
    let data = read_capability(
        "git_operation_status",
        json!({"schema_version": 1, "repository": path.to_string_lossy()}),
    )?;
    let root = data
        .get("repository_root")
        .and_then(Value::as_str)
        .ok_or_else(|| "Git operation status did not return repository_root".to_string())?;
    Ok(PathBuf::from(root))
}

pub fn git_operation_status(repository: &Path) -> Result<GitRepositoryStatus, String> {
    let data = read_capability(
        "git_operation_status",
        json!({"schema_version": 1, "repository": repository.to_string_lossy()}),
    )?;
    Ok(GitRepositoryStatus {
        repository_root: PathBuf::from(json_string(&data, "repository_root").unwrap_or_default()),
        branch: json_string(&data, "branch"),
        operation: json_string(&data, "operation")
            .as_deref()
            .and_then(GitOperationState::from_core),
        has_conflicts: data
            .get("has_conflicts")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        stash_count: json_u64(&data, "stash_count").unwrap_or(0) as u32,
    })
}

pub fn git_branch_snapshot(repository: &Path) -> Result<GitBranchSnapshot, String> {
    let data = read_capability(
        "git_branch_snapshot",
        json!({"schema_version": 1, "repository": repository.to_string_lossy()}),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_branch_snapshot response: {error}"))
}

pub fn git_compare_branches(
    repository: &Path,
    base: &str,
    head: &str,
) -> Result<GitCompareResult, String> {
    let data = read_capability(
        "git_compare_branches",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "base": base,
            "head": head
        }),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_compare_branches response: {error}"))
}

pub fn git_checkout_capability(
    repository: &Path,
    target: &str,
    kind: GitBranchRefKind,
    dirty_policy: GitDirtyPolicy,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_checkout",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "target": target,
            "kind": kind,
            "dirty_policy": dirty_policy,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_branch_create_capability(
    repository: &Path,
    name: &str,
    start_point: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_branch_create",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "name": name,
            "start_point": (!start_point.trim().is_empty()).then_some(start_point),
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_branch_rename_capability(
    repository: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_branch_rename",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "old_name": old_name,
            "new_name": new_name,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_branch_delete_capability(
    repository: &Path,
    names: &[String],
    force: bool,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_branch_delete",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "names": names,
            "force": force,
            "wait_ms": 0
        }),
    )?;
    Ok(result
        .get("deleted_branches")
        .and_then(Value::as_array)
        .map(|items| format!("已删除 {} 个本地分支", items.len()))
        .unwrap_or_else(|| "本地分支已删除".to_string()))
}

pub fn git_remote_branch_delete_capability(
    repository: &Path,
    remote: &str,
    branch: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_remote_branch_delete",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "remote": remote,
            "branch": branch,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_branch_upstream_capability(
    repository: &Path,
    branch: &str,
    upstream: Option<&str>,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_branch_set_upstream",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "branch": branch,
            "upstream": upstream,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_tag_create_capability(
    repository: &Path,
    name: &str,
    target: &str,
    annotated: bool,
    message: Option<&str>,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_tag_create",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "name": name,
            "target": target,
            "annotated": annotated,
            "message": message,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_tag_delete_capability(repository: &Path, name: &str) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_tag_delete",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "name": name,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_tag_push_capability(
    repository: &Path,
    remote: &str,
    name: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_tag_push",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "remote": remote,
            "name": name,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_tag_delete_remote_capability(
    repository: &Path,
    remote: &str,
    name: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_tag_delete_remote",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "remote": remote,
            "name": name,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_worktree_create_capability(
    repository: &Path,
    destination: &Path,
    branch: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_worktree_create",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "destination": destination.to_string_lossy(),
            "branch": branch,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn start_git_operation_control(
    repository: &Path,
    action: GitOperationAction,
) -> Result<VcsOperationTicket, String> {
    let result = write_capability(
        "git_operation_control",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "action": action.as_str(),
            "wait_ms": 0
        }),
    )?;
    let operation_id = result
        .get("operation")
        .and_then(|operation| operation.get("operation_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "VCS capability did not return operation_id".to_string())?;
    Ok(VcsOperationTicket {
        operation_id: operation_id.to_string(),
    })
}

pub fn git_commit_state(repository: &Path) -> Result<GitCommitState, String> {
    let data = read_capability(
        "git_commit_state",
        json!({"schema_version": 1, "repository": repository.to_string_lossy()}),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_commit_state response: {error}"))
}

pub fn git_commit_subject_warning(repository: &Path, message: &str) -> Option<String> {
    read_capability(
        "git_commit_check",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "message": message
        }),
    )
    .ok()
    .and_then(|data| {
        data.get("warning")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
    })
}

#[derive(Clone, Debug, Default)]
pub struct GitCommitUiOptions {
    pub message: String,
    pub amend: bool,
    pub signoff: bool,
    pub signing: GitSigningMode,
    pub skip_hooks: bool,
    pub author: Option<String>,
    pub push: bool,
}

#[derive(Clone, Debug, Default)]
pub struct GitCommitUiResult {
    pub short_hash: String,
    pub subject: String,
    pub amended: bool,
    pub pushed: bool,
    pub command_output: Option<String>,
    pub push_error: Option<String>,
}

pub fn git_commit_capability(
    repository: &Path,
    options: GitCommitUiOptions,
) -> Result<GitCommitUiResult, String> {
    let result = run_vcs_capability(
        "git_commit",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "message": options.message,
            "amend": options.amend,
            "signoff": options.signoff,
            "signing": options.signing,
            "skip_hooks": options.skip_hooks,
            "author": options.author,
            "push_after": options.push.then(|| json!({})),
            "wait_ms": 0
        }),
    )?;
    let push_value = result.get("push").unwrap_or(&Value::Null);
    Ok(GitCommitUiResult {
        short_hash: json_string(&result, "short_hash").unwrap_or_default(),
        subject: json_string(&result, "subject").unwrap_or_default(),
        amended: result
            .get("amended")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        pushed: push_value
            .get("succeeded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        command_output: json_string(&result, "hook_output"),
        push_error: push_value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}

fn graph_scope_value(scope: &GitGraphScope) -> Value {
    match scope {
        GitGraphScope::Repository => json!({"kind": "repository"}),
        GitGraphScope::Directory(path) => json!({
            "kind": "directory",
            "path": path.to_string_lossy().replace('\\', "/")
        }),
        GitGraphScope::File(path) => json!({
            "kind": "file",
            "path": path.to_string_lossy().replace('\\', "/")
        }),
    }
}

pub fn git_graph_context(
    repository: &Path,
    scope: GitGraphScope,
) -> Result<GitGraphContext, String> {
    let data = read_capability(
        "git_graph_context",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "scope": graph_scope_value(&scope),
        }),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_graph_context response: {error}"))
}

pub fn git_log_page(
    repository: &Path,
    scope: GitGraphScope,
    filter: GitLogFilter,
    cursor: Option<&str>,
    limit: u32,
) -> Result<GitLogPage, String> {
    let data = read_capability(
        "git_log",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "scope": graph_scope_value(&scope),
            "filters": filter,
            "limit": limit,
            "cursor": cursor,
        }),
    )?;
    serde_json::from_value(data).map_err(|error| format!("invalid git_log response: {error}"))
}

pub fn git_commit_details(
    repository: &Path,
    scope: GitGraphScope,
    hash: &str,
) -> Result<GitCommitDetails, String> {
    let data = read_capability(
        "git_commit_details",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "scope": graph_scope_value(&scope),
            "commit": hash,
        }),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_commit_details response: {error}"))
}

pub fn git_commit_tree(
    repository: &Path,
    scope: GitGraphScope,
    hash: &str,
) -> Result<Vec<GitTreeEntry>, String> {
    let data = read_capability(
        "git_commit_tree",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "scope": graph_scope_value(&scope),
            "commit": hash,
        }),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_commit_tree response: {error}"))
}

pub fn git_rebase_plan(repository: &Path) -> Result<GitRebasePlan, String> {
    let data = read_capability(
        "git_rebase_plan",
        json!({"schema_version": 1, "repository": repository.to_string_lossy()}),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_rebase_plan response: {error}"))
}

pub fn git_rebase_status(repository: &Path) -> Result<Option<GitRebaseState>, String> {
    let data = read_capability(
        "git_rebase_status",
        json!({"schema_version": 1, "repository": repository.to_string_lossy()}),
    )?;
    data.get("state")
        .cloned()
        .filter(|value| !value.is_null())
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| format!("invalid git_rebase_status response: {error}"))
}

pub fn git_rebase_start(repository: &Path, spec: GitRebaseSpec) -> Result<GitRebaseState, String> {
    let result = run_vcs_capability(
        "git_rebase_start",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "spec": spec,
            "wait_ms": 0
        }),
    )?;
    serde_json::from_value(result)
        .map_err(|error| format!("invalid git_rebase_start response: {error}"))
}

pub fn git_rebase_control(
    repository: &Path,
    action: GitOperationAction,
) -> Result<GitRebaseState, String> {
    let result = run_vcs_capability(
        "git_rebase_control",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "action": action.as_str(),
            "wait_ms": 0
        }),
    )?;
    serde_json::from_value(result)
        .map_err(|error| format!("invalid git_rebase_control response: {error}"))
}

pub fn git_rebase_fixup_worktree(
    repository: &Path,
    commit: &str,
    allow_rewrite_pushed: bool,
) -> Result<GitRebaseState, String> {
    let result = run_vcs_capability(
        "git_rebase_fixup_worktree",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "commit": commit,
            "allow_rewrite_pushed": allow_rewrite_pushed,
            "wait_ms": 0
        }),
    )?;
    serde_json::from_value(result)
        .map_err(|error| format!("invalid git_rebase_fixup_worktree response: {error}"))
}

pub fn git_diff_document(
    repository: &Path,
    path: &Path,
    old: DiffEndpoint,
    new: DiffEndpoint,
    ignore_whitespace: bool,
) -> Result<GitDiffDocument, String> {
    let relative = path
        .strip_prefix(repository)
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"));
    let data = read_capability(
        "git_diff_document",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "path": relative,
            "old": old,
            "new": new,
            "ignore_whitespace": ignore_whitespace,
        }),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_diff_document response: {error}"))
}

pub fn git_stash_list(repository: &Path) -> Result<Vec<GitStashEntry>, String> {
    let data = read_capability(
        "git_stash_list",
        json!({"schema_version": 1, "repository": repository.to_string_lossy()}),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_stash_list response: {error}"))
}

pub fn git_stash_diff(repository: &Path, index: u32) -> Result<Vec<GitDiffLine>, String> {
    let data = read_capability(
        "git_stash_diff",
        json!({"schema_version": 1, "repository": repository.to_string_lossy(), "index": index}),
    )?;
    serde_json::from_value(data)
        .map_err(|error| format!("invalid git_stash_diff response: {error}"))
}

pub fn git_stash_save(repository: &Path, options: GitStashSaveOptions) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_stash_save",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "message": options.message,
            "include_untracked": options.include_untracked,
            "keep_index": options.keep_index,
            "paths": options.paths.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>(),
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

fn stash_index_message(repository: &Path, tool: &str, index: u32) -> Result<String, String> {
    let result = run_vcs_capability(
        tool,
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "index": index,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_stash_apply(repository: &Path, index: u32) -> Result<String, String> {
    stash_index_message(repository, "git_stash_apply", index)
}

pub fn git_stash_pop(repository: &Path, index: u32) -> Result<String, String> {
    stash_index_message(repository, "git_stash_pop", index)
}

pub fn git_stash_drop(repository: &Path, index: u32) -> Result<String, String> {
    stash_index_message(repository, "git_stash_drop", index)
}

pub fn git_stash_clear(repository: &Path) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_stash_clear",
        json!({"schema_version": 1, "repository": repository.to_string_lossy(), "wait_ms": 0}),
    )?;
    completion_message(result)
}

pub fn git_stash_branch(repository: &Path, index: u32, branch: &str) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_stash_branch",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "index": index,
            "branch": branch,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_reset_capability(
    repository: &Path,
    mode: GitResetMode,
    target: &str,
) -> Result<String, String> {
    let result = run_vcs_capability(
        "git_reset",
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "mode": mode,
            "target": target,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

fn git_commits_message(
    repository: &Path,
    tool: &str,
    commits: &[String],
) -> Result<String, String> {
    let result = run_vcs_capability(
        tool,
        json!({
            "schema_version": 1,
            "repository": repository.to_string_lossy(),
            "commits": commits,
            "wait_ms": 0
        }),
    )?;
    completion_message(result)
}

pub fn git_revert(repository: &Path, commits: &[String]) -> Result<String, String> {
    git_commits_message(repository, "git_revert", commits)
}

pub fn git_cherry_pick(repository: &Path, commits: &[String]) -> Result<String, String> {
    git_commits_message(repository, "git_cherry_pick", commits)
}

fn git_simple_message(repository: &Path, tool: &str) -> Result<String, String> {
    let result = run_vcs_capability(
        tool,
        json!({"schema_version": 1, "repository": repository.to_string_lossy(), "wait_ms": 0}),
    )?;
    completion_message(result)
}

pub fn git_revert_continue(repository: &Path) -> Result<String, String> {
    git_simple_message(repository, "git_revert_continue")
}

pub fn git_revert_abort(repository: &Path) -> Result<String, String> {
    git_simple_message(repository, "git_revert_abort")
}

pub fn git_cherry_pick_continue(repository: &Path) -> Result<String, String> {
    git_simple_message(repository, "git_cherry_pick_continue")
}

pub fn git_cherry_pick_skip(repository: &Path) -> Result<String, String> {
    git_simple_message(repository, "git_cherry_pick_skip")
}

pub fn git_cherry_pick_abort(repository: &Path) -> Result<String, String> {
    git_simple_message(repository, "git_cherry_pick_abort")
}

pub fn parse_agent_review_json(payload: &str) -> Result<AgentReview, String> {
    kite_core::agent_review::parse_review_json(payload).map_err(|error| error.redacted_message())
}

pub fn agent_default_draft_directory() -> Result<PathBuf, String> {
    kite_core::agent_review::default_draft_directory().map_err(|error| error.to_string())
}

pub fn agent_record_audit_event(
    review: &AgentReview,
    user_confirmed_write: bool,
    outcome: AgentAuditOutcome,
) {
    let event = kite_core::agent_review::build_audit_event(review, user_confirmed_write, outcome);
    let _ = kite_core::agent_review::append_audit_event(&event, None);
}

pub fn agent_respond_to_permission(
    request: &AgentPermissionRequest,
    decision: AgentReviewPermissionDecision,
    task_id: &str,
    transport: AgentReviewTransport,
) -> Result<kite_core::agent_review::AgentPermissionResponse, String> {
    kite_core::agent_review::respond_to_permission(request, decision, task_id, transport)
        .map_err(|error| error.to_string())
}

pub fn git_remote_fetch(
    path: &Path,
    all_remotes: bool,
    credentials: Option<&GitCredentials>,
    monitor: &GitOperationMonitor,
) -> Result<String, GitFailure> {
    kite_core::git::remote::fetch(
        path,
        &kite_core::git::remote::GitFetchOptions {
            remote: None,
            all_remotes,
            prune: true,
        },
        credentials,
        monitor,
    )
}

pub fn git_remote_pull(
    path: &Path,
    options: &GitPullOptions,
    credentials: Option<&GitCredentials>,
    monitor: &GitOperationMonitor,
) -> Result<String, GitFailure> {
    kite_core::git::remote::pull(path, options, credentials, monitor)
}

pub fn git_remote_push(
    path: &Path,
    options: &GitPushOptions,
    credentials: Option<&GitCredentials>,
    monitor: &GitOperationMonitor,
) -> Result<String, GitFailure> {
    kite_core::git::remote::push(path, options, credentials, monitor)
}

pub fn git_clone_repository(
    url: &str,
    target: &Path,
    shallow_depth: Option<u32>,
    credentials: Option<&GitCredentials>,
    monitor: &GitOperationMonitor,
) -> Result<PathBuf, GitFailure> {
    kite_core::git::remote::clone_repository(
        url,
        target,
        &kite_core::git::remote::GitCloneOptions { shallow_depth },
        credentials,
        monitor,
    )
    .map(|result| result.path)
}

pub fn git_push_preview(
    path: &Path,
    options: &GitPushOptions,
) -> Result<GitPushPreview, GitFailure> {
    kite_core::git::remote::push_preview(path, options)
}

pub fn git_commit_files(path: &Path, oid: &str) -> Result<Vec<RemoteGitFileChange>, GitFailure> {
    kite_core::git::remote::commit_files(path, oid)
}

pub fn git_init_repository(path: &Path) -> Result<PathBuf, GitFailure> {
    kite_core::git::remote::init_repository(path)
}

pub fn git_list_remotes(path: &Path) -> Result<Vec<GitRemote>, GitFailure> {
    kite_core::git::remote::list_remotes(path)
}

pub fn git_add_remote(path: &Path, name: &str, url: &str) -> Result<(), GitFailure> {
    kite_core::git::remote::add_remote(path, name, url)
}

pub fn git_rename_remote(path: &Path, old: &str, new: &str) -> Result<(), GitFailure> {
    kite_core::git::remote::rename_remote(path, old, new)
}

pub fn git_set_remote_url(
    path: &Path,
    name: &str,
    fetch_url: &str,
    push_url: Option<&str>,
) -> Result<(), GitFailure> {
    kite_core::git::remote::set_remote_url(path, name, fetch_url, push_url)
}

pub fn git_remove_remote(path: &Path, name: &str) -> Result<(), GitFailure> {
    kite_core::git::remote::remove_remote(path, name)
}

pub fn git_delete_partial_clone(path: &Path) -> Result<(), GitFailure> {
    kite_core::git::remote::delete_partial_clone(path)
}

pub fn git_adopt_partial_clone(path: &Path, target: &Path) -> Result<(), GitFailure> {
    kite_core::git::remote::adopt_partial_clone(path, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn updater_settings_and_session_use_isolated_core_clients() {
        assert!(!std::ptr::eq(core(), update_core()));
        assert!(!std::ptr::eq(core(), settings_core()));
        assert!(!std::ptr::eq(core(), session_core()));
        assert!(!std::ptr::eq(update_core(), settings_core()));
        assert!(!std::ptr::eq(update_core(), session_core()));
        assert!(!std::ptr::eq(settings_core(), session_core()));
    }

    #[test]
    fn search_filters_map_to_core_contract_values() {
        let request = SearchFilters {
            kind: SearchKindFilter::SourceCode,
            modified: SearchTimeFilter::Last7Days,
        }
        .request();
        assert_eq!(request.kind.as_deref(), Some("source_code"));
        assert_eq!(request.modified_within_seconds, Some(604800));
    }
    #[test]
    fn ui_preferences_serialize_to_settings_document_groups() {
        let value = UiPreferences::default().settings_value();
        assert_eq!(value["startup"]["restore_session"], true);
        assert_eq!(value["layout"]["sidebar_visible"], true);
        assert_eq!(value["appearance"], "system");
        assert_eq!(value["updates"]["auto_update"], true);
        assert_eq!(value["updates"]["channel"], "auto");
        assert_eq!(value["updates"]["download_route"], "");
    }

    #[test]
    fn ui_preferences_project_the_update_policy_from_settings() {
        let preferences = preferences_from_value(&json!({
            "settings": {
                "revision": "rev_updates",
                "updates": {
                    "auto_update": false,
                    "channel": "preview",
                    "download_route": "https://mirror.example.com/",
                    "last_checked_at_unix_ms": 42
                }
            }
        }))
        .expect("parse update preferences");
        assert!(!preferences.updates_auto_update);
        assert_eq!(preferences.updates_channel, "preview");
        assert_eq!(
            preferences.updates_download_route,
            "https://mirror.example.com/"
        );
        assert_eq!(preferences.updates_last_checked_at_unix_ms, 42);
        assert_eq!(
            preferences.settings_value()["updates"]["auto_update"],
            false
        );
    }
    #[test]
    fn git_scope_uses_repository_relative_paths() {
        let root = Path::new("C:/repo");
        let path = Path::new("C:/repo/src/main.rs");
        assert_eq!(scope_for_path(path, root)["paths"][0], "src/main.rs");
    }

    #[test]
    fn session_projection_preserves_active_workbench_document() {
        let session = json!({
            "schema_version": 2,
            "revision": "rev_session",
            "active_workspace_id": "workspace-documents",
            "workspaces": [{
                "workspace_id": "workspace-documents",
                "kind": "documents",
                "project_root": "C:/repo",
                "active_tab_id": "doc-b",
                "tabs": [
                    {
                        "tab_id": "doc-a",
                        "kind": "documents",
                        "title": "README.md",
                        "state": {
                            "schema": "kite.document.tab",
                            "schema_version": 1,
                            "path": "C:/repo/README.md",
                            "provider_id": "markdown"
                        }
                    },
                    {
                        "tab_id": "doc-b",
                        "kind": "documents",
                        "title": "notes.md",
                        "state": {
                            "schema": "kite.document.tab",
                            "schema_version": 1,
                            "path": "C:/repo/notes.md",
                            "provider_id": "markdown"
                        }
                    }
                ]
            }],
            "git_client_windows": []
        });
        let projected = parse_session_state(&session)
            .expect("parse session")
            .expect("session present");
        let documents = projected
            .workbench_tabs
            .iter()
            .find(|tab| tab.kind == WorkbenchTabKind::Documents)
            .expect("documents workspace");
        assert_eq!(documents.active_document_tab.as_deref(), Some("doc-b"));
        assert_eq!(documents.documents.len(), 2);
        assert_eq!(documents.documents[1].provider_id, "markdown");
    }

    #[test]
    fn workbench_provider_routing_uses_document_resolve() {
        let root = std::env::temp_dir().join(format!(
            "kite-workbench-provider-{}-{}",
            std::process::id(),
            NEXT_UI_REQUEST.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("create provider fixture");
        let markdown = root.join("README.md");
        let mindmap = root.join("map.xmind");
        let image = root.join("preview.png");
        let docx = root.join("report.docx");
        let xlsx = root.join("sheet.xlsx");
        std::fs::write(&markdown, "# Workbench\n").expect("write markdown");
        std::fs::write(&mindmap, "xmind fixture").expect("write mindmap");
        std::fs::write(&image, "image fixture").expect("write image");
        std::fs::write(&docx, "docx fixture").expect("write docx");
        std::fs::write(&xlsx, "xlsx fixture").expect("write xlsx");

        let markdown =
            resolve_workbench_document(&markdown, Some("markdown")).expect("resolve markdown");
        assert_eq!(markdown.descriptor.provider_id, "markdown");
        assert_eq!(markdown.descriptor.view_kind, "text");
        assert!(markdown.descriptor.can_edit);
        assert!(!markdown.external_required);
        let opened_markdown = open_workbench_document(
            Path::new(&markdown.descriptor.path.expect("markdown path")),
            Some("markdown"),
        )
        .expect("open markdown");
        let session = opened_markdown
            .session
            .expect("editable markdown must reuse its Core session");
        assert_eq!(
            session
                .content
                .as_ref()
                .map(|content| content.text.as_str()),
            Some("# Workbench\n"),
            "the reused session must include the file body instead of seeding an empty editor"
        );

        let mindmap = resolve_workbench_document(&mindmap, Some("xmind")).expect("resolve mindmap");
        assert_eq!(mindmap.descriptor.provider_id, "xmind");
        assert_eq!(mindmap.descriptor.view_kind, "mindmap");
        assert!(!mindmap.external_required);
        let opened_mindmap = open_workbench_document(
            Path::new(&mindmap.descriptor.path.expect("mindmap path")),
            Some("xmind"),
        )
        .expect("open mindmap");
        assert!(
            opened_mindmap.session.is_none(),
            "dedicated mindmap view must own its own Core lifecycle"
        );

        let image = resolve_workbench_document(&image, Some("image")).expect("resolve image");
        assert_eq!(image.descriptor.provider_id, "image");
        assert_eq!(image.descriptor.view_kind, "image");
        assert!(!image.external_required);
        let video = root.join("preview.mp4");
        std::fs::write(&video, "video fixture").expect("write video");
        let video = resolve_workbench_document(&video, Some("video")).expect("resolve video");
        assert_eq!(video.descriptor.provider_id, PROVIDER_VIDEO);
        assert_eq!(video.descriptor.view_kind, "video");
        assert!(!video.external_required);
        let video_path = video.descriptor.path.clone().expect("video path");
        assert!(
            open_workbench_document(Path::new(&video_path), Some("video"))
                .expect("open video")
                .session
                .is_none(),
            "video preview must not leak a document session that the preview view cannot close"
        );
        let inspected = inspect_preview(Path::new(&video_path), false, false, 1, 1, 1)
            .expect("inspect video preview");
        assert!(matches!(inspected.body, PreviewUiBody::Video));
        assert_eq!(
            inspected.disk_sha256, None,
            "video inspection must not hash the full media file"
        );
        assert!(
            open_workbench_document(Path::new(&image.descriptor.path.unwrap()), Some("image"))
                .expect("open image")
                .session
                .is_none(),
            "image preview must not leak a document session that the image view cannot close"
        );

        for (path, provider_id) in [(docx, "docx"), (xlsx, "xlsx")] {
            let external =
                resolve_workbench_document(&path, Some(provider_id)).expect("resolve external");
            assert_eq!(external.descriptor.provider_id, provider_id);
            assert_eq!(external.descriptor.view_kind, "external");
            assert!(external.external_required);
        }

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn document_response_projects_core_revision_and_conflict_state() {
        let data = json!({
            "document": {
                "document_id": "document-test",
                "path": "C:/repo/README.md",
                "display_name": "README.md",
                "content_class": "markdown",
                "language": "markdown",
                "provider_id": "markdown",
                "capabilities": {"can_edit": true, "can_save_as": true}
            },
            "state": {
                "revision": "rev_2",
                "read_only": false,
                "dirty": true,
                "external_changed": true,
                "save_failed": false,
                "external_change_acknowledged": false,
                "baseline": {"logical_sha256": "a", "disk_sha256": "b"},
                "disk": {"disk_sha256": "c"},
                "working_copy_sha256": "d",
                "external_change": {"kind": "content_changed", "change_token": "change-1"},
                "recovery_options": ["reload_from_disk", "keep_working_copy"]
            },
            "content": {
                "kind": "text",
                "text": "# Kite
        ",
                "line_ending": "lf",
                "has_bom": false,
                "logical_sha256": "d",
                "truncated": false
            }
        });
        let session = parse_document_session(&data).expect("document session");
        assert_eq!(session.descriptor.document_id, "document-test");
        assert!(session.descriptor.can_edit);
        assert_eq!(session.state.revision, "rev_2");
        assert!(session.state.dirty);
        assert!(session.state.external_changed);
        assert_eq!(session.state.change_token.as_deref(), Some("change-1"));
        assert_eq!(
            session.content.expect("content").text,
            "# Kite
"
        );
    }

    #[test]
    fn updater_operation_projects_byte_progress_and_helper_boundary() {
        let data = json!({
            "operation": {
                "operation_id": "uop_test",
                "tool": "updater_download",
                "state": "running",
                "phase": "downloading",
                "progress": {
                    "unit": "bytes",
                    "completed": 512,
                    "total": 1024,
                    "current_step": "download"
                },
                "partial": {
                    "artifact_path": "C:/temp/Kite.zip.part",
                    "helper_log_path": "C:/temp/update.log",
                    "install_journal_path": null
                },
                "result": null,
                "error": null,
                "recovery": {"guidance": "resume"}
            }
        });
        let operation = parse_updater_operation(&data).expect("updater operation");
        assert_eq!(operation.operation_id, "uop_test");
        assert_eq!(operation.downloaded_bytes, 512);
        assert_eq!(operation.total_bytes, 1024);
        assert_eq!(operation.fraction(), Some(0.5));
        assert_eq!(
            operation.helper_log_path.as_deref(),
            Some(Path::new("C:/temp/update.log"))
        );
        assert!(!operation.is_terminal());
    }
}
