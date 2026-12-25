use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::actions::{AgentPromptFocusNext, AgentPromptFocusPrev};
use crate::app::KiteApp;
use crate::windows_capability_ui::{
    self as ui_preferences, AgentContext, AgentContextMode, AgentConversation, AgentLaunchRequest,
    AgentMessage, AgentMessageRole, AgentPath, AgentPermissionDecision, AgentPreset, AgentProfile,
    AgentProfileSnapshot, AgentRuntimeSnapshot, AgentRuntimeState, AgentSessionPhase,
    AgentWorkingDirectoryStatus, PermissionPolicy, WorkingDirectoryPolicy,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Side, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kite_core::agent_permission_ui::{permission_action_enabled, permission_action_label};
use kite_core::core_api::{CoreClient, CoreRequest};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentInteractionMode {
    Standard,
    Fast,
    Plan,
}

impl AgentInteractionMode {
    fn title(self) -> &'static str {
        match self {
            Self::Standard => "标准",
            Self::Fast => "快速",
            Self::Plan => "计划",
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Standard => "遵循所选 Harness 的默认执行策略。",
            Self::Fast => "减少额外探索，优先执行并给出可执行结果。",
            Self::Plan => "先拆解步骤与风险，确认后再执行或修改文件。",
        }
    }
}

/// Mirrors `KiteAgentHarnessKind` in the macOS SwiftUI app so both frontends
/// classify a profile and render the same provider mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentHarnessKind {
    ClaudeCode,
    Codex,
    Generic,
}

impl AgentHarnessKind {
    fn from_profile(profile: Option<&AgentProfile>) -> Self {
        profile.map_or(Self::Generic, |profile| {
            Self::from_identity(&format!(
                "{} {} {}",
                profile.id,
                profile.name,
                profile.executable.as_deref().unwrap_or_default()
            ))
        })
    }

    fn from_identity(identity: &str) -> Self {
        let identity = identity.to_lowercase();
        if identity.contains("claude") {
            Self::ClaudeCode
        } else if identity.contains("codex") {
            Self::Codex
        } else {
            Self::Generic
        }
    }

    fn supports_fast_mode(self) -> bool {
        self == Self::Codex
    }
}

pub(crate) struct AgentPanel {
    context: Option<AgentContext>,
    workspace_folder: Option<PathBuf>,
    mode: AgentContextMode,
    phase: AgentSessionPhase,
    profile: Option<AgentProfile>,
    profiles: AgentProfileSnapshot,
    thinking_enabled: bool,
    search_enabled: bool,
    interaction_mode: AgentInteractionMode,
    core_client: CoreClient,
    session_id: Option<String>,
    snapshot: AgentRuntimeSnapshot,
    prompt_input: Entity<TextareaState>,
    output_view: Entity<TextViewState>,
    main_app: Option<WeakEntity<KiteApp>>,
    notice: Option<SharedString>,
    conversation_id: String,
    history: Vec<AgentMessage>,
    turn_id: u64,
    sent_prompt: String,
    auto_follow_output: bool,
    output_scroll: ScrollHandle,
    saved_terminal_snapshot: bool,
    working_directory_selection: Option<PathBuf>,
    window_size: (u32, u32),
    poll_task: Task<()>,
    _prompt_subscription: Subscription,
}

/// Renders the shared [`AgentPanel`] as the main window's inspector surface.
///
/// The standalone Agent window renders [`AgentPanel`] directly and keeps its
/// own title/action header. The inspector already owns the unified right-pane
/// header, so this wrapper strips the duplicate header and exposes the compact
/// inspector presentation used by macOS SwiftUI.
pub(crate) struct AgentInspectorPanel {
    panel: Entity<AgentPanel>,
    _subscription: Subscription,
}

impl AgentInspectorPanel {
    pub(crate) fn new(
        panel: Entity<AgentPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe_in(&panel, window, |_, _, _, cx| cx.notify());
        Self {
            panel,
            _subscription: subscription,
        }
    }
}

impl Render for AgentInspectorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.panel
            .update(cx, |panel, cx| panel.render_inspector(window, cx))
    }
}

impl AgentPanel {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        agent_profiles: AgentProfileSnapshot,
    ) -> Self {
        Self::new_with_restore(window, cx, agent_profiles, true)
    }

    /// Constructs the panel without touching the Core session store.
    ///
    /// Used by deferred/new tabs so opening a tab never waits on shared Core
    /// work or replays another tab's conversation synchronously on the UI thread.
    pub(crate) fn new_deferred(
        window: &mut Window,
        cx: &mut Context<Self>,
        agent_profiles: AgentProfileSnapshot,
    ) -> Self {
        Self::new_with_restore(window, cx, agent_profiles, false)
    }

    fn new_with_restore(
        window: &mut Window,
        cx: &mut Context<Self>,
        agent_profiles: AgentProfileSnapshot,
        restore_session: bool,
    ) -> Self {
        let prompt_input = cx.new(|cx| {
            let placeholder = if cfg!(target_os = "macos") {
                "向 Agent 询问当前目录，⌘↩ 发送"
            } else {
                "向 Agent 询问当前目录，Ctrl+Enter 发送"
            };
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .auto_grow(2, 6)
                .submit_on_enter(true)
                .clean_on_escape()
        });
        let output_view = cx.new(|cx| TextViewState::markdown("", cx));
        let prompt_subscription = cx.subscribe_in(
            &prompt_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.send_prompt(window, cx);
                }
            },
        );
        let profile = agent_profiles.default_profile().cloned();
        let phase = if profile.is_some() {
            AgentSessionPhase::Ended
        } else {
            AgentSessionPhase::Unconfigured
        };
        let mut panel = Self {
            context: None,
            workspace_folder: None,
            mode: AgentContextMode::Fixed,
            phase,
            profile,
            profiles: agent_profiles,
            thinking_enabled: false,
            search_enabled: false,
            interaction_mode: AgentInteractionMode::Standard,
            core_client: CoreClient::new(),
            session_id: None,
            snapshot: AgentRuntimeSnapshot::default(),
            prompt_input,
            output_view,
            main_app: None,
            notice: None,
            conversation_id: ui_preferences::new_agent_conversation_id(),
            history: Vec::new(),
            turn_id: 0,
            sent_prompt: String::new(),
            auto_follow_output: true,
            output_scroll: ScrollHandle::new(),
            saved_terminal_snapshot: false,
            working_directory_selection: None,
            window_size: (960, 760),
            poll_task: Task::ready(()),
            _prompt_subscription: prompt_subscription,
        };
        if restore_session {
            panel.restore_session(window, cx);
        }
        panel
    }

    fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restore = ui_preferences::restore_agent_conversations_or_default();
        let Some(profile_id) = self.profile.as_ref().map(|profile| profile.id.clone()) else {
            return;
        };
        let Some(conversation) = restore
            .store
            .active_conversation_id
            .as_ref()
            .and_then(|id| {
                restore
                    .store
                    .conversations
                    .iter()
                    .find(|item| &item.id == id)
            })
            .filter(|conversation| conversation.profile_id == profile_id)
            .or_else(|| {
                restore
                    .store
                    .conversations
                    .iter()
                    .find(|conversation| conversation.profile_id == profile_id)
            })
        else {
            return;
        };
        self.window_size = (conversation.window_width, conversation.window_height);
        self.history = conversation.messages.clone();
        self.mode = if conversation.follow_selection {
            AgentContextMode::FollowSelection
        } else {
            AgentContextMode::Fixed
        };
        self.conversation_id = conversation.id.clone();
        self.prompt_input.update(cx, |input, cx| {
            input.set_value(conversation.draft.clone(), window, cx);
        });
        self.set_output(
            &conversation
                .messages
                .iter()
                .rev()
                .find(|message| message.role == AgentMessageRole::Assistant)
                .map(|message| message.content.clone())
                .unwrap_or_default(),
            cx,
        );
        let missing_paths = !restore.missing_paths.is_empty();
        if conversation.context_paths.is_empty() {
            self.context = None;
            self.phase = if missing_paths {
                AgentSessionPhase::Error
            } else {
                AgentSessionPhase::Ended
            };
            self.notice = Some(
                if missing_paths {
                    "恢复的 Agent 会话包含失效路径；可移除后重新选择"
                } else {
                    "已恢复上次 Agent 会话；请重新选择上下文"
                }
                .into(),
            );
            return;
        }
        let paths = conversation
            .context_paths
            .iter()
            .map(|path| ui_preferences::agent_path(path.clone(), Path::new(path).is_dir()))
            .collect::<Vec<_>>();
        let primary_path = paths[0].path.clone();
        let Some(profile) = self.profile.as_ref() else {
            return;
        };
        match ui_preferences::resolve_agent_context(&profile.id, primary_path, paths, None) {
            Ok(context) => {
                let working_directory_message = context.working_directory_message.clone();
                let working_directory_ready = context.has_resolved_working_directory();
                self.context = Some(context);
                if missing_paths {
                    self.phase = AgentSessionPhase::Error;
                    self.notice = Some("恢复的 Agent 会话包含失效路径；可移除后重新选择".into());
                } else if !working_directory_ready {
                    self.phase = AgentSessionPhase::Error;
                    self.notice = working_directory_message.map(Into::into);
                } else {
                    self.phase = AgentSessionPhase::Ended;
                    self.notice = Some("已恢复上次 Agent 会话".into());
                }
            }
            Err(error) => {
                self.phase = AgentSessionPhase::Error;
                self.notice = Some(error.into());
            }
        }
    }

    pub(crate) fn set_main_app(&mut self, main_app: WeakEntity<KiteApp>) {
        self.main_app = Some(main_app);
    }

    pub(crate) fn apply_agent_profiles(
        &mut self,
        agent_profiles: AgentProfileSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.profiles = agent_profiles.clone();
        let selected_profile_id = self.profile.as_ref().map(|profile| profile.id.clone());
        self.profile = selected_profile_id
            .and_then(|id| {
                agent_profiles
                    .profiles
                    .iter()
                    .find(|profile| profile.id == id)
                    .cloned()
            })
            .or_else(|| agent_profiles.default_profile().cloned());
        let selected_working_directory = self.working_directory_selection.clone();
        if let (Some(profile), Some(context)) = (self.profile.as_ref(), self.context.as_mut())
            && let Ok(resolved) = ui_preferences::resolve_agent_context(
                &profile.id,
                context.primary_path.clone(),
                context.paths.clone(),
                selected_working_directory.as_deref(),
            )
        {
            *context = resolved;
        }
        if !self.profile.as_ref().is_some_and(|profile| {
            matches!(&profile.working_directory, WorkingDirectoryPolicy::Ask)
        }) {
            self.working_directory_selection = None;
        }
        if !matches!(
            self.phase,
            AgentSessionPhase::Loading | AgentSessionPhase::Running
        ) {
            self.phase = if self.profile.is_none() {
                AgentSessionPhase::Unconfigured
            } else if self
                .context
                .as_ref()
                .is_some_and(|context| !context.has_resolved_working_directory())
            {
                AgentSessionPhase::Error
            } else {
                AgentSessionPhase::Ended
            };
        }
        cx.notify();
    }

    pub(crate) fn window_size(&self) -> (u32, u32) {
        self.window_size
    }

    pub(crate) fn draft_value(&self, cx: &App) -> String {
        self.prompt_input.read(cx).value().to_string()
    }

    pub(crate) fn persist_window_state(&mut self, width: u32, height: u32, draft: String) {
        self.window_size = (width.clamp(680, 3_840), height.clamp(560, 2_160));
        let store = ui_preferences::restore_agent_conversations_or_default().store;
        let Some(mut conversation) = store
            .conversations
            .into_iter()
            .find(|conversation| conversation.id == self.conversation_id)
        else {
            self.persist_conversation(draft);
            return;
        };
        conversation.window_width = self.window_size.0;
        conversation.window_height = self.window_size.1;
        conversation.draft = draft;
        conversation.updated_unix_ms = now_unix_ms();
        let _ = ui_preferences::save_agent_conversation(conversation);
    }

    pub(crate) fn present(
        &mut self,
        request: AgentLaunchRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop_runtime();
        self.profile = ui_preferences::load_default_agent_profile();
        self.phase = if self.profile.is_some() {
            AgentSessionPhase::Ended
        } else {
            AgentSessionPhase::Unconfigured
        };
        self.mode = AgentContextMode::Fixed;
        self.working_directory_selection = None;
        self.context = Some(request.context);
        self.refresh_context_working_directory();
        self.sent_prompt.clear();
        self.saved_terminal_snapshot = false;
        self.notice = None;
        if self
            .context
            .as_ref()
            .is_some_and(|context| !context.has_resolved_working_directory())
        {
            self.phase = AgentSessionPhase::Error;
            self.notice = self
                .context
                .as_ref()
                .and_then(|context| context.working_directory_message.clone())
                .or_else(|| Some("Agent 工作目录不可用".to_string()))
                .map(Into::into);
        }
        self.snapshot = AgentRuntimeSnapshot::default();
        self.conversation_id = ui_preferences::new_agent_conversation_id();
        self.history.clear();
        self.turn_id = 0;
        self.prompt_input.update(cx, |input, cx| {
            input.set_value(request.prompt, window, cx);
        });
        self.set_output("", cx);
        cx.notify();
    }

    pub(crate) fn follows_selection(&self) -> bool {
        self.mode == AgentContextMode::FollowSelection
    }

    pub(crate) fn set_workspace_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if self.workspace_folder.as_deref() == Some(folder.as_path()) {
            return;
        }
        let had_workspace = self.workspace_folder.is_some();
        self.workspace_folder = Some(folder);
        if self.context.is_none() && !self.is_running() {
            if had_workspace {
                self.conversation_id = ui_preferences::new_agent_conversation_id();
                self.history.clear();
                self.turn_id = 0;
                self.sent_prompt.clear();
                self.snapshot = AgentRuntimeSnapshot::default();
                self.saved_terminal_snapshot = false;
                self.set_output("", cx);
            }
            self.phase = if self.profile.is_some() {
                AgentSessionPhase::Ended
            } else {
                AgentSessionPhase::Unconfigured
            };
        }
        cx.notify();
    }

    fn is_running(&self) -> bool {
        matches!(
            self.phase,
            AgentSessionPhase::Loading | AgentSessionPhase::Running
        )
    }

    pub(crate) fn create_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_runtime();
        self.profile = ui_preferences::load_default_agent_profile();
        if self.profile.is_none() {
            self.phase = AgentSessionPhase::Unconfigured;
            self.notice = Some("请先配置 Agent".into());
            cx.notify();
            return;
        }
        self.context = None;
        self.working_directory_selection = None;
        self.conversation_id = ui_preferences::new_agent_conversation_id();
        self.history.clear();
        self.turn_id = 0;
        self.sent_prompt.clear();
        self.snapshot = AgentRuntimeSnapshot::default();
        self.saved_terminal_snapshot = false;
        self.auto_follow_output = true;
        self.notice = Some("已创建新会话".into());
        self.phase = AgentSessionPhase::Ended;
        self.prompt_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.set_output("", cx);
        cx.notify();
    }

    fn current_profile_supports_fast_mode(&self) -> bool {
        self.profile
            .as_ref()
            .is_some_and(profile_supports_fast_mode)
    }

    fn selected_model_label(&self) -> String {
        let Some(profile) = self.profile.as_ref() else {
            return "选择模型".to_string();
        };
        let model = profile
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty());
        model
            .map(ToOwned::to_owned)
            .or_else(|| {
                let name = profile.name.trim();
                (!name.is_empty()).then(|| name.to_string())
            })
            .unwrap_or_else(|| "选择模型".to_string())
    }

    fn select_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        if self.is_running() {
            self.notice = Some("运行中的会话不能切换 Harness 或模型".into());
            cx.notify();
            return;
        }
        match ui_preferences::set_default_agent_profile(profile_id) {
            Ok(snapshot) => {
                let label = snapshot
                    .default_profile()
                    .map(|profile| {
                        profile
                            .model
                            .clone()
                            .unwrap_or_else(|| profile.name.clone())
                    })
                    .unwrap_or_else(|| "模型".to_string());
                self.profiles = snapshot;
                self.profile = self.profiles.default_profile().cloned();
                if !self.current_profile_supports_fast_mode()
                    && self.interaction_mode == AgentInteractionMode::Fast
                {
                    self.interaction_mode = AgentInteractionMode::Standard;
                }
                self.notice = Some(format!("已切换到 {label}").into());
                self.phase = if self.profile.is_some() {
                    AgentSessionPhase::Ended
                } else {
                    AgentSessionPhase::Unconfigured
                };
            }
            Err(error) => {
                self.phase = AgentSessionPhase::Error;
                self.notice = Some(error.into());
            }
        }
        cx.notify();
    }

    fn add_agent_preset(&mut self, preset_id: &str, _window: &mut Window, cx: &mut Context<Self>) {
        let presets = match ui_preferences::load_agent_presets() {
            Ok(presets) => presets,
            Err(error) => {
                self.notice = Some(error.into());
                cx.notify();
                return;
            }
        };
        if let Some(preset) = presets.iter().find(|preset| preset.id == preset_id)
            && let Some(existing) = self.profiles.profiles.iter().find(|profile| {
                profile.supports_session() && profile_matches_preset(profile, preset)
            })
        {
            let profile_id = existing.id.clone();
            self.select_profile(profile_id, cx);
            return;
        }

        let profile = match ui_preferences::agent_profile_from_preset(preset_id) {
            Ok(profile) => profile,
            Err(_) => {
                self.notice = Some("未找到可添加的 Harness 预设".into());
                cx.notify();
                return;
            }
        };
        let profile_id = profile.id.clone();
        let label = profile.name.clone();
        let saved = match ui_preferences::save_agent_profile(profile, None, false) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.notice = Some(error.into());
                cx.notify();
                return;
            }
        };
        let snapshot = if saved.default_profile_id.as_deref() == Some(profile_id.as_str()) {
            saved
        } else {
            ui_preferences::set_default_agent_profile(profile_id).unwrap_or(saved)
        };
        self.apply_agent_profiles(snapshot.clone(), cx);
        self.notice = Some(format!("已添加 {label}，请在 Agent 设置中检查可执行文件与模型").into());

        if let Some(main_app) = self.main_app.as_ref().and_then(WeakEntity::upgrade) {
            let snapshot_for_app = snapshot;
            cx.spawn(async move |_this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
                main_app.update(cx, |app, cx| app.apply_agent_profiles(snapshot_for_app, cx));
            })
            .detach();
        }
        cx.notify();
    }

    fn select_permission_policy(&mut self, policy: PermissionPolicy, cx: &mut Context<Self>) {
        if self.is_running() {
            self.notice = Some("运行中的会话不能切换访问权限".into());
            cx.notify();
            return;
        }
        let Some(mut profile) = self.profile.clone() else {
            self.phase = AgentSessionPhase::Unconfigured;
            self.notice = Some("请先配置 Agent".into());
            cx.notify();
            return;
        };
        if profile.permission == policy {
            return;
        }
        profile.permission = policy;
        let profile_id = profile.id.clone();
        match ui_preferences::save_agent_profile(profile.clone(), None, false) {
            Ok(snapshot) => {
                self.profiles = snapshot.clone();
                self.profile = snapshot
                    .profiles
                    .iter()
                    .find(|candidate| candidate.id == profile_id)
                    .cloned()
                    .or(Some(profile));
                self.notice = Some(format!("访问权限已切换为{}", policy.label()).into());
            }
            Err(error) => {
                self.phase = AgentSessionPhase::Error;
                self.notice = Some(error.into());
            }
        }
        cx.notify();
    }

    fn set_thinking_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.thinking_enabled == enabled {
            return;
        }
        self.thinking_enabled = enabled;
        cx.notify();
    }

    fn set_search_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.search_enabled == enabled {
            return;
        }
        self.search_enabled = enabled;
        cx.notify();
    }

    fn toggle_interaction_mode(&mut self, mode: AgentInteractionMode, cx: &mut Context<Self>) {
        if mode == AgentInteractionMode::Fast && !self.current_profile_supports_fast_mode() {
            return;
        }
        self.interaction_mode = if self.interaction_mode == mode {
            AgentInteractionMode::Standard
        } else {
            mode
        };
        cx.notify();
    }

    fn transport_prompt(&self, text: &str) -> String {
        let mut directives = Vec::new();
        match self.interaction_mode {
            AgentInteractionMode::Fast if self.current_profile_supports_fast_mode() => {
                directives.push(
                    "优先快速完成当前请求，减少不必要的探索；先给出可执行结果，再补充必要说明。",
                );
            }
            AgentInteractionMode::Plan => {
                directives.push(
                    "先制定清晰、可执行的计划并说明风险；未获得明确确认前不要修改文件或执行命令。",
                );
            }
            AgentInteractionMode::Standard | AgentInteractionMode::Fast => {}
        }
        if self.thinking_enabled {
            directives.push("先进行充分分析，再给出结论。");
        }
        if self.search_enabled {
            directives.push("在需要时使用你可用的检索能力，并标注来源。");
        }
        if directives.is_empty() {
            text.to_string()
        } else {
            format!("{}\n\n{text}", directives.join("\n"))
        }
    }

    pub(crate) fn replace_followed_selection(
        &mut self,
        paths: Vec<AgentPath>,
        cx: &mut Context<Self>,
    ) {
        if !self.follows_selection() || paths.is_empty() {
            return;
        }
        let primary = paths[0].clone();
        let Some(profile) = self.profile.clone() else {
            self.phase = AgentSessionPhase::Unconfigured;
            self.notice = Some("请先在设置中配置 Agent".into());
            cx.notify();
            return;
        };
        self.working_directory_selection = None;
        match ui_preferences::resolve_agent_context(&profile.id, primary.path, paths, None) {
            Ok(context) => {
                let working_directory_message = context.working_directory_message.clone();
                let working_directory_ready = context.has_resolved_working_directory();
                self.context = Some(context);
                self.notice = Some(
                    if working_directory_ready {
                        "Agent 上下文已跟随当前选择".into()
                    } else {
                        working_directory_message
                            .unwrap_or_else(|| "Agent 工作目录不可用".to_string())
                    }
                    .into(),
                );
            }
            Err(error) => {
                self.context = None;
                self.phase = AgentSessionPhase::Error;
                self.notice = Some(error.to_string().into());
            }
        }
        cx.notify();
    }

    pub(crate) fn add_paths(&mut self, paths: Vec<AgentPath>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if let Some(context) = self.context.as_mut() {
            let added = context.append(paths);
            self.notice = Some(if added == 0 {
                "所选路径已在上下文中".into()
            } else {
                format!("已添加 {added} 个上下文路径").into()
            });
        } else {
            let primary = paths[0].clone();
            let Some(profile) = self.profile.clone() else {
                self.phase = AgentSessionPhase::Unconfigured;
                self.notice = Some("请先在设置中配置 Agent".into());
                cx.notify();
                return;
            };
            self.working_directory_selection = None;
            match ui_preferences::resolve_agent_context(&profile.id, primary.path, paths, None) {
                Ok(context) => {
                    let working_directory_message = context.working_directory_message.clone();
                    let working_directory_ready = context.has_resolved_working_directory();
                    self.context = Some(context);
                    self.notice = Some(
                        if working_directory_ready {
                            "已添加上下文路径".into()
                        } else {
                            working_directory_message
                                .unwrap_or_else(|| "Agent 工作目录不可用".to_string())
                        }
                        .into(),
                    );
                }
                Err(error) => {
                    self.phase = AgentSessionPhase::Error;
                    self.notice = Some(error.to_string().into());
                }
            }
        }
        cx.notify();
    }

    fn refresh_context_working_directory(&mut self) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let selected_working_directory = self.working_directory_selection.clone();
        if let Some(context) = self.context.as_ref().cloned()
            && let Ok(resolved) = ui_preferences::resolve_agent_context(
                &profile.id,
                context.primary_path.clone(),
                context.paths.clone(),
                selected_working_directory.as_deref(),
            )
        {
            self.context = Some(resolved);
        }
    }

    fn remove_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let primary_removed;
        let context_empty;
        {
            let Some(context) = self.context.as_mut() else {
                return;
            };
            primary_removed = context.primary_path == path;
            context.remove(path);
            context_empty = context.paths.is_empty();
        }
        if context_empty {
            self.context = None;
            self.phase = AgentSessionPhase::Empty;
        } else if primary_removed {
            self.working_directory_selection = None;
            self.refresh_context_working_directory();
        }
        self.notice = Some("已从 Agent 上下文移除".into());
        cx.notify();
    }

    fn append_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("添加到 Agent 上下文".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.phase = AgentSessionPhase::Error;
                        this.notice = Some(format!("无法选择上下文路径：{error}").into());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let paths = selected
                .into_iter()
                .map(|path| ui_preferences::agent_path(path.clone(), path.is_dir()))
                .collect::<Vec<_>>();
            let _ = this.update_in(cx, |this, _, cx| this.add_paths(paths, cx));
        })
        .detach();
    }

    fn reveal_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main_app) = self.main_app.as_ref().and_then(|entity| entity.upgrade()) else {
            return;
        };
        main_app.update(cx, |app, cx| app.reveal_agent_path(path, window, cx));
    }

    pub(crate) fn toggle_follow_selection(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.mode = match self.mode {
            AgentContextMode::Fixed => AgentContextMode::FollowSelection,
            AgentContextMode::FollowSelection => AgentContextMode::Fixed,
        };
        if self.mode == AgentContextMode::FollowSelection
            && let Some(main_app) = self.main_app.as_ref().and_then(|entity| entity.upgrade())
        {
            main_app.update(cx, |app, cx| app.sync_agent_follow_selection(cx));
        }
        cx.notify();
    }

    fn import_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(main_app) = self.main_app.as_ref().and_then(|entity| entity.upgrade()) {
            main_app.update(cx, |app, cx| app.open_agent_review_file(window, cx));
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(main_app) = self.main_app.as_ref().and_then(|entity| entity.upgrade()) {
            main_app.update(cx, |app, cx| app.open_agent_settings(window, cx));
        }
    }

    fn show_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(main_app) = self.main_app.as_ref().and_then(|entity| entity.upgrade()) {
            main_app.update(cx, |app, cx| app.show_preview_panel(cx));
        }
    }

    fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompt_input.read(cx).value().trim().to_string();
        self.start_prompt(prompt, window, cx);
    }

    fn retry_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.sent_prompt.trim().to_string();
        if prompt.is_empty() {
            self.notice = Some("没有可重试的上一条提示".into());
            cx.notify();
            return;
        }
        self.start_prompt(prompt, window, cx);
    }

    fn can_retry_prompt(&self) -> bool {
        !self.sent_prompt.trim().is_empty()
            && matches!(
                self.phase,
                AgentSessionPhase::Ended | AgentSessionPhase::Error
            )
    }

    fn choose_working_directory(
        &mut self,
        prompt_to_send: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 Agent 工作目录".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    let _ = this.update_in(cx, |this, _, cx| {
                        this.phase = AgentSessionPhase::Error;
                        this.notice = Some(format!("无法选择工作目录：{error}").into());
                        cx.notify();
                    });
                    return;
                }
            };
            let Some(path) = selected else {
                let _ = this.update(cx, |this, cx| {
                    this.notice = Some("尚未选择工作目录，Agent 未启动".into());
                    cx.notify();
                });
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.working_directory_selection = Some(path);
                this.refresh_context_working_directory();
                let ready = this
                    .context
                    .as_ref()
                    .is_some_and(AgentContext::has_resolved_working_directory);
                if ready {
                    if let Some(prompt) = prompt_to_send {
                        this.start_prompt(prompt, window, cx);
                    } else {
                        if this.phase == AgentSessionPhase::Error {
                            this.phase = AgentSessionPhase::Ended;
                        }
                        this.notice = Some("Agent 工作目录已选择".into());
                    }
                } else {
                    this.phase = AgentSessionPhase::Error;
                    this.notice = this
                        .context
                        .as_ref()
                        .and_then(|context| context.working_directory_message.clone())
                        .or_else(|| Some("Agent 工作目录不可用".to_string()))
                        .map(Into::into);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_prompt(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session_id) = self.session_id.clone()
            && let Ok(snapshot) = self.core_client.session_snapshot(&session_id)
            && !matches!(
                snapshot.state,
                AgentRuntimeState::Completed
                    | AgentRuntimeState::Failed
                    | AgentRuntimeState::Cancelled
                    | AgentRuntimeState::Closed
            )
        {
            self.notice = Some("Agent 正在运行，请先停止或等待完成".into());
            cx.notify();
            return;
        }
        if self.session_id.is_some() {
            self.stop_runtime();
        }
        self.profile = ui_preferences::load_default_agent_profile();
        let Some(profile) = self.profile.clone() else {
            self.phase = AgentSessionPhase::Unconfigured;
            self.notice = Some("请先在设置中配置 Agent".into());
            cx.notify();
            return;
        };
        if prompt.is_empty() {
            self.notice = Some("提示不能为空".into());
            cx.notify();
            return;
        }
        if self.context.is_some() {
            self.refresh_context_working_directory();
        }
        let Some(context) = (if self.context.is_some() {
            self.context.clone()
        } else {
            self.effective_context(&profile)
        }) else {
            self.notice = Some("请先选择文件或文件夹作为上下文".into());
            cx.notify();
            return;
        };
        match context.working_directory_status {
            AgentWorkingDirectoryStatus::Ready => {}
            AgentWorkingDirectoryStatus::NeedsSelection
                if matches!(&profile.working_directory, WorkingDirectoryPolicy::Ask) =>
            {
                self.context = Some(context);
                self.choose_working_directory(Some(prompt), window, cx);
                return;
            }
            AgentWorkingDirectoryStatus::NeedsSelection | AgentWorkingDirectoryStatus::Invalid => {
                self.phase = AgentSessionPhase::Error;
                self.notice = context
                    .working_directory_message
                    .clone()
                    .or_else(|| Some("Agent 工作目录不可用".to_string()))
                    .map(Into::into);
                cx.notify();
                return;
            }
        }
        let context_paths = context
            .paths
            .iter()
            .map(|path| path.path.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let prompt_context_paths = context_paths.clone();
        self.turn_id = now_unix_ms();
        let request = CoreRequest::AgentSessionStart {
            profile_id: Some(profile.id),
            working_directory: Some(context.working_directory.to_string_lossy().into_owned()),
            context_paths,
            restored_messages: self.history.clone(),
        };
        match self.core_client.invoke_request(request) {
            Ok(result) => {
                let Some(session_id) = result
                    .data
                    .get("session_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                else {
                    self.phase = AgentSessionPhase::Error;
                    self.notice = Some("Core API 未返回 Agent session id".into());
                    cx.notify();
                    return;
                };
                let request_prompt = self.transport_prompt(&prompt);
                self.sent_prompt = prompt;
                self.auto_follow_output = true;
                self.saved_terminal_snapshot = false;
                self.snapshot = self
                    .core_client
                    .session_snapshot(&session_id)
                    .unwrap_or_else(|_| AgentRuntimeSnapshot::default());
                self.session_id = Some(session_id.clone());
                self.phase = AgentSessionPhase::Loading;
                self.notice = Some("Agent 已启动".into());
                self.poll_session(session_id, request_prompt, prompt_context_paths, cx);
            }
            Err(error) => {
                self.phase = AgentSessionPhase::Error;
                self.notice = Some(error.to_string().into());
            }
        }
        cx.notify();
    }

    fn poll_session(
        &mut self,
        session_id: String,
        prompt: String,
        context_paths: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let core_client = self.core_client.clone();
        self.poll_task = cx.spawn(async move |this, cx| {
            let mut prompt_sent = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let snapshot = match core_client.session_snapshot(&session_id) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            this.phase = AgentSessionPhase::Error;
                            this.notice = Some(error.to_string().into());
                            cx.notify();
                        });
                        break;
                    }
                };
                let terminal = matches!(
                    snapshot.state,
                    AgentRuntimeState::Completed
                        | AgentRuntimeState::Failed
                        | AgentRuntimeState::Cancelled
                        | AgentRuntimeState::Closed
                );
                if !terminal && !prompt_sent && snapshot.state == AgentRuntimeState::Ready {
                    match core_client.invoke_request(CoreRequest::AgentSessionPrompt {
                        session_id: session_id.clone(),
                        prompt: prompt.clone(),
                        context_paths: Some(context_paths.clone()),
                        wait_ready_ms: None,
                    }) {
                        Ok(_) => {
                            prompt_sent = true;
                            let _ = this.update(cx, |this, cx| {
                                this.notice = Some("Agent 运行中".into());
                                cx.notify();
                            });
                        }
                        Err(error) => {
                            let _ = core_client.invoke_request(CoreRequest::AgentSessionClose {
                                session_id: session_id.clone(),
                            });
                            let _ = this.update(cx, |this, cx| {
                                this.phase = AgentSessionPhase::Error;
                                this.notice = Some(error.to_string().into());
                                cx.notify();
                            });
                            break;
                        }
                    }
                }
                if terminal {
                    let _ = core_client.invoke_request(CoreRequest::AgentSessionClose {
                        session_id: session_id.clone(),
                    });
                }
                let output = snapshot.output.clone();
                let terminal_notice = match snapshot.state {
                    AgentRuntimeState::Completed => "Agent 已完成".to_string(),
                    AgentRuntimeState::Cancelled => "Agent 已取消".to_string(),
                    AgentRuntimeState::Closed => "Agent 已关闭".to_string(),
                    AgentRuntimeState::Failed => snapshot
                        .error
                        .clone()
                        .unwrap_or_else(|| "Agent 运行失败".to_string()),
                    _ => String::new(),
                };
                let _ = this.update(cx, |this, cx| {
                    this.apply_snapshot(snapshot, cx);
                    if terminal {
                        this.notice = Some(terminal_notice.into());
                        this.session_id = None;
                        if !this.saved_terminal_snapshot {
                            this.saved_terminal_snapshot = true;
                            let draft = this.prompt_input.read(cx).value().to_string();
                            this.persist_conversation(draft);
                        }
                    }
                    let _ = &output;
                    cx.notify();
                });
                if terminal {
                    break;
                }
            }
        });
    }

    fn apply_snapshot(&mut self, snapshot: AgentRuntimeSnapshot, cx: &mut Context<Self>) {
        self.phase = match snapshot.state {
            AgentRuntimeState::Starting | AgentRuntimeState::Initializing => {
                AgentSessionPhase::Loading
            }
            AgentRuntimeState::Ready
            | AgentRuntimeState::Running
            | AgentRuntimeState::WaitingPermission
            | AgentRuntimeState::Cancelling => AgentSessionPhase::Running,
            AgentRuntimeState::Completed
            | AgentRuntimeState::Cancelled
            | AgentRuntimeState::Closed => AgentSessionPhase::Ended,
            AgentRuntimeState::Failed => AgentSessionPhase::Error,
        };
        let output = snapshot.output.clone();
        self.snapshot = snapshot;
        self.set_output(&output, cx);
    }

    fn set_output(&mut self, output: &str, cx: &mut Context<Self>) {
        let output = output.to_string();
        self.output_view
            .update(cx, |view, cx| view.set_text(&output, cx));
        if self.auto_follow_output && !output.is_empty() {
            self.output_scroll.scroll_to_bottom();
        }
    }

    fn resume_auto_follow(&mut self, cx: &mut Context<Self>) {
        self.auto_follow_output = true;
        self.output_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn persist_conversation(&mut self, draft: String) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let Some(context) = self.effective_context(&profile) else {
            return;
        };
        if !context.has_resolved_working_directory() {
            return;
        }
        let now = now_unix_ms();
        let mut messages = self.history.clone();
        let user_message_id = format!("{}:user:{}", self.conversation_id, self.turn_id);
        let assistant_message_id = format!("{}:assistant:{}", self.conversation_id, self.turn_id);
        messages
            .retain(|message| message.id != user_message_id && message.id != assistant_message_id);
        if !self.sent_prompt.trim().is_empty() {
            messages.push(AgentMessage {
                id: user_message_id,
                role: AgentMessageRole::User,
                content: self.sent_prompt.clone(),
                unix_ms: now,
                truncated: false,
            });
        }
        if !self.snapshot.output.trim().is_empty() {
            messages.push(AgentMessage {
                id: assistant_message_id,
                role: AgentMessageRole::Assistant,
                content: self.snapshot.output.clone(),
                unix_ms: now,
                truncated: self.snapshot.output_truncated,
            });
        }
        let title = self
            .sent_prompt
            .lines()
            .next()
            .unwrap_or("新的 Agent 对话")
            .chars()
            .take(48)
            .collect::<String>();
        self.history = messages.clone();
        let conversation = AgentConversation {
            id: self.conversation_id.clone(),
            title,
            profile_id: profile.id.clone(),
            model: profile.model.clone(),
            working_directory: context.working_directory.to_string_lossy().into_owned(),
            context_paths: context
                .paths
                .iter()
                .map(|path| path.path.to_string_lossy().into_owned())
                .collect(),
            follow_selection: self.follows_selection(),
            messages,
            remote_session_id: None,
            draft,
            window_width: self.window_size.0,
            window_height: self.window_size.1,
            updated_unix_ms: now,
        };
        let _ = ui_preferences::save_agent_conversation(conversation);
    }

    fn stop_runtime(&mut self) {
        if let Some(session_id) = self.session_id.take() {
            let _ = self
                .core_client
                .invoke_request(CoreRequest::AgentSessionClose { session_id });
        }
        self.phase = AgentSessionPhase::Ended;
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(session_id) = self.session_id.as_ref()
            && let Err(error) = self
                .core_client
                .invoke_request(CoreRequest::AgentSessionCancel {
                    session_id: session_id.clone(),
                })
        {
            self.notice = Some(error.to_string().into());
        }
        cx.notify();
    }

    fn respond_permission(
        &mut self,
        request_id: String,
        decision: AgentPermissionDecision,
        cx: &mut Context<Self>,
    ) {
        if let Some(session_id) = self.session_id.as_ref() {
            let decision = match decision {
                AgentPermissionDecision::AllowOnce => "allow_once",
                AgentPermissionDecision::AllowTask => "allow_task",
                AgentPermissionDecision::RejectOnce => "reject_once",
                AgentPermissionDecision::RejectAlways => "reject_always",
                AgentPermissionDecision::Cancel => "cancel",
            };
            if let Err(error) =
                self.core_client
                    .invoke_request(CoreRequest::AgentSessionPermission {
                        session_id: session_id.clone(),
                        request_id,
                        decision: decision.to_string(),
                    })
            {
                self.notice = Some(error.to_string().into());
            }
        }
        cx.notify();
    }

    fn render_status(&self, cx: &App, inspector: bool) -> AnyElement {
        let (status_color, status_label) = if self.session_id.is_some() {
            match self.snapshot.state {
                AgentRuntimeState::Starting => (cx.theme().primary, "启动中"),
                AgentRuntimeState::Initializing => (cx.theme().primary, "握手中"),
                AgentRuntimeState::Ready => (cx.theme().success, "已就绪"),
                AgentRuntimeState::Running => (cx.theme().success, "运行中"),
                AgentRuntimeState::WaitingPermission => (cx.theme().warning, "等待权限"),
                AgentRuntimeState::Cancelling => (cx.theme().warning, "取消中"),
                AgentRuntimeState::Completed => (cx.theme().success, "完成"),
                AgentRuntimeState::Failed => (cx.theme().danger, "失败"),
                AgentRuntimeState::Cancelled => (cx.theme().muted_foreground, "已取消"),
                AgentRuntimeState::Closed => (cx.theme().muted_foreground, "已关闭"),
            }
        } else {
            match self.phase {
                AgentSessionPhase::Empty | AgentSessionPhase::Unconfigured => {
                    (cx.theme().muted_foreground, "未连接")
                }
                AgentSessionPhase::Loading => (cx.theme().primary, "正在连接"),
                AgentSessionPhase::Running => (cx.theme().success, "运行中"),
                AgentSessionPhase::Error => (cx.theme().danger, "失败"),
                AgentSessionPhase::Ended => (cx.theme().muted_foreground, "已结束"),
            }
        };
        let profile_name = self
            .profile
            .as_ref()
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| "未配置 Agent".to_string());
        let model = self
            .profile
            .as_ref()
            .and_then(|profile| profile.model.clone())
            .unwrap_or_else(|| "默认模型".to_string());
        let permission = self
            .profile
            .as_ref()
            .map(|profile| profile.permission.label().to_string())
            .unwrap_or_else(|| "只读".to_string());
        let working_directory = self
            .context
            .as_ref()
            .map(|context| context.working_directory.display().to_string())
            .unwrap_or_else(|| "—".to_string());
        h_flex()
            .id("agent-status")
            .w_full()
            .items_center()
            .when(inspector, |this| this.gap_1p5().text_size(px(9.5)))
            .when(!inspector, |this| this.gap_2().text_xs())
            .child(div().size(px(6.)).rounded_full().bg(status_color))
            .child(div().font_medium().child(profile_name))
            .child(div().text_color(cx.theme().muted_foreground).child("·"))
            .child(div().text_color(cx.theme().muted_foreground).child(model))
            .child(div().text_color(cx.theme().muted_foreground).child("·"))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(permission),
            )
            .when(!inspector, |this| {
                this.child(div().flex_1())
                    .child(
                        div()
                            .max_w(px(240.))
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(working_directory),
                    )
                    .child(div().text_color(status_color).child(status_label))
                    .when_some(self.notice.clone(), |this, notice| {
                        this.child(
                            div()
                                .max_w(px(180.))
                                .truncate()
                                .text_color(cx.theme().muted_foreground)
                                .child(notice),
                        )
                    })
            })
            .into_any_element()
    }

    fn render_context_section(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(context) = self.context.as_ref() else {
            return div().into_any_element();
        };
        if context.paths.len() == 1
            && self
                .workspace_folder
                .as_ref()
                .is_some_and(|folder| folder == &context.paths[0].path)
        {
            return div().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let chips = context
            .paths
            .iter()
            .map(|path| {
                let path_for_reveal = path.path.clone();
                let path_for_remove = path.path.clone();
                let icon = if path.is_dir {
                    Icon::new(crate::table::FileIconKind::Folder)
                } else {
                    Icon::new(IconName::File)
                };
                h_flex()
                    .h(px(21.))
                    .max_w(px(180.))
                    .min_w_0()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .pl(px(6.))
                    .pr(px(3.))
                    .items_center()
                    .rounded_full()
                    .bg(cx.theme().foreground.opacity(0.055))
                    .child(icon.size(px(9.)).text_color(muted))
                    .child(
                        Button::new(format!("agent-context-{}", path.path.display()))
                            .ghost()
                            .compact()
                            .h(px(18.))
                            .p_0()
                            .tooltip(path.path.display().to_string())
                            .accessibility_label(format!("定位 {}", path.path.display()))
                            .child(
                                div()
                                    .max_w(px(130.))
                                    .truncate()
                                    .text_size(px(9.))
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(path.display_name()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reveal_path(path_for_reveal.clone(), window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("agent-context-remove-{}", path.path.display()))
                            .ghost()
                            .compact()
                            .size(px(14.))
                            .p_0()
                            .child(Icon::new(IconName::X).size(px(7.)).text_color(muted))
                            .tooltip("移除上下文")
                            .accessibility_label(format!("移除 {}", path.path.display()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_path(&path_for_remove, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        h_flex()
            .id("agent-context")
            .h(px(21.))
            .w_full()
            .gap(px(4.))
            .items_center()
            .overflow_hidden()
            .children(chips)
            .into_any_element()
    }

    fn open_window(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(main_app) = self.main_app.as_ref().and_then(|entity| entity.upgrade()) else {
            return;
        };
        let window_size = self.window_size;
        // The independent window renders this same panel, so let the current
        // AgentPanel update finish before creating it to avoid a double lease.
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            main_app.update(cx, |app, cx| app.open_agent_window(cx, window_size));
        })
        .detach();
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("agent-panel-header")
            .w_full()
            .h(px(44.))
            .px_3()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Icon::new(IconName::Sparkles)
                    .size_4()
                    .text_color(cx.theme().primary),
            )
            .child(div().text_sm().font_semibold().child("Agent"))
            .when(!self.auto_follow_output, |this| {
                this.child(
                    Button::new("agent-header-resume-follow")
                        .ghost()
                        .compact()
                        .icon(IconName::ArrowDown)
                        .tooltip("回到最新回答")
                        .accessibility_label("回到最新回答")
                        .on_click(cx.listener(|this, _, _, cx| this.resume_auto_follow(cx))),
                )
            })
            .child(div().flex_1())
            .when(!self.snapshot.output.trim().is_empty(), |this| {
                this.child(
                    Clipboard::new("agent-header-copy-output")
                        .value(self.snapshot.output.clone())
                        .tooltip("复制 Agent 回答")
                        .accessibility_label("复制 Agent 回答"),
                )
            })
            .child(
                Button::new("agent-header-add-context")
                    .ghost()
                    .compact()
                    .icon(IconName::Paperclip)
                    .tooltip("添加上下文")
                    .accessibility_label("添加上下文")
                    .on_click(cx.listener(|this, _, window, cx| this.append_context(window, cx))),
            )
            .child(
                Button::new("agent-header-review")
                    .ghost()
                    .compact()
                    .icon(IconName::FilePen)
                    .tooltip("审阅结果")
                    .accessibility_label("审阅结果")
                    .on_click(cx.listener(|this, _, window, cx| this.import_result(window, cx))),
            )
            .child(
                Button::new("agent-header-settings")
                    .ghost()
                    .compact()
                    .icon(IconName::Settings)
                    .tooltip("Agent 设置")
                    .accessibility_label("Agent 设置")
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
            .child(
                Button::new("agent-show-preview")
                    .ghost()
                    .compact()
                    .icon(IconName::PanelRight)
                    .tooltip("切换回文件预览")
                    .accessibility_label("切换回文件预览")
                    .on_click(cx.listener(|this, _, _, cx| this.show_preview(cx))),
            )
            .child(
                Button::new("agent-panel-popout")
                    .ghost()
                    .compact()
                    .icon(IconName::Maximize2)
                    .tooltip("在独立窗口中打开 Agent")
                    .accessibility_label("在独立窗口中打开 Agent")
                    .on_click(cx.listener(|this, _, window, cx| this.open_window(window, cx))),
            )
            .into_any_element()
    }

    fn render_message(
        &self,
        role: AgentMessageRole,
        content: String,
        current: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match role {
            AgentMessageRole::User => h_flex()
                .w_full()
                .justify_end()
                .child(
                    div()
                        .max_w(px(440.))
                        .rounded_lg()
                        .bg(cx.theme().primary.opacity(0.12))
                        .p_3()
                        .text_sm()
                        .child(content),
                )
                .into_any_element(),
            AgentMessageRole::Assistant => h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(cx.theme().primary.opacity(0.12))
                        .child(
                            Icon::new(IconName::Sparkles)
                                .size_3p5()
                                .text_color(cx.theme().primary),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(current, |this| {
                            this.child(
                                TextView::new(&self.output_view)
                                    .w_full()
                                    .text_sm()
                                    .selectable(true)
                                    .scrollable(false),
                            )
                        })
                        .when(!current, |this| this.child(div().text_sm().child(content))),
                )
                .into_any_element(),
            AgentMessageRole::System => h_flex()
                .w_full()
                .justify_center()
                .child(
                    div()
                        .max_w(px(520.))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(content),
                )
                .into_any_element(),
        }
    }

    fn effective_context(&self, profile: &AgentProfile) -> Option<AgentContext> {
        if let Some(context) = self.context.as_ref() {
            return Some(context.clone());
        }
        let folder = self.workspace_folder.as_ref()?.clone();
        let primary = ui_preferences::agent_path(folder.clone(), true);
        ui_preferences::resolve_agent_context(
            &profile.id,
            folder,
            vec![primary],
            self.working_directory_selection.as_deref(),
        )
        .ok()
    }

    fn workspace_folder_name(&self) -> Option<String> {
        let path = self.workspace_folder.as_deref().or_else(|| {
            self.context.as_ref().map(|context| {
                if context.working_directory.as_os_str().is_empty() {
                    context.primary_path.as_path()
                } else {
                    context.working_directory.as_path()
                }
            })
        })?;
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let display = path.display().to_string();
                (!display.is_empty()).then_some(display)
            })
    }

    fn has_workspace_context(&self) -> bool {
        self.workspace_folder.is_some() || self.context.is_some()
    }

    fn render_output(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let current_output = self.snapshot.output.trim();
        let last_assistant = self
            .history
            .iter()
            .rev()
            .find(|message| message.role == AgentMessageRole::Assistant)
            .map(|message| message.content.trim());
        let show_current = !current_output.is_empty() && last_assistant != Some(current_output);
        let mut messages = self
            .history
            .iter()
            .map(|message| self.render_message(message.role, message.content.clone(), false, cx))
            .collect::<Vec<_>>();
        if show_current {
            messages.push(self.render_message(
                AgentMessageRole::Assistant,
                self.snapshot.output.clone(),
                true,
                cx,
            ));
        }
        if messages.is_empty() {
            let folder_name = self
                .workspace_folder_name()
                .unwrap_or_else(|| "当前目录".to_string());
            messages.push(
                v_flex()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .px(px(20.))
                    .py(px(34.))
                    .child(
                        Icon::new(IconName::Sparkles)
                            .size(px(21.))
                            .text_color(cx.theme().primary),
                    )
                    .child(div().text_size(px(12.)).font_semibold().child(
                        if self.phase == AgentSessionPhase::Running {
                            "Agent 正在处理…"
                        } else {
                            "向当前目录提问"
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(cx.theme().muted_foreground)
                            .text_center()
                            .child(format!("会话、附件与模型配置会绑定到 {folder_name}。")),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .id("agent-output")
            .w_full()
            .gap_4()
            .children(messages)
            .when(self.snapshot.output_truncated, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child("输出超过上限，当前内容已截断。"),
                )
            })
            .into_any_element()
    }

    fn render_permissions(&self, cx: &mut Context<Self>) -> AnyElement {
        let requests = self.snapshot.permission_requests.clone();
        if requests.is_empty() {
            return div().into_any_element();
        }
        let mut cards = Vec::new();
        for request in requests {
            let allow_once_id = request.request_id.clone();
            let allow_always_id = request.request_id.clone();
            let reject_once_id = request.request_id.clone();
            let reject_always_id = request.request_id.clone();
            let cancel_id = request.request_id.clone();
            let allow_once_enabled = permission_action_enabled(
                &request,
                AgentPermissionDecision::AllowOnce,
                Some("allow_once"),
            );
            let allow_always_enabled = permission_action_enabled(
                &request,
                AgentPermissionDecision::AllowTask,
                Some("allow_always"),
            );
            let reject_once_enabled = permission_action_enabled(
                &request,
                AgentPermissionDecision::RejectOnce,
                Some("reject_once"),
            );
            let reject_always_enabled = permission_action_enabled(
                &request,
                AgentPermissionDecision::RejectAlways,
                Some("reject_always"),
            );
            let allow_once_label = permission_action_label(&request, "allow_once", "仅本次允许");
            let allow_always_label = permission_action_label(&request, "allow_always", "始终允许");
            let reject_once_label = permission_action_label(&request, "reject_once", "仅本次拒绝");
            let reject_always_label =
                permission_action_label(&request, "reject_always", "始终拒绝");
            cards.push(
                v_flex()
                    .w_full()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().warning.opacity(0.42))
                    .bg(cx.theme().warning.opacity(0.08))
                    .p_3()
                    .child(div().text_sm().font_medium().child(request.title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(request.description),
                    )
                    .when_some(request.policy_notice.clone(), |this, notice| {
                        this.child(div().text_xs().text_color(cx.theme().warning).child(notice))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new(format!(
                                    "agent-permission-allow-once-{}",
                                    allow_once_id
                                ))
                                .small()
                                .primary()
                                .label(allow_once_label)
                                .disabled(!allow_once_enabled)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.respond_permission(
                                            allow_once_id.clone(),
                                            AgentPermissionDecision::AllowOnce,
                                            cx,
                                        )
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!(
                                    "agent-permission-allow-always-{}",
                                    allow_always_id
                                ))
                                .small()
                                .outline()
                                .label(allow_always_label)
                                .disabled(!allow_always_enabled)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.respond_permission(
                                            allow_always_id.clone(),
                                            AgentPermissionDecision::AllowTask,
                                            cx,
                                        )
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!(
                                    "agent-permission-reject-once-{}",
                                    reject_once_id
                                ))
                                .small()
                                .outline()
                                .label(reject_once_label)
                                .disabled(!reject_once_enabled)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.respond_permission(
                                            reject_once_id.clone(),
                                            AgentPermissionDecision::RejectOnce,
                                            cx,
                                        )
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!(
                                    "agent-permission-reject-always-{}",
                                    reject_always_id
                                ))
                                .small()
                                .ghost()
                                .label(reject_always_label)
                                .disabled(!reject_always_enabled)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.respond_permission(
                                            reject_always_id.clone(),
                                            AgentPermissionDecision::RejectAlways,
                                            cx,
                                        )
                                    },
                                )),
                            )
                            .child(
                                Button::new(format!("agent-permission-cancel-{}", cancel_id))
                                    .ghost()
                                    .compact()
                                    .label("取消任务")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.respond_permission(
                                            cancel_id.clone(),
                                            AgentPermissionDecision::Cancel,
                                            cx,
                                        )
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        v_flex().w_full().gap_2().children(cards).into_any_element()
    }

    fn render_model_menu(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let label = self.selected_model_label();
        let active_id = self.profile.as_ref().map(|profile| profile.id.clone());
        let profiles = self.profiles.clone();
        let panel = cx.entity();
        let tooltip = if self.is_running() {
            "停止当前生成后可切换 Harness 或模型".to_string()
        } else {
            format!(
                "切换 Harness 与模型 · {}",
                self.profile
                    .as_ref()
                    .map(|profile| profile.name.as_str())
                    .unwrap_or("未配置")
            )
        };
        let harness_icon = agent_harness_icon(self.profile.as_ref());
        agent_hover_tooltip(
            "agent-model-menu-tooltip",
            Anchor::BottomLeft,
            Button::new("agent-model-menu")
                .ghost()
                .compact()
                .h(px(22.))
                .min_w(px(64.))
                .flex_shrink_1()
                .px(px(4.))
                .rounded(px(6.))
                .accessibility_label("选择 Harness 与模型")
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .gap(px(3.))
                        .items_center()
                        .child(
                            harness_icon
                                .size(px(10.))
                                .flex_shrink_0()
                                .text_color(foreground.opacity(0.78)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .max_w(px(if compact { 72. } else { 108. }))
                                .truncate()
                                .text_size(px(9.5))
                                .font_semibold()
                                .text_color(foreground.opacity(0.86))
                                .child(label),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(8.))
                                .flex_shrink_0()
                                .text_color(muted.opacity(0.72)),
                        ),
                )
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let active_id = active_id.clone();
                    let mut menu = menu
                        .check_side(Side::Right)
                        .min_w(px(250.))
                        .label("Harness 与模型")
                        .separator();
                    let mut has_choice = false;
                    for profile in profiles
                        .profiles
                        .iter()
                        .filter(|profile| profile.supports_session())
                    {
                        has_choice = true;
                        let profile_id = profile.id.clone();
                        let model = profile
                            .model
                            .as_deref()
                            .map(str::trim)
                            .filter(|model| !model.is_empty())
                            .unwrap_or(profile.name.as_str());
                        let title = if profile.name.trim().is_empty() || profile.name == model {
                            model.to_string()
                        } else {
                            format!("{} · {}", profile.name, model)
                        };
                        let selected = active_id.as_deref() == Some(profile.id.as_str());
                        let harness_icon = agent_harness_icon(Some(profile));
                        let panel = panel.clone();
                        menu = menu.item(
                            PopupMenuItem::new(title)
                                .icon(harness_icon)
                                .checked(selected)
                                .on_click(move |_, _, cx| {
                                    let profile_id = profile_id.clone();
                                    panel.update(cx, |this, cx| {
                                        this.select_profile(profile_id, cx);
                                    });
                                }),
                        );
                    }

                    let missing_presets = ui_preferences::load_agent_presets()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|preset| {
                            !profiles.profiles.iter().any(|profile| {
                                profile.supports_session()
                                    && profile_matches_preset(profile, preset)
                            })
                        })
                        .collect::<Vec<_>>();
                    if !missing_presets.is_empty() {
                        if has_choice {
                            menu = menu.separator();
                        }
                        for preset in missing_presets {
                            let preset_id = preset.id.clone();
                            let harness_icon = agent_harness_icon_for_preset(&preset);
                            let panel = panel.clone();
                            menu = menu.item(
                                PopupMenuItem::new(format!("添加 {}", preset.name))
                                    .icon(harness_icon)
                                    .on_click(move |_, window, cx| {
                                        let preset_id = preset_id.clone();
                                        panel.update(cx, |this, cx| {
                                            this.add_agent_preset(&preset_id, window, cx);
                                        });
                                    }),
                            );
                        }
                    } else if !has_choice {
                        menu = menu.item(PopupMenuItem::new("未配置模型").disabled(true));
                    }

                    let settings_panel = panel.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new("Agent 设置…")
                            .icon(IconName::Settings)
                            .on_click(move |_, window, cx| {
                                settings_panel.update(cx, |this, cx| {
                                    this.open_settings(window, cx);
                                });
                            }),
                    );
                    menu
                }),
            tooltip,
        )
    }

    fn render_reasoning_menu(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let deep = self.thinking_enabled;
        let panel = cx.entity();
        let tooltip = if deep {
            "推理强度：深入 · 先充分分析，再给出结论"
        } else {
            "推理强度：标准 · 更快响应，适合明确的执行任务"
        };
        agent_hover_tooltip(
            "agent-reasoning-menu-tooltip",
            Anchor::BottomCenter,
            Button::new("agent-reasoning-menu")
                .ghost()
                .compact()
                .h(px(22.))
                .px(px(if compact { 3. } else { 4. }))
                .rounded(px(6.))
                .accessibility_label("推理强度")
                .child(
                    h_flex()
                        .gap(px(3.))
                        .items_center()
                        .child(
                            Icon::new(IconName::Brain)
                                .size(px(9.5))
                                .text_color(if deep {
                                    foreground.opacity(0.82)
                                } else {
                                    muted
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .font_semibold()
                                .text_color(if deep {
                                    foreground.opacity(0.82)
                                } else {
                                    muted
                                })
                                .child(if deep { "深入" } else { "标准" }),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(8.))
                                .text_color(muted.opacity(0.72)),
                        ),
                )
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let standard_panel = panel.clone();
                    let deep_panel = panel.clone();
                    menu.min_w(px(190.))
                        .label("推理强度")
                        .separator()
                        .item(
                            PopupMenuItem::new("标准")
                                .icon(IconName::Brain)
                                .checked(!deep)
                                .on_click(move |_, _, cx| {
                                    standard_panel.update(cx, |this, cx| {
                                        this.set_thinking_enabled(false, cx);
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new("深入")
                                .icon(IconName::Brain)
                                .checked(deep)
                                .on_click(move |_, _, cx| {
                                    deep_panel.update(cx, |this, cx| {
                                        this.set_thinking_enabled(true, cx);
                                    });
                                }),
                        )
                }),
            tooltip,
        )
    }

    fn render_access_menu(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let policy = self
            .profile
            .as_ref()
            .map(|profile| profile.permission)
            .unwrap_or(PermissionPolicy::ReadOnly);
        let (compact_title, icon) = match policy {
            PermissionPolicy::ReadOnly => ("只读", IconName::Lock),
            PermissionPolicy::ConfirmWrites => ("确认", IconName::Shield),
            PermissionPolicy::AgentManaged => ("完全", IconName::ShieldCheck),
        };
        let panel = cx.entity();
        let tooltip = format!("访问权限：{} · {}", policy.label(), policy.summary());
        agent_hover_tooltip(
            "agent-access-menu-tooltip",
            Anchor::BottomRight,
            Button::new("agent-access-menu")
                .ghost()
                .compact()
                .h(px(22.))
                .px(px(if compact { 4. } else { 6. }))
                .rounded_full()
                .bg(foreground.opacity(0.08))
                .border_1()
                .border_color(foreground.opacity(0.10))
                .accessibility_label("访问权限")
                .child(
                    h_flex()
                        .gap(px(3.))
                        .items_center()
                        .child(Icon::new(icon).size(px(9.)).text_color(
                            if policy == PermissionPolicy::ReadOnly {
                                muted
                            } else {
                                foreground.opacity(0.82)
                            },
                        ))
                        .child(
                            div()
                                .text_size(px(9.))
                                .font_semibold()
                                .text_color(if policy == PermissionPolicy::ReadOnly {
                                    muted
                                } else {
                                    foreground.opacity(0.82)
                                })
                                .child(compact_title),
                        )
                        .child(
                            Icon::new(IconName::ChevronDown)
                                .size(px(8.))
                                .text_color(muted.opacity(0.72)),
                        ),
                )
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, _, _| {
                    let mut menu = menu.min_w(px(240.)).label("访问权限").separator();
                    for (candidate, title, icon) in [
                        (PermissionPolicy::ReadOnly, "只读", IconName::Lock),
                        (
                            PermissionPolicy::ConfirmWrites,
                            "写入前确认",
                            IconName::Shield,
                        ),
                        (
                            PermissionPolicy::AgentManaged,
                            "完全访问",
                            IconName::ShieldCheck,
                        ),
                    ] {
                        let panel = panel.clone();
                        menu = menu.item(
                            PopupMenuItem::new(title)
                                .icon(icon)
                                .checked(policy == candidate)
                                .on_click(move |_, _, cx| {
                                    panel.update(cx, |this, cx| {
                                        this.select_permission_policy(candidate, cx);
                                    });
                                }),
                        );
                    }
                    menu.separator()
                        .label("由当前 Harness 与 Kite 安全策略共同决定")
                }),
            tooltip,
        )
    }

    fn render_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        inspector: bool,
    ) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let primary_foreground = cx.theme().primary_foreground;
        let danger = cx.theme().danger;
        let warning = cx.theme().warning;
        let active = self.is_running();
        let configured = self
            .profile
            .as_ref()
            .is_some_and(|profile| profile.supports_session());
        let ask_needs_selection = self.profile.as_ref().is_some_and(|profile| {
            matches!(&profile.working_directory, WorkingDirectoryPolicy::Ask)
        }) && self.context.as_ref().is_some_and(|context| {
            context.working_directory_status == AgentWorkingDirectoryStatus::NeedsSelection
        });
        let has_prompt = !self.prompt_input.read(cx).value().trim().is_empty();
        let can_send = configured && self.has_workspace_context() && !active && has_prompt;
        let can_retry = self.can_retry_prompt();
        let has_context_strip = self.context.as_ref().is_some_and(|context| {
            !(context.paths.len() == 1
                && self
                    .workspace_folder
                    .as_ref()
                    .is_some_and(|folder| folder == &context.paths[0].path))
        });
        let context_strip = has_context_strip.then(|| self.render_context_section(window, cx));
        let plus_button = composer_icon_button(
            "agent-append-context",
            IconName::Plus,
            "添加文件或文件夹到上下文",
            "添加文件或文件夹到上下文",
            None,
            muted,
            cx.listener(|this, _, window, cx| this.append_context(window, cx)),
        )
        .into_any_element();
        let model_menu = self.render_model_menu(cx, inspector);
        let reasoning_menu = self.render_reasoning_menu(cx, inspector);
        let access_menu = self.render_access_menu(cx, inspector);
        let mut toolbar = vec![plus_button, model_menu, reasoning_menu, access_menu];
        if self.current_profile_supports_fast_mode() {
            let fast_active = self.interaction_mode == AgentInteractionMode::Fast;
            toolbar.push(
                composer_icon_button(
                    "agent-mode-fast",
                    IconName::Bolt,
                    AgentInteractionMode::Fast.summary(),
                    AgentInteractionMode::Fast.title(),
                    fast_active.then_some(warning),
                    muted,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_interaction_mode(AgentInteractionMode::Fast, cx);
                    }),
                )
                .into_any_element(),
            );
        }
        let plan_active = self.interaction_mode == AgentInteractionMode::Plan;
        toolbar.push(
            composer_icon_button(
                "agent-mode-plan",
                IconName::ListChecks,
                AgentInteractionMode::Plan.summary(),
                AgentInteractionMode::Plan.title(),
                plan_active.then_some(primary),
                muted,
                cx.listener(|this, _, _, cx| {
                    this.toggle_interaction_mode(AgentInteractionMode::Plan, cx);
                }),
            )
            .into_any_element(),
        );
        toolbar.push(
            composer_icon_button(
                "agent-search-toggle",
                IconName::Search,
                if self.search_enabled {
                    "关闭搜索能力"
                } else {
                    "开启搜索能力"
                },
                "搜索能力",
                self.search_enabled.then_some(primary),
                muted,
                cx.listener(|this, _, _, cx| {
                    let enabled = !this.search_enabled;
                    this.set_search_enabled(enabled, cx);
                }),
            )
            .into_any_element(),
        );
        if ask_needs_selection {
            toolbar.push(
                Button::new("agent-choose-working-directory")
                    .ghost()
                    .compact()
                    .h(px(22.))
                    .px(px(6.))
                    .rounded(px(7.))
                    .gap(px(3.))
                    .tooltip("选择 Agent 工作目录")
                    .accessibility_label("选择目录")
                    .child(
                        h_flex()
                            .gap(px(3.))
                            .items_center()
                            .child(Icon::new(IconName::Folder).size(px(10.)).text_color(muted))
                            .child(div().text_size(px(9.)).font_semibold().child("选择目录")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.choose_working_directory(None, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        if can_retry {
            toolbar.push(
                composer_icon_button(
                    "agent-retry",
                    IconName::RotateCcw,
                    "重试上一条提示",
                    "重试",
                    None,
                    muted,
                    cx.listener(|this, _, window, cx| this.retry_prompt(window, cx)),
                )
                .into_any_element(),
            );
        }
        let send_control = if active {
            Button::new("agent-stop")
                .ghost()
                .compact()
                .size(px(24.))
                .min_w(px(24.))
                .p_0()
                .rounded_full()
                .bg(danger.opacity(0.12))
                .tooltip("停止生成")
                .accessibility_label("停止生成")
                .child(
                    Icon::new(IconName::CircleStop)
                        .size(px(11.))
                        .text_color(danger),
                )
                .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                .into_any_element()
        } else {
            Button::new("agent-send")
                .ghost()
                .compact()
                .size(px(24.))
                .min_w(px(24.))
                .p_0()
                .rounded_full()
                .bg(if can_send {
                    primary
                } else {
                    foreground.opacity(0.07)
                })
                .tooltip("发送")
                .accessibility_label("发送")
                .disabled(!can_send)
                .child(
                    Icon::new(IconName::ArrowUp)
                        .size(px(11.))
                        .text_color(if can_send { primary_foreground } else { muted }),
                )
                .on_click(cx.listener(|this, _, window, cx| this.send_prompt(window, cx)))
                .into_any_element()
        };
        let composer_card = v_flex()
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(foreground.opacity(0.075))
            .bg(foreground.opacity(0.035))
            .child(
                div()
                    .w_full()
                    .px(px(3.))
                    .pt(px(2.))
                    .pb(px(2.))
                    .key_context("AgentPrompt")
                    .on_action(cx.listener(|_, _: &AgentPromptFocusNext, window, cx| {
                        window.focus_next(cx);
                    }))
                    .on_action(cx.listener(|_, _: &AgentPromptFocusPrev, window, cx| {
                        window.focus_prev(cx);
                    }))
                    .child(
                        Textarea::new(&self.prompt_input)
                            .xsmall()
                            .h(px(if inspector { 58. } else { 76. }))
                            .w_full()
                            .appearance(false)
                            .bordered(false)
                            .accessibility_id("agent-prompt-input")
                            .aria_label("Agent 问题或指令"),
                    ),
            )
            .child(div().h(px(0.5)).w_full().bg(foreground.opacity(0.055)))
            .child(
                h_flex()
                    .h(px(31.))
                    .w_full()
                    .px(px(3.))
                    .gap(px(if inspector { 1. } else { 1.5 }))
                    .items_center()
                    .children(toolbar)
                    .child(div().flex_1())
                    .child(send_control),
            );
        v_flex()
            .id("agent-prompt")
            .w_full()
            .gap(px(6.))
            .when(inspector, |this| this.px(px(10.)).pt(px(8.)).pb(px(7.)))
            .when(!inspector, |this| {
                this.px(px(24.))
                    .pt(px(8.))
                    .pb(px(9.))
                    .bg(cx.theme().title_bar.opacity(0.96))
            })
            .border_t(px(0.5))
            .border_color(foreground.opacity(0.07))
            .when_some(context_strip, |this, strip| this.child(strip))
            .child(composer_card)
            .when(!inspector, |this| this.child(self.render_status(cx, false)))
            .into_any_element()
    }

    fn render_empty(&mut self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(20.))
            .py(px(34.))
            .child(
                Icon::new(IconName::Sparkles)
                    .size(px(21.))
                    .text_color(cx.theme().primary),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_semibold()
                    .child("选择文件夹开始"),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(cx.theme().muted_foreground)
                    .text_center()
                    .child("Agent 会根据所选文件夹建立独立会话。"),
            )
            .into_any_element()
    }

    fn render_chat_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        inspector: bool,
    ) -> AnyElement {
        let transcript = if self.has_workspace_context() {
            self.render_output(cx)
        } else {
            self.render_empty(cx)
        };
        let permissions = self.render_permissions(cx);
        let composer = self.render_composer(window, cx, inspector);
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("agent-transcript-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.output_scroll)
                    .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                        let delta = event.delta.pixel_delta(window.line_height());
                        if delta.y.as_f32() > 0.0 {
                            this.auto_follow_output = false;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .when(inspector, |this| this.px(px(10.)).py(px(12.)))
                    .when(!inspector, |this| this.p(px(16.)))
                    .child(
                        v_flex()
                            .w_full()
                            .gap_4()
                            .child(transcript)
                            .child(permissions),
                    ),
            )
            .child(composer)
            .into_any_element()
    }

    fn render_inspector_scope_strip(&self, cx: &App) -> AnyElement {
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;
        let has_workspace = self.has_workspace_context();
        let folder_name: SharedString = self
            .workspace_folder_name()
            .unwrap_or_else(|| "选择目录开始".to_string())
            .into();
        let running = matches!(
            self.phase,
            AgentSessionPhase::Loading | AgentSessionPhase::Running
        );
        let live_messages = if running {
            usize::from(!self.sent_prompt.trim().is_empty())
                + usize::from(!self.snapshot.output.trim().is_empty())
        } else {
            0
        };
        let message_count = self.history.len() + live_messages;
        let status_color = if self.phase == AgentSessionPhase::Error {
            cx.theme().danger
        } else if matches!(
            self.phase,
            AgentSessionPhase::Loading | AgentSessionPhase::Running
        ) {
            primary
        } else {
            muted.opacity(0.55)
        };
        h_flex()
            .h(px(29.))
            .w_full()
            .px(px(10.))
            .gap(px(6.))
            .items_center()
            .child(
                Icon::new(crate::table::FileIconKind::Folder)
                    .size(px(10.))
                    .text_color(primary),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(10.5))
                    .font_semibold()
                    .text_color(foreground)
                    .child(folder_name),
            )
            .when(has_workspace && message_count > 0, |this| {
                this.child(
                    div()
                        .text_size(px(9.5))
                        .font_medium()
                        .text_color(muted.opacity(0.68))
                        .child(format!("{message_count} 条")),
                )
            })
            .child(div().size(px(5.)).rounded_full().bg(status_color))
            .into_any_element()
    }

    pub(crate) fn render_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope_strip = self.render_inspector_scope_strip(cx);
        let divider = div().h(px(0.5)).w_full().bg(cx.theme().border);
        let body = self.render_chat_body(window, cx, true);
        v_flex()
            .id("agent-panel-inspector")
            .size_full()
            .overflow_hidden()
            .child(scope_strip)
            .child(divider)
            .child(body)
            .into_any_element()
    }
}

impl Render for AgentPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_chat_body(window, cx, false);
        v_flex()
            .id("agent-panel")
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().title_bar)
            .child(self.render_header(cx))
            .child(body)
    }
}

fn composer_icon_button<F>(
    id: &'static str,
    icon: IconName,
    tooltip: &'static str,
    accessibility_label: &'static str,
    active_color: Option<Hsla>,
    muted: Hsla,
    on_click: F,
) -> AnyElement
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let active = active_color.is_some();
    let tooltip_anchor = if id == "agent-append-context" {
        Anchor::BottomLeft
    } else {
        Anchor::BottomRight
    };
    let button = Button::new(id)
        .ghost()
        .compact()
        .size(px(22.))
        .min_w(px(22.))
        .p_0()
        .rounded(px(7.))
        .when_some(active_color, |this, color| this.bg(color.opacity(0.14)))
        .accessibility_label(accessibility_label)
        .toggled(active)
        .child(
            Icon::new(icon)
                .size(px(11.))
                .text_color(active_color.unwrap_or(muted)),
        )
        .on_click(on_click);
    agent_hover_tooltip(
        SharedString::from(format!("{id}-tooltip")),
        tooltip_anchor,
        button,
        tooltip,
    )
}

/// Compact, anchored help text using the shared popover material and wrapping
/// so long Agent explanations stay inside the composer/inspector frame.
fn agent_hover_tooltip<E>(
    id: impl Into<ElementId>,
    anchor: Anchor,
    content: E,
    text: impl Into<SharedString>,
) -> AnyElement
where
    E: IntoElement + 'static,
{
    let text = text.into();
    HoverCard::new(id)
        .anchor(anchor)
        .open_delay(Duration::from_millis(500))
        .close_delay(Duration::from_millis(200))
        .trigger(content)
        .content(move |_, _, _| {
            div()
                .max_w(px(204.))
                .whitespace_normal()
                .line_height(relative(1.35))
                .child(text.clone())
        })
        .max_w(px(220.))
        .px(px(8.))
        .py(px(4.))
        .text_sm()
        .into_any_element()
}

const CODEX_AGENT_ICON: &[u8] = include_bytes!("../assets/agent-icons/codex.svg");
const CLAUDE_CODE_AGENT_ICON: &[u8] = include_bytes!("../assets/agent-icons/claude-code.svg");

/// Matches `KiteAgentHarnessIcon` in the SwiftUI app: exact monochrome provider
/// marks for Codex and Claude Code, with the SF Symbol-equivalent CPU glyph as
/// the generic ACP fallback.
fn agent_harness_icon_for_kind(kind: AgentHarnessKind) -> Icon {
    match kind {
        AgentHarnessKind::Codex => Icon::default().data(CODEX_AGENT_ICON),
        AgentHarnessKind::ClaudeCode => Icon::default().data(CLAUDE_CODE_AGENT_ICON),
        AgentHarnessKind::Generic => Icon::new(IconName::Cpu),
    }
}

fn agent_harness_icon(profile: Option<&AgentProfile>) -> Icon {
    agent_harness_icon_for_kind(AgentHarnessKind::from_profile(profile))
}

fn agent_harness_icon_for_preset(preset: &AgentPreset) -> Icon {
    agent_harness_icon_for_kind(AgentHarnessKind::from_identity(&format!(
        "{} {}",
        preset.id, preset.name
    )))
}

fn profile_matches_preset(profile: &AgentProfile, preset: &AgentPreset) -> bool {
    if profile.id.eq_ignore_ascii_case(&preset.id)
        || profile.name.eq_ignore_ascii_case(&preset.name)
    {
        return true;
    }
    let preset_exe = Path::new(&preset.executable)
        .file_name()
        .and_then(|value| value.to_str());
    let profile_exe = profile
        .executable
        .as_deref()
        .map(Path::new)
        .and_then(Path::file_name)
        .and_then(|value| value.to_str());
    matches!(
        (preset_exe, profile_exe),
        (Some(preset_exe), Some(profile_exe)) if preset_exe.eq_ignore_ascii_case(profile_exe)
    )
}

fn profile_supports_fast_mode(profile: &AgentProfile) -> bool {
    AgentHarnessKind::from_profile(Some(profile)).supports_fast_mode()
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::{AgentHarnessKind, profile_matches_preset};

    #[test]
    fn builtin_presets_map_to_official_harness_identity() {
        let presets = super::ui_preferences::load_agent_presets().expect("built-in presets");
        let claude = presets
            .iter()
            .find(|preset| preset.id == "claude-code-acp")
            .expect("Claude Code preset");
        let codex = presets
            .iter()
            .find(|preset| preset.id == "codex-acp")
            .expect("Codex preset");
        assert_eq!(
            AgentHarnessKind::from_identity(&format!("{} {}", claude.id, claude.name)),
            AgentHarnessKind::ClaudeCode
        );
        assert_eq!(
            AgentHarnessKind::from_identity(&format!("{} {}", codex.id, codex.name)),
            AgentHarnessKind::Codex
        );
        let profile =
            super::ui_preferences::agent_profile_from_preset("codex-acp").expect("Codex profile");
        assert!(profile.supports_session());
        assert!(profile_matches_preset(&profile, codex));
        assert!(
            super::ui_preferences::agent_profile_from_preset("claude-code-acp")
                .is_ok_and(|profile| profile.supports_session())
        );
    }

    #[test]
    fn harness_identity_matches_swiftui_precedence() {
        assert_eq!(
            AgentHarnessKind::from_identity("Claude Code"),
            AgentHarnessKind::ClaudeCode
        );
        assert_eq!(
            AgentHarnessKind::from_identity("codex-acp"),
            AgentHarnessKind::Codex
        );
        assert_eq!(
            AgentHarnessKind::from_identity("claude-wrapper codex"),
            AgentHarnessKind::ClaudeCode
        );
        assert_eq!(
            AgentHarnessKind::from_identity("custom-acp"),
            AgentHarnessKind::Generic
        );
    }
}
