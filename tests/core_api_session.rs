use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn run_cli(session_path: &PathBuf, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .env("KITE_SESSION_PATH", session_path)
        .args(args)
        .output()
        .expect("run kite-cli");
    assert!(
        output.status.success(),
        "kite-cli failed for {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("kite-cli JSON")
}

#[test]
fn workbench_session_round_trips_through_the_cli_capability_surface() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-cli-workbench-session-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create session fixture");
    let document = root.join("README.md");
    fs::write(&document, "# Session\n").expect("write document");
    let session_path = root.join("session.json");
    let provider_id = "markdown";
    let resolve_args = json!({"path": document}).to_string();
    let resolved = run_cli(
        &session_path,
        &[
            "--read-only",
            "call",
            "document_resolve",
            "--args",
            &resolve_args,
        ],
    );
    let document_id = resolved["data"]["document"]["document_id"]
        .as_str()
        .expect("resolved document id")
        .to_string();
    let session = json!({
        "schema_version": 2,
        "saved_at_unix_ms": 0,
        "active_workspace_id": "workspace-documents",
        "workspaces": [
            {
                "workspace_id": "workspace-files",
                "kind": "files",
                "project_root": root.to_string_lossy(),
                "active_tab_id": Value::Null,
                "tabs": []
            },
            {
                "workspace_id": "workspace-documents",
                "kind": "documents",
                "project_root": root.to_string_lossy(),
                "active_tab_id": document_id,
                "tabs": [{
                    "tab_id": document_id,
                    "kind": "documents",
                    "title": "README.md",
                    "context": {},
                    "state": {
                        "schema": "kite.document.tab",
                        "schema_version": 1,
                        "path": document.to_string_lossy(),
                        "provider_id": provider_id
                    }
                }]
            }
        ],
        "git_client_windows": []
    });
    let session_args = json!({"session": session}).to_string();
    let saved = run_cli(
        &session_path,
        &[
            "--idempotency-key",
            "session-fixture-save",
            "call",
            "session_save",
            "--args",
            &session_args,
        ],
    );
    assert_eq!(saved["changed"], true);
    assert_eq!(
        saved["data"]["session"]["workspaces"][1]["tabs"][0]["state"]["provider_id"],
        "markdown"
    );

    let loaded = run_cli(
        &session_path,
        &["--read-only", "call", "session_get", "--args", "{}"],
    );
    assert_eq!(loaded["data"]["found"], true);
    assert_eq!(
        loaded["data"]["session"]["workspaces"][1]["tabs"][0]["state"]["path"],
        document.to_string_lossy().to_string()
    );

    let restore_args = json!({
        "mode": "strict",
        "fallback_directory": root.to_string_lossy()
    })
    .to_string();
    let restored = run_cli(
        &session_path,
        &[
            "--read-only",
            "call",
            "session_restore",
            "--args",
            &restore_args,
        ],
    );
    assert_eq!(
        restored["data"]["session"]["workspaces"][1]["tabs"][0]["tab_id"],
        document_id
    );
    assert!(restored["data"]["repairs"].as_array().is_some());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn unchanged_legacy_session_save_preserves_the_canonical_revision() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-cli-session-revision-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create session fixture");
    let session_path = root.join("session.json");
    let legacy = json!({
        "schema_version": 2,
        "active_tab": 0,
        "tabs": [{
            "current_directory": root.to_string_lossy(),
            "view_mode": "columns",
            "show_path_bar": true
        }],
        "workbench_tabs": [
            {
                "id": "files",
                "kind": "files",
                "title": "Files",
                "closable": false,
                "documents": [],
                "active_document_tab": null
            },
            {
                "id": "git",
                "kind": "git",
                "title": "Git",
                "closable": false,
                "documents": [],
                "active_document_tab": null
            },
            {
                "id": "documents",
                "kind": "documents",
                "title": "Documents",
                "closable": false,
                "documents": [],
                "active_document_tab": null
            }
        ],
        "active_workbench_tab": "files",
        "git_client_windows": []
    });
    let first_args = json!({"session": legacy}).to_string();
    let first = run_cli(
        &session_path,
        &[
            "--idempotency-key",
            "legacy-session-first-save",
            "call",
            "session_save",
            "--args",
            &first_args,
        ],
    );
    let revision = first["data"]["session"]["revision"]
        .as_str()
        .expect("saved revision")
        .to_string();
    assert!(revision.starts_with("rev_"));

    let unchanged_args = json!({
        "expected_revision": revision,
        "session": legacy
    })
    .to_string();
    let unchanged = run_cli(
        &session_path,
        &[
            "--idempotency-key",
            "legacy-session-unchanged-save",
            "call",
            "session_save",
            "--args",
            &unchanged_args,
        ],
    );
    assert_eq!(unchanged["changed"], false);
    assert_eq!(
        unchanged["data"]["session"]["revision"].as_str(),
        Some(revision.as_str())
    );

    let _ = fs::remove_dir_all(root);
}
