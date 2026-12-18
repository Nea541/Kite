//! macOS local-preview implementations for Win32 context-menu integration.
//!
//! The menu model and GPUI projection are shared with Windows. Only the host
//! bridge is replaced: Open With, the native shell menu, Properties, and
//! external tool discovery are Windows-only capabilities and report that
//! explicitly when invoked from the local preview.

use std::path::{Path, PathBuf};

use futures_channel::oneshot;
use gpui_kit::Window;
use kite_core::context_menu_model::OpenWithCatalog;

use crate::windows_capability_ui::{ToolCatalog, ToolRole};

pub(crate) mod open_with {
    use super::*;

    pub(crate) fn catalog(_path: &Path) -> OpenWithCatalog {
        OpenWithCatalog::default()
    }

    pub(crate) fn launch(_path: &Path, _application_id: &str) -> Result<(), String> {
        Err("macOS 本地预览不提供 Windows 打开方式列表".to_string())
    }
}

pub(crate) mod tool_registry {
    use super::*;

    pub(crate) fn catalog(_target: &crate::context_menu::ContextMenuTarget) -> ToolCatalog {
        ToolCatalog::default()
    }

    pub(crate) fn policy() -> crate::windows_capability_ui::ToolPolicy {
        crate::windows_capability_ui::load_ui_preferences().tool_policy
    }

    pub(crate) fn refresh() {}

    pub(crate) fn launch(
        tool_id: &str,
        _role: ToolRole,
        _paths: &[PathBuf],
        _working_directory: &Path,
    ) -> Result<(), String> {
        Err(format!(
            "外部工具 {tool_id} 的 Windows 启动方式在 macOS 本地预览中不可用"
        ))
    }
}

pub(crate) fn request_system_menu(
    _window: &Window,
    _paths: &[PathBuf],
) -> Result<oneshot::Receiver<Result<bool, String>>, String> {
    Err("Windows 系统原生菜单在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn request_open_with_dialog(
    _window: &Window,
    _path: &Path,
) -> Result<oneshot::Receiver<Result<bool, String>>, String> {
    Err("Windows“打开方式”对话框在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn show_properties(_window: &Window, _path: &Path) -> Result<(), String> {
    Err("Windows 文件属性窗口在 macOS 本地预览中不可用".to_string())
}
