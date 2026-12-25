use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::windows_capability_ui::capture_window_ui::{
    AnnotationColor, AnnotationDocument, AnnotationOperation, AnnotationOperationKind,
    AnnotationPoint, AnnotationRect, AnnotationStyle, CaptureAsset, CaptureRect, CaptureSource,
    CaptureSourceDescriptor, CaptureSourceKind, PreviewImageData, persist_temp_image,
};
use crate::windows_capability_ui::{EntryKind, FileEntry};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::{FluentBuilder as _, StatefulInteractiveElement as _};
use gpui_kit::*;
use image::RgbaImage;
use kite_core::core_api::{CoreClient, CoreError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::file_clipboard;
use crate::preview_window::{PreviewWindow, preview_render_image};

const ERROR_TITLE: &str = "截图失败";
const HANDLE_HIT_RADIUS: f32 = 8.0;
const EDITOR_TOOLBAR_HEIGHT: f32 = 48.0;
const EDITOR_STATUS_HEIGHT: f32 = 28.0;
const GIF_COUNTDOWN_SECONDS: u64 = 3;
const GIF_DEFAULT_FPS: u32 = 15;
const GIF_DEFAULT_DURATION_MS: u64 = 5_000;
const GIF_DEFAULT_MAX_WIDTH: u32 = 1_920;
const GIF_DEFAULT_MAX_HEIGHT: u32 = 1_080;
const GIF_DEFAULT_MAX_BYTES: u64 = 52_428_800;
const GIF_DEFAULT_MAX_FRAMES: u32 = 75;
const GIF_MAX_FPS: u32 = 30;
const GIF_MAX_DURATION_MS: u64 = 30_000;
const GIF_MAX_DIMENSION: u32 = 4_096;
const GIF_MAX_BYTES: u64 = 268_435_456;
const GIF_MAX_FRAMES: u32 = 1_800;

static OVERLAY_WINDOWS: OnceLock<Mutex<Vec<OverlayWindowHandle>>> = OnceLock::new();

#[derive(Clone, Copy)]
struct OverlayWindowHandle {
    handle: AnyWindowHandle,
    entity_id: EntityId,
}

fn overlay_windows() -> &'static Mutex<Vec<OverlayWindowHandle>> {
    OVERLAY_WINDOWS.get_or_init(|| Mutex::new(Vec::new()))
}

#[derive(Clone)]
struct DisplayCapture {
    source: CaptureSourceDescriptor,
    asset: CaptureAsset,
    rgba: Arc<RgbaImage>,
}

#[derive(Clone)]
struct CaptureDesktopSession {
    displays: Arc<Vec<DisplayCapture>>,
    windows: Arc<Vec<CaptureSourceDescriptor>>,
    interaction: Arc<Mutex<OverlayInteraction>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct OverlayInteraction {
    selection: Option<CaptureRect>,
    drag: Option<DragState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DragState {
    Create {
        anchor_x: i32,
        anchor_y: i32,
    },
    Move {
        origin: CaptureRect,
        start_x: i32,
        start_y: i32,
    },
    Resize {
        origin: CaptureRect,
        edge: ResizeEdge,
    },
}

#[derive(Deserialize)]
struct SourcesResult {
    sources: Vec<CaptureSourceDescriptor>,
}

#[derive(Deserialize)]
struct CaptureImageResult {
    asset: CaptureAsset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CaptureOperationTarget {
    pub(crate) source_id: String,
    pub(crate) region: Option<CaptureRect>,
    pub(crate) label: String,
}

pub(crate) fn open_capture_overlay(cx: &mut App) {
    close_overlays(cx);
    let core = CoreClient::new();
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move { capture_desktop(&core) })
            .await;
        cx.update(|cx| match result {
            Ok(session) => {
                if let Err(error) = open_overlays(session, cx) {
                    show_capture_error(cx, error);
                }
            }
            Err(error) => show_capture_error(cx, error),
        });
    })
    .detach();
}

fn capture_desktop(core: &CoreClient) -> Result<CaptureDesktopSession, String> {
    let sources_result = core
        .invoke("capture.sources", json!({ "includeThumbnails": false }))
        .map_err(core_error_message)?;
    let sources: SourcesResult = serde_json::from_value(sources_result.data)
        .map_err(|error| format!("无法解析截图来源：{error}"))?;
    let mut displays = Vec::new();
    let mut errors = Vec::new();
    for source in sources
        .sources
        .iter()
        .filter(|source| source.kind == CaptureSourceKind::Display)
    {
        let result = core
            .invoke(
                "capture.image",
                json!({
                    "sourceId": source.id,
                    "includeCursor": false,
                    "delayMs": 0,
                }),
            )
            .map_err(core_error_message)
            .and_then(|result| {
                serde_json::from_value::<CaptureImageResult>(result.data)
                    .map_err(|error| format!("无法解析截图结果：{error}"))
            })
            .and_then(|result| {
                let rgba = image::open(result.asset.path())
                    .map_err(|error| format!("无法读取截图临时文件：{error}"))?
                    .into_rgba8();
                Ok(DisplayCapture {
                    source: source.clone(),
                    asset: result.asset,
                    rgba: Arc::new(rgba),
                })
            });
        match result {
            Ok(display) => displays.push(display),
            Err(error) => errors.push(format!("{}: {error}", source.name)),
        }
    }
    if displays.is_empty() {
        return Err(if errors.is_empty() {
            "没有检测到可截图的显示器".to_string()
        } else {
            errors.join("\n")
        });
    }
    let windows = sources
        .sources
        .into_iter()
        .filter(|source| source.kind == CaptureSourceKind::Window)
        .collect();
    Ok(CaptureDesktopSession {
        displays: Arc::new(displays),
        windows: Arc::new(windows),
        interaction: Arc::new(Mutex::new(OverlayInteraction::default())),
    })
}

fn open_overlays(session: CaptureDesktopSession, cx: &mut App) -> Result<(), String> {
    close_overlays(cx);
    let displays = cx.displays();
    let mut handles = Vec::new();
    for (index, display_capture) in session.displays.iter().cloned().enumerate() {
        let source_bounds = display_capture
            .source
            .display_bounds
            .ok_or_else(|| format!("显示器 {} 缺少边界信息", display_capture.source.name))?;
        let scale = display_capture.source.scale_factor.max(0.5);
        let logical_bounds = Bounds {
            origin: point(
                px(source_bounds.x as f32 / scale as f32),
                px(source_bounds.y as f32 / scale as f32),
            ),
            size: size(
                px(source_bounds.width as f32 / scale as f32),
                px(source_bounds.height as f32 / scale as f32),
            ),
        };
        let display_id = displays
            .iter()
            .min_by_key(|display| bounds_distance(display.bounds(), logical_bounds))
            .map(|display| display.id());
        let options = WindowOptions {
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(logical_bounds)),
            window_background: WindowBackgroundAppearance::Opaque,
            focus: index == 0,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id,
            ..Default::default()
        };
        let session_for_window = session.clone();
        let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| CaptureOverlayWindow::new(session_for_window.clone(), index, window, cx))
        })
        .map_err(|error| format!("无法打开截图遮罩：{error}"))?;
        let entity_id = handle
            .update(cx, |view, _, _| view.entity_id())
            .map_err(|error| format!("无法读取截图遮罩窗口状态：{error}"))?;
        handles.push(OverlayWindowHandle { handle, entity_id });
    }
    overlay_windows()
        .lock()
        .map_err(|_| "无法保存截图遮罩窗口状态".to_string())?
        .extend(handles);
    Ok(())
}

fn bounds_distance(left: Bounds<Pixels>, right: Bounds<Pixels>) -> i64 {
    let dx = (left.origin.x.as_f32() - right.origin.x.as_f32()).abs();
    let dy = (left.origin.y.as_f32() - right.origin.y.as_f32()).abs();
    let dw = (left.size.width.as_f32() - right.size.width.as_f32()).abs();
    let dh = (left.size.height.as_f32() - right.size.height.as_f32()).abs();
    (dx + dy + dw + dh).round() as i64
}

fn close_overlays(cx: &mut App) {
    let handles = overlay_windows()
        .lock()
        .map(|mut handles| std::mem::take(&mut *handles))
        .unwrap_or_default();
    for handle in handles {
        let _ = handle
            .handle
            .update(cx, |_, window, _| window.remove_window());
    }
}

fn notify_overlays(cx: &mut App) {
    let entity_ids = overlay_windows()
        .lock()
        .map(|handles| {
            handles
                .iter()
                .map(|handle| handle.entity_id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for entity_id in entity_ids {
        cx.notify(entity_id);
    }
}

fn show_capture_error(cx: &mut App, message: String) {
    eprintln!("Kite capture failed: {message}");
    if let Some(handle) = cx.active_window() {
        let message = message.clone();
        let _ = handle.update(cx, |_, window, cx| {
            window.open_alert_dialog(cx, move |alert, _, _| {
                alert
                    .title(ERROR_TITLE)
                    .description(message.clone())
                    .confirm()
            });
        });
    }
}

fn core_error_message(error: CoreError) -> String {
    match error.recovery {
        Some(recovery) => format!("{:?}：{}。{recovery}", error.kind, error.message),
        None => format!("{:?}：{}", error.kind, error.message),
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CoreOperationError {
    pub(crate) message: String,
    pub(crate) operation_id: Option<String>,
    pub(crate) recovery_point: Option<String>,
}

pub(crate) fn core_operation_error(error: CoreError) -> CoreOperationError {
    let operation_id = error
        .details
        .as_deref()
        .and_then(|details| details.get("operationId"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let recovery_point = error
        .details
        .as_deref()
        .and_then(|details| details.get("recoveryPoint"))
        .and_then(Value::as_str)
        .map(str::to_string);
    CoreOperationError {
        message: core_error_message(error),
        operation_id,
        recovery_point,
    }
}

fn exclude_window_from_capture(window: &Window) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    };

    let hwnd = match crate::file_clipboard::window_hwnd(window) {
        Ok(hwnd) => hwnd,
        Err(error) => {
            eprintln!("capture window exclusion unavailable: {error}");
            return false;
        }
    };
    match unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } {
        Ok(()) => true,
        Err(error) => {
            eprintln!("capture window exclusion failed: {error}");
            false
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LongCaptureStateUi {
    #[default]
    Running,
    Paused,
    Finished,
    Cancelled,
    Failed,
}

impl LongCaptureStateUi {
    fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }

    fn is_terminal(self) -> bool {
        matches!(self, Self::Finished | Self::Cancelled | Self::Failed)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Running => "运行中",
            Self::Paused => "已暂停",
            Self::Finished => "已完成",
            Self::Cancelled => "已取消",
            Self::Failed => "失败",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LongDirectionUi {
    #[default]
    Vertical,
    Horizontal,
}

impl LongDirectionUi {
    fn core(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Vertical => "纵向",
            Self::Horizontal => "横向",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LongModeUi {
    Automatic,
    #[default]
    Manual,
}

impl LongModeUi {
    fn core(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Manual => "manual",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Automatic => "自动",
            Self::Manual => "手动",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LongCaptureProgressView {
    captured_frames: u32,
    unique_frames: u32,
    duplicate_frames: u32,
    breakpoint_count: u32,
    captured_pixels: u64,
    estimated_width: u32,
    estimated_height: u32,
    percent: Option<f64>,
    at_end: bool,
    message: String,
    updated_at_unix_ms: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct LongCaptureFrameView {
    pub(crate) index: u32,
    width: u32,
    height: u32,
    overlap_pixels: u32,
    duplicate: bool,
    accepted: bool,
    breakpoint: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LongCaptureBreakpointView {
    frame_index: u32,
    reason: String,
    overlap_pixels: u32,
    minimum_overlap_pixels: u32,
    recovery: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LongCaptureFailureView {
    code: String,
    message: String,
    retryable: bool,
    recovery: String,
    frame_index: Option<u32>,
    occurred_at_unix_ms: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LongCaptureStatusView {
    operation_id: String,
    state: LongCaptureStateUi,
    direction: LongDirectionUi,
    mode: LongModeUi,
    #[serde(default)]
    progress: LongCaptureProgressView,
    #[serde(default)]
    cancellable: bool,
    recovery_point: String,
    #[serde(default)]
    asset: Option<CaptureAsset>,
    #[serde(default)]
    pub(crate) frames: Vec<LongCaptureFrameView>,
    #[serde(default)]
    breakpoints: Vec<LongCaptureBreakpointView>,
    #[serde(default)]
    failure: Option<LongCaptureFailureView>,
}

#[derive(Clone, Debug)]
pub(crate) struct LongCaptureUiModel {
    target: CaptureOperationTarget,
    pub(crate) operation_id: Option<String>,
    pub(crate) recovery_point: Option<String>,
    pub(crate) status: Option<LongCaptureStatusView>,
    pub(crate) direction: LongDirectionUi,
    pub(crate) mode: LongModeUi,
    pub(crate) busy: bool,
    pub(crate) auto_driving: bool,
    error: Option<String>,
    notice: Option<String>,
}

impl LongCaptureUiModel {
    pub(crate) fn new(target: CaptureOperationTarget) -> Self {
        Self {
            target,
            operation_id: None,
            recovery_point: None,
            status: None,
            direction: LongDirectionUi::Vertical,
            mode: LongModeUi::Manual,
            busy: false,
            auto_driving: false,
            error: None,
            notice: None,
        }
    }

    pub(crate) fn begin_action(&mut self, message: impl Into<String>) {
        self.busy = true;
        self.error = None;
        self.notice = Some(message.into());
    }

    pub(crate) fn finish_action(&mut self) {
        self.busy = false;
        self.notice = None;
    }

    pub(crate) fn finish_action_with_error(&mut self, error: impl Into<String>) {
        self.busy = false;
        self.notice = None;
        self.error = Some(error.into());
    }

    pub(crate) fn apply_operation_error(&mut self, error: CoreOperationError) {
        if error.operation_id.is_some() {
            self.operation_id = error.operation_id;
        }
        if error.recovery_point.is_some() {
            self.recovery_point = error.recovery_point;
        }
        self.finish_action_with_error(error.message);
    }

    pub(crate) fn apply_status_value(&mut self, value: Value) -> Result<(), String> {
        let status: LongCaptureStatusView = serde_json::from_value(value)
            .map_err(|error| format!("无法解析长截图状态：{error}"))?;
        self.operation_id = Some(status.operation_id.clone());
        self.recovery_point = Some(status.recovery_point.clone());
        self.direction = status.direction;
        self.mode = status.mode;
        if status.state.is_terminal() || status.progress.at_end {
            self.auto_driving = false;
        }
        self.status = Some(status);
        self.error = None;
        self.notice = None;
        Ok(())
    }

    pub(crate) fn reset(&mut self) {
        self.operation_id = None;
        self.recovery_point = None;
        self.status = None;
        self.busy = false;
        self.auto_driving = false;
        self.error = None;
        self.notice = Some("准备开始新的长截图".to_string());
    }

    pub(crate) fn state(&self) -> Option<LongCaptureStateUi> {
        self.status.as_ref().map(|status| status.state)
    }

    pub(crate) fn is_active(&self) -> bool {
        self.state().is_some_and(LongCaptureStateUi::is_active)
    }

    pub(crate) fn can_configure(&self) -> bool {
        self.operation_id.is_none() && !self.busy
    }

    pub(crate) fn can_start(&self) -> bool {
        self.operation_id.is_none() && !self.busy
    }

    pub(crate) fn can_retry_same_operation(&self) -> bool {
        self.operation_id.is_some()
            && matches!(self.state(), Some(LongCaptureStateUi::Failed))
            && !self.busy
    }

    pub(crate) fn can_reset(&self) -> bool {
        self.operation_id.is_some() && self.state().is_some_and(LongCaptureStateUi::is_terminal)
    }

    pub(crate) fn can_manual_append(&self) -> bool {
        self.is_active()
            && self.mode == LongModeUi::Manual
            && self
                .status
                .as_ref()
                .is_some_and(|status| !status.progress.at_end)
            && !self.busy
    }

    pub(crate) fn can_auto_drive(&self) -> bool {
        self.is_active()
            && self.mode == LongModeUi::Automatic
            && self
                .status
                .as_ref()
                .is_some_and(|status| !status.progress.at_end)
            && !self.busy
            && !self.auto_driving
    }

    pub(crate) fn can_stop_auto_drive(&self) -> bool {
        self.auto_driving
    }

    pub(crate) fn can_finish(&self) -> bool {
        self.is_active() && !self.busy
    }

    pub(crate) fn can_cancel(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.cancellable && status.state.is_active())
            && !self.busy
    }

    pub(crate) fn can_open_asset(&self) -> bool {
        self.status
            .as_ref()
            .and_then(|status| status.asset.as_ref())
            .is_some()
            && !self.busy
    }

    pub(crate) fn should_poll(&self) -> bool {
        self.operation_id.is_some() && (self.status.is_none() || self.is_active())
    }

    pub(crate) fn message(&self) -> String {
        self.error
            .clone()
            .or_else(|| self.notice.clone())
            .or_else(|| {
                self.status
                    .as_ref()
                    .and_then(|status| status.failure.as_ref())
                    .map(|failure| {
                        if failure.recovery.trim().is_empty() {
                            failure.message.clone()
                        } else {
                            format!("{} · {}", failure.message, failure.recovery)
                        }
                    })
            })
            .or_else(|| {
                self.status
                    .as_ref()
                    .map(|status| status.progress.message.clone())
            })
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| "准备开始".to_string())
    }

    pub(crate) fn percent(&self) -> Option<f64> {
        self.status
            .as_ref()
            .and_then(|status| status.progress.percent)
            .map(|percent| percent.clamp(0.0, 1.0))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum GifCaptureStateUi {
    #[default]
    Pending,
    Running,
    Paused,
    Finalizing,
    Finished,
    Cancelled,
    Failed,
}

impl GifCaptureStateUi {
    fn terminal(self) -> bool {
        matches!(self, Self::Finished | Self::Cancelled | Self::Failed)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Pending => "准备中",
            Self::Running => "录制中",
            Self::Paused => "已暂停",
            Self::Finalizing => "正在编码",
            Self::Finished => "已完成",
            Self::Cancelled => "已取消",
            Self::Failed => "失败",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GifCaptureProgressView {
    captured_frames: u64,
    sampled_frames: u64,
    encoded_frames: u64,
    queued_frames: u64,
    dropped_frames: u64,
    missed_frame_intervals: u64,
    encoded_bytes: u64,
    elapsed_ms: u64,
    message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GifCaptureConfigView {
    #[serde(default)]
    fps: u32,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    include_cursor: bool,
    #[serde(default)]
    max_width: u32,
    #[serde(default)]
    max_height: u32,
    #[serde(default)]
    max_bytes: u64,
    #[serde(default)]
    max_frames: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GifCaptureForm {
    pub(crate) fps: u32,
    pub(crate) duration_ms: u64,
    pub(crate) max_width: u32,
    pub(crate) max_height: u32,
    pub(crate) max_bytes: u64,
    pub(crate) max_frames: u32,
}

impl GifCaptureForm {
    pub(crate) fn estimated_frames(&self) -> u64 {
        u64::from(self.fps)
            .saturating_mul(self.duration_ms)
            .saturating_add(999)
            / 1_000
    }

    pub(crate) fn effective_frame_cap(&self) -> u64 {
        self.estimated_frames()
            .min(u64::from(self.max_frames.max(1)))
    }

    pub(crate) fn readable_limits(&self) -> String {
        format!(
            "预计最多 {} 帧（配置上限 {}）· 最大 {}×{} · 体积上限 {}（{} B）",
            self.effective_frame_cap(),
            self.max_frames,
            self.max_width,
            self.max_height,
            format_bytes(self.max_bytes),
            self.max_bytes
        )
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GifCaptureErrorView {
    kind: String,
    code: String,
    message: String,
    retryable: bool,
    recovery: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GifCaptureStatusView {
    operation_id: String,
    state: GifCaptureStateUi,
    #[serde(default)]
    progress: GifCaptureProgressView,
    #[serde(default)]
    cancellable: bool,
    recovery_point: String,
    #[serde(default)]
    config: GifCaptureConfigView,
    #[serde(default)]
    asset: Option<CaptureAsset>,
    #[serde(default)]
    error: Option<GifCaptureErrorView>,
}

#[derive(Clone, Debug)]
pub(crate) struct GifCaptureUiModel {
    target: CaptureOperationTarget,
    pub(crate) operation_id: Option<String>,
    pub(crate) recovery_point: Option<String>,
    pub(crate) status: Option<GifCaptureStatusView>,
    pub(crate) busy: bool,
    countdown_remaining: Option<u64>,
    cleanup_confirmed: bool,
    error: Option<String>,
    notice: Option<String>,
}

impl GifCaptureUiModel {
    pub(crate) fn new(target: CaptureOperationTarget) -> Self {
        Self {
            target,
            operation_id: None,
            recovery_point: None,
            status: None,
            busy: false,
            countdown_remaining: None,
            cleanup_confirmed: false,
            error: None,
            notice: Some("准备开始 GIF 录制".to_string()),
        }
    }

    pub(crate) fn begin_action(&mut self, message: impl Into<String>) {
        self.busy = true;
        self.countdown_remaining = None;
        self.cleanup_confirmed = false;
        self.error = None;
        self.notice = Some(message.into());
    }

    pub(crate) fn finish_action(&mut self) {
        self.busy = false;
        self.notice = None;
    }

    pub(crate) fn finish_action_with_error(&mut self, error: impl Into<String>) {
        self.busy = false;
        self.notice = None;
        self.error = Some(error.into());
    }

    pub(crate) fn apply_operation_error(&mut self, error: CoreOperationError) {
        if error.operation_id.is_some() {
            self.operation_id = error.operation_id;
        }
        if error.recovery_point.is_some() {
            self.recovery_point = error.recovery_point;
        }
        self.finish_action_with_error(error.message);
    }

    pub(crate) fn apply_status_value(&mut self, value: Value) -> Result<(), String> {
        let status: GifCaptureStatusView = serde_json::from_value(value)
            .map_err(|error| format!("无法解析 GIF 录制状态：{error}"))?;
        self.cleanup_confirmed = status.state == GifCaptureStateUi::Finished
            || status.state == GifCaptureStateUi::Failed
            || status.progress.message.contains("removed");
        self.operation_id = Some(status.operation_id.clone());
        self.recovery_point = Some(status.recovery_point.clone());
        self.status = Some(status);
        self.countdown_remaining = None;
        self.error = None;
        self.notice = None;
        Ok(())
    }

    pub(crate) fn begin_countdown(&mut self, seconds: u64) {
        self.countdown_remaining = Some(seconds);
        self.busy = true;
        self.cleanup_confirmed = false;
        self.error = None;
        self.notice = Some(format!(
            "{seconds} 秒后开始录制；倒计时期间可取消，不会漏启后台任务"
        ));
    }

    pub(crate) fn set_countdown_remaining(&mut self, seconds: u64) {
        self.countdown_remaining = Some(seconds);
        self.notice = Some(format!("{seconds} 秒后开始录制；可点取消中止"));
    }

    pub(crate) fn is_counting_down(&self) -> bool {
        self.countdown_remaining.is_some()
    }

    pub(crate) fn countdown_remaining(&self) -> Option<u64> {
        self.countdown_remaining
    }

    pub(crate) fn cancel_countdown(&mut self) {
        self.countdown_remaining = None;
        self.busy = false;
        self.error = None;
        self.notice = Some("已取消倒计时，未启动录制".to_string());
    }

    pub(crate) fn complete_countdown(&mut self) {
        self.countdown_remaining = None;
        self.busy = false;
        self.notice = None;
    }

    pub(crate) fn reset_for_new(&mut self) {
        self.operation_id = None;
        self.recovery_point = None;
        self.status = None;
        self.busy = false;
        self.countdown_remaining = None;
        self.cleanup_confirmed = false;
        self.error = None;
        self.notice = Some("准备开始新的 GIF 录制".to_string());
    }

    pub(crate) fn state(&self) -> Option<GifCaptureStateUi> {
        self.status.as_ref().map(|status| status.state)
    }

    pub(crate) fn is_active(&self) -> bool {
        self.state().is_some_and(|state| !state.terminal())
    }

    pub(crate) fn can_start(&self) -> bool {
        self.operation_id.is_none() && !self.busy && self.countdown_remaining.is_none()
    }

    pub(crate) fn can_pause(&self) -> bool {
        self.state() == Some(GifCaptureStateUi::Running) && !self.busy
    }

    pub(crate) fn can_resume(&self) -> bool {
        self.state() == Some(GifCaptureStateUi::Paused) && !self.busy
    }

    pub(crate) fn can_stop(&self) -> bool {
        matches!(
            self.state(),
            Some(GifCaptureStateUi::Running | GifCaptureStateUi::Paused)
        ) && !self.busy
    }

    pub(crate) fn can_cancel(&self) -> bool {
        if self.countdown_remaining.is_some() {
            return true;
        }
        self.status
            .as_ref()
            .is_some_and(|status| status.cancellable && !status.state.terminal())
            && !self.busy
    }

    pub(crate) fn can_open_asset(&self) -> bool {
        self.status
            .as_ref()
            .and_then(|status| status.asset.as_ref())
            .is_some()
            && !self.busy
    }

    pub(crate) fn can_reset(&self) -> bool {
        self.operation_id.is_some()
            && self.state().is_some_and(GifCaptureStateUi::terminal)
            && !self.busy
    }

    pub(crate) fn should_poll(&self) -> bool {
        self.operation_id.is_some() && (self.status.is_none() || self.is_active())
    }

    pub(crate) fn cleanup_confirmed(&self) -> bool {
        self.cleanup_confirmed
    }

    pub(crate) fn message(&self) -> String {
        self.error
            .clone()
            .or_else(|| self.notice.clone())
            .or_else(|| {
                self.status
                    .as_ref()
                    .and_then(|status| status.error.as_ref())
                    .map(|error| match error.recovery.as_deref() {
                        Some(recovery) if !recovery.trim().is_empty() => {
                            format!("{} · {recovery}", error.message)
                        }
                        _ => error.message.clone(),
                    })
            })
            .or_else(|| {
                self.status
                    .as_ref()
                    .map(|status| status.progress.message.clone())
            })
            .filter(|message| !message.trim().is_empty())
            .unwrap_or_else(|| "准备开始".to_string())
    }

    pub(crate) fn percent(&self) -> Option<f64> {
        let status = self.status.as_ref()?;
        let duration = status.config.duration_ms;
        (duration > 0)
            .then(|| (status.progress.elapsed_ms as f64 / duration as f64).clamp(0.0, 1.0))
    }
}

pub(crate) fn parse_gif_settings(fps: &str, duration_ms: &str) -> Result<(u32, u64), String> {
    let fps = fps
        .trim()
        .parse::<u32>()
        .map_err(|_| "FPS 必须是 1 到 30 的整数".to_string())?;
    if !(1..=GIF_MAX_FPS).contains(&fps) {
        return Err("FPS 必须在 1 到 30 之间".to_string());
    }
    let duration_ms = duration_ms
        .trim()
        .parse::<u64>()
        .map_err(|_| "时长必须是 1 到 30000 的整数毫秒".to_string())?;
    if !(1..=GIF_MAX_DURATION_MS).contains(&duration_ms) {
        return Err("时长必须在 1 到 30000 毫秒之间".to_string());
    }
    Ok((fps, duration_ms))
}

pub(crate) fn parse_gif_capture_settings(
    fps: &str,
    duration_ms: &str,
    max_width: &str,
    max_height: &str,
    max_frames: &str,
    max_bytes: &str,
) -> Result<GifCaptureForm, String> {
    let (fps, duration_ms) = parse_gif_settings(fps, duration_ms)?;
    let max_width = max_width
        .trim()
        .parse::<u32>()
        .map_err(|_| "最大宽度必须是 1 到 4096 的整数".to_string())?;
    let max_height = max_height
        .trim()
        .parse::<u32>()
        .map_err(|_| "最大高度必须是 1 到 4096 的整数".to_string())?;
    if !(1..=GIF_MAX_DIMENSION).contains(&max_width) {
        return Err("最大宽度必须在 1 到 4096 之间".to_string());
    }
    if !(1..=GIF_MAX_DIMENSION).contains(&max_height) {
        return Err("最大高度必须在 1 到 4096 之间".to_string());
    }
    let max_frames = max_frames
        .trim()
        .parse::<u32>()
        .map_err(|_| "最大帧数必须是 1 到 1800 的整数".to_string())?;
    if !(1..=GIF_MAX_FRAMES).contains(&max_frames) {
        return Err("最大帧数必须在 1 到 1800 之间".to_string());
    }
    let max_bytes = max_bytes
        .trim()
        .parse::<u64>()
        .map_err(|_| "最大字节数必须是 1 到 268435456 的整数".to_string())?;
    if !(1..=GIF_MAX_BYTES).contains(&max_bytes) {
        return Err("最大字节数必须在 1 到 268435456 之间".to_string());
    }
    Ok(GifCaptureForm {
        fps,
        duration_ms,
        max_width,
        max_height,
        max_bytes,
        max_frames,
    })
}

fn format_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        let whole = bytes / MIB;
        let fraction = (bytes % MIB) * 10 / MIB;
        if fraction == 0 {
            format!("{whole} MiB")
        } else {
            format!("{whole}.{fraction} MiB")
        }
    } else {
        format!("{bytes} B")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeEdge {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

struct CaptureOverlayWindow {
    core: CoreClient,
    session: CaptureDesktopSession,
    display: DisplayCapture,
    background: Arc<RenderImage>,
    display_windows: Vec<usize>,
    highlighted_window: Option<usize>,
    cursor: Option<AnnotationPoint>,
    busy: bool,
    focus_handle: FocusHandle,
}

impl CaptureOverlayWindow {
    fn new(
        session: CaptureDesktopSession,
        display_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let display = session.displays[display_index].clone();
        let background = render_image_from_rgba((*display.rgba).clone());
        let display_bounds = display.source.display_bounds.unwrap_or(CaptureRect {
            x: 0,
            y: 0,
            width: display.asset.width,
            height: display.asset.height,
        });
        let display_windows = session
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                source
                    .display_bounds
                    .and_then(|bounds| bounds.intersection(display_bounds))
                    .map(|_| index)
            })
            .collect();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        window.set_window_title("Kite 截图");
        let _ = exclude_window_from_capture(window);
        Self {
            core: CoreClient::new(),
            session,
            display,
            background,
            display_windows,
            highlighted_window: None,
            cursor: None,
            busy: false,
            focus_handle,
        }
    }

    fn display_bounds(&self) -> CaptureRect {
        self.display.source.display_bounds.unwrap_or(CaptureRect {
            x: 0,
            y: 0,
            width: self.display.asset.width,
            height: self.display.asset.height,
        })
    }

    fn desktop_bounds(&self) -> CaptureRect {
        desktop_bounds(&self.session.displays).unwrap_or_else(|| self.display_bounds())
    }

    fn image_size(&self) -> (f32, f32) {
        (
            self.display.rgba.width() as f32,
            self.display.rgba.height() as f32,
        )
    }

    fn pointer_to_global(&self, position: Point<Pixels>, window: &Window) -> (i32, i32) {
        let viewport = window.viewport_size();
        let (width, height) = self.image_size();
        pointer_to_global_physical(
            position.x.as_f32(),
            position.y.as_f32(),
            viewport.width.as_f32(),
            viewport.height.as_f32(),
            width as u32,
            height as u32,
            self.display_bounds(),
        )
    }

    fn pointer_to_image(&self, position: Point<Pixels>, window: &Window) -> AnnotationPoint {
        let (x, y) = self.pointer_to_global(position, window);
        let bounds = self.display_bounds();
        let (width, height) = self.image_size();
        AnnotationPoint {
            x: f64::from(x.saturating_sub(bounds.x).clamp(0, bounds.width as i32))
                .clamp(0.0, width as f64),
            y: f64::from(y.saturating_sub(bounds.y).clamp(0, bounds.height as i32))
                .clamp(0.0, height as f64),
        }
    }

    fn global_point(&self, point: AnnotationPoint) -> (i32, i32) {
        let origin = self.display_bounds();
        (
            origin.x.saturating_add(point.x.round() as i32),
            origin.y.saturating_add(point.y.round() as i32),
        )
    }

    fn selection(&self) -> Option<CaptureRect> {
        self.session
            .interaction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .selection
    }

    fn hover_window_at(&self, point: AnnotationPoint) -> Option<usize> {
        let (x, y) = self.global_point(point);
        self.display_windows.iter().copied().find(|index| {
            self.session
                .windows
                .get(*index)
                .and_then(|source| source.display_bounds)
                .is_some_and(|bounds| bounds.contains(x, y))
        })
    }

    fn cycle_window(&mut self) {
        if self.display_windows.is_empty() {
            self.highlighted_window = None;
            return;
        }
        self.highlighted_window = Some(match self.highlighted_window {
            Some(current) => {
                let position = self
                    .display_windows
                    .iter()
                    .position(|index| *index == current)
                    .unwrap_or(0);
                self.display_windows[(position + 1) % self.display_windows.len()]
            }
            None => self.display_windows[0],
        });
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || event.button != MouseButton::Left {
            return;
        }
        let point = self.pointer_to_image(event.position, window);
        self.cursor = Some(point);
        let (x, y) = self.pointer_to_global(event.position, window);
        let mut interaction = self
            .session
            .interaction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match interaction.selection {
            Some(selection) if hit_selection_edge(selection, x, y, HANDLE_HIT_RADIUS).is_some() => {
                interaction.drag = Some(DragState::Resize {
                    origin: selection,
                    edge: hit_selection_edge(selection, x, y, HANDLE_HIT_RADIUS)
                        .expect("selection edge was checked"),
                });
            }
            Some(selection) if selection.contains(x, y) => {
                interaction.drag = Some(DragState::Move {
                    origin: selection,
                    start_x: x,
                    start_y: y,
                });
            }
            _ => {
                interaction.selection = Some(CaptureRect {
                    x,
                    y,
                    width: 0,
                    height: 0,
                });
                interaction.drag = Some(DragState::Create {
                    anchor_x: x,
                    anchor_y: y,
                });
            }
        }
        drop(interaction);
        notify_overlays(cx);
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let point = self.pointer_to_image(event.position, window);
        self.cursor = Some(point);
        if self.busy {
            return;
        }
        let (x, y) = self.pointer_to_global(event.position, window);
        let desktop = self.desktop_bounds();
        let mut interaction = self
            .session
            .interaction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match interaction.drag.clone() {
            Some(DragState::Create { anchor_x, anchor_y }) => {
                interaction.selection = Some(normalized_selection_in_bounds(
                    anchor_x, anchor_y, x, y, desktop,
                ));
            }
            Some(DragState::Move {
                origin,
                start_x,
                start_y,
            }) => {
                interaction.selection = Some(move_selection(
                    origin,
                    x.saturating_sub(start_x),
                    y.saturating_sub(start_y),
                    desktop,
                ));
            }
            Some(DragState::Resize { origin, edge }) => {
                interaction.selection = Some(resize_selection(origin, edge, x, y, desktop));
            }
            None => {}
        }
        let hover = interaction.drag.is_none();
        drop(interaction);
        if hover {
            self.highlighted_window = self.hover_window_at(point);
        }
        notify_overlays(cx);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let mut interaction = self
            .session
            .interaction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        interaction.drag = None;
        if interaction
            .selection
            .is_some_and(|selection| selection.width < 2 || selection.height < 2)
        {
            interaction.selection = None;
        }
        let commit_window = interaction.selection.is_none() && self.highlighted_window.is_some();
        drop(interaction);
        notify_overlays(cx);
        if commit_window {
            self.commit(false, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.is_held || self.busy {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => close_overlays(cx),
            "tab" => {
                self.session
                    .interaction
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .selection = None;
                self.cycle_window();
                notify_overlays(cx);
            }
            "enter" => self.commit(true, cx),
            _ => {}
        }
    }

    fn select_full_display(&mut self, cx: &mut Context<Self>) {
        self.highlighted_window = None;
        self.session
            .interaction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .selection = Some(self.display_bounds());
        notify_overlays(cx);
    }

    fn operation_target(&self) -> CaptureOperationTarget {
        if let Some(target) = self
            .selection()
            .filter(|rect| rect.width > 1 && rect.height > 1)
            .and_then(|selection| selection_operation_target(&self.session.displays, selection))
        {
            return target;
        }
        if let Some(source) = self
            .highlighted_window
            .and_then(|index| self.session.windows.get(index))
        {
            return CaptureOperationTarget {
                source_id: source.id.clone(),
                region: None,
                label: format!("窗口 · {}", source.name),
            };
        }
        CaptureOperationTarget {
            source_id: self.display.source.id.clone(),
            region: None,
            label: format!("完整显示器 · {}", self.display.source.name),
        }
    }

    fn open_long_capture(&mut self, cx: &mut Context<Self>) {
        let target = self.operation_target();
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                close_overlays(cx);
                if let Err(error) = open_long_capture_window(target, cx) {
                    show_capture_error(cx, error);
                }
            });
        })
        .detach();
    }

    fn open_gif_capture(&mut self, cx: &mut Context<Self>) {
        let target = self.operation_target();
        if target.source_id == "region:virtual-desktop" {
            show_capture_error(
                cx,
                "跨显示器 GIF 录制暂不支持，请选择单个显示器或窗口。".to_string(),
            );
            return;
        }
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                close_overlays(cx);
                if let Err(error) = open_gif_capture_window(target, cx) {
                    show_capture_error(cx, error);
                }
            });
        })
        .detach();
    }

    fn commit(&mut self, copy_after_open: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let full = CaptureRect {
            x: 0,
            y: 0,
            width: self.display.asset.width,
            height: self.display.asset.height,
        };
        let selection = self
            .selection()
            .filter(|rect| rect.width > 1 && rect.height > 1);
        let native_window_source = if selection.is_none() {
            self.highlighted_window
                .and_then(|index| self.session.windows.get(index))
                .filter(|source| source.kind == CaptureSourceKind::Window)
                .cloned()
        } else {
            None
        };
        let crop = selection.unwrap_or(full);
        let target = self.operation_target();
        self.busy = true;
        cx.notify();
        let core = self.core.clone();
        let asset = self.display.asset.clone();
        let displays = self.session.displays.clone();
        let window_source_id = native_window_source.map(|source| source.id);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let asset = if let Some(source_id) = window_source_id {
                        capture_window_asset(&core, &source_id)
                    } else if selection.is_some() {
                        capture_selection_asset(&core, &displays, crop)
                    } else {
                        crop_capture_asset(&core, asset, crop, full)
                    };
                    if let Ok(asset) = &asset {
                        let _ = record_capture_history(&core, asset);
                    }
                    asset
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(asset) => {
                        close_overlays(cx);
                        if let Err(error) =
                            open_capture_editor(asset, copy_after_open, Some(target), cx)
                        {
                            show_capture_error(cx, error);
                        }
                    }
                    Err(error) => show_capture_error(cx, error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
pub(crate) fn window_capture_arguments(source_id: &str) -> Value {
    json!({
        "sourceId": source_id,
        "includeCursor": false,
        "delayMs": 0,
    })
}

fn record_capture_history(core: &CoreClient, asset: &CaptureAsset) -> Result<(), String> {
    core.invoke(
        "capture.history",
        json!({
            "action": "push",
            "entry": {
                "entryId": asset.asset_id,
                "asset": asset,
                "document": null,
                "outputPaths": [],
                "pinned": false,
                "createdAtUnixMs": asset.captured_at_unix_ms,
            },
        }),
    )
    .map(|_| ())
    .map_err(core_error_message)
}

fn capture_window_asset(core: &CoreClient, source_id: &str) -> Result<CaptureAsset, String> {
    let result = core
        .invoke("capture.image", window_capture_arguments(source_id))
        .map_err(core_error_message)?;
    serde_json::from_value(
        result
            .data
            .get("asset")
            .cloned()
            .ok_or_else(|| "capture.image 未返回窗口截图资源".to_string())?,
    )
    .map_err(|error| format!("无法解析窗口截图资源：{error}"))
}
fn crop_capture_asset(
    core: &CoreClient,
    asset: CaptureAsset,
    crop: CaptureRect,
    full: CaptureRect,
) -> Result<CaptureAsset, String> {
    if crop == full {
        return Ok(asset);
    }
    let mut document = AnnotationDocument::new(asset.asset_id.clone(), asset.width, asset.height);
    document
        .push(
            AnnotationOperation::new("capture-crop", AnnotationOperationKind::Crop).with_rect(
                AnnotationRect {
                    x: crop.x as f64,
                    y: crop.y as f64,
                    width: crop.width as f64,
                    height: crop.height as f64,
                },
            ),
        )
        .map_err(|error| format!("无法创建裁剪标注：{error}"))?;
    let result = core
        .invoke(
            "annotation.apply",
            json!({
                "assetPath": asset.temp_path,
                "document": document,
                "format": "png",
            }),
        )
        .map_err(core_error_message)?;
    serde_json::from_value(
        result
            .data
            .get("asset")
            .cloned()
            .ok_or_else(|| "annotation.apply 未返回截图资源".to_string())?,
    )
    .map_err(|error| format!("无法解析裁剪资源：{error}"))
}

fn capture_selection_asset(
    core: &CoreClient,
    displays: &[DisplayCapture],
    selection: CaptureRect,
) -> Result<CaptureAsset, String> {
    match selection_display_hits(displays, selection).as_slice() {
        [hit] => {
            let display = displays
                .get(hit.display_index)
                .ok_or_else(|| "选区显示器不存在".to_string())?;
            crop_capture_asset(
                core,
                display.asset.clone(),
                hit.local,
                CaptureRect {
                    x: 0,
                    y: 0,
                    width: display.asset.width,
                    height: display.asset.height,
                },
            )
        }
        [] => Err("选区没有覆盖任何显示器".to_string()),
        _ => {
            let image = composite_frozen_selection(
                selection,
                displays
                    .iter()
                    .map(|display| (display_bounds(display), Arc::clone(&display.rgba))),
            )?;
            let mut bytes = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .map_err(|error| format!("无法编码跨显示器截图：{error}"))?;
            persist_temp_image(
                bytes.get_ref(),
                "png",
                CaptureSource {
                    kind: CaptureSourceKind::Region,
                    id: Some("region:virtual-desktop".to_string()),
                    display_name: Some("Virtual desktop selection".to_string()),
                },
                1.0,
            )
            .map_err(|error| format!("无法保存跨显示器截图：{error}"))
        }
    }
}

fn selection_operation_target(
    displays: &[DisplayCapture],
    selection: CaptureRect,
) -> Option<CaptureOperationTarget> {
    let hits = selection_display_hits(displays, selection);
    match hits.as_slice() {
        [hit] => {
            let display = displays.get(hit.display_index)?;
            Some(CaptureOperationTarget {
                source_id: display.source.id.clone(),
                region: Some(hit.local),
                label: format!("当前选区 · {} × {} 像素", selection.width, selection.height),
            })
        }
        [] => None,
        _ => Some(CaptureOperationTarget {
            source_id: "region:virtual-desktop".to_string(),
            region: Some(selection),
            label: format!(
                "跨显示器选区 · {} × {} 像素 · {} 块屏幕",
                selection.width,
                selection.height,
                hits.len()
            ),
        }),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DisplaySelectionHit {
    display_index: usize,
    local: CaptureRect,
}

fn selection_display_hits(
    displays: &[DisplayCapture],
    selection: CaptureRect,
) -> Vec<DisplaySelectionHit> {
    displays
        .iter()
        .enumerate()
        .filter_map(|(display_index, display)| {
            let bounds = display_bounds(display);
            let global = selection.intersection(bounds)?;
            Some(DisplaySelectionHit {
                display_index,
                local: CaptureRect {
                    x: global.x.saturating_sub(bounds.x),
                    y: global.y.saturating_sub(bounds.y),
                    width: global.width,
                    height: global.height,
                },
            })
        })
        .collect()
}

fn display_bounds(display: &DisplayCapture) -> CaptureRect {
    display.source.display_bounds.unwrap_or(CaptureRect {
        x: 0,
        y: 0,
        width: display.asset.width,
        height: display.asset.height,
    })
}

fn desktop_bounds(displays: &[DisplayCapture]) -> Option<CaptureRect> {
    let mut left = i64::MAX;
    let mut top = i64::MAX;
    let mut right = i64::MIN;
    let mut bottom = i64::MIN;
    for display in displays {
        let bounds = display_bounds(display);
        left = left.min(i64::from(bounds.x));
        top = top.min(i64::from(bounds.y));
        right = right.max(i64::from(bounds.x) + i64::from(bounds.width));
        bottom = bottom.max(i64::from(bounds.y) + i64::from(bounds.height));
    }
    let width = right.checked_sub(left)?;
    let height = bottom.checked_sub(top)?;
    (width > 0 && height > 0 && width <= i64::from(u32::MAX) && height <= i64::from(u32::MAX))
        .then_some(CaptureRect {
            x: left as i32,
            y: top as i32,
            width: width as u32,
            height: height as u32,
        })
}

fn pointer_to_global_physical(
    local_x: f32,
    local_y: f32,
    viewport_width: f32,
    viewport_height: f32,
    image_width: u32,
    image_height: u32,
    display_bounds: CaptureRect,
) -> (i32, i32) {
    if !local_x.is_finite()
        || !local_y.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
    {
        return (display_bounds.x, display_bounds.y);
    }
    let image_x = local_x / viewport_width * image_width as f32;
    let image_y = local_y / viewport_height * image_height as f32;
    (
        display_bounds.x.saturating_add(image_x.round() as i32),
        display_bounds.y.saturating_add(image_y.round() as i32),
    )
}

fn normalized_selection_in_bounds(
    start_x: i32,
    start_y: i32,
    end_x: i32,
    end_y: i32,
    bounds: CaptureRect,
) -> CaptureRect {
    let left = start_x.min(end_x).clamp(bounds.x, bounds.right());
    let top = start_y.min(end_y).clamp(bounds.y, bounds.bottom());
    let right = start_x.max(end_x).clamp(bounds.x, bounds.right());
    let bottom = start_y.max(end_y).clamp(bounds.y, bounds.bottom());
    CaptureRect {
        x: left,
        y: top,
        width: right.saturating_sub(left) as u32,
        height: bottom.saturating_sub(top) as u32,
    }
}

fn hit_selection_edge(rect: CaptureRect, x: i32, y: i32, radius: f32) -> Option<ResizeEdge> {
    let radius = radius.round() as i32;
    let left = (x - rect.x).abs() <= radius;
    let right = (x - rect.right()).abs() <= radius;
    let top = (y - rect.y).abs() <= radius;
    let bottom = (y - rect.bottom()).abs() <= radius;
    let within_x = x >= rect.x - radius && x <= rect.right() + radius;
    let within_y = y >= rect.y - radius && y <= rect.bottom() + radius;
    match (left && top, right && top, left && bottom, right && bottom) {
        (true, _, _, _) => Some(ResizeEdge::TopLeft),
        (_, true, _, _) => Some(ResizeEdge::TopRight),
        (_, _, true, _) => Some(ResizeEdge::BottomLeft),
        (_, _, _, true) => Some(ResizeEdge::BottomRight),
        _ if left && within_y => Some(ResizeEdge::Left),
        _ if right && within_y => Some(ResizeEdge::Right),
        _ if top && within_x => Some(ResizeEdge::Top),
        _ if bottom && within_x => Some(ResizeEdge::Bottom),
        _ => None,
    }
}

fn move_selection(rect: CaptureRect, dx: i32, dy: i32, bounds: CaptureRect) -> CaptureRect {
    let max_x = bounds.right().saturating_sub(rect.width as i32);
    let max_y = bounds.bottom().saturating_sub(rect.height as i32);
    CaptureRect {
        x: rect
            .x
            .saturating_add(dx)
            .clamp(bounds.x, max_x.max(bounds.x)),
        y: rect
            .y
            .saturating_add(dy)
            .clamp(bounds.y, max_y.max(bounds.y)),
        ..rect
    }
}

fn resize_selection(
    rect: CaptureRect,
    edge: ResizeEdge,
    x: i32,
    y: i32,
    bounds: CaptureRect,
) -> CaptureRect {
    let mut left = rect.x;
    let mut top = rect.y;
    let mut right = rect.right();
    let mut bottom = rect.bottom();
    match edge {
        ResizeEdge::Top => top = y,
        ResizeEdge::Bottom => bottom = y,
        ResizeEdge::Left => left = x,
        ResizeEdge::Right => right = x,
        ResizeEdge::TopLeft => {
            left = x;
            top = y;
        }
        ResizeEdge::TopRight => {
            right = x;
            top = y;
        }
        ResizeEdge::BottomLeft => {
            left = x;
            bottom = y;
        }
        ResizeEdge::BottomRight => {
            right = x;
            bottom = y;
        }
    }
    normalized_selection_in_bounds(
        left.clamp(bounds.x, bounds.right()),
        top.clamp(bounds.y, bounds.bottom()),
        right.clamp(bounds.x, bounds.right()),
        bottom.clamp(bounds.y, bounds.bottom()),
        bounds,
    )
}

fn composite_frozen_selection(
    selection: CaptureRect,
    regions: impl IntoIterator<Item = (CaptureRect, Arc<RgbaImage>)>,
) -> Result<RgbaImage, String> {
    if selection.width == 0 || selection.height == 0 {
        return Err("选区尺寸为空".to_string());
    }
    let mut output =
        RgbaImage::from_pixel(selection.width, selection.height, image::Rgba([0, 0, 0, 0]));
    let mut covered = false;
    for (bounds, image) in regions {
        if image.width() != bounds.width || image.height() != bounds.height {
            return Err(format!(
                "显示器截图尺寸 {}x{} 与边界 {}x{} 不一致",
                image.width(),
                image.height(),
                bounds.width,
                bounds.height
            ));
        }
        let Some(clip) = selection.intersection(bounds) else {
            continue;
        };
        let source_x = clip.x.saturating_sub(bounds.x) as u32;
        let source_y = clip.y.saturating_sub(bounds.y) as u32;
        let tile =
            image::imageops::crop_imm(image.as_ref(), source_x, source_y, clip.width, clip.height)
                .to_image();
        let destination_x = i64::from(clip.x.saturating_sub(selection.x) as u32);
        let destination_y = i64::from(clip.y.saturating_sub(selection.y) as u32);
        image::imageops::replace(&mut output, &tile, destination_x, destination_y);
        covered = true;
    }
    if !covered {
        return Err("选区没有覆盖任何显示器".to_string());
    }
    Ok(output)
}

fn render_image_from_rgba(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    preview_render_image(PreviewImageData {
        width: image.width(),
        height: image.height(),
        bgra: image.into_raw(),
    })
}

impl Focusable for CaptureOverlayWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CaptureOverlayWindow {
    fn render_info_panel(&self, cx: &App) -> AnyElement {
        let (x, y) = self
            .cursor
            .map(|point| self.global_point(point))
            .unwrap_or((0, 0));
        let size = self
            .selection()
            .map(|rect| format!("{} × {}", rect.width, rect.height))
            .or_else(|| {
                self.highlighted_window.and_then(|index| {
                    self.session
                        .windows
                        .get(index)
                        .and_then(|source| source.display_bounds)
                        .map(|bounds| format!("{} × {}", bounds.width, bounds.height))
                })
            })
            .unwrap_or_else(|| "拖动框选 · Tab 选择窗口 · Enter 复制".to_string());
        let color = self.cursor.map(|point| {
            let x = (point.x.round() as u32).min(self.display.rgba.width().saturating_sub(1));
            let y = (point.y.round() as u32).min(self.display.rgba.height().saturating_sub(1));
            let pixel = self.display.rgba.get_pixel(x, y);
            format!("#{:02x}{:02x}{:02x}", pixel[0], pixel[1], pixel[2])
        });
        h_flex()
            .absolute()
            .top(px(18.))
            .left(px(18.))
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgba(0x101418e6))
            .border_1()
            .border_color(rgba(0xffffff30))
            .text_xs()
            .text_color(rgb(0xf4f4f5))
            .child(format!("{x}, {y}"))
            .child(size)
            .when_some(color, |this, color| this.child(div().child(color)))
            .when(self.busy, |this| this.child("正在生成截图…"))
            .when_some(
                self.highlighted_window
                    .and_then(|index| self.session.windows.get(index)),
                |this, source| {
                    this.child(
                        div()
                            .max_w(px(420.))
                            .truncate()
                            .text_color(cx.theme().primary)
                            .child(source.name.clone()),
                    )
                },
            )
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .absolute()
            .bottom(px(24.))
            .left_0()
            .w_full()
            .justify_center()
            .child(
                h_flex()
                    .gap_1()
                    .p_1()
                    .rounded_lg()
                    .bg(rgba(0x181b20f2))
                    .border_1()
                    .border_color(rgba(0xffffff28))
                    .child(
                        Button::new("capture-edit")
                            .small()
                            .primary()
                            .label("编辑")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.commit(false, cx)),
                            ),
                    )
                    .child(
                        Button::new("capture-copy").small().label("复制").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.commit(true, cx)),
                        ),
                    )
                    .child(
                        Button::new("capture-window")
                            .small()
                            .outline()
                            .label("窗口")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.session
                                    .interaction
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .selection = None;
                                this.cycle_window();
                                notify_overlays(cx);
                            })),
                    )
                    .child(
                        Button::new("capture-fullscreen")
                            .small()
                            .outline()
                            .label("全屏")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_full_display(cx);
                                this.commit(false, cx);
                            })),
                    )
                    .child(
                        Button::new("capture-long")
                            .small()
                            .outline()
                            .label("长截图")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.open_long_capture(cx)
                            })),
                    )
                    .child(
                        Button::new("capture-gif")
                            .small()
                            .outline()
                            .label("GIF")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.open_gif_capture(cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("capture-cancel")
                            .small()
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| close_overlays(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let image_width = self.display.asset.width as f32;
        let image_height = self.display.asset.height as f32;
        let display_bounds = self.display_bounds();
        let selection = self.selection();
        let local_selection = selection.and_then(|rect| {
            rect.intersection(display_bounds).map(|clip| CaptureRect {
                x: clip.x.saturating_sub(display_bounds.x),
                y: clip.y.saturating_sub(display_bounds.y),
                width: clip.width,
                height: clip.height,
            })
        });
        let highlighted = self
            .highlighted_window
            .and_then(|index| self.session.windows.get(index))
            .and_then(|source| source.display_bounds)
            .and_then(|bounds| bounds.intersection(display_bounds))
            .map(|bounds| CaptureRect {
                x: bounds.x.saturating_sub(display_bounds.x),
                y: bounds.y.saturating_sub(display_bounds.y),
                width: bounds.width,
                height: bounds.height,
            });
        let cursor = self.cursor;
        let background = self.background.clone();
        let view = cx.entity();
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                // The fluent on_mouse_move/on_mouse_up handlers are hitbox-gated and stop
                // firing once a captured drag leaves this window. Register raw listeners
                // during paint so the originating overlay can continue tracking the drag
                // across the virtual desktop until mouse-up.
                let move_view = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    move_view.update(cx, |this, cx| {
                        this.on_mouse_move(event, window, cx);
                    });
                });
                let up_view = view.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    up_view.update(cx, |this, cx| {
                        this.on_mouse_up(event, window, cx);
                    });
                });
                let selection_bounds = local_selection
                    .map(|rect| image_rect_to_bounds(rect, bounds, image_width, image_height));
                let local_highlight = highlighted
                    .map(|rect| image_rect_to_bounds(rect, bounds, image_width, image_height));
                if let Some(selection_bounds) = selection_bounds {
                    paint_dimmed_outside(bounds, selection_bounds, window);
                    window.paint_quad(quad(
                        selection_bounds,
                        Corners::default(),
                        transparent_black(),
                        px(2.),
                        rgba(0x3b82f6ff),
                        BorderStyle::default(),
                    ));
                    if let Some(selection) = selection {
                        paint_selection_handles(
                            selection,
                            display_bounds,
                            bounds,
                            image_width,
                            image_height,
                            window,
                        );
                    }
                } else {
                    window.paint_quad(fill(bounds, rgba(0x00000066)));
                }
                if let Some(highlight) = local_highlight {
                    window.paint_quad(quad(
                        highlight,
                        Corners::default(),
                        rgba(0x3b82f622),
                        px(2.),
                        rgba(0x60a5faff),
                        BorderStyle::default(),
                    ));
                }
                if let Some(cursor) = cursor {
                    let cursor_bounds = image_rect_to_bounds(
                        CaptureRect {
                            x: cursor.x.round() as i32,
                            y: cursor.y.round() as i32,
                            width: 1,
                            height: 1,
                        },
                        bounds,
                        image_width,
                        image_height,
                    );
                    paint_magnifier(
                        bounds,
                        cursor_bounds.origin,
                        background.clone(),
                        image_width,
                        image_height,
                        window,
                    );
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

impl Render for CaptureOverlayWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x0b0d10))
            .track_focus(&self.focus_handle)
            .key_context("KiteCaptureOverlay")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(
                img(self.background.clone())
                    .id("capture-overlay-background")
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .child(self.render_canvas(cx))
            .child(self.render_info_panel(cx))
            .child(self.render_toolbar(cx))
    }
}

fn image_rect_to_bounds(
    rect: CaptureRect,
    canvas: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(canvas.origin.x.as_f32() + rect.x as f32 / image_width * canvas.size.width.as_f32()),
            px(canvas.origin.y.as_f32()
                + rect.y as f32 / image_height * canvas.size.height.as_f32()),
        ),
        size: size(
            px(rect.width as f32 / image_width * canvas.size.width.as_f32()),
            px(rect.height as f32 / image_height * canvas.size.height.as_f32()),
        ),
    }
}

fn paint_dimmed_outside(canvas: Bounds<Pixels>, selection: Bounds<Pixels>, window: &mut Window) {
    let color = rgba(0x0000007a);
    let top_height = (selection.origin.y.as_f32() - canvas.origin.y.as_f32()).max(0.0);
    let bottom_top = selection.origin.y.as_f32() + selection.size.height.as_f32();
    let bottom_height =
        (canvas.origin.y.as_f32() + canvas.size.height.as_f32() - bottom_top).max(0.0);
    let left_width = (selection.origin.x.as_f32() - canvas.origin.x.as_f32()).max(0.0);
    let right_left = selection.origin.x.as_f32() + selection.size.width.as_f32();
    let right_width = (canvas.origin.x.as_f32() + canvas.size.width.as_f32() - right_left).max(0.0);
    if top_height > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: canvas.origin,
                size: size(canvas.size.width, px(top_height)),
            },
            color,
        ));
    }
    if bottom_height > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(canvas.origin.x, px(bottom_top)),
                size: size(canvas.size.width, px(bottom_height)),
            },
            color,
        ));
    }
    if left_width > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(canvas.origin.x, selection.origin.y),
                size: size(px(left_width), selection.size.height),
            },
            color,
        ));
    }
    if right_width > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(right_left), selection.origin.y),
                size: size(px(right_width), selection.size.height),
            },
            color,
        ));
    }
}

fn paint_selection_handles(
    selection: CaptureRect,
    display_bounds: CaptureRect,
    canvas: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
    window: &mut Window,
) {
    const SIZE: f32 = 7.0;
    let left = selection.x as f32;
    let top = selection.y as f32;
    let right = selection.right() as f32;
    let bottom = selection.bottom() as f32;
    let center_x = left + (right - left) / 2.0;
    let center_y = top + (bottom - top) / 2.0;
    let points = [
        (left, top),
        (right, top),
        (left, bottom),
        (right, bottom),
        (center_x, top),
        (center_x, bottom),
        (left, center_y),
        (right, center_y),
    ];
    for (x, y) in points {
        if x < display_bounds.x as f32
            || x > display_bounds.right() as f32
            || y < display_bounds.y as f32
            || y > display_bounds.bottom() as f32
        {
            continue;
        }
        let local_x = x - display_bounds.x as f32;
        let local_y = y - display_bounds.y as f32;
        let canvas_x =
            canvas.origin.x.as_f32() + local_x / image_width.max(1.0) * canvas.size.width.as_f32();
        let canvas_y = canvas.origin.y.as_f32()
            + local_y / image_height.max(1.0) * canvas.size.height.as_f32();
        window.paint_quad(fill(
            Bounds {
                origin: point(px(canvas_x - SIZE / 2.0), px(canvas_y - SIZE / 2.0)),
                size: size(px(SIZE), px(SIZE)),
            },
            rgb(0xffffff),
        ));
    }
}

fn paint_magnifier(
    canvas: Bounds<Pixels>,
    cursor: Point<Pixels>,
    image: Arc<RenderImage>,
    image_width: f32,
    image_height: f32,
    window: &mut Window,
) {
    const WIDTH: f32 = 154.0;
    const HEIGHT: f32 = 104.0;
    const ZOOM: f32 = 6.0;
    let mut x = cursor.x.as_f32() + 18.0;
    let mut y = cursor.y.as_f32() + 18.0;
    if x + WIDTH > canvas.origin.x.as_f32() + canvas.size.width.as_f32() {
        x = cursor.x.as_f32() - WIDTH - 18.0;
    }
    if y + HEIGHT > canvas.origin.y.as_f32() + canvas.size.height.as_f32() {
        y = cursor.y.as_f32() - HEIGHT - 18.0;
    }
    let mag_bounds = Bounds {
        origin: point(px(x), px(y)),
        size: size(px(WIDTH), px(HEIGHT)),
    };
    let image_bounds = Bounds {
        origin: point(
            px(x + WIDTH / 2.0 - cursor.x.as_f32() * ZOOM),
            px(y + HEIGHT / 2.0 - cursor.y.as_f32() * ZOOM),
        ),
        size: size(px(image_width * ZOOM), px(image_height * ZOOM)),
    };
    let _ = window.paint_image(
        mag_bounds,
        image_bounds,
        Corners::default(),
        image,
        0,
        false,
    );
    window.paint_quad(quad(
        mag_bounds,
        Corners::default(),
        transparent_black(),
        px(2.),
        rgb(0xffffff),
        BorderStyle::default(),
    ));
    let center_x = x + WIDTH / 2.0;
    let center_y = y + HEIGHT / 2.0;
    window.paint_quad(fill(
        Bounds {
            origin: point(px(center_x), px(y)),
            size: size(px(1.), px(HEIGHT)),
        },
        rgba(0xff4d4dcc),
    ));
    window.paint_quad(fill(
        Bounds {
            origin: point(px(x), px(center_y)),
            size: size(px(WIDTH), px(1.)),
        },
        rgba(0xff4d4dcc),
    ));
}

fn open_capture_editor(
    asset: CaptureAsset,
    copy_on_open: bool,
    operation_target: Option<CaptureOperationTarget>,
    cx: &mut App,
) -> Result<(), String> {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kite 截图编辑器".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(1080.), px(780.)), cx)),
        window_min_size: Some(size(px(720.), px(520.))),
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            CaptureEditorWindow::new(
                asset.clone(),
                copy_on_open,
                operation_target.clone(),
                window,
                cx,
            )
        })
    })
    .map_err(|error| format!("无法打开截图编辑器：{error}"))?;
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorTool {
    Crop,
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Highlight,
    Text,
    Number,
    Mosaic,
    Blur,
    Ocr,
}

impl EditorTool {
    const ALL: [Self; 12] = [
        Self::Crop,
        Self::Rect,
        Self::Ellipse,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Highlight,
        Self::Text,
        Self::Number,
        Self::Mosaic,
        Self::Blur,
        Self::Ocr,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Crop => "裁剪",
            Self::Rect => "矩形",
            Self::Ellipse => "椭圆",
            Self::Arrow => "箭头",
            Self::Line => "直线",
            Self::Pen => "画笔",
            Self::Highlight => "高亮",
            Self::Text => "文字",
            Self::Number => "序号",
            Self::Mosaic => "马赛克",
            Self::Blur => "模糊",
            Self::Ocr => "OCR选区",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorShortcut {
    Undo,
    Redo,
    Copy,
    Save,
}

fn editor_shortcut(key: &str, modifiers: Modifiers) -> Option<EditorShortcut> {
    if !modifiers.secondary() || modifiers.alt || modifiers.function {
        return None;
    }
    match (key.to_ascii_lowercase().as_str(), modifiers.shift) {
        ("z", false) => Some(EditorShortcut::Undo),
        ("z", true) | ("y", false) => Some(EditorShortcut::Redo),
        ("c", false) => Some(EditorShortcut::Copy),
        ("s", false) => Some(EditorShortcut::Save),
        _ => None,
    }
}

fn rect_tool_kind(tool: EditorTool) -> Option<AnnotationOperationKind> {
    match tool {
        EditorTool::Crop => Some(AnnotationOperationKind::Crop),
        EditorTool::Rect => Some(AnnotationOperationKind::Rect),
        EditorTool::Ellipse => Some(AnnotationOperationKind::Ellipse),
        EditorTool::Mosaic => Some(AnnotationOperationKind::Mosaic),
        EditorTool::Blur => Some(AnnotationOperationKind::Blur),
        _ => None,
    }
}

fn path_tool_kind(tool: EditorTool) -> Option<AnnotationOperationKind> {
    match tool {
        EditorTool::Arrow => Some(AnnotationOperationKind::Arrow),
        EditorTool::Line => Some(AnnotationOperationKind::Line),
        EditorTool::Pen => Some(AnnotationOperationKind::Pen),
        EditorTool::Highlight => Some(AnnotationOperationKind::Highlight),
        _ => None,
    }
}

fn rect_annotation_operation(
    tool: EditorTool,
    rect: AnnotationRect,
    style: AnnotationStyle,
) -> Option<AnnotationOperation> {
    let kind = rect_tool_kind(tool)?;
    if !annotation_rect_positive(rect) {
        return None;
    }
    let mut operation = AnnotationOperation::new(annotation_id("shape"), kind).with_rect(rect);
    operation.style = style;
    match kind {
        AnnotationOperationKind::Mosaic => operation.block_size = Some(12),
        AnnotationOperationKind::Blur => operation.blur_radius = Some(16),
        _ => {}
    }
    Some(operation)
}

fn path_annotation_operation(
    tool: EditorTool,
    points: Vec<AnnotationPoint>,
    mut style: AnnotationStyle,
) -> Option<AnnotationOperation> {
    let kind = path_tool_kind(tool)?;
    if points.len() < 2 {
        return None;
    }
    if kind == AnnotationOperationKind::Highlight {
        style.stroke_width = style.stroke_width.max(8.0);
        style.opacity = style.opacity.min(0.45);
    }
    let mut operation = AnnotationOperation::new(annotation_id("path"), kind).with_points(points);
    operation.style = style;
    Some(operation)
}

fn click_annotation_operation(
    tool: EditorTool,
    point: AnnotationPoint,
    text: &str,
    style: AnnotationStyle,
    next_number: u32,
) -> Option<AnnotationOperation> {
    let (kind, text, font_size) = match tool {
        EditorTool::Text => {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            (AnnotationOperationKind::Text, Some(text), 24.0)
        }
        EditorTool::Number => (AnnotationOperationKind::Number, None, 30.0),
        _ => return None,
    };
    let mut operation = AnnotationOperation::new(annotation_id("anchor"), kind)
        .with_points([point])
        .with_font_size(font_size);
    if let Some(text) = text {
        operation.text = Some(text.to_string());
    }
    if kind == AnnotationOperationKind::Number {
        operation.number = Some(next_number.max(1));
    }
    operation.style = style;
    Some(operation)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinSessionView {
    session_id: String,
    asset: CaptureAsset,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    #[serde(default = "default_pin_opacity")]
    opacity: f64,
    #[serde(default)]
    layer: i32,
}

fn default_pin_opacity() -> f64 {
    1.0
}

fn pin_window_opacity(opacity: f64) -> f32 {
    if opacity.is_finite() {
        opacity.clamp(0.0, 1.0) as f32
    } else {
        1.0
    }
}

fn pin_layer_label(layer: i32, opacity: f64) -> String {
    format!(
        "贴图 · 层级 {layer} · 不透明度 {:.0}%",
        f64::from(pin_window_opacity(opacity)) * 100.0
    )
}

fn sort_pin_restore_entries<T>(entries: &mut [T], layer: impl Fn(&T) -> i32) {
    entries.sort_by_key(layer);
}

#[derive(Clone)]
struct CaptureFileDrag {
    path: PathBuf,
    label: SharedString,
}

struct CaptureFileDragPreview {
    label: SharedString,
    position: Point<Pixels>,
}

impl Render for CaptureFileDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.position.x - px(72.))
            .pt(self.position.y - px(18.))
            .child(
                h_flex()
                    .h(px(36.))
                    .max_w(px(200.))
                    .gap_2()
                    .px_3()
                    .items_center()
                    .rounded_md()
                    .bg(cx.theme().accent)
                    .text_sm()
                    .text_color(cx.theme().accent_foreground)
                    .shadow_md()
                    .child(Icon::new(IconName::Image).size_4())
                    .child(div().min_w_0().truncate().child(self.label.clone())),
            )
    }
}

struct CaptureEditorWindow {
    core: CoreClient,
    asset: CaptureAsset,
    document: AnnotationDocument,
    rendered_asset: CaptureAsset,
    render_image: Arc<RenderImage>,
    rendered_width: u32,
    rendered_height: u32,
    tool: EditorTool,
    drag_start: Option<AnnotationPoint>,
    draft_rect: Option<AnnotationRect>,
    pen_points: Vec<AnnotationPoint>,
    text_input: Entity<InputState>,
    ocr_region: Option<AnnotationRect>,
    ocr_text: Option<String>,
    color: AnnotationColor,
    stroke_width: f64,
    busy: bool,
    message: Option<SharedString>,
    operation_target: Option<CaptureOperationTarget>,
    focus_handle: FocusHandle,
    generation: u64,
    _task: Task<()>,
}

impl CaptureEditorWindow {
    fn new(
        asset: CaptureAsset,
        copy_on_open: bool,
        operation_target: Option<CaptureOperationTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        exclude_window_from_capture(window);
        let image = image::open(asset.path())
            .map(|image| image.into_rgba8())
            .unwrap_or_else(|_| RgbaImage::new(asset.width, asset.height));
        let render_image = render_image_from_rgba(image);
        let rendered_width = asset.width;
        let rendered_height = asset.height;
        let text_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入标注文字")
                .clean_on_escape()
        });
        text_input.update(cx, |input, cx| {
            input.set_value("文字", window, cx);
        });
        let document = AnnotationDocument::new(asset.asset_id.clone(), asset.width, asset.height);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut this = Self {
            core: CoreClient::new(),
            rendered_asset: asset.clone(),
            asset,
            document,
            render_image,
            rendered_width,
            rendered_height,
            tool: EditorTool::Rect,
            drag_start: None,
            draft_rect: None,
            pen_points: Vec::new(),
            text_input,
            ocr_region: None,
            ocr_text: None,
            color: AnnotationColor::default(),
            stroke_width: 3.0,
            busy: false,
            message: None,
            operation_target,
            focus_handle,
            generation: 0,
            _task: Task::ready(()),
        };
        if copy_on_open {
            this.copy(cx);
        }
        this
    }

    fn image_size(&self) -> (f32, f32) {
        (
            self.rendered_width.max(1) as f32,
            self.rendered_height.max(1) as f32,
        )
    }

    fn selected_ocr_source_region(&self) -> Result<Option<Value>, String> {
        let rendered_region = self.ocr_region.unwrap_or(AnnotationRect {
            x: 0.0,
            y: 0.0,
            width: self.rendered_width.max(1) as f64,
            height: self.rendered_height.max(1) as f64,
        });
        let source_region = self
            .document
            .map_rendered_rect_to_source(rendered_region)
            .map_err(|error| error.to_string())?;
        Ok(annotation_rect_value(source_region))
    }

    fn file_drag_payload(&self) -> CaptureFileDrag {
        let path = self.rendered_asset.path();
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Kite capture".to_string());
        CaptureFileDrag {
            path,
            label: label.into(),
        }
    }

    fn pointer_to_image(
        &self,
        position: Point<Pixels>,
        window: &Window,
    ) -> Option<AnnotationPoint> {
        let viewport = window.viewport_size();
        let body_width = viewport.width.as_f32();
        let body_height =
            (viewport.height.as_f32() - EDITOR_TOOLBAR_HEIGHT - EDITOR_STATUS_HEIGHT).max(1.0);
        let (image_width, image_height) = self.image_size();
        let fit = fitted_bounds(body_width, body_height, image_width, image_height, 24.0);
        let local_y = position.y.as_f32() - EDITOR_TOOLBAR_HEIGHT;
        let x = (position.x.as_f32() - fit.origin.x.as_f32()) / fit.size.width.as_f32();
        let y = (local_y - fit.origin.y.as_f32()) / fit.size.height.as_f32();
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            Some(AnnotationPoint {
                x: (x * image_width) as f64,
                y: (y * image_height) as f64,
            })
        } else {
            None
        }
    }

    fn annotation_style(&self) -> AnnotationStyle {
        AnnotationStyle {
            color: self.color,
            stroke_width: self.stroke_width,
            fill: false,
            opacity: 1.0,
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || event.button != MouseButton::Left {
            return;
        }
        let Some(point) = self.pointer_to_image(event.position, window) else {
            return;
        };
        if matches!(self.tool, EditorTool::Text | EditorTool::Number) {
            let text = self.text_input.read(cx).value().to_string();
            if self.tool == EditorTool::Text && text.trim().is_empty() {
                self.message = Some("请先输入文字".into());
                cx.notify();
                return;
            }
            let Some(operation) = click_annotation_operation(
                self.tool,
                point,
                &text,
                self.annotation_style(),
                self.document.next_number,
            ) else {
                self.message = Some("无法创建当前标注".into());
                cx.notify();
                return;
            };
            self.apply_edit("push", Some(operation), cx);
            return;
        }
        self.drag_start = Some(point);
        self.draft_rect = Some(AnnotationRect {
            x: point.x,
            y: point.y,
            width: 0.0,
            height: 0.0,
        });
        self.pen_points = vec![point];
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(start), Some(point)) = (
            self.drag_start,
            self.pointer_to_image(event.position, window),
        ) else {
            return;
        };
        match self.tool {
            EditorTool::Arrow | EditorTool::Line | EditorTool::Highlight => {
                self.pen_points = vec![start, point];
            }
            EditorTool::Pen => {
                if self
                    .pen_points
                    .last()
                    .is_none_or(|last| (last.x - point.x).hypot(last.y - point.y) >= 2.0)
                {
                    self.pen_points.push(point);
                }
            }
            _ => {
                self.draft_rect = Some(normalized_annotation_rect(start, point));
            }
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag_start.take().is_none() {
            return;
        }
        let rect = self.draft_rect.take();
        let points = std::mem::take(&mut self.pen_points);
        if self.tool == EditorTool::Ocr {
            self.ocr_region = rect.filter(|rect| annotation_rect_positive(*rect));
            self.ocr_text = None;
            self.message = self
                .ocr_region
                .map(|_| "已选择 OCR 区域，点击“OCR复制”或“TXT”".into())
                .or_else(|| Some("请拖选 OCR 区域".into()));
            cx.notify();
            return;
        }
        let operation = rect
            .and_then(|rect| rect_annotation_operation(self.tool, rect, self.annotation_style()))
            .or_else(|| path_annotation_operation(self.tool, points, self.annotation_style()));
        if let Some(operation) = operation {
            self.apply_edit("push", Some(operation), cx);
        } else {
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.is_held {
            return;
        }
        let Some(shortcut) =
            editor_shortcut(event.keystroke.key.as_str(), event.keystroke.modifiers)
        else {
            return;
        };
        window.prevent_default();
        cx.stop_propagation();
        if self.busy {
            return;
        }
        match shortcut {
            EditorShortcut::Undo => self.apply_edit("undo", None, cx),
            EditorShortcut::Redo => self.apply_edit("redo", None, cx),
            EditorShortcut::Copy => self.copy(cx),
            EditorShortcut::Save => self.save(cx),
        }
    }

    fn apply_edit(
        &mut self,
        action: &'static str,
        operation: Option<AnnotationOperation>,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        let operation = operation.and_then(|operation| serde_json::to_value(operation).ok());
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    edit_and_render(core, asset_path, document, action, operation)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match result {
                    Ok((document, asset, image)) => {
                        this.document = document;
                        this.rendered_asset = asset;
                        this.rendered_width = image.width();
                        this.rendered_height = image.height();
                        this.render_image = render_image_from_rgba(image);
                        this.ocr_region = None;
                        this.ocr_text = None;
                        this.message = None;
                    }
                    Err(error) => this.message = Some(error.into()),
                }
                cx.notify();
            });
        });
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke(
                        "output.copy",
                        json!({
                            "assetPath": asset_path,
                            "document": document,
                            "format": "png",
                        }),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok(_) => "已复制到剪贴板".into(),
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke(
                        "output.save",
                        json!({
                            "assetPath": asset_path,
                            "document": document,
                            "format": "png",
                        }),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok(result) => result
                        .data
                        .get("artifact")
                        .and_then(|artifact| artifact.get("path"))
                        .and_then(Value::as_str)
                        .map(|path| format!("已保存：{path}").into())
                        .unwrap_or_else(|| "已保存".into()),
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn ocr_copy(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let region = match self.selected_ocr_source_region() {
            Ok(region) => region,
            Err(error) => {
                self.busy = false;
                self.message = Some(error.into());
                cx.notify();
                return;
            }
        };
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let text = recognize_ocr_text(core.clone(), asset_path, region)?;
                    if text.trim().is_empty() {
                        return Err("没有识别到文字".to_string());
                    }
                    core.invoke("output.copy", json!({ "text": text }))
                        .map_err(core_error_message)?;
                    Ok(text)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok(text) => {
                        let characters = text.chars().count();
                        this.ocr_text = Some(text);
                        format!("已复制 OCR 文本（{characters} 字）").into()
                    }
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn save_ocr_text(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let region = match self.selected_ocr_source_region() {
            Ok(region) => region,
            Err(error) => {
                self.busy = false;
                self.message = Some(error.into());
                cx.notify();
                return;
            }
        };
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let text = recognize_ocr_text(core.clone(), asset_path, region)?;
                    if text.trim().is_empty() {
                        return Err("没有识别到文字".to_string());
                    }
                    let saved = core
                        .invoke("output.saveText", json!({ "text": text }))
                        .map_err(core_error_message)?;
                    let path = saved
                        .data
                        .get("artifact")
                        .and_then(|artifact| artifact.get("path"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(|| "output.saveText 未返回文件路径".to_string())?;
                    Ok((text, path))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok((text, path)) => {
                        this.ocr_text = Some(text);
                        format!("OCR 文本已保存：{path}").into()
                    }
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn open_ocr_text(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let destination = std::env::temp_dir().to_string_lossy().into_owned();
        let file_name = format!("OCR_{}.txt", self.asset.asset_id);
        let region = match self.selected_ocr_source_region() {
            Ok(region) => region,
            Err(error) => {
                self.busy = false;
                self.message = Some(error.into());
                cx.notify();
                return;
            }
        };
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let text = recognize_ocr_text(core.clone(), asset_path, region)?;
                    if text.trim().is_empty() {
                        return Err("没有识别到文字".to_string());
                    }
                    let saved = core
                        .invoke(
                            "output.saveText",
                            json!({
                                "text": text,
                                "destination": {
                                    "kind": "directory",
                                    "path": destination,
                                },
                                "fileName": file_name,
                                "conflictPolicy": "append",
                            }),
                        )
                        .map_err(core_error_message)?;
                    let path = saved
                        .data
                        .get("artifact")
                        .and_then(|artifact| artifact.get("path"))
                        .and_then(Value::as_str)
                        .map(PathBuf::from)
                        .ok_or_else(|| "output.saveText 未返回文件路径".to_string())?;
                    Ok((text, path))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok((text, path)) => {
                        this.ocr_text = Some(text);
                        this.message =
                            Some(match open_capture_file_preview(path, "Kite OCR 文本", cx) {
                                Ok(()) => "已打开 OCR 文本".into(),
                                Err(error) => format!("OCR 文本已保存，但无法打开：{error}").into(),
                            });
                    }
                    Err(error) => this.message = Some(error.into()),
                }
                cx.notify();
            });
        });
    }

    fn pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let core = self.core.clone();
        let asset = self.rendered_asset.clone();
        let scale = if asset.scale_factor > 0.0 {
            asset.scale_factor
        } else {
            1.0
        };
        let editor_bounds = window.bounds();
        let x = f64::from(editor_bounds.origin.x.as_f32()) + 32.0;
        let y = f64::from(editor_bounds.origin.y.as_f32()) + 32.0;
        let width = f64::from(asset.width) / scale;
        let height = f64::from(asset.height) / scale;
        let session_id = new_pin_session_id();
        self.busy = true;
        self.message = Some("正在创建贴图…".into());
        cx.notify();
        self._task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let created = core
                        .invoke(
                            "pin.session",
                            json!({
                                "action": "create",
                                "sessionId": session_id,
                                "asset": asset,
                                "x": x,
                                "y": y,
                                "width": width,
                                "height": height,
                                "opacity": 1.0,
                                "layer": 0,
                            }),
                        )
                        .map_err(core_error_message)?;
                    let session: PinSessionView = serde_json::from_value(
                        created
                            .data
                            .get("session")
                            .cloned()
                            .ok_or_else(|| "pin.session 未返回贴图状态".to_string())?,
                    )
                    .map_err(|error| format!("无法解析贴图状态：{error}"))?;
                    let rgba = image::open(session.asset.path())
                        .map_err(|error| format!("无法读取贴图资源：{error}"))?
                        .into_rgba8();
                    Ok::<_, String>((session, rgba))
                })
                .await;
            let _ = this.update_in(cx, |this, _window, cx| {
                this.busy = false;
                match result {
                    Ok((session, rgba)) => {
                        this.message = Some(match open_pinned_window(session, rgba, cx) {
                            Ok(()) => "已创建贴图".into(),
                            Err(error) => format!("贴图状态已保存，但窗口创建失败：{error}").into(),
                        });
                    }
                    Err(error) => this.message = Some(error.into()),
                }
                cx.notify();
            });
        });
    }

    fn share(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        let window_handle = crate::file_clipboard::window_hwnd(window)
            .ok()
            .map(|hwnd| hwnd.0 as usize as u64);
        let result = core
            .invoke(
                "output.share",
                json!({
                    "assetPath": asset_path,
                    "document": document,
                    "format": "png",
                    "windowHandle": window_handle,
                }),
            )
            .map_err(core_error_message);
        self.busy = false;
        self.message = Some(match result {
            Ok(_) => "已打开系统分享".into(),
            Err(error) => format!("系统分享不可用：{error}").into(),
        });
        cx.notify();
    }

    fn recording_target(&self) -> Option<CaptureOperationTarget> {
        self.operation_target.clone().or_else(|| {
            let source_id = self.asset.source.id.clone()?;
            match self.asset.source.kind {
                CaptureSourceKind::Display => Some(CaptureOperationTarget {
                    source_id,
                    region: None,
                    label: self
                        .asset
                        .source
                        .display_name
                        .clone()
                        .map(|name| format!("完整显示器 · {name}"))
                        .unwrap_or_else(|| "完整显示器".to_string()),
                }),
                CaptureSourceKind::Window => Some(CaptureOperationTarget {
                    source_id,
                    region: None,
                    label: self
                        .asset
                        .source
                        .display_name
                        .clone()
                        .map(|name| format!("窗口 · {name}"))
                        .unwrap_or_else(|| "当前窗口".to_string()),
                }),
                _ => None,
            }
        })
    }

    fn open_long_recording(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.recording_target() else {
            self.message = Some("当前编辑资源没有可复用的截图来源".into());
            cx.notify();
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                if let Err(error) = open_long_capture_window(target, cx) {
                    show_capture_error(cx, error);
                }
            });
        })
        .detach();
    }

    fn open_gif_recording(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.recording_target() else {
            self.message = Some("当前编辑资源没有可复用的截图来源".into());
            cx.notify();
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                if let Err(error) = open_gif_capture_window(target, cx) {
                    show_capture_error(cx, error);
                }
            });
        })
        .detach();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let drag_payload = self.file_drag_payload();
        let mut toolbar = h_flex()
            .h(px(EDITOR_TOOLBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar);
        for tool in EditorTool::ALL {
            let button = Button::new(format!("capture-tool-{}", tool.label()))
                .small()
                .label(tool.label());
            let button = if self.tool == tool {
                button.primary()
            } else {
                button.outline()
            };
            toolbar = toolbar.child(button.on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.tool = tool;
                    cx.notify();
                },
            )));
        }
        toolbar
            .child(div().w(px(8.)))
            .child(
                Input::new(&self.text_input)
                    .aria_label("标注文字")
                    .w(px(140.)),
            )
            .child(div().w(px(8.)))
            .child(
                Button::new("capture-undo")
                    .small()
                    .outline()
                    .label("撤销")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.apply_edit("undo", None, cx)
                        }),
                    ),
            )
            .child(
                Button::new("capture-redo")
                    .small()
                    .outline()
                    .label("重做")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.apply_edit("redo", None, cx)
                        }),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("capture-editor-long")
                    .small()
                    .outline()
                    .label("长截图")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_long_recording(cx)),
                    ),
            )
            .child(
                Button::new("capture-editor-gif")
                    .small()
                    .outline()
                    .label("录制GIF")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_gif_recording(cx)),
                    ),
            )
            .child(
                Button::new("capture-editor-ocr-copy")
                    .small()
                    .outline()
                    .label("OCR复制")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ocr_copy(cx))),
            )
            .child(
                Button::new("capture-editor-ocr-open-text")
                    .small()
                    .outline()
                    .label("打开文本")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_ocr_text(cx))),
            )
            .child(
                Button::new("capture-editor-ocr-txt")
                    .small()
                    .outline()
                    .label("TXT")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_ocr_text(cx))),
            )
            .child(
                Button::new("capture-editor-copy")
                    .small()
                    .label("复制")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy(cx))),
            )
            .child(
                Button::new("capture-editor-pin")
                    .small()
                    .outline()
                    .label("贴图")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.pin(window, cx))),
            )
            .child(
                Button::new("capture-editor-save")
                    .small()
                    .primary()
                    .label("保存")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx))),
            )
            .child(
                div()
                    .id("capture-editor-drag-out")
                    .on_drag(drag_payload, |drag: &CaptureFileDrag, position, _, cx| {
                        file_clipboard::trace_drag(&format!(
                            "capture drag preview created for {}",
                            drag.path.display()
                        ));
                        cx.new(|_| CaptureFileDragPreview {
                            label: drag.label.clone(),
                            position,
                        })
                    })
                    .external_drag_payload::<CaptureFileDrag>(|drag, _, _| {
                        Some(ExternalDragPayload::Files(FileDragPaths::new([(
                            drag.path.clone(),
                            false,
                        )])))
                    })
                    .child(
                        Button::new("capture-editor-drag-out-button")
                            .small()
                            .outline()
                            .label("拖出")
                            .disabled(self.busy),
                    ),
            )
            .child(
                Button::new("capture-editor-share")
                    .small()
                    .outline()
                    .label("分享")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.share(window, cx)),
                    ),
            )
            .into_any_element()
    }

    fn render_canvas(&self) -> AnyElement {
        let render_image = self.render_image.clone();
        let image_width = self.rendered_width.max(1) as f32;
        let image_height = self.rendered_height.max(1) as f32;
        let draft_rect = self.draft_rect;
        let ocr_region = self.ocr_region;
        let pen_points = self.pen_points.clone();
        let tool = self.tool;
        let color = self.color;
        let stroke_width = self.stroke_width;
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let fit = fitted_bounds(
                    bounds.size.width.as_f32(),
                    bounds.size.height.as_f32(),
                    image_width,
                    image_height,
                    24.0,
                );
                let image_bounds = Bounds {
                    origin: point(
                        bounds.origin.x + fit.origin.x,
                        bounds.origin.y + fit.origin.y,
                    ),
                    size: fit.size,
                };
                let _ = window.paint_image(
                    image_bounds,
                    image_bounds,
                    Corners::default(),
                    render_image,
                    0,
                    false,
                );
                if let Some(rect) = draft_rect {
                    let rect =
                        annotation_rect_to_bounds(rect, image_bounds, image_width, image_height);
                    window.paint_quad(quad(
                        rect,
                        Corners::default(),
                        transparent_black(),
                        px(2.),
                        rgba(0x3b82f6ff),
                        BorderStyle::default(),
                    ));
                }
                if let Some(rect) = ocr_region {
                    let rect =
                        annotation_rect_to_bounds(rect, image_bounds, image_width, image_height);
                    window.paint_quad(quad(
                        rect,
                        Corners::default(),
                        rgba(0xf59e0b12),
                        px(2.),
                        rgba(0xf59e0bff),
                        BorderStyle::default(),
                    ));
                }
                if matches!(
                    tool,
                    EditorTool::Arrow | EditorTool::Line | EditorTool::Pen | EditorTool::Highlight
                ) && pen_points.len() >= 2
                {
                    let mut builder = PathBuilder::stroke(px(stroke_width as f32));
                    for (index, point) in pen_points.iter().enumerate() {
                        let mapped =
                            image_point_to_local(*point, image_bounds, image_width, image_height);
                        if index == 0 {
                            builder.move_to(mapped);
                        } else {
                            builder.line_to(mapped);
                        }
                    }
                    let path = builder.build();
                    if let Ok(path) = path {
                        window.paint_path(path, annotation_color(color));
                    }
                }
            },
        )
        .size_full()
        .into_any_element()
    }

    fn render_status(&self, cx: &App) -> AnyElement {
        h_flex()
            .h(px(EDITOR_STATUS_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("{} × {}", self.asset.width, self.asset.height))
            .child(format!("{} 个标注", self.document.operations.len()))
            .when_some(self.ocr_text.as_ref(), |this, text| {
                this.child(format!("OCR {} 字", text.chars().count()))
            })
            .when(self.busy, |this| this.child("处理中…"))
            .when_some(self.message.clone(), |this, message| {
                this.child(div().ml_auto().max_w(px(680.)).truncate().child(message))
            })
            .into_any_element()
    }
}

impl Focusable for CaptureEditorWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CaptureEditorWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .key_context("KiteCaptureEditor")
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_drag_move::<CaptureFileDrag>(|event, window, cx| {
                let position = event.event.position;
                let viewport = window.viewport_size();
                let outside = position.x < px(0.)
                    || position.y < px(0.)
                    || position.x > viewport.width
                    || position.y > viewport.height;
                if !outside {
                    return;
                }
                let path = event.drag(cx).path.clone();
                file_clipboard::trace_drag(&format!(
                    "capture drag left editor window at ({:.1},{:.1}) path={}",
                    position.x.as_f32(),
                    position.y.as_f32(),
                    path.display()
                ));
                let paths = [path];
                if let Err(error) = file_clipboard::request_file_drag(window, &paths) {
                    file_clipboard::trace_drag(&format!("failed to queue capture drag: {error}"));
                    eprintln!("failed to queue native capture drag: {error}");
                    return;
                }
                cx.stop_active_drag(window);
            })
            .child(self.render_toolbar(cx))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .bg(rgb(0x14171b))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .child(self.render_canvas()),
            )
            .child(self.render_status(cx))
    }
}

fn edit_and_render(
    core: CoreClient,
    asset_path: String,
    document: AnnotationDocument,
    action: &'static str,
    operation: Option<Value>,
) -> Result<(AnnotationDocument, CaptureAsset, RgbaImage), String> {
    let edited = core
        .invoke(
            "annotation.edit",
            json!({
                "document": document,
                "action": action,
                "operation": operation,
            }),
        )
        .map_err(core_error_message)?;
    let document: AnnotationDocument = serde_json::from_value(
        edited
            .data
            .get("document")
            .cloned()
            .ok_or_else(|| "annotation.edit 未返回文档".to_string())?,
    )
    .map_err(|error| format!("无法解析标注文档：{error}"))?;
    let rendered = core
        .invoke(
            "annotation.apply",
            json!({
                "assetPath": asset_path,
                "document": document,
                "format": "png",
            }),
        )
        .map_err(core_error_message)?;
    let asset: CaptureAsset = serde_json::from_value(
        rendered
            .data
            .get("asset")
            .cloned()
            .ok_or_else(|| "annotation.apply 未返回渲染资源".to_string())?,
    )
    .map_err(|error| format!("无法解析渲染资源：{error}"))?;
    let image = image::open(asset.path())
        .map_err(|error| format!("无法读取渲染图片：{error}"))?
        .into_rgba8();
    Ok((document, asset, image))
}

fn annotation_rect_value(rect: AnnotationRect) -> Option<Value> {
    Some(json!({
        "x": rect.x.max(0.0).round() as u64,
        "y": rect.y.max(0.0).round() as u64,
        "width": rect.width.max(0.0).round() as u64,
        "height": rect.height.max(0.0).round() as u64,
    }))
}

fn recognize_ocr_text(
    core: CoreClient,
    asset_path: String,
    region: Option<Value>,
) -> Result<String, String> {
    let result = core
        .invoke(
            "ocr.recognize",
            json!({
                "assetPath": asset_path,
                "region": region,
                "minimumConfidence": 0.0,
            }),
        )
        .map_err(core_error_message)?;
    result
        .data
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "ocr.recognize 未返回文本".to_string())
}

fn fitted_bounds(
    width: f32,
    height: f32,
    image_width: f32,
    image_height: f32,
    padding: f32,
) -> Bounds<Pixels> {
    let available_width = (width - padding * 2.0).max(1.0);
    let available_height = (height - padding * 2.0).max(1.0);
    let scale = (available_width / image_width).min(available_height / image_height);
    let fitted_width = image_width * scale;
    let fitted_height = image_height * scale;
    Bounds {
        origin: point(
            px((width - fitted_width) / 2.0),
            px((height - fitted_height) / 2.0),
        ),
        size: size(px(fitted_width), px(fitted_height)),
    }
}

fn new_pin_session_id() -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("pin-{}-{timestamp}", std::process::id())
}

fn open_pinned_window(
    session: PinSessionView,
    rgba: RgbaImage,
    cx: &mut App,
) -> Result<(), String> {
    let image = render_image_from_rgba(rgba);
    let width = (session.width as f32).clamp(120.0, 8_192.0);
    let height = (session.height as f32).clamp(80.0, 8_192.0);
    let bounds = Bounds {
        origin: point(px(session.x as f32), px(session.y as f32)),
        size: size(px(width), px(height)),
    };
    let options = WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(120.), px(80.))),
        // Pin opacity is rendered into the composition surface, so the
        // platform window itself must not paint an opaque backing color.
        window_background: WindowBackgroundAppearance::Transparent,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: true,
        is_minimizable: false,
        ..Default::default()
    };
    let session_for_window = session.clone();
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| PinnedImageWindow::new(session_for_window.clone(), image.clone(), window, cx))
    })
    .map_err(|error| format!("无法打开贴图窗口：{error}"))?;
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

struct PinnedImageWindow {
    core: CoreClient,
    session: PinSessionView,
    image: Arc<RenderImage>,
    message: Option<String>,
    close_requested: bool,
    allow_close: bool,
    _bounds_subscription: Subscription,
    _bounds_task: Task<()>,
    _close_task: Task<()>,
}

impl PinnedImageWindow {
    fn new(
        session: PinSessionView,
        image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        exclude_window_from_capture(window);
        window.set_window_title("Kite 贴图");
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            this.persist_bounds(window.bounds(), cx);
        });
        let weak_entity = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(entity) = weak_entity.upgrade() else {
                return true;
            };
            if entity.read(cx).allow_close {
                return true;
            }
            if entity.read(cx).close_requested {
                return false;
            }
            entity.update(cx, |this, cx| this.request_close(window, cx));
            false
        });
        Self {
            core: CoreClient::new(),
            session,
            image,
            message: None,
            close_requested: false,
            allow_close: false,
            _bounds_subscription: bounds_subscription,
            _bounds_task: Task::ready(()),
            _close_task: Task::ready(()),
        }
    }

    fn persist_bounds(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.close_requested {
            return;
        }
        let x = f64::from(bounds.origin.x.as_f32());
        let y = f64::from(bounds.origin.y.as_f32());
        let width = f64::from(bounds.size.width.as_f32()).max(1.0);
        let height = f64::from(bounds.size.height.as_f32()).max(1.0);
        if (self.session.x - x).abs() < 0.5
            && (self.session.y - y).abs() < 0.5
            && (self.session.width - width).abs() < 0.5
            && (self.session.height - height).abs() < 0.5
        {
            return;
        }
        self.session.x = x;
        self.session.y = y;
        self.session.width = width;
        self.session.height = height;
        let core = self.core.clone();
        let session_id = self.session.session_id.clone();
        self._bounds_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let result = cx
                .background_spawn(async move {
                    core.invoke(
                        "pin.session",
                        json!({
                            "action": "update",
                            "sessionId": session_id,
                            "x": x,
                            "y": y,
                            "width": width,
                            "height": height,
                        }),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.message = Some(format!("贴图位置保存失败：{error}"));
                    cx.notify();
                }
            });
        });
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_requested {
            return;
        }
        self.close_requested = true;
        self.message = Some("正在关闭贴图…".into());
        cx.notify();
        let core = self.core.clone();
        let session = self.session.clone();
        self._close_task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let _ = core.invoke(
                        "pin.session",
                        json!({
                            "action": "update",
                            "sessionId": session.session_id,
                            "x": session.x,
                            "y": session.y,
                            "width": session.width,
                            "height": session.height,
                        }),
                    );
                    core.invoke(
                        "pin.session",
                        json!({
                            "action": "close",
                            "sessionId": session.session_id,
                            "closedAtUnixMs": SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_millis() as u64,
                        }),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(_) => {
                    this.allow_close = true;
                    window.remove_window();
                }
                Err(error) => {
                    this.close_requested = false;
                    this.message = Some(format!("关闭贴图失败：{error}"));
                    cx.notify();
                }
            });
        });
    }
}

impl Render for PinnedImageWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .opacity(pin_window_opacity(self.session.opacity))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .h(px(28.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .bg(theme.title_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, window, _| {
                            window.start_window_move();
                        }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .child(pin_layer_label(self.session.layer, self.session.opacity)),
                    )
                    .child(
                        Button::new("capture-pin-close")
                            .small()
                            .ghost()
                            .label("×")
                            .disabled(self.close_requested)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.request_close(window, cx)
                            })),
                    ),
            )
            .when_some(self.message.clone(), |this, message| {
                this.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(message),
                )
            })
            .child(
                div().flex_1().min_h_0().w_full().overflow_hidden().child(
                    img(self.image.clone())
                        .id("capture-pinned-image")
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                ),
            )
    }
}

pub(crate) fn restore_pinned_windows(cx: &mut App) {
    let core = CoreClient::new();
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                let listed = core
                    .invoke(
                        "pin.inspect",
                        json!({ "action": "list", "includeClosed": false }),
                    )
                    .map_err(core_error_message)?;
                let sessions: Vec<PinSessionView> = serde_json::from_value(
                    listed
                        .data
                        .get("sessions")
                        .cloned()
                        .ok_or_else(|| "pin.inspect 未返回贴图列表".to_string())?,
                )
                .map_err(|error| format!("无法解析贴图列表：{error}"))?;
                let mut restored = Vec::new();
                for session in sessions {
                    match image::open(session.asset.path()) {
                        Ok(image) => restored.push((session, image.into_rgba8())),
                        Err(error) => {
                            eprintln!(
                                "cannot restore pinned image {}: {error}",
                                session.session_id
                            );
                        }
                    }
                }
                Ok::<_, String>(restored)
            })
            .await;
        cx.update(|cx| match result {
            Ok(mut restored) => {
                // Core sorts by layer and creation time. GPUI has no public
                // per-window z-order setter, so activate ascending layers:
                // every later activation leaves the higher layer on top.
                sort_pin_restore_entries(&mut restored, |(session, _)| session.layer);
                for (session, rgba) in restored {
                    if let Err(error) = open_pinned_window(session, rgba, cx) {
                        eprintln!("cannot open pinned image window: {error}");
                    }
                }
            }
            Err(error) => eprintln!("cannot restore pinned images: {error}"),
        });
    })
    .detach();
}

fn open_long_capture_window(target: CaptureOperationTarget, cx: &mut App) -> Result<(), String> {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kite 长截图".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(720.), px(680.)), cx)),
        window_min_size: Some(size(px(620.), px(560.))),
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| LongCaptureWindow::new(target.clone(), window, cx))
    })
    .map_err(|error| format!("无法打开长截图控制窗口：{error}"))?;
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

fn open_gif_capture_window(target: CaptureOperationTarget, cx: &mut App) -> Result<(), String> {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kite GIF 录制".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(760.), px(860.)), cx)),
        window_min_size: Some(size(px(640.), px(720.))),
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| GifCaptureWindow::new(target.clone(), window, cx))
    })
    .map_err(|error| format!("无法打开 GIF 录制控制窗口：{error}"))?;
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

pub(crate) fn long_start_arguments(model: &LongCaptureUiModel) -> Value {
    let mut arguments = json!({
        "action": "start",
        "sourceId": model.target.source_id,
        "direction": model.direction.core(),
        "mode": model.mode.core(),
        "includeCursor": false,
    });
    if let Some(region) = model.target.region {
        arguments["region"] = json!(region);
    }
    if let Some(operation_id) = model.operation_id.as_deref() {
        arguments["operationId"] = json!(operation_id);
    }
    arguments
}

pub(crate) fn long_operation_arguments(operation_id: &str, action: &str) -> Value {
    json!({
        "action": action,
        "operationId": operation_id,
    })
}

#[cfg(test)]
pub(crate) fn gif_start_arguments(
    model: &GifCaptureUiModel,
    fps: u32,
    duration_ms: u64,
    include_cursor: bool,
) -> Value {
    let max_frames = u64::from(fps)
        .saturating_mul(duration_ms)
        .saturating_add(999)
        / 1_000;
    let settings = GifCaptureForm {
        fps,
        duration_ms,
        max_width: GIF_DEFAULT_MAX_WIDTH,
        max_height: GIF_DEFAULT_MAX_HEIGHT,
        max_bytes: GIF_DEFAULT_MAX_BYTES,
        max_frames: max_frames.clamp(1, u64::from(GIF_MAX_FRAMES)) as u32,
    };
    gif_start_arguments_with_limits(model, &settings, include_cursor)
}

pub(crate) fn gif_start_arguments_with_limits(
    model: &GifCaptureUiModel,
    settings: &GifCaptureForm,
    include_cursor: bool,
) -> Value {
    let mut arguments = json!({
        "action": "start",
        "sourceId": model.target.source_id,
        "fps": settings.fps,
        "durationMs": settings.duration_ms,
        "includeCursor": include_cursor,
        "maxWidth": settings.max_width,
        "maxHeight": settings.max_height,
        "maxBytes": settings.max_bytes,
        "maxFrames": settings.max_frames,
    });
    if let Some(region) = model.target.region {
        arguments["region"] = json!(region);
    }
    arguments
}

pub(crate) fn gif_operation_arguments(operation_id: &str, action: &str) -> Value {
    json!({
        "action": action,
        "operationId": operation_id,
    })
}

fn open_capture_file_preview(path: PathBuf, title: &str, cx: &mut App) -> Result<(), String> {
    let metadata = std::fs::metadata(&path)
        .map_err(|error| format!("无法读取预览文件 {}：{error}", path.display()))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "GIF recording".to_string());
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let entry = FileEntry {
        path,
        name,
        kind: EntryKind::File,
        size: metadata.len(),
        modified: metadata.modified().ok(),
        extension,
        git_status: None,
        svn_status: None,
    };
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(960.), px(720.)), cx)),
        window_min_size: Some(size(px(640.), px(480.))),
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| PreviewWindow::new(entry.clone(), window, cx))
    })
    .map_err(|error| format!("无法打开预览：{error}"))?;
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

struct LongCaptureWindow {
    core: CoreClient,
    model: LongCaptureUiModel,
    close_requested: bool,
    allow_close: bool,
    _poll_task: Task<()>,
    _action_task: Task<()>,
    _auto_task: Task<()>,
    _close_task: Task<()>,
}

impl LongCaptureWindow {
    fn new(target: CaptureOperationTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        exclude_window_from_capture(window);
        window.set_window_title("Kite 长截图");
        let weak_entity = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(entity) = weak_entity.upgrade() else {
                return true;
            };
            if entity.read(cx).allow_close {
                return true;
            }
            if entity.read(cx).close_requested {
                return false;
            }
            let (busy, has_operation) = {
                let view = entity.read(cx);
                (view.model.busy, view.model.operation_id.is_some())
            };
            if !busy && !has_operation {
                return true;
            }
            if has_operation {
                entity.update(cx, |this, cx| this.request_close(window, cx));
            } else {
                entity.update(cx, |this, cx| {
                    this.model
                        .finish_action_with_error("操作正在启动，请等待启动完成后再关闭");
                    cx.notify();
                });
            }
            false
        });
        Self {
            core: CoreClient::new(),
            model: LongCaptureUiModel::new(target),
            close_requested: false,
            allow_close: false,
            _poll_task: Task::ready(()),
            _action_task: Task::ready(()),
            _auto_task: Task::ready(()),
            _close_task: Task::ready(()),
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_requested {
            return;
        }
        let Some(operation_id) = self.model.operation_id.clone() else {
            window.remove_window();
            return;
        };
        self.close_requested = true;
        self.model.auto_driving = false;
        self.model.begin_action("正在取消长截图并关闭窗口…");
        cx.notify();
        let core = self.core.clone();
        self._close_task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke(
                        "capture.long",
                        long_operation_arguments(&operation_id, "cancel"),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(_) => {
                    this.allow_close = true;
                    window.remove_window();
                }
                Err(error) => {
                    this.close_requested = false;
                    this.model
                        .finish_action_with_error(format!("关闭前取消失败：{error}"));
                    cx.notify();
                }
            });
        });
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_start() {
            return;
        }
        self.model.begin_action("正在启动长截图…");
        self.invoke_request("start", cx);
    }

    fn retry_same_operation(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_retry_same_operation() {
            return;
        }
        self.model.begin_action("正在恢复同一长截图操作…");
        self.invoke_request("start", cx);
    }

    fn append_manual(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_manual_append() {
            return;
        }
        self.model.begin_action("正在采集下一帧…");
        self.invoke_request("append", cx);
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_finish() {
            return;
        }
        self.model.auto_driving = false;
        self.model.begin_action("正在拼接长截图…");
        self.invoke_request("finish", cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_cancel() {
            return;
        }
        self.model.auto_driving = false;
        self.model.begin_action("正在取消长截图…");
        self.invoke_request("cancel", cx);
    }

    fn invoke_request(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let core = self.core.clone();
        let arguments = if action == "start" {
            long_start_arguments(&self.model)
        } else if let Some(operation_id) = self.model.operation_id.as_deref() {
            long_operation_arguments(operation_id, action)
        } else {
            self.model.finish_action_with_error("长截图操作 ID 丢失");
            cx.notify();
            return;
        };
        self._action_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke("capture.long", arguments)
                        .map_err(core_operation_error)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(result) => match this.model.apply_status_value(result.data) {
                        Ok(()) => this.model.finish_action(),
                        Err(error) => this.model.finish_action_with_error(error),
                    },
                    Err(error) => this.model.apply_operation_error(error),
                }
                if action == "start"
                    && this.model.mode == LongModeUi::Automatic
                    && this.model.can_auto_drive()
                {
                    this.start_auto_drive(cx);
                }
                if this.model.should_poll() {
                    this.start_polling(cx);
                }
                cx.notify();
            });
        });
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        if !self.model.should_poll() {
            return;
        }
        let core = self.core.clone();
        self._poll_task = cx.spawn(async move |this, cx| {
            let mut consecutive_errors = 0u8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let Some(operation_id) = this
                    .update(cx, |this, _| {
                        this.model
                            .should_poll()
                            .then(|| this.model.operation_id.clone())
                            .flatten()
                    })
                    .ok()
                    .flatten()
                else {
                    break;
                };
                let core = core.clone();
                let result = cx
                    .background_spawn(async move {
                        core.invoke(
                            "capture.long",
                            long_operation_arguments(&operation_id, "status"),
                        )
                        .map_err(core_error_message)
                    })
                    .await;
                let keep_polling = this
                    .update(cx, |this, cx| {
                        match result {
                            Ok(result) => {
                                consecutive_errors = 0;
                                if let Err(error) = this.model.apply_status_value(result.data) {
                                    this.model.finish_action_with_error(error);
                                }
                            }
                            Err(error) => {
                                consecutive_errors = consecutive_errors.saturating_add(1);
                                this.model.finish_action_with_error(error);
                            }
                        }
                        cx.notify();
                        this.model.should_poll() && consecutive_errors < 3
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
            }
        });
    }

    fn start_auto_drive(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_auto_drive() {
            return;
        }
        let Some(operation_id) = self.model.operation_id.clone() else {
            return;
        };
        self.model.auto_driving = true;
        self.model.notice =
            Some("3 秒后开始自动滚动；请在这段时间内将目标窗口切到前台".to_string());
        let core = self.core.clone();
        self._auto_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            loop {
                let should_append = this
                    .update(cx, |this, _| {
                        let active = this.model.auto_driving
                            && this.model.is_active()
                            && this
                                .model
                                .status
                                .as_ref()
                                .is_some_and(|status| !status.progress.at_end);
                        if !active {
                            this.model.auto_driving = false;
                            return false;
                        }
                        this.model.busy = true;
                        this.model.notice = Some("自动采样中…".to_string());
                        true
                    })
                    .unwrap_or(false);
                if !should_append {
                    break;
                }
                let operation_id = operation_id.clone();
                let core = core.clone();
                let result = cx
                    .background_spawn(async move {
                        core.invoke(
                            "capture.long",
                            long_operation_arguments(&operation_id, "append"),
                        )
                        .map_err(core_error_message)
                    })
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        this.model.busy = false;
                        match result {
                            Ok(result) => match this.model.apply_status_value(result.data) {
                                Ok(()) => this.model.finish_action(),
                                Err(error) => this.model.finish_action_with_error(error),
                            },
                            Err(error) => this.model.finish_action_with_error(error),
                        }
                        let keep_going = this.model.auto_driving
                            && this.model.is_active()
                            && this
                                .model
                                .status
                                .as_ref()
                                .is_some_and(|status| !status.progress.at_end);
                        if !keep_going {
                            this.model.auto_driving = false;
                        }
                        cx.notify();
                        keep_going
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        });
    }

    fn stop_auto_drive(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_stop_auto_drive() {
            return;
        }
        self.model.auto_driving = false;
        self.model.notice = Some("已请求停止自动采样；当前帧结束后停止".to_string());
        cx.notify();
    }

    fn open_asset(&mut self, cx: &mut Context<Self>) {
        let Some(asset) = self
            .model
            .status
            .as_ref()
            .and_then(|status| status.asset.clone())
        else {
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                if let Err(error) = open_capture_editor(asset, false, None, cx) {
                    show_capture_error(cx, error);
                }
            });
        })
        .detach();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        if self.model.can_reset() {
            self.model.reset();
            cx.notify();
        }
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(
                Button::new("long-start")
                    .small()
                    .primary()
                    .label("开始长截图")
                    .disabled(!self.model.can_start())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start(cx))),
            )
            .when(self.model.can_retry_same_operation(), |row| {
                row.child(
                    Button::new("long-retry-same-operation")
                        .small()
                        .primary()
                        .label("重试同一操作")
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.retry_same_operation(cx)
                            }),
                        ),
                )
            })
            .when(self.model.mode == LongModeUi::Manual, |row| {
                row.child(
                    Button::new("long-append")
                        .small()
                        .outline()
                        .label("追加下一帧")
                        .disabled(!self.model.can_manual_append())
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.append_manual(cx)),
                        ),
                )
            })
            .when(self.model.mode == LongModeUi::Automatic, |row| {
                row.child(
                    Button::new("long-auto-append")
                        .small()
                        .outline()
                        .label(if self.model.auto_driving {
                            "自动采集中"
                        } else {
                            "开始自动滚动"
                        })
                        .disabled(!self.model.can_auto_drive())
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.start_auto_drive(cx)),
                        ),
                )
                .when(self.model.can_stop_auto_drive(), |row| {
                    row.child(
                        Button::new("long-auto-stop")
                            .small()
                            .ghost()
                            .label("停止自动采样")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.stop_auto_drive(cx)),
                            ),
                    )
                })
            })
            .child(
                Button::new("long-finish")
                    .small()
                    .primary()
                    .label("完成并拼接")
                    .disabled(!self.model.can_finish())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish(cx))),
            )
            .child(
                Button::new("long-cancel")
                    .small()
                    .ghost()
                    .label("取消")
                    .disabled(!self.model.can_cancel())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx))),
            )
            .when(self.model.can_open_asset(), |row| {
                row.child(
                    Button::new("long-open-result")
                        .small()
                        .outline()
                        .label("打开拼接结果")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_asset(cx))),
                )
            })
            .when(self.model.can_reset(), |row| {
                row.child(
                    Button::new("long-reset")
                        .small()
                        .ghost()
                        .label("新建")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reset(cx))),
                )
            })
            .into_any_element()
    }
}

impl Render for LongCaptureWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let status = self.model.status.clone();
        let state = status.as_ref().map(|status| status.state);
        let progress = status
            .as_ref()
            .map(|status| status.progress.clone())
            .unwrap_or_default();
        let percent = self.model.percent();
        let latest_frame = status
            .as_ref()
            .and_then(|status| status.frames.last())
            .cloned();
        let breakpoints = status
            .as_ref()
            .map(|status| {
                status
                    .breakpoints
                    .iter()
                    .rev()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let can_configure = self.model.can_configure();
        let operation_id = self
            .model
            .operation_id
            .clone()
            .unwrap_or_else(|| "尚未开始".into());
        let recovery_point = self
            .model
            .recovery_point
            .clone()
            .unwrap_or_else(|| "Core 返回后显示".into());
        let target_region = self
            .model
            .target
            .region
            .map(|region| {
                format!(
                    "{} × {} @ ({}, {})，来源局部物理像素",
                    region.width, region.height, region.x, region.y
                )
            })
            .unwrap_or_else(|| "完整来源（省略 region）".to_string());

        v_flex()
            .size_full()
            .px_6()
            .py_5()
            .gap_3()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_xl().font_semibold().child("长截图"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(state.map(LongCaptureStateUi::label).unwrap_or("准备")),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(self.model.target.label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("sourceId: {}", self.model.target.source_id)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(target_region),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · {}",
                                self.model.direction.label(),
                                self.model.mode.label()
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("operationId: {operation_id}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("recoveryPoint: {recovery_point}")),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child("方向"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("long-vertical")
                                    .small()
                                    .outline()
                                    .label("纵向")
                                    .selected(self.model.direction == LongDirectionUi::Vertical)
                                    .disabled(!can_configure)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.model.direction = LongDirectionUi::Vertical;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("long-horizontal")
                                    .small()
                                    .outline()
                                    .label("横向")
                                    .selected(self.model.direction == LongDirectionUi::Horizontal)
                                    .disabled(!can_configure)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.model.direction = LongDirectionUi::Horizontal;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(div().text_sm().font_semibold().child("模式"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("long-manual")
                                    .small()
                                    .outline()
                                    .label("手动追加")
                                    .selected(self.model.mode == LongModeUi::Manual)
                                    .disabled(!can_configure)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.model.mode = LongModeUi::Manual;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("long-automatic")
                                    .small()
                                    .outline()
                                    .label("自动滚动")
                                    .selected(self.model.mode == LongModeUi::Automatic)
                                    .disabled(!can_configure)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.model.mode = LongModeUi::Automatic;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        Progress::new("long-capture-progress")
                            .loading(
                                state.is_some_and(LongCaptureStateUi::is_active)
                                    && percent.is_none(),
                            )
                            .value((percent.unwrap_or(0.0) * 100.0) as f32)
                            .accessibility_label("长截图进度"),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "帧 {} · 有效 {} · 重复 {} · 断点 {}",
                                progress.captured_frames,
                                progress.unique_frames,
                                progress.duplicate_frames,
                                progress.breakpoint_count
                            ))
                            .child(format!(
                                "估算 {} × {}",
                                progress.estimated_width, progress.estimated_height
                            )),
                    )
                    .when_some(latest_frame, |this, frame| {
                        this.child(div().text_xs().text_color(theme.muted_foreground).child(
                            format!(
                                "最近帧 #{} · {} × {} · 重叠 {}px · {}",
                                frame.index,
                                frame.width,
                                frame.height,
                                frame.overlap_pixels,
                                if frame.duplicate {
                                    "重复"
                                } else if frame.breakpoint {
                                    "断点"
                                } else if frame.accepted {
                                    "已接收"
                                } else {
                                    "未接收"
                                }
                            ),
                        ))
                    })
                    .when(!breakpoints.is_empty(), |this| {
                        let lines = breakpoints
                            .into_iter()
                            .map(|breakpoint| {
                                format!(
                                    "#{} {} · 重叠 {}/{}px · {}",
                                    breakpoint.frame_index,
                                    breakpoint.reason,
                                    breakpoint.overlap_pixels,
                                    breakpoint.minimum_overlap_pixels,
                                    breakpoint.recovery
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        this.child(div().text_xs().text_color(theme.warning).child(lines))
                    }),
            )
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(theme.muted)
                    .text_sm()
                    .text_color(if self.model.error.is_some() {
                        theme.danger
                    } else {
                        theme.foreground
                    })
                    .child(self.model.message()),
            )
            .child(self.render_actions(cx))
    }
}

struct GifCaptureWindow {
    core: CoreClient,
    model: GifCaptureUiModel,
    fps_input: Entity<InputState>,
    duration_input: Entity<InputState>,
    max_width_input: Entity<InputState>,
    max_height_input: Entity<InputState>,
    max_frames_input: Entity<InputState>,
    max_bytes_input: Entity<InputState>,
    include_cursor: bool,
    close_requested: bool,
    allow_close: bool,
    _poll_task: Task<()>,
    _action_task: Task<()>,
    _countdown_task: Task<()>,
    _close_task: Task<()>,
}

impl GifCaptureWindow {
    fn new(target: CaptureOperationTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        exclude_window_from_capture(window);
        window.set_window_title("Kite GIF 录制");
        let fps_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("15")
                .clean_on_escape()
        });
        fps_input.update(cx, |input, cx| input.set_value("15", window, cx));
        let duration_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("5000")
                .clean_on_escape()
        });
        duration_input.update(cx, |input, cx| input.set_value("5000", window, cx));
        let max_width_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("1920")
                .clean_on_escape()
        });
        max_width_input.update(cx, |input, cx| input.set_value("1920", window, cx));
        let max_height_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("1080")
                .clean_on_escape()
        });
        max_height_input.update(cx, |input, cx| input.set_value("1080", window, cx));
        let max_frames_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("75")
                .clean_on_escape()
        });
        max_frames_input.update(cx, |input, cx| input.set_value("75", window, cx));
        let max_bytes_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("52428800")
                .clean_on_escape()
        });
        max_bytes_input.update(cx, |input, cx| input.set_value("52428800", window, cx));
        let weak_entity = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(entity) = weak_entity.upgrade() else {
                return true;
            };
            if entity.read(cx).allow_close {
                return true;
            }
            if entity.read(cx).close_requested {
                return false;
            }
            let (busy, has_operation, counting_down, terminal) = {
                let view = entity.read(cx);
                (
                    view.model.busy,
                    view.model.operation_id.is_some(),
                    view.model.is_counting_down(),
                    view.model.cleanup_confirmed(),
                )
            };
            if terminal || (!busy && !has_operation && !counting_down) {
                return true;
            }
            if has_operation || counting_down {
                entity.update(cx, |this, cx| this.request_close(window, cx));
            } else {
                entity.update(cx, |this, cx| {
                    this.model
                        .finish_action_with_error("操作正在启动，请等待启动完成后再关闭");
                    cx.notify();
                });
            }
            false
        });
        Self {
            core: CoreClient::new(),
            model: GifCaptureUiModel::new(target),
            fps_input,
            duration_input,
            max_width_input,
            max_height_input,
            max_frames_input,
            max_bytes_input,
            include_cursor: false,
            close_requested: false,
            allow_close: false,
            _poll_task: Task::ready(()),
            _action_task: Task::ready(()),
            _countdown_task: Task::ready(()),
            _close_task: Task::ready(()),
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_requested {
            return;
        }
        if self.model.cleanup_confirmed() {
            self.allow_close = true;
            window.remove_window();
            return;
        }
        if self.model.is_counting_down() {
            self.close_requested = true;
            self._countdown_task = Task::ready(());
            self.model.cancel_countdown();
            self.allow_close = true;
            cx.notify();
            window.remove_window();
            return;
        }
        let Some(operation_id) = self.model.operation_id.clone() else {
            self.allow_close = true;
            window.remove_window();
            return;
        };
        let cancel_needed = !self.model.state().is_some_and(GifCaptureStateUi::terminal);
        self.close_requested = true;
        self.model.begin_action(if cancel_needed {
            "正在取消 GIF 录制并等待临时文件清理…"
        } else {
            "录制已取消，正在等待临时文件清理…"
        });
        cx.notify();
        let core = self.core.clone();
        self._close_task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if cancel_needed {
                        core.invoke(
                            "recording.gif",
                            gif_operation_arguments(&operation_id, "cancel"),
                        )
                        .map_err(core_error_message)?;
                    }
                    let mut last_message = String::new();
                    for _ in 0..50 {
                        let result = core
                            .invoke(
                                "recording.gif",
                                gif_operation_arguments(&operation_id, "status"),
                            )
                            .map_err(core_error_message)?;
                        let state = result
                            .data
                            .get("state")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let message = result
                            .data
                            .get("progress")
                            .and_then(|progress| progress.get("message"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let terminal =
                            matches!(state.as_str(), "finished" | "cancelled" | "failed");
                        let cleaned = matches!(state.as_str(), "finished" | "failed")
                            || message.contains("removed");
                        if terminal && cleaned {
                            return Ok(result.data);
                        }
                        last_message = message;
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Err(format!(
                        "取消请求已发送，但未能在 5 秒内确认临时文件清理；最后状态：{last_message}"
                    ))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(value) => {
                    let _ = this.model.apply_status_value(value);
                    this.allow_close = true;
                    window.remove_window();
                }
                Err(error) => {
                    this.close_requested = false;
                    this.model
                        .finish_action_with_error(format!("关闭前取消失败：{error}"));
                    cx.notify();
                }
            });
        });
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_start() {
            return;
        }
        let fps = self.fps_input.read(cx).value().to_string();
        let duration_ms = self.duration_input.read(cx).value().to_string();
        let max_width = self.max_width_input.read(cx).value().to_string();
        let max_height = self.max_height_input.read(cx).value().to_string();
        let max_frames = self.max_frames_input.read(cx).value().to_string();
        let max_bytes = self.max_bytes_input.read(cx).value().to_string();
        let settings = match parse_gif_capture_settings(
            &fps,
            &duration_ms,
            &max_width,
            &max_height,
            &max_frames,
            &max_bytes,
        ) {
            Ok(settings) => settings,
            Err(error) => {
                self.model.finish_action_with_error(error);
                cx.notify();
                return;
            }
        };
        self.model.begin_countdown(GIF_COUNTDOWN_SECONDS);
        self.spawn_countdown(settings, cx);
    }

    fn spawn_countdown(&mut self, settings: GifCaptureForm, cx: &mut Context<Self>) {
        self._countdown_task = cx.spawn(async move |this, cx| {
            for remaining in (1..=GIF_COUNTDOWN_SECONDS).rev() {
                let active = this
                    .update(cx, |this, cx| {
                        if !this.model.is_counting_down() {
                            return false;
                        }
                        this.model.set_countdown_remaining(remaining);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !active {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
            let _ = this.update(cx, |this, cx| {
                if !this.model.is_counting_down() {
                    return;
                }
                this.model.complete_countdown();
                this.start_action(settings, cx);
            });
        });
    }

    fn start_action(&mut self, settings: GifCaptureForm, cx: &mut Context<Self>) {
        if !self.model.can_start() {
            return;
        }
        self.model.begin_action("倒计时结束，正在启动 GIF 录制…");
        let core = self.core.clone();
        let arguments =
            gif_start_arguments_with_limits(&self.model, &settings, self.include_cursor);
        self.spawn_action(core, arguments, cx);
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_pause() {
            return;
        }
        self.model.begin_action("正在暂停 GIF 录制…");
        self.invoke_control("pause", cx);
    }

    fn resume(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_resume() {
            return;
        }
        self.model.begin_action("正在恢复 GIF 录制…");
        self.invoke_control("resume", cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_stop() {
            return;
        }
        self.model.begin_action("正在停止并编码 GIF…");
        self.invoke_control("stop", cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_cancel() {
            return;
        }
        if self.model.is_counting_down() {
            self._countdown_task = Task::ready(());
            self.model.cancel_countdown();
            cx.notify();
            return;
        }
        self.model.begin_action("正在取消 GIF 录制…");
        self.invoke_control("cancel", cx);
    }

    fn invoke_control(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(operation_id) = self.model.operation_id.clone() else {
            self.model.finish_action_with_error("GIF 操作 ID 丢失");
            cx.notify();
            return;
        };
        let core = self.core.clone();
        let arguments = gif_operation_arguments(&operation_id, action);
        self.spawn_action(core, arguments, cx);
    }

    fn spawn_action(&mut self, core: CoreClient, arguments: Value, cx: &mut Context<Self>) {
        self._action_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke("recording.gif", arguments)
                        .map_err(core_operation_error)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(result) => match this.model.apply_status_value(result.data) {
                        Ok(()) => this.model.finish_action(),
                        Err(error) => this.model.finish_action_with_error(error),
                    },
                    Err(error) => this.model.apply_operation_error(error),
                }
                if this.model.should_poll() {
                    this.start_polling(cx);
                }
                cx.notify();
            });
        });
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        if !self.model.should_poll() {
            return;
        }
        let core = self.core.clone();
        self._poll_task = cx.spawn(async move |this, cx| {
            let mut consecutive_errors = 0u8;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Some(operation_id) = this
                    .update(cx, |this, _| {
                        this.model
                            .should_poll()
                            .then(|| this.model.operation_id.clone())
                            .flatten()
                    })
                    .ok()
                    .flatten()
                else {
                    break;
                };
                let core = core.clone();
                let result = cx
                    .background_spawn(async move {
                        core.invoke(
                            "recording.gif",
                            gif_operation_arguments(&operation_id, "status"),
                        )
                        .map_err(core_error_message)
                    })
                    .await;
                let keep_polling = this
                    .update(cx, |this, cx| {
                        match result {
                            Ok(result) => {
                                consecutive_errors = 0;
                                if let Err(error) = this.model.apply_status_value(result.data) {
                                    this.model.finish_action_with_error(error);
                                }
                            }
                            Err(error) => {
                                consecutive_errors = consecutive_errors.saturating_add(1);
                                this.model.finish_action_with_error(error);
                            }
                        }
                        cx.notify();
                        this.model.should_poll() && consecutive_errors < 3
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
            }
        });
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        if self.model.can_reset() {
            self.model.reset_for_new();
            cx.notify();
        }
    }

    fn open_preview(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .model
            .status
            .as_ref()
            .and_then(|status| status.asset.as_ref())
            .map(|asset| asset.path().to_path_buf())
        else {
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                if let Err(error) = open_capture_file_preview(path, "Kite GIF 预览", cx) {
                    show_capture_error(cx, error);
                }
            });
        })
        .detach();
    }

    fn open_external(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .model
            .status
            .as_ref()
            .and_then(|status| status.asset.as_ref())
            .map(|asset| asset.path().to_path_buf())
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    crate::windows_capability_ui::open_file(&path)
                        .map_err(|error| format!("无法打开 GIF：{error}"))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.model.finish_action_with_error(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(
                Button::new("gif-start")
                    .small()
                    .primary()
                    .label(if self.model.is_counting_down() {
                        "倒计时中…"
                    } else {
                        "开始录制"
                    })
                    .disabled(!self.model.can_start())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start(cx))),
            )
            .child(
                Button::new("gif-pause")
                    .small()
                    .outline()
                    .label("暂停")
                    .disabled(!self.model.can_pause())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pause(cx))),
            )
            .child(
                Button::new("gif-resume")
                    .small()
                    .outline()
                    .label("继续")
                    .disabled(!self.model.can_resume())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.resume(cx))),
            )
            .child(
                Button::new("gif-stop")
                    .small()
                    .primary()
                    .label("停止并编码")
                    .disabled(!self.model.can_stop())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx))),
            )
            .child(
                Button::new("gif-cancel")
                    .small()
                    .ghost()
                    .label(if self.model.is_counting_down() {
                        "取消倒计时"
                    } else {
                        "取消"
                    })
                    .disabled(!self.model.can_cancel())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx))),
            )
            .when(self.model.can_open_asset(), |row| {
                row.child(
                    Button::new("gif-preview")
                        .small()
                        .outline()
                        .label("预览 GIF")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_preview(cx))),
                )
                .child(
                    Button::new("gif-open-external")
                        .small()
                        .outline()
                        .label("系统打开")
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.open_external(cx)),
                        ),
                )
            })
            .when(self.model.can_reset(), |row| {
                row.child(
                    Button::new("gif-reset")
                        .small()
                        .ghost()
                        .label("重新录制")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reset(cx))),
                )
            })
            .into_any_element()
    }
}

impl Render for GifCaptureWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let state = self.model.state();
        let status = self.model.status.clone();
        let progress = status
            .as_ref()
            .map(|status| status.progress.clone())
            .unwrap_or_default();
        let percent = self.model.percent();
        let target_region = self
            .model
            .target
            .region
            .map(|region| {
                format!(
                    "{} × {} @ ({}, {})，来源局部物理像素",
                    region.width, region.height, region.x, region.y
                )
            })
            .unwrap_or_else(|| "完整来源（省略 region）".to_string());
        let operation_id = self
            .model
            .operation_id
            .clone()
            .unwrap_or_else(|| "尚未开始".into());
        let recovery_point = self
            .model
            .recovery_point
            .clone()
            .unwrap_or_else(|| "Core 返回后显示".into());
        let config = status.as_ref().map(|status| &status.config);
        let countdown = self.model.countdown_remaining();
        let input_u32 = |value: &str, fallback: u32| {
            value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|value| *value > 0)
                .unwrap_or(fallback)
        };
        let input_u64 = |value: &str, fallback: u64| {
            value
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0)
                .unwrap_or(fallback)
        };
        let fps = config
            .map(|config| config.fps)
            .filter(|fps| *fps > 0)
            .unwrap_or_else(|| input_u32(&self.fps_input.read(cx).value(), GIF_DEFAULT_FPS));
        let duration_ms = config
            .map(|config| config.duration_ms)
            .filter(|duration| *duration > 0)
            .unwrap_or_else(|| {
                input_u64(
                    &self.duration_input.read(cx).value(),
                    GIF_DEFAULT_DURATION_MS,
                )
            });
        let include_cursor = config
            .map(|config| config.include_cursor)
            .unwrap_or(self.include_cursor);
        let max_width = config
            .map(|config| config.max_width)
            .filter(|value| *value > 0)
            .unwrap_or_else(|| {
                input_u32(
                    &self.max_width_input.read(cx).value(),
                    GIF_DEFAULT_MAX_WIDTH,
                )
            });
        let max_height = config
            .map(|config| config.max_height)
            .filter(|value| *value > 0)
            .unwrap_or_else(|| {
                input_u32(
                    &self.max_height_input.read(cx).value(),
                    GIF_DEFAULT_MAX_HEIGHT,
                )
            });
        let max_frames = config
            .map(|config| config.max_frames)
            .filter(|value| *value > 0)
            .unwrap_or_else(|| {
                input_u32(
                    &self.max_frames_input.read(cx).value(),
                    GIF_DEFAULT_MAX_FRAMES,
                )
            });
        let max_bytes = config
            .map(|config| config.max_bytes)
            .filter(|value| *value > 0)
            .unwrap_or_else(|| {
                input_u64(
                    &self.max_bytes_input.read(cx).value(),
                    GIF_DEFAULT_MAX_BYTES,
                )
            });
        let limits = GifCaptureForm {
            fps,
            duration_ms,
            max_width,
            max_height,
            max_bytes,
            max_frames,
        };
        let state_label = countdown
            .map(|remaining| format!("倒计时 {remaining} 秒"))
            .or_else(|| state.map(|state| state.label().to_string()))
            .unwrap_or_else(|| "准备".to_string());

        v_flex()
            .size_full()
            .px_6()
            .py_5()
            .gap_3()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_xl().font_semibold().child("GIF 录制"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(state_label),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(self.model.target.label.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("sourceId: {}", self.model.target.source_id)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(target_region),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("operationId: {operation_id}")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("recoveryPoint: {recovery_point}")),
                    ),
            )
            .child(
                h_flex()
                    .gap_4()
                    .items_end()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().font_semibold().child("FPS（1–30）"))
                            .child(
                                Input::new(&self.fps_input)
                                    .aria_label("GIF FPS")
                                    .w(px(120.)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().font_semibold().child("时长 ms（1–30000）"))
                            .child(
                                Input::new(&self.duration_input)
                                    .aria_label("GIF 时长毫秒")
                                    .w(px(160.)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .pb_1()
                            .child(
                                Switch::new("gif-include-cursor")
                                    .checked(self.include_cursor)
                                    .small()
                                    .accessibility_label("GIF 包含鼠标指针")
                                    .on_click(cx.listener(|this, checked, _, cx| {
                                        if this.model.can_start() {
                                            this.include_cursor = *checked;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(div().text_sm().child("包含鼠标指针")),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("实际参数：{fps} FPS · {duration_ms} ms")),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_4()
                    .items_end()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child("最大宽度 px（1–4096）"),
                            )
                            .child(
                                Input::new(&self.max_width_input)
                                    .aria_label("GIF 最大宽度")
                                    .w(px(150.)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child("最大高度 px（1–4096）"),
                            )
                            .child(
                                Input::new(&self.max_height_input)
                                    .aria_label("GIF 最大高度")
                                    .w(px(150.)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().font_semibold().child("最大帧数（1–1800）"))
                            .child(
                                Input::new(&self.max_frames_input)
                                    .aria_label("GIF 最大帧数")
                                    .w(px(150.)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child("最大字节（1–268435456）"),
                            )
                            .child(
                                Input::new(&self.max_bytes_input)
                                    .aria_label("GIF 最大字节数")
                                    .w(px(190.)),
                            ),
                    ),
            )
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(limits.readable_limits()),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        Progress::new("gif-capture-progress")
                            .loading(
                                countdown.is_some()
                                    || state.is_some_and(|state| !state.terminal())
                                        && percent.is_none(),
                            )
                            .value((percent.unwrap_or(0.0) * 100.0) as f32)
                            .accessibility_label("GIF 录制进度"),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "采样 {} · 编码 {} · 丢弃 {}",
                                progress.sampled_frames,
                                progress.encoded_frames,
                                progress.dropped_frames
                            ))
                            .child(format!(
                                "{:.1}s · {} B · 游标 {}",
                                progress.elapsed_ms as f64 / 1000.0,
                                progress.encoded_bytes,
                                if include_cursor { "开" } else { "关" }
                            )),
                    )
                    .child(format!(
                        "错误帧间隔 {} · 排队 {}",
                        progress.missed_frame_intervals, progress.queued_frames
                    )),
            )
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(theme.muted)
                    .text_sm()
                    .text_color(if self.model.error.is_some() {
                        theme.danger
                    } else {
                        theme.foreground
                    })
                    .child(self.model.message()),
            )
            .when_some(
                status.as_ref().and_then(|status| status.asset.as_ref()),
                |this, asset| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("结果路径：{}", asset.path().display())),
                    )
                },
            )
            .child(self.render_actions(cx))
    }
}

fn annotation_rect_to_bounds(
    rect: AnnotationRect,
    image_bounds: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(image_bounds.origin.x.as_f32()
                + rect.x as f32 / image_width * image_bounds.size.width.as_f32()),
            px(image_bounds.origin.y.as_f32()
                + rect.y as f32 / image_height * image_bounds.size.height.as_f32()),
        ),
        size: size(
            px(rect.width as f32 / image_width * image_bounds.size.width.as_f32()),
            px(rect.height as f32 / image_height * image_bounds.size.height.as_f32()),
        ),
    }
}

fn image_point_to_local(
    image_point: AnnotationPoint,
    image_bounds: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> Point<Pixels> {
    point(
        px(image_bounds.origin.x.as_f32()
            + image_point.x as f32 / image_width * image_bounds.size.width.as_f32()),
        px(image_bounds.origin.y.as_f32()
            + image_point.y as f32 / image_height * image_bounds.size.height.as_f32()),
    )
}

fn normalized_annotation_rect(start: AnnotationPoint, end: AnnotationPoint) -> AnnotationRect {
    AnnotationRect {
        x: start.x.min(end.x),
        y: start.y.min(end.y),
        width: (start.x - end.x).abs(),
        height: (start.y - end.y).abs(),
    }
}

fn annotation_rect_positive(rect: AnnotationRect) -> bool {
    rect.width >= 2.0 && rect.height >= 2.0
}

fn annotation_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}

fn annotation_color(color: AnnotationColor) -> Hsla {
    rgba(u32::from_be_bytes([color.r, color.g, color.b, color.a])).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> CaptureRect {
        CaptureRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn pointer_mapping_crosses_mixed_dpi_displays_with_negative_origin() {
        let left = rect(-2400, -300, 2400, 1500);
        let right = rect(0, 0, 2560, 1440);

        assert_eq!(
            pointer_to_global_physical(960.0, 600.0, 1920.0, 1200.0, 2400, 1500, left),
            (-1200, 450)
        );
        assert_eq!(
            pointer_to_global_physical(160.0, 100.0, 2560.0 / 1.5, 1440.0 / 1.5, 2560, 1440, right),
            (240, 150)
        );

        let desktop = rect(-2400, -300, 4960, 1740);
        assert_eq!(
            normalized_selection_in_bounds(-1200, 450, 240, 150, desktop),
            rect(-1200, 150, 1440, 300)
        );
    }

    #[test]
    fn virtual_desktop_selection_clamps_negative_and_oversized_endpoints() {
        let desktop = rect(-2400, -300, 4960, 1740);
        assert_eq!(
            normalized_selection_in_bounds(-3000, -400, 3000, 2000, desktop),
            desktop
        );
    }

    #[test]
    fn moving_selection_can_cross_the_primary_display_boundary() {
        let desktop = rect(-2400, -300, 4960, 1740);
        let selection = rect(-100, 100, 200, 100);
        assert_eq!(
            move_selection(selection, 300, 0, desktop),
            rect(200, 100, 200, 100)
        );
    }

    #[test]
    fn frozen_frames_compose_across_negative_and_positive_displays() {
        let left_bounds = rect(-4, 0, 4, 3);
        let right_bounds = rect(0, 0, 4, 3);
        let left = Arc::new(RgbaImage::from_pixel(4, 3, image::Rgba([255, 0, 0, 255])));
        let right = Arc::new(RgbaImage::from_pixel(4, 3, image::Rgba([0, 0, 255, 255])));

        let composed = composite_frozen_selection(
            rect(-2, 0, 4, 3),
            [(left_bounds, left), (right_bounds, right)],
        )
        .expect("compose cross-display selection");

        assert_eq!(composed.dimensions(), (4, 3));
        for x in 0..2 {
            assert_eq!(composed.get_pixel(x, 1), &image::Rgba([255, 0, 0, 255]));
        }
        for x in 2..4 {
            assert_eq!(composed.get_pixel(x, 1), &image::Rgba([0, 0, 255, 255]));
        }
    }
    fn test_annotation_style() -> AnnotationStyle {
        AnnotationStyle {
            color: AnnotationColor {
                r: 239,
                g: 68,
                b: 68,
                a: 255,
            },
            stroke_width: 3.0,
            fill: false,
            opacity: 1.0,
        }
    }
    #[test]
    fn editor_tools_map_to_supported_core_annotations() {
        assert_eq!(EditorTool::ALL.len(), 12);
        assert!(EditorTool::ALL.contains(&EditorTool::Highlight));
        assert!(EditorTool::ALL.contains(&EditorTool::Blur));
        assert!(EditorTool::ALL.contains(&EditorTool::Number));

        let rect = AnnotationRect {
            x: 10.0,
            y: 20.0,
            width: 80.0,
            height: 40.0,
        };
        let blur = rect_annotation_operation(EditorTool::Blur, rect, test_annotation_style())
            .expect("blur operation");
        assert_eq!(blur.kind, AnnotationOperationKind::Blur);
        assert_eq!(blur.blur_radius, Some(16));

        let highlight = path_annotation_operation(
            EditorTool::Highlight,
            vec![
                AnnotationPoint { x: 10.0, y: 20.0 },
                AnnotationPoint { x: 80.0, y: 20.0 },
            ],
            test_annotation_style(),
        )
        .expect("highlight operation");
        assert_eq!(highlight.kind, AnnotationOperationKind::Highlight);
        assert!(highlight.style.stroke_width >= 8.0);
        assert!(highlight.style.opacity <= 0.45);

        let number = click_annotation_operation(
            EditorTool::Number,
            AnnotationPoint { x: 24.0, y: 32.0 },
            "",
            test_annotation_style(),
            4,
        )
        .expect("number operation");
        assert_eq!(number.kind, AnnotationOperationKind::Number);
        assert_eq!(number.number, Some(4));

        assert!(
            click_annotation_operation(
                EditorTool::Text,
                AnnotationPoint { x: 0.0, y: 0.0 },
                "   ",
                test_annotation_style(),
                1,
            )
            .is_none()
        );
    }

    #[test]
    fn editor_shortcuts_use_secondary_modifier_and_reject_conflicts() {
        fn secondary(shift: bool) -> Modifiers {
            let mut modifiers = Modifiers::default();
            #[cfg(target_os = "macos")]
            {
                modifiers.platform = true;
            }
            #[cfg(not(target_os = "macos"))]
            {
                modifiers.control = true;
            }
            modifiers.shift = shift;
            modifiers
        }

        assert_eq!(
            editor_shortcut("z", secondary(false)),
            Some(EditorShortcut::Undo)
        );
        assert_eq!(
            editor_shortcut("Z", secondary(true)),
            Some(EditorShortcut::Redo)
        );
        assert_eq!(
            editor_shortcut("y", secondary(false)),
            Some(EditorShortcut::Redo)
        );
        assert_eq!(
            editor_shortcut("c", secondary(false)),
            Some(EditorShortcut::Copy)
        );
        assert_eq!(
            editor_shortcut("s", secondary(false)),
            Some(EditorShortcut::Save)
        );

        let mut conflicting = secondary(false);
        conflicting.alt = true;
        assert_eq!(editor_shortcut("s", conflicting), None);
        assert_eq!(editor_shortcut("s", Modifiers::default()), None);
    }

    #[test]
    fn pin_opacity_and_layer_have_explicit_window_semantics() {
        assert_eq!(pin_window_opacity(0.65), 0.65);
        assert_eq!(pin_window_opacity(-1.0), 0.0);
        assert_eq!(pin_window_opacity(f64::NAN), 1.0);
        assert_eq!(pin_layer_label(4, 0.65), "贴图 · 层级 4 · 不透明度 65%");

        let mut entries = vec![(3, "created-later"), (0, "base"), (3, "created-earlier")];
        sort_pin_restore_entries(&mut entries, |(layer, _)| *layer);
        assert_eq!(entries[0].0, 0);
        assert_eq!(entries[1].0, 3);
        assert_eq!(entries[2].0, 3);
        assert_eq!(entries[1].1, "created-later");
        assert_eq!(entries[2].1, "created-earlier");
    }

    #[test]
    fn gif_limits_validate_and_expose_estimated_frame_cap() {
        let settings = parse_gif_capture_settings("15", "5000", "1920", "1080", "75", "52428800")
            .expect("valid gif limits");
        assert_eq!(settings.estimated_frames(), 75);
        assert_eq!(settings.effective_frame_cap(), 75);
        assert!(settings.readable_limits().contains("50 MiB"));
        assert!(settings.readable_limits().contains("最大 1920×1080"));

        assert!(parse_gif_capture_settings("15", "5000", "0", "1080", "75", "1").is_err());
        assert!(parse_gif_capture_settings("15", "5000", "4097", "1080", "75", "1").is_err());
        assert!(parse_gif_capture_settings("15", "5000", "1920", "1080", "1801", "1").is_err());
        assert!(
            parse_gif_capture_settings("15", "5000", "1920", "1080", "75", "268435457").is_err()
        );
    }

    #[test]
    fn gif_countdown_can_be_cancelled_without_starting_an_operation() {
        let mut model = GifCaptureUiModel::new(CaptureOperationTarget {
            source_id: "display-1".to_string(),
            region: None,
            label: "test source".to_string(),
        });
        model.begin_countdown(GIF_COUNTDOWN_SECONDS);
        assert!(model.is_counting_down());
        assert!(!model.can_start());
        assert!(model.can_cancel());
        assert!(!model.can_pause());
        assert!(model.message().contains("倒计时期间可取消"));

        model.set_countdown_remaining(2);
        assert_eq!(model.countdown_remaining(), Some(2));
        assert!(model.can_cancel());

        model.cancel_countdown();
        assert!(!model.is_counting_down());
        assert!(model.can_start());
        assert!(!model.can_cancel());
        assert!(model.operation_id.is_none());
        assert!(model.message().contains("未启动录制"));
    }

    #[test]
    fn gif_start_arguments_include_all_core_limits() {
        let model = GifCaptureUiModel::new(CaptureOperationTarget {
            source_id: "display-1".to_string(),
            region: None,
            label: "test source".to_string(),
        });
        let settings = GifCaptureForm {
            fps: 12,
            duration_ms: 4_000,
            max_width: 1_600,
            max_height: 900,
            max_bytes: 10_485_760,
            max_frames: 48,
        };
        let arguments = gif_start_arguments_with_limits(&model, &settings, true);
        assert_eq!(arguments["fps"], 12);
        assert_eq!(arguments["durationMs"], 4_000);
        assert_eq!(arguments["maxWidth"], 1_600);
        assert_eq!(arguments["maxHeight"], 900);
        assert_eq!(arguments["maxBytes"], 10_485_760);
        assert_eq!(arguments["maxFrames"], 48);
        assert_eq!(arguments["includeCursor"], true);
    }

    #[test]
    fn gif_cancelled_status_does_not_claim_cleanup_until_removed() {
        let mut model = GifCaptureUiModel::new(CaptureOperationTarget {
            source_id: "display-1".to_string(),
            region: None,
            label: "test source".to_string(),
        });
        let pending: Value = serde_json::from_str(
            r#"{
                "operationId": "gif-op-cleanup",
                "state": "cancelled",
                "cancellable": false,
                "recoveryPoint": "gif-op-cleanup",
                "progress": { "message": "Recording cancelled; temporary frames are being removed." },
                "config": { "fps": 15, "durationMs": 5000, "maxWidth": 1920, "maxHeight": 1080, "maxBytes": 52428800, "maxFrames": 75 }
            }"#,
        )
        .expect("cancelled status fixture");
        model.apply_status_value(pending).expect("cancelled status");
        assert!(model.state().is_some_and(GifCaptureStateUi::terminal));
        assert!(!model.cleanup_confirmed());

        let removed: Value = serde_json::from_str(
            r#"{
                "operationId": "gif-op-cleanup",
                "state": "cancelled",
                "cancellable": false,
                "recoveryPoint": "gif-op-cleanup",
                "progress": { "message": "Recording cancelled and temporary frames removed." },
                "config": { "fps": 15, "durationMs": 5000, "maxWidth": 1920, "maxHeight": 1080, "maxBytes": 52428800, "maxFrames": 75 }
            }"#,
        )
        .expect("removed status fixture");
        model.apply_status_value(removed).expect("removed status");
        assert!(model.cleanup_confirmed());
    }
}
