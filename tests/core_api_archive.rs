use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::Compression as GzCompression;
use flate2::write::GzEncoder;
use kite_core::core_api::{CoreApi, CoreError, CoreErrorKind, CoreResult, ExecutionContext};
use serde_json::{Value, json};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-core-archive-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create temp root");
    root
}

fn fixture_tree(root: &Path) -> PathBuf {
    let source = root.join("sample");
    fs::create_dir_all(source.join("nested")).expect("nested fixture");
    fs::create_dir_all(source.join("empty-dir")).expect("empty dir fixture");
    fs::create_dir_all(source.join("unicode")).expect("unicode fixture");
    fs::write(source.join("hello.txt"), b"hello\n").expect("hello fixture");
    fs::write(source.join("empty.txt"), b"").expect("empty file fixture");
    fs::write(source.join("nested/data.txt"), b"data\n").expect("data fixture");
    fs::write(source.join("unicode/你好.txt"), "unicode\n".as_bytes()).expect("unicode file");
    let fixed = UNIX_EPOCH + Duration::from_secs(1_704_067_200);
    for path in [
        source.join("hello.txt"),
        source.join("empty.txt"),
        source.join("nested/data.txt"),
        source.join("unicode/你好.txt"),
    ] {
        let file = fs::OpenOptions::new()
            .read(true)
            .open(path)
            .expect("open fixture metadata handle");
        let _ = file.set_times(fs::FileTimes::new().set_modified(fixed).set_accessed(fixed));
    }
    source
}

fn confirmed_context() -> ExecutionContext {
    ExecutionContext {
        trace_id: "archive-test".to_string(),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn invoke_terminal(
    api: &mut CoreApi,
    tool: &str,
    arguments: Value,
    context: ExecutionContext,
) -> CoreResult {
    let result = api
        .invoke(tool, arguments, context.clone())
        .expect("archive start request");
    let operation_id = result.data["operation"]["operation_id"]
        .as_str()
        .expect("operation id")
        .to_string();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let status = api
            .invoke(
                "archive_status",
                json!({
                    "operation_id": operation_id,
                    "after_event_seq": 0,
                    "wait_ms": 30_000,
                }),
                context.clone(),
            )
            .expect("archive status");
        let state = status.data["operation"]["state"]
            .as_str()
            .expect("operation state");
        if matches!(state, "succeeded" | "failed" | "cancelled" | "timed_out") {
            return status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "operation did not finish"
        );
    }
}

fn operation_error(result: &CoreResult) -> &Value {
    &result.data["operation"]["error"]
}

fn create_archive(
    api: &mut CoreApi,
    source: &Path,
    destination: &Path,
    format: &str,
    overwrite: &str,
) -> CoreResult {
    invoke_terminal(
        api,
        "archive_create",
        json!({
            "sources": [source.to_string_lossy()],
            "destination_mode": "exact",
            "destination": destination.to_string_lossy(),
            "format": format,
            "overwrite": overwrite,
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    )
}

fn list_archive(api: &mut CoreApi, source: &Path, format: &str, max_entries: u64) -> CoreResult {
    invoke_terminal(
        api,
        "archive_list",
        json!({
            "source": source.to_string_lossy(),
            "format": format,
            "max_entries": max_entries,
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    )
}

fn extract_archive(
    api: &mut CoreApi,
    source: &Path,
    destination: &Path,
    format: &str,
    overwrite: &str,
) -> CoreResult {
    invoke_terminal(
        api,
        "archive_extract",
        json!({
            "source": source.to_string_lossy(),
            "format": format,
            "destination_mode": "explicit_directory",
            "destination_directory": destination.to_string_lossy(),
            "overwrite": overwrite,
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    )
}

fn assert_round_trip(api: &mut CoreApi, format: &str, extension: &str) {
    let root = temporary_root(&format!("roundtrip-{format}"));
    let source = fixture_tree(&root);
    let archive = root.join(format!("sample-v1.{extension}"));
    let created = create_archive(api, &source, &archive, format, "fail");
    assert_eq!(created.data["operation"]["state"], "succeeded");
    assert_eq!(created.data["operation"]["result"]["file_count"], 4);
    assert_eq!(created.data["operation"]["result"]["directory_count"], 4);
    assert_eq!(
        created.data["operation"]["result"]["top_level_entries"],
        json!(["sample"])
    );
    assert!(archive.is_file());

    let listed = list_archive(api, &archive, format, 100);
    assert_eq!(listed.data["operation"]["state"], "succeeded");
    let entries = listed.data["operation"]["result"]["entries"]
        .as_array()
        .expect("entries");
    let paths = entries
        .iter()
        .map(|entry| entry["path"].as_str().expect("entry path"))
        .collect::<Vec<_>>();
    assert!(paths.windows(2).all(|window| window[0] <= window[1]));
    assert!(paths.contains(&"sample/unicode/你好.txt"));
    assert_eq!(listed.data["operation"]["result"]["entry_count"], 8);

    let destination = root.join("extracted");
    let extracted = extract_archive(api, &archive, &destination, format, "fail");
    assert_eq!(extracted.data["operation"]["state"], "succeeded");
    assert_eq!(
        fs::read(destination.join("sample/hello.txt")).unwrap(),
        b"hello\n"
    );
    assert_eq!(fs::read(destination.join("sample/empty.txt")).unwrap(), b"");
    assert_eq!(
        fs::read(destination.join("sample/nested/data.txt")).unwrap(),
        b"data\n"
    );
    assert_eq!(
        fs::read(destination.join("sample/unicode/你好.txt")).unwrap(),
        "unicode\n".as_bytes()
    );
    assert!(destination.join("sample/empty-dir").is_dir());
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn zip_create_list_extract_round_trip() {
    assert_round_trip(&mut CoreApi::new(), "zip", "zip");
}

#[test]
fn tar_gz_create_list_extract_round_trip() {
    assert_round_trip(&mut CoreApi::new(), "tar_gz", "tar.gz");
}

#[test]
fn large_incompressible_file_creates_a_parallel_stored_zip_round_trip() {
    let root = temporary_root("large-incompressible");
    let source = root.join("large.bin");
    let mut bytes = vec![0u8; 8 * 1024 * 1024 + 256 * 1024];
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    fs::write(&source, &bytes).expect("write large fixture");

    let archive = root.join("large.zip");
    let mut api = CoreApi::new();
    let created = create_archive(&mut api, &source, &archive, "zip", "fail");
    assert_eq!(created.data["operation"]["state"], "succeeded");
    assert!(archive.is_file());
    assert_eq!(
        fs::metadata(&archive).expect("archive metadata").len(),
        bytes.len() as u64 + 116
    );

    let destination = root.join("extracted");
    let extracted = extract_archive(&mut api, &archive, &destination, "zip", "fail");
    assert_eq!(extracted.data["operation"]["state"], "succeeded");
    assert_eq!(
        fs::read(destination.join("large.bin")).expect("read extracted file"),
        bytes
    );
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn list_paginates_with_a_stale_safe_cursor() {
    let root = temporary_root("pagination");
    let source = fixture_tree(&root);
    let archive = root.join("sample.zip");
    assert_eq!(
        create_archive(&mut CoreApi::new(), &source, &archive, "zip", "fail").data["operation"]["state"],
        "succeeded"
    );
    let mut api = CoreApi::new();
    let first = invoke_terminal(
        &mut api,
        "archive_list",
        json!({
            "source": archive.to_string_lossy(),
            "format": "zip",
            "max_entries": 3,
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    );
    assert_eq!(first.data["operation"]["result"]["truncated"], true);
    let cursor = first.data["operation"]["result"]["next_cursor"]
        .as_str()
        .expect("next cursor")
        .to_string();
    let second = invoke_terminal(
        &mut api,
        "archive_list",
        json!({
            "source": archive.to_string_lossy(),
            "format": "zip",
            "max_entries": 3,
            "cursor": cursor,
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    );
    assert_eq!(second.data["operation"]["state"], "succeeded");
    let first_paths = first.data["operation"]["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    let second_paths = second.data["operation"]["result"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(second_paths.iter().all(|path| !first_paths.contains(path)));
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn create_conflict_replace_and_unique_preserve_contract() {
    let root = temporary_root("overwrite");
    let source = fixture_tree(&root);
    let archive = root.join("sample.zip");
    let first = create_archive(&mut CoreApi::new(), &source, &archive, "zip", "fail");
    assert_eq!(first.data["operation"]["state"], "succeeded");
    let original = fs::read(&archive).unwrap();

    let conflict = create_archive(&mut CoreApi::new(), &source, &archive, "zip", "fail");
    assert_eq!(conflict.data["operation"]["state"], "failed");
    assert_eq!(
        operation_error(&conflict)["code"],
        "archive_destination_conflict"
    );
    assert_eq!(fs::read(&archive).unwrap(), original);

    let unique = create_archive(&mut CoreApi::new(), &source, &archive, "zip", "unique");
    assert_eq!(unique.data["operation"]["state"], "succeeded");
    assert!(root.join("sample (1).zip").is_file());
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn read_only_confirmation_and_extract_conflict_are_enforced_by_core() {
    let root = temporary_root("policy");
    let source = fixture_tree(&root);
    let archive = root.join("sample.zip");
    assert_eq!(
        create_archive(&mut CoreApi::new(), &source, &archive, "zip", "fail").data["operation"]["state"],
        "succeeded"
    );
    let mut api = CoreApi::new();
    let read_only = api
        .invoke(
            "archive_create",
            json!({
                "sources": [source.to_string_lossy()],
                "destination": root.join("blocked.zip").to_string_lossy(),
                "format": "zip",
            }),
            ExecutionContext {
                read_only: true,
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .expect_err("read-only create must fail");
    assert_eq!(read_only.code, "read_only_mode");
    assert_eq!(read_only.kind, CoreErrorKind::Forbidden);

    let unconfirmed = api
        .invoke(
            "archive_extract",
            json!({
                "source": archive.to_string_lossy(),
                "destination_mode": "auto_folder",
            }),
            ExecutionContext::default(),
        )
        .expect_err("unconfirmed extract must fail");
    assert_eq!(unconfirmed.code, "confirmation_required");

    let list = invoke_terminal(
        &mut api,
        "archive_list",
        json!({ "source": archive.to_string_lossy(), "wait_ms": 30_000 }),
        ExecutionContext {
            read_only: true,
            ..ExecutionContext::default()
        },
    );
    assert_eq!(list.data["operation"]["state"], "succeeded");

    let destination = root.join("collision");
    fs::create_dir_all(destination.join("sample")).unwrap();
    fs::write(destination.join("sample/hello.txt"), b"keep\n").unwrap();
    let conflict = extract_archive(&mut api, &archive, &destination, "zip", "fail");
    assert_eq!(conflict.data["operation"]["state"], "failed");
    assert_eq!(
        operation_error(&conflict)["code"],
        "archive_destination_conflict"
    );
    assert_eq!(
        fs::read(destination.join("sample/hello.txt")).unwrap(),
        b"keep\n"
    );
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn unsafe_archive_is_rejected_before_writing() {
    let root = temporary_root("unsafe");
    let archive_path = root.join("unsafe.zip");
    let file = fs::File::create(&archive_path).unwrap();
    let mut writer = ZipWriter::new(file);
    writer
        .start_file(
            "../escape.txt",
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
    writer.write_all(b"escape").unwrap();
    writer.finish().unwrap();

    let mut api = CoreApi::new();
    let listed = invoke_terminal(
        &mut api,
        "archive_list",
        json!({ "source": archive_path.to_string_lossy(), "wait_ms": 30_000 }),
        confirmed_context(),
    );
    assert_eq!(listed.data["operation"]["state"], "failed");
    assert_eq!(operation_error(&listed)["code"], "archive_unsafe_path");
    let destination = root.join("out");
    let extracted = extract_archive(&mut api, &archive_path, &destination, "zip", "fail");
    assert_eq!(extracted.data["operation"]["state"], "failed");
    assert_eq!(operation_error(&extracted)["code"], "archive_unsafe_path");
    assert!(!destination.exists());
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn path_collision_symlink_and_limit_errors_are_stable() {
    let root = temporary_root("archive-errors");
    let duplicate_path = root.join("collision.zip");
    let mut duplicate = ZipWriter::new(fs::File::create(&duplicate_path).unwrap());
    for (name, value) in [
        ("Readme.txt", b"one".as_slice()),
        ("README.txt", b"two".as_slice()),
    ] {
        duplicate
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
        duplicate.write_all(value).unwrap();
    }
    duplicate.finish().unwrap();
    let mut api = CoreApi::new();
    let duplicate_result = invoke_terminal(
        &mut api,
        "archive_list",
        json!({ "source": duplicate_path.to_string_lossy(), "wait_ms": 30_000 }),
        confirmed_context(),
    );
    assert_eq!(duplicate_result.data["operation"]["state"], "failed");
    assert_eq!(
        operation_error(&duplicate_result)["code"],
        "archive_path_collision"
    );

    let symlink_path = root.join("symlink.tar.gz");
    let encoder = GzEncoder::new(
        fs::File::create(&symlink_path).unwrap(),
        GzCompression::default(),
    );
    let mut symlink = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_path("link.txt").unwrap();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_link_name("target.txt").unwrap();
    header.set_size(0);
    header.set_mode(0o777);
    header.set_cksum();
    symlink
        .append_data(&mut header, "link.txt", std::io::empty())
        .unwrap();
    symlink.into_inner().unwrap().finish().unwrap();
    let symlink_result = invoke_terminal(
        &mut api,
        "archive_list",
        json!({ "source": symlink_path.to_string_lossy(), "wait_ms": 30_000 }),
        confirmed_context(),
    );
    assert_eq!(symlink_result.data["operation"]["state"], "failed");
    assert_eq!(
        operation_error(&symlink_result)["code"],
        "archive_symlink_unsupported"
    );

    let source = fixture_tree(&root);
    let archive = root.join("limited.zip");
    assert_eq!(
        create_archive(&mut api, &source, &archive, "zip", "fail").data["operation"]["state"],
        "succeeded"
    );
    let limited = invoke_terminal(
        &mut api,
        "archive_list",
        json!({
            "source": archive.to_string_lossy(),
            "limits": { "max_entries": 3 },
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    );
    assert_eq!(limited.data["operation"]["state"], "failed");
    assert_eq!(operation_error(&limited)["code"], "archive_limit_exceeded");
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn timeout_marks_operation_timed_out_and_cleans_staging() {
    let root = temporary_root("timeout");
    let source = root.join("large");
    fs::create_dir_all(&source).unwrap();
    let large = source.join("large.bin");
    let file = fs::File::create(&large).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    drop(file);
    let archive = root.join("large.zip");
    let result = invoke_terminal(
        &mut CoreApi::new(),
        "archive_create",
        json!({
            "sources": [source.to_string_lossy()],
            "destination_mode": "exact",
            "destination": archive.to_string_lossy(),
            "format": "zip",
            "operation_timeout_ms": 1,
            "wait_ms": 30_000,
        }),
        confirmed_context(),
    );
    assert_eq!(result.data["operation"]["state"], "timed_out");
    assert_eq!(operation_error(&result)["code"], "archive_timeout");
    assert!(!archive.exists());
    let staging = result.data["operation"]["partial"]["staging_paths"]
        .as_array()
        .unwrap();
    assert!(staging.is_empty());
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn cancellation_is_accepted_at_a_safe_checkpoint() {
    let root = temporary_root("cancel");
    let source = root.join("large");
    fs::create_dir_all(&source).unwrap();
    let large = source.join("large.bin");
    let file = fs::File::create(&large).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    drop(file);
    let archive = root.join("large.tar.gz");
    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "archive_create",
            json!({
                "sources": [source.to_string_lossy()],
                "destination_mode": "exact",
                "destination": archive.to_string_lossy(),
                "format": "tar_gz",
                "wait_ms": 0,
            }),
            confirmed_context(),
        )
        .unwrap();
    let operation_id = started.data["operation"]["operation_id"]
        .as_str()
        .unwrap()
        .to_string();
    let cancelled = api
        .invoke(
            "archive_cancel",
            json!({ "operation_id": operation_id, "wait_ms": 30_000 }),
            confirmed_context(),
        )
        .unwrap();
    assert_eq!(cancelled.data["cancel_result"], "requested");
    assert!(cancelled.changed);
    let state = cancelled.data["operation"]["state"].as_str().unwrap();
    assert!(
        matches!(state, "cancelled" | "succeeded"),
        "unexpected cancellation race state: {state}"
    );
    if state == "cancelled" {
        assert!(!archive.exists());
    }
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn typed_archive_request_uses_the_shared_contract() {
    let root = temporary_root("typed");
    let source = fixture_tree(&root);
    let archive = root.join("typed.zip");
    let mut api = CoreApi::new();
    let result = api
        .invoke_request(
            kite_core::core_api::CoreRequest::ArchiveCreate {
                sources: vec![source.to_string_lossy().to_string()],
                destination_mode: Some("exact".to_string()),
                destination: Some(archive.to_string_lossy().to_string()),
                format: "zip".to_string(),
                path_mode: None,
                include_hidden: None,
                overwrite: Some("fail".to_string()),
                preserve_times: Some(true),
                wait_ms: Some(30_000),
                operation_timeout_ms: None,
                limits: None,
            },
            confirmed_context(),
        )
        .unwrap();
    assert_eq!(result.data["operation"]["state"], "succeeded");
    assert_eq!(
        result.recovery_point.as_deref(),
        result.data["operation"]["operation_id"].as_str()
    );
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn archive_idempotency_key_replays_operation_and_rejects_different_arguments() {
    let root = temporary_root("idempotency");
    let source = fixture_tree(&root);
    let archive = root.join("idempotent.zip");
    let arguments = json!({
        "sources": [source.to_string_lossy()],
        "destination_mode": "exact",
        "destination": archive.to_string_lossy(),
        "format": "zip",
        "wait_ms": 30_000,
    });
    let context = ExecutionContext {
        trace_id: "archive-idempotency".to_string(),
        idempotency_key: Some("archive-create-key".to_string()),
        confirmed: true,
        ..ExecutionContext::default()
    };
    let mut api = CoreApi::new();
    let first = api
        .invoke("archive_create", arguments.clone(), context.clone())
        .unwrap();
    assert!(!first.idempotent_replay);
    assert!(first.changed);
    let operation_id = first.data["operation"]["operation_id"].clone();

    let replay = api
        .invoke("archive_create", arguments, context.clone())
        .unwrap();
    assert!(replay.idempotent_replay);
    assert!(!replay.changed);
    assert_eq!(replay.data["operation"]["operation_id"], operation_id);
    assert_eq!(replay.data["operation"]["state"], "succeeded");

    let conflict = api
        .invoke(
            "archive_create",
            json!({
                "sources": [source.to_string_lossy()],
                "destination_mode": "exact",
                "destination": root.join("different.zip").to_string_lossy(),
                "format": "zip",
            }),
            context,
        )
        .expect_err("different arguments with the same key must conflict");
    assert_eq!(conflict.code, "idempotency_conflict");
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn cli_create_list_and_extract_main_path_without_ui() {
    let root = temporary_root("cli");
    let source = fixture_tree(&root);
    let output_dir = root.join("cli-out");
    fs::create_dir_all(&output_dir).unwrap();
    let archive = output_dir.join("sample.zip");

    let created = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--confirm",
            "archive",
            "create",
            source.to_str().unwrap(),
            "--destination",
            archive.to_str().unwrap(),
            "--format",
            "zip",
        ])
        .output()
        .expect("run CLI archive create");
    assert!(
        created.status.success(),
        "create failed: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let created_json: Value = serde_json::from_slice(&created.stdout).unwrap();
    assert_eq!(created_json["data"]["operation"]["state"], "succeeded");

    let listed = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "archive",
            "list",
            archive.to_str().unwrap(),
            "--format",
            "zip",
            "--max-entries",
            "100",
        ])
        .output()
        .expect("run CLI archive list");
    assert!(
        listed.status.success(),
        "list failed: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let listed_json: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed_json["data"]["operation"]["state"], "succeeded");
    assert_eq!(listed_json["data"]["operation"]["result"]["entry_count"], 8);

    let extracted = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--confirm",
            "archive",
            "extract",
            archive.to_str().unwrap(),
            "--here",
            "--format",
            "zip",
        ])
        .output()
        .expect("run CLI archive extract");
    assert!(
        extracted.status.success(),
        "extract failed: {}",
        String::from_utf8_lossy(&extracted.stderr)
    );
    assert_eq!(
        fs::read(output_dir.join("sample/sample/hello.txt")).unwrap(),
        b"hello\n"
    );
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn mcp_calls_the_same_archive_registry_and_confirmation_guard() {
    let root = temporary_root("mcp");
    let source = fixture_tree(&root);
    let archive = root.join("mcp.zip");
    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    for request in [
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
                "name": "archive_create",
                "arguments": {
                    "sources": [source.to_string_lossy()],
                    "destination_mode": "exact",
                    "destination": archive.to_string_lossy(),
                    "format": "zip",
                    "wait_ms": 30000
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "archive_create",
                "arguments": {
                    "sources": [source.to_string_lossy()],
                    "destination_mode": "exact",
                    "destination": archive.to_string_lossy(),
                    "format": "zip",
                    "wait_ms": 30000
                },
                "_meta": { "confirmed": true }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "archive_list",
                "arguments": {
                    "source": archive.to_string_lossy(),
                    "format": "zip",
                    "wait_ms": 30000
                }
            }
        }),
    ] {
        writeln!(stdin, "{request}").unwrap();
    }
    drop(stdin);
    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert!(child.wait().unwrap().success());
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[1]["result"]["isError"], true);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["error"]["code"],
        "confirmation_required"
    );
    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(
        responses[2]["result"]["structuredContent"]["data"]["operation"]["state"], "succeeded",
        "MCP archive_create response: {}",
        responses[2]
    );
    assert_eq!(responses[3]["result"]["isError"], false);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["data"]["operation"]["result"]["entry_count"],
        8
    );
    fs::remove_dir_all(root).expect("cleanup temp root");
}

#[test]
fn core_error_round_trips_through_json_for_cli_mapping() {
    let error = CoreError::new("archive_destination_conflict", "exists")
        .with_kind(CoreErrorKind::Conflict)
        .retryable(true);
    let value = serde_json::to_value(&error).unwrap();
    let decoded: CoreError = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.code, error.code);
    assert_eq!(decoded.kind, error.kind);
}
