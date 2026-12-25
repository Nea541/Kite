use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use kite_core::context_menu_model::{
    ContainerSnapshot, ContextCapabilities, ContextPlatform, ContextPolicy, ContextSnapshot,
    ContextSurface, ContextTarget, MenuEntryPlan, MenuPlan, OpenWithCatalog, ResolvedAction,
    TargetKind, TargetSet, compose_menu_with_fallback,
};

use crate::actions::{ContextMenuAction, ContextMenuActionPayload, ContextMenuCommand};
use crate::windows_capability_ui::{
    self as ui_preferences, HostPlatform, ToolCatalog, VcsMenuSnapshot, host_platform,
    load_vcs_menu_snapshot,
};

#[cfg(target_os = "windows")]
pub(crate) mod open_with_windows;
#[cfg(not(target_os = "windows"))]
mod preview;
#[cfg(target_os = "windows")]
pub(crate) mod tool_registry_windows;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub(crate) use open_with_windows as open_with;
#[cfg(not(target_os = "windows"))]
pub(crate) use preview::open_with;
#[cfg(not(target_os = "windows"))]
pub(crate) use preview::{request_open_with_dialog, request_system_menu, show_properties};
#[cfg(target_os = "windows")]
pub(crate) use windows::{request_open_with_dialog, request_system_menu, show_properties};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContextMenuPolicy {
    pub platform: HostPlatform,
    pub compact: bool,
    pub hide_unavailable: bool,
}

impl ContextMenuPolicy {
    pub(crate) const fn current() -> Self {
        Self::for_platform(host_platform())
    }

    pub(crate) const fn for_platform(platform: HostPlatform) -> Self {
        Self {
            platform,
            compact: true,
            hide_unavailable: true,
        }
    }

    fn core_policy(self) -> ContextPolicy {
        ContextPolicy {
            compact: self.compact,
            hide_unavailable: self.hide_unavailable,
            confirm_high_risk: true,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ContextMenuCapabilities {
    pub loading: bool,
    pub can_paste: bool,
    pub git_available: bool,
    pub svn_available: bool,
    pub supports_create: bool,
    pub supports_transfer_ops: bool,
    pub supports_cut: bool,
    pub supports_rename: bool,
    pub supports_delete: bool,
    pub supports_favorite: bool,
    pub supports_properties: bool,
    pub supports_reveal: bool,
    pub supports_share: bool,
    pub is_shell_namespace: bool,
}

impl ContextMenuCapabilities {
    pub(crate) fn for_path(
        path: &Path,
        loading: bool,
        can_paste: bool,
        git_available: bool,
        svn_available: bool,
    ) -> Self {
        let is_shell_namespace = crate::shell_fs::is_shell_namespace_path(path);
        let shell = is_shell_namespace.then(|| crate::shell_fs::capability_snapshot(path));
        let mut can_paste = can_paste;
        let (
            supports_create,
            supports_transfer_ops,
            supports_cut,
            supports_rename,
            supports_delete,
            supports_properties,
            supports_reveal,
            supports_share,
        ) = if let Some(shell) = shell {
            can_paste = shell.can_paste;
            (
                shell.can_create,
                shell.can_copy || shell.can_paste,
                shell.can_move,
                shell.can_rename,
                shell.can_delete,
                shell.can_properties,
                false,
                false,
            )
        } else {
            let can_change = path.parent().is_some();
            (
                true, true, can_change, can_change, can_change, true, true, false,
            )
        };
        Self {
            loading,
            can_paste,
            git_available,
            svn_available,
            supports_create,
            supports_transfer_ops,
            supports_cut,
            supports_rename,
            supports_delete,
            supports_favorite: !is_shell_namespace,
            supports_properties,
            supports_reveal,
            supports_share,
            is_shell_namespace,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ContextMenuTarget {
    pub path: PathBuf,
    pub paths: Vec<PathBuf>,
    pub working_directory: PathBuf,
    pub title: String,
    pub is_dir: bool,
    pub loading: bool,
    pub can_paste: bool,
    pub git_available: bool,
    pub svn_available: bool,
    pub supports_create: bool,
    pub supports_transfer_ops: bool,
    pub supports_cut: bool,
    pub supports_rename: bool,
    pub supports_delete: bool,
    pub supports_favorite: bool,
    pub supports_properties: bool,
    pub supports_reveal: bool,
    pub supports_share: bool,
    pub is_shell_namespace: bool,
    pub agent_available: bool,
    pub container_is_primary_target: bool,
    pub surface: ContextSurface,
    pub is_favorite: bool,
}

impl ContextMenuTarget {
    pub(crate) fn directory(
        path: PathBuf,
        title: String,
        capabilities: ContextMenuCapabilities,
    ) -> Self {
        Self {
            working_directory: path.clone(),
            path: path.clone(),
            paths: Vec::new(),
            title,
            is_dir: true,
            loading: capabilities.loading,
            can_paste: capabilities.can_paste,
            git_available: capabilities.git_available,
            svn_available: capabilities.svn_available,
            supports_create: capabilities.supports_create,
            supports_transfer_ops: capabilities.supports_transfer_ops,
            supports_cut: capabilities.supports_cut,
            supports_rename: capabilities.supports_rename,
            supports_delete: capabilities.supports_delete,
            supports_favorite: capabilities.supports_favorite,
            supports_properties: capabilities.supports_properties,
            supports_reveal: capabilities.supports_reveal,
            supports_share: capabilities.supports_share,
            is_shell_namespace: capabilities.is_shell_namespace,
            agent_available: false,
            container_is_primary_target: true,
            surface: ContextSurface::Background,
            is_favorite: false,
        }
    }

    pub(crate) fn entry(
        path: PathBuf,
        title: String,
        is_dir: bool,
        working_directory: PathBuf,
        capabilities: ContextMenuCapabilities,
    ) -> Self {
        Self {
            path: path.clone(),
            paths: vec![path],
            working_directory,
            title,
            is_dir,
            loading: capabilities.loading,
            can_paste: capabilities.can_paste,
            git_available: capabilities.git_available,
            svn_available: capabilities.svn_available,
            supports_create: capabilities.supports_create,
            supports_transfer_ops: capabilities.supports_transfer_ops,
            supports_cut: capabilities.supports_cut,
            supports_rename: capabilities.supports_rename,
            supports_delete: capabilities.supports_delete,
            supports_favorite: capabilities.supports_favorite,
            supports_properties: capabilities.supports_properties,
            supports_reveal: capabilities.supports_reveal,
            supports_share: capabilities.supports_share,
            is_shell_namespace: capabilities.is_shell_namespace,
            agent_available: false,
            container_is_primary_target: false,
            surface: ContextSurface::BrowserList,
            is_favorite: false,
        }
    }

    pub(crate) fn with_surface(mut self, surface: ContextSurface) -> Self {
        self.surface = surface;
        self
    }

    pub(crate) fn with_favorite(mut self, is_favorite: bool) -> Self {
        self.is_favorite = is_favorite;
        self
    }

    pub(crate) fn with_agent_available(mut self, available: bool) -> Self {
        self.agent_available = available;
        self
    }

    pub(crate) fn with_paths(mut self, paths: Vec<PathBuf>) -> Self {
        if !paths.is_empty() {
            self.paths = paths;
        }
        self
    }

    fn action(
        &self,
        plan_action: &ResolvedAction,
        target_kinds: &[String],
    ) -> Option<ContextMenuAction> {
        let command = ContextMenuCommand::from_action_id(
            &plan_action.action_id,
            plan_action.variant_key.as_deref(),
        )?;
        let paths = plan_action
            .targets
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let payload = match &plan_action.payload {
            kite_core::context_menu_model::ActionPayload::Application { application_id } => {
                ContextMenuActionPayload::Application(application_id.clone())
            }
            kite_core::context_menu_model::ActionPayload::Tool { tool_id } => {
                ContextMenuActionPayload::Tool(tool_id.clone())
            }
            kite_core::context_menu_model::ActionPayload::Vcs {
                repository_root,
                tool,
                state_revision,
            } => ContextMenuActionPayload::Vcs {
                repository_root: repository_root.clone(),
                tool: tool.clone(),
                state_revision: state_revision.clone(),
            },
            _ => ContextMenuActionPayload::None,
        };
        Some(ContextMenuAction {
            target: paths.first().cloned().unwrap_or_else(|| self.path.clone()),
            paths,
            working_directory: self.working_directory.clone(),
            command,
            action_id: plan_action.action_id.clone(),
            variant_key: plan_action.variant_key.clone(),
            target_kinds: target_kinds.to_vec(),
            payload,
        })
    }

    fn context_snapshot(&self, policy: ContextMenuPolicy) -> ContextSnapshot {
        let paths = self.paths.clone();
        let targets = paths
            .iter()
            .map(|path| self.context_target(path))
            .collect::<Vec<_>>();
        let primary = targets
            .iter()
            .find(|target| target.path == self.path.display().to_string())
            .or_else(|| targets.first())
            .map(|target| target.id.clone());
        let mut target_set = TargetSet::new(
            primary,
            targets,
            self.working_directory.display().to_string(),
        );
        target_set.selection_relation = if paths.len() > 1 {
            kite_core::context_menu_model::SelectionRelation::ClickedInSelection
        } else {
            kite_core::context_menu_model::SelectionRelation::None
        };
        let mut container = ContainerSnapshot::for_path(
            self.working_directory.display().to_string(),
            self.container_is_primary_target,
        )
        .with_kind(if self.is_shell_namespace {
            TargetKind::DeviceContainer
        } else {
            TargetKind::Directory
        });
        container.writable = self.supports_create;
        let open_with =
            if cfg!(target_os = "windows") && paths.len() == 1 && !self.is_shell_namespace {
                #[cfg(target_os = "windows")]
                {
                    open_with_windows::catalog(&paths[0])
                }
                #[cfg(not(target_os = "windows"))]
                {
                    unreachable!("Windows-only Open With catalog branch")
                }
            } else {
                OpenWithCatalog::default()
            };
        let tool_catalog = if self.is_shell_namespace {
            ToolCatalog::default()
        } else {
            tool_catalog(self)
        };
        let vcs_menu = if self.is_shell_namespace {
            VcsMenuSnapshot::default()
        } else {
            let vcs_paths = if paths.is_empty() {
                vec![self.working_directory.clone()]
            } else {
                paths.clone()
            };
            load_vcs_menu_snapshot(&vcs_paths, &self.working_directory)
        };
        let primary_path = paths.first().unwrap_or(&self.path);
        let mindmap_available = paths.len() == 1
            && !self.is_shell_namespace
            && !self.is_dir
            && is_xmind_path(primary_path);
        let mindmap_import_available = paths.len() == 1
            && !self.is_shell_namespace
            && !self.is_dir
            && is_supported_mindmap_import_path(primary_path);
        let (platform, snapshot_prefix) = if cfg!(target_os = "windows") {
            (ContextPlatform::Windows, "windows")
        } else {
            (ContextPlatform::MacOs, "macos")
        };
        ContextSnapshot {
            schema_version: kite_core::context_menu_model::CONTEXT_MENU_SCHEMA_VERSION,
            snapshot_id: format!("{snapshot_prefix}-context-menu:{}", self.path.display()),
            platform,
            surface: self.surface,
            target_set,
            container,
            capabilities: ContextCapabilities {
                loading: self.loading,
                can_paste: self.can_paste,
                can_create: self.supports_create && self.container_is_primary_target,
                supports_transfer_ops: self.supports_transfer_ops,
                supports_cut: self.supports_cut,
                supports_rename: self.supports_rename,
                supports_delete: self.supports_delete,
                supports_favorite: self.supports_favorite,
                is_favorite: self.is_favorite,
                git_available: self.git_available || vcs_menu.git_available,
                svn_available: self.svn_available || vcs_menu.svn_available,
                agent_available: self.agent_available,
                quick_look_available: false,
                reveal_available: self.supports_reveal,
                share_available: self.supports_share,
                properties_available: self.supports_properties,
                text_editor_available: false,
                mindmap_available,
                mindmap_import_available,
                is_shell_namespace: self.is_shell_namespace,
                native_plane_available: true,
            },
            open_with,
            tool_catalog,
            tool_policy: tool_policy(),
            vcs_menu,
            policy: policy.core_policy(),
        }
    }

    fn context_target(&self, path: &Path) -> ContextTarget {
        let kind = if self.is_shell_namespace {
            if self.path == path && self.is_dir || crate::shell_fs::is_directory(path) {
                TargetKind::DeviceContainer
            } else {
                TargetKind::DeviceItem
            }
        } else if ui_preferences::archive_supported_path(path) {
            TargetKind::Archive
        } else if path.is_dir() || (path == self.path && self.is_dir) {
            TargetKind::Directory
        } else {
            TargetKind::File
        };
        let display_name = if path == self.path {
            self.title.clone()
        } else {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        };
        let mut target = ContextTarget::new(path.display().to_string(), display_name, kind);
        target.exists = if self.is_shell_namespace {
            crate::shell_fs::exists(path)
        } else {
            path.exists()
        };
        target.readable = if self.is_shell_namespace {
            crate::shell_fs::is_readable(path)
        } else {
            path.is_dir() || std::fs::File::open(path).is_ok()
        };
        target.writable = if self.is_shell_namespace {
            kind == TargetKind::DeviceContainer
        } else {
            self.supports_create || self.supports_rename || self.supports_delete
        };
        target
    }
}

fn is_xmind_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xmind"))
}

fn is_supported_mindmap_import_path(path: &Path) -> bool {
    ui_preferences::mindmap_import_supported_path(path)
}

fn build_plan(target: &ContextMenuTarget, policy: ContextMenuPolicy) -> MenuPlan {
    compose_menu_with_fallback(&target.context_snapshot(policy))
}

fn popup_icon(icon_key: &str) -> Option<IconName> {
    Some(match icon_key {
        "refresh" => IconName::RotateCw,
        "open" | "reveal" => IconName::FolderOpen,
        "open-with" | "open-in" | "compare-with" => IconName::AppWindow,
        "quick-look" => IconName::Eye,
        "copy" => IconName::Copy,
        "cut" => IconName::Scissors,
        "copy-to" => IconName::FolderInput,
        "copy-path" => IconName::Link,
        "paste" => IconName::ClipboardPaste,
        "new-folder" => IconName::FolderPlus,
        "new-file" => IconName::FilePlus,
        "favorite" => IconName::StarPlus,
        "rename" => IconName::Pencil,
        "trash" => IconName::Trash,
        "archive" | "extract" => IconName::FileArchive,
        "agent" => IconName::Sparkles,
        "vcs" => IconName::GitBranch,
        "system" | "properties" => IconName::Info,
        "share" => IconName::Share2,
        "editor" => IconName::FileText,
        "mindmap" => IconName::Network,
        "file-actions" => IconName::FolderCog,
        "settings" => IconName::Settings,
        _ => return None,
    })
}

fn gpui_action_visible(action: &ResolvedAction) -> bool {
    action.enabled
        && !matches!(
            action.action_id.as_str(),
            "system.native-menu" | "agent.configure"
        )
}

fn gpui_submenu_is_flattened(submenu_id: &str) -> bool {
    matches!(submenu_id, "file-actions" | "system")
}

fn gpui_submenu_has_visible_actions(submenu: &kite_core::context_menu_model::SubmenuPlan) -> bool {
    submenu
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .any(gpui_action_visible)
}

#[derive(Clone, Debug)]
enum GpuiMenuEntry {
    Action(ResolvedAction),
    Submenu(kite_core::context_menu_model::SubmenuPlan),
}

fn gpui_menu_groups(plan: &MenuPlan) -> Vec<Vec<GpuiMenuEntry>> {
    let mut groups = Vec::new();
    for group in &plan.groups {
        let mut current = Vec::new();
        for entry in &group.entries {
            match entry {
                MenuEntryPlan::Action(action) if gpui_action_visible(action) => {
                    current.push(GpuiMenuEntry::Action(action.clone()));
                }
                MenuEntryPlan::Action(_) => {}
                MenuEntryPlan::Submenu(entry_submenu) => {
                    let Some(submenu) = plan.find_submenu(&entry_submenu.id) else {
                        continue;
                    };
                    if gpui_submenu_is_flattened(&submenu.id) {
                        let mut previous_root_group = None;
                        for action in submenu
                            .sections
                            .iter()
                            .flat_map(|section| &section.entries)
                            .filter(|action| gpui_action_visible(action))
                        {
                            if previous_root_group
                                .is_some_and(|root_group| root_group != action.root_group)
                                && !current.is_empty()
                            {
                                groups.push(std::mem::take(&mut current));
                            }
                            previous_root_group = Some(action.root_group);
                            current.push(GpuiMenuEntry::Action(action.clone()));
                        }
                    } else if gpui_submenu_has_visible_actions(submenu) {
                        current.push(GpuiMenuEntry::Submenu(submenu.clone()));
                    }
                }
            }
        }
        if !current.is_empty() {
            groups.push(current);
        }
    }
    groups
}

fn append_action(
    mut menu: PopupMenu,
    action: &ResolvedAction,
    target_kinds: &[String],
    target: &ContextMenuTarget,
    _window: &mut Window,
    _cx: &mut App,
) -> PopupMenu {
    let Some(dispatched) = target.action(action, target_kinds) else {
        return menu;
    };
    let mut item = PopupMenuItem::new(action.label.clone())
        .disabled(!action.enabled)
        .action(Box::new(dispatched));
    if let Some(icon) = popup_icon(&action.icon_key) {
        item = item.icon(icon);
    }
    menu = menu.item(item);
    menu
}

fn append_sections(
    mut menu: PopupMenu,
    sections: &[kite_core::context_menu_model::MenuSectionPlan],
    target_kinds: &[String],
    target: &ContextMenuTarget,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let mut wrote_section = false;
    for section in sections {
        let actions = section
            .entries
            .iter()
            .filter(|action| gpui_action_visible(action))
            .collect::<Vec<_>>();
        if actions.is_empty() {
            continue;
        }
        if wrote_section {
            menu = menu.separator();
        }
        for action in actions {
            menu = append_action(menu, action, target_kinds, target, window, cx);
        }
        wrote_section = true;
    }
    menu
}

fn append_plan(
    mut menu: PopupMenu,
    plan: &MenuPlan,
    target: &ContextMenuTarget,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let target_kinds = plan.target_kinds.clone();
    for (group_index, group) in gpui_menu_groups(plan).iter().enumerate() {
        if group_index > 0 {
            menu = menu.separator();
        }
        for entry in group {
            match entry {
                GpuiMenuEntry::Action(action) => {
                    menu = append_action(menu, action, &target_kinds, target, window, cx);
                }
                GpuiMenuEntry::Submenu(submenu) => {
                    let submenu_clone = submenu.clone();
                    let target = target.clone();
                    let target_kinds = target_kinds.clone();
                    let popup = PopupMenu::build(window, cx, move |menu, window, cx| {
                        append_sections(
                            menu,
                            &submenu_clone.sections,
                            &target_kinds,
                            &target,
                            window,
                            cx,
                        )
                    });
                    let mut item = PopupMenuItem::submenu(submenu.label.clone(), popup);
                    if let Some(icon) = popup_icon(&submenu.icon_key) {
                        item = item.icon(icon);
                    }
                    menu = menu.item(item);
                }
            }
        }
    }
    menu
}

fn tool_catalog(target: &ContextMenuTarget) -> ToolCatalog {
    #[cfg(target_os = "windows")]
    {
        tool_registry_windows::catalog(target)
    }
    #[cfg(not(target_os = "windows"))]
    {
        preview::tool_registry::catalog(target)
    }
}

fn tool_policy() -> ui_preferences::ToolPolicy {
    #[cfg(target_os = "windows")]
    {
        tool_registry_windows::policy()
    }
    #[cfg(not(target_os = "windows"))]
    {
        preview::tool_registry::policy()
    }
}

pub(crate) fn refresh_tool_catalog() {
    #[cfg(target_os = "windows")]
    tool_registry_windows::refresh();
    #[cfg(not(target_os = "windows"))]
    preview::tool_registry::refresh();
}

pub(crate) fn launch_tool(
    tool_id: &str,
    role: ui_preferences::ToolRole,
    paths: &[PathBuf],
    working_directory: &Path,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        tool_registry_windows::launch(tool_id, role, paths, working_directory)
    }
    #[cfg(not(target_os = "windows"))]
    {
        preview::tool_registry::launch(tool_id, role, paths, working_directory)
    }
}

pub(crate) fn render_context_menu(
    menu: PopupMenu,
    target: &ContextMenuTarget,
    _action_context: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> PopupMenu {
    let policy = ContextMenuPolicy::current();
    let plan = build_plan(target, policy);
    let mut menu = menu;
    if !gpui_menu_groups(&plan).is_empty() {
        menu = append_plan(menu, &plan, target, window, cx);
    } else if let Some(native) = plan
        .groups
        .iter()
        .flat_map(|group| &group.entries)
        .find_map(|entry| match entry {
            MenuEntryPlan::Action(action) if action.action_id == "system.native-menu" => {
                Some(action)
            }
            _ => None,
        })
    {
        let target_kinds = plan.target_kinds.clone();
        menu = append_action(menu, native, &target_kinds, target, window, cx);
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;
    use kite_core::context_menu_model::{
        ActionEffect, ActionOwner, ActionPayload, ActionPlane, ActionRisk, ActionScope,
        Confirmation, Feedback, MenuGroupPlan, MenuSection, MenuSectionPlan, RootGroup,
        SubmenuPlan, TargetCardinality, TargetRule,
    };

    fn action(action_id: &str, root_group: RootGroup, order: u16) -> ResolvedAction {
        ResolvedAction {
            action_id: action_id.to_string(),
            variant_key: None,
            label: action_id.to_string(),
            icon_key: "open".to_string(),
            scope: ActionScope::Entity,
            plane: ActionPlane::KiteSemantic,
            owner: ActionOwner::Kite,
            effect: ActionEffect::Read,
            risk: ActionRisk::None,
            target_rule: TargetRule {
                kinds: Vec::new(),
                cardinality: TargetCardinality::Any,
                container_required: false,
                container_fallback: false,
            },
            confirmation: Confirmation::None,
            requires_confirmation: false,
            feedback: Feedback::None,
            root_group,
            section: MenuSection::Primary,
            order,
            targets: Vec::new(),
            enabled: true,
            disabled_reason_code: None,
            disabled_reason: None,
            payload: ActionPayload::None,
        }
    }

    fn submenu(id: &str, label: &str, actions: Vec<ResolvedAction>) -> SubmenuPlan {
        SubmenuPlan {
            id: id.to_string(),
            label: label.to_string(),
            icon_key: id.to_string(),
            order: 0,
            sections: vec![MenuSectionPlan {
                id: "primary".to_string(),
                entries: actions,
            }],
        }
    }

    fn group(id: &str, entries: Vec<MenuEntryPlan>) -> MenuGroupPlan {
        MenuGroupPlan {
            id: id.to_string(),
            entries,
        }
    }

    #[test]
    fn gpui_menu_flattens_common_actions_and_drops_redundant_entries() {
        let file_actions = submenu(
            "file-actions",
            "文件操作",
            vec![
                action("clipboard.paste", RootGroup::Transfer, 30),
                action("file.new-folder", RootGroup::CreateAndOrganize, 50),
            ],
        );
        let system = submenu(
            "system",
            "系统",
            vec![
                action("system.reveal", RootGroup::System, 0),
                action("system.properties", RootGroup::System, 20),
            ],
        );
        let plan = MenuPlan {
            schema_version: 1,
            snapshot_id: "test".to_string(),
            title: "s2包体".to_string(),
            target_kinds: vec!["directory".to_string()],
            groups: vec![
                group(
                    "G00",
                    vec![MenuEntryPlan::Action(action(
                        "navigation.refresh",
                        RootGroup::Refresh,
                        0,
                    ))],
                ),
                group(
                    "G50",
                    vec![MenuEntryPlan::Action(action(
                        "agent.configure",
                        RootGroup::AgentAndTools,
                        90,
                    ))],
                ),
                group("G20", vec![MenuEntryPlan::Submenu(file_actions.clone())]),
                group("G70", vec![MenuEntryPlan::Submenu(system.clone())]),
                group(
                    "G99",
                    vec![MenuEntryPlan::Action(action(
                        "system.native-menu",
                        RootGroup::Native,
                        0,
                    ))],
                ),
            ],
            submenus: vec![file_actions, system],
            diagnostics: Vec::new(),
        };

        let groups = gpui_menu_groups(&plan);
        let ids = groups
            .iter()
            .flatten()
            .map(|entry| match entry {
                GpuiMenuEntry::Action(action) => action.action_id.as_str(),
                GpuiMenuEntry::Submenu(submenu) => submenu.id.as_str(),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            vec![
                "navigation.refresh",
                "clipboard.paste",
                "file.new-folder",
                "system.reveal",
                "system.properties",
            ]
        );
        assert!(groups.iter().flatten().all(|entry| {
            !matches!(entry, GpuiMenuEntry::Submenu(submenu) if submenu.id == "file-actions" || submenu.id == "system")
        }));
    }

    #[test]
    fn gpui_menu_icons_cover_commands_and_omit_unknown_symbols() {
        assert_eq!(popup_icon("file-actions"), Some(IconName::FolderCog));
        assert_eq!(popup_icon("settings"), Some(IconName::Settings));
        assert_eq!(popup_icon("new-file"), Some(IconName::FilePlus));
        assert_eq!(popup_icon("native"), None);
    }
}
