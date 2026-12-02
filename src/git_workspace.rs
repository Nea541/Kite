use std::path::{Path, PathBuf};

use crate::git_client_window::open_git_client_window_for_entity;
use crate::git_log_window::{GitLogWindow, scope_for_path};
use crate::windows_capability_ui::GitClientWindowState as GitClientWindowSessionDto;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _, h_flex, v_flex};
use gpui_kit::*;
use kite_core::git::GitService;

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
    history: Entity<GitLogWindow>,
    active_view: GitWorkspaceView,
    saved: Option<GitClientWindowSessionDto>,
    focus_handle: FocusHandle,
    _client_subscription: Subscription,
    _history_subscription: Subscription,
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
        let client = cx.new(|cx| {
            crate::git_client_window::GitClientWindow::new_embedded(
                repository_root.clone(),
                saved.clone(),
                window,
                cx,
            )
        });
        let history =
            cx.new(|cx| GitLogWindow::new_embedded(repository_root.clone(), scope, window, cx));
        let active_view = saved
            .as_ref()
            .map(|state| GitWorkspaceView::from_session(&state.last_view))
            .unwrap_or(GitWorkspaceView::Changes);
        let client_subscription = cx.observe_in(&client, window, |_, _, _, cx| cx.notify());
        let history_subscription = cx.observe_in(&history, window, |_, _, _, cx| cx.notify());
        Self {
            repository_root,
            client,
            history,
            active_view,
            saved,
            focus_handle: cx.focus_handle(),
            _client_subscription: client_subscription,
            _history_subscription: history_subscription,
        }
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
        self.history
            .update(cx, |history, cx| history.set_scope(scope, window, cx));
    }

    pub(crate) fn session_state(&self, cx: &App) -> GitClientWindowSessionDto {
        let width = self.saved.as_ref().map_or(1_180, |state| state.width);
        let height = self.saved.as_ref().map_or(760, |state| state.height);
        let mut state = self.client.read(cx).session_state(width, height, cx);
        state.repository_root = self.repository_root.to_string_lossy().into_owned();
        state.last_view = self.active_view.as_str().to_string();
        state
    }

    pub(crate) fn popout(&self, cx: &mut App) -> Result<(), String> {
        open_git_client_window_for_entity(self.client.clone(), self.saved.clone(), cx)
    }

    pub(crate) fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_view.uses_client() {
            self.client
                .update(cx, |client, cx| client.focus_embedded(window, cx));
        } else {
            self.history
                .update(cx, |history, cx| history.focus_embedded(window, cx));
        }
    }

    fn set_view(&mut self, view: GitWorkspaceView, cx: &mut Context<Self>) {
        self.active_view = view;
        if view.uses_client() {
            self.client
                .update(cx, |client, cx| client.set_view_name(view.as_str(), cx));
        }
        cx.notify();
    }

    fn render_workspace_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let scope_label = self
            .repository_root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.repository_root.display().to_string());
        let active = self.active_view;
        let views = [
            GitWorkspaceView::Changes,
            GitWorkspaceView::Diff,
            GitWorkspaceView::Log,
            GitWorkspaceView::Graph,
        ];
        h_flex()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .items_center()
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_0p5()
                    .items_center()
                    .children(views.into_iter().map(|view| {
                        Button::new(view.as_str())
                            .ghost()
                            .compact()
                            .label(view.label())
                            .selected(active == view)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.set_view(view, cx)
                            }))
                    })),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Icon::new(IconName::GitBranch).size_3p5())
                    .child(div().max_w(px(320.)).truncate().child(scope_label)),
            )
            .child(
                Button::new("git-workspace-popout")
                    .ghost()
                    .compact()
                    .icon(IconName::Maximize2)
                    .label("弹出")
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
            self.history.clone().into_any_element()
        };
        v_flex()
            .id("git-workspace")
            .key_context("KiteGitWorkspace")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(bar)
            .child(div().flex_1().min_h_0().w_full().child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::GitWorkspaceView;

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
}
