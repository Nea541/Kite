use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::actions::{
    CloseTab, NewTab, NextTab, OpenAgentReview, OpenGitClient, OpenGlobalSearch, OpenMindmap,
    OpenSettings, OpenWorkbenchDocument, OpenWorkspaceEditor, PreviousTab, RefreshFolder,
    ShowColumnsView, ShowDocumentsMode, ShowFilesMode, ShowGitMode, ShowListView, TogglePathBar,
};
use crate::app::{AppLaunchTarget, KiteApp, SharedClipboard, TabRequest};
use crate::documents_workspace::{
    DocumentsWorkspace, DocumentsWorkspaceEvent, is_documents_workspace_path, open_documents_window,
};
use crate::file_operation_window;
use crate::git_workspace::GitWorkspace;
use crate::mindmap_window::{is_xmind_path, open_mindmap_window};
use crate::windows_capability_ui::{
    self as session, FileEntry, GitClientWindowState as GitClientWindowSessionDto,
    SessionState as SessionStateDto, SessionTab as SessionTabDto, WORKBENCH_TAB_DOCUMENTS,
    WORKBENCH_TAB_FILES, WORKBENCH_TAB_GIT, WorkbenchTab, WorkbenchTabKind,
    plan_restored_files_tabs,
};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, ThemeMode, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const TAB_BAR_HEIGHT: f32 = crate::gpui_theme::WINDOW_TOP_BAR_HEIGHT;
const TAB_HEIGHT: f32 = 26.;
const TAB_WIDTH: f32 = 154.;

struct FilesTabEntry {
    view: Entity<KiteApp>,
    split: Option<FilesSplitPane>,
    _subscription: Subscription,
    _tab_subscription: Subscription,
}

struct FilesSplitPane {
    view: Entity<KiteApp>,
    focused: SplitPaneFocus,
    _subscription: Subscription,
    _tab_subscription: Subscription,
    _top_focus_subscription: Subscription,
    _bottom_focus_subscription: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SplitPaneFocus {
    Top,
    Bottom,
}

struct NewTabPalette {
    input: Entity<InputState>,
    selected: usize,
    _subscription: Subscription,
}

#[derive(Clone)]
enum NewTabTarget {
    CurrentFolder(PathBuf),
    OpenTab(usize),
    Path(PathBuf),
    Command(&'static str),
}

#[derive(Clone)]
struct NewTabRow {
    label: String,
    detail: String,
    badge: String,
    icon: IconName,
    target: NewTabTarget,
}

struct PaletteCommandSpec {
    id: &'static str,
    label: &'static str,
    shortcut: &'static str,
}

#[derive(Clone, Debug)]
struct StagingShelfItem {
    path: PathBuf,
    name: String,
    parent: PathBuf,
    is_dir: bool,
    kind_label: String,
}

impl StagingShelfItem {
    /// Builds a staging row from the directory entry the user already loaded,
    /// avoiding a blocking metadata syscall on the UI thread.
    fn from_selection(entry: &FileEntry) -> Self {
        let is_dir = entry.is_dir();
        let parent = entry
            .path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let kind_label = if is_dir {
            "文件夹".to_string()
        } else {
            let extension = entry.extension.to_uppercase();
            if extension.is_empty() {
                "文件".to_string()
            } else {
                extension
            }
        };
        Self {
            path: entry.path.clone(),
            name: entry.name.clone(),
            parent,
            is_dir,
            kind_label,
        }
    }
}

fn insert_staging_items(
    existing: &mut Vec<StagingShelfItem>,
    incoming: Vec<StagingShelfItem>,
) -> usize {
    let mut seen = existing
        .iter()
        .map(|item| palette_path_key(&item.path))
        .collect::<HashSet<_>>();
    let new_items = incoming
        .into_iter()
        .filter(|item| seen.insert(palette_path_key(&item.path)))
        .collect::<Vec<_>>();
    let added = new_items.len();
    existing.splice(0..0, new_items);
    added
}

fn remove_staging_paths(items: &mut Vec<StagingShelfItem>, paths: &[PathBuf]) -> usize {
    let removed_keys = paths
        .iter()
        .map(|path| palette_path_key(path))
        .collect::<HashSet<_>>();
    let before = items.len();
    items.retain(|item| !removed_keys.contains(&palette_path_key(&item.path)));
    before - items.len()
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
    new_tab_palette: Option<NewTabPalette>,
    _palette_escape_subscription: Subscription,
    staging_items: Vec<StagingShelfItem>,
    staging_visible: bool,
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
        let weak_window = cx.weak_entity();
        let palette_window = window.window_handle();
        let palette_escape_subscription = cx.intercept_keystrokes(move |event, window, app| {
            if !event.keystroke.key.eq_ignore_ascii_case("escape")
                || window.window_handle() != palette_window
            {
                return;
            }
            let Some(entity) = weak_window.upgrade() else {
                return;
            };
            let dismissed = entity.update(app, |this, cx| {
                if this.new_tab_palette.is_none() {
                    return false;
                }
                this.dismiss_new_tab_palette(window, cx);
                true
            });
            if dismissed {
                app.stop_propagation();
            }
        });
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
            new_tab_palette: None,
            _palette_escape_subscription: palette_escape_subscription,
            staging_items: Vec::new(),
            staging_visible: true,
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
        let staging_visible = self.staging_visible;
        view.update(cx, |view, _| {
            view.set_embedded_in_window_shell(true);
            view.set_staging_shelf_visible(staging_visible);
        });
        let subscription = self.subscribe_files_tab(&view, window, cx);
        let tab_subscription = self.subscribe_files_requests(&view, window, cx);
        let entry = FilesTabEntry {
            view,
            split: None,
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
        let _ = session::flush_palette_history();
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

    fn create_deferred_launch_target(
        target: AppLaunchTarget,
        clipboard: SharedClipboard,
        preferences: crate::windows_capability_ui::UiPreferences,
        agent_profiles: crate::windows_capability_ui::AgentProfileSnapshot,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<KiteApp> {
        cx.new(|cx| {
            KiteApp::new_deferred_launch_target(
                target,
                clipboard,
                preferences,
                agent_profiles,
                window,
                cx,
            )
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
                let Some((tab_index, pane)) = this.file_pane_for_entity(source.entity_id()) else {
                    return;
                };
                if tab_index != this.active_files_index {
                    return;
                }
                this.note_split_pane_focus(tab_index, pane, window, cx);
                match request {
                    TabRequest::New => this.on_new_tab(&NewTab, window, cx),
                    TabRequest::Close => this.on_close_tab(&CloseTab, window, cx),
                    TabRequest::Next => this.on_next_tab(&NextTab, window, cx),
                    TabRequest::Previous => this.on_previous_tab(&PreviousTab, window, cx),
                    TabRequest::ToggleVerticalSplit => this.toggle_vertical_split(window, cx),
                    TabRequest::ToggleStagingShelf => this.toggle_staging_shelf(cx),
                    TabRequest::StageSelection => this.stage_focused_selection(cx),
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
        self.active_files_view().map(|view| view.entity_id())
    }

    fn active_files_view(&self) -> Option<Entity<KiteApp>> {
        let entry = self.files_tabs.get(self.active_files_index)?;
        match entry.split.as_ref() {
            Some(split) if split.focused == SplitPaneFocus::Bottom => Some(split.view.clone()),
            _ => Some(entry.view.clone()),
        }
    }

    fn active_files_path(&self, cx: &App) -> Option<PathBuf> {
        self.active_files_view()
            .map(|view| view.read(cx).current_dir().to_path_buf())
    }

    fn file_pane_for_entity(&self, entity_id: EntityId) -> Option<(usize, SplitPaneFocus)> {
        self.files_tabs
            .iter()
            .enumerate()
            .find_map(|(index, entry)| {
                if entry.view.entity_id() == entity_id {
                    Some((index, SplitPaneFocus::Top))
                } else if entry
                    .split
                    .as_ref()
                    .is_some_and(|split| split.view.entity_id() == entity_id)
                {
                    Some((index, SplitPaneFocus::Bottom))
                } else {
                    None
                }
            })
    }

    fn note_split_pane_focus(
        &mut self,
        tab_index: usize,
        pane: SplitPaneFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self
            .files_tabs
            .get_mut(tab_index)
            .and_then(|entry| entry.split.as_mut())
            .is_some_and(|split| {
                if split.focused == pane {
                    false
                } else {
                    split.focused = pane;
                    true
                }
            });
        if !changed {
            return;
        }
        if self.active_files_index == tab_index {
            self.sync_active_clipboard(cx);
            self.update_window_title(window, cx);
            cx.notify();
        }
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
                if let Some(view) = self.active_files_view() {
                    let handle = view.read(cx).activation_focus_handle();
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
            if let Some(split) = entry.split.as_ref() {
                split
                    .view
                    .update(cx, |app, cx| app.activate_deferred_startup(window, cx));
            }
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
        let target = AppLaunchTarget::from_existing_path(path.clone()).unwrap_or(AppLaunchTarget {
            directory: path,
            file: None,
        });
        self.open_file_tab_target(target, window, cx);
    }

    fn open_file_tab_target(
        &mut self,
        target: AppLaunchTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let view = Self::create_deferred_launch_target(
            target,
            self.clipboard.clone(),
            preferences,
            agent_profiles,
            window,
            cx,
        );
        self.attach_files_tab(view, window, cx);
        self.activate_files_tab(self.files_tabs.len() - 1, window, cx);
    }

    fn toggle_vertical_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.active_files_index;
        let has_split = self
            .files_tabs
            .get(index)
            .is_some_and(|entry| entry.split.is_some());
        if has_split {
            let Some(entry) = self.files_tabs.get_mut(index) else {
                return;
            };
            entry.split = None;
            entry.view.update(cx, |app, _| app.set_split_active(false));
            self.sync_active_clipboard(cx);
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
            cx.notify();
            return;
        }

        let path = self
            .active_files_path(cx)
            .unwrap_or_else(KiteApp::default_directory);
        self.install_split_target(
            AppLaunchTarget {
                directory: path,
                file: None,
            },
            false,
            window,
            cx,
        );
    }

    fn open_split_at_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let target = AppLaunchTarget::from_existing_path(path.clone()).unwrap_or(AppLaunchTarget {
            directory: path,
            file: None,
        });
        self.install_split_target(target, true, window, cx);
    }

    fn install_split_target(
        &mut self,
        target: AppLaunchTarget,
        focus_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.active_files_index;
        let Some(entry) = self.files_tabs.get(index) else {
            return;
        };
        if let Some(split_view) = entry.split.as_ref().map(|split| split.view.clone()) {
            split_view.update(cx, |app, cx| {
                app.navigate_to_launch_target(target, window, cx)
            });
            if focus_new {
                if let Some(split) = self
                    .files_tabs
                    .get_mut(index)
                    .and_then(|entry| entry.split.as_mut())
                {
                    split.focused = SplitPaneFocus::Bottom;
                }
                self.sync_active_clipboard(cx);
                self.focus_active(window, cx);
                self.update_window_title(window, cx);
                cx.notify();
            }
            return;
        }

        let (preferences, agent_profiles) = entry.view.read(cx).deferred_tab_seed(cx);
        let split_view = Self::create_deferred_launch_target(
            target,
            self.clipboard.clone(),
            preferences,
            agent_profiles,
            window,
            cx,
        );
        let staging_visible = self.staging_visible;
        split_view.update(cx, |app, _| {
            app.set_split_active(true);
            app.set_staging_shelf_visible(staging_visible);
        });
        split_view.update(cx, |app, cx| app.activate_deferred_startup(window, cx));
        let top_view = entry.view.clone();
        top_view.update(cx, |app, _| app.set_split_active(true));

        let tab_entity_id = top_view.entity_id();
        let top_focus_handle = top_view.read(cx).split_focus_handle();
        let top_focus_subscription =
            cx.on_focus_in(&top_focus_handle, window, move |this, window, cx| {
                this.note_split_pane_focus_for_tab_entity(
                    tab_entity_id,
                    SplitPaneFocus::Top,
                    window,
                    cx,
                );
            });
        let bottom_entity_id = split_view.entity_id();
        let bottom_focus_handle = split_view.read(cx).split_focus_handle();
        let bottom_focus_subscription =
            cx.on_focus_in(&bottom_focus_handle, window, move |this, window, cx| {
                this.note_split_pane_focus_for_tab_entity(
                    bottom_entity_id,
                    SplitPaneFocus::Bottom,
                    window,
                    cx,
                );
            });
        let subscription = self.subscribe_files_tab(&split_view, window, cx);
        let tab_subscription = self.subscribe_files_requests(&split_view, window, cx);
        if let Some(entry) = self.files_tabs.get_mut(index) {
            entry.split = Some(FilesSplitPane {
                view: split_view,
                focused: if focus_new {
                    SplitPaneFocus::Bottom
                } else {
                    SplitPaneFocus::Top
                },
                _subscription: subscription,
                _tab_subscription: tab_subscription,
                _top_focus_subscription: top_focus_subscription,
                _bottom_focus_subscription: bottom_focus_subscription,
            });
        }
        self.sync_active_clipboard(cx);
        self.focus_active(window, cx);
        self.update_window_title(window, cx);
        cx.notify();
    }

    fn note_split_pane_focus_for_tab_entity(
        &mut self,
        tab_entity_id: EntityId,
        pane: SplitPaneFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((tab_index, _)) = self.file_pane_for_entity(tab_entity_id) {
            self.note_split_pane_focus(tab_index, pane, window, cx);
        }
    }

    fn toggle_staging_shelf(&mut self, cx: &mut Context<Self>) {
        self.staging_visible = !self.staging_visible;
        self.sync_staging_shelf_visibility(cx);
        cx.notify();
    }

    fn sync_staging_shelf_visibility(&self, cx: &mut Context<Self>) {
        let visible = self.staging_visible;
        for entry in &self.files_tabs {
            entry
                .view
                .update(cx, |app, _| app.set_staging_shelf_visible(visible));
            if let Some(split) = entry.split.as_ref() {
                split
                    .view
                    .update(cx, |app, _| app.set_staging_shelf_visible(visible));
            }
        }
    }

    fn stage_focused_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .active_files_view()
            .map(|view| view.read(cx).selected_entries_for_staging(cx))
            .unwrap_or_default();
        if selected.is_empty() {
            self.status_message = Some("请先选择要加入暂存区的项目".into());
            self.staging_visible = true;
            self.sync_staging_shelf_visibility(cx);
            cx.notify();
            return;
        }

        let incoming = selected
            .iter()
            .map(StagingShelfItem::from_selection)
            .collect::<Vec<_>>();
        let added = insert_staging_items(&mut self.staging_items, incoming);
        if added == 0 {
            self.status_message = Some("所选项目已在暂存区中".into());
            cx.notify();
            return;
        }
        self.staging_visible = true;
        self.sync_staging_shelf_visibility(cx);
        self.status_message = Some(format!("已加入暂存区：{added} 项").into());
        cx.notify();
    }

    fn remove_staging_item(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.staging_items.len() {
            self.staging_items.remove(index);
            cx.notify();
        }
    }

    fn clear_staging_items(&mut self, cx: &mut Context<Self>) {
        if self.staging_items.is_empty() {
            return;
        }
        self.staging_items.clear();
        self.status_message = Some("已清空暂存区".into());
        cx.notify();
    }

    fn transfer_staged_items(
        &mut self,
        move_items: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.staging_items.is_empty() {
            return;
        }
        let Some(destination) = self.active_files_path(cx) else {
            self.status_message = Some("当前没有可用的目标文件夹".into());
            cx.notify();
            return;
        };
        let sources = self
            .staging_items
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>();
        let source_count = sources.len();
        let progress = if move_items {
            file_operation_window::move_entries(sources.clone(), destination.clone(), cx)
        } else {
            file_operation_window::copy(sources.clone(), destination, cx)
        };
        let progress = match progress {
            Ok(progress) => progress,
            Err(error) => {
                self.status_message = Some(
                    format!(
                        "无法启动{}：{error}",
                        if move_items { "移动" } else { "复制" }
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
        };
        self.status_message = Some(
            format!(
                "正在{} {source_count} 个暂存项目…",
                if move_items { "移动" } else { "复制" }
            )
            .into(),
        );
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { progress.drive().await })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(view) if view.is_success() => {
                        if move_items {
                            remove_staging_paths(&mut this.staging_items, &sources);
                        }
                        if let Some(view) = this.active_files_view() {
                            view.update(cx, |app, cx| {
                                app.refresh_after_staging(window, cx);
                            });
                        }
                        this.status_message = Some(
                            format!(
                                "已{} {source_count} 项",
                                if move_items { "移动" } else { "复制" }
                            )
                            .into(),
                        );
                    }
                    Ok(view) if view.is_cancelled() => {
                        this.status_message = None;
                    }
                    Ok(_) => {
                        this.status_message = Some("暂存操作未完全完成".into());
                    }
                    Err(error) => {
                        this.status_message = Some(format!("暂存操作失败：{error}").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn active_files_inspector_visible(&self, cx: &App) -> bool {
        self.active_files_view()
            .is_some_and(|view| view.read(cx).inspector_visible())
    }

    fn render_inspector_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.active_files_view() else {
            return div().into_any_element();
        };
        view.update(cx, |app, cx| app.render_dedicated_inspector(cx))
    }

    fn render_inspector_column(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let card = self.render_inspector_card(cx);
        div()
            .h_full()
            .w(px(
                crate::gpui_theme::INSPECTOR_WIDTH + crate::gpui_theme::WORKSPACE_PADDING * 2.
            ))
            .flex_shrink_0()
            .p(px(crate::gpui_theme::WORKSPACE_PADDING))
            .child(card)
            .into_any_element()
    }

    fn render_staging_shelf(&self, sidebar_visible: bool, cx: &mut Context<Self>) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let hairline = crate::gpui_theme::hairline(cx);
        let hover = crate::gpui_theme::hover_surface(cx);
        let control = crate::gpui_theme::control_surface(cx);
        let count = self.staging_items.len();
        let add_shortcut = if cfg!(target_os = "macos") {
            "⇧⌘A"
        } else {
            "Ctrl+Shift+A"
        };
        let leading = if cfg!(target_os = "macos") && !sidebar_visible {
            crate::gpui_theme::TRAFFIC_LIGHT_INSET
        } else {
            10.
        };
        let destination = self
            .active_files_path(cx)
            .unwrap_or_else(KiteApp::default_directory);
        let destination_name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| destination.display().to_string());

        let header = h_flex()
            .h(px(TAB_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .pl(px(leading))
            .pr(px(8.))
            .gap(px(6.))
            .items_center()
            .border_b_1()
            .border_color(hairline)
            .child(Icon::new(IconName::Inbox).size(px(13.)).text_color(muted))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_semibold()
                    .text_color(foreground)
                    .child("暂存"),
            )
            .child(
                div()
                    .h(px(18.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(control)
                    .text_size(px(10.))
                    .font_semibold()
                    .text_color(muted)
                    .child(count.to_string()),
            )
            .child(div().flex_1())
            .child(
                Button::new("staging-add-selection")
                    .ghost()
                    .compact()
                    .size(px(24.))
                    .p_0()
                    .icon(IconName::Plus)
                    .tooltip(format!("加入当前选择 ({add_shortcut})"))
                    .accessibility_label("加入当前选择")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.stage_focused_selection(cx)),
                    ),
            )
            .child(
                Button::new("staging-hide")
                    .ghost()
                    .compact()
                    .size(px(24.))
                    .p_0()
                    .icon(IconName::X)
                    .tooltip("隐藏暂存栏")
                    .accessibility_label("隐藏暂存栏")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_staging_shelf(cx)),
                    ),
            );

        let body = if self.staging_items.is_empty() {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px(px(18.))
                .child(
                    Icon::new(IconName::Inbox)
                        .size(px(24.))
                        .text_color(muted.opacity(0.62)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_medium()
                        .text_color(muted)
                        .child("暂无暂存项目"),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_center()
                        .text_color(muted.opacity(0.72))
                        .child("从文件列表选择项目后，点击 + 加入暂存栏。"),
                )
                .into_any_element()
        } else {
            let rows = self
                .staging_items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    h_flex()
                        .id(("staging-row", index))
                        .w_full()
                        .min_h(px(46.))
                        .px(px(8.))
                        .py(px(6.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(8.))
                        .hover(move |style| style.bg(hover))
                        .child(
                            Icon::new(if item.is_dir {
                                IconName::Folder
                            } else {
                                IconName::File
                            })
                            .size(px(15.))
                            .text_color(muted),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .font_medium()
                                        .text_color(foreground)
                                        .child(item.name.clone()),
                                )
                                .child(
                                    div().truncate().text_size(px(9.5)).text_color(muted).child(
                                        format!("{} · {}", item.kind_label, item.parent.display()),
                                    ),
                                ),
                        )
                        .child(
                            Button::new(("staging-remove", index))
                                .ghost()
                                .compact()
                                .size(px(22.))
                                .p_0()
                                .icon(IconName::X)
                                .tooltip("从暂存区移除")
                                .accessibility_label("从暂存区移除")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.remove_staging_item(index, cx)
                                })),
                        )
                        .into_any_element()
                })
                .collect::<Vec<_>>();
            v_flex()
                .id("staging-list")
                .flex_1()
                .min_h_0()
                .w_full()
                .gap(px(3.))
                .p(px(6.))
                .overflow_y_scroll()
                .children(rows)
                .into_any_element()
        };

        let footer = (count > 0).then(|| {
            v_flex()
                .w_full()
                .flex_shrink_0()
                .gap(px(6.))
                .p(px(8.))
                .border_t_1()
                .border_color(hairline)
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.))
                        .text_color(muted)
                        .child(format!("目标：{destination_name}")),
                )
                .child(
                    h_flex()
                        .gap(px(5.))
                        .child(
                            Button::new("staging-copy-all")
                                .compact()
                                .flex_1()
                                .icon(IconName::Copy)
                                .label("复制")
                                .tooltip("复制全部暂存项目到当前文件夹")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.transfer_staged_items(false, window, cx)
                                })),
                        )
                        .child(
                            Button::new("staging-move-all")
                                .compact()
                                .flex_1()
                                .icon(IconName::ArrowRight)
                                .label("移动")
                                .tooltip("移动全部暂存项目到当前文件夹")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.transfer_staged_items(true, window, cx)
                                })),
                        ),
                )
                .child(
                    Button::new("staging-clear")
                        .ghost()
                        .compact()
                        .w_full()
                        .icon(IconName::Trash)
                        .label("清空")
                        .tooltip("清空暂存栏")
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.clear_staging_items(cx)),
                        ),
                )
                .into_any_element()
        });

        v_flex()
            .id("staging-shelf")
            .w(px(crate::gpui_theme::STAGING_SHELF_WIDTH))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .border_r_1()
            .border_color(hairline)
            .bg(crate::gpui_theme::sidebar_surface(cx))
            .text_color(foreground)
            .child(header)
            .child(body)
            .when_some(footer, |this, footer| this.child(footer))
            .into_any_element()
    }

    fn open_new_tab_palette(
        &mut self,
        command_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = self
            .new_tab_palette
            .as_ref()
            .map(|palette| palette.input.clone())
        {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            return;
        }

        let input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder("输入文件夹或路径，输入 > 搜索命令");
            input.set_clean_on_escape(false);
            input
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if let Some(palette) = this.new_tab_palette.as_mut() {
                        palette.selected = 0;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    this.choose_new_tab_row(*shift, window, cx);
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            },
        );
        let input_handle = input.clone();
        self.new_tab_palette = Some(NewTabPalette {
            input,
            selected: 0,
            _subscription: subscription,
        });
        if command_mode {
            input_handle.update(cx, |input, cx| input.set_value(">", window, cx));
        }
        window.defer(cx, move |window, cx| {
            input_handle.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    fn dismiss_new_tab_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_tab_palette.take().is_none() {
            return;
        }
        let _ = session::flush_palette_history();
        self.focus_active(window, cx);
        cx.notify();
    }

    fn handle_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_tab_palette.is_none() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                window.prevent_default();
                cx.stop_propagation();
                self.dismiss_new_tab_palette(window, cx);
            }
            "up" | "down"
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.shift =>
            {
                let row_count = self.new_tab_palette_rows(cx).len();
                if row_count == 0 {
                    return;
                }
                let Some(palette) = self.new_tab_palette.as_mut() else {
                    return;
                };
                palette.selected = if event.keystroke.key == "up" {
                    palette.selected.saturating_sub(1)
                } else {
                    (palette.selected + 1).min(row_count - 1)
                };
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }
            _ => {}
        }
    }

    fn choose_new_tab_row(&mut self, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        let query = self
            .new_tab_palette
            .as_ref()
            .map(|palette| palette.input.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let selected = self
            .new_tab_palette
            .as_ref()
            .map(|palette| palette.selected)
            .unwrap_or(0);
        let rows = self.new_tab_palette_rows(cx);
        let Some(row) = rows
            .get(selected.min(rows.len().saturating_sub(1)))
            .cloned()
        else {
            return;
        };

        self.new_tab_palette = None;
        if !query.is_empty()
            && !query.starts_with('>')
            && let Some(path) = self.new_tab_target_path(&row.target, cx)
        {
            session::record_palette_search_mapping(&query, &path);
        }
        if let NewTabTarget::Command(command_id) = &row.target {
            session::record_palette_recent_command(command_id);
        }
        let _ = session::flush_palette_history();

        match row.target {
            NewTabTarget::OpenTab(index) if !split => self.activate_files_tab(index, window, cx),
            NewTabTarget::OpenTab(index) => {
                if let Some(path) = self
                    .files_tabs
                    .get(index)
                    .map(|entry| entry.view.read(cx).current_dir().to_path_buf())
                {
                    self.open_split_at_path(path, window, cx);
                }
            }
            NewTabTarget::CurrentFolder(path) | NewTabTarget::Path(path) => {
                if split {
                    self.open_split_at_path(path, window, cx);
                } else {
                    self.open_file_tab(path, window, cx);
                }
            }
            NewTabTarget::Command(command_id) => {
                self.run_new_tab_palette_command(command_id, window, cx);
            }
        }
    }

    fn new_tab_target_path(&self, target: &NewTabTarget, cx: &App) -> Option<PathBuf> {
        match target {
            NewTabTarget::CurrentFolder(path) | NewTabTarget::Path(path) => Some(path.clone()),
            NewTabTarget::OpenTab(index) => self
                .files_tabs
                .get(*index)
                .map(|entry| entry.view.read(cx).current_dir().to_path_buf()),
            NewTabTarget::Command(_) => None,
        }
    }

    fn run_new_tab_palette_command(
        &mut self,
        command_id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command_id {
            "new_tab" => {
                let path = self
                    .active_files_path(cx)
                    .unwrap_or_else(KiteApp::default_directory);
                self.open_file_tab(path, window, cx);
            }
            "toggle_vertical_split" => self.toggle_vertical_split(window, cx),
            "toggle_staging_shelf" => self.toggle_staging_shelf(cx),
            "add_to_staging" => self.stage_focused_selection(cx),
            "close_tab" => self.on_close_tab(&CloseTab, window, cx),
            _ => {
                self.focus_active(window, cx);
                if let Some(action) = palette_command_action(command_id) {
                    window.defer(cx, move |window, cx| {
                        window.dispatch_action(action, cx);
                    });
                }
            }
        }
    }

    fn new_tab_palette_rows(&self, cx: &App) -> Vec<NewTabRow> {
        let query = self
            .new_tab_palette
            .as_ref()
            .map(|palette| palette.input.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if let Some(command_query) = query.strip_prefix('>') {
            return self.new_tab_palette_command_rows(command_query.trim());
        }

        let current = self
            .active_files_path(cx)
            .unwrap_or_else(KiteApp::default_directory);
        let history = session::palette_history_snapshot();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();

        if query.is_empty() {
            let key = palette_path_key(&current);
            if seen.insert(key) {
                rows.push(NewTabRow {
                    label: tab_label(&current),
                    detail: current.display().to_string(),
                    badge: "打开新标签页".to_string(),
                    icon: IconName::Plus,
                    target: NewTabTarget::CurrentFolder(current.clone()),
                });
            }
            for (index, entry) in self
                .files_tabs
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != self.active_files_index)
                .take(4)
            {
                let path = entry.view.read(cx).current_dir().to_path_buf();
                if seen.insert(palette_path_key(&path)) {
                    rows.push(NewTabRow {
                        label: tab_label(&path),
                        detail: path.display().to_string(),
                        badge: "切换到标签页".to_string(),
                        icon: IconName::List,
                        target: NewTabTarget::OpenTab(index),
                    });
                }
            }
            for raw in history.recent_paths.iter().take(10) {
                let path = PathBuf::from(raw);
                if raw.trim().is_empty() || !seen.insert(palette_path_key(&path)) {
                    continue;
                }
                rows.push(NewTabRow {
                    label: tab_label(&path),
                    detail: path.display().to_string(),
                    badge: "最近".to_string(),
                    icon: IconName::RotateCw,
                    target: NewTabTarget::Path(path),
                });
                if rows.len() >= 8 {
                    break;
                }
            }
            let home = KiteApp::default_directory();
            if rows.len() < 8 && seen.insert(palette_path_key(&home)) {
                rows.push(NewTabRow {
                    label: "主文件夹".to_string(),
                    detail: home.display().to_string(),
                    badge: "位置".to_string(),
                    icon: IconName::House,
                    target: NewTabTarget::Path(home),
                });
            }
            rows.truncate(8);
            return rows;
        }

        if let Some(candidate) = resolve_palette_path(&query, &current)
            && (looks_like_palette_path(&query) || candidate.exists())
        {
            seen.insert(palette_path_key(&candidate));
            rows.push(NewTabRow {
                label: tab_label(&candidate),
                detail: candidate.display().to_string(),
                badge: "打开路径".to_string(),
                icon: IconName::ArrowRight,
                target: NewTabTarget::Path(candidate),
            });
        }

        let mut mapped = history
            .search_mappings
            .iter()
            .filter_map(|mapping| {
                let score = palette_mapping_score(&mapping.query, &query)?;
                let path = PathBuf::from(&mapping.path);
                Some((
                    score,
                    NewTabRow {
                        label: tab_label(&path),
                        detail: path.display().to_string(),
                        badge: "历史搜索".to_string(),
                        icon: IconName::RotateCw,
                        target: NewTabTarget::Path(path),
                    },
                ))
            })
            .collect::<Vec<_>>();
        mapped.sort_by_key(|left| std::cmp::Reverse(left.0));
        for (_, row) in mapped.into_iter().take(3) {
            if rows.len() >= 8 {
                break;
            }
            if let Some(path) = new_tab_row_path(&row)
                && !seen.insert(palette_path_key(&path))
            {
                continue;
            }
            rows.push(row);
        }

        let mut candidates = Vec::new();
        for (index, entry) in self.files_tabs.iter().enumerate() {
            if index == self.active_files_index {
                continue;
            }
            let path = entry.view.read(cx).current_dir().to_path_buf();
            let label = tab_label(&path);
            let detail = path.display().to_string();
            if let Some(score) = palette_fuzzy_score(&query, &format!("{label} {detail}")) {
                candidates.push((
                    score,
                    index,
                    NewTabRow {
                        label,
                        detail,
                        badge: "切换到标签页".to_string(),
                        icon: IconName::List,
                        target: NewTabTarget::OpenTab(index),
                    },
                ));
            }
        }
        for raw in history.recent_paths.iter().take(24) {
            let path = PathBuf::from(raw);
            let label = tab_label(&path);
            let detail = path.display().to_string();
            if let Some(score) = palette_fuzzy_score(&query, &format!("{label} {detail}")) {
                candidates.push((
                    score,
                    1000,
                    NewTabRow {
                        label,
                        detail,
                        badge: "最近".to_string(),
                        icon: IconName::RotateCw,
                        target: NewTabTarget::Path(path),
                    },
                ));
            }
        }
        let home = KiteApp::default_directory();
        if let Some(score) = palette_fuzzy_score(&query, &format!("主文件夹 {}", home.display()))
        {
            candidates.push((
                score,
                2000,
                NewTabRow {
                    label: "主文件夹".to_string(),
                    detail: home.display().to_string(),
                    badge: "位置".to_string(),
                    icon: IconName::House,
                    target: NewTabTarget::Path(home),
                },
            ));
        }
        candidates.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        for (_, _, row) in candidates {
            if rows.len() >= 8 {
                break;
            }
            if let Some(path) = new_tab_row_path(&row)
                && !seen.insert(palette_path_key(&path))
            {
                continue;
            }
            rows.push(row);
        }
        rows.truncate(8);
        rows
    }

    fn new_tab_palette_command_rows(&self, query: &str) -> Vec<NewTabRow> {
        let history = session::palette_history_snapshot();
        let mut ordered = Vec::new();
        let mut seen = HashSet::new();
        for command_id in history.recent_commands.iter().take(12) {
            if seen.insert(command_id.as_str())
                && let Some(spec) = palette_command_spec(command_id)
            {
                ordered.push(spec);
            }
        }
        for spec in PALETTE_COMMANDS {
            if seen.insert(spec.id) {
                ordered.push(spec);
            }
        }

        let mut rows = ordered
            .into_iter()
            .enumerate()
            .filter_map(|(order, spec)| {
                palette_fuzzy_score(query, spec.label).map(|score| (score, order, spec))
            })
            .collect::<Vec<_>>();
        if !query.is_empty() {
            rows.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        }
        rows.into_iter()
            .take(8)
            .map(|(_, _, spec)| NewTabRow {
                label: spec.label.to_string(),
                detail: String::new(),
                badge: palette_shortcut_label(spec.shortcut),
                icon: IconName::Palette,
                target: NewTabTarget::Command(spec.id),
            })
            .collect()
    }

    fn render_new_tab_palette(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(palette) = self.new_tab_palette.as_ref() else {
            return div().into_any_element();
        };
        let query = palette.input.read(cx).value().trim().to_string();
        let command_mode = query.starts_with('>');
        let rows = self.new_tab_palette_rows(cx);
        let selected_index = palette.selected.min(rows.len().saturating_sub(1));
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let border = crate::gpui_theme::glass_border(cx);
        let hairline = crate::gpui_theme::hairline(cx);
        let hover = crate::gpui_theme::hover_surface(cx);
        let control = crate::gpui_theme::control_surface(cx);
        let selected_bg = crate::gpui_theme::selected_row_bg(cx, true);
        let selected_fg = crate::gpui_theme::selected_row_fg(cx, true);

        let row_elements = if rows.is_empty() {
            vec![
                h_flex()
                    .h(px(44.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child("没有匹配的文件夹或命令")
                    .into_any_element(),
            ]
        } else {
            rows.into_iter()
                .enumerate()
                .map(|(index, row)| {
                    let selected = index == selected_index;
                    h_flex()
                        .id(format!("new-tab-palette-row-{index}"))
                        .h(px(38.))
                        .mx(px(6.))
                        .px(px(10.))
                        .gap(px(9.))
                        .items_center()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .occlude()
                        .bg(if selected {
                            selected_bg
                        } else {
                            transparent_black()
                        })
                        .when(!selected, |this| this.hover(move |style| style.bg(hover)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            if let Some(palette) = this.new_tab_palette.as_mut() {
                                palette.selected = index;
                            }
                            this.choose_new_tab_row(false, window, cx);
                        }))
                        .child(Icon::new(row.icon).size(px(14.)).text_color(if selected {
                            selected_fg
                        } else {
                            muted
                        }))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(8.))
                                .items_center()
                                .child(
                                    div()
                                        .flex_none()
                                        .max_w(px(280.))
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_semibold()
                                        .text_color(if selected { selected_fg } else { foreground })
                                        .child(row.label),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(if selected {
                                            selected_fg.opacity(0.78)
                                        } else {
                                            muted
                                        })
                                        .child(row.detail),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(150.))
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(if selected {
                                    selected_fg.opacity(0.78)
                                } else {
                                    muted
                                })
                                .child(row.badge),
                        )
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };

        let key_hint = |key: &'static str, label: &'static str| {
            h_flex()
                .gap(px(5.))
                .items_center()
                .child(
                    div()
                        .px(px(5.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(hairline)
                        .bg(control)
                        .text_size(px(10.))
                        .text_color(muted)
                        .child(key),
                )
                .child(div().text_size(px(11.)).text_color(muted).child(label))
                .into_any_element()
        };

        let mut footer = h_flex()
            .h(px(36.))
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(14.))
            .items_center()
            .border_t_1()
            .border_color(hairline)
            .text_color(muted)
            .child(key_hint(
                "Enter",
                if command_mode {
                    "运行命令"
                } else {
                    "打开新标签页"
                },
            ));
        if !command_mode {
            footer = footer.child(key_hint("Shift+Enter", "上下分栏"));
        }
        footer = footer
            .child(key_hint("Esc", "关闭"))
            .when(!command_mode, |this| {
                this.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child("输入 > 搜索命令"),
                )
            });

        let card = v_flex()
            .id("new-tab-palette")
            .w(px(760.))
            .max_w(relative(0.92))
            .rounded(px(16.))
            .overflow_hidden()
            .bg(crate::gpui_theme::glass_surface(cx, true))
            .border_1()
            .border_color(border)
            .shadow_lg()
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.stop_propagation()))
            .child(
                h_flex()
                    .h(px(48.))
                    .w_full()
                    .px(px(12.))
                    .items_center()
                    .border_b_1()
                    .border_color(hairline)
                    .child(
                        Input::new(&palette.input)
                            .aria_label("打开路径或搜索命令")
                            .prefix(Icon::new(IconName::Search).size(px(14.)))
                            .small()
                            .flex_1()
                            .rounded(px(10.))
                            .bg(crate::gpui_theme::search_active_surface(cx))
                            .border_color(cx.theme().primary),
                    ),
            )
            .child(
                v_flex()
                    .id("new-tab-palette-list")
                    .w_full()
                    .py(px(6.))
                    .children(row_elements),
            )
            .child(footer);

        div()
            .id("new-tab-palette-backdrop")
            .absolute()
            .top(px(TAB_BAR_HEIGHT))
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .bg(cx.theme().background.opacity(0.28))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.dismiss_new_tab_palette(window, cx);
            }))
            .child(
                h_flex()
                    .size_full()
                    .items_start()
                    .justify_center()
                    .pt(px(10.))
                    .child(card),
            )
            .into_any_element()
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
        self.open_new_tab_palette(false, window, cx);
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

    fn render_window_top_bar(
        &mut self,
        has_left_column: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sidebar_visible = self
            .active_files_view()
            .is_some_and(|view| view.read(cx).sidebar_visible());
        let leading_inset = if has_left_column || !cfg!(target_os = "macos") {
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let index = self.active_files_index;
        let Some(entry) = self.files_tabs.get(index) else {
            return div().into_any_element();
        };
        let top = entry.view.clone();
        let bottom = entry.split.as_ref().map(|split| split.view.clone());
        let Some(bottom) = bottom else {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(top)
                .into_any_element();
        };

        let previous = self
            .files_tabs
            .get(index)
            .and_then(|entry| entry.split.as_ref())
            .map(|split| split.focused)
            .unwrap_or(SplitPaneFocus::Top);
        let top_focused = top.read(cx).contains_split_focus(window, cx);
        let bottom_focused = bottom.read(cx).contains_split_focus(window, cx);
        let focused = if top_focused {
            SplitPaneFocus::Top
        } else if bottom_focused {
            SplitPaneFocus::Bottom
        } else {
            previous
        };
        if let Some(split) = self
            .files_tabs
            .get_mut(index)
            .and_then(|entry| entry.split.as_mut())
        {
            split.focused = focused;
        }
        let (host, peer, host_is_top) = if focused == SplitPaneFocus::Top {
            (top, bottom, true)
        } else {
            (bottom, top, false)
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(host.update(cx, |app, cx| {
                app.render_split_workspace(peer, host_is_top, window, cx)
            }))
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

const PALETTE_COMMANDS: &[PaletteCommandSpec] = &[
    PaletteCommandSpec {
        id: "new_tab",
        label: "新建标签页",
        shortcut: "T",
    },
    PaletteCommandSpec {
        id: "toggle_vertical_split",
        label: "切换上下分栏",
        shortcut: "\\",
    },
    PaletteCommandSpec {
        id: "toggle_staging_shelf",
        label: "显示或隐藏暂存栏",
        shortcut: "",
    },
    PaletteCommandSpec {
        id: "add_to_staging",
        label: "将当前选择加入暂存区",
        shortcut: "Shift+A",
    },
    PaletteCommandSpec {
        id: "close_tab",
        label: "关闭当前标签页",
        shortcut: "W",
    },
    PaletteCommandSpec {
        id: "show_files",
        label: "切换到 Files",
        shortcut: "1",
    },
    PaletteCommandSpec {
        id: "show_git",
        label: "切换到 Git",
        shortcut: "2",
    },
    PaletteCommandSpec {
        id: "show_documents",
        label: "切换到 Documents",
        shortcut: "3",
    },
    PaletteCommandSpec {
        id: "show_list",
        label: "切换为列表视图",
        shortcut: "Shift+1",
    },
    PaletteCommandSpec {
        id: "show_columns",
        label: "切换为分栏视图",
        shortcut: "Shift+2",
    },
    PaletteCommandSpec {
        id: "toggle_path_bar",
        label: "显示或隐藏路径栏",
        shortcut: "Alt+P",
    },
    PaletteCommandSpec {
        id: "refresh",
        label: "刷新当前文件夹",
        shortcut: "R",
    },
    PaletteCommandSpec {
        id: "global_search",
        label: "打开全局搜索",
        shortcut: "Shift+F",
    },
    PaletteCommandSpec {
        id: "open_documents",
        label: "打开 Documents 窗口",
        shortcut: "",
    },
    PaletteCommandSpec {
        id: "open_mindmap",
        label: "打开 Mindmap 编辑器",
        shortcut: "",
    },
    PaletteCommandSpec {
        id: "open_workspace_editor",
        label: "在编辑器中打开",
        shortcut: "",
    },
    PaletteCommandSpec {
        id: "open_git",
        label: "打开 Git 客户端",
        shortcut: "Shift+G",
    },
    PaletteCommandSpec {
        id: "agent_review",
        label: "审阅 Agent 结果",
        shortcut: "Shift+A",
    },
    PaletteCommandSpec {
        id: "open_settings",
        label: "打开设置",
        shortcut: "",
    },
];

fn palette_command_spec(id: &str) -> Option<&'static PaletteCommandSpec> {
    PALETTE_COMMANDS.iter().find(|spec| spec.id == id)
}

fn palette_command_action(id: &str) -> Option<Box<dyn Action>> {
    match id {
        "show_files" => Some(Box::new(ShowFilesMode)),
        "show_git" => Some(Box::new(ShowGitMode)),
        "show_documents" => Some(Box::new(ShowDocumentsMode)),
        "show_list" => Some(Box::new(ShowListView)),
        "show_columns" => Some(Box::new(ShowColumnsView)),
        "toggle_path_bar" => Some(Box::new(TogglePathBar)),
        "refresh" => Some(Box::new(RefreshFolder)),
        "global_search" => Some(Box::new(OpenGlobalSearch)),
        "open_documents" => Some(Box::new(OpenWorkbenchDocument)),
        "open_mindmap" => Some(Box::new(OpenMindmap)),
        "open_workspace_editor" => Some(Box::new(OpenWorkspaceEditor)),
        "open_git" => Some(Box::new(OpenGitClient)),
        "agent_review" => Some(Box::new(OpenAgentReview)),
        "open_settings" => Some(Box::new(OpenSettings)),
        _ => None,
    }
}

fn palette_shortcut_label(key: &str) -> String {
    if key.is_empty() {
        return String::new();
    }
    if cfg!(target_os = "macos") {
        match key {
            "Shift+1" => "⇧⌘1".to_string(),
            "Shift+2" => "⇧⌘2".to_string(),
            "Alt+P" => "⌥⌘P".to_string(),
            "Shift+F" => "⇧⌘F".to_string(),
            "Shift+G" => "⇧⌘G".to_string(),
            "Shift+A" => "⇧⌘A".to_string(),
            _ => format!("⌘{key}"),
        }
    } else {
        format!("Ctrl+{key}")
    }
}

fn palette_path_key(path: &Path) -> String {
    let text = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn new_tab_row_path(row: &NewTabRow) -> Option<PathBuf> {
    match &row.target {
        NewTabTarget::CurrentFolder(path) | NewTabTarget::Path(path) => Some(path.clone()),
        NewTabTarget::OpenTab(_) | NewTabTarget::Command(_) => None,
    }
}

fn looks_like_palette_path(query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return false;
    }
    if query.starts_with("file://")
        || query.starts_with('~')
        || query.starts_with('.')
        || query.starts_with('/')
        || query.starts_with('\\')
        || query.contains('/')
        || query.contains('\\')
    {
        return true;
    }
    let bytes = query.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn resolve_palette_path(query: &str, base: &Path) -> Option<PathBuf> {
    let query = query
        .trim()
        .trim_matches(|character| character == '"' || character == '\'');
    if query.is_empty() {
        return None;
    }
    if let Ok(url) = url::Url::parse(query)
        && url.scheme() == "file"
        && let Ok(path) = url.to_file_path()
    {
        return Some(path);
    }

    let home = dirs::home_dir();
    let expanded = if query == "~" {
        home.clone().unwrap_or_else(|| PathBuf::from(query))
    } else if let Some(rest) = query
        .strip_prefix("~/")
        .or_else(|| query.strip_prefix("~\\"))
    {
        home.map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(query))
    } else if let Some(rest) = query
        .strip_prefix("$HOME/")
        .or_else(|| query.strip_prefix("${HOME}/"))
    {
        home.map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(query))
    } else if let Some(rest) = query
        .strip_prefix("%USERPROFILE%\\")
        .or_else(|| query.strip_prefix("%USERPROFILE%/"))
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(query))
    } else {
        PathBuf::from(query)
    };

    if expanded.is_absolute() || looks_like_palette_path(query) {
        Some(expanded)
    } else {
        Some(base.join(expanded))
    }
}

fn palette_mapping_score(mapping_query: &str, query: &str) -> Option<i32> {
    if mapping_query.eq_ignore_ascii_case(query) {
        Some(2000)
    } else {
        palette_fuzzy_score(query, mapping_query).map(|score| score + 100)
    }
}

fn palette_fuzzy_score(query: &str, haystack: &str) -> Option<i32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let haystack = haystack.to_lowercase();
    if let Some(position) = haystack.find(&query) {
        return Some(1200 - position.min(400) as i32);
    }
    let haystack_chars = haystack.chars().collect::<Vec<_>>();
    let query_chars = query.chars().collect::<Vec<_>>();
    if query_chars.len() > haystack_chars.len() {
        return None;
    }
    let mut position = 0;
    let mut score = 0;
    let mut previous = None;
    for character in query_chars {
        let found = haystack_chars[position..]
            .iter()
            .position(|candidate| *candidate == character)?
            + position;
        score += if previous.is_some_and(|last| found == last + 1) {
            12
        } else {
            4
        };
        if found == 0
            || matches!(
                haystack_chars.get(found - 1),
                Some(' ' | '/' | '\\' | '-' | '_' | ':')
            )
        {
            score += 8;
        }
        previous = Some(found);
        position = found + 1;
    }
    Some(score)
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
        let files_mode = self.active_mode == WorkbenchTabKind::Files;
        let viewport_width = window.viewport_size().width.as_f32();
        let sidebar_visible = self
            .active_files_view()
            .is_some_and(|view| view.read(cx).sidebar_visible());
        let inspector_visible = files_mode && self.active_files_inspector_visible(cx);
        let columns = crate::gpui_theme::workspace_columns(
            viewport_width,
            sidebar_visible,
            files_mode && self.staging_visible,
            inspector_visible,
        );
        let staging_column_visible = columns.staging_docked;
        let inspector_column_visible = columns.inspector_docked;
        let inspector_overlay_visible = inspector_visible && !inspector_column_visible;
        let top_bar = self.render_window_top_bar(sidebar_visible || staging_column_visible, cx);
        let status_banner = self.render_window_status_banner(cx);
        let sidebar = self.render_sidebar_element(cx);
        let staging =
            staging_column_visible.then(|| self.render_staging_shelf(sidebar_visible, cx));
        let inspector_column = inspector_column_visible.then(|| self.render_inspector_column(cx));
        let inspector_overlay = inspector_overlay_visible.then(|| self.render_inspector_card(cx));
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
        let palette_open = self.new_tab_palette.is_some();
        let palette = self.render_new_tab_palette(cx);
        h_flex()
            .id("kite-window-root")
            .key_context("Kite")
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(Self::handle_root_key_down))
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
            .when_some(staging, |this, staging| this.child(staging))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .relative()
                    .child(top_bar)
                    .when_some(status_banner, |this, banner| this.child(banner))
                    .child(content)
                    .when_some(inspector_overlay, |this, inspector| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(TAB_BAR_HEIGHT + crate::gpui_theme::WORKSPACE_PADDING))
                                .right(px(crate::gpui_theme::WORKSPACE_PADDING))
                                .bottom(px(crate::gpui_theme::WORKSPACE_PADDING))
                                .w(px(crate::gpui_theme::INSPECTOR_WIDTH))
                                .child(inspector),
                        )
                    })
                    .when(palette_open, |this| this.child(palette)),
            )
            .when_some(inspector_column, |this, inspector| this.child(inspector))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GitScopeUpdate, StagingShelfItem, WORKBENCH_TAB_DOCUMENTS, WORKBENCH_TAB_FILES,
        WORKBENCH_TAB_GIT, WorkbenchTabKind, active_after_close, insert_staging_items,
        looks_like_palette_path, mode_from_id, next_tab_index, palette_fuzzy_score,
        palette_mapping_score, previous_tab_index, remove_staging_paths, repository_key,
        resolve_palette_path, should_refresh_git_scope,
    };
    use std::path::{Path, PathBuf};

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

    #[test]
    fn palette_search_prefers_contiguous_matches_and_accepts_subsequences() {
        let contiguous = palette_fuzzy_score("docs", "Documents/docs").expect("match");
        let subsequence = palette_fuzzy_score("dcs", "Documents").expect("match");
        assert!(contiguous > subsequence);
        assert!(palette_fuzzy_score("zzz", "Documents").is_none());
    }

    #[test]
    fn palette_history_mapping_outranks_fuzzy_path_text() {
        let mapped = palette_mapping_score("project", "project").expect("exact mapping");
        let fuzzy = palette_fuzzy_score("project", "Projects/current").expect("fuzzy match");
        assert!(mapped > fuzzy);
        assert!(palette_mapping_score("proj", "project").is_some());
    }

    #[test]
    fn palette_resolves_relative_file_urls_and_tilde_paths() {
        let base = Path::new("/repo");
        assert_eq!(
            resolve_palette_path("src/main.rs", base),
            Some(base.join("src/main.rs"))
        );
        #[cfg(not(windows))]
        assert_eq!(
            resolve_palette_path("file:///repo/docs", base),
            Some(PathBuf::from("/repo/docs"))
        );
        #[cfg(windows)]
        assert_eq!(
            resolve_palette_path("file:///C:/repo/docs", base),
            Some(PathBuf::from(r"C:\repo\docs"))
        );
        assert!(looks_like_palette_path("file:///repo/docs"));
        assert!(looks_like_palette_path(r"C:\repo\docs"));
        assert!(!looks_like_palette_path("Documents"));
        if let Some(home) = dirs::home_dir() {
            assert_eq!(resolve_palette_path("~", base), Some(home));
        }
    }

    fn staging_item(path: &str, name: &str, is_dir: bool) -> StagingShelfItem {
        let path = PathBuf::from(path);
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        StagingShelfItem {
            path,
            name: name.to_string(),
            parent,
            is_dir,
            kind_label: if is_dir { "文件夹" } else { "TXT" }.to_string(),
        }
    }

    #[test]
    fn staging_insert_deduplicates_and_prepends_new_items() {
        let mut items = vec![staging_item("/repo/a.txt", "a.txt", false)];
        let added = insert_staging_items(
            &mut items,
            vec![
                staging_item("/repo/b.txt", "b.txt", false),
                staging_item("/repo/a.txt", "a.txt", false),
                staging_item("/repo/b.txt", "b.txt", false),
                staging_item("/repo/docs", "docs", true),
            ],
        );
        assert_eq!(added, 2);
        assert_eq!(
            items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            vec!["b.txt", "docs", "a.txt"]
        );

        let duplicate =
            insert_staging_items(&mut items, vec![staging_item("/repo/docs", "docs", true)]);
        assert_eq!(duplicate, 0);
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn moving_staged_items_removes_only_transferred_paths() {
        let mut items = vec![
            staging_item("/repo/a.txt", "a.txt", false),
            staging_item("/repo/docs", "docs", true),
        ];
        let removed = remove_staging_paths(&mut items, &[PathBuf::from("/repo/a.txt")]);
        assert_eq!(removed, 1);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "docs");
    }
}
