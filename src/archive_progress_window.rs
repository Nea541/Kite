use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_channel::mpsc::{self, UnboundedSender};
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kite_core::core_api::{CoreClient, CoreError, CoreRequest, CoreResult};
use serde_json::Value;

const POLL_INTERVAL: Duration = Duration::from_millis(80);

#[derive(Clone, Debug)]
struct OperationSnapshot {
    operation_id: String,
    state: String,
    phase: String,
    processed_bytes: u64,
    total_bytes: Option<u64>,
    indeterminate: bool,
    current_path: Option<String>,
    destination: Option<PathBuf>,
    error: Option<String>,
    next_event_seq: u64,
}

impl OperationSnapshot {
    fn parse(result: &CoreResult) -> Result<Self, String> {
        Self::from_value(&result.data)
    }

    fn from_value(data: &Value) -> Result<Self, String> {
        let operation = data
            .get("operation")
            .and_then(Value::as_object)
            .ok_or_else(|| "Core API 未返回 archive operation 快照".to_string())?;
        let operation_id = operation
            .get("operation_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Core API 未返回 archive operation id".to_string())?
            .to_string();
        let state = operation
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| "Core API 未返回 archive operation state".to_string())?
            .to_string();
        let phase = operation
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("preparing")
            .to_string();
        let progress = operation.get("progress");
        let processed_bytes = progress
            .and_then(|progress| progress.get("processed_bytes"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let total_bytes = progress
            .and_then(|progress| progress.get("total_bytes"))
            .and_then(Value::as_u64);
        let indeterminate = progress
            .and_then(|progress| progress.get("indeterminate"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let current_path = progress
            .and_then(|progress| progress.get("current_path"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let destination = operation
            .get("result")
            .and_then(|result| {
                result
                    .get("destination")
                    .or_else(|| result.get("destination_directory"))
            })
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let error = operation
            .get("error")
            .filter(|error| !error.is_null())
            .map(format_operation_error);
        let next_event_seq = data
            .get("next_event_seq")
            .and_then(Value::as_u64)
            .unwrap_or(1);

        Ok(Self {
            operation_id,
            state,
            phase,
            processed_bytes,
            total_bytes,
            indeterminate,
            current_path,
            destination,
            error,
            next_event_seq,
        })
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "succeeded" | "failed" | "cancelled" | "timed_out"
        )
    }

    fn completion(&self) -> Result<PathBuf, String> {
        match self.state.as_str() {
            "succeeded" => self
                .destination
                .clone()
                .ok_or_else(|| "Core API 未返回归档操作的最终目标路径".to_string()),
            "cancelled" => Err(self
                .error
                .clone()
                .unwrap_or_else(|| "归档操作已取消".to_string())),
            "timed_out" => Err(self
                .error
                .clone()
                .unwrap_or_else(|| "归档操作超时".to_string())),
            "failed" => Err(self
                .error
                .clone()
                .unwrap_or_else(|| "归档操作失败".to_string())),
            _ => Err("归档操作尚未结束".to_string()),
        }
    }

    fn running_status(&self, operation: &'static str) -> String {
        if self.state == "queued" {
            return "等待开始…".to_string();
        }
        if self.state == "cancelling" {
            return "正在取消…".to_string();
        }
        match self.phase.as_str() {
            "preparing" => "正在准备…".to_string(),
            "validating" => "正在检查输入…".to_string(),
            "scanning" => "正在扫描…".to_string(),
            "working" => format!("正在{operation}…"),
            "finalizing" => "正在校验结果…".to_string(),
            "committing" => "正在提交结果…".to_string(),
            "cleanup" => "正在清理…".to_string(),
            _ => format!("正在{operation}…"),
        }
    }
}

enum Update {
    Snapshot(OperationSnapshot),
    Finished(Result<PathBuf, String>),
}

#[derive(Clone)]
struct ProgressSender(UnboundedSender<Update>);

impl ProgressSender {
    fn report(&self, snapshot: OperationSnapshot) {
        let _ = self.0.unbounded_send(Update::Snapshot(snapshot));
    }

    fn finish(&self, result: &Result<PathBuf, String>) {
        let _ = self.0.unbounded_send(Update::Finished(result.clone()));
    }
}

pub(crate) struct ArchiveProgress {
    sender: ProgressSender,
    core_client: CoreClient,
    operation_id: String,
    cancel_requested: Arc<AtomicBool>,
    initial: OperationSnapshot,
}

impl ArchiveProgress {
    pub(crate) async fn drive(self) -> Result<PathBuf, String> {
        let mut after_event_seq = self.initial.next_event_seq;
        if self.initial.is_terminal() {
            return self.initial.completion();
        }

        loop {
            if self.cancel_requested.swap(false, Ordering::SeqCst) {
                match self.core_client.invoke_request(CoreRequest::ArchiveCancel {
                    operation_id: self.operation_id.clone(),
                    wait_ms: Some(0),
                }) {
                    Ok(result) => {
                        let snapshot = match OperationSnapshot::parse(&result) {
                            Ok(snapshot) => snapshot,
                            Err(error) => {
                                self.sender.finish(&Err(error.clone()));
                                return Err(error);
                            }
                        };
                        after_event_seq = after_event_seq.max(snapshot.next_event_seq);
                        let terminal = snapshot.is_terminal();
                        let completion = terminal.then(|| snapshot.completion());
                        self.sender.report(snapshot);
                        if let Some(result) = completion {
                            return result;
                        }
                    }
                    Err(error) => {
                        let error = format_core_error(&error);
                        self.sender.finish(&Err(error.clone()));
                        return Err(error);
                    }
                }
            }

            match self.core_client.invoke_request(CoreRequest::ArchiveStatus {
                operation_id: self.operation_id.clone(),
                after_event_seq: Some(after_event_seq),
                wait_ms: Some(0),
                include_events: Some(true),
            }) {
                Ok(result) => {
                    let snapshot = match OperationSnapshot::parse(&result) {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            self.sender.finish(&Err(error.clone()));
                            return Err(error);
                        }
                    };
                    after_event_seq = after_event_seq.max(snapshot.next_event_seq);
                    let terminal = snapshot.is_terminal();
                    let completion = terminal.then(|| snapshot.completion());
                    self.sender.report(snapshot);
                    if let Some(result) = completion {
                        return result;
                    }
                }
                Err(error) => {
                    let error = format_core_error(&error);
                    self.sender.finish(&Err(error.clone()));
                    return Err(error);
                }
            }

            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

pub(crate) fn create(
    source: &Path,
    format: &'static str,
    format_label: &'static str,
    cx: &mut App,
) -> Result<ArchiveProgress, String> {
    start_operation(
        "压缩",
        format_label,
        source,
        None,
        create_request(source, format),
        cx,
    )
}

pub(crate) fn extract(
    source: &Path,
    destination: Option<&Path>,
    cx: &mut App,
) -> Result<ArchiveProgress, String> {
    start_operation(
        "解压",
        "归档",
        source,
        destination.map(Path::to_path_buf),
        extract_request(source, destination),
        cx,
    )
}

fn create_request(source: &Path, format: &str) -> CoreRequest {
    CoreRequest::ArchiveCreate {
        sources: vec![source.to_string_lossy().into_owned()],
        destination_mode: Some("auto".to_string()),
        destination: None,
        format: format.to_string(),
        path_mode: None,
        include_hidden: None,
        overwrite: Some("unique".to_string()),
        preserve_times: Some(true),
        wait_ms: Some(0),
        operation_timeout_ms: None,
        limits: None,
    }
}

fn extract_request(source: &Path, destination: Option<&Path>) -> CoreRequest {
    let (destination_mode, destination_directory, overwrite) = match destination {
        Some(destination) => (
            "explicit_directory".to_string(),
            Some(destination.to_string_lossy().into_owned()),
            "fail".to_string(),
        ),
        None => ("auto_folder".to_string(), None, "unique".to_string()),
    };
    CoreRequest::ArchiveExtract {
        source: source.to_string_lossy().into_owned(),
        format: None,
        destination_mode,
        destination_directory,
        overwrite: Some(overwrite),
        preserve_times: Some(true),
        wait_ms: Some(0),
        operation_timeout_ms: None,
        limits: None,
    }
}

fn start_operation(
    operation: &'static str,
    format: &'static str,
    source: &Path,
    destination: Option<PathBuf>,
    request: CoreRequest,
    cx: &mut App,
) -> Result<ArchiveProgress, String> {
    let core_client = CoreClient::new();
    let result = core_client
        .invoke_request(request)
        .map_err(|error| format_core_error(&error))?;
    let initial = OperationSnapshot::parse(&result)?;
    let operation_id = initial.operation_id.clone();
    let cancel_requested = Arc::new(AtomicBool::new(false));
    let (sender, mut receiver) = mpsc::unbounded();
    let progress_sender = ProgressSender(sender);
    let source = source.to_path_buf();
    let view_initial = initial.clone();
    let view_cancel_requested = cancel_requested.clone();

    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(format!("Kite {operation}进度").into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(560.), px(340.)), cx)),
        window_min_size: Some(size(px(500.), px(330.))),
        ..Default::default()
    };

    if let Err(error) = gpui_kit::open_window(options, cx, move |_, cx| {
        cx.new(|cx| {
            cx.spawn(async move |this, cx| {
                while let Ok(update) = receiver.recv().await {
                    if this
                        .update(cx, |view: &mut ArchiveProgressWindow, cx| {
                            view.apply(update);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            ArchiveProgressWindow::new(
                operation,
                format,
                source,
                destination,
                view_initial,
                view_cancel_requested,
            )
        })
    }) {
        let _ = core_client.invoke_request(CoreRequest::ArchiveCancel {
            operation_id: operation_id.clone(),
            wait_ms: Some(0),
        });
        return Err(format!("无法打开{operation}进度窗口：{error}"));
    }

    Ok(ArchiveProgress {
        sender: progress_sender,
        core_client,
        operation_id,
        cancel_requested,
        initial,
    })
}

struct ArchiveProgressWindow {
    operation: &'static str,
    format: &'static str,
    source: PathBuf,
    destination: Option<PathBuf>,
    status: SharedString,
    bytes: Option<(u64, Option<u64>)>,
    indeterminate: bool,
    current_path: Option<SharedString>,
    result: Option<Result<(), String>>,
    error_detail: Option<SharedString>,
    started: Instant,
    ended: Option<Instant>,
    cancel_requested: Arc<AtomicBool>,
    cancelling: bool,
}

impl ArchiveProgressWindow {
    fn new(
        operation: &'static str,
        format: &'static str,
        source: PathBuf,
        destination: Option<PathBuf>,
        initial: OperationSnapshot,
        cancel_requested: Arc<AtomicBool>,
    ) -> Self {
        let mut view = Self {
            operation,
            format,
            source,
            destination,
            status: SharedString::from("正在准备…"),
            bytes: None,
            indeterminate: false,
            current_path: None,
            result: None,
            error_detail: None,
            started: Instant::now(),
            ended: None,
            cancel_requested,
            cancelling: false,
        };
        view.apply_snapshot(initial);
        view
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Snapshot(snapshot) => self.apply_snapshot(snapshot),
            Update::Finished(result) => self.apply_finished(result),
        }
    }

    fn apply_snapshot(&mut self, snapshot: OperationSnapshot) {
        self.bytes = Some((snapshot.processed_bytes, snapshot.total_bytes));
        self.indeterminate = snapshot.indeterminate;
        self.current_path = snapshot.current_path.clone().map(SharedString::from);
        if let Some(destination) = snapshot.destination.as_ref() {
            self.destination = Some(destination.clone());
        }

        if snapshot.is_terminal() {
            self.ended = Some(Instant::now());
            self.status = format!(
                "{}{}",
                self.operation,
                match snapshot.state.as_str() {
                    "succeeded" => "完成",
                    "cancelled" => "已取消",
                    "timed_out" => "超时",
                    _ => "失败",
                }
            )
            .into();
            let completion = snapshot.completion();
            if let Ok(destination) = &completion {
                self.destination = Some(destination.clone());
            }
            if let Err(error) = &completion {
                self.error_detail = Some(error.clone().into());
            }
            self.result = Some(completion.map(|_| ()));
        } else {
            self.cancelling = self.cancelling || snapshot.state == "cancelling";
            self.status = snapshot.running_status(self.operation).into();
        }
    }

    fn apply_finished(&mut self, result: Result<PathBuf, String>) {
        self.ended = Some(Instant::now());
        self.status = format!(
            "{}{}",
            self.operation,
            if result.is_ok() { "完成" } else { "失败" }
        )
        .into();
        if let Ok(destination) = &result {
            self.destination = Some(destination.clone());
        }
        if let Err(error) = &result {
            self.error_detail = Some(error.clone().into());
        }
        self.result = Some(result.map(|_| ()));
    }

    fn request_cancel(&mut self, cx: &mut Context<Self>) {
        if self.result.is_some() || self.cancelling {
            return;
        }
        self.cancelling = true;
        self.cancel_requested.store(true, Ordering::SeqCst);
        self.status = "正在取消…".into();
        cx.notify();
    }

    fn percentage(&self) -> Option<u8> {
        if matches!(self.result, Some(Ok(()))) {
            return Some(100);
        }
        if self.indeterminate {
            return None;
        }
        self.bytes.and_then(|(processed, total)| {
            total
                .filter(|&total| total > 0)
                .map(|total| ((u128::from(processed) * 100 / u128::from(total)).min(99)) as u8)
        })
    }
}

impl Render for ArchiveProgressWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let percent = self.percentage();
        let failed = matches!(self.result, Some(Err(_)));
        let running = self.result.is_none();
        let elapsed = self
            .ended
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .as_secs();
        let amount = self.bytes.map(|(processed, total)| match total {
            Some(total) => format!("{} / {}", format_size(processed), format_size(total)),
            None => format!("已处理 {}", format_size(processed)),
        });

        v_flex()
            .size_full()
            .px_5()
            .py_4()
            .gap_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_lg().font_semibold().child(self.status.clone()))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(self.format),
                            ),
                    )
                    .child(
                        Progress::new("archive-progress")
                            .loading(running && percent.is_none())
                            .value(percent.unwrap_or(0) as f32)
                            .when(failed, |bar| bar.color(theme.danger))
                            .accessibility_label(SharedString::from(format!(
                                "{}进度",
                                self.operation
                            ))),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(div().child(percent.map_or_else(
                                || amount.clone().unwrap_or_default(),
                                |percent| {
                                    amount.as_ref().map_or_else(
                                        || format!("{percent}%"),
                                        |amount| format!("{percent}% · {amount}"),
                                    )
                                },
                            )))
                            .child(div().child(format!(
                                "用时 {:02}:{:02}",
                                elapsed / 60,
                                elapsed % 60
                            ))),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .pt_3()
                    .child(path_row(
                        "archive-source",
                        "源项目",
                        Some(&self.source),
                        theme.muted_foreground,
                    ))
                    .child(path_row(
                        "archive-target",
                        "目标",
                        self.destination.as_deref(),
                        theme.muted_foreground,
                    ))
                    .when_some(self.current_path.clone(), |this, current_path| {
                        this.child(text_row(
                            "archive-current",
                            "当前",
                            current_path,
                            theme.muted_foreground,
                        ))
                    }),
            )
            .when_some(self.error_detail.clone(), |this, error| {
                this.child(
                    div()
                        .id("archive-error")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(error),
                )
            })
            .child(
                h_flex()
                    .mt_auto()
                    .justify_end()
                    .gap_2()
                    .when(running, |this| {
                        this.child(
                            Button::new("archive-progress-cancel")
                                .outline()
                                .label(if self.cancelling {
                                    "取消中…"
                                } else {
                                    "取消"
                                })
                                .disabled(self.cancelling)
                                .on_click(cx.listener(|this, _, _, cx| this.request_cancel(cx))),
                        )
                    })
                    .child(
                        Button::new("archive-progress-close")
                            .outline()
                            .label(if running { "隐藏" } else { "关闭" })
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
    }
}

fn text_row(
    id: &'static str,
    label: &'static str,
    text: SharedString,
    muted: Hsla,
) -> impl IntoElement {
    h_flex()
        .items_center()
        .gap_3()
        .text_sm()
        .child(
            div()
                .w(px(56.))
                .flex_shrink_0()
                .text_color(muted)
                .child(label),
        )
        .child(div().id(id).flex_1().min_w_0().truncate().child(text))
}

fn path_row(
    id: &'static str,
    label: &'static str,
    path: Option<&Path>,
    muted: Hsla,
) -> impl IntoElement {
    let path = SharedString::from(path.map_or_else(
        || "由 Core 自动选择".to_owned(),
        |path| path.display().to_string(),
    ));
    h_flex()
        .items_center()
        .gap_3()
        .text_sm()
        .child(
            div()
                .w(px(56.))
                .flex_shrink_0()
                .text_color(muted)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .truncate()
                .child(path.clone())
                .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx)),
        )
}

fn format_operation_error(error: &Value) -> String {
    let code = error.get("code").and_then(Value::as_str).unwrap_or("");
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("归档操作失败");
    let recovery = error
        .get("recovery")
        .and_then(Value::as_str)
        .filter(|recovery| !recovery.is_empty());
    let mut text = if code.is_empty() {
        message.to_string()
    } else {
        format!("{code}: {message}")
    };
    if let Some(recovery) = recovery {
        text.push_str("\n");
        text.push_str(recovery);
    }
    text
}

fn format_core_error(error: &CoreError) -> String {
    error.recovery.as_deref().map_or_else(
        || format!("{}: {}", error.code, error.message),
        |recovery| format!("{}: {}\n{}", error.code, error.message, recovery),
    )
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::{OperationSnapshot, create_request, extract_request, format_size};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn create_request_uses_archive_create_auto_unique() {
        let (tool, arguments) = create_request(Path::new(r"C:\work\sample"), "zip").into_parts();
        assert_eq!(tool, "archive_create");
        assert_eq!(arguments["destination_mode"], "auto");
        assert_eq!(arguments["overwrite"], "unique");
        assert_eq!(arguments["format"], "zip");
        assert_eq!(arguments["wait_ms"], 0);
    }

    #[test]
    fn extract_request_uses_auto_folder_unique_or_explicit_fail() {
        let (tool, arguments) =
            extract_request(Path::new(r"C:\work\sample.zip"), None).into_parts();
        assert_eq!(tool, "archive_extract");
        assert_eq!(arguments["destination_mode"], "auto_folder");
        assert_eq!(arguments["overwrite"], "unique");
        assert!(arguments["format"].is_null());

        let (tool, arguments) = extract_request(
            Path::new(r"C:\work\sample.zip"),
            Some(Path::new(r"C:\work\output")),
        )
        .into_parts();
        assert_eq!(tool, "archive_extract");
        assert_eq!(arguments["destination_mode"], "explicit_directory");
        assert_eq!(arguments["destination_directory"], r"C:\work\output");
        assert_eq!(arguments["overwrite"], "fail");
    }

    #[test]
    fn operation_snapshot_maps_progress_and_terminal_destination() {
        let snapshot = OperationSnapshot::from_value(&json!({
            "operation": {
                "operation_id": "arop_test",
                "state": "running",
                "phase": "working",
                "progress": {
                    "processed_bytes": 40,
                    "total_bytes": 100,
                    "indeterminate": false,
                    "current_path": "sample/file.txt"
                },
                "result": null,
                "error": null
            },
            "events": [],
            "next_event_seq": 7
        }))
        .expect("parse running snapshot");
        assert_eq!(snapshot.operation_id, "arop_test");
        assert_eq!(snapshot.processed_bytes, 40);
        assert_eq!(snapshot.total_bytes, Some(100));
        assert_eq!(snapshot.current_path.as_deref(), Some("sample/file.txt"));
        assert!(!snapshot.is_terminal());

        let snapshot = OperationSnapshot::from_value(&json!({
            "operation": {
                "operation_id": "arop_test",
                "state": "succeeded",
                "phase": "cleanup",
                "progress": {
                    "processed_bytes": 100,
                    "total_bytes": 100,
                    "indeterminate": false,
                    "current_path": null
                },
                "result": {
                    "destination_directory": r"C:\work\sample"
                },
                "error": null
            },
            "events": [],
            "next_event_seq": 9
        }))
        .expect("parse terminal snapshot");
        assert!(snapshot.is_terminal());
        assert_eq!(
            snapshot.completion().expect("completed destination"),
            Path::new(r"C:\work\sample")
        );
    }

    #[test]
    fn failure_snapshot_surfaces_structured_error() {
        let snapshot = OperationSnapshot::from_value(&json!({
            "operation": {
                "operation_id": "arop_test",
                "state": "failed",
                "phase": "cleanup",
                "progress": {
                    "processed_bytes": 0,
                    "total_bytes": 0,
                    "indeterminate": false,
                    "current_path": null
                },
                "result": null,
                "error": {
                    "code": "archive_destination_conflict",
                    "message": "destination exists",
                    "recovery": "Choose a unique destination."
                }
            },
            "events": [],
            "next_event_seq": 3
        }))
        .expect("parse failed snapshot");
        let error = snapshot.completion().expect_err("terminal failure");
        assert!(error.contains("archive_destination_conflict"));
        assert!(error.contains("Choose a unique destination."));
    }

    #[test]
    fn byte_formatting_is_presentation_only() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(10 * 1024), "10 KB");
    }
}
