use std::path::{Path, PathBuf};

use crate::git_client_window::open_git_workspace_window;
use crate::git_log_window::{GitLogWindow, GitLogWindowEvent, scope_for_path};
use crate::windows_capability_ui::GitClientWindowState as GitClientWindowSessionDto;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, h_flex, v_flex};
use gpui_kit::*;
use kite_core::git::{GitService, log::GitGraphScope};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GitWorkspaceView {
    Changes,
    Diff,
    Log,
    Graph,
}

impl GitWorkspaceView {
    fn from_session(value: &str) -> Self {
        match value {
            "diff" => Self::Diff,
            "log" => Self::Log,
            "graph" => Self::Graph,
            _ => Self::Changes,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Changes => "changes",
            Self::Diff => "diff",
            Self::Log => "log",
            Self::Graph => "graph",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Changes => "变更",
            Self::Diff => "差异",
            Self::Log => "提交日志",
            Self::Graph => "提交图",
        }
    }

    fn uses_client(self) -> bool {
        matches!(self, Self::Changes | Self::Diff)
    }
}

pub(crate) struct GitWorkspace {
    repository_root: PathBuf,
    client: Entity<crate::git_client_window::GitClientWindow>,
    history: Option<Entity<GitLogWindow>>,
    history_scope: GitGraphScope,
    active_view: GitWorkspaceView,
    saved: Option<GitClientWindowSessionDto>,
    focus_handle: FocusHandle,
    _client_subscription: Subscription,
    _history_subscription: Option<Subscription>,
    _history_event_subscription: Option<Subscription>,
}

impl GitWorkspace {
    pub(crate) fn repository_root_for(path: &Path) -> Result<PathBuf, String> {
        let repository = GitService::shared()
            .discover_repository(path)
            .map_err(|error| error.to_string())?;
        Ok(dunce::canonicalize(&repository.work_tree).unwrap_or(repository.work_tree))
    }

    pub(crate) fn new(
        repository_root: PathBuf,
        path: PathBuf,
        saved: Option<GitClientWindowSessionDto>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = scope_for_path(&path, &repository_root);
        let active_view = saved
            .as_ref()
            .map(|state| GitWorkspaceView::from_session(&state.last_view))
            .unwrap_or(GitWorkspaceView::Changes);
        let client = cx.new(|cx| {
            crate::git_client_window::GitClientWindow::new_embedded(
                repository_root.clone(),
                saved.clone(),
                window,
                cx,
            )
        });
        let client_subscription = cx.observe_in(&client, window, |_, _, _, cx| cx.notify());
        let mut workspace = Self {
            repository_root,
            client,
            history: None,
            history_scope: scope,
            active_view,
            saved,
            focus_handle: cx.focus_handle(),
            _client_subscription: client_subscription,
            _history_subscription: None,
            _history_event_subscription: None,
        };
        if !active_view.uses_client() {
            workspace.ensure_history(window, cx);
        }
        kite_core::perf_trace::mark("git.workspace_ready");
        workspace
    }

    fn ensure_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_some() {
            return;
        }
        let repository_root = self.repository_root.clone();
        let scope = self.history_scope.clone();
        let history = cx.new(|cx| GitLogWindow::new_embedded(repository_root, scope, window, cx));
        let history_subscription = cx.observe_in(&history, window, |_, _, _, cx| cx.notify());
        let history_event_subscription = cx.subscribe_in(
            &history,
            window,
            |this, _, event: &GitLogWindowEvent, window, cx| match event {
                GitLogWindowEvent::ShowChanges => {
                    this.set_view(GitWorkspaceView::Changes, window, cx);
                }
            },
        );
        self.history = Some(history);
        self._history_subscription = Some(history_subscription);
        self._history_event_subscription = Some(history_event_subscription);
        kite_core::perf_trace::mark("git.history_opened");
    }

    pub(crate) fn repository_root(&self) -> &Path {
        &self.repository_root
    }

    pub(crate) fn update_scope(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = scope_for_path(path, &self.repository_root);
        self.history_scope = scope.clone();
        if let Some(history) = self.history.clone() {
            history.update(cx, |history, cx| history.set_scope(scope, window, cx));
        }
    }

    pub(crate) fn session_state(&self, cx: &App) -> GitClientWindowSessionDto {
        let width = self.saved.as_ref().map_or(1_180, |state| state.width);
        let height = self.saved.as_ref().map_or(760, |state| state.height);
        self.session_state_with_size(width, height, cx)
    }

    fn session_state_with_size(
        &self,
        width: u32,
        height: u32,
        cx: &App,
    ) -> GitClientWindowSessionDto {
        let mut state = self.client.read(cx).session_state(width, height, cx);
        state.repository_root = self.repository_root.to_string_lossy().into_owned();
        state.last_view = self.active_view.as_str().to_string();
        state
    }

    pub(crate) fn persist_session(&mut self, width: u32, height: u32, cx: &App) {
        let state = self.session_state_with_size(width, height, cx);
        self.saved = Some(state.clone());
        if let Err(error) = crate::windows_capability_ui::save_git_client_window_state(&state) {
            eprintln!("无法保存 Git 工作区窗口状态：{error}");
        }
    }

    pub(crate) fn popout(&self, cx: &mut Context<Self>) -> Result<(), String> {
        open_git_workspace_window(cx.entity(), self.saved.clone(), cx)
    }

    pub(crate) fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_view.uses_client() {
            self.client
                .update(cx, |client, cx| client.focus_embedded(window, cx));
        } else {
            self.ensure_history(window, cx);
            if let Some(history) = self.history.clone() {
                history.update(cx, |history, cx| history.focus_embedded(window, cx));
            }
        }
    }

    fn set_view(&mut self, view: GitWorkspaceView, window: &mut Window, cx: &mut Context<Self>) {
        self.active_view = view;
        if view.uses_client() {
            self.client
                .update(cx, |client, cx| client.set_view_name(view.as_str(), cx));
        } else {
            self.ensure_history(window, cx);
        }
        cx.notify();
    }

    fn render_workspace_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.active_view;
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let selected_bg: Hsla = if cx.theme().mode.is_dark() {
            rgba(0xFFFFFF1F).into()
        } else {
            rgba(0xFFFFFFB8).into()
        };
        let views = [
            GitWorkspaceView::Changes,
            GitWorkspaceView::Diff,
            GitWorkspaceView::Log,
            GitWorkspaceView::Graph,
        ];
        h_flex()
            .h(px(40.))
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .child(
                h_flex()
                    .h(px(28.))
                    .gap(px(1.))
                    .p(px(2.))
                    .items_center()
                    .rounded(px(8.))
                    .bg(crate::gpui_theme::control_surface(cx))
                    .children(views.into_iter().map(|view| {
                        let selected = active == view;
                        Button::new(view.as_str())
                            .ghost()
                            .compact()
                            .label(view.label())
                            .selected(selected)
                            .h(px(24.))
                            .rounded(px(6.))
                            .text_size(px(11.5))
                            .text_color(if selected { primary } else { muted })
                            .bg(if selected {
                                selected_bg
                            } else {
                                transparent_black()
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.set_view(view, window, cx)
                            }))
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("git-workspace-popout")
                    .ghost()
                    .compact()
                    .icon(IconName::Maximize2)
                    .label("弹出")
                    .tooltip("在独立窗口中打开 Git 客户端")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Err(error) = this.popout(cx) {
                            eprintln!("无法打开 Git 弹出窗口：{error}");
                        }
                    })),
            )
            .into_any_element()
    }
}

impl Focusable for GitWorkspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GitWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.render_workspace_bar(cx);
        let content = if self.active_view.uses_client() {
            self.client.clone().into_any_element()
        } else {
            self.history
                .as_ref()
                .map(|history| history.clone().into_any_element())
                .unwrap_or_else(|| div().size_full().into_any_element())
        };
        v_flex()
            .id("git-workspace")
            .key_context("KiteGitWorkspace")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .bg(transparent_black())
            .text_color(cx.theme().foreground)
            .child(bar)
            .child(
                div().flex_1().min_h_0().w_full().p(px(12.)).child(
                    v_flex()
                        .size_full()
                        .min_h_0()
                        .rounded(px(crate::gpui_theme::PANEL_RADIUS))
                        .overflow_hidden()
                        .bg(crate::gpui_theme::glass_surface(cx, true))
                        .border_1()
                        .border_color(crate::gpui_theme::glass_border(cx))
                        .shadow_sm()
                        .child(content),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{GitWorkspace, GitWorkspaceView};
    use crate::git_client_window::GitWorkspaceHost;
    use crate::git_log_window::GitLogWindowEvent;
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct GitRepositoryFixture {
        directory: PathBuf,
    }

    impl GitRepositoryFixture {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default();
            let directory = std::env::temp_dir().join(format!(
                "kite-git-workspace-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).expect("create Git workspace fixture");
            let status = Command::new("git")
                .args(["init", "--quiet"])
                .current_dir(&directory)
                .status()
                .expect("run git init");
            assert!(status.success(), "git init failed");
            fs::write(directory.join("tracked.txt"), "shared state\n").expect("write fixture file");
            Self { directory }
        }
    }

    impl Drop for GitRepositoryFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    #[test]
    fn git_workspace_session_views_roundtrip() {
        for view in [
            GitWorkspaceView::Changes,
            GitWorkspaceView::Diff,
            GitWorkspaceView::Log,
            GitWorkspaceView::Graph,
        ] {
            assert_eq!(GitWorkspaceView::from_session(view.as_str()), view);
        }
    }

    #[gpui_kit::test]
    fn popout_host_reuses_the_embedded_workspace(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
        });
        let fixture = GitRepositoryFixture::new("popout-host");
        let repository_root = fixture.directory.clone();
        let path = fixture.directory.clone();
        let (workspace, cx) = cx.add_window_view(move |window, cx| {
            GitWorkspace::new(repository_root.clone(), path.clone(), None, window, cx)
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        workspace.read_with(cx, |workspace, _| {
            assert!(
                workspace.history.is_none(),
                "default Changes view must not materialize commit history"
            );
        });

        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.set_view(GitWorkspaceView::Log, window, cx);
            });
        });
        let workspace_for_popout = workspace.clone();
        let popout = cx
            .add_window(move |window, cx| GitWorkspaceHost::new(workspace_for_popout, window, cx));
        popout
            .read_with(cx, |popout, _| {
                assert_eq!(popout.workspace_entity_id(), workspace.entity_id());
            })
            .expect("read popout host");

        let history = workspace.read_with(cx, |workspace, _| {
            workspace
                .history
                .clone()
                .expect("lazy history should be created")
        });
        history.update(cx, |_, cx| {
            cx.emit(GitLogWindowEvent::ShowChanges);
        });
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.active_view, GitWorkspaceView::Changes);
        });
    }
}
