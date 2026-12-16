//! Typed, read-only projection of the modern XMind document tree.
//!
//! `XmindPackage` remains the lossless source of truth. This module provides
//! stable identifiers, sheet/topic lookup, search, and explicit opaque field
//! buckets without ever serializing the typed projection back over the file.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MindmapDocumentError {
    #[error("无法解析 Mindmap content.json：{0}")]
    Json(#[from] serde_json::Error),
    #[error("content.json 根节点必须是数组")]
    InvalidRoot,
    #[error("content.json 根数组不能为空")]
    EmptyDocument,
    #[error("sheet {sheet_index} 不是对象")]
    InvalidSheet { sheet_index: usize },
    #[error("sheet {sheet_index} 缺少稳定的 id")]
    MissingSheetId { sheet_index: usize },
    #[error("sheet id {sheet_id:?} 重复")]
    DuplicateSheetId { sheet_id: String },
    #[error("sheet {sheet_index} 缺少有效的 rootTopic")]
    MissingRootTopic { sheet_index: usize },
    #[error("subject {path} 缺少稳定的 id")]
    MissingTopicId { path: String },
    #[error("主题 id {topic_id:?} 在 sheet {sheet_index} 中重复")]
    DuplicateTopicId {
        sheet_index: usize,
        topic_id: String,
    },
    #[error("主题 id {topic_id:?} 跨 sheet 重复")]
    DuplicateTopicIdAcrossSheets { topic_id: String },
    #[error("主题 id {topic_id:?} 存在歧义")]
    AmbiguousTopicId { topic_id: String },
    #[error("subject {path} 不是对象")]
    InvalidTopic { path: String },
    #[error("subject {path} 的 children 结构无效：{reason}")]
    InvalidChildren { path: String, reason: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapDocument {
    pub sheets: Vec<MindmapSheet>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MindmapSheet {
    pub index: usize,
    pub id: String,
    pub title: String,
    pub root_topic_id: String,
    pub topics: BTreeMap<String, MindmapTopic>,
    /// Pre-order traversal over attached and detached children.
    pub topic_order: Vec<String>,
    /// Sheet fields outside the typed identity/title/tree projection.
    pub opaque_fields: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MindmapTopic {
    pub sheet_index: usize,
    pub id: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub child_ids: Vec<String>,
    pub detached_child_ids: Vec<String>,
    /// Topic fields outside the typed identity/title/children projection.
    ///
    /// This includes notes, styles, markers, rich-text runs, links, and fields
    /// introduced by later XMind releases. The package still retains the exact
    /// original JSON; this map is a typed inspection/editing boundary.
    pub opaque_fields: Map<String, Value>,
    pub(crate) search_title: String,
    pub(crate) search_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapSearchResult {
    pub sheet_index: usize,
    pub topic_id: String,
    pub title: String,
    pub depth: usize,
    pub rank: u8,
}

impl MindmapDocument {
    pub fn from_content_json(content_json: &str) -> Result<Self, MindmapDocumentError> {
        let value: Value = serde_json::from_str(content_json)?;
        Self::from_content_value(&value)
    }

    pub fn from_content_value(content: &Value) -> Result<Self, MindmapDocumentError> {
        let sheets = content
            .as_array()
            .ok_or(MindmapDocumentError::InvalidRoot)?;
        if sheets.is_empty() {
            return Err(MindmapDocumentError::EmptyDocument);
        }

        let mut output = Vec::with_capacity(sheets.len());
        let mut sheet_ids = HashSet::with_capacity(sheets.len());
        for (sheet_index, value) in sheets.iter().enumerate() {
            let sheet = MindmapSheet::from_value(sheet_index, value)?;
            if !sheet_ids.insert(sheet.id.clone()) {
                return Err(MindmapDocumentError::DuplicateSheetId { sheet_id: sheet.id });
            }
            output.push(sheet);
        }
        let topic_count = output.iter().map(|sheet| sheet.topic_order.len()).sum();
        let mut topic_ids = HashSet::with_capacity(topic_count);
        for sheet in &output {
            for topic_id in &sheet.topic_order {
                if !topic_ids.insert(topic_id.as_str()) {
                    return Err(MindmapDocumentError::DuplicateTopicIdAcrossSheets {
                        topic_id: topic_id.clone(),
                    });
                }
            }
        }
        Ok(Self { sheets: output })
    }

    pub fn sheet(&self, sheet_index: usize) -> Option<&MindmapSheet> {
        self.sheets.get(sheet_index)
    }

    pub fn topic(&self, sheet_index: usize, topic_id: &str) -> Option<&MindmapTopic> {
        self.sheet(sheet_index)
            .and_then(|sheet| sheet.topics.get(topic_id))
    }

    pub fn find_unique_topic(
        &self,
        topic_id: &str,
    ) -> Result<Option<&MindmapTopic>, MindmapDocumentError> {
        let mut matches = self
            .sheets
            .iter()
            .filter_map(|sheet| sheet.topics.get(topic_id));
        let first = matches.next();
        if matches.next().is_some() {
            return Err(MindmapDocumentError::AmbiguousTopicId {
                topic_id: topic_id.to_owned(),
            });
        }
        Ok(first)
    }

    pub fn topic_count(&self) -> usize {
        self.sheets.iter().map(|sheet| sheet.topics.len()).sum()
    }

    pub fn max_depth(&self) -> usize {
        self.sheets
            .iter()
            .flat_map(|sheet| sheet.topics.values())
            .map(|topic| topic.depth)
            .max()
            .unwrap_or(0)
    }

    pub fn canonical_projection(&self) -> Value {
        let sheets = self
            .sheets
            .iter()
            .map(|sheet| {
                let topics = sheet
                    .topic_order
                    .iter()
                    .filter_map(|id| sheet.topics.get(id))
                    .map(|topic| {
                        json!({
                            "id": topic.id,
                            "title": topic.title,
                            "parent_id": topic.parent_id,
                            "depth": topic.depth,
                            "children": topic.child_ids,
                            "detached_children": topic.detached_child_ids,
                            "opaque_fields": topic.opaque_fields,
                        })
                    })
                    .collect::<Vec<_>>();
                json!({
                    "index": sheet.index,
                    "id": sheet.id,
                    "title": sheet.title,
                    "root_topic_id": sheet.root_topic_id,
                    "opaque_fields": sheet.opaque_fields,
                    "topics": topics,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "schema_version": 1,
            "sheets": sheets,
        })
    }

    /// Case-insensitive, deterministic topic search.
    ///
    /// Rank 0 is exact title, 1 is title prefix, 2 is title substring, and 3 is
    /// an id-only match. Ties preserve document pre-order.
    pub fn search(&self, query: &str, limit: usize) -> Vec<MindmapSearchResult> {
        let query = query.trim().to_lowercase();
        if query.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut matches = Vec::new();
        let mut sequence = 0_usize;
        for sheet in &self.sheets {
            for id in &sheet.topic_order {
                let Some(topic) = sheet.topics.get(id) else {
                    continue;
                };
                let title = &topic.search_title;
                let id_matches = topic.search_id.contains(&query);
                let rank = if title.as_str() == query {
                    0
                } else if title.starts_with(&query) {
                    1
                } else if title.contains(&query) {
                    2
                } else if id_matches {
                    3
                } else {
                    continue;
                };
                matches.push((
                    sequence,
                    MindmapSearchResult {
                        sheet_index: sheet.index,
                        topic_id: topic.id.clone(),
                        title: topic.title.clone(),
                        depth: topic.depth,
                        rank,
                    },
                ));
                sequence += 1;
            }
        }
        matches.sort_by_key(|(sequence, result)| (result.rank, *sequence));
        matches
            .into_iter()
            .take(limit)
            .map(|(_, result)| result)
            .collect()
    }
}

impl MindmapSheet {
    fn from_value(index: usize, value: &Value) -> Result<Self, MindmapDocumentError> {
        let object = value
            .as_object()
            .ok_or(MindmapDocumentError::InvalidSheet { sheet_index: index })?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .map(ToOwned::to_owned)
            .ok_or(MindmapDocumentError::MissingSheetId { sheet_index: index })?;
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let root = object
            .get("rootTopic")
            .ok_or(MindmapDocumentError::MissingRootTopic { sheet_index: index })?;
        let mut topics = BTreeMap::new();
        let mut topic_order = Vec::new();
        let mut steps = Vec::new();
        let root_topic_id = parse_topic(
            index,
            root,
            None,
            0,
            &mut steps,
            &mut topics,
            &mut topic_order,
        )?;
        if !topics.contains_key(&root_topic_id) {
            return Err(MindmapDocumentError::MissingRootTopic { sheet_index: index });
        }

        let opaque_fields = opaque_fields_excluding(object, &["id", "title", "rootTopic"]);
        Ok(Self {
            index,
            id,
            title,
            root_topic_id,
            topics,
            topic_order,
            opaque_fields,
        })
    }
}

#[derive(Clone, Copy)]
struct ChildStep {
    branch: &'static str,
    index: usize,
}

fn opaque_fields_excluding(object: &Map<String, Value>, excluded: &[&str]) -> Map<String, Value> {
    let mut output = Map::with_capacity(object.len().saturating_sub(excluded.len()));
    for (key, value) in object {
        if !excluded
            .iter()
            .any(|excluded_key| *excluded_key == key.as_str())
        {
            output.insert(key.clone(), value.clone());
        }
    }
    output
}

fn render_topic_path(sheet_index: usize, steps: &[ChildStep]) -> String {
    use std::fmt::Write;

    let mut path = format!("content.json[{sheet_index}].rootTopic");
    for step in steps {
        let _ = write!(path, ".children.{}[{}]", step.branch, step.index);
    }
    path
}

fn parse_topic(
    sheet_index: usize,
    value: &Value,
    parent_id: Option<&str>,
    depth: usize,
    steps: &mut Vec<ChildStep>,
    topics: &mut BTreeMap<String, MindmapTopic>,
    topic_order: &mut Vec<String>,
) -> Result<String, MindmapDocumentError> {
    let object = value
        .as_object()
        .ok_or_else(|| MindmapDocumentError::InvalidTopic {
            path: render_topic_path(sheet_index, steps),
        })?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| MindmapDocumentError::MissingTopicId {
            path: render_topic_path(sheet_index, steps),
        })?
        .to_owned();
    if topics.contains_key(&id) {
        return Err(MindmapDocumentError::DuplicateTopicId {
            sheet_index,
            topic_id: id,
        });
    }

    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let search_title = title.to_lowercase();
    let search_id = id.to_lowercase();
    let children = match object.get("children") {
        None => None,
        Some(Value::Object(children)) => Some(children),
        Some(_) => {
            return Err(MindmapDocumentError::InvalidChildren {
                path: render_topic_path(sheet_index, steps),
                reason: "children 必须是对象".to_string(),
            });
        }
    };
    let attached = child_branch(children, "attached", sheet_index, steps)?;
    let detached = child_branch(children, "detached", sheet_index, steps)?;

    let opaque_fields = opaque_fields_excluding(object, &["id", "title", "children"]);
    topics.insert(
        id.clone(),
        MindmapTopic {
            sheet_index,
            id: id.clone(),
            title,
            parent_id: parent_id.map(ToOwned::to_owned),
            depth,
            child_ids: Vec::new(),
            detached_child_ids: Vec::new(),
            opaque_fields,
            search_title,
            search_id,
        },
    );
    topic_order.push(id.clone());

    let child_ids = parse_children(
        sheet_index,
        &id,
        depth + 1,
        attached,
        steps,
        "attached",
        topics,
        topic_order,
    )?;
    let detached_child_ids = parse_children(
        sheet_index,
        &id,
        depth + 1,
        detached,
        steps,
        "detached",
        topics,
        topic_order,
    )?;
    let topic = topics
        .get_mut(&id)
        .expect("topic inserted before recursive parse");
    topic.child_ids = child_ids;
    topic.detached_child_ids = detached_child_ids;
    Ok(id)
}

fn child_branch<'a>(
    children: Option<&'a Map<String, Value>>,
    branch: &'static str,
    sheet_index: usize,
    steps: &[ChildStep],
) -> Result<&'a [Value], MindmapDocumentError> {
    match children.and_then(|children| children.get(branch)) {
        None => Ok(&[]),
        Some(Value::Array(values)) => Ok(values),
        Some(_) => Err(MindmapDocumentError::InvalidChildren {
            path: render_topic_path(sheet_index, steps),
            reason: format!("children.{branch} 必须是数组"),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_children(
    sheet_index: usize,
    parent_id: &str,
    depth: usize,
    children: &[Value],
    steps: &mut Vec<ChildStep>,
    branch: &'static str,
    topics: &mut BTreeMap<String, MindmapTopic>,
    topic_order: &mut Vec<String>,
) -> Result<Vec<String>, MindmapDocumentError> {
    let mut ids = Vec::with_capacity(children.len());
    for (index, child) in children.iter().enumerate() {
        let step = ChildStep { branch, index };
        steps.push(step);
        ids.push(parse_topic(
            sheet_index,
            child,
            Some(parent_id),
            depth,
            steps,
            topics,
            topic_order,
        )?);
        steps.pop();
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: &str = r#"[
      {
        "id": "sheet-1",
        "title": "One",
        "theme": {"id": "future-theme", "opaque": true},
        "rootTopic": {
          "id": "root",
          "title": "Root",
          "futureTopicField": {"kept": true},
          "children": {"attached": [
            {"id": "a", "title": "Alpha", "notes": {"plain": {"content": "note"}}},
            {"id": "b", "title": "Beta"}
          ]}
        }
      },
      {
        "id": "sheet-2",
        "title": "Two",
        "rootTopic": {"id": "root-2", "title": "Root 2"}
      }
    ]"#;

    #[test]
    fn parses_multiple_sheets_and_preserves_opaque_fields() {
        let document = MindmapDocument::from_content_json(CONTENT).unwrap();
        assert_eq!(document.sheets.len(), 2);
        assert_eq!(document.topic_count(), 4);
        assert_eq!(document.max_depth(), 1);
        assert_eq!(
            document.sheets[0].opaque_fields["theme"]["id"],
            "future-theme"
        );
        assert_eq!(
            document.topic(0, "root").unwrap().opaque_fields["futureTopicField"]["kept"],
            true
        );
        assert!(
            document
                .topic(0, "a")
                .unwrap()
                .opaque_fields
                .contains_key("notes")
        );
    }

    #[test]
    fn search_is_ranked_and_sheet_aware() {
        let document = MindmapDocument::from_content_json(CONTENT).unwrap();
        let results = document.search("root", 10);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].sheet_index, 0);
        assert_eq!(results[1].sheet_index, 1);
        assert_eq!(document.search("alpha", 10)[0].topic_id, "a");
    }

    #[test]
    fn duplicate_ids_are_rejected_without_partial_success() {
        let content = json!([{
            "id": "sheet",
            "title": "duplicate",
            "rootTopic": {
                "id": "same",
                "title": "root",
                "children": {"attached": [{"id": "same", "title": "child"}]}
            }
        }]);
        assert!(matches!(
            MindmapDocument::from_content_value(&content),
            Err(MindmapDocumentError::DuplicateTopicId { .. })
        ));
    }
}
