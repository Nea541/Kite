use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::ffi::{KiteCore, KiteError};

fn fixture_dir(label: &str) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("kite-ffi-{label}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&path).expect("create fixture");
    path
}

#[test]
fn capability_facade_retains_core_registry_and_json_envelope() {
    let root = fixture_dir("files-list");
    fs::write(root.join("alpha.txt"), b"alpha").expect("write fixture file");
    let core = KiteCore::new();
    let result = core
        .invoke_capability(
            "files_list".to_string(),
            serde_json::json!({ "path": root, "sort_by": "name", "ascending": true }).to_string(),
            None,
            false,
            Some(5_000),
        )
        .expect("files_list capability");
    assert!(!result.changed);
    assert!(!result.idempotent_replay);
    let data: serde_json::Value =
        serde_json::from_str(&result.data_json).expect("decode capability data");
    assert_eq!(data["path"], root.to_string_lossy().as_ref());
    assert_eq!(data["entries"][0]["name"], "alpha.txt");
    assert!(data.get("git_available").is_some());
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn capability_facade_preserves_structured_core_errors() {
    let core = KiteCore::new();
    let error = core
        .invoke_capability(
            "not_a_capability".to_string(),
            "{}".to_string(),
            None,
            false,
            None,
        )
        .expect_err("unknown capability");
    match error {
        KiteError::Capability { code, kind, .. } => {
            assert_eq!(code, "unknown_tool");
            assert_eq!(kind, "not_found");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let error = core
        .invoke_capability(
            "files_list".to_string(),
            serde_json::json!({ "sort_by": "not-a-sort" }).to_string(),
            None,
            false,
            None,
        )
        .expect_err("invalid capability arguments");
    match error {
        KiteError::Capability { code, kind, .. } => {
            assert_eq!(code, "invalid_arguments");
            assert_eq!(kind, "invalid_input");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn capability_facade_exposes_agent_and_file_write_capabilities() {
    let root = fixture_dir("agent-files");
    let core = KiteCore::new();
    let draft = core
        .invoke_capability(
            "agent_profile_new".to_string(),
            serde_json::json!({ "transport": "acp_stdio" }).to_string(),
            None,
            false,
            Some(5_000),
        )
        .expect("agent_profile_new capability");
    let draft: serde_json::Value =
        serde_json::from_str(&draft.data_json).expect("decode Agent draft");
    assert_eq!(draft["transport"], "acp_stdio");
    assert!(draft["id"].as_str().is_some_and(|id| !id.is_empty()));

    let created = core
        .invoke_capability(
            "files_create".to_string(),
            serde_json::json!({
                "parent": root,
                "name": "created.txt",
                "kind": "file"
            })
            .to_string(),
            Some("ffi-files-create-1".to_string()),
            true,
            Some(5_000),
        )
        .expect("files_create capability");
    assert!(created.changed);
    assert!(root.join("created.txt").is_file());

    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn typed_listing_returns_a_page_with_the_true_directory_total() {
    let root = fixture_dir("typed-page");
    for name in [
        "delta.txt",
        "alpha.txt",
        "echo.txt",
        "bravo.txt",
        "charlie.txt",
    ] {
        fs::write(root.join(name), name.as_bytes()).expect("write fixture file");
    }
    let core = KiteCore::new();
    let page = core
        .list_directory_options(
            root.to_string_lossy().into_owned(),
            "name".to_string(),
            true,
            false,
            Some(2),
            None,
        )
        .expect("typed first page");

    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.total_entries, 5);
    assert_eq!(page.entries[0].name, "alpha.txt");
    assert_eq!(page.entries[1].name, "bravo.txt");
    assert!(!page.git_available);
    assert!(!page.svn_available);

    let next_page = core
        .list_directory_options(
            root.to_string_lossy().into_owned(),
            "name".to_string(),
            true,
            false,
            Some(2),
            Some(2),
        )
        .expect("typed second page");
    assert_eq!(next_page.total_entries, 5);
    assert_eq!(next_page.entries[0].name, "charlie.txt");
    assert_eq!(next_page.entries[1].name, "delta.txt");
    fs::remove_dir_all(root).expect("remove fixture");
}
