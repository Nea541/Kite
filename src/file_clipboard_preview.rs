//! Portable local-preview implementation of the file clipboard boundary.
//!
//! The real GPUI application on Windows uses the OLE/Win32 clipboard in
//! `file_clipboard.rs`. macOS preview keeps an in-process clipboard so copy,
//! cut, paste, undo, and session restore can be exercised without pretending
//! to own a native macOS drag session.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;

use gpui_kit::Window;

static FILE_CLIPBOARD: Mutex<Option<FileClipboard>> = Mutex::new(None);

pub(crate) fn trace_drag(message: &str) {
    let Some(path) = std::env::var_os("KITE_DRAG_TRACE") else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{message}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipboardMode {
    Copy,
    Cut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileClipboard {
    pub paths: Vec<PathBuf>,
    pub mode: ClipboardMode,
}

pub(crate) fn has_files() -> bool {
    FILE_CLIPBOARD
        .lock()
        .map(|clipboard| clipboard.is_some())
        .unwrap_or(false)
}

pub(crate) fn read_file_clipboard() -> Option<FileClipboard> {
    FILE_CLIPBOARD
        .lock()
        .ok()
        .and_then(|clipboard| clipboard.clone())
}

pub(crate) fn write_file_clipboard(paths: &[PathBuf], mode: ClipboardMode) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有可复制的文件".to_string());
    }
    let mut clipboard = FILE_CLIPBOARD
        .lock()
        .map_err(|_| "无法锁定本地文件剪贴板".to_string())?;
    *clipboard = Some(FileClipboard {
        paths: paths.to_vec(),
        mode,
    });
    Ok(())
}

pub(crate) fn request_file_drag(_window: &Window, _paths: &[PathBuf]) -> Result<(), String> {
    Err("macOS 本地预览暂不提供系统文件拖放".to_string())
}

pub(crate) fn clear_if_matches(paths: &[PathBuf]) {
    let Ok(mut clipboard) = FILE_CLIPBOARD.lock() else {
        return;
    };
    let matches = clipboard.as_ref().is_some_and(|current| {
        current.paths.len() == paths.len()
            && current
                .paths
                .iter()
                .zip(paths)
                .all(|(left, right)| left == right)
    });
    if matches {
        *clipboard = None;
    }
}
