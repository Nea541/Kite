use std::fmt;
use std::time::Duration;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::*;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{
    Icon, MouseButton as TrayMouseButton, MouseButtonState, TrayIcon, TrayIconBuilder,
    TrayIconEvent,
};

use crate::capture_window;

const CAPTURE_MENU_ID: &str = "kite.capture";
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallErrorKind {
    AlreadyInstalled,
    HotKeyManager,
    HotKeyConflict,
    TrayMenu,
    TrayIcon,
    TrayBuild,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallError {
    kind: InstallErrorKind,
    detail: String,
}

impl InstallError {
    fn new(kind: InstallErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn kind(&self) -> InstallErrorKind {
        self.kind
    }
}

impl fmt::Display for InstallError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            InstallErrorKind::AlreadyInstalled => {
                formatter.write_str("截图系统集成已安装，拒绝重复安装")
            }
            InstallErrorKind::HotKeyManager => {
                write!(formatter, "全局快捷键初始化失败：{}", self.detail)
            }
            InstallErrorKind::HotKeyConflict => {
                write!(
                    formatter,
                    "Ctrl+Alt+S 注册失败（可能已被其它应用占用）：{}",
                    self.detail
                )
            }
            InstallErrorKind::TrayMenu => {
                write!(formatter, "托盘菜单创建失败：{}", self.detail)
            }
            InstallErrorKind::TrayIcon => {
                write!(formatter, "托盘图标创建失败：{}", self.detail)
            }
            InstallErrorKind::TrayBuild => {
                write!(formatter, "系统托盘初始化失败：{}", self.detail)
            }
        }
    }
}

impl std::error::Error for InstallError {}

struct CaptureIntegration {
    manager: Option<GlobalHotKeyManager>,
    hotkey: HotKey,
    tray: Option<TrayIcon>,
    event_task: Option<Task<()>>,
    quit_subscription: Option<Subscription>,
}

impl Global for CaptureIntegration {}

impl Drop for CaptureIntegration {
    fn drop(&mut self) {
        // Cancel the foreground poll before releasing the OS resources it observes.
        self.event_task.take();

        if let Some(manager) = self.manager.take()
            && let Err(error) = manager.unregister(self.hotkey)
        {
            eprintln!("Kite capture hotkey unregister failed: {error}");
        }

        if let Some(tray) = self.tray.take() {
            if let Err(error) = tray.set_visible(false) {
                eprintln!("Kite capture tray hide failed: {error}");
            }
            drop(tray);
        }

        // The app shutdown callback is already being drained in this path.
        self.quit_subscription.take();
        drain_shell_events();
    }
}

/// Installs Kite's Windows shell integration and gives ownership to the GPUI app.
///
/// The hotkey manager, tray icon, event polling task and quit subscription are
/// stored as one app global. Reinstalling is rejected before any new OS handle
/// is created; any partial tray setup unregisters the hotkey before returning.
pub(crate) fn install(cx: &mut App) -> Result<(), InstallError> {
    if cx.has_global::<CaptureIntegration>() {
        return Err(InstallError::new(
            InstallErrorKind::AlreadyInstalled,
            String::new(),
        ));
    }

    // A previous failed or removed integration must not replay events into the
    // newly installed hotkey/tray lifecycle.
    drain_shell_events();

    let manager = GlobalHotKeyManager::new()
        .map_err(|error| InstallError::new(InstallErrorKind::HotKeyManager, error.to_string()))?;
    let hotkey = capture_hotkey();
    manager.register(hotkey).map_err(|error| {
        let kind = if matches!(error, global_hotkey::Error::AlreadyRegistered(_)) {
            InstallErrorKind::HotKeyConflict
        } else {
            InstallErrorKind::HotKeyManager
        };
        InstallError::new(kind, error.to_string())
    })?;

    let tray = match build_tray() {
        Ok(tray) => tray,
        Err(error) => {
            rollback_hotkey(&manager, hotkey);
            return Err(error);
        }
    };

    let event_task = spawn_event_loop(cx, hotkey);
    let quit_subscription = cx.on_app_quit(|cx| {
        shutdown(cx);
        async {}
    });

    cx.set_global(CaptureIntegration {
        manager: Some(manager),
        hotkey,
        tray: Some(tray),
        event_task: Some(event_task),
        quit_subscription: Some(quit_subscription),
    });
    Ok(())
}

/// Removes shell integration through the minimal GPUI application lifecycle hook.
fn shutdown(cx: &mut App) {
    if cx.has_global::<CaptureIntegration>() {
        drop(cx.remove_global::<CaptureIntegration>());
    }
}

fn capture_hotkey() -> HotKey {
    HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyS)
}

fn build_tray() -> Result<TrayIcon, InstallError> {
    let menu = Menu::new();
    let capture_item = MenuItem::with_id(CAPTURE_MENU_ID, "截图…", true, None);
    menu.append(&capture_item)
        .map_err(|error| InstallError::new(InstallErrorKind::TrayMenu, error.to_string()))?;
    let icon = Icon::from_rgba(tray_icon_rgba(), 32, 32)
        .map_err(|error| InstallError::new(InstallErrorKind::TrayIcon, error.to_string()))?;
    TrayIconBuilder::new()
        .with_tooltip("Kite 截图 · Ctrl+Alt+S")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(icon)
        .build()
        .map_err(|error| InstallError::new(InstallErrorKind::TrayBuild, error.to_string()))
}

fn spawn_event_loop(cx: &App, hotkey: HotKey) -> Task<()> {
    cx.spawn(async move |cx| {
        loop {
            let mut capture_requested = false;
            while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
                if hotkey_event_requests_capture(event, hotkey) {
                    capture_requested = true;
                }
            }
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                if event.id().0 == CAPTURE_MENU_ID {
                    capture_requested = true;
                }
            }
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if tray_event_requests_capture(&event) {
                    capture_requested = true;
                }
            }
            if capture_requested {
                cx.update(capture_window::open_capture_overlay);
            }
            cx.background_executor().timer(EVENT_POLL_INTERVAL).await;
        }
    })
}

fn hotkey_event_requests_capture(event: GlobalHotKeyEvent, hotkey: HotKey) -> bool {
    event.id == hotkey.id() && event.state == HotKeyState::Pressed
}

fn tray_event_requests_capture(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: TrayMouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

fn rollback_hotkey(manager: &GlobalHotKeyManager, hotkey: HotKey) {
    if let Err(error) = manager.unregister(hotkey) {
        eprintln!("Kite capture hotkey rollback failed: {error}");
    }
    drain_shell_events();
}

fn drain_shell_events() {
    while GlobalHotKeyEvent::receiver().try_recv().is_ok() {}
    while MenuEvent::receiver().try_recv().is_ok() {}
    while TrayIconEvent::receiver().try_recv().is_ok() {}
}
fn tray_icon_rgba() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u8 {
        for x in 0..32u8 {
            let inside = (6..=25).contains(&x) && (6..=25).contains(&y);
            let corner = inside && ((x as i16 - 16).abs() + (y as i16 - 16).abs() < 15);
            rgba.extend_from_slice(if corner {
                &[0x38, 0x8b, 0xfd, 0xff]
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    rgba
}

#[cfg(test)]
mod capture_operation_tests {
    use kite_core::capture::CaptureRect;
    use kite_core::core_api::CoreError;
    use serde_json::Value;

    use crate::capture_window::{
        CaptureOperationTarget, GifCaptureStateUi, GifCaptureUiModel, LongCaptureStateUi,
        LongCaptureUiModel, LongDirectionUi, LongModeUi, core_operation_error,
        gif_operation_arguments, gif_start_arguments, long_operation_arguments,
        long_start_arguments, parse_gif_settings, window_capture_arguments,
    };

    fn target(region: Option<CaptureRect>) -> CaptureOperationTarget {
        CaptureOperationTarget {
            source_id: "display-1".to_string(),
            region,
            label: "test source".to_string(),
        }
    }

    fn capture_asset(format: &str, path: &str) -> Value {
        let mut value: Value = serde_json::from_str(
            r#"{
                "schemaVersion": 1,
                "assetId": "asset-1",
                "source": {"kind": "derived"},
                "width": 320,
                "height": 200,
                "scaleFactor": 1.0,
                "capturedAtUnixMs": 1,
                "tempPath": "",
                "format": "png",
                "byteLen": 123,
                "contentSha256": "0000000000000000000000000000000000000000000000000000000000000000"
            }"#,
        )
        .expect("capture asset fixture");
        value["tempPath"] = Value::String(path.to_string());
        value["format"] = Value::String(format.to_string());
        value
    }

    fn long_status(
        state: &str,
        mode: &str,
        at_end: bool,
        cancellable: bool,
        with_asset: bool,
    ) -> Value {
        let mut value: Value = serde_json::from_str(
            r#"{
                "schemaVersion": 1,
                "operationId": "long-op-1",
                "state": "running",
                "direction": "vertical",
                "mode": "manual",
                "sourceId": "display-1",
                "region": {"x": 10, "y": 20, "width": 320, "height": 200},
                "options": {},
                "createdAtUnixMs": 1,
                "updatedAtUnixMs": 2,
                "progress": {
                    "capturedFrames": 3,
                    "uniqueFrames": 2,
                    "duplicateFrames": 1,
                    "breakpointCount": 1,
                    "capturedPixels": 64000,
                    "estimatedWidth": 320,
                    "estimatedHeight": 360,
                    "percent": 0.5,
                    "atEnd": false,
                    "message": "capturing",
                    "updatedAtUnixMs": 2
                },
                "cancellable": true,
                "recoveryPoint": "C:/capture/long-op-1.json",
                "frames": [{
                    "index": 3,
                    "capturedAtUnixMs": 2,
                    "assetPath": "C:/capture/frame-3.png",
                    "width": 320,
                    "height": 200,
                    "overlapPixels": 4,
                    "duplicate": false,
                    "accepted": true,
                    "breakpoint": true
                }],
                "breakpoints": [{
                    "frameIndex": 3,
                    "reason": "low_overlap",
                    "overlapPixels": 4,
                    "minimumOverlapPixels": 8,
                    "recovery": "recapture"
                }],
                "duplicateStreak": 0,
                "totalExpectedFrames": 6,
                "changed": false
            }"#,
        )
        .expect("long status fixture");
        value["state"] = Value::String(state.to_string());
        value["mode"] = Value::String(mode.to_string());
        value["progress"]["atEnd"] = Value::Bool(at_end);
        value["cancellable"] = Value::Bool(cancellable);
        if with_asset {
            value["asset"] = capture_asset("png", "C:/capture/stitched.png");
        }
        value
    }

    fn gif_status(state: &str, cancellable: bool, with_asset: bool) -> Value {
        let mut value: Value = serde_json::from_str(
            r#"{
                "operationId": "gif-op-1",
                "state": "running",
                "progress": {
                    "capturedFrames": 12,
                    "sampledFrames": 8,
                    "encodedFrames": 5,
                    "queuedFrames": 1,
                    "droppedFrames": 2,
                    "missedFrameIntervals": 1,
                    "encodedBytes": 1024,
                    "elapsedMs": 2500,
                    "message": "recording"
                },
                "cancellable": true,
                "recoveryPoint": "gif-op-1",
                "config": {
                    "sourceId": "display-1",
                    "region": {"x": 0, "y": 0, "width": 640, "height": 480},
                    "fps": 15,
                    "durationMs": 5000,
                    "includeCursor": true,
                    "maxWidth": 1920,
                    "maxHeight": 1080,
                    "maxBytes": 52428800,
                    "maxFrames": 75
                },
                "createdAtUnixMs": 1,
                "updatedAtUnixMs": 2,
                "changed": false
            }"#,
        )
        .expect("gif status fixture");
        value["state"] = Value::String(state.to_string());
        value["cancellable"] = Value::Bool(cancellable);
        if with_asset {
            value["asset"] = capture_asset("gif", "C:/capture/result.gif");
        }
        value
    }

    #[test]
    fn long_status_parses_and_derives_action_availability() {
        let mut model = LongCaptureUiModel::new(target(Some(CaptureRect {
            x: 10,
            y: 20,
            width: 320,
            height: 200,
        })));

        model
            .apply_status_value(long_status("running", "manual", false, true, false))
            .expect("running long status");

        assert_eq!(model.operation_id.as_deref(), Some("long-op-1"));
        assert_eq!(
            model.recovery_point.as_deref(),
            Some("C:/capture/long-op-1.json")
        );
        assert!(model.can_manual_append());
        assert!(!model.can_auto_drive());
        assert!(model.can_finish());
        assert!(model.can_cancel());
        assert!(model.should_poll());
        assert_eq!(model.percent(), Some(0.5));
        assert_eq!(model.status.as_ref().unwrap().frames[0].index, 3);

        model
            .apply_status_value(long_status("finished", "manual", true, false, true))
            .expect("finished long status");
        assert!(!model.should_poll());
        assert!(!model.can_manual_append());
        assert!(model.can_open_asset());
        assert!(model.can_reset());
        model.reset();
        assert!(model.operation_id.is_none());
        assert!(model.recovery_point.is_none());
        assert!(model.status.is_none());
    }

    #[test]
    fn long_automatic_mode_gates_auto_drive_separately_from_manual_append() {
        let mut model = LongCaptureUiModel::new(target(None));
        model.mode = LongModeUi::Automatic;
        model
            .apply_status_value(long_status("running", "automatic", false, true, false))
            .expect("automatic long status");
        assert!(!model.can_manual_append());
        assert!(model.can_auto_drive());
        assert!(model.can_cancel());

        model.auto_driving = true;
        assert!(!model.can_auto_drive());
        assert!(model.can_stop_auto_drive());
    }

    #[test]
    fn operation_arguments_preserve_source_local_region_and_operation_id() {
        let region = CaptureRect {
            x: 12,
            y: 34,
            width: 320,
            height: 200,
        };
        let mut long_model = LongCaptureUiModel::new(target(Some(region)));
        long_model.direction = LongDirectionUi::Horizontal;
        let long = long_start_arguments(&long_model);
        assert_eq!(long["action"], "start");
        assert_eq!(long["sourceId"], "display-1");
        assert_eq!(long["region"]["x"], 12);
        assert_eq!(long["region"]["y"], 34);
        assert_eq!(long["direction"], "horizontal");
        assert_eq!(long["mode"], "manual");
        assert_eq!(
            long_operation_arguments("long-op-1", "append")["operationId"],
            "long-op-1"
        );

        long_model
            .apply_status_value(long_status("failed", "manual", false, false, false))
            .expect("failed long status");
        assert!(long_model.can_retry_same_operation());
        let retry = long_start_arguments(&long_model);
        assert_eq!(retry["action"], "start");
        assert_eq!(retry["operationId"], "long-op-1");
        let window_capture = window_capture_arguments("window:42");
        assert_eq!(window_capture["sourceId"], "window:42");
        assert_eq!(window_capture["includeCursor"], false);
        assert_eq!(window_capture["delayMs"], 0);

        let gif_model = GifCaptureUiModel::new(target(Some(region)));
        let gif = gif_start_arguments(&gif_model, 12, 4000, true);
        assert_eq!(gif["sourceId"], "display-1");
        assert_eq!(gif["region"]["width"], 320);
        assert_eq!(gif["fps"], 12);
        assert_eq!(gif["durationMs"], 4000);
        assert_eq!(gif["includeCursor"], true);
        assert_eq!(
            gif_operation_arguments("gif-op-1", "status")["action"],
            "status"
        );
    }

    #[test]
    fn gif_status_transitions_through_cancel_and_finished_asset() {
        let mut model = GifCaptureUiModel::new(target(None));
        model
            .apply_status_value(gif_status("running", true, false))
            .expect("running gif status");
        assert_eq!(model.operation_id.as_deref(), Some("gif-op-1"));
        assert_eq!(model.recovery_point.as_deref(), Some("gif-op-1"));
        assert!(model.can_pause());
        assert!(!model.can_resume());
        assert!(model.can_stop());
        assert!(model.can_cancel());
        assert!(model.should_poll());
        assert_eq!(model.percent(), Some(0.5));

        model
            .apply_status_value(gif_status("paused", true, false))
            .expect("paused gif status");
        assert!(!model.can_pause());
        assert!(model.can_resume());
        assert!(model.can_stop());
        assert!(model.can_cancel());

        model
            .apply_status_value(gif_status("cancelled", false, false))
            .expect("cancelled gif status");
        assert_eq!(model.state(), Some(GifCaptureStateUi::Cancelled));
        assert!(model.can_reset());
        assert!(!model.should_poll());
        model.reset_for_new();
        assert!(model.operation_id.is_none());
        assert!(model.recovery_point.is_none());
        assert!(model.status.is_none());
        assert!(model.can_start());

        model
            .apply_status_value(gif_status("finished", false, true))
            .expect("finished gif status");
        assert!(model.can_open_asset());
        assert!(model.can_reset());
        assert!(!model.should_poll());
    }

    #[test]
    fn core_error_details_restore_long_operation_identity_for_recovery_polling() {
        let mut model = LongCaptureUiModel::new(target(None));
        model.begin_action("starting long capture");
        let error = CoreError::new("capture_failed", "initial frame failed").with_details(
            serde_json::json!({
                "operationId": "long-op-recovered",
                "recoveryPoint": "C:/capture/recovery.json"
            }),
        );
        model.apply_operation_error(core_operation_error(error));

        assert_eq!(model.operation_id.as_deref(), Some("long-op-recovered"));
        assert_eq!(
            model.recovery_point.as_deref(),
            Some("C:/capture/recovery.json")
        );
        assert!(model.should_poll());
        assert!(model.message().contains("initial frame failed"));
    }

    #[test]
    fn gif_settings_reject_out_of_range_values() {
        assert_eq!(parse_gif_settings("1", "1"), Ok((1, 1)));
        assert_eq!(parse_gif_settings("30", "30000"), Ok((30, 30_000)));
        assert!(parse_gif_settings("0", "1000").is_err());
        assert!(parse_gif_settings("31", "1000").is_err());
        assert!(parse_gif_settings("15", "0").is_err());
        assert!(parse_gif_settings("15", "30001").is_err());
        assert!(parse_gif_settings("abc", "1000").is_err());
    }

    #[test]
    fn start_cancel_and_error_transitions_remain_visible_to_ui() {
        let mut long_model = LongCaptureUiModel::new(target(None));
        long_model.begin_action("starting long capture");
        assert!(long_model.busy);
        long_model.finish_action_with_error("capture.long unavailable");
        assert!(!long_model.busy);
        assert_eq!(long_model.message(), "capture.long unavailable");

        long_model.begin_action("retrying");
        long_model
            .apply_status_value(long_status("running", "manual", false, true, false))
            .expect("running long status");
        long_model.finish_action();
        long_model
            .apply_status_value(long_status("cancelled", "manual", true, false, false))
            .expect("cancelled long status");
        assert_eq!(long_model.state(), Some(LongCaptureStateUi::Cancelled));
        assert!(!long_model.should_poll());

        let mut gif_model = GifCaptureUiModel::new(target(None));
        gif_model.begin_action("starting gif");
        assert!(gif_model.busy);
        gif_model.finish_action_with_error("recording.gif unavailable");
        assert!(!gif_model.busy);
        assert_eq!(gif_model.message(), "recording.gif unavailable");
    }
}

#[cfg(test)]
mod shell_integration_tests {
    use super::*;
    use tray_icon::{Rect, TrayIconId, dpi};

    fn tray_click(button: TrayMouseButton, button_state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: TrayIconId::new("kite.test"),
            position: dpi::PhysicalPosition::default(),
            rect: Rect::default(),
            button,
            button_state,
        }
    }

    #[test]
    fn install_errors_keep_a_machine_readable_kind_and_chinese_message() {
        let cases = [
            (InstallErrorKind::AlreadyInstalled, "拒绝重复安装"),
            (InstallErrorKind::HotKeyManager, "全局快捷键初始化失败"),
            (InstallErrorKind::HotKeyConflict, "可能已被其它应用占用"),
            (InstallErrorKind::TrayMenu, "托盘菜单创建失败"),
            (InstallErrorKind::TrayIcon, "托盘图标创建失败"),
            (InstallErrorKind::TrayBuild, "系统托盘初始化失败"),
        ];

        for (kind, expected) in cases {
            let error = InstallError::new(kind, "detail");
            assert_eq!(error.kind(), kind);
            assert!(error.to_string().contains(expected));
        }
    }

    #[test]
    fn only_the_configured_hotkey_press_requests_capture() {
        let hotkey = capture_hotkey();
        assert!(hotkey_event_requests_capture(
            GlobalHotKeyEvent {
                id: hotkey.id(),
                state: HotKeyState::Pressed,
            },
            hotkey,
        ));
        assert!(!hotkey_event_requests_capture(
            GlobalHotKeyEvent {
                id: hotkey.id(),
                state: HotKeyState::Released,
            },
            hotkey,
        ));

        let other_hotkey = HotKey::new(None, Code::KeyA);
        assert!(!hotkey_event_requests_capture(
            GlobalHotKeyEvent {
                id: other_hotkey.id(),
                state: HotKeyState::Pressed,
            },
            hotkey,
        ));
    }

    #[test]
    fn only_left_button_release_requests_capture() {
        assert!(tray_event_requests_capture(&tray_click(
            TrayMouseButton::Left,
            MouseButtonState::Up,
        )));
        assert!(!tray_event_requests_capture(&tray_click(
            TrayMouseButton::Left,
            MouseButtonState::Down,
        )));
        assert!(!tray_event_requests_capture(&tray_click(
            TrayMouseButton::Right,
            MouseButtonState::Up,
        )));
    }
}
