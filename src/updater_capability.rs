//! UI-independent updater capability with process-scoped operations.
//!
//! Release discovery, artifact identity, download verification, install
//! confirmation, status/events, cancellation, and durable install journals are
//! owned here. Platform helpers are treated as backends only.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;
use zip::ZipArchive;

use crate::core_api::{CoreError, CoreErrorKind};
use crate::update_route::{RouteTrace, UpdateRoute};
use crate::updater::{
    Sha256FileError, parse_release_version, parse_sha256, request_agents_for, sha256_file,
    sha256_file_with_checkpoint, update_agent_with_https, validate_asset_name,
};

const MAX_RELEASE_BYTES: u64 = 1024 * 1024;
const MAX_RELEASE_LIST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_WAIT_MS: u64 = 30_000;
const MAX_EVENTS: usize = 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const PROGRESS_EVENT_INTERVAL: Duration = Duration::from_millis(100);
const DOWNLOAD_RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_millis(750),
];
const FIXED_RELEASE_API_URL: &str = "https://api.github.com/repos/Nea541/Kite/releases/latest";
const FIXED_RELEASES_API_URL: &str =
    "https://api.github.com/repos/Nea541/Kite/releases?per_page=30";
const FIXED_RELEASE_FEED_URL: &str = "https://github.com/Nea541/Kite/releases.atom";
const FIXED_RELEASE_PAGE_URL: &str = "https://github.com/Nea541/Kite/releases/latest";
const FIXED_DOWNLOAD_PREFIX: &str = "https://github.com/Nea541/Kite/releases/download/";
const USER_AGENT: &str = concat!(
    "Kite/",
    env!("KITE_BUILD_VERSION"),
    " (+https://github.com/Nea541/Kite)"
);

static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdaterTarget {
    #[serde(rename = "windows-x86_64")]
    WindowsX64,
    #[serde(rename = "macos-aarch64")]
    MacOSArm64,
}

impl UpdaterTarget {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WindowsX64 => "windows-x86_64",
            Self::MacOSArm64 => "macos-aarch64",
        }
    }

    pub const fn platform(self) -> &'static str {
        match self {
            Self::WindowsX64 => "windows",
            Self::MacOSArm64 => "macos",
        }
    }

    pub const fn arch(self) -> &'static str {
        match self {
            Self::WindowsX64 => "x86_64",
            Self::MacOSArm64 => "aarch64",
        }
    }

    fn host() -> Option<Self> {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            return Some(Self::WindowsX64);
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            return Some(Self::MacOSArm64);
        }
        #[allow(unreachable_code)]
        None
    }

    fn parse(value: &str, host: Option<Self>) -> Result<Self, CoreError> {
        match value {
            "windows-x86_64" => Ok(Self::WindowsX64),
            "macos-aarch64" => Ok(Self::MacOSArm64),
            "auto" => host.ok_or_else(|| {
                updater_error(
                    "updater_platform_unsupported",
                    CoreErrorKind::InvalidInput,
                    false,
                    "Kite updater v1 supports Windows x86_64 and macOS arm64 only",
                )
            }),
            _ => Err(CoreError::invalid_args(
                "target must be auto, windows-x86_64, or macos-aarch64",
            )),
        }
    }

    fn expected_asset(self, version: &Version) -> String {
        match self {
            Self::WindowsX64 => format!("Kite-v{version}-windows-x64.zip"),
            Self::MacOSArm64 => format!("Kite-v{version}-macOS-arm64.zip"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateChannel {
    Stable,
    Preview,
}

impl UpdateChannel {
    fn parse(value: &str, default: Self) -> Result<Self, CoreError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(default),
            "stable" => Ok(Self::Stable),
            "preview" => Ok(Self::Preview),
            _ => Err(CoreError::invalid_args(
                "channel must be auto, stable, or preview",
            )),
        }
    }

    fn from_version(version: &Version) -> Self {
        if version.pre.is_empty() {
            Self::Stable
        } else {
            Self::Preview
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }

    fn artifact_channel(version: &Version) -> &'static str {
        if version.pre.is_empty() {
            "stable"
        } else {
            "preview"
        }
    }
}

#[derive(Clone, Debug)]
struct UpdaterConfig {
    current_version: Version,
    host_target: Option<UpdaterTarget>,
    build_channel: UpdateChannel,
    release_api_url: String,
    releases_api_url: String,
    release_feed_url: String,
    release_page_url: String,
    download_prefix: String,
    data_root: PathBuf,
    fixture_mode: bool,
    fixture_target_path: Option<PathBuf>,
    fixture_helper_pid: Option<u32>,
}

impl UpdaterConfig {
    fn production() -> Self {
        let data_root = dirs::data_local_dir()
            .or_else(dirs::cache_dir)
            .unwrap_or_else(std::env::temp_dir);
        let current_version =
            Version::parse(crate::build_info::VERSION).unwrap_or_else(|_| Version::new(0, 0, 0));
        Self {
            build_channel: UpdateChannel::from_version(&current_version),
            current_version,
            host_target: UpdaterTarget::host(),
            release_api_url: FIXED_RELEASE_API_URL.to_string(),
            releases_api_url: FIXED_RELEASES_API_URL.to_string(),
            release_feed_url: FIXED_RELEASE_FEED_URL.to_string(),
            release_page_url: FIXED_RELEASE_PAGE_URL.to_string(),
            download_prefix: FIXED_DOWNLOAD_PREFIX.to_string(),
            data_root,
            fixture_mode: false,
            fixture_target_path: None,
            fixture_helper_pid: None,
        }
    }

    fn fixture(
        base_url: &str,
        data_root: PathBuf,
        current_version: &str,
        target: UpdaterTarget,
    ) -> Result<Self, CoreError> {
        let base_url = base_url.trim_end_matches('/');
        if !(base_url.starts_with("http://127.0.0.1:")
            || base_url.starts_with("http://localhost:")
            || base_url.starts_with("https://"))
        {
            return Err(CoreError::invalid_args(
                "fixture updater base URL must use loopback HTTP or HTTPS",
            ));
        }
        let current_version = Version::parse(current_version).map_err(|error| {
            CoreError::invalid_args(format!("invalid fixture current version: {error}"))
        })?;
        let mut data_root = data_root;
        data_root.push("Kite");
        Ok(Self {
            build_channel: UpdateChannel::from_version(&current_version),
            current_version,
            host_target: Some(target),
            release_api_url: format!("{base_url}/api/releases/latest"),
            releases_api_url: format!("{base_url}/api/releases?per_page=30"),
            release_feed_url: format!("{base_url}/releases.atom"),
            release_page_url: format!("{base_url}/releases/latest"),
            download_prefix: format!("{base_url}/releases/download/"),
            data_root,
            fixture_mode: true,
            fixture_target_path: Some(PathBuf::from("fixture-Kite.exe")),
            fixture_helper_pid: Some(4242),
        })
    }

    fn helpers_dir(&self) -> PathBuf {
        self.data_root.join("updates")
    }

    fn current_platform(&self) -> (&'static str, &'static str) {
        self.host_target
            .map(|target| (target.platform(), target.arch()))
            .unwrap_or((std::env::consts::OS, std::env::consts::ARCH))
    }

    fn accepts_url(&self, url: &Url, release_tag: &str, asset_name: &str) -> bool {
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return false;
        }
        if self.fixture_mode {
            let expected = format!("{}{release_tag}/{asset_name}", self.download_prefix);
            return url.as_str() == expected;
        }
        if url.scheme() != "https" || url.host_str() != Some("github.com") {
            return false;
        }
        let tail = format!("/releases/download/{release_tag}/{asset_name}");
        let Some(repository_path) = url.path().strip_suffix(&tail) else {
            return false;
        };
        let mut segments = repository_path.trim_start_matches('/').split('/');
        let (Some(owner), Some(repo), None) = (segments.next(), segments.next(), segments.next())
        else {
            return false;
        };
        let canonical = owner.eq_ignore_ascii_case("Nea541") && repo.eq_ignore_ascii_case("Kite");
        let legacy = owner.eq_ignore_ascii_case("wyz541") && repo.eq_ignore_ascii_case("Kite");
        canonical || legacy
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ArtifactRef {
    pub artifact_id: String,
    pub release_tag: String,
    pub version: String,
    pub channel: String,
    pub target: String,
    pub asset_name: String,
    pub asset_url: String,
    pub size: u64,
    pub sha256: String,
    pub release_bound: bool,
}

impl ArtifactRef {
    fn new(
        release_tag: &str,
        version: &Version,
        target: UpdaterTarget,
        asset_name: String,
        asset_url: String,
        size: u64,
        sha256: String,
    ) -> Self {
        let release_tag = normalized_release_tag(release_tag, version);
        let sha256 = sha256.to_ascii_lowercase();
        let channel = UpdateChannel::artifact_channel(version);
        let artifact_id = format!(
            "kite:{channel}:{}:{release_tag}:sha256:{sha256}",
            target.as_str()
        );
        Self {
            artifact_id,
            release_tag,
            version: version.to_string(),
            channel: channel.to_string(),
            target: target.as_str().to_string(),
            asset_name,
            asset_url,
            size,
            sha256,
            release_bound: true,
        }
    }

    fn target(&self) -> Result<UpdaterTarget, CoreError> {
        UpdaterTarget::parse(&self.target, None)
    }

    fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Clone, Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: Option<String>,
    body: Option<String>,
    published_at: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Clone, Debug, Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn normalized_release_tag(_tag: &str, version: &Version) -> String {
    format!("v{version}")
}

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
    HandedOff,
}

impl OperationState {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::TimedOut | Self::HandedOff
        )
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationPhase {
    Preparing,
    Connecting,
    Downloading,
    Verifying,
    Staging,
    WaitingForExit,
    Replacing,
    Launching,
    RollingBack,
    Cleanup,
    Completed,
}

fn phase_name(phase: OperationPhase) -> &'static str {
    match phase {
        OperationPhase::Preparing => "preparing",
        OperationPhase::Connecting => "connecting",
        OperationPhase::Downloading => "downloading",
        OperationPhase::Verifying => "verifying",
        OperationPhase::Staging => "staging",
        OperationPhase::WaitingForExit => "waiting_for_exit",
        OperationPhase::Replacing => "replacing",
        OperationPhase::Launching => "launching",
        OperationPhase::RollingBack => "rolling_back",
        OperationPhase::Cleanup => "cleanup",
        OperationPhase::Completed => "completed",
    }
}

#[derive(Clone, Debug, Serialize)]
struct ProgressSnapshot {
    unit: &'static str,
    completed: u64,
    total: Option<u64>,
    current_step: String,
    indeterminate: bool,
}

impl ProgressSnapshot {
    fn steps(current_step: impl Into<String>) -> Self {
        Self {
            unit: "steps",
            completed: 0,
            total: Some(6),
            current_step: current_step.into(),
            indeterminate: false,
        }
    }

    fn bytes(completed: u64, total: u64) -> Self {
        let (total, indeterminate) = if total == 0 {
            (None, true)
        } else {
            (Some(total), false)
        };
        Self {
            unit: "bytes",
            completed,
            total,
            current_step: "download".to_string(),
            indeterminate,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
struct PartialState {
    artifact_path: Option<String>,
    verified: bool,
    resumed_from_bytes: u64,
    handed_off: bool,
    helper_pid: Option<u32>,
    helper_log_path: Option<String>,
    install_journal_path: Option<String>,
    residual_paths: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
struct RecoveryState {
    kind: &'static str,
    safe_to_retry: bool,
    resume_supported: bool,
    resume_offset: Option<u64>,
    artifact_path: Option<String>,
    install_journal_path: Option<String>,
    guidance: String,
}

impl RecoveryState {
    fn retry() -> Self {
        Self {
            kind: "retry",
            safe_to_retry: true,
            resume_supported: false,
            resume_offset: None,
            artifact_path: None,
            install_journal_path: None,
            guidance: "Retry with a new operation.".to_string(),
        }
    }

    fn resume(path: Option<String>, offset: u64) -> Self {
        Self {
            kind: "resume",
            safe_to_retry: true,
            resume_supported: true,
            resume_offset: Some(offset),
            artifact_path: path,
            install_journal_path: None,
            guidance:
                "Re-run updater_download with the same artifact to resume the Kite-owned partial."
                    .to_string(),
        }
    }

    fn verify_on_next_launch(path: Option<String>, journal: Option<String>) -> Self {
        Self {
            kind: "verify_on_next_launch",
            safe_to_retry: false,
            resume_supported: false,
            resume_offset: None,
            artifact_path: path,
            install_journal_path: journal,
            guidance: "The platform helper owns the replacement transaction. Inspect the journal on next launch.".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct UpdaterEvent {
    seq: u64,
    at_unix_ms: u64,
    #[serde(rename = "type")]
    event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<OperationPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<ProgressSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifact: Option<ArtifactRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    helper_pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_journal_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<CoreError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    partial: Option<PartialState>,
}

impl UpdaterEvent {
    fn new(event_type: &str) -> Self {
        Self {
            seq: 0,
            at_unix_ms: unix_ms(),
            event_type: event_type.to_string(),
            phase: None,
            progress: None,
            code: None,
            details: None,
            artifact: None,
            helper_pid: None,
            install_journal_path: None,
            result: None,
            error: None,
            partial: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
struct UpdaterOperationSnapshot {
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
    artifact: Option<ArtifactRef>,
    progress: ProgressSnapshot,
    partial: PartialState,
    result: Option<Value>,
    error: Option<CoreError>,
    warnings: Vec<Value>,
    recovery: RecoveryState,
}

struct OperationInner {
    state: OperationState,
    phase: OperationPhase,
    started_at_unix_ms: Option<u64>,
    updated_at_unix_ms: u64,
    finished_at_unix_ms: Option<u64>,
    cancel_requested: bool,
    progress: ProgressSnapshot,
    partial: PartialState,
    result: Option<Value>,
    error: Option<CoreError>,
    warnings: Vec<Value>,
    recovery: RecoveryState,
    events: Vec<UpdaterEvent>,
    events_truncated: bool,
    last_progress_event: Option<Instant>,
}

struct UpdaterOperation {
    operation_id: String,
    tool: &'static str,
    trace_id: String,
    created_at_unix_ms: u64,
    artifact: Option<ArtifactRef>,
    deadline: Instant,
    cancel: AtomicBool,
    inner: Mutex<OperationInner>,
    changed: Condvar,
}

impl UpdaterOperation {
    fn new(
        operation_id: String,
        tool: &'static str,
        trace_id: String,
        artifact: Option<ArtifactRef>,
        progress: ProgressSnapshot,
        operation_timeout_ms: u64,
    ) -> Self {
        Self {
            operation_id,
            tool,
            trace_id,
            created_at_unix_ms: unix_ms(),
            artifact,
            deadline: Instant::now() + Duration::from_millis(operation_timeout_ms),
            cancel: AtomicBool::new(false),
            inner: Mutex::new(OperationInner {
                state: OperationState::Queued,
                phase: OperationPhase::Preparing,
                started_at_unix_ms: None,
                updated_at_unix_ms: unix_ms(),
                finished_at_unix_ms: None,
                cancel_requested: false,
                progress,
                partial: PartialState::default(),
                result: None,
                error: None,
                warnings: Vec::new(),
                recovery: RecoveryState::retry(),
                events: Vec::new(),
                events_truncated: false,
                last_progress_event: None,
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, OperationInner>, CoreError> {
        self.inner.lock().map_err(|_| {
            updater_error(
                "updater_internal_error",
                CoreErrorKind::Internal,
                false,
                "updater operation lock is poisoned",
            )
        })
    }

    fn record_event_locked(&self, inner: &mut OperationInner, mut event: UpdaterEvent) {
        let seq = inner
            .events
            .last()
            .map_or(1, |previous| previous.seq.saturating_add(1));
        event.seq = seq;
        event.at_unix_ms = unix_ms();
        inner.updated_at_unix_ms = event.at_unix_ms;
        inner.events.push(event);
        if inner.events.len() > MAX_EVENTS {
            let excess = inner.events.len() - MAX_EVENTS;
            inner.events.drain(0..excess);
            inner.events_truncated = true;
        }
        self.changed.notify_all();
    }

    fn mark_started(&self) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.started_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.state = OperationState::Running;
        self.record_event_locked(&mut inner, UpdaterEvent::new("started"));
        Ok(())
    }

    fn set_phase(&self, phase: OperationPhase) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok(());
        }
        if inner.phase != phase {
            inner.phase = phase;
            inner.progress.current_step = phase_name(phase).to_string();
            let mut event = UpdaterEvent::new("phase_changed");
            event.phase = Some(phase);
            self.record_event_locked(&mut inner, event);
        }
        Ok(())
    }

    fn update_progress(
        &self,
        progress: ProgressSnapshot,
        force_event: bool,
    ) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        if inner.state.is_terminal() {
            return Ok(());
        }
        inner.progress = progress.clone();
        let now = Instant::now();
        if force_event
            || inner
                .last_progress_event
                .is_none_or(|last| now.duration_since(last) >= PROGRESS_EVENT_INTERVAL)
        {
            inner.last_progress_event = Some(now);
            let mut event = UpdaterEvent::new("progress");
            event.phase = Some(inner.phase);
            event.progress = Some(progress);
            self.record_event_locked(&mut inner, event);
        }
        Ok(())
    }

    fn set_partial(&self, partial: PartialState, recovery: RecoveryState) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        inner.partial = partial;
        inner.recovery = recovery;
        Ok(())
    }

    fn record_artifact_verified(&self, artifact: ArtifactRef) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let mut event = UpdaterEvent::new("artifact_verified");
        event.artifact = Some(artifact);
        self.record_event_locked(&mut inner, event);
        Ok(())
    }

    fn is_cancel_requested(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn checkpoint(&self) -> Result<(), CoreError> {
        if Instant::now() >= self.deadline {
            self.cancel.store(true, Ordering::Relaxed);
            return Err(updater_error(
                "updater_timeout",
                CoreErrorKind::Timeout,
                true,
                "updater operation exceeded its timeout",
            ));
        }
        if self.is_cancel_requested() {
            return Err(updater_error(
                "updater_cancelled",
                CoreErrorKind::Cancelled,
                true,
                "updater operation cancelled",
            ));
        }
        Ok(())
    }

    fn complete_success(&self, result: Value, partial: PartialState) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.state = OperationState::Succeeded;
        inner.phase = OperationPhase::Completed;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.result = Some(result.clone());
        inner.error = None;
        inner.partial = partial;
        inner.progress.current_step = "completed".to_string();
        inner.progress.indeterminate = false;
        inner.recovery = RecoveryState::retry();
        let mut event = UpdaterEvent::new("completed");
        event.result = Some(result);
        self.record_event_locked(&mut inner, event);
        self.changed.notify_all();
        Ok(())
    }

    fn complete_handoff(&self, result: Value, partial: PartialState) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.state = OperationState::HandedOff;
        inner.phase = OperationPhase::WaitingForExit;
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.result = Some(result.clone());
        inner.error = None;
        inner.progress.completed = inner.progress.total.unwrap_or(6);
        inner.progress.current_step = "waiting_for_exit".to_string();
        inner.progress.indeterminate = false;
        inner.partial = partial;
        inner.recovery = RecoveryState::verify_on_next_launch(
            inner.partial.artifact_path.clone(),
            inner.partial.install_journal_path.clone(),
        );
        let mut helper_event = UpdaterEvent::new("helper_started");
        helper_event.helper_pid = inner.partial.helper_pid;
        helper_event.install_journal_path = inner.partial.install_journal_path.clone();
        self.record_event_locked(&mut inner, helper_event);
        let mut event = UpdaterEvent::new("completed");
        event.result = Some(result);
        self.record_event_locked(&mut inner, event);
        self.changed.notify_all();
        Ok(())
    }

    fn complete_failure(&self, error: CoreError) -> Result<(), CoreError> {
        let mut inner = self.lock()?;
        let now = unix_ms();
        inner.state = match error.code.as_str() {
            "updater_cancelled" => OperationState::Cancelled,
            "updater_timeout" => OperationState::TimedOut,
            _ => OperationState::Failed,
        };
        inner.finished_at_unix_ms = Some(now);
        inner.updated_at_unix_ms = now;
        inner.error = Some(error.clone());
        inner.progress.indeterminate = false;
        let event_type = match inner.state {
            OperationState::Cancelled => "cancelled",
            OperationState::TimedOut => "timed_out",
            _ => "failed",
        };
        let mut event = UpdaterEvent::new(event_type);
        event.error = Some(error);
        event.partial = Some(inner.partial.clone());
        self.record_event_locked(&mut inner, event);
        self.changed.notify_all();
        Ok(())
    }

    fn snapshot_locked(&self, inner: &OperationInner) -> UpdaterOperationSnapshot {
        UpdaterOperationSnapshot {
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
            artifact: self.artifact.clone(),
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
    ) -> Result<Value, CoreError> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms.min(MAX_WAIT_MS));
        let mut inner = self.lock()?;
        loop {
            if inner.state.is_terminal() || wait_ms == 0 || Instant::now() >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let (guard, _) = self.changed.wait_timeout(inner, remaining).map_err(|_| {
                updater_error(
                    "updater_internal_error",
                    CoreErrorKind::Internal,
                    false,
                    "updater operation wait lock is poisoned",
                )
            })?;
            inner = guard;
        }
        let snapshot = self.snapshot_locked(&inner);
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
            "operation": snapshot,
            "events": events,
            "next_event_seq": next_event_seq,
            "events_truncated": inner.events_truncated,
        }))
    }

    fn request_cancel(&self) -> Result<(String, bool), CoreError> {
        let mut inner = self.lock()?;
        if inner.state == OperationState::HandedOff
            || (inner.phase == OperationPhase::WaitingForExit && inner.partial.handed_off)
        {
            return Ok(("not_cancellable".to_string(), false));
        }
        if inner.state.is_terminal() {
            return Ok(("already_terminal".to_string(), false));
        }
        if inner.cancel_requested {
            return Ok(("already_cancelling".to_string(), false));
        }
        inner.cancel_requested = true;
        inner.state = OperationState::Cancelling;
        self.cancel.store(true, Ordering::Relaxed);
        self.record_event_locked(&mut inner, UpdaterEvent::new("cancellation_requested"));
        Ok(("requested".to_string(), true))
    }
}

struct UpdaterRegistry {
    operations: Mutex<HashMap<String, Arc<UpdaterOperation>>>,
}

impl UpdaterRegistry {
    fn new() -> Self {
        Self {
            operations: Mutex::new(HashMap::new()),
        }
    }

    fn insert(&self, operation: Arc<UpdaterOperation>) -> Result<(), CoreError> {
        self.operations
            .lock()
            .map_err(|_| {
                updater_error(
                    "updater_internal_error",
                    CoreErrorKind::Internal,
                    false,
                    "updater registry lock is poisoned",
                )
            })?
            .insert(operation.operation_id.clone(), operation);
        Ok(())
    }

    fn operation(&self, operation_id: &str) -> Result<Arc<UpdaterOperation>, CoreError> {
        self.operations
            .lock()
            .map_err(|_| {
                updater_error(
                    "updater_internal_error",
                    CoreErrorKind::Internal,
                    false,
                    "updater registry lock is poisoned",
                )
            })?
            .get(operation_id)
            .cloned()
            .ok_or_else(|| {
                updater_error(
                    "updater_operation_not_found",
                    CoreErrorKind::NotFound,
                    false,
                    format!("updater operation not found: {operation_id}"),
                )
                .with_details(json!({ "operation_id": operation_id }))
            })
    }
}

#[derive(Clone)]
struct IdempotencyEntry {
    fingerprint: String,
    result: Value,
}

pub struct UpdaterCapability {
    config: Arc<UpdaterConfig>,
    registry: Arc<UpdaterRegistry>,
    idempotency: Mutex<HashMap<String, IdempotencyEntry>>,
}

impl Default for UpdaterCapability {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdaterCapability {
    pub fn new() -> Self {
        Self {
            config: Arc::new(UpdaterConfig::production()),
            registry: Arc::new(UpdaterRegistry::new()),
            idempotency: Mutex::new(HashMap::new()),
        }
    }

    /// Deterministic test constructor. It never contacts GitHub and permits one
    /// loopback HTTP origin as the equivalent fixed Release source.
    pub fn for_fixture(
        base_url: &str,
        data_root: PathBuf,
        current_version: &str,
        target: UpdaterTarget,
    ) -> Result<Self, CoreError> {
        Ok(Self {
            config: Arc::new(UpdaterConfig::fixture(
                base_url,
                data_root,
                current_version,
                target,
            )?),
            registry: Arc::new(UpdaterRegistry::new()),
            idempotency: Mutex::new(HashMap::new()),
        })
    }

    pub fn invoke(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        trace_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<(Value, bool, bool), CoreError> {
        let fingerprint = serde_json::to_string(arguments)
            .map_err(|error| CoreError::new("serialization", error.to_string()))?;
        if let Some(key) = idempotency_key.filter(|key| !key.trim().is_empty())
            && let Some(entry) = self
                .idempotency
                .lock()
                .map_err(|_| {
                    updater_error(
                        "updater_internal_error",
                        CoreErrorKind::Internal,
                        false,
                        "updater idempotency lock is poisoned",
                    )
                })?
                .get(key)
        {
            if entry.fingerprint == fingerprint {
                return Ok((entry.result.clone(), false, true));
            }
            return Err(updater_error(
                "idempotency_conflict",
                CoreErrorKind::Conflict,
                false,
                format!("idempotency key {key} was already used with different updater arguments"),
            ));
        }

        let outcome = match tool {
            "updater_check" => (self.check(arguments)?, false, false),
            "updater_download" => self.download(arguments, trace_id)?,
            "updater_verify" => self.verify(arguments, trace_id)?,
            "updater_install" => self.install(arguments, trace_id)?,
            "updater_status" => (self.status(arguments)?, false, false),
            "updater_cancel" => self.cancel(arguments)?,
            _ => {
                return Err(CoreError::not_found(
                    "unknown_tool",
                    format!("unknown updater capability: {tool}"),
                ));
            }
        };

        if let Some(key) = idempotency_key.filter(|key| !key.trim().is_empty()) {
            self.idempotency
                .lock()
                .map_err(|_| {
                    updater_error(
                        "updater_internal_error",
                        CoreErrorKind::Internal,
                        false,
                        "updater idempotency lock is poisoned",
                    )
                })?
                .insert(
                    key.to_string(),
                    IdempotencyEntry {
                        fingerprint,
                        result: outcome.0.clone(),
                    },
                );
        }
        Ok(outcome)
    }

    fn check(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let target_value = arguments
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("auto");
        let target = UpdaterTarget::parse(target_value, self.config.host_target)?;
        let channel = UpdateChannel::parse(
            arguments
                .get("channel")
                .and_then(Value::as_str)
                .unwrap_or("auto"),
            self.config.build_channel,
        )?;
        let include_notes = arguments
            .get("include_release_notes")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let route = UpdateRoute::from_setting(
            arguments
                .get("download_route")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let route_trace = RouteTrace::new(route.clone());

        let primary = match channel {
            UpdateChannel::Stable => self
                .fetch_release(self.config.release_api_url.as_str(), &route, &route_trace)
                .and_then(|release| {
                    self.evaluate_release(
                        release,
                        target,
                        channel,
                        include_notes,
                        "release_api",
                        &route_trace,
                    )
                }),
            UpdateChannel::Preview => self
                .fetch_preview_release(target, &route, &route_trace)
                .and_then(|release| {
                    self.evaluate_release(
                        release,
                        target,
                        channel,
                        include_notes,
                        "release_api",
                        &route_trace,
                    )
                }),
        };
        let primary_error = match primary {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let fallback_allowed = match channel {
            UpdateChannel::Stable => matches!(
                primary_error.kind,
                CoreErrorKind::External | CoreErrorKind::Forbidden | CoreErrorKind::NotFound
            ),
            UpdateChannel::Preview => primary_error.kind == CoreErrorKind::External,
        };
        if !fallback_allowed {
            return Err(primary_error);
        }

        let fallback = match channel {
            UpdateChannel::Stable => self
                .fetch_release_page_fallback(target, &route, &route_trace)
                .and_then(|release| {
                    self.evaluate_release(
                        release,
                        target,
                        channel,
                        include_notes,
                        "release_page_fallback",
                        &route_trace,
                    )
                }),
            UpdateChannel::Preview => self
                .fetch_preview_release_from_feed(target, &route, &route_trace)
                .and_then(|release| {
                    self.evaluate_release(
                        release,
                        target,
                        channel,
                        include_notes,
                        "release_feed_fallback",
                        &route_trace,
                    )
                }),
        };
        match fallback {
            Ok(value) => Ok(value),
            Err(fallback_error) => {
                let details = json!({
                    "primary_code": primary_error.code,
                    "primary_message": primary_error.message,
                    "fallback_code": fallback_error.code.clone(),
                    "fallback_message": fallback_error.message.clone(),
                });
                Err(fallback_error.with_details(details))
            }
        }
    }

    fn evaluate_release(
        &self,
        release: GithubRelease,
        target: UpdaterTarget,
        channel: UpdateChannel,
        include_notes: bool,
        source: &str,
        route_trace: &RouteTrace,
    ) -> Result<Value, CoreError> {
        let current = &self.config.current_version;
        let latest = parse_release_version(&release.tag_name).map_err(|error| {
            updater_error(
                "updater_release_version_invalid",
                CoreErrorKind::External,
                true,
                error,
            )
        })?;
        if release.draft
            || (channel == UpdateChannel::Stable && (release.prerelease || !latest.pre.is_empty()))
        {
            return Err(updater_error(
                "updater_release_unstable",
                CoreErrorKind::Conflict,
                true,
                "selected GitHub Release is not offered on the stable channel",
            ));
        }
        let reason = if latest > *current {
            "newer"
        } else if latest == *current {
            "up_to_date"
        } else {
            "current_newer"
        };
        let runnable_on_host = self.config.host_target == Some(target);
        let artifact = if reason == "newer" {
            Some(self.select_release_artifact(&release, &latest, target)?)
        } else {
            None
        };
        let release_tag = normalized_release_tag(&release.tag_name, &latest);
        let release_url = release.html_url.clone().unwrap_or_else(|| {
            format!("https://github.com/Nea541/Kite/releases/tag/{release_tag}")
        });
        let install_support = self.install_support(target, artifact.as_ref());
        let (platform, arch) = self.config.current_platform();
        Ok(json!({
            "schema_version": 1,
            "checked_at_unix_ms": unix_ms(),
            "current": {
                "version": current.to_string(),
                "target": target.as_str(),
                "platform": platform,
                "arch": arch,
            },
            "channel": channel.as_str(),
            "source": source,
            "route_used": route_trace.status(),
            "latest": {
                "version": latest.to_string(),
                "release_tag": release_tag,
                "release_name": release.name.filter(|value| !value.trim().is_empty()).unwrap_or_else(|| release.tag_name.clone()),
                "release_url": release_url,
                "published_at": release.published_at,
                "release_notes": if include_notes { release.body.unwrap_or_default() } else { String::new() },
            },
            "update_available": reason == "newer",
            "reason": reason,
            "runnable_on_host": runnable_on_host,
            "artifact": artifact.as_ref().map(ArtifactRef::to_value),
            "install_support": install_support,
            "warnings": [],
        }))
    }

    fn install_support(&self, target: UpdaterTarget, artifact: Option<&ArtifactRef>) -> Value {
        let runnable = self.config.host_target == Some(target);
        let method = match target {
            UpdaterTarget::WindowsX64 => "windows_zip_replace",
            UpdaterTarget::MacOSArm64 => "macos_app_bundle_replace",
        };
        let target_path = if runnable {
            self.install_target_path(target).ok()
        } else {
            None
        };
        let installable = artifact.is_some() && target_path.is_some();
        json!({
            "supported": installable,
            "method": method,
            "requires_restart": true,
            "requires_confirmation": true,
            "target_path": target_path.map(|path| path.to_string_lossy().to_string()),
            "target_writable": installable,
        })
    }

    fn fetch_release(
        &self,
        url: &str,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<GithubRelease, CoreError> {
        let bytes = self.http_get_bytes(
            url,
            "application/vnd.github+json",
            MAX_RELEASE_BYTES,
            route,
            trace,
        )?;
        serde_json::from_slice::<GithubRelease>(&bytes).map_err(|error| {
            updater_error(
                "updater_release_invalid",
                CoreErrorKind::External,
                true,
                format!("cannot parse GitHub Release response: {error}"),
            )
        })
    }

    fn fetch_release_list(
        &self,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<Vec<GithubRelease>, CoreError> {
        let bytes = self.http_get_bytes(
            self.config.releases_api_url.as_str(),
            "application/vnd.github+json",
            MAX_RELEASE_LIST_BYTES,
            route,
            trace,
        )?;
        serde_json::from_slice::<Vec<GithubRelease>>(&bytes).map_err(|error| {
            updater_error(
                "updater_release_invalid",
                CoreErrorKind::External,
                true,
                format!("cannot parse GitHub Releases response: {error}"),
            )
        })
    }

    fn fetch_preview_release(
        &self,
        target: UpdaterTarget,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<GithubRelease, CoreError> {
        let mut releases = self
            .fetch_release_list(route, trace)?
            .into_iter()
            .filter_map(|release| {
                if release.draft {
                    return None;
                }
                let version = parse_release_version(&release.tag_name).ok()?;
                let expected = target.expected_asset(&version);
                let matching = release
                    .assets
                    .iter()
                    .filter(|asset| asset.name.eq_ignore_ascii_case(&expected))
                    .count();
                Some((version, matching, release))
            })
            .collect::<Vec<_>>();
        releases.sort_by(|left, right| right.0.cmp(&left.0));
        for (version, matching, release) in releases {
            if matching > 1 {
                let expected = target.expected_asset(&version);
                return Err(updater_error(
                    "updater_asset_ambiguous",
                    CoreErrorKind::Conflict,
                    false,
                    format!("Release contains multiple assets matching {expected}"),
                ));
            }
            if matching == 1 {
                return Ok(release);
            }
        }
        Err(updater_error(
            "updater_asset_missing",
            CoreErrorKind::NotFound,
            false,
            "no visible Kite Release contains an asset for this platform",
        ))
    }

    fn fetch_preview_release_from_feed(
        &self,
        target: UpdaterTarget,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<GithubRelease, CoreError> {
        let bytes = self.http_get_bytes(
            self.config.release_feed_url.as_str(),
            "application/atom+xml",
            MAX_RELEASE_LIST_BYTES,
            route,
            trace,
        )?;
        let feed = String::from_utf8(bytes).map_err(|error| {
            updater_error(
                "updater_release_invalid",
                CoreErrorKind::External,
                true,
                format!("GitHub Releases feed is not UTF-8: {error}"),
            )
        })?;
        let document = roxmltree::Document::parse(&feed).map_err(|error| {
            updater_error(
                "updater_release_invalid",
                CoreErrorKind::External,
                true,
                format!("cannot parse GitHub Releases feed: {error}"),
            )
        })?;
        let mut candidates = Vec::new();
        for entry in document
            .descendants()
            .filter(|node| node.has_tag_name("entry"))
        {
            let Some(link) = entry
                .children()
                .find(|node| node.has_tag_name("link") && node.attribute("rel") != Some("enclosed"))
                .and_then(|node| node.attribute("href"))
            else {
                continue;
            };
            let tag = link
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or_default();
            let Ok(version) = parse_release_version(tag) else {
                continue;
            };
            let published_at = entry
                .children()
                .find(|node| node.has_tag_name("updated") || node.has_tag_name("published"))
                .and_then(|node| node.text())
                .map(ToOwned::to_owned);
            candidates.push((version, link.to_string(), published_at));
        }
        candidates.sort_by(|left, right| right.0.cmp(&left.0));
        for (version, html_url, published_at) in candidates {
            let tag = format!("v{version}");
            let asset_name = target.expected_asset(&version);
            let checksum_url = format!("{}{tag}/SHA256SUMS.txt", self.config.download_prefix);
            let Ok(checksum_bytes) =
                self.http_get_bytes(&checksum_url, "text/plain", MAX_RELEASE_BYTES, route, trace)
            else {
                continue;
            };
            let Ok(checksums) = String::from_utf8(checksum_bytes) else {
                continue;
            };
            let Ok(sha256) = checksum_for_asset(&checksums, &asset_name) else {
                continue;
            };
            let asset_url = format!("{}{tag}/{asset_name}", self.config.download_prefix);
            self.validate_asset_url(&asset_url, &tag, &asset_name)?;
            // The Releases feed does not include asset sizes. Do not touch the download CDN
            // during an update check (Arke's feed fallback avoids the same extra dependency);
            // the download response supplies the size and SHA-256 remains the integrity anchor.
            let size = 0;
            return Ok(GithubRelease {
                tag_name: tag,
                name: None,
                html_url: Some(html_url),
                body: None,
                published_at,
                draft: false,
                prerelease: !version.pre.is_empty(),
                assets: vec![GithubAsset {
                    name: asset_name,
                    size,
                    digest: Some(format!("sha256:{sha256}")),
                    browser_download_url: asset_url,
                }],
            });
        }
        Err(updater_error(
            "updater_asset_missing",
            CoreErrorKind::NotFound,
            false,
            "GitHub Releases feed has no installable asset for this platform",
        ))
    }

    fn fetch_release_page_fallback(
        &self,
        target: UpdaterTarget,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<GithubRelease, CoreError> {
        let response = self.http_get_response(
            self.config.release_page_url.as_str(),
            "text/html",
            route,
            trace,
        )?;
        let final_url = response.get_url().to_string();
        drop(response);
        let tag = final_url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|value| value.starts_with('v') || value.starts_with('V'))
            .ok_or_else(|| {
                updater_error(
                    "updater_release_api_unavailable",
                    CoreErrorKind::External,
                    true,
                    "release API failed and page fallback did not resolve a version tag",
                )
            })?
            .to_string();
        let version = parse_release_version(&tag).map_err(|error| {
            updater_error(
                "updater_release_version_invalid",
                CoreErrorKind::External,
                true,
                error,
            )
        })?;
        let asset_name = target.expected_asset(&version);
        let checksum_url = format!("{}{tag}/SHA256SUMS.txt", self.config.download_prefix);
        let checksum_bytes =
            self.http_get_bytes(&checksum_url, "text/plain", MAX_RELEASE_BYTES, route, trace)?;
        let checksums = String::from_utf8(checksum_bytes).map_err(|error| {
            updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                format!("SHA256SUMS.txt is not UTF-8: {error}"),
            )
        })?;
        let sha256 = checksum_for_asset(&checksums, &asset_name)?;
        let asset_url = format!("{}{tag}/{asset_name}", self.config.download_prefix);
        // Do not require a HEAD request to the download CDN while checking for an update.
        // Release metadata and SHA256SUMS.txt are enough to report availability; the download
        // itself supplies the authoritative byte length and is still verified by SHA-256.
        let size = 0;
        let normalized_tag = normalized_release_tag(&tag, &version);
        Ok(GithubRelease {
            tag_name: normalized_tag,
            name: None,
            html_url: Some(format!("https://github.com/Nea541/Kite/releases/tag/{tag}")),
            body: None,
            published_at: None,
            draft: false,
            prerelease: false,
            assets: vec![GithubAsset {
                name: asset_name,
                size,
                digest: Some(format!("sha256:{sha256}")),
                browser_download_url: asset_url,
            }],
        })
    }

    fn select_release_artifact(
        &self,
        release: &GithubRelease,
        version: &Version,
        target: UpdaterTarget,
    ) -> Result<ArtifactRef, CoreError> {
        let expected = target.expected_asset(version);
        let matching = release
            .assets
            .iter()
            .filter(|asset| asset.name.eq_ignore_ascii_case(&expected))
            .collect::<Vec<_>>();
        if matching.is_empty() {
            return Err(updater_error(
                "updater_asset_missing",
                CoreErrorKind::NotFound,
                false,
                format!("Release does not contain {expected}"),
            )
            .with_details(json!({ "target": target.as_str(), "asset_name": expected })));
        }
        if matching.len() > 1 {
            return Err(updater_error(
                "updater_asset_ambiguous",
                CoreErrorKind::Conflict,
                false,
                format!("Release contains multiple assets matching {expected}"),
            ));
        }
        let asset = matching[0];
        validate_asset_name(&asset.name).map_err(|error| {
            updater_error(
                "updater_asset_missing",
                CoreErrorKind::NotFound,
                false,
                error,
            )
        })?;
        if asset.size > MAX_ARTIFACT_BYTES {
            return Err(updater_error(
                "updater_artifact_too_large",
                CoreErrorKind::InvalidInput,
                false,
                "Release asset size is outside the updater contract",
            ));
        }
        let digest = asset.digest.as_deref().ok_or_else(|| {
            updater_error(
                "updater_checksum_missing",
                CoreErrorKind::External,
                true,
                "Release asset is missing a SHA-256 digest",
            )
        })?;
        let sha256 = parse_sha256(digest).map_err(|error| {
            updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                error,
            )
        })?;
        let release_tag = normalized_release_tag(&release.tag_name, version);
        self.validate_asset_url(&asset.browser_download_url, &release_tag, &asset.name)?;
        Ok(ArtifactRef::new(
            &release_tag,
            version,
            target,
            asset.name.clone(),
            asset.browser_download_url.clone(),
            asset.size,
            sha256,
        ))
    }

    fn validate_asset_url(
        &self,
        value: &str,
        release_tag: &str,
        asset_name: &str,
    ) -> Result<(), CoreError> {
        validate_asset_name(asset_name).map_err(|error| {
            updater_error(
                "updater_asset_url_untrusted",
                CoreErrorKind::Forbidden,
                false,
                error,
            )
        })?;
        let url = Url::parse(value).map_err(|_| {
            updater_error(
                "updater_asset_url_untrusted",
                CoreErrorKind::Forbidden,
                false,
                "artifact.asset_url is not a valid absolute URL",
            )
        })?;
        if !self.config.accepts_url(&url, release_tag, asset_name) {
            return Err(updater_error(
                "updater_asset_url_untrusted",
                CoreErrorKind::Forbidden,
                false,
                "artifact.asset_url is outside the fixed Kite Release source",
            )
            .with_details(json!({
                "release_tag": release_tag,
                "asset_name": asset_name,
                "download_prefix": self.config.download_prefix,
                "asset_url": value,
            })));
        }
        Ok(())
    }

    fn parse_artifact(&self, value: &Value, require_host: bool) -> Result<ArtifactRef, CoreError> {
        let object = value.as_object().ok_or_else(|| {
            CoreError::invalid_args(
                "artifact must be an object with the complete ArtifactRef fields",
            )
        })?;
        let required = [
            "artifact_id",
            "release_tag",
            "version",
            "channel",
            "target",
            "asset_name",
            "asset_url",
            "size",
            "sha256",
            "release_bound",
        ];
        for field in required {
            if !object.contains_key(field) {
                return Err(CoreError::invalid_args(format!(
                    "artifact.{field} is required"
                )));
            }
        }
        let release_bound = object
            .get("release_bound")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !release_bound {
            return Err(updater_error(
                "updater_release_binding_required",
                CoreErrorKind::PreconditionFailed,
                false,
                "artifact.release_bound must be true for updater download/install",
            ));
        }
        let channel = object
            .get("channel")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let target = UpdaterTarget::parse(
            object
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            None,
        )?;
        if require_host && self.config.host_target != Some(target) {
            return Err(updater_error(
                "updater_platform_unsupported",
                CoreErrorKind::InvalidInput,
                false,
                "artifact target does not match the current host",
            )
            .with_details(json!({ "target": target.as_str() })));
        }
        let version_text = object
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let version = Version::parse(version_text).map_err(|error| {
            CoreError::invalid_args(format!("artifact.version is not SemVer: {error}"))
        })?;
        let expected_channel = UpdateChannel::artifact_channel(&version);
        if channel != expected_channel {
            return Err(CoreError::invalid_args(format!(
                "artifact.channel must be {expected_channel} for version {version}"
            )));
        }
        if version <= self.config.current_version {
            return Err(CoreError::invalid_args(
                "artifact.version must be newer than the current Kite version",
            ));
        }
        let release_tag = object
            .get("release_tag")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let normalized_tag = normalized_release_tag(release_tag, &version);
        let parsed_tag = release_tag.trim().trim_start_matches(['v', 'V']);
        if parsed_tag != version.to_string() {
            return Err(CoreError::invalid_args(
                "artifact.release_tag must match artifact.version",
            ));
        }
        let asset_name = object
            .get("asset_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        validate_asset_name(&asset_name).map_err(|error| {
            updater_error(
                "updater_asset_url_untrusted",
                CoreErrorKind::Forbidden,
                false,
                error,
            )
        })?;
        let expected_name = target.expected_asset(&version);
        if !asset_name.eq_ignore_ascii_case(&expected_name) {
            return Err(updater_error(
                "updater_asset_missing",
                CoreErrorKind::NotFound,
                false,
                "artifact.asset_name is not canonical for its target and version",
            ));
        }
        let asset_url = object
            .get("asset_url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.validate_asset_url(asset_url, &normalized_tag, &asset_name)?;
        let size = object.get("size").and_then(Value::as_u64).unwrap_or(0);
        if size > MAX_ARTIFACT_BYTES {
            return Err(updater_error(
                "updater_artifact_too_large",
                CoreErrorKind::InvalidInput,
                false,
                "artifact.size must not exceed 268435456 bytes",
            ));
        }
        let sha256 = parse_sha256(
            object
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
        .map_err(|error| {
            updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                error,
            )
        })?;
        let artifact = ArtifactRef {
            artifact_id: object
                .get("artifact_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            release_tag: normalized_tag,
            version: version.to_string(),
            channel: channel.to_string(),
            target: target.as_str().to_string(),
            asset_name,
            asset_url: asset_url.to_string(),
            size,
            sha256,
            release_bound: true,
        };
        let expected_id = format!(
            "kite:{}:{}:{}:sha256:{}",
            expected_channel, artifact.target, artifact.release_tag, artifact.sha256
        );
        if artifact.artifact_id != expected_id {
            return Err(CoreError::invalid_args(
                "artifact.artifact_id does not match the normalized artifact identity",
            ));
        }
        Ok(artifact)
    }

    fn direct_http_agents(&self, url: &str) -> Vec<ureq::Agent> {
        if self.config.fixture_mode {
            vec![direct_http_agent(!url.starts_with("http://"))]
        } else {
            request_agents_for(!url.starts_with("http://"))
        }
    }

    fn http_get_response(
        &self,
        url: &str,
        accept: &str,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<ureq::Response, CoreError> {
        let mut last_error = None;
        if !route.is_direct() {
            let request_url = route.requested_url(url);
            let agent = update_agent_with_https(
                route.proxy_url().as_deref(),
                !request_url.starts_with("http://"),
            );
            match update_get_response(&agent, &request_url, accept) {
                Ok(response) => {
                    trace.record_route_success();
                    return Ok(response);
                }
                Err(error) => {
                    trace.record_fallback(error.message.clone());
                    last_error = Some(error);
                }
            }
        }
        for agent in self.direct_http_agents(url) {
            match update_get_response(&agent, url, accept) {
                Ok(response) => return Ok(response),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            updater_error(
                "updater_network_unavailable",
                CoreErrorKind::External,
                true,
                "no updater network transport is available",
            )
        }))
    }

    fn http_get_bytes(
        &self,
        url: &str,
        accept: &str,
        limit: u64,
        route: &UpdateRoute,
        trace: &RouteTrace,
    ) -> Result<Vec<u8>, CoreError> {
        let response = self.http_get_response(url, accept, route, trace)?;
        let mut reader = response.into_reader().take(limit + 1);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map_err(|_| {
            updater_error(
                "updater_network_unavailable",
                CoreErrorKind::External,
                true,
                "updater response was interrupted",
            )
        })?;
        if bytes.len() as u64 > limit {
            return Err(updater_error(
                "updater_release_response_too_large",
                CoreErrorKind::External,
                true,
                "updater response exceeded the fixed size limit",
            ));
        }
        Ok(bytes)
    }

    fn install_target_path(&self, target: UpdaterTarget) -> Result<PathBuf, CoreError> {
        if self.config.host_target != Some(target) {
            return Err(updater_error(
                "updater_platform_unsupported",
                CoreErrorKind::InvalidInput,
                false,
                "target is not runnable on this host",
            ));
        }
        if self.config.fixture_mode {
            return Ok(self
                .config
                .fixture_target_path
                .clone()
                .unwrap_or_else(|| self.config.data_root.join("Kite.exe")));
        }
        match target {
            UpdaterTarget::WindowsX64 => {
                let current = std::env::current_exe().map_err(|error| {
                    updater_error(
                        "updater_install_unsupported",
                        CoreErrorKind::InvalidInput,
                        false,
                        format!("cannot resolve current Kite target: {error}"),
                    )
                })?;
                if current
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_none_or(|name| !name.eq_ignore_ascii_case("Kite.exe"))
                {
                    return Err(updater_error(
                        "updater_install_unsupported",
                        CoreErrorKind::InvalidInput,
                        false,
                        "Core install requires a packaged Kite.exe context",
                    ));
                }
                Ok(current)
            }
            UpdaterTarget::MacOSArm64 => {
                let current = std::env::current_exe().map_err(|error| {
                    updater_error(
                        "updater_install_unsupported",
                        CoreErrorKind::InvalidInput,
                        false,
                        format!("cannot resolve current Kite executable: {error}"),
                    )
                })?;
                current
                    .ancestors()
                    .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))
                    .map(Path::to_path_buf)
                    .ok_or_else(|| {
                        updater_error(
                            "updater_install_unsupported",
                            CoreErrorKind::InvalidInput,
                            false,
                            "Core install requires a packaged Kite.app context",
                        )
                    })
            }
        }
    }

    fn download(
        &self,
        arguments: &Map<String, Value>,
        trace_id: &str,
    ) -> Result<(Value, bool, bool), CoreError> {
        let artifact_value = arguments
            .get("artifact")
            .ok_or_else(|| CoreError::invalid_args("artifact is required"))?;
        let artifact = self.parse_artifact(artifact_value, true)?;
        let route = UpdateRoute::from_setting(
            arguments
                .get("download_route")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let resume_policy = arguments
            .get("resume_policy")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string();
        if !matches!(resume_policy.as_str(), "auto" | "restart") {
            return Err(CoreError::invalid_args(
                "resume_policy must be auto or restart",
            ));
        }
        let wait_ms = arguments
            .get("wait_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(MAX_WAIT_MS);
        let operation_timeout_ms = arguments
            .get("operation_timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(1_800_000)
            .clamp(1, 21_600_000);
        let directory = self
            .config
            .data_root
            .join("updates")
            .join(&artifact.version);
        fs::create_dir_all(&directory).map_err(|error| {
            updater_error(
                "updater_local_storage_unavailable",
                CoreErrorKind::External,
                true,
                format!("cannot create Kite update cache: {error}"),
            )
        })?;
        let destination = directory.join(&artifact.asset_name);
        let partial = directory.join(format!("{}.part", artifact.asset_name));
        let meta_path = directory.join(format!("{}.part.meta.json", artifact.asset_name));

        if existing_artifact_matches(&destination, &artifact)? {
            let existing_size = fs::metadata(&destination)
                .map(|metadata| metadata.len())
                .unwrap_or(artifact.size);
            let operation = self.new_operation(
                "updater_download",
                trace_id,
                Some(artifact.clone()),
                ProgressSnapshot::bytes(existing_size, existing_size),
                operation_timeout_ms,
            )?;
            operation.set_partial(
                PartialState {
                    artifact_path: Some(destination.to_string_lossy().to_string()),
                    verified: true,
                    ..PartialState::default()
                },
                RecoveryState::retry(),
            )?;
            operation.complete_success(
                json!({
                    "artifact": artifact.to_value(),
                    "artifact_path": destination.to_string_lossy(),
                    "verified": true,
                    "reused_existing": true,
                    "downloaded_bytes": existing_size,
                    "resumed_from_bytes": 0,
                }),
                PartialState {
                    artifact_path: Some(destination.to_string_lossy().to_string()),
                    verified: true,
                    ..PartialState::default()
                },
            )?;
            let data = operation.envelope(0, true, 0)?;
            return Ok((data, false, false));
        }

        if resume_policy == "restart" {
            remove_if_exists(&partial)?;
            remove_if_exists(&meta_path)?;
        }
        let operation = self.new_operation(
            "updater_download",
            trace_id,
            Some(artifact.clone()),
            ProgressSnapshot::bytes(0, artifact.size),
            operation_timeout_ms,
        )?;
        // A download can time out before the worker reaches the first network
        // checkpoint. Record the resumable partial path immediately so even an
        // immediate timeout exposes a truthful recovery contract.
        operation.set_partial(
            PartialState {
                artifact_path: Some(partial.to_string_lossy().to_string()),
                verified: false,
                ..PartialState::default()
            },
            RecoveryState::resume(Some(partial.to_string_lossy().to_string()), 0),
        )?;
        let worker_operation = operation.clone();
        let auto_resume = resume_policy == "auto";
        let route = DownloadRouteContext {
            trace: RouteTrace::new(route.clone()),
            route,
        };
        thread::Builder::new()
            .name("kite-update-download".to_string())
            .spawn(move || {
                let _ = thread_priority::set_current_thread_priority(
                    thread_priority::ThreadPriority::Min,
                );
                if let Err(error) = run_download(
                    artifact,
                    destination,
                    partial,
                    meta_path,
                    auto_resume,
                    route,
                    worker_operation.clone(),
                ) {
                    let _ = worker_operation.complete_failure(error);
                }
            })
            .map_err(|error| {
                updater_error(
                    "updater_internal_error",
                    CoreErrorKind::Internal,
                    true,
                    format!("cannot start updater download worker: {error}"),
                )
            })?;
        let data = operation.envelope(0, true, wait_ms)?;
        Ok((data, true, false))
    }

    fn verify(
        &self,
        arguments: &Map<String, Value>,
        trace_id: &str,
    ) -> Result<(Value, bool, bool), CoreError> {
        let path_text = required_string(arguments, "artifact_path")?;
        let artifact_path = canonical_regular_file(Path::new(path_text))?;
        let expected_value = arguments
            .get("expected")
            .ok_or_else(|| CoreError::invalid_args("expected is required"))?;
        let expected_object = expected_value
            .as_object()
            .ok_or_else(|| CoreError::invalid_args("expected must be an object"))?;
        let release_bound = expected_object
            .get("release_bound")
            .and_then(Value::as_bool)
            .ok_or_else(|| CoreError::invalid_args("expected.release_bound is required"))?;
        let expected_asset_name = required_string(expected_object, "asset_name")?.to_string();
        let expected_size = expected_object
            .get("size")
            .and_then(Value::as_u64)
            .filter(|size| *size <= MAX_ARTIFACT_BYTES)
            .ok_or_else(|| CoreError::invalid_args("expected.size is invalid"))?;
        let expected_sha256 =
            parse_sha256(required_string(expected_object, "sha256")?).map_err(|error| {
                updater_error(
                    "updater_checksum_invalid",
                    CoreErrorKind::External,
                    true,
                    error,
                )
            })?;
        let artifact = if release_bound {
            let mut complete = expected_object.clone();
            complete.insert("release_bound".to_string(), json!(true));
            Some(self.parse_artifact(&Value::Object(complete), false)?)
        } else {
            None
        };
        let wait_ms = arguments
            .get("wait_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(MAX_WAIT_MS);
        let operation_timeout_ms = arguments
            .get("operation_timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(300_000)
            .clamp(1, 1_800_000);
        let operation = self.new_operation(
            "updater_verify",
            trace_id,
            artifact.clone(),
            ProgressSnapshot::steps("preparing"),
            operation_timeout_ms,
        )?;
        let worker_operation = operation.clone();
        thread::spawn(move || {
            let result = run_verify(
                expected_asset_name,
                expected_size,
                expected_sha256,
                artifact_path,
                release_bound,
                worker_operation.clone(),
            );
            if let Err(error) = result {
                let _ = worker_operation.complete_failure(error);
            }
        });
        let data = operation.envelope(0, true, wait_ms)?;
        Ok((data, false, false))
    }

    fn install(
        &self,
        arguments: &Map<String, Value>,
        trace_id: &str,
    ) -> Result<(Value, bool, bool), CoreError> {
        let artifact_path_text = required_string(arguments, "artifact_path")?;
        let artifact_path = canonical_regular_file(Path::new(artifact_path_text))?;
        let artifact_value = arguments
            .get("artifact")
            .ok_or_else(|| CoreError::invalid_args("artifact is required"))?;
        let artifact = self.parse_artifact(artifact_value, true)?;
        let confirmed_version = required_string(arguments, "confirmed_version")?;
        if confirmed_version != artifact.version {
            return Err(updater_error(
                "confirmation_mismatch",
                CoreErrorKind::InvalidInput,
                false,
                "confirmed_version does not match artifact.version",
            ));
        }
        if arguments.get("restart").and_then(Value::as_bool) != Some(true) {
            return Err(CoreError::invalid_args(
                "restart must be true for updater_install v1",
            ));
        }
        let target = artifact.target()?;
        let target_path = self.install_target_path(target)?;
        let wait_ms = arguments
            .get("wait_for_handoff_ms")
            .or_else(|| arguments.get("wait_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(10_000)
            .min(MAX_WAIT_MS);
        let operation_timeout_ms = arguments
            .get("operation_timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(600_000)
            .clamp(1, 3_600_000);
        let operation = self.new_operation(
            "updater_install",
            trace_id,
            Some(artifact.clone()),
            ProgressSnapshot::steps("preparing"),
            operation_timeout_ms,
        )?;
        let config = self.config.clone();
        let worker_operation = operation.clone();
        thread::spawn(move || {
            let result = run_install(
                config,
                artifact,
                artifact_path,
                target_path,
                worker_operation.clone(),
            );
            if let Err(error) = result {
                let _ = worker_operation.complete_failure(error);
            }
        });
        let data = operation.envelope(0, true, wait_ms)?;
        let handed_off = data
            .get("operation")
            .and_then(|operation| operation.get("state"))
            .and_then(Value::as_str)
            == Some("handed_off");
        Ok((data, handed_off, false))
    }

    fn status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let operation_id = required_string(arguments, "operation_id")?;
        let after_event_seq = arguments
            .get("after_event_seq")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let wait_ms = arguments
            .get("wait_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(MAX_WAIT_MS);
        let include_events = arguments
            .get("include_events")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        match self.registry.operation(operation_id) {
            Ok(operation) => operation.envelope(after_event_seq, include_events, wait_ms),
            Err(error) if error.code == "updater_operation_not_found" => {
                self.read_install_journal_snapshot(operation_id)
            }
            Err(error) => Err(error),
        }
    }

    fn cancel(&self, arguments: &Map<String, Value>) -> Result<(Value, bool, bool), CoreError> {
        let operation_id = required_string(arguments, "operation_id")?;
        let wait_ms = arguments
            .get("wait_ms")
            .and_then(Value::as_u64)
            .unwrap_or(5_000)
            .min(MAX_WAIT_MS);
        let operation = self.registry.operation(operation_id)?;
        let (cancel_result, changed) = operation.request_cancel()?;
        let mut data = operation.envelope(0, true, wait_ms)?;
        let state = data
            .get("operation")
            .and_then(|operation| operation.get("state"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let already_terminal = cancel_result == "already_terminal"
            || cancel_result == "not_cancellable"
            || matches!(
                state,
                "succeeded" | "failed" | "cancelled" | "timed_out" | "handed_off"
            );
        if let Some(object) = data.as_object_mut() {
            object.insert("cancel_result".to_string(), json!(cancel_result));
            object.insert("already_terminal".to_string(), json!(already_terminal));
        }
        Ok((data, changed, false))
    }

    fn new_operation(
        &self,
        tool: &'static str,
        trace_id: &str,
        artifact: Option<ArtifactRef>,
        progress: ProgressSnapshot,
        operation_timeout_ms: u64,
    ) -> Result<Arc<UpdaterOperation>, CoreError> {
        let sequence = NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed);
        let operation_id = format!("uop_{:x}{:x}", unix_ms(), sequence);
        let operation = Arc::new(UpdaterOperation::new(
            operation_id,
            tool,
            trace_id.to_string(),
            artifact,
            progress,
            operation_timeout_ms,
        ));
        operation.mark_started()?;
        self.registry.insert(operation.clone())?;
        Ok(operation)
    }

    fn read_install_journal_snapshot(&self, operation_id: &str) -> Result<Value, CoreError> {
        if !operation_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(updater_error(
                "updater_operation_not_found",
                CoreErrorKind::NotFound,
                false,
                "updater operation not found",
            ));
        }
        let journal_path = self
            .config
            .helpers_dir()
            .join(format!("install-{operation_id}.json"));
        let bytes = fs::read(&journal_path).map_err(|_| {
            updater_error(
                "updater_operation_not_found",
                CoreErrorKind::NotFound,
                false,
                format!("updater operation not found: {operation_id}"),
            )
        })?;
        let journal: Value = serde_json::from_slice(&bytes).map_err(|error| {
            updater_error(
                "updater_internal_error",
                CoreErrorKind::Internal,
                false,
                format!("install journal is invalid JSON: {error}"),
            )
        })?;
        let journal_state = journal
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("helper_started");
        let state = match journal_state {
            "launch_succeeded" => "succeeded",
            "failed" | "rollback_succeeded" => "failed",
            "helper_started" | "waiting_for_exit" | "backed_up" | "installing" | "installed"
            | "launching" | "rolling_back" => "handed_off",
            _ => "running",
        };
        let artifact = journal.get("artifact").cloned().unwrap_or(Value::Null);
        let partial = json!({
            "artifact_path": journal.get("artifact_path").cloned().unwrap_or(Value::Null),
            "verified": true,
            "resumed_from_bytes": 0,
            "handed_off": true,
            "helper_pid": journal.get("helper_pid").cloned().unwrap_or(Value::Null),
            "helper_log_path": journal.get("helper_log_path").cloned().unwrap_or(Value::Null),
            "install_journal_path": journal_path.to_string_lossy(),
            "residual_paths": [],
        });
        let error = journal
            .get("error")
            .cloned()
            .filter(|value| !value.is_null());
        Ok(json!({
            "operation": {
                "operation_id": operation_id,
                "tool": "updater_install",
                "state": state,
                "phase": journal.get("phase").cloned().unwrap_or_else(|| json!("waiting_for_exit")),
                "trace_id": journal.get("trace_id").cloned().unwrap_or(Value::Null),
                "created_at_unix_ms": journal.get("started_at_unix_ms").cloned().unwrap_or(Value::Null),
                "started_at_unix_ms": journal.get("started_at_unix_ms").cloned().unwrap_or(Value::Null),
                "updated_at_unix_ms": journal.get("updated_at_unix_ms").cloned().unwrap_or(Value::Null),
                "finished_at_unix_ms": journal.get("finished_at_unix_ms").cloned().unwrap_or(Value::Null),
                "cancel_requested": false,
                "artifact": artifact,
                "progress": {"unit": "steps", "completed": 6, "total": 6, "current_step": "waiting_for_exit", "indeterminate": false},
                "partial": partial,
                "result": journal.get("result").cloned().unwrap_or(Value::Null),
                "error": error,
                "warnings": [],
                "recovery": {
                    "kind": "verify_on_next_launch",
                    "safe_to_retry": false,
                    "resume_supported": false,
                    "resume_offset": null,
                    "artifact_path": journal.get("artifact_path").cloned().unwrap_or(Value::Null),
                    "install_journal_path": journal_path.to_string_lossy(),
                    "guidance": "Journal-only snapshot. The helper owns the installation transaction."
                }
            },
            "events": [],
            "next_event_seq": 1,
            "events_truncated": false,
            "journal_only": true,
        }))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PartialMeta {
    schema_version: u32,
    artifact_id: String,
    release_tag: String,
    target: String,
    asset_name: String,
    expected_size: u64,
    expected_sha256: String,
    etag: Option<String>,
    last_modified: Option<String>,
    downloaded_bytes: u64,
}

struct DownloadRouteContext {
    route: UpdateRoute,
    trace: RouteTrace,
}

fn run_download(
    artifact: ArtifactRef,
    destination: PathBuf,
    partial: PathBuf,
    meta_path: PathBuf,
    auto_resume: bool,
    route: DownloadRouteContext,
    operation: Arc<UpdaterOperation>,
) -> Result<(), CoreError> {
    operation.set_phase(OperationPhase::Preparing)?;
    fs::create_dir_all(destination.parent().unwrap_or_else(|| Path::new("."))).map_err(
        |error| {
            updater_error(
                "updater_local_storage_unavailable",
                CoreErrorKind::External,
                true,
                format!("cannot create Kite update cache: {error}"),
            )
        },
    )?;
    operation.checkpoint()?;

    let mut offset = 0_u64;
    let mut etag = None;
    let mut last_modified = None;
    if auto_resume {
        if let Some(meta) = read_matching_partial_meta(&meta_path, &partial, &artifact)? {
            offset = meta.downloaded_bytes;
            etag = meta.etag;
            last_modified = meta.last_modified;
        }
    } else {
        remove_if_exists(&partial)?;
        remove_if_exists(&meta_path)?;
    }
    let resumed_from_bytes = offset;
    write_partial_meta(
        &meta_path,
        &PartialMeta {
            schema_version: 1,
            artifact_id: artifact.artifact_id.clone(),
            release_tag: artifact.release_tag.clone(),
            target: artifact.target.clone(),
            asset_name: artifact.asset_name.clone(),
            expected_size: artifact.size,
            expected_sha256: artifact.sha256.clone(),
            etag: etag.clone(),
            last_modified: last_modified.clone(),
            downloaded_bytes: offset,
        },
    )?;
    operation.set_partial(
        PartialState {
            artifact_path: Some(partial.to_string_lossy().to_string()),
            verified: false,
            resumed_from_bytes: offset,
            ..PartialState::default()
        },
        RecoveryState::resume(Some(partial.to_string_lossy().to_string()), offset),
    )?;
    operation.update_progress(ProgressSnapshot::bytes(offset, artifact.size), true)?;

    let mut force_direct = false;
    loop {
        let mut last_error = None;
        for attempt in 0..=DOWNLOAD_RETRY_DELAYS.len() {
            if attempt > 0 {
                thread::sleep(DOWNLOAD_RETRY_DELAYS[attempt - 1]);
            }
            operation.checkpoint()?;
            operation.set_phase(OperationPhase::Connecting)?;
            let route_for_attempt = (!force_direct).then_some(&route.route);
            match download_attempt(
                &artifact,
                &partial,
                &meta_path,
                offset,
                &operation,
                route_for_attempt,
                &route.trace,
            ) {
                Ok((resumed, response_etag, response_last_modified)) => {
                    offset = fs::metadata(&partial)
                        .map(|meta| meta.len())
                        .unwrap_or(offset);
                    etag = response_etag.or(etag);
                    last_modified = response_last_modified.or(last_modified);
                    write_partial_meta(
                        &meta_path,
                        &PartialMeta {
                            schema_version: 1,
                            artifact_id: artifact.artifact_id.clone(),
                            release_tag: artifact.release_tag.clone(),
                            target: artifact.target.clone(),
                            asset_name: artifact.asset_name.clone(),
                            expected_size: artifact.size,
                            expected_sha256: artifact.sha256.clone(),
                            etag: etag.clone(),
                            last_modified: last_modified.clone(),
                            downloaded_bytes: offset,
                        },
                    )?;
                    if resumed > 0 {
                        let _ = operation.set_partial(
                            PartialState {
                                artifact_path: Some(partial.to_string_lossy().to_string()),
                                verified: false,
                                resumed_from_bytes: resumed,
                                ..PartialState::default()
                            },
                            RecoveryState::resume(
                                Some(partial.to_string_lossy().to_string()),
                                offset,
                            ),
                        );
                    }
                    break;
                }
                Err(error)
                    if matches!(error.code.as_str(), "updater_cancelled" | "updater_timeout") =>
                {
                    return Err(error);
                }
                Err(error) => {
                    offset = fs::metadata(&partial).map(|meta| meta.len()).unwrap_or(0);
                    if !error.retryable {
                        return Err(error);
                    }
                    last_error = Some(error);
                }
            }
        }
        if !partial.is_file() {
            return Err(last_error.unwrap_or_else(|| {
                updater_error(
                    "updater_transfer_interrupted",
                    CoreErrorKind::External,
                    true,
                    "updater download did not produce a partial file",
                )
            }));
        }
        operation.checkpoint()?;
        let actual_size = fs::metadata(&partial)
            .map_err(|error| {
                updater_error(
                    "updater_artifact_unreadable",
                    CoreErrorKind::Forbidden,
                    false,
                    format!("cannot inspect downloaded partial: {error}"),
                )
            })?
            .len();
        if artifact.size > 0 && actual_size < artifact.size {
            return Err(last_error.unwrap_or_else(|| {
                updater_error(
                    "updater_transfer_interrupted",
                    CoreErrorKind::External,
                    true,
                    "download ended before the expected artifact size",
                )
            }));
        }
        if artifact.size > 0 && actual_size != artifact.size {
            let route_can_retry = !force_direct
                && !route.route.is_direct()
                && !route.trace.status().is_some_and(|status| status.fell_back);
            if route_can_retry {
                let _ = remove_if_exists(&partial);
                let _ = remove_if_exists(&meta_path);
                route
                    .trace
                    .record_fallback("下载大小校验失败，已回退到 GitHub 直连");
                force_direct = true;
                offset = 0;
                etag = None;
                last_modified = None;
                write_partial_meta(
                    &meta_path,
                    &PartialMeta {
                        schema_version: 1,
                        artifact_id: artifact.artifact_id.clone(),
                        release_tag: artifact.release_tag.clone(),
                        target: artifact.target.clone(),
                        asset_name: artifact.asset_name.clone(),
                        expected_size: artifact.size,
                        expected_sha256: artifact.sha256.clone(),
                        etag: None,
                        last_modified: None,
                        downloaded_bytes: 0,
                    },
                )?;
                operation.set_partial(
                    PartialState {
                        artifact_path: Some(partial.to_string_lossy().to_string()),
                        verified: false,
                        resumed_from_bytes,
                        ..PartialState::default()
                    },
                    RecoveryState::resume(Some(partial.to_string_lossy().to_string()), 0),
                )?;
                operation.update_progress(ProgressSnapshot::bytes(0, artifact.size), true)?;
                continue;
            }
            let _ = remove_if_exists(&partial);
            let _ = remove_if_exists(&meta_path);
            return Err(updater_error(
                "updater_size_mismatch",
                CoreErrorKind::PreconditionFailed,
                true,
                format!(
                    "downloaded size mismatch: expected {}, actual {actual_size}",
                    artifact.size
                ),
            ));
        }

        operation.set_phase(OperationPhase::Verifying)?;
        operation.update_progress(
            ProgressSnapshot {
                unit: "steps",
                completed: 1,
                total: Some(2),
                current_step: "verifying".to_string(),
                indeterminate: false,
            },
            true,
        )?;
        operation.checkpoint()?;
        let actual_sha256 = sha256_file_for_operation(&partial, &operation)?;
        if actual_sha256 != artifact.sha256 {
            let route_can_retry = !force_direct
                && !route.route.is_direct()
                && !route.trace.status().is_some_and(|status| status.fell_back);
            if route_can_retry {
                let _ = remove_if_exists(&partial);
                let _ = remove_if_exists(&meta_path);
                route
                    .trace
                    .record_fallback("下载内容未通过 SHA-256 校验，已回退到 GitHub 直连");
                force_direct = true;
                offset = 0;
                etag = None;
                last_modified = None;
                write_partial_meta(
                    &meta_path,
                    &PartialMeta {
                        schema_version: 1,
                        artifact_id: artifact.artifact_id.clone(),
                        release_tag: artifact.release_tag.clone(),
                        target: artifact.target.clone(),
                        asset_name: artifact.asset_name.clone(),
                        expected_size: artifact.size,
                        expected_sha256: artifact.sha256.clone(),
                        etag: None,
                        last_modified: None,
                        downloaded_bytes: 0,
                    },
                )?;
                operation.set_partial(
                    PartialState {
                        artifact_path: Some(partial.to_string_lossy().to_string()),
                        verified: false,
                        resumed_from_bytes,
                        ..PartialState::default()
                    },
                    RecoveryState::resume(Some(partial.to_string_lossy().to_string()), 0),
                )?;
                operation.update_progress(ProgressSnapshot::bytes(0, artifact.size), true)?;
                continue;
            }
            let _ = remove_if_exists(&partial);
            let _ = remove_if_exists(&meta_path);
            return Err(updater_error(
                "updater_checksum_mismatch",
                CoreErrorKind::PreconditionFailed,
                true,
                "downloaded artifact SHA-256 does not match the Release identity",
            )
            .with_details(json!({
                "expected_sha256": artifact.sha256,
                "actual_sha256": actual_sha256,
            })));
        }

        operation.record_artifact_verified(artifact.clone())?;
        operation.checkpoint()?;
        operation.set_phase(OperationPhase::Staging)?;
        if destination.exists() {
            remove_if_exists(&destination)?;
        }
        fs::rename(&partial, &destination).map_err(|error| {
            updater_error(
                "updater_local_storage_unavailable",
                CoreErrorKind::External,
                true,
                format!("cannot publish downloaded artifact: {error}"),
            )
        })?;
        remove_if_exists(&meta_path)?;
        operation.set_phase(OperationPhase::Cleanup)?;
        let partial_state = PartialState {
            artifact_path: Some(destination.to_string_lossy().to_string()),
            verified: true,
            resumed_from_bytes: offset,
            ..PartialState::default()
        };
        operation.complete_success(
            json!({
                "artifact": artifact.to_value(),
                "artifact_path": destination.to_string_lossy(),
                "verified": true,
                "reused_existing": false,
                "downloaded_bytes": actual_size,
                "resumed_from_bytes": resumed_from_bytes,
                "route_used": route.trace.status(),
            }),
            PartialState {
                resumed_from_bytes,
                ..partial_state
            },
        )?;
        return Ok(());
    }
}

struct DownloadAgent {
    agent: ureq::Agent,
    url: String,
    via_route: bool,
}

fn download_agents(artifact: &ArtifactRef, route: Option<&UpdateRoute>) -> Vec<DownloadAgent> {
    let mut agents = Vec::new();
    if let Some(route) = route.filter(|route| !route.is_direct()) {
        let url = route.requested_url(&artifact.asset_url);
        agents.push(DownloadAgent {
            agent: update_agent_with_https(
                route.proxy_url().as_deref(),
                !url.starts_with("http://"),
            ),
            url,
            via_route: true,
        });
    }
    if artifact.asset_url.starts_with("http://") {
        agents.push(DownloadAgent {
            agent: direct_http_agent(false),
            url: artifact.asset_url.clone(),
            via_route: false,
        });
    } else {
        for agent in request_agents_for(true) {
            agents.push(DownloadAgent {
                agent,
                url: artifact.asset_url.clone(),
                via_route: false,
            });
        }
    }
    agents
}

fn download_attempt(
    artifact: &ArtifactRef,
    partial: &Path,
    meta_path: &Path,
    offset: u64,
    operation: &UpdaterOperation,
    route: Option<&UpdateRoute>,
    route_trace: &RouteTrace,
) -> Result<(u64, Option<String>, Option<String>), CoreError> {
    let mut last_error = None;
    for candidate in download_agents(artifact, route) {
        operation.checkpoint()?;
        let mut request = candidate
            .agent
            .get(&candidate.url)
            .set("Accept", "application/octet-stream")
            .set("User-Agent", USER_AGENT);
        if offset > 0 {
            request = request.set("Range", &format!("bytes={offset}-"));
        }
        let response = match request.call() {
            Ok(response) => {
                if candidate.via_route {
                    route_trace.record_route_success();
                }
                response
            }
            Err(error) => {
                let error = match error {
                    ureq::Error::Status(status, _) if retryable_http_status(status) => {
                        updater_error(
                            "updater_transfer_interrupted",
                            CoreErrorKind::External,
                            true,
                            format!("artifact download returned retryable HTTP {status}"),
                        )
                    }
                    ureq::Error::Status(status, _) => updater_error(
                        "updater_transfer_interrupted",
                        CoreErrorKind::External,
                        status >= 500,
                        format!("artifact download returned HTTP {status}"),
                    ),
                    ureq::Error::Transport(_) => updater_error(
                        "updater_transfer_interrupted",
                        CoreErrorKind::External,
                        true,
                        "artifact download transport was interrupted",
                    ),
                };
                if candidate.via_route {
                    route_trace.record_fallback(error.message.clone());
                    last_error = Some(error);
                    continue;
                }
                if !error.retryable {
                    return Err(error);
                }
                last_error = Some(error);
                continue;
            }
        };
        let status = response.status();
        let content_range_start = response
            .header("Content-Range")
            .and_then(content_range_start);
        let append = status == 206 && offset > 0 && content_range_start == Some(offset);
        let start = if append { offset } else { 0 };
        if status != 200 && status != 206 {
            let error = updater_error(
                "updater_transfer_interrupted",
                CoreErrorKind::External,
                retryable_http_status(status),
                format!("artifact download returned HTTP {status}"),
            );
            if candidate.via_route {
                route_trace.record_fallback(error.message.clone());
                last_error = Some(error);
                continue;
            }
            return Err(error);
        }
        let etag = response.header("ETag").map(str::to_string);
        let last_modified = response.header("Last-Modified").map(str::to_string);
        let content_length = response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok());
        let expected_total = if artifact.size > 0 {
            artifact.size
        } else {
            content_length
                .map(|length| start.saturating_add(length))
                .unwrap_or(0)
        };
        let mut file = if append {
            OpenOptions::new()
                .append(true)
                .open(partial)
                .map_err(|error| {
                    updater_error(
                        "updater_local_storage_unavailable",
                        CoreErrorKind::External,
                        true,
                        format!("cannot append Kite-owned partial: {error}"),
                    )
                })?
        } else {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(partial)
                .map_err(|error| {
                    updater_error(
                        "updater_local_storage_unavailable",
                        CoreErrorKind::External,
                        true,
                        format!("cannot write Kite-owned partial: {error}"),
                    )
                })?
        };
        operation.set_phase(OperationPhase::Downloading)?;
        let mut reader = response.into_reader().take(MAX_ARTIFACT_BYTES + 1);
        let mut downloaded = start;
        let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
        loop {
            operation.checkpoint()?;
            let count = reader.read(&mut buffer).map_err(|_| {
                updater_error(
                    "updater_transfer_interrupted",
                    CoreErrorKind::External,
                    true,
                    "artifact download was interrupted while reading",
                )
            })?;
            if count == 0 {
                break;
            }
            operation.checkpoint()?;
            downloaded = downloaded.saturating_add(count as u64);
            if downloaded > MAX_ARTIFACT_BYTES {
                return Err(updater_error(
                    "updater_artifact_too_large",
                    CoreErrorKind::InvalidInput,
                    false,
                    "artifact exceeds the 256 MiB limit",
                ));
            }
            file.write_all(&buffer[..count]).map_err(|error| {
                updater_error(
                    "updater_local_storage_unavailable",
                    CoreErrorKind::External,
                    true,
                    format!("cannot write Kite-owned partial: {error}"),
                )
            })?;
            write_partial_meta(
                meta_path,
                &PartialMeta {
                    schema_version: 1,
                    artifact_id: artifact.artifact_id.clone(),
                    release_tag: artifact.release_tag.clone(),
                    target: artifact.target.clone(),
                    asset_name: artifact.asset_name.clone(),
                    expected_size: artifact.size,
                    expected_sha256: artifact.sha256.clone(),
                    etag: etag.clone(),
                    last_modified: last_modified.clone(),
                    downloaded_bytes: downloaded,
                },
            )?;
            let completed = if expected_total > 0 {
                downloaded.min(expected_total)
            } else {
                downloaded
            };
            operation.update_progress(ProgressSnapshot::bytes(completed, expected_total), false)?;
        }
        file.flush().map_err(|error| {
            updater_error(
                "updater_local_storage_unavailable",
                CoreErrorKind::External,
                true,
                format!("cannot flush Kite-owned partial: {error}"),
            )
        })?;
        file.sync_all().map_err(|error| {
            updater_error(
                "updater_local_storage_unavailable",
                CoreErrorKind::External,
                true,
                format!("cannot sync Kite-owned partial: {error}"),
            )
        })?;
        let completed = if expected_total > 0 {
            downloaded.min(expected_total)
        } else {
            downloaded
        };
        operation.update_progress(ProgressSnapshot::bytes(completed, expected_total), true)?;
        if expected_total > 0 && downloaded < expected_total {
            return Err(updater_error(
                "updater_transfer_interrupted",
                CoreErrorKind::External,
                true,
                "artifact response ended before the expected size",
            ));
        }
        return Ok((start, etag, last_modified));
    }
    Err(last_error.unwrap_or_else(|| {
        updater_error(
            "updater_transfer_interrupted",
            CoreErrorKind::External,
            true,
            "artifact download exhausted all transports",
        )
    }))
}

fn run_verify(
    expected_asset_name: String,
    expected_size: u64,
    expected_sha256: String,
    artifact_path: PathBuf,
    release_bound: bool,
    operation: Arc<UpdaterOperation>,
) -> Result<(), CoreError> {
    operation.set_phase(OperationPhase::Verifying)?;
    let started = Instant::now();
    let actual_size = fs::metadata(&artifact_path)
        .map_err(|error| {
            updater_error(
                "updater_artifact_unreadable",
                CoreErrorKind::Forbidden,
                false,
                format!("cannot inspect artifact: {error}"),
            )
        })?
        .len();
    if expected_size > 0 && actual_size != expected_size {
        return Err(updater_error(
            "updater_size_mismatch",
            CoreErrorKind::PreconditionFailed,
            true,
            format!("artifact size mismatch: expected {expected_size}, actual {actual_size}"),
        )
        .with_details(json!({ "expected_size": expected_size, "actual_size": actual_size })));
    }
    let actual_sha256 = sha256_file_for_operation(&artifact_path, &operation)?;
    if actual_sha256 != expected_sha256 {
        return Err(updater_error(
            "updater_checksum_mismatch",
            CoreErrorKind::PreconditionFailed,
            true,
            "artifact SHA-256 does not match the expected identity",
        )
        .with_details(json!({
            "expected_sha256": expected_sha256,
            "actual_sha256": actual_sha256,
        })));
    }
    if let Some(artifact) = operation.artifact.clone() {
        operation.record_artifact_verified(artifact)?;
    }
    let identity_scope = if release_bound { "release" } else { "local" };
    let result = json!({
        "artifact_path": artifact_path.to_string_lossy(),
        "identity_scope": identity_scope,
        "artifact_id": if release_bound { operation.artifact.as_ref().map(|artifact| artifact.artifact_id.clone()) } else { None },
        "asset_name": expected_asset_name,
        "size": actual_size,
        "sha256": actual_sha256,
        "expected_size": expected_size,
        "expected_sha256": expected_sha256,
        "size_matches": expected_size == 0 || actual_size == expected_size,
        "sha256_matches": true,
        "verified": true,
        "duration_ms": started.elapsed().as_millis() as u64,
    });
    operation.set_phase(OperationPhase::Cleanup)?;
    operation.complete_success(
        result,
        PartialState {
            artifact_path: Some(artifact_path.to_string_lossy().to_string()),
            verified: true,
            ..PartialState::default()
        },
    )
}

fn run_install(
    config: Arc<UpdaterConfig>,
    artifact: ArtifactRef,
    artifact_path: PathBuf,
    target_path: PathBuf,
    operation: Arc<UpdaterOperation>,
) -> Result<(), CoreError> {
    operation.set_phase(OperationPhase::Verifying)?;
    let actual_size = fs::metadata(&artifact_path)
        .map_err(|error| {
            updater_error(
                "updater_artifact_unreadable",
                CoreErrorKind::Forbidden,
                false,
                format!("cannot inspect artifact: {error}"),
            )
        })?
        .len();
    if artifact.size > 0 && actual_size != artifact.size {
        return Err(updater_error(
            "updater_artifact_changed",
            CoreErrorKind::Conflict,
            true,
            "artifact changed after confirmation: size no longer matches",
        ));
    }
    let actual_sha256 = sha256_file_for_operation(&artifact_path, &operation)?;
    if actual_sha256 != artifact.sha256 {
        return Err(updater_error(
            "updater_artifact_changed",
            CoreErrorKind::Conflict,
            true,
            "artifact changed after confirmation: SHA-256 no longer matches",
        ));
    }
    operation.record_artifact_verified(artifact.clone())?;
    operation.checkpoint()?;
    operation.set_phase(OperationPhase::Staging)?;
    validate_update_package(&artifact_path, &artifact)?;
    operation.checkpoint()?;
    // Reuse the receipt only while the file identity is unchanged. This closes
    // the gap between package validation and handing the artifact to a helper.
    let staged_sha256 = sha256_file_for_operation(&artifact_path, &operation)?;
    if staged_sha256 != artifact.sha256 {
        return Err(updater_error(
            "updater_artifact_changed",
            CoreErrorKind::Conflict,
            true,
            "artifact changed after validation: SHA-256 no longer matches",
        ));
    }
    operation.update_progress(
        ProgressSnapshot {
            unit: "steps",
            completed: 4,
            total: Some(6),
            current_step: "staging".to_string(),
            indeterminate: false,
        },
        true,
    )?;
    operation.checkpoint()?;

    fs::create_dir_all(config.helpers_dir()).map_err(|error| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot create updater helper directory: {error}"),
        )
    })?;
    let journal_path = config
        .helpers_dir()
        .join(format!("install-{}.json", operation.operation_id));
    let platform_handoff = if config.fixture_mode {
        None
    } else {
        Some(start_platform_helper(
            &artifact_path,
            &artifact.sha256,
            &artifact.version,
            &target_path,
            &journal_path,
        )?)
    };
    let helper_pid = platform_handoff
        .as_ref()
        .map(|handoff| handoff.pid)
        .or(config.fixture_helper_pid)
        .unwrap_or(std::process::id());
    let helper_log_path = platform_handoff
        .as_ref()
        .map(|handoff| handoff.log_path.clone())
        .unwrap_or_else(|| config.helpers_dir().join("update.log"));
    let backup_path = config
        .helpers_dir()
        .join(format!("backup-{}", operation.operation_id));
    let staging_path = config
        .helpers_dir()
        .join(format!("staging-{}", operation.operation_id));
    let journal = json!({
        "schema_version": 1,
        "operation_id": operation.operation_id,
        "trace_id": operation.trace_id,
        "artifact_id": artifact.artifact_id,
        "artifact_sha256": artifact.sha256,
        "artifact_path": artifact_path.to_string_lossy(),
        "version": artifact.version,
        "target": artifact.target,
        "target_path": target_path.to_string_lossy(),
        "helper_pid": helper_pid,
        "helper_log_path": helper_log_path.to_string_lossy(),
        "state": "helper_started",
        "phase": "waiting_for_exit",
        "backup_path": backup_path.to_string_lossy(),
        "staging_path": staging_path.to_string_lossy(),
        "rollback_attempted": false,
        "rollback_succeeded": null,
        "started_at_unix_ms": unix_ms(),
        "updated_at_unix_ms": unix_ms(),
        "finished_at_unix_ms": null,
        "launch_succeeded": false,
        "error": null,
        "artifact": artifact.to_value(),
        "result": {
            "artifact_id": artifact.artifact_id,
            "from_version": config.current_version,
            "to_version": artifact.version,
            "target_path": target_path.to_string_lossy(),
            "helper_started": true,
            "restart_expected": true,
            "install_verified": false
        }
    });
    write_json_atomic(&journal_path, &journal)?;
    if config.fixture_mode {
        let invocation_path = config
            .helpers_dir()
            .join(format!("helper-{}.json", operation.operation_id));
        write_json_atomic(
            &invocation_path,
            &json!({
                "schema_version": 1,
                "operation_id": operation.operation_id,
                "parent_pid": std::process::id(),
                "artifact": artifact_path.to_string_lossy(),
                "expected_sha256": artifact.sha256,
                "expected_version": artifact.version,
                "target": target_path.to_string_lossy(),
                "journal": journal_path.to_string_lossy(),
                "log": helper_log_path.to_string_lossy(),
                "restart": true,
                "fixture_helper_pid": helper_pid,
            }),
        )?;
    }
    let result = journal
        .get("result")
        .cloned()
        .unwrap_or_else(|| json!({ "helper_started": true, "install_verified": false }));
    operation.set_partial(
        PartialState {
            artifact_path: Some(artifact_path.to_string_lossy().to_string()),
            verified: true,
            resumed_from_bytes: 0,
            handed_off: true,
            helper_pid: Some(helper_pid),
            helper_log_path: Some(helper_log_path.to_string_lossy().to_string()),
            install_journal_path: Some(journal_path.to_string_lossy().to_string()),
            residual_paths: Vec::new(),
        },
        RecoveryState::verify_on_next_launch(
            Some(artifact_path.to_string_lossy().to_string()),
            Some(journal_path.to_string_lossy().to_string()),
        ),
    )?;
    operation.complete_handoff(
        result,
        PartialState {
            artifact_path: Some(artifact_path.to_string_lossy().to_string()),
            verified: true,
            resumed_from_bytes: 0,
            handed_off: true,
            helper_pid: Some(helper_pid),
            helper_log_path: Some(helper_log_path.to_string_lossy().to_string()),
            install_journal_path: Some(journal_path.to_string_lossy().to_string()),
            residual_paths: Vec::new(),
        },
    )
}

#[allow(dead_code)]
struct PlatformHelperHandoff {
    pid: u32,
    log_path: PathBuf,
    helper_path: PathBuf,
    target_path: PathBuf,
}

#[cfg(target_os = "windows")]
fn start_platform_helper(
    artifact_path: &Path,
    expected_sha256: &str,
    version: &str,
    expected_target: &Path,
    _journal_path: &Path,
) -> Result<PlatformHelperHandoff, CoreError> {
    let handoff =
        crate::updater::start_windows_update_helper(artifact_path, expected_sha256, version)
            .map_err(|error| {
                updater_error(
                    "updater_helper_start_failed",
                    CoreErrorKind::External,
                    true,
                    error,
                )
            })?;
    if handoff.target_path != expected_target {
        return Err(updater_error(
            "updater_target_changed",
            CoreErrorKind::Conflict,
            true,
            "platform helper resolved a different install target",
        ));
    }
    Ok(PlatformHelperHandoff {
        pid: handoff.pid,
        log_path: handoff.log_path,
        helper_path: handoff.helper_path,
        target_path: handoff.target_path,
    })
}

#[cfg(target_os = "macos")]
fn start_platform_helper(
    artifact_path: &Path,
    expected_sha256: &str,
    version: &str,
    expected_target: &Path,
    journal_path: &Path,
) -> Result<PlatformHelperHandoff, CoreError> {
    use std::os::unix::fs::PermissionsExt;

    if expected_target.extension().and_then(|value| value.to_str()) != Some("app") {
        return Err(updater_error(
            "updater_install_unsupported",
            CoreErrorKind::InvalidInput,
            false,
            "macOS updater target is not a Kite.app bundle",
        ));
    }
    let support = journal_path.parent().ok_or_else(|| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            "updater journal has no parent directory",
        )
    })?;
    fs::create_dir_all(support).map_err(|error| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot create updater helper directory: {error}"),
        )
    })?;
    let log_path = support.join("update.log");
    let script_path = support.join(format!("apply-{}-{}.sh", version, std::process::id()));
    let script = r#"#!/bin/bash
set -u

PID="$1"
ARCHIVE="$2"
APP="$3"
LOG="$4"
SCRIPT="$5"
JOURNAL="$6"
EXPECTED_SHA256="$7"

exec >>"$LOG" 2>&1
echo "[$(date -u +%Y-%m-%dT%H:%M:%SZ)] Installing Kite update"

WORK="${APP}.update-${PID}"
BACKUP="${APP}.old-${PID}"
NEW_APP="$WORK/Kite.app"

update_journal() {
    [ -f "$JOURNAL" ] || return 0
    /usr/bin/plutil -replace state -string "$1" "$JOURNAL" >/dev/null 2>&1 || true
    /usr/bin/plutil -replace launch_succeeded -bool "$2" "$JOURNAL" >/dev/null 2>&1 || true
}

restore_and_open() {
    if [ -d "$BACKUP" ]; then
        rm -rf "$APP"
        mv "$BACKUP" "$APP"
        open "$APP"
    fi
}

while kill -0 "$PID" 2>/dev/null; do
    sleep 0.2
done

rm -rf "$WORK" "$BACKUP"
mkdir -p "$WORK" || exit 1
if ! /usr/bin/ditto -x -k "$ARCHIVE" "$WORK"; then
    echo "Cannot extract update archive"
    rm -rf "$WORK"
    update_journal failed NO
    open "$APP"
    exit 1
fi
if [ ! -d "$NEW_APP" ]; then
    echo "Updated Kite.app is missing"
    rm -rf "$WORK"
    update_journal failed NO
    open "$APP"
    exit 1
fi
if [ -n "$EXPECTED_SHA256" ]; then
    ACTUAL_SHA256="$(/usr/bin/shasum -a 256 "$ARCHIVE" | /usr/bin/awk '{print $1}')"
    if [ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]; then
        echo "Update archive checksum changed before install"
        rm -rf "$WORK"
        update_journal failed NO
        open "$APP"
        exit 1
    fi
fi
if ! mv "$APP" "$BACKUP"; then
    echo "Cannot move current Kite.app"
    rm -rf "$WORK"
    update_journal failed NO
    open "$APP"
    exit 1
fi
if ! mv "$NEW_APP" "$APP"; then
    echo "Cannot install updated Kite.app"
    restore_and_open
    rm -rf "$WORK"
    update_journal failed NO
    exit 1
fi
if ! open "$APP"; then
    echo "Updated Kite.app cannot start"
    restore_and_open
    rm -rf "$WORK"
    update_journal failed NO
    exit 1
fi

update_journal launch_succeeded YES
sleep 2
rm -rf "$WORK" "$BACKUP" "$ARCHIVE"
rm -f "$SCRIPT"
"#;
    fs::write(&script_path, script).map_err(|error| {
        updater_error(
            "updater_helper_start_failed",
            CoreErrorKind::External,
            true,
            format!("cannot write macOS updater helper: {error}"),
        )
    })?;
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700)).map_err(|error| {
        updater_error(
            "updater_helper_start_failed",
            CoreErrorKind::External,
            true,
            format!("cannot make macOS updater helper executable: {error}"),
        )
    })?;
    let child = std::process::Command::new("/bin/bash")
        .arg(&script_path)
        .arg(std::process::id().to_string())
        .arg(artifact_path)
        .arg(expected_target)
        .arg(&log_path)
        .arg(&script_path)
        .arg(journal_path)
        .arg(expected_sha256)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| {
            updater_error(
                "updater_helper_start_failed",
                CoreErrorKind::External,
                true,
                format!("cannot start macOS updater helper: {error}"),
            )
        })?;
    Ok(PlatformHelperHandoff {
        pid: child.id(),
        log_path,
        helper_path: script_path,
        target_path: expected_target.to_path_buf(),
    })
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn start_platform_helper(
    _artifact_path: &Path,
    _expected_sha256: &str,
    _version: &str,
    _expected_target: &Path,
    _journal_path: &Path,
) -> Result<PlatformHelperHandoff, CoreError> {
    Err(updater_error(
        "updater_install_unsupported",
        CoreErrorKind::InvalidInput,
        false,
        "Core install helper handoff is not enabled on this platform",
    ))
}

fn validate_update_package(path: &Path, artifact: &ArtifactRef) -> Result<(), CoreError> {
    let file = File::open(path).map_err(|error| {
        updater_error(
            "updater_artifact_unreadable",
            CoreErrorKind::Forbidden,
            false,
            format!("cannot open artifact ZIP: {error}"),
        )
    })?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        updater_error(
            "updater_install_verification_failed",
            CoreErrorKind::External,
            false,
            format!("artifact is not a valid ZIP: {error}"),
        )
    })?;
    let mut names = HashSet::new();
    let mut macos_info = None;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            updater_error(
                "updater_install_verification_failed",
                CoreErrorKind::External,
                false,
                format!("cannot inspect ZIP entry: {error}"),
            )
        })?;
        let enclosed = entry.enclosed_name().ok_or_else(|| {
            updater_error(
                "updater_install_verification_failed",
                CoreErrorKind::External,
                false,
                "artifact ZIP contains an unsafe path",
            )
        })?;
        let name = enclosed.to_string_lossy().replace('\\', "/");
        if name.is_empty() || name.contains('\0') {
            return Err(updater_error(
                "updater_install_verification_failed",
                CoreErrorKind::External,
                false,
                "artifact ZIP contains an invalid path",
            ));
        }
        let folded = name.to_lowercase();
        if !names.insert(folded) {
            return Err(updater_error(
                "updater_install_verification_failed",
                CoreErrorKind::External,
                false,
                "artifact ZIP contains duplicate or case-colliding paths",
            ));
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(updater_error(
                "updater_install_verification_failed",
                CoreErrorKind::External,
                false,
                "artifact ZIP contains a symbolic link",
            ));
        }
        if entry.name() == "Kite.app/Contents/Info.plist" {
            let mut contents = String::new();
            entry.read_to_string(&mut contents).map_err(|error| {
                updater_error(
                    "updater_install_verification_failed",
                    CoreErrorKind::External,
                    false,
                    format!("cannot decode macOS Info.plist: {error}"),
                )
            })?;
            macos_info = Some(contents);
        }
    }
    match artifact.target.as_str() {
        "windows-x86_64" => {
            for required in ["Kite.exe", "kensaku-cli.exe", "kensaku-daemon.exe"] {
                if !names.contains(&required.to_lowercase()) {
                    return Err(updater_error(
                        "updater_install_verification_failed",
                        CoreErrorKind::External,
                        false,
                        format!("artifact ZIP is missing required file {required}"),
                    ));
                }
            }
        }
        "macos-aarch64" => {
            if !names.contains("kite.app/contents/info.plist")
                || !names.contains("kite.app/contents/macos/kite")
            {
                return Err(updater_error(
                    "updater_target_not_app_bundle",
                    CoreErrorKind::InvalidInput,
                    false,
                    "macOS artifact is missing the expected Kite.app structure",
                ));
            }
            let info = macos_info.ok_or_else(|| {
                updater_error(
                    "updater_target_not_app_bundle",
                    CoreErrorKind::InvalidInput,
                    false,
                    "macOS artifact is missing Info.plist",
                )
            })?;
            if !info.contains("<key>CFBundleIdentifier</key>")
                || !info.contains("<string>com.wyz541.kite</string>")
                || !info.contains(&format!("<string>{}</string>", artifact.version))
            {
                return Err(updater_error(
                    "updater_target_not_app_bundle",
                    CoreErrorKind::InvalidInput,
                    false,
                    "macOS artifact bundle identity or version does not match",
                ));
            }
        }
        _ => {
            return Err(CoreError::invalid_args("unsupported artifact target"));
        }
    }
    Ok(())
}

fn sha256_file_for_operation(
    path: &Path,
    operation: &UpdaterOperation,
) -> Result<String, CoreError> {
    sha256_file_with_checkpoint(path, || operation.checkpoint()).map_err(|error| match error {
        Sha256FileError::Io(message) => updater_error(
            "updater_artifact_unreadable",
            CoreErrorKind::Forbidden,
            false,
            message,
        ),
        Sha256FileError::Changed => updater_error(
            "updater_artifact_changed",
            CoreErrorKind::Conflict,
            true,
            "artifact content or identity changed during SHA-256 verification",
        ),
        Sha256FileError::Checkpoint(error) => error,
    })
}

fn existing_artifact_matches(path: &Path, artifact: &ArtifactRef) -> Result<bool, CoreError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(updater_error(
                "updater_artifact_unreadable",
                CoreErrorKind::Forbidden,
                false,
                format!("cannot inspect existing update artifact: {error}"),
            ));
        }
    };
    if !metadata.is_file() || (artifact.size > 0 && metadata.len() != artifact.size) {
        return Ok(false);
    }
    let actual = sha256_file(path).map_err(|error| {
        updater_error(
            "updater_artifact_unreadable",
            CoreErrorKind::Forbidden,
            false,
            error,
        )
    })?;
    Ok(actual == artifact.sha256)
}

fn read_matching_partial_meta(
    meta_path: &Path,
    partial_path: &Path,
    artifact: &ArtifactRef,
) -> Result<Option<PartialMeta>, CoreError> {
    let bytes = match fs::read(meta_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            let _ = remove_if_exists(meta_path);
            return Ok(None);
        }
    };
    let Ok(meta) = serde_json::from_slice::<PartialMeta>(&bytes) else {
        let _ = remove_if_exists(meta_path);
        let _ = remove_if_exists(partial_path);
        return Ok(None);
    };
    let partial_size = match fs::metadata(partial_path) {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        _ => 0,
    };
    let matches = meta.schema_version == 1
        && meta.artifact_id == artifact.artifact_id
        && meta.release_tag == artifact.release_tag
        && meta.target == artifact.target
        && meta.asset_name == artifact.asset_name
        && meta.expected_size == artifact.size
        && meta.expected_sha256 == artifact.sha256
        && meta.downloaded_bytes == partial_size
        && partial_size > 0
        && (artifact.size == 0 || partial_size < artifact.size);
    if !matches {
        let _ = remove_if_exists(meta_path);
        let _ = remove_if_exists(partial_path);
        return Ok(None);
    }
    Ok(Some(meta))
}

fn write_partial_meta(path: &Path, meta: &PartialMeta) -> Result<(), CoreError> {
    let value = serde_json::to_value(meta).map_err(|error| {
        updater_error(
            "updater_internal_error",
            CoreErrorKind::Internal,
            false,
            format!("cannot serialize partial metadata: {error}"),
        )
    })?;
    write_json_atomic(path, &value)
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), CoreError> {
    let parent = path.parent().ok_or_else(|| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            "updater state path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent).map_err(|error| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot create updater state directory: {error}"),
        )
    })?;
    let temporary = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        updater_error(
            "updater_internal_error",
            CoreErrorKind::Internal,
            false,
            format!("cannot serialize updater state: {error}"),
        )
    })?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| {
            updater_error(
                "updater_local_storage_unavailable",
                CoreErrorKind::External,
                true,
                format!("cannot create updater state file: {error}"),
            )
        })?;
    file.write_all(&bytes).map_err(|error| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot write updater state file: {error}"),
        )
    })?;
    file.sync_all().map_err(|error| {
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot sync updater state file: {error}"),
        )
    })?;
    drop(file);
    if path.exists() {
        remove_if_exists(path)?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot publish updater state file: {error}"),
        )
    })
}

fn canonical_regular_file(path: &Path) -> Result<PathBuf, CoreError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| {
                updater_error(
                    "updater_artifact_not_found",
                    CoreErrorKind::NotFound,
                    false,
                    format!("cannot resolve current directory: {error}"),
                )
            })?
            .join(path)
    };
    let metadata = fs::symlink_metadata(&absolute).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            updater_error(
                "updater_artifact_not_found",
                CoreErrorKind::NotFound,
                false,
                "artifact_path does not exist",
            )
        } else {
            updater_error(
                "updater_artifact_unreadable",
                CoreErrorKind::Forbidden,
                false,
                format!("cannot inspect artifact_path: {error}"),
            )
        }
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(updater_error(
            "updater_artifact_not_file",
            CoreErrorKind::InvalidInput,
            false,
            "artifact_path must be a regular file and may not be a symbolic link",
        ));
    }
    dunce::canonicalize(&absolute).map_err(|error| {
        updater_error(
            "updater_artifact_unreadable",
            CoreErrorKind::Forbidden,
            false,
            format!("cannot resolve artifact_path: {error}"),
        )
    })
}

fn checksum_for_asset(checksums: &str, asset_name: &str) -> Result<String, CoreError> {
    let mut found: Option<String> = None;
    for line in checksums.lines().filter(|line| !line.trim().is_empty()) {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            return Err(updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                "SHA256SUMS.txt contains a malformed line",
            ));
        };
        let Some(name) = parts.next().map(|name| name.trim_start_matches('*')) else {
            return Err(updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                "SHA256SUMS.txt contains a checksum without a file name",
            ));
        };
        if parts.next().is_some() {
            return Err(updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                "SHA256SUMS.txt contains extra columns",
            ));
        }
        let parsed = parse_sha256(hash).map_err(|error| {
            updater_error(
                "updater_checksum_invalid",
                CoreErrorKind::External,
                true,
                error,
            )
        })?;
        if name.eq_ignore_ascii_case(asset_name) {
            if let Some(previous) = &found
                && previous != &parsed
            {
                return Err(updater_error(
                    "updater_checksum_ambiguous",
                    CoreErrorKind::Conflict,
                    false,
                    "SHA256SUMS.txt declares conflicting hashes for the selected asset",
                ));
            }
            found = Some(parsed);
        }
    }
    found.ok_or_else(|| {
        updater_error(
            "updater_checksum_missing",
            CoreErrorKind::External,
            true,
            "SHA256SUMS.txt does not contain the selected asset",
        )
    })
}

fn required_string<'a>(arguments: &'a Map<String, Value>, key: &str) -> Result<&'a str, CoreError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| CoreError::invalid_args(format!("{key} must be a non-empty string")))
}

fn content_range_start(value: &str) -> Option<u64> {
    value
        .strip_prefix("bytes ")?
        .split_once('-')?
        .0
        .parse()
        .ok()
}

fn retryable_http_status(status: u16) -> bool {
    matches!(status, 403 | 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

fn update_get_response(
    agent: &ureq::Agent,
    url: &str,
    accept: &str,
) -> Result<ureq::Response, CoreError> {
    agent
        .get(url)
        .set("Accept", accept)
        .set("X-GitHub-Api-Version", "2022-11-28")
        .set("User-Agent", USER_AGENT)
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(status, _) if status == 429 || status == 403 => updater_error(
                "updater_rate_limited",
                CoreErrorKind::External,
                true,
                "GitHub Release request was rate limited",
            ),
            ureq::Error::Status(status, _) => updater_error(
                "updater_release_api_unavailable",
                CoreErrorKind::External,
                true,
                format!("fixed Release source returned HTTP {status}"),
            ),
            ureq::Error::Transport(_) => updater_error(
                "updater_network_unavailable",
                CoreErrorKind::External,
                true,
                "cannot reach the fixed Kite Release source",
            ),
        })
}

fn direct_http_agent(https_only: bool) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(https_only)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .timeout_write(Duration::from_secs(60))
        .build()
}

fn remove_if_exists(path: &Path) -> Result<(), CoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(updater_error(
            "updater_local_storage_unavailable",
            CoreErrorKind::External,
            true,
            format!("cannot remove Kite-owned updater file: {error}"),
        )),
    }
}

fn updater_error(
    code: &str,
    kind: CoreErrorKind,
    retryable: bool,
    message: impl Into<String>,
) -> CoreError {
    CoreError::new(code, message)
        .with_kind(kind)
        .retryable(retryable)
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
    fn release_asset_urls_accept_the_canonical_and_legacy_repository_paths() {
        let config = UpdaterConfig::production();
        let tag = "v0.6.99";
        let asset = "Kite-v0.6.99-windows-x64.zip";
        for url in [
            format!("https://github.com/Nea541/Kite/releases/download/{tag}/{asset}"),
            format!("https://github.com/wyz541/kite/releases/download/{tag}/{asset}"),
        ] {
            let url = Url::parse(&url).expect("parse asset URL");
            assert!(config.accepts_url(&url, tag, asset), "{url}");
        }
        for url in [
            format!("https://github.com/other/Kite/releases/download/{tag}/{asset}"),
            format!("https://github.com/Nea541/Kite/releases/download/{tag}/{asset}?download=1"),
            format!("http://github.com/Nea541/Kite/releases/download/{tag}/{asset}"),
        ] {
            let url = Url::parse(&url).expect("parse rejected asset URL");
            assert!(!config.accepts_url(&url, tag, asset), "{url}");
        }
    }
}
