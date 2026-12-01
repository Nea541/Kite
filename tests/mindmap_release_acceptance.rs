use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use kite_core::mindmap::XmindPackage;
use kite_core::mindmap_ui_model::MindmapTree;
use serde_json::Value;
use sha2::{Digest, Sha256};

static NEXT_PATH: AtomicU64 = AtomicU64::new(1);

const CAPABILITY: &str = "tests/fixtures/mindmap/kite-rust-gpui-capability.xmind";
const ADVANCED: &str = "tests/fixtures/mindmap/acceptance/kite-mindmap-advanced-objects.xmind";
const BASELINE: &str = "tests/fixtures/mindmap/acceptance/release-canonical.json";

#[test]
fn release_fixture_hashes_and_topic_scale_are_pinned() {
    let capability_manifest: Value = serde_json::from_str(
        &fs::read_to_string("tests/fixtures/mindmap/kite-rust-gpui-capability.manifest.json")
            .unwrap(),
    )
    .unwrap();
    let advanced_manifest: Value = serde_json::from_str(
        &fs::read_to_string(
            "tests/fixtures/mindmap/acceptance/kite-mindmap-advanced-objects.manifest.json",
        )
        .unwrap(),
    )
    .unwrap();

    assert_eq!(
        sha256_file(Path::new(CAPABILITY)),
        capability_manifest["sha256"].as_str().unwrap()
    );
    assert_eq!(
        sha256_file(Path::new(ADVANCED)),
        advanced_manifest["sha256"].as_str().unwrap()
    );

    let capability_tree = capability_tree();
    assert_eq!(capability_tree.topics.len(), 3019);
    let advanced_tree = advanced_tree();
    assert_eq!(
        advanced_tree.topics.len(),
        advanced_manifest["topics"].as_u64().unwrap() as usize
    );
}

#[test]
fn release_fixtures_match_shared_canonical_baseline() {
    let baseline: Value =
        serde_json::from_str(&fs::read_to_string(BASELINE).expect("canonical baseline")).unwrap();
    assert_eq!(baseline["schema_version"], 1);

    assert_eq!(
        capability_tree().canonical_sha256().unwrap(),
        baseline["capability"]["canonical_sha256"].as_str().unwrap()
    );
    assert_eq!(
        capability_tree().topics.len(),
        baseline["capability"]["topics"].as_u64().unwrap() as usize
    );

    assert_eq!(
        advanced_tree().canonical_sha256().unwrap(),
        baseline["advanced_objects"]["canonical_sha256"]
            .as_str()
            .unwrap()
    );
    assert_eq!(
        advanced_tree().topics.len(),
        baseline["advanced_objects"]["topics"].as_u64().unwrap() as usize
    );
}

#[test]
fn advanced_release_fixture_contains_every_required_object_kind() {
    let package = XmindPackage::open(Path::new(ADVANCED)).unwrap();
    let counts = advanced_counts(package.content());
    for (name, count) in [
        ("notes", counts.notes),
        ("hyperlinks", counts.hyperlinks),
        ("images", counts.images),
        ("attachments", counts.attachments),
        ("relationships", counts.relationships),
        ("boundaries", counts.boundaries),
        ("summaries", counts.summaries),
    ] {
        assert!(count > 0, "advanced fixture is missing {name}");
    }
}

#[test]
fn no_dirty_lossless_save_preserves_package_bytes_and_entries() {
    for source in [CAPABILITY, ADVANCED] {
        let source_path = Path::new(source);
        let copy = temporary_path("roundtrip");
        fs::copy(source_path, &copy).unwrap();
        let before_sha = sha256_file(&copy);
        let before_entries = XmindPackage::open(&copy)
            .unwrap()
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .collect::<Vec<_>>();
        let mut package = XmindPackage::open(&copy).unwrap();
        let report = package.save().unwrap();
        assert!(report.byte_identical, "{source} dirty save was unexpected");
        assert_eq!(sha256_file(&copy), before_sha);
        assert_eq!(
            XmindPackage::open(&copy)
                .unwrap()
                .entries()
                .iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>(),
            before_entries
        );
        let _ = fs::remove_file(copy);
    }
}

fn capability_tree() -> MindmapTree {
    let package = XmindPackage::open(Path::new(CAPABILITY)).unwrap();
    MindmapTree::from_content_json(&package.content().to_string()).unwrap()
}

fn advanced_tree() -> MindmapTree {
    let package = XmindPackage::open(Path::new(ADVANCED)).unwrap();
    MindmapTree::from_content_json(&package.content().to_string()).unwrap()
}

#[derive(Default)]
struct AdvancedCounts {
    notes: usize,
    hyperlinks: usize,
    images: usize,
    attachments: usize,
    relationships: usize,
    boundaries: usize,
    summaries: usize,
}

fn advanced_counts(content: &Value) -> AdvancedCounts {
    let mut counts = AdvancedCounts::default();
    if let Some(sheets) = content.as_array() {
        for sheet in sheets {
            counts.relationships += sheet
                .get("relationships")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            if let Some(root) = sheet.get("rootTopic") {
                collect_advanced(root, None, &mut counts);
            }
        }
    }
    counts
}

fn collect_advanced(value: &Value, parent_title: Option<&str>, counts: &mut AdvancedCounts) {
    if let Some(object) = value.as_object() {
        counts.notes += usize::from(object.contains_key("notes"));
        counts.hyperlinks += usize::from(
            object
                .get("href")
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty()),
        );
        counts.images += usize::from(
            object
                .get("image")
                .and_then(|image| image.get("src"))
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty()),
        );
        let collections = ["attachments", "attachment"]
            .iter()
            .map(|key| collection_count(object.get(*key)))
            .sum::<usize>();
        let attachment_topic = parent_title == Some("attachment")
            || object
                .get("href")
                .and_then(Value::as_str)
                .is_some_and(|value| value.starts_with("xap:attachments/"));
        counts.attachments += collections + usize::from(attachment_topic);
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
            collect_advanced(child, title, counts);
        }
    } else if let Some(values) = value.as_array() {
        for child in values {
            collect_advanced(child, parent_title, counts);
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

fn sha256_file(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

fn temporary_path(label: &str) -> PathBuf {
    let sequence = NEXT_PATH.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "kite-mindmap-release-{label}-{}-{sequence}.xmind",
        std::process::id()
    ))
}
