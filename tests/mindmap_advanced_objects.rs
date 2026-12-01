use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use kite_core::mindmap::{
    AttachmentEdit, BoundaryEdit, ImageEdit, MindmapCommand, MindmapObjectEdit, MindmapSession,
    NoteEdit, ObjectFieldPatch, RelationshipEdit, SummaryEdit, XmindPackage,
};
use kite_core::mindmap_ffi::{
    MindmapFieldValueDto, MindmapNoteEditDto, MindmapObjectFieldPatchDto, MindmapSheetEditDto,
    edit_mindmap_document_sheet,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

static NEXT_PATH: AtomicU64 = AtomicU64::new(1);
const ADVANCED_FIXTURE: &str = "tests/fixtures/mindmap/xmind-advanced-objects.xmind";

#[test]
fn modern_xmind_fixture_pins_advanced_object_shapes() {
    let package = XmindPackage::open(ADVANCED_FIXTURE.as_ref()).unwrap();
    let content = package.content();
    let note = topic_by_id(content, "f83cd16a-0b67-49a4-a050-4822325bd9b0").unwrap();
    assert_eq!(note["notes"]["plain"]["content"], "hello\n\n");
    assert_eq!(
        note["notes"]["realHTML"]["content"],
        "<div>hello<br><br></div>"
    );

    let image = topic_by_id(content, "b0d151f3-52c2-4b62-8fed-6475fe0220db").unwrap();
    assert!(
        image["image"]["src"]
            .as_str()
            .unwrap()
            .starts_with("xap:resources/")
    );

    let attachment = topic_by_id(content, "1b670faa-accb-4c7d-a6cb-5c9ac4af9834").unwrap();
    assert_eq!(attachment["title"], "to file");

    let relationship = &content[0]["relationships"][0];
    assert_eq!(
        relationship["end1Id"],
        "fa64feb7-d141-40ef-b905-ee8241d8cb9e"
    );
    assert_eq!(
        relationship["end2Id"],
        "02ff821b-6ff7-4ece-8a1f-e7f3f9cdf697"
    );

    let summary = &content[0]["rootTopic"]["children"]["attached"][2]["summaries"][0];
    assert_eq!(summary["range"], "(0,2)");
    assert_eq!(
        topic_by_id(content, summary["topicId"].as_str().unwrap()).unwrap()["title"],
        "aaa"
    );
}

#[test]
fn sheet_two_structural_edits_are_scoped_and_preserve_other_sheets() {
    let path = write_package("sheet-two");
    let mut session = MindmapSession::open(&path).unwrap();
    let before_sheet_one = session.package().content()[0].clone();

    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 1,
            topic_id: "sheet2-a".to_string(),
            title: "Sheet 2 renamed".to_string(),
        })
        .unwrap();
    session
        .execute(MindmapCommand::AddChild {
            sheet_index: 1,
            parent_id: "sheet2-root".to_string(),
            topic_id: "sheet2-new".to_string(),
            title: "New child".to_string(),
        })
        .unwrap();

    let document = session.document().unwrap();
    assert_eq!(document.topic(0, "sheet2-a"), None);
    assert_eq!(
        document.topic(1, "sheet2-a").unwrap().title,
        "Sheet 2 renamed"
    );
    assert_eq!(
        document
            .topic(1, "sheet2-new")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("sheet2-root")
    );
    assert_eq!(session.package().content()[0], before_sheet_one);
    assert_eq!(session.undo_depth(), 2);

    cleanup(&path);
}

#[test]
fn reparent_moves_detached_subtrees_and_supports_undo_redo() {
    let path = write_package("reparent");
    let mut session = MindmapSession::open(&path).unwrap();

    session
        .execute(MindmapCommand::ReparentTopic {
            sheet_index: 0,
            topic_id: "detached-child".to_string(),
            new_parent_id: "b".to_string(),
            index: 0,
        })
        .unwrap();

    let document = session.document().unwrap();
    let moved = document.topic(0, "detached-child").unwrap();
    assert_eq!(moved.parent_id.as_deref(), Some("b"));
    assert_eq!(moved.depth, 2);
    assert_eq!(moved.opaque_fields["futureDetached"], json!({"kept": true}));
    assert!(
        document
            .topic(0, "detached")
            .unwrap()
            .detached_child_ids
            .is_empty()
    );

    assert!(session.undo().unwrap());
    let document = session.document().unwrap();
    assert_eq!(
        document
            .topic(0, "detached-child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("detached")
    );
    assert!(session.redo().unwrap());
    assert_eq!(
        session
            .document()
            .unwrap()
            .topic(0, "detached-child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("b")
    );

    cleanup(&path);
}

#[test]
fn reparent_rejects_self_cycle_unknown_parent_and_invalid_index_without_mutation() {
    let path = write_package("reparent-invalid");
    let mut session = MindmapSession::open(&path).unwrap();
    let original = session.package().content().clone();

    let cases = [
        MindmapCommand::ReparentTopic {
            sheet_index: 0,
            topic_id: "a".to_string(),
            new_parent_id: "a".to_string(),
            index: 0,
        },
        MindmapCommand::ReparentTopic {
            sheet_index: 0,
            topic_id: "a".to_string(),
            new_parent_id: "a-child".to_string(),
            index: 0,
        },
        MindmapCommand::ReparentTopic {
            sheet_index: 0,
            topic_id: "a-child".to_string(),
            new_parent_id: "missing".to_string(),
            index: 0,
        },
        MindmapCommand::ReparentTopic {
            sheet_index: 0,
            topic_id: "a-child".to_string(),
            new_parent_id: "b".to_string(),
            index: 99,
        },
    ];
    for (case_index, command) in cases.into_iter().enumerate() {
        let result = session.execute(command);
        assert!(
            result.is_err(),
            "invalid reparent case {case_index} unexpectedly succeeded"
        );
        assert_eq!(session.package().content(), &original);
        assert_eq!(session.undo_depth(), 0);
    }

    cleanup(&path);
}

#[test]
fn duplicate_topic_ids_are_rejected_across_sheets_without_partial_commit() {
    let path = write_package("duplicate-id");
    let mut session = MindmapSession::open(&path).unwrap();
    let original = session.package().content().clone();

    assert!(
        session
            .execute(MindmapCommand::AddChild {
                sheet_index: 0,
                parent_id: "root".to_string(),
                topic_id: "sheet2-a".to_string(),
                title: "Duplicate".to_string(),
            })
            .is_err()
    );
    assert_eq!(session.package().content(), &original);
    assert_eq!(session.undo_depth(), 0);

    cleanup(&path);
}

#[test]
fn advanced_topics_cannot_reuse_ids_from_another_sheet() {
    let path = write_package("summary-cross-sheet-id");
    let mut session = MindmapSession::open(&path).unwrap();
    let original = session.package().content().clone();

    let result = session.execute(MindmapCommand::ObjectEdit {
        sheet_index: 0,
        edit: MindmapObjectEdit::Summary(SummaryEdit::Add {
            owner_topic_id: "root".to_string(),
            summary_id: "summary-cross-sheet".to_string(),
            topic_id: "sheet2-a".to_string(),
            range: "(0,1)".to_string(),
            title: "Duplicate cross-sheet topic".to_string(),
            summary_fields: vec![],
            topic_fields: vec![],
        }),
    });
    assert!(result.is_err());
    assert_eq!(session.package().content(), &original);
    assert_eq!(session.undo_depth(), 0);

    cleanup(&path);
}

#[test]
fn note_and_hyperlink_edits_are_field_level_and_preserve_unknown_fields() {
    let path = write_package("note-link");
    let mut session = MindmapSession::open(&path).unwrap();

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Note {
                topic_id: "a".to_string(),
                edit: NoteEdit::Set {
                    fields: vec![
                        ObjectFieldPatch::set(["plain", "content"], json!("hello")),
                        ObjectFieldPatch::set(["realHTML", "content"], json!("<div>hello</div>")),
                    ],
                },
            },
        })
        .unwrap();
    let topic = topic_by_id(session.package().content(), "a").unwrap();
    assert_eq!(topic["notes"]["plain"]["content"], "hello");
    assert_eq!(topic["notes"]["plain"]["futurePlain"], "kept");
    assert_eq!(topic["notes"]["realHTML"]["content"], "<div>hello</div>");
    assert_eq!(topic["notes"]["futureNotes"], json!({"kept": true}));
    assert_eq!(topic["futureTopic"], json!({"kept": true}));

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Note {
                topic_id: "a".to_string(),
                edit: NoteEdit::Set {
                    fields: vec![ObjectFieldPatch::set(
                        ["plain", "content"],
                        json!("updated"),
                    )],
                },
            },
        })
        .unwrap();
    let topic = topic_by_id(session.package().content(), "a").unwrap();
    assert_eq!(topic["notes"]["plain"]["content"], "updated");
    assert_eq!(topic["notes"]["realHTML"]["content"], "<div>hello</div>");

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Note {
                topic_id: "a".to_string(),
                edit: NoteEdit::Set {
                    fields: vec![ObjectFieldPatch::delete(["plain", "futurePlain"])],
                },
            },
        })
        .unwrap();
    let topic = topic_by_id(session.package().content(), "a").unwrap();
    assert!(topic["notes"]["plain"].get("futurePlain").is_none());
    assert_eq!(topic["notes"]["futureNotes"], json!({"kept": true}));

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Hyperlink {
                topic_id: "a".to_string(),
                href: Some("https://example.com/a".to_string()),
            },
        })
        .unwrap();
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Hyperlink {
                topic_id: "a".to_string(),
                href: Some("https://example.com/b".to_string()),
            },
        })
        .unwrap();
    assert_eq!(
        topic_by_id(session.package().content(), "a").unwrap()["href"],
        "https://example.com/b"
    );
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Hyperlink {
                topic_id: "a".to_string(),
                href: None,
            },
        })
        .unwrap();
    assert!(
        topic_by_id(session.package().content(), "a")
            .unwrap()
            .get("href")
            .is_none()
    );

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Note {
                topic_id: "a".to_string(),
                edit: NoteEdit::Delete,
            },
        })
        .unwrap();
    let topic = topic_by_id(session.package().content(), "a").unwrap();
    assert!(topic.get("notes").is_none());
    assert_eq!(topic["futureTopic"], json!({"kept": true}));

    cleanup(&path);
}

#[test]
fn image_and_attachment_edits_preserve_siblings_and_unknown_fields() {
    let path = write_package("image-attachment");
    let mut session = MindmapSession::open(&path).unwrap();

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Image {
                topic_id: "a".to_string(),
                edit: ImageEdit::Set {
                    fields: vec![
                        ObjectFieldPatch::set(["src"], json!("xap:resources/a.png")),
                        ObjectFieldPatch::set(["type"], json!("image")),
                    ],
                },
            },
        })
        .unwrap();
    let image = &topic_by_id(session.package().content(), "a").unwrap()["image"];
    assert_eq!(image["src"], "xap:resources/a.png");
    assert_eq!(image["futureImage"], "kept");

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Image {
                topic_id: "a".to_string(),
                edit: ImageEdit::Set {
                    fields: vec![ObjectFieldPatch::set(["width"], json!(320))],
                },
            },
        })
        .unwrap();
    assert_eq!(
        topic_by_id(session.package().content(), "a").unwrap()["image"]["src"],
        "xap:resources/a.png"
    );
    assert_eq!(
        topic_by_id(session.package().content(), "a").unwrap()["image"]["width"],
        320
    );

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Attachment(AttachmentEdit::Add {
                parent_topic_id: "a".to_string(),
                topic_id: "attachment-1".to_string(),
                title: "report.txt".to_string(),
                href: "xap:resources/report.txt".to_string(),
                fields: vec![ObjectFieldPatch::set(["futureAttachment"], json!(true))],
            }),
        })
        .unwrap();
    let attachment = topic_by_id(session.package().content(), "attachment-1").unwrap();
    assert_eq!(attachment["href"], "xap:resources/report.txt");
    assert_eq!(attachment["futureAttachment"], true);

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Attachment(AttachmentEdit::Update {
                topic_id: "attachment-1".to_string(),
                title: Some("renamed.txt".to_string()),
                href: Some("xap:resources/renamed.txt".to_string()),
                fields: vec![ObjectFieldPatch::set(["size"], json!(42))],
            }),
        })
        .unwrap();
    let attachment = topic_by_id(session.package().content(), "attachment-1").unwrap();
    assert_eq!(attachment["title"], "renamed.txt");
    assert_eq!(attachment["href"], "xap:resources/renamed.txt");
    assert_eq!(attachment["size"], 42);

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Attachment(AttachmentEdit::Delete {
                topic_id: "attachment-1".to_string(),
            }),
        })
        .unwrap();
    assert!(topic_by_id(session.package().content(), "attachment-1").is_none());
    assert!(topic_by_id(session.package().content(), "a").is_some());

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Image {
                topic_id: "a".to_string(),
                edit: ImageEdit::Delete,
            },
        })
        .unwrap();
    assert!(
        topic_by_id(session.package().content(), "a")
            .unwrap()
            .get("image")
            .is_none()
    );

    cleanup(&path);
}

#[test]
fn relationship_boundary_and_summary_edits_are_lossless() {
    let path = write_package("relationships");
    let mut session = MindmapSession::open(&path).unwrap();

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Relationship(RelationshipEdit::Add {
                relationship_id: "rel-new".to_string(),
                end1_topic_id: "a".to_string(),
                end2_topic_id: "b".to_string(),
                fields: vec![ObjectFieldPatch::set(["title"], json!("depends on"))],
            }),
        })
        .unwrap();
    let relationship = object_by_id(
        session.package().content()[0]["relationships"]
            .as_array()
            .unwrap(),
        "rel-new",
    )
    .unwrap();
    assert_eq!(relationship["end1Id"], "a");
    assert_eq!(relationship["end2Id"], "b");

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Relationship(RelationshipEdit::Update {
                relationship_id: "rel-new".to_string(),
                fields: vec![
                    ObjectFieldPatch::set(["title"], json!("blocks")),
                    ObjectFieldPatch::set(["futureRelationship"], json!({"kept": true})),
                ],
            }),
        })
        .unwrap();
    let relationship = object_by_id(
        session.package().content()[0]["relationships"]
            .as_array()
            .unwrap(),
        "rel-new",
    )
    .unwrap();
    assert_eq!(relationship["title"], "blocks");
    assert_eq!(relationship["futureRelationship"], json!({"kept": true}));

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Boundary(BoundaryEdit::Add {
                owner_topic_id: "root".to_string(),
                boundary_id: "boundary-new".to_string(),
                range: "(0,1)".to_string(),
                fields: vec![ObjectFieldPatch::set(["title"], json!("Group"))],
            }),
        })
        .unwrap();
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Boundary(BoundaryEdit::Update {
                boundary_id: "boundary-new".to_string(),
                fields: vec![
                    ObjectFieldPatch::set(["title"], json!("Group updated")),
                    ObjectFieldPatch::set(["futureBoundary"], json!(7)),
                ],
            }),
        })
        .unwrap();
    let boundary = object_by_id(
        session.package().content()[0]["rootTopic"]["boundaries"]
            .as_array()
            .unwrap(),
        "boundary-new",
    )
    .unwrap();
    assert_eq!(boundary["range"], "(0,1)");
    assert_eq!(boundary["futureBoundary"], 7);

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Summary(SummaryEdit::Add {
                owner_topic_id: "root".to_string(),
                summary_id: "summary-new".to_string(),
                topic_id: "summary-topic-new".to_string(),
                range: "(0,1)".to_string(),
                title: "Summary".to_string(),
                summary_fields: vec![ObjectFieldPatch::set(["futureSummary"], json!("kept"))],
                topic_fields: vec![ObjectFieldPatch::set(
                    ["style"],
                    json!({"properties": {"x": 1}}),
                )],
            }),
        })
        .unwrap();
    let summary = object_by_id(
        session.package().content()[0]["rootTopic"]["summaries"]
            .as_array()
            .unwrap(),
        "summary-new",
    )
    .unwrap();
    assert_eq!(summary["topicId"], "summary-topic-new");
    assert_eq!(summary["futureSummary"], "kept");
    let summary_topic = topic_by_id(session.package().content(), "summary-topic-new").unwrap();
    assert_eq!(summary_topic["title"], "Summary");

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Summary(SummaryEdit::Update {
                summary_id: "summary-new".to_string(),
                summary_fields: vec![ObjectFieldPatch::set(["range"], json!("(1,2)"))],
                topic_title: Some("Updated summary".to_string()),
                topic_fields: vec![ObjectFieldPatch::set(["futureSummaryTopic"], json!(true))],
            }),
        })
        .unwrap();
    assert_eq!(
        object_by_id(
            session.package().content()[0]["rootTopic"]["summaries"]
                .as_array()
                .unwrap(),
            "summary-new"
        )
        .unwrap()["range"],
        "(1,2)"
    );
    let summary_topic = topic_by_id(session.package().content(), "summary-topic-new").unwrap();
    assert_eq!(summary_topic["title"], "Updated summary");
    assert_eq!(summary_topic["futureSummaryTopic"], true);

    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Boundary(BoundaryEdit::Delete {
                boundary_id: "boundary-new".to_string(),
            }),
        })
        .unwrap();
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Summary(SummaryEdit::Delete {
                summary_id: "summary-new".to_string(),
            }),
        })
        .unwrap();
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Relationship(RelationshipEdit::Delete {
                relationship_id: "rel-new".to_string(),
            }),
        })
        .unwrap();

    assert!(
        object_by_id(
            session.package().content()[0]["relationships"]
                .as_array()
                .unwrap(),
            "rel-new"
        )
        .is_none()
    );
    assert!(
        session.package().content()[0]["rootTopic"]
            .get("boundaries")
            .is_none()
            || session.package().content()[0]["rootTopic"]["boundaries"]
                .as_array()
                .unwrap()
                .is_empty()
    );
    assert!(
        session.package().content()[0]["rootTopic"]
            .get("summaries")
            .is_none()
            || session.package().content()[0]["rootTopic"]["summaries"]
                .as_array()
                .unwrap()
                .is_empty()
    );
    assert_eq!(
        topic_by_id(session.package().content(), "a").unwrap()["futureTopic"],
        json!({"kept": true})
    );

    cleanup(&path);
}

#[test]
fn advanced_edits_save_reopen_and_preserve_unknown_zip_entries() {
    let path = write_package("save-roundtrip");
    let mut session = MindmapSession::open(&path).unwrap();
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Note {
                topic_id: "a".to_string(),
                edit: NoteEdit::Set {
                    fields: vec![ObjectFieldPatch::set(
                        ["plain", "content"],
                        json!("persist"),
                    )],
                },
            },
        })
        .unwrap();
    session
        .execute(MindmapCommand::ObjectEdit {
            sheet_index: 0,
            edit: MindmapObjectEdit::Relationship(RelationshipEdit::Add {
                relationship_id: "rel-persist".to_string(),
                end1_topic_id: "a".to_string(),
                end2_topic_id: "b".to_string(),
                fields: vec![],
            }),
        })
        .unwrap();
    session.save().unwrap();

    let reopened = XmindPackage::open(&path).unwrap();
    assert_eq!(
        topic_by_id(reopened.content(), "a").unwrap()["notes"]["plain"]["content"],
        "persist"
    );
    assert_eq!(
        object_by_id(
            reopened.content()[0]["relationships"].as_array().unwrap(),
            "rel-persist"
        )
        .unwrap()["end2Id"],
        "b"
    );
    assert_eq!(
        reopened
            .entry_bytes("resources/unknown.bin")
            .unwrap()
            .as_deref(),
        Some(b"unknown".as_slice())
    );

    cleanup(&path);
}

#[test]
fn typed_ffi_edits_sheet_two_and_noop_preserves_exact_bytes() {
    let path = write_package("ffi-sheet");
    let original = fs::read(&path).unwrap();
    let original_sha = format!("{:x}", Sha256::digest(&original));

    let noop = edit_mindmap_document_sheet(
        path.to_string_lossy().into_owned(),
        original_sha.clone(),
        1,
        MindmapSheetEditDto::Rename {
            topic_id: "sheet2-a".to_string(),
            title: "A".to_string(),
        },
    )
    .unwrap();
    assert_eq!(noop.sheet_count, 2);
    assert_eq!(fs::read(&path).unwrap(), original);

    let edited = edit_mindmap_document_sheet(
        path.to_string_lossy().into_owned(),
        original_sha.clone(),
        1,
        MindmapSheetEditDto::Note {
            topic_id: "sheet2-a".to_string(),
            edit: MindmapNoteEditDto::Set {
                fields: vec![MindmapObjectFieldPatchDto {
                    path: vec!["plain".to_string(), "content".to_string()],
                    value: MindmapFieldValueDto::Set {
                        value_json: "\"sheet two note\"".to_string(),
                    },
                }],
            },
        },
    )
    .unwrap();
    assert_ne!(edited.source_sha256, original_sha);
    let saved = XmindPackage::open(&path).unwrap();
    assert_eq!(
        topic_by_id(saved.content(), "sheet2-a").unwrap()["notes"]["plain"]["content"],
        "sheet two note"
    );

    let after_edit = fs::read(&path).unwrap();
    let error = edit_mindmap_document_sheet(
        path.to_string_lossy().into_owned(),
        original_sha,
        1,
        MindmapSheetEditDto::Delete {
            topic_id: "sheet2-a".to_string(),
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("Kite 外被修改"));
    assert_eq!(fs::read(&path).unwrap(), after_edit);

    cleanup(&path);
}

fn write_package(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "kite-mindmap-advanced-{label}-{}-{}.xmind",
        std::process::id(),
        NEXT_PATH.fetch_add(1, Ordering::Relaxed)
    ));
    let mut package = XmindPackage::from_bytes(synthetic_package(base_content())).unwrap();
    package.save_as(&path).unwrap();
    path
}

fn synthetic_package(content: Value) -> Vec<u8> {
    let mut output = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut output);
        writer
            .start_file("content.json", SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(&serde_json::to_vec(&content).unwrap())
            .unwrap();
        writer
            .start_file("metadata.json", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(br#"{"creator":"Kite tests"}"#).unwrap();
        writer
            .start_file("resources/unknown.bin", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"unknown").unwrap();
        writer.finish().unwrap();
    }
    output.into_inner()
}

fn base_content() -> Value {
    json!([
      {
        "id": "sheet-1",
        "title": "One",
        "futureSheet": {"kept": true},
        "rootTopic": {
          "id": "root",
          "title": "Root",
          "futureRoot": true,
          "children": {
            "attached": [
              {
                "id": "a",
                "title": "A",
                "futureTopic": {"kept": true},
                "notes": {
                  "plain": {"content": "old", "futurePlain": "kept"},
                  "realHTML": {"content": "<div>old</div>"},
                  "futureNotes": {"kept": true}
                },
                "image": {"futureImage": "kept"},
                "children": {
                  "attached": [
                    {
                      "id": "a-child",
                      "title": "A child",
                      "futureChild": true
                    }
                  ]
                }
              },
              {
                "id": "b",
                "title": "B"
              }
            ],
            "detached": [
              {
                "id": "detached",
                "title": "Detached",
                "children": {
                  "attached": [
                    {
                      "id": "detached-child",
                      "title": "Detached child",
                      "futureDetached": {"kept": true}
                    }
                  ]
                }
              }
            ]
          }
        },
        "relationships": [
          {
            "id": "rel-existing",
            "end1Id": "a",
            "end2Id": "b",
            "futureRelationshipSibling": true
          }
        ]
      },
      {
        "id": "sheet-2",
        "title": "Two",
        "futureSheet2": {"kept": true},
        "rootTopic": {
          "id": "sheet2-root",
          "title": "Root 2",
          "children": {
            "attached": [
              {"id": "sheet2-a", "title": "A", "futureSheet2Topic": 1},
              {"id": "sheet2-b", "title": "B"}
            ]
          }
        }
      }
    ])
}

fn topic_by_id<'a>(content: &'a Value, id: &str) -> Option<&'a Value> {
    fn visit<'a>(topic: &'a Value, id: &str) -> Option<&'a Value> {
        if topic.get("id").and_then(Value::as_str) == Some(id) {
            return Some(topic);
        }
        let children = topic.get("children")?.as_object()?;
        for branch in ["attached", "detached", "summary", "callout"] {
            if let Some(values) = children.get(branch).and_then(Value::as_array) {
                for child in values {
                    if let Some(found) = visit(child, id) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
    content
        .as_array()?
        .iter()
        .filter_map(|sheet| sheet.get("rootTopic"))
        .find_map(|root| visit(root, id))
}

fn object_by_id<'a>(values: &'a [Value], id: &str) -> Option<&'a Value> {
    values
        .iter()
        .find(|value| value.get("id").and_then(Value::as_str) == Some(id))
}

fn cleanup(path: &PathBuf) {
    let _ = fs::remove_file(path);
}
