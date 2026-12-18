//! macOS preview equivalents for Windows Explorer integration commands.
//!
//! Windows shell registration is intentionally not emulated on macOS. The
//! commands remain visible in the shared GPUI menu so the preview matches the
//! Windows information architecture, but they explain why they are inert.

const PREVIEW_MESSAGE: &str = "默认资源管理器集成仅在 Windows 版提供";

pub(crate) fn set_as_default_file_manager() -> Result<String, String> {
    Err(PREVIEW_MESSAGE.to_string())
}

pub(crate) fn restore_previous_file_manager() -> Result<String, String> {
    Err(PREVIEW_MESSAGE.to_string())
}

pub(crate) fn register_start_menu_shortcut() -> Result<String, String> {
    Err("开始菜单快捷方式仅在 Windows 版提供".to_string())
}
