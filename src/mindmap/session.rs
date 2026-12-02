//! Editable Mindmap session with Core-owned commands, history, and recovery.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use atomicwrites::{AllowOverwrite, AtomicFile};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::document::{MindmapDocument, MindmapDocumentError};
use super::editing::{self, MindmapObjectEdit};
use super::path_identity::ensure_distinct_path;
use super::{XmindError, XmindPackage, XmindSaveReport};

pub const MAX_RECOVERY_JOURNAL_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum MindmapCommand {
    RenameTopic {
        sheet_index: usize,
        topic_id: String,
        title: String,
    },
    AddChild {
        sheet_index: usize,
        parent_id: String,
        topic_id: String,
        title: String,
    },
    AddSibling {
        sheet_index: usize,
        topic_id: String,
        title: String,
    },
    InsertSiblingBefore {
        sheet_index: usize,
        topic_id: String,
        title: String,
    },
    NewParent {
        sheet_index: usize,
        topic_id: String,
        title: String,
    },
    MoveUp {
        sheet_index: usize,
        topic_id: String,
    },
    MoveDown {
        sheet_index: usize,
        topic_id: String,
    },
    Paste {
        sheet_index: usize,
        parent_id: String,
        topic_json: String,
    },
    DeleteTopic {
        sheet_index: usize,
        topic_id: String,
    },
    ReparentTopic {
        sheet_index: usize,
        topic_id: String,
        new_parent_id: String,
        index: usize,
    },
    ObjectEdit {
        sheet_index: usize,
        edit: MindmapObjectEdit,
    },
}

#[derive(Debug, Error)]
pub enum MindmapSessionError {
    #[error(transparent)]
    Package(#[from] XmindError),
    #[error(transparent)]
    Document(#[from] MindmapDocumentError),
    #[error("找不到 sheet {0}")]
    MissingSheet(usize),
    #[error("找不到主题 {0}")]
    MissingTopic(String),
    #[error("根主题不能删除")]
    CannotDeleteRoot,
    #[error("新主题 id {0:?} 已存在")]
    DuplicateTopicId(String),
    #[error("主题 children 字段格式无效")]
    InvalidChildren,
    #[error("主题标题不能为空")]
    EmptyTitle,
    #[error("Mindmap 文档无效：{0}")]
    InvalidDocument(String),
    #[error("恢复日志无效：{0}")]
    InvalidRecovery(String),
    #[error("恢复源文件已被外部修改")]
    RecoverySourceModified,
    #[error("恢复日志 I/O 失败：{0}")]
    RecoveryIo(#[from] std::io::Error),
    #[error("恢复日志序列化失败：{0}")]
    RecoveryJson(#[from] serde_json::Error),
    #[error("{role} 路径与源文件相同或指向同一文件：{path:?}")]
    UnsafePath { role: &'static str, path: PathBuf },
    #[error("恢复日志超过 {limit} 字节上限（实际大小 {size}）")]
    RecoveryJournalTooLarge { size: u64, limit: u64 },
}

#[derive(Debug)]
pub struct MindmapSession {
    package: XmindPackage,
    undo: Vec<Value>,
    redo: Vec<Value>,
    recovery_path: Option<PathBuf>,
}

#[derive(Debug)]
struct SessionSnapshot {
    content: Value,
    undo: Vec<Value>,
    redo: Vec<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryJournal {
    pub schema_version: u32,
    pub source_path: String,
    pub source_sha256: String,
    pub content: Value,
    pub content_sha256: String,
}

impl MindmapSession {
    pub fn open(path: &Path) -> Result<Self, MindmapSessionError> {
        Ok(Self {
            package: XmindPackage::open(path)?,
            undo: Vec::new(),
            redo: Vec::new(),
            recovery_path: None,
        })
    }

    pub fn package(&self) -> &XmindPackage {
        &self.package
    }

    pub fn document(&self) -> Result<MindmapDocument, MindmapSessionError> {
        Ok(MindmapDocument::from_content_value(self.package.content())?)
    }

    /// Replace the in-memory content while retaining the current source package.
    ///
    /// This is intended for recovery/autosave bridges. Normal editors should use
    /// `execute` so the change enters the Core undo history.
    pub fn replace_content(&mut self, content: Value) -> Result<(), MindmapSessionError> {
        MindmapDocument::from_content_value(&content)?;
        self.package.replace_content(content);
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub fn execute(&mut self, command: MindmapCommand) -> Result<(), MindmapSessionError> {
        self.execute_with_change(command).map(|_| ())
    }

    /// Execute a command and report whether it changed the package.
    ///
    /// Callers that write immediately can use this to skip `save()` for a
    /// no-op, preserving the original package bytes exactly.
    pub fn execute_with_change(
        &mut self,
        command: MindmapCommand,
    ) -> Result<bool, MindmapSessionError> {
        let snapshot = self.snapshot();
        self.package.edit_content_json(|content| {
            apply_command_to_content(content, &command)
                .map_err(|message| XmindError::Save(message.to_string()))
        })?;
        if self.package.content() == &snapshot.content {
            return Ok(false);
        }
        if let Err(error) = MindmapDocument::from_content_value(self.package.content()) {
            self.restore(snapshot);
            return Err(error.into());
        }
        if let Err(message) = editing::validate_global_topic_ids(self.package.content()) {
            self.restore(snapshot);
            return Err(MindmapSessionError::InvalidDocument(message));
        }
        self.undo.push(snapshot.content.clone());
        self.redo.clear();
        if let Some(path) = self.recovery_path.clone()
            && let Err(error) = self.write_recovery(&path)
        {
            self.restore(snapshot);
            return Err(error);
        }
        Ok(true)
    }

    pub fn undo(&mut self) -> Result<bool, MindmapSessionError> {
        if self.undo.is_empty() {
            return Ok(false);
        }
        let snapshot = self.snapshot();
        let previous = self.undo.pop().expect("undo stack checked before mutation");
        let current = self.package.content().clone();
        self.package.replace_content(previous);
        self.redo.push(current);
        if let Err(error) = MindmapDocument::from_content_value(self.package.content()) {
            self.restore(snapshot);
            return Err(error.into());
        }
        if let Some(path) = self.recovery_path.clone()
            && let Err(error) = self.write_recovery(&path)
        {
            self.restore(snapshot);
            return Err(error);
        }
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool, MindmapSessionError> {
        if self.redo.is_empty() {
            return Ok(false);
        }
        let snapshot = self.snapshot();
        let next = self.redo.pop().expect("redo stack checked before mutation");
        let current = self.package.content().clone();
        self.package.replace_content(next);
        self.undo.push(current);
        if let Err(error) = MindmapDocument::from_content_value(self.package.content()) {
            self.restore(snapshot);
            return Err(error.into());
        }
        if let Some(path) = self.recovery_path.clone()
            && let Err(error) = self.write_recovery(&path)
        {
            self.restore(snapshot);
            return Err(error);
        }
        Ok(true)
    }

    /// Associate an atomic recovery journal with subsequent edits.
    pub fn set_recovery_path(&mut self, path: Option<PathBuf>) -> Result<(), MindmapSessionError> {
        if let Some(candidate) = path.as_deref() {
            self.ensure_recovery_is_safe(candidate, "恢复日志")?;
        }
        self.recovery_path = path;
        Ok(())
    }

    pub fn recovery_path(&self) -> Option<&Path> {
        self.recovery_path.as_deref()
    }

    pub fn write_recovery(&self, path: &Path) -> Result<(), MindmapSessionError> {
        self.write_recovery_with_limit(path, MAX_RECOVERY_JOURNAL_BYTES)
    }

    pub fn write_recovery_with_limit(
        &self,
        path: &Path,
        limit: u64,
    ) -> Result<(), MindmapSessionError> {
        let source_path = self
            .package
            .source_path()
            .ok_or_else(|| MindmapSessionError::InvalidRecovery("文档没有源路径".to_string()))?;
        self.ensure_recovery_is_safe(path, "恢复日志")?;
        if !self.package.is_dirty() {
            remove_if_exists(path)?;
            return Ok(());
        }
        let journal = RecoveryJournal {
            schema_version: 1,
            source_path: source_path.to_string_lossy().into_owned(),
            source_sha256: self.package.source_sha256().to_owned(),
            content_sha256: hash_json(self.package.content())?,
            content: self.package.content().clone(),
        };
        let bytes = serde_json::to_vec(&journal)?;
        if bytes.len() as u64 > limit {
            return Err(MindmapSessionError::RecoveryJournalTooLarge {
                size: bytes.len() as u64,
                limit,
            });
        }
        AtomicFile::new(path, AllowOverwrite)
            .write(|file| std::io::Write::write_all(file, &bytes))
            .map_err(std::io::Error::other)?;
        Ok(())
    }

    pub fn save(&mut self) -> Result<XmindSaveReport, MindmapSessionError> {
        if let Some(path) = self.recovery_path.as_deref() {
            self.ensure_recovery_is_safe(path, "恢复日志")?;
        }
        let mut report = self.package.save()?;
        self.cleanup_recovery(&mut report);
        Ok(report)
    }

    pub fn save_as(&mut self, path: &Path) -> Result<XmindSaveReport, MindmapSessionError> {
        if let Some(journal) = self.recovery_path.as_deref() {
            self.ensure_recovery_is_safe(journal, "恢复日志")?;
            if ensure_distinct_path(path, journal).is_err() {
                return Err(MindmapSessionError::UnsafePath {
                    role: "保存目标",
                    path: journal.to_path_buf(),
                });
            }
        }
        let mut report = self.package.save_as(path)?;
        self.cleanup_recovery(&mut report);
        Ok(report)
    }
    fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            content: self.package.content().clone(),
            undo: self.undo.clone(),
            redo: self.redo.clone(),
        }
    }

    fn restore(&mut self, snapshot: SessionSnapshot) {
        self.package.replace_content(snapshot.content);
        self.undo = snapshot.undo;
        self.redo = snapshot.redo;
    }

    fn ensure_recovery_is_safe(
        &self,
        candidate: &Path,
        role: &'static str,
    ) -> Result<(), MindmapSessionError> {
        let source = self
            .package
            .source_path()
            .ok_or_else(|| MindmapSessionError::InvalidRecovery("文档没有源路径".to_string()))?;
        ensure_distinct_path(source, candidate).map_err(|_| MindmapSessionError::UnsafePath {
            role,
            path: candidate.to_path_buf(),
        })
    }

    fn cleanup_recovery(&mut self, report: &mut XmindSaveReport) {
        let Some(path) = self.recovery_path.as_deref() else {
            return;
        };
        if let Err(error) = self.ensure_recovery_is_safe(path, "恢复日志清理") {
            report.warnings.push(format!(
                "文件已成功保存，但恢复日志 {} 未删除：{error}",
                path.display()
            ));
            return;
        }
        if let Err(error) = remove_if_exists(path) {
            report.warnings.push(format!(
                "文件已成功保存，但恢复日志 {} 未能删除：{error}",
                path.display()
            ));
        }
    }

    /// Recover an unsaved edit from an atomic journal.
    ///
    /// Recovery is rejected if the source package changed after the journal was
    /// written. Unknown ZIP entries are loaded from the current source package,
    /// then only `content.json` is replaced with the journaled value.
    pub fn recover(journal_path: &Path) -> Result<Self, MindmapSessionError> {
        Self::recover_with_limit(journal_path, MAX_RECOVERY_JOURNAL_BYTES)
    }

    pub fn recover_with_limit(
        journal_path: &Path,
        limit: u64,
    ) -> Result<Self, MindmapSessionError> {
        let metadata = fs::metadata(journal_path)?;
        if metadata.len() > limit {
            return Err(MindmapSessionError::RecoveryJournalTooLarge {
                size: metadata.len(),
                limit,
            });
        }
        let mut bytes = Vec::new();
        File::open(journal_path)?
            .take(limit.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(MindmapSessionError::RecoveryJournalTooLarge {
                size: bytes.len() as u64,
                limit,
            });
        }
        let journal: RecoveryJournal = serde_json::from_slice(&bytes)?;
        if journal.schema_version != 1 {
            return Err(MindmapSessionError::InvalidRecovery(format!(
                "unsupported schema version {}",
                journal.schema_version
            )));
        }
        if hash_json(&journal.content)? != journal.content_sha256 {
            return Err(MindmapSessionError::InvalidRecovery(
                "content hash mismatch".to_string(),
            ));
        }
        MindmapDocument::from_content_value(&journal.content)?;
        let source_path = PathBuf::from(&journal.source_path);
        ensure_distinct_path(&source_path, journal_path).map_err(|_| {
            MindmapSessionError::UnsafePath {
                role: "恢复日志",
                path: journal_path.to_path_buf(),
            }
        })?;
        let current_sha256 = format!("{:x}", Sha256::digest(fs::read(&source_path)?));
        if current_sha256 != journal.source_sha256 {
            return Err(MindmapSessionError::RecoverySourceModified);
        }
        let mut package = XmindPackage::open(&source_path)?;
        if package.source_sha256() != journal.source_sha256 {
            return Err(MindmapSessionError::RecoverySourceModified);
        }
        package.replace_content(journal.content);
        Ok(Self {
            package,
            undo: Vec::new(),
            redo: Vec::new(),
            recovery_path: Some(journal_path.to_path_buf()),
        })
    }
}

fn remove_if_exists(path: &Path) -> Result<(), std::io::Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn hash_json(value: &Value) -> Result<String, serde_json::Error> {
    let bytes = serde_json::to_vec(value)?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

pub(crate) fn apply_command_to_content(
    content: &mut Value,
    command: &MindmapCommand,
) -> Result<(), String> {
    let sheet_index = match command {
        MindmapCommand::RenameTopic { sheet_index, .. }
        | MindmapCommand::AddChild { sheet_index, .. }
        | MindmapCommand::AddSibling { sheet_index, .. }
        | MindmapCommand::InsertSiblingBefore { sheet_index, .. }
        | MindmapCommand::NewParent { sheet_index, .. }
        | MindmapCommand::MoveUp { sheet_index, .. }
        | MindmapCommand::MoveDown { sheet_index, .. }
        | MindmapCommand::Paste { sheet_index, .. }
        | MindmapCommand::DeleteTopic { sheet_index, .. }
        | MindmapCommand::ReparentTopic { sheet_index, .. }
        | MindmapCommand::ObjectEdit { sheet_index, .. } => *sheet_index,
    };
    if let MindmapCommand::ObjectEdit { edit, .. } = command {
        return editing::apply_object_edit(content, sheet_index, edit);
    }

    let root = content
        .as_array_mut()
        .ok_or_else(|| "content.json 根节点必须是数组".to_string())?
        .get_mut(sheet_index)
        .and_then(|sheet| sheet.get_mut("rootTopic"))
        .ok_or_else(|| format!("找不到 sheet {sheet_index}"))?;

    match command {
        MindmapCommand::RenameTopic {
            topic_id, title, ..
        } => {
            let title = normalized_title(title)?;
            let topic =
                find_topic_mut(root, topic_id)?.ok_or_else(|| format!("找不到主题 {topic_id}"))?;
            topic["title"] = Value::String(title);
        }
        MindmapCommand::AddChild {
            parent_id,
            topic_id,
            title,
            ..
        } => {
            if find_topic_mut(root, topic_id)?.is_some() {
                return Err(format!("新主题 id {topic_id:?} 已存在"));
            }
            let title = normalized_title(title)?;
            let parent = find_topic_mut(root, parent_id)?
                .ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
            attached_children_mut(parent)?.push(new_topic(topic_id, title));
        }
        MindmapCommand::AddSibling {
            topic_id, title, ..
        } => {
            insert_sibling(
                root,
                topic_id,
                new_topic(&new_topic_id(), normalized_title(title)?),
                false,
            )?;
        }
        MindmapCommand::InsertSiblingBefore {
            topic_id, title, ..
        } => {
            insert_sibling(
                root,
                topic_id,
                new_topic(&new_topic_id(), normalized_title(title)?),
                true,
            )?;
        }
        MindmapCommand::NewParent {
            topic_id, title, ..
        } => {
            insert_parent(root, topic_id, normalized_title(title)?)?;
        }
        MindmapCommand::MoveUp { topic_id, .. } => {
            move_sibling(root, topic_id, -1)?;
        }
        MindmapCommand::MoveDown { topic_id, .. } => {
            move_sibling(root, topic_id, 1)?;
        }
        MindmapCommand::Paste {
            parent_id,
            topic_json,
            ..
        } => {
            let pasted: Value = serde_json::from_str(topic_json)
                .map_err(|error| format!("剪贴板主题不是有效 JSON：{error}"))?;
            if !pasted.is_object() {
                return Err("剪贴板主题必须是 JSON 对象".to_string());
            }
            let parent = find_topic_mut(root, parent_id)?
                .ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
            attached_children_mut(parent)?.push(assign_new_ids(pasted));
        }
        MindmapCommand::DeleteTopic { topic_id, .. } => {
            if root.get("id").and_then(Value::as_str) == Some(topic_id.as_str()) {
                return Err("根主题不能删除".to_string());
            }
            let (parent_id, branch, index) = find_child_location(root, topic_id)
                .ok_or_else(|| format!("找不到主题 {topic_id}"))?;
            let parent = find_topic_mut(root, &parent_id)?
                .ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
            let children = children_mut(parent, branch)?;
            if children
                .get(index)
                .and_then(|child| child.get("id"))
                .and_then(Value::as_str)
                != Some(topic_id.as_str())
            {
                return Err(format!("主题 {topic_id} 的树位置已变化"));
            }
            children.remove(index);
        }
        MindmapCommand::ReparentTopic {
            topic_id,
            new_parent_id,
            index,
            ..
        } => {
            reparent_topic(root, topic_id, new_parent_id, *index)?;
        }
        MindmapCommand::ObjectEdit { .. } => unreachable!("object edit handled before root borrow"),
    }
    Ok(())
}

fn new_topic(topic_id: &str, title: String) -> Value {
    json!({
        "id": topic_id,
        "class": "topic",
        "title": title,
    })
}

fn insert_sibling(
    root: &mut Value,
    topic_id: &str,
    topic: Value,
    before: bool,
) -> Result<(), String> {
    if root.get("id").and_then(Value::as_str) == Some(topic_id) {
        attached_children_mut(root)?.push(topic);
        return Ok(());
    }
    let (parent_id, branch, index) = find_child_location(root, topic_id)
        .ok_or_else(|| format!("找不到主题的父级 {topic_id}"))?;
    let parent =
        find_topic_mut(root, &parent_id)?.ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
    let children = children_mut(parent, branch)?;
    children.insert(if before { index } else { index + 1 }, topic);
    Ok(())
}

fn insert_parent(root: &mut Value, topic_id: &str, title: String) -> Result<(), String> {
    let (parent_id, branch, index) = find_child_location(root, topic_id)
        .ok_or_else(|| "根主题不能直接添加父主题".to_string())?;
    let parent =
        find_topic_mut(root, &parent_id)?.ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
    let children = children_mut(parent, branch)?;
    let topic = children.remove(index);
    let mut wrapper = new_topic(&new_topic_id(), title);
    wrapper["children"] = json!({ "attached": [topic] });
    children.insert(index, wrapper);
    Ok(())
}

fn move_sibling(root: &mut Value, topic_id: &str, offset: isize) -> Result<(), String> {
    let (parent_id, branch, index) =
        find_child_location(root, topic_id).ok_or_else(|| "根主题不能调整同级顺序".to_string())?;
    let parent =
        find_topic_mut(root, &parent_id)?.ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
    let children = children_mut(parent, branch)?;
    let target = index as isize + offset;
    if target < 0 || target >= children.len() as isize {
        return Ok(());
    }
    children.swap(index, target as usize);
    Ok(())
}

fn reparent_topic(
    root: &mut Value,
    topic_id: &str,
    new_parent_id: &str,
    index: usize,
) -> Result<(), String> {
    if topic_id == new_parent_id {
        return Err("主题不能成为自己的父主题".to_string());
    }
    if root.get("id").and_then(Value::as_str) == Some(topic_id) {
        return Err("根主题不能重新挂载".to_string());
    }
    if !topic_exists(root, new_parent_id) {
        return Err(format!("找不到新父主题 {new_parent_id}"));
    }
    if topic_contains_id(root, topic_id, new_parent_id)? {
        return Err("新父主题位于待移动主题的子树中".to_string());
    }

    let (old_parent_id, old_branch, old_index) =
        find_child_location(root, topic_id).ok_or_else(|| format!("找不到主题 {topic_id}"))?;
    let old_parent = find_topic_mut(root, &old_parent_id)?
        .ok_or_else(|| format!("找不到父主题 {old_parent_id}"))?;
    let old_children = children_mut(old_parent, old_branch)?;
    let topic = old_children.remove(old_index);

    let new_parent = find_topic_mut(root, new_parent_id)?
        .ok_or_else(|| format!("找不到新父主题 {new_parent_id}"))?;
    let new_children = attached_children_mut(new_parent)?;
    if index > new_children.len() {
        return Err(format!(
            "目标索引 {index} 超出范围（可用范围 0..={}）",
            new_children.len()
        ));
    }
    new_children.insert(index, topic);
    Ok(())
}

fn topic_exists(topic: &Value, id: &str) -> bool {
    if topic.get("id").and_then(Value::as_str) == Some(id) {
        return true;
    }
    let Some(children) = topic.get("children").and_then(Value::as_object) else {
        return false;
    };
    ["attached", "detached"]
        .iter()
        .filter_map(|branch| children.get(*branch).and_then(Value::as_array))
        .flatten()
        .any(|child| topic_exists(child, id))
}

fn topic_contains_id(topic: &Value, topic_id: &str, target_id: &str) -> Result<bool, String> {
    if topic.get("id").and_then(Value::as_str) == Some(topic_id) {
        return subtree_contains_id(topic, target_id);
    }
    let Some(children) = topic.get("children") else {
        return Ok(false);
    };
    let children = children
        .as_object()
        .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
    for branch in ["attached", "detached"] {
        let Some(values) = children.get(branch) else {
            continue;
        };
        let values = values
            .as_array()
            .ok_or_else(|| format!("主题 children.{branch} 字段格式无效"))?;
        for child in values {
            if topic_contains_id(child, topic_id, target_id)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn subtree_contains_id(topic: &Value, target_id: &str) -> Result<bool, String> {
    if topic.get("id").and_then(Value::as_str) == Some(target_id) {
        return Ok(true);
    }
    let Some(children) = topic.get("children") else {
        return Ok(false);
    };
    let children = children
        .as_object()
        .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
    for branch in ["attached", "detached"] {
        let Some(values) = children.get(branch) else {
            continue;
        };
        let values = values
            .as_array()
            .ok_or_else(|| format!("主题 children.{branch} 字段格式无效"))?;
        for child in values {
            if subtree_contains_id(child, target_id)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn assign_new_ids(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        if object.contains_key("id") {
            object.insert("id".to_string(), Value::String(new_topic_id()));
        }
        if let Some(children) = object.get_mut("children").and_then(Value::as_object_mut) {
            for branch in ["attached", "detached", "summary", "callout"] {
                if let Some(values) = children.get_mut(branch).and_then(Value::as_array_mut) {
                    for child in values {
                        *child = assign_new_ids(child.clone());
                    }
                }
            }
        }
    }
    value
}

fn normalized_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("主题标题不能为空".to_string());
    }
    Ok(title.to_owned())
}

fn find_topic_mut<'a>(topic: &'a mut Value, id: &str) -> Result<Option<&'a mut Value>, String> {
    if topic.get("id").and_then(Value::as_str) == Some(id) {
        return Ok(Some(topic));
    }
    let object = topic
        .as_object_mut()
        .ok_or_else(|| "主题必须是对象".to_string())?;
    let Some(children) = object.get_mut("children") else {
        return Ok(None);
    };
    let children = children
        .as_object_mut()
        .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
    let attached_contains = children
        .get("attached")
        .map(|value| contains_topic(value, id, "attached"))
        .transpose()?
        .unwrap_or(false);
    if attached_contains {
        let value = children
            .get_mut("attached")
            .expect("attached branch checked for target");
        return find_topic_in_branch(value, id, "attached");
    }
    let detached_contains = children
        .get("detached")
        .map(|value| contains_topic(value, id, "detached"))
        .transpose()?
        .unwrap_or(false);
    if detached_contains {
        let value = children
            .get_mut("detached")
            .expect("detached branch checked for target");
        return find_topic_in_branch(value, id, "detached");
    }
    Ok(None)
}

fn contains_topic(value: &Value, id: &str, branch: &str) -> Result<bool, String> {
    let children = value
        .as_array()
        .ok_or_else(|| format!("主题 children.{branch} 字段格式无效"))?;
    for child in children {
        if child.get("id").and_then(Value::as_str) == Some(id) {
            return Ok(true);
        }
        let Some(grandchildren) = child.get("children") else {
            continue;
        };
        let grandchildren = grandchildren
            .as_object()
            .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
        for nested_branch in ["attached", "detached"] {
            if let Some(nested) = grandchildren.get(nested_branch)
                && contains_topic(nested, id, nested_branch)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn find_topic_in_branch<'a>(
    value: &'a mut Value,
    id: &str,
    branch: &str,
) -> Result<Option<&'a mut Value>, String> {
    let children = value
        .as_array_mut()
        .ok_or_else(|| format!("主题 children.{branch} 字段格式无效"))?;
    for child in children {
        if let Some(found) = find_topic_mut(child, id)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildBranch {
    Attached,
    Detached,
}

impl ChildBranch {
    fn key(self) -> &'static str {
        match self {
            Self::Attached => "attached",
            Self::Detached => "detached",
        }
    }
}

fn find_child_location(root: &Value, id: &str) -> Option<(String, ChildBranch, usize)> {
    let parent_id = root.get("id").and_then(Value::as_str)?;
    if let Some(children) = root.get("children").and_then(Value::as_object) {
        for branch in [ChildBranch::Attached, ChildBranch::Detached] {
            let Some(child_values) = children.get(branch.key()).and_then(Value::as_array) else {
                continue;
            };
            for (index, child) in child_values.iter().enumerate() {
                if child.get("id").and_then(Value::as_str) == Some(id) {
                    return Some((parent_id.to_owned(), branch, index));
                }
                if let Some(found) = find_child_location(child, id) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn children_mut(topic: &mut Value, branch: ChildBranch) -> Result<&mut Vec<Value>, String> {
    let object = topic
        .as_object_mut()
        .ok_or_else(|| "主题必须是对象".to_string())?;
    if !object.contains_key("children") {
        object.insert("children".to_owned(), json!({}));
    }
    let children = object
        .get_mut("children")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
    if !children.contains_key(branch.key()) {
        children.insert(branch.key().to_owned(), Value::Array(Vec::new()));
    }
    children
        .get_mut(branch.key())
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("主题 children.{} 字段格式无效", branch.key()))
}

fn attached_children_mut(topic: &mut Value) -> Result<&mut Vec<Value>, String> {
    children_mut(topic, ChildBranch::Attached)
}

pub fn new_topic_id() -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{:032x}", now ^ u128::from(sequence))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mindmap::CONTENT_JSON_ENTRY;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn synthetic_package(content: Value) -> Vec<u8> {
        let mut output = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut output);
            writer
                .start_file(CONTENT_JSON_ENTRY, SimpleFileOptions::default())
                .unwrap();
            writer
                .write_all(&serde_json::to_vec(&content).unwrap())
                .unwrap();
            writer
                .start_file("resources/unknown.bin", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"unknown").unwrap();
            writer.finish().unwrap();
        }
        output.into_inner()
    }

    fn content() -> Value {
        json!([
            {
                "id": "sheet",
                "title": "Session",
                "rootTopic": {
                    "id": "root",
                    "title": "Root",
                    "futureRoot": true,
                    "children": {"attached": [
                        {"id": "a", "title": "A", "futureTopic": {"kept": true}}
                    ]}
                }
            }
        ])
    }

    #[test]
    fn commands_undo_redo_and_preserve_unrelated_opaque_fields() {
        let package = XmindPackage::from_bytes(synthetic_package(content())).unwrap();
        let mut session = MindmapSession {
            package,
            undo: Vec::new(),
            redo: Vec::new(),
            recovery_path: None,
        };
        session
            .execute(MindmapCommand::RenameTopic {
                sheet_index: 0,
                topic_id: "a".to_owned(),
                title: "Renamed".to_owned(),
            })
            .unwrap();
        session
            .execute(MindmapCommand::AddChild {
                sheet_index: 0,
                parent_id: "a".to_owned(),
                topic_id: "new".to_owned(),
                title: "New".to_owned(),
            })
            .unwrap();

        let document = session.document().unwrap();
        assert_eq!(document.topic(0, "a").unwrap().title, "Renamed");
        assert_eq!(
            document.topic(0, "new").unwrap().parent_id.as_deref(),
            Some("a")
        );
        assert_eq!(
            document.topic(0, "a").unwrap().opaque_fields["futureTopic"]["kept"],
            true
        );
        assert_eq!(session.undo_depth(), 2);

        assert!(session.undo().unwrap());
        assert!(session.document().unwrap().topic(0, "new").is_none());
        assert!(session.redo().unwrap());
        assert!(session.document().unwrap().topic(0, "new").is_some());
    }

    #[test]
    fn recovery_round_trip_preserves_unknown_zip_entry() {
        let dir = std::env::temp_dir().join(format!(
            "kite-mindmap-session-{}-{}",
            std::process::id(),
            new_topic_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.xmind");
        let journal = dir.join("source.recovery.json");
        fs::write(&source, synthetic_package(content())).unwrap();

        let mut session = MindmapSession::open(&source).unwrap();
        session.set_recovery_path(Some(journal.clone())).unwrap();
        session
            .execute(MindmapCommand::RenameTopic {
                sheet_index: 0,
                topic_id: "a".to_owned(),
                title: "Recovered".to_owned(),
            })
            .unwrap();
        assert!(journal.exists());
        drop(session);

        let mut recovered = MindmapSession::recover(&journal).unwrap();
        assert_eq!(
            recovered.document().unwrap().topic(0, "a").unwrap().title,
            "Recovered"
        );
        recovered.save().unwrap();
        assert!(!journal.exists());
        let reopened = XmindPackage::open(&source).unwrap();
        assert_eq!(
            reopened
                .entry_bytes("resources/unknown.bin")
                .unwrap()
                .as_deref(),
            Some(b"unknown".as_slice())
        );

        let _ = fs::remove_dir_all(dir);
    }
}
