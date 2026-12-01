use std::collections::BTreeSet;

use kite_core::mindmap_ffi::{
    MindmapBoundaryEditDto, MindmapFieldValueDto, MindmapGraphStructureDto,
    MindmapObjectFieldPatchDto, MindmapRelationshipEditDto, MindmapSheetEditDto,
    MindmapSummaryEditDto, apply_mindmap_sheet_edit_content,
};
use kite_core::mindmap_ui_model::{
    MindmapRange, MindmapSelection, MindmapTree, overlay_rect_for_topic_ids,
};
use serde_json::Value;

const CONTENT: &str = r#"[{
  "id":"sheet-1",
  "title":"Advanced objects",
  "futureSheet":{"kept":true},
  "relationships":[{
    "id":"rel-existing",
    "end1Id":"a",
    "end2Id":"c",
    "futureRelationship":{"kept":true}
  }],
  "rootTopic":{
    "id":"root",
    "title":"Root",
    "futureRoot":{"kept":true},
    "children":{"attached":[
      {"id":"a","title":"A","children":{"attached":[
        {"id":"a1","title":"A1"},
        {"id":"a2","title":"A2"}
      ]}},
      {"id":"b","title":"B",
        "boundaries":[{"id":"boundary-existing","range":"(0,1)","futureBoundary":"kept"}],
        "summaries":[{"id":"summary-existing","range":"(0,1)","topicId":"summary-topic-existing"}],
        "children":{
          "attached":[{"id":"b1","title":"B1"},{"id":"b2","title":"B2"},{"id":"b3","title":"B3"}],
          "summary":[{"id":"summary-topic-existing","title":"Existing summary"}]
        }
      },
      {"id":"c","title":"C"}
    ]}
  }
}]"#;

fn tree() -> MindmapTree {
    MindmapTree::from_content_json(CONTENT).expect("parse advanced object fixture")
}

fn string_patch(path: &[&str], value: &str) -> MindmapObjectFieldPatchDto {
    MindmapObjectFieldPatchDto {
        path: path.iter().map(|part| (*part).to_owned()).collect(),
        value: MindmapFieldValueDto::Set {
            value_json: Value::String(value.to_owned()).to_string(),
        },
    }
}

fn object_by_id<'a>(values: &'a [Value], id: &str) -> &'a Value {
    values
        .iter()
        .find(|value| value.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("missing object {id}"))
}

#[test]
fn advanced_visuals_are_projected_without_mutating_unknown_fields() {
    let tree = tree();
    assert_eq!(tree.advanced.relationships.len(), 1);
    assert_eq!(tree.advanced.relationships[0].end1_id, "a");
    assert_eq!(tree.advanced.relationships[0].end2_id, "c");
    assert_eq!(tree.advanced.boundaries.len(), 1);
    assert_eq!(tree.advanced.boundaries[0].owner_id, "b");
    assert_eq!(tree.advanced.boundaries[0].range, "(0,1)");
    assert_eq!(tree.advanced.summaries.len(), 1);
    assert_eq!(tree.advanced.summaries[0].owner_id, "b");
    assert_eq!(
        tree.advanced.summaries[0].topic_id,
        "summary-topic-existing"
    );
    assert_eq!(tree.advanced.summaries[0].title, "Existing summary");

    let projection = tree.canonical_projection();
    assert!(projection.get("futureSheet").is_none());
    assert!(projection.get("relationships").is_none());
}

#[test]
fn multiselection_is_sibling_scoped_and_keeps_a_primary() {
    let tree = tree();
    let mut selection = MindmapSelection::default();
    selection.replace(&tree, "a");
    selection.toggle_sibling(&tree, "c");
    assert_eq!(selection.len(), 2);
    assert_eq!(selection.primary(), Some("c"));
    assert_eq!(selection.ordered_ids(&tree), vec!["a", "c"]);

    let range = selection.range_target(&tree).expect("root sibling range");
    assert_eq!(range.owner_id, "root");
    assert_eq!(range.range, MindmapRange::new(0, 2).unwrap());
    assert_eq!(range.range_string(), "(0,2)");
    assert_eq!(range.topic_ids, vec!["a", "b", "c"]);

    selection.extend_sibling(&tree, "b");
    assert_eq!(selection.ordered_ids(&tree), vec!["a", "b"]);
    assert_eq!(selection.primary(), Some("b"));

    selection.toggle_sibling(&tree, "a1");
    assert_eq!(selection.ordered_ids(&tree), vec!["a1"]);
    assert_eq!(selection.primary(), Some("a1"));

    selection.replace(&tree, "root");
    assert!(selection.range_target(&tree).is_none());
}

#[test]
fn range_overlay_uses_only_visible_nodes_and_tracks_zoom_geometry() {
    let tree = tree();
    let all = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 1.0);
    let rect = overlay_rect_for_topic_ids(&all, &["b1".to_owned(), "b2".to_owned()])
        .expect("visible range bounds");
    assert!(rect.width > 0.0 && rect.height > 0.0);

    let collapsed = BTreeSet::from(["b".to_owned()]);
    let collapsed_layout = tree.layout(&collapsed, MindmapGraphStructureDto::LogicRight, 1.0);
    assert!(overlay_rect_for_topic_ids(&collapsed_layout, &["b1".to_owned()]).is_none());

    let zoomed = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 1.5);
    let zoomed_rect = overlay_rect_for_topic_ids(&zoomed, &["b1".to_owned(), "b2".to_owned()])
        .expect("zoomed range bounds");
    assert!((zoomed_rect.width - rect.width * 1.5).abs() < 0.01);
    assert!((zoomed_rect.height - rect.height * 1.5).abs() < 0.01);
}

#[test]
fn sheet_scoped_commands_create_adjust_and_delete_advanced_objects_atomically() {
    let original = CONTENT.to_string();

    let invalid = apply_mindmap_sheet_edit_content(
        original.clone(),
        0,
        MindmapSheetEditDto::Relationship {
            edit: MindmapRelationshipEditDto::Add {
                relationship_id: "rel-invalid".to_owned(),
                end1_topic_id: "a".to_owned(),
                end2_topic_id: "missing".to_owned(),
                fields: Vec::new(),
            },
        },
    )
    .expect_err("missing endpoint must fail");
    assert!(invalid.to_string().contains("找不到主题 missing"));
    assert_eq!(
        original, CONTENT,
        "failed edits cannot mutate caller content"
    );

    let with_relation = apply_mindmap_sheet_edit_content(
        original,
        0,
        MindmapSheetEditDto::Relationship {
            edit: MindmapRelationshipEditDto::Add {
                relationship_id: "rel-new".to_owned(),
                end1_topic_id: "a".to_owned(),
                end2_topic_id: "b".to_owned(),
                fields: vec![string_patch(&["futureRelationship"], "kept")],
            },
        },
    )
    .expect("add relationship");
    let content: Value = serde_json::from_str(&with_relation).unwrap();
    let relationships = content[0]["relationships"].as_array().unwrap();
    let relationship = object_by_id(relationships, "rel-new");
    assert_eq!(relationship["end1Id"], "a");
    assert_eq!(relationship["end2Id"], "b");
    assert_eq!(relationship["futureRelationship"], "kept");
    assert_eq!(content[0]["futureSheet"]["kept"], true);

    let with_endpoint = apply_mindmap_sheet_edit_content(
        with_relation,
        0,
        MindmapSheetEditDto::Relationship {
            edit: MindmapRelationshipEditDto::Update {
                relationship_id: "rel-new".to_owned(),
                fields: vec![
                    string_patch(&["end1Id"], "b"),
                    string_patch(&["end2Id"], "c"),
                ],
            },
        },
    )
    .expect("update relationship endpoints");
    let content: Value = serde_json::from_str(&with_endpoint).unwrap();
    let relationships = content[0]["relationships"].as_array().unwrap();
    let relationship = object_by_id(relationships, "rel-new");
    assert_eq!(relationship["end1Id"], "b");
    assert_eq!(relationship["end2Id"], "c");

    let with_boundary = apply_mindmap_sheet_edit_content(
        with_endpoint,
        0,
        MindmapSheetEditDto::Boundary {
            edit: MindmapBoundaryEditDto::Add {
                owner_topic_id: "b".to_owned(),
                boundary_id: "boundary-new".to_owned(),
                range: "(0,1)".to_owned(),
                fields: Vec::new(),
            },
        },
    )
    .expect("add boundary");
    let with_boundary = apply_mindmap_sheet_edit_content(
        with_boundary,
        0,
        MindmapSheetEditDto::Boundary {
            edit: MindmapBoundaryEditDto::Update {
                boundary_id: "boundary-new".to_owned(),
                fields: vec![string_patch(&["range"], "(1,2)")],
            },
        },
    )
    .expect("update boundary range");
    let content: Value = serde_json::from_str(&with_boundary).unwrap();
    let boundaries = content[0]["rootTopic"]["children"]["attached"][1]["boundaries"]
        .as_array()
        .unwrap();
    assert_eq!(object_by_id(boundaries, "boundary-new")["range"], "(1,2)");

    let with_summary = apply_mindmap_sheet_edit_content(
        with_boundary,
        0,
        MindmapSheetEditDto::Summary {
            edit: MindmapSummaryEditDto::Add {
                owner_topic_id: "b".to_owned(),
                summary_id: "summary-new".to_owned(),
                topic_id: "summary-topic-new".to_owned(),
                range: "(0,1)".to_owned(),
                title: "New summary".to_owned(),
                summary_fields: Vec::new(),
                topic_fields: Vec::new(),
            },
        },
    )
    .expect("add summary");
    let with_summary = apply_mindmap_sheet_edit_content(
        with_summary,
        0,
        MindmapSheetEditDto::Summary {
            edit: MindmapSummaryEditDto::Update {
                summary_id: "summary-new".to_owned(),
                summary_fields: vec![string_patch(&["range"], "(1,2)")],
                topic_title: Some("Adjusted summary".to_owned()),
                topic_fields: Vec::new(),
            },
        },
    )
    .expect("update summary");
    let content: Value = serde_json::from_str(&with_summary).unwrap();
    let summaries = content[0]["rootTopic"]["children"]["attached"][1]["summaries"]
        .as_array()
        .unwrap();
    assert_eq!(object_by_id(summaries, "summary-new")["range"], "(1,2)");
    let summary_topics = content[0]["rootTopic"]["children"]["attached"][1]["children"]["summary"]
        .as_array()
        .unwrap();
    assert_eq!(
        object_by_id(summary_topics, "summary-topic-new")["title"],
        "Adjusted summary"
    );

    let without_summary = apply_mindmap_sheet_edit_content(
        with_summary,
        0,
        MindmapSheetEditDto::Summary {
            edit: MindmapSummaryEditDto::Delete {
                summary_id: "summary-new".to_owned(),
            },
        },
    )
    .expect("delete summary pair");
    let without_boundary = apply_mindmap_sheet_edit_content(
        without_summary,
        0,
        MindmapSheetEditDto::Boundary {
            edit: MindmapBoundaryEditDto::Delete {
                boundary_id: "boundary-new".to_owned(),
            },
        },
    )
    .expect("delete boundary");
    let final_content = apply_mindmap_sheet_edit_content(
        without_boundary,
        0,
        MindmapSheetEditDto::Relationship {
            edit: MindmapRelationshipEditDto::Delete {
                relationship_id: "rel-new".to_owned(),
            },
        },
    )
    .expect("delete relationship");
    let content: Value = serde_json::from_str(&final_content).unwrap();
    assert_eq!(content[0]["relationships"].as_array().unwrap().len(), 1);
    assert_eq!(content[0]["futureSheet"]["kept"], true);
    assert_eq!(content[0]["rootTopic"]["futureRoot"]["kept"], true);
}
