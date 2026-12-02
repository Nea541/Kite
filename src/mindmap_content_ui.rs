//! Pure helpers for the Windows Mindmap content inspector.
//!
//! This module intentionally reads sheet content and constructs `MindmapSheetEditDto`
//! values only. It does not apply edits, persist recovery journals, or touch the
//! XMind package. The window controller owns those Core-backed transactions.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use kite_core::mindmap_ffi::{
    MindmapAttachmentEditDto, MindmapFieldValueDto, MindmapImageEditDto, MindmapNoteEditDto,
    MindmapObjectFieldPatchDto, MindmapSheetEditDto,
};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapAttachmentRef {
    pub topic_id: String,
    pub title: String,
    pub href: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MindmapContentSnapshot {
    pub topic_id: String,
    pub plain_note: Option<String>,
    pub real_html_note: Option<String>,
    pub hyperlink: Option<String>,
    pub image_src: Option<String>,
    pub attachments: Vec<MindmapAttachmentRef>,
}

impl MindmapContentSnapshot {
    pub fn from_content_json(
        content_json: &str,
        sheet_index: usize,
        topic_id: &str,
    ) -> Result<Self, MindmapContentUiError> {
        let content: Value = serde_json::from_str(content_json).map_err(|error| {
            MindmapContentUiError::InvalidJson(format!(
                "Mindmap content.json 不是有效 JSON：{error}"
            ))
        })?;
        let sheets = content.as_array().ok_or_else(|| {
            MindmapContentUiError::InvalidContent(
                "content.json 根节点必须是 sheet 数组".to_string(),
            )
        })?;
        let sheet = sheets
            .get(sheet_index)
            .ok_or(MindmapContentUiError::MissingSheet(sheet_index))?;
        let root_topic = sheet
            .get("rootTopic")
            .ok_or_else(|| MindmapContentUiError::MissingTopic("rootTopic".to_string()))?;
        let topic = find_topic(root_topic, topic_id)
            .ok_or_else(|| MindmapContentUiError::MissingTopic(topic_id.to_string()))?;
        let object = topic.as_object().ok_or_else(|| {
            MindmapContentUiError::InvalidTopic(format!("topic {topic_id:?} 必须是对象"))
        })?;

        let plain_note = string_at(object.get("notes"), &["plain", "content"]);
        let real_html_note = string_at(object.get("notes"), &["realHTML", "content"]);
        let hyperlink = non_empty_string(object.get("href"));
        let image_src = string_at(object.get("image"), &["src"]).filter(|value| !value.is_empty());
        let attachments = object
            .get("children")
            .and_then(Value::as_object)
            .and_then(|children| children.get("attached"))
            .and_then(Value::as_array)
            .map(|children| {
                children
                    .iter()
                    .filter_map(|child| {
                        let object = child.as_object()?;
                        let href = non_empty_string(object.get("href"))?;
                        let topic_id = non_empty_string(object.get("id"))?;
                        Some(MindmapAttachmentRef {
                            topic_id,
                            title: non_empty_string(object.get("title")).unwrap_or_default(),
                            href,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(Self {
            topic_id: topic_id.to_string(),
            plain_note,
            real_html_note,
            hyperlink,
            image_src,
            attachments,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MindmapHrefTarget {
    /// Open through the platform URL handler with `open::that` in the controller.
    SystemUrl(String),
    /// Open through the platform file handler after the controller resolves it.
    LocalPath(PathBuf),
    /// Extract the named entry through the Mindmap Core before opening it.
    CoreResource(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MindmapContentUiError {
    InvalidJson(String),
    InvalidContent(String),
    MissingSheet(usize),
    MissingTopic(String),
    InvalidTopic(String),
    InvalidHref(String),
}

impl fmt::Display for MindmapContentUiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(message) => write!(formatter, "{message}"),
            Self::InvalidContent(message) => write!(formatter, "{message}"),
            Self::MissingSheet(sheet_index) => write!(formatter, "sheet {sheet_index} 不存在"),
            Self::MissingTopic(topic_id) => write!(formatter, "找不到主题 {topic_id}"),
            Self::InvalidTopic(message) => write!(formatter, "{message}"),
            Self::InvalidHref(message) => write!(formatter, "不安全的附件链接：{message}"),
        }
    }
}

impl std::error::Error for MindmapContentUiError {}

pub fn note_set_edit(
    topic_id: &str,
    plain_note: Option<&str>,
    real_html_note: Option<&str>,
) -> MindmapSheetEditDto {
    let mut fields = Vec::new();
    if let Some(value) = plain_note {
        fields.push(string_patch(["plain", "content"], value));
    }
    if let Some(value) = real_html_note {
        fields.push(string_patch(["realHTML", "content"], value));
    }
    MindmapSheetEditDto::Note {
        topic_id: topic_id.to_string(),
        edit: MindmapNoteEditDto::Set { fields },
    }
}

pub fn note_delete_edit(topic_id: &str) -> MindmapSheetEditDto {
    MindmapSheetEditDto::Note {
        topic_id: topic_id.to_string(),
        edit: MindmapNoteEditDto::Delete,
    }
}

pub fn hyperlink_set_edit(topic_id: &str, href: &str) -> MindmapSheetEditDto {
    MindmapSheetEditDto::Hyperlink {
        topic_id: topic_id.to_string(),
        href: Some(href.to_string()),
    }
}

pub fn hyperlink_delete_edit(topic_id: &str) -> MindmapSheetEditDto {
    MindmapSheetEditDto::Hyperlink {
        topic_id: topic_id.to_string(),
        href: None,
    }
}

pub fn image_set_edit(topic_id: &str, src: &str) -> MindmapSheetEditDto {
    MindmapSheetEditDto::Image {
        topic_id: topic_id.to_string(),
        edit: MindmapImageEditDto::Set {
            fields: vec![string_patch(["src"], src)],
        },
    }
}

pub fn image_delete_edit(topic_id: &str) -> MindmapSheetEditDto {
    MindmapSheetEditDto::Image {
        topic_id: topic_id.to_string(),
        edit: MindmapImageEditDto::Delete,
    }
}

/// Construct an attachment-add edit after enforcing the same href safety policy
/// used for opening attachments. UI callers must propagate the error and must
/// not send the resulting edit to Core when this returns `Err`.
pub fn attachment_add_edit(
    parent_topic_id: &str,
    topic_id: &str,
    title: &str,
    href: &str,
) -> Result<MindmapSheetEditDto, MindmapContentUiError> {
    let href = safe_attachment_href(href)?;
    Ok(MindmapSheetEditDto::Attachment {
        edit: MindmapAttachmentEditDto::Add {
            parent_topic_id: parent_topic_id.to_string(),
            topic_id: topic_id.to_string(),
            title: title.to_string(),
            href,
            fields: Vec::new(),
        },
    })
}

/// Construct an attachment-update edit after validating a replacement href.
/// The future UI must use this `Result` signature and surface validation errors.
pub fn attachment_update_edit(
    topic_id: &str,
    title: Option<&str>,
    href: Option<&str>,
) -> Result<MindmapSheetEditDto, MindmapContentUiError> {
    let href = href.map(safe_attachment_href).transpose()?;
    Ok(MindmapSheetEditDto::Attachment {
        edit: MindmapAttachmentEditDto::Update {
            topic_id: topic_id.to_string(),
            title: title.map(ToOwned::to_owned),
            href,
            fields: Vec::new(),
        },
    })
}

fn safe_attachment_href(href: &str) -> Result<String, MindmapContentUiError> {
    classify_href(href)?;
    Ok(href.trim().to_string())
}

pub fn attachment_delete_edit(topic_id: &str) -> MindmapSheetEditDto {
    MindmapSheetEditDto::Attachment {
        edit: MindmapAttachmentEditDto::Delete {
            topic_id: topic_id.to_string(),
        },
    }
}

/// Convert plain text into a safe HTML fragment suitable for `notes.realHTML.content`.
pub fn plain_text_to_real_html(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(escape_html_text)
        .collect::<Vec<_>>()
        .join("<br>")
}

pub fn escape_html_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

pub fn classify_href(href: &str) -> Result<MindmapHrefTarget, MindmapContentUiError> {
    let href = href.trim();
    if href.is_empty() {
        return Err(invalid_href("链接为空"));
    }
    if href.chars().any(char::is_control) {
        return Err(invalid_href("链接包含控制字符"));
    }
    if href.starts_with("\\\\") || href.starts_with("//") {
        return Err(invalid_href("拒绝 UNC、verbatim 或协议相对路径"));
    }

    if let Some(entry) = href.strip_prefix("xap:resources/") {
        return validate_core_resource(entry).map(MindmapHrefTarget::CoreResource);
    }

    if let Some(scheme) = scheme_name(href) {
        let scheme = scheme.to_ascii_lowercase();
        return match scheme.as_str() {
            "http" | "https" => {
                let parsed = url::Url::parse(href)
                    .map_err(|error| invalid_href(format!("URL 无效：{error}")))?;
                if parsed.host_str().is_none() {
                    return Err(invalid_href("HTTP(S) URL 缺少主机名"));
                }
                Ok(MindmapHrefTarget::SystemUrl(href.to_string()))
            }
            "mailto" => {
                let parsed = url::Url::parse(href)
                    .map_err(|error| invalid_href(format!("mailto URL 无效：{error}")))?;
                if parsed.path().is_empty() {
                    return Err(invalid_href("mailto 缺少收件人"));
                }
                Ok(MindmapHrefTarget::SystemUrl(href.to_string()))
            }
            _ => Err(invalid_href(format!("不支持的 URL scheme {scheme:?}"))),
        };
    }

    validate_local_path(href).map(MindmapHrefTarget::LocalPath)
}

/// Produce a single-component temporary filename for an attachment.
///
/// The title supplies the basename and the referenced document supplies the
/// extension. Directory components from either input are discarded.
pub fn safe_attachment_temp_file_name(
    title: &str,
    href: &str,
) -> Result<String, MindmapContentUiError> {
    let target = classify_href(href)?;
    let href_name = href_file_name(&target);
    let title_name = last_input_component(title);
    let extension = href_name
        .as_deref()
        .and_then(safe_extension)
        .or_else(|| title_name.as_deref().and_then(safe_extension));

    let stem_source = if title_name.as_deref().is_some_and(|name| !name.is_empty()) {
        title_name.as_deref()
    } else {
        Some("attachment")
    };
    let mut stem = stem_source
        .and_then(|name| Path::new(name).file_stem())
        .and_then(|name| name.to_str())
        .map(sanitize_file_stem)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "attachment".to_string());
    if is_windows_reserved_name(&stem) {
        stem.insert(0, '_');
    }
    stem = stem.chars().take(120).collect();

    Ok(match extension {
        Some(extension) => format!("{stem}.{extension}"),
        None => stem,
    })
}

fn string_patch<const N: usize>(path: [&str; N], value: &str) -> MindmapObjectFieldPatchDto {
    MindmapObjectFieldPatchDto {
        path: path.into_iter().map(ToOwned::to_owned).collect(),
        value: MindmapFieldValueDto::Set {
            value_json: Value::String(value.to_string()).to_string(),
        },
    }
}

fn find_topic<'a>(topic: &'a Value, topic_id: &str) -> Option<&'a Value> {
    if topic.get("id").and_then(Value::as_str) == Some(topic_id) {
        return Some(topic);
    }
    let children = topic.get("children")?.as_object()?;
    for values in children.values() {
        let Some(values) = values.as_array() else {
            continue;
        };
        for child in values {
            if let Some(found) = find_topic(child, topic_id) {
                return Some(found);
            }
        }
    }
    None
}

fn string_at(value: Option<&Value>, path: &[&str]) -> Option<String> {
    let mut value = value?;
    for segment in path {
        value = value.get(*segment)?;
    }
    value.as_str().map(ToOwned::to_owned)
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn scheme_name(value: &str) -> Option<&str> {
    if is_windows_drive_path(value) {
        return None;
    }
    let (scheme, _) = value.split_once(':')?;
    if scheme.is_empty()
        || !scheme.chars().enumerate().all(|(index, character)| {
            if index == 0 {
                character.is_ascii_alphabetic()
            } else {
                character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
            }
        })
    {
        return None;
    }
    Some(scheme)
}

fn is_windows_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'\\' | b'/'))
}

fn validate_core_resource(entry: &str) -> Result<String, MindmapContentUiError> {
    if entry.is_empty() {
        return Err(invalid_href("xap:resources 条目为空"));
    }
    if entry.contains('\\') {
        return Err(invalid_href("xap:resources 条目必须使用正斜杠"));
    }
    for segment in entry.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(invalid_href("xap:resources 条目包含空段或路径穿越"));
        }
        if segment.to_ascii_lowercase().contains("%2e") {
            return Err(invalid_href("xap:resources 条目包含编码后的点路径"));
        }
        if segment.contains('\0') {
            return Err(invalid_href("xap:resources 条目包含 NUL"));
        }
    }
    Ok(entry.to_string())
}

fn validate_local_path(value: &str) -> Result<PathBuf, MindmapContentUiError> {
    let path = Path::new(value);
    if value.split(['/', '\\']).any(|segment| segment == "..")
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(invalid_href("本地路径包含父目录穿越"));
    }
    let path_without_drive = if is_windows_drive_path(value) {
        &value[2..]
    } else {
        value
    };
    if path_without_drive.contains(':') {
        return Err(invalid_href("本地路径包含备用数据流或非法盘符"));
    }
    if path.file_name().is_none() {
        return Err(invalid_href("本地路径缺少文件名"));
    }
    if is_windows_drive_path(value) && value.as_bytes().get(2).is_none() {
        return Err(invalid_href("Windows 盘符路径不完整"));
    }
    Ok(path.to_path_buf())
}

fn href_file_name(target: &MindmapHrefTarget) -> Option<String> {
    match target {
        MindmapHrefTarget::SystemUrl(url) => {
            let parsed = url::Url::parse(url).ok()?;
            if parsed.scheme() == "mailto" {
                return None;
            }
            parsed
                .path_segments()
                .and_then(|mut segments| segments.next_back())
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
        }
        MindmapHrefTarget::LocalPath(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        MindmapHrefTarget::CoreResource(entry) => entry
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned),
    }
}

fn last_input_component(value: &str) -> Option<String> {
    value
        .rsplit(['/', '\\'])
        .find(|component| !component.is_empty())
        .map(ToOwned::to_owned)
}

fn safe_extension(name: &str) -> Option<String> {
    let extension = Path::new(name).extension()?.to_str()?;
    if extension.is_empty()
        || extension.len() > 16
        || !extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(extension.to_string())
}

fn sanitize_file_stem(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.') {
            output.push(character);
        } else if !character.is_control() {
            output.push('_');
        }
    }
    output
        .trim_matches(|character| character == ' ' || character == '.')
        .to_string()
}

fn is_windows_reserved_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit() && suffix != "0"
            })
}

fn invalid_href(message: impl Into<String>) -> MindmapContentUiError {
    MindmapContentUiError::InvalidHref(message.into())
}
