//! Kite's macOS-inspired GPUI visual system.
//!
//! The Windows GPUI frontend follows the same information architecture as the
//! macOS SwiftUI app: full-height navigation material, translucent chrome,
//! grouped toolbar capsules, floating column glass panels, and restrained
//! separators. These helpers keep those materials in one place so light/dark
//! mode and platform fallbacks stay coherent.

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::*;

pub(crate) const SIDEBAR_WIDTH: f32 = 218.;
pub(crate) const CONTENT_GAP: f32 = 5.;
pub(crate) const PANEL_RADIUS: f32 = 14.;
pub(crate) const WORKSPACE_PADDING: f32 = 6.;
pub(crate) const STAGING_SHELF_WIDTH: f32 = 204.;
pub(crate) const INSPECTOR_WIDTH: f32 = 360.;
pub(crate) const MIN_WORKSPACE_COLUMN_WIDTH: f32 = 460.;
pub(crate) const WINDOW_TOP_BAR_HEIGHT: f32 = 36.;
pub(crate) const TOOLBAR_HEIGHT: f32 = 40.;
pub(crate) const TOOLBAR_CONTROL_HEIGHT: f32 = 34.;
pub(crate) const PATH_BAR_HEIGHT: f32 = 30.;
pub(crate) const STATUS_BAR_HEIGHT: f32 = 24.;
pub(crate) const TRAFFIC_LIGHT_INSET: f32 = 76.;

/// Resolves how the full-height workspace columns share the window width.
///
/// The sidebar, staging shelf, and inspector are sibling columns owned by the
/// window shell. Staging always honours the user's request; the inspector
/// keeps its dedicated column whenever the remaining workspace stays usable
/// and otherwise falls back to an overlay so the file browser is never
/// squeezed to a sliver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WorkspaceColumns {
    pub staging_docked: bool,
    pub inspector_docked: bool,
    pub workspace_width: f32,
}

pub(crate) fn workspace_columns(
    viewport_width: f32,
    sidebar_visible: bool,
    staging_requested: bool,
    inspector_requested: bool,
) -> WorkspaceColumns {
    let mut width = viewport_width.max(0.);
    if sidebar_visible {
        width = (width - SIDEBAR_WIDTH).max(0.);
    }
    let staging_docked = staging_requested;
    if staging_docked {
        width = (width - STAGING_SHELF_WIDTH).max(0.);
    }
    let inspector_total = INSPECTOR_WIDTH + WORKSPACE_PADDING * 2.;
    let inspector_docked =
        inspector_requested && width - inspector_total >= MIN_WORKSPACE_COLUMN_WIDTH;
    if inspector_docked {
        width = (width - inspector_total).max(0.);
    }
    WorkspaceColumns {
        staging_docked,
        inspector_docked,
        workspace_width: width,
    }
}

/// Toolbar density tiers keep every command reachable while the main
/// workspace shares its width with the sidebar, staging shelf, and inspector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolbarDensity {
    Full,
    Comfortable,
    Compact,
    Narrow,
    Minimal,
}

pub(crate) fn toolbar_density(available_width: f32) -> ToolbarDensity {
    if available_width >= 860. {
        ToolbarDensity::Full
    } else if available_width >= 720. {
        ToolbarDensity::Comfortable
    } else if available_width >= 600. {
        ToolbarDensity::Compact
    } else if available_width >= 480. {
        ToolbarDensity::Narrow
    } else {
        ToolbarDensity::Minimal
    }
}

pub(crate) fn apply_theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    let dark = matches!(mode, ThemeMode::Dark);
    Theme::change(mode, window, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(9.);
        theme.radius_lg = px(PANEL_RADIUS);
        theme.shadow = true;
        theme.focus_ring = true;
        if dark {
            theme.colors.background = rgb(0x1C1D21).into();
            theme.colors.foreground = rgb(0xF5F5F7).into();
            theme.colors.muted_foreground = rgb(0xA1A1A6).into();
            theme.colors.muted = rgb(0x2C2D32).into();
            theme.colors.border = rgba(0xFFFFFF1F).into();
            theme.colors.input = rgba(0xFFFFFF24).into();
            theme.colors.ring = rgb(0x409CFF).into();
            theme.colors.secondary = rgb(0x303136).into();
            theme.colors.secondary_foreground = rgb(0xF5F5F7).into();
            theme.colors.primary = rgb(0x0A84FF).into();
            theme.colors.primary_foreground = rgb(0xFFFFFF).into();
            theme.colors.primary_hover = rgb(0x2996FF).into();
            theme.colors.primary_active = rgb(0x0071DB).into();
            theme.colors.accent = rgba(0x0A84FF29).into();
            theme.colors.accent_foreground = rgb(0x64B5FF).into();
            theme.colors.sidebar = rgba(0xFFFFFF0D).into();
            theme.colors.sidebar_foreground = rgb(0xF5F5F7).into();
            theme.colors.sidebar_accent = rgba(0xFFFFFF1A).into();
            theme.colors.sidebar_accent_foreground = rgb(0xFFFFFF).into();
            theme.colors.sidebar_border = rgba(0xFFFFFF1C).into();
            theme.colors.title_bar = rgba(0xFFFFFF08).into();
            theme.colors.title_bar_border = rgba(0xFFFFFF1C).into();
            theme.colors.status_bar = rgba(0xFFFFFF08).into();
            theme.colors.status_bar_border = rgba(0xFFFFFF1C).into();
            theme.colors.popover = rgba(0x2B2C31F5).into();
            theme.colors.popover_foreground = rgb(0xF5F5F7).into();
            theme.colors.list = rgba(0xFFFFFF00).into();
            theme.colors.list_hover = rgba(0xFFFFFF0F).into();
            theme.colors.list_active = rgba(0xFFFFFF1F).into();
            theme.colors.table = rgba(0xFFFFFF00).into();
            theme.colors.table_hover = rgba(0xFFFFFF0F).into();
            theme.colors.table_active = rgba(0xFFFFFF1F).into();
            theme.colors.table_head = rgba(0xFFFFFF0A).into();
            theme.colors.table_head_foreground = rgb(0xA1A1A6).into();
            theme.colors.table_row_border = rgba(0xFFFFFF14).into();
            theme.colors.table_foot = rgba(0xFFFFFF00).into();
            theme.colors.tab = rgba(0xFFFFFF00).into();
            theme.colors.tab_active = rgba(0xFFFFFF1F).into();
            theme.colors.tab_active_foreground = rgb(0xF5F5F7).into();
            theme.colors.tab_bar = rgba(0xFFFFFF00).into();
            theme.colors.tab_foreground = rgb(0xA1A1A6).into();
            theme.colors.scrollbar = rgba(0x00000000).into();
            theme.colors.scrollbar_thumb = rgba(0xFFFFFF38).into();
            theme.colors.scrollbar_thumb_hover = rgba(0xFFFFFF66).into();
        } else {
            theme.colors.background = rgb(0xF6F7F9).into();
            theme.colors.foreground = rgb(0x1D1D1F).into();
            theme.colors.muted_foreground = rgb(0x6E6E73).into();
            theme.colors.muted = rgb(0xE9EBEF).into();
            theme.colors.border = rgba(0x1D1D1F18).into();
            theme.colors.input = rgba(0x1D1D1F1A).into();
            theme.colors.ring = rgb(0x0A7AFF).into();
            theme.colors.secondary = rgb(0xE8EBF0).into();
            theme.colors.secondary_foreground = rgb(0x1D1D1F).into();
            theme.colors.primary = rgb(0x0A7AFF).into();
            theme.colors.primary_foreground = rgb(0xFFFFFF).into();
            theme.colors.primary_hover = rgb(0x0071EC).into();
            theme.colors.primary_active = rgb(0x0064D6).into();
            theme.colors.accent = rgba(0x007AFF1F).into();
            theme.colors.accent_foreground = rgb(0x0066D6).into();
            theme.colors.sidebar = rgba(0xFFFFFF73).into();
            theme.colors.sidebar_foreground = rgb(0x1D1D1F).into();
            theme.colors.sidebar_accent = rgba(0x00000014).into();
            theme.colors.sidebar_accent_foreground = rgb(0x1D1D1F).into();
            theme.colors.sidebar_border = rgba(0x00000012).into();
            theme.colors.title_bar = rgba(0xFFFFFF38).into();
            theme.colors.title_bar_border = rgba(0x00000012).into();
            theme.colors.status_bar = rgba(0xFFFFFF73).into();
            theme.colors.status_bar_border = rgba(0x00000012).into();
            theme.colors.popover = rgba(0xFAFAFCF5).into();
            theme.colors.popover_foreground = rgb(0x1D1D1F).into();
            theme.colors.list = rgba(0xFFFFFF00).into();
            theme.colors.list_hover = rgba(0x0000000D).into();
            theme.colors.list_active = rgba(0x00000014).into();
            theme.colors.table = rgba(0xFFFFFF00).into();
            theme.colors.table_hover = rgba(0x0000000D).into();
            theme.colors.table_active = rgba(0x00000014).into();
            theme.colors.table_head = rgba(0x00000008).into();
            theme.colors.table_head_foreground = rgb(0x6E6E73).into();
            theme.colors.table_row_border = rgba(0x0000000F).into();
            theme.colors.table_foot = rgba(0xFFFFFF00).into();
            theme.colors.tab = rgba(0xFFFFFF00).into();
            theme.colors.tab_active = rgba(0x0000001C).into();
            theme.colors.tab_active_foreground = rgb(0x1D1D1F).into();
            theme.colors.tab_bar = rgba(0xFFFFFF00).into();
            theme.colors.tab_foreground = rgb(0x6E6E73).into();
            theme.colors.scrollbar = rgba(0x00000000).into();
            theme.colors.scrollbar_thumb = rgba(0x00000033).into();
            theme.colors.scrollbar_thumb_hover = rgba(0x00000059).into();
        }
    });
}

fn is_dark(cx: &App) -> bool {
    cx.theme().mode.is_dark()
}

pub(crate) fn window_backdrop(cx: &App) -> Background {
    if is_dark(cx) {
        linear_gradient(
            130.,
            linear_color_stop(rgba(0x25262BD9), 0.),
            linear_color_stop(rgba(0x16171BCF), 1.),
        )
    } else {
        linear_gradient(
            130.,
            linear_color_stop(rgba(0xFAF7F3F2), 0.),
            linear_color_stop(rgba(0xEEF2F7F2), 1.),
        )
    }
}

pub(crate) fn sidebar_surface(cx: &App) -> Background {
    if is_dark(cx) {
        linear_gradient(
            180.,
            linear_color_stop(rgba(0x2C2D32B8), 0.),
            linear_color_stop(rgba(0x1E2024B8), 1.),
        )
    } else {
        linear_gradient(
            180.,
            linear_color_stop(rgba(0xFAF4EFD1), 0.),
            linear_color_stop(rgba(0xE9EDF3BF), 1.),
        )
    }
}

pub(crate) fn chrome_surface(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF0A).into()
    } else {
        rgba(0xFFFFFF38).into()
    }
}

pub(crate) fn control_surface(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF0F).into()
    } else {
        rgba(0x0000000B).into()
    }
}

pub(crate) fn hover_surface(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF0F).into()
    } else {
        rgba(0x0000000D).into()
    }
}

pub(crate) fn glass_surface(cx: &App, active: bool) -> Hsla {
    match (is_dark(cx), active) {
        (false, true) => rgba(0xFFFFFFD9).into(),
        (false, false) => rgba(0xF9FAFCB8).into(),
        (true, true) => rgba(0x34353BCC).into(),
        (true, false) => rgba(0x2A2B30B8).into(),
    }
}

pub(crate) fn glass_border(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF1C).into()
    } else {
        rgba(0x1D1D1F14).into()
    }
}

pub(crate) fn hairline(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF1C).into()
    } else {
        rgba(0x00000016).into()
    }
}

pub(crate) fn selected_row_bg(cx: &App, focused: bool) -> Hsla {
    if focused {
        cx.theme().primary
    } else if is_dark(cx) {
        rgba(0xFFFFFF1F).into()
    } else {
        rgba(0x00000014).into()
    }
}

pub(crate) fn selected_row_fg(cx: &App, focused: bool) -> Hsla {
    if focused {
        rgba(0xFFFFFFFF).into()
    } else {
        cx.theme().foreground
    }
}

pub(crate) fn sidebar_selection_bg(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF1A).into()
    } else {
        rgba(0x00000014).into()
    }
}

pub(crate) fn active_tab_surface(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF1F).into()
    } else {
        rgba(0x00000024).into()
    }
}

pub(crate) fn search_surface(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0x1C1C1E99).into()
    } else {
        rgba(0xFFFFFF73).into()
    }
}

pub(crate) fn search_active_surface(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0x24252AF2).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

pub(crate) fn search_border(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgba(0xFFFFFF14).into()
    } else {
        rgba(0x00000014).into()
    }
}

pub(crate) fn folder_icon_color(cx: &App) -> Hsla {
    if is_dark(cx) {
        rgb(0x64AEFF).into()
    } else {
        rgb(0x2F8CF6).into()
    }
}

#[cfg(test)]
mod tests {
    use super::{ToolbarDensity, toolbar_density, workspace_columns};

    #[test]
    fn workspace_columns_dock_staging_and_inspector_at_default_width() {
        let columns = workspace_columns(1320., true, true, true);
        assert!(columns.staging_docked);
        assert!(columns.inspector_docked);
        assert!((columns.workspace_width - 526.).abs() < 0.01);
    }

    #[test]
    fn workspace_columns_overlay_inspector_before_squeezing_workspace() {
        let columns = workspace_columns(1200., true, true, true);
        assert!(columns.staging_docked);
        assert!(!columns.inspector_docked);
        assert!((columns.workspace_width - 778.).abs() < 0.01);

        let without_sidebar = workspace_columns(1320., false, true, true);
        assert!(without_sidebar.inspector_docked);
        assert!((without_sidebar.workspace_width - 744.).abs() < 0.01);
    }

    #[test]
    fn workspace_columns_keep_staging_column_when_requested() {
        let columns = workspace_columns(980., true, true, false);
        assert!(columns.staging_docked);
        assert!(!columns.inspector_docked);
        assert!((columns.workspace_width - 558.).abs() < 0.01);
    }

    #[test]
    fn toolbar_density_steps_down_with_available_width() {
        assert_eq!(toolbar_density(860.), ToolbarDensity::Full);
        assert_eq!(toolbar_density(859.), ToolbarDensity::Comfortable);
        assert_eq!(toolbar_density(720.), ToolbarDensity::Comfortable);
        assert_eq!(toolbar_density(719.), ToolbarDensity::Compact);
        assert_eq!(toolbar_density(600.), ToolbarDensity::Compact);
        assert_eq!(toolbar_density(599.), ToolbarDensity::Narrow);
        assert_eq!(toolbar_density(480.), ToolbarDensity::Narrow);
        assert_eq!(toolbar_density(479.), ToolbarDensity::Minimal);
    }
}
