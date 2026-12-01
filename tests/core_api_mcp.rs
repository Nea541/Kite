use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

#[test]
fn mcp_stdio_exposes_and_calls_the_shared_registry() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let requests = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "clientInfo": { "name": "test", "version": "1" } }
        }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "files_stat", "arguments": { "path": "Cargo.toml" } }
        }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list", "params": {} }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "resources/read",
            "params": { "uri": "kite://agent/profiles" }
        }),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "prompts/list", "params": {} }),
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "prompts/get",
            "params": {
                "name": "agent_debug",
                "arguments": { "prompt": "inspect", "working_directory": "." }
            }
        }),
    ];
    for request in requests {
        writeln!(stdin, "{request}").expect("write request");
    }
    drop(stdin);

    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("response line")).expect("json"))
        .collect::<Vec<_>>();
    assert_eq!(responses.len(), 7);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "kite");

    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tool list");
    assert!(
        tools
            .iter()
            .any(|tool| tool["name"] == "agent_session_prompt")
    );
    assert!(tools.iter().any(|tool| tool["name"] == "files_read_text"));
    let annotation = tools
        .iter()
        .find(|tool| tool["name"] == "annotation.apply")
        .expect("annotation.apply is discoverable");
    assert_eq!(annotation["schemaVersion"], 1);
    assert_eq!(annotation["outputSchema"]["type"], "object");
    assert!(
        annotation["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
    );
    assert!(tools.iter().any(|tool| tool["name"] == "capture.sources"));
    let long_capture = tools
        .iter()
        .find(|tool| tool["name"] == "capture.long")
        .expect("capture.long is discoverable");
    assert_eq!(long_capture["effects"]["cancellable"], true);
    assert!(
        long_capture["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("capture.long actions")
            .iter()
            .any(|action| action == "append")
    );
    assert!(tools.iter().any(|tool| tool["name"] == "document.save"));
    assert!(tools.iter().any(|tool| tool["name"] == "git_status"));
    assert!(tools.iter().any(|tool| tool["name"] == "svn_commit"));

    assert_eq!(responses[2]["result"]["isError"], false);
    assert_eq!(
        responses[2]["result"]["structuredContent"]["data"]["path"],
        "Cargo.toml"
    );
    assert!(
        responses[3]["result"]["resources"]
            .as_array()
            .expect("resources")
            .iter()
            .any(|resource| resource["uri"] == "kite://agent/profiles")
    );
    assert!(
        responses[4]["result"]["contents"]
            .as_array()
            .expect("resource contents")
            .iter()
            .any(|content| content["mimeType"] == "application/json")
    );
    assert!(
        responses[5]["result"]["prompts"]
            .as_array()
            .expect("prompts")
            .iter()
            .any(|prompt| prompt["name"] == "agent_debug")
    );
    assert_eq!(responses[6]["result"]["messages"][0]["role"], "user");
    assert!(child.wait().expect("server exit").success());
}

fn run_server(args: &[&str], requests: Vec<Value>) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    for request in requests {
        writeln!(stdin, "{request}").expect("write request");
    }
    drop(stdin);
    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("response line")).expect("json"))
        .collect::<Vec<_>>();
    assert!(child.wait().expect("server exit").success());
    responses
}

#[test]
fn mcp_read_only_and_confirmation_guards_are_enforced() {
    let read_only = run_server(
        &["--read-only"],
        vec![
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
                "params": { "name": "agent_session_start", "arguments": {} }
            }),
        ],
    );
    assert_eq!(read_only[1]["result"]["isError"], true);
    assert_eq!(
        read_only[1]["result"]["structuredContent"]["error"]["code"],
        "read_only_mode"
    );

    let confirmation = run_server(
        &[],
        vec![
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
                    "name": "agent_session_close",
                    "arguments": { "session_id": "missing" }
                }
            }),
        ],
    );
    assert_eq!(confirmation[1]["result"]["isError"], true);
    assert_eq!(
        confirmation[1]["result"]["structuredContent"]["error"]["code"],
        "confirmation_required"
    );
}

#[test]
fn mcp_uses_the_same_unsupported_transport_error_as_cli() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-mcp-unsupported-transport-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create temp directory");
    let config: PathBuf = root.join("agent.json");
    fs::write(
        &config,
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "profiles": [{
                "id": "http-probe",
                "name": "HTTP Probe",
                "transport": "acp_http",
                "endpoint": "http://127.0.0.1:9/acp"
            }],
            "default_profile_id": "http-probe"
        }))
        .expect("serialize config"),
    )
    .expect("write config");

    let responses = run_server_with_profile(
        &config,
        vec![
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
                    "name": "agent_session_start",
                    "arguments": {
                        "profile_id": "http-probe",
                        "working_directory": "."
                    },
                    "_meta": { "confirmed": true }
                }
            }),
        ],
    );

    let _ = fs::remove_dir_all(&root);
    let error = &responses[1]["result"]["structuredContent"]["error"];
    assert_eq!(responses[1]["result"]["isError"], true);
    assert_eq!(error["kind"], "precondition_failed");
    assert_eq!(error["code"], "unsupported_transport");
    assert_eq!(error["details"]["transport"], "acp_http");
    assert!(
        error["recovery"]
            .as_str()
            .is_some_and(|value| { value.contains("ACP / JSON-RPC stdio") })
    );
}

fn run_server_with_profile(config: &PathBuf, requests: Vec<Value>) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .env("KITE_AGENT_PROFILE_PATH", config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    for request in requests {
        writeln!(stdin, "{request}").expect("write request");
    }
    drop(stdin);
    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("response line")).expect("json"))
        .collect::<Vec<_>>();
    assert!(child.wait().expect("server exit").success());
    responses
}

fn mcp_command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kite-mcp"));
    command.args(args);
    for variable in [
        "KITE_ACTOR",
        "KITE_TRACE_ID",
        "KITE_READ_ONLY",
        "KITE_CONFIRM",
    ] {
        command.env_remove(variable);
    }
    command
}

fn run_mcp_contract_server(args: &[&str], requests: Vec<Value>) -> Vec<Value> {
    let mut child = mcp_command(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    for request in requests {
        writeln!(stdin, "{request}").expect("write request");
    }
    drop(stdin);

    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.expect("response line")).expect("json"))
        .collect::<Vec<_>>();
    let stderr = BufReader::new(stderr)
        .lines()
        .map(|line| line.expect("stderr line"))
        .collect::<Vec<_>>();
    let status = child.wait().expect("server exit");
    assert!(status.success(), "kite-mcp exited with {status}");
    assert!(stderr.is_empty(), "kite-mcp wrote stderr: {stderr:?}");
    responses
}

fn assert_mcp_error(response: &Value, kind: &str, code: &str) {
    assert_eq!(response["result"]["isError"], true);
    let error = &response["result"]["structuredContent"]["error"];
    assert_eq!(error["kind"], kind);
    assert_eq!(error["code"], code);
}

#[test]
fn mcp_tools_list_is_an_exact_registry_snapshot() {
    let responses = run_mcp_contract_server(
        &[],
        vec![
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }),
        ],
    );
    assert_eq!(
        responses[1]["result"]["tools"],
        json!(kite_core::core_api::tool_specs())
    );
}

#[test]
fn mcp_contract_errors_and_deadline_are_structured_in_band() {
    let responses = run_mcp_contract_server(
        &[],
        vec![
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "not_a_tool", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "files_stat", "arguments": { "path": 42 } }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "files_stat",
                    "arguments": { "path": "Cargo.toml" },
                    "_meta": { "deadlineUnixMs": 0 }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "agent_session_close",
                    "arguments": { "session_id": "missing" }
                }
            }),
        ],
    );

    assert_mcp_error(&responses[0], "not_found", "unknown_tool");
    assert_mcp_error(&responses[1], "invalid_input", "invalid_arguments");
    assert_mcp_error(&responses[2], "timeout", "timeout");
    assert_mcp_error(&responses[3], "forbidden", "confirmation_required");
}

#[test]
fn mcp_server_read_only_flag_cannot_be_disabled_by_request_meta() {
    let responses = run_mcp_contract_server(
        &["--read-only"],
        vec![json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "agent_session_start",
                "arguments": {},
                "_meta": { "readOnly": false, "confirmed": true }
            }
        })],
    );
    assert_mcp_error(&responses[0], "forbidden", "read_only_mode");
}
