use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::actions::{
    CloseTab, NewDocument, NextTab, OpenWorkbenchDocument, PreviousTab, SaveEditorAs,
};
use crate::mindmap_window::{
    MindmapDocumentEvent, MindmapWindow, create_new_mindmap_file, ensure_xmind_extension,
};
use crate::preview_window::{PreviewDocumentEvent, PreviewOpenTarget, PreviewWindow};
use crate::windows_capability_ui as session;
use crate::windows_capability_ui::{
    DocumentTab, DocumentUiSession, WorkbenchTab, WorkbenchTabKind, document_paths_equal,
};
use crate::windows_capability_ui::{
    EditorRegistry, EntryKind, FileEntry, PROVIDER_IMAGE, PROVIDER_MARKDOWN, PROVIDER_TEXT,
    PROVIDER_VIDEO, PROVIDER_XMIND, SortKey, SortSpec, load_directory_view,
};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// gpui_kit::* re-exports GPUI's `test` attribute. Keep Rust's built-in
// test attribute in scope so #[test] and #[gpui_kit::test] expand once.
#[cfg(test)]
use std::prelude::v1::test;
const DOCUMENT_TAB_BAR_HEIGHT: f32 = 36.;
const DOCUMENT_TAB_HEIGHT: f32 = 26.;
const DOCUMENT_TAB_WIDTH: f32 = 154.;
const DOCUMENT_SIDEBAR_WIDTH: f32 = 236.;
const DOCUMENT_SIDEBAR_MIN_WIDTH: f32 = 180.;
const DOCUMENT_SIDEBAR_MAX_WIDTH: f32 = 420.;
const DEFAULT_UNTITLED_NAME: &str = "未命名.md";
const DOCUMENT_EAGER_RESTORE_LIMIT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenDocumentOutcome {
    Opened,
    External,
}

pub(crate) fn is_documents_workspace_path(path: &Path) -> bool {
    session::resolve_workbench_document(path, None).is_ok_and(|resolution| {
        !resolution.external_required
            && matches!(
                resolution.descriptor.view_kind.as_str(),
                "text" | "image" | "video"
            )
    })
}

struct ClosePrompt {
    document_id: String,
    saving: bool,
}

struct ConflictPrompt {
    document_id: String,
    message: SharedString,
    overwriting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DocumentsWorkspaceEvent {
    ReadyToCloseWindow,
}

struct DocumentEntry {
    document: DocumentTab,
    title: String,
    view: DocumentView,
    _subscriptions: Vec<Subscription>,
}

enum DocumentView {
    Deferred(EntityId),
    Preview(Entity<PreviewWindow>),
    Mindmap(Entity<MindmapWindow>),
}

impl DocumentView {
    fn entity_id(&self) -> EntityId {
        match self {
            Self::Deferred(entity_id) => *entity_id,
            Self::Preview(view) => view.entity_id(),
            Self::Mindmap(view) => view.entity_id(),
        }
    }

    fn dirty(&self, cx: &App) -> bool {
        match self {
            Self::Deferred(_) => false,
            Self::Preview(view) => view.read(cx).is_dirty(),
            Self::Mindmap(view) => view.read(cx).is_dirty(),
        }
    }

    fn save(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Deferred(_) => {}
            Self::Preview(view) => view.update(cx, |view, cx| view.save(window, cx)),
            Self::Mindmap(view) => view.update(cx, |view, cx| view.save_now(cx)),
        }
    }

    fn save_as(&self, path: PathBuf, overwrite_confirmed: bool, window: &mut Window, cx: &mut App) {
        match self {
            Self::Deferred(_) => {}
            Self::Preview(view) => {
                view.update(cx, |view, cx| {
                    view.save_as(path, overwrite_confirmed, window, cx)
                });
            }
            Self::Mindmap(view) => {
                view.update(cx, |view, cx| view.save_as(path, overwrite_confirmed, cx));
            }
        }
    }

    fn reload(&self, cx: &mut App) {
        if let Self::Preview(view) = self {
            view.update(cx, |view, cx| view.reload_from_disk(cx));
        }
    }

    fn overwrite(&self, window: &mut Window, cx: &mut App) {
        if let Self::Preview(view) = self {
            view.update(cx, |view, cx| view.overwrite_current(window, cx));
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Deferred(_) => {}
            Self::Preview(view) => {
                view.update(cx, |view, cx| view.focus_embedded(window, cx));
            }
            Self::Mindmap(view) => {
                view.update(cx, |view, cx| view.focus_embedded(window, cx));
            }
        }
    }

    fn close(&self, discard_dirty: bool, cx: &mut App) {
        if let Self::Preview(view) = self {
            let _ = view.update(cx, |view, _| view.close_document_session(discard_dirty));
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            Self::Deferred(_) => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_xs()
                .child("正在载入文档…")
                .into_any_element(),
            Self::Preview(view) => view.clone().into_any_element(),
            Self::Mindmap(view) => view.clone().into_any_element(),
        }
    }
}

pub(crate) struct DocumentsWorkspace {
    tab: WorkbenchTab,
    registry: EditorRegistry,
    entries: Vec<DocumentEntry>,
    standalone: bool,
    close_prompt: Option<ClosePrompt>,
    conflict_prompt: Option<ConflictPrompt>,
    error: Option<SharedString>,
    close_window_when_clean: bool,
    focus_handle: FocusHandle,
}

impl DocumentsWorkspace {
    pub(crate) fn new(tab: WorkbenchTab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_mode(tab, false, window, cx)
    }

    fn new_standalone(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_mode(
            WorkbenchTab::new(WorkbenchTabKind::Documents),
            true,
            window,
            cx,
        )
    }

    fn new_with_mode(
        tab: WorkbenchTab,
        standalone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let registry = EditorRegistry::builtin();
        let lazy_restore = tab.documents.len() > DOCUMENT_EAGER_RESTORE_LIMIT;
        let requested_active_id = tab.active_document_tab.clone().filter(|id| {
            tab.documents
                .iter()
                .any(|document| document.document_id == *id)
        });
        let requested_active_path = tab
            .active_document_tab
            .as_ref()
            .and_then(|id| {
                tab.documents
                    .iter()
                    .find(|document| document.document_id == **id)
            })
            .map(|document| document.path.clone());
        let mut entries = Vec::new();
        if lazy_restore {
            // Large restored sessions must not read every file before first paint.
            // Only the active document is hydrated now; the rest open on demand.
            entries.extend(tab.documents.iter().map(|document| DocumentEntry {
                title: document_title_for_path(Path::new(&document.path)),
                document: document.clone(),
                view: DocumentView::Deferred(deferred_entity_id(&document.document_id)),
                _subscriptions: Vec::new(),
            }));
        } else {
            for document in &tab.documents {
                let resolved = session::open_workbench_document(
                    Path::new(&document.path),
                    Some(&document.provider_id),
                )
                .ok();
                if resolved
                    .as_ref()
                    .is_some_and(|resolved| resolved.external_required)
                {
                    continue;
                }
                let mut document = document.clone();
                if let Some(resolved) = resolved.as_ref() {
                    document.document_id = resolved.descriptor.document_id.clone();
                    document.path = resolved
                        .descriptor
                        .path
                        .as_ref()
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or(document.path);
                    document.provider_id = resolved.descriptor.provider_id.clone();
                }
                let prepared_session = resolved.and_then(|resolved| resolved.session);
                let Some(view) =
                    Self::create_view(&document, &registry, prepared_session, window, cx)
                else {
                    continue;
                };
                let subscriptions = Self::subscribe_document(&view, window, cx);
                entries.push(DocumentEntry {
                    title: document_title_for_path(Path::new(&document.path)),
                    document,
                    view,
                    _subscriptions: subscriptions,
                });
            }
        }
        let mut tab = tab;
        tab.documents = entries.iter().map(|entry| entry.document.clone()).collect();
        tab.active_document_tab = if lazy_restore {
            requested_active_id
                .filter(|id| {
                    entries
                        .iter()
                        .any(|entry| entry.document.document_id == *id)
                })
                .or_else(|| {
                    entries
                        .first()
                        .map(|entry| entry.document.document_id.clone())
                })
        } else {
            requested_active_path
                .and_then(|path| {
                    entries
                        .iter()
                        .find(|entry| {
                            document_paths_equal(Path::new(&entry.document.path), Path::new(&path))
                        })
                        .map(|entry| entry.document.document_id.clone())
                })
                .or_else(|| {
                    tab.documents
                        .first()
                        .map(|document| document.document_id.clone())
                })
        };
        let mut workspace = Self {
            tab,
            registry,
            entries,
            standalone,
            close_prompt: None,
            conflict_prompt: None,
            error: None,
            close_window_when_clean: false,
            focus_handle: cx.focus_handle(),
        };
        if lazy_restore && let Some(active_id) = workspace.tab.active_document_tab.clone() {
            workspace.hydrate_entry(&active_id, window, cx);
        }
        kite_core::perf_trace::mark("documents.workspace_ready");
        workspace
    }

    fn hydrate_entry(&mut self, document_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.document.document_id == document_id)
        else {
            return;
        };
        if !matches!(self.entries[index].view, DocumentView::Deferred(_)) {
            return;
        }
        let original_id = self.entries[index].document.document_id.clone();
        let path = PathBuf::from(&self.entries[index].document.path);
        let provider_id = self.entries[index].document.provider_id.clone();
        let resolved = match session::open_workbench_document(&path, Some(&provider_id)) {
            Ok(resolved) if !resolved.external_required => resolved,
            Ok(_) => {
                self.error = Some(format!("{} 需要由系统应用打开", path.display()).into());
                return;
            }
            Err(error) => {
                self.error = Some(format!("无法打开 {}：{error}", path.display()).into());
                return;
            }
        };
        let mut document = self.entries[index].document.clone();
        document.document_id = resolved.descriptor.document_id.clone();
        document.path = resolved
            .descriptor
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or(document.path);
        document.provider_id = resolved.descriptor.provider_id.clone();
        let Some(view) = Self::create_view(&document, &self.registry, resolved.session, window, cx)
        else {
            self.error = Some(format!("{} 无法在 Kite 中打开", path.display()).into());
            return;
        };
        let subscriptions = Self::subscribe_document(&view, window, cx);
        self.entries[index].document = document.clone();
        self.entries[index].title = document_title_for_path(Path::new(&document.path));
        self.entries[index].view = view;
        self.entries[index]._subscriptions = subscriptions;
        if self.tab.active_document_tab.as_deref() == Some(original_id.as_str()) {
            self.tab.active_document_tab = Some(document.document_id.clone());
        }
        if let Some(saved) = self
            .tab
            .documents
            .iter_mut()
            .find(|saved| saved.document_id == original_id)
        {
            *saved = document;
        }
        self.error = None;
        kite_core::perf_trace::mark("documents.view_hydrated");
    }

    fn create_view(
        document: &DocumentTab,
        registry: &EditorRegistry,
        mut prepared_session: Option<DocumentUiSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<DocumentView> {
        let path = PathBuf::from(&document.path);
        let Some(metadata) = std::fs::metadata(&path)
            .ok()
            .filter(|metadata| metadata.is_file())
        else {
            if let Some(session) = prepared_session.take() {
                let _ = session::close_document(&session, false);
            }
            return None;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| document.path.clone());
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
        match document.provider_id.as_str() {
            PROVIDER_MARKDOWN | PROVIDER_TEXT => {
                let target = PreviewOpenTarget::new(entry.path, entry.name);
                let view = if let Some(session) = prepared_session.take() {
                    cx.new(|cx| PreviewWindow::new_embedded_session(session, window, cx))
                } else {
                    cx.new(|cx| PreviewWindow::new_embedded(target, window, cx))
                };
                Some(DocumentView::Preview(view))
            }
            PROVIDER_IMAGE | PROVIDER_VIDEO => {
                if let Some(session) = prepared_session.take() {
                    let _ = session::close_document(&session, false);
                }
                Some(DocumentView::Preview(cx.new(|cx| {
                    PreviewWindow::new_embedded(
                        PreviewOpenTarget::new(entry.path, entry.name),
                        window,
                        cx,
                    )
                })))
            }
            PROVIDER_XMIND => {
                if let Some(session) = prepared_session.take() {
                    let _ = session::close_document(&session, false);
                }
                Some(DocumentView::Mindmap(cx.new(|cx| {
                    MindmapWindow::new_embedded(PathBuf::from(&document.path), window, cx)
                })))
            }
            _ => {
                if let Some(session) = prepared_session.take() {
                    let _ = session::close_document(&session, false);
                }
                let _ = registry;
                None
            }
        }
    }

    fn subscribe_document(
        view: &DocumentView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        match view {
            DocumentView::Deferred(_) => Vec::new(),
            DocumentView::Preview(preview) => vec![cx.subscribe_in(
                preview,
                window,
                |this, source, event: &PreviewDocumentEvent, window, cx| {
                    match event {
                        PreviewDocumentEvent::DirtyChanged => {}
                        PreviewDocumentEvent::SaveFinished(Ok(())) => {
                            this.error = None;
                            this.clear_conflict_for(source.entity_id());
                            if this.pending_close_for(source.entity_id()) {
                                this.force_close_entity(source.entity_id(), window, cx);
                            }
                        }
                        PreviewDocumentEvent::SaveFinished(Err(error)) => {
                            this.error = Some(error.clone().into());
                            if let Some(prompt) = this.close_prompt.as_mut() {
                                prompt.saving = false;
                            }
                            if let Some(prompt) = this.conflict_prompt.as_mut() {
                                prompt.overwriting = false;
                            }
                        }
                        PreviewDocumentEvent::SaveConflict(error) => {
                            this.show_conflict(source.entity_id(), error.clone(), cx);
                        }
                        PreviewDocumentEvent::CloseRequested => {
                            this.close_entity(source.entity_id(), window, cx);
                        }
                        PreviewDocumentEvent::SaveAsRequested => {
                            this.begin_save_as(source.entity_id(), window, cx);
                        }
                        PreviewDocumentEvent::SavedAs(Ok(path)) => {
                            this.apply_saved_as(source.entity_id(), path.clone(), cx);
                            if this.pending_close_for(source.entity_id()) {
                                this.force_close_entity(source.entity_id(), window, cx);
                            }
                        }
                        PreviewDocumentEvent::SavedAs(Err(error)) => {
                            this.error = Some(error.clone().into());
                            this.clear_save_in_progress(source.entity_id(), cx);
                        }
                    }
                    cx.notify();
                },
            )],
            DocumentView::Mindmap(mindmap) => vec![cx.subscribe_in(
                mindmap,
                window,
                |this, source, event: &MindmapDocumentEvent, window, cx| {
                    match event {
                        MindmapDocumentEvent::OpenRequested(path) => {
                            if let Err(error) = this.open_path(path, window, cx) {
                                this.error = Some(error.into());
                            }
                        }
                        MindmapDocumentEvent::NewRequested(path) => {
                            match create_new_mindmap_file(path.clone()) {
                                Ok(path) => {
                                    if let Err(error) = this.open_path(&path, window, cx) {
                                        this.error = Some(error.into());
                                    }
                                }
                                Err(error) => this.error = Some(error.into()),
                            }
                        }
                        MindmapDocumentEvent::SaveAsRequested => {
                            this.begin_save_as(source.entity_id(), window, cx);
                        }
                        MindmapDocumentEvent::Saved(Ok(())) => {
                            this.error = None;
                            if this.pending_close_for(source.entity_id()) {
                                this.force_close_entity(source.entity_id(), window, cx);
                            }
                        }
                        MindmapDocumentEvent::Saved(Err(error)) => {
                            this.error = Some(error.clone().into());
                            if let Some(prompt) = this.close_prompt.as_mut() {
                                prompt.saving = false;
                            }
                        }
                        MindmapDocumentEvent::SavedAs(Ok(path)) => {
                            this.apply_saved_as(source.entity_id(), path.clone(), cx);
                        }
                        MindmapDocumentEvent::SavedAs(Err(error)) => {
                            this.error = Some(error.clone().into());
                        }
                    }
                    cx.notify();
                },
            )],
        }
    }

    pub(crate) fn open_untitled(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.document.path.is_empty() && !entry.view.dirty(cx))
            .map(|entry| entry.document.document_id.clone())
        {
            self.tab.activate_document(&document_id);
            self.error = None;
            self.focus_active(window, cx);
            cx.notify();
            return Ok(());
        }
        let session = session::open_untitled_document(PROVIDER_MARKDOWN, DEFAULT_UNTITLED_NAME, "")
            .map_err(|error| error.to_string())?;
        let document = DocumentTab {
            document_id: session.descriptor.document_id.clone(),
            path: String::new(),
            provider_id: session.descriptor.provider_id.clone(),
            view_state: None,
        };
        let view = DocumentView::Preview(
            cx.new(|cx| PreviewWindow::new_untitled_embedded(session, window, cx)),
        );
        let subscriptions = Self::subscribe_document(&view, window, cx);
        self.tab.documents.push(document.clone());
        self.tab.activate_document(&document.document_id);
        self.entries.push(DocumentEntry {
            document,
            title: DEFAULT_UNTITLED_NAME.to_string(),
            view,
            _subscriptions: subscriptions,
        });
        self.error = None;
        self.focus_active(window, cx);
        kite_core::perf_trace::mark("documents.untitled_opened");
        cx.notify();
        Ok(())
    }

    fn dismiss_pristine_untitled(&mut self, cx: &mut Context<Self>) {
        let pristine = self
            .entries
            .iter()
            .filter(|entry| entry.document.path.is_empty() && !entry.view.dirty(cx))
            .map(|entry| entry.document.document_id.clone())
            .collect::<Vec<_>>();
        for document_id in &pristine {
            if let Some(entry) = self
                .entries
                .iter()
                .find(|entry| entry.document.document_id == *document_id)
            {
                entry.view.close(false, cx);
            }
            self.tab.close_document(document_id);
        }
        self.entries
            .retain(|entry| !pristine.contains(&entry.document.document_id));
    }

    pub(crate) fn open_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<OpenDocumentOutcome, String> {
        if crate::shell_fs::is_shell_namespace_path(path) {
            crate::shell_fs::open_item(path)?;
            return Ok(OpenDocumentOutcome::External);
        }
        let requested_name = path.file_name();
        if let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| {
                let stored = Path::new(&entry.document.path);
                stored == path
                    || (stored.file_name() == requested_name && document_paths_equal(stored, path))
            })
            .map(|entry| entry.document.document_id.clone())
        {
            self.activate_document(&document_id, window, cx);
            self.error = None;
            kite_core::perf_trace::mark("documents.document_reused");
            return Ok(OpenDocumentOutcome::Opened);
        }
        let resolution =
            session::open_workbench_document(path, None).map_err(|error| error.to_string())?;
        if resolution.external_required
            || !matches!(
                resolution.descriptor.view_kind.as_str(),
                "text" | "image" | "video" | "mindmap"
            )
        {
            crate::windows_capability_ui::open_file(path)?;
            return Ok(OpenDocumentOutcome::External);
        }

        let document = DocumentTab {
            document_id: resolution.descriptor.document_id,
            path: resolution
                .descriptor
                .path
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            provider_id: resolution.descriptor.provider_id,
            view_state: None,
        };
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.document.same_path(&document))
        {
            let id = self.entries[index].document.document_id.clone();
            if let Some(session) = resolution.session.as_ref() {
                let _ = session::close_document(session, false);
            }
            self.activate_document(&id, window, cx);
            self.error = None;
            return Ok(OpenDocumentOutcome::Opened);
        }

        let prepared_session = resolution.session;
        let Some(view) = Self::create_view(&document, &self.registry, prepared_session, window, cx)
        else {
            crate::windows_capability_ui::open_file(path)?;
            return Ok(OpenDocumentOutcome::External);
        };
        let subscriptions = Self::subscribe_document(&view, window, cx);
        self.dismiss_pristine_untitled(cx);
        self.tab.open_document(document.clone());
        self.entries.push(DocumentEntry {
            title: document_title_for_path(path),
            document,
            view,
            _subscriptions: subscriptions,
        });
        self.error = None;
        self.focus_active(window, cx);
        kite_core::perf_trace::mark("documents.document_opened");
        cx.notify();
        Ok(OpenDocumentOutcome::Opened)
    }

    pub(crate) fn workbench_tab(&self) -> WorkbenchTab {
        let mut tab = self.tab.clone();
        tab.documents = self
            .entries
            .iter()
            .filter(|entry| !entry.document.path.is_empty())
            .map(|entry| entry.document.clone())
            .collect();
        if !tab.documents.iter().any(|document| {
            tab.active_document_tab.as_deref() == Some(document.document_id.as_str())
        }) {
            tab.active_document_tab = tab
                .documents
                .first()
                .map(|document| document.document_id.clone());
        }
        tab
    }

    pub(crate) fn active_document_name(&self) -> Option<&str> {
        let id = self.tab.active_document_tab.as_deref()?;
        self.entries
            .iter()
            .find(|entry| entry.document.document_id == id)
            .map(|entry| entry.title.as_str())
    }

    pub(crate) fn active_document_path(&self) -> Option<&Path> {
        let id = self.tab.active_document_tab.as_deref()?;
        self.entries
            .iter()
            .find(|entry| entry.document.document_id == id)
            .filter(|entry| !entry.document.path.is_empty())
            .map(|entry| Path::new(&entry.document.path))
    }

    pub(crate) fn active_is_dirty(&self, cx: &App) -> bool {
        self.active_entry()
            .is_some_and(|entry| entry.view.dirty(cx))
    }

    pub(crate) fn has_dirty_documents(&self, cx: &App) -> bool {
        self.entries.iter().any(|entry| entry.view.dirty(cx))
    }

    pub(crate) fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(entry) = self.active_entry() {
            entry.view.focus(window, cx);
        } else {
            window.focus(&self.focus_handle, cx);
        }
    }

    fn on_save_as_action(&mut self, _: &SaveEditorAs, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document_id) = self.tab.active_document_tab.clone() else {
            self.error = Some("当前没有活动文档".into());
            cx.notify();
            return;
        };
        let Some(entity_id) = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == document_id)
            .map(|entry| entry.view.entity_id())
        else {
            return;
        };
        self.begin_save_as(entity_id, window, cx);
    }

    fn on_new_document_action(
        &mut self,
        _: &NewDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.open_untitled(window, cx) {
            self.error = Some(error.into());
            cx.notify();
        }
    }

    fn on_open_document_action(
        &mut self,
        _: &OpenWorkbenchDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("打开文档".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.error = Some(format!("无法打开文档选择器：{error}").into());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let mut failures = Vec::new();
                for path in paths {
                    if let Err(error) = this.open_path(&path, window, cx) {
                        failures.push(format!("{}：{error}", path.display()));
                    }
                }
                this.error = (!failures.is_empty()).then(|| failures.join("；").into());
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_save_as(&mut self, entity_id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.view.entity_id() == entity_id)
        else {
            return;
        };
        if !matches!(
            entry.document.provider_id.as_str(),
            PROVIDER_MARKDOWN | PROVIDER_TEXT | PROVIDER_XMIND
        ) {
            self.error = Some("当前 Provider 不支持另存为".into());
            self.clear_save_in_progress(entity_id, cx);
            cx.notify();
            return;
        }
        let original_path = PathBuf::from(&entry.document.path);
        let suggested_name = entry.title.clone();
        let directory = original_path
            .parent()
            .filter(|path| path.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested_name));
        cx.spawn_in(window, async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(path)) => path,
                Ok(Err(error)) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.error = Some(format!("无法打开另存为对话框：{error}").into());
                        this.clear_save_in_progress(entity_id, cx);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.clear_save_in_progress(entity_id, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let Some(path) = selected else {
                let _ = this.update_in(cx, |this, _, cx| {
                    this.clear_save_in_progress(entity_id, cx);
                    cx.notify();
                });
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.complete_save_as(entity_id, path, window, cx);
            });
        })
        .detach();
    }

    fn complete_save_as(
        &mut self,
        entity_id: EntityId,
        selected_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_save_as(entity_id, selected_path, false, window, cx);
    }

    fn prepare_save_as(
        &mut self,
        entity_id: EntityId,
        selected_path: PathBuf,
        overwrite_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.view.entity_id() == entity_id)
        else {
            return;
        };
        let original_path = PathBuf::from(&self.entries[index].document.path);
        let provider_id = self.entries[index].document.provider_id.clone();
        let destination = normalize_save_as_path(&original_path, selected_path, &provider_id);
        let conflicting_index = self
            .entries
            .iter()
            .enumerate()
            .find_map(|(other_index, entry)| {
                (other_index != index
                    && !entry.document.path.is_empty()
                    && document_paths_equal(Path::new(&entry.document.path), &destination))
                .then_some(other_index)
            });
        if let Some(other_index) = conflicting_index {
            let existing_id = self.entries[other_index].document.document_id.clone();
            self.activate_document(&existing_id, window, cx);
            self.error = Some("目标文件已在另一个 Tab 中打开，已切换到该 Tab".into());
            self.clear_save_in_progress(entity_id, cx);
            cx.notify();
            return;
        }
        let resolution = match self.registry.resolve_destination(&destination, None) {
            Ok(resolution) => resolution,
            Err(error) => {
                self.error = Some(error.into());
                self.clear_save_in_progress(entity_id, cx);
                cx.notify();
                return;
            }
        };
        if resolution.provider_id.as_str() != provider_id {
            self.error = Some("另存为路径必须保持当前文档的编辑器类型".into());
            self.clear_save_in_progress(entity_id, cx);
            cx.notify();
            return;
        }
        match destination.try_exists() {
            Ok(true) if !overwrite_confirmed => {
                self.confirm_save_as_overwrite(entity_id, destination, window, cx);
                return;
            }
            Ok(_) => {}
            Err(error) => {
                self.error = Some(format!("无法确认另存为目标：{error}").into());
                self.clear_save_in_progress(entity_id, cx);
                cx.notify();
                return;
            }
        }
        self.error = None;
        self.entries[index]
            .view
            .save_as(destination, overwrite_confirmed, window, cx);
        cx.notify();
    }

    fn confirm_save_as_overwrite(
        &mut self,
        entity_id: EntityId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity().downgrade();
        let cancel_entity = entity.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let path = path.clone();
            alert
                .title("覆盖已有文件？")
                .description(format!("{} 已存在。继续会替换该文件。", path.display()))
                .confirm()
                .ok_text("覆盖")
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    if let Some(entity) = entity.upgrade() {
                        entity.update(cx, |this, cx| {
                            this.prepare_save_as(entity_id, path.clone(), true, window, cx);
                        });
                    }
                    true
                })
                .on_cancel({
                    let cancel_entity = cancel_entity.clone();
                    move |_, _, cx| {
                        if let Some(entity) = cancel_entity.upgrade() {
                            entity.update(cx, |this, cx| {
                                this.clear_save_in_progress(entity_id, cx);
                            });
                        }
                        true
                    }
                })
        });
    }

    fn apply_saved_as(&mut self, entity_id: EntityId, path: PathBuf, cx: &mut Context<Self>) {
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.view.entity_id() == entity_id)
        else {
            return;
        };
        let old_document_id = self.entries[index].document.document_id.clone();
        if let Err(error) = self.entries[index]
            .document
            .update_saved_path(&path, &self.registry)
        {
            self.error = Some(error.into());
            cx.notify();
            return;
        }
        self.entries[index].title = document_title_for_path(&path);
        let updated = self.entries[index].document.clone();
        let updated_document_id = updated.document_id.clone();
        if let Some(document) = self
            .tab
            .documents
            .iter_mut()
            .find(|document| document.document_id == old_document_id)
        {
            *document = updated;
        }
        if self.tab.active_document_tab.as_deref() == Some(old_document_id.as_str()) {
            self.tab.active_document_tab = Some(updated_document_id.clone());
        }
        if let Some(prompt) = self
            .close_prompt
            .as_mut()
            .filter(|prompt| prompt.document_id == old_document_id)
        {
            prompt.document_id = updated_document_id.clone();
        }
        if let Some(prompt) = self
            .conflict_prompt
            .as_mut()
            .filter(|prompt| prompt.document_id == old_document_id)
        {
            prompt.document_id = updated_document_id;
        }
        self.error = None;
        cx.notify();
    }

    fn show_conflict(&mut self, entity_id: EntityId, message: String, cx: &mut Context<Self>) {
        let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.view.entity_id() == entity_id)
            .map(|entry| entry.document.document_id.clone())
        else {
            return;
        };
        if let Some(prompt) = self.close_prompt.as_mut() {
            prompt.saving = false;
        }
        self.conflict_prompt = Some(ConflictPrompt {
            document_id,
            message: message.into(),
            overwriting: false,
        });
        self.error = None;
        cx.notify();
    }

    fn clear_conflict_for(&mut self, entity_id: EntityId) {
        let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.view.entity_id() == entity_id)
            .map(|entry| entry.document.document_id.clone())
        else {
            return;
        };
        if self
            .conflict_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.document_id == document_id)
        {
            self.conflict_prompt = None;
        }
    }

    fn keep_conflict_changes(&mut self, cx: &mut Context<Self>) {
        self.close_window_when_clean = false;
        self.conflict_prompt = None;
        cx.notify();
    }

    fn reload_conflicted_document(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.conflict_prompt.as_ref() else {
            return;
        };
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == prompt.document_id)
        else {
            return;
        };
        entry.view.reload(cx);
        self.conflict_prompt = None;
        self.error = None;
        cx.notify();
    }

    fn overwrite_conflicted_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.conflict_prompt.as_mut() else {
            return;
        };
        prompt.overwriting = true;
        let document_id = prompt.document_id.clone();
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == document_id)
        else {
            return;
        };
        entry.view.overwrite(window, cx);
        cx.notify();
    }

    pub(crate) fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document_id) = self.tab.active_document_tab.clone() else {
            return;
        };
        self.close_document(&document_id, window, cx);
    }

    fn close_first_dirty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.view.dirty(cx))
            .map(|entry| entry.document.document_id.clone())
        else {
            return;
        };
        self.tab.activate_document(&document_id);
        self.close_document(&document_id, window, cx);
    }

    pub(crate) fn begin_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_window_when_clean = true;
        if self.has_dirty_documents(cx) {
            self.close_first_dirty(window, cx);
        } else {
            self.close_window_when_clean = false;
            cx.emit(DocumentsWorkspaceEvent::ReadyToCloseWindow);
        }
    }

    pub(crate) fn next_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.move_active(true, window, cx);
    }

    pub(crate) fn previous_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.move_active(false, window, cx);
    }

    fn move_active(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.len() < 2 {
            return;
        }
        let Some(active_id) = self.tab.active_document_tab.as_deref() else {
            return;
        };
        let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.document.document_id == active_id)
        else {
            return;
        };
        let next = if forward {
            (index + 1) % self.entries.len()
        } else {
            (index + self.entries.len() - 1) % self.entries.len()
        };
        let id = self.entries[next].document.document_id.clone();
        self.activate_document(&id, window, cx);
    }

    fn active_entry(&self) -> Option<&DocumentEntry> {
        let id = self.tab.active_document_tab.as_deref()?;
        self.entries
            .iter()
            .find(|entry| entry.document.document_id == id)
    }

    fn activate_document(
        &mut self,
        document_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tab.activate_document(document_id) {
            return;
        }
        self.hydrate_entry(document_id, window, cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    fn close_entity(&mut self, entity_id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.view.entity_id() == entity_id)
            .map(|entry| entry.document.document_id.clone())
        else {
            return;
        };
        self.close_document(&document_id, window, cx);
    }

    fn close_document(&mut self, document_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == document_id)
        else {
            return;
        };
        if entry.view.dirty(cx) {
            self.close_prompt = Some(ClosePrompt {
                document_id: document_id.to_string(),
                saving: false,
            });
            cx.notify();
            return;
        }
        self.force_close_document(document_id, window, cx);
    }

    fn pending_close_for(&self, entity_id: EntityId) -> bool {
        self.close_prompt.as_ref().is_some_and(|prompt| {
            self.entries
                .iter()
                .find(|entry| entry.document.document_id == prompt.document_id)
                .is_some_and(|entry| entry.view.entity_id() == entity_id)
        })
    }

    fn force_close_entity(
        &mut self,
        entity_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.view.entity_id() == entity_id)
            .map(|entry| entry.document.document_id.clone())
        else {
            return;
        };
        self.force_close_document(&document_id, window, cx);
    }

    fn force_close_document(
        &mut self,
        document_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_prompt = None;
        if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == document_id)
        {
            let discard_dirty = entry.view.dirty(cx);
            entry.view.close(discard_dirty, cx);
        }
        self.tab.close_document(document_id);
        self.entries
            .retain(|entry| entry.document.document_id != document_id);
        if self.close_window_when_clean || (self.standalone && self.entries.is_empty()) {
            if self.has_dirty_documents(cx) {
                self.close_first_dirty(window, cx);
            } else {
                self.close_window_when_clean = false;
                cx.emit(DocumentsWorkspaceEvent::ReadyToCloseWindow);
            }
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    fn clear_save_in_progress(&mut self, entity_id: EntityId, cx: &mut Context<Self>) {
        let Some(document_id) = self
            .entries
            .iter()
            .find(|entry| entry.view.entity_id() == entity_id)
            .map(|entry| entry.document.document_id.clone())
        else {
            return;
        };
        if let Some(prompt) = self
            .close_prompt
            .as_mut()
            .filter(|prompt| prompt.document_id == document_id)
        {
            prompt.saving = false;
        }
        cx.notify();
    }

    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.close_prompt.as_ref() else {
            return;
        };
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == prompt.document_id)
        else {
            return;
        };
        if !entry.view.dirty(cx) {
            let document_id = prompt.document_id.clone();
            self.force_close_document(&document_id, window, cx);
            return;
        }
        if let Some(prompt) = self.close_prompt.as_mut() {
            prompt.saving = true;
        }
        entry.view.save(window, cx);
        cx.notify();
    }

    fn cancel_close(&mut self, cx: &mut Context<Self>) {
        self.close_window_when_clean = false;
        self.close_prompt = None;
        cx.notify();
    }

    fn render_tab_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let hover = crate::gpui_theme::hover_surface(cx);
        let active_background = crate::gpui_theme::active_tab_surface(cx);
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let active_id = self.tab.active_document_tab.clone();

        let tabs = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let active = active_id.as_deref() == Some(entry.document.document_id.as_str());
                let dirty = entry.view.dirty(cx);
                let document_id = entry.document.document_id.clone();
                let close_id = document_id.clone();
                let title = entry.title.clone();
                let select = h_flex()
                    .id(("document-tab-select", index))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(7.))
                    .items_center()
                    .pl(px(9.))
                    .pr(px(2.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate_document(&document_id, window, cx);
                    }))
                    .child(
                        Icon::new(if entry.document.provider_id == PROVIDER_XMIND {
                            IconName::FileText
                        } else {
                            IconName::FileCode
                        })
                        .size(px(13.))
                        .text_color(if active { primary } else { muted }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .when(active, |this| this.font_semibold())
                            .text_color(if active { foreground } else { muted })
                            .child(title),
                    )
                    .when(dirty, |this| {
                        this.child(div().text_color(primary).child("●"))
                    });
                h_flex()
                    .id(("document-tab", index))
                    .w(px(DOCUMENT_TAB_WIDTH))
                    .h(px(DOCUMENT_TAB_HEIGHT))
                    .flex_shrink_0()
                    .items_center()
                    .rounded(px(8.))
                    .bg(if active {
                        active_background
                    } else {
                        transparent_black()
                    })
                    .when(!active, |this| this.hover(move |style| style.bg(hover)))
                    .child(select)
                    .child(
                        Button::new(("document-tab-close", index))
                            .ghost()
                            .compact()
                            .icon(IconName::X)
                            .tooltip("关闭文档")
                            .size(px(18.))
                            .rounded(px(5.))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.close_document(&close_id, window, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        h_flex()
            .h(px(DOCUMENT_TAB_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .px(px(8.))
            .gap(px(6.))
            .items_center()
            .bg(crate::gpui_theme::chrome_surface(cx))
            .border_b_1()
            .border_color(crate::gpui_theme::hairline(cx))
            .child(
                h_flex()
                    .id("documents-tab-scroll")
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .items_center()
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                Button::new("documents-open-tab")
                    .ghost()
                    .compact()
                    .size(px(24.))
                    .p_0()
                    .rounded(px(6.))
                    .flex_shrink_0()
                    .icon(IconName::Plus)
                    .tooltip("打开文档…")
                    .accessibility_label("打开文档")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.on_open_document_action(&OpenWorkbenchDocument, window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_close_prompt(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.close_prompt.as_ref() else {
            return div().into_any_element();
        };
        let name = self
            .entries
            .iter()
            .find(|entry| entry.document.document_id == prompt.document_id)
            .map(|entry| entry.title.clone())
            .unwrap_or_else(|| "文档".to_string());
        let saving = prompt.saving;
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().background.opacity(0.82))
            .child(
                v_flex()
                    .w(px(440.))
                    .gap_3()
                    .p_5()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().title_bar)
                    .shadow_xl()
                    .child(div().text_lg().font_semibold().child("文档有未保存的修改"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("“{name}”尚未保存。关闭前要保存修改吗？")),
                    )
                    .when_some(self.error.as_ref(), |this, error| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(error.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("document-close-cancel")
                                    .ghost()
                                    .label("继续编辑")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.cancel_close(cx)
                                    })),
                            )
                            .child(
                                Button::new("document-close-discard")
                                    .outline()
                                    .label("放弃修改")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        let Some(id) = this
                                            .close_prompt
                                            .as_ref()
                                            .map(|prompt| prompt.document_id.clone())
                                        else {
                                            return;
                                        };
                                        this.force_close_document(&id, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("document-close-save")
                                    .primary()
                                    .label(if saving {
                                        "正在保存…"
                                    } else {
                                        "保存并关闭"
                                    })
                                    .disabled(saving)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.save_and_close(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_conflict_prompt(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.conflict_prompt.as_ref() else {
            return div().into_any_element();
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().background.opacity(0.84))
            .child(
                v_flex()
                    .w(px(500.))
                    .gap_3()
                    .p_5()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().title_bar)
                    .shadow_xl()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .child("文件已在 Kite 外修改"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(prompt.message.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("请选择重新加载磁盘内容、覆盖磁盘，或保留当前编辑内容。"),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("document-conflict-keep")
                                    .ghost()
                                    .label("保留我的修改")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.keep_conflict_changes(cx)
                                    })),
                            )
                            .child(
                                Button::new("document-conflict-reload")
                                    .outline()
                                    .label("重新加载")
                                    .disabled(prompt.overwriting)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.reload_conflicted_document(cx)
                                    })),
                            )
                            .child(
                                Button::new("document-conflict-overwrite")
                                    .primary()
                                    .label(if prompt.overwriting {
                                        "正在覆盖…"
                                    } else {
                                        "覆盖磁盘"
                                    })
                                    .disabled(prompt.overwriting)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.overwrite_conflicted_document(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Focusable for DocumentsWorkspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DocumentsWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_bar = self.render_tab_bar(cx);
        let active = self.active_entry().map(|entry| entry.view.element());
        let prompt = self.render_close_prompt(cx);
        let conflict_prompt = self.render_conflict_prompt(cx);
        v_flex()
            .id("documents-workspace")
            .key_context("KiteDocuments")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(transparent_black())
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(Self::on_new_document_action))
            .on_action(cx.listener(Self::on_open_document_action))
            .on_action(cx.listener(Self::on_save_as_action))
            .child(tab_bar)
            .when_some(self.error.as_ref(), |this, error| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .max_h(px(64.))
                        .overflow_hidden()
                        .px_3()
                        .py_1p5()
                        .bg(cx.theme().danger.opacity(0.10))
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                )
            })
            .when_some(active, |this, active| {
                this.child(div().flex_1().min_h_0().w_full().child(active))
            })
            .when(self.entries.is_empty(), |this| {
                this.child(
                    v_flex()
                        .flex_1()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(
                            Icon::new(IconName::FileText)
                                .size(px(64.))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(div().text_sm().font_medium().child("Documents"))
                        .child(
                            div()
                                .max_w(px(520.))
                                .text_xs()
                                .text_center()
                                .text_color(cx.theme().muted_foreground)
                                .child("打开 Markdown、文本、图片或视频文档，或新建一个 Markdown 文件。"),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("documents-empty-open")
                                        .primary()
                                        .label("打开文档…")
                                        .on_click(cx.listener(
                                            |this, _: &ClickEvent, window, cx| {
                                                this.on_open_document_action(
                                                    &OpenWorkbenchDocument,
                                                    window,
                                                    cx,
                                                )
                                            },
                                        )),
                                )
                                .child(
                                    Button::new("documents-empty-new")
                                        .label("新建文档")
                                        .on_click(cx.listener(
                                            |this, _: &ClickEvent, window, cx| {
                                                this.on_new_document_action(
                                                    &NewDocument,
                                                    window,
                                                    cx,
                                                )
                                            },
                                        )),
                                ),
                        ),
                )
            })
            .when(self.close_prompt.is_some(), |this| this.child(prompt))
            .when(self.conflict_prompt.is_some(), |this| {
                this.child(conflict_prompt)
            })
    }
}

#[derive(Clone)]
struct DocumentsWindowRegistration {
    window: AnyWindowHandle,
    host: WeakEntity<DocumentsWindow>,
}

thread_local! {
    static DOCUMENTS_WINDOW: RefCell<Option<DocumentsWindowRegistration>> = const { RefCell::new(None) };
}

fn clear_documents_window_registration(window_id: gpui_kit::WindowId) {
    DOCUMENTS_WINDOW.with(|registration| {
        let mut registration = registration.borrow_mut();
        if registration
            .as_ref()
            .is_some_and(|registered| registered.window.window_id() == window_id)
        {
            *registration = None;
        }
    });
}

#[derive(Clone)]
struct DocumentsSidebarRow {
    entry: FileEntry,
    depth: usize,
}

pub(crate) struct DocumentsWindow {
    workspace: Entity<DocumentsWorkspace>,
    _workspace_subscription: Subscription,
    sidebar_resize_state: Entity<ResizableState>,
    root: PathBuf,
    sidebar_entries: HashMap<PathBuf, Arc<Vec<FileEntry>>>,
    sidebar_expanded: HashSet<PathBuf>,
    sidebar_loading: HashSet<PathBuf>,
    sidebar_error: Option<SharedString>,
}

impl DocumentsWindow {
    fn new(
        initial_paths: Vec<PathBuf>,
        workspace_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = cx.new(|cx| {
            let mut workspace = DocumentsWorkspace::new_standalone(window, cx);
            let mut failures = Vec::new();
            if initial_paths.is_empty() {
                if let Err(error) = workspace.open_untitled(window, cx) {
                    failures.push(format!("无法新建文档：{error}"));
                }
            } else {
                for path in initial_paths {
                    if let Err(error) = workspace.open_path(&path, window, cx) {
                        failures.push(format!("{}：{error}", path.display()));
                    }
                }
            }
            workspace.error = (!failures.is_empty()).then(|| failures.join("；").into());
            workspace
        });
        let workspace_subscription = cx.subscribe_in(
            &workspace,
            window,
            |_, _, event: &DocumentsWorkspaceEvent, window, _| {
                if *event == DocumentsWorkspaceEvent::ReadyToCloseWindow {
                    clear_documents_window_registration(window.window_handle().window_id());
                    window.remove_window();
                }
            },
        );
        let workspace_for_focus = workspace.downgrade();
        window.defer(cx, move |window, cx| {
            if let Some(workspace) = workspace_for_focus.upgrade() {
                workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
            }
        });
        let workspace_for_close = workspace.downgrade();
        window.on_window_should_close(cx, move |window, app| {
            let Some(workspace) = workspace_for_close.upgrade() else {
                return true;
            };
            if workspace.read(app).has_dirty_documents(app) {
                workspace.update(app, |workspace, cx| {
                    workspace.begin_window_close(window, cx);
                });
                false
            } else {
                workspace.update(app, |workspace, cx| {
                    for entry in &workspace.entries {
                        entry.view.close(false, cx);
                    }
                });
                clear_documents_window_registration(window.window_handle().window_id());
                true
            }
        });
        let mut this = Self {
            workspace,
            _workspace_subscription: workspace_subscription,
            sidebar_resize_state: cx.new(|_| ResizableState::default()),
            root: workspace_root.clone(),
            sidebar_entries: HashMap::new(),
            sidebar_expanded: HashSet::new(),
            sidebar_loading: HashSet::new(),
            sidebar_error: None,
        };
        this.load_sidebar_directory(workspace_root, window, cx);
        this
    }

    fn set_workspace_root(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !root.is_dir() || document_paths_equal(&self.root, &root) {
            return;
        }
        self.root = root;
        self.sidebar_entries.clear();
        self.sidebar_expanded.clear();
        self.sidebar_loading.clear();
        self.sidebar_error = None;
        let root = self.root.clone();
        self.load_sidebar_directory(root, window, cx);
    }

    fn refresh_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_entries.clear();
        self.sidebar_expanded.clear();
        self.sidebar_loading.clear();
        self.sidebar_error = None;
        let root = self.root.clone();
        self.load_sidebar_directory(root, window, cx);
    }

    fn load_sidebar_directory(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_loading.contains(&path) {
            return;
        }
        self.sidebar_loading.insert(path.clone());
        cx.notify();
        let query_path = path.clone();
        let update_path = path;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    load_directory_view(
                        &query_path,
                        SortSpec {
                            key: SortKey::Name,
                            ascending: true,
                        },
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.sidebar_loading.remove(&update_path);
                match result {
                    Ok(snapshot) => {
                        this.sidebar_entries
                            .insert(update_path, Arc::clone(&snapshot.entries));
                        this.sidebar_error = None;
                    }
                    Err(error) => {
                        this.sidebar_error = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_sidebar_directory(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_expanded.remove(&path) {
            cx.notify();
            return;
        }
        self.sidebar_expanded.insert(path.clone());
        if !self.sidebar_entries.contains_key(&path) {
            self.load_sidebar_directory(path, window, cx);
        }
        cx.notify();
    }

    fn open_sidebar_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let result = self
            .workspace
            .update(cx, |workspace, cx| workspace.open_path(&path, window, cx));
        match result {
            Ok(_) => self.sidebar_error = None,
            Err(error) => self.sidebar_error = Some(error.into()),
        }
        cx.notify();
    }

    fn collect_sidebar_rows(
        &self,
        directory: &Path,
        depth: usize,
        rows: &mut Vec<DocumentsSidebarRow>,
    ) {
        let Some(entries) = self.sidebar_entries.get(directory) else {
            return;
        };
        for entry in entries.iter() {
            rows.push(DocumentsSidebarRow {
                entry: entry.clone(),
                depth,
            });
            if entry.is_dir() && self.sidebar_expanded.contains(&entry.path) {
                self.collect_sidebar_rows(&entry.path, depth + 1, rows);
            }
        }
    }

    fn sidebar_rows(&self) -> Vec<DocumentsSidebarRow> {
        let mut rows = Vec::new();
        self.collect_sidebar_rows(&self.root, 0, &mut rows);
        rows
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let active_path = self
            .workspace
            .read(cx)
            .active_document_path()
            .map(Path::to_path_buf);
        let root_name = documents_root_name(&self.root);
        let loading_root = self.sidebar_loading.contains(&self.root);
        let hover = crate::gpui_theme::hover_surface(cx);
        let active_bg = crate::gpui_theme::sidebar_selection_bg(cx);
        let muted = cx.theme().muted_foreground;
        let rows = self.sidebar_rows();
        let tree_rows = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let is_dir = row.entry.kind == EntryKind::Directory;
                let expanded = self.sidebar_expanded.contains(&row.entry.path);
                let selected = active_path
                    .as_deref()
                    .is_some_and(|path| document_paths_equal(path, &row.entry.path));
                let icon = if is_dir {
                    if expanded {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    }
                } else {
                    document_file_icon(&row.entry)
                };
                let path = row.entry.path.clone();
                let click_path = path.clone();
                h_flex()
                    .id(("documents-sidebar-row", index))
                    .role(Role::Button)
                    .aria_label(if is_dir {
                        format!("文件夹 {}", row.entry.name)
                    } else {
                        format!("文件 {}", row.entry.name)
                    })
                    .aria_selected(selected)
                    .w_full()
                    .h(px(27.))
                    .pl(px(8. + row.depth as f32 * 15.))
                    .pr_2()
                    .gap_1p5()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(selected, |this| this.bg(active_bg))
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if is_dir {
                            this.toggle_sidebar_directory(click_path.clone(), window, cx);
                        } else {
                            this.open_sidebar_file(click_path.clone(), window, cx);
                        }
                    }))
                    .child(
                        div()
                            .size(px(12.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(is_dir, |this| {
                                this.child(
                                    Icon::new(if expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .size(px(11.))
                                    .text_color(muted),
                                )
                            }),
                    )
                    .child(Icon::new(icon).size(px(14.)).text_color(muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .child(row.entry.name.clone()),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let empty_message = if loading_root {
            Some("正在读取目录…")
        } else if self.sidebar_error.is_none() && tree_rows.is_empty() {
            Some("此文件夹为空")
        } else {
            None
        };

        v_flex()
            .w_full()
            .h_full()
            .flex_shrink_0()
            .bg(crate::gpui_theme::sidebar_surface(cx))
            .border_r_1()
            .border_color(crate::gpui_theme::hairline(cx))
            .child(
                h_flex()
                    .h(px(DOCUMENT_TAB_BAR_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(crate::gpui_theme::hairline(cx))
                    .child(
                        Icon::new(IconName::FolderTree)
                            .size(px(14.))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(11.5))
                            .font_semibold()
                            .child(root_name),
                    )
                    .child(
                        Button::new("documents-sidebar-refresh")
                            .ghost()
                            .compact()
                            .size(px(24.))
                            .p_0()
                            .rounded(px(6.))
                            .icon(IconName::RotateCw)
                            .tooltip("刷新目录树")
                            .accessibility_label("刷新目录树")
                            .disabled(loading_root)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.refresh_sidebar(window, cx);
                            })),
                    ),
            )
            .when_some(self.sidebar_error.clone(), |this, error| {
                this.child(
                    div()
                        .mx_2()
                        .my_1()
                        .max_h(px(42.))
                        .overflow_hidden()
                        .rounded(px(6.))
                        .bg(cx.theme().danger.opacity(0.10))
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(
                v_flex()
                    .id("documents-sidebar-tree")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scrollbar()
                    .py_1()
                    .when_some(empty_message, |this, message| {
                        this.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_xs()
                                .text_color(muted)
                                .child(message),
                        )
                    })
                    .children(tree_rows),
            )
            .into_any_element()
    }

    fn open_paths(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.update(cx, |workspace, cx| {
            let mut failures = Vec::new();
            for path in paths {
                if let Err(error) = workspace.open_path(path, window, cx) {
                    failures.push(format!("{}：{error}", path.display()));
                }
            }
            workspace.error = (!failures.is_empty()).then(|| failures.join("；").into());
            workspace.focus_active(window, cx);
            cx.notify();
        });
        cx.notify();
    }
}

impl Render for DocumentsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.render_sidebar(cx);
        let sidebar_panel = resizable_panel()
            .size(px(DOCUMENT_SIDEBAR_WIDTH))
            .size_range(px(DOCUMENT_SIDEBAR_MIN_WIDTH)..px(DOCUMENT_SIDEBAR_MAX_WIDTH))
            .fixed()
            .child(sidebar);
        let workspace_panel = resizable_panel().child(self.workspace.clone());
        h_flex()
            .id("documents-window")
            .size_full()
            .bg(crate::gpui_theme::window_backdrop(cx))
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.workspace
                    .update(cx, |workspace, cx| workspace.close_active(window, cx));
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.workspace
                    .update(cx, |workspace, cx| workspace.next_tab(window, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.workspace
                    .update(cx, |workspace, cx| workspace.previous_tab(window, cx));
            }))
            .child(
                h_resizable("documents-window-layout")
                    .with_state(&self.sidebar_resize_state)
                    .child(sidebar_panel)
                    .child(workspace_panel),
            )
    }
}

pub(crate) fn open_documents_window(
    paths: Vec<PathBuf>,
    workspace_root: Option<PathBuf>,
    cx: &mut App,
) -> Result<(), String> {
    let existing = DOCUMENTS_WINDOW.with(|registration| registration.borrow().clone());
    if let Some(existing) = existing {
        if let Some(host) = existing.host.upgrade() {
            let paths_for_update = paths.clone();
            let root_for_update = workspace_root.clone();
            if cx
                .update_window(existing.window, move |_, window, cx| {
                    host.update(cx, |host, cx| {
                        if let Some(root) = root_for_update {
                            host.set_workspace_root(root, window, cx);
                        }
                        host.open_paths(&paths_for_update, window, cx);
                    });
                    window.activate_window();
                })
                .is_ok()
            {
                return Ok(());
            }
        }
        clear_documents_window_registration(existing.window.window_id());
    }

    let root = resolve_documents_root(&paths, workspace_root);
    let title = paths
        .first()
        .and_then(|path| path.file_name())
        .map(|name| format!("Documents — {}", name.to_string_lossy()))
        .unwrap_or_else(|| "Kite Documents".to_string());
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        window_background: WindowBackgroundAppearance::Blurred,
        window_bounds: Some(WindowBounds::centered(size(px(1_320.), px(840.)), cx)),
        window_min_size: Some(size(px(1_040.), px(640.))),
        ..Default::default()
    };
    let (window_handle, host) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| DocumentsWindow::new(paths, root, window, cx))
    })
    .map_err(|error| format!("无法打开 Documents 窗口：{error}"))?;
    DOCUMENTS_WINDOW.with(|registration| {
        *registration.borrow_mut() = Some(DocumentsWindowRegistration {
            window: window_handle,
            host: host.downgrade(),
        });
    });
    let _ = window_handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

fn resolve_documents_root(paths: &[PathBuf], requested: Option<PathBuf>) -> PathBuf {
    let candidate = requested
        .filter(|path| path.is_dir())
        .or_else(|| {
            paths.first().and_then(|path| {
                if path.is_dir() {
                    Some(path.clone())
                } else {
                    path.parent()
                        .filter(|parent| parent.is_dir())
                        .map(Path::to_path_buf)
                }
            })
        })
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    dunce::canonicalize(&candidate).unwrap_or(candidate)
}

fn documents_root_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| root.display().to_string())
}

fn document_file_icon(entry: &FileEntry) -> IconName {
    if entry.is_dir() {
        return IconName::Folder;
    }
    match entry.extension.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdx" | "mk" | "txt" | "rtf" | "pdf" | "doc" | "docx" => {
            IconName::FileText
        }
        "rs" | "swift" | "js" | "jsx" | "ts" | "tsx" | "py" | "go" | "java" | "c" | "h" | "cpp"
        | "hpp" | "sh" | "zsh" | "toml" | "yaml" | "yml" | "json" => IconName::FileCode,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" | "bmp" => IconName::FileImage,
        "mp4" | "m4v" | "mov" | "avi" | "mkv" | "webm" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp" => {
            IconName::FileVideoCamera
        }
        _ => IconName::File,
    }
}

fn normalize_save_as_path(original: &Path, selected: PathBuf, provider_id: &str) -> PathBuf {
    if provider_id == PROVIDER_XMIND {
        return ensure_xmind_extension(selected);
    }
    if selected.extension().is_some() {
        return selected;
    }
    if let Some(extension) = original.extension() {
        return selected.with_extension(extension);
    }
    match provider_id {
        PROVIDER_MARKDOWN => selected.with_extension("md"),
        PROVIDER_TEXT => selected.with_extension("txt"),
        _ => selected,
    }
}

fn deferred_entity_id(document_id: &str) -> EntityId {
    use std::hash::{Hash as _, Hasher as _};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    document_id.hash(&mut hasher);
    EntityId::from(hasher.finish())
}

fn document_title_for_path(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| DEFAULT_UNTITLED_NAME.to_string())
}

impl EventEmitter<DocumentsWorkspaceEvent> for DocumentsWorkspace {}

#[cfg(test)]
mod tests {
    use super::{
        DOCUMENT_SIDEBAR_MAX_WIDTH, DOCUMENT_SIDEBAR_MIN_WIDTH, DOCUMENT_SIDEBAR_WIDTH,
        normalize_save_as_path,
    };
    use crate::windows_capability_ui::{PROVIDER_MARKDOWN, PROVIDER_TEXT, PROVIDER_XMIND};
    use std::path::{Path, PathBuf};

    #[test]
    fn provider_ids_are_stable_document_view_routes() {
        let providers = [PROVIDER_MARKDOWN, PROVIDER_TEXT, PROVIDER_XMIND, "external"];
        assert_eq!(providers, ["markdown", "text", "xmind", "external"]);
    }

    #[test]
    fn document_sidebar_default_width_stays_inside_drag_bounds() {
        assert!(DOCUMENT_SIDEBAR_MIN_WIDTH < DOCUMENT_SIDEBAR_WIDTH);
        assert!(DOCUMENT_SIDEBAR_WIDTH < DOCUMENT_SIDEBAR_MAX_WIDTH);
    }

    #[test]
    fn save_as_preserves_extension_when_omitted() {
        assert_eq!(
            normalize_save_as_path(
                Path::new("notes.md"),
                PathBuf::from("copy"),
                PROVIDER_MARKDOWN
            ),
            PathBuf::from("copy.md")
        );
        assert_eq!(
            normalize_save_as_path(
                Path::new("notes.md"),
                PathBuf::from("copy.txt"),
                PROVIDER_MARKDOWN
            ),
            PathBuf::from("copy.txt")
        );
        assert_eq!(
            normalize_save_as_path(
                Path::new("map.xmind"),
                PathBuf::from("copy"),
                PROVIDER_XMIND
            ),
            PathBuf::from("copy.xmind")
        );
        assert_eq!(
            normalize_save_as_path(
                Path::new("map.xmind"),
                PathBuf::from("report.txt"),
                PROVIDER_XMIND
            ),
            PathBuf::from("report.xmind"),
            "XMind Save As must normalize before the final overwrite check"
        );
    }

    #[test]
    fn untitled_save_as_adds_the_provider_extension() {
        assert_eq!(
            normalize_save_as_path(Path::new(""), PathBuf::from("notes"), PROVIDER_MARKDOWN),
            PathBuf::from("notes.md")
        );
        assert_eq!(
            normalize_save_as_path(Path::new(""), PathBuf::from("notes"), PROVIDER_TEXT),
            PathBuf::from("notes.txt")
        );
        assert_eq!(
            normalize_save_as_path(Path::new(""), PathBuf::from("notes.txt"), PROVIDER_TEXT),
            PathBuf::from("notes.txt")
        );
    }
}

#[cfg(all(test, target_os = "windows"))]
mod controller_tests {
    use super::*;
    use crate::windows_capability_ui::WorkbenchTabKind;
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct WorkspaceFixture {
        directory: PathBuf,
    }

    impl WorkspaceFixture {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default();
            let directory = std::env::temp_dir().join(format!(
                "kite-documents-workspace-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).expect("create workspace fixture");
            Self { directory }
        }

        fn xmind(&self, name: &str) -> PathBuf {
            self.copy_xmind(name, "kite-rust-gpui-capability.xmind")
        }

        fn multisheet_xmind(&self, name: &str) -> PathBuf {
            self.copy_xmind(name, "xmind-zen-multisheet.xmind")
        }

        fn copy_xmind(&self, name: &str, fixture_name: &str) -> PathBuf {
            let path = self.directory.join(name);
            fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/mindmap")
                    .join(fixture_name),
                &path,
            )
            .expect("copy xmind fixture");
            path
        }
    }

    impl Drop for WorkspaceFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            crate::app::KiteApp::bind_keys(cx);
        });
    }

    fn documents_tab(paths: &[PathBuf]) -> WorkbenchTab {
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);
        for path in paths {
            tab.open_document_path(path, &registry)
                .expect("open document path");
        }
        tab
    }

    fn add_workspace(
        cx: &mut TestAppContext,
        tab: WorkbenchTab,
    ) -> (Entity<DocumentsWorkspace>, &mut VisualTestContext) {
        cx.add_window_view(move |window, cx| DocumentsWorkspace::new(tab, window, cx))
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    fn note_input_value(
        workspace: &Entity<DocumentsWorkspace>,
        cx: &mut VisualTestContext,
    ) -> String {
        workspace.read_with(cx, |workspace, cx| {
            let entry = workspace.active_entry().expect("active document");
            match &entry.view {
                DocumentView::Mindmap(view) => view.read(cx).test_note_plain_value(cx),
                DocumentView::Deferred(_) | DocumentView::Preview(_) => {
                    panic!("expected an active Mindmap document")
                }
            }
        })
    }

    fn focus_active(workspace: &Entity<DocumentsWorkspace>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
        });
    }

    #[gpui_kit::test]
    fn large_restored_sessions_defer_inactive_document_views(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("lazy-restore");
        let paths = (0..6)
            .map(|index| {
                let path = fixture.directory.join(format!("note-{index}.md"));
                fs::write(&path, format!("# Note {index}\n")).expect("write markdown fixture");
                path
            })
            .collect::<Vec<_>>();
        let tab = documents_tab(&paths);
        let active_id = tab.active_document_tab.clone().expect("active document");
        let (workspace, cx) = add_workspace(cx, tab);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 6);
            let deferred = workspace
                .entries
                .iter()
                .filter(|entry| matches!(&entry.view, DocumentView::Deferred(_)))
                .count();
            assert_eq!(deferred, 5, "only the active restored document is hydrated");
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(active_id.as_str())
            );
            assert!(workspace.entries.iter().any(|entry| {
                entry.document.document_id == active_id
                    && matches!(&entry.view, DocumentView::Preview(_))
            }));
        });
        let first_id = workspace.read_with(cx, |workspace, _| {
            workspace.entries[0].document.document_id.clone()
        });
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&first_id, window, cx);
            });
        });
        workspace.read_with(cx, |workspace, _| {
            assert!(matches!(
                workspace.entries[0].view,
                DocumentView::Preview(_)
            ));
        });
    }

    #[gpui_kit::test]
    fn embedded_ctrl_o_opens_a_documents_tab_without_a_top_level_window(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("embedded-ctrl-o");
        let existing = fixture.xmind("existing.xmind");
        let requested = fixture.xmind("requested.xmind");
        let tab = documents_tab(&[existing]);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        focus_active(&workspace, cx);
        let windows_before = cx.update(|_, cx| cx.windows().len());

        cx.simulate_keystrokes("ctrl-o");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(move |_| Some(vec![requested.clone()]));
        cx.run_until_parked();
        draw(cx);

        assert_eq!(cx.update(|_, cx| cx.windows().len()), windows_before);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 2);
            assert_eq!(workspace.tab.documents.len(), 2);
            let active = workspace.active_entry().expect("active requested document");
            assert!(document_paths_equal(
                Path::new(&active.document.path),
                Path::new(&fixture.directory.join("requested.xmind"))
            ));
        });
    }

    #[gpui_kit::test]
    fn embedded_ctrl_n_creates_and_opens_a_documents_tab_without_a_top_level_window(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let fixture = WorkspaceFixture::new("embedded-ctrl-n");
        let existing = fixture.xmind("existing.xmind");
        let tab = documents_tab(&[existing]);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        focus_active(&workspace, cx);
        let windows_before = cx.update(|_, cx| cx.windows().len());
        let selected_without_extension = fixture.directory.join("new-map");

        cx.simulate_keystrokes("ctrl-n");
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(move |_| Some(selected_without_extension.clone()));
        cx.run_until_parked();
        draw(cx);

        assert_eq!(cx.update(|_, cx| cx.windows().len()), windows_before);
        let created = fixture.directory.join("new-map.xmind");
        assert!(
            created.is_file(),
            "embedded Ctrl+N must create the XMind file"
        );
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 2);
            assert_eq!(workspace.tab.documents.len(), 2);
            let active = workspace.active_entry().expect("active new document");
            assert!(document_paths_equal(
                Path::new(&active.document.path),
                &created
            ));
        });
    }

    #[gpui_kit::test]
    fn empty_documents_ctrl_n_creates_a_markdown_document(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("empty-ctrl-n");
        let (workspace, cx) = add_workspace(cx, WorkbenchTab::new(WorkbenchTabKind::Documents));
        draw(cx);
        focus_active(&workspace, cx);
        let selected_without_extension = fixture.directory.join("new-document");

        cx.simulate_keystrokes("ctrl-n");
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(move |_| Some(selected_without_extension.clone()));
        cx.run_until_parked();
        draw(cx);

        let created = fixture.directory.join("new-document.md");
        assert!(
            created.is_file(),
            "Ctrl+N must create the default Markdown file"
        );
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 1);
            assert_eq!(workspace.tab.documents.len(), 1);
            assert!(document_paths_equal(
                Path::new(&workspace.entries[0].document.path),
                &created
            ));
        });
    }

    #[gpui_kit::test]
    fn empty_documents_ctrl_o_opens_a_provider_routed_document(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("empty-ctrl-o");
        let markdown = fixture.directory.join("notes.md");
        fs::write(&markdown, "# Notes\n").expect("write markdown fixture");
        let (workspace, cx) = add_workspace(cx, WorkbenchTab::new(WorkbenchTabKind::Documents));
        draw(cx);
        focus_active(&workspace, cx);

        cx.simulate_keystrokes("ctrl-o");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(move |_| Some(vec![markdown.clone()]));
        cx.run_until_parked();
        draw(cx);

        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 1);
            assert_eq!(workspace.entries[0].document.provider_id, PROVIDER_MARKDOWN);
        });
    }

    #[gpui_kit::test]
    fn opening_a_hard_link_alias_does_not_create_a_second_controller_tab(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("hard-link-open");
        let source = fixture.xmind("source.xmind");
        let alias = source.parent().expect("parent").join("alias.xmind");
        fs::hard_link(&source, &alias).expect("create hard link");
        let (workspace, cx) = add_workspace(cx, WorkbenchTab::new(WorkbenchTabKind::Documents));

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace
                    .open_path(&source, window, cx)
                    .expect("open source");
                workspace
                    .open_path(&alias, window, cx)
                    .expect("open hard-link alias");
            });
        });

        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 1);
            assert_eq!(workspace.tab.documents.len(), 1);
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(workspace.tab.documents[0].document_id.as_str())
            );
        });
    }

    #[gpui_kit::test]
    fn save_as_conflict_rejects_overwrite_and_activates_existing_tab(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("save-as-conflict");
        let source = fixture.xmind("source.xmind");
        let target = fixture.xmind("target.xmind");
        let mut tab = documents_tab(&[source.clone(), target.clone()]);
        let source_id = tab.documents[0].document_id.clone();
        let target_id = tab.documents[1].document_id.clone();
        tab.activate_document(&source_id);
        let (workspace, cx) = add_workspace(cx, tab);
        let source_entity =
            workspace.read_with(cx, |workspace, _| workspace.entries[0].view.entity_id());

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.prepare_save_as(source_entity, target, false, window, cx);
            });
        });

        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(target_id.as_str()),
                "a Save As collision must focus the already-open target"
            );
            assert!(
                workspace
                    .error
                    .as_ref()
                    .is_some_and(|error| error.contains("已在另一个 Tab 中打开")),
                "the rejection must remain visibly explained"
            );
        });
    }

    #[gpui_kit::test]
    fn three_xmind_tabs_isolate_dirty_undo_and_close(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("three-xmind-isolation");
        let paths = [
            fixture.multisheet_xmind("first.xmind"),
            fixture.multisheet_xmind("second.xmind"),
            fixture.multisheet_xmind("third.xmind"),
        ];
        let mut tab = documents_tab(&paths);
        let ids = tab
            .documents
            .iter()
            .map(|document| document.document_id.clone())
            .collect::<Vec<_>>();
        let first_id = ids[0].clone();
        let second_id = ids[1].clone();
        let third_id = ids[2].clone();
        tab.activate_document(&first_id);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        cx.run_until_parked();
        draw(cx);

        let initial_entities = workspace.read_with(cx, |workspace, _| {
            workspace
                .entries
                .iter()
                .map(|entry| (entry.document.document_id.clone(), entry.view.entity_id()))
                .collect::<Vec<_>>()
        });
        let entity_for = |document_id: &str| {
            initial_entities
                .iter()
                .find(|(id, _)| id == document_id)
                .map(|(_, entity)| *entity)
                .expect("document entity")
        };
        let dirty_states = |workspace: &DocumentsWorkspace, cx: &App| {
            workspace
                .entries
                .iter()
                .map(|entry| entry.view.dirty(cx))
                .collect::<Vec<_>>()
        };
        let note_on_first_sheet = "note infonew line of note";

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&first_id, window, cx);
            });
        });
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "the first tab must start at its root without an Inspector note"
        );
        cx.simulate_keystrokes("right right");
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            note_on_first_sheet,
            "the first tab Inspector must follow the selected note topic on sheet 1"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                let entry = workspace.active_entry().expect("active first");
                let view = match &entry.view {
                    DocumentView::Mindmap(view) => view.clone(),
                    DocumentView::Deferred(_) | DocumentView::Preview(_) => {
                        panic!("expected an active Mindmap document")
                    }
                };
                view.update(cx, |view, cx| view.test_switch_sheet(1, window, cx));
            });
        });
        cx.run_until_parked();
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "switching the first tab to sheet 2 must refresh its Inspector content"
        );
        focus_active(&workspace, cx);

        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(dirty_states(workspace, cx), vec![true, false, false]);
            assert_eq!(
                workspace
                    .active_entry()
                    .expect("active first")
                    .view
                    .entity_id(),
                entity_for(&first_id)
            );
        });
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "editing sheet 2 must not restore the first tab's sheet 1 Inspector note"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&second_id, window, cx);
            });
        });
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(second_id.as_str())
            );
            assert_eq!(
                dirty_states(workspace, cx),
                vec![true, false, false],
                "switching to another tab must not leak or clear the first tab's dirty state"
            );
        });
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "the second tab must not inherit the first tab's sheet or Inspector state"
        );
        cx.simulate_keystrokes("right right");
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            note_on_first_sheet,
            "the second tab Inspector must independently follow its own sheet 1 note topic"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&third_id, window, cx);
            });
        });
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(third_id.as_str())
            );
            assert_eq!(
                dirty_states(workspace, cx),
                vec![true, false, false],
                "inspecting another tab's sheet must not dirty any document"
            );
        });
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "the third tab must retain its own sheet 1 root Inspector state"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&first_id, window, cx);
            });
        });
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(dirty_states(workspace, cx), vec![true, false, false]);
            assert_eq!(
                workspace
                    .active_entry()
                    .expect("active first")
                    .view
                    .entity_id(),
                entity_for(&first_id)
            );
        });
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "the first tab must retain its own sheet 2 Inspector state after switching tabs"
        );

        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(
                dirty_states(workspace, cx),
                vec![true, false, false],
                "undo must stay scoped to the first tab"
            );
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&second_id, window, cx);
            });
        });
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            note_on_first_sheet,
            "undo in the first tab must not reset the second tab's Inspector selection"
        );
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(dirty_states(workspace, cx), vec![true, false, false]);
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&first_id, window, cx);
            });
        });
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "returning to the first tab must preserve its sheet 2 Inspector state"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.close_document(&second_id, window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.entries.len(), 2);
            assert_eq!(workspace.tab.documents.len(), 2);
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(first_id.as_str())
            );
            assert_eq!(
                dirty_states(workspace, cx),
                vec![true, false],
                "closing a clean tab must not change the remaining dirty state"
            );
            assert_eq!(
                workspace.entries[0].view.entity_id(),
                entity_for(&first_id),
                "closing another tab must preserve the active editor entity"
            );
            assert_eq!(
                workspace.entries[1].view.entity_id(),
                entity_for(&third_id),
                "closing another tab must preserve the remaining editor entity"
            );
        });
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "closing the second tab must not change the first tab's sheet 2 Inspector state"
        );

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&third_id, window, cx);
            });
        });
        draw(cx);
        assert_eq!(
            note_input_value(&workspace, cx),
            "",
            "the remaining third tab must retain its independent Inspector state"
        );
    }

    #[gpui_kit::test]
    fn three_xmind_tabs_keep_distinct_controller_entities_when_switching(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("three-xmind");
        let paths = [
            fixture.xmind("one.xmind"),
            fixture.xmind("two.xmind"),
            fixture.xmind("three.xmind"),
        ];
        let tab = documents_tab(&paths);
        let ids = tab
            .documents
            .iter()
            .map(|document| document.document_id.clone())
            .collect::<Vec<_>>();
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        cx.run_until_parked();
        draw(cx);

        let entities = workspace.read_with(cx, |workspace, _| {
            workspace
                .entries
                .iter()
                .map(|entry| entry.view.entity_id())
                .collect::<Vec<_>>()
        });
        assert_eq!(entities.len(), 3);
        assert_eq!(
            entities
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3,
            "each document tab must own an independent editor entity"
        );

        for (index, id) in ids.iter().enumerate() {
            cx.update(|window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.activate_document(id, window, cx);
                });
            });
            draw(cx);
            cx.simulate_keystrokes("tab");
            workspace.read_with(cx, |workspace, cx| {
                assert_eq!(
                    workspace.tab.active_document_tab.as_deref(),
                    Some(id.as_str())
                );
                assert_eq!(
                    workspace
                        .active_entry()
                        .expect("active entry")
                        .view
                        .entity_id(),
                    entities[index]
                );
                let dirty = workspace
                    .entries
                    .iter()
                    .map(|entry| entry.view.dirty(cx))
                    .collect::<Vec<_>>();
                assert!(
                    dirty[..=index].iter().all(|dirty| *dirty),
                    "editing tab {index} must not be lost when switching"
                );
                assert!(
                    dirty[index + 1..].iter().all(|dirty| !*dirty),
                    "editing tab {index} must not dirty another tab"
                );
            });
        }
    }

    #[gpui_kit::test]
    fn window_close_walks_every_dirty_document(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("window-close-dirty-queue");
        let paths = [fixture.xmind("first.xmind"), fixture.xmind("second.xmind")];
        let mut tab = documents_tab(&paths);
        let ids = tab
            .documents
            .iter()
            .map(|document| document.document_id.clone())
            .collect::<Vec<_>>();
        tab.activate_document(&ids[0]);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        cx.run_until_parked();
        draw(cx);

        for id in &ids {
            cx.update(|window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.activate_document(id, window, cx);
                });
            });
            draw(cx);
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
        }
        workspace.read_with(cx, |workspace, cx| {
            assert!(workspace.entries.iter().all(|entry| entry.view.dirty(cx)));
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.begin_window_close(window, cx);
            });
        });
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.close_window_when_clean);
            assert_eq!(
                workspace
                    .close_prompt
                    .as_ref()
                    .map(|prompt| prompt.document_id.as_str()),
                Some(ids[0].as_str())
            );
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.force_close_document(&ids[0], window, cx);
            });
        });
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace
                    .close_prompt
                    .as_ref()
                    .map(|prompt| prompt.document_id.as_str()),
                Some(ids[1].as_str()),
                "after resolving one dirty document the next close prompt must appear"
            );
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.force_close_document(&ids[1], window, cx);
            });
        });
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.entries.is_empty());
            assert!(!workspace.close_window_when_clean);
        });
    }
}

#[cfg(all(test, target_os = "windows"))]
mod controller_tests_followup {
    use super::*;
    use crate::windows_capability_ui::WorkbenchTabKind;
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct WorkspaceFixture {
        directory: PathBuf,
    }

    impl WorkspaceFixture {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default();
            let directory = std::env::temp_dir().join(format!(
                "kite-documents-workspace-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).expect("create workspace fixture");
            Self { directory }
        }

        fn xmind(&self, name: &str) -> PathBuf {
            let path = self.directory.join(name);
            fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/mindmap/kite-rust-gpui-capability.xmind"),
                &path,
            )
            .expect("copy xmind fixture");
            path
        }
    }

    impl Drop for WorkspaceFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            crate::app::KiteApp::bind_keys(cx);
        });
    }

    fn documents_tab(paths: &[PathBuf]) -> WorkbenchTab {
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);
        for path in paths {
            tab.open_document_path(path, &registry)
                .expect("open document path");
        }
        tab
    }

    fn add_workspace(
        cx: &mut TestAppContext,
        tab: WorkbenchTab,
    ) -> (Entity<DocumentsWorkspace>, &mut VisualTestContext) {
        cx.add_window_view(move |window, cx| DocumentsWorkspace::new(tab, window, cx))
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    fn focus_active(workspace: &Entity<DocumentsWorkspace>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
        });
    }

    #[gpui_kit::test]
    fn embedded_ctrl_o_opens_a_documents_tab_without_a_top_level_window(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("embedded-ctrl-o");
        let existing = fixture.xmind("existing.xmind");
        let requested = fixture.xmind("requested.xmind");
        let tab = documents_tab(&[existing]);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        focus_active(&workspace, cx);
        let windows_before = cx.update(|_, cx| cx.windows().len());

        cx.simulate_keystrokes("ctrl-o");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(move |_| Some(vec![requested.clone()]));
        cx.run_until_parked();
        draw(cx);

        assert_eq!(cx.update(|_, cx| cx.windows().len()), windows_before);
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 2);
            assert_eq!(workspace.tab.documents.len(), 2);
            let active = workspace.active_entry().expect("active requested document");
            assert!(document_paths_equal(
                Path::new(&active.document.path),
                Path::new(&fixture.directory.join("requested.xmind"))
            ));
        });
    }

    #[gpui_kit::test]
    fn embedded_ctrl_n_creates_and_opens_a_documents_tab_without_a_top_level_window(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let fixture = WorkspaceFixture::new("embedded-ctrl-n");
        let existing = fixture.xmind("existing.xmind");
        let tab = documents_tab(&[existing]);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        focus_active(&workspace, cx);
        let windows_before = cx.update(|_, cx| cx.windows().len());
        let selected_without_extension = fixture.directory.join("new-map");

        cx.simulate_keystrokes("ctrl-n");
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(move |_| Some(selected_without_extension.clone()));
        cx.run_until_parked();
        draw(cx);

        assert_eq!(cx.update(|_, cx| cx.windows().len()), windows_before);
        let created = fixture.directory.join("new-map.xmind");
        assert!(
            created.is_file(),
            "embedded Ctrl+N must create the XMind file"
        );
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 2);
            assert_eq!(workspace.tab.documents.len(), 2);
            let active = workspace.active_entry().expect("active new document");
            assert!(document_paths_equal(
                Path::new(&active.document.path),
                &created
            ));
        });
    }

    #[gpui_kit::test]
    fn opening_a_hard_link_alias_does_not_create_a_second_controller_tab(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("hard-link-open");
        let source = fixture.xmind("source.xmind");
        let alias = source.parent().expect("parent").join("alias.xmind");
        fs::hard_link(&source, &alias).expect("create hard link");
        let (workspace, cx) = add_workspace(cx, WorkbenchTab::new(WorkbenchTabKind::Documents));

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace
                    .open_path(&source, window, cx)
                    .expect("open source");
                workspace
                    .open_path(&alias, window, cx)
                    .expect("open hard-link alias");
            });
        });

        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.entries.len(), 1);
            assert_eq!(workspace.tab.documents.len(), 1);
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(workspace.tab.documents[0].document_id.as_str())
            );
        });
    }

    #[gpui_kit::test]
    fn save_as_conflict_rejects_overwrite_and_activates_existing_tab(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("save-as-conflict");
        let source = fixture.xmind("source.xmind");
        let target = fixture.xmind("target.xmind");
        let mut tab = documents_tab(&[source.clone(), target.clone()]);
        let source_id = tab.documents[0].document_id.clone();
        let target_id = tab.documents[1].document_id.clone();
        tab.activate_document(&source_id);
        let (workspace, cx) = add_workspace(cx, tab);
        let source_entity =
            workspace.read_with(cx, |workspace, _| workspace.entries[0].view.entity_id());

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.prepare_save_as(source_entity, target, false, window, cx);
            });
        });

        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(target_id.as_str()),
                "a Save As collision must focus the already-open target"
            );
            assert!(
                workspace
                    .error
                    .as_ref()
                    .is_some_and(|error| error.contains("已在另一个 Tab 中打开")),
                "the rejection must remain visibly explained"
            );
        });
    }

    #[gpui_kit::test]
    fn three_xmind_tabs_isolate_dirty_undo_and_close(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("three-xmind-isolation");
        let paths = [
            fixture.xmind("first.xmind"),
            fixture.xmind("second.xmind"),
            fixture.xmind("third.xmind"),
        ];
        let mut tab = documents_tab(&paths);
        let ids = tab
            .documents
            .iter()
            .map(|document| document.document_id.clone())
            .collect::<Vec<_>>();
        let first_id = ids[0].clone();
        let second_id = ids[1].clone();
        let third_id = ids[2].clone();
        tab.activate_document(&first_id);
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        cx.run_until_parked();
        draw(cx);

        let initial_entities = workspace.read_with(cx, |workspace, _| {
            workspace
                .entries
                .iter()
                .map(|entry| (entry.document.document_id.clone(), entry.view.entity_id()))
                .collect::<Vec<_>>()
        });
        let entity_for = |document_id: &str| {
            initial_entities
                .iter()
                .find(|(id, _)| id == document_id)
                .map(|(_, entity)| *entity)
                .expect("document entity")
        };
        let dirty_states = |workspace: &DocumentsWorkspace, cx: &App| {
            workspace
                .entries
                .iter()
                .map(|entry| entry.view.dirty(cx))
                .collect::<Vec<_>>()
        };

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&first_id, window, cx);
            });
        });
        draw(cx);
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(dirty_states(workspace, cx), vec![true, false, false]);
            assert_eq!(
                workspace
                    .active_entry()
                    .expect("active first")
                    .view
                    .entity_id(),
                entity_for(&first_id)
            );
        });

        for clean_id in [&second_id, &third_id] {
            cx.update(|window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.activate_document(clean_id, window, cx);
                });
            });
            draw(cx);
            workspace.read_with(cx, |workspace, cx| {
                assert_eq!(
                    workspace.tab.active_document_tab.as_deref(),
                    Some(clean_id.as_str())
                );
                assert_eq!(
                    dirty_states(workspace, cx),
                    vec![true, false, false],
                    "switching to another tab must not leak or clear the first tab's dirty state"
                );
            });
        }

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.activate_document(&first_id, window, cx);
            });
        });
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(dirty_states(workspace, cx), vec![true, false, false]);
            assert_eq!(
                workspace
                    .active_entry()
                    .expect("active first")
                    .view
                    .entity_id(),
                entity_for(&first_id)
            );
        });

        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(
                dirty_states(workspace, cx),
                vec![true, false, false],
                "undo must stay scoped to the first tab"
            );
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.close_document(&second_id, window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, cx| {
            assert_eq!(workspace.entries.len(), 2);
            assert_eq!(workspace.tab.documents.len(), 2);
            assert_eq!(
                workspace.tab.active_document_tab.as_deref(),
                Some(first_id.as_str())
            );
            assert_eq!(
                dirty_states(workspace, cx),
                vec![true, false],
                "closing a clean tab must not change the remaining dirty state"
            );
            assert_eq!(
                workspace.entries[0].view.entity_id(),
                entity_for(&first_id),
                "closing another tab must preserve the active editor entity"
            );
            assert_eq!(
                workspace.entries[1].view.entity_id(),
                entity_for(&third_id),
                "closing another tab must preserve the remaining editor entity"
            );
        });
    }

    #[gpui_kit::test]
    fn three_xmind_tabs_keep_distinct_controller_entities_when_switching(cx: &mut TestAppContext) {
        init(cx);
        let fixture = WorkspaceFixture::new("three-xmind");
        let paths = [
            fixture.xmind("one.xmind"),
            fixture.xmind("two.xmind"),
            fixture.xmind("three.xmind"),
        ];
        let tab = documents_tab(&paths);
        let ids = tab
            .documents
            .iter()
            .map(|document| document.document_id.clone())
            .collect::<Vec<_>>();
        let (workspace, cx) = add_workspace(cx, tab);
        draw(cx);
        cx.run_until_parked();
        draw(cx);

        let entities = workspace.read_with(cx, |workspace, _| {
            workspace
                .entries
                .iter()
                .map(|entry| entry.view.entity_id())
                .collect::<Vec<_>>()
        });
        assert_eq!(entities.len(), 3);
        assert_eq!(
            entities
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3,
            "each document tab must own an independent editor entity"
        );

        for (index, id) in ids.iter().enumerate() {
            cx.update(|window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.activate_document(id, window, cx);
                });
            });
            draw(cx);
            cx.simulate_keystrokes("tab");
            workspace.read_with(cx, |workspace, cx| {
                assert_eq!(
                    workspace.tab.active_document_tab.as_deref(),
                    Some(id.as_str())
                );
                assert_eq!(
                    workspace
                        .active_entry()
                        .expect("active entry")
                        .view
                        .entity_id(),
                    entities[index]
                );
                let dirty = workspace
                    .entries
                    .iter()
                    .map(|entry| entry.view.dirty(cx))
                    .collect::<Vec<_>>();
                assert!(
                    dirty[..=index].iter().all(|dirty| *dirty),
                    "editing tab {index} must not be lost when switching"
                );
                assert!(
                    dirty[index + 1..].iter().all(|dirty| !*dirty),
                    "editing tab {index} must not dirty another tab"
                );
            });
        }
    }
}
