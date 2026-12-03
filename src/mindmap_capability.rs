//! Protocol adapters for Mindmap content and import. Content tools never touch
//! the filesystem; only document_save may persist an editor's working copy.
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::core_api::CoreError;
use crate::mindmap_ffi::*;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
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
}

fn invalid(error: impl ToString) -> CoreError {
    CoreError::new("mindmap_invalid", error.to_string())
}

pub(crate) fn content(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    let content_json = string(arguments, "content_json")?;
    if content_json.len() as u64 > crate::mindmap::MAX_CONTENT_JSON_BYTES {
        return Err(invalid("Mindmap content exceeds the provider limit"));
    }
    let sheet = field::<u32>(arguments, "sheet_index")?;
    let operation = field(arguments, "request")?;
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
                Scene { .. } | SheetEdit { .. } => unreachable!(),
            }
            .map_err(invalid)?;
            Ok(json!({"content_json": value.to_string(), "rendered_text": rendered}))
        }
    }
}

pub(crate) fn import_inspect(arguments: &Map<String, Value>) -> Result<Value, CoreError> {
    match string(arguments, "operation")? {
        "formats" => Ok(json!({"formats": supported_mindmap_import_formats()})),
        "detect" => Ok(
            json!({"source": detect_mindmap_import_source(string(arguments, "source_path")?.into())}),
        ),
        "preview" => {
            let source = string(arguments, "source_path")?;
            let options = options(arguments)?;
            Ok(json!(
                preview_mindmap_conversion(source.into(), options).map_err(import_error)?
            ))
        }
        _ => Err(invalid("operation must be formats, detect, or preview")),
    }
}

pub(crate) fn import_convert(
    arguments: &Map<String, Value>,
    confirmed: bool,
) -> Result<Value, CoreError> {
    let overwrite = arguments
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if overwrite && !confirmed {
        return Err(CoreError::new(
            "confirmation_required",
            "Overwriting a conversion destination requires confirmation",
        ));
    }
    let result = convert_mindmap_file(
        string(arguments, "source_path")?.into(),
        string(arguments, "expected_source_sha256")?.into(),
        string(arguments, "output_path")?.into(),
        overwrite,
        options(arguments)?,
    )
    .map_err(import_error)?;
    Ok(json!(result))
}

fn import_error(error: impl ToString) -> CoreError {
    CoreError::new("mindmap_import_failed", error.to_string())
}

fn options(arguments: &Map<String, Value>) -> Result<MindmapConversionOptionsDto, CoreError> {
    if arguments.contains_key("options") {
        field(arguments, "options")
    } else {
        Ok(MindmapConversionOptionsDto::default())
    }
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
