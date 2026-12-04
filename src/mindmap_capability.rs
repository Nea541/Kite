//! Protocol adapters for Mindmap content and import. Content tools never touch
//! the filesystem; only document_save may persist an editor's working copy.
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::core_api::{CoreError, CoreErrorKind};
pub use crate::mindmap::new_topic_id;
pub use crate::mindmap::path_identity::paths_refer_to_same_file;
pub use crate::mindmap_ffi::*;
use crate::mindmap_import::ImportError;
pub(crate) mod schema;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum ContentOperation {
    Style,
    Scene {
        collapsed_topic_ids: Vec<String>,
        structure: MindmapGraphStructureDto,
        connector_kind: MindmapConnectorKindDto,
        zoom: f64,
    },
    SheetEdit {
        edit: MindmapSheetEditDto,
    },
    GraphStyle {
        patch: MindmapDocumentStylePatchDto,
    },
    TopicStyle {
        topic_id: String,
        style: Box<MindmapTopicStyleDto>,
    },
    Priority {
        topic_id: String,
        level: u8,
    },
    TaskProgress {
        topic_id: String,
        marker_id: String,
    },
    AddMarker {
        topic_id: String,
        marker_id: String,
    },
    RemoveMarker {
        topic_id: String,
        marker_id: String,
    },
    ToggleTodo {
        topic_id: String,
    },
    InsertDate {
        topic_id: String,
        request: MindmapDateRequestDto,
    },
    Resource {
        source_path: String,
        expected_source_sha256: String,
        resource_href: String,
    },
    RecoveryWrite {
        source_path: String,
        expected_source_sha256: String,
        content_json: String,
        journal_path: String,
    },
    RecoveryRead {
        journal_path: String,
    },
    RecoveryDiscard {
        journal_path: String,
    },
}

fn invalid(error: impl ToString) -> CoreError {
    CoreError::new("mindmap_invalid", error.to_string())
}

pub(crate) fn content(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    let operation = field(arguments, "request")?;
    match operation {
        ContentOperation::Resource {
            source_path,
            expected_source_sha256,
            resource_href,
        } => {
            let bytes =
                read_mindmap_resource(source_path, expected_source_sha256, resource_href.clone())
                    .map_err(invalid)?;
            return Ok(json!({
                "resource_href": resource_href,
                "found": bytes.is_some(),
                "byte_len": bytes.as_ref().map(Vec::len),
                "bytes_base64": bytes.as_deref().map(|bytes| BASE64.encode(bytes)),
            }));
        }
        ContentOperation::RecoveryWrite {
            source_path,
            expected_source_sha256,
            content_json,
            journal_path,
        } => {
            let recovery = write_mindmap_recovery_journal(
                source_path,
                expected_source_sha256,
                content_json,
                journal_path,
            )
            .map_err(invalid)?;
            return Ok(json!({
                "source_path": recovery.source_path,
                "source_sha256": recovery.source_sha256,
                "content_json": recovery.content_json,
                "has_unsaved_changes": recovery.has_unsaved_changes,
            }));
        }
        ContentOperation::RecoveryRead { journal_path } => {
            let recovery = read_mindmap_recovery_journal(journal_path).map_err(invalid)?;
            return Ok(json!({
                "source_path": recovery.source_path,
                "source_sha256": recovery.source_sha256,
                "content_json": recovery.content_json,
                "has_unsaved_changes": recovery.has_unsaved_changes,
            }));
        }
        ContentOperation::RecoveryDiscard { journal_path } => {
            match std::fs::remove_file(&journal_path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(invalid(error)),
            }
            return Ok(json!({"discarded": true}));
        }
        _ => {}
    }
    let sheet = field::<u32>(arguments, "sheet_index")?;
    let content_json = string(arguments, "content_json")?;
    if content_json.len() as u64 > crate::mindmap::MAX_CONTENT_JSON_BYTES {
        return Err(invalid("Mindmap content exceeds the provider limit"));
    }
    match operation {
        ContentOperation::Scene {
            collapsed_topic_ids,
            structure,
            connector_kind,
            zoom,
        } => {
            let scene = build_mindmap_scene_from_content(
                content_json.into(),
                sheet,
                collapsed_topic_ids,
                structure,
                connector_kind,
                zoom,
            )
            .map_err(invalid)?;
            Ok(json!({"scene_json": scene.scene_json}))
        }
        ContentOperation::SheetEdit { edit } => {
            let updated = apply_mindmap_sheet_edit_content(content_json.into(), sheet, edit)
                .map_err(invalid)?;
            Ok(json!({"content_json": updated}))
        }
        other => {
            use ContentOperation::*;
            let mut value = serde_json::from_str(content_json).map_err(invalid)?;
            let mut rendered = None;
            match other {
                Style => {
                    let style =
                        crate::mindmap::read_graph_style_from_content(&value, sheet as usize)
                            .map_err(invalid)?;
                    return Ok(json!(document_style_dto(style)));
                }
                GraphStyle { patch } => {
                    update_mindmap_document_style_in_content(&mut value, sheet, patch)
                }
                TopicStyle { topic_id, style } => {
                    update_mindmap_topic_style_in_content(&mut value, sheet, topic_id, *style)
                }
                Priority { topic_id, level } => {
                    set_mindmap_priority_in_content(&mut value, sheet, topic_id, level)
                }
                TaskProgress {
                    topic_id,
                    marker_id,
                } => set_mindmap_task_progress_in_content(&mut value, sheet, topic_id, marker_id),
                AddMarker {
                    topic_id,
                    marker_id,
                } => add_mindmap_marker_in_content(&mut value, sheet, topic_id, marker_id),
                RemoveMarker {
                    topic_id,
                    marker_id,
                } => remove_mindmap_marker_in_content(&mut value, sheet, topic_id, marker_id),
                ToggleTodo { topic_id } => {
                    toggle_mindmap_todo_in_content(&mut value, sheet, topic_id)
                }
                InsertDate { topic_id, request } => {
                    insert_mindmap_date_in_content(&mut value, sheet, topic_id, request)
                        .map(|text| rendered = Some(text))
                }
                Scene { .. }
                | SheetEdit { .. }
                | Resource { .. }
                | RecoveryWrite { .. }
                | RecoveryRead { .. }
                | RecoveryDiscard { .. } => unreachable!(),
            }
            .map_err(invalid)?;
            Ok(json!({"content_json": value.to_string(), "rendered_text": rendered}))
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum ImportInspection {
    Formats {},
    Detect {
        source_path: String,
    },
    Preview {
        source_path: String,
        #[serde(default)]
        options: MindmapConversionOptionsDto,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportConversion {
    source_path: String,
    expected_source_sha256: String,
    output_path: String,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    options: MindmapConversionOptionsDto,
}

fn import_path(path: String) -> Result<String, CoreError> {
    if path.trim().is_empty() {
        return Err(CoreError::invalid_args(
            "Mindmap import paths must not be empty",
        ));
    }
    Ok(path)
}

pub(crate) fn import_inspect(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    let request = serde_json::from_value(Value::Object(arguments.clone()))
        .map_err(|error| CoreError::invalid_args(error.to_string()))?;
    match request {
        ImportInspection::Formats {} => Ok(json!({"formats": supported_mindmap_import_formats()})),
        ImportInspection::Detect { source_path } => {
            Ok(json!({"source": detect_mindmap_import_source(import_path(source_path)?)}))
        }
        ImportInspection::Preview {
            source_path,
            options,
        } => Ok(json!(
            preview_mindmap_conversion_typed(import_path(source_path)?, options)
                .map_err(import_error)?
        )),
    }
}

pub(crate) fn import_convert(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    // The Core registry checks write authorization and the idempotency key before dispatch.
    let request: ImportConversion = serde_json::from_value(Value::Object(arguments.clone()))
        .map_err(|error| CoreError::invalid_args(error.to_string()))?;
    if !crate::mindmap_import::valid_source_sha256(&request.expected_source_sha256) {
        return Err(CoreError::invalid_args(
            "expected_source_sha256 must be 64 hexadecimal characters",
        ));
    }
    let result = convert_mindmap_file_typed(
        import_path(request.source_path)?,
        request.expected_source_sha256,
        import_path(request.output_path)?,
        request.overwrite,
        request.options,
    )
    .map_err(import_error)?;
    Ok(json!(result))
}

fn import_error(error: ImportError) -> CoreError {
    use CoreErrorKind::{Conflict, External, InvalidInput, PreconditionFailed};
    let (code, kind, recovery) = match &error {
        ImportError::SourceChanged => (
            "source_changed",
            PreconditionFailed,
            "Preview the source again before converting.",
        ),
        ImportError::UnsupportedFormat(_) => (
            "unsupported_format",
            InvalidInput,
            "Choose a format listed by mindmap_import_inspect.",
        ),
        ImportError::InvalidDocument(_)
        | ImportError::Io(_)
        | ImportError::Json(_)
        | ImportError::Zip(_) => (
            "invalid_source",
            InvalidInput,
            "Check that the source is readable and valid for its format.",
        ),
        ImportError::TargetExists => (
            "target_exists",
            Conflict,
            "Choose an unused path or explicitly confirm overwrite.",
        ),
        ImportError::Write(_) | ImportError::Xmind(_) => (
            "write_failed",
            External,
            "Check the output directory, available space and permissions.",
        ),
        ImportError::InvalidOptions(_) => (
            "invalid_options",
            InvalidInput,
            "Correct the conversion options or output path.",
        ),
        ImportError::LimitExceeded { .. } => (
            "limit_exceeded",
            InvalidInput,
            "Look at the reported limit and reduce the input or adjust the conversion settings.",
        ),
    };
    let mut result = CoreError::new(code, error.to_string())
        .with_kind(kind)
        .retryable(matches!(kind, Conflict | External))
        .with_recovery(recovery);
    match error {
        ImportError::LimitExceeded { limit, maximum } => {
            result = result.with_details(json!({"limit": limit, "maximum": maximum}));
        }
        ImportError::UnsupportedFormat(format) => {
            result = result.with_details(json!({"format": format.to_string()}));
        }
        _ => {}
    }
    result
}

fn string<'a>(arguments: &'a Map<String, Value>, name: &str) -> Result<&'a str, CoreError> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Missing {name}")))
}

fn field<T: serde::de::DeserializeOwned>(
    arguments: &Map<String, Value>,
    name: &str,
) -> Result<T, CoreError> {
    serde_json::from_value(arguments.get(name).cloned().unwrap_or(Value::Null)).map_err(invalid)
}
