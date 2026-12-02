use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_channel::mpsc::{self, UnboundedSender};
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kite_core::core_api::{CoreClient, CoreError, CoreRequest, CoreResult, ExecutionContext};
use serde_json::Value;

const POLL_INTERVAL: Duration = Duration::from_millis(80);
static NEXT_UI_FILES_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileOperationKind {
    Copy,
    Move,
    Delete,
}

impl FileOperationKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Copy => "复制",
            Self::Move => "移动",
            Self::Delete => "移到回收站",
        }
    }
}

#[derive(Clone, Debug, Default)]
struct FilesTotals {
    items: Option<u64>,
    bytes: Option<u64>,
}

#[derive(Clone, Debug, Default)]
struct FilesProgress {
    completed_items: u64,
    completed_bytes: u64,
    current_source: Option<String>,
    current_destination: Option<String>,
    indeterminate: bool,
}

#[derive(Clone, Debug, Default)]
struct FilesSummary {
    completed: u64,
    skipped: u64,
    failed: u64,
    copied: u64,
    moved: u64,
    deleted: u64,
    renamed: u64,
}

#[derive(Clone, Debug, Default)]
struct FilesRecovery {
    completed_sources: Vec<String>,
}

#[derive(Clone, Debug)]
struct FilesItemError {
    code: String,
    message: String,
    recovery: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct FilesOperationView {
    operation_id: String,
    kind: String,
    state: String,
    phase: String,
    cancel_requested: bool,
    totals: FilesTotals,
    progress: FilesProgress,
    summary: FilesSummary,
    items: Vec<FilesItemError>,
    recovery: FilesRecovery,
}

impl FilesOperationView {
    fn parse(result: &CoreResult) -> Result<Self, String> {
        Self::from_value(&result.data)
    }

    fn from_value(data: &Value) -> Result<Self, String> {
        let snapshot = data
            .get("operation")
            .unwrap_or(data)
            .as_object()
            .ok_or_else(|| "Core API 未返回 files operation 快照".to_string())?;
        let operation_id = snapshot
            .get("operation_id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Core API 未返回 files operation id".to_string())?
            .to_string();
        let kind = snapshot
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| "Core API 未返回 files operation kind".to_string())?
            .to_string();
        let state = snapshot
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| "Core API 未返回 files operation state".to_string())?
            .to_string();
        let phase = snapshot
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("queued")
            .to_string();
        let cancel_requested = snapshot
            .get("cancel_requested")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let totals = FilesTotals {
            items: snapshot
                .get("totals")
                .and_then(|totals| totals.get("items"))
                .and_then(Value::as_u64),
            bytes: snapshot
                .get("totals")
                .and_then(|totals| totals.get("bytes"))
                .and_then(Value::as_u64),
        };
        let progress = snapshot.get("progress");
        let files_progress = FilesProgress {
            completed_items: progress
                .and_then(|progress| progress.get("completed_items"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            completed_bytes: progress
                .and_then(|progress| progress.get("completed_bytes"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
            current_source: progress
                .and_then(|progress| progress.get("current_source"))
                .and_then(Value::as_str)
                .map(str::to_string),
            current_destination: progress
                .and_then(|progress| progress.get("current_destination"))
                .and_then(Value::as_str)
                .map(str::to_string),
            indeterminate: progress
                .and_then(|progress| progress.get("indeterminate"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let summary = snapshot.get("summary");
        let files_summary = FilesSummary {
            completed: summary_u64(summary, "completed"),
            skipped: summary_u64(summary, "skipped"),
            failed: summary_u64(summary, "failed"),
            copied: summary_u64(summary, "copied"),
            moved: summary_u64(summary, "moved"),
            deleted: summary_u64(summary, "deleted"),
            renamed: summary_u64(summary, "renamed"),
        };
        let items = snapshot
            .get("items")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(parse_item_error).collect())
            .unwrap_or_default();
        let recovery = snapshot.get("recovery");
        let files_recovery = FilesRecovery {
            completed_sources: string_array(recovery, "completed_sources"),
        };

        Ok(Self {
            operation_id,
            kind,
            state,
            phase,
            cancel_requested,
            totals,
            progress: files_progress,
            summary: files_summary,
            items,
            recovery: files_recovery,
        })
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.state.as_str(),
            "completed" | "partial" | "failed" | "cancelled"
        )
    }

    pub(crate) fn is_success(&self) -> bool {
        self.state == "completed"
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.state == "cancelled"
    }

    pub(crate) fn completed_count(&self) -> u64 {
        match self.kind.as_str() {
            "copy" => self.summary.copied,
            "move" => self.summary.moved,
            "delete" => self.summary.deleted,
            "rename" => self.summary.renamed,
            _ => self.summary.completed,
        }
    }

    pub(crate) fn failed_count(&self) -> u64 {
        self.summary.failed
    }

    pub(crate) fn skipped_count(&self) -> u64 {
        self.summary.skipped
    }

    pub(crate) fn first_error(&self) -> Option<String> {
        self.items.first().map(|error| {
            if error.code.is_empty() {
                error.message.clone()
            } else {
                format!("{}: {}", error.code, error.message)
            }
        })
    }

    pub(crate) fn completed_sources(&self) -> Vec<PathBuf> {
        self.recovery
            .completed_sources
            .iter()
            .map(PathBuf::from)
            .collect()
    }

    fn first_error_recovery(&self) -> Option<&str> {
        self.items
            .first()
            .and_then(|error| error.recovery.as_deref())
    }

    fn percentage(&self) -> Option<u8> {
        if self.is_success() {
            return Some(100);
        }
        if self.progress.indeterminate {
            return None;
        }
        if let Some(total) = self.totals.bytes.filter(|&total| total > 0) {
            return Some(
                ((u128::from(self.progress.completed_bytes) * 100 / u128::from(total)).min(99))
                    as u8,
            );
        }
        self.totals.items.filter(|&total| total > 0).map(|total| {
            ((u128::from(self.progress.completed_items) * 100 / u128::from(total)).min(99)) as u8
        })
    }

    fn running_status(&self, kind: FileOperationKind) -> String {
        match self.state.as_str() {
            "accepted" => "等待开始…".to_string(),
            "scanning" => "正在统计项目与大小…".to_string(),
            "cancelling" => "正在取消…".to_string(),
            "running" => match self.phase.as_str() {
                "transferring" => format!("正在{}…", kind.label()),
                "deleting_source" => "正在完成移动并删除源项目…".to_string(),
                "recycling" => "正在移到回收站…".to_string(),
                "deleting" => "正在删除…".to_string(),
                "renaming" => "正在重命名…".to_string(),
                "finishing" => "正在完成…".to_string(),
                _ => format!("正在{}…", kind.label()),
            },
            _ => format!("正在{}…", kind.label()),
        }
    }

    fn terminal_status(&self, kind: FileOperationKind) -> String {
        match self.state.as_str() {
            "completed" => format!("{}完成", kind.label()),
            "partial" => format!("{}部分完成", kind.label()),
            "cancelled" => format!("{}已取消", kind.label()),
            _ => format!("{}未完成", kind.label()),
        }
    }
}

fn summary_u64(summary: Option<&Value>, key: &str) -> u64 {
    summary
        .and_then(|summary| summary.get(key))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn string_array(value: Option<&Value>, key: &str) -> Vec<String> {
    value
        .and_then(|value| value.get(key))
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_item_error(item: &Value) -> Option<FilesItemError> {
    let error = item.get("error").filter(|error| !error.is_null())?;
    Some(FilesItemError {
        code: error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        message: error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("文件操作失败")
            .to_string(),
        recovery: error
            .get("recovery")
            .and_then(Value::as_str)
            .filter(|recovery| !recovery.is_empty())
            .map(str::to_string),
    })
}

enum Update {
    Snapshot(Box<FilesOperationView>),
    Failed(String),
}

#[derive(Clone)]
struct ProgressSender(UnboundedSender<Update>);

impl ProgressSender {
    fn report(&self, snapshot: FilesOperationView) {
        let _ = self.0.unbounded_send(Update::Snapshot(Box::new(snapshot)));
    }

    fn fail(&self, error: String) {
        let _ = self.0.unbounded_send(Update::Failed(error));
    }
}

pub(crate) struct FileOperationProgress {
    sender: ProgressSender,
    core_client: CoreClient,
    operation_id: String,
    cancel_requested: Arc<AtomicBool>,
    initial: FilesOperationView,
}

impl FileOperationProgress {
    pub(crate) async fn drive(self) -> Result<FilesOperationView, String> {
        if self.initial.is_terminal() {
            return Ok(self.initial);
        }

        loop {
            if self.cancel_requested.swap(false, Ordering::SeqCst) {
                match self
                    .core_client
                    .invoke_request(CoreRequest::FilesOperationCancel {
                        operation_id: self.operation_id.clone(),
                        reason: Some("Windows UI cancellation request".to_string()),
                    }) {
                    Ok(result) => {
                        let snapshot = match FilesOperationView::parse(&result) {
                            Ok(snapshot) => snapshot,
                            Err(error) => {
                                self.sender.fail(error.clone());
                                return Err(error);
                            }
                        };
                        let terminal = snapshot.is_terminal();
                        self.sender.report(snapshot.clone());
                        if terminal {
                            return Ok(snapshot);
                        }
                    }
                    Err(error) => {
                        let error = format_core_error(&error);
                        self.sender.fail(error.clone());
                        return Err(error);
                    }
                }
            }

            match self
                .core_client
                .invoke_request(CoreRequest::FilesOperationStatus {
                    operation_id: self.operation_id.clone(),
                    wait_ms: Some(0),
                    include_items: Some(true),
                    item_offset: Some(0),
                    item_limit: Some(200),
                }) {
                Ok(result) => {
                    let snapshot = match FilesOperationView::parse(&result) {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            self.sender.fail(error.clone());
                            return Err(error);
                        }
                    };
                    let terminal = snapshot.is_terminal();
                    self.sender.report(snapshot.clone());
                    if terminal {
                        return Ok(snapshot);
                    }
                }
                Err(error) => {
                    let error = format_core_error(&error);
                    self.sender.fail(error.clone());
                    return Err(error);
                }
            }

            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

pub(crate) fn copy(
    sources: Vec<PathBuf>,
    destination: PathBuf,
    cx: &mut App,
) -> Result<FileOperationProgress, String> {
    start_transfer(FileOperationKind::Copy, sources, destination, cx)
}

pub(crate) fn move_entries(
    sources: Vec<PathBuf>,
    destination: PathBuf,
    cx: &mut App,
) -> Result<FileOperationProgress, String> {
    start_transfer(FileOperationKind::Move, sources, destination, cx)
}

pub(crate) fn delete(paths: Vec<PathBuf>, cx: &mut App) -> Result<FileOperationProgress, String> {
    start_operation(
        FileOperationKind::Delete,
        paths.clone(),
        None,
        delete_request(paths),
        cx,
    )
}

pub(crate) fn rename(source: &Path, new_name: &str) -> Result<FilesOperationView, String> {
    let core_client = new_core_client();
    let result = core_client
        .invoke_request(rename_request(source, new_name))
        .map_err(|error| format_core_error(&error))?;
    FilesOperationView::parse(&result)
}

fn start_transfer(
    kind: FileOperationKind,
    sources: Vec<PathBuf>,
    destination: PathBuf,
    cx: &mut App,
) -> Result<FileOperationProgress, String> {
    start_operation(
        kind,
        sources.clone(),
        Some(destination.clone()),
        transfer_request(kind, sources, destination),
        cx,
    )
}

fn start_operation(
    kind: FileOperationKind,
    sources: Vec<PathBuf>,
    destination: Option<PathBuf>,
    request: CoreRequest,
    cx: &mut App,
) -> Result<FileOperationProgress, String> {
    let core_client = new_core_client();
    let result = core_client
        .invoke_request(request)
        .map_err(|error| format_core_error(&error))?;
    let initial = FilesOperationView::parse(&result)?;
    let operation_id = initial.operation_id.clone();
    let cancel_requested = Arc::new(AtomicBool::new(false));
    let (sender, mut receiver) = mpsc::unbounded();
    let progress_sender = ProgressSender(sender);
    let view_initial = initial.clone();
    let view_cancel_requested = cancel_requested.clone();

    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(format!("Kite {}进度", kind.label()).into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(600.), px(360.)), cx)),
        window_min_size: Some(size(px(520.), px(340.))),
        ..Default::default()
    };

    if let Err(error) = gpui_kit::open_window(options, cx, move |_, cx| {
        cx.new(|cx| {
            cx.spawn(async move |this, cx| {
                while let Ok(update) = receiver.recv().await {
                    if this
                        .update(cx, |view: &mut FileOperationWindow, cx| {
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
            FileOperationWindow::new(
                kind,
                sources,
                destination,
                view_initial,
                view_cancel_requested,
            )
        })
    }) {
        let _ = core_client.invoke_request(CoreRequest::FilesOperationCancel {
            operation_id: operation_id.clone(),
            reason: Some("progress window failed to open".to_string()),
        });
        return Err(format!("无法打开{}进度窗口：{error}", kind.label()));
    }

    Ok(FileOperationProgress {
        sender: progress_sender,
        core_client,
        operation_id,
        cancel_requested,
        initial,
    })
}

fn transfer_request(
    kind: FileOperationKind,
    sources: Vec<PathBuf>,
    destination: PathBuf,
) -> CoreRequest {
    let sources = sources
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let destination = destination.to_string_lossy().into_owned();
    match kind {
        FileOperationKind::Copy => CoreRequest::FilesCopy {
            sources,
            destination,
            working_directory: None,
            recursive: Some(true),
            conflict_policy: Some("unique".to_string()),
        },
        FileOperationKind::Move => CoreRequest::FilesMove {
            sources,
            destination,
            working_directory: None,
            recursive: Some(true),
            conflict_policy: Some("unique".to_string()),
        },
        FileOperationKind::Delete => unreachable!("delete uses files_delete"),
    }
}

fn delete_request(paths: Vec<PathBuf>) -> CoreRequest {
    CoreRequest::FilesDelete {
        paths: paths
            .into_iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        working_directory: None,
        mode: Some("trash".to_string()),
        recursive: Some(true),
    }
}

fn rename_request(source: &Path, new_name: &str) -> CoreRequest {
    CoreRequest::FilesRename {
        source: source.to_string_lossy().into_owned(),
        new_name: new_name.to_string(),
        working_directory: None,
        conflict_policy: Some("error".to_string()),
    }
}

fn new_core_client() -> CoreClient {
    let sequence = NEXT_UI_FILES_REQUEST.fetch_add(1, Ordering::Relaxed);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let trace_id = format!("windows-files-ui-{}-{nonce}-{sequence}", std::process::id());
    CoreClient::with_context(ExecutionContext {
        trace_id: trace_id.clone(),
        idempotency_key: Some(format!("{trace_id}-start")),
        confirmed: true,
        ..ExecutionContext::default()
    })
}

struct FileOperationWindow {
    kind: FileOperationKind,
    sources: Vec<PathBuf>,
    destination: Option<PathBuf>,
    snapshot: FilesOperationView,
    failure: Option<String>,
    cancel_requested: Arc<AtomicBool>,
    cancelling: bool,
    started: Instant,
    ended: Option<Instant>,
}

impl FileOperationWindow {
    fn new(
        kind: FileOperationKind,
        sources: Vec<PathBuf>,
        destination: Option<PathBuf>,
        initial: FilesOperationView,
        cancel_requested: Arc<AtomicBool>,
    ) -> Self {
        let mut view = Self {
            kind,
            sources,
            destination,
            snapshot: initial,
            failure: None,
            cancel_requested,
            cancelling: false,
            started: Instant::now(),
            ended: None,
        };
        view.apply_snapshot(view.snapshot.clone());
        view
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Snapshot(snapshot) => self.apply_snapshot(*snapshot),
            Update::Failed(error) => {
                self.failure = Some(error);
                self.ended = Some(Instant::now());
            }
        }
    }

    fn apply_snapshot(&mut self, snapshot: FilesOperationView) {
        self.cancelling =
            self.cancelling || snapshot.cancel_requested || snapshot.state == "cancelling";
        if snapshot.progress.current_destination.is_some() {
            self.destination = snapshot
                .progress
                .current_destination
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| self.destination.clone());
        }
        if snapshot.is_terminal() {
            self.ended = Some(Instant::now());
        }
        self.snapshot = snapshot;
    }

    fn request_cancel(&mut self, cx: &mut Context<Self>) {
        if self.snapshot.is_terminal() || self.cancelling {
            return;
        }
        self.cancelling = true;
        self.cancel_requested.store(true, Ordering::SeqCst);
        cx.notify();
    }

    fn status(&self) -> String {
        if self.failure.is_some() {
            return format!("{}失败", self.kind.label());
        }
        if self.snapshot.state == "cancelling" {
            return "正在取消…".to_string();
        }
        if self.snapshot.is_terminal() {
            return self.snapshot.terminal_status(self.kind);
        }
        self.snapshot.running_status(self.kind)
    }

    fn amount(&self) -> String {
        let items = match self.snapshot.totals.items {
            Some(total) => format!("{} / {} 项", self.snapshot.progress.completed_items, total),
            None if self.snapshot.progress.completed_items > 0 => {
                format!("已处理 {} 项", self.snapshot.progress.completed_items)
            }
            None => String::new(),
        };
        let bytes = match self.snapshot.totals.bytes {
            Some(total) if total > 0 => format!(
                "{} / {}",
                format_size(self.snapshot.progress.completed_bytes),
                format_size(total)
            ),
            Some(_) => String::new(),
            None if self.snapshot.progress.completed_bytes > 0 => {
                format!(
                    "已处理 {}",
                    format_size(self.snapshot.progress.completed_bytes)
                )
            }
            None => String::new(),
        };
        match (items.is_empty(), bytes.is_empty()) {
            (false, false) => format!("{items} · {bytes}"),
            (false, true) => items,
            (true, false) => bytes,
            (true, true) => "正在获取进度…".to_string(),
        }
    }

    fn error_message(&self) -> Option<String> {
        if let Some(error) = self.failure.as_ref() {
            return Some(error.clone());
        }
        if self.snapshot.is_cancelled() {
            return Some(match self.kind {
                FileOperationKind::Copy | FileOperationKind::Move => {
                    "操作已取消。未完成的剪贴板项目会保留。".to_string()
                }
                FileOperationKind::Delete => "操作已取消。".to_string(),
            });
        }
        if !matches!(self.snapshot.state.as_str(), "failed" | "partial") {
            return None;
        }
        let failed = self.snapshot.failed_count();
        let first = self
            .snapshot
            .first_error()
            .unwrap_or_else(|| "文件操作失败".to_string());
        let mut message = if failed > 0 {
            format!("{failed} 项失败。首个错误：{first}")
        } else {
            first
        };
        if let Some(recovery) = self.snapshot.first_error_recovery() {
            message.push('\n');
            message.push_str(recovery);
        }
        Some(message)
    }
}

impl Render for FileOperationWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let percent = self.snapshot.percentage();
        let running = !self.snapshot.is_terminal() && self.failure.is_none();
        let failed =
            self.failure.is_some() || matches!(self.snapshot.state.as_str(), "failed" | "partial");
        let elapsed = self
            .ended
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .as_secs();
        let source = self
            .snapshot
            .progress
            .current_source
            .as_deref()
            .map(Path::new)
            .or_else(|| self.sources.first().map(PathBuf::as_path));
        let source_label = if self.sources.len() > 1 {
            format!("源项目（共 {} 项）", self.sources.len())
        } else {
            "源项目".to_string()
        };
        let current_destination = self
            .snapshot
            .progress
            .current_destination
            .as_deref()
            .map(Path::new);

        v_flex()
            .size_full()
            .px_5()
            .py_4()
            .gap_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_lg().font_semibold().child(self.status()))
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(theme.muted)
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(self.kind.label()),
                            ),
                    )
                    .child(
                        Progress::new("file-operation-progress")
                            .loading(running && percent.is_none())
                            .value(percent.unwrap_or(0) as f32)
                            .when(failed, |bar| bar.color(theme.danger))
                            .accessibility_label(SharedString::from(format!(
                                "{}进度",
                                self.kind.label()
                            ))),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(div().child(self.amount()))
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
                        "file-operation-source",
                        &source_label,
                        source,
                        theme.muted_foreground,
                    ))
                    .child(path_row(
                        "file-operation-target",
                        "目标",
                        current_destination.or(self.destination.as_deref()),
                        theme.muted_foreground,
                    )),
            )
            .when_some(self.error_message(), |this, error| {
                this.child(
                    div()
                        .id("file-operation-error")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(if failed {
                            theme.danger
                        } else {
                            theme.muted_foreground
                        })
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
                            Button::new("file-operation-cancel")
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
                        Button::new("file-operation-close")
                            .label(if running { "隐藏" } else { "关闭" })
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
    }
}

fn path_row(id: &'static str, label: &str, path: Option<&Path>, muted: Hsla) -> impl IntoElement {
    let label = SharedString::from(label.to_owned());
    let path = SharedString::from(
        path.map_or_else(|| "正在确定…".to_owned(), |path| path.display().to_string()),
    );
    h_flex()
        .items_center()
        .gap_3()
        .text_sm()
        .child(
            div()
                .w(px(88.))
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
    use super::{
        FileOperationKind, FilesOperationView, delete_request, rename_request, transfer_request,
    };
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn copy_and_move_requests_use_the_files_transfer_capabilities() {
        let copy = transfer_request(
            FileOperationKind::Copy,
            vec!["C:\\source.txt".into()],
            "C:\\target".into(),
        );
        let (tool, arguments) = copy.into_parts();
        assert_eq!(tool, "files_copy");
        assert_eq!(arguments["destination"], "C:\\target");
        assert_eq!(arguments["conflict_policy"], "unique");
        assert_eq!(arguments["recursive"], true);

        let moved = transfer_request(
            FileOperationKind::Move,
            vec!["C:\\source.txt".into()],
            "C:\\target".into(),
        );
        let (tool, _) = moved.into_parts();
        assert_eq!(tool, "files_move");
    }

    #[test]
    fn delete_and_rename_requests_use_typed_core_shapes() {
        let (tool, arguments) = delete_request(vec!["C:\\old.txt".into()]).into_parts();
        assert_eq!(tool, "files_delete");
        assert_eq!(arguments["mode"], "trash");
        assert_eq!(arguments["recursive"], true);

        let (tool, arguments) = rename_request(Path::new("C:\\old.txt"), "new.txt").into_parts();
        assert_eq!(tool, "files_rename");
        assert_eq!(arguments["source"], "C:\\old.txt");
        assert_eq!(arguments["new_name"], "new.txt");
        assert_eq!(arguments["conflict_policy"], "error");
    }

    #[test]
    fn partial_snapshot_surfaces_summary_and_retryable_sources() {
        let value = json!({
            "operation_id": "op_test",
            "kind": "copy",
            "state": "partial",
            "phase": "finishing",
            "cancel_requested": false,
            "totals": { "sources": 2, "items": 2, "bytes": 20 },
            "progress": {
                "completed_items": 2,
                "completed_bytes": 20,
                "current_source": null,
                "current_destination": null,
                "indeterminate": false
            },
            "summary": {
                "completed": 1,
                "skipped": 0,
                "failed": 1,
                "cancelled": 0,
                "conflicts": 0,
                "copied": 1,
                "moved": 0,
                "deleted": 0,
                "renamed": 0
            },
            "items": [
                {
                    "source": "C:\\a.txt",
                    "destination": "C:\\dst\\a.txt",
                    "status": "completed",
                    "effect": "complete",
                    "reason": null,
                    "error": null
                },
                {
                    "source": "C:\\b.txt",
                    "destination": null,
                    "status": "failed",
                    "effect": "none",
                    "reason": null,
                    "error": {
                        "code": "permission_denied",
                        "kind": "forbidden",
                        "message": "Access is denied.",
                        "retryable": false,
                        "recovery": "Fix permissions and retry."
                    }
                }
            ],
            "recovery": {
                "retryable_sources": [],
                "completed_sources": ["C:\\a.txt"],
                "resumable": false
            }
        });
        let view = FilesOperationView::from_value(&value).expect("parse snapshot");
        assert!(view.is_terminal());
        assert_eq!(view.completed_count(), 1);
        assert_eq!(view.failed_count(), 1);
        assert_eq!(
            view.first_error().as_deref(),
            Some("permission_denied: Access is denied.")
        );
        assert_eq!(view.completed_sources().len(), 1);
        assert_eq!(
            view.terminal_status(FileOperationKind::Copy),
            "复制部分完成"
        );
    }

    #[test]
    fn completed_snapshot_with_skipped_items_is_success() {
        let value = json!({
            "operation_id": "op_skipped",
            "kind": "move",
            "state": "completed",
            "phase": "finishing",
            "cancel_requested": false,
            "totals": { "sources": 1, "items": 1, "bytes": 0 },
            "progress": {
                "completed_items": 1,
                "completed_bytes": 0,
                "current_source": null,
                "current_destination": null,
                "indeterminate": false
            },
            "summary": {
                "completed": 0,
                "skipped": 1,
                "failed": 0,
                "cancelled": 0,
                "conflicts": 0,
                "copied": 0,
                "moved": 0,
                "deleted": 0,
                "renamed": 0
            },
            "items": [],
            "recovery": {
                "retryable_sources": [],
                "completed_sources": ["C:\\same.txt"],
                "resumable": false
            }
        });
        let view = FilesOperationView::from_value(&value).expect("parse snapshot");
        assert!(view.is_success());
        assert_eq!(view.skipped_count(), 1);
        assert_eq!(view.percentage(), Some(100));
    }
}
