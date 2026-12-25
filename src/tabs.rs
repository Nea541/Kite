use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::actions::{
    CloseTab, NewTab, NextTab, PreviousTab, ShowDocumentsMode, ShowFilesMode, ShowGitMode,
};
use crate::app::{AppLaunchTarget, KiteApp, SharedClipboard, TabRequest};
use crate::documents_workspace::{
    DocumentsWorkspace, DocumentsWorkspaceEvent, is_documents_workspace_path, open_documents_window,
};
use crate::git_workspace::GitWorkspace;
use crate::mindmap_window::{is_xmind_path, open_mindmap_window};
use crate::windows_capability_ui::{
    self as session, GitClientWindowState as GitClientWindowSessionDto,
    SessionState as SessionStateDto, SessionTab as SessionTabDto, WORKBENCH_TAB_DOCUMENTS,
    WORKBENCH_TAB_FILES, WORKBENCH_TAB_GIT, WorkbenchTab, WorkbenchTabKind,
    plan_restored_files_tabs,
};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Icon, StyledExt as _, ThemeMode, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const TAB_BAR_HEIGHT: f32 = crate::gpui_theme::WINDOW_TOP_BAR_HEIGHT;
const TAB_HEIGHT: f32 = 26.;
const TAB_WIDTH: f32 = 154.;

struct FilesTabEntry {
    view: Entity<KiteApp>,
    _subscription: Subscription,
    _tab_subscription: Subscription,
}

pub struct KiteWindow {
    files_tabs: Vec<FilesTabEntry>,
    active_files_index: usize,
    documents: Entity<DocumentsWorkspace>,
    git_workspaces: HashMap<String, Entity<GitWorkspace>>,
    active_git_repository: Option<String>,
    active_mode: WorkbenchTabKind,
    clipboard: SharedClipboard,
    files_tab_scroll: ScrollHandle,
    focus_handle: FocusHandle,
    restored_git_client_windows: Vec<GitClientWindowSessionDto>,
    status_message: Option<SharedString>,
    restore_warning: Option<SharedString>,
    session_revision: Arc<Mutex<Option<String>>>,
    session_save_gate: Arc<Mutex<()>>,
    session_save_stopped: Arc<AtomicBool>,
    session_save_tx: futures_channel::mpsc::UnboundedSender<SessionStateDto>,
    last_scheduled_session: Option<SessionStateDto>,
    last_persisted_session: Option<SessionStateDto>,
    _session_save_task: Task<()>,
    _documents_subscription: Subscription,
    _documents_close_subscription: Subscription,
    _git_subscriptions: Vec<Subscription>,
}

impl KiteWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let clipboard = Rc::new(RefCell::new(None));
        let launch_target = KiteApp::launch_target_override();
        let preferences = session::load_ui_preferences();
        if preferences.appearance == session::AppearancePreference::System {
            crate::gpui_theme::apply_theme(ThemeMode::from(window.appearance()), Some(window), cx);
        }
        let restored_session = if launch_target.is_none() && preferences.restore_session {
            session::restore_session_with_diagnostics(KiteApp::default_directory())
                .ok()
                .flatten()
        } else {
            None
        };
        let restored = restored_session.as_ref().map(|loaded| &loaded.state);
        let restored_session_revision = restored.and_then(|state| state.revision.clone());
        let session_revision = Arc::new(Mutex::new(restored_session_revision));
        let (session_save_tx, mut session_save_rx) =
            futures_channel::mpsc::unbounded::<SessionStateDto>();
        let documents_tab = restored
            .as_ref()
            .and_then(|state| {
                state
                    .workbench_tabs
                    .iter()
                    .find(|tab| tab.kind == WorkbenchTabKind::Documents)
                    .cloned()
            })
            .unwrap_or_else(|| WorkbenchTab::new(WorkbenchTabKind::Documents));
        let documents = cx.new(|cx| DocumentsWorkspace::new(documents_tab, window, cx));
        let restored_git_client_windows = restored
            .as_ref()
            .map(|state| state.git_client_windows.clone())
            .unwrap_or_default();
        let active_mode = restored
            .as_ref()
            .and_then(|state| state.active_workbench_tab.as_deref())
            .and_then(mode_from_id)
            .unwrap_or(WorkbenchTabKind::Files);
        let documents_subscription = cx.observe_in(&documents, window, |this, _, window, cx| {
            this.update_window_title(window, cx);
            this.persist_session(cx);
            cx.notify();
        });
        let documents_close_subscription = cx.subscribe_in(
            &documents,
            window,
            |_, _, event: &DocumentsWorkspaceEvent, window, _| {
                if *event == DocumentsWorkspaceEvent::ReadyToCloseWindow {
                    window.remove_window();
                }
            },
        );
        let mut this = Self {
            files_tabs: Vec::new(),
            active_files_index: 0,
            documents,
            git_workspaces: HashMap::new(),
            active_git_repository: None,
            active_mode,
            clipboard,
            files_tab_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            restored_git_client_windows,
            status_message: None,
            restore_warning: None,
            session_revision: Arc::clone(&session_revision),
            session_save_gate: Arc::new(Mutex::new(())),
            session_save_stopped: Arc::new(AtomicBool::new(false)),
            session_save_tx,
            last_scheduled_session: None,
            last_persisted_session: None,
            _session_save_task: Task::ready(()),
            _documents_subscription: documents_subscription,
            _documents_close_subscription: documents_close_subscription,
            _git_subscriptions: Vec::new(),
        };

        let mut restore_warnings = restored_session
            .as_ref()
            .map(|loaded| loaded.warnings.clone())
            .unwrap_or_default();
        if let Some(state) = restored.as_ref() {
            restore_warnings.extend(this.restore_files(state, window, cx));
        }
        this.restore_warning =
            session::restore_warning_message(&restore_warnings).map(SharedString::from);
        if this.files_tabs.is_empty() {
            let view = match launch_target.clone() {
                Some(target) => Self::create_launch_tab(target, this.clipboard.clone(), window, cx),
                None => Self::create_tab(
                    KiteApp::default_directory(),
                    this.clipboard.clone(),
                    window,
                    cx,
                ),
            };
            this.attach_files_tab(view, window, cx);
        }
        this.active_files_index = this
            .active_files_index
            .min(this.files_tabs.len().saturating_sub(1));

        if let Some(file) = launch_target
            .as_ref()
            .and_then(|target| target.file.clone())
        {
            this.active_mode = WorkbenchTabKind::Documents;
            this.open_document_path(file, window, cx);
        } else if this.active_mode == WorkbenchTabKind::Git {
            let path = this.active_files_path(cx);
            if let Some(path) = path {
                let _ = this.ensure_git_workspace(path, GitScopeUpdate::Preserve, window, cx);
            }
        }

        let worker_revision = Arc::clone(&this.session_revision);
        let worker_gate = Arc::clone(&this.session_save_gate);
        let worker_stopped = Arc::clone(&this.session_save_stopped);
        this._session_save_task = cx.spawn(async move |this, cx| {
            while let Ok(mut state) = session_save_rx.recv().await {
                while let Ok(latest) = session_save_rx.try_recv() {
                    state = latest;
                }
                if worker_stopped.load(Ordering::Acquire) {
                    break;
                }
                let revision = Arc::clone(&worker_revision);
                let gate = Arc::clone(&worker_gate);
                let stopped = Arc::clone(&worker_stopped);
                let (state, saved, skipped) = cx
                    .background_spawn(async move {
                        let _guard = gate.lock().unwrap_or_else(|error| error.into_inner());
                        if stopped.load(Ordering::Acquire) {
                            return (state, false, true);
                        }
                        state.revision = revision
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .clone();
                        let saved = session::save_session(&mut state).is_ok();
                        if saved && state.revision.is_some() {
                            *revision.lock().unwrap_or_else(|error| error.into_inner()) =
                                state.revision.clone();
                        }
                        (state, saved, false)
                    })
                    .await;
                if skipped || !saved {
                    continue;
                }
                let _ = this.update(cx, |this, cx| {
                    this.last_persisted_session = Some(state);
                    cx.notify();
                });
            }
        });
        this.persist_session(cx);
        this.register_close_persistence(window, cx);
        this.update_window_title(window, cx);
        cx.defer_in(window, |this, window, cx| {
            this.focus_active(window, cx);
        });
        this
    }

    fn restore_files(
        &mut self,
        state: &SessionStateDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        let requested_active = usize::try_from(state.active_tab).unwrap_or(0);
        let paths = state
            .tabs
            .iter()
            .map(|tab| tab.current_directory.clone())
            .collect::<Vec<_>>();
        let plan = plan_restored_files_tabs(&paths, requested_active);
        if !plan.slots.is_empty() {
            let active = plan
                .active_index
                .unwrap_or_else(|| requested_active.min(plan.slots.len() - 1));
            self.active_files_index = active;

            // Start the visible workspace first. Remaining tabs keep their
            // original order and defer all directory/device work until selected.
            let mut creation_order = Vec::with_capacity(plan.slots.len());
            creation_order.push(active);
            creation_order.extend((0..plan.slots.len()).filter(|index| *index != active));
            for position in creation_order {
                let (state_index, is_active) = plan.slots[position];
                let tab = &state.tabs[state_index];
                let view = if is_active {
                    Self::create_restored_tab(tab, self.clipboard.clone(), window, cx)
                } else {
                    Self::create_deferred_restored_tab(tab, self.clipboard.clone(), window, cx)
                };
                self.attach_files_tab_at(position, view, window, cx);
            }
        }
        plan.invalid_paths
    }

    fn attach_files_tab(
        &mut self,
        view: Entity<KiteApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attach_files_tab_at(self.files_tabs.len(), view, window, cx);
    }

    fn attach_files_tab_at(
        &mut self,
        index: usize,
        view: Entity<KiteApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        view.update(cx, |view, _| view.set_embedded_in_window_shell(true));
        let subscription = self.subscribe_files_tab(&view, window, cx);
        let tab_subscription = self.subscribe_files_requests(&view, window, cx);
        let entry = FilesTabEntry {
            view,
            _subscription: subscription,
            _tab_subscription: tab_subscription,
        };
        self.files_tabs
            .insert(index.min(self.files_tabs.len()), entry);
    }

    fn register_close_persistence(&self, window: &mut Window, cx: &mut Context<Self>) {
        let weak_entity = cx.weak_entity();
        let documents = self.documents.clone();
        window.on_window_should_close(cx, move |window, app| {
            let Some(entity) = weak_entity.upgrade() else {
                return true;
            };
            let dirty_documents = documents.read(app).has_dirty_documents(app);
            if dirty_documents {
                documents.update(app, |documents, cx| {
                    documents.begin_window_close(window, cx);
                });
                return false;
            }
            entity.update(app, |this, cx| this.flush_session(cx));
            true
        });
    }

    fn session_snapshot(&self, cx: &App) -> Option<SessionStateDto> {
        if self.files_tabs.is_empty() {
            return None;
        }
        let documents_tab = self.documents.read(cx).workbench_tab();
        Some(SessionStateDto {
            revision: self
                .session_revision
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone(),
            active_tab: self
                .active_files_index
                .min(self.files_tabs.len().saturating_sub(1)) as u32,
            tabs: self
                .files_tabs
                .iter()
                .map(|entry| entry.view.read(cx).session_tab())
                .collect(),
            workbench_tabs: vec![
                WorkbenchTab::new(WorkbenchTabKind::Files),
                WorkbenchTab::new(WorkbenchTabKind::Git),
                documents_tab,
            ],
            active_workbench_tab: Some(self.active_mode.stable_id().to_string()),
            git_client_windows: self.collect_git_client_windows(cx),
        })
    }

    /// Queue session persistence without blocking the UI thread. The writer
    /// task serializes and coalesces snapshots, so rapid tab/disk switches
    /// never compete on revisions or perform `fsync` in an input handler.
    fn persist_session(&mut self, cx: &App) {
        if self.session_save_stopped.load(Ordering::Acquire) {
            return;
        }
        let Some(state) = self.session_snapshot(cx) else {
            return;
        };
        // Compare with the latest *queued* snapshot rather than only the last
        // completed save: if B is in flight and the UI returns to A, A must be
        // queued again so the worker does not finish with stale B persisted.
        if self
            .last_scheduled_session
            .as_ref()
            .is_some_and(|previous| session_state_equal(previous, &state))
        {
            return;
        }
        self.last_scheduled_session = Some(state.clone());
        let _ = self.session_save_tx.unbounded_send(state);
    }

    /// Synchronously persist the final session state during window close.
    fn flush_session(&mut self, cx: &App) {
        let Some(mut state) = self.session_snapshot(cx) else {
            return;
        };
        if self
            .last_persisted_session
            .as_ref()
            .is_some_and(|previous| session_state_equal(previous, &state))
        {
            return;
        }
        self.session_save_stopped.store(true, Ordering::Release);
        let _guard = self
            .session_save_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.revision = self
            .session_revision
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if session::save_session(&mut state).is_ok() {
            if state.revision.is_some() {
                *self
                    .session_revision
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = state.revision.clone();
            }
            self.last_persisted_session = Some(state);
        }
    }

    fn collect_git_client_windows(&self, cx: &App) -> Vec<GitClientWindowSessionDto> {
        let mut windows = self.restored_git_client_windows.clone();
        for workspace in self.git_workspaces.values() {
            let state = workspace.read(cx).session_state(cx);
            if let Some(existing) = windows
                .iter_mut()
                .find(|existing| same_path_text(&existing.repository_root, &state.repository_root))
            {
                *existing = state;
            } else {
                windows.push(state);
            }
        }
        windows
    }

    fn create_restored_tab(
        state: &SessionTabDto,
        clipboard: SharedClipboard,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<KiteApp> {
        cx.new(|cx| KiteApp::new_restored(state, clipboard, window, cx))
    }

    fn create_deferred_restored_tab(
        state: &SessionTabDto,
        clipboard: SharedClipboard,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<KiteApp> {
        cx.new(|cx| KiteApp::new_restored_deferred(state, clipboard, window, cx))
    }

    fn create_launch_tab(
        target: AppLaunchTarget,
        clipboard: SharedClipboard,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<KiteApp> {
        cx.new(|cx| KiteApp::new_launch_target(target, clipboard, window, cx))
    }

    fn create_tab(
        path: PathBuf,
        clipboard: SharedClipboard,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<KiteApp> {
        cx.new(|cx| KiteApp::new_at(path, clipboard, window, cx))
    }

    fn create_deferred_tab(
        path: PathBuf,
        clipboard: SharedClipboard,
        preferences: crate::windows_capability_ui::UiPreferences,
        agent_profiles: crate::windows_capability_ui::AgentProfileSnapshot,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<KiteApp> {
        cx.new(|cx| {
            KiteApp::new_deferred_at(path, clipboard, preferences, agent_profiles, window, cx)
        })
    }

    fn subscribe_files_tab(
        &mut self,
        view: &Entity<KiteApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.observe_in(view, window, |this, observed, window, cx| {
            if this.active_files_view_id() == Some(observed.entity_id()) {
                this.update_window_title(window, cx);
            }
            this.persist_session(cx);
            cx.notify();
        })
    }

    fn subscribe_files_requests(
        &mut self,
        view: &Entity<KiteApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(
            view,
            window,
            |this, source, request: &TabRequest, window, cx| {
                if this.active_files_view_id() != Some(source.entity_id()) {
                    return;
                }
                match request {
                    TabRequest::New => this.on_new_tab(&NewTab, window, cx),
                    TabRequest::Close => this.on_close_tab(&CloseTab, window, cx),
                    TabRequest::Next => this.on_next_tab(&NextTab, window, cx),
                    TabRequest::Previous => this.on_previous_tab(&PreviousTab, window, cx),
                    TabRequest::OpenDocument(path) => {
                        this.open_document_path(path.clone(), window, cx)
                    }
                }
            },
        )
    }

    fn subscribe_git_workspace(
        &mut self,
        workspace: &Entity<GitWorkspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = cx.observe_in(workspace, window, |this, _, window, cx| {
            this.update_window_title(window, cx);
            this.persist_session(cx);
            cx.notify();
        });
        self._git_subscriptions.push(subscription);
    }

    fn active_files_view_id(&self) -> Option<EntityId> {
        self.files_tabs
            .get(self.active_files_index)
            .map(|entry| entry.view.entity_id())
    }

    fn active_files_view(&self) -> Option<Entity<KiteApp>> {
        self.files_tabs
            .get(self.active_files_index)
            .map(|entry| entry.view.clone())
    }

    fn active_files_path(&self, cx: &App) -> Option<PathBuf> {
        self.files_tabs
            .get(self.active_files_index)
            .map(|entry| entry.view.read(cx).current_dir().to_path_buf())
    }

    fn active_git_workspace(&self) -> Option<Entity<GitWorkspace>> {
        let key = self.active_git_repository.as_ref()?;
        self.git_workspaces.get(key).cloned()
    }

    fn update_window_title(&self, window: &mut Window, cx: &App) {
        let project_path = self
            .active_files_view()
            .map(|view| view.read(cx).current_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("Kite"));
        let project = tab_label(&project_path);
        let title = match self.active_mode {
            WorkbenchTabKind::Files | WorkbenchTabKind::Git => format!("Kite — {project}"),
            WorkbenchTabKind::Documents => {
                if let Some(name) = self.documents.read(cx).active_document_name() {
                    let marker = if self.documents.read(cx).active_is_dirty(cx) {
                        " ●"
                    } else {
                        ""
                    };
                    format!("Kite — {name}{marker}")
                } else {
                    format!("Kite — {project} · Documents")
                }
            }
        };
        window.set_window_title(&title);
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_mode {
            WorkbenchTabKind::Files => {
                if let Some(entry) = self.files_tabs.get(self.active_files_index) {
                    let handle = entry.view.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                } else {
                    window.focus(&self.focus_handle, cx);
                }
            }
            WorkbenchTabKind::Git => {
                if let Some(workspace) = self.active_git_workspace() {
                    workspace.update(cx, |workspace, cx| workspace.focus_active(window, cx));
                } else {
                    window.focus(&self.focus_handle, cx);
                }
            }
            WorkbenchTabKind::Documents => {
                self.documents
                    .update(cx, |documents, cx| documents.focus_active(window, cx));
            }
        }
    }

    fn set_mode(&mut self, mode: WorkbenchTabKind, window: &mut Window, cx: &mut Context<Self>) {
        if mode == WorkbenchTabKind::Git
            && let Some(path) = self.active_files_path(cx)
            && let Err(error) = self.ensure_git_workspace(path, GitScopeUpdate::Apply, window, cx)
        {
            self.status_message = Some(error.into());
            cx.notify();
            return;
        }
        self.active_mode = mode;
        self.status_message = None;
        self.focus_active(window, cx);
        self.update_window_title(window, cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn ensure_git_workspace(
        &mut self,
        path: PathBuf,
        scope_update: GitScopeUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let repository_root = GitWorkspace::repository_root_for(&path)?;
        let key = repository_key(&repository_root);
        if let Some(workspace) = self.git_workspaces.get(&key).cloned() {
            if should_refresh_git_scope(true, scope_update) {
                workspace.update(cx, |workspace, cx| {
                    workspace.update_scope(&path, window, cx)
                });
            }
            self.active_git_repository = Some(key);
            self.status_message = None;
            return Ok(());
        }
        let saved = self
            .restored_git_client_windows
            .iter()
            .find(|state| {
                same_path_text(&state.repository_root, &repository_root.to_string_lossy())
            })
            .cloned();
        let workspace =
            cx.new(|cx| GitWorkspace::new(repository_root.clone(), path, saved, window, cx));
        self.subscribe_git_workspace(&workspace, window, cx);
        self.git_workspaces.insert(key.clone(), workspace);
        self.active_git_repository = Some(key);
        self.status_message = None;
        Ok(())
    }

    fn open_document_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let result: Result<Option<&'static str>, String> = if is_xmind_path(&path) {
            open_mindmap_window(path, cx).map(|()| None)
        } else if is_documents_workspace_path(&path) {
            open_documents_window(vec![path], None, cx).map(|()| None)
        } else {
            crate::windows_capability_ui::open_file(&path)
                .map(|()| Some("该格式由系统默认程序打开。"))
                .map_err(|error| format!("无法使用系统默认程序打开文件：{error}"))
        };
        match result {
            Ok(message) => {
                self.status_message = message.map(Into::into);
            }
            Err(error) => {
                self.status_message = Some(error.into());
            }
        }
        self.focus_active(window, cx);
        self.update_window_title(window, cx);
        self.persist_session(cx);
        cx.notify();
    }

    fn activate_files_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.files_tabs.len() {
            return;
        }
        kite_core::perf_trace::mark("windows.tab_switch_requested");
        self.active_files_index = index;
        self.active_mode = WorkbenchTabKind::Files;
        if let Some(entry) = self.files_tabs.get(index) {
            entry
                .view
                .update(cx, |app, cx| app.activate_deferred_startup(window, cx));
        }
        self.files_tab_scroll.scroll_to_item(index);
        self.sync_active_clipboard(cx);
        self.focus_active(window, cx);
        self.update_window_title(window, cx);
        self.persist_session(cx);
        kite_core::perf_trace::mark("windows.tab_switch_ready");
        cx.notify();
    }

    fn open_file_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (preferences, agent_profiles) = self
            .active_files_view()
            .map(|view| view.read(cx).deferred_tab_seed(cx))
            .unwrap_or_else(|| {
                (
                    crate::windows_capability_ui::UiPreferences::default(),
                    crate::windows_capability_ui::AgentProfileSnapshot {
                        schema_version: 1,
                        profiles: Vec::new(),
                        default_profile_id: None,
                        warning: None,
                    },
                )
            });
        let view = Self::create_deferred_tab(
            path,
            self.clipboard.clone(),
            preferences,
            agent_profiles,
            window,
            cx,
        );
        self.attach_files_tab(view, window, cx);
        self.activate_files_tab(self.files_tabs.len() - 1, window, cx);
    }

    fn close_file_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next_active) =
            active_after_close(self.active_files_index, index, self.files_tabs.len())
        else {
            return;
        };
        self.files_tabs.remove(index);
        self.active_files_index = next_active;
        self.activate_files_tab(next_active, window, cx);
    }

    fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        kite_core::perf_trace::mark("windows.new_tab_requested");
        let path = self
            .active_files_path(cx)
            .unwrap_or_else(KiteApp::default_directory);
        self.open_file_tab(path, window, cx);
        kite_core::perf_trace::mark("windows.new_tab_ready");
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_mode {
            WorkbenchTabKind::Files => self.close_file_tab(self.active_files_index, window, cx),
            WorkbenchTabKind::Documents => self
                .documents
                .update(cx, |documents, cx| documents.close_active(window, cx)),
            WorkbenchTabKind::Git => {}
        }
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_mode {
            WorkbenchTabKind::Files => {
                if let Some(index) = next_tab_index(self.active_files_index, self.files_tabs.len())
                {
                    self.activate_files_tab(index, window, cx);
                }
            }
            WorkbenchTabKind::Documents => self
                .documents
                .update(cx, |documents, cx| documents.next_tab(window, cx)),
            WorkbenchTabKind::Git => {}
        }
    }

    fn on_previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_mode {
            WorkbenchTabKind::Files => {
                if let Some(index) =
                    previous_tab_index(self.active_files_index, self.files_tabs.len())
                {
                    self.activate_files_tab(index, window, cx);
                }
            }
            WorkbenchTabKind::Documents => self
                .documents
                .update(cx, |documents, cx| documents.previous_tab(window, cx)),
            WorkbenchTabKind::Git => {}
        }
    }

    fn on_show_files(&mut self, _: &ShowFilesMode, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(WorkbenchTabKind::Files, window, cx);
    }

    fn on_show_git(&mut self, _: &ShowGitMode, window: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(WorkbenchTabKind::Git, window, cx);
    }

    fn on_show_documents(
        &mut self,
        _: &ShowDocumentsMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_mode(WorkbenchTabKind::Documents, window, cx);
    }

    fn sync_active_clipboard(&self, cx: &mut Context<Self>) {
        if let Some(entry) = self.files_tabs.get(self.active_files_index) {
            entry
                .view
                .update(cx, |view, cx| view.sync_clipboard_state(cx));
        }
    }

    fn new_file_tab_clicked(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_new_tab(&NewTab, window, cx);
    }

    fn render_back_to_files(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("workspace-back-to-files")
            .ghost()
            .compact()
            .icon(IconName::ChevronLeft)
            .tooltip("返回文件")
            .accessibility_label("返回文件")
            .occlude()
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.set_mode(WorkbenchTabKind::Files, window, cx);
            }))
            .into_any_element()
    }

    fn render_workspace_title(
        &self,
        icon: IconName,
        label: impl Into<SharedString>,
        detail: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .h(px(26.))
            .px(px(10.))
            .gap(px(7.))
            .items_center()
            .rounded(px(8.))
            .bg(crate::gpui_theme::control_surface(cx))
            .child(Icon::new(icon).size(px(13.)).text_color(muted))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_semibold()
                    .child(label.into()),
            )
            .when_some(detail, |this, detail| {
                this.child(
                    div()
                        .min_w_0()
                        .max_w(px(300.))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(detail),
                )
            })
            .into_any_element()
    }

    fn render_files_tabs_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tab_count = self.files_tabs.len();
        let active_index = self.active_files_index;
        let hover_surface = crate::gpui_theme::hover_surface(cx);
        let active_surface = crate::gpui_theme::active_tab_surface(cx);
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let primary = cx.theme().primary;

        // The enclosing TitleBar registers a native drag hitbox. Interactive
        // children must occlude it so Windows hit-testing returns HTCLIENT and
        // delivers clicks instead of starting a window drag.
        let tabs = self
            .files_tabs
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let path = entry.view.read(cx).current_dir().to_path_buf();
                let label: SharedString = tab_label(&path).into();
                let active = index == active_index;
                let can_close = tab_count > 1;
                let select = h_flex()
                    .id(format!("kite-tab-select-{index}"))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(7.))
                    .items_center()
                    .pl(px(9.))
                    .pr(if can_close { px(1.) } else { px(9.) })
                    .cursor_pointer()
                    .occlude()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate_files_tab(index, window, cx);
                    }))
                    .child(
                        Icon::new(IconName::Folder)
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
                            .child(label),
                    );
                let close = div()
                    .id(format!("kite-tab-close-{index}"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .mr(px(4.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .occlude()
                    .hover(move |style| style.bg(hover_surface))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.close_file_tab(index, window, cx);
                    }))
                    .child(Icon::new(IconName::X).size(px(10.)).text_color(muted));
                h_flex()
                    .id(format!("kite-tab-{index}"))
                    .relative()
                    .w(px(TAB_WIDTH))
                    .h(px(TAB_HEIGHT))
                    .flex_shrink_0()
                    .items_center()
                    .rounded(px(8.))
                    .bg(if active {
                        active_surface
                    } else {
                        transparent_black()
                    })
                    .when(!active, |this| {
                        this.hover(move |style| style.bg(hover_surface))
                    })
                    .child(select)
                    .when(can_close, |this| this.child(close))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let new_tab = Button::new("kite-new-tab")
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(crate::gpui_theme::control_surface(cx))
                    .foreground(muted)
                    .hover(hover_surface)
                    .active(active_surface),
            )
            .compact()
            .size(px(25.))
            .p_0()
            .rounded(px(7.))
            .icon(IconName::Plus)
            .tooltip("新建页签")
            .accessibility_label("新建页签")
            .occlude()
            .on_click(cx.listener(Self::new_file_tab_clicked));
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .child(
                h_flex()
                    .id("kite-tab-scroll")
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .gap(px(2.))
                    .items_center()
                    .overflow_x_scroll()
                    .track_scroll(&self.files_tab_scroll)
                    .children(tabs)
                    .child(new_tab),
            )
            .into_any_element()
    }

    fn render_window_top_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sidebar_visible = self
            .active_files_view()
            .is_some_and(|view| view.read(cx).sidebar_visible());
        let leading_inset = if sidebar_visible || !cfg!(target_os = "macos") {
            8.
        } else {
            crate::gpui_theme::TRAFFIC_LIGHT_INSET
        };

        // Keep every clickable top-bar control outside the TitleBar drag
        // hit-test; see render_files_tabs_strip for the Windows rationale.
        let mut leading = h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(6.))
            .items_center();
        if !sidebar_visible {
            leading = leading.child(
                Button::new("sidebar-reveal")
                    .ghost()
                    .compact()
                    .icon(IconName::PanelLeftOpen)
                    .tooltip("显示侧边栏")
                    .accessibility_label("显示侧边栏")
                    .occlude()
                    .on_click(cx.listener(Self::reveal_sidebar_clicked)),
            );
        }
        leading = match self.active_mode {
            WorkbenchTabKind::Files => leading.child(self.render_files_tabs_strip(cx)),
            WorkbenchTabKind::Git => {
                leading
                    .child(self.render_back_to_files(cx))
                    .child(self.render_workspace_title(
                        IconName::GitBranch,
                        "Git",
                        self.active_git_workspace().map(|workspace| {
                            workspace.read(cx).repository_root().display().to_string()
                        }),
                        cx,
                    ))
            }
            WorkbenchTabKind::Documents => leading.child(self.render_back_to_files(cx)).child(
                self.render_workspace_title(
                    IconName::FileText,
                    "Documents",
                    self.documents
                        .read(cx)
                        .active_document_name()
                        .map(ToOwned::to_owned),
                    cx,
                ),
            ),
        };

        TitleBar::new()
            .w_full()
            .h(px(TAB_BAR_HEIGHT))
            .pl(px(leading_inset))
            .pr(px(8.))
            .bg(crate::gpui_theme::chrome_surface(cx))
            .border_b_1()
            .border_color(crate::gpui_theme::hairline(cx))
            .child(leading)
            .into_any_element()
    }

    fn render_window_status_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (status, warning) = match (&self.status_message, &self.restore_warning) {
            (Some(status), _) => (status.clone(), false),
            (None, Some(warning)) => (warning.clone(), true),
            (None, None) => return None,
        };
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        Some(
            h_flex()
                .h(px(30.))
                .w_full()
                .flex_shrink_0()
                .px(px(12.))
                .gap_2()
                .items_center()
                .bg(if warning {
                    danger.opacity(0.10)
                } else {
                    crate::gpui_theme::control_surface(cx)
                })
                .border_b_1()
                .border_color(crate::gpui_theme::hairline(cx))
                .child(
                    Icon::new(if warning {
                        IconName::TriangleAlert
                    } else {
                        IconName::Info
                    })
                    .size(px(12.))
                    .text_color(if warning { danger } else { muted }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(if warning { danger } else { muted })
                        .child(status),
                )
                .child(
                    Button::new("dismiss-window-status")
                        .ghost()
                        .compact()
                        .icon(IconName::X)
                        .size(px(18.))
                        .tooltip("关闭提示")
                        .accessibility_label("关闭提示")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if this.status_message.take().is_none() {
                                this.restore_warning = None;
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    fn reveal_sidebar_clicked(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.active_files_view() else {
            return;
        };
        view.update(cx, |view, cx| {
            view.toggle_sidebar_visibility(window, cx);
        });
    }

    fn render_sidebar_element(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.active_files_view()?.clone();
        if !view.read(cx).sidebar_visible() {
            return None;
        }
        Some(view.update(cx, |view, cx| view.render_sidebar_panel(cx)))
    }

    fn render_files_workspace(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(view) = self.active_files_view() else {
            return div().into_any_element();
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(view)
            .into_any_element()
    }

    fn render_git_workspace(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(workspace) = self.active_git_workspace() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(workspace)
                .into_any_element();
        }
        v_flex()
            .flex_1()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                Icon::new(IconName::GitBranch)
                    .size(px(64.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(div().text_sm().font_semibold().child("当前目录不在 Git 仓库中"))
            .child(
                div()
                    .max_w(px(560.))
                    .text_xs()
                    .text_center()
                    .text_color(cx.theme().muted_foreground)
                    .child("在 Files 中进入仓库目录后重新打开 Git 模式，或通过 Git 菜单显式指定仓库范围。"),
            )
            .into_any_element()
    }
}

fn tab_label(path: &Path) -> String {
    if crate::shell_fs::is_shell_namespace_path(path)
        && let Some(name) = crate::shell_fs::display_name(path)
    {
        return name;
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn next_tab_index(active: usize, len: usize) -> Option<usize> {
    (len > 1).then(|| (active + 1) % len)
}

fn previous_tab_index(active: usize, len: usize) -> Option<usize> {
    (len > 1).then(|| (active + len - 1) % len)
}

fn active_after_close(active: usize, closing: usize, len: usize) -> Option<usize> {
    if len <= 1 || closing >= len {
        return None;
    }
    let new_len = len - 1;
    let next = if closing < active { active - 1 } else { active };
    Some(next.min(new_len - 1))
}

fn mode_from_id(id: &str) -> Option<WorkbenchTabKind> {
    match id {
        WORKBENCH_TAB_FILES => Some(WorkbenchTabKind::Files),
        WORKBENCH_TAB_GIT => Some(WorkbenchTabKind::Git),
        WORKBENCH_TAB_DOCUMENTS => Some(WorkbenchTabKind::Documents),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GitScopeUpdate {
    Preserve,
    Apply,
}

fn should_refresh_git_scope(existing: bool, update: GitScopeUpdate) -> bool {
    existing && update == GitScopeUpdate::Apply
}

fn repository_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

fn session_state_equal(left: &SessionStateDto, right: &SessionStateDto) -> bool {
    left.active_tab == right.active_tab
        && left.tabs == right.tabs
        && left.workbench_tabs == right.workbench_tabs
        && left.active_workbench_tab == right.active_workbench_tab
        && left.git_client_windows == right.git_client_windows
}

fn same_path_text(left: &str, right: &str) -> bool {
    let left = Path::new(left.trim());
    let right = Path::new(right.trim());
    let left = dunce::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = dunce::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

impl Focusable for KiteWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for KiteWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        kite_core::perf_trace::mark_once("windows.first_window_render");
        let top_bar = self.render_window_top_bar(cx);
        let status_banner = self.render_window_status_banner(cx);
        let sidebar = self.render_sidebar_element(cx);
        let content = match self.active_mode {
            WorkbenchTabKind::Files => self.render_files_workspace(window, cx),
            WorkbenchTabKind::Git => self.render_git_workspace(cx),
            WorkbenchTabKind::Documents => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(self.documents.clone())
                .into_any_element(),
        };
        h_flex()
            .id("kite-window-root")
            .key_context("Kite")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .items_stretch()
            .bg(crate::gpui_theme::window_backdrop(cx))
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_previous_tab))
            .on_action(cx.listener(Self::on_show_files))
            .on_action(cx.listener(Self::on_show_git))
            .on_action(cx.listener(Self::on_show_documents))
            .when_some(sidebar, |this, sidebar| this.child(sidebar))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(top_bar)
                    .when_some(status_banner, |this, banner| this.child(banner))
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GitScopeUpdate, WORKBENCH_TAB_DOCUMENTS, WORKBENCH_TAB_FILES, WORKBENCH_TAB_GIT,
        WorkbenchTabKind, active_after_close, mode_from_id, next_tab_index, previous_tab_index,
        repository_key, should_refresh_git_scope,
    };
    use std::path::Path;

    #[test]
    fn tab_switching_wraps_in_both_directions() {
        assert_eq!(next_tab_index(0, 3), Some(1));
        assert_eq!(next_tab_index(2, 3), Some(0));
        assert_eq!(previous_tab_index(0, 3), Some(2));
        assert_eq!(previous_tab_index(2, 3), Some(1));
        assert_eq!(next_tab_index(0, 1), None);
        assert_eq!(previous_tab_index(0, 0), None);
    }

    #[test]
    fn closing_tabs_keeps_a_valid_active_index() {
        assert_eq!(active_after_close(1, 0, 3), Some(0));
        assert_eq!(active_after_close(1, 1, 3), Some(1));
        assert_eq!(active_after_close(1, 2, 3), Some(1));
        assert_eq!(active_after_close(2, 2, 3), Some(1));
        assert_eq!(active_after_close(0, 0, 1), None);
        assert_eq!(active_after_close(0, 4, 3), None);
    }

    #[test]
    fn workbench_mode_ids_roundtrip() {
        assert_eq!(
            mode_from_id(WORKBENCH_TAB_FILES),
            Some(WorkbenchTabKind::Files)
        );
        assert_eq!(mode_from_id(WORKBENCH_TAB_GIT), Some(WorkbenchTabKind::Git));
        assert_eq!(
            mode_from_id(WORKBENCH_TAB_DOCUMENTS),
            Some(WorkbenchTabKind::Documents)
        );
        assert_eq!(mode_from_id("unknown"), None);
    }

    #[test]
    fn repository_keys_are_case_insensitive_on_windows() {
        let key = repository_key(Path::new(r"C:\Repo"));
        if cfg!(windows) {
            assert_eq!(key, r"c:\repo");
        } else {
            assert_eq!(key, r"C:\Repo");
        }
    }

    #[test]
    fn git_scope_is_preserved_on_mode_switch_and_refreshed_on_explicit_open() {
        assert!(!should_refresh_git_scope(false, GitScopeUpdate::Preserve));
        assert!(!should_refresh_git_scope(true, GitScopeUpdate::Preserve));
        assert!(should_refresh_git_scope(true, GitScopeUpdate::Apply));
    }
}
