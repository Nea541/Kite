use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kite_core::mindmap::{
    LegacyXmindPackage, MindmapCommand, MindmapDocument, MindmapScene, MindmapSession,
    MindmapSessionError, SceneLayoutOptions, XmindError, XmindPackage, read_entries,
};
use kite_core::mindmap_ffi::{
    MindmapConnectorKindDto, MindmapGraphStructureDto, build_mindmap_scene,
    open_mindmap_core_document, read_mindmap_recovery_journal, search_mindmap_topics,
    write_mindmap_recovery_journal,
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
fn recovery_rejects_source_changed_after_journal_write() {
    let dir = test_dir("recovery-external");
    let source = dir.join("source.xmind");
    let journal = dir.join("source.recovery.json");
    fs::write(&source, synthetic_package()).unwrap();
    let mut session = MindmapSession::open(&source).unwrap();
    session.set_recovery_path(Some(journal.clone()));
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
    assert_eq!(
        Path::new(&recovered.source_path),
        fs::canonicalize(&source).unwrap()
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
    assert!(
        migration
            .warnings
            .iter()
            .any(|warning| warning.contains("styles.xml"))
    );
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
    assert_eq!(decoded["nodes"].as_array().unwrap().len(), 24);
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
