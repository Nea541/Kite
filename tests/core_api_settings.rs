use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, CoreRequest, ExecutionContext, tool_specs};
use kite_core::settings_capability::{CapabilityPaths, SettingsCapability};
use serde_json::{Value, json};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-core-settings-{label}-{}-{nonce}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(root.join("home")).expect("create fixture home");
    root
}

fn api_for(root: &Path) -> CoreApi {
    let paths = CapabilityPaths::for_root(root);
    CoreApi::with_settings_capability(SettingsCapability::with_clock(paths, || 1_764_561_600_000))
}

fn context(key: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("settings-test-{key}"),
        idempotency_key: Some(key.to_string()),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn read_only_context(key: &str) -> ExecutionContext {
    ExecutionContext {
        read_only: true,
        ..context(key)
    }
}

fn invoke(api: &mut CoreApi, tool: &str, arguments: Value, key: &str) -> Value {
    api.invoke(tool, arguments, context(key))
        .unwrap_or_else(|error| panic!("{tool} failed: {error}"))
        .data
}

fn cleanup(root: &Path) {
    let _ = fs::remove_dir_all(root);
}

fn canonical_path_string(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn current_settings(api: &mut CoreApi, key: &str) -> Value {
    invoke(api, "settings_get", json!({}), key)["settings"].clone()
}

#[test]
fn typed_requests_registry_annotations_and_first_read_are_complete() {
    let root = temporary_root("typed");
    let mut api = api_for(&root);
    let first = api
        .invoke_request(
            CoreRequest::SettingsGet {
                include_defaults: Some(true),
            },
            context("typed-get"),
        )
        .expect("typed settings_get");
    assert_eq!(first.data["found"], false);
    assert_eq!(first.data["source"], "default");
    assert_eq!(first.data["settings"]["appearance"], "system");
    assert!(!root.join("ui.json").exists());

    let updated = api
        .invoke_request(
            CoreRequest::SettingsUpdate {
                expected_revision: Some(
                    first.data["settings"]["revision"]
                        .as_str()
                        .unwrap()
                        .to_string(),
                ),
                mode: Some("merge".to_string()),
                settings: json!({ "appearance": "dark" }),
            },
            context("typed-update"),
        )
        .expect("typed settings_update");
    assert!(updated.changed);
    assert_eq!(updated.data["settings"]["appearance"], "dark");

    let tools = tool_specs();
    for name in [
        "settings_get",
        "settings_update",
        "settings_reset",
        "session_get",
        "session_save",
        "session_restore",
        "navigation_resolve",
        "window_state_get",
        "window_state_update",
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(tool.input_schema["additionalProperties"], false);
    }
    let reset = tools
        .iter()
        .find(|tool| tool.name == "settings_reset")
        .unwrap();
    assert_eq!(reset.annotations["destructiveHint"], true);
    assert_eq!(reset.annotations["idempotentHint"], true);
    assert_eq!(reset.annotations["openWorldHint"], false);
    cleanup(&root);
}

#[test]
fn settings_update_noop_revision_confirmation_and_read_only_contracts_hold() {
    let root = temporary_root("settings-lifecycle");
    let mut api = api_for(&root);
    let default = current_settings(&mut api, "get-default");
    let updated = invoke(
        &mut api,
        "settings_update",
        json!({
            "expected_revision": default["revision"],
            "mode": "merge",
            "settings": {
                "appearance": "dark",
                "layout": { "sidebar_visible": false, "column_width": 360 }
            }
        }),
        "update-1",
    );
    let revision = updated["settings"]["revision"].clone();
    let replay = api
        .invoke(
            "settings_update",
            json!({
                "expected_revision": default["revision"],
                "mode": "merge",
                "settings": {
                    "appearance": "dark",
                    "layout": { "sidebar_visible": false, "column_width": 360 }
                }
            }),
            context("update-1"),
        )
        .expect("same idempotency key replays");
    assert!(!replay.changed);
    assert!(replay.idempotent_replay);
    assert_eq!(replay.data, updated);
    let reused_key = api
        .invoke(
            "settings_update",
            json!({ "settings": { "appearance": "light" } }),
            context("update-1"),
        )
        .expect_err("same key with different arguments conflicts");
    assert_eq!(reused_key.code, "idempotency_conflict");
    assert_eq!(
        updated["changed_fields"],
        json!([
            "appearance",
            "layout.sidebar_visible",
            "layout.column_width"
        ])
    );
    assert_eq!(updated["settings"]["appearance"], "dark");
    assert_eq!(updated["settings"]["layout"]["sidebar_visible"], false);
    assert_eq!(updated["settings"]["layout"]["column_width"], 360);

    let noop = invoke(
        &mut api,
        "settings_update",
        json!({
            "expected_revision": revision,
            "mode": "merge",
            "settings": { "appearance": "dark", "layout": { "sidebar_visible": false, "column_width": 360 } }
        }),
        "update-noop",
    );
    assert_eq!(noop["changed_fields"], json!([]));
    assert_eq!(noop["settings"]["revision"], revision);

    let stale = api
        .invoke(
            "settings_update",
            json!({
                "expected_revision": "rev_stale",
                "settings": { "appearance": "light" }
            }),
            context("stale"),
        )
        .expect_err("stale revision must fail");
    assert_eq!(stale.code, "settings_revision_conflict");

    let denied = api
        .invoke(
            "settings_reset",
            json!({ "groups": ["layout"] }),
            ExecutionContext {
                confirmed: false,
                ..context("reset-denied")
            },
        )
        .expect_err("reset requires confirmation");
    assert_eq!(denied.code, "confirmation_required");

    let reset = invoke(
        &mut api,
        "settings_reset",
        json!({ "groups": ["layout"], "expected_revision": revision }),
        "reset-layout",
    );
    assert_eq!(reset["reset_groups"], json!(["layout"]));
    assert_eq!(reset["settings"]["appearance"], "dark");
    assert_eq!(reset["settings"]["layout"]["sidebar_visible"], true);

    let before = fs::read(root.join("ui.json")).unwrap();
    let read_only = api
        .invoke(
            "settings_update",
            json!({ "settings": { "appearance": "light" } }),
            read_only_context("readonly"),
        )
        .expect_err("read-only write must fail");
    assert_eq!(read_only.code, "read_only_mode");
    assert_eq!(fs::read(root.join("ui.json")).unwrap(), before);

    let missing_key = api
        .invoke(
            "settings_update",
            json!({ "settings": { "appearance": "light" } }),
            ExecutionContext {
                idempotency_key: None,
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .expect_err("write requires idempotency key");
    assert_eq!(missing_key.code, "idempotency_key_required");

    let replay = api
        .invoke("settings_get", json!({}), context("update-1"))
        .expect_err("settings_get must not share the write key");
    assert_eq!(replay.code, "idempotency_conflict");
    cleanup(&root);
}

#[test]
fn settings_migrate_legacy_redact_sensitive_values_and_recover_backup() {
    let root = temporary_root("settings-migration");
    let ui = root.join("ui.json");
    fs::write(
        &ui,
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "appearance": "dark",
            "sidebar_visible": false,
            "column_width": 350,
            "token": "must-not-survive"
        }))
        .unwrap(),
    )
    .unwrap();
    let mut api = api_for(&root);
    let migrated = invoke(&mut api, "settings_get", json!({}), "migrated");
    assert_eq!(migrated["migrated"], true);
    assert_eq!(migrated["settings"]["appearance"], "dark");
    assert_eq!(migrated["settings"]["layout"]["sidebar_visible"], false);
    let warnings = migrated["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|value| value == "settings_legacy_migrated")
    );
    assert!(warnings.iter().any(|value| {
        value
            .as_str()
            .unwrap_or("")
            .starts_with("settings_sensitive_value_redacted")
    }));
    assert!(
        !serde_json::to_string(&migrated)
            .unwrap()
            .contains("must-not-survive")
    );

    let rejected = api
        .invoke(
            "settings_update",
            json!({
                "settings": { "git": { "protected_patterns": { "repo": ["main"] } }, "token": "secret" }
            }),
            context("sensitive-reject"),
        )
        .expect_err("sensitive field is rejected");
    assert_eq!(rejected.code, "settings_sensitive_value_rejected");
    assert!(!serde_json::to_string(&rejected).unwrap().contains("secret"));

    let backup = root.join("ui.json.bak");
    let valid = serde_json::to_vec_pretty(&json!({
        "schema_version": 1,
        "revision": "rev_backup",
        "updated_at_unix_ms": 1764561600000_i64,
        "startup": { "restore_session": true },
        "appearance": "light",
        "layout": { "sidebar_visible": true, "preview_visible": true, "column_details_visible": false, "date_column_visible": true, "kind_column_visible": true, "size_column_visible": true, "column_width": 320 },
        "columns": { "default_rule": { "sort": { "key": "name", "ascending": true }, "group": "none", "collapsed_groups": [] }, "rules": {} },
        "git": { "auto_fetch": false, "auto_fetch_minutes": 15, "branch_favorites": {}, "protected_patterns": {} },
        "tools": { "pinned": [], "hidden": [], "order": [], "recent": [] }
    }))
    .unwrap();
    fs::write(&backup, valid).unwrap();
    fs::write(&ui, b"not json").unwrap();
    let recovered = invoke(&mut api, "settings_get", json!({}), "backup");
    assert_eq!(recovered["source"], "backup");
    assert!(
        recovered["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "settings_backup_recovered")
    );

    fs::write(&ui, br#"{"schema_version":99}"#).unwrap();
    let future = api
        .invoke("settings_get", json!({}), context("future"))
        .expect_err("future schema is rejected");
    assert_eq!(future.code, "settings_schema_unsupported");

    fs::write(&ui, vec![b' '; 70 * 1024]).unwrap();
    let too_large = api
        .invoke("settings_get", json!({}), context("too-large"))
        .expect_err("oversized settings file is rejected");
    assert_eq!(too_large.code, "settings_too_large");
    cleanup(&root);
}

fn files_session(project_root: &Path, tabs: &[PathBuf], active_index: usize) -> Value {
    let tabs = tabs
        .iter()
        .enumerate()
        .map(|(index, directory)| {
            json!({
                "tab_id": format!("tab-files-{}", index + 1),
                "kind": "files",
                "title": directory.file_name().and_then(|name| name.to_str()).unwrap_or("Files"),
                "context": { "project_root": project_root.to_string_lossy() },
                "state": {
                    "schema": "kite.files.tab",
                    "schema_version": 1,
                    "current_directory": directory.to_string_lossy(),
                    "view_mode": "columns",
                    "show_path_bar": true
                }
            })
        })
        .collect::<Vec<_>>();
    json!({
        "schema_version": 2,
        "saved_at_unix_ms": 0,
        "active_workspace_id": "workspace-files",
        "workspaces": [{
            "workspace_id": "workspace-files",
            "kind": "files",
            "project_root": project_root.to_string_lossy(),
            "active_tab_id": format!("tab-files-{}", active_index + 1),
            "tabs": tabs
        }],
        "git_client_windows": []
    })
}

#[test]
fn session_round_trip_preserves_ids_and_avoids_duplicate_writes() {
    let root = temporary_root("session-roundtrip");
    let project = root.join("project");
    let src = project.join("src");
    let docs = project.join("docs");
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&docs).unwrap();
    let mut api = api_for(&root);
    let saved = invoke(
        &mut api,
        "session_save",
        json!({ "session": files_session(&project, &[src.clone(), docs.clone()], 1) }),
        "session-save-1",
    );
    assert_eq!(
        saved["session"]["workspaces"][0]["active_tab_id"],
        "tab-files-2"
    );
    let revision = saved["session"]["revision"].clone();

    let loaded = invoke(&mut api, "session_get", json!({}), "session-get-1");
    assert_eq!(loaded["found"], true);
    assert_eq!(loaded["session"]["schema_version"], 2);
    assert_eq!(
        loaded["session"]["workspaces"][0]["tabs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        loaded["session"]["workspaces"][0]["active_tab_id"],
        "tab-files-2"
    );

    let unchanged = invoke(
        &mut api,
        "session_save",
        json!({
            "expected_revision": revision,
            "session": loaded["session"].clone()
        }),
        "session-save-noop",
    );
    assert_eq!(
        unchanged["session"]["revision"],
        loaded["session"]["revision"]
    );

    let invalid_session =
        serde_json::to_value(files_session(&project, &[src, docs.clone()], 0)).unwrap();
    let mut invalid_session = invalid_session;
    invalid_session["workspaces"][0]["tabs"][1]["tab_id"] = json!("tab-files-1");
    let invalid = api
        .invoke(
            "session_save",
            json!({ "session": invalid_session }),
            context("session-invalid"),
        )
        .expect_err("duplicate tab ids are rejected");
    assert_eq!(invalid.code, "session_invalid");
    cleanup(&root);
}

#[test]
fn session_v1_migrates_to_legacy_files_workspace() {
    let root = temporary_root("session-v1");
    let one = root.join("one");
    let two = root.join("two");
    fs::create_dir_all(&one).unwrap();
    fs::create_dir_all(&two).unwrap();
    fs::write(
        root.join("session.json"),
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "active_tab": 1,
            "tabs": [
                { "current_directory": one.to_string_lossy(), "view_mode": "columns", "show_path_bar": true },
                { "current_directory": two.to_string_lossy(), "view_mode": "list", "show_path_bar": false }
            ],
            "git_client_windows": []
        }))
        .unwrap(),
    )
    .unwrap();
    let mut api = api_for(&root);
    let loaded = invoke(&mut api, "session_get", json!({}), "session-v1-get");
    assert_eq!(loaded["migrated"], true);
    assert_eq!(loaded["source_schema_version"], 1);
    let workspace = &loaded["session"]["workspaces"][0];
    assert_eq!(workspace["workspace_id"], "legacy-files");
    assert_eq!(workspace["active_tab_id"], "tab-files-2");
    assert_eq!(workspace["tabs"][1]["state"]["view_mode"], "list");
    assert!(
        loaded["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "session_v1_migrated_to_legacy_files")
    );
    cleanup(&root);
}

#[test]
fn session_legacy_active_document_alias_survives_migration() {
    let root = temporary_root("session-active-alias");
    let source = root.join("source.xmind");
    let alias = root.join("alias.xmind");
    let unrelated = root.join("other.xmind");
    fs::write(&source, "source").unwrap();
    fs::write(&unrelated, "other").unwrap();
    fs::hard_link(&source, &alias).unwrap();
    fs::write(
        root.join("session.json"),
        serde_json::to_vec(&json!({
            "schema_version": 2,
            "active_tab": 0,
            "tabs": [{"current_directory": root, "view_mode": "columns", "show_path_bar": true}],
            "workbench_tabs": [{
                "id": "documents", "kind": "documents", "title": "Documents", "closable": false,
                "active_document_tab": "active-alias",
                "documents": [
                    {"document_id": "other", "path": unrelated, "provider_id": "mindmap"},
                    {"document_id": "retained", "path": source, "provider_id": "mindmap"},
                    {"document_id": "active-alias", "path": alias, "provider_id": "mindmap"}
                ]
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut api = api_for(&root);
    let loaded = invoke(
        &mut api,
        "session_get",
        json!({}),
        "session-legacy-active-alias",
    );
    assert_eq!(loaded["migrated"], true);
    let documents = loaded["session"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|workspace| workspace["kind"] == "documents")
        .expect("migrated document workspace");
    let active = documents["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["tab_id"] == documents["active_tab_id"])
        .expect("active document tab");
    assert_eq!(active["state"]["path"], alias.to_string_lossy().as_ref());
    cleanup(&root);
}

#[test]
fn session_get_cache_is_invalidated_by_external_file_replacement() {
    let root = temporary_root("session-cache-invalidates");
    let first = root.join("first");
    let second = root.join("second");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let mut api = api_for(&root);

    invoke(
        &mut api,
        "session_save",
        json!({ "session": files_session(&first, std::slice::from_ref(&first), 0) }),
        "session-cache-first-save",
    );
    let cached = invoke(
        &mut api,
        "session_get",
        json!({}),
        "session-cache-first-get",
    );
    assert_eq!(
        cached["session"]["workspaces"][0]["tabs"][0]["state"]["current_directory"],
        first.to_string_lossy().as_ref()
    );

    let replacement = root.join("session.next");
    fs::write(
        &replacement,
        serde_json::to_vec(&files_session(&second, std::slice::from_ref(&second), 0)).unwrap(),
    )
    .unwrap();
    fs::rename(&replacement, root.join("session.json")).unwrap();

    let reloaded = invoke(
        &mut api,
        "session_get",
        json!({}),
        "session-cache-second-get",
    );
    assert_eq!(
        reloaded["session"]["workspaces"][0]["tabs"][0]["state"]["current_directory"],
        second.to_string_lossy().as_ref()
    );
    cleanup(&root);
}

#[test]
fn session_restore_repairs_parent_replacement_and_preserves_file() {
    let root = temporary_root("session-restore");
    let project = root.join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::create_dir_all(root.join("new").join("sub")).unwrap();
    let mut api = api_for(&root);
    let missing = project.join("missing").join("child");
    invoke(
        &mut api,
        "session_save",
        json!({ "session": files_session(&project, &[missing], 0) }),
        "session-restore-save",
    );
    let before = fs::read(root.join("session.json")).unwrap();
    let restored = invoke(
        &mut api,
        "session_restore",
        json!({
            "mode": "repair",
            "missing_path_policy": "parent",
            "fallback_directory": project.to_string_lossy()
        }),
        "session-restore-parent",
    );
    assert_eq!(
        restored["session"]["workspaces"][0]["tabs"][0]["state"]["current_directory"],
        canonical_path_string(&project)
    );
    assert!(!restored["repairs"].as_array().unwrap().is_empty());
    assert_eq!(fs::read(root.join("session.json")).unwrap(), before);

    let old = root.join("old");
    invoke(
        &mut api,
        "session_save",
        json!({ "session": files_session(&old, &[old.join("sub")], 0) }),
        "session-replacement-save",
    );
    let replaced = invoke(
        &mut api,
        "session_restore",
        json!({
            "mode": "repair",
            "missing_path_policy": "fail",
            "path_replacements": { old.to_string_lossy().to_string(): root.join("new").to_string_lossy() },
            "fallback_directory": project.to_string_lossy()
        }),
        "session-replacement-restore",
    );
    assert_eq!(
        replaced["session"]["workspaces"][0]["tabs"][0]["state"]["current_directory"],
        canonical_path_string(&root.join("new").join("sub"))
    );
    assert!(
        replaced["repairs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|repair| repair["kind"] == "path_replacement")
    );
    cleanup(&root);
}

#[test]
fn session_restore_fallback_and_unknown_state_schema_are_explicit() {
    let root = temporary_root("session-schema");
    let missing = root.join("missing");
    let fallback = root.join("fallback");
    fs::create_dir_all(&fallback).unwrap();
    let mut api = api_for(&root);
    invoke(
        &mut api,
        "session_save",
        json!({ "session": files_session(&missing, &[missing.join("child")], 0) }),
        "session-fallback-save",
    );
    let fallback_result = invoke(
        &mut api,
        "session_restore",
        json!({
            "mode": "repair",
            "missing_path_policy": "fallback",
            "fallback_directory": fallback.to_string_lossy()
        }),
        "session-fallback-restore",
    );
    assert_eq!(fallback_result["fallback_used"], true);
    assert_eq!(
        fallback_result["session"]["workspaces"][0]["tabs"][0]["state"]["current_directory"],
        canonical_path_string(&fallback)
    );

    let unknown = json!({
        "schema_version": 2,
        "revision": "rev_unknown",
        "saved_at_unix_ms": 1,
        "active_workspace_id": "workspace-files",
        "workspaces": [{
            "workspace_id": "workspace-files",
            "kind": "files",
            "project_root": fallback.to_string_lossy(),
            "active_tab_id": "tab-files-1",
            "tabs": [{
                "tab_id": "tab-files-1",
                "kind": "files",
                "title": "unknown",
                "context": {},
                "state": { "schema": "kite.unknown.tab", "schema_version": 1 }
            }]
        }],
        "git_client_windows": []
    });
    fs::write(
        root.join("session.json"),
        serde_json::to_vec_pretty(&unknown).unwrap(),
    )
    .unwrap();
    let repaired = invoke(
        &mut api,
        "session_restore",
        json!({ "mode": "repair", "missing_path_policy": "parent", "fallback_directory": fallback.to_string_lossy() }),
        "session-unknown-repair",
    );
    assert!(
        repaired["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["reason"] == "state_schema_unsupported")
    );
    let strict = api
        .invoke(
            "session_restore",
            json!({ "mode": "strict", "fallback_directory": fallback.to_string_lossy() }),
            context("session-unknown-strict"),
        )
        .expect_err("strict restore rejects unknown schemas");
    assert_eq!(strict.code, "session_state_schema_unsupported");
    cleanup(&root);
}

#[test]
fn navigation_resolves_relative_home_file_fallback_and_invalid_inputs() {
    let root = temporary_root("navigation");
    let docs = root.join("project").join("docs");
    let home_docs = root.join("home").join("docs");
    let src = root.join("project").join("src");
    fs::create_dir_all(&docs).unwrap();
    fs::create_dir_all(&home_docs).unwrap();
    fs::create_dir_all(&src).unwrap();
    let file = docs.join("readme.md");
    fs::write(&file, "# readme").unwrap();
    let mut api = api_for(&root);

    let relative = invoke(
        &mut api,
        "navigation_resolve",
        json!({
            "input": "../docs",
            "working_directory": src.to_string_lossy(),
            "intent": "path_input"
        }),
        "nav-relative",
    );
    assert_eq!(relative["resolved_directory"], canonical_path_string(&docs));
    assert_eq!(relative["history_effect"], "push");

    let home = invoke(
        &mut api,
        "navigation_resolve",
        json!({ "input": "~/docs", "allow_file": false }),
        "nav-home",
    );
    assert_eq!(home["input_kind"], "home");
    assert_eq!(
        home["resolved_directory"],
        canonical_path_string(&home_docs)
    );

    let selected = invoke(
        &mut api,
        "navigation_resolve",
        json!({ "input": file.to_string_lossy(), "allow_file": true }),
        "nav-file",
    );
    assert_eq!(selected["target_kind"], "file");
    assert_eq!(selected["resolved_directory"], canonical_path_string(&docs));
    assert_eq!(
        selected["selected_file"],
        file.to_string_lossy().to_string()
    );

    let denied_file = api
        .invoke(
            "navigation_resolve",
            json!({ "input": file.to_string_lossy(), "allow_file": false }),
            context("nav-file-denied"),
        )
        .expect_err("file is rejected when allow_file=false");
    assert_eq!(denied_file.code, "navigation_not_directory");

    let fallback = invoke(
        &mut api,
        "navigation_resolve",
        json!({
            "input": root.join("missing").to_string_lossy(),
            "fallback_paths": [src.to_string_lossy(), docs.to_string_lossy()]
        }),
        "nav-fallback",
    );
    assert_eq!(fallback["fallback_used"], true);
    assert_eq!(fallback["resolved_directory"], canonical_path_string(&src));

    let nul = api
        .invoke(
            "navigation_resolve",
            json!({ "input": "bad\0path" }),
            context("nav-nul"),
        )
        .expect_err("NUL is rejected");
    assert_eq!(nul.code, "navigation_invalid_path");

    let missing_working = api
        .invoke(
            "navigation_resolve",
            json!({ "input": "relative/path" }),
            context("nav-working"),
        )
        .expect_err("relative path requires working directory");
    assert_eq!(
        missing_working.code,
        "navigation_working_directory_required"
    );

    #[cfg(windows)]
    {
        let namespace = invoke(
            &mut api,
            "navigation_resolve",
            json!({ "input": "shell:RecycleBinFolder", "allow_shell_namespace": true }),
            "nav-shell",
        );
        assert_eq!(namespace["target_kind"], "shell_namespace");
        let unsupported = api
            .invoke(
                "navigation_resolve",
                json!({ "input": "shell:RecycleBinFolder", "allow_shell_namespace": false }),
                context("nav-shell-denied"),
            )
            .expect_err("shell namespace requires opt-in");
        assert_eq!(unsupported.code, "navigation_shell_namespace_unsupported");
    }
    cleanup(&root);
}

#[test]
fn window_state_round_trip_clamps_and_reports_recovery() {
    let root = temporary_root("window");
    let mut api = api_for(&root);
    let missing = invoke(
        &mut api,
        "window_state_get",
        json!({ "window_key": "main", "surface": "main" }),
        "window-missing",
    );
    assert_eq!(missing["found"], false);
    assert_eq!(missing["recovered"]["fallback_default"], true);
    assert!(!root.join("window-state.json").exists());

    let geometry = json!({
        "x": 5000,
        "y": 5000,
        "width": 9000,
        "height": 9000,
        "maximized": false,
        "fullscreen": false,
        "display_id": "display-test"
    });
    let saved = invoke(
        &mut api,
        "window_state_update",
        json!({
            "state": {
                "window_key": "main",
                "surface": "main",
                "geometry": geometry
            }
        }),
        "window-save",
    );
    let revision = saved["revision"].clone();
    assert_eq!(saved["state"]["geometry"]["width"], 3840);
    assert_eq!(saved["state"]["geometry"]["height"], 2160);

    let recovered = invoke(
        &mut api,
        "window_state_get",
        json!({
            "window_key": "main",
            "surface": "main",
            "display_bounds": { "x": 0, "y": 0, "width": 1000, "height": 800 }
        }),
        "window-get",
    );
    assert_eq!(recovered["found"], true);
    assert_eq!(recovered["recovered"]["offscreen"], true);
    assert_eq!(recovered["recovered"]["size_clamped"], true);
    assert!(recovered["state"]["geometry"]["x"].as_i64().unwrap() <= 920);
    assert!(recovered["state"]["geometry"]["y"].as_i64().unwrap() <= 720);

    let same = invoke(
        &mut api,
        "window_state_update",
        json!({
            "expected_revision": revision,
            "state": saved["state"].clone()
        }),
        "window-save-noop",
    );
    assert_eq!(same["revision"], saved["revision"]);

    let stale = api
        .invoke(
            "window_state_update",
            json!({
                "expected_revision": "rev_stale",
                "state": saved["state"].clone()
            }),
            context("window-stale"),
        )
        .expect_err("stale window revision fails");
    assert_eq!(stale.code, "window_state_revision_conflict");
    cleanup(&root);
}

#[test]
fn cli_generic_call_reads_settings_from_injected_storage() {
    let root = temporary_root("cli");
    let ui = root.join("ui.json");
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .env("KITE_UI_PREFERENCES_PATH", &ui)
        .args(["--read-only", "call", "settings_get", "--args", "{}"])
        .output()
        .expect("run kite-cli settings_get");
    assert!(
        output.status.success(),
        "kite-cli failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).expect("parse CLI result");
    assert_eq!(result["data"]["found"], false);
    assert_eq!(result["data"]["source"], "default");
    assert!(!ui.exists());
    cleanup(&root);
}

#[test]
fn settings_replace_removes_old_column_and_repository_rules() {
    let root = temporary_root("replace-rules");
    let mut api = api_for(&root);
    let current = current_settings(&mut api, "replace-rules-get");
    let revision = current["revision"].as_str().unwrap().to_string();
    let rule = json!({
        "sort": {"key": "name", "ascending": true},
        "group": "none",
        "collapsed_groups": []
    });
    let updated = invoke(
        &mut api,
        "settings_update",
        json!({
            "expected_revision": revision,
            "mode": "merge",
            "settings": {
                "columns": {"rules": {"a": rule.clone(), "b": rule}},
                "git": {"branch_favorites": {"repo": ["main", "dev"]}}
            }
        }),
        "replace-rules-merge",
    );
    let mut document = updated["settings"].clone();
    let revision = document["revision"].as_str().unwrap().to_string();
    document["columns"]["rules"]
        .as_object_mut()
        .unwrap()
        .remove("b");
    document["git"]["branch_favorites"]["repo"]
        .as_array_mut()
        .unwrap()
        .retain(|value| value != "dev");
    let replaced = invoke(
        &mut api,
        "settings_update",
        json!({
            "expected_revision": revision,
            "mode": "replace",
            "settings": document
        }),
        "replace-rules-replace",
    );
    let rules = replaced["settings"]["columns"]["rules"]
        .as_object()
        .unwrap();
    assert!(rules.contains_key("a"));
    assert!(!rules.contains_key("b"));
    assert_eq!(
        replaced["settings"]["git"]["branch_favorites"]["repo"],
        json!(["main"])
    );
    cleanup(&root);
}

#[test]
fn settings_update_round_trips_auto_update_and_resets_updates_group() {
    let root = temporary_root("updates");
    let mut api = api_for(&root);
    let defaults = current_settings(&mut api, "updates-default");
    assert_eq!(defaults["updates"]["auto_update"], true);
    assert_eq!(defaults["updates"]["channel"], "auto");
    assert_eq!(defaults["updates"]["download_route"], "");
    assert_eq!(defaults["updates"]["last_checked_at_unix_ms"], 0);

    let updated = invoke(
        &mut api,
        "settings_update",
        json!({
            "expected_revision": defaults["revision"],
            "mode": "merge",
            "settings": {
                "updates": {
                    "auto_update": false,
                    "channel": "preview",
                    "download_route": " https://mirror.example.com/ ",
                    "last_checked_at_unix_ms": 42
                }
            }
        }),
        "updates-disable",
    );
    assert_eq!(
        updated["changed_fields"],
        json!([
            "updates.auto_update",
            "updates.channel",
            "updates.download_route",
            "updates.last_checked_at_unix_ms"
        ])
    );
    assert_eq!(updated["settings"]["updates"]["auto_update"], false);
    assert_eq!(updated["settings"]["updates"]["channel"], "preview");
    assert_eq!(
        updated["settings"]["updates"]["download_route"],
        "https://mirror.example.com/"
    );
    assert_eq!(
        updated["settings"]["updates"]["last_checked_at_unix_ms"],
        42
    );

    let reset = invoke(
        &mut api,
        "settings_reset",
        json!({
            "groups": ["updates"],
            "expected_revision": updated["settings"]["revision"]
        }),
        "updates-reset",
    );
    assert_eq!(reset["reset_groups"], json!(["updates"]));
    assert_eq!(reset["settings"]["updates"]["auto_update"], true);
    assert_eq!(reset["settings"]["updates"]["channel"], "auto");
    assert_eq!(reset["settings"]["updates"]["download_route"], "");
    assert_eq!(reset["settings"]["updates"]["last_checked_at_unix_ms"], 0);

    let mut replacement = reset["settings"].clone();
    replacement["updates"]["auto_update"] = json!(false);
    replacement["updates"]["channel"] = json!("stable");
    replacement["updates"]["download_route"] = json!("127.0.0.1:7890");
    let replaced = invoke(
        &mut api,
        "settings_update",
        json!({
            "expected_revision": replacement["revision"],
            "mode": "replace",
            "settings": replacement.clone()
        }),
        "updates-replace",
    );
    assert_eq!(replaced["settings"]["updates"]["auto_update"], false);
    assert_eq!(replaced["settings"]["updates"]["channel"], "stable");
    assert_eq!(
        replaced["settings"]["updates"]["download_route"],
        "127.0.0.1:7890"
    );

    let mut incomplete = replacement;
    incomplete.as_object_mut().unwrap().remove("updates");
    let error = api
        .invoke(
            "settings_update",
            json!({
                "expected_revision": replaced["settings"]["revision"],
                "mode": "replace",
                "settings": incomplete
            }),
            context("updates-replace-incomplete"),
        )
        .expect_err("replace mode requires the updates group");
    assert_eq!(error.code, "settings_invalid_value");
    cleanup(&root);
}
