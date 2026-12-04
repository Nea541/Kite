//! Discoverable JSON schemas for the Mindmap Core tools, mirroring the Serde DTOs.
use serde_json::{Map, Value, json};

fn object(fields: &[(&str, Value, bool)]) -> Value {
    let properties: Map<String, Value> = fields
        .iter()
        .map(|(key, value, _)| ((*key).into(), value.clone()))
        .collect();
    let required: Vec<&str> = fields
        .iter()
        .filter_map(|(key, _, required)| required.then_some(*key))
        .collect();
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn choice(variants: Vec<Value>) -> Value {
    json!({"oneOf": variants})
}
fn array(items: Value) -> Value {
    json!({"type": "array", "items": items})
}
fn unsigned(maximum: u64) -> Value {
    json!({"type": "integer", "minimum": 0, "maximum": maximum})
}
fn text() -> Value {
    json!({"type": "string"})
}
fn path() -> Value {
    json!({"type": "string", "minLength": 1})
}
fn tagged(name: &str, fields: Value) -> Value {
    object(&[(name, fields, true)])
}
fn operation(name: &str, fields: &[(&str, Value, bool)]) -> Value {
    let mut fields = fields.to_vec();
    fields.push(("operation", json!({"const": name}), true));
    object(&fields)
}

pub(crate) fn content() -> Value {
    let topic = ("topic_id", text(), true);
    object(&[
        ("content_json", text(), false),
        ("sheet_index", unsigned(u32::MAX.into()), false),
        (
            "request",
            choice(vec![
                operation("style", &[]),
                operation(
                    "scene",
                    &[
                        ("collapsed_topic_ids", array(text()), true),
                        ("structure", graph_structure(), true),
                        ("connector_kind", connector_kind(), true),
                        ("zoom", json!({"type": "number"}), true),
                    ],
                ),
                operation("sheet_edit", &[("edit", sheet_edit(), true)]),
                operation("graph_style", &[("patch", document_style_patch(), true)]),
                operation(
                    "topic_style",
                    &[topic.clone(), ("style", topic_style(), true)],
                ),
                operation(
                    "priority",
                    &[
                        topic.clone(),
                        (
                            "level",
                            json!({"type": "integer", "minimum": 0, "maximum": 9}),
                            true,
                        ),
                    ],
                ),
                operation(
                    "task_progress",
                    &[topic.clone(), ("marker_id", text(), true)],
                ),
                operation("add_marker", &[topic.clone(), ("marker_id", text(), true)]),
                operation(
                    "remove_marker",
                    &[topic.clone(), ("marker_id", text(), true)],
                ),
                operation("toggle_todo", std::slice::from_ref(&topic)),
                operation("insert_date", &[topic, ("request", date_request(), true)]),
                operation(
                    "resource",
                    &[
                        ("source_path", path(), true),
                        (
                            "expected_source_sha256",
                            json!({"type": "string", "pattern": "^[0-9a-fA-F]{64}$"}),
                            true,
                        ),
                        ("resource_href", text(), true),
                    ],
                ),
                operation(
                    "recovery_write",
                    &[
                        ("source_path", path(), true),
                        (
                            "expected_source_sha256",
                            json!({"type": "string", "pattern": "^[0-9a-fA-F]{64}$"}),
                            true,
                        ),
                        ("content_json", text(), true),
                        ("journal_path", path(), true),
                    ],
                ),
                operation("recovery_read", &[("journal_path", path(), true)]),
                operation("recovery_discard", &[("journal_path", path(), true)]),
            ]),
            true,
        ),
    ])
}

pub(crate) fn inspect() -> Value {
    // Keep the root typed as an object for MCP, with conditional constraints
    // describing which arguments are accepted for each inspection operation.
    let mut schema = object(&[
        (
            "operation",
            json!({"enum": ["formats", "detect", "preview"]}),
            true,
        ),
        ("source_path", path(), false),
        ("options", conversion_options(), false),
    ]);
    schema["oneOf"] = json!([
        operation("formats", &[]),
        operation("detect", &[("source_path", path(), true)]),
        operation(
            "preview",
            &[
                ("source_path", path(), true),
                ("options", conversion_options(), false)
            ]
        ),
    ]);
    schema
}

pub(crate) fn convert() -> Value {
    object(&[
        ("source_path", path(), true),
        (
            "expected_source_sha256",
            json!({"type": "string", "pattern": "^[0-9a-fA-F]{64}$"}),
            true,
        ),
        ("output_path", path(), true),
        (
            "overwrite",
            json!({"type": "boolean", "default": false}),
            false,
        ),
        ("options", conversion_options(), false),
    ])
}

fn field_value() -> Value {
    choice(vec![
        tagged("set", object(&[("value_json", text(), true)])),
        json!({"const": "delete"}),
    ])
}

fn object_field_patch() -> Value {
    object(&[
        ("path", array(text()), true),
        ("value", field_value(), true),
    ])
}

fn note_edit() -> Value {
    choice(vec![
        tagged(
            "set",
            object(&[("fields", array(object_field_patch()), true)]),
        ),
        json!({"const": "delete"}),
    ])
}

fn image_edit() -> Value {
    choice(vec![
        tagged(
            "set",
            object(&[("fields", array(object_field_patch()), true)]),
        ),
        json!({"const": "delete"}),
    ])
}

fn attachment_edit() -> Value {
    choice(vec![
        tagged(
            "add",
            object(&[
                ("parent_topic_id", text(), true),
                ("topic_id", text(), true),
                ("title", text(), true),
                ("href", text(), true),
                ("fields", array(object_field_patch()), true),
            ]),
        ),
        tagged(
            "update",
            object(&[
                ("topic_id", text(), true),
                (
                    "title",
                    choice(vec![text(), json!({"type": "null"})]),
                    false,
                ),
                ("href", choice(vec![text(), json!({"type": "null"})]), false),
                ("fields", array(object_field_patch()), true),
            ]),
        ),
        tagged("delete", object(&[("topic_id", text(), true)])),
    ])
}

fn relationship_edit() -> Value {
    choice(vec![
        tagged(
            "add",
            object(&[
                ("relationship_id", text(), true),
                ("end1_topic_id", text(), true),
                ("end2_topic_id", text(), true),
                ("fields", array(object_field_patch()), true),
            ]),
        ),
        tagged(
            "update",
            object(&[
                ("relationship_id", text(), true),
                ("fields", array(object_field_patch()), true),
            ]),
        ),
        tagged("delete", object(&[("relationship_id", text(), true)])),
    ])
}

fn boundary_edit() -> Value {
    choice(vec![
        tagged(
            "add",
            object(&[
                ("owner_topic_id", text(), true),
                ("boundary_id", text(), true),
                ("range", text(), true),
                ("fields", array(object_field_patch()), true),
            ]),
        ),
        tagged(
            "update",
            object(&[
                ("boundary_id", text(), true),
                ("fields", array(object_field_patch()), true),
            ]),
        ),
        tagged("delete", object(&[("boundary_id", text(), true)])),
    ])
}

fn summary_edit() -> Value {
    choice(vec![
        tagged(
            "add",
            object(&[
                ("owner_topic_id", text(), true),
                ("summary_id", text(), true),
                ("topic_id", text(), true),
                ("range", text(), true),
                ("title", text(), true),
                ("summary_fields", array(object_field_patch()), true),
                ("topic_fields", array(object_field_patch()), true),
            ]),
        ),
        tagged(
            "update",
            object(&[
                ("summary_id", text(), true),
                ("summary_fields", array(object_field_patch()), true),
                (
                    "topic_title",
                    choice(vec![text(), json!({"type": "null"})]),
                    false,
                ),
                ("topic_fields", array(object_field_patch()), true),
            ]),
        ),
        tagged("delete", object(&[("summary_id", text(), true)])),
    ])
}

fn sheet_edit() -> Value {
    choice(vec![
        tagged(
            "rename",
            object(&[("topic_id", text(), true), ("title", text(), true)]),
        ),
        tagged(
            "add_child",
            object(&[
                ("parent_id", text(), true),
                ("topic_id", text(), true),
                ("title", text(), true),
            ]),
        ),
        tagged(
            "add_sibling",
            object(&[("topic_id", text(), true), ("title", text(), true)]),
        ),
        tagged(
            "insert_sibling_before",
            object(&[("topic_id", text(), true), ("title", text(), true)]),
        ),
        tagged(
            "new_parent",
            object(&[("topic_id", text(), true), ("title", text(), true)]),
        ),
        tagged("move_up", object(&[("topic_id", text(), true)])),
        tagged("move_down", object(&[("topic_id", text(), true)])),
        tagged(
            "paste",
            object(&[("parent_id", text(), true), ("topic_json", text(), true)]),
        ),
        tagged("delete", object(&[("topic_id", text(), true)])),
        tagged(
            "reparent",
            object(&[
                ("topic_id", text(), true),
                ("new_parent_id", text(), true),
                ("index", unsigned(u32::MAX.into()), true),
            ]),
        ),
        tagged(
            "note",
            object(&[("topic_id", text(), true), ("edit", note_edit(), true)]),
        ),
        tagged(
            "hyperlink",
            object(&[
                ("topic_id", text(), true),
                ("href", choice(vec![text(), json!({"type": "null"})]), false),
            ]),
        ),
        tagged(
            "image",
            object(&[("topic_id", text(), true), ("edit", image_edit(), true)]),
        ),
        tagged("attachment", object(&[("edit", attachment_edit(), true)])),
        tagged(
            "relationship",
            object(&[("edit", relationship_edit(), true)]),
        ),
        tagged("boundary", object(&[("edit", boundary_edit(), true)])),
        tagged("summary", object(&[("edit", summary_edit(), true)])),
    ])
}

fn graph_structure() -> Value {
    json!({"enum": ["mind_map", "logic_right", "logic_left", "org_chart", "tree", "unknown"]})
}

fn connector_kind() -> Value {
    json!({"enum": ["curved", "straight", "elbow", "rounded_elbow", "unknown"]})
}

fn document_style_patch() -> Value {
    object(&[
        ("structure", graph_structure(), true),
        ("connector_kind", connector_kind(), true),
        (
            "connector_corner_radius",
            choice(vec![unsigned(u16::MAX.into()), json!({"type": "null"})]),
            false,
        ),
        (
            "connector_width",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "connector_color",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "connector_pattern",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
    ])
}

fn topic_style() -> Value {
    object(&[
        (
            "font_family",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "font_size",
            choice(vec![json!({"type": "number"}), json!({"type": "null"})]),
            false,
        ),
        (
            "font_weight",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "italic",
            choice(vec![json!({"type": "boolean"}), json!({"type": "null"})]),
            false,
        ),
        (
            "underline",
            choice(vec![json!({"type": "boolean"}), json!({"type": "null"})]),
            false,
        ),
        (
            "strike",
            choice(vec![json!({"type": "boolean"}), json!({"type": "null"})]),
            false,
        ),
        (
            "text_color",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "alignment",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "line_height",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "letter_spacing",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "node_fill",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "border_color",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "border_width",
            choice(vec![json!({"type": "number"}), json!({"type": "null"})]),
            false,
        ),
        (
            "border_pattern",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
        (
            "corner_radius",
            choice(vec![unsigned(u16::MAX.into()), json!({"type": "null"})]),
            false,
        ),
    ])
}

fn date_style() -> Value {
    json!({"enum": ["iso", "chinese", "english_us", "system"]})
}

fn date_precision() -> Value {
    json!({"enum": ["date_only", "minutes", "seconds"]})
}

fn date_target() -> Value {
    json!({"enum": ["title", "note"]})
}

fn date_placement() -> Value {
    json!({"enum": ["start", "end"]})
}

fn date_kind() -> Value {
    json!({"enum": ["date", "due"]})
}

fn date_part_order() -> Value {
    json!({"enum": ["year_month_day", "month_day_year", "day_month_year"]})
}

fn date_request() -> Value {
    object(&[
        ("date", text(), true),
        ("time", choice(vec![text(), json!({"type": "null"})]), false),
        ("style", date_style(), true),
        ("precision", date_precision(), true),
        ("target", date_target(), true),
        ("placement", date_placement(), true),
        ("kind", date_kind(), true),
        (
            "system_date_order",
            choice(vec![date_part_order(), json!({"type": "null"})]),
            false,
        ),
        (
            "system_date_separator",
            choice(vec![text(), json!({"type": "null"})]),
            false,
        ),
    ])
}

fn import_preset() -> Value {
    json!({"enum": ["structure_first", "expanded_content", "strict_outline", "sentence_split"]})
}

fn import_table_strategy() -> Value {
    json!({"enum": ["note", "rows_as_topics"]})
}

fn import_code_strategy() -> Value {
    json!({"enum": ["topic_note", "parent_note"]})
}

fn import_image_strategy() -> Value {
    json!({"enum": ["topic_link", "parent_note"]})
}

fn conversion_options() -> Value {
    object(&[
        ("preset", import_preset(), true),
        ("split_content", json!({"type": "boolean"}), true),
        (
            "preserve_original_paragraphs",
            json!({"type": "boolean"}),
            true,
        ),
        ("merge_short_fragments", json!({"type": "boolean"}), true),
        ("min_fragment_chars", unsigned(u32::MAX.into()), true),
        ("max_title_chars", unsigned(u32::MAX.into()), true),
        ("max_nodes", unsigned(u32::MAX.into()), true),
        ("max_depth", unsigned(u32::MAX.into()), true),
        ("include_source_path", json!({"type": "boolean"}), true),
        ("table_strategy", import_table_strategy(), true),
        ("code_strategy", import_code_strategy(), true),
        ("image_strategy", import_image_strategy(), true),
    ])
}
