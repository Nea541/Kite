use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

use serde::{Deserialize, Serialize};

use crate::document::EditorRegistry;
use crate::workbench::{
    WORKBENCH_TAB_FILES, WorkbenchTab, WorkbenchTabKind, builtin_workbench_tabs,
    ensure_builtin_workbench_tabs_with_diagnostics,
};

pub const SESSION_SCHEMA_VERSION: u32 = 2;
const MAX_SESSION_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SESSION_TABS: usize = 64;
const MAX_DOCUMENT_TABS: usize = 64;
const MAX_GIT_CLIENT_WINDOWS: usize = 32;
const MAX_PREVIEW_WINDOW_BYTES: u64 = 512 * 1024;
const MAX_SESSION_CACHE_ENTRIES: usize = 8;
pub const MAX_PREVIEW_WINDOW_TABS: usize = 24;

/// A filesystem identity strong enough to invalidate process-local caches when
/// a session is replaced or modified. The cached value itself is never trusted
/// without re-reading this identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    len: u64,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(windows)]
    volume_serial_number: Option<u32>,
    #[cfg(windows)]
    file_index: Option<u64>,
    #[cfg(windows)]
    creation_time: u64,
    #[cfg(windows)]
    last_write_time: u64,
    #[cfg(windows)]
    file_attributes: u32,
    #[cfg(not(any(unix, windows)))]
    modified_ns: Option<u128>,
    #[cfg(not(any(unix, windows)))]
    created_ns: Option<u128>,
}

pub(crate) fn file_identity(path: &Path) -> Option<FileIdentity> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(windows)]
    let windows_id = crate::platform::windows_file_id(path);
    Some(FileIdentity {
        len: metadata.len(),
        #[cfg(unix)]
        dev: metadata.dev(),
        #[cfg(unix)]
        ino: metadata.ino(),
        #[cfg(unix)]
        mtime: metadata.mtime(),
        #[cfg(unix)]
        mtime_nsec: metadata.mtime_nsec(),
        #[cfg(unix)]
        ctime: metadata.ctime(),
        #[cfg(unix)]
        ctime_nsec: metadata.ctime_nsec(),
        #[cfg(windows)]
        volume_serial_number: windows_id.map(|identity| identity.volume_serial_number),
        #[cfg(windows)]
        file_index: windows_id.map(|identity| identity.file_index),
        #[cfg(windows)]
        creation_time: metadata.creation_time(),
        #[cfg(windows)]
        last_write_time: metadata.last_write_time(),
        #[cfg(windows)]
        file_attributes: metadata.file_attributes(),
        #[cfg(not(any(unix, windows)))]
        modified_ns: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos()),
        #[cfg(not(any(unix, windows)))]
        created_ns: metadata
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos()),
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SessionTabDto {
    pub current_directory: String,
    pub view_mode: String,
    pub show_path_bar: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SessionStateDto {
    pub schema_version: u32,
    #[serde(default)]
    pub active_tab: u32,
    #[serde(default)]
    pub tabs: Vec<SessionTabDto>,
    #[serde(default)]
    pub workbench_tabs: Vec<WorkbenchTab>,
    #[serde(default)]
    pub active_workbench_tab: Option<String>,
    #[serde(default)]
    pub git_client_windows: Vec<GitClientWindowSessionDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct GitClientWindowSessionDto {
    pub repository_root: String,
    pub width: u32,
    pub height: u32,
    /// Percentage of the content width, expressed in basis points.
    pub changes_ratio_bp: u16,
    /// Percentage of the content width, expressed in basis points.
    pub details_ratio_bp: u16,
    /// Percentage of the content height, expressed in basis points.
    pub console_ratio_bp: u16,
    pub console_expanded: bool,
    pub last_view: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PreviewWindowBoundsDto {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PreviewTabSessionDto {
    pub path: String,
    /// `source`, `preview`, or `split`.
    pub markdown_layout: String,
    pub editing: bool,
    pub word_wrap: bool,
    pub line_numbers: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PreviewWindowSessionDto {
    pub bounds: PreviewWindowBoundsDto,
    pub active_tab: u32,
    pub tabs: Vec<PreviewTabSessionDto>,
}
#[derive(Deserialize)]
struct SessionVersionProbe {
    schema_version: u32,
}

#[derive(Deserialize)]
struct SessionV1Dto {
    schema_version: u32,
    #[serde(default)]
    active_tab: u32,
    #[serde(default)]
    tabs: Vec<SessionTabDto>,
    #[serde(default)]
    git_client_windows: Vec<GitClientWindowSessionDto>,
}

#[derive(Clone)]
pub struct SessionLoadDiagnostics {
    pub state: SessionStateDto,
    pub warnings: Vec<String>,
}

struct CachedSessionLoad {
    path: PathBuf,
    identity: FileIdentity,
    diagnostics: SessionLoadDiagnostics,
}

struct CachedSessionSave {
    path: PathBuf,
    identity: FileIdentity,
    state: SessionStateDto,
}

#[derive(Default)]
struct SessionCache {
    loads: Vec<CachedSessionLoad>,
    saves: Vec<CachedSessionSave>,
}

static SESSION_CACHE: OnceLock<Mutex<SessionCache>> = OnceLock::new();

fn session_cache() -> &'static Mutex<SessionCache> {
    SESSION_CACHE.get_or_init(|| Mutex::new(SessionCache::default()))
}

fn cache_session_load(path: &Path, diagnostics: &SessionLoadDiagnostics) {
    let Some(identity) = file_identity(path) else {
        return;
    };
    let mut cache = session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.loads.retain(|entry| entry.path != path);
    cache.loads.push(CachedSessionLoad {
        path: path.to_path_buf(),
        identity,
        diagnostics: diagnostics.clone(),
    });
    trim_session_cache(&mut cache);
}

fn cached_session_load(path: &Path, identity: &FileIdentity) -> Option<SessionLoadDiagnostics> {
    let cache = session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .loads
        .iter()
        .find(|entry| entry.path == path && &entry.identity == identity)
        .map(|entry| entry.diagnostics.clone())
}

fn cache_durable_session(path: &Path, state: &SessionStateDto) {
    let Some(identity) = file_identity(path) else {
        return;
    };
    let mut cache = session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.saves.retain(|entry| entry.path != path);
    cache.saves.push(CachedSessionSave {
        path: path.to_path_buf(),
        identity: identity.clone(),
        state: state.clone(),
    });
    cache.loads.retain(|entry| entry.path != path);
    cache.loads.push(CachedSessionLoad {
        path: path.to_path_buf(),
        identity,
        diagnostics: SessionLoadDiagnostics {
            state: state.clone(),
            warnings: Vec::new(),
        },
    });
    trim_session_cache(&mut cache);
}

fn cached_session_file_identity(path: &Path) -> Option<FileIdentity> {
    let identity = file_identity(path)?;
    let cache = session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .saves
        .iter()
        .any(|entry| entry.path == path && entry.identity == identity)
        .then_some(identity)
}

fn cached_session_save_matches(path: &Path, state: &SessionStateDto) -> bool {
    let Some(identity) = file_identity(path) else {
        return false;
    };
    let cache = session_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .saves
        .iter()
        .any(|entry| entry.path == path && entry.identity == identity && entry.state == *state)
}

fn trim_session_cache(cache: &mut SessionCache) {
    if cache.loads.len() > MAX_SESSION_CACHE_ENTRIES {
        let excess = cache.loads.len() - MAX_SESSION_CACHE_ENTRIES;
        cache.loads.drain(..excess);
    }
    if cache.saves.len() > MAX_SESSION_CACHE_ENTRIES {
        let excess = cache.saves.len() - MAX_SESSION_CACHE_ENTRIES;
        cache.saves.drain(..excess);
    }
}

pub fn load_session() -> Option<SessionStateDto> {
    let path = session_path()?;
    load_session_at(&path)
}

pub fn load_session_with_diagnostics() -> Option<SessionLoadDiagnostics> {
    let path = session_path()?;
    load_session_at_with_diagnostics(&path)
}

pub fn save_session(state: &SessionStateDto) -> Result<(), String> {
    let path = session_path().ok_or_else(|| "cannot resolve the session directory".to_string())?;
    save_session_at(&path, state)
}

pub fn load_git_client_window_state(repository_root: &Path) -> Option<GitClientWindowSessionDto> {
    let state = load_session()?;
    state
        .git_client_windows
        .into_iter()
        .find(|window| same_repository(&window.repository_root, repository_root))
}

pub fn save_git_client_window_state(state: &GitClientWindowSessionDto) -> Result<(), String> {
    let state = normalize_git_client_window(state)
        .ok_or_else(|| "Git client window state is invalid".to_string())?;
    let mut session = load_session().unwrap_or_else(empty_session_state);
    if let Some(existing) = session
        .git_client_windows
        .iter_mut()
        .find(|window| same_repository(&window.repository_root, Path::new(&state.repository_root)))
    {
        *existing = state;
    } else {
        session.git_client_windows.push(state);
    }
    session.git_client_windows.truncate(MAX_GIT_CLIENT_WINDOWS);
    save_session(&session)
}

pub fn load_preview_window_state() -> Option<PreviewWindowSessionDto> {
    let path = preview_window_state_path()?;
    load_preview_window_state_at(&path)
}

pub fn save_preview_window_state(state: &PreviewWindowSessionDto) -> Result<(), String> {
    let path = preview_window_state_path()
        .ok_or_else(|| "cannot resolve the preview window state directory".to_string())?;
    save_preview_window_state_at(&path, state)
}

pub fn clear_preview_window_state() {
    let Some(path) = preview_window_state_path() else {
        return;
    };
    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(backup_path(&path));
}

#[cfg(feature = "performance")]
pub fn load_session_for_performance(path: &Path) -> Option<SessionStateDto> {
    load_session_at(path)
}

#[cfg(feature = "performance")]
pub fn save_session_for_performance(path: &Path, state: &SessionStateDto) -> Result<(), String> {
    save_session_at(path, state)
}

fn session_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KITE_SESSION_PATH") {
        return Some(PathBuf::from(path));
    }
    dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .map(|path| path.join("Kite").join("session.json"))
}

fn preview_window_state_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("KITE_PREVIEW_WINDOW_STATE_PATH") {
        return Some(PathBuf::from(path));
    }
    dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .map(|path| path.join("Kite").join("preview-window.json"))
}

fn normalize_state(state: &SessionStateDto) -> Option<SessionStateDto> {
    normalize_state_with_diagnostics(state).map(|(state, _)| state)
}

fn normalize_state_with_diagnostics(
    state: &SessionStateDto,
) -> Option<(SessionStateDto, Vec<String>)> {
    match state.schema_version {
        1 => normalize_v1_state(&SessionV1Dto {
            schema_version: 1,
            active_tab: state.active_tab,
            tabs: state.tabs.clone(),
            git_client_windows: state.git_client_windows.clone(),
        })
        .map(|state| (state, Vec::new())),
        SESSION_SCHEMA_VERSION => normalize_v2_state_with_diagnostics(state),
        _ => None,
    }
}

fn normalize_v1_state(state: &SessionV1Dto) -> Option<SessionStateDto> {
    if state.schema_version != 1 {
        return None;
    }
    let registry = EditorRegistry::builtin();
    let (tabs, active_tab) = normalize_file_tabs(&state.tabs, state.active_tab);
    let git_client_windows = normalize_git_client_windows(&state.git_client_windows);
    if tabs.is_empty() && git_client_windows.is_empty() {
        return None;
    }
    Some(SessionStateDto {
        schema_version: SESSION_SCHEMA_VERSION,
        active_tab,
        tabs,
        workbench_tabs: builtin_workbench_tabs()
            .into_iter()
            .map(|tab| tab.normalized(&registry))
            .collect(),
        active_workbench_tab: Some(WORKBENCH_TAB_FILES.to_string()),
        git_client_windows,
    })
}

fn normalize_v2_state_with_diagnostics(
    state: &SessionStateDto,
) -> Option<(SessionStateDto, Vec<String>)> {
    if state.schema_version != SESSION_SCHEMA_VERSION {
        return None;
    }
    if state.tabs.is_empty()
        && state.workbench_tabs.is_empty()
        && state.git_client_windows.is_empty()
    {
        return None;
    }
    let registry = EditorRegistry::builtin();
    let (tabs, active_tab) = normalize_file_tabs(&state.tabs, state.active_tab);
    let git_client_windows = normalize_git_client_windows(&state.git_client_windows);

    let (mut workbench_tabs, warnings) =
        ensure_builtin_workbench_tabs_with_diagnostics(&state.workbench_tabs, &registry);
    let mut unique_warnings: Vec<String> = Vec::new();
    for warning in warnings {
        if !unique_warnings
            .iter()
            .any(|existing| same_path_text(existing, &warning))
        {
            unique_warnings.push(warning);
        }
    }

    for tab in &mut workbench_tabs {
        tab.documents.truncate(MAX_DOCUMENT_TABS);
        tab.active_document_tab = tab
            .active_document_tab
            .as_ref()
            .filter(|id| {
                tab.documents
                    .iter()
                    .any(|document| document.document_id == **id)
            })
            .cloned()
            .or_else(|| {
                tab.documents
                    .first()
                    .map(|document| document.document_id.clone())
            });
    }

    let active_workbench_tab = state
        .active_workbench_tab
        .as_ref()
        .filter(|id| workbench_tabs.iter().any(|tab| tab.id == **id))
        .cloned()
        .or_else(|| {
            workbench_tabs
                .iter()
                .find(|tab| tab.kind == WorkbenchTabKind::Files)
                .or_else(|| workbench_tabs.first())
                .map(|tab| tab.id.clone())
        });

    if tabs.is_empty() && workbench_tabs.is_empty() && git_client_windows.is_empty() {
        return None;
    }

    Some((
        SessionStateDto {
            schema_version: SESSION_SCHEMA_VERSION,
            active_tab,
            tabs,
            workbench_tabs,
            active_workbench_tab,
            git_client_windows,
        },
        unique_warnings,
    ))
}

pub fn restore_warning_message(warnings: &[String]) -> Option<String> {
    if warnings.is_empty() {
        return None;
    }
    let shown = warnings.iter().take(3).cloned().collect::<Vec<_>>();
    let remainder = warnings.len().saturating_sub(shown.len());
    let suffix = if remainder == 0 {
        String::new()
    } else {
        format!("；另有 {remainder} 个路径")
    };
    Some(format!(
        "恢复会话时有 {} 个路径已失效，未恢复：{}{suffix}。文件可能已被移动或删除，请重新打开或恢复它们。",
        warnings.len(),
        shown.join("、")
    ))
}

fn normalize_file_tabs(tabs: &[SessionTabDto], active_tab: u32) -> (Vec<SessionTabDto>, u32) {
    let mut normalized = Vec::new();
    let mut active = None;
    let requested_active = usize::try_from(active_tab).unwrap_or(usize::MAX);
    for (index, tab) in tabs.iter().take(MAX_SESSION_TABS).enumerate() {
        let current_directory = tab.current_directory.trim().to_string();
        if current_directory.is_empty() {
            continue;
        }
        let existing_index = normalized.iter().position(|existing: &SessionTabDto| {
            same_path_text(&existing.current_directory, &current_directory)
        });
        if let Some(existing_index) = existing_index {
            if index == requested_active {
                active = Some(existing_index);
            }
            continue;
        }
        if index == requested_active {
            active = Some(normalized.len());
        }
        let view_mode = if tab.view_mode == "list" {
            "list"
        } else {
            "columns"
        };
        normalized.push(SessionTabDto {
            current_directory,
            view_mode: view_mode.to_string(),
            show_path_bar: tab.show_path_bar,
        });
    }
    let active_tab =
        active.unwrap_or_else(|| requested_active.min(normalized.len().saturating_sub(1))) as u32;
    (normalized, active_tab)
}

fn normalize_git_client_windows(
    windows: &[GitClientWindowSessionDto],
) -> Vec<GitClientWindowSessionDto> {
    windows
        .iter()
        .take(MAX_GIT_CLIENT_WINDOWS)
        .filter_map(normalize_git_client_window)
        .fold(Vec::new(), |mut windows, window| {
            if !windows.iter().any(|existing: &GitClientWindowSessionDto| {
                same_repository(
                    &existing.repository_root,
                    Path::new(&window.repository_root),
                )
            }) {
                windows.push(window);
            }
            windows
        })
}

fn normalize_git_client_window(
    state: &GitClientWindowSessionDto,
) -> Option<GitClientWindowSessionDto> {
    let repository_root = state.repository_root.trim();
    if repository_root.is_empty() {
        return None;
    }
    let repository_root = PathBuf::from(repository_root);
    let repository_root = dunce::canonicalize(&repository_root)
        .unwrap_or(repository_root)
        .to_string_lossy()
        .into_owned();

    let mut changes_ratio_bp = state.changes_ratio_bp.clamp(1_400, 4_200);
    let mut details_ratio_bp = state.details_ratio_bp.clamp(1_600, 4_600);
    if changes_ratio_bp + details_ratio_bp > 7_400 {
        let overflow = changes_ratio_bp + details_ratio_bp - 7_400;
        let details_trim = overflow.min(details_ratio_bp.saturating_sub(1_600));
        details_ratio_bp -= details_trim;
        changes_ratio_bp -= overflow - details_trim;
    }
    let last_view = match state.last_view.as_str() {
        "changes" | "diff" | "log" | "graph" => state.last_view.as_str(),
        "details" => "log",
        _ => "changes",
    }
    .to_string();

    Some(GitClientWindowSessionDto {
        repository_root,
        width: state.width.clamp(760, 3_840),
        height: state.height.clamp(520, 2_160),
        changes_ratio_bp,
        details_ratio_bp,
        console_ratio_bp: state.console_ratio_bp.clamp(1_200, 4_500),
        console_expanded: state.console_expanded,
        last_view,
    })
}

fn empty_session_state() -> SessionStateDto {
    SessionStateDto {
        schema_version: SESSION_SCHEMA_VERSION,
        active_tab: 0,
        tabs: Vec::new(),
        workbench_tabs: Vec::new(),
        active_workbench_tab: None,
        git_client_windows: Vec::new(),
    }
}

fn normalize_preview_window_state(
    state: &PreviewWindowSessionDto,
) -> Option<PreviewWindowSessionDto> {
    let mut tabs = Vec::new();
    for tab in state.tabs.iter().take(MAX_PREVIEW_WINDOW_TABS) {
        let path = tab.path.trim();
        if path.is_empty()
            || tabs
                .iter()
                .any(|existing: &PreviewTabSessionDto| same_path(&existing.path, Path::new(path)))
        {
            continue;
        }
        let markdown_layout = match tab.markdown_layout.as_str() {
            "source" => "source",
            "preview" => "preview",
            _ => "split",
        }
        .to_string();
        tabs.push(PreviewTabSessionDto {
            path: path.to_string(),
            markdown_layout,
            editing: tab.editing,
            word_wrap: tab.word_wrap,
            line_numbers: tab.line_numbers,
        });
    }
    if tabs.is_empty() {
        return None;
    }
    let active_tab = usize::try_from(state.active_tab)
        .unwrap_or(usize::MAX)
        .min(tabs.len() - 1) as u32;
    Some(PreviewWindowSessionDto {
        bounds: PreviewWindowBoundsDto {
            x: state.bounds.x.clamp(-32_768, 32_767),
            y: state.bounds.y.clamp(-32_768, 32_767),
            width: state.bounds.width.clamp(640, 3_840),
            height: state.bounds.height.clamp(480, 2_160),
            maximized: state.bounds.maximized,
        },
        active_tab,
        tabs,
    })
}

fn same_path(left: &str, right: &Path) -> bool {
    same_path_text(left, &right.to_string_lossy())
}

fn same_repository(left: &str, right: &Path) -> bool {
    same_path_text(left, &right.to_string_lossy())
}

fn same_path_text(left: &str, right: &str) -> bool {
    let left_text = left.trim();
    let right_text = right.trim();
    if has_windows_path_semantics(left_text) && has_windows_path_semantics(right_text) {
        return normalize_windows_path(left_text)
            .eq_ignore_ascii_case(&normalize_windows_path(right_text));
    }

    let left = Path::new(left_text);
    let right = Path::new(right_text);
    let left = dunce::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = dunce::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

fn has_windows_path_semantics(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\'))
        || path.starts_with("\\\\")
}

fn normalize_windows_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_end_matches(['/', '\\'])
        .to_string()
}

fn load_session_at(path: &Path) -> Option<SessionStateDto> {
    load_session_at_with_diagnostics(path).map(|loaded| loaded.state)
}

fn load_session_at_with_diagnostics(path: &Path) -> Option<SessionLoadDiagnostics> {
    if let Some(identity) = file_identity(path)
        && let Some(loaded) = cached_session_load(path, &identity)
    {
        return Some(loaded);
    }

    let backup = backup_path(path);
    for candidate in [path, backup.as_path()] {
        let Ok(metadata) = fs::metadata(candidate) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_SESSION_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(candidate) else {
            continue;
        };
        let Ok(probe) = serde_json::from_slice::<SessionVersionProbe>(&bytes) else {
            continue;
        };
        let migrated_v1 = probe.schema_version == 1;
        let state = match probe.schema_version {
            1 => serde_json::from_slice::<SessionV1Dto>(&bytes)
                .ok()
                .and_then(|state| normalize_v1_state(&state))
                .map(|state| (state, Vec::new())),
            SESSION_SCHEMA_VERSION => serde_json::from_slice::<SessionStateDto>(&bytes)
                .ok()
                .and_then(|state| normalize_state_with_diagnostics(&state)),
            _ => return None,
        };
        if let Some((state, warnings)) = state {
            if migrated_v1 && candidate == path {
                let _ = save_session_at(path, &state);
                return Some(SessionLoadDiagnostics { state, warnings });
            }
            let loaded = SessionLoadDiagnostics { state, warnings };
            if candidate == path {
                cache_session_load(path, &loaded);
            }
            return Some(loaded);
        }
    }
    None
}

fn load_preview_window_state_at(path: &Path) -> Option<PreviewWindowSessionDto> {
    let backup = backup_path(path);
    for candidate in [path, backup.as_path()] {
        let Ok(metadata) = fs::metadata(candidate) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_PREVIEW_WINDOW_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(candidate) else {
            continue;
        };
        let Ok(state) = serde_json::from_slice::<PreviewWindowSessionDto>(&bytes) else {
            continue;
        };
        if let Some(state) = normalize_preview_window_state(&state) {
            return Some(state);
        }
    }
    None
}

fn save_preview_window_state_at(
    path: &Path,
    state: &PreviewWindowSessionDto,
) -> Result<(), String> {
    let state = normalize_preview_window_state(state)
        .ok_or_else(|| "preview window state is invalid".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create preview window directory: {error}"))?;
    }
    let bytes = serde_json::to_vec_pretty(&state)
        .map_err(|error| format!("cannot serialize preview window state: {error}"))?;
    if bytes.len() as u64 > MAX_PREVIEW_WINDOW_BYTES {
        return Err("preview window state is too large".to_string());
    }
    let temporary = temporary_path(path);
    let backup = backup_path(path);
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| format!("cannot create temporary preview window file: {error}"))?;
        file.write_all(&bytes)
            .map_err(|error| format!("cannot write temporary preview window file: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("cannot sync temporary preview window file: {error}"))?;
    }
    if path.exists() {
        if backup.exists() {
            fs::remove_file(&backup)
                .map_err(|error| format!("cannot replace preview window backup: {error}"))?;
        }
        fs::rename(path, &backup)
            .map_err(|error| format!("cannot rotate preview window state: {error}"))?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        if backup.exists() && !path.exists() {
            let _ = fs::rename(&backup, path);
        }
        let _ = fs::remove_file(&temporary);
        return Err(format!("cannot replace preview window state: {error}"));
    }
    Ok(())
}

fn save_session_at(path: &Path, state: &SessionStateDto) -> Result<(), String> {
    // The common autosave path reruns with an already normalized snapshot. Avoid cloning and
    // normalizing it again when the durable file still has the same identity and state.
    if cached_session_save_matches(path, state) {
        return Ok(());
    }
    if cached_session_file_identity(path).is_none() {
        ensure_existing_session_is_rewritable(path)?;
    }
    let state = normalize_state(state).ok_or_else(|| "session state is invalid".to_string())?;
    let trusted_existing = cached_session_file_identity(path).is_some();
    if trusted_existing {
        if cached_session_save_matches(path, &state) {
            return Ok(());
        }
    } else {
        ensure_existing_session_is_rewritable(path)?;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create session directory: {error}"))?;
    }

    let bytes = serde_json::to_vec(&state)
        .map_err(|error| format!("cannot serialize session state: {error}"))?;
    if bytes.len() as u64 > MAX_SESSION_BYTES {
        return Err("session state is too large".to_string());
    }

    let temporary = temporary_path(path);
    let backup = backup_path(path);
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| format!("cannot create temporary session file: {error}"))?;
        file.write_all(&bytes)
            .map_err(|error| format!("could not write temporary session file: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("could not sync temporary session file: {error}"))?;
    }

    if path.exists() {
        if backup.exists() {
            fs::remove_file(&backup)
                .map_err(|error| format!("cannot replace session backup: {error}"))?;
        }
        fs::rename(path, &backup)
            .map_err(|error| format!("cannot rotate session backup: {error}"))?;
    }

    if let Err(error) = fs::rename(&temporary, path) {
        if backup.exists() && !path.exists() {
            let _ = fs::rename(&backup, path);
        }
        let _ = fs::remove_file(&temporary);
        return Err(format!("cannot replace session file: {error}"));
    }
    cache_durable_session(path, &state);
    Ok(())
}

fn ensure_existing_session_is_rewritable(path: &Path) -> Result<(), String> {
    let Ok(metadata) = fs::metadata(path) else {
        return Ok(());
    };
    if !metadata.is_file() {
        return Err("session path is not a file".to_string());
    }
    if metadata.len() > MAX_SESSION_BYTES {
        return Err("existing session file is too large to replace".to_string());
    }
    let bytes =
        fs::read(path).map_err(|error| format!("cannot inspect existing session file: {error}"))?;
    let probe = serde_json::from_slice::<SessionVersionProbe>(&bytes)
        .map_err(|_| "existing session file is invalid and was not overwritten".to_string())?;
    if !(1..=SESSION_SCHEMA_VERSION).contains(&probe.schema_version) {
        return Err(format!(
            "unsupported session schema version {}; existing file was not overwritten",
            probe.schema_version
        ));
    }
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::PROVIDER_MARKDOWN;
    use crate::workbench::{DocumentTab, WORKBENCH_TAB_DOCUMENTS, WORKBENCH_TAB_GIT, WorkbenchTab};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_session_path(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "kite-session-{label}-{}-{unique}",
                std::process::id()
            ))
            .join("session.json")
    }

    fn temp_document_path(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "kite-session-document-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).expect("create document directory");
        let path = directory.join("README.md");
        fs::write(&path, "# hello").expect("write document");
        path
    }

    fn tab(path: &str) -> SessionTabDto {
        SessionTabDto {
            current_directory: path.to_string(),
            view_mode: "columns".to_string(),
            show_path_bar: true,
        }
    }

    fn git_window(last_view: &str) -> GitClientWindowSessionDto {
        GitClientWindowSessionDto {
            repository_root: "C:/repo".to_string(),
            width: 1_200,
            height: 800,
            changes_ratio_bp: 2_500,
            details_ratio_bp: 2_500,
            console_ratio_bp: 2_000,
            console_expanded: true,
            last_view: last_view.to_string(),
        }
    }

    fn v2_state() -> SessionStateDto {
        SessionStateDto {
            schema_version: SESSION_SCHEMA_VERSION,
            active_tab: 0,
            tabs: vec![tab("C:/one")],
            workbench_tabs: builtin_workbench_tabs(),
            active_workbench_tab: Some(WORKBENCH_TAB_FILES.to_string()),
            git_client_windows: Vec::new(),
        }
    }

    fn state_with_tabs(count: usize) -> SessionStateDto {
        let mut state = v2_state();
        state.active_tab = count.saturating_sub(1) as u32;
        state.tabs = (0..count)
            .map(|index| tab(&format!("C:/fixture/tab-{index:02}")))
            .collect();
        state
    }

    #[test]
    fn saves_and_loads_a_normalized_session() {
        let path = temp_session_path("roundtrip");
        let mut state = v2_state();
        state.active_tab = 99;
        state.tabs.push(tab("C:/two"));

        save_session_at(&path, &state).expect("save session");
        let loaded = load_session_at(&path).expect("load session");

        assert_eq!(loaded.schema_version, SESSION_SCHEMA_VERSION);
        assert_eq!(loaded.active_tab, 1);
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.workbench_tabs.len(), 3);
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn session_cache_reuses_idempotent_saves_and_tracks_external_replacement() {
        let path = temp_session_path("cache-identity");
        let first = state_with_tabs(20);
        let second = {
            let mut state = first.clone();
            state.tabs[0].current_directory = "C:/fixture/replaced".to_string();
            state
        };

        save_session_at(&path, &first).expect("save first session");
        let durable_identity = file_identity(&path).expect("session identity");
        save_session_at(&path, &first).expect("idempotent save");
        assert_eq!(
            file_identity(&path).expect("unchanged session identity"),
            durable_identity,
            "an unchanged durable save must not rewrite the session file"
        );
        assert_eq!(
            load_session_at(&path).expect("cached load").tabs[0].current_directory,
            first.tabs[0].current_directory
        );

        let replacement = path.with_extension("json.next");
        fs::write(
            &replacement,
            serde_json::to_vec(&second).expect("serialize replacement session"),
        )
        .expect("write replacement session");
        fs::rename(&replacement, &path).expect("replace session file");

        assert_eq!(
            load_session_at(&path).expect("load replaced session").tabs[0].current_directory,
            second.tabs[0].current_directory,
            "the cached state must be invalidated by file replacement"
        );
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    #[ignore = "targeted performance measurement; run explicitly in release mode"]
    fn session_cache_performance_measurement() {
        use std::hint::black_box;
        use std::time::Instant;

        fn percentile(
            mut samples: Vec<std::time::Duration>,
            percentile: f64,
        ) -> std::time::Duration {
            samples.sort_unstable();
            let index = ((samples.len() - 1) as f64 * percentile).ceil() as usize;
            samples[index]
        }

        fn sample_batch(iterations: usize, mut operation: impl FnMut()) -> std::time::Duration {
            let start = Instant::now();
            for _ in 0..iterations {
                operation();
            }
            start.elapsed() / iterations as u32
        }

        let path = temp_session_path("performance");
        let mut state = state_with_tabs(20);
        save_session_at(&path, &state).expect("seed durable session");
        black_box(load_session_at(&path).expect("warm load cache"));

        let load_samples = (0..20)
            .map(|_| {
                sample_batch(4_096, || {
                    black_box(load_session_at(&path).expect("cached load"));
                })
            })
            .collect::<Vec<_>>();
        let idempotent_save_samples = (0..20)
            .map(|_| {
                sample_batch(4_096, || {
                    save_session_at(&path, &state).expect("idempotent save");
                })
            })
            .collect::<Vec<_>>();

        let mut durable_samples = Vec::with_capacity(10);
        for index in 0..10 {
            state.active_tab = (index % 20) as u32;
            let start = Instant::now();
            save_session_at(&path, &state).expect("durable changed save");
            durable_samples.push(start.elapsed());
        }

        let sync_probe = path.with_extension("sync-probe");
        let payload = [0_u8; 8 * 1024];
        let sync_samples = (0..10)
            .map(|_| {
                let start = Instant::now();
                let mut file = OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&sync_probe)
                    .expect("open sync probe");
                file.write_all(&payload).expect("write sync probe");
                file.sync_all().expect("sync sync probe");
                start.elapsed()
            })
            .collect::<Vec<_>>();

        eprintln!(
            "session-cache load p50={:?} p95={:?}; idempotent-save p50={:?} p95={:?}; durable-save p50={:?} p95={:?}; raw-write-sync p50={:?} p95={:?}",
            percentile(load_samples.clone(), 0.50),
            percentile(load_samples, 0.95),
            percentile(idempotent_save_samples.clone(), 0.50),
            percentile(idempotent_save_samples, 0.95),
            percentile(durable_samples.clone(), 0.50),
            percentile(durable_samples, 0.95),
            percentile(sync_samples.clone(), 0.50),
            percentile(sync_samples, 0.95),
        );
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn falls_back_to_the_previous_session_when_the_primary_is_corrupt() {
        let path = temp_session_path("backup");
        let first = {
            let mut state = v2_state();
            state.tabs = vec![tab("C:/first")];
            state
        };
        let second = {
            let mut state = v2_state();
            state.tabs = vec![tab("C:/second")];
            state
        };

        save_session_at(&path, &first).expect("save first session");
        save_session_at(&path, &second).expect("save second session");
        fs::write(&path, b"not json").expect("corrupt primary session");

        let loaded = load_session_at(&path).expect("load backup session");
        assert_eq!(loaded.tabs[0].current_directory, "C:/first");
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn refuses_to_overwrite_future_or_corrupt_session_files() {
        let path = temp_session_path("preserve-future");
        fs::create_dir_all(path.parent().expect("parent")).expect("create session parent");
        let future = br#"{"schema_version":99,"active_tab":0,"tabs":[]}"#;
        fs::write(&path, future).expect("write future session");
        assert!(save_session_at(&path, &v2_state()).is_err());
        assert_eq!(fs::read(&path).expect("read future session"), future);

        fs::write(&path, b"not json").expect("write corrupt session");
        assert!(save_session_at(&path, &v2_state()).is_err());
        assert_eq!(fs::read(&path).expect("read corrupt session"), b"not json");
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn rejects_an_empty_or_future_session() {
        let path = temp_session_path("invalid");
        let mut empty = empty_session_state();
        assert!(save_session_at(&path, &empty).is_err());

        empty.schema_version = SESSION_SCHEMA_VERSION + 1;
        empty.tabs.push(tab("C:/future"));
        assert!(save_session_at(&path, &empty).is_err());
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn migrates_v1_file_tabs_and_rewrites_json_as_v2() {
        let path = temp_session_path("migration");
        fs::create_dir_all(path.parent().expect("parent")).expect("create session parent");
        let v1 = serde_json::json!({
            "schema_version": 1,
            "active_tab": 1,
            "tabs": [
                {"current_directory": "C:/one", "view_mode": "columns", "show_path_bar": true},
                {"current_directory": "C:/two", "view_mode": "list", "show_path_bar": false}
            ],
            "git_client_windows": [{
                "repository_root": "C:/repo",
                "width": 1200,
                "height": 800,
                "changes_ratio_bp": 2500,
                "details_ratio_bp": 2500,
                "console_ratio_bp": 2000,
                "console_expanded": true,
                "last_view": "diff"
            }]
        });
        fs::write(&path, serde_json::to_vec_pretty(&v1).expect("serialize v1"))
            .expect("write v1 session");

        let loaded = load_session_at(&path).expect("load migrated session");
        assert_eq!(loaded.schema_version, SESSION_SCHEMA_VERSION);
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.active_tab, 1);
        assert_eq!(
            loaded.active_workbench_tab.as_deref(),
            Some(WORKBENCH_TAB_FILES)
        );
        assert_eq!(loaded.workbench_tabs.len(), 3);
        assert_eq!(loaded.git_client_windows[0].last_view, "diff");

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).expect("read rewritten session"))
                .expect("parse rewritten session");
        assert_eq!(persisted["schema_version"], SESSION_SCHEMA_VERSION);
        assert!(persisted.get("workbench_tabs").is_some());
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn v2_restores_builtin_modes_when_only_git_and_documents_are_saved() {
        let path = temp_session_path("git-documents");
        let document_path = temp_document_path("only");
        let registry = EditorRegistry::builtin();
        let document = DocumentTab::from_path(&document_path, &registry).expect("document tab");
        let mut documents = WorkbenchTab::new(WorkbenchTabKind::Documents);
        documents.open_document(document);
        let state = SessionStateDto {
            schema_version: SESSION_SCHEMA_VERSION,
            active_tab: 0,
            tabs: Vec::new(),
            workbench_tabs: vec![WorkbenchTab::new(WorkbenchTabKind::Git), documents],
            active_workbench_tab: Some(WORKBENCH_TAB_DOCUMENTS.to_string()),
            git_client_windows: Vec::new(),
        };

        save_session_at(&path, &state).expect("save v2 git/documents session");
        let loaded = load_session_at(&path).expect("load v2 session");
        assert_eq!(loaded.workbench_tabs.len(), 3);
        assert!(
            loaded
                .workbench_tabs
                .iter()
                .any(|tab| tab.id == WORKBENCH_TAB_FILES)
        );
        assert!(
            loaded
                .workbench_tabs
                .iter()
                .any(|tab| tab.id == WORKBENCH_TAB_GIT)
        );
        let documents = loaded
            .workbench_tabs
            .iter()
            .find(|tab| tab.id == WORKBENCH_TAB_DOCUMENTS)
            .expect("documents tab");
        assert_eq!(documents.documents.len(), 1);
        assert_eq!(
            loaded.active_workbench_tab.as_deref(),
            Some(WORKBENCH_TAB_DOCUMENTS)
        );
        let _ = fs::remove_dir_all(document_path.parent().expect("document parent"));
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn v2_roundtrip_preserves_git_layout_and_deduplicates_documents() {
        let path = temp_session_path("v2-roundtrip");
        let document_path = temp_document_path("roundtrip");
        let registry = EditorRegistry::builtin();
        let document = DocumentTab::from_path(&document_path, &registry).expect("document tab");
        let mut documents = WorkbenchTab::new(WorkbenchTabKind::Documents);
        documents.open_document(document.clone());
        documents.open_document(document);
        let mut state = v2_state();
        state.workbench_tabs = vec![
            WorkbenchTab::new(WorkbenchTabKind::Files),
            WorkbenchTab::new(WorkbenchTabKind::Git),
            documents,
        ];
        state.git_client_windows = vec![git_window("diff")];

        save_session_at(&path, &state).expect("save v2");
        let loaded = load_session_at(&path).expect("load v2");
        assert_eq!(loaded.git_client_windows.len(), 1);
        assert!(loaded.git_client_windows[0].console_expanded);
        assert_eq!(loaded.git_client_windows[0].last_view, "diff");
        let documents = loaded
            .workbench_tabs
            .iter()
            .find(|tab| tab.kind == WorkbenchTabKind::Documents)
            .expect("documents tab");
        assert_eq!(documents.documents.len(), 1);
        assert_eq!(documents.documents[0].provider_id, PROVIDER_MARKDOWN);
        let _ = fs::remove_dir_all(document_path.parent().expect("document parent"));
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn v1_and_v2_file_tab_deduplication_and_active_remapping() {
        let v1 = SessionV1Dto {
            schema_version: 1,
            active_tab: 2,
            tabs: vec![tab("C:/one"), tab("C:/one"), tab("C:/two")],
            git_client_windows: Vec::new(),
        };
        let migrated = normalize_v1_state(&v1).expect("migrate");
        assert_eq!(migrated.tabs.len(), 2);
        assert_eq!(migrated.tabs[1].current_directory, "C:/two");
        assert_eq!(migrated.active_tab, 1);

        let mut v2 = v2_state();
        v2.tabs = vec![tab("C:/one"), tab("C:/one"), tab("C:/two")];
        v2.active_tab = 2;
        let normalized = normalize_state(&v2).expect("normalize v2");
        assert_eq!(normalized.tabs.len(), 2);
        assert_eq!(normalized.active_tab, 1);
    }

    #[test]
    fn active_duplicate_file_tab_remaps_to_its_surviving_tab() {
        let v1 = SessionV1Dto {
            schema_version: 1,
            active_tab: 1,
            tabs: vec![tab("C:/one"), tab("C:/one"), tab("C:/two")],
            git_client_windows: Vec::new(),
        };
        let migrated = normalize_v1_state(&v1).expect("migrate");
        assert_eq!(migrated.tabs.len(), 2);
        assert_eq!(migrated.active_tab, 0);
        assert_eq!(migrated.tabs[0].current_directory, "C:/one");

        let mut v2 = v2_state();
        v2.active_tab = 1;
        v2.tabs = vec![tab("C:/one"), tab("C:/one"), tab("C:/two")];
        let normalized = normalize_state(&v2).expect("normalize v2");
        assert_eq!(normalized.tabs.len(), 2);
        assert_eq!(normalized.active_tab, 0);
        assert_eq!(normalized.tabs[0].current_directory, "C:/one");
    }

    #[test]
    fn document_normalization_drops_empty_invalid_and_duplicate_paths() {
        let registry = EditorRegistry::builtin();
        let path = temp_document_path("normalize");
        let valid = DocumentTab::from_path(&path, &registry).expect("document tab");
        let mut empty = valid.clone();
        empty.document_id = "empty".to_string();
        empty.path.clear();
        let mut missing = valid.clone();
        missing.document_id = "missing".to_string();
        missing.path = path
            .with_extension("missing")
            .to_string_lossy()
            .into_owned();
        let mut duplicate = valid.clone();
        duplicate.document_id = "duplicate".to_string();
        let tab = WorkbenchTab {
            id: "documents".to_string(),
            kind: WorkbenchTabKind::Documents,
            title: "Documents".to_string(),
            closable: false,
            documents: vec![valid, empty, missing, duplicate],
            active_document_tab: None,
        }
        .normalized(&registry);
        assert_eq!(tab.documents.len(), 1);
        let _ = fs::remove_dir_all(path.parent().expect("document parent"));
    }

    #[test]
    fn missing_restored_documents_are_reported_instead_of_silently_dropped() {
        let path = temp_session_path("missing-document-warning");
        let document_path = temp_document_path("missing-warning");
        let missing_path = document_path.with_extension("missing");
        let registry = EditorRegistry::builtin();
        let valid = DocumentTab::from_path(&document_path, &registry).expect("valid document");
        let missing = DocumentTab {
            document_id: "missing-document".to_string(),
            path: missing_path.to_string_lossy().into_owned(),
            provider_id: PROVIDER_MARKDOWN.to_string(),
            view_state: None,
        };
        let mut documents = WorkbenchTab::new(WorkbenchTabKind::Documents);
        documents.open_document(valid);
        documents.open_document(missing);
        let state = SessionStateDto {
            schema_version: SESSION_SCHEMA_VERSION,
            active_tab: 0,
            tabs: Vec::new(),
            workbench_tabs: vec![
                WorkbenchTab::new(WorkbenchTabKind::Files),
                WorkbenchTab::new(WorkbenchTabKind::Git),
                documents,
            ],
            active_workbench_tab: Some(WORKBENCH_TAB_DOCUMENTS.to_string()),
            git_client_windows: Vec::new(),
        };

        fs::create_dir_all(path.parent().expect("session parent")).expect("create session parent");
        fs::write(
            &path,
            serde_json::to_vec_pretty(&state).expect("serialize raw session"),
        )
        .expect("write raw session with stale document path");
        let loaded = load_session_at_with_diagnostics(&path).expect("load session");
        let warnings = loaded.warnings;

        assert_eq!(
            loaded
                .state
                .workbench_tabs
                .iter()
                .find(|tab| tab.kind == WorkbenchTabKind::Documents)
                .expect("documents tab")
                .documents
                .len(),
            1,
            "the inaccessible document tab is not restored"
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(&missing_path.to_string_lossy().into_owned()));
        let message = restore_warning_message(&warnings).expect("restore warning message");
        assert!(message.contains("未恢复"));
        assert!(message.contains(&missing_path.to_string_lossy().into_owned()));
        let _ = fs::remove_dir_all(document_path.parent().expect("document parent"));
        let _ = fs::remove_dir_all(path.parent().expect("session parent"));
    }

    #[test]
    fn valid_restore_without_warnings_has_no_visible_warning() {
        assert!(restore_warning_message(&[]).is_none());
    }

    #[test]
    fn normalizes_git_client_window_state() {
        let state = GitClientWindowSessionDto {
            repository_root: "  C:/repo  ".to_string(),
            width: 10,
            height: 9_000,
            changes_ratio_bp: 9_000,
            details_ratio_bp: 9_000,
            console_ratio_bp: 10,
            console_expanded: true,
            last_view: "unknown".to_string(),
        };
        let normalized = normalize_git_client_window(&state).expect("valid state");
        assert_eq!(normalized.width, 760);
        assert_eq!(normalized.height, 2_160);
        assert!(normalized.changes_ratio_bp >= 1_400);
        assert!(normalized.details_ratio_bp >= 1_600);
        assert!(normalized.changes_ratio_bp + normalized.details_ratio_bp <= 7_400);
        assert_eq!(normalized.console_ratio_bp, 1_200);
        assert_eq!(normalized.last_view, "changes");
    }
    #[test]
    fn preview_window_state_round_trips_and_normalizes_tabs_and_bounds() {
        let path = temp_session_path("preview-window");
        let state = PreviewWindowSessionDto {
            bounds: PreviewWindowBoundsDto {
                x: -99_999,
                y: 99_999,
                width: 1,
                height: 9_999,
                maximized: true,
            },
            active_tab: 9,
            tabs: vec![
                PreviewTabSessionDto {
                    path: " C:/notes.md ".to_string(),
                    markdown_layout: "source".to_string(),
                    editing: true,
                    word_wrap: false,
                    line_numbers: true,
                },
                PreviewTabSessionDto {
                    path: "c:/NOTES.md".to_string(),
                    markdown_layout: "weird".to_string(),
                    editing: false,
                    word_wrap: true,
                    line_numbers: false,
                },
                PreviewTabSessionDto {
                    path: "C:/main.rs".to_string(),
                    markdown_layout: "split".to_string(),
                    editing: false,
                    word_wrap: true,
                    line_numbers: true,
                },
            ],
        };
        save_preview_window_state_at(&path, &state).expect("save preview window state");
        let loaded = load_preview_window_state_at(&path).expect("load preview window state");
        assert_eq!(loaded.active_tab, 1);
        assert!(loaded.bounds.maximized);
        assert_eq!(loaded.bounds.x, -32_768);
        assert_eq!(loaded.bounds.y, 32_767);
        assert_eq!(loaded.bounds.width, 640);
        assert_eq!(loaded.bounds.height, 2_160);
        assert_eq!(loaded.tabs.len(), 2);
        assert_eq!(loaded.tabs[0].markdown_layout, "source");
        assert_eq!(loaded.tabs[1].markdown_layout, "split");
        let _ = fs::remove_dir_all(path.parent().expect("preview state parent"));
    }
}
