//! Client update orchestration for the GPUI shell.
//!
//! This follows the useful behavior of Arke's updater model while delegating
//! all update decisions to Kite's shared Core updater capability:
//! - check shortly after startup and then hourly while the app stays open;
//! - follow the compiled build's channel (stable for releases, preview for
//!   prerelease builds) and compare the full baked build version;
//! - download and SHA-256 verify a newer release in the background whenever
//!   automatic updates are enabled, including checks started from the menu;
//! - hand a verified update to the platform helper automatically on quit, or
//!   after an idle period with no window open, while keeping an explicit
//!   "Install and restart" action available.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use serde_json::Value;

use crate::update_route::validate_update_route;
use crate::windows_capability_ui::{
    self, UiCapabilityError, UpdaterCheckUi, UpdaterOperationUi, UpdaterRouteUi, update_notes,
};

const AUTO_CHECK_STARTUP_DELAY: Duration = Duration::from_secs(15);
const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const AUTO_CHECK_MIN_INTERVAL_MS: u64 = 50 * 60 * 1000;
const AUTO_DOWNLOAD_MAX_TRIES: u32 = 4;
const AUTO_DOWNLOAD_RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(60 * 60),
];
const AUTO_INSTALL_IDLE_DELAY: Duration = Duration::from_secs(60);
const PROGRESS_POLL_INTERVAL: Duration = Duration::from_millis(150);
const OPERATION_STATUS_WAIT_MS: u64 = 1_000;
const PRIMARY_RELEASE_PREFIX: &str = "https://github.com/Nea541/Kite/releases/";
const LEGACY_RELEASE_PREFIX: &str = "https://github.com/wyz541/kite/releases/";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct UpdateDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub active: bool,
}

impl UpdateDownloadProgress {
    pub(crate) fn fraction(self) -> Option<f64> {
        (self.total_bytes > 0).then(|| {
            (self.downloaded_bytes.min(self.total_bytes) as f64 / self.total_bytes as f64)
                .clamp(0.0, 1.0)
        })
    }
}

#[derive(Clone)]
struct UpdateDetails {
    info: UpdaterCheckUi,
    notes: update_notes::UpdateNotesContent,
    artifact_path: Option<PathBuf>,
    verified: bool,
}

#[derive(Clone, Default)]
enum UpdatePhase {
    #[default]
    Idle,
    Checking {
        manual: bool,
    },
    UpToDate {
        current_version: String,
        manual: bool,
    },
    Available(UpdateDetails),
    Downloading {
        update: UpdateDetails,
        progress: UpdateDownloadProgress,
        operation_id: Option<String>,
        attempt: u64,
        manual: bool,
    },
    Ready(UpdateDetails),
    Installing {
        update: UpdateDetails,
        progress: UpdateDownloadProgress,
        operation_id: Option<String>,
        attempt: u64,
    },
    Failed {
        message: String,
        details: Option<UpdateDetails>,
        manual: bool,
    },
}

#[derive(Clone)]
pub(crate) struct UpdateCenterState {
    phase: UpdatePhase,
    auto_update: bool,
    channel: String,
    download_route: String,
    last_checked_at_unix_ms: u64,
    last_route_used: Option<UpdaterRouteUi>,
    check_generation: u64,
    metered: bool,
    background_download_failures: u32,
    background_download_generation: u64,
    scheduled: bool,
    attempt: u64,
}

impl Default for UpdateCenterState {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            auto_update: true,
            channel: "auto".to_string(),
            download_route: String::new(),
            last_checked_at_unix_ms: 0,
            last_route_used: None,
            check_generation: 0,
            metered: false,
            background_download_failures: 0,
            background_download_generation: 0,
            scheduled: false,
            attempt: 0,
        }
    }
}

impl Global for UpdateCenterState {}

struct UpdateLifecycleHooks {
    _quit: Subscription,
    _window_closed: Subscription,
}

impl Global for UpdateLifecycleHooks {}

#[derive(Clone, Default)]
pub(crate) struct SettingsUpdateState {
    pub in_progress: bool,
    pub status: Option<SharedString>,
    pub status_is_error: bool,
    pub available_version: Option<SharedString>,
    pub current_version: Option<SharedString>,
    pub notes: Option<SharedString>,
    pub download_progress: Option<UpdateDownloadProgress>,
    pub operation_id: Option<SharedString>,
    pub update_ready: bool,
    pub route_message: Option<SharedString>,
    pub route_is_warning: bool,
}

fn state(cx: &App) -> UpdateCenterState {
    cx.try_global::<UpdateCenterState>()
        .cloned()
        .unwrap_or_default()
}

fn set_state(cx: &mut App, next: UpdateCenterState) {
    cx.set_global(next);
    cx.refresh_windows();
}

fn set_phase(cx: &mut App, phase: UpdatePhase) {
    let mut next = state(cx);
    next.phase = phase;
    set_state(cx, next);
}

fn packaged_update_runtime() -> bool {
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        return executable
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("Kite.exe"));
    }
    #[cfg(target_os = "macos")]
    {
        return executable
            .ancestors()
            .any(|path| path.extension().and_then(|value| value.to_str()) == Some("app"));
    }
    #[allow(unreachable_code)]
    false
}

fn auto_update_runtime_allowed() -> bool {
    packaged_update_runtime()
        && std::env::var_os("KITE_DISABLE_AUTO_UPDATE").is_none()
        && std::env::var_os("KITE_MINDMAP_ACCEPTANCE").is_none()
        && std::env::var_os("KITE_CAPTURE_ACCEPTANCE").is_none()
}

fn auto_update_enabled(cx: &App) -> bool {
    auto_update_runtime_allowed() && state(cx).auto_update
}

/// Start the process-scoped hourly auto-check loop. Call once after the app opens.
pub(crate) fn init(cx: &mut App) {
    if cx.has_global::<UpdateCenterState>() {
        return;
    }
    let preferences = windows_capability_ui::load_ui_preferences();
    cx.set_global(UpdateCenterState {
        phase: UpdatePhase::Idle,
        auto_update: preferences.updates_auto_update,
        channel: normalized_update_channel(&preferences.updates_channel),
        download_route: preferences.updates_download_route.trim().to_string(),
        last_checked_at_unix_ms: preferences.updates_last_checked_at_unix_ms,
        last_route_used: None,
        check_generation: 0,
        metered: false,
        background_download_failures: 0,
        background_download_generation: 0,
        scheduled: true,
        attempt: 0,
    });
    cx.refresh_windows();
    if !auto_update_runtime_allowed() {
        return;
    }
    let quit = cx.on_app_quit(|cx| {
        install_ready_for_quit(cx);
        async {}
    });
    let window_closed = cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            schedule_idle_auto_install(cx);
        }
    });
    cx.set_global(UpdateLifecycleHooks {
        _quit: quit,
        _window_closed: window_closed,
    });
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(AUTO_CHECK_STARTUP_DELAY)
            .await;
        loop {
            cx.update(|cx| {
                if auto_update_enabled(cx) && automatic_check_due(&state(cx)) {
                    check(cx, false);
                }
            });
            cx.background_executor().timer(AUTO_CHECK_INTERVAL).await;
        }
    })
    .detach();
}

pub(crate) fn set_update_preferences(
    cx: &mut App,
    enabled: bool,
    channel: &str,
    download_route: &str,
) {
    let was_enabled = auto_update_enabled(cx);
    let current = state(cx);
    let channel = normalized_update_channel(channel);
    let download_route = download_route.trim().to_string();
    let channel_changed = current.channel != channel;
    let route_changed = current.download_route != download_route;
    let recheck_requested = channel_changed || route_changed;
    let scheduled = current.scheduled;
    let mut next = current;
    next.auto_update = enabled;
    next.channel = channel;
    next.download_route = download_route;
    if recheck_requested {
        next.check_generation = next.check_generation.wrapping_add(1);
        next.background_download_failures = 0;
        next.background_download_generation = next.background_download_generation.wrapping_add(1);
    }
    if route_changed {
        next.last_route_used = None;
        next.metered = false;
    }
    if !enabled {
        next.background_download_failures = 0;
        next.background_download_generation = next.background_download_generation.wrapping_add(1);
    }
    set_state(cx, next);
    if enabled && (!was_enabled || recheck_requested) && scheduled && auto_update_runtime_allowed()
    {
        check(cx, false);
    }
    if enabled && matches!(state(cx).phase, UpdatePhase::Ready(_)) {
        schedule_idle_auto_install(cx);
    }
}

fn normalized_update_channel(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "stable" => "stable".to_string(),
        "preview" => "preview".to_string(),
        _ => "auto".to_string(),
    }
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

fn automatic_check_due(current: &UpdateCenterState) -> bool {
    let now = unix_ms_now();
    let last = current.last_checked_at_unix_ms;
    last == 0 || now < last || now.saturating_sub(last) >= AUTO_CHECK_MIN_INTERVAL_MS
}

#[cfg(target_os = "windows")]
fn connection_is_metered() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    let Ok(cost) = NetworkInformation::GetInternetConnectionProfile()
        .and_then(|profile| profile.GetConnectionCost())
    else {
        return false;
    };
    matches!(
        cost.NetworkCostType(),
        Ok(NetworkCostType::Fixed | NetworkCostType::Variable)
    ) || cost.Roaming().unwrap_or(false)
        || cost.OverDataLimit().unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
fn connection_is_metered() -> bool {
    false
}

fn should_auto_download(update: &UpdaterCheckUi, auto_update: bool, metered: bool) -> bool {
    auto_update
        && !metered
        && update.update_available
        && update.install_supported
        && update.artifact.is_some()
}

fn auto_download_retry_delay(failed_attempts: u32) -> Option<Duration> {
    if failed_attempts == 0 || failed_attempts >= AUTO_DOWNLOAD_MAX_TRIES {
        return None;
    }
    AUTO_DOWNLOAD_RETRY_DELAYS
        .get(failed_attempts.saturating_sub(1) as usize)
        .copied()
}

fn format_retry_delay(delay: Duration) -> String {
    let seconds = delay.as_secs();
    if seconds >= 60 * 60 {
        format!("{} 小时", seconds / (60 * 60))
    } else if seconds >= 60 {
        format!("{} 分钟", seconds / 60)
    } else {
        format!("{seconds} 秒")
    }
}

fn friendly_updater_error(code: &str, message: &str) -> String {
    match code {
        "updater_network_unavailable"
        | "updater_release_api_unavailable"
        | "updater_rate_limited"
        | "updater_transfer_interrupted" => {
            "无法连接 GitHub 更新服务，请检查网络、下载路线或代理后重试。".to_string()
        }
        "updater_timeout" => "更新操作超时，请稍后重试。".to_string(),
        "updater_cancelled" => "更新已取消。".to_string(),
        "updater_release_invalid"
        | "updater_checksum_invalid"
        | "updater_checksum_missing"
        | "updater_checksum_mismatch"
        | "updater_size_mismatch"
        | "updater_artifact_changed" => {
            if code.contains("checksum") || code.contains("size") || code.contains("changed") {
                "更新包校验失败，已丢弃该文件，请重试。".to_string()
            } else {
                "Kite 更新服务返回了无法识别的数据，请稍后重试。".to_string()
            }
        }
        "updater_platform_unsupported" | "updater_install_unsupported" => {
            "当前版本无法自动安装更新，请前往 Release 页面手动安装。".to_string()
        }
        _ if message.trim().is_empty() => "更新操作未成功，请稍后重试。".to_string(),
        _ => message.to_string(),
    }
}

fn update_check_error_message(error: &UiCapabilityError) -> String {
    friendly_updater_error(&error.code, &error.message)
}

fn route_status_message(
    download_route: &str,
    route_used: Option<&UpdaterRouteUi>,
) -> (Option<SharedString>, bool) {
    if let Some(route) = route_used {
        if route.fell_back {
            let reason = route.fallback_reason.as_deref().unwrap_or("路线不可用");
            return (
                Some(
                    format!(
                        "下载路线 {} 不可用，已自动回退到 GitHub 直连：{reason}",
                        route.host
                    )
                    .into(),
                ),
                true,
            );
        }
        return (
            Some(format!("上次更新通过 {} 完成", route.host).into()),
            false,
        );
    }
    if !download_route.trim().is_empty()
        && let Err(error) = validate_update_route(download_route)
    {
        return (Some(format!("下载路线无效：{error}").into()), true);
    }
    (None, false)
}

/// Check GitHub Releases without blocking the UI. Manual checks report all
/// outcomes; background checks for "up to date" stay quiet outside Settings.
pub(crate) fn check(cx: &mut App, manual: bool) {
    if !manual && !auto_update_enabled(cx) {
        return;
    }
    let current = state(cx);
    if matches!(
        current.phase,
        UpdatePhase::Checking { .. }
            | UpdatePhase::Downloading { .. }
            | UpdatePhase::Installing { .. }
            | UpdatePhase::Ready(_)
    ) {
        return;
    }
    let channel = current.channel.clone();
    let download_route = current.download_route.clone();
    let generation = current.check_generation.wrapping_add(1);
    let mut checking = current;
    checking.check_generation = generation;
    checking.phase = UpdatePhase::Checking { manual };
    set_state(cx, checking);
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                windows_capability_ui::check_for_update(&channel, &download_route)
            })
            .await;
        cx.update(|cx| finish_check(cx, manual, generation, result));
    })
    .detach();
}

fn finish_check(
    cx: &mut App,
    manual: bool,
    generation: u64,
    result: Result<UpdaterCheckUi, UiCapabilityError>,
) {
    let running = state(cx);
    if running.check_generation != generation {
        if matches!(running.phase, UpdatePhase::Checking { .. }) {
            let mut next = running;
            next.phase = UpdatePhase::Idle;
            set_state(cx, next);
            if manual || auto_update_enabled(cx) {
                check(cx, manual);
            }
        }
        return;
    }
    let checked_at = unix_ms_now();
    let _ = windows_capability_ui::update_ui_preferences(|preferences| {
        preferences.updates_last_checked_at_unix_ms = checked_at;
    });
    let mut current = state(cx);
    current.last_checked_at_unix_ms = checked_at;
    match result {
        Ok(update) => {
            current.last_route_used = update.route_used.clone();
            if update.update_available {
                let auto_update = auto_update_enabled(cx);
                let metered = connection_is_metered();
                let auto_download = should_auto_download(&update, auto_update, metered);
                let notes = update_notes::parse_release_notes(&update.release_notes);
                let details = UpdateDetails {
                    info: update,
                    notes,
                    artifact_path: None,
                    verified: false,
                };
                current.metered = auto_update && metered;
                current.background_download_failures = 0;
                current.phase = UpdatePhase::Available(details);
                set_state(cx, current);
                if auto_download {
                    start_download_attempt(cx, false);
                }
            } else {
                current.metered = false;
                current.phase = UpdatePhase::UpToDate {
                    current_version: update.current_version,
                    manual,
                };
                set_state(cx, current);
            }
        }
        Err(error) => {
            current.metered = false;
            current.phase = UpdatePhase::Failed {
                message: update_check_error_message(&error),
                details: None,
                manual,
            };
            set_state(cx, current);
        }
    }
}

/// Start a background download + SHA-256 verification for the available update.
/// `manual` only controls whether an operation failure is surfaced outside Settings.
pub(crate) fn start_download(cx: &mut App, manual: bool) {
    if manual {
        let mut current = state(cx);
        current.background_download_failures = 0;
        current.background_download_generation =
            current.background_download_generation.wrapping_add(1);
        current.metered = false;
        set_state(cx, current);
    }
    start_download_attempt(cx, manual);
}

fn start_download_attempt(cx: &mut App, manual: bool) {
    let current = state(cx);
    let details = match current.phase.clone() {
        UpdatePhase::Available(details) => details,
        UpdatePhase::Failed {
            details: Some(details),
            ..
        } if !details.verified => details,
        _ => return,
    };
    if details.verified && details.artifact_path.is_some() {
        set_phase(cx, UpdatePhase::Ready(details));
        return;
    }
    let Some(artifact) = details.info.artifact.clone() else {
        set_phase(
            cx,
            UpdatePhase::Failed {
                message: "更新器没有返回已绑定的 Release 资产。".to_string(),
                details: Some(details),
                manual: true,
            },
        );
        return;
    };
    if !details.info.install_supported {
        set_phase(
            cx,
            UpdatePhase::Failed {
                message: "当前版本无法在此安装更新，请前往 Release 页面手动安装。".to_string(),
                details: Some(details),
                manual: true,
            },
        );
        return;
    }

    let version = details.info.latest_version.clone();
    let total_bytes = artifact.get("size").and_then(Value::as_u64).unwrap_or(0);
    let mut current = state(cx);
    let attempt = current.attempt.wrapping_add(1).max(1);
    current.attempt = attempt;
    let download_route = current.download_route.clone();
    current.phase = UpdatePhase::Downloading {
        update: details.clone(),
        progress: UpdateDownloadProgress {
            downloaded_bytes: 0,
            total_bytes,
            active: true,
        },
        operation_id: None,
        attempt,
        manual,
    };
    set_state(cx, current);

    let current_operation = Arc::new(Mutex::new(None::<String>));
    let finished = Arc::new(AtomicBool::new(false));
    let progress_operation = current_operation.clone();
    let progress_finished = finished.clone();
    let progress_version = version.clone();
    cx.spawn(async move |cx| {
        let progress_task = cx.spawn(async move |cx| {
            loop {
                if progress_finished.load(Ordering::Relaxed) {
                    break;
                }
                let operation_id = progress_operation
                    .lock()
                    .ok()
                    .and_then(|operation| operation.clone());
                if let Some(operation_id) = operation_id {
                    let result = cx
                        .background_spawn(async move {
                            windows_capability_ui::updater_operation_status(
                                &operation_id,
                                OPERATION_STATUS_WAIT_MS,
                            )
                        })
                        .await;
                    if let Ok(operation) = result {
                        let version = progress_version.clone();
                        cx.update(|cx| apply_download_progress(cx, &version, attempt, &operation));
                    }
                }
                cx.background_executor().timer(PROGRESS_POLL_INTERVAL).await;
            }
        });

        let operation_slot = current_operation.clone();
        let result = cx
            .background_spawn(async move {
                run_updater_prepare(artifact, download_route, operation_slot)
            })
            .await;
        finished.store(true, Ordering::Relaxed);
        let _ = progress_task.await;
        cx.update(|cx| finish_download(cx, &version, attempt, result));
    })
    .detach();
}

fn apply_download_progress(
    cx: &mut App,
    version: &str,
    attempt: u64,
    operation: &UpdaterOperationUi,
) {
    let mut current = state(cx);
    let UpdatePhase::Downloading {
        update,
        progress,
        operation_id,
        attempt: current_attempt,
        ..
    } = &mut current.phase
    else {
        return;
    };
    if update.info.latest_version != version || *current_attempt != attempt {
        return;
    }
    if !operation.operation_id.is_empty() {
        *operation_id = Some(operation.operation_id.clone());
    }
    if operation.route_used.is_some() {
        update.info.route_used = operation.route_used.clone();
    }
    if operation.total_bytes > 0 {
        let fraction = operation.fraction().unwrap_or(0.0);
        progress.total_bytes = operation.total_bytes;
        progress.downloaded_bytes = (fraction * operation.total_bytes as f64).round() as u64;
    }
    progress.active = !operation.is_terminal();
    set_state(cx, current);
}

fn finish_download(
    cx: &mut App,
    version: &str,
    attempt: u64,
    result: Result<PreparedDownload, String>,
) {
    let mut current = state(cx);
    let UpdatePhase::Downloading {
        update,
        attempt: current_attempt,
        manual,
        ..
    } = &current.phase
    else {
        return;
    };
    if update.info.latest_version != version || *current_attempt != attempt {
        return;
    }
    let manual = *manual;
    let mut details = update.clone();
    match result {
        Ok(prepared) => {
            details.artifact_path = Some(prepared.artifact_path);
            if let Some(route) = prepared.route_used {
                details.info.route_used = Some(route.clone());
                current.last_route_used = Some(route);
            }
            details.verified = true;
            current.background_download_failures = 0;
            current.background_download_generation =
                current.background_download_generation.wrapping_add(1);
            current.metered = false;
            current.phase = UpdatePhase::Ready(details);
        }
        Err(message) => {
            if !manual && auto_update_enabled(cx) {
                let failures = current.background_download_failures.saturating_add(1);
                current.background_download_failures = failures;
                if let Some(delay) = auto_download_retry_delay(failures) {
                    current.background_download_generation =
                        current.background_download_generation.wrapping_add(1);
                    let generation = current.background_download_generation;
                    current.phase = UpdatePhase::Failed {
                        message: format!(
                            "Kite 更新下载失败，将在 {} 后自动重试（{failures}/{AUTO_DOWNLOAD_MAX_TRIES}）：{message}",
                            format_retry_delay(delay)
                        ),
                        details: Some(details),
                        manual: false,
                    };
                    set_state(cx, current);
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(delay).await;
                        cx.update(|cx| {
                            let current = state(cx);
                            if current.background_download_generation == generation
                                && auto_update_enabled(cx)
                                && matches!(
                                    current.phase,
                                    UpdatePhase::Failed { manual: false, .. }
                                )
                            {
                                start_download_attempt(cx, false);
                            }
                        });
                    })
                    .detach();
                    return;
                }
            }
            current.background_download_failures = 0;
            current.phase = UpdatePhase::Failed {
                message,
                details: Some(details),
                manual: true,
            };
        }
    }
    set_state(cx, current);
    if auto_update_enabled(cx) && matches!(state(cx).phase, UpdatePhase::Ready(_)) {
        if cx.windows().is_empty() {
            install_ready(cx);
        } else {
            schedule_idle_auto_install(cx);
        }
    }
}

pub(crate) fn cancel(cx: &mut App) {
    let current = state(cx);
    let UpdatePhase::Downloading {
        update,
        operation_id,
        attempt,
        ..
    } = current.phase
    else {
        return;
    };
    set_phase(cx, UpdatePhase::Available(update.clone()));
    let mut updated = state(cx);
    updated.background_download_failures = 0;
    updated.background_download_generation = updated.background_download_generation.wrapping_add(1);
    updated.metered = false;
    set_state(cx, updated);
    if let Some(operation_id) = operation_id {
        cx.spawn(async move |cx| {
            let result = cx
                .background_spawn(async move {
                    windows_capability_ui::cancel_updater_operation(&operation_id)
                })
                .await;
            cx.update(|cx| {
                let current = state(cx);
                if current.attempt != attempt || !matches!(current.phase, UpdatePhase::Available(_))
                {
                    return;
                }
                if let Err(error) = result {
                    set_phase(
                        cx,
                        UpdatePhase::Failed {
                            message: format!("无法取消更新：{error}"),
                            details: Some(update),
                            manual: true,
                        },
                    );
                }
            });
        })
        .detach();
    }
}

/// Put a verified automatic update in place while GPUI is already quitting.
/// The platform helper waits for this process to exit, replaces the app, and
/// starts the new build, so the next natural start is the updated version.
fn should_install_ready_on_quit(phase: &UpdatePhase) -> bool {
    matches!(
        phase,
        UpdatePhase::Ready(details)
            if details.verified
                && details.artifact_path.is_some()
                && details.info.artifact.is_some()
    )
}

fn install_ready_for_quit(cx: &mut App) {
    if !auto_update_enabled(cx) {
        return;
    }
    let current = state(cx);
    if !should_install_ready_on_quit(&current.phase) {
        return;
    }
    let UpdatePhase::Ready(details) = current.phase else {
        return;
    };
    let Some(artifact) = details.info.artifact.clone() else {
        return;
    };
    let Some(artifact_path) = details.artifact_path.clone() else {
        return;
    };
    let operation_slot = Arc::new(Mutex::new(None));
    match run_updater_install(
        artifact_path,
        artifact,
        details.info.latest_version.clone(),
        operation_slot,
    ) {
        Ok(()) => kite_core::perf_trace::mark("updater.installed_on_quit"),
        Err(error) => eprintln!("无法在退出时自动安装 Kite 更新：{error}"),
    }
}

fn schedule_idle_auto_install(cx: &mut App) {
    if !auto_update_runtime_allowed() || !matches!(state(cx).phase, UpdatePhase::Ready(_)) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(AUTO_INSTALL_IDLE_DELAY)
            .await;
        cx.update(|cx| {
            if auto_update_enabled(cx)
                && cx.windows().is_empty()
                && matches!(state(cx).phase, UpdatePhase::Ready(_))
            {
                install_ready(cx);
            }
        });
    })
    .detach();
}

/// Hand a verified update to the platform helper and quit so it can relaunch
/// the new build. Called by the explicit install action and idle auto-install.
pub(crate) fn install_ready(cx: &mut App) {
    let current = state(cx);
    let UpdatePhase::Ready(details) = current.phase else {
        return;
    };
    if !details.verified {
        return;
    }
    let Some(artifact) = details.info.artifact.clone() else {
        return;
    };
    let Some(artifact_path) = details.artifact_path.clone() else {
        return;
    };
    let version = details.info.latest_version.clone();
    let mut current = state(cx);
    let attempt = current.attempt.wrapping_add(1).max(1);
    current.attempt = attempt;
    current.phase = UpdatePhase::Installing {
        update: details.clone(),
        progress: UpdateDownloadProgress {
            downloaded_bytes: 0,
            total_bytes: 0,
            active: true,
        },
        operation_id: None,
        attempt,
    };
    set_state(cx, current);

    let current_operation = Arc::new(Mutex::new(None::<String>));
    let finished = Arc::new(AtomicBool::new(false));
    let progress_operation = current_operation.clone();
    let progress_finished = finished.clone();
    let progress_version = version.clone();
    cx.spawn(async move |cx| {
        let progress_task = cx.spawn(async move |cx| {
            loop {
                if progress_finished.load(Ordering::Relaxed) {
                    break;
                }
                let operation_id = progress_operation
                    .lock()
                    .ok()
                    .and_then(|operation| operation.clone());
                if let Some(operation_id) = operation_id {
                    let result = cx
                        .background_spawn(async move {
                            windows_capability_ui::updater_operation_status(
                                &operation_id,
                                OPERATION_STATUS_WAIT_MS,
                            )
                        })
                        .await;
                    if let Ok(operation) = result {
                        let version = progress_version.clone();
                        cx.update(|cx| apply_install_progress(cx, &version, attempt, &operation));
                    }
                }
                cx.background_executor().timer(PROGRESS_POLL_INTERVAL).await;
            }
        });

        let operation_slot = current_operation.clone();
        let install_version = version.clone();
        let result = cx
            .background_spawn(async move {
                run_updater_install(artifact_path, artifact, install_version, operation_slot)
            })
            .await;
        finished.store(true, Ordering::Relaxed);
        let _ = progress_task.await;
        cx.update(|cx| finish_install(cx, &version, attempt, details, result));
    })
    .detach();
}

fn apply_install_progress(
    cx: &mut App,
    version: &str,
    attempt: u64,
    operation: &UpdaterOperationUi,
) {
    let mut current = state(cx);
    let UpdatePhase::Installing {
        update,
        progress,
        operation_id,
        attempt: current_attempt,
    } = &mut current.phase
    else {
        return;
    };
    if update.info.latest_version != version || *current_attempt != attempt {
        return;
    }
    if !operation.operation_id.is_empty() {
        *operation_id = Some(operation.operation_id.clone());
    }
    if operation.total_bytes > 0 {
        let fraction = operation.fraction().unwrap_or(0.0);
        progress.total_bytes = operation.total_bytes;
        progress.downloaded_bytes = (fraction * operation.total_bytes as f64).round() as u64;
    }
    progress.active = !operation.is_terminal();
    set_state(cx, current);
}

fn finish_install(
    cx: &mut App,
    version: &str,
    attempt: u64,
    details: UpdateDetails,
    result: Result<(), String>,
) {
    let current = state(cx);
    if !matches!(
        &current.phase,
        UpdatePhase::Installing { update, attempt: current_attempt, .. }
            if update.info.latest_version == version && *current_attempt == attempt
    ) {
        return;
    }
    match result {
        Ok(()) => cx.quit(),
        Err(message) => set_phase(
            cx,
            UpdatePhase::Failed {
                message,
                details: Some(details),
                manual: true,
            },
        ),
    }
}

pub(crate) fn open_release_notes(cx: &mut App) {
    let phase = state(cx).phase;
    let details = match phase {
        UpdatePhase::Available(details) | UpdatePhase::Ready(details) => Some(details),
        UpdatePhase::Downloading { update, .. } | UpdatePhase::Installing { update, .. } => {
            Some(update)
        }
        UpdatePhase::Failed {
            details: Some(details),
            ..
        } => Some(details),
        _ => None,
    };
    let Some(details) = details else {
        return;
    };
    if is_valid_release_url(&details.info.release_url)
        && let Err(error) = open::that(&details.info.release_url)
    {
        set_phase(
            cx,
            UpdatePhase::Failed {
                message: format!("无法打开完整发布说明：{error}"),
                details: Some(details),
                manual: true,
            },
        );
    }
}

fn is_valid_release_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with(PRIMARY_RELEASE_PREFIX) || lower.starts_with(LEGACY_RELEASE_PREFIX)
}

pub(crate) fn settings_update_state(cx: &App) -> SettingsUpdateState {
    project_settings_state(&state(cx))
}

fn project_settings_state(current: &UpdateCenterState) -> SettingsUpdateState {
    let auto_update = auto_update_runtime_allowed() && current.auto_update;
    let mut state = SettingsUpdateState::default();
    let fill_details = |state: &mut SettingsUpdateState, details: &UpdateDetails, ready: bool| {
        state.available_version = Some(details.info.latest_version.clone().into());
        state.current_version = Some(details.info.current_version.clone().into());
        state.notes = update_notes_preview(&details.notes);
        state.update_ready = ready;
    };
    match &current.phase {
        UpdatePhase::Idle => {}
        UpdatePhase::Checking { .. } => {
            state.in_progress = true;
            state.status = Some("正在检查 Kite 更新…".into());
        }
        UpdatePhase::UpToDate {
            current_version, ..
        } => {
            state.status = Some(format!("Kite {current_version} 已是最新版本").into());
        }
        UpdatePhase::Available(details) => {
            fill_details(&mut state, details, false);
            state.status = Some(
                if auto_update && current.metered {
                    format!(
                        "发现 Kite {} 新版本；当前网络按流量计费，已暂停自动下载。可手动下载，或连接非计费网络后等待自动检查。",
                        details.info.latest_version
                    )
                } else {
                    format!(
                        "发现 Kite {} 新版本，可下载更新",
                        details.info.latest_version
                    )
                }
                .into(),
            );
        }
        UpdatePhase::Downloading {
            update,
            progress,
            operation_id,
            ..
        } => {
            state.in_progress = true;
            fill_details(&mut state, update, false);
            state.download_progress = Some(*progress);
            state.operation_id = operation_id.clone().map(Into::into);
            state.status = Some(format!("正在下载 Kite {}…", update.info.latest_version).into());
        }
        UpdatePhase::Ready(details) => {
            fill_details(&mut state, details, true);
            state.status = Some(
                if auto_update {
                    format!(
                        "Kite {} 已下载并完成校验，将在退出或空闲时自动安装",
                        details.info.latest_version
                    )
                } else {
                    format!(
                        "Kite {} 已下载并完成校验，可安装并重启",
                        details.info.latest_version
                    )
                }
                .into(),
            );
        }
        UpdatePhase::Installing {
            update,
            progress,
            operation_id,
            ..
        } => {
            state.in_progress = true;
            fill_details(&mut state, update, false);
            state.download_progress = Some(*progress);
            state.operation_id = operation_id.clone().map(Into::into);
            state.status = Some(format!("正在安装 Kite {}…", update.info.latest_version).into());
        }
        UpdatePhase::Failed {
            message,
            details,
            manual: _,
        } => {
            state.status = Some(message.clone().into());
            state.status_is_error = true;
            if let Some(details) = details {
                let ready = details.verified;
                fill_details(&mut state, details, ready);
            }
        }
    }
    let (route_message, route_is_warning) =
        route_status_message(&current.download_route, current.last_route_used.as_ref());
    state.route_message = route_message;
    state.route_is_warning = route_is_warning;
    state
}

pub(crate) fn download_progress(cx: &App) -> Option<UpdateDownloadProgress> {
    match state(cx).phase {
        UpdatePhase::Downloading { progress, .. } | UpdatePhase::Installing { progress, .. } => {
            Some(progress)
        }
        _ => None,
    }
}

pub(crate) fn footer_status(cx: &App) -> Option<(SharedString, bool)> {
    let current = state(cx);
    let quiet_download = auto_update_runtime_allowed() && current.auto_update && !current.metered;
    match state(cx).phase {
        UpdatePhase::Checking { manual: true } => Some(("正在检查 Kite 更新…".into(), false)),
        UpdatePhase::UpToDate {
            current_version,
            manual: true,
        } => Some((format!("Kite {current_version} 已是最新版本").into(), false)),
        UpdatePhase::Available(details) if current.metered => Some((
            format!(
                "发现 Kite {} 新版本；当前网络按流量计费，已暂停自动下载",
                details.info.latest_version
            )
            .into(),
            false,
        )),
        UpdatePhase::Available(details) if !quiet_download => Some((
            format!(
                "发现 Kite {} 新版本，可在设置中下载更新",
                details.info.latest_version
            )
            .into(),
            false,
        )),
        UpdatePhase::Downloading {
            update,
            progress,
            manual: true,
            ..
        } => {
            let percent = progress
                .fraction()
                .map(|fraction| format!(" {}%", (fraction * 100.0).round() as u32))
                .unwrap_or_default();
            Some((
                format!("正在下载 Kite {}{percent}…", update.info.latest_version).into(),
                false,
            ))
        }
        UpdatePhase::Ready(details) => Some((
            format!("Kite {} 已准备好，重启更新", details.info.latest_version).into(),
            false,
        )),
        UpdatePhase::Installing { update, .. } => Some((
            format!("正在安装 Kite {}…", update.info.latest_version).into(),
            false,
        )),
        UpdatePhase::Failed {
            message,
            manual: true,
            ..
        } => Some((message.into(), true)),
        _ => None,
    }
}

pub(crate) fn sidebar_indicator(cx: &App) -> Option<(SharedString, Option<f32>)> {
    let current = state(cx);
    let auto_update = auto_update_runtime_allowed() && current.auto_update;
    match current.phase {
        UpdatePhase::Available(_) if !auto_update || current.metered => Some(("更新".into(), None)),
        UpdatePhase::Downloading {
            progress, manual, ..
        } if manual => Some((
            "下载更新".into(),
            progress.fraction().map(|fraction| fraction as f32),
        )),
        UpdatePhase::Ready(_) => Some(("重启更新".into(), None)),
        UpdatePhase::Installing { .. } => Some(("安装更新".into(), None)),
        _ => None,
    }
}

pub(crate) fn update_notes_preview(
    notes: &update_notes::UpdateNotesContent,
) -> Option<SharedString> {
    let mut lines = Vec::new();
    if let Some(summary) = notes.summary.as_deref() {
        lines.push(summary.to_string());
    }
    for section in &notes.sections {
        if !section.title.is_empty() {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(section.title.clone());
        }
        lines.extend(section.items.iter().map(|item| format!("• {item}")));
    }

    let mut preview = lines.join("\n");
    if preview.trim().is_empty() {
        return None;
    }
    const PREVIEW_CHAR_LIMIT: usize = 1_200;
    if preview.chars().count() > PREVIEW_CHAR_LIMIT {
        preview = preview.chars().take(PREVIEW_CHAR_LIMIT).collect::<String>();
        preview.push_str("\n…");
    }
    Some(preview.into())
}

fn store_updater_operation(
    slot: &Mutex<Option<String>>,
    operation: &UpdaterOperationUi,
) -> Result<(), String> {
    *slot.lock().map_err(|_| "更新操作锁已损坏".to_string())? =
        Some(operation.operation_id.clone());
    Ok(())
}

fn wait_for_updater_operation(operation_id: &str) -> Result<UpdaterOperationUi, String> {
    loop {
        let operation = windows_capability_ui::updater_operation_status(operation_id, 1_000)
            .map_err(|error| error.to_string())?;
        if operation.is_terminal() {
            return Ok(operation);
        }
    }
}

struct PreparedDownload {
    artifact_path: PathBuf,
    route_used: Option<UpdaterRouteUi>,
}

fn run_updater_prepare(
    artifact: Value,
    download_route: String,
    operation_slot: Arc<Mutex<Option<String>>>,
) -> Result<PreparedDownload, String> {
    let download = windows_capability_ui::start_updater_download(artifact.clone(), &download_route)
        .map_err(|error| error.to_string())?;
    store_updater_operation(&operation_slot, &download)?;
    let download = wait_for_updater_operation(&download.operation_id)?;
    if !download.is_success() || download.artifact_path.is_none() {
        return Err(updater_operation_failure(&download));
    }
    let route_used = download.route_used.clone();
    let artifact_path = download
        .artifact_path
        .ok_or_else(|| "更新器没有返回已下载文件路径".to_string())?;
    let verify = windows_capability_ui::verify_updater_artifact(&artifact_path, artifact)
        .map_err(|error| error.to_string())?;
    store_updater_operation(&operation_slot, &verify)?;
    let verify = wait_for_updater_operation(&verify.operation_id)?;
    if !verify.is_success() {
        return Err(updater_operation_failure(&verify));
    }
    Ok(PreparedDownload {
        artifact_path,
        route_used,
    })
}

fn run_updater_install(
    artifact_path: PathBuf,
    artifact: Value,
    version: String,
    operation_slot: Arc<Mutex<Option<String>>>,
) -> Result<(), String> {
    let install =
        windows_capability_ui::install_updater_artifact(&artifact_path, artifact, &version)
            .map_err(|error| error.to_string())?;
    store_updater_operation(&operation_slot, &install)?;
    let install = wait_for_updater_operation(&install.operation_id)?;
    if install.is_success() {
        Ok(())
    } else {
        Err(updater_operation_failure(&install))
    }
}

fn updater_operation_failure(operation: &UpdaterOperationUi) -> String {
    let message = operation
        .error_message
        .as_deref()
        .unwrap_or("更新操作未成功");
    friendly_updater_error(operation.error_code.as_deref().unwrap_or_default(), message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update_available(install_supported: bool, has_artifact: bool) -> UpdaterCheckUi {
        UpdaterCheckUi {
            current_version: "0.6.98".to_string(),
            latest_version: "0.6.99".to_string(),
            release_url: "https://github.com/Nea541/Kite/releases/tag/v0.6.99".to_string(),
            release_notes: "## Changes\n- Faster updates".to_string(),
            update_available: true,
            reason: "newer".to_string(),
            source: "release_api".to_string(),
            route_used: None,
            artifact: has_artifact.then(|| {
                serde_json::json!({
                    "size": 1024,
                    "asset_name": "Kite-v0.6.99-windows-x64.zip"
                })
            }),
            install_supported,
            install_target_path: Some(PathBuf::from("Kite.exe")),
        }
    }

    #[test]
    fn automatic_updates_are_enabled_by_default() {
        assert!(UpdateCenterState::default().auto_update);
    }

    #[test]
    fn auto_download_requires_enabled_installable_update_without_metered_connection() {
        let update = update_available(true, true);
        assert!(should_auto_download(&update, true, false));
        assert!(!should_auto_download(&update, false, false));
        assert!(!should_auto_download(&update, true, true));
        assert!(!should_auto_download(
            &update_available(false, true),
            true,
            false
        ));
        assert!(!should_auto_download(
            &update_available(true, false),
            true,
            false
        ));
    }

    #[test]
    fn settings_projection_marks_verified_update_ready() {
        let details = UpdateDetails {
            info: update_available(true, true),
            notes: update_notes::parse_release_notes("## Changes\n- Faster updates"),
            artifact_path: Some(PathBuf::from("Kite.zip")),
            verified: true,
        };
        let projected = project_settings_state(&UpdateCenterState {
            phase: UpdatePhase::Ready(details),
            ..UpdateCenterState::default()
        });
        assert!(projected.update_ready);
        assert_eq!(projected.available_version, Some("0.6.99".into()));
        assert_eq!(projected.current_version, Some("0.6.98".into()));
        assert!(projected.status.unwrap().contains("自动安装"));
    }

    #[test]
    fn background_download_retries_follow_arke_backoff_and_then_fall_back_to_manual() {
        assert_eq!(auto_download_retry_delay(0), None);
        assert_eq!(auto_download_retry_delay(1), Some(Duration::from_secs(60)));
        assert_eq!(
            auto_download_retry_delay(2),
            Some(Duration::from_secs(10 * 60))
        );
        assert_eq!(
            auto_download_retry_delay(3),
            Some(Duration::from_secs(60 * 60))
        );
        assert_eq!(auto_download_retry_delay(4), None);
    }

    #[test]
    fn update_check_errors_are_actionable_instead_of_raw_protocol_codes() {
        let network = UiCapabilityError {
            code: "updater_network_unavailable".to_string(),
            message: "cannot reach the fixed Kite Release source".to_string(),
            recovery: None,
        };
        let message = update_check_error_message(&network);
        assert!(message.contains("无法连接 GitHub 更新服务"));
        assert!(!message.contains("updater_network_unavailable"));
        assert!(!message.contains("fixed Kite Release source"));
    }

    #[test]
    fn route_status_surfaces_fallback_and_invalid_settings() {
        let route = UpdaterRouteUi {
            kind: "http_proxy".to_string(),
            host: "127.0.0.1:7890".to_string(),
            fell_back: true,
            fallback_reason: Some("connection refused".to_string()),
        };
        let (message, warning) = route_status_message("127.0.0.1:7890", Some(&route));
        assert!(warning);
        assert!(message.unwrap().contains("回退到 GitHub"));
        let (message, warning) = route_status_message("socks5://127.0.0.1:7890", None);
        assert!(warning);
        assert!(message.unwrap().contains("不支持 SOCKS"));
    }

    #[test]
    fn verified_ready_update_is_eligible_for_automatic_quit_install() {
        let details = UpdateDetails {
            info: update_available(true, true),
            notes: update_notes::parse_release_notes("## Changes\n- Automatic install"),
            artifact_path: Some(PathBuf::from("Kite.zip")),
            verified: true,
        };
        assert!(should_install_ready_on_quit(&UpdatePhase::Ready(
            details.clone()
        )));
        assert!(!should_install_ready_on_quit(&UpdatePhase::Available(
            details.clone()
        )));
        let mut unverified = details;
        unverified.verified = false;
        assert!(!should_install_ready_on_quit(&UpdatePhase::Ready(
            unverified
        )));
    }

    #[test]
    fn release_links_accept_canonical_and_legacy_repository_paths() {
        assert!(is_valid_release_url(
            "https://github.com/Nea541/Kite/releases/tag/v0.6.99"
        ));
        assert!(is_valid_release_url(
            "https://github.com/wyz541/kite/releases/tag/v0.6.99"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/other/Kite/releases/tag/v0.6.99"
        ));
    }
}
