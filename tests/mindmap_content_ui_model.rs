use std::fs;
use std::path::{Path, PathBuf};

#[path = "../src/mindmap_content_ui.rs"]
mod mindmap_content_ui;

use kite_core::mindmap_ffi::{
    MindmapAttachmentEditDto, MindmapFieldValueDto, MindmapImageEditDto, MindmapNoteEditDto,
    MindmapObjectFieldPatchDto, MindmapSheetEditDto, open_mindmap_document, read_mindmap_resource,
};
use mindmap_content_ui::{
    MindmapContentSnapshot, MindmapHrefTarget, attachment_add_edit, attachment_delete_edit,
    attachment_update_edit, classify_href, hyperlink_delete_edit, hyperlink_set_edit,
    image_delete_edit, image_set_edit, note_delete_edit, note_set_edit, plain_text_to_real_html,
    safe_attachment_temp_file_name,
};

const CONTENT: &str = r#"[{
  "id": "sheet-1",
  "title": "Sheet",
  "futureSheet": {"kept": true},
  "rootTopic": {
    "id": "root",
    "title": "Root",
    "futureRoot": true,
    "children": {
      "attached": [{
        "id": "topic",
        "title": "Topic",
        "futureTopic": {"kept": true},
        "notes": {
          "plain": {"content": "plain note", "futurePlain": "kept"},
          "realHTML": {"content": "<div>html note</div>", "futureHtml": 7},
          "futureNotes": {"kept": true}
        },
        "href": "https://example.com/topic",
        "image": {"src": "xap:resources/image.png", "futureImage": "kept"},
        "children": {
          "attached": [{
            "id": "attachment-1",
            "title": "Report",
            "href": "xap:resources/report.pdf",
            "futureAttachment": {"kept": true}
          }, {
            "id": "attachment-2",
            "title": "Site",
            "href": "https://example.com/site"
          }, {
            "id": "ordinary-child",
            "title": "Not an attachment"
          }, {
            "id": "container",
            "title": "Container",
            "children": {"attached": [{
              "id": "nested-href",
              "title": "Nested href",
              "href": "https://example.com/nested"
            }]}
          }]
        }
      }],
      "detached": [{
        "id": "detached",
        "title": "Detached",
        "notes": {"plain": {"content": "detached note"}}
      }]
    }
  }
}]"#;

fn patch_path(patch: &MindmapObjectFieldPatchDto) -> Vec<&str> {
    patch.path.iter().map(String::as_str).collect()
}

fn string_patch_value(patch: &MindmapObjectFieldPatchDto) -> Option<String> {
    match &patch.value {
        MindmapFieldValueDto::Set { value_json } => serde_json::from_str(value_json).ok(),
        MindmapFieldValueDto::Delete => None,
    }
}

#[test]
fn snapshot_projects_known_fields_and_preserves_source_json() {
    let before: serde_json::Value = serde_json::from_str(CONTENT).unwrap();
    let snapshot = MindmapContentSnapshot::from_content_json(CONTENT, 0, "topic").unwrap();
    let after: serde_json::Value = serde_json::from_str(CONTENT).unwrap();

    assert_eq!(before, after, "projection must not mutate source JSON");
    assert_eq!(snapshot.topic_id, "topic");
    assert_eq!(snapshot.plain_note.as_deref(), Some("plain note"));
    assert_eq!(
        snapshot.real_html_note.as_deref(),
        Some("<div>html note</div>")
    );
    assert_eq!(
        snapshot.hyperlink.as_deref(),
        Some("https://example.com/topic")
    );
    assert_eq!(
        snapshot.image_src.as_deref(),
        Some("xap:resources/image.png")
    );
    assert_eq!(snapshot.attachments.len(), 2);
    assert!(
        snapshot
            .attachments
            .iter()
            .all(|attachment| attachment.topic_id != "nested-href"),
        "only direct attached children are attachments"
    );
    assert_eq!(snapshot.attachments[0].topic_id, "attachment-1");
    assert_eq!(snapshot.attachments[0].title, "Report");
    assert_eq!(snapshot.attachments[0].href, "xap:resources/report.pdf");
    assert_eq!(snapshot.attachments[1].topic_id, "attachment-2");
}

#[test]
fn snapshot_finds_detached_topics_and_rejects_missing_targets() {
    let detached = MindmapContentSnapshot::from_content_json(CONTENT, 0, "detached").unwrap();
    assert_eq!(detached.plain_note.as_deref(), Some("detached note"));
    assert!(detached.real_html_note.is_none());
    assert!(detached.hyperlink.is_none());
    assert!(detached.image_src.is_none());
    assert!(detached.attachments.is_empty());

    assert!(
        MindmapContentSnapshot::from_content_json(CONTENT, 99, "topic").is_err(),
        "missing sheet must fail"
    );
    assert!(
        MindmapContentSnapshot::from_content_json(CONTENT, 0, "missing").is_err(),
        "missing topic must fail"
    );
    assert!(
        MindmapContentSnapshot::from_content_json("not-json", 0, "topic").is_err(),
        "invalid JSON must fail"
    );
}

#[test]
fn note_builders_emit_field_level_set_and_delete_patches() {
    let edit = note_set_edit("topic", Some("plain"), Some("<b>rich</b>"));
    let MindmapSheetEditDto::Note { topic_id, edit } = edit else {
        panic!("expected note edit");
    };
    assert_eq!(topic_id, "topic");
    let MindmapNoteEditDto::Set { fields } = edit else {
        panic!("expected note set");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(patch_path(&fields[0]), vec!["plain", "content"]);
    assert_eq!(string_patch_value(&fields[0]).as_deref(), Some("plain"));
    assert_eq!(patch_path(&fields[1]), vec!["realHTML", "content"]);
    assert_eq!(
        string_patch_value(&fields[1]).as_deref(),
        Some("<b>rich</b>")
    );

    let delete = note_delete_edit("topic");
    let MindmapSheetEditDto::Note { topic_id, edit } = delete else {
        panic!("expected note delete");
    };
    assert_eq!(topic_id, "topic");
    assert!(matches!(edit, MindmapNoteEditDto::Delete));
}

#[test]
fn text_to_real_html_escapes_markup_and_preserves_lines() {
    assert_eq!(
        plain_text_to_real_html("A < B & C > D\n\"quoted\" 'single'"),
        "A &lt; B &amp; C &gt; D<br>&quot;quoted&quot; &#39;single&#39;"
    );
}

#[test]
fn hyperlink_and_image_builders_emit_expected_payloads() {
    let link = hyperlink_set_edit("topic", "https://example.com/a");
    let MindmapSheetEditDto::Hyperlink { topic_id, href } = link else {
        panic!("expected hyperlink edit");
    };
    assert_eq!(topic_id, "topic");
    assert_eq!(href.as_deref(), Some("https://example.com/a"));

    let unlink = hyperlink_delete_edit("topic");
    let MindmapSheetEditDto::Hyperlink { topic_id, href } = unlink else {
        panic!("expected hyperlink delete");
    };
    assert_eq!(topic_id, "topic");
    assert!(href.is_none());

    let image = image_set_edit("topic", "xap:resources/new.png");
    let MindmapSheetEditDto::Image { topic_id, edit } = image else {
        panic!("expected image edit");
    };
    assert_eq!(topic_id, "topic");
    let MindmapImageEditDto::Set { fields } = edit else {
        panic!("expected image set");
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(patch_path(&fields[0]), vec!["src"]);
    assert_eq!(
        string_patch_value(&fields[0]).as_deref(),
        Some("xap:resources/new.png")
    );

    let image_delete = image_delete_edit("topic");
    let MindmapSheetEditDto::Image { topic_id, edit } = image_delete else {
        panic!("expected image delete");
    };
    assert_eq!(topic_id, "topic");
    assert!(matches!(edit, MindmapImageEditDto::Delete));
}

#[test]
fn attachment_builders_emit_add_update_and_delete_without_core_logic() {
    let add =
        attachment_add_edit("topic", "attachment-3", "Spec", "xap:resources/spec.pdf").unwrap();
    let MindmapSheetEditDto::Attachment { edit } = add else {
        panic!("expected attachment add");
    };
    let MindmapAttachmentEditDto::Add {
        parent_topic_id,
        topic_id,
        title,
        href,
        fields,
    } = edit
    else {
        panic!("expected attachment add payload");
    };
    assert_eq!(parent_topic_id, "topic");
    assert_eq!(topic_id, "attachment-3");
    assert_eq!(title, "Spec");
    assert_eq!(href, "xap:resources/spec.pdf");
    assert!(fields.is_empty());

    let update = attachment_update_edit(
        "attachment-3",
        Some("Renamed"),
        Some("https://example.com/renamed"),
    )
    .unwrap();
    let MindmapSheetEditDto::Attachment { edit } = update else {
        panic!("expected attachment update");
    };
    let MindmapAttachmentEditDto::Update {
        topic_id,
        title,
        href,
        fields,
    } = edit
    else {
        panic!("expected attachment update payload");
    };
    assert_eq!(topic_id, "attachment-3");
    assert_eq!(title.as_deref(), Some("Renamed"));
    assert_eq!(href.as_deref(), Some("https://example.com/renamed"));
    assert!(fields.is_empty());

    let delete = attachment_delete_edit("attachment-3");
    let MindmapSheetEditDto::Attachment { edit } = delete else {
        panic!("expected attachment delete");
    };
    assert!(matches!(
        edit,
        MindmapAttachmentEditDto::Delete { topic_id } if topic_id == "attachment-3"
    ));
}

#[test]
fn attachment_builders_reject_unsafe_hrefs_before_core_edit_creation() {
    for href in [
        "javascript:alert(1)",
        "../secret.pdf",
        r"..\secret.pdf",
        r"\\.\pipe\evil",
        r"\\?\C:\Windows\System32\evil.exe",
        "xap:resources/../secret.pdf",
    ] {
        assert!(
            attachment_add_edit("topic", "attachment-3", "Spec", href).is_err(),
            "add builder accepted unsafe href {href:?}"
        );
        assert!(
            attachment_update_edit("attachment-3", None, Some(href)).is_err(),
            "update builder accepted unsafe href {href:?}"
        );
    }

    assert!(attachment_update_edit("attachment-3", Some("Renamed"), None).is_ok());
}

#[test]
fn attachment_temp_filename_truncates_on_character_boundaries() {
    let long_title = format!("{}ab文😀{}", "汉".repeat(39), "尾".repeat(100));
    let name = safe_attachment_temp_file_name(&long_title, "xap:resources/report.txt").unwrap();
    assert_eq!(name.chars().count(), 124);
    assert!(name.ends_with(".txt"));
}
#[test]
fn href_classification_routes_system_local_and_core_resources() {
    for href in [
        "https://example.com/a?b=1",
        "http://example.com",
        "mailto:user@example.com",
    ] {
        assert!(
            matches!(classify_href(href).unwrap(), MindmapHrefTarget::SystemUrl(url) if url == href),
            "expected system URL for {href}"
        );
    }

    assert_eq!(
        classify_href(r"C:\docs\report.pdf").unwrap(),
        MindmapHrefTarget::LocalPath(PathBuf::from(r"C:\docs\report.pdf"))
    );
    assert_eq!(
        classify_href("reports/report.pdf").unwrap(),
        MindmapHrefTarget::LocalPath(PathBuf::from("reports/report.pdf"))
    );
    assert_eq!(
        classify_href("xap:resources/image.png").unwrap(),
        MindmapHrefTarget::CoreResource("image.png".to_string())
    );
}

#[test]
fn href_classification_rejects_empty_unsupported_and_traversal_paths() {
    for href in [
        "",
        "   ",
        "javascript:alert(1)",
        "data:text/html,hello",
        "file:///tmp/report.pdf",
        "../secret.pdf",
        r"..\secret.pdf",
        r"C:\docs\report.pdf:secret",
        r"\\server\share\secret.pdf",
        "xap:resources/../secret.pdf",
        "xap:resources/",
        "xap:resources\\image.png",
        "xap:other/image.png",
    ] {
        assert!(
            classify_href(href).is_err(),
            "expected rejection for {href:?}"
        );
    }
}

#[test]
fn attachment_temp_filename_is_single_component_and_preserves_only_safe_extension() {
    let name = safe_attachment_temp_file_name(
        "../../quarterly report",
        "https://example.com/files/payload.PDF?download=1",
    )
    .unwrap();
    assert_eq!(name, "quarterly report.PDF");
    assert_eq!(Path::new(&name).components().count(), 1);
    assert!(!name.contains('/'));
    assert!(!name.contains('\\'));

    assert_eq!(
        safe_attachment_temp_file_name("CON", "xap:resources/spec.txt").unwrap(),
        "_CON.txt"
    );
    assert_eq!(
        safe_attachment_temp_file_name("../../evil.exe", "https://example.com/report.pdf?x=1")
            .unwrap(),
        "evil.pdf"
    );
    assert_eq!(
        safe_attachment_temp_file_name("", "xap:resources/report.pdf").unwrap(),
        "attachment.pdf"
    );
    assert_eq!(
        safe_attachment_temp_file_name("notes.txt", "mailto:user@example.com").unwrap(),
        "notes.txt"
    );
    assert!(
        safe_attachment_temp_file_name("report", "xap:resources/../secret.pdf").is_err(),
        "dangerous hrefs must not produce temp filenames"
    );
}

#[test]
fn core_resource_reader_checks_source_paths_and_missing_entries() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/mindmap/xmind-advanced-objects.xmind");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "kite-content-resource-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("advanced.xmind");
    fs::copy(&fixture, &path).unwrap();

    let document = open_mindmap_document(path.to_string_lossy().into_owned()).unwrap();
    let snapshot = MindmapContentSnapshot::from_content_json(
        &document.content_json,
        0,
        "b0d151f3-52c2-4b62-8fed-6475fe0220db",
    )
    .unwrap();
    let href = snapshot.image_src.expect("fixture image resource");

    let bytes = read_mindmap_resource(
        path.to_string_lossy().into_owned(),
        document.source_sha256.clone(),
        href.clone(),
    )
    .unwrap()
    .expect("fixture resource bytes");
    assert!(!bytes.is_empty());

    assert!(
        read_mindmap_resource(
            path.to_string_lossy().into_owned(),
            "wrong-source".to_string(),
            href.clone(),
        )
        .is_err(),
        "source hash mismatch must fail"
    );
    assert!(
        read_mindmap_resource(
            path.to_string_lossy().into_owned(),
            document.source_sha256.clone(),
            "xap:resources/../content.json".to_string(),
        )
        .is_err(),
        "path traversal must fail"
    );
    assert_eq!(
        read_mindmap_resource(
            path.to_string_lossy().into_owned(),
            document.source_sha256,
            "xap:resources/missing-entry.bin".to_string(),
        )
        .unwrap(),
        None
    );

    let _ = fs::remove_dir_all(directory);
}
