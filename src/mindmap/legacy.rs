//! Read-only XMind 8 (`content.xml`) compatibility and modern migration.
//!
//! Legacy files are never saved back in-place. Migration emits a modern
//! `content.json` package and reports legacy capabilities that are not yet
//! mapped losslessly.

use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use atomicwrites::{AllowOverwrite, AtomicFile};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::path_identity::ensure_distinct_path;
use super::{
    CONTENT_JSON_ENTRY, CONTENT_XML_ENTRY, MAX_CONTENT_JSON_BYTES, MAX_XMIND_ENTRY_BYTES,
    MAX_XMIND_PACKAGE_BYTES, MAX_XMIND_UNCOMPRESSED_BYTES,
};

const CONTENT_NS: &str = "urn:xmind:xmap:xmlns:content:2.0";

#[derive(Debug, Error)]
pub enum LegacyXmindError {
    #[error("无法读取 XMind 8 文件：{0}")]
    Io(#[from] std::io::Error),
    #[error("无法读取 XMind 8 ZIP：{0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("无法解析 XMind 8 content.xml：{0}")]
    Xml(#[from] roxmltree::Error),
    #[error("XMind 8 content.xml 不是 UTF-8：{0}")]
    Utf8(#[from] std::str::Utf8Error),
    #[error("该文件已是现代 content.json 包，不需要 Legacy 迁移")]
    ModernPackage,
    #[error("XMind 8 文件缺少 content.xml")]
    MissingContentXml,
    #[error("XMind 8 content.xml 超过大小上限")]
    ContentTooLarge,
    #[error("XMind 8 文件超过大小上限")]
    PackageTooLarge,
    #[error("XMind 8 content.xml 没有可用 sheet")]
    EmptyDocument,
    #[error("XMind 8 sheet 缺少稳定的 id")]
    MissingSheetId,
    #[error("XMind 8 sheet id {sheet_id:?} 重复")]
    DuplicateSheetId { sheet_id: String },
    #[error("XMind 8 topic 缺少稳定的 id")]
    MissingTopicId,
    #[error("XMind 8 topic id {topic_id:?} 重复")]
    DuplicateTopicId { topic_id: String },
    #[error("Legacy 迁移结果不是有效 MindmapDocument：{0}")]
    InvalidMigration(String),
    #[error("无法写入迁移后的现代 XMind：{0}")]
    Save(String),
    #[error("迁移输出路径与 Legacy 源文件相同或指向同一文件：{0:?}")]
    UnsafeOutputPath(PathBuf),
    #[error("从字节构造的 Legacy 文档没有源路径，不能执行带覆盖保护的路径迁移")]
    MissingSourcePath,
    #[error("XMind 8 ZIP 条目 {name:?} 解压后超过 {limit} 字节上限（声明大小 {size}）")]
    EntryTooLarge { name: String, size: u64, limit: u64 },
    #[error("XMind 8 ZIP 解压后总大小超过 {limit} 字节上限（声明总大小 {total}）")]
    AggregateUncompressedTooLarge { total: u64, limit: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyXmindPackage {
    pub source_sha256: String,
    pub source_path: Option<PathBuf>,
    pub entries: Vec<String>,
    pub sheets: Vec<LegacySheet>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacySheet {
    pub id: String,
    pub title: String,
    pub theme_id: Option<String>,
    pub root_topic: LegacyTopic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyTopic {
    pub id: String,
    pub title: String,
    pub structure_class: Option<String>,
    pub notes: Option<String>,
    pub children: Vec<LegacyTopic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyMigration {
    pub bytes: Vec<u8>,
    pub source_sha256: String,
    pub output_sha256: String,
    pub sheet_count: usize,
    pub topic_count: usize,
    pub warnings: Vec<LegacyMigrationWarning>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationWarning {
    pub code: String,
    pub message: String,
    pub count: usize,
    pub entries: Vec<String>,
}

impl LegacyXmindPackage {
    pub fn open(path: &Path) -> Result<Self, LegacyXmindError> {
        let metadata = fs::metadata(path)?;
        if metadata.len() > MAX_XMIND_PACKAGE_BYTES {
            return Err(LegacyXmindError::PackageTooLarge);
        }
        let bytes = fs::read(path)?;
        let mut package = Self::from_bytes(bytes)?;
        package.source_path = Some(dunce::canonicalize(path)?);
        Ok(package)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, LegacyXmindError> {
        if bytes.len() as u64 > MAX_XMIND_PACKAGE_BYTES {
            return Err(LegacyXmindError::PackageTooLarge);
        }
        let source_sha256 = format!("{:x}", Sha256::digest(&bytes));
        let mut archive = ZipArchive::new(Cursor::new(&bytes))?;
        if archive.by_name(CONTENT_JSON_ENTRY).is_ok() {
            return Err(LegacyXmindError::ModernPackage);
        }
        let entries = (0..archive.len())
            .map(|index| {
                archive
                    .by_index_raw(index)
                    .map(|entry| entry.name().to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut xml = Vec::new();
        {
            let entry = archive
                .by_name(CONTENT_XML_ENTRY)
                .map_err(|_| LegacyXmindError::MissingContentXml)?;
            if entry.size() > MAX_CONTENT_JSON_BYTES {
                return Err(LegacyXmindError::ContentTooLarge);
            }
            entry
                .take(MAX_CONTENT_JSON_BYTES + 1)
                .read_to_end(&mut xml)?;
            if xml.len() as u64 > MAX_CONTENT_JSON_BYTES {
                return Err(LegacyXmindError::ContentTooLarge);
            }
        }
        let xml = std::str::from_utf8(&xml)?;
        let document = Document::parse(xml)?;
        let sheets = document
            .root_element()
            .children()
            .filter(|node| is_element(*node, "sheet"))
            .map(parse_sheet)
            .collect::<Result<Vec<_>, _>>()?;
        if sheets.is_empty() {
            return Err(LegacyXmindError::EmptyDocument);
        }
        validate_legacy_identities(&sheets)?;
        Ok(Self {
            source_sha256,
            source_path: None,
            entries,
            sheets,
        })
    }

    pub fn topic_count(&self) -> usize {
        self.sheets
            .iter()
            .map(|sheet| count_legacy_topics(&sheet.root_topic))
            .sum()
    }

    pub fn migrate(
        &self,
        source_entries: &[(String, Vec<u8>)],
    ) -> Result<LegacyMigration, LegacyXmindError> {
        let mut content = Vec::with_capacity(self.sheets.len());
        for sheet in &self.sheets {
            let mut sheet_object = Map::new();
            sheet_object.insert("id".to_owned(), Value::String(sheet.id.clone()));
            sheet_object.insert("class".to_owned(), Value::String("sheet".to_owned()));
            if !sheet.title.is_empty() {
                sheet_object.insert("title".to_owned(), Value::String(sheet.title.clone()));
            }
            if let Some(theme_id) = &sheet.theme_id {
                sheet_object.insert("legacyThemeId".to_owned(), Value::String(theme_id.clone()));
            }
            sheet_object.insert("rootTopic".to_owned(), migrate_topic(&sheet.root_topic));
            content.push(Value::Object(sheet_object));
        }

        let warnings = legacy_migration_warnings(self, source_entries);
        let content_value = Value::Array(content);
        crate::mindmap::MindmapDocument::from_content_value(&content_value)
            .map_err(|error| LegacyXmindError::InvalidMigration(error.to_string()))?;

        let content_bytes = serde_json::to_vec(&content_value)
            .map_err(|error| LegacyXmindError::Save(error.to_string()))?;
        let metadata = json!({
            "creator": {"name": "Kite", "version": env!("CARGO_PKG_VERSION")},
            "dataStructureVersion": "3",
            "migration": {
                "from": "xmind-8-content-xml",
                "sourceSha256": self.source_sha256,
                "legacyThemeMapping": "partial",
            }
        });
        let manifest = json!({
            "file-entries": {
                CONTENT_JSON_ENTRY: {},
                "metadata.json": {}
            }
        });
        let bytes = write_modern_zip(
            &content_bytes,
            &serde_json::to_vec(&metadata)
                .map_err(|error| LegacyXmindError::Save(error.to_string()))?,
            &serde_json::to_vec(&manifest)
                .map_err(|error| LegacyXmindError::Save(error.to_string()))?,
        )?;
        let output_sha256 = format!("{:x}", Sha256::digest(&bytes));
        Ok(LegacyMigration {
            bytes,
            source_sha256: self.source_sha256.clone(),
            output_sha256,
            sheet_count: self.sheets.len(),
            topic_count: self.topic_count(),
            warnings,
        })
    }

    pub fn migrate_to_path(
        &self,
        source_entries: &[(String, Vec<u8>)],
        output: &Path,
    ) -> Result<LegacyMigration, LegacyXmindError> {
        let source_path = self
            .source_path
            .as_deref()
            .ok_or(LegacyXmindError::MissingSourcePath)?;
        ensure_distinct_path(source_path, output)
            .map_err(|_| LegacyXmindError::UnsafeOutputPath(output.to_path_buf()))?;
        let migration = self.migrate(source_entries)?;
        AtomicFile::new(output, AllowOverwrite)
            .write(|file| file.write_all(&migration.bytes))
            .map_err(|error| LegacyXmindError::Save(error.to_string()))?;
        Ok(migration)
    }
}

/// Read every raw entry so migration callers can report unsupported capabilities.
pub fn read_entries(path: &Path) -> Result<Vec<(String, Vec<u8>)>, LegacyXmindError> {
    read_entries_with_limits(path, MAX_XMIND_ENTRY_BYTES, MAX_XMIND_UNCOMPRESSED_BYTES)
}

/// Read all raw entries with explicit per-entry and aggregate uncompressed budgets.
pub fn read_entries_with_limits(
    path: &Path,
    per_entry_limit: u64,
    aggregate_limit: u64,
) -> Result<Vec<(String, Vec<u8>)>, LegacyXmindError> {
    let metadata = fs::metadata(path)?;
    if metadata.len() > MAX_XMIND_PACKAGE_BYTES {
        return Err(LegacyXmindError::PackageTooLarge);
    }
    let bytes = fs::read(path)?;
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut entries = Vec::with_capacity(archive.len());
    let mut total = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_owned();
        let mut payload = Vec::new();
        let mut entry_total = 0_u64;
        loop {
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            entry_total = entry_total.saturating_add(read as u64);
            total = total.saturating_add(read as u64);
            if entry_total > per_entry_limit {
                return Err(LegacyXmindError::EntryTooLarge {
                    name,
                    size: entry_total,
                    limit: per_entry_limit,
                });
            }
            if total > aggregate_limit {
                return Err(LegacyXmindError::AggregateUncompressedTooLarge {
                    total,
                    limit: aggregate_limit,
                });
            }
            payload.extend_from_slice(&buffer[..read]);
        }
        entries.push((name, payload));
    }
    Ok(entries)
}

fn legacy_migration_warnings(
    package: &LegacyXmindPackage,
    source_entries: &[(String, Vec<u8>)],
) -> Vec<LegacyMigrationWarning> {
    let mut warnings = Vec::new();
    for (name, _) in source_entries {
        if name == CONTENT_XML_ENTRY {
            continue;
        }
        warnings.push(LegacyMigrationWarning {
            code: "DROPPED_ENTRY".to_string(),
            message: format!("Legacy ZIP 条目 {name} 未进入迁移包"),
            count: 1,
            entries: vec![name.clone()],
        });
    }

    if package.sheets.iter().any(|sheet| sheet.theme_id.is_some()) {
        warnings.push(LegacyMigrationWarning {
            code: "LEGACY_THEME_REFERENCE".to_string(),
            message: "Legacy theme ids 仅作为 legacyThemeId 保留，视觉映射尚未完成".to_string(),
            count: package
                .sheets
                .iter()
                .filter(|sheet| sheet.theme_id.is_some())
                .count(),
            entries: Vec::new(),
        });
    }

    let Some(content_xml) = source_entries
        .iter()
        .find(|(name, _)| name == CONTENT_XML_ENTRY)
        .map(|(_, bytes)| bytes.as_slice())
    else {
        return warnings;
    };
    let label_count = count_named_elements(content_xml, "label");
    if label_count > 0 {
        warnings.push(LegacyMigrationWarning {
            code: "LEGACY_LABELS".to_string(),
            message: "Legacy labels 尚未迁移".to_string(),
            count: label_count,
            entries: vec![CONTENT_XML_ENTRY.to_string()],
        });
    }
    let feature_counts = [
        (
            "LEGACY_RICH_TEXT_NOTES",
            b"<html>".as_slice(),
            "notes HTML/rich-text runs 尚未迁移",
        ),
        (
            "LEGACY_DETACHED_GROUPS",
            b"type=\"detached\"".as_slice(),
            "detached topic groups 尚未迁移",
        ),
        (
            "LEGACY_MARKERS",
            b"<marker-ref".as_slice(),
            "markers 尚未迁移",
        ),
        (
            "LEGACY_RELATIONSHIPS",
            b"<relationship".as_slice(),
            "relationships 尚未迁移",
        ),
        (
            "LEGACY_BOUNDARIES",
            b"<boundary".as_slice(),
            "boundaries 尚未迁移",
        ),
        (
            "LEGACY_SUMMARIES",
            b"<summary".as_slice(),
            "summaries 尚未迁移",
        ),
        (
            "LEGACY_EXTENSIONS",
            b"<extensions".as_slice(),
            "extensions 尚未迁移",
        ),
    ];
    for (code, needle, message) in feature_counts {
        let count = count_bytes(content_xml, needle);
        if count > 0 {
            warnings.push(LegacyMigrationWarning {
                code: code.to_string(),
                message: message.to_string(),
                count,
                entries: vec![CONTENT_XML_ENTRY.to_string()],
            });
        }
    }
    let note_image_count = count_legacy_note_images(content_xml);
    if note_image_count > 0 {
        warnings.push(LegacyMigrationWarning {
            code: "LEGACY_NOTE_IMAGES".to_string(),
            message: "note image references 尚未迁移".to_string(),
            count: note_image_count,
            entries: vec![CONTENT_XML_ENTRY.to_string()],
        });
    }
    warnings
}

fn count_named_elements(content_xml: &[u8], name: &str) -> usize {
    let Ok(xml) = std::str::from_utf8(content_xml) else {
        return 0;
    };
    let Ok(document) = Document::parse(xml) else {
        return 0;
    };
    document
        .descendants()
        .filter(|node| is_element(*node, name))
        .count()
}

fn count_legacy_note_images(content_xml: &[u8]) -> usize {
    let Ok(xml) = std::str::from_utf8(content_xml) else {
        return 0;
    };
    let Ok(document) = Document::parse(xml) else {
        return 0;
    };
    document
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "img")
        .filter(|node| {
            node.ancestors()
                .any(|ancestor| ancestor.is_element() && ancestor.tag_name().name() == "notes")
        })
        .count()
}

fn parse_sheet(node: Node<'_, '_>) -> Result<LegacySheet, LegacyXmindError> {
    let id = node
        .attribute("id")
        .map(ToOwned::to_owned)
        .ok_or(LegacyXmindError::MissingSheetId)?;
    let title = child_text(node, "title").unwrap_or_default();
    let theme_id = node.attribute("theme").map(ToOwned::to_owned);
    let root = child_element(node, "topic").ok_or(LegacyXmindError::EmptyDocument)?;
    Ok(LegacySheet {
        id,
        title,
        theme_id,
        root_topic: parse_topic(root)?,
    })
}

fn parse_topic(node: Node<'_, '_>) -> Result<LegacyTopic, LegacyXmindError> {
    let id = node
        .attribute("id")
        .map(ToOwned::to_owned)
        .ok_or(LegacyXmindError::MissingTopicId)?;
    let title = child_text(node, "title").unwrap_or_default();
    let structure_class = node.attribute("structure-class").map(ToOwned::to_owned);
    let notes = child_element(node, "notes")
        .and_then(|notes| child_text(notes, "plain"))
        .filter(|notes| !notes.is_empty());
    let children = child_element(node, "children")
        .into_iter()
        .flat_map(|children| children.children())
        .filter(|topic_group| {
            is_element(*topic_group, "topics") && topic_group.attribute("type") == Some("attached")
        })
        .flat_map(|topic_group| topic_group.children())
        .filter(|topic| is_element(*topic, "topic"))
        .map(parse_topic)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(LegacyTopic {
        id,
        title,
        structure_class,
        notes,
        children,
    })
}

fn validate_legacy_identities(sheets: &[LegacySheet]) -> Result<(), LegacyXmindError> {
    let mut sheet_ids = BTreeSet::new();
    let mut topic_ids = BTreeSet::new();
    for sheet in sheets {
        if !sheet_ids.insert(sheet.id.clone()) {
            return Err(LegacyXmindError::DuplicateSheetId {
                sheet_id: sheet.id.clone(),
            });
        }
        validate_legacy_topic_identity(&sheet.root_topic, &mut topic_ids)?;
    }
    Ok(())
}

fn validate_legacy_topic_identity(
    topic: &LegacyTopic,
    ids: &mut BTreeSet<String>,
) -> Result<(), LegacyXmindError> {
    if !ids.insert(topic.id.clone()) {
        return Err(LegacyXmindError::DuplicateTopicId {
            topic_id: topic.id.clone(),
        });
    }
    for child in &topic.children {
        validate_legacy_topic_identity(child, ids)?;
    }
    Ok(())
}

fn migrate_topic(topic: &LegacyTopic) -> Value {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(topic.id.clone()));
    object.insert("class".to_owned(), Value::String("topic".to_owned()));
    object.insert("title".to_owned(), Value::String(topic.title.clone()));
    if let Some(structure_class) = &topic.structure_class {
        object.insert(
            "structureClass".to_owned(),
            Value::String(structure_class.clone()),
        );
    }
    if let Some(notes) = &topic.notes {
        object.insert(
            "notes".to_owned(),
            json!({"plain": {"content": notes}, "legacyPlainText": true}),
        );
    }
    if !topic.children.is_empty() {
        object.insert(
            "children".to_owned(),
            json!({"attached": topic.children.iter().map(migrate_topic).collect::<Vec<_>>() }),
        );
    }
    Value::Object(object)
}

fn is_element(node: Node<'_, '_>, name: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == name
        && matches!(node.tag_name().namespace(), Some(CONTENT_NS) | None)
}

fn child_element<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|child| is_element(*child, name))
}

fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child_element(node, name)
        .and_then(|child| child.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn count_legacy_topics(topic: &LegacyTopic) -> usize {
    1 + topic
        .children
        .iter()
        .map(count_legacy_topics)
        .sum::<usize>()
}

fn count_bytes(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

fn write_modern_zip(
    content: &[u8],
    metadata: &[u8],
    manifest: &[u8],
) -> Result<Vec<u8>, LegacyXmindError> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut output);
        for (name, bytes) in [
            (CONTENT_JSON_ENTRY, content),
            ("metadata.json", metadata),
            ("manifest.json", manifest),
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .map_err(|error| LegacyXmindError::Save(error.to_string()))?;
            writer
                .write_all(bytes)
                .map_err(|error| LegacyXmindError::Save(error.to_string()))?;
        }
        writer
            .finish()
            .map_err(|error| LegacyXmindError::Save(error.to_string()))?;
    }
    Ok(output.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mindmap::XmindPackage;
    use std::path::PathBuf;

    const FIXTURE: &str = "tests/fixtures/mindmap/xmind-8-legacy.xmind";

    #[test]
    fn reads_real_xmind_8_multisheet_fixture() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
        let package = LegacyXmindPackage::open(&path).unwrap();
        assert_eq!(package.sheets.len(), 2);
        assert_eq!(package.topic_count(), 41);
        assert_eq!(package.sheets[0].title, "Sheet 1");
        assert_eq!(package.sheets[0].root_topic.title, "test");
        assert!(package.entries.iter().any(|entry| entry == "styles.xml"));
        assert!(package.entries.iter().any(|entry| entry == "comments.xml"));
    }

    #[test]
    fn structured_warnings_include_note_images_and_dropped_entries() {
        let package = LegacyXmindPackage {
            source_sha256: "source".to_string(),
            source_path: None,
            entries: vec!["content.xml".to_string(), "comments.xml".to_string()],
            sheets: Vec::new(),
        };
        let note_image_xml = br#"<xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0" xmlns:xhtml="http://www.w3.org/1999/xhtml"><sheet id="s"><topic id="t"><title>T</title><notes><xhtml:img src="attachments/note.png"/></notes></topic></sheet></xmap-content>"#;
        let entries = vec![
            (CONTENT_XML_ENTRY.to_string(), note_image_xml.to_vec()),
            ("comments.xml".to_string(), b"comments".to_vec()),
        ];
        let warnings = legacy_migration_warnings(&package, &entries);
        assert!(
            warnings
                .iter()
                .any(|warning| { warning.code == "LEGACY_NOTE_IMAGES" && warning.count == 1 })
        );
        assert!(warnings.iter().any(|warning| {
            warning.code == "DROPPED_ENTRY" && warning.entries == vec!["comments.xml".to_string()]
        }));
    }

    #[test]
    fn migrates_legacy_tree_to_a_readable_modern_package() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
        let package = LegacyXmindPackage::open(&path).unwrap();
        let entries = read_entries(&path).unwrap();
        let migration = package.migrate(&entries).unwrap();
        assert_eq!(migration.sheet_count, 2);
        assert_eq!(migration.topic_count, 41);
        assert!(!migration.warnings.is_empty());

        let modern = XmindPackage::from_bytes(migration.bytes).unwrap();
        assert_eq!(modern.summary().sheet_count, 2);
        let document =
            crate::mindmap::MindmapDocument::from_content_value(modern.content()).unwrap();
        assert_eq!(document.topic_count(), 41);
        assert_eq!(document.sheets[0].title, "Sheet 1");
        assert!(
            document.sheets[0]
                .topics
                .values()
                .any(|topic| { topic.opaque_fields.contains_key("notes") })
        );
    }
}
