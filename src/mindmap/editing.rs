//! Advanced, field-level Mindmap object edits.
//!
//! The package remains the lossless source of truth. Every command in this
//! module mutates only the addressed object or field inside a cloned
//! `content.json`; object identity, sibling objects, unknown fields, and every
//! other ZIP entry stay untouched.

use serde_json::{Map, Value, json};

/// Validate stable topic IDs across every sheet and topic-bearing child branch.
///
/// The read-only `MindmapDocument` projection intentionally follows the main
/// attached/detached graph. Summary and callout topics still carry global IDs,
/// so edits validate them separately before committing history.
pub fn validate_global_topic_ids(content: &Value) -> Result<(), String> {
    use std::collections::HashSet;

    let sheets = content
        .as_array()
        .ok_or_else(|| "content.json 根节点必须是数组".to_string())?;
    let mut ids = HashSet::new();
    let mut steps = Vec::new();
    for (sheet_index, sheet) in sheets.iter().enumerate() {
        let root = sheet
            .get("rootTopic")
            .ok_or_else(|| format!("sheet {sheet_index} 缺少 rootTopic"))?;
        collect_topic_ids(root, sheet_index, &mut steps, &mut ids)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct TopicPathStep {
    branch: &'static str,
    index: usize,
}

fn topic_path(sheet_index: usize, steps: &[TopicPathStep]) -> String {
    use std::fmt::Write;

    let mut path = format!("sheet[{sheet_index}].rootTopic");
    for step in steps {
        let _ = write!(path, ".children.{}[{}]", step.branch, step.index);
    }
    path
}

fn collect_topic_ids<'a>(
    topic: &'a Value,
    sheet_index: usize,
    steps: &mut Vec<TopicPathStep>,
    ids: &mut std::collections::HashSet<&'a str>,
) -> Result<(), String> {
    let id = topic
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| format!("{} 缺少稳定的 id", topic_path(sheet_index, steps)))?;
    if !ids.insert(id) {
        return Err(format!(
            "主题 id {id:?} 重复：{}",
            topic_path(sheet_index, steps)
        ));
    }
    let Some(children) = topic.get("children") else {
        return Ok(());
    };
    let children = children
        .as_object()
        .ok_or_else(|| format!("{}.children 必须是对象", topic_path(sheet_index, steps)))?;
    for branch in ["attached", "detached", "summary", "callout"] {
        let Some(values) = children.get(branch) else {
            continue;
        };
        let values = values.as_array().ok_or_else(|| {
            format!(
                "{}.children.{branch} 必须是数组",
                topic_path(sheet_index, steps)
            )
        })?;
        for (index, child) in values.iter().enumerate() {
            steps.push(TopicPathStep { branch, index });
            let result = collect_topic_ids(child, sheet_index, steps, ids);
            steps.pop();
            result?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectFieldPatch {
    pub path: Vec<String>,
    /// `Some(value)` adds or updates the addressed field. `None` deletes it.
    pub value: Option<Value>,
}

impl ObjectFieldPatch {
    pub fn set(path: impl IntoIterator<Item = impl Into<String>>, value: Value) -> Self {
        Self {
            path: path.into_iter().map(Into::into).collect(),
            value: Some(value),
        }
    }

    pub fn delete(path: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            path: path.into_iter().map(Into::into).collect(),
            value: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum NoteEdit {
    /// Creates `notes` and any missing parent objects as needed.
    Set {
        fields: Vec<ObjectFieldPatch>,
    },
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImageEdit {
    /// Creates `topic.image` and any missing parent objects as needed.
    Set {
        fields: Vec<ObjectFieldPatch>,
    },
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AttachmentEdit {
    Add {
        parent_topic_id: String,
        topic_id: String,
        title: String,
        href: String,
        fields: Vec<ObjectFieldPatch>,
    },
    Update {
        topic_id: String,
        title: Option<String>,
        href: Option<String>,
        fields: Vec<ObjectFieldPatch>,
    },
    Delete {
        topic_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum RelationshipEdit {
    Add {
        relationship_id: String,
        end1_topic_id: String,
        end2_topic_id: String,
        fields: Vec<ObjectFieldPatch>,
    },
    Update {
        relationship_id: String,
        fields: Vec<ObjectFieldPatch>,
    },
    Delete {
        relationship_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum BoundaryEdit {
    Add {
        owner_topic_id: String,
        boundary_id: String,
        range: String,
        fields: Vec<ObjectFieldPatch>,
    },
    Update {
        boundary_id: String,
        fields: Vec<ObjectFieldPatch>,
    },
    Delete {
        boundary_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum SummaryEdit {
    Add {
        owner_topic_id: String,
        summary_id: String,
        topic_id: String,
        range: String,
        title: String,
        summary_fields: Vec<ObjectFieldPatch>,
        topic_fields: Vec<ObjectFieldPatch>,
    },
    Update {
        summary_id: String,
        summary_fields: Vec<ObjectFieldPatch>,
        topic_title: Option<String>,
        topic_fields: Vec<ObjectFieldPatch>,
    },
    Delete {
        summary_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum MindmapObjectEdit {
    Note {
        topic_id: String,
        edit: NoteEdit,
    },
    Hyperlink {
        topic_id: String,
        href: Option<String>,
    },
    Image {
        topic_id: String,
        edit: ImageEdit,
    },
    Attachment(AttachmentEdit),
    Relationship(RelationshipEdit),
    Boundary(BoundaryEdit),
    Summary(SummaryEdit),
}

/// Apply one advanced object edit to the selected sheet.
///
/// All return values are errors as strings so the session can keep its single
/// transactional error boundary. The caller must validate the resulting
/// document and commit only after this function succeeds.
pub fn apply_object_edit(
    content: &mut Value,
    sheet_index: usize,
    edit: &MindmapObjectEdit,
) -> Result<(), String> {
    let sheet = content
        .as_array_mut()
        .ok_or_else(|| "content.json 根节点必须是数组".to_string())?
        .get_mut(sheet_index)
        .ok_or_else(|| format!("找不到 sheet {sheet_index}"))?;
    if let MindmapObjectEdit::Relationship(edit) = edit {
        return apply_relationship_edit(sheet, edit);
    }
    let root = sheet
        .get_mut("rootTopic")
        .ok_or_else(|| format!("找不到 sheet {sheet_index}"))?;
    match edit {
        MindmapObjectEdit::Note { topic_id, edit } => {
            apply_note_edit(root, topic_id, edit)?;
        }
        MindmapObjectEdit::Hyperlink { topic_id, href } => {
            apply_hyperlink_edit(root, topic_id, href.as_deref())?;
        }
        MindmapObjectEdit::Image { topic_id, edit } => {
            apply_image_edit(root, topic_id, edit)?;
        }
        MindmapObjectEdit::Attachment(edit) => {
            apply_attachment_edit(root, edit)?;
        }
        MindmapObjectEdit::Relationship(_) => unreachable!("relationship handled at sheet level"),
        MindmapObjectEdit::Boundary(edit) => {
            apply_boundary_edit(root, edit)?;
        }
        MindmapObjectEdit::Summary(edit) => {
            apply_summary_edit(root, edit)?;
        }
    }
    Ok(())
}

fn apply_note_edit(root: &mut Value, topic_id: &str, edit: &NoteEdit) -> Result<(), String> {
    let topic = find_topic_mut(root, topic_id)?.ok_or_else(|| format!("找不到主题 {topic_id}"))?;
    let object = topic
        .as_object_mut()
        .ok_or_else(|| format!("主题 {topic_id} 必须是对象"))?;
    match edit {
        NoteEdit::Set { fields } => {
            let notes = object_field_or_insert(object, "notes", "notes")?;
            apply_object_fields(notes, fields, "notes")?;
        }
        NoteEdit::Delete => {
            object.remove("notes");
        }
    }
    Ok(())
}

fn apply_hyperlink_edit(
    root: &mut Value,
    topic_id: &str,
    href: Option<&str>,
) -> Result<(), String> {
    let topic = find_topic_mut(root, topic_id)?.ok_or_else(|| format!("找不到主题 {topic_id}"))?;
    let object = topic
        .as_object_mut()
        .ok_or_else(|| format!("主题 {topic_id} 必须是对象"))?;
    match href {
        Some(href) => {
            let href = href.trim();
            if href.is_empty() {
                return Err("超链接不能为空".to_string());
            }
            object.insert("href".to_string(), Value::String(href.to_string()));
        }
        None => {
            object.remove("href");
        }
    }
    Ok(())
}

fn apply_image_edit(root: &mut Value, topic_id: &str, edit: &ImageEdit) -> Result<(), String> {
    let topic = find_topic_mut(root, topic_id)?.ok_or_else(|| format!("找不到主题 {topic_id}"))?;
    let object = topic
        .as_object_mut()
        .ok_or_else(|| format!("主题 {topic_id} 必须是对象"))?;
    match edit {
        ImageEdit::Set { fields } => {
            let image = object_field_or_insert(object, "image", "image")?;
            apply_object_fields(image, fields, "image")?;
            let src = image.get("src").and_then(Value::as_str).unwrap_or_default();
            if src.trim().is_empty() {
                return Err("图片 image.src 不能为空".to_string());
            }
        }
        ImageEdit::Delete => {
            object.remove("image");
        }
    }
    Ok(())
}

fn apply_attachment_edit(root: &mut Value, edit: &AttachmentEdit) -> Result<(), String> {
    match edit {
        AttachmentEdit::Add {
            parent_topic_id,
            topic_id,
            title,
            href,
            fields,
        } => {
            if find_any_topic_mut(root, topic_id)?.is_some() {
                return Err(format!("新附件 id {topic_id:?} 已存在"));
            }
            let title = normalized_nonempty(title, "附件标题")?;
            let href = normalized_nonempty(href, "附件 href")?;
            let parent = find_topic_mut(root, parent_topic_id)?
                .ok_or_else(|| format!("找不到父主题 {parent_topic_id}"))?;
            let children = attached_children_mut(parent)?;
            let mut topic = json!({
                "id": topic_id,
                "title": title,
                "href": href,
            });
            let object = topic
                .as_object_mut()
                .expect("new attachment topic is an object");
            apply_object_fields(object, fields, "attachment")?;
            children.push(topic);
        }
        AttachmentEdit::Update {
            topic_id,
            title,
            href,
            fields,
        } => {
            let topic = find_any_topic_mut(root, topic_id)?
                .ok_or_else(|| format!("找不到附件主题 {topic_id}"))?;
            let object = topic
                .as_object_mut()
                .ok_or_else(|| format!("附件主题 {topic_id} 必须是对象"))?;
            if object.get("href").and_then(Value::as_str).is_none() {
                return Err(format!("主题 {topic_id} 不是带 href 的附件"));
            }
            if let Some(title) = title {
                object.insert(
                    "title".to_string(),
                    Value::String(normalized_nonempty(title, "附件标题")?),
                );
            }
            if let Some(href) = href {
                object.insert(
                    "href".to_string(),
                    Value::String(normalized_nonempty(href, "附件 href")?),
                );
            }
            apply_object_fields(object, fields, "attachment")?;
        }
        AttachmentEdit::Delete { topic_id } => {
            if root.get("id").and_then(Value::as_str) == Some(topic_id.as_str()) {
                return Err("根主题不能删除".to_string());
            }
            let location = find_child_location(root, topic_id)
                .ok_or_else(|| format!("找不到附件主题 {topic_id}"))?;
            let parent = find_topic_mut(root, &location.parent_id)?
                .ok_or_else(|| format!("找不到父主题 {}", location.parent_id))?;
            let children = children_mut(parent, location.branch)?;
            let Some(value) = children.get(location.index) else {
                return Err(format!("附件主题 {topic_id} 的树位置已变化"));
            };
            if value.get("href").and_then(Value::as_str).is_none() {
                return Err(format!("主题 {topic_id} 不是带 href 的附件"));
            }
            children.remove(location.index);
        }
    }
    Ok(())
}

fn apply_relationship_edit(root: &mut Value, edit: &RelationshipEdit) -> Result<(), String> {
    match edit {
        RelationshipEdit::Add {
            relationship_id,
            end1_topic_id,
            end2_topic_id,
            fields,
        } => {
            let mut relationship = json!({
                "id": relationship_id,
                "end1Id": end1_topic_id,
                "end2Id": end2_topic_id,
            });
            apply_object_fields(
                relationship
                    .as_object_mut()
                    .expect("new relationship is an object"),
                fields,
                "relationship",
            )?;
            let (end1, end2) = relationship_endpoints(&relationship)?;
            ensure_topic_exists_in_sheet(&*root, &end1)?;
            ensure_topic_exists_in_sheet(&*root, &end2)?;
            let sheet = root
                .as_object_mut()
                .ok_or_else(|| "sheet 必须是对象".to_string())?;
            let relationships = array_field_or_insert(sheet, "relationships", "relationships")?;
            if find_array_object(relationships, relationship_id).is_some() {
                return Err(format!("关系 id {relationship_id:?} 已存在"));
            }
            relationships.push(relationship);
        }
        RelationshipEdit::Update {
            relationship_id,
            fields,
        } => {
            let relationship = {
                let sheet = root
                    .as_object_mut()
                    .ok_or_else(|| "sheet 必须是对象".to_string())?;
                let relationships = array_field_or_insert(sheet, "relationships", "relationships")?;
                let relationship = find_array_object_mut(relationships, relationship_id)
                    .ok_or_else(|| format!("找不到关系 {relationship_id}"))?;
                apply_object_fields_stable(
                    relationship
                        .as_object_mut()
                        .ok_or_else(|| format!("关系 {relationship_id} 必须是对象"))?,
                    fields,
                    "relationship",
                )?;
                relationship.clone()
            };
            let (end1, end2) = relationship_endpoints(&relationship)?;
            ensure_topic_exists_in_sheet(&*root, &end1)?;
            ensure_topic_exists_in_sheet(&*root, &end2)?;
        }
        RelationshipEdit::Delete { relationship_id } => {
            let sheet = root
                .as_object_mut()
                .ok_or_else(|| "sheet 必须是对象".to_string())?;
            let relationships = array_field_or_insert(sheet, "relationships", "relationships")?;
            let index = find_array_object_index(relationships, relationship_id)
                .ok_or_else(|| format!("找不到关系 {relationship_id}"))?;
            relationships.remove(index);
        }
    }
    Ok(())
}

fn apply_boundary_edit(root: &mut Value, edit: &BoundaryEdit) -> Result<(), String> {
    match edit {
        BoundaryEdit::Add {
            owner_topic_id,
            boundary_id,
            range,
            fields,
        } => {
            if find_boundary(root, boundary_id)?.is_some() {
                return Err(format!("边界 id {boundary_id:?} 已存在"));
            }
            let owner = find_topic_mut(root, owner_topic_id)?
                .ok_or_else(|| format!("找不到边界所属主题 {owner_topic_id}"))?;
            let boundaries = topic_array_field_or_insert(owner, "boundaries", "boundaries")?;
            let range = normalized_range(range, "边界")?;
            let mut boundary = json!({"id": boundary_id, "range": range});
            apply_object_fields(
                boundary.as_object_mut().expect("new boundary is an object"),
                fields,
                "boundary",
            )?;
            boundaries.push(boundary);
        }
        BoundaryEdit::Update {
            boundary_id,
            fields,
        } => {
            let (owner_topic_id, _) = find_boundary(root, boundary_id)?
                .ok_or_else(|| format!("找不到边界 {boundary_id}"))?;
            let owner = find_topic_mut(root, &owner_topic_id)?
                .ok_or_else(|| format!("找不到边界所属主题 {owner_topic_id}"))?;
            let boundaries = topic_array_field_or_insert(owner, "boundaries", "boundaries")?;
            let boundary = find_array_object_mut(boundaries, boundary_id)
                .ok_or_else(|| format!("找不到边界 {boundary_id}"))?;
            apply_object_fields_stable(
                boundary
                    .as_object_mut()
                    .ok_or_else(|| format!("边界 {boundary_id} 必须是对象"))?,
                fields,
                "boundary",
            )?;
        }
        BoundaryEdit::Delete { boundary_id } => {
            let (owner_topic_id, index) = find_boundary(root, boundary_id)?
                .ok_or_else(|| format!("找不到边界 {boundary_id}"))?;
            let owner = find_topic_mut(root, &owner_topic_id)?
                .ok_or_else(|| format!("找不到边界所属主题 {owner_topic_id}"))?;
            let boundaries = topic_array_field_or_insert(owner, "boundaries", "boundaries")?;
            boundaries.remove(index);
        }
    }
    Ok(())
}

fn apply_summary_edit(root: &mut Value, edit: &SummaryEdit) -> Result<(), String> {
    match edit {
        SummaryEdit::Add {
            owner_topic_id,
            summary_id,
            topic_id,
            range,
            title,
            summary_fields,
            topic_fields,
        } => {
            if find_summary(root, summary_id)?.is_some() {
                return Err(format!("摘要 id {summary_id:?} 已存在"));
            }
            if find_any_topic_mut(root, topic_id)?.is_some() {
                return Err(format!("新摘要主题 id {topic_id:?} 已存在"));
            }
            let range = normalized_range(range, "摘要")?;
            let title = normalized_nonempty(title, "摘要标题")?;
            {
                let owner = find_topic_mut(root, owner_topic_id)?
                    .ok_or_else(|| format!("找不到摘要所属主题 {owner_topic_id}"))?;
                let summaries = topic_array_field_or_insert(owner, "summaries", "summaries")?;
                let mut summary = json!({
                    "id": summary_id,
                    "range": range,
                    "topicId": topic_id,
                });
                apply_object_fields(
                    summary.as_object_mut().expect("new summary is an object"),
                    summary_fields,
                    "summary",
                )?;
                summaries.push(summary);
            }
            let owner = find_topic_mut(root, owner_topic_id)?
                .ok_or_else(|| format!("找不到摘要所属主题 {owner_topic_id}"))?;
            let summary_topics = children_branch_mut(owner, "summary")?;
            let mut summary_topic = json!({"id": topic_id, "title": title});
            apply_object_fields_stable(
                summary_topic
                    .as_object_mut()
                    .expect("new summary topic is an object"),
                topic_fields,
                "summary.topic",
            )?;
            summary_topics.push(summary_topic);
        }
        SummaryEdit::Update {
            summary_id,
            summary_fields,
            topic_title,
            topic_fields,
        } => {
            let (owner_topic_id, _) = find_summary(root, summary_id)?
                .ok_or_else(|| format!("找不到摘要 {summary_id}"))?;
            let owner = find_topic_mut(root, &owner_topic_id)?
                .ok_or_else(|| format!("找不到摘要所属主题 {owner_topic_id}"))?;
            let summaries = topic_array_field_or_insert(owner, "summaries", "summaries")?;
            let summary = find_array_object_mut(summaries, summary_id)
                .ok_or_else(|| format!("找不到摘要 {summary_id}"))?;
            apply_object_fields_stable(
                summary
                    .as_object_mut()
                    .ok_or_else(|| format!("摘要 {summary_id} 必须是对象"))?,
                summary_fields,
                "summary",
            )?;
            let topic_id = summary
                .get("topicId")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("摘要 {summary_id} 缺少 topicId"))?
                .to_string();
            let owner = find_topic_mut(root, &owner_topic_id)?
                .ok_or_else(|| format!("找不到摘要所属主题 {owner_topic_id}"))?;
            let summary_topics = children_branch_mut(owner, "summary")?;
            let summary_topic = find_array_object_mut(summary_topics, &topic_id)
                .ok_or_else(|| format!("找不到摘要主题 {topic_id}"))?;
            let object = summary_topic
                .as_object_mut()
                .ok_or_else(|| format!("摘要主题 {topic_id} 必须是对象"))?;
            if let Some(title) = topic_title {
                object.insert(
                    "title".to_string(),
                    Value::String(normalized_nonempty(title, "摘要标题")?),
                );
            }
            apply_object_fields_stable(object, topic_fields, "summary.topic")?;
        }
        SummaryEdit::Delete { summary_id } => {
            let (owner_topic_id, index) = find_summary(root, summary_id)?
                .ok_or_else(|| format!("找不到摘要 {summary_id}"))?;
            let topic_id = {
                let owner = find_topic_mut(root, &owner_topic_id)?
                    .ok_or_else(|| format!("找不到摘要所属主题 {owner_topic_id}"))?;
                let summaries = topic_array_field_or_insert(owner, "summaries", "summaries")?;
                let Some(summary) = summaries.get(index) else {
                    return Err(format!("摘要 {summary_id} 的树位置已变化"));
                };
                let topic_id = summary
                    .get("topicId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("摘要 {summary_id} 缺少 topicId"))?
                    .to_string();
                summaries.remove(index);
                topic_id
            };
            let owner = find_topic_mut(root, &owner_topic_id)?
                .ok_or_else(|| format!("找不到摘要所属主题 {owner_topic_id}"))?;
            let summary_topics = children_branch_mut(owner, "summary")?;
            let topic_index = find_array_object_index(summary_topics, &topic_id)
                .ok_or_else(|| format!("找不到摘要主题 {topic_id}"))?;
            summary_topics.remove(topic_index);
        }
    }
    Ok(())
}

fn relationship_endpoints(relationship: &Value) -> Result<(String, String), String> {
    let object = relationship
        .as_object()
        .ok_or_else(|| "关系必须是对象".to_string())?;
    let end1 = object
        .get("end1Id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "关系 end1Id 必须是非空字符串".to_string())?;
    let end2 = object
        .get("end2Id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "关系 end2Id 必须是非空字符串".to_string())?;
    Ok((end1.to_owned(), end2.to_owned()))
}

fn apply_object_fields(
    object: &mut Map<String, Value>,
    fields: &[ObjectFieldPatch],
    label: &str,
) -> Result<(), String> {
    for field in fields {
        validate_field_patch(field, label, true)?;
        apply_field_path(object, &field.path, field.value.clone(), label)?;
    }
    Ok(())
}

fn apply_object_fields_stable(
    object: &mut Map<String, Value>,
    fields: &[ObjectFieldPatch],
    label: &str,
) -> Result<(), String> {
    for field in fields {
        validate_field_patch(field, label, false)?;
        apply_field_path(object, &field.path, field.value.clone(), label)?;
    }
    Ok(())
}

fn validate_field_patch(
    field: &ObjectFieldPatch,
    label: &str,
    allow_id: bool,
) -> Result<(), String> {
    if field.path.is_empty() {
        return Err(format!("{label} 字段路径不能为空"));
    }
    if field.path.iter().any(|segment| segment.trim().is_empty()) {
        return Err(format!("{label} 字段路径不能包含空段"));
    }
    if !allow_id && field.path.first().is_some_and(|segment| segment == "id") {
        return Err(format!("{label} 的稳定 id 不能修改"));
    }
    Ok(())
}

fn apply_field_path(
    object: &mut Map<String, Value>,
    path: &[String],
    value: Option<Value>,
    label: &str,
) -> Result<(), String> {
    let (head, tail) = path
        .split_first()
        .ok_or_else(|| format!("{label} 字段路径不能为空"))?;
    if tail.is_empty() {
        match value {
            Some(value) => {
                object.insert(head.clone(), value);
            }
            None => {
                object.remove(head);
            }
        }
        return Ok(());
    }

    if !object.contains_key(head) {
        if value.is_none() {
            return Ok(());
        }
        object.insert(head.clone(), Value::Object(Map::new()));
    }
    let child = object
        .get_mut(head)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("{label} 字段 {head:?} 必须是对象"))?;
    apply_field_path(child, tail, value, label)
}

fn object_field_or_insert<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
    label: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    if !object.contains_key(key) {
        object.insert(key.to_string(), Value::Object(Map::new()));
    }
    object
        .get_mut(key)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("{label} 必须是对象"))
}

fn array_field_or_insert<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
    label: &str,
) -> Result<&'a mut Vec<Value>, String> {
    if !object.contains_key(key) {
        object.insert(key.to_string(), Value::Array(Vec::new()));
    }
    object
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("{label} 必须是数组"))
}

fn topic_array_field_or_insert<'a>(
    topic: &'a mut Value,
    key: &str,
    label: &str,
) -> Result<&'a mut Vec<Value>, String> {
    let object = topic
        .as_object_mut()
        .ok_or_else(|| "主题必须是对象".to_string())?;
    array_field_or_insert(object, key, label)
}

fn find_array_object<'a>(values: &'a [Value], id: &str) -> Option<&'a Value> {
    values
        .iter()
        .find(|value| value.get("id").and_then(Value::as_str) == Some(id))
}

fn find_array_object_mut<'a>(values: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    values
        .iter_mut()
        .find(|value| value.get("id").and_then(Value::as_str) == Some(id))
}

fn find_array_object_index(values: &[Value], id: &str) -> Option<usize> {
    values
        .iter()
        .position(|value| value.get("id").and_then(Value::as_str) == Some(id))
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

struct ChildLocation {
    parent_id: String,
    branch: ChildBranch,
    index: usize,
}

fn find_child_location(root: &Value, id: &str) -> Option<ChildLocation> {
    let parent_id = root.get("id").and_then(Value::as_str)?;
    if let Some(children) = root.get("children").and_then(Value::as_object) {
        for branch in [ChildBranch::Attached, ChildBranch::Detached] {
            let Some(child_values) = children.get(branch.key()).and_then(Value::as_array) else {
                continue;
            };
            for (index, child) in child_values.iter().enumerate() {
                if child.get("id").and_then(Value::as_str) == Some(id) {
                    return Some(ChildLocation {
                        parent_id: parent_id.to_owned(),
                        branch,
                        index,
                    });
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

fn children_branch_mut<'a>(
    topic: &'a mut Value,
    branch: &str,
) -> Result<&'a mut Vec<Value>, String> {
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
    if !children.contains_key(branch) {
        children.insert(branch.to_owned(), Value::Array(Vec::new()));
    }
    children
        .get_mut(branch)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("主题 children.{branch} 字段格式无效"))
}

fn attached_children_mut(topic: &mut Value) -> Result<&mut Vec<Value>, String> {
    children_mut(topic, ChildBranch::Attached)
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
    if branch_contains_topic(children.get("attached"), id, "attached")? {
        let values = children
            .get_mut("attached")
            .and_then(Value::as_array_mut)
            .expect("attached branch checked for target");
        return find_topic_in_values_mut(values, id, false);
    }
    if branch_contains_topic(children.get("detached"), id, "detached")? {
        let values = children
            .get_mut("detached")
            .and_then(Value::as_array_mut)
            .expect("detached branch checked for target");
        return find_topic_in_values_mut(values, id, false);
    }
    Ok(None)
}

fn find_any_topic_mut<'a>(topic: &'a mut Value, id: &str) -> Result<Option<&'a mut Value>, String> {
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
    for branch in ["attached", "detached", "summary", "callout"] {
        if branch_contains_topic(children.get(branch), id, branch)? {
            let values = children
                .get_mut(branch)
                .and_then(Value::as_array_mut)
                .expect("child branch checked for target");
            return find_topic_in_values_mut(values, id, true);
        }
    }
    Ok(None)
}

fn find_topic_in_values_mut<'a>(
    values: &'a mut [Value],
    id: &str,
    include_auxiliary_children: bool,
) -> Result<Option<&'a mut Value>, String> {
    for child in values {
        let found = if include_auxiliary_children {
            find_any_topic_mut(child, id)?
        } else {
            find_topic_mut(child, id)?
        };
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

fn branch_contains_topic(
    branch: Option<&Value>,
    id: &str,
    branch_name: &str,
) -> Result<bool, String> {
    let Some(branch) = branch else {
        return Ok(false);
    };
    let values = branch
        .as_array()
        .ok_or_else(|| format!("主题 children.{branch_name} 字段格式无效"))?;
    Ok(values.iter().any(|child| any_topic_exists(child, id)))
}

fn ensure_topic_exists_in_sheet(sheet: &Value, topic_id: &str) -> Result<(), String> {
    let root = sheet
        .get("rootTopic")
        .ok_or_else(|| "sheet 缺少 rootTopic".to_string())?;
    if any_topic_exists(root, topic_id) {
        Ok(())
    } else {
        Err(format!("找不到主题 {topic_id}"))
    }
}

fn any_topic_exists(topic: &Value, id: &str) -> bool {
    if topic.get("id").and_then(Value::as_str) == Some(id) {
        return true;
    }
    let Some(children) = topic.get("children").and_then(Value::as_object) else {
        return false;
    };
    ["attached", "detached", "summary", "callout"]
        .iter()
        .filter_map(|branch| children.get(*branch).and_then(Value::as_array))
        .flatten()
        .any(|child| any_topic_exists(child, id))
}

fn find_boundary(root: &Value, boundary_id: &str) -> Result<Option<(String, usize)>, String> {
    find_topic_array_object(root, "boundaries", boundary_id)
}

fn find_summary(root: &Value, summary_id: &str) -> Result<Option<(String, usize)>, String> {
    find_topic_array_object(root, "summaries", summary_id)
}

fn find_topic_array_object(
    topic: &Value,
    key: &str,
    object_id: &str,
) -> Result<Option<(String, usize)>, String> {
    if let Some(object_id_value) = topic.get("id").and_then(Value::as_str)
        && let Some(values) = topic.get(key)
    {
        let values = values
            .as_array()
            .ok_or_else(|| format!("主题字段 {key} 必须是数组"))?;
        if let Some(index) = find_array_object_index(values, object_id) {
            return Ok(Some((object_id_value.to_owned(), index)));
        }
    }
    let Some(children) = topic.get("children") else {
        return Ok(None);
    };
    let children = children
        .as_object()
        .ok_or_else(|| "主题 children 字段格式无效".to_string())?;
    for branch in ["attached", "detached", "summary", "callout"] {
        let Some(values) = children.get(branch) else {
            continue;
        };
        let values = values
            .as_array()
            .ok_or_else(|| format!("主题 children.{branch} 字段格式无效"))?;
        for child in values {
            if let Some(found) = find_topic_array_object(child, key, object_id)? {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

fn normalized_nonempty(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{label} 不能为空"));
    }
    Ok(value.to_owned())
}

fn normalized_range(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    let inner = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
        .ok_or_else(|| format!("{label} range 必须形如 (start,end)"))?;
    let (start, end) = inner
        .split_once(',')
        .ok_or_else(|| format!("{label} range 必须形如 (start,end)"))?;
    let start = start
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("{label} range start 必须是整数"))?;
    let end = end
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("{label} range end 必须是整数"))?;
    if start > end {
        return Err(format!("{label} range start 不能大于 end"));
    }
    Ok(format!("({start},{end})"))
}
