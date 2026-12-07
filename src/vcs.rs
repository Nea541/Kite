use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use crate::fs::{FileEntry, VcsStatus, worse_status};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
struct VcsPathStatus {
    path: PathBuf,
    status: VcsStatus,
}

#[derive(Clone, Debug, Default)]
pub struct VcsSnapshot {
    git: Vec<VcsPathStatus>,
    svn: Vec<VcsPathStatus>,
    git_available: bool,
    svn_available: bool,
}

impl VcsSnapshot {
    pub fn git_available(&self) -> bool {
        self.git_available
    }

    pub fn svn_available(&self) -> bool {
        self.svn_available
    }

    #[cfg(feature = "performance")]
    pub fn git_status_count(&self) -> usize {
        self.git.len()
    }

    #[cfg(feature = "performance")]
    pub fn svn_status_count(&self) -> usize {
        self.svn.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsTool {
    Git,
    Svn,
}

impl VcsTool {
    pub fn label(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Svn => "SVN",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VcsOperation {
    Add,
    Unstage,
    Commit(String),
    Pull,
    Push,
    Fetch,
    Revert,
    Clean,
    Update,
    Lock,
    Unlock,
    Cleanup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsQuery {
    Diff,
    Log,
}

impl VcsQuery {
    pub fn label(self) -> &'static str {
        match self {
            Self::Diff => "差异",
            Self::Log => "日志",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitChangeCounts {
    pub modified: usize,
    pub added: usize,
    pub deleted: usize,
    pub renamed: usize,
    pub untracked: usize,
    pub conflicted: usize,
}

impl GitChangeCounts {
    pub fn is_clean(&self) -> bool {
        self.modified == 0
            && self.added == 0
            && self.deleted == 0
            && self.renamed == 0
            && self.untracked == 0
            && self.conflicted == 0
    }

    fn record(&mut self, status: VcsStatus) {
        match status {
            VcsStatus::Modified | VcsStatus::PropertyModified => self.modified += 1,
            VcsStatus::Added => self.added += 1,
            VcsStatus::Deleted | VcsStatus::Missing => self.deleted += 1,
            VcsStatus::Renamed => self.renamed += 1,
            VcsStatus::Untracked => self.untracked += 1,
            VcsStatus::Conflicted => self.conflicted += 1,
            VcsStatus::Ignored | VcsStatus::External => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommitSummary {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub timestamp_unix_ms: i64,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepoSummary {
    pub root: PathBuf,
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub operation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitPreviewSummary {
    pub path: PathBuf,
    pub is_directory: bool,
    pub repo: GitRepoSummary,
    pub staged_status: Option<VcsStatus>,
    pub unstaged_status: Option<VcsStatus>,
    pub last_commit: Option<GitCommitSummary>,
    pub added_lines: u64,
    pub deleted_lines: u64,
    pub changes: GitChangeCounts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitLineChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitLineStatus {
    pub kind: GitLineChangeKind,
    /// Gutter line in the current worktree. For deletions this is the insertion point.
    pub line_number: u32,
    pub old_line_number: Option<u32>,
}

pub fn load_vcs_snapshot(view_root: &Path) -> VcsSnapshot {
    let (git_available, git) = git_statuses(view_root);
    let (svn_available, svn) = svn_statuses(view_root);
    VcsSnapshot {
        git,
        svn,
        git_available,
        svn_available,
    }
}

pub fn apply_statuses(entries: &mut [FileEntry], view_root: &Path, snapshot: &VcsSnapshot) {
    let (git_exact, git_directories) = index_statuses(&snapshot.git, view_root);
    let (svn_exact, svn_directories) = index_statuses(&snapshot.svn, view_root);

    for entry in entries {
        let key = path_key(&entry.path);
        let git_aggregate = entry
            .is_dir()
            .then(|| git_directories.get(&key).copied())
            .flatten();
        let svn_aggregate = entry
            .is_dir()
            .then(|| svn_directories.get(&key).copied())
            .flatten();
        entry.git_status = worse_status(git_exact.get(&key).copied(), git_aggregate);
        entry.svn_status = worse_status(svn_exact.get(&key).copied(), svn_aggregate);
    }
}

fn index_statuses(
    statuses: &[VcsPathStatus],
    view_root: &Path,
) -> (HashMap<String, VcsStatus>, HashMap<String, VcsStatus>) {
    let mut exact = HashMap::new();
    let mut directories = HashMap::new();

    for item in statuses {
        let Ok(relative) = item.path.strip_prefix(view_root) else {
            continue;
        };
        let mut components = relative.components();
        let Some(first) = components.next() else {
            continue;
        };
        if !matches!(first, Component::Normal(_)) {
            continue;
        }

        merge_status(&mut exact, path_key(&item.path), item.status);

        if components.next().is_some() {
            let directory = view_root.join(first.as_os_str());
            merge_status(&mut directories, path_key(&directory), item.status);
        }
    }

    (exact, directories)
}

fn merge_status(map: &mut HashMap<String, VcsStatus>, key: String, status: VcsStatus) {
    let merged = worse_status(map.get(&key).copied(), Some(status));
    if let Some(merged) = merged {
        map.insert(key, merged);
    }
}

fn git_statuses(view_root: &Path) -> (bool, Vec<VcsPathStatus>) {
    let Some(root_output) = run_command("git", view_root, &["rev-parse", "--show-toplevel"]) else {
        return (false, Vec::new());
    };
    if !root_output.status.success() {
        return (false, Vec::new());
    }

    let root_text = String::from_utf8_lossy(&root_output.stdout)
        .trim()
        .to_string();
    if root_text.is_empty() {
        return (false, Vec::new());
    }
    let root = dunce::canonicalize(&root_text).unwrap_or_else(|_| PathBuf::from(root_text));

    let Some(status_output) = run_command(
        "git",
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--",
            ".",
        ],
    ) else {
        return (true, Vec::new());
    };
    if !status_output.status.success() {
        return (true, Vec::new());
    }

    (true, parse_git_status(&status_output.stdout, &root))
}

fn svn_statuses(view_root: &Path) -> (bool, Vec<VcsPathStatus>) {
    let Some(info_output) = run_command(
        "svn",
        view_root,
        &["info", "--show-item", "wc-root", "--non-interactive"],
    ) else {
        return (false, Vec::new());
    };
    if !info_output.status.success()
        || String::from_utf8_lossy(&info_output.stdout)
            .trim()
            .is_empty()
    {
        return (false, Vec::new());
    }

    let Some(output) = run_command(
        "svn",
        view_root,
        &["status", "--non-interactive", "--ignore-externals", "."],
    ) else {
        return (true, Vec::new());
    };
    if !output.status.success() {
        return (true, Vec::new());
    }
    (true, parse_svn_status(&output.stdout, view_root))
}

fn parse_git_status(output: &[u8], root: &Path) -> Vec<VcsPathStatus> {
    let mut statuses = Vec::new();
    let mut records = output.split(|byte| *byte == 0);

    while let Some(record) = records.next() {
        if record.len() < 4 || record.get(2) != Some(&b' ') {
            continue;
        }
        let code = &record[..2];
        let path = String::from_utf8_lossy(&record[3..]).into_owned();
        if code.contains(&b'R') || code.contains(&b'C') {
            let _ = records.next();
        }
        if let Some(status) = git_status_from_code(code) {
            statuses.push(VcsPathStatus {
                path: root.join(path),
                status,
            });
        }
    }

    statuses
}

fn parse_svn_status(output: &[u8], view_root: &Path) -> Vec<VcsPathStatus> {
    let mut statuses = Vec::new();
    let text = String::from_utf8_lossy(output);

    for line in text.lines() {
        if line.len() < 8 {
            continue;
        }
        let item_code = line.as_bytes()[0] as char;
        let property_code = line.as_bytes()[1] as char;
        let path = line[8..].trim();
        if path.is_empty() {
            continue;
        }
        if let Some(status) = svn_status_from_codes(item_code, property_code) {
            statuses.push(VcsPathStatus {
                path: resolve_path(view_root, path),
                status,
            });
        }
    }

    statuses
}

fn git_status_from_code(code: &[u8]) -> Option<VcsStatus> {
    if code.contains(&b'?') {
        Some(VcsStatus::Untracked)
    } else if code.contains(&b'!') {
        Some(VcsStatus::Ignored)
    } else if code.contains(&b'U') {
        Some(VcsStatus::Conflicted)
    } else if code.contains(&b'R') {
        Some(VcsStatus::Renamed)
    } else if code.contains(&b'D') {
        Some(VcsStatus::Deleted)
    } else if code.contains(&b'A') || code.contains(&b'C') {
        Some(VcsStatus::Added)
    } else if code.contains(&b'M') || code.contains(&b'T') {
        Some(VcsStatus::Modified)
    } else {
        None
    }
}

fn svn_status_from_codes(item_code: char, property_code: char) -> Option<VcsStatus> {
    match item_code {
        'M' => Some(VcsStatus::Modified),
        'A' => Some(VcsStatus::Added),
        'D' => Some(VcsStatus::Deleted),
        'R' => Some(VcsStatus::Renamed),
        'C' => Some(VcsStatus::Conflicted),
        '?' => Some(VcsStatus::Untracked),
        '!' => Some(VcsStatus::Missing),
        'I' => Some(VcsStatus::Ignored),
        'X' => Some(VcsStatus::External),
        '~' => Some(VcsStatus::Missing),
        ' ' if property_code == 'M' => Some(VcsStatus::PropertyModified),
        _ if property_code == 'M' => Some(VcsStatus::PropertyModified),
        _ => None,
    }
}

fn resolve_path(base: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

fn path_key(path: &Path) -> String {
    let value = path.to_string_lossy();
    #[cfg(target_os = "windows")]
    {
        value.replace('/', "\\").to_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        value.into_owned()
    }
}

trait GitCommandRunner {
    fn output(&self, current_dir: &Path, args: &[&str]) -> Option<Output>;
}

struct SystemGitCommandRunner;

impl GitCommandRunner for SystemGitCommandRunner {
    fn output(&self, current_dir: &Path, args: &[&str]) -> Option<Output> {
        run_command("git", current_dir, args)
    }
}

pub fn git_preview_summary(path: &Path) -> Result<Option<GitPreviewSummary>, String> {
    if path.is_dir() {
        dir_git_summary(path)
    } else {
        file_git_summary(path)
    }
}

pub fn file_git_summary(path: &Path) -> Result<Option<GitPreviewSummary>, String> {
    load_git_preview_summary_with(path, false, &SystemGitCommandRunner)
}

pub fn dir_git_summary(path: &Path) -> Result<Option<GitPreviewSummary>, String> {
    load_git_preview_summary_with(path, true, &SystemGitCommandRunner)
}

fn load_git_preview_summary_with(
    path: &Path,
    is_directory: bool,
    runner: &dyn GitCommandRunner,
) -> Result<Option<GitPreviewSummary>, String> {
    let path = preview_absolute_path(path);
    let Some(root) = detect_git_repository_root(&path, is_directory) else {
        return Ok(None);
    };
    let relative = git_relative_path(&root, &path);
    let repo = load_git_repo_summary(&root, runner)?;
    let status_output = required_git_output(
        runner,
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            relative.as_str(),
        ],
    )?;
    if !status_output.status.success() {
        return Err(output_error("Git 状态", &status_output));
    }
    let statuses = parse_git_preview_status(&status_output.stdout, &root);
    let selected = if is_directory {
        None
    } else {
        statuses
            .iter()
            .find(|record| path_key(&record.path) == path_key(&path))
    };
    let mut changes = GitChangeCounts::default();
    for record in &statuses {
        changes.record(record.status);
    }
    let (added_lines, deleted_lines) = load_git_diff_stats(&root, &relative, runner);
    let last_commit = load_git_last_commit(&root, &relative, runner);

    Ok(Some(GitPreviewSummary {
        path,
        is_directory,
        repo,
        staged_status: selected.and_then(|record| record.staged_status),
        unstaged_status: selected.and_then(|record| record.unstaged_status),
        last_commit,
        added_lines,
        deleted_lines,
        changes,
    }))
}

pub fn file_line_status(path: &Path) -> Result<Option<Vec<GitLineStatus>>, String> {
    load_git_line_status_with(path, &SystemGitCommandRunner)
}

fn load_git_line_status_with(
    path: &Path,
    runner: &dyn GitCommandRunner,
) -> Result<Option<Vec<GitLineStatus>>, String> {
    let path = preview_absolute_path(path);
    let Some(root) = detect_git_repository_root(&path, false) else {
        return Ok(None);
    };
    let relative = git_relative_path(&root, &path);
    let output = required_git_output(
        runner,
        &root,
        &[
            "diff",
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "HEAD",
            "--",
            relative.as_str(),
        ],
    )?;
    if !output.status.success() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(parse_git_line_status(&String::from_utf8_lossy(
        &output.stdout,
    ))))
}

fn preview_absolute_path(path: &Path) -> PathBuf {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|current| current.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    dunce::canonicalize(&path).unwrap_or(path)
}

fn detect_git_repository_root(path: &Path, is_directory: bool) -> Option<PathBuf> {
    let start = if is_directory { path } else { path.parent()? };
    start
        .ancestors()
        .find(|candidate| candidate.join(".git").exists())
        .map(|candidate| dunce::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf()))
}

fn git_relative_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(Path::new("."));
    if relative.as_os_str().is_empty() {
        ".".to_string()
    } else {
        relative.to_string_lossy().into_owned()
    }
}

fn required_git_output(
    runner: &dyn GitCommandRunner,
    current_dir: &Path,
    args: &[&str],
) -> Result<Output, String> {
    runner
        .output(current_dir, args)
        .ok_or_else(|| "未找到 Git。请确认 Git 已安装并位于 PATH 中。".to_string())
}

fn load_git_repo_summary(
    root: &Path,
    runner: &dyn GitCommandRunner,
) -> Result<GitRepoSummary, String> {
    let mut branch = runner
        .output(root, &["symbolic-ref", "--short", "-q", "HEAD"])
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_default();
    if branch.is_empty() {
        branch = runner
            .output(root, &["rev-parse", "--short", "HEAD"])
            .filter(|output| output.status.success())
            .map(|output| {
                format!(
                    "detached @ {}",
                    String::from_utf8_lossy(&output.stdout).trim()
                )
            })
            .filter(|value| !value.ends_with("@ "))
            .unwrap_or_else(|| "尚无提交".to_string());
    }

    let upstream = runner
        .output(
            root,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|value| !value.is_empty());
    let (ahead, behind) = upstream
        .as_ref()
        .and_then(|_| {
            runner
                .output(
                    root,
                    &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
                )
                .filter(|output| output.status.success())
        })
        .map(|output| parse_git_ahead_behind(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or((0, 0));

    let operation = git_directory(root).and_then(|directory| git_operation(&directory));
    Ok(GitRepoSummary {
        root: root.to_path_buf(),
        branch,
        upstream,
        ahead,
        behind,
        operation,
    })
}

fn git_directory(root: &Path) -> Option<PathBuf> {
    let marker = root.join(".git");
    if marker.is_dir() {
        return Some(marker);
    }
    if !marker.is_file() {
        return None;
    }
    let contents = std::fs::read_to_string(marker).ok()?;
    let value = contents
        .lines()
        .next()?
        .trim()
        .strip_prefix("gitdir:")?
        .trim();
    let directory = PathBuf::from(value);
    Some(if directory.is_absolute() {
        directory
    } else {
        root.join(directory)
    })
}

fn git_operation(git_dir: &Path) -> Option<String> {
    let operation =
        if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
            "rebase"
        } else if git_dir.join("MERGE_HEAD").exists() {
            "merge"
        } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
            "cherry-pick"
        } else if git_dir.join("REVERT_HEAD").exists() {
            "revert"
        } else if git_dir.join("BISECT_LOG").exists() {
            "bisect"
        } else {
            return None;
        };
    Some(operation.to_string())
}

fn parse_git_ahead_behind(output: &str) -> (usize, usize) {
    let mut values = output
        .split_whitespace()
        .filter_map(|value| value.parse().ok());
    (values.next().unwrap_or(0), values.next().unwrap_or(0))
}

#[derive(Clone, Debug)]
struct GitPreviewStatusRecord {
    path: PathBuf,
    staged_status: Option<VcsStatus>,
    unstaged_status: Option<VcsStatus>,
    status: VcsStatus,
}

fn parse_git_preview_status(output: &[u8], root: &Path) -> Vec<GitPreviewStatusRecord> {
    let mut records = Vec::new();
    let mut values = output.split(|byte| *byte == 0);
    while let Some(record) = values.next() {
        if record.len() < 4 || record.get(2) != Some(&b' ') {
            continue;
        }
        let index_code = record[0];
        let worktree_code = record[1];
        let path = root.join(String::from_utf8_lossy(&record[3..]).into_owned());
        if matches!(index_code, b'R' | b'C') || matches!(worktree_code, b'R' | b'C') {
            let _ = values.next();
        }

        let conflicted = index_code == b'U'
            || worktree_code == b'U'
            || (index_code == b'A' && worktree_code == b'A')
            || (index_code == b'D' && worktree_code == b'D');
        let status = if conflicted {
            VcsStatus::Conflicted
        } else if let Some(status) = git_status_from_code(&[index_code, worktree_code]) {
            status
        } else {
            continue;
        };
        records.push(GitPreviewStatusRecord {
            path,
            staged_status: if conflicted {
                Some(VcsStatus::Conflicted)
            } else {
                git_status_from_side(index_code)
            },
            unstaged_status: if conflicted {
                None
            } else {
                git_status_from_side(worktree_code)
            },
            status,
        });
    }
    records
}

fn git_status_from_side(code: u8) -> Option<VcsStatus> {
    match code {
        b'M' | b'T' => Some(VcsStatus::Modified),
        b'A' | b'C' => Some(VcsStatus::Added),
        b'D' => Some(VcsStatus::Deleted),
        b'R' => Some(VcsStatus::Renamed),
        b'?' => Some(VcsStatus::Untracked),
        b'!' => Some(VcsStatus::Ignored),
        b'U' => Some(VcsStatus::Conflicted),
        _ => None,
    }
}

fn load_git_diff_stats(root: &Path, relative: &str, runner: &dyn GitCommandRunner) -> (u64, u64) {
    let Some(output) = runner.output(
        root,
        &[
            "diff",
            "--numstat",
            "--no-ext-diff",
            "--no-renames",
            "HEAD",
            "--",
            relative,
        ],
    ) else {
        return (0, 0);
    };
    if !output.status.success() {
        return (0, 0);
    }
    parse_git_numstat(&String::from_utf8_lossy(&output.stdout))
}

fn parse_git_numstat(output: &str) -> (u64, u64) {
    let mut added = 0u64;
    let mut deleted = 0u64;
    for line in output.lines() {
        let mut fields = line.splitn(3, '\t');
        let Some(added_value) = fields.next() else {
            continue;
        };
        let Some(deleted_value) = fields.next() else {
            continue;
        };
        if let Ok(value) = added_value.parse::<u64>() {
            added = added.saturating_add(value);
        }
        if let Ok(value) = deleted_value.parse::<u64>() {
            deleted = deleted.saturating_add(value);
        }
    }
    (added, deleted)
}

fn load_git_last_commit(
    root: &Path,
    relative: &str,
    runner: &dyn GitCommandRunner,
) -> Option<GitCommitSummary> {
    let output = runner.output(
        root,
        &[
            "log",
            "-1",
            "--format=%H%x00%h%x00%an%x00%at%x00%s",
            "--",
            relative,
        ],
    )?;
    if !output.status.success() {
        return None;
    }
    parse_git_last_commit(&String::from_utf8_lossy(&output.stdout))
}

fn parse_git_last_commit(output: &str) -> Option<GitCommitSummary> {
    let output = output.trim_end_matches(['\r', '\n']);
    let mut fields = output.splitn(5, '\0');
    let hash = fields.next()?.to_string();
    let short_hash = fields.next()?.to_string();
    let author = fields.next()?.to_string();
    let timestamp = fields.next()?.parse::<i64>().ok()?.checked_mul(1000)?;
    let subject = fields.next()?.to_string();
    if hash.is_empty() || short_hash.is_empty() {
        return None;
    }
    Some(GitCommitSummary {
        hash,
        short_hash,
        author,
        timestamp_unix_ms: timestamp,
        subject,
    })
}

fn parse_git_line_status(output: &str) -> Vec<GitLineStatus> {
    const MAX_LINE_STATUSES: usize = 100_000;
    let mut statuses = Vec::new();
    for line in output.lines() {
        if statuses.len() >= MAX_LINE_STATUSES {
            break;
        }
        if !line.starts_with("@@ ") {
            continue;
        }
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some("@@") {
            continue;
        }
        let Some(old_range) = tokens
            .next()
            .and_then(|value| parse_git_hunk_range(value, '-'))
        else {
            continue;
        };
        let Some(new_range) = tokens
            .next()
            .and_then(|value| parse_git_hunk_range(value, '+'))
        else {
            continue;
        };
        let (old_start, old_count) = old_range;
        let (new_start, new_count) = new_range;
        if new_count == 0 {
            statuses.push(GitLineStatus {
                kind: GitLineChangeKind::Deleted,
                line_number: new_start.saturating_add(1),
                old_line_number: Some(old_start),
            });
            continue;
        }
        for offset in 0..new_count {
            if statuses.len() >= MAX_LINE_STATUSES {
                break;
            }
            statuses.push(GitLineStatus {
                kind: if old_count == 0 {
                    GitLineChangeKind::Added
                } else {
                    GitLineChangeKind::Modified
                },
                line_number: new_start.saturating_add(offset),
                old_line_number: (offset < old_count).then_some(old_start.saturating_add(offset)),
            });
        }
        if old_count > new_count && statuses.len() < MAX_LINE_STATUSES {
            statuses.push(GitLineStatus {
                kind: GitLineChangeKind::Deleted,
                line_number: new_start.saturating_add(new_count).saturating_add(1),
                old_line_number: Some(old_start.saturating_add(new_count)),
            });
        }
    }
    statuses
}

fn parse_git_hunk_range(value: &str, prefix: char) -> Option<(u32, u32)> {
    let value = value.strip_prefix(prefix)?;
    let (start, count) = value.split_once(',').unwrap_or((value, "1"));
    Some((start.parse().ok()?, count.parse().ok()?))
}

pub fn run_vcs_operation(
    tool: VcsTool,
    operation: VcsOperation,
    target: &Path,
) -> Result<String, String> {
    match tool {
        VcsTool::Git => run_git_operation(operation, target),
        VcsTool::Svn => run_svn_operation(operation, target),
    }
}

pub fn run_vcs_query(tool: VcsTool, query: VcsQuery, target: &Path) -> Result<String, String> {
    match tool {
        VcsTool::Git => {
            let (root, target) = git_context(target)?;
            let relative = if target.as_os_str().is_empty() {
                Path::new(".")
            } else {
                target.as_path()
            };

            match query {
                VcsQuery::Diff => {
                    let mut command = configured_command("git", &root);
                    command.args(["diff", "--no-ext-diff", "--"]).arg(relative);
                    let working = run_query_command("Git 差异", command)?;
                    if working != "没有可显示内容。" {
                        return Ok(working);
                    }
                    let mut command = configured_command("git", &root);
                    command
                        .args(["diff", "--cached", "--no-ext-diff", "--"])
                        .arg(relative);
                    run_query_command("Git 暂存差异", command)
                }
                VcsQuery::Log => {
                    let mut command = configured_command("git", &root);
                    command
                        .args([
                            "log",
                            "-n",
                            "100",
                            "--date=short",
                            "--pretty=format:%h  %ad  %an  %s",
                            "--",
                        ])
                        .arg(relative);
                    run_query_command("Git 日志", command)
                }
            }
        }
        VcsTool::Svn => {
            let start = working_directory(target);
            let mut command = configured_command("svn", start);
            match query {
                VcsQuery::Diff => {
                    command.arg("diff").arg(target);
                    run_query_command("SVN 差异", command)
                }
                VcsQuery::Log => {
                    command.args(["log", "--limit", "100"]).arg(target);
                    run_query_command("SVN 日志", command)
                }
            }
        }
    }
}

pub fn open_vcs_log_window(tool: VcsTool, target: &Path) -> Result<String, String> {
    let target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    match tool {
        VcsTool::Git => open_git_log_window(&target),
        VcsTool::Svn => open_svn_log_window(&target),
    }
}

fn open_git_log_window(target: &Path) -> Result<String, String> {
    let (root, relative) = git_context(target)?;
    if spawn_tortoise_log("TortoiseGitProc.exe", "TortoiseGit", target) {
        return Ok("Git 日志窗口已打开".to_string());
    }

    let mut command = Command::new("gitk");
    command
        .current_dir(&root)
        .arg("--all")
        .env("GIT_TERMINAL_PROMPT", "0");
    if !relative.as_os_str().is_empty() {
        command.arg("--").arg(&relative);
    }
    command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "未找到 TortoiseGitProc.exe 或 gitk.exe。请安装 TortoiseGit 或 Git GUI。".to_string()
        } else {
            format!("无法打开 Git 日志窗口：{error}")
        }
    })?;
    Ok("Git 日志窗口已打开".to_string())
}

fn open_svn_log_window(target: &Path) -> Result<String, String> {
    if spawn_tortoise_log("TortoiseProc.exe", "TortoiseSVN", target) {
        Ok("SVN 日志窗口已打开".to_string())
    } else {
        Err("未找到 TortoiseProc.exe。请安装 TortoiseSVN。".to_string())
    }
}

fn spawn_tortoise_log(executable: &str, product_dir: &str, target: &Path) -> bool {
    gui_executable_candidates(executable, product_dir)
        .into_iter()
        .any(|candidate| {
            Command::new(candidate)
                .arg("/command:log")
                .arg(format!("/path:{}", target.display()))
                .spawn()
                .is_ok()
        })
}

fn gui_executable_candidates(executable: &str, product_dir: &str) -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::from(executable)];
    if let Some(base) = std::env::var_os("ProgramFiles") {
        candidates.push(
            PathBuf::from(base)
                .join(product_dir)
                .join("bin")
                .join(executable),
        );
    }
    if let Some(base) = std::env::var_os("ProgramFiles(x86)") {
        candidates.push(
            PathBuf::from(base)
                .join(product_dir)
                .join("bin")
                .join(executable),
        );
    }
    if let Some(base) = std::env::var_os("LocalAppData") {
        candidates.push(
            PathBuf::from(base)
                .join("Programs")
                .join(product_dir)
                .join("bin")
                .join(executable),
        );
    }
    candidates
}

fn git_context(target: &Path) -> Result<(PathBuf, PathBuf), String> {
    let start = working_directory(target);
    let root_output = run_command("git", start, &["rev-parse", "--show-toplevel"])
        .ok_or_else(|| "未找到 Git。请确认 Git 已安装并位于 PATH 中。".to_string())?;
    if !root_output.status.success() {
        return Err(output_error("Git", &root_output));
    }
    let root_text = String::from_utf8_lossy(&root_output.stdout)
        .trim()
        .to_string();
    let root = dunce::canonicalize(&root_text).unwrap_or_else(|_| PathBuf::from(root_text));
    let target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let relative = target
        .strip_prefix(&root)
        .map_err(|_| "所选项目不在 Git 工作区中".to_string())?
        .to_path_buf();
    Ok((root, relative))
}

fn run_query_command(label: &str, mut command: Command) -> Result<String, String> {
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("未找到 {label} 所需命令。请确认命令已安装并位于 PATH 中。")
        } else {
            format!("{label}读取失败：{error}")
        }
    })?;
    if output.status.success() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if value.is_empty() {
            Ok("没有可显示内容。".to_string())
        } else {
            Ok(value)
        }
    } else {
        Err(output_error(label, &output))
    }
}

fn run_git_operation(operation: VcsOperation, target: &Path) -> Result<String, String> {
    if matches!(
        &operation,
        VcsOperation::Update | VcsOperation::Lock | VcsOperation::Unlock | VcsOperation::Cleanup
    ) {
        return Err("Git 不支持更新操作".to_string());
    }

    let start = working_directory(target);
    let root_output = run_command("git", start, &["rev-parse", "--show-toplevel"])
        .ok_or_else(|| "未找到 Git。请确认 Git 已安装并位于 PATH 中。".to_string())?;
    if !root_output.status.success() {
        return Err(output_error("Git", &root_output));
    }
    let root_text = String::from_utf8_lossy(&root_output.stdout)
        .trim()
        .to_string();
    let root = dunce::canonicalize(&root_text).unwrap_or_else(|_| PathBuf::from(root_text));
    let target = dunce::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let relative = target
        .strip_prefix(&root)
        .map_err(|_| "所选项目不在 Git 工作区中".to_string())?;
    let relative = if relative.as_os_str().is_empty() {
        Path::new(".")
    } else {
        relative
    };
    let mut command = configured_command("git", &root);

    let label = match operation {
        VcsOperation::Add => {
            command.args(["add", "--"]).arg(relative);
            "Git 添加"
        }
        VcsOperation::Unstage => {
            command.args(["restore", "--staged", "--"]).arg(relative);
            "Git 取消暂存"
        }
        VcsOperation::Commit(message) => {
            command
                .args(["commit", "-m"])
                .arg(message)
                .arg("--")
                .arg(relative);
            "Git 提交"
        }
        VcsOperation::Pull => {
            command.args(["pull", "--no-edit"]);
            "Git 拉取"
        }
        VcsOperation::Push => {
            command.arg("push");
            "Git 推送"
        }
        VcsOperation::Fetch => {
            command.args(["fetch", "--prune"]);
            "Git 获取"
        }
        VcsOperation::Revert => {
            command
                .args(["restore", "--source=HEAD", "--staged", "--worktree", "--"])
                .arg(relative);
            "Git 还原"
        }
        VcsOperation::Clean => {
            command.args(["clean", "-fd", "--"]).arg(relative);
            "Git 清理"
        }
        VcsOperation::Update
        | VcsOperation::Lock
        | VcsOperation::Unlock
        | VcsOperation::Cleanup => unreachable!(),
    };
    run_operation_command(label, command)
}

fn run_svn_operation(operation: VcsOperation, target: &Path) -> Result<String, String> {
    if matches!(
        &operation,
        VcsOperation::Unstage
            | VcsOperation::Pull
            | VcsOperation::Push
            | VcsOperation::Fetch
            | VcsOperation::Clean
    ) {
        return Err("SVN 不支持此操作".to_string());
    }
    let start = working_directory(target);
    let mut command = configured_command("svn", start);

    let label = match operation {
        VcsOperation::Add => {
            command.args(["add", "--force"]).arg(target);
            "SVN 添加"
        }
        VcsOperation::Commit(message) => {
            command
                .args(["commit", "--non-interactive", "-m"])
                .arg(message)
                .arg(target);
            "SVN 提交"
        }
        VcsOperation::Revert => {
            command.args(["revert", "--depth=infinity"]).arg(target);
            "SVN 还原"
        }
        VcsOperation::Update => {
            command.args(["update", "--non-interactive"]).arg(target);
            "SVN 更新"
        }
        VcsOperation::Lock => {
            command.args(["lock", "--non-interactive"]).arg(target);
            "SVN 锁定"
        }
        VcsOperation::Unlock => {
            command.args(["unlock", "--non-interactive"]).arg(target);
            "SVN 解锁"
        }
        VcsOperation::Cleanup => {
            command.arg("cleanup").arg(target);
            "SVN 清理"
        }
        VcsOperation::Unstage
        | VcsOperation::Pull
        | VcsOperation::Push
        | VcsOperation::Fetch
        | VcsOperation::Clean => unreachable!(),
    };
    run_operation_command(label, command)
}

fn working_directory(target: &Path) -> &Path {
    if target.is_dir() {
        target
    } else {
        target.parent().unwrap_or(target)
    }
}

fn configured_command(program: &str, current_dir: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .current_dir(current_dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never");
    #[cfg(target_os = "windows")]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

fn run_operation_command(label: &str, mut command: Command) -> Result<String, String> {
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("未找到 {}。请确认命令已安装并位于 PATH 中。", label)
        } else {
            format!("{label}失败：{error}")
        }
    })?;
    if output.status.success() {
        Ok(format!("{label}完成"))
    } else {
        Err(output_error(label, &output))
    }
}

fn output_error(label: &str, output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    let detail = detail
        .replace(['\r', '\n'], " ")
        .chars()
        .take(500)
        .collect::<String>();
    if detail.is_empty() {
        format!(
            "{label}操作失败，退出码 {}",
            output.status.code().unwrap_or(-1)
        )
    } else {
        format!("{label}操作失败：{detail}")
    }
}

fn run_command(program: &str, current_dir: &Path, args: &[&str]) -> Option<Output> {
    let mut command = configured_command(program, current_dir);
    command.args(args);
    command.output().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::EntryKind;
    use std::time::SystemTime;

    fn entry_at(path: PathBuf, kind: EntryKind) -> FileEntry {
        FileEntry {
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path,
            kind,
            size: 0,
            modified: None,
            extension: String::new(),
            git_status: None,
            svn_status: None,
        }
    }

    #[test]
    fn parses_git_porcelain_statuses() {
        let root = Path::new("C:\\repo");
        let output =
            b"M  changed.rs\0?? new.txt\0!! ignored.log\0UU conflict.rs\0R  renamed.rs\0old.rs\0";
        let statuses = parse_git_status(output, root);

        assert_eq!(statuses.len(), 5);
        assert_eq!(statuses[0].status, VcsStatus::Modified);
        assert_eq!(statuses[1].status, VcsStatus::Untracked);
        assert_eq!(statuses[2].status, VcsStatus::Ignored);
        assert_eq!(statuses[3].status, VcsStatus::Conflicted);
        assert_eq!(statuses[4].status, VcsStatus::Renamed);
        assert!(statuses[0].path.ends_with("changed.rs"));
    }

    #[test]
    fn parses_svn_statuses_and_property_changes() {
        let root = Path::new("C:\\repo");
        let output = b" M      prop.txt\nM       changed.txt\n?       new.txt\nC       conflict.txt\nA       added.txt\n";
        let statuses = parse_svn_status(output, root);

        assert_eq!(statuses.len(), 5);
        assert_eq!(statuses[0].status, VcsStatus::PropertyModified);
        assert_eq!(statuses[1].status, VcsStatus::Modified);
        assert_eq!(statuses[2].status, VcsStatus::Untracked);
        assert_eq!(statuses[3].status, VcsStatus::Conflicted);
        assert_eq!(statuses[4].status, VcsStatus::Added);
    }

    #[test]
    fn does_not_report_svn_for_a_regular_directory() {
        if !command_available("svn", &["--version", "--quiet"]) {
            return;
        }
        let root = unique_temp_dir("not-svn");
        std::fs::create_dir_all(&root).expect("create regular directory");
        let snapshot = load_vcs_snapshot(&root);
        assert!(!snapshot.svn_available());
        std::fs::remove_dir_all(root).expect("clean regular directory");
    }

    #[test]
    fn aggregates_nested_git_changes_on_parent_directory() {
        let root = PathBuf::from("C:\\repo");
        let snapshot = VcsSnapshot {
            git: vec![
                VcsPathStatus {
                    path: root.join("src").join("nested").join("file.rs"),
                    status: VcsStatus::Modified,
                },
                VcsPathStatus {
                    path: root.join("readme.md"),
                    status: VcsStatus::Untracked,
                },
            ],
            svn: Vec::new(),
            git_available: true,
            svn_available: false,
        };
        let mut entries = vec![
            entry_at(root.join("src"), EntryKind::Directory),
            entry_at(root.join("readme.md"), EntryKind::File),
            entry_at(root.join("clean.md"), EntryKind::File),
        ];

        apply_statuses(&mut entries, &root, &snapshot);

        assert_eq!(entries[0].git_status, Some(VcsStatus::Modified));
        assert_eq!(entries[1].git_status, Some(VcsStatus::Untracked));
        assert_eq!(entries[2].git_status, None);
    }

    struct PanicGitRunner;

    impl GitCommandRunner for PanicGitRunner {
        fn output(&self, _current_dir: &Path, _args: &[&str]) -> Option<Output> {
            panic!("git must not run outside a repository");
        }
    }

    #[test]
    fn preview_does_not_start_git_outside_a_repository() {
        let root = unique_temp_dir("git-preview-non-repository");
        std::fs::create_dir_all(&root).expect("create non-repository root");
        let file = root.join("note.txt");
        std::fs::write(&file, b"content").expect("write regular file");

        let summary = load_git_preview_summary_with(&file, false, &PanicGitRunner)
            .expect("non-repository lookup succeeds");
        assert!(summary.is_none());

        std::fs::remove_dir_all(root).expect("clean non-repository root");
    }

    #[test]
    fn preview_summaries_include_repository_commit_and_change_details() {
        if !command_available("git", &["--version"]) {
            return;
        }
        let root = init_git_preview_repo("preview-summary");
        let tracked = root.join("tracked.txt");
        let staged = root.join("staged.txt");
        std::fs::write(&tracked, b"one\ntwo\nthree\n").expect("write tracked file");
        std::fs::write(&staged, b"before\n").expect("write staged file");
        command_ok("git", &root, &["add", "tracked.txt", "staged.txt"]);
        command_ok(
            "git",
            &root,
            &["commit", "--quiet", "-m", "initial preview"],
        );
        std::fs::write(&tracked, b"one\nchanged\nthree\n").expect("modify tracked file");
        std::fs::write(&staged, b"after\n").expect("modify staged file");
        command_ok("git", &root, &["add", "staged.txt"]);
        std::fs::write(root.join("new.txt"), b"new\n").expect("write untracked file");

        let summary = file_git_summary(&tracked)
            .expect("read file summary")
            .expect("tracked file is in a repository");
        assert_eq!(summary.unstaged_status, Some(VcsStatus::Modified));
        assert_eq!(summary.staged_status, None);
        assert_eq!(summary.added_lines, 1);
        assert_eq!(summary.deleted_lines, 1);
        let commit = summary.last_commit.expect("last commit");
        assert_eq!(commit.subject, "initial preview");
        assert_eq!(commit.author, "Kite Test");
        assert!(!commit.short_hash.is_empty());
        assert!(!summary.repo.branch.is_empty());

        let directory = dir_git_summary(&root)
            .expect("read directory summary")
            .expect("repository root has a summary");
        assert!(directory.is_directory);
        assert!(directory.changes.modified >= 2);
        assert_eq!(directory.changes.untracked, 1);

        let line_status = file_line_status(&tracked)
            .expect("read line status")
            .expect("tracked file is in a repository");
        assert!(line_status.iter().any(|line| {
            line.kind == GitLineChangeKind::Modified
                && line.line_number == 2
                && line.old_line_number == Some(2)
        }));

        std::fs::remove_dir_all(root).expect("clean preview summary root");
    }

    fn init_git_preview_repo(label: &str) -> PathBuf {
        let root = unique_temp_dir(label);
        std::fs::create_dir_all(&root).expect("create preview repository");
        command_ok("git", &root, &["init", "--quiet"]);
        command_ok(
            "git",
            &root,
            &["config", "user.email", "kite@example.invalid"],
        );
        command_ok("git", &root, &["config", "user.name", "Kite Test"]);
        root
    }

    fn command_available(program: &str, args: &[&str]) -> bool {
        Command::new(program)
            .args(args)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    fn command_ok(program: &str, current_dir: &Path, args: &[&str]) {
        let status = Command::new(program)
            .current_dir(current_dir)
            .args(args)
            .status()
            .expect("spawn command");
        assert!(status.success(), "{program} {args:?} failed");
    }

    fn unique_temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "kite-vcs-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    }

    #[test]
    fn detects_git_status_in_a_working_tree() {
        if !command_available("git", &["--version"]) {
            return;
        }
        let root = unique_temp_dir("git");
        std::fs::create_dir_all(&root).expect("create git test root");
        command_ok("git", &root, &["init", "--quiet"]);
        command_ok(
            "git",
            &root,
            &["config", "user.email", "kite@example.invalid"],
        );
        command_ok("git", &root, &["config", "user.name", "Kite Test"]);
        std::fs::write(root.join("tracked.txt"), b"before").expect("write tracked file");
        std::fs::create_dir_all(root.join("src")).expect("create git subdirectory");
        std::fs::write(root.join("src").join("nested.txt"), b"before").expect("write nested file");
        command_ok("git", &root, &["add", "tracked.txt", "src/nested.txt"]);
        command_ok("git", &root, &["commit", "--quiet", "-m", "initial"]);
        std::fs::write(root.join("tracked.txt"), b"after").expect("modify tracked file");
        std::fs::write(root.join("src").join("nested.txt"), b"after").expect("modify nested file");
        std::fs::write(root.join("new.txt"), b"new").expect("write untracked file");

        let nested_root = dunce::canonicalize(root.join("src")).expect("canonical nested root");
        let nested_snapshot = load_vcs_snapshot(&nested_root);
        let expected_nested = nested_root.join("nested.txt");
        assert!(nested_snapshot.git.iter().any(|item| {
            path_key(&item.path) == path_key(&expected_nested) && item.status == VcsStatus::Modified
        }));

        let snapshot = load_vcs_snapshot(&root);
        assert!(snapshot.git.iter().any(|item| {
            item.path.ends_with("tracked.txt") && item.status == VcsStatus::Modified
        }));
        assert!(
            snapshot.git.iter().any(|item| {
                item.path.ends_with("new.txt") && item.status == VcsStatus::Untracked
            })
        );
        std::fs::remove_dir_all(root).expect("clean git test root");
    }

    #[test]
    fn runs_git_add_commit_and_revert_operations() {
        if !command_available("git", &["--version"]) {
            return;
        }
        let root = unique_temp_dir("git-operations");
        std::fs::create_dir_all(&root).expect("create git operations root");
        command_ok("git", &root, &["init", "--quiet"]);
        command_ok(
            "git",
            &root,
            &["config", "user.email", "kite@example.invalid"],
        );
        command_ok("git", &root, &["config", "user.name", "Kite Test"]);
        let file = root.join("note.txt");
        std::fs::write(&file, b"before").expect("write note");

        assert!(
            run_vcs_operation(VcsTool::Git, VcsOperation::Add, &file)
                .expect("git add")
                .contains("完成")
        );
        assert!(
            run_vcs_operation(
                VcsTool::Git,
                VcsOperation::Commit("initial".to_string()),
                &file,
            )
            .expect("git commit")
            .contains("完成")
        );
        std::fs::write(&file, b"after").expect("modify note");
        let diff = run_vcs_query(VcsTool::Git, VcsQuery::Diff, &file).expect("git diff");
        assert!(diff.contains("+after"));
        let log = run_vcs_query(VcsTool::Git, VcsQuery::Log, &file).expect("git log");
        assert!(log.contains("initial"));
        run_vcs_operation(VcsTool::Git, VcsOperation::Add, &file).expect("git stage change");
        assert!(
            run_vcs_operation(VcsTool::Git, VcsOperation::Unstage, &file)
                .expect("git unstage")
                .contains("完成")
        );
        assert!(
            run_vcs_operation(VcsTool::Git, VcsOperation::Revert, &file)
                .expect("git revert")
                .contains("完成")
        );
        assert_eq!(std::fs::read(&file).expect("read note"), b"before");

        let untracked = root.join("junk.tmp");
        std::fs::write(&untracked, b"junk").expect("write untracked file");
        run_vcs_operation(VcsTool::Git, VcsOperation::Clean, &untracked).expect("git clean");
        assert!(!untracked.exists());
        std::fs::remove_dir_all(root).expect("clean git operations root");
    }

    #[test]
    fn detects_svn_status_in_a_working_copy() {
        if !command_available("svn", &["--version", "--quiet"])
            || !command_available("svnadmin", &["--version", "--quiet"])
        {
            return;
        }
        let base = unique_temp_dir("svn");
        let repository = base.join("repository");
        let working_copy = base.join("working-copy");
        std::fs::create_dir_all(&base).expect("create svn test base");
        command_ok(
            "svnadmin",
            &base,
            &["create", repository.to_string_lossy().as_ref()],
        );
        let url = format!(
            "file:///{}",
            repository.to_string_lossy().replace('\\', "/")
        );
        command_ok(
            "svn",
            &base,
            &[
                "checkout",
                "--quiet",
                &url,
                working_copy.to_string_lossy().as_ref(),
            ],
        );
        std::fs::write(working_copy.join("tracked.txt"), b"before").expect("write svn file");
        std::fs::create_dir_all(working_copy.join("src")).expect("create svn subdirectory");
        std::fs::write(working_copy.join("src").join("nested.txt"), b"before")
            .expect("write svn nested file");
        command_ok("svn", &working_copy, &["add", "--quiet", "tracked.txt"]);
        command_ok(
            "svn",
            &working_copy,
            &["add", "--parents", "--quiet", "src/nested.txt"],
        );
        command_ok(
            "svn",
            &working_copy,
            &["commit", "--quiet", "-m", "initial"],
        );
        std::fs::write(working_copy.join("tracked.txt"), b"after").expect("modify svn file");
        std::fs::write(working_copy.join("src").join("nested.txt"), b"after")
            .expect("modify svn nested file");
        std::fs::write(working_copy.join("new.txt"), b"new").expect("write svn untracked file");

        let diff = run_vcs_query(VcsTool::Svn, VcsQuery::Diff, &working_copy).expect("svn diff");
        assert!(diff.contains("+after"));
        run_vcs_query(VcsTool::Svn, VcsQuery::Log, &working_copy).expect("svn log");

        let nested_root = working_copy.join("src");
        let nested_snapshot = load_vcs_snapshot(&nested_root);
        let expected_nested = nested_root.join("nested.txt");
        assert!(nested_snapshot.svn.iter().any(|item| {
            path_key(&item.path) == path_key(&expected_nested) && item.status == VcsStatus::Modified
        }));

        let snapshot = load_vcs_snapshot(&working_copy);
        assert!(snapshot.svn.iter().any(|item| {
            item.path.ends_with("tracked.txt") && item.status == VcsStatus::Modified
        }));
        assert!(
            snapshot.svn.iter().any(|item| {
                item.path.ends_with("new.txt") && item.status == VcsStatus::Untracked
            })
        );
        let new_file = working_copy.join("new.txt");
        assert!(
            run_vcs_operation(VcsTool::Svn, VcsOperation::Add, &new_file)
                .expect("svn add")
                .contains("完成")
        );
        assert!(
            run_vcs_operation(VcsTool::Svn, VcsOperation::Revert, &new_file)
                .expect("svn revert")
                .contains("完成")
        );
        assert!(
            run_vcs_operation(VcsTool::Svn, VcsOperation::Cleanup, &working_copy)
                .expect("svn cleanup")
                .contains("完成")
        );
        std::fs::remove_dir_all(base).expect("clean svn test base");
    }
}
