use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::actions::SaveEditor;
use crate::windows_capability_ui::{
    self, DocumentUiOpenOutcome, DocumentUiSession, PreviewUiBody, PreviewUiImage,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Redo, Undo};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const PREVIEW_WINDOW_IMAGE_MAX_WIDTH: u32 = 1_920;
const PREVIEW_WINDOW_IMAGE_MAX_HEIGHT: u32 = 1_440;
const PREVIEW_WINDOW_TEXT_MAX_CHARS: u64 = 6_000;
const MARKDOWN_PREVIEW_DELAY: Duration = Duration::from_millis(150);
const DOCUMENT_STATUS_DELAY: Duration = Duration::from_millis(90);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreviewOpenTarget {
    pub path: PathBuf,
    pub display_name: String,
}

impl PreviewOpenTarget {
    pub(crate) fn new(path: PathBuf, display_name: impl Into<String>) -> Self {
        Self {
            path,
            display_name: display_name.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewKind {
    Editor,
    ReadOnlyText,
    Image,
    Other,
}

#[derive(Clone, Debug)]
pub(crate) enum PreviewDocumentEvent {
    DirtyChanged,
    SaveFinished(Result<(), String>),
    SaveConflict(String),
    SaveAsRequested,
    SavedAs(Result<PathBuf, String>),
}

pub(crate) struct PreviewWindow {
    path: PathBuf,
    name: SharedString,
    path_label: SharedString,
    kind: PreviewKind,
    loading: bool,
    saving: bool,
    embedded: bool,
    allow_close: bool,
    document: Option<DocumentUiSession>,
    editor: Option<Entity<EditorState>>,
    text_view: Option<Entity<TextViewState>>,
    markdown_preview_visible: bool,
    image: Option<Arc<RenderImage>>,
    scroll: ScrollHandle,
    message: Option<SharedString>,
    word_wrap: bool,
    line_numbers: bool,
    show_whitespace: bool,
    working_copy_sha256: Option<String>,
    status_generation: u64,
    _editor_subscription: Option<Subscription>,
    _load_task: Task<()>,
    _save_task: Task<()>,
    _status_task: Task<()>,
    _markdown_preview_task: Task<()>,
}

impl PreviewWindow {
    pub(crate) fn new(
        target: PreviewOpenTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(target, false, window, cx)
    }

    pub(crate) fn new_embedded(
        target: PreviewOpenTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(target, true, window, cx)
    }

    fn new_with_mode(
        target: PreviewOpenTarget,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let probe = windows_capability_ui::inspect_preview(&target.path, false, false, 1, 1, 1);
        let (kind, language, probe_error) = match probe {
            Ok(probe) => {
                let kind = match &probe.body {
                    PreviewUiBody::Image { .. } => PreviewKind::Image,
                    PreviewUiBody::Markdown { .. } | PreviewUiBody::Text { .. }
                        if probe.descriptor.can_edit =>
                    {
                        PreviewKind::Editor
                    }
                    PreviewUiBody::Markdown { .. } | PreviewUiBody::Text { .. } => {
                        PreviewKind::ReadOnlyText
                    }
                    PreviewUiBody::Unsupported { .. } | PreviewUiBody::External { .. } => {
                        PreviewKind::Other
                    }
                };
                (kind, probe.descriptor.language, None)
            }
            Err(error) => (
                PreviewKind::Other,
                "text".to_string(),
                Some(error.to_string()),
            ),
        };
        let editor = (kind == PreviewKind::Editor).then(|| {
            cx.new(|cx| {
                EditorState::new(window, cx)
                    .default_value("正在加载文件…")
                    .language(&language)
            })
        });
        let live_markdown = kind == PreviewKind::Editor && language == "markdown";
        let text_view = (kind == PreviewKind::ReadOnlyText || live_markdown).then(|| {
            cx.new(|cx| {
                TextViewState::markdown("正在加载文件…", cx)
                    .selectable(true)
                    .scrollable(false)
            })
        });
        let name = target.display_name.clone();
        let mut this = Self {
            path: target.path.clone(),
            name: name.into(),
            path_label: target.path.display().to_string().into(),
            kind,
            loading: kind != PreviewKind::Other,
            saving: false,
            embedded,
            allow_close: false,
            document: None,
            editor,
            text_view,
            markdown_preview_visible: live_markdown,
            image: None,
            scroll: ScrollHandle::new(),
            message: probe_error.map(Into::into),
            word_wrap: false,
            line_numbers: true,
            show_whitespace: false,
            working_copy_sha256: None,
            status_generation: 0,
            _editor_subscription: None,
            _load_task: Task::ready(()),
            _save_task: Task::ready(()),
            _status_task: Task::ready(()),
            _markdown_preview_task: Task::ready(()),
        };
        if live_markdown && let Some(editor) = &this.editor {
            this.word_wrap = true;
            editor.update(cx, |editor, cx| editor.set_soft_wrap(true, window, cx));
        }
        if let Some(editor) = this.editor.clone() {
            this._editor_subscription = Some(cx.subscribe_in(
                &editor,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.schedule_document_status(cx);
                        this.schedule_markdown_preview(cx);
                        this.update_window_title(window);
                        cx.notify();
                    }
                },
            ));
        }
        if this.loading {
            this.start_load(cx);
        }
        if !this.embedded {
            this.install_close_guard(window, cx);
        }
        this
    }

    fn start_load(&mut self, cx: &mut Context<Self>) {
        let path = self.path.clone();
        match self.kind {
            PreviewKind::Editor => self.start_editor_load(path, cx),
            PreviewKind::ReadOnlyText => self.start_text_preview(path, cx),
            PreviewKind::Image => self.start_image_load(path, cx),
            PreviewKind::Other => {
                self.loading = false;
            }
        }
    }

    fn start_editor_load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        self._load_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    windows_capability_ui::open_document(&path, "edit", true)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(DocumentUiOpenOutcome::Opened(document)) => {
                        let document = *document;
                        let text = document
                            .content
                            .as_ref()
                            .map_or_else(String::new, |content| content.text.clone());
                        editor.update(cx, |editor, cx| {
                            editor.set_value(text, window, cx);
                            if !this.embedded {
                                editor.focus(window, cx);
                            }
                        });
                        this.working_copy_sha256 = document.state.working_copy_sha256.clone();
                        this.document = Some(document);
                        this.message = None;
                        this.update_markdown_preview(cx);
                        this.update_window_title(window);
                        cx.emit(PreviewDocumentEvent::DirtyChanged);
                    }
                    Ok(DocumentUiOpenOutcome::ExternalRequired(document)) => {
                        this.kind = PreviewKind::Other;
                        this.message =
                            Some(format!("{} 需要由系统应用打开", document.display_name).into());
                    }
                    Err(error) => {
                        this.document = None;
                        this.message = Some(error.to_string().into());
                    }
                }
                cx.notify();
            });
        });
    }

    fn start_text_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let extension = path
            .extension()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let Some(text_view) = self.text_view.clone() else {
            return;
        };
        self._load_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    windows_capability_ui::inspect_preview(
                        &path,
                        true,
                        false,
                        PREVIEW_WINDOW_TEXT_MAX_CHARS,
                        1,
                        1,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                let source = match result {
                    Ok(inspection) => match inspection.body {
                        PreviewUiBody::Markdown { content, .. } => content,
                        PreviewUiBody::Text { content, .. } => {
                            plain_text_markdown(&content, &extension)
                        }
                        PreviewUiBody::Unsupported { reason } => {
                            format!("**无法预览文件**\n\n{reason}")
                        }
                        PreviewUiBody::External { reason } => {
                            format!("**需要系统应用打开**\n\n{reason}")
                        }
                        PreviewUiBody::Image { .. } => "**图片预览不可用**".to_string(),
                    },
                    Err(error) => format!("**无法预览文件**\n\n{error}"),
                };
                text_view.update(cx, |view, cx| view.set_text(&source, cx));
                cx.notify();
            });
        });
    }

    fn start_image_load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self._load_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    windows_capability_ui::inspect_preview(
                        &path,
                        false,
                        true,
                        1,
                        PREVIEW_WINDOW_IMAGE_MAX_WIDTH as u64,
                        PREVIEW_WINDOW_IMAGE_MAX_HEIGHT as u64,
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, _window, cx| {
                this.loading = false;
                match result {
                    Ok(inspection) => match inspection.body {
                        PreviewUiBody::Image {
                            image: Some(image), ..
                        } => {
                            this.image = Some(preview_render_image(image));
                            this.message = None;
                        }
                        PreviewUiBody::Image { image: None, .. } => {
                            this.message = Some("图片预览未返回可显示数据".into());
                        }
                        PreviewUiBody::Unsupported { reason } => {
                            this.message = Some(format!("图片格式暂不支持：{reason}").into());
                        }
                        PreviewUiBody::External { reason } => {
                            this.message = Some(format!("需要系统应用打开：{reason}").into());
                        }
                        PreviewUiBody::Markdown { .. } | PreviewUiBody::Text { .. } => {
                            this.message = Some("图片能力返回了非图片预览".into());
                        }
                    },
                    Err(error) => this.message = Some(error.to_string().into()),
                }
                cx.notify();
            });
        });
    }

    pub(crate) fn close_document_session(&mut self, discard_dirty: bool) -> Result<(), String> {
        let Some(document) = self.document.as_ref() else {
            return Ok(());
        };
        windows_capability_ui::close_document(document, discard_dirty)
            .map_err(|error| error.to_string())?;
        self.document = None;
        self.working_copy_sha256 = None;
        Ok(())
    }

    fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let weak_entity = cx.weak_entity();
        window.on_window_should_close(cx, move |window, app| {
            let Some(entity) = weak_entity.upgrade() else {
                return true;
            };
            let (dirty, allow) = {
                let state = entity.read(app);
                (state.is_dirty(), state.allow_close)
            };
            if allow {
                return true;
            }
            if !dirty {
                return entity.update(app, |this, cx| {
                    if let Err(error) = this.close_document_session(false) {
                        this.message = Some(error.into());
                        cx.notify();
                        false
                    } else {
                        true
                    }
                });
            }
            if window.has_active_dialog(app) {
                return false;
            }

            let dialog_entity = entity.downgrade();
            entity.update(app, |this, cx| {
                this.allow_close = false;
                window.open_alert_dialog(cx, move |alert, _, _| {
                    let entity = dialog_entity.clone();
                    alert
                        .title("有未保存的更改")
                        .description("关闭窗口会丢弃当前修改。请先保存文件。")
                        .confirm()
                        .ok_text("放弃并关闭")
                        .cancel_text("继续编辑")
                        .on_ok(move |_, window, app| {
                            if let Some(entity) = entity.upgrade() {
                                entity.update(app, |this, cx| {
                                    if let Err(error) = this.close_document_session(true) {
                                        this.message = Some(error.into());
                                        cx.notify();
                                        return;
                                    }
                                    this.allow_close = true;
                                });
                            }
                            window.remove_window();
                            true
                        })
                });
            });
            false
        });
    }

    fn update_window_title(&self, window: &mut Window) {
        if self.embedded {
            return;
        }
        let marker = if self.is_dirty() { "● " } else { "" };
        window.set_window_title(&format!("{marker}{} — Kite 编辑器", self.name));
    }

    fn on_save(&mut self, _: &SaveEditor, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    pub(crate) fn save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        let (Some(document), Some(editor)) = (self.document.clone(), self.editor.clone()) else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        let content_hash = windows_capability_ui::document_logical_sha256(&text);
        let refresh_hash = content_hash.clone();
        self.saving = true;
        self.message = Some("正在保存…".into());
        cx.notify();
        self._save_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let current = windows_capability_ui::document_status(
                        &document.descriptor.document_id,
                        Some(&content_hash),
                    )?;
                    if current.state.dirty {
                        windows_capability_ui::save_document(&current, &text)
                    } else {
                        Ok(current)
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(document) => {
                        this.working_copy_sha256 = document.state.working_copy_sha256.clone();
                        this.document = Some(document);
                        this.message = Some(
                            if this.is_dirty() {
                                "还有未保存的更改"
                            } else {
                                "已保存"
                            }
                            .into(),
                        );
                        this.update_window_title(window);
                        if !this.embedded {
                            editor.update(cx, |editor, cx| editor.focus(window, cx));
                        }
                        cx.emit(PreviewDocumentEvent::DirtyChanged);
                        cx.emit(PreviewDocumentEvent::SaveFinished(Ok(())));
                    }
                    Err(error) => {
                        let refreshed = this.document.as_ref().and_then(|document| {
                            windows_capability_ui::document_status(
                                &document.descriptor.document_id,
                                Some(&refresh_hash),
                            )
                            .ok()
                        });
                        if let Some(document) = refreshed {
                            this.document = Some(document);
                        }
                        this.message = Some(error.to_string().into());
                        if error.is_code("document_external_change_detected")
                            || this
                                .document
                                .as_ref()
                                .is_some_and(|document| document.state.external_changed)
                        {
                            cx.emit(PreviewDocumentEvent::SaveConflict(error.to_string()));
                        } else {
                            cx.emit(PreviewDocumentEvent::SaveFinished(Err(error.to_string())));
                        }
                    }
                }
                cx.notify();
            });
        });
    }

    pub(crate) fn save_as(
        &mut self,
        path: PathBuf,
        overwrite_confirmed: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading || self.saving {
            return;
        }
        let (Some(document), Some(editor)) = (self.document.clone(), self.editor.clone()) else {
            cx.emit(PreviewDocumentEvent::SavedAs(Err(
                "当前文档没有可保存的文本缓冲区".to_string(),
            )));
            return;
        };
        let text = editor.read(cx).value().to_string();
        let content_hash = windows_capability_ui::document_logical_sha256(&text);
        self.saving = true;
        self.message = Some("正在另存为…".into());
        cx.notify();
        self._save_task = cx.spawn(async move |this, cx| {
            let target = path.clone();
            let result = cx
                .background_spawn(async move {
                    let current = windows_capability_ui::document_status(
                        &document.descriptor.document_id,
                        Some(&content_hash),
                    )?;
                    windows_capability_ui::save_document_as(
                        &current,
                        &text,
                        &target,
                        overwrite_confirmed,
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(document) => {
                        this.path = document
                            .descriptor
                            .path
                            .clone()
                            .unwrap_or_else(|| path.clone());
                        this.name = document.descriptor.display_name.clone().into();
                        this.path_label = this.path.display().to_string().into();
                        this.working_copy_sha256 = document.state.working_copy_sha256.clone();
                        this.document = Some(document);
                        this.message = Some("已另存为".into());
                        this.update_window_title(window);
                        cx.emit(PreviewDocumentEvent::DirtyChanged);
                        cx.emit(PreviewDocumentEvent::SavedAs(Ok(path)));
                    }
                    Err(error) => {
                        this.message = Some(error.to_string().into());
                        cx.emit(PreviewDocumentEvent::SavedAs(Err(error.to_string())));
                    }
                }
                cx.notify();
            });
        });
    }

    pub(crate) fn overwrite_current(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        let (Some(document), Some(editor)) = (self.document.clone(), self.editor.clone()) else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        let content_hash = windows_capability_ui::document_logical_sha256(&text);
        self.saving = true;
        self.message = Some("正在覆盖磁盘文件…".into());
        cx.notify();
        self._save_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let current = windows_capability_ui::document_status(
                        &document.descriptor.document_id,
                        Some(&content_hash),
                    )?;
                    if current.state.external_changed {
                        let kept = windows_capability_ui::recover_document(
                            &current,
                            "keep_working_copy",
                            None,
                            false,
                        )?;
                        windows_capability_ui::overwrite_external_document(&kept, &text)
                    } else {
                        windows_capability_ui::save_document(&current, &text)
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(document) => {
                        this.working_copy_sha256 = document.state.working_copy_sha256.clone();
                        this.document = Some(document);
                        this.message = Some("已覆盖磁盘文件".into());
                        this.update_window_title(window);
                        cx.emit(PreviewDocumentEvent::DirtyChanged);
                        cx.emit(PreviewDocumentEvent::SaveFinished(Ok(())));
                    }
                    Err(error) => {
                        this.message = Some(error.to_string().into());
                        cx.emit(PreviewDocumentEvent::SaveFinished(Err(error.to_string())));
                    }
                }
                cx.notify();
            });
        });
    }

    pub(crate) fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        let (Some(document), Some(editor)) = (self.document.clone(), self.editor.clone()) else {
            return;
        };
        self.loading = true;
        self.message = Some("正在重新加载磁盘内容…".into());
        cx.notify();
        self._load_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    windows_capability_ui::recover_document(
                        &document,
                        "reload_from_disk",
                        None,
                        true,
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(document) => {
                        if let Some(content) = document.content.as_ref() {
                            editor.update(cx, |editor, cx| {
                                editor.set_value(content.text.clone(), window, cx);
                            });
                        }
                        this.working_copy_sha256 = document.state.working_copy_sha256.clone();
                        this.document = Some(document);
                        this.message = Some("已重新加载磁盘内容".into());
                        this.update_markdown_preview(cx);
                        this.update_window_title(window);
                        cx.emit(PreviewDocumentEvent::DirtyChanged);
                    }
                    Err(error) => this.message = Some(error.to_string().into()),
                }
                cx.notify();
            });
        });
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|document| document.state.dirty)
    }

    pub(crate) fn focus_embedded(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_ref() {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    fn schedule_document_status(&mut self, cx: &mut Context<Self>) {
        let (Some(document), Some(editor)) = (self.document.as_ref(), self.editor.as_ref()) else {
            return;
        };
        let document_id = document.descriptor.document_id.clone();
        let text = editor.read(cx).value().to_string();
        let content_hash = windows_capability_ui::document_logical_sha256(&text);
        self.working_copy_sha256 = Some(content_hash.clone());
        self.status_generation = self.status_generation.wrapping_add(1);
        let generation = self.status_generation;
        self._status_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DOCUMENT_STATUS_DELAY).await;
            let result = cx
                .background_spawn(async move {
                    windows_capability_ui::document_status(&document_id, Some(&content_hash))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.status_generation != generation {
                    return;
                }
                match result {
                    Ok(document) => {
                        let was_dirty = this.is_dirty();
                        let was_external = this
                            .document
                            .as_ref()
                            .is_some_and(|document| document.state.external_changed);
                        let is_external = document.state.external_changed;
                        this.working_copy_sha256 = document.state.working_copy_sha256.clone();
                        this.document = Some(document);
                        if was_dirty != this.is_dirty() {
                            cx.emit(PreviewDocumentEvent::DirtyChanged);
                        }
                        if is_external {
                            this.message = Some(
                                "文件已在 Kite 外修改。请选择重新加载、保留当前内容或另存为。"
                                    .into(),
                            );
                            if !was_external {
                                cx.emit(PreviewDocumentEvent::SaveConflict(
                                    "文件已在 Kite 外修改".into(),
                                ));
                            }
                        }
                        cx.notify();
                    }
                    Err(error) => {
                        this.message = Some(error.to_string().into());
                        cx.notify();
                    }
                }
            });
        });
    }

    fn schedule_markdown_preview(&mut self, cx: &mut Context<Self>) {
        if !self.markdown_preview_visible {
            return;
        }
        self._markdown_preview_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARKDOWN_PREVIEW_DELAY).await;
            let _ = this.update(cx, |this, cx| this.update_markdown_preview(cx));
        });
    }

    fn update_markdown_preview(&self, cx: &mut Context<Self>) {
        if !self.markdown_preview_visible {
            return;
        }
        if let (Some(editor), Some(preview)) = (&self.editor, &self.text_view) {
            let source = editor.read(cx).value();
            preview.update(cx, |view, cx| {
                view.set_text(
                    windows_capability_ui::markdown_preview_source(source.as_ref()),
                    cx,
                );
            });
        }
    }

    fn toggle_markdown_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.markdown_preview_visible = !self.markdown_preview_visible;
        self._markdown_preview_task = Task::ready(());
        self.update_markdown_preview(cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn open_search(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.focus(window, cx);
            editor.open_search(replace, cx);
        });
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_editor(window, cx);
        window.dispatch_action(Box::new(Undo), cx);
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_editor(window, cx);
        window.dispatch_action(Box::new(Redo), cx);
    }

    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_ref() {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    fn toggle_word_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.word_wrap = !self.word_wrap;
        if let Some(editor) = self.editor.as_ref() {
            editor.update(cx, |editor, cx| {
                editor.set_soft_wrap(self.word_wrap, window, cx)
            });
        }
        cx.notify();
    }

    fn toggle_line_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.line_numbers = !self.line_numbers;
        if let Some(editor) = self.editor.as_ref() {
            editor.update(cx, |editor, cx| {
                editor.set_line_number(self.line_numbers, window, cx)
            });
        }
        cx.notify();
    }

    fn toggle_whitespace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_whitespace = !self.show_whitespace;
        if let Some(editor) = self.editor.as_ref() {
            editor.update(cx, |editor, cx| {
                editor.set_show_whitespaces(self.show_whitespace, window, cx)
            });
        }
        cx.notify();
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> AnyElement {
        if self.kind != PreviewKind::Editor {
            return div().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        h_flex()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("editor-save")
                    .ghost()
                    .compact()
                    .icon(IconName::Save)
                    .label("保存")
                    .tooltip("保存 Ctrl+S")
                    .disabled(self.saving || !self.is_dirty())
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.save(window, cx)),
                    ),
            )
            .child(
                Button::new("editor-save-as")
                    .ghost()
                    .compact()
                    .icon(IconName::Save)
                    .label("另存为")
                    .tooltip("另存为 Ctrl+Shift+S")
                    .disabled(self.saving || self.loading || self.document.is_none())
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewDocumentEvent::SaveAsRequested)
                    })),
            )
            .child(div().w(px(1.)).h(px(20.)).bg(cx.theme().border).mx_1())
            .child(
                Button::new("editor-undo")
                    .ghost()
                    .compact()
                    .icon(IconName::Undo)
                    .tooltip("撤销 Ctrl+Z")
                    .disabled(self.loading || self.document.is_none())
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.undo(window, cx)),
                    ),
            )
            .child(
                Button::new("editor-redo")
                    .ghost()
                    .compact()
                    .icon(IconName::Redo)
                    .tooltip("重做 Ctrl+Y")
                    .disabled(self.loading || self.document.is_none())
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.redo(window, cx)),
                    ),
            )
            .child(div().w(px(1.)).h(px(20.)).bg(cx.theme().border).mx_1())
            .child(
                Button::new("editor-find")
                    .ghost()
                    .compact()
                    .icon(IconName::Search)
                    .label("查找")
                    .tooltip("查找 Ctrl+F")
                    .disabled(self.loading || self.document.is_none())
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_search(false, window, cx)
                    })),
            )
            .child(
                Button::new("editor-replace")
                    .ghost()
                    .compact()
                    .icon(IconName::Replace)
                    .label("替换")
                    .tooltip("查找并替换 Ctrl+H")
                    .disabled(self.loading || self.document.is_none())
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_search(true, window, cx)
                    })),
            )
            .child(div().w(px(1.)).h(px(20.)).bg(cx.theme().border).mx_1())
            .child(
                Button::new("editor-word-wrap")
                    .ghost()
                    .compact()
                    .icon(IconName::TextWrap)
                    .tooltip(if self.word_wrap {
                        "关闭自动换行"
                    } else {
                        "开启自动换行"
                    })
                    .selected(self.word_wrap)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.toggle_word_wrap(window, cx)
                    })),
            )
            .child(
                Button::new("editor-line-numbers")
                    .ghost()
                    .compact()
                    .icon(IconName::ListOrdered)
                    .tooltip(if self.line_numbers {
                        "隐藏行号"
                    } else {
                        "显示行号"
                    })
                    .selected(self.line_numbers)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.toggle_line_numbers(window, cx)
                    })),
            )
            .child(
                Button::new("editor-whitespace")
                    .ghost()
                    .compact()
                    .icon(IconName::Pilcrow)
                    .tooltip(if self.show_whitespace {
                        "隐藏空白字符"
                    } else {
                        "显示空白字符"
                    })
                    .selected(self.show_whitespace)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.toggle_whitespace(window, cx)
                    })),
            )
            .when(self.text_view.is_some(), |bar| {
                bar.child(
                    Button::new("editor-markdown-preview")
                        .ghost()
                        .compact()
                        .icon(IconName::PanelRightOpen)
                        .label("实时预览")
                        .selected(self.markdown_preview_visible)
                        .disabled(self.document.is_none())
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.toggle_markdown_preview(window, cx);
                        })),
                )
            })
            .child(
                div()
                    .ml_auto()
                    .text_xs()
                    .text_color(muted)
                    .child(self.editor_metadata_label()),
            )
            .into_any_element()
    }

    fn editor_metadata_label(&self) -> SharedString {
        let Some(document) = self.document.as_ref() else {
            return "正在识别…".into();
        };
        let language = display_language(&document.descriptor.language);
        let content = document.content.as_ref();
        let line_ending = match content.map(|content| content.line_ending.as_str()) {
            Some("crlf") => "CRLF",
            _ => "LF",
        };
        let bom = if content.is_some_and(|content| content.has_bom) {
            " · BOM"
        } else {
            ""
        };
        format!("{language} · UTF-8{bom} · {line_ending}").into()
    }

    fn render_editor_body(&self, cx: &App) -> AnyElement {
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        if self.loading {
            return centered_message("正在加载文本…", cx);
        }
        if self.document.is_none() {
            return centered_message(
                self.message.as_deref().unwrap_or("无法打开此文本文件。"),
                cx,
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .p_2()
            .bg(cx.theme().background)
            .child(
                Editor::new(editor)
                    .appearance(false)
                    .bordered(false)
                    .h_full()
                    .w_full()
                    .aria_label("Kite 文本编辑器"),
            )
            .into_any_element()
    }

    fn render_read_only_text_body(&self, cx: &App) -> AnyElement {
        let Some(text_view) = self.text_view.as_ref() else {
            return div().into_any_element();
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("enlarged-preview-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_8()
                    .py_6()
                    .child(div().w_full().max_w(px(920.)).mx_auto().child(
                        if self.kind == PreviewKind::Editor {
                            gpui_kit::base::TextView::new(text_view)
                                .w_full()
                                .text_sm()
                                .selectable(true)
                                .scrollable(false)
                                .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
                                .on_link_click(|url, _, _, cx| {
                                    if url.starts_with("https://") || url.starts_with("http://") {
                                        cx.open_url(url);
                                    }
                                })
                                .into_any_element()
                        } else {
                            TextView::new(text_view)
                                .w_full()
                                .text_sm()
                                .selectable(true)
                                .scrollable(false)
                                .into_any_element()
                        },
                    )),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&self.scroll)
                        .id("enlarged-preview-scrollbar")
                        .mode(ScrollbarMode::Always)
                        .styles(|styles| {
                            let track = cx.theme().muted.opacity(0.55);
                            let thumb = cx.theme().muted_foreground.opacity(0.75);
                            let thumb_hover = cx.theme().muted_foreground.opacity(0.95);
                            styles
                                .track(|style| style.bg(track).width(px(10.)))
                                .thumb(|style| {
                                    style.bg(thumb).width(px(6.)).inset(px(2.)).radius(px(99.))
                                })
                                .thumb_hover(|style| style.bg(thumb_hover))
                        })
                        .viewport_from_layout(),
                ),
            )
            .into_any_element()
    }

    fn render_markdown_workspace(&self, cx: &App) -> AnyElement {
        let editor = self.render_editor_body(cx);
        if !self.markdown_preview_visible || self.document.is_none() {
            return editor;
        }
        let heading = |label: &'static str| {
            div()
                .px_3()
                .py_2()
                .text_xs()
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .border_b_1()
                .border_color(cx.theme().border)
                .child(label)
        };
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(heading("Markdown 源码"))
                    .child(editor),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(heading("实时预览"))
                    .child(self.render_read_only_text_body(cx)),
            )
            .into_any_element()
    }

    fn render_status_bar(&self, cx: &App) -> AnyElement {
        if self.kind != PreviewKind::Editor {
            return div().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let dirty = if self.is_dirty() {
            "未保存"
        } else {
            "已保存"
        };
        let line_count = self
            .editor
            .as_ref()
            .map(|editor| {
                editor
                    .read(cx)
                    .text()
                    .chars()
                    .filter(|character| *character == '\n')
                    .count()
                    + 1
            })
            .unwrap_or(1);
        h_flex()
            .h(px(28.))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(muted)
            .child(if self.is_dirty() {
                "● 未保存"
            } else {
                dirty
            })
            .child(format!("{line_count} 行"))
            .child(self.editor_metadata_label())
            .when(self.saving, |this| this.child("正在写入磁盘…"))
            .when_some(self.message.as_ref(), |this, message| {
                this.child(div().ml_auto().truncate().child(message.clone()))
            })
            .into_any_element()
    }
}

impl EventEmitter<PreviewDocumentEvent> for PreviewWindow {}

impl Render for PreviewWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let body = match self.kind {
            PreviewKind::Editor => self.render_markdown_workspace(cx),
            PreviewKind::ReadOnlyText => self.render_read_only_text_body(cx),
            PreviewKind::Image => {
                if let Some(image) = self.image.clone() {
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .p_6()
                        .child(
                            img(image)
                                .id("preview-window-image")
                                .max_w_full()
                                .max_h_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                } else if self.loading {
                    centered_message("正在生成图片预览…", cx)
                } else if let Some(message) = self.message.clone() {
                    centered_message(&message, cx)
                } else {
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .p_6()
                        .child(
                            img(self.path.clone())
                                .id("preview-window-source-image")
                                .max_w_full()
                                .max_h_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                }
            }
            PreviewKind::Other => v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(Icon::new(IconName::File).size(px(72.)).text_color(muted))
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("此文件没有内置预览"),
                )
                .into_any_element(),
        };

        v_flex()
            .key_context("KiteEditor")
            .on_action(cx.listener(Self::on_save))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_flex()
                    .h(px(48.))
                    .w_full()
                    .flex_shrink_0()
                    .px_4()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Icon::new(if self.kind == PreviewKind::Editor {
                            IconName::FileCode
                        } else {
                            IconName::FileText
                        })
                        .size_5()
                        .text_color(muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .child(self.name.clone()),
                    )
                    .when(self.is_dirty(), |this| {
                        this.child(div().text_xs().text_color(muted).child("●"))
                    })
                    .when(self.loading, |this| {
                        this.child(div().text_xs().text_color(muted).child("正在加载…"))
                    })
                    .child(
                        div()
                            .max_w(px(520.))
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(self.path_label.clone()),
                    ),
            )
            .child(self.render_toolbar(cx))
            .child(body)
            .child(self.render_status_bar(cx))
    }
}

pub(crate) fn preview_render_image(data: PreviewUiImage) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(data.width, data.height, data.bgra)
        .expect("preview image dimensions must match its BGRA buffer");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

fn centered_message(message: &str, cx: &App) -> AnyElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .justify_center()
        .p_8()
        .child(
            div()
                .max_w(px(560.))
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(message.to_string()),
        )
        .into_any_element()
}

fn display_language(language: &str) -> &'static str {
    match language {
        "rust" => "Rust",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "tsx" => "TSX",
        "python" => "Python",
        "json" => "JSON",
        "toml" => "TOML",
        "yaml" => "YAML",
        "markdown" => "Markdown",
        "html" => "HTML",
        "css" => "CSS",
        "c" => "C",
        "cpp" => "C++",
        "csharp" => "C#",
        "java" => "Java",
        "go" => "Go",
        "kotlin" => "Kotlin",
        "bash" => "Shell",
        "sql" => "SQL",
        "swift" => "Swift",
        "lua" => "Lua",
        "ruby" => "Ruby",
        "php" => "PHP",
        "proto" => "Protocol Buffers",
        "cmake" => "CMake",
        "make" => "Make",
        "diff" => "Diff",
        _ => "纯文本",
    }
}

fn plain_text_markdown(text: &str, extension: &str) -> String {
    let max_backticks = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((max_backticks + 1).max(3));
    let language = if extension.is_empty() {
        "text"
    } else {
        extension
    };
    format!("{fence}{language}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::{display_language, plain_text_markdown};

    #[test]
    fn plain_text_uses_a_safe_code_fence() {
        let value = plain_text_markdown("`inline` and ```block```", "rs");
        assert!(value.starts_with("````rs\n"));
        assert!(value.ends_with("\n````"));
    }

    #[test]
    fn editor_language_labels_are_stable() {
        assert_eq!(display_language("rust"), "Rust");
        assert_eq!(display_language("unknown"), "纯文本");
    }

    #[test]
    #[ignore = "opens a Markdown editor window on the Windows desktop"]
    fn live_markdown_follows_unsaved_edits_and_catches_up_when_reopened() {
        use super::{MARKDOWN_PREVIEW_DELAY, PreviewOpenTarget, PreviewWindow};
        use gpui_kit::{AppContext as _, WindowOptions};
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("kite-live-markdown-{stamp}.mk"));
        let original = "# Initial heading\n";
        std::fs::write(&path, original).expect("write Markdown fixture");
        let entry = PreviewOpenTarget::new(path.clone(), "Live Markdown fixture.mk");
        let (observed, result) = std::sync::mpsc::channel();
        gpui_kit::application()
            .with_assets(gpui_kit::assets::AllAssets)
            .run(move |cx| {
                gpui_kit::init(cx);
                let (window, view) =
                    gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                        cx.new(|cx| PreviewWindow::new(entry, window, cx))
                    })
                    .expect("open Markdown test window");
                cx.spawn(async move |cx| {
                    let check = async {
                        let rendered = || {
                            cx.update(|cx| {
                                view.read(cx)
                                    .text_view
                                    .as_ref()
                                    .map(|preview| {
                                        preview.read(cx).rendered_text().as_str().to_string()
                                    })
                                    .unwrap_or_default()
                            })
                        };
                        for (expected, next) in [
                            ("Initial heading", Some((false, "# Updated heading\n"))),
                            ("Updated heading", Some((true, "# Hidden edit\n"))),
                            ("Hidden edit", None),
                        ] {
                            if expected == "Hidden edit" {
                                if !rendered().contains("Updated heading") {
                                    return Err("hidden preview was updated");
                                }
                                cx.update(|cx| {
                                    window.update(cx, |_, window, cx| {
                                        view.update(cx, |editor, cx| {
                                            editor.toggle_markdown_preview(window, cx)
                                        });
                                    })
                                })
                                .map_err(|_| "show preview")?;
                            }
                            for _ in 0..50 {
                                if rendered().contains(expected) {
                                    break;
                                }
                                cx.background_executor()
                                    .timer(Duration::from_millis(30))
                                    .await;
                            }
                            if !rendered().contains(expected) {
                                return Err(expected);
                            }
                            if let Some((hide, next)) = next {
                                cx.update(|cx| {
                                    window.update(cx, |_, window, cx| {
                                        view.update(cx, |editor, cx| {
                                            if hide {
                                                editor.toggle_markdown_preview(window, cx);
                                            }
                                            editor.editor.as_ref().unwrap().update(
                                                cx,
                                                |state, cx| {
                                                    state.replace_all(next, window, cx);
                                                },
                                            );
                                        });
                                    })
                                })
                                .map_err(|_| "edit fixture")?;
                                if hide {
                                    cx.background_executor()
                                        .timer(MARKDOWN_PREVIEW_DELAY * 2)
                                        .await;
                                }
                            }
                        }
                        Ok(())
                    }
                    .await;
                    let _ = observed.send(check);
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
        let unchanged = std::fs::read_to_string(&path).expect("read fixture after editing");
        std::fs::remove_file(path).expect("remove test fixture");
        result
            .try_recv()
            .expect("observe Markdown window")
            .expect("live preview state");
        assert_eq!(unchanged, original);
    }
}
