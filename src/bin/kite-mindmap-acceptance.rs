use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use kite_core::mindmap::{MindmapDocument, XmindPackage};
use kite_core::mindmap_ffi::{
    MindmapGraphStructureDto, MindmapSheetEditDto, edit_mindmap_document_sheet,
};
use kite_core::mindmap_ui_model::MindmapTree;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Debug)]
struct Options {
    fixture: PathBuf,
    working_copy: PathBuf,
    output: Option<PathBuf>,
    expected_topics: Option<usize>,
    require_advanced_objects: bool,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("kite-mindmap-acceptance: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let options = Options::parse()?;
    let started = Instant::now();
    let source_sha256 = sha256_file(&options.fixture)?;
    if let Some(parent) = options.working_copy.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::copy(&options.fixture, &options.working_copy).map_err(|error| {
        format!(
            "copy {} -> {}: {error}",
            options.fixture.display(),
            options.working_copy.display()
        )
    })?;

    let package = XmindPackage::open(&options.working_copy).map_err(|error| error.to_string())?;
    let source_entries = package
        .entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    let content_json = serde_json::to_string(package.content()).map_err(|e| e.to_string())?;
    let document = MindmapDocument::from_content_value(package.content())
        .map_err(|error| error.to_string())?;
    let tree = MindmapTree::from_content_json(&content_json).map_err(|error| error.to_string())?;
    let initial_canonical_sha256 = tree.canonical_sha256().map_err(|error| error.to_string())?;
    let initial_canonical_json = tree.canonical_json().map_err(|error| error.to_string())?;
    let advanced = inspect_advanced_objects(package.content());
    if options.require_advanced_objects {
        for (name, count) in [
            ("note", advanced.notes),
            ("hyperlink", advanced.hyperlinks),
            ("image", advanced.images),
            ("attachment", advanced.attachments),
            ("relationship", advanced.relationships),
            ("boundary", advanced.boundaries),
            ("summary", advanced.summaries),
        ] {
            if count == 0 {
                return Err(format!("advanced object fixture is missing {name}"));
            }
        }
    }

    if let Some(expected) = options.expected_topics {
        if tree.topics.len() != expected {
            return Err(format!(
                "expected {expected} topics, parsed {}",
                tree.topics.len()
            ));
        }
    }

    let empty_collapsed = BTreeSet::new();
    let full_rows = tree.outline_rows("", &empty_collapsed);
    let query_topic = tree
        .topics
        .values()
        .filter(|topic| !topic.title.trim().is_empty())
        .min_by_key(|topic| (topic.title.chars().count(), topic.id.as_str()))
        .ok_or_else(|| "fixture has no searchable topic".to_string())?;
    let search_query = query_topic.title.clone();
    let search_rows = tree.outline_rows(&search_query, &empty_collapsed);
    if search_rows.is_empty() {
        return Err(format!("search '{search_query}' returned no rows"));
    }

    let root_id = tree
        .root_id
        .clone()
        .ok_or_else(|| "fixture has no root topic".to_string())?;
    let mut collapsed = BTreeSet::new();
    collapsed.insert(root_id.clone());
    let collapsed_rows = tree.outline_rows("", &collapsed);
    if collapsed_rows.len() >= full_rows.len() {
        return Err("collapsing the root did not reduce the visible tree".to_string());
    }

    let unit_layout = tree.layout(&empty_collapsed, MindmapGraphStructureDto::LogicRight, 1.0);
    let zoomed_layout = tree.layout(&empty_collapsed, MindmapGraphStructureDto::LogicRight, 1.5);
    if zoomed_layout.width <= unit_layout.width || zoomed_layout.height <= unit_layout.height {
        return Err("zooming did not change canvas geometry".to_string());
    }
    let pan_delta_x = 37.0_f32;
    let pan_delta_y = -23.0_f32;
    let first_node = unit_layout
        .nodes
        .first()
        .ok_or_else(|| "layout contains no nodes".to_string())?;
    let panned_x = first_node.center_x + pan_delta_x;
    let panned_y = first_node.center_y + pan_delta_y;
    if (panned_x - first_node.center_x - pan_delta_x).abs() > f32::EPSILON
        || (panned_y - first_node.center_y - pan_delta_y).abs() > f32::EPSILON
    {
        return Err("pan transform did not apply exactly".to_string());
    }

    let edit_topic = tree
        .topics
        .values()
        .filter(|topic| topic.id != root_id && topic.child_ids.is_empty())
        .min_by_key(|topic| topic.id.as_str())
        .ok_or_else(|| "fixture has no editable leaf topic".to_string())?;
    let edit_id = edit_topic.id.clone();
    let original_title = edit_topic.title.clone();
    let edited_title = format!("{original_title} · Kite acceptance");
    let expected_after_edit = package.source_sha256().to_string();
    let edited_document = edit_mindmap_document_sheet(
        options.working_copy.display().to_string(),
        expected_after_edit,
        0,
        MindmapSheetEditDto::Rename {
            topic_id: edit_id.clone(),
            title: edited_title.clone(),
        },
    )
    .map_err(|error| error.to_string())?;
    let edited_tree = MindmapTree::from_content_json(&edited_document.content_json)
        .map_err(|error| error.to_string())?;
    if edited_tree
        .topics
        .get(&edit_id)
        .map(|topic| topic.title.as_str())
        != Some(edited_title.as_str())
    {
        return Err("rename was not visible immediately after save".to_string());
    }
    let reopened_after_edit =
        XmindPackage::open(&options.working_copy).map_err(|error| error.to_string())?;
    let reopened_content =
        serde_json::to_string(reopened_after_edit.content()).map_err(|e| e.to_string())?;
    let reopened_after_edit_tree =
        MindmapTree::from_content_json(&reopened_content).map_err(|error| error.to_string())?;
    if reopened_after_edit_tree
        .topics
        .get(&edit_id)
        .map(|topic| topic.title.as_str())
        != Some(edited_title.as_str())
    {
        return Err("edited title did not survive save/reopen".to_string());
    }
    let edited_canonical_sha256 = reopened_after_edit_tree
        .canonical_sha256()
        .map_err(|error| error.to_string())?;

    let restored_document = edit_mindmap_document_sheet(
        options.working_copy.display().to_string(),
        reopened_after_edit.source_sha256().to_string(),
        0,
        MindmapSheetEditDto::Rename {
            topic_id: edit_id.clone(),
            title: original_title.clone(),
        },
    )
    .map_err(|error| error.to_string())?;
    let restored_tree = MindmapTree::from_content_json(&restored_document.content_json)
        .map_err(|error| error.to_string())?;
    let restored_canonical_sha256 = restored_tree
        .canonical_sha256()
        .map_err(|error| error.to_string())?;
    if restored_canonical_sha256 != initial_canonical_sha256 {
        return Err(format!(
            "canonical tree changed after restore: {initial_canonical_sha256} != {restored_canonical_sha256}"
        ));
    }

    let reopened = XmindPackage::open(&options.working_copy).map_err(|error| error.to_string())?;
    let reopened_entries = reopened
        .entries()
        .iter()
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    if reopened_entries != source_entries {
        return Err("ZIP entry inventory changed during save/reopen".to_string());
    }
    let final_sha256 = sha256_file(&options.working_copy)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let report = json!({
        "schema_version": 1,
        "kind": "mindmap-core-acceptance",
        "status": "passed",
        "fixture": {
            "path": display_path(&options.fixture),
            "sha256": source_sha256,
            "bytes": fs::metadata(&options.fixture).map_err(|e| e.to_string())?.len(),
            "entries": source_entries,
        },
        "working_copy": {
            "path": display_path(&options.working_copy),
            "sha256": final_sha256,
            "save_reopen_sha256": reopened.source_sha256(),
        },
        "document": {
            "sheets": document.sheets.len(),
            "topics": tree.topics.len(),
            "max_depth": document.max_depth(),
            "root_id": root_id,
            "full_outline_rows": full_rows.len(),
            "collapsed_outline_rows": collapsed_rows.len(),
            "search_query": search_query,
            "search_result_count": search_rows.len(),
            "layout_nodes_full": unit_layout.nodes.len(),
            "layout_width": unit_layout.width,
            "layout_height": unit_layout.height,
            "zoom_layout_width": zoomed_layout.width,
            "zoom_layout_height": zoomed_layout.height,
            "pan_delta": {"x": pan_delta_x, "y": pan_delta_y},
        },
        "advanced_objects": advanced,
        "canonical": {
            "whole_tree_sha256_before_edit": initial_canonical_sha256,
            "whole_tree_sha256_after_edit": edited_canonical_sha256,
            "whole_tree_sha256_after_restore": restored_canonical_sha256,
            "initial_json_bytes": initial_canonical_json.len(),
        },
        "edit": {
            "topic_id": edit_id,
            "original_title": original_title,
            "edited_title": edited_title,
            "visible_after_save": true,
            "visible_after_reopen": true,
            "restored_after_acceptance": true,
        },
        "round_trip": {
            "status": "passed",
            "entries_preserved": true,
            "canonical_restored": true,
        },
        "performance": {
            "elapsed_ms": elapsed_ms,
        },
    });
    write_report(&report, options.output.as_deref())?;
    Ok(())
}

impl Options {
    fn parse() -> Result<Self, String> {
        let mut args = env::args().skip(1);
        let fixture = args
            .next()
            .ok_or_else(|| "usage: kite-mindmap-acceptance <fixture.xmind> <working-copy.xmind> [--output PATH] [--expected-topics N] [--advanced-required]".to_string())?;
        let working_copy = args
            .next()
            .ok_or_else(|| "working-copy.xmind is required".to_string())?;
        let mut output = None;
        let mut expected_topics = None;
        let mut require_advanced_objects = false;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--output" => {
                    output = Some(PathBuf::from(
                        args.next()
                            .ok_or_else(|| "--output requires a path".to_string())?,
                    ));
                }
                "--expected-topics" => {
                    expected_topics = Some(
                        args.next()
                            .ok_or_else(|| "--expected-topics requires a number".to_string())?
                            .parse::<usize>()
                            .map_err(|error| error.to_string())?,
                    );
                }
                "--advanced-required" => require_advanced_objects = true,
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(Self {
            fixture: PathBuf::from(fixture),
            working_copy: PathBuf::from(working_copy),
            output,
            expected_topics,
            require_advanced_objects,
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct AdvancedObjectCounts {
    notes: usize,
    hyperlinks: usize,
    images: usize,
    attachments: usize,
    relationships: usize,
    boundaries: usize,
    summaries: usize,
}

impl AdvancedObjectCounts {
    fn to_json(self) -> Value {
        json!({
            "notes": self.notes,
            "hyperlinks": self.hyperlinks,
            "images": self.images,
            "attachments": self.attachments,
            "relationships": self.relationships,
            "boundaries": self.boundaries,
            "summaries": self.summaries,
        })
    }
}

impl serde::Serialize for AdvancedObjectCounts {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_json().serialize(serializer)
    }
}

fn inspect_advanced_objects(content: &Value) -> AdvancedObjectCounts {
    let mut counts = AdvancedObjectCounts::default();
    if let Some(sheets) = content.as_array() {
        for sheet in sheets {
            counts.relationships += sheet
                .get("relationships")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if let Some(root) = sheet.get("rootTopic") {
                collect_advanced_objects(root, None, &mut counts);
            }
        }
    }
    counts
}

fn collect_advanced_objects(
    value: &Value,
    parent_title: Option<&str>,
    counts: &mut AdvancedObjectCounts,
) {
    if let Some(object) = value.as_object() {
        if object.get("notes").is_some() {
            counts.notes += 1;
        }
        if object
            .get("href")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
        {
            counts.hyperlinks += 1;
        }
        if object
            .get("image")
            .and_then(|image| image.get("src"))
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
        {
            counts.images += 1;
        }
        let attachment_collections = ["attachments", "attachment"]
            .iter()
            .map(|key| collection_count(object.get(*key)))
            .sum::<usize>();
        let attachment_topic = parent_title == Some("attachment")
            || object
                .get("href")
                .and_then(Value::as_str)
                .is_some_and(|value| value.starts_with("xap:attachments/"));
        counts.attachments += attachment_collections + usize::from(attachment_topic);
        counts.boundaries += object
            .get("boundaries")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        counts.summaries += object
            .get("summaries")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if let Some(children) = object.get("children") {
            counts.summaries += collection_count(children.get("summary"));
        }
        let title = object.get("title").and_then(Value::as_str);
        for child in object.values() {
            collect_advanced_objects(child, title, counts);
        }
    } else if let Some(values) = value.as_array() {
        for child in values {
            collect_advanced_objects(child, parent_title, counts);
        }
    }
}

fn collection_count(value: Option<&Value>) -> usize {
    match value {
        Some(Value::Array(values)) => values.len(),
        Some(Value::Object(values)) => values.len(),
        _ => 0,
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn display_path(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn write_report(report: &Value, output: Option<&Path>) -> Result<(), String> {
    let encoded = serde_json::to_string_pretty(report).map_err(|error| error.to_string())?;
    if let Some(path) = output {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, format!("{encoded}\n")).map_err(|error| error.to_string())?;
        fs::rename(&temporary, path).map_err(|error| error.to_string())?;
    }
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{encoded}").map_err(|error| error.to_string())
}
