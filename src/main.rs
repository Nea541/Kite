#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![recursion_limit = "8192"]

#[cfg(windows)]
mod actions;
#[cfg(windows)]
mod agent_review_window;
#[cfg(windows)]
mod mindmap_acceptance_trace;
#[cfg(windows)]
mod mindmap_actions;

#[cfg(windows)]
mod mindmap_content_ui;

#[cfg(windows)]
mod agent_panel;
#[cfg(windows)]
mod agent_window;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod archive_progress_window;
#[cfg(windows)]
mod capture_integration;
#[cfg(windows)]
mod capture_window;
#[cfg(windows)]
mod context_menu;
#[cfg(windows)]
mod diff_viewer_window;
#[cfg(windows)]
mod documents_workspace;
#[cfg(windows)]
mod explorer_integration;
#[cfg(windows)]
mod file_clipboard;
#[cfg(windows)]
mod file_operation_window;
#[cfg(windows)]
mod git_branches_window;
#[cfg(windows)]
mod git_client_window;
#[cfg(all(windows, test))]
mod git_client_window_tests;
#[cfg(windows)]
mod git_commit_window;
#[cfg(windows)]
mod git_log_window;
#[cfg(windows)]
mod git_rebase_window;
#[cfg(windows)]
mod git_tools_window;
#[cfg(windows)]
mod git_workspace;
#[cfg(windows)]
mod global_search_window;
#[cfg(windows)]
mod mindmap_import_window;
#[cfg(windows)]
mod mindmap_window;
#[cfg(windows)]
mod preview_window;
#[cfg(windows)]
mod settings_window;
#[cfg(windows)]
mod shell_fs;
#[cfg(windows)]
mod table;
#[cfg(windows)]
mod tabs;
#[cfg(windows)]
mod windows_capability_ui;
#[cfg(windows)]
mod workspace_window;

#[cfg(windows)]
pub use kite_core::mindmap_ui_model;

#[cfg(windows)]
use app::KiteApp;
#[cfg(windows)]
use gpui_kit::component::{Theme, ThemeMode};
#[cfg(windows)]
use gpui_kit::*;
#[cfg(windows)]
use tabs::KiteWindow;

#[cfg(windows)]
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
            Theme::change(mode, None, cx);
            KiteApp::bind_keys(cx);
            KiteApp::install_menus(cx);

            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Kite".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::centered(size(px(1240.), px(800.)), cx)),
                ..Default::default()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| KiteWindow::new(window, cx))
            })
            .expect("failed to open Kite window");
            schedule_noncritical_startup(cx);
        });
}

#[cfg(windows)]
fn schedule_noncritical_startup(cx: &mut gpui_kit::App) {
    cx.spawn(async move |cx| {
        // Let the first directory listing and window composition reach the
        // event loop before installing capture hooks or restoring aux windows.
        cx.background_executor()
            .timer(std::time::Duration::ZERO)
            .await;
        cx.update(|cx| {
            if let Err(error) = capture_integration::install(cx) {
                eprintln!("Kite capture integration unavailable: {error}");
            }
            capture_window::restore_pinned_windows(cx);
            open_capture_acceptance(cx);
            open_mindmap_acceptance_window(cx);
            cx.activate(true);
        });
    })
    .detach();
}

#[cfg(not(windows))]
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

#[cfg(not(windows))]
fn open_capture_acceptance(_: &mut gpui_kit::App) {}
