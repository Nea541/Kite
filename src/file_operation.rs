use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use crate::fs::unique_destination;

const COPY_BUFFER_BYTES: usize = 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(60);
const MAX_COPY_WORKERS: usize = 8;
const FAST_CLONE_MAX_ITEMS: u64 = 4_096;
const FAST_CLONE_MAX_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(target_os = "macos")]
static NEXT_TEMP_CLONE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileOperationKind {
    #[default]
    Copy,
    Move,
    Recycle,
}

impl FileOperationKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "复制",
            Self::Move => "移动",
            Self::Recycle => "移到回收站",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileOperationPhase {
    #[default]
    Scanning,
    Transferring,
    DeletingSource,
    Recycling,
    Finishing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileOperationProgress {
    pub kind: FileOperationKind,
    pub phase: FileOperationPhase,
    pub total_items: Option<u64>,
    pub completed_items: u64,
    pub total_bytes: Option<u64>,
    pub completed_bytes: u64,
    pub current_source: Option<PathBuf>,
    pub current_destination: Option<PathBuf>,
    pub indeterminate: bool,
}

impl FileOperationProgress {
    pub fn percentage(&self) -> Option<u8> {
        if self.indeterminate {
            return None;
        }
        if let Some(total) = self.total_bytes.filter(|&total| total > 0) {
            return Some(
                ((u128::from(self.completed_bytes) * 100 / u128::from(total)).min(99)) as u8,
            );
        }
        self.total_items.filter(|&total| total > 0).map(|total| {
            ((u128::from(self.completed_items) * 100 / u128::from(total)).min(99)) as u8
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileOperationItemStatus {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOperationItemResult {
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    pub status: FileOperationItemStatus,
    pub error: Option<String>,
}

impl FileOperationItemResult {
    fn completed(source: PathBuf, destination: PathBuf) -> Self {
        Self {
            source,
            destination: Some(destination),
            status: FileOperationItemStatus::Completed,
            error: None,
        }
    }

    fn failed(source: PathBuf, destination: Option<PathBuf>, error: impl Into<String>) -> Self {
        Self {
            source,
            destination,
            status: FileOperationItemStatus::Failed,
            error: Some(error.into()),
        }
    }

    fn cancelled(source: PathBuf, destination: Option<PathBuf>) -> Self {
        Self {
            source,
            destination,
            status: FileOperationItemStatus::Cancelled,
            error: Some("操作已取消".to_string()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileOperationOutcome {
    pub cancelled: bool,
    pub items: Vec<FileOperationItemResult>,
}

impl FileOperationOutcome {
    pub fn completed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.status == FileOperationItemStatus::Completed)
            .count()
    }

    pub fn failed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.status == FileOperationItemStatus::Failed)
            .count()
    }

    pub fn first_error(&self) -> Option<&str> {
        self.items.iter().find_map(|item| item.error.as_deref())
    }

    pub fn unfinished_sources(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .filter(|item| item.status != FileOperationItemStatus::Completed)
            .map(|item| item.source.clone())
            .collect()
    }

    pub fn is_success(&self) -> bool {
        !self.cancelled
            && !self.items.is_empty()
            && self
                .items
                .iter()
                .all(|item| item.status == FileOperationItemStatus::Completed)
    }
}

#[derive(Clone, Debug, Default)]
pub struct FileOperationCancellation(Arc<AtomicBool>);

impl FileOperationCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct ScanSummary {
    items: u64,
    bytes: u64,
}

#[derive(Debug)]
struct PreparedCopy {
    source: PathBuf,
    destination: PathBuf,
    scan: ScanSummary,
}

#[derive(Debug)]
struct DirectoryTask {
    destination: PathBuf,
    permissions: fs::Permissions,
}

#[derive(Debug)]
struct FileTask {
    source: PathBuf,
    destination: PathBuf,
    bytes: u64,
    permissions: fs::Permissions,
}

#[derive(Debug, Default)]
struct CopyPlan {
    directories: Vec<DirectoryTask>,
    files: Vec<FileTask>,
}

#[derive(Default)]
struct ParallelCopyProgress {
    items: AtomicU64,
    bytes: AtomicU64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FastCloneOutcome {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Cloned,
    Unsupported,
    Failed(String),
}

#[derive(Debug)]
enum StepError {
    Cancelled,
    Failed(String),
}

struct ProgressTracker<'a> {
    state: FileOperationProgress,
    callback: &'a mut dyn FnMut(FileOperationProgress),
    last_emit: Option<Instant>,
}

impl<'a> ProgressTracker<'a> {
    fn new(kind: FileOperationKind, callback: &'a mut dyn FnMut(FileOperationProgress)) -> Self {
        Self {
            state: FileOperationProgress {
                kind,
                ..Default::default()
            },
            callback,
            last_emit: None,
        }
    }

    fn emit(&mut self, force: bool) {
        if force
            || self
                .last_emit
                .is_none_or(|last| last.elapsed() >= PROGRESS_INTERVAL)
        {
            self.last_emit = Some(Instant::now());
            (self.callback)(self.state.clone());
        }
    }

    fn set_phase(&mut self, phase: FileOperationPhase, indeterminate: bool) {
        self.state.phase = phase;
        self.state.indeterminate = indeterminate;
        self.emit(true);
    }

    fn begin_scan(&mut self, source: &Path) {
        self.state.total_items = None;
        self.state.total_bytes = None;
        self.state.completed_items = 0;
        self.state.completed_bytes = 0;
        self.state.current_source = Some(source.to_path_buf());
        self.state.current_destination = None;
        self.emit(true);
    }

    fn scanned(&mut self, items: u64, bytes: u64, source: &Path) {
        self.state.completed_items = items;
        self.state.completed_bytes = bytes;
        self.state.current_source = Some(source.to_path_buf());
        self.emit(false);
    }

    fn begin_transfer(&mut self, total_items: u64, total_bytes: u64) {
        self.state.phase = FileOperationPhase::Transferring;
        self.state.total_items = Some(total_items);
        self.state.total_bytes = Some(total_bytes);
        self.state.completed_items = 0;
        self.state.completed_bytes = 0;
        self.state.indeterminate = false;
        self.emit(true);
    }

    fn add_work(&mut self, items: u64, bytes: u64) {
        let completed_items = self.state.completed_items;
        self.state.total_items = Some(completed_items.saturating_add(items));
        self.state.total_bytes = Some(
            self.state
                .total_bytes
                .unwrap_or_default()
                .saturating_add(bytes),
        );
        self.state.indeterminate = false;
        self.emit(true);
    }

    fn begin_recycle(&mut self, total_items: u64) {
        self.state.phase = FileOperationPhase::Recycling;
        self.state.total_items = Some(total_items);
        self.state.total_bytes = None;
        self.state.completed_items = 0;
        self.state.completed_bytes = 0;
        self.state.indeterminate = true;
        self.emit(true);
    }

    fn start_item(&mut self, source: &Path, destination: Option<&Path>) {
        self.state.current_source = Some(source.to_path_buf());
        self.state.current_destination = destination.map(Path::to_path_buf);
        self.emit(false);
    }

    fn advance_bytes(&mut self, bytes: u64) {
        self.state.completed_bytes = self.state.completed_bytes.saturating_add(bytes);
        self.emit(false);
    }

    fn complete_item(&mut self) {
        self.state.completed_items = self.state.completed_items.saturating_add(1);
        self.emit(false);
    }

    fn complete_work(&mut self, items: u64, bytes: u64) {
        self.state.completed_items = self.state.completed_items.saturating_add(items);
        self.state.completed_bytes = self.state.completed_bytes.saturating_add(bytes);
        self.emit(true);
    }

    fn sync_parallel_work(
        &mut self,
        base_items: u64,
        base_bytes: u64,
        progress: &ParallelCopyProgress,
    ) {
        self.state.completed_items =
            base_items.saturating_add(progress.items.load(Ordering::Relaxed));
        self.state.completed_bytes =
            base_bytes.saturating_add(progress.bytes.load(Ordering::Relaxed));
        self.emit(false);
    }

    fn finish(&mut self, success: bool) {
        self.state.phase = FileOperationPhase::Finishing;
        self.state.indeterminate = false;
        self.state.current_destination = None;
        if success {
            self.state.completed_items =
                self.state.total_items.unwrap_or(self.state.completed_items);
            self.state.completed_bytes =
                self.state.total_bytes.unwrap_or(self.state.completed_bytes);
        }
        self.emit(true);
    }
}

pub fn copy_entries_with_progress(
    sources: &[PathBuf],
    destination_dir: &Path,
    cancellation: FileOperationCancellation,
    mut progress: impl FnMut(FileOperationProgress),
) -> FileOperationOutcome {
    let sources = normalized_sources(sources);
    let mut tracker = ProgressTracker::new(FileOperationKind::Copy, &mut progress);
    if sources.is_empty() {
        return FileOperationOutcome::default();
    }
    if !destination_dir.is_dir() {
        return all_failed(&sources, "目标文件夹不存在");
    }

    let mut prepared: Vec<PreparedCopy> = Vec::new();
    let mut items = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        if cancellation.is_cancelled() {
            items.extend(prepared.iter().map(|item| {
                FileOperationItemResult::cancelled(
                    item.source.clone(),
                    Some(item.destination.clone()),
                )
            }));
            items.extend(
                sources
                    .iter()
                    .skip(index)
                    .map(|source| FileOperationItemResult::cancelled(source.clone(), None)),
            );
            tracker.finish(false);
            return FileOperationOutcome {
                cancelled: true,
                items,
            };
        }
        tracker.begin_scan(source);
        let destination = match prepare_destination(source, destination_dir) {
            Ok(path) => path,
            Err(error) => {
                items.push(FileOperationItemResult::failed(source.clone(), None, error));
                continue;
            }
        };
        match scan_source(source, &cancellation, &mut tracker, true) {
            Ok(scan) => prepared.push(PreparedCopy {
                source: source.clone(),
                destination,
                scan,
            }),
            Err(StepError::Cancelled) => {
                items.extend(prepared.iter().map(|item| {
                    FileOperationItemResult::cancelled(
                        item.source.clone(),
                        Some(item.destination.clone()),
                    )
                }));
                items.push(FileOperationItemResult::cancelled(
                    source.clone(),
                    Some(destination),
                ));
                items.extend(
                    sources
                        .iter()
                        .skip(index + 1)
                        .map(|source| FileOperationItemResult::cancelled(source.clone(), None)),
                );
                tracker.finish(false);
                return FileOperationOutcome {
                    cancelled: true,
                    items,
                };
            }
            Err(StepError::Failed(error)) => {
                items.push(FileOperationItemResult::failed(
                    source.clone(),
                    Some(destination),
                    error,
                ));
            }
        }
    }

    let total_items = prepared.iter().map(|item| item.scan.items).sum();
    let total_bytes = prepared.iter().map(|item| item.scan.bytes).sum();
    tracker.begin_transfer(total_items, total_bytes);

    for item in prepared {
        if cancellation.is_cancelled() {
            items.push(FileOperationItemResult::cancelled(
                item.source,
                Some(item.destination),
            ));
            continue;
        }
        tracker.start_item(&item.source, Some(&item.destination));
        if clone_candidate(item.scan) {
            match try_fast_clone(&item.source, &item.destination) {
                FastCloneOutcome::Cloned => {
                    if cancellation.is_cancelled() {
                        cleanup_partial_destination(&item.destination);
                        items.push(FileOperationItemResult::cancelled(
                            item.source,
                            Some(item.destination),
                        ));
                    } else {
                        tracker.complete_work(item.scan.items, item.scan.bytes);
                        items.push(FileOperationItemResult::completed(
                            item.source,
                            item.destination,
                        ));
                    }
                    continue;
                }
                FastCloneOutcome::Unsupported => {}
                FastCloneOutcome::Failed(error) => {
                    cleanup_partial_destination(&item.destination);
                    items.push(FileOperationItemResult::failed(
                        item.source,
                        Some(item.destination),
                        error,
                    ));
                    continue;
                }
            }
        }
        match copy_entry(&item.source, &item.destination, &cancellation, &mut tracker) {
            Ok(()) => {
                items.push(FileOperationItemResult::completed(
                    item.source,
                    item.destination,
                ));
            }
            Err(StepError::Cancelled) => {
                cleanup_partial_destination(&item.destination);
                items.push(FileOperationItemResult::cancelled(
                    item.source,
                    Some(item.destination),
                ));
            }
            Err(StepError::Failed(error)) => {
                cleanup_partial_destination(&item.destination);
                items.push(FileOperationItemResult::failed(
                    item.source,
                    Some(item.destination),
                    error,
                ));
            }
        }
    }

    let cancelled = cancellation.is_cancelled();
    let success = !cancelled
        && !items.is_empty()
        && items
            .iter()
            .all(|item| item.status == FileOperationItemStatus::Completed);
    tracker.finish(success);
    FileOperationOutcome { cancelled, items }
}

pub fn move_entries_with_progress(
    sources: &[PathBuf],
    destination_dir: &Path,
    cancellation: FileOperationCancellation,
    mut progress: impl FnMut(FileOperationProgress),
) -> FileOperationOutcome {
    let sources = normalized_sources(sources);
    let mut tracker = ProgressTracker::new(FileOperationKind::Move, &mut progress);
    if sources.is_empty() {
        return FileOperationOutcome::default();
    }
    if !destination_dir.is_dir() {
        return all_failed(&sources, "目标文件夹不存在");
    }

    let mut items = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        if cancellation.is_cancelled() {
            items.extend(
                sources
                    .iter()
                    .skip(index)
                    .map(|source| FileOperationItemResult::cancelled(source.clone(), None)),
            );
            break;
        }
        let destination = match prepare_destination(source, destination_dir) {
            Ok(path) => path,
            Err(error) => {
                items.push(FileOperationItemResult::failed(source.clone(), None, error));
                continue;
            }
        };
        tracker.start_item(source, Some(&destination));
        if source
            .parent()
            .is_some_and(|parent| same_path(parent, destination_dir))
        {
            items.push(FileOperationItemResult::completed(
                source.clone(),
                source.clone(),
            ));
            continue;
        }

        match fs::rename(source, &destination) {
            Ok(()) => {
                tracker.complete_item();
                items.push(FileOperationItemResult::completed(
                    source.clone(),
                    destination,
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
                tracker.begin_scan(source);
                let scan = match scan_source(source, &cancellation, &mut tracker, true) {
                    Ok(scan) => scan,
                    Err(StepError::Cancelled) => {
                        items.push(FileOperationItemResult::cancelled(
                            source.clone(),
                            Some(destination),
                        ));
                        continue;
                    }
                    Err(StepError::Failed(error)) => {
                        items.push(FileOperationItemResult::failed(
                            source.clone(),
                            Some(destination),
                            error,
                        ));
                        continue;
                    }
                };
                tracker.add_work(scan.items, scan.bytes);
                tracker.set_phase(FileOperationPhase::Transferring, false);
                let copy_result = if clone_candidate(scan) {
                    match try_fast_clone(source, &destination) {
                        FastCloneOutcome::Cloned => {
                            if cancellation.is_cancelled() {
                                Err(StepError::Cancelled)
                            } else {
                                tracker.complete_work(scan.items, scan.bytes);
                                Ok(())
                            }
                        }
                        FastCloneOutcome::Unsupported => {
                            copy_entry(source, &destination, &cancellation, &mut tracker)
                        }
                        FastCloneOutcome::Failed(error) => Err(StepError::Failed(error)),
                    }
                } else {
                    copy_entry(source, &destination, &cancellation, &mut tracker)
                };
                match copy_result {
                    Ok(()) => {
                        tracker.set_phase(FileOperationPhase::DeletingSource, true);
                        match remove_entry_with_progress(source, &mut tracker) {
                            Ok(()) => items.push(FileOperationItemResult::completed(
                                source.clone(),
                                destination,
                            )),
                            Err(error) => items.push(FileOperationItemResult::failed(
                                source.clone(),
                                Some(destination),
                                format!("复制完成，但移除源项目失败：{error}"),
                            )),
                        }
                    }
                    Err(StepError::Cancelled) => {
                        cleanup_partial_destination(&destination);
                        items.push(FileOperationItemResult::cancelled(
                            source.clone(),
                            Some(destination),
                        ));
                    }
                    Err(StepError::Failed(error)) => {
                        cleanup_partial_destination(&destination);
                        items.push(FileOperationItemResult::failed(
                            source.clone(),
                            Some(destination),
                            error,
                        ));
                    }
                }
            }
            Err(error) => items.push(FileOperationItemResult::failed(
                source.clone(),
                Some(destination),
                format!("移动失败：{error}"),
            )),
        }
    }

    let cancelled = cancellation.is_cancelled();
    let success = !cancelled
        && !items.is_empty()
        && items
            .iter()
            .all(|item| item.status == FileOperationItemStatus::Completed);
    tracker.finish(success);
    FileOperationOutcome { cancelled, items }
}

pub fn recycle_entries_with_progress(
    sources: &[PathBuf],
    cancellation: FileOperationCancellation,
    mut progress: impl FnMut(FileOperationProgress),
) -> FileOperationOutcome {
    let sources = normalized_sources(sources);
    let mut tracker = ProgressTracker::new(FileOperationKind::Recycle, &mut progress);
    if sources.is_empty() {
        return FileOperationOutcome::default();
    }

    let mut items = Vec::new();
    let mut scanned = Vec::new();
    for source in &sources {
        if cancellation.is_cancelled() {
            items.push(FileOperationItemResult::cancelled(source.clone(), None));
            continue;
        }
        tracker.begin_scan(source);
        match scan_source(source, &cancellation, &mut tracker, false) {
            Ok(scan) => scanned.push((source.clone(), scan)),
            Err(StepError::Cancelled) => {
                items.push(FileOperationItemResult::cancelled(source.clone(), None));
            }
            Err(StepError::Failed(error)) => {
                items.push(FileOperationItemResult::failed(source.clone(), None, error));
            }
        }
    }

    tracker.begin_recycle(scanned.len() as u64);

    for (source, _) in scanned {
        if cancellation.is_cancelled() {
            items.push(FileOperationItemResult::cancelled(source, None));
            continue;
        }
        tracker.start_item(&source, None);
        match crate::fs::recycle_entry(&source) {
            Ok(()) => {
                tracker.complete_item();
                items.push(FileOperationItemResult {
                    source,
                    destination: None,
                    status: FileOperationItemStatus::Completed,
                    error: None,
                });
            }
            Err(error) => items.push(FileOperationItemResult::failed(source, None, error)),
        }
    }

    let cancelled = cancellation.is_cancelled();
    let success = !cancelled
        && !items.is_empty()
        && items
            .iter()
            .all(|item| item.status == FileOperationItemStatus::Completed);
    tracker.finish(success);
    FileOperationOutcome { cancelled, items }
}

fn normalized_sources(sources: &[PathBuf]) -> Vec<PathBuf> {
    let mut sources = sources.to_vec();
    sources.sort();
    sources.dedup();
    sources
}

fn all_failed(sources: &[PathBuf], error: &str) -> FileOperationOutcome {
    FileOperationOutcome {
        cancelled: false,
        items: sources
            .iter()
            .map(|source| FileOperationItemResult::failed(source.clone(), None, error))
            .collect(),
    }
}

fn prepare_destination(source: &Path, destination_dir: &Path) -> Result<PathBuf, String> {
    let name = source
        .file_name()
        .ok_or_else(|| "不能复制或移动根目录".to_string())?;
    if source.is_dir() {
        let source_dir =
            dunce::canonicalize(source).map_err(|error| format!("无法读取源文件夹：{error}"))?;
        let target_dir = dunce::canonicalize(destination_dir)
            .map_err(|error| format!("无法打开目标文件夹：{error}"))?;
        if target_dir
            .ancestors()
            .any(|ancestor| crate::platform::paths_equal(&source_dir, ancestor))
        {
            return Err("不能把文件夹复制或移动到自身内部".to_string());
        }
    }
    Ok(unique_destination(destination_dir, name))
}

fn scan_source(
    source: &Path,
    cancellation: &FileOperationCancellation,
    tracker: &mut ProgressTracker<'_>,
    reject_symlinks: bool,
) -> Result<ScanSummary, StepError> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| StepError::Failed(format!("无法读取源项目：{error}")))?;
    if metadata.file_type().is_symlink() {
        if reject_symlinks {
            return Err(StepError::Failed("暂不支持复制或移动符号链接".to_string()));
        }
        tracker.scanned(1, 0, source);
        return Ok(ScanSummary { items: 1, bytes: 0 });
    }
    if metadata.is_file() {
        tracker.scanned(1, metadata.len(), source);
        return Ok(ScanSummary {
            items: 1,
            bytes: metadata.len(),
        });
    }
    if !metadata.is_dir() {
        return Ok(ScanSummary { items: 1, bytes: 0 });
    }

    let mut summary = ScanSummary::default();
    for entry in WalkDir::new(source).follow_links(false) {
        if cancellation.is_cancelled() {
            return Err(StepError::Cancelled);
        }
        let entry = entry.map_err(|error| StepError::Failed(format!("无法统计源目录：{error}")))?;
        if entry.file_type().is_symlink() && reject_symlinks {
            return Err(StepError::Failed("暂不支持复制或移动符号链接".to_string()));
        }
        summary.items = summary.items.saturating_add(1);
        if entry.file_type().is_file() {
            summary.bytes = summary
                .bytes
                .saturating_add(entry.metadata().map(|metadata| metadata.len()).unwrap_or(0));
        }
        tracker.scanned(summary.items, summary.bytes, entry.path());
    }
    Ok(summary)
}

fn clone_candidate(scan: ScanSummary) -> bool {
    scan.items <= FAST_CLONE_MAX_ITEMS && scan.bytes <= FAST_CLONE_MAX_BYTES
}

#[cfg(target_os = "macos")]
fn temp_clone_path(destination: &Path) -> PathBuf {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let id = NEXT_TEMP_CLONE_ID.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".kite-clone-{}-{id}.tmp", std::process::id()))
}

pub(crate) fn try_fast_clone(source: &Path, destination: &Path) -> FastCloneOutcome {
    let metadata = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) => return FastCloneOutcome::Failed(format!("无法读取源项目：{error}")),
    };
    if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
        return FastCloneOutcome::Unsupported;
    }
    if destination.exists() {
        return FastCloneOutcome::Failed("目标已存在，拒绝覆盖".to_string());
    }

    #[cfg(target_os = "macos")]
    {
        clonefile_atomically(source, destination)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (source, destination);
        FastCloneOutcome::Unsupported
    }
}

#[cfg(target_os = "macos")]
fn clonefile_atomically(source: &Path, destination: &Path) -> FastCloneOutcome {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    fn c_path(path: &Path) -> Result<CString, String> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "路径包含无效的 NUL 字节".to_string())
    }

    let source = match c_path(source) {
        Ok(path) => path,
        Err(error) => return FastCloneOutcome::Failed(error),
    };
    let temporary = temp_clone_path(destination);
    let temporary_c = match c_path(&temporary) {
        Ok(path) => path,
        Err(error) => return FastCloneOutcome::Failed(error),
    };
    let destination_c = match c_path(destination) {
        Ok(path) => path,
        Err(error) => return FastCloneOutcome::Failed(error),
    };

    // clonefile makes APFS a copy-on-write snapshot without exposing a partially copied tree.
    // The temporary name keeps the destination path absent until the whole clone is complete.
    let cloned = unsafe { libc::clonefile(source.as_ptr(), temporary_c.as_ptr(), 0) };
    if cloned != 0 {
        let error = std::io::Error::last_os_error();
        cleanup_partial_destination(&temporary);
        return match error.raw_os_error() {
            Some(code)
                if code == libc::ENOTSUP
                    || code == libc::EOPNOTSUPP
                    || code == libc::EXDEV
                    || code == libc::ENOSYS =>
            {
                FastCloneOutcome::Unsupported
            }
            _ => FastCloneOutcome::Failed(format!("无法创建 APFS 克隆：{error}")),
        };
    }

    let renamed = unsafe {
        libc::renamex_np(
            temporary_c.as_ptr(),
            destination_c.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if renamed == 0 {
        return FastCloneOutcome::Cloned;
    }
    let error = std::io::Error::last_os_error();
    cleanup_partial_destination(&temporary);
    FastCloneOutcome::Failed(format!("无法提交克隆目标：{error}"))
}

fn copy_entry(
    source: &Path,
    destination: &Path,
    cancellation: &FileOperationCancellation,
    tracker: &mut ProgressTracker<'_>,
) -> Result<(), StepError> {
    if cancellation.is_cancelled() {
        return Err(StepError::Cancelled);
    }
    tracker.start_item(source, Some(destination));
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| StepError::Failed(format!("无法读取源项目：{error}")))?;
    if metadata.file_type().is_symlink() {
        return Err(StepError::Failed("暂不支持复制或移动符号链接".to_string()));
    }
    if metadata.is_dir() {
        fs::create_dir(destination)
            .map_err(|error| StepError::Failed(format!("无法创建目标文件夹：{error}")))?;
        copy_directory_bounded(
            source,
            destination,
            metadata.permissions(),
            cancellation,
            tracker,
        )
    } else {
        copy_file(source, destination, &metadata, cancellation, tracker)?;
        tracker.complete_item();
        Ok(())
    }
}

fn copy_directory_bounded(
    source: &Path,
    destination: &Path,
    permissions: fs::Permissions,
    cancellation: &FileOperationCancellation,
    tracker: &mut ProgressTracker<'_>,
) -> Result<(), StepError> {
    let mut plan = CopyPlan::default();
    plan.directories.push(DirectoryTask {
        destination: destination.to_path_buf(),
        permissions,
    });
    collect_copy_plan(source, destination, cancellation, &mut plan)?;

    for directory in &plan.directories[1..] {
        if cancellation.is_cancelled() {
            return Err(StepError::Cancelled);
        }
        fs::create_dir(&directory.destination)
            .map_err(|error| StepError::Failed(format!("无法创建目标文件夹：{error}")))?;
    }

    let base_items = tracker.state.completed_items;
    let base_bytes = tracker.state.completed_bytes;
    let total_bytes = plan.files.iter().map(|task| task.bytes).sum::<u64>();
    let worker_count = plan
        .files
        .len()
        .min(
            std::thread::available_parallelism()
                .map(usize::from)
                .unwrap_or(1),
        )
        .min(MAX_COPY_WORKERS);

    if worker_count <= 1 {
        for task in &plan.files {
            if cancellation.is_cancelled() {
                return Err(StepError::Cancelled);
            }
            let metadata = fs::symlink_metadata(&task.source)
                .map_err(|error| StepError::Failed(format!("无法读取源项目：{error}")))?;
            copy_file(
                &task.source,
                &task.destination,
                &metadata,
                cancellation,
                tracker,
            )?;
            tracker.complete_item();
        }
    } else {
        copy_files_bounded(
            &plan.files,
            cancellation,
            tracker,
            base_items,
            base_bytes,
            worker_count,
        )?;
    }

    for directory in plan.directories.iter().rev() {
        let _ = fs::set_permissions(&directory.destination, directory.permissions.clone());
    }
    let completed_directories = plan.directories.len() as u64;
    if worker_count <= 1 {
        tracker.complete_work(completed_directories, 0);
    } else {
        tracker.complete_work(
            completed_directories,
            total_bytes.saturating_sub(tracker.state.completed_bytes.saturating_sub(base_bytes)),
        );
    }
    Ok(())
}

fn collect_copy_plan(
    source: &Path,
    destination: &Path,
    cancellation: &FileOperationCancellation,
    plan: &mut CopyPlan,
) -> Result<(), StepError> {
    let mut entries = fs::read_dir(source)
        .map_err(|error| StepError::Failed(format!("无法读取源文件夹：{error}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| StepError::Failed(format!("读取源文件夹失败：{error}")))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if cancellation.is_cancelled() {
            return Err(StepError::Cancelled);
        }
        let child_source = entry.path();
        let child_destination = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&child_source)
            .map_err(|error| StepError::Failed(format!("无法读取源项目：{error}")))?;
        if metadata.file_type().is_symlink() {
            return Err(StepError::Failed("暂不支持复制或移动符号链接".to_string()));
        }
        if metadata.is_dir() {
            plan.directories.push(DirectoryTask {
                destination: child_destination.clone(),
                permissions: metadata.permissions(),
            });
            collect_copy_plan(&child_source, &child_destination, cancellation, plan)?;
        } else if metadata.is_file() {
            plan.files.push(FileTask {
                source: child_source,
                destination: child_destination,
                bytes: metadata.len(),
                permissions: metadata.permissions(),
            });
        } else {
            return Err(StepError::Failed(
                "源文件夹包含不支持的特殊文件".to_string(),
            ));
        }
    }
    Ok(())
}

fn copy_files_bounded(
    files: &[FileTask],
    cancellation: &FileOperationCancellation,
    tracker: &mut ProgressTracker<'_>,
    base_items: u64,
    base_bytes: u64,
    worker_count: usize,
) -> Result<(), StepError> {
    let next = AtomicUsize::new(0);
    let progress = ParallelCopyProgress::default();
    let failed = AtomicBool::new(false);
    let first_error = Mutex::new(None::<String>);

    std::thread::scope(|scope| {
        let mut workers = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            workers.push(scope.spawn(|| {
                loop {
                    if cancellation.is_cancelled() || failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(task) = files.get(index) else {
                        break;
                    };
                    let metadata = match fs::symlink_metadata(&task.source) {
                        Ok(metadata) => metadata,
                        Err(error) => {
                            failed.store(true, Ordering::Relaxed);
                            *first_error
                                .lock()
                                .unwrap_or_else(|poison| poison.into_inner()) =
                                Some(format!("无法读取源项目：{error}"));
                            break;
                        }
                    };
                    let result = copy_file_contents(
                        &task.source,
                        &task.destination,
                        &metadata,
                        || cancellation.is_cancelled() || failed.load(Ordering::Relaxed),
                        |count| {
                            let _ = progress.bytes.fetch_add(count, Ordering::Relaxed);
                        },
                    );
                    match result {
                        Ok(()) => {
                            match fs::set_permissions(&task.destination, task.permissions.clone()) {
                                Ok(()) => {
                                    progress.items.fetch_add(1, Ordering::Relaxed);
                                }
                                Err(error) => {
                                    failed.store(true, Ordering::Relaxed);
                                    *first_error
                                        .lock()
                                        .unwrap_or_else(|poison| poison.into_inner()) =
                                        Some(format!("无法保留文件权限：{error}"));
                                    break;
                                }
                            }
                        }
                        Err(StepError::Cancelled) => break,
                        Err(StepError::Failed(error)) => {
                            failed.store(true, Ordering::Relaxed);
                            *first_error
                                .lock()
                                .unwrap_or_else(|poison| poison.into_inner()) = Some(error);
                            break;
                        }
                    }
                }
            }));
        }

        while workers.iter().any(|worker| !worker.is_finished()) {
            tracker.sync_parallel_work(base_items, base_bytes, &progress);
            std::thread::sleep(Duration::from_millis(10));
        }
        for worker in workers {
            if worker.join().is_err() {
                failed.store(true, Ordering::Relaxed);
                let mut slot = first_error
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                if slot.is_none() {
                    *slot = Some("复制工作线程异常退出".to_string());
                }
            }
        }
    });

    tracker.sync_parallel_work(base_items, base_bytes, &progress);
    if cancellation.is_cancelled() {
        return Err(StepError::Cancelled);
    }
    if let Some(error) = first_error
        .into_inner()
        .unwrap_or_else(|poison| poison.into_inner())
    {
        return Err(StepError::Failed(error));
    }
    Ok(())
}

fn copy_file(
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
    cancellation: &FileOperationCancellation,
    tracker: &mut ProgressTracker<'_>,
) -> Result<(), StepError> {
    copy_file_contents(
        source,
        destination,
        metadata,
        || cancellation.is_cancelled(),
        |bytes| tracker.advance_bytes(bytes),
    )
}

fn copy_file_contents(
    source: &Path,
    destination: &Path,
    metadata: &fs::Metadata,
    cancelled: impl Fn() -> bool,
    mut advance_bytes: impl FnMut(u64),
) -> Result<(), StepError> {
    let mut input = File::open(source)
        .map_err(|error| StepError::Failed(format!("无法打开源文件：{error}")))?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)
        .map_err(|error| StepError::Failed(format!("无法创建目标文件：{error}")))?;
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    loop {
        if cancelled() {
            return Err(StepError::Cancelled);
        }
        let read = input
            .read(&mut buffer)
            .map_err(|error| StepError::Failed(format!("读取源文件失败：{error}")))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|error| StepError::Failed(format!("写入目标文件失败：{error}")))?;
        advance_bytes(read as u64);
    }
    output
        .flush()
        .map_err(|error| StepError::Failed(format!("写入目标文件失败：{error}")))?;
    fs::set_permissions(destination, metadata.permissions())
        .map_err(|error| StepError::Failed(format!("无法保留文件权限：{error}")))?;
    Ok(())
}

fn remove_entry_with_progress(
    path: &Path,
    tracker: &mut ProgressTracker<'_>,
) -> Result<(), String> {
    tracker.start_item(path, None);
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("无法读取待删除项目：{error}"))?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        let mut entries = fs::read_dir(path)
            .map_err(|error| format!("无法读取待删除目录：{error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("读取待删除目录失败：{error}"))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            remove_entry_with_progress(&entry.path(), tracker)?;
        }
        fs::remove_dir(path).map_err(|error| format!("无法删除源目录：{error}"))
    } else {
        fs::remove_file(path).map_err(|error| format!("无法删除源文件：{error}"))
    }
}

fn cleanup_partial_destination(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else if path.exists() {
        let _ = fs::remove_file(path);
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    crate::platform::paths_equal(left, right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "kite-file-operation-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("create test root");
        root
    }

    #[test]
    fn copy_reports_determinate_item_and_byte_progress() {
        let root = test_root("copy-progress");
        let source = root.join("source");
        let destination = root.join("destination");
        fs::create_dir_all(&source).expect("create source");
        fs::create_dir(&destination).expect("create destination");
        fs::write(source.join("one.txt"), vec![1_u8; 32 * 1024]).expect("write one");
        fs::write(source.join("two.txt"), vec![2_u8; 16 * 1024]).expect("write two");
        let mut snapshots = Vec::new();

        let outcome = copy_entries_with_progress(
            std::slice::from_ref(&source),
            &destination,
            FileOperationCancellation::default(),
            |progress| snapshots.push(progress),
        );

        assert!(outcome.is_success());
        let final_progress = snapshots.last().expect("progress snapshot");
        assert_eq!(final_progress.total_items, Some(3));
        assert_eq!(final_progress.total_bytes, Some(48 * 1024));
        assert_eq!(final_progress.completed_items, 3);
        assert_eq!(final_progress.completed_bytes, 48 * 1024);
        assert!(destination.join("source").join("one.txt").is_file());
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn pre_cancelled_copy_does_not_create_destination_contents() {
        let root = test_root("cancel");
        let source = root.join("source.txt");
        let destination = root.join("destination");
        fs::write(&source, vec![7_u8; 64 * 1024]).expect("write source");
        fs::create_dir(&destination).expect("create destination");
        let cancellation = FileOperationCancellation::default();
        cancellation.cancel();

        let outcome = copy_entries_with_progress(
            std::slice::from_ref(&source),
            &destination,
            cancellation,
            |_| {},
        );

        assert!(outcome.cancelled);
        assert_eq!(outcome.items.len(), 1);
        assert_eq!(outcome.items[0].status, FileOperationItemStatus::Cancelled);
        assert!(!destination.join("source.txt").exists());
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn cancellation_from_progress_callback_stops_before_writing_files() {
        let root = test_root("cancel-callback");
        let source = root.join("source");
        let destination = root.join("destination");
        fs::create_dir(&source).expect("create source");
        fs::create_dir(&destination).expect("create destination");
        fs::write(source.join("large.bin"), vec![3_u8; 64 * 1024]).expect("write source");
        let cancellation = FileOperationCancellation::default();
        let cancellation_for_callback = cancellation.clone();

        let outcome = copy_entries_with_progress(
            std::slice::from_ref(&source),
            &destination,
            cancellation,
            |progress| {
                if progress.phase == FileOperationPhase::Transferring {
                    cancellation_for_callback.cancel();
                }
            },
        );

        assert!(outcome.cancelled);
        assert_eq!(outcome.items[0].status, FileOperationItemStatus::Cancelled);
        assert!(!destination.join("source").exists());
        fs::remove_dir_all(root).expect("clean test root");
    }
    #[test]
    fn scan_cancellation_keeps_every_selected_source_in_the_outcome() {
        let root = test_root("cancel-scan");
        let first = root.join("first.txt");
        let second = root.join("second");
        let destination = root.join("destination");
        fs::write(&first, b"first").expect("write first source");
        fs::create_dir(&second).expect("create second source");
        fs::write(second.join("nested.txt"), b"nested").expect("write nested source");
        fs::create_dir(&destination).expect("create destination");
        let cancellation = FileOperationCancellation::default();
        let cancellation_for_callback = cancellation.clone();
        let second_for_callback = second.clone();

        let outcome =
            copy_entries_with_progress(&[first, second], &destination, cancellation, |progress| {
                if progress.phase == FileOperationPhase::Scanning
                    && progress.current_source.as_deref() == Some(second_for_callback.as_path())
                {
                    cancellation_for_callback.cancel();
                }
            });

        assert!(outcome.cancelled);
        assert_eq!(outcome.items.len(), 2);
        assert!(
            outcome
                .items
                .iter()
                .all(|item| item.status == FileOperationItemStatus::Cancelled)
        );
        assert!(!destination.join("first.txt").exists());
        assert!(!destination.join("second").exists());
        fs::remove_dir_all(root).expect("clean test root");
    }
    #[test]
    fn copy_continues_after_one_missing_source() {
        let root = test_root("partial");
        let missing = root.join("missing.txt");
        let source = root.join("present.txt");
        let destination = root.join("destination");
        fs::write(&source, b"present").expect("write source");
        fs::create_dir(&destination).expect("create destination");
        let sources = vec![missing, source];

        let outcome = copy_entries_with_progress(
            &sources,
            &destination,
            FileOperationCancellation::default(),
            |_| {},
        );

        assert!(!outcome.cancelled);
        assert_eq!(outcome.completed_count(), 1);
        assert_eq!(outcome.failed_count(), 1);
        assert_eq!(outcome.unfinished_sources().len(), 1);
        assert!(destination.join("present.txt").is_file());
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn same_volume_move_uses_fast_rename_without_scanning() {
        let root = test_root("move-fast");
        let source = root.join("source.txt");
        let destination = root.join("destination");
        fs::write(&source, b"move me").expect("write source");
        fs::create_dir(&destination).expect("create destination");
        let mut snapshots = Vec::new();

        let outcome = move_entries_with_progress(
            std::slice::from_ref(&source),
            &destination,
            FileOperationCancellation::default(),
            |progress| snapshots.push(progress),
        );

        assert!(outcome.is_success());
        assert!(!source.exists());
        assert!(destination.join("source.txt").is_file());
        assert!(snapshots.iter().all(|progress| {
            progress.phase != FileOperationPhase::Scanning
                || progress.current_source.as_deref() == Some(source.as_path())
        }));
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[test]
    fn bounded_directory_copy_reports_every_item_and_byte() {
        let root = test_root("bounded-copy");
        let source = root.join("source");
        let destination = root.join("destination");
        fs::create_dir(&source).expect("create source");
        fs::create_dir(&destination).expect("create destination");
        let payload = vec![7_u8; 64];
        for index in 0..48 {
            fs::write(source.join(format!("item-{index:03}.bin")), &payload)
                .expect("write source file");
        }
        let mut snapshots = Vec::new();
        let cancellation = FileOperationCancellation::default();
        let mut record_progress = |progress| snapshots.push(progress);
        let mut tracker = ProgressTracker::new(FileOperationKind::Copy, &mut record_progress);
        tracker.begin_transfer(49, 48 * payload.len() as u64);

        copy_directory_bounded(
            &source,
            &destination,
            fs::metadata(&source)
                .expect("source metadata")
                .permissions(),
            &cancellation,
            &mut tracker,
        )
        .expect("copy bounded directory");

        let completed_items = tracker.state.completed_items;
        let completed_bytes = tracker.state.completed_bytes;
        assert_eq!(completed_items, 49);
        assert_eq!(completed_bytes, 48 * payload.len() as u64);
        for index in 0..48 {
            assert_eq!(
                fs::read(destination.join(format!("item-{index:03}.bin")))
                    .expect("read copied file"),
                payload
            );
        }
        drop(tracker);
        drop(record_progress);
        let last = snapshots.last().expect("progress snapshot");
        assert_eq!(last.completed_items, 49);
        assert_eq!(last.completed_bytes, 48 * payload.len() as u64);
        fs::remove_dir_all(root).expect("clean test root");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apfs_clone_commits_complete_tree_without_temporary_residue() {
        let root = test_root("apfs-clone");
        let source = root.join("source");
        let destination = root.join("destination");
        fs::create_dir(&source).expect("create source");
        fs::write(source.join("one.txt"), b"one").expect("write source file");
        fs::create_dir(source.join("nested")).expect("create nested source");
        fs::write(source.join("nested/two.txt"), b"two").expect("write nested source file");

        assert_eq!(
            try_fast_clone(&source, &destination),
            FastCloneOutcome::Cloned
        );
        assert_eq!(fs::read(destination.join("one.txt")).unwrap(), b"one");
        assert_eq!(
            fs::read(destination.join("nested/two.txt")).unwrap(),
            b"two"
        );
        assert!(fs::read_dir(&root).expect("read root").all(|entry| {
            !entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .starts_with(".kite-clone-")
        }));
        fs::remove_dir_all(root).expect("clean test root");
    }
}
