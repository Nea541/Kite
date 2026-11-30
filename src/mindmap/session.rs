//! Editable Mindmap session with Core-owned commands, history, and recovery.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use atomicwrites::{AllowOverwrite, AtomicFile};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::document::{MindmapDocument, MindmapDocumentError};
use super::{XmindError, XmindPackage, XmindSaveReport};

#[derive(Clone, Debug, PartialEq, Eq)]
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
    DeleteTopic {
        sheet_index: usize,
        topic_id: String,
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
    #[error("恢复日志无效：{0}")]
    InvalidRecovery(String),
    #[error("恢复源文件已被外部修改")]
    RecoverySourceModified,
    #[error("恢复日志 I/O 失败：{0}")]
    RecoveryIo(#[from] std::io::Error),
    #[error("恢复日志序列化失败：{0}")]
    RecoveryJson(#[from] serde_json::Error),
}

#[derive(Debug)]
pub struct MindmapSession {
    package: XmindPackage,
    undo: Vec<Value>,
    redo: Vec<Value>,
    recovery_path: Option<PathBuf>,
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
    pub fn replace_content(&mut self, content: Value) {
        self.package.replace_content(content);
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
        let before = self.package.content().clone();
        self.package.edit_content_json(|content| {
            apply_command(content, &command)
                .map_err(|message| XmindError::Save(message.to_string()))
        })?;
        if self.package.content() == &before {
            return Ok(());
        }
        self.undo.push(before);
        self.redo.clear();
        if let Some(path) = self.recovery_path.clone() {
            self.write_recovery(&path)?;
        }
        Ok(())
    }

    pub fn undo(&mut self) -> Result<bool, MindmapSessionError> {
        let Some(previous) = self.undo.pop() else {
            return Ok(false);
        };
        let current = self.package.content().clone();
        self.package.replace_content(previous);
        self.redo.push(current);
        if let Some(path) = self.recovery_path.clone() {
            self.write_recovery(&path)?;
        }
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool, MindmapSessionError> {
        let Some(next) = self.redo.pop() else {
            return Ok(false);
        };
        let current = self.package.content().clone();
        self.package.replace_content(next);
        self.undo.push(current);
        if let Some(path) = self.recovery_path.clone() {
            self.write_recovery(&path)?;
        }
        Ok(true)
    }

    /// Associate an atomic recovery journal with subsequent edits.
    pub fn set_recovery_path(&mut self, path: Option<PathBuf>) {
        self.recovery_path = path;
    }

    pub fn write_recovery(&self, path: &Path) -> Result<(), MindmapSessionError> {
        let source_path = self
            .package
            .source_path()
            .ok_or_else(|| MindmapSessionError::InvalidRecovery("文档没有源路径".to_string()))?;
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
        let bytes = serde_json::to_vec_pretty(&journal)?;
        AtomicFile::new(path, AllowOverwrite)
            .write(|file| std::io::Write::write_all(file, &bytes))
            .map_err(std::io::Error::other)?;
        Ok(())
    }

    pub fn save(&mut self) -> Result<XmindSaveReport, MindmapSessionError> {
        let report = self.package.save()?;
        if let Some(path) = self.recovery_path.as_deref() {
            remove_if_exists(path)?;
        }
        Ok(report)
    }

    pub fn save_as(&mut self, path: &Path) -> Result<XmindSaveReport, MindmapSessionError> {
        let report = self.package.save_as(path)?;
        if let Some(path) = self.recovery_path.as_deref() {
            remove_if_exists(path)?;
        }
        Ok(report)
    }

    /// Recover an unsaved edit from an atomic journal.
    ///
    /// Recovery is rejected if the source package changed after the journal was
    /// written. Unknown ZIP entries are loaded from the current source package,
    /// then only `content.json` is replaced with the journaled value.
    pub fn recover(journal_path: &Path) -> Result<Self, MindmapSessionError> {
        let bytes = fs::read(journal_path)?;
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
        let source_path = PathBuf::from(&journal.source_path);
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

fn apply_command(content: &mut Value, command: &MindmapCommand) -> Result<(), String> {
    let sheets = content
        .as_array_mut()
        .ok_or_else(|| "content.json 根节点必须是数组".to_string())?;
    let sheet_index = match command {
        MindmapCommand::RenameTopic { sheet_index, .. }
        | MindmapCommand::AddChild { sheet_index, .. }
        | MindmapCommand::DeleteTopic { sheet_index, .. } => *sheet_index,
    };
    let root = sheets
        .get_mut(sheet_index)
        .and_then(|sheet| sheet.get_mut("rootTopic"))
        .ok_or_else(|| format!("找不到 sheet {sheet_index}"))?;

    match command {
        MindmapCommand::RenameTopic {
            topic_id, title, ..
        } => {
            let title = normalized_title(title)?;
            let topic =
                find_topic_mut(root, topic_id).ok_or_else(|| format!("找不到主题 {topic_id}"))?;
            topic["title"] = Value::String(title);
        }
        MindmapCommand::AddChild {
            parent_id,
            topic_id,
            title,
            ..
        } => {
            if find_topic_mut(root, topic_id).is_some() {
                return Err(format!("新主题 id {topic_id:?} 已存在"));
            }
            let title = normalized_title(title)?;
            let parent = find_topic_mut(root, parent_id)
                .ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
            let children = attached_children_mut(parent)?;
            children.push(json!({
                "id": topic_id,
                "class": "topic",
                "title": title,
            }));
        }
        MindmapCommand::DeleteTopic { topic_id, .. } => {
            if root.get("id").and_then(Value::as_str) == Some(topic_id.as_str()) {
                return Err("根主题不能删除".to_string());
            }
            let parent_id =
                find_parent_id(root, topic_id).ok_or_else(|| format!("找不到主题 {topic_id}"))?;
            let parent = find_topic_mut(root, &parent_id)
                .ok_or_else(|| format!("找不到父主题 {parent_id}"))?;
            let children = attached_children_mut(parent)?;
            let index = children
                .iter()
                .position(|child| child.get("id").and_then(Value::as_str) == Some(topic_id))
                .ok_or_else(|| format!("找不到主题 {topic_id}"))?;
            children.remove(index);
        }
    }
    Ok(())
}

fn normalized_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("主题标题不能为空".to_string());
    }
    Ok(title.to_owned())
}

fn find_topic_mut<'a>(topic: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    if topic.get("id").and_then(Value::as_str) == Some(id) {
        return Some(topic);
    }
    if let Some(children) = topic
        .get_mut("children")
        .and_then(|children| children.get_mut("attached"))
        .and_then(Value::as_array_mut)
    {
        for child in children {
            if let Some(found) = find_topic_mut(child, id) {
                return Some(found);
            }
        }
    }
    None
}

fn find_parent_id(topic: &Value, id: &str) -> Option<String> {
    let parent_id = topic.get("id").and_then(Value::as_str)?;
    if let Some(children) = topic
        .get("children")
        .and_then(|children| children.get("attached"))
        .and_then(Value::as_array)
    {
        for child in children {
            if child.get("id").and_then(Value::as_str) == Some(id) {
                return Some(parent_id.to_owned());
            }
            if let Some(found) = find_parent_id(child, id) {
                return Some(found);
            }
        }
    }
    None
}

fn attached_children_mut(topic: &mut Value) -> Result<&mut Vec<Value>, String> {
    let object = topic
        .as_object_mut()
        .ok_or_else(|| "主题必须是对象".to_string())?;
    if !object.contains_key("children") {
        object.insert("children".to_owned(), json!({"attached": []}));
    }
    let children = object
        .get_mut("children")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
    if !children.contains_key("attached") {
        children.insert("attached".to_owned(), Value::Array(Vec::new()));
    }
    children
        .get_mut("attached")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "主题 children.attached 字段格式无效".to_string())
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
        session.set_recovery_path(Some(journal.clone()));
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
