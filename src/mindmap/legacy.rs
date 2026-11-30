//! Read-only XMind 8 (`content.xml`) compatibility and modern migration.
//!
//! Legacy files are never saved back in-place. Migration emits a modern
//! `content.json` package and reports legacy capabilities that are not yet
//! mapped losslessly.

use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use atomicwrites::{AllowOverwrite, AtomicFile};
use roxmltree::{Document, Node};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::{
    CONTENT_JSON_ENTRY, CONTENT_XML_ENTRY, MAX_CONTENT_JSON_BYTES, MAX_XMIND_PACKAGE_BYTES,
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
    #[error("无法写入迁移后的现代 XMind：{0}")]
    Save(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyXmindPackage {
    pub source_sha256: String,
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
    pub warnings: Vec<String>,
}

impl LegacyXmindPackage {
    pub fn open(path: &Path) -> Result<Self, LegacyXmindError> {
        let metadata = fs::metadata(path)?;
        if metadata.len() > MAX_XMIND_PACKAGE_BYTES {
            return Err(LegacyXmindError::PackageTooLarge);
        }
        let bytes = fs::read(path)?;
        Self::from_bytes(bytes)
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
        Ok(Self {
            source_sha256,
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

        let mut warnings = Vec::new();
        if self.sheets.iter().any(|sheet| sheet.theme_id.is_some()) {
            warnings.push(
                "XMind 8 theme ids were retained as legacyThemeId; styles.xml visual mapping is not yet complete"
                    .to_owned(),
            );
        }
        if source_entries
            .iter()
            .any(|(name, bytes)| name == "styles.xml" && !bytes.is_empty())
        {
            warnings.push("XMind 8 styles.xml is not yet migrated".to_owned());
        }
        let legacy_feature_count = source_entries
            .iter()
            .filter(|(name, _)| name == CONTENT_XML_ENTRY)
            .map(|(_, bytes)| {
                [
                    b"<marker-ref".as_slice(),
                    b"<relationship".as_slice(),
                    b"<boundary".as_slice(),
                    b"<summary".as_slice(),
                    b"<extensions".as_slice(),
                ]
                .into_iter()
                .map(|needle| count_bytes(bytes, needle))
                .sum::<usize>()
            })
            .next()
            .unwrap_or(0);
        if legacy_feature_count > 0 {
            warnings.push(format!(
                "{legacy_feature_count} legacy marker/relationship/boundary/summary/extension elements remain read-only in this audit"
            ));
        }

        let content_bytes = serde_json::to_vec(&Value::Array(content))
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
        let migration = self.migrate(source_entries)?;
        AtomicFile::new(output, AllowOverwrite)
            .write(|file| file.write_all(&migration.bytes))
            .map_err(|error| LegacyXmindError::Save(error.to_string()))?;
        Ok(migration)
    }
}

/// Read every raw entry so migration callers can report unsupported capabilities.
pub fn read_entries(path: &Path) -> Result<Vec<(String, Vec<u8>)>, LegacyXmindError> {
    let bytes = fs::read(path)?;
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_owned();
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        entries.push((name, bytes));
    }
    Ok(entries)
}

fn parse_sheet(node: Node<'_, '_>) -> Result<LegacySheet, LegacyXmindError> {
    let id = node.attribute("id").unwrap_or("legacy-sheet").to_owned();
    let title = child_text(node, "title").unwrap_or_default();
    let theme_id = node.attribute("theme").map(ToOwned::to_owned);
    let root = child_element(node, "topic").ok_or(LegacyXmindError::EmptyDocument)?;
    Ok(LegacySheet {
        id,
        title,
        theme_id,
        root_topic: parse_topic(root),
    })
}

fn parse_topic(node: Node<'_, '_>) -> LegacyTopic {
    let id = node
        .attribute("id")
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("legacy-topic-{}", node.id().get()));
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
        .collect();
    LegacyTopic {
        id,
        title,
        structure_class,
        notes,
        children,
    }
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
