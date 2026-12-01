use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, CoreRequest, ExecutionContext, tool_specs};
use serde_json::{Value, json};

fn temporary_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-core-search-{label}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create temporary root");
    root
}

fn context(label: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("search-test-{label}"),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn read_only_context(label: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("search-test-{label}"),
        read_only: true,
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn invoke(api: &mut CoreApi, tool: &str, arguments: Value) -> Value {
    api.invoke(tool, arguments, context(tool))
        .unwrap_or_else(|error| panic!("{tool} failed: {error}"))
        .data
}

fn cleanup(root: &Path) {
    let _ = fs::remove_dir_all(root);
}

#[test]
fn typed_search_requests_and_registry_annotations_are_complete() {
    let root = temporary_root("typed");
    fs::write(root.join("needle.txt"), "needle").expect("write fixture");
    let mut api = CoreApi::new();
    let result = api
        .invoke_request(
            CoreRequest::SearchNames {
                request_id: Some("typed-name-request".to_string()),
                scope: kite_core::search_capability::SearchScopeRequest {
                    roots: vec![root.to_string_lossy().into_owned()],
                },
                query: "needle".to_string(),
                query_mode: Some("literal".to_string()),
                case_sensitive: Some(false),
                filters: None,
                limit: Some(10),
                wait_ms: Some(30_000),
            },
            context("typed"),
        )
        .expect("typed request succeeds");
    assert_eq!(result.data["state"], "completed");
    assert_eq!(result.data["request_id"], "typed-name-request");
    assert_eq!(result.data["result"]["entries"][0]["name"], "needle.txt");

    let tools = tool_specs();
    for name in [
        "search_status",
        "search_rebuild",
        "search_names",
        "search_content",
        "search_events",
        "search_cancel",
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(tool.input_schema["additionalProperties"], false);
    }
    let rebuild = tools
        .iter()
        .find(|tool| tool.name == "search_rebuild")
        .expect("rebuild");
    assert_eq!(rebuild.annotations["readOnlyHint"], false);
    assert_eq!(rebuild.annotations["idempotentHint"], true);
    let names = tools
        .iter()
        .find(|tool| tool.name == "search_names")
        .expect("names");
    assert_eq!(names.annotations["readOnlyHint"], true);
    cleanup(&root);
}

#[test]
fn name_search_ranks_filters_and_normalizes_roots() {
    let root = temporary_root("name");
    let nested = root.join("src").join("nested");
    fs::create_dir_all(&nested).expect("create nested root");
    fs::create_dir(root.join("needle")).expect("create exact folder");
    fs::write(root.join("needle.txt"), "content").expect("write exact file");
    fs::write(root.join("src").join("needle-notes.md"), "content").expect("write prefix file");
    fs::write(root.join("src").join("also-needle.md"), "content").expect("write token file");
    fs::write(nested.join("contains-needle.rs"), "content").expect("write nested file");
    let old = root.join("old-needle.md");
    fs::write(&old, "old").expect("write old fixture");
    let old_time = SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60);
    fs::OpenOptions::new()
        .write(true)
        .open(&old)
        .expect("open old fixture")
        .set_times(fs::FileTimes::new().set_modified(old_time))
        .expect("set old time");

    let mut api = CoreApi::new();
    let data = invoke(
        &mut api,
        "search_names",
        json!({
            "scope": { "roots": [root.to_string_lossy(), nested.to_string_lossy()] },
            "query": "needle",
            "query_mode": "literal",
            "case_sensitive": false,
            "filters": { "kind": "all", "modified_within_seconds": null },
            "limit": 100,
            "wait_ms": 30000
        }),
    );
    let entries = data["result"]["entries"].as_array().expect("entries");
    assert_eq!(
        data["result"]["effective_scope"]["roots"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(entries[0]["name"], "needle");
    assert_eq!(entries[0]["kind"], "folder");
    assert_eq!(entries[0]["match"]["kind"], "name_exact");
    assert!(!data["result"]["partial"].as_bool().unwrap());

    let filtered = invoke(
        &mut api,
        "search_names",
        json!({
            "scope": { "roots": [root.to_string_lossy()] },
            "query": "needle",
            "filters": { "kind": "markdown", "modified_within_seconds": 604800 },
            "limit": 1,
            "wait_ms": 30000
        }),
    );
    assert_eq!(filtered["result"]["entries"].as_array().unwrap().len(), 1);
    assert!(
        filtered["result"]["entries"][0]["name"]
            .as_str()
            .unwrap()
            .ends_with(".md")
    );
    assert_eq!(filtered["result"]["truncated"], true);
    assert!(
        filtered["result"]["truncation_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "result_limit")
    );

    let partial = invoke(
        &mut api,
        "search_names",
        json!({
            "scope": { "roots": [root.to_string_lossy(), root.join("missing").to_string_lossy()] },
            "query": "needle",
            "filters": { "kind": "all", "modified_within_seconds": null },
            "limit": 100,
            "wait_ms": 30000
        }),
    );
    assert_eq!(partial["result"]["partial"], true);
    assert!(
        partial["result"]["coverage"]["roots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|root| root["state"] == "unavailable")
    );

    let invalid_regex = api
        .invoke(
            "search_names",
            json!({
                "scope": { "roots": [root.to_string_lossy()] },
                "query": "[",
                "query_mode": "regex",
                "filters": { "kind": "all", "modified_within_seconds": null },
                "limit": 10,
                "wait_ms": 30000
            }),
            context("invalid-regex"),
        )
        .expect_err("invalid regex fails before scanning");
    assert_eq!(invalid_regex.code, "SEARCH_INVALID_REGEX");
    cleanup(&root);
}

#[test]
fn content_search_returns_verified_snippets_and_truncation_reasons() {
    let root = temporary_root("content");
    fs::write(
        root.join("a.md"),
        "needle one\nneedle two\nneedle three\nneedle four\n",
    )
    .expect("write markdown");
    fs::write(root.join("b.txt"), "needle once\n").expect("write text");
    fs::write(root.join("binary.txt"), [0_u8, 1, 2, 3]).expect("write binary");
    fs::write(root.join("regex.txt"), "needle 123\nother\nneedle 456\n").expect("write regex");

    let mut api = CoreApi::new();
    let data = invoke(
        &mut api,
        "search_content",
        json!({
            "scope": { "roots": [root.to_string_lossy()] },
            "query": "needle",
            "filters": { "kind": "all", "modified_within_seconds": null },
            "max_files": 1,
            "wait_ms": 30000
        }),
    );
    assert_eq!(data["result"]["returned_files"], 1);
    assert_eq!(data["result"]["files"][0]["name"], "a.md");
    assert_eq!(data["result"]["files"][0]["match_count"], 4);
    assert_eq!(
        data["result"]["files"][0]["snippets"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let reasons = data["result"]["truncation_reasons"].as_array().unwrap();
    assert!(reasons.iter().any(|value| value == "result_limit"));
    assert!(reasons.iter().any(|value| value == "snippet_limit"));
    assert_eq!(data["result"]["files"][0]["snippets"][0]["column_start"], 1);
    assert_eq!(data["result"]["files"][0]["snippets"][0]["column_end"], 6);

    let regex = invoke(
        &mut api,
        "search_content",
        json!({
            "scope": { "roots": [root.to_string_lossy()] },
            "query": "needle\\s+\\d+",
            "query_mode": "regex",
            "case_sensitive": true,
            "filters": { "kind": "all", "modified_within_seconds": null },
            "max_files": 50,
            "wait_ms": 30000
        }),
    );
    assert_eq!(regex["result"]["returned_files"], 1);
    assert_eq!(regex["result"]["files"][0]["name"], "regex.txt");
    assert_eq!(regex["result"]["files"][0]["match_count"], 2);

    let folder_filter = invoke(
        &mut api,
        "search_content",
        json!({
            "scope": { "roots": [root.to_string_lossy()] },
            "query": "needle",
            "filters": { "kind": "folders", "modified_within_seconds": null },
            "max_files": 50,
            "wait_ms": 30000
        }),
    );
    assert_eq!(folder_filter["result"]["returned_files"], 0);
    assert_eq!(folder_filter["result"]["truncated"], false);
    cleanup(&root);
}

#[test]
fn rebuild_status_and_indexed_search_share_one_capability_source() {
    let root = temporary_root("rebuild");
    fs::write(root.join("needle.txt"), "needle in indexed content\n").expect("write fixture");
    let mut api = CoreApi::new();
    let rebuilt = invoke(
        &mut api,
        "search_rebuild",
        json!({
            "request_id": "rebuild-index-test",
            "roots": [root.to_string_lossy()],
            "indices": ["name", "content"],
            "mode": "full",
            "wait_ms": 30000
        }),
    );
    assert_eq!(rebuilt["state"], "completed");
    assert_eq!(rebuilt["result"]["indices"].as_array().unwrap().len(), 2);

    let status = invoke(
        &mut api,
        "search_status",
        json!({
            "roots": [root.to_string_lossy()],
            "indices": ["name", "content"],
            "request_id": "rebuild-index-test",
            "include_request_result": true
        }),
    );
    assert_eq!(status["indices"]["name"]["state"], "ready");
    assert_eq!(status["indices"]["name"]["coverage"], "complete");
    assert_eq!(status["indices"]["content"]["state"], "ready");
    assert!(status["request"]["result"]["indices"].as_array().is_some());

    let names = invoke(
        &mut api,
        "search_names",
        json!({
            "scope": { "roots": [root.to_string_lossy()] },
            "query": "needle",
            "filters": { "kind": "all", "modified_within_seconds": null },
            "limit": 10,
            "wait_ms": 30000
        }),
    );
    assert_eq!(
        names["result"]["coverage"]["roots"][0]["providers"][0],
        "name_index"
    );

    let content = invoke(
        &mut api,
        "search_content",
        json!({
            "scope": { "roots": [root.to_string_lossy()] },
            "query": "indexed content",
            "filters": { "kind": "all", "modified_within_seconds": null },
            "max_files": 10,
            "wait_ms": 30000
        }),
    );
    assert_eq!(
        content["result"]["coverage"]["roots"][0]["providers"][0],
        "content_index"
    );
    cleanup(&root);
}

#[test]
fn search_events_are_ordered_and_cancel_converges() {
    let root = temporary_root("cancel");
    for index in 0..800 {
        fs::write(
            root.join(format!("needle-{index:04}.txt")),
            format!("needle line {index}\n"),
        )
        .expect("write cancellation fixture");
    }
    let mut api = CoreApi::new();
    let started = api
        .invoke(
            "search_content",
            json!({
                "request_id": "cancel-search-test",
                "scope": { "roots": [root.to_string_lossy()] },
                "query": "needle",
                "filters": { "kind": "all", "modified_within_seconds": null },
                "max_files": 50,
                "wait_ms": 0
            }),
            context("cancel-start"),
        )
        .expect("start async search");
    assert!(matches!(
        started.data["state"].as_str(),
        Some("queued" | "running" | "cancelling" | "completed")
    ));
    let cancelled = api
        .invoke(
            "search_cancel",
            json!({ "request_id": "cancel-search-test" }),
            context("cancel-request"),
        )
        .expect("cancel request");
    assert!(matches!(
        cancelled.data["state"].as_str(),
        Some("cancelling" | "cancelled" | "completed")
    ));

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    while std::time::Instant::now() < deadline {
        let response = api
            .invoke(
                "search_events",
                json!({
                    "request_id": "cancel-search-test",
                    "after_sequence": 0,
                    "limit": 1024,
                    "wait_ms": 100
                }),
                context("cancel-events"),
            )
            .expect("read events");
        events = response.data["events"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if response.data["terminal"] == true {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!events.is_empty());
    let sequences = events
        .iter()
        .filter_map(|event| event["sequence"].as_u64())
        .collect::<Vec<_>>();
    assert!(sequences.windows(2).all(|window| window[0] < window[1]));
    let terminal = api
        .invoke(
            "search_status",
            json!({ "request_id": "cancel-search-test", "include_request_result": true }),
            context("cancel-status"),
        )
        .expect("status");
    assert!(matches!(
        terminal.data["request"]["state"].as_str(),
        Some("cancelled" | "completed")
    ));
    cleanup(&root);
}

#[test]
fn read_only_cli_and_mcp_use_the_same_search_contract() {
    let root = temporary_root("cli-mcp");
    fs::write(root.join("needle.txt"), "needle\n").expect("write fixture");

    let cli = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .current_dir(&root)
        .args([
            "--read-only",
            "call",
            "search_names",
            "--compact",
            "--args",
            "{\"scope\":{\"roots\":[\".\"]},\"query\":\"needle\",\"query_mode\":\"literal\",\"case_sensitive\":false,\"filters\":{\"kind\":\"all\",\"modified_within_seconds\":null},\"limit\":10,\"wait_ms\":30000}",
        ])
        .output()
        .expect("run CLI search");
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let cli_result: Value = serde_json::from_slice(&cli.stdout).expect("CLI JSON");
    assert_eq!(cli_result["data"]["state"], "completed");
    assert_eq!(cli_result["data"]["result"]["returned"], 1);

    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .args(["--read-only"])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn MCP");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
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
                "name": "search_names",
                "arguments": {
                    "scope": { "roots": [root.to_string_lossy()] },
                    "query": "needle",
                    "filters": { "kind": "all", "modified_within_seconds": null },
                    "limit": 10,
                    "wait_ms": 30000
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "search_rebuild",
                "arguments": { "roots": [root.to_string_lossy()], "indices": ["name"] }
            }
        }),
    ] {
        writeln!(stdin, "{request}").expect("write MCP request");
    }
    drop(stdin);
    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("MCP line")).expect("MCP JSON"))
        .collect::<Vec<_>>();
    assert!(child.wait().expect("wait MCP").success());
    assert_eq!(responses[1]["result"]["isError"], false);
    assert_eq!(
        responses[1]["result"]["structuredContent"]["data"]["result"]["returned"],
        1
    );
    assert_eq!(responses[2]["result"]["isError"], true);
    assert_eq!(
        responses[2]["result"]["structuredContent"]["error"]["code"],
        "read_only_violation"
    );
    cleanup(&root);
}

#[test]
fn read_only_context_rejects_rebuild_and_cancel() {
    let root = temporary_root("read-only");
    let mut api = CoreApi::new();
    let rebuild = api
        .invoke(
            "search_rebuild",
            json!({ "roots": [root.to_string_lossy()], "indices": ["name"] }),
            read_only_context("rebuild"),
        )
        .expect_err("read-only rebuild rejected");
    assert_eq!(rebuild.code, "read_only_violation");
    let cancel = api
        .invoke(
            "search_cancel",
            json!({ "request_id": "missing" }),
            read_only_context("cancel"),
        )
        .expect_err("read-only cancel rejected");
    assert_eq!(cancel.code, "read_only_violation");
    cleanup(&root);
}

#[test]
fn rebuild_idempotency_key_replays_the_original_request() {
    let root = temporary_root("idempotency");
    fs::write(root.join("needle.txt"), "needle\n").expect("write fixture");
    let mut api = CoreApi::new();
    let mut replay_context = context("rebuild-idempotency");
    replay_context.idempotency_key = Some("rebuild-idempotency-key".to_string());
    let arguments = json!({
        "roots": [root.to_string_lossy()],
        "indices": ["name"],
        "mode": "incremental",
        "wait_ms": 30000
    });
    let first = api
        .invoke("search_rebuild", arguments.clone(), replay_context.clone())
        .expect("first rebuild");
    assert!(first.changed);
    assert!(!first.idempotent_replay);
    let first_id = first.data["request_id"]
        .as_str()
        .expect("request id")
        .to_string();

    let replay = api
        .invoke("search_rebuild", arguments, replay_context)
        .expect("idempotent replay");
    assert!(!replay.changed);
    assert!(replay.idempotent_replay);
    assert_eq!(replay.data["request_id"], first_id);
    cleanup(&root);
}
