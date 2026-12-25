//! Portable fallback for the Windows Shell namespace adapter.
//!
//! Windows Explorer namespace paths (for example `shell:MyComputerFolder` and
//! MTP portable devices) are handled by `shell_fs.rs` on Windows. During local
//! macOS GPUI preview, normal POSIX paths use the regular cross-platform file
//! APIs; Shell-only entry points stay explicit and report that they are
//! unavailable instead of silently invoking Win32 APIs.

use std::fs::File;
use std::path::{Path, PathBuf};

use kite_core::fs::{DirectorySnapshot, SortSpec};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShellCapabilitySnapshot {
    pub exists: bool,
    pub readable: bool,
    pub is_container: bool,
    pub can_copy: bool,
    pub can_copy_path: bool,
    pub can_paste: bool,
    pub can_create: bool,
    pub can_move: bool,
    pub can_rename: bool,
    pub can_delete: bool,
    pub can_properties: bool,
}

pub(crate) fn clear_shell_caches() {}

pub(crate) fn remember_portable_device_name(_path: &Path, _name: &str) {}

pub(crate) fn is_shell_namespace_path(_path: &Path) -> bool {
    false
}

pub(crate) fn capability_snapshot(path: &Path) -> ShellCapabilitySnapshot {
    let exists = path.exists();
    let is_container = path.is_dir();
    ShellCapabilitySnapshot {
        exists,
        readable: is_container || File::open(path).is_ok(),
        is_container,
        can_copy: exists,
        can_copy_path: exists,
        can_paste: is_container,
        can_create: is_container,
        can_move: exists && path.parent().is_some(),
        can_rename: exists && path.parent().is_some(),
        can_delete: exists,
        can_properties: exists,
    }
}

pub(crate) fn exists(path: &Path) -> bool {
    path.exists()
}

pub(crate) fn is_readable(path: &Path) -> bool {
    path.is_dir() || File::open(path).is_ok()
}

pub(crate) fn can_rename_item(path: &Path) -> bool {
    path.exists() && path.parent().is_some()
}

pub(crate) fn can_delete_item(path: &Path) -> bool {
    path.exists()
}

pub(crate) fn can_move_item(path: &Path) -> bool {
    path.exists() && path.parent().is_some()
}

pub(crate) async fn copy_item_with_progress(
    _source: PathBuf,
    _destination: PathBuf,
    _owner: Option<isize>,
) -> Result<(), String> {
    Err("Windows Shell 文件操作在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn transfer_items(
    _sources: &[PathBuf],
    _destination: &Path,
    _move_source: bool,
) -> Result<(), String> {
    Err("Windows Shell 文件操作在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn delete_item(_path: &Path) -> Result<(), String> {
    Err("Windows Shell 文件操作在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn rename_item(_path: &Path, _name: &str) -> Result<(), String> {
    Err("Windows Shell 文件操作在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn create_item_in(
    _directory: &Path,
    _name: &str,
    _is_directory: bool,
) -> Result<(), String> {
    Err("Windows Shell 文件操作在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn load_directory(_path: &Path, _sort: SortSpec) -> Result<DirectorySnapshot, String> {
    Err("Windows Shell 目录枚举在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn materialize_file(
    _path: &Path,
    _extension_hint: Option<&str>,
    _max_bytes: u64,
) -> Result<PathBuf, String> {
    Err("Windows Shell 文件预览在 macOS 本地预览中不可用".to_string())
}

pub(crate) fn parent_path(path: &Path) -> Option<PathBuf> {
    path.parent().map(Path::to_path_buf)
}

pub(crate) fn display_name(path: &Path) -> Option<String> {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| Some(path.display().to_string()))
}

pub(crate) fn is_directory(path: &Path) -> bool {
    path.is_dir()
}

pub(crate) fn open_item(path: &Path) -> Result<(), String> {
    crate::windows_capability_ui::open_file(path)
        .map_err(|error| format!("无法打开 {}：{error}", path.display()))
}
