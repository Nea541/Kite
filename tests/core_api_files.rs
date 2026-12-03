use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, CoreErrorKind, CoreRequest, ExecutionContext};
use serde_json::{Value, json};

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-core-files-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create temporary root");
    root
}

fn context(key: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("files-test-{key}"),
        idempotency_key: Some(key.to_string()),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn read_only_context() -> ExecutionContext {
    ExecutionContext {
        read_only: true,
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn operation_id(result: &kite_core::core_api::CoreResult) -> String {
    result.data["operation_id"]
        .as_str()
        .expect("operation id")
        .to_string()
}

fn wait(api: &mut CoreApi, operation_id: &str) -> Value {
    let result = api
        .invoke(
            "files_operation_status",
            json!({
                "operation_id": operation_id,
                "wait_ms": 30_000,
            }),
            ExecutionContext {
                trace_id: "files-test-wait".to_string(),
                ..ExecutionContext::default()
            },
        )
        .expect("files operation status");
    result.data
}

fn terminal_state(data: &Value) -> &str {
    data["state"].as_str().expect("snapshot state")
}

#[test]
fn copy_file_and_nested_directory_complete_with_progress() {
    let root = temporary_root("copy-success");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    let file = root.join("one.txt");
    fs::write(&file, b"hello").expect("write file");
    let directory = root.join("tree");
    fs::create_dir_all(directory.join("nested")).expect("create nested tree");
    fs::write(directory.join("nested").join("two.bin"), vec![7_u8; 8192])
        .expect("write nested file");

    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "files_copy",
            json!({
                "sources": [file.to_string_lossy(), directory.to_string_lossy()],
                "destination": destination.to_string_lossy(),
                "conflict_policy": "error"
            }),
            context("copy-success"),
        )
        .expect("start copy");
    assert!(
        !started.changed,
        "accepted async operation does not count as changed"
    );
    assert!(!started.idempotent_replay);
    let id = operation_id(&started);
    let snapshot = wait(&mut api, &id);

    assert_eq!(terminal_state(&snapshot), "completed", "{snapshot}");
    assert_eq!(snapshot["summary"]["copied"], 2);
    assert_eq!(snapshot["summary"]["failed"], 0);
    assert_eq!(fs::read(destination.join("one.txt")).unwrap(), b"hello");
    assert_eq!(
        fs::read(destination.join("tree").join("nested").join("two.bin")).unwrap(),
        vec![7_u8; 8192]
    );
    assert_eq!(
        snapshot["progress"]["completed_items"],
        snapshot["totals"]["items"]
    );
    assert_eq!(
        snapshot["progress"]["completed_bytes"],
        snapshot["totals"]["bytes"]
    );

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn unique_and_error_conflict_policies_are_authoritative() {
    let root = temporary_root("conflicts");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    fs::write(destination.join("report.txt"), b"original").expect("write existing target");
    let source = root.join("report.txt");
    fs::write(&source, b"replacement-candidate").expect("write source");

    let mut unique_api = CoreApi::new();
    let unique = unique_api
        .invoke(
            "files_copy",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": destination.to_string_lossy(),
                "conflict_policy": "unique"
            }),
            context("unique-conflict"),
        )
        .expect("start unique copy");
    let unique_snapshot = wait(&mut unique_api, &operation_id(&unique));
    assert_eq!(terminal_state(&unique_snapshot), "completed");
    assert_eq!(unique_snapshot["summary"]["conflicts"], 1);
    assert_eq!(
        fs::read(destination.join("report.txt")).unwrap(),
        b"original"
    );
    let unique_destination = unique_snapshot["items"][0]["destination"]
        .as_str()
        .expect("unique destination");
    assert!(unique_destination.contains("副本"));
    assert_eq!(
        fs::read(unique_destination).unwrap(),
        b"replacement-candidate"
    );

    let mut error_api = CoreApi::new();
    let error = error_api
        .invoke(
            "files_copy",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": destination.to_string_lossy(),
                "conflict_policy": "error"
            }),
            context("error-conflict"),
        )
        .expect("start error-policy copy");
    let error_snapshot = wait(&mut error_api, &operation_id(&error));
    assert_eq!(terminal_state(&error_snapshot), "failed");
    assert_eq!(error_snapshot["items"][0]["error"]["code"], "target_exists");
    assert_eq!(
        fs::read(destination.join("report.txt")).unwrap(),
        b"original"
    );

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn replace_requires_confirmation_and_rechecks_the_target() {
    let root = temporary_root("replace");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    let source = root.join("source.txt");
    let target = destination.join("source.txt");
    fs::write(&source, b"new").expect("write source");
    fs::write(&target, b"old").expect("write target");

    let mut api = CoreApi::new();
    let unconfirmed = api
        .invoke(
            "files_copy",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": destination.to_string_lossy(),
                "conflict_policy": "replace"
            }),
            ExecutionContext {
                idempotency_key: Some("replace-unconfirmed".to_string()),
                ..ExecutionContext::default()
            },
        )
        .expect_err("unconfirmed replace must fail");
    assert_eq!(unconfirmed.code, "confirmation_required");
    assert_eq!(fs::read(&target).unwrap(), b"old");

    let started = api
        .invoke(
            "files_copy",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": destination.to_string_lossy(),
                "conflict_policy": "replace"
            }),
            context("replace-confirmed"),
        )
        .expect("start confirmed replace");
    let snapshot = wait(&mut api, &operation_id(&started));
    assert_eq!(terminal_state(&snapshot), "completed", "{snapshot}");
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(snapshot["summary"]["conflicts"], 1);

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn delete_enforces_read_only_and_confirmation_then_deletes_permanently() {
    let root = temporary_root("delete");
    let target = root.join("remove-me.txt");
    fs::write(&target, b"delete").expect("write target");

    let mut api = CoreApi::new();
    let read_only = api
        .invoke(
            "files_delete",
            json!({ "paths": [target.to_string_lossy()], "mode": "permanent" }),
            read_only_context(),
        )
        .expect_err("read-only delete must fail");
    assert_eq!(read_only.kind, CoreErrorKind::Forbidden);
    assert_eq!(read_only.code, "read_only_mode");
    assert!(target.exists());

    let unconfirmed = api
        .invoke(
            "files_delete",
            json!({ "paths": [target.to_string_lossy()], "mode": "permanent" }),
            ExecutionContext {
                idempotency_key: Some("delete-unconfirmed".to_string()),
                ..ExecutionContext::default()
            },
        )
        .expect_err("delete must require confirmation");
    assert_eq!(unconfirmed.code, "confirmation_required");
    assert!(target.exists());

    let started = api
        .invoke(
            "files_delete",
            json!({ "paths": [target.to_string_lossy()], "mode": "permanent" }),
            context("delete-confirmed"),
        )
        .expect("start confirmed delete");
    let snapshot = wait(&mut api, &operation_id(&started));
    assert_eq!(terminal_state(&snapshot), "completed", "{snapshot}");
    assert_eq!(snapshot["summary"]["deleted"], 1);
    assert!(!target.exists());

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn rename_is_synchronous_and_changed_tracks_real_effect() {
    let root = temporary_root("rename");
    let source = root.join("before.txt");
    fs::write(&source, b"content").expect("write source");
    let mut api = CoreApi::new();

    let renamed = api
        .invoke(
            "files_rename",
            json!({ "source": source.to_string_lossy(), "new_name": "after.txt" }),
            context("rename-effective"),
        )
        .expect("rename");
    assert!(renamed.changed);
    assert_eq!(renamed.data["state"], "completed");
    assert_eq!(renamed.data["summary"]["renamed"], 1);
    assert!(!source.exists());
    assert!(root.join("after.txt").exists());

    let unchanged = api
        .invoke(
            "files_rename",
            json!({ "source": root.join("after.txt").to_string_lossy(), "new_name": "after.txt" }),
            context("rename-unchanged"),
        )
        .expect("unchanged rename");
    assert!(!unchanged.changed);
    assert_eq!(unchanged.data["state"], "completed");
    assert_eq!(unchanged.data["summary"]["skipped"], 1);
    assert_eq!(unchanged.data["items"][0]["reason"], "unchanged_name");

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn operation_cancel_is_cooperative_and_idempotent() {
    let root = temporary_root("cancel");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    for index in 0..64 {
        fs::write(
            root.join(format!("source-{index}.bin")),
            vec![index as u8; 1024 * 1024],
        )
        .expect("write cancellation fixture");
    }
    let sources = (0..64)
        .map(|index| {
            root.join(format!("source-{index}.bin"))
                .to_string_lossy()
                .to_string()
        })
        .collect::<Vec<_>>();
    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "files_copy",
            json!({
                "sources": sources,
                "destination": destination.to_string_lossy(),
                "conflict_policy": "error"
            }),
            context("cancel-operation"),
        )
        .expect("start cancellable copy");
    let id = operation_id(&started);
    let first_cancel = api
        .invoke(
            "files_operation_cancel",
            json!({ "operation_id": id }),
            ExecutionContext {
                trace_id: "files-test-cancel".to_string(),
                ..ExecutionContext::default()
            },
        )
        .expect("request cancellation");
    assert!(first_cancel.changed);
    let second_cancel = api
        .invoke(
            "files_operation_cancel",
            json!({ "operation_id": id }),
            ExecutionContext {
                trace_id: "files-test-cancel-again".to_string(),
                ..ExecutionContext::default()
            },
        )
        .expect("repeat cancellation");
    assert!(!second_cancel.changed);
    let snapshot = wait(&mut api, &id);
    assert_eq!(terminal_state(&snapshot), "cancelled", "{snapshot}");
    assert_eq!(snapshot["cancel_requested"], true);
    assert_eq!(snapshot["recovery"]["resumable"], false);

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn status_paging_and_idempotent_replay_share_the_same_operation() {
    let root = temporary_root("idempotency");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    let source = root.join("source.txt");
    fs::write(&source, b"idempotent").expect("write source");
    let arguments = json!({
        "sources": [source.to_string_lossy()],
        "destination": destination.to_string_lossy()
    });
    let mut api = CoreApi::new();
    let first = api
        .invoke("files_copy", arguments.clone(), context("idempotent-copy"))
        .expect("first copy");
    let id = operation_id(&first);
    let snapshot = wait(&mut api, &id);
    assert_eq!(terminal_state(&snapshot), "completed");

    let replay = api
        .invoke("files_copy", arguments, context("idempotent-copy"))
        .expect("idempotent replay");
    assert!(replay.idempotent_replay);
    assert!(!replay.changed);
    assert_eq!(operation_id(&replay), id);
    assert_eq!(replay.data["state"], "accepted");

    let paged = api
        .invoke(
            "files_operation_status",
            json!({ "operation_id": id, "include_items": false }),
            ExecutionContext {
                read_only: true,
                trace_id: "files-test-status".to_string(),
                ..ExecutionContext::default()
            },
        )
        .expect("read-only status");
    assert_eq!(paged.data["summary"]["copied"], 1);
    assert!(paged.data.get("items").is_none());

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn partial_failure_keeps_successful_items_and_retryable_sources() {
    let root = temporary_root("partial");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    fs::write(destination.join("a.txt"), b"existing").expect("write conflict target");
    let source_a = root.join("a.txt");
    let source_b = root.join("b.txt");
    fs::write(&source_a, b"a").expect("write a");
    fs::write(&source_b, b"b").expect("write b");

    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "files_copy",
            json!({
                "sources": [source_a.to_string_lossy(), source_b.to_string_lossy()],
                "destination": destination.to_string_lossy(),
                "conflict_policy": "error"
            }),
            context("partial-copy"),
        )
        .expect("start partial copy");
    let snapshot = wait(&mut api, &operation_id(&started));
    assert_eq!(terminal_state(&snapshot), "partial", "{snapshot}");
    assert_eq!(snapshot["summary"]["completed"], 1);
    assert_eq!(snapshot["summary"]["failed"], 1);
    assert_eq!(snapshot["items"][0]["error"]["code"], "target_exists");
    assert_eq!(
        snapshot["recovery"]["retryable_sources"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(fs::read(destination.join("b.txt")).unwrap(), b"b");

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn typed_request_and_cli_friendly_command_use_the_same_capability() {
    let root = temporary_root("typed-cli");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    let source = root.join("source.txt");
    fs::write(&source, b"typed").expect("write source");

    let mut api = CoreApi::new();
    let typed = api
        .invoke_request(
            CoreRequest::FilesCopy {
                sources: vec![source.to_string_lossy().to_string()],
                destination: destination.to_string_lossy().to_string(),
                working_directory: None,
                recursive: Some(true),
                conflict_policy: Some("error".to_string()),
            },
            context("typed-copy"),
        )
        .expect("typed files copy");
    let typed_snapshot = wait(&mut api, &operation_id(&typed));
    assert_eq!(terminal_state(&typed_snapshot), "completed");

    let cli_destination = root.join("cli-destination");
    fs::create_dir(&cli_destination).expect("create cli destination");
    let cli_source = root.join("cli-source.txt");
    fs::write(&cli_source, b"cli").expect("write cli source");
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "files",
            "copy",
            cli_source.to_str().unwrap(),
            "--destination",
            cli_destination.to_str().unwrap(),
            "--conflict-policy",
            "error",
        ])
        .output()
        .expect("run files CLI");
    assert!(
        output.status.success(),
        "cli stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_result: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(cli_result["data"]["state"], "completed");
    assert_eq!(cli_result["changed"], false);
    assert_eq!(
        fs::read(cli_destination.join("cli-source.txt")).unwrap(),
        b"cli"
    );

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn move_same_directory_is_skipped_without_duplicate_work() {
    let root = temporary_root("move-same-dir");
    let source = root.join("move-me.txt");
    fs::write(&source, b"move").expect("write source");
    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "files_move",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": root.to_string_lossy(),
                "conflict_policy": "error"
            }),
            context("move-same-dir"),
        )
        .expect("start same-dir move");
    let snapshot = wait(&mut api, &operation_id(&started));
    assert_eq!(terminal_state(&snapshot), "completed");
    assert_eq!(snapshot["summary"]["skipped"], 1);
    assert_eq!(snapshot["items"][0]["reason"], "already_at_destination");
    assert!(source.exists());

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn mcp_files_calls_share_idempotency_and_confirmation_guards() {
    let root = temporary_root("mcp");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");
    let source = root.join("source.txt");
    fs::write(&source, b"mcp").expect("write source");

    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");
    let requests = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "files_copy",
                "arguments": {
                    "sources": [source.to_string_lossy()],
                    "destination": destination.to_string_lossy()
                },
                "_meta": { "confirmed": true }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "files_delete",
                "arguments": {
                    "paths": [source.to_string_lossy()],
                    "mode": "permanent"
                },
                "_meta": { "idempotencyKey": "mcp-delete-without-confirm" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "files_copy",
                "arguments": {
                    "sources": [source.to_string_lossy()],
                    "destination": destination.to_string_lossy()
                },
                "_meta": {
                    "confirmed": true,
                    "traceId": "mcp-files-copy",
                    "idempotencyKey": "mcp-files-copy-1"
                }
            }
        }),
    ];
    for request in requests {
        writeln!(stdin, "{request}").expect("write MCP request");
    }
    drop(stdin);
    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("MCP response")).expect("JSON"))
        .collect::<Vec<_>>();
    assert!(child.wait().expect("wait for MCP server").success());
    assert_eq!(
        responses[1]["result"]["structuredContent"]["error"]["code"],
        "invalid_arguments"
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["error"]["code"],
        "confirmation_required"
    );
    assert_eq!(responses[3]["result"]["isError"], false);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["data"]["kind"],
        "copy"
    );
    assert!(
        responses[3]["result"]["structuredContent"]["recovery_point"]
            .as_str()
            .is_some_and(|value| value.starts_with("op_"))
    );

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn path_safety_duplicate_sources_and_recursive_requirement_are_enforced() {
    let root = temporary_root("safety");
    let source = root.join("source");
    let destination = source.join("inside");
    fs::create_dir_all(&destination).expect("create nested destination");
    fs::write(source.join("a.txt"), b"a").expect("write source");

    let mut api = CoreApi::new();
    let inside = api
        .invoke(
            "files_copy",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": destination.to_string_lossy()
            }),
            context("inside-source"),
        )
        .expect_err("copy into source must fail before side effects");
    assert_eq!(inside.code, "destination_inside_source");
    assert!(!destination.join("source").exists());

    let empty_destination = root.join("empty-destination");
    fs::create_dir(&empty_destination).expect("create empty destination");
    let duplicate = api
        .invoke(
            "files_copy",
            json!({
                "sources": [source.to_string_lossy(), source.to_string_lossy()],
                "destination": empty_destination.to_string_lossy(),
                "recursive": false
            }),
            context("duplicate-recursive"),
        )
        .expect("start duplicate recursive copy");
    let snapshot = wait(&mut api, &operation_id(&duplicate));
    assert_eq!(snapshot["totals"]["sources"], 1);
    assert_eq!(snapshot["items"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["items"][0]["error"]["code"], "recursive_required");
    assert!(!empty_destination.join("source").exists());

    fs::remove_dir_all(root).expect("cleanup");
}

#[cfg(unix)]
#[test]
fn symlink_source_is_rejected_without_traversal_or_partial_target() {
    use std::os::unix::fs::symlink;

    let root = temporary_root("symlink");
    let real = root.join("real");
    fs::create_dir(&real).expect("create real directory");
    fs::write(real.join("payload.txt"), b"payload").expect("write payload");
    let link = root.join("link");
    symlink(&real, &link).expect("create symlink");
    let destination = root.join("destination");
    fs::create_dir(&destination).expect("create destination");

    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "files_copy",
            json!({
                "sources": [link.to_string_lossy()],
                "destination": destination.to_string_lossy()
            }),
            context("symlink-copy"),
        )
        .expect("start symlink copy");
    let snapshot = wait(&mut api, &operation_id(&started));
    assert_eq!(terminal_state(&snapshot), "failed");
    assert_eq!(snapshot["items"][0]["error"]["code"], "symlink_unsupported");
    assert!(!destination.join("link").exists());

    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn files_create_uses_core_validation_and_is_read_only_safe() {
    let root = temporary_root("create");
    let mut api = CoreApi::new();

    let denied = api
        .invoke(
            "files_create",
            json!({ "parent": root.to_string_lossy(), "name": "blocked.txt", "kind": "file" }),
            read_only_context(),
        )
        .expect_err("read-only create must fail");
    assert_eq!(denied.code, "read_only_mode");
    assert!(!root.join("blocked.txt").exists());

    let file = api
        .invoke(
            "files_create",
            json!({ "parent": root.to_string_lossy(), "name": "new.txt", "kind": "file" }),
            context("create-file"),
        )
        .expect("create file");
    assert!(file.changed);
    assert_eq!(file.data["kind"], "file");
    assert!(root.join("new.txt").is_file());

    let directory = api
        .invoke(
            "files_create",
            json!({ "parent": root.to_string_lossy(), "name": "new-folder", "kind": "directory" }),
            context("create-directory"),
        )
        .expect("create directory");
    assert!(directory.changed);
    assert!(root.join("new-folder").is_dir());

    let invalid = api
        .invoke(
            "files_create",
            json!({ "parent": root.to_string_lossy(), "name": "bad/name", "kind": "file" }),
            context("create-invalid"),
        )
        .expect_err("invalid name must fail");
    assert_eq!(invalid.kind, CoreErrorKind::InvalidInput);

    let missing_open = api
        .invoke(
            "files_open",
            json!({ "path": root.join("missing.txt").to_string_lossy() }),
            context("open-missing"),
        )
        .expect_err("missing path must fail");
    assert_eq!(missing_open.code, "files_open");

    fs::remove_dir_all(root).expect("cleanup");
}
