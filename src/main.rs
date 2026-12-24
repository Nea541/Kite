#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![recursion_limit = "8192"]

#[cfg(any(windows, feature = "gpui-preview"))]
mod actions;
#[cfg(any(windows, feature = "gpui-preview"))]
mod agent_review_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod markdown_render_plugins;
#[cfg(any(windows, feature = "gpui-preview"))]
mod mindmap_acceptance_trace;
#[cfg(any(windows, feature = "gpui-preview"))]
mod mindmap_actions;

#[cfg(any(windows, feature = "gpui-preview"))]
mod mindmap_content_ui;

#[cfg(any(windows, feature = "gpui-preview"))]
mod agent_panel;
#[cfg(any(windows, feature = "gpui-preview"))]
mod agent_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod app;
#[cfg(any(windows, feature = "gpui-preview"))]
mod archive_progress_window;
#[cfg(windows)]
mod capture_integration;
#[cfg(windows)]
mod capture_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod context_menu;
#[cfg(any(windows, feature = "gpui-preview"))]
mod diff_viewer_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod documents_workspace;
#[cfg(windows)]
mod explorer_integration;
#[cfg(not(windows))]
#[path = "explorer_integration_preview.rs"]
mod explorer_integration;
#[cfg(windows)]
mod file_clipboard;
#[cfg(not(windows))]
#[path = "file_clipboard_preview.rs"]
mod file_clipboard;
#[cfg(any(windows, feature = "gpui-preview"))]
mod file_operation_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_branches_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_client_window;
#[cfg(all(any(windows, feature = "gpui-preview"), test))]
mod git_client_window_tests;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_commit_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_log_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_rebase_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_tools_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod git_workspace;
#[cfg(any(windows, feature = "gpui-preview"))]
mod global_search_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod gpui_theme;
#[cfg(any(windows, feature = "gpui-preview"))]
mod mindmap_import_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod mindmap_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod preview_window;
#[cfg(any(windows, feature = "gpui-preview"))]
mod settings_window;
#[cfg(windows)]
mod shell_fs;
#[cfg(not(windows))]
#[path = "shell_fs_preview.rs"]
mod shell_fs;
#[cfg(any(windows, feature = "gpui-preview"))]
mod table;
#[cfg(any(windows, feature = "gpui-preview"))]
mod tabs;
#[cfg(any(windows, feature = "gpui-preview"))]
pub use kite_core::update_route;

#[cfg(any(windows, feature = "gpui-preview"))]
mod update_center;
#[cfg(any(windows, feature = "gpui-preview"))]
mod windows_capability_ui;
#[cfg(any(windows, feature = "gpui-preview"))]
mod workspace_window;

#[cfg(any(windows, feature = "gpui-preview"))]
pub use kite_core::mindmap_ui_model;

#[cfg(any(windows, feature = "gpui-preview"))]
use app::KiteApp;
#[cfg(any(windows, feature = "gpui-preview"))]
use gpui_kit::component::{ThemeMode, TitleBar};
#[cfg(any(windows, feature = "gpui-preview"))]
use gpui_kit::*;
#[cfg(any(windows, feature = "gpui-preview"))]
use tabs::KiteWindow;

#[cfg(any(windows, feature = "gpui-preview"))]
fn main() {
    kite_core::perf_trace::start();
    file_clipboard::trace_drag("Kite process started");
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let preferences = windows_capability_ui::load_ui_preferences();
            let mode = match preferences.appearance {
                windows_capability_ui::AppearancePreference::Light => ThemeMode::Light,
                windows_capability_ui::AppearancePreference::Dark => ThemeMode::Dark,
                windows_capability_ui::AppearancePreference::System => ThemeMode::Light,
            };
            gpui_theme::apply_theme(mode, None, cx);
            KiteApp::bind_keys(cx);
            KiteApp::install_menus(cx);

            let mut options = TitleBar::window_options();
            options.titlebar = Some(TitlebarOptions {
                title: Some("Kite".into()),
                ..TitleBar::title_bar_options()
            });
            options.window_background = WindowBackgroundAppearance::Blurred;
            options.window_bounds = Some(WindowBounds::centered(size(px(1320.), px(860.)), cx));
            options.window_min_size = Some(size(px(800.), px(600.)));

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| KiteWindow::new(window, cx))
            })
            .expect("failed to open Kite window");
            update_center::init(cx);
            schedule_noncritical_startup(cx);
        });
}

#[cfg(any(windows, feature = "gpui-preview"))]
fn schedule_noncritical_startup(cx: &mut gpui_kit::App) {
    cx.spawn(async move |cx| {
        // Let the first directory listing and window composition reach the
        // event loop before installing capture hooks or restoring aux windows.
        cx.background_executor()
            .timer(std::time::Duration::ZERO)
            .await;
        cx.update(|cx| {
            #[cfg(windows)]
            {
                if let Err(error) = capture_integration::install(cx) {
                    eprintln!("Kite capture integration unavailable: {error}");
                }
                capture_window::restore_pinned_windows(cx);
                open_capture_acceptance(cx);
                open_mindmap_acceptance_window(cx);
            }
            cx.activate(true);
        });
    })
    .detach();
}

#[cfg(not(any(windows, feature = "gpui-preview")))]
fn main() {}

#[cfg(all(windows, feature = "mindmap-acceptance"))]
fn open_mindmap_acceptance_window(cx: &mut gpui_kit::App) {
    use std::path::PathBuf;

    let Some(mode) = std::env::var_os("KITE_MINDMAP_ACCEPTANCE") else {
        return;
    };
    let Some(path) = std::env::var_os("KITE_MINDMAP_ACCEPTANCE_PATH") else {
        eprintln!("KITE_MINDMAP_ACCEPTANCE_PATH is required for mindmap acceptance");
        return;
    };
    let path = PathBuf::from(path);
    let result = match mode.to_string_lossy().as_ref() {
        // Capture expectations use the user-facing "preview" name; "import"
        // remains accepted for older diagnostics and local launch scripts.
        "preview" | "import" => mindmap_import_window::open_mindmap_import_window(path, cx),
        "editor" => mindmap_window::open_mindmap_window(path, cx),
        other => Err(format!("unknown mindmap acceptance mode {other:?}")),
    };
    if let Err(error) = result {
        eprintln!("failed to open mindmap acceptance window: {error}");
    }
}

#[cfg(all(windows, not(feature = "mindmap-acceptance")))]
fn open_mindmap_acceptance_window<T>(_: &mut T) {}

#[cfg(windows)]
fn open_capture_acceptance(cx: &mut gpui_kit::App) {
    if std::env::var_os("KITE_CAPTURE_ACCEPTANCE").is_some() {
        capture_window::open_capture_overlay(cx);
    }
}
