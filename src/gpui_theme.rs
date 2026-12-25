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
pub(crate) const CONTENT_GAP: f32 = 10.;
pub(crate) const PANEL_RADIUS: f32 = 18.;
pub(crate) const WINDOW_TOP_BAR_HEIGHT: f32 = 36.;
pub(crate) const TOOLBAR_HEIGHT: f32 = 40.;
pub(crate) const TOOLBAR_CONTROL_HEIGHT: f32 = 34.;
pub(crate) const PATH_BAR_HEIGHT: f32 = 30.;
pub(crate) const STATUS_BAR_HEIGHT: f32 = 24.;
pub(crate) const TRAFFIC_LIGHT_INSET: f32 = 76.;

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
