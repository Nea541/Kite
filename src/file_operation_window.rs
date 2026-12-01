use std::path::{Path, PathBuf};
use std::time::Instant;

use futures_channel::mpsc::{self, UnboundedSender};
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::file_operation::{
    FileOperationCancellation, FileOperationKind, FileOperationOutcome, FileOperationPhase,
    FileOperationProgress,
};
use crate::fs::format_size;

enum Update {
    Progress(FileOperationProgress),
    Finished(FileOperationOutcome),
}

#[derive(Clone)]
pub(crate) struct ProgressSender {
    sender: UnboundedSender<Update>,
    cancellation: FileOperationCancellation,
}

impl ProgressSender {
    pub(crate) fn report(&self, progress: FileOperationProgress) {
        let _ = self.sender.unbounded_send(Update::Progress(progress));
    }

    pub(crate) fn cancellation(&self) -> FileOperationCancellation {
        self.cancellation.clone()
    }

    pub(crate) fn finish(self, outcome: FileOperationOutcome) {
        let _ = self.sender.unbounded_send(Update::Finished(outcome));
    }
}

pub(crate) fn open(
    kind: FileOperationKind,
    sources: Vec<PathBuf>,
    destination: Option<PathBuf>,
    cx: &mut App,
) -> ProgressSender {
    let (sender, mut receiver) = mpsc::unbounded();
    let cancellation = FileOperationCancellation::default();
    let view = FileOperationWindow {
        kind,
        sources,
        destination,
        progress: FileOperationProgress {
            kind,
            ..Default::default()
        },
        outcome: None,
        cancellation: cancellation.clone(),
        started: Instant::now(),
        ended: None,
    };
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
            view
        })
    }) {
        eprintln!("无法打开{}进度窗口：{error}", kind.label());
    }

    ProgressSender {
        sender,
        cancellation,
    }
}

struct FileOperationWindow {
    kind: FileOperationKind,
    sources: Vec<PathBuf>,
    destination: Option<PathBuf>,
    progress: FileOperationProgress,
    outcome: Option<FileOperationOutcome>,
    cancellation: FileOperationCancellation,
    started: Instant,
    ended: Option<Instant>,
}

impl FileOperationWindow {
    fn apply(&mut self, update: Update) {
        match update {
            Update::Progress(progress) => self.progress = progress,
            Update::Finished(outcome) => {
                self.progress.phase = FileOperationPhase::Finishing;
                self.ended = Some(Instant::now());
                self.outcome = Some(outcome);
            }
        }
    }

    fn percentage(&self) -> Option<u8> {
        if self
            .outcome
            .as_ref()
            .is_some_and(FileOperationOutcome::is_success)
        {
            return Some(100);
        }
        self.progress.percentage()
    }

    fn status(&self) -> String {
        if let Some(outcome) = self.outcome.as_ref() {
            if outcome.cancelled {
                return format!("{}已取消", self.kind.label());
            }
            if outcome.is_success() {
                return format!("{}完成", self.kind.label());
            }
            return format!("{}未完成", self.kind.label());
        }
        match self.progress.phase {
            FileOperationPhase::Scanning => "正在统计项目与大小…".to_string(),
            FileOperationPhase::Transferring => format!("正在{}…", self.kind.label()),
            FileOperationPhase::DeletingSource => "正在完成移动并删除源项目…".to_string(),
            FileOperationPhase::Recycling => "正在移到回收站…".to_string(),
            FileOperationPhase::Finishing => "正在完成…".to_string(),
        }
    }

    fn amount(&self) -> String {
        let items = match self.progress.total_items {
            Some(total) => format!("{} / {} 项", self.progress.completed_items, total),
            None if self.progress.completed_items > 0 => {
                format!("已处理 {} 项", self.progress.completed_items)
            }
            None => String::new(),
        };
        let bytes = match self.progress.total_bytes {
            Some(total) if total > 0 => format!(
                "{} / {}",
                format_size(self.progress.completed_bytes),
                format_size(total)
            ),
            Some(_) => String::new(),
            None if self.progress.completed_bytes > 0 => {
                format!("已处理 {}", format_size(self.progress.completed_bytes))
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
        let outcome = self.outcome.as_ref()?;
        if outcome.cancelled {
            return Some("操作已取消。未完成的剪贴板项目会保留。".to_string());
        }
        let failed = outcome.failed_count();
        if failed == 0 {
            return None;
        }
        let first = outcome.first_error().unwrap_or("文件操作失败");
        Some(format!("{failed} 项失败。首个错误：{first}"))
    }
}

impl Render for FileOperationWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let percent = self.percentage();
        let running = self.outcome.is_none();
        let failed = self
            .outcome
            .as_ref()
            .is_some_and(|outcome| !outcome.is_success());
        let elapsed = self
            .ended
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .as_secs();
        let source = self
            .progress
            .current_source
            .clone()
            .or_else(|| self.sources.first().cloned());
        let source_label = if self.sources.len() > 1 {
            format!("源项目（共 {} 项）", self.sources.len())
        } else {
            "源项目".to_string()
        };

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
                        source.as_deref(),
                        theme.muted_foreground,
                    ))
                    .child(path_row(
                        "file-operation-target",
                        "目标",
                        self.destination.as_deref(),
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
                        let cancellation = self.cancellation.clone();
                        this.child(
                            Button::new("file-operation-cancel")
                                .outline()
                                .label("取消")
                                .on_click(move |_, _, _| cancellation.cancel()),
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
