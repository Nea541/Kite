use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kite_core::mindmap::path_identity::paths_refer_to_same_file;
use kite_core::mindmap::{
    LegacyXmindError, LegacyXmindPackage, MindmapCommand, MindmapDocument, MindmapDocumentError,
    MindmapScene, MindmapSession, MindmapSessionError, SceneLayoutOptions, XmindError,
    XmindPackage, read_entries, read_entries_with_limits,
};
use kite_core::mindmap_ffi::{
    MindmapConnectorKindDto, MindmapGraphStructureDto, build_mindmap_scene,
    build_mindmap_scene_from_content, open_mindmap_core_document,
    read_mindmap_document_style_from_content, read_mindmap_recovery_journal, search_mindmap_topics,
    write_mindmap_recovery_journal, write_mindmap_recovery_journal_with_limit,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const ZEN_FIXTURE: &str = "tests/fixtures/mindmap/xmind-zen-multisheet.xmind";
const ZEN_SHA256: &str = "839c9a3caa8e3e4ff6a21ea3fc334d0ff4bfb85a89ce9a8ce56999bcb6fbf8b0";
const LEGACY_FIXTURE: &str = "tests/fixtures/mindmap/xmind-8-legacy.xmind";
const LEGACY_SHA256: &str = "62d335c19a5b363f827fbaccbb1b7804484673ef64907c7fcb45a00bce09b856";

static NEXT_PATH: AtomicU64 = AtomicU64::new(1);

#[test]
fn real_multisheet_modern_xmind_parses_typed_raw_and_theme_data() {
    let path = fixture_path(ZEN_FIXTURE);
    assert_eq!(sha256_file(&path), ZEN_SHA256);
    let package = XmindPackage::open(&path).expect("open real XMind Zen fixture");
    assert_eq!(package.summary().sheet_count, 2);
    assert_eq!(package.summary().entry_count, 11);

    let document = MindmapDocument::from_content_value(package.content()).unwrap();
    assert_eq!(document.sheets.len(), 2);
    assert_eq!(document.topic_count(), 27);
    assert_eq!(document.sheets[0].title, "Map 1");
    assert_eq!(document.sheets[1].title, "Map 2");
    assert!(document.sheets[0].opaque_fields.contains_key("theme"));
    assert!(document.sheets[0].opaque_fields.contains_key("style"));
    assert!(document.sheets[1].opaque_fields.contains_key("settings"));
    let theme = document.sheets[0].opaque_fields["theme"]
        .as_object()
        .expect("sheet theme object");
    assert!(theme["centralTopic"]["styleId"].is_string());
    assert!(theme.keys().any(|key| key == "importantTopic"));
    assert!(
        package
            .entry_bytes("content.xml")
            .unwrap()
            .is_some_and(|bytes| !bytes.is_empty())
    );
}

#[test]
fn real_multisheet_fixture_is_byte_identical_and_edit_isolation_holds() {
    let path = fixture_path(ZEN_FIXTURE);
    let original = fs::read(&path).unwrap();
    let original_entries = read_zip_entries(&original);

    let mut unmodified = XmindPackage::open(&path).unwrap();
    let no_op_path = test_path("real-noop");
    let report = unmodified.save_as(&no_op_path).unwrap();
    assert!(report.byte_identical);
    assert_eq!(fs::read(&no_op_path).unwrap(), original);

    let mut edited = XmindPackage::open(&path).unwrap();
    let sheet_one = edited.content()[0].clone();
    let sheet_two = edited.content()[1].clone();
    edited
        .edit_content_json(|content| {
            content[0]["rootTopic"]["title"] = json!("Edited map 1");
            Ok(())
        })
        .unwrap();
    let edited_path = test_path("real-edited");
    let report = edited.save_as(&edited_path).unwrap();
    assert_eq!(report.rewritten_entries, vec!["content.json".to_string()]);

    let saved = fs::read(&edited_path).unwrap();
    let saved_entries = read_zip_entries(&saved);
    for name in original_entries
        .keys()
        .filter(|name| name.as_str() != "content.json")
    {
        assert_eq!(
            original_entries.get(name),
            saved_entries.get(name),
            "{name}"
        );
    }
    let saved_package = XmindPackage::open(&edited_path).unwrap();
    assert_eq!(
        saved_package.content()[0]["rootTopic"]["title"],
        "Edited map 1"
    );
    assert_eq!(saved_package.content()[1], sheet_two);
    assert_eq!(
        saved_package.content()[0]["theme"],
        sheet_one["theme"],
        "sheet-level theme data must remain unchanged"
    );
    assert_eq!(saved_package.content()[0]["style"], sheet_one["style"]);

    let _ = fs::remove_file(no_op_path);
    let _ = fs::remove_file(edited_path);
}

#[test]
fn save_failure_does_not_replace_or_mutate_the_source() {
    let path = test_path("save-failure-source");
    fs::write(&path, synthetic_package()).unwrap();
    let before = fs::read(&path).unwrap();
    let mut session = MindmapSession::open(&path).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "Unsaved".to_owned(),
        })
        .unwrap();
    let missing_parent = std::env::temp_dir().join(format!(
        "kite-missing-parent-{}-{}",
        std::process::id(),
        NEXT_PATH.fetch_add(1, Ordering::Relaxed)
    ));
    let error = session
        .save_as(&missing_parent.join("out.xmind"))
        .expect_err("missing parent must fail");
    assert!(matches!(
        error,
        MindmapSessionError::Package(XmindError::Io(_) | XmindError::Save(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(session.package().is_dirty());
    let _ = fs::remove_file(path);
}

#[test]
fn recovery_and_save_reject_source_identity_aliases() {
    let dir = test_dir("path-identity");
    let source = dir.join("source.xmind");
    fs::write(&source, synthetic_package()).unwrap();
    let before = fs::read(&source).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();

    assert!(matches!(
        session.set_recovery_path(Some(source.clone())),
        Err(MindmapSessionError::UnsafePath { .. })
    ));
    assert!(matches!(
        session.write_recovery(&source),
        Err(MindmapSessionError::UnsafePath { .. })
    ));
    assert_eq!(fs::read(&source).unwrap(), before);

    #[cfg(unix)]
    {
        let symlink = dir.join("source-symlink.xmind");
        std::os::unix::fs::symlink(&source, &symlink).unwrap();
        assert!(matches!(
            session.set_recovery_path(Some(symlink)),
            Err(MindmapSessionError::UnsafePath { .. })
        ));

        let hardlink = dir.join("source-hardlink.xmind");
        fs::hard_link(&source, &hardlink).unwrap();
        assert!(matches!(
            session.set_recovery_path(Some(hardlink)),
            Err(MindmapSessionError::UnsafePath { .. })
        ));
    }

    let journal = dir.join("unsaved.recovery.json");
    session.set_recovery_path(Some(journal.clone())).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "Unsaved".to_owned(),
        })
        .unwrap();
    assert!(matches!(
        session.save_as(&journal),
        Err(MindmapSessionError::UnsafePath { .. })
    ));
    assert_eq!(fs::read(&source).unwrap(), before);

    #[cfg(unix)]
    {
        fs::remove_file(&journal).unwrap();
        std::os::unix::fs::symlink(&source, &journal).unwrap();
        assert!(matches!(
            session.save(),
            Err(MindmapSessionError::UnsafePath { .. })
        ));
        assert_eq!(fs::read(&source).unwrap(), before);
    }

    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn ffi_recovery_journal_rejects_source_or_alias_path() {
    let dir = test_dir("ffi-path-identity");
    let source = dir.join("source.xmind");
    let original = synthetic_package();
    fs::write(&source, &original).unwrap();
    let package = XmindPackage::open(&source).unwrap();
    let content = serde_json::to_string(package.content()).unwrap();
    let symlink = dir.join("source-symlink.xmind");
    std::os::unix::fs::symlink(&source, &symlink).unwrap();

    for candidate in [&source, &symlink] {
        assert!(
            write_mindmap_recovery_journal(
                source.to_string_lossy().into_owned(),
                package.source_sha256().to_owned(),
                content.clone(),
                candidate.to_string_lossy().into_owned(),
            )
            .is_err()
        );
        assert_eq!(fs::read(&source).unwrap(), original);
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn recovery_transactions_roll_back_on_journal_failure() {
    let dir = test_dir("recovery-rollback");
    let source = dir.join("source.xmind");
    let bad_journal = dir.join("journal-directory");
    fs::write(&source, synthetic_package()).unwrap();
    fs::create_dir(&bad_journal).unwrap();

    let original = XmindPackage::open(&source).unwrap().content().clone();
    let mut session = MindmapSession::open(&source).unwrap();
    session
        .set_recovery_path(Some(bad_journal.clone()))
        .unwrap();
    assert!(
        session
            .execute(MindmapCommand::RenameTopic {
                sheet_index: 0,
                topic_id: "a".to_owned(),
                title: "Should rollback".to_owned(),
            })
            .is_err()
    );
    assert_eq!(session.package().content(), &original);
    assert_eq!(session.undo_depth(), 0);
    assert_eq!(session.redo_depth(), 0);

    session.set_recovery_path(None).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "Committed".to_owned(),
        })
        .unwrap();
    session
        .set_recovery_path(Some(bad_journal.clone()))
        .unwrap();
    assert!(session.undo().is_err());
    assert_eq!(session.undo_depth(), 1);
    assert_eq!(session.redo_depth(), 0);
    assert_eq!(
        session.document().unwrap().topic(0, "a").unwrap().title,
        "Committed"
    );

    session.set_recovery_path(None).unwrap();
    session.undo().unwrap();
    session
        .set_recovery_path(Some(bad_journal.clone()))
        .unwrap();
    assert!(session.redo().is_err());
    assert_eq!(session.undo_depth(), 0);
    assert_eq!(session.redo_depth(), 1);
    assert_eq!(
        session.document().unwrap().topic(0, "a").unwrap().title,
        "A"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn successful_save_reports_recovery_cleanup_warning() {
    let dir = test_dir("recovery-cleanup-warning");
    let source = dir.join("source.xmind");
    let journal = dir.join("source.recovery.json");
    fs::write(&source, synthetic_package()).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    session.set_recovery_path(Some(journal.clone())).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "Saved despite warning".to_owned(),
        })
        .unwrap();
    fs::remove_file(&journal).unwrap();
    fs::create_dir(&journal).unwrap();

    let report = session.save().unwrap();
    assert!(!report.warnings.is_empty());
    let reopened = XmindPackage::open(&source).unwrap();
    assert_eq!(
        reopened.content()[0]["rootTopic"]["children"]["attached"][0]["title"],
        "Saved despite warning"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn detached_topics_are_command_targets_and_duplicate_ids_are_validated() {
    let dir = test_dir("detached-commands");
    let source = dir.join("source.xmind");
    fs::write(&source, synthetic_detached_package()).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "hidden".to_owned(),
            title: "Renamed hidden".to_owned(),
        })
        .unwrap();
    session
        .execute(MindmapCommand::AddChild {
            sheet_index: 0,
            parent_id: "hidden".to_owned(),
            topic_id: "hidden-child".to_owned(),
            title: "Child".to_owned(),
        })
        .unwrap();
    assert_eq!(
        session
            .document()
            .unwrap()
            .topic(0, "hidden-child")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("hidden")
    );

    let before = session.package().content().clone();
    let before_undo = session.undo_depth();
    assert!(
        session
            .execute(MindmapCommand::AddChild {
                sheet_index: 0,
                parent_id: "root".to_owned(),
                topic_id: "hidden".to_owned(),
                title: "Duplicate".to_owned(),
            })
            .is_err()
    );
    assert_eq!(session.package().content(), &before);
    assert_eq!(session.undo_depth(), before_undo);

    session
        .execute(MindmapCommand::DeleteTopic {
            sheet_index: 0,
            topic_id: "hidden".to_owned(),
        })
        .unwrap();
    assert!(session.document().unwrap().topic(0, "hidden").is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn post_command_validation_rejects_duplicate_and_malformed_detached_trees() {
    let dir = test_dir("post-command-validation");
    let source = dir.join("source.xmind");
    let duplicate_content = json!([{
        "id": "sheet",
        "title": "duplicate",
        "rootTopic": {
            "id": "root",
            "title": "Root",
            "children": {
                "attached": [],
                "detached": [{"id": "dup", "title": "One"}, {"id": "dup", "title": "Two"}]
            }
        }
    }]);
    fs::write(&source, zip_content(duplicate_content)).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    let before = session.package().content().clone();
    assert!(matches!(
        session.execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "root".to_owned(),
            title: "Changed".to_owned(),
        }),
        Err(MindmapSessionError::Document(
            MindmapDocumentError::DuplicateTopicId { .. }
        ))
    ));
    assert_eq!(session.package().content(), &before);
    assert_eq!(session.undo_depth(), 0);

    let bad_topic = json!({
        "id": "root",
        "title": "Root",
        "children": {"attached": {"bad": true}}
    });
    fs::write(
        &source,
        zip_content(json!([{"id": "sheet", "title": "malformed", "rootTopic": bad_topic}])),
    )
    .unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    assert!(matches!(
        session.execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "root".to_owned(),
            title: "Changed".to_owned(),
        }),
        Err(MindmapSessionError::Document(
            MindmapDocumentError::InvalidChildren { .. }
        ))
    ));
    assert_eq!(session.undo_depth(), 0);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn recovery_rejects_source_changed_after_journal_write() {
    let dir = test_dir("recovery-external");
    let source = dir.join("source.xmind");
    let journal = dir.join("source.recovery.json");
    fs::write(&source, synthetic_package()).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    session.set_recovery_path(Some(journal.clone())).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "Recover me".to_owned(),
        })
        .unwrap();
    fs::write(&source, b"changed outside Kite").unwrap();
    assert!(matches!(
        MindmapSession::recover(&journal),
        Err(MindmapSessionError::RecoverySourceModified)
    ));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn recovery_journal_write_is_bounded_before_atomic_write() {
    let dir = test_dir("recovery-write-limit");
    let source = dir.join("source.xmind");
    let journal = dir.join("source.recovery.json");
    fs::write(&source, synthetic_package()).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "A long enough recovery title to exceed a tiny journal budget".to_owned(),
        })
        .unwrap();
    fs::write(&journal, b"sentinel").unwrap();
    assert!(matches!(
        session.write_recovery_with_limit(&journal, 32),
        Err(MindmapSessionError::RecoveryJournalTooLarge { .. })
    ));
    assert_eq!(fs::read(&journal).unwrap(), b"sentinel");

    let package = XmindPackage::open(&source).unwrap();
    let content_json = serde_json::to_string(session.package().content()).unwrap();
    let error = write_mindmap_recovery_journal_with_limit(
        source.to_string_lossy().into_owned(),
        package.source_sha256().to_owned(),
        content_json,
        journal.to_string_lossy().into_owned(),
        32,
    )
    .expect_err("FFI recovery journal must enforce write-side limit");
    assert!(error.to_string().contains("恢复日志超过"));
    assert_eq!(fs::read(&journal).unwrap(), b"sentinel");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn recovery_journal_read_is_bounded() {
    let dir = test_dir("recovery-read-limit");
    let source = dir.join("source.xmind");
    let journal = dir.join("source.recovery.json");
    fs::write(&source, synthetic_package()).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    session.set_recovery_path(Some(journal.clone())).unwrap();
    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "a".to_owned(),
            title: "Recovery".to_owned(),
        })
        .unwrap();
    assert!(matches!(
        MindmapSession::recover_with_limit(&journal, 8),
        Err(MindmapSessionError::RecoveryJournalTooLarge { .. })
    ));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn typed_ffi_recovery_journal_round_trips_without_touching_source() {
    let dir = test_dir("ffi-recovery");
    let source = dir.join("source.xmind");
    let journal = dir.join("source.recovery.json");
    let original = synthetic_package();
    fs::write(&source, &original).unwrap();
    let package = XmindPackage::open(&source).unwrap();
    let source_sha256 = package.source_sha256().to_owned();
    let mut content = package.content().clone();
    content[0]["rootTopic"]["title"] = json!("Recovery draft");

    let written = write_mindmap_recovery_journal(
        source.to_string_lossy().into_owned(),
        source_sha256.clone(),
        serde_json::to_string(&content).unwrap(),
        journal.to_string_lossy().into_owned(),
    )
    .unwrap();
    assert!(written.has_unsaved_changes);
    assert_eq!(written.source_sha256, source_sha256);
    assert_eq!(fs::read(&source).unwrap(), original);

    let recovered = read_mindmap_recovery_journal(journal.to_string_lossy().into_owned()).unwrap();
    assert!(recovered.has_unsaved_changes);
    assert!(
        paths_refer_to_same_file(Path::new(&recovered.source_path), &source).unwrap(),
        "recovery source path must identify the original package across Windows verbatim prefixes"
    );
    let recovered_content: Value = serde_json::from_str(&recovered.content_json).unwrap();
    assert_eq!(recovered_content[0]["rootTopic"]["title"], "Recovery draft");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn corruption_and_legacy_detection_fail_closed() {
    assert!(matches!(
        XmindPackage::from_bytes(b"not a zip".to_vec()),
        Err(XmindError::Zip(_))
    ));
    let malformed_json = zip_bytes(&[("content.json", b"not json".as_slice())]);
    assert!(matches!(
        XmindPackage::from_bytes(malformed_json),
        Err(XmindError::Json(_))
    ));
    let duplicate = json!([{
        "id": "sheet",
        "title": "duplicate",
        "rootTopic": {
            "id": "same",
            "title": "root",
            "children": {"attached": [{"id": "same", "title": "child"}]}
        }
    }]);
    assert!(MindmapDocument::from_content_value(&duplicate).is_err());
    let legacy = zip_bytes(&[("content.xml", b"<xmap-content/>".as_slice())]);
    assert!(matches!(
        XmindPackage::from_bytes(legacy),
        Err(XmindError::LegacyContentXml)
    ));
}

#[test]
fn real_xmind_8_migrates_to_a_reopenable_modern_package() {
    let path = fixture_path(LEGACY_FIXTURE);
    assert_eq!(sha256_file(&path), LEGACY_SHA256);
    let legacy = LegacyXmindPackage::open(&path).unwrap();
    assert_eq!(legacy.sheets.len(), 2);
    assert_eq!(legacy.topic_count(), 41);
    let entries = read_entries(&path).unwrap();
    let migration = legacy.migrate(&entries).unwrap();
    let warning_codes = migration
        .warnings
        .iter()
        .map(|warning| warning.code.as_str())
        .collect::<BTreeSet<_>>();
    for code in [
        "DROPPED_ENTRY",
        "LEGACY_LABELS",
        "LEGACY_RICH_TEXT_NOTES",
        "LEGACY_DETACHED_GROUPS",
        "LEGACY_MARKERS",
        "LEGACY_RELATIONSHIPS",
        "LEGACY_SUMMARIES",
        "LEGACY_EXTENSIONS",
    ] {
        assert!(warning_codes.contains(code), "missing warning code {code}");
    }
    let dropped_names = migration
        .warnings
        .iter()
        .filter(|warning| warning.code == "DROPPED_ENTRY")
        .flat_map(|warning| warning.entries.iter().cloned())
        .collect::<BTreeSet<_>>();
    for name in [
        "styles.xml",
        "comments.xml",
        "attachments/5mfgt4esig6h76mf72a10ctblj.png",
        "attachments/6qbfalssbrcb48143gd7uf2614.txt",
        "Thumbnails/thumbnail.png",
    ] {
        assert!(dropped_names.contains(name), "missing dropped entry {name}");
    }
    let modern = XmindPackage::from_bytes(migration.bytes).unwrap();
    let document = MindmapDocument::from_content_value(modern.content()).unwrap();
    assert_eq!(document.sheets.len(), 2);
    assert_eq!(document.topic_count(), 41);
}

#[test]
fn typed_ffi_exposes_document_search_and_scene_contract() {
    let path = fixture_path(ZEN_FIXTURE);
    let document = open_mindmap_core_document(path.to_string_lossy().into_owned()).unwrap();
    assert_eq!(document.sheet_count, 2);
    assert_eq!(document.topic_count, 27);
    assert_eq!(document.sheets[0].title, "Map 1");

    let search = search_mindmap_topics(
        path.to_string_lossy().into_owned(),
        "Main Topic 1".to_string(),
        10,
    )
    .unwrap();
    assert_eq!(search.len(), 1);
    assert_eq!(search[0].sheet_index, 1);

    let scene = build_mindmap_scene(
        path.to_string_lossy().into_owned(),
        0,
        Vec::new(),
        MindmapGraphStructureDto::LogicRight,
        MindmapConnectorKindDto::Curved,
        1.0,
    )
    .unwrap();
    assert_eq!(scene.schema_version, 1);
    assert_eq!(scene.node_count, 24);
    assert_eq!(scene.edge_count, 22);
    let decoded: Value = serde_json::from_str(&scene.scene_json).unwrap();
    assert_eq!(decoded["schemaVersion"], 1);
    let nodes = decoded["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 24);
    assert_eq!(decoded["sheetId"], "1fb9723a328b06763d296b8fee");
    for node in nodes {
        assert!(node.get("id").is_some());
        assert!(node.get("rect").is_some());
        assert!(
            node.get("title").is_none()
                && node.get("style").is_none()
                && node.get("markers").is_none()
                && node.get("hasNotes").is_none(),
            "layout wire must not ship topic metadata to native canvases"
        );
    }
}

#[test]
fn in_memory_scene_builder_preserves_sheets_detached_roots_collapse_and_anchors() {
    let content = json!([
        {
            "id": "sheet-a",
            "title": "Sheet A",
            "rootTopic": {
                "id": "root-a",
                "title": "Root A",
                "structureClass": "org.xmind.ui.logic.right",
                "style": {
                    "properties": {
                        "line-class": "org.xmind.branchConnection.elbow",
                        "line-width": "2pt"
                    }
                },
                "children": {
                    "attached": [{"id": "attached-a", "title": "Attached A"}],
                    "detached": [{
                        "id": "detached-a",
                        "title": "Detached A",
                        "position": {"x": 320.0, "y": 260.0},
                        "children": {
                            "attached": [{"id": "detached-child-a", "title": "Detached Child A"}]
                        }
                    }]
                }
            }
        },
        {
            "id": "sheet-b",
            "title": "Sheet B",
            "rootTopic": {
                "id": "root-b",
                "title": "Root B",
                "children": {
                    "attached": [{"id": "attached-b", "title": "Attached B"}]
                }
            }
        }
    ])
    .to_string();

    let scene = build_mindmap_scene_from_content(
        content.clone(),
        0,
        Vec::new(),
        MindmapGraphStructureDto::LogicRight,
        MindmapConnectorKindDto::Curved,
        1.0,
    )
    .expect("build sheet A scene from in-memory content");
    assert_eq!(scene.sheet_index, 0);
    assert_eq!(scene.sheet_id, "sheet-a");
    assert_eq!(scene.node_count, 4);
    assert_eq!(scene.edge_count, 2);
    let style = read_mindmap_document_style_from_content(content.clone(), 0)
        .expect("read graph style from the same in-memory content");
    assert_eq!(style.structure, MindmapGraphStructureDto::LogicRight);
    assert_eq!(style.connector_kind, MindmapConnectorKindDto::Elbow);
    assert_eq!(style.connector_width.as_deref(), Some("2pt"));

    let decoded: Value = serde_json::from_str(&scene.scene_json).unwrap();
    let nodes = decoded["nodes"].as_array().unwrap();
    let detached = nodes
        .iter()
        .find(|node| node["id"] == "detached-a")
        .expect("detached root must be projected");
    assert_eq!(detached["detached"], true);
    assert!(
        nodes
            .iter()
            .any(|node| node["id"] == "detached-child-a" && node["detached"] == false),
        "attached children of a detached root must remain visible"
    );

    let edges = decoded["edges"].as_array().unwrap();
    assert!(
        edges
            .iter()
            .any(|edge| edge["parentId"] == "detached-a" && edge["childId"] == "detached-child-a")
    );
    let attached_edge = edges
        .iter()
        .find(|edge| edge["parentId"] == "root-a" && edge["childId"] == "attached-a")
        .expect("attached edge anchor");
    let root = nodes.iter().find(|node| node["id"] == "root-a").unwrap();
    let child = nodes
        .iter()
        .find(|node| node["id"] == "attached-a")
        .unwrap();
    let root_right = root["rect"]["x"].as_f64().unwrap() + root["rect"]["width"].as_f64().unwrap();
    let root_mid_y =
        root["rect"]["y"].as_f64().unwrap() + root["rect"]["height"].as_f64().unwrap() / 2.0;
    assert!((attached_edge["start"]["x"].as_f64().unwrap() - root_right).abs() < 0.001);
    assert!((attached_edge["start"]["y"].as_f64().unwrap() - root_mid_y).abs() < 0.001);
    assert!(
        (attached_edge["end"]["x"].as_f64().unwrap() - child["rect"]["x"].as_f64().unwrap()).abs()
            < 0.001
    );

    let collapsed = build_mindmap_scene_from_content(
        content.clone(),
        1,
        vec!["root-b".to_string()],
        MindmapGraphStructureDto::LogicRight,
        MindmapConnectorKindDto::Curved,
        1.0,
    )
    .expect("build collapsed sheet B scene");
    assert_eq!(collapsed.sheet_index, 1);
    assert_eq!(collapsed.sheet_id, "sheet-b");
    assert_eq!(collapsed.node_count, 1);
    assert_eq!(collapsed.edge_count, 0);

    let invalid = json!([{
        "id": "sheet-invalid",
        "title": "Invalid",
        "rootTopic": {
            "id": "root-invalid",
            "title": "Root",
            "children": {"detached": [{"id": "dup", "title": "One"}, {"id": "dup", "title": "Two"}]}
        }
    }])
    .to_string();
    assert!(
        build_mindmap_scene_from_content(
            invalid,
            0,
            Vec::new(),
            MindmapGraphStructureDto::LogicRight,
            MindmapConnectorKindDto::Curved,
            1.0,
        )
        .is_err(),
        "in-memory scene construction must use Core document validation"
    );
}

#[test]
fn dirty_scene_preserves_detached_layout_ids_and_anchors_across_history_and_reopen() {
    let dir = test_dir("dirty-detached-scene");
    let source = dir.join("dirty-detached.xmind");
    let content = json!([
        {
            "id": "sheet-a",
            "title": "Sheet A",
            "rootTopic": {
                "id": "root-a",
                "title": "Root A",
                "children": {
                    "attached": [{"id": "attached-a", "title": "Attached A"}],
                    "detached": [{
                        "id": "detached-a",
                        "title": "Detached A",
                        "position": {"x": 320.0, "y": 260.0},
                        "children": {
                            "attached": [{"id": "detached-child-a", "title": "Child A"}]
                        }
                    }]
                }
            }
        },
        {
            "id": "sheet-b",
            "title": "Sheet B",
            "rootTopic": {"id": "root-b", "title": "Root B"}
        }
    ]);
    fs::write(&source, zip_content(content)).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    let baseline = scene_value(&session, 0);
    let detached_rect = scene_node(&baseline, "detached-a")["rect"].clone();
    let detached_edge = scene_edge(&baseline, "detached-a", "detached-child-a");

    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "root-a".to_owned(),
            title: "Root B".to_owned(),
        })
        .unwrap();
    let after_main_edit = scene_value(&session, 0);
    assert_eq!(
        scene_node(&after_main_edit, "detached-a")["rect"],
        detached_rect
    );
    assert_eq!(
        scene_edge(&after_main_edit, "detached-a", "detached-child-a"),
        detached_edge
    );
    assert_eq!(
        scene_node_ids(&after_main_edit),
        scene_node_ids(&baseline),
        "editing the attached tree must not change scene IDs or ordering"
    );

    let second_sheet = scene_value(&session, 1);
    assert_eq!(second_sheet["sheetId"], "sheet-b");
    assert_eq!(second_sheet["nodes"].as_array().unwrap().len(), 1);
    let after_sheet_round_trip = scene_value(&session, 0);
    assert_eq!(after_sheet_round_trip, after_main_edit);

    session
        .execute(MindmapCommand::RenameTopic {
            sheet_index: 0,
            topic_id: "detached-a".to_owned(),
            title: "Detached B".to_owned(),
        })
        .unwrap();
    let after_detached_rename = scene_value(&session, 0);
    session
        .execute(MindmapCommand::AddChild {
            sheet_index: 0,
            parent_id: "detached-a".to_owned(),
            topic_id: "detached-new".to_owned(),
            title: "New Child".to_owned(),
        })
        .unwrap();
    let edited = scene_value(&session, 0);
    assert_eq!(
        scene_node(&edited, "detached-new")["parentId"],
        "detached-a"
    );
    assert!(scene_node_ids(&edited).contains(&"detached-new".to_string()));
    let edited_rect = scene_node(&edited, "detached-a")["rect"].clone();
    let edited_edge = scene_edge(&edited, "detached-a", "detached-new");

    session.undo().unwrap();
    assert_eq!(scene_value(&session, 0), after_detached_rename);
    session.redo().unwrap();
    assert_eq!(scene_value(&session, 0), edited);

    session.save().unwrap();
    let reopened = MindmapSession::open(&source).unwrap();
    let reopened_scene = scene_value(&reopened, 0);
    assert_eq!(reopened_scene, edited);
    assert_eq!(
        scene_node(&reopened_scene, "detached-a")["rect"],
        edited_rect
    );
    assert_eq!(
        scene_edge(&reopened_scene, "detached-a", "detached-new"),
        edited_edge
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn scene_layout_search_and_hit_test_scale_to_5000_nodes() {
    for nodes in [500usize, 1_000, 5_000] {
        let content = wide_document(nodes);
        let started = Instant::now();
        let document = MindmapDocument::from_content_value(&content).unwrap();
        let parse_elapsed = started.elapsed();
        assert_eq!(document.topic_count(), nodes);

        let started = Instant::now();
        let search = document.search("Topic 4999", 10);
        let search_elapsed = started.elapsed();
        assert_eq!(search.len(), usize::from(nodes == 5_000));

        let started = Instant::now();
        let scene = MindmapScene::from_document(
            &document,
            0,
            &BTreeSet::new(),
            SceneLayoutOptions::default(),
        )
        .unwrap();
        let layout_elapsed = started.elapsed();
        assert_eq!(scene.nodes.len(), nodes);
        assert_eq!(scene.edges.len(), nodes - 1);

        let last = scene.nodes.last().unwrap();
        let hit = scene.hit_test(kite_core::mindmap::ScenePoint {
            x: last.rect.x + last.rect.width / 2.0,
            y: last.rect.y + last.rect.height / 2.0,
        });
        assert_eq!(hit.map(|node| node.id.as_str()), Some(last.id.as_str()));

        eprintln!(
            "mindmap-core-perf nodes={nodes} parse_ms={:.3} layout_ms={:.3} search_ms={:.3}",
            parse_elapsed.as_secs_f64() * 1_000.0,
            layout_elapsed.as_secs_f64() * 1_000.0,
            search_elapsed.as_secs_f64() * 1_000.0,
        );
        assert!(parse_elapsed + layout_elapsed < Duration::from_secs(10));
    }
}

#[test]
fn real_3019_topic_fixture_builds_scene_within_baseline() {
    let path = fixture_path("tests/fixtures/mindmap/kite-rust-gpui-capability.xmind");
    let started = Instant::now();
    let package = XmindPackage::open(&path).unwrap();
    let document = MindmapDocument::from_content_value(package.content()).unwrap();
    let parsed = started.elapsed();
    assert_eq!(document.topic_count(), 3_019);

    let started = Instant::now();
    let scene = MindmapScene::from_document(
        &document,
        0,
        &BTreeSet::new(),
        SceneLayoutOptions {
            structure: kite_core::mindmap::SceneStructure::LogicRight,
            connector: kite_core::mindmap::SceneConnectorKind::Curved,
            zoom: 1.0,
        },
    )
    .unwrap();
    let layout = started.elapsed();
    assert_eq!(scene.nodes.len(), 3_019);
    eprintln!(
        "mindmap-core-real-fixture nodes={} parse_ms={:.3} layout_ms={:.3}",
        scene.nodes.len(),
        parsed.as_secs_f64() * 1_000.0,
        layout.as_secs_f64() * 1_000.0,
    );
    assert!(parsed + layout < Duration::from_secs(10));
}

#[test]
fn raw_zip_reads_enforce_per_entry_and_aggregate_limits() {
    let package = XmindPackage::from_bytes(synthetic_package()).unwrap();
    assert!(matches!(
        package.entry_bytes_with_limits("resources/unknown.bin", 4, 1024),
        Err(XmindError::EntryTooLarge { .. })
    ));
    let total = package
        .entries()
        .iter()
        .map(|entry| entry.size)
        .sum::<u64>();
    assert!(matches!(
        package.entry_bytes_with_limits("content.json", 1024, total - 1),
        Err(XmindError::AggregateUncompressedTooLarge { .. })
    ));

    let legacy_path = fixture_path(LEGACY_FIXTURE);
    assert!(matches!(
        read_entries_with_limits(&legacy_path, 16, 1024 * 1024),
        Err(LegacyXmindError::EntryTooLarge { .. })
    ));
    assert!(matches!(
        read_entries_with_limits(&legacy_path, 1024 * 1024, 32),
        Err(LegacyXmindError::AggregateUncompressedTooLarge { .. })
    ));
}

#[test]
fn raw_zip_actual_bytes_defeat_inconsistent_central_directory_limits() {
    let content = json!([{
        "id": "sheet",
        "title": "Lie",
        "rootTopic": {"id": "root", "title": "Root"}
    }]);
    let content_bytes = serde_json::to_vec(&content).unwrap();
    let resource = b"0123456789";
    let mut modern = zip_bytes_stored(&[
        ("content.json", content_bytes.as_slice()),
        ("resources/unknown.bin", resource.as_slice()),
    ]);
    patch_central_uncompressed_size(&mut modern, "resources/unknown.bin", 0);
    let package = XmindPackage::from_bytes(modern).unwrap();
    assert_eq!(
        package
            .entries()
            .iter()
            .find(|entry| entry.name == "resources/unknown.bin")
            .unwrap()
            .size,
        0
    );
    assert!(matches!(
        package.entry_bytes_with_limits("resources/unknown.bin", 4, 1024),
        Err(XmindError::EntryTooLarge { .. })
    ));

    let mut aggregate_lie = zip_bytes_stored(&[
        ("content.json", content_bytes.as_slice()),
        ("resources/unknown.bin", resource.as_slice()),
    ]);
    patch_central_uncompressed_size(&mut aggregate_lie, "content.json", 0);
    patch_central_uncompressed_size(&mut aggregate_lie, "resources/unknown.bin", 0);
    let package = XmindPackage::from_bytes(aggregate_lie).unwrap();
    assert!(matches!(
        package.entry_bytes_with_limits("content.json", 1_000_000, 10),
        Err(XmindError::AggregateUncompressedTooLarge { .. })
    ));

    let dir = test_dir("legacy-zip-size-lie");
    let legacy = dir.join("legacy.xmind");
    let mut legacy_bytes = zip_bytes_stored(&[
        (
            "content.xml",
            br#"<xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet id="s"><topic id="r"><title>R</title></topic></sheet></xmap-content>"#.as_slice(),
        ),
        ("styles.xml", b"0123456789".as_slice()),
    ]);
    patch_central_uncompressed_size(&mut legacy_bytes, "content.xml", 0);
    patch_central_uncompressed_size(&mut legacy_bytes, "styles.xml", 0);
    fs::write(&legacy, legacy_bytes).unwrap();
    assert!(matches!(
        read_entries_with_limits(&legacy, 1_000_000, 10),
        Err(LegacyXmindError::AggregateUncompressedTooLarge { .. })
    ));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn legacy_migration_does_not_accept_duplicate_or_missing_identities() {
    let duplicate_sheet = br#"<xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet id="same"><topic id="r1"><title>R1</title></topic></sheet><sheet id="same"><topic id="r2"><title>R2</title></topic></sheet></xmap-content>"#;
    assert!(matches!(
        LegacyXmindPackage::from_bytes(zip_bytes(&[("content.xml", duplicate_sheet.as_slice())])),
        Err(LegacyXmindError::DuplicateSheetId { .. })
    ));

    let missing_sheet = br#"<xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet><topic id="r"><title>R</title></topic></sheet></xmap-content>"#;
    assert!(matches!(
        LegacyXmindPackage::from_bytes(zip_bytes(&[("content.xml", missing_sheet.as_slice())])),
        Err(LegacyXmindError::MissingSheetId)
    ));

    let duplicate_topic = br#"<xmap-content xmlns="urn:xmind:xmap:xmlns:content:2.0"><sheet id="s"><topic id="same"><title>R</title><children><topics type="attached"><topic id="same"><title>C</title></topic></topics></children></topic></sheet></xmap-content>"#;
    assert!(matches!(
        LegacyXmindPackage::from_bytes(zip_bytes(&[("content.xml", duplicate_topic.as_slice())])),
        Err(LegacyXmindError::DuplicateTopicId { .. })
    ));

    let valid = LegacyXmindPackage::open(&fixture_path(LEGACY_FIXTURE)).unwrap();
    let mut invalid = valid.clone();
    invalid.sheets[1].id = invalid.sheets[0].id.clone();
    let entries = read_entries(&fixture_path(LEGACY_FIXTURE)).unwrap();
    assert!(matches!(
        invalid.migrate(&entries),
        Err(LegacyXmindError::InvalidMigration(_))
    ));
}

#[test]
fn legacy_migration_never_overwrites_the_source_path() {
    let dir = test_dir("legacy-path-identity");
    let source = dir.join("legacy.xmind");
    fs::copy(fixture_path(LEGACY_FIXTURE), &source).unwrap();
    let before = fs::read(&source).unwrap();
    let legacy = LegacyXmindPackage::open(&source).unwrap();
    let entries = read_entries(&source).unwrap();
    assert!(matches!(
        legacy.migrate_to_path(&entries, &source),
        Err(LegacyXmindError::UnsafeOutputPath(_))
    ));
    assert_eq!(fs::read(&source).unwrap(), before);

    #[cfg(unix)]
    {
        let symlink = dir.join("legacy-symlink.xmind");
        std::os::unix::fs::symlink(&source, &symlink).unwrap();
        assert!(matches!(
            legacy.migrate_to_path(&entries, &symlink),
            Err(LegacyXmindError::UnsafeOutputPath(_))
        ));
        let hardlink = dir.join("legacy-hardlink.xmind");
        fs::hard_link(&source, &hardlink).unwrap();
        assert!(matches!(
            legacy.migrate_to_path(&entries, &hardlink),
            Err(LegacyXmindError::UnsafeOutputPath(_))
        ));
    }
    assert_eq!(fs::read(&source).unwrap(), before);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn search_ties_preserve_document_preorder_across_sheets() {
    let content = json!([
        {
            "id": "sheet-a",
            "title": "A",
            "rootTopic": {
                "id": "a-root",
                "title": "Root A",
                "children": {"attached": [{
                    "id": "a-parent",
                    "title": "Parent",
                    "children": {"attached": [{"id": "a-match", "title": "Match"}]}
                }]}
            }
        },
        {
            "id": "sheet-b",
            "title": "B",
            "rootTopic": {"id": "b-root", "title": "Match"}
        }
    ]);
    let document = MindmapDocument::from_content_value(&content).unwrap();
    let results = document.search("match", 10);
    assert_eq!(results[0].topic_id, "a-match");
    assert_eq!(results[1].topic_id, "b-root");
}

#[test]
fn sheet_and_topic_identity_ambiguity_fails_closed() {
    let missing_sheet_id = json!([{
        "title": "missing",
        "rootTopic": {"id": "root", "title": "Root"}
    }]);
    assert!(matches!(
        MindmapDocument::from_content_value(&missing_sheet_id),
        Err(MindmapDocumentError::MissingSheetId { .. })
    ));

    let duplicate_sheet_id = json!([
        {"id": "same", "title": "A", "rootTopic": {"id": "root-a", "title": "A"}},
        {"id": "same", "title": "B", "rootTopic": {"id": "root-b", "title": "B"}}
    ]);
    assert!(matches!(
        MindmapDocument::from_content_value(&duplicate_sheet_id),
        Err(MindmapDocumentError::DuplicateSheetId { .. })
    ));

    let duplicate_topic_id = json!([
        {"id": "sheet-a", "title": "A", "rootTopic": {"id": "same", "title": "A"}},
        {"id": "sheet-b", "title": "B", "rootTopic": {"id": "same", "title": "B"}}
    ]);
    assert!(matches!(
        MindmapDocument::from_content_value(&duplicate_topic_id),
        Err(MindmapDocumentError::DuplicateTopicIdAcrossSheets { .. })
    ));

    let malformed_children = json!([{
        "id": "sheet",
        "title": "bad",
        "rootTopic": {"id": "root", "title": "Root", "children": {"attached": {}}}
    }]);
    assert!(matches!(
        MindmapDocument::from_content_value(&malformed_children),
        Err(MindmapDocumentError::InvalidChildren { .. })
    ));
}

fn wide_document(nodes: usize) -> Value {
    let children = (1..nodes)
        .map(|index| {
            json!({
                "id": format!("topic-{index}"),
                "class": "topic",
                "title": format!("Topic {index}"),
                "futureField": {"index": index}
            })
        })
        .collect::<Vec<_>>();
    json!([{
        "id": "sheet",
        "class": "sheet",
        "title": "Scale",
        "theme": {"id": "theme", "futureThemeField": true},
        "rootTopic": {
            "id": "root",
            "class": "topic",
            "title": "Topic 0",
            "children": {"attached": children}
        }
    }])
}

fn synthetic_detached_package() -> Vec<u8> {
    zip_content(json!([{
        "id": "sheet",
        "title": "Detached",
        "rootTopic": {
            "id": "root",
            "title": "Root",
            "children": {
                "attached": [],
                "detached": [{"id": "hidden", "title": "Hidden"}]
            }
        }
    }]))
}

fn scene_value(session: &MindmapSession, sheet_index: u32) -> Value {
    let content = serde_json::to_string(session.package().content()).unwrap();
    let scene = build_mindmap_scene_from_content(
        content,
        sheet_index,
        Vec::new(),
        MindmapGraphStructureDto::LogicRight,
        MindmapConnectorKindDto::Curved,
        1.0,
    )
    .unwrap();
    serde_json::from_str(&scene.scene_json).unwrap()
}

fn scene_node<'a>(scene: &'a Value, id: &str) -> &'a Value {
    scene["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == id)
        .unwrap_or_else(|| panic!("missing scene node {id}"))
}

fn scene_node_ids(scene: &Value) -> Vec<String> {
    scene["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["id"].as_str().unwrap().to_owned())
        .collect()
}

fn scene_edge<'a>(scene: &'a Value, parent_id: &str, child_id: &str) -> &'a Value {
    scene["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| edge["parentId"] == parent_id && edge["childId"] == child_id)
        .unwrap_or_else(|| panic!("missing scene edge {parent_id} -> {child_id}"))
}

fn zip_content(content: Value) -> Vec<u8> {
    zip_bytes(&[(
        "content.json",
        serde_json::to_vec(&content).unwrap().as_slice(),
    )])
}

fn synthetic_package() -> Vec<u8> {
    let content = json!([{
        "id": "sheet",
        "class": "sheet",
        "title": "Synthetic",
        "theme": {"id": "theme", "future": true},
        "rootTopic": {
            "id": "root",
            "title": "Root",
            "futureRoot": true,
            "children": {"attached": [
                {"id": "a", "title": "A", "futureTopic": {"kept": true}}
            ]}
        }
    }]);
    zip_bytes(&[
        (
            "content.json",
            serde_json::to_vec(&content).unwrap().as_slice(),
        ),
        ("metadata.json", br#"{"futureMetadata":true}"#.as_slice()),
        ("resources/unknown.bin", b"\0\x01unknown".as_slice()),
    ])
}

fn zip_bytes_stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut output);
        for (name, bytes) in entries {
            writer
                .start_file(
                    *name,
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
                )
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }
    output.into_inner()
}

fn patch_central_uncompressed_size(bytes: &mut [u8], name: &str, size: u32) {
    let mut offset = 0;
    while let Some(relative) = bytes[offset..]
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
    {
        let header = offset + relative;
        let name_len = u16::from_le_bytes([bytes[header + 28], bytes[header + 29]]) as usize;
        let file_name = &bytes[header + 46..header + 46 + name_len];
        if file_name == name.as_bytes() {
            bytes[header + 24..header + 28].copy_from_slice(&size.to_le_bytes());
            return;
        }
        offset = header + 46 + name_len;
    }
    panic!("central directory entry {name} not found");
}

fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut output);
        for (name, bytes) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }
    output.into_inner()
}

fn read_zip_entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().to_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(name, bytes);
    }
    entries
}

fn fixture_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn test_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "kite-mindmap-core-{label}-{}-{}.xmind",
        std::process::id(),
        NEXT_PATH.fetch_add(1, Ordering::Relaxed)
    ))
}

fn test_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "kite-mindmap-core-{label}-{}-{}",
        std::process::id(),
        NEXT_PATH.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn sha256_file(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}
