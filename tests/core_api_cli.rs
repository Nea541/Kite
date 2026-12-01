use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

#[test]
fn cli_read_only_query_returns_structured_core_result() {
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "--trace-id",
            "cli-trace",
            "files",
            "stat",
            "Cargo.toml",
        ])
        .output()
        .expect("run kite-cli");
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let result = serde_json::from_slice::<Value>(&output.stdout).expect("json result");
    assert_eq!(result["trace_id"], "cli-trace");
    assert_eq!(result["changed"], false);
    assert_eq!(result["data"]["path"], "Cargo.toml");
}

#[test]
fn cli_maps_core_error_kind_to_exit_code_and_stderr() {
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args(["--read-only", "call", "agent_session_start", "--args", "{}"])
        .output()
        .expect("run kite-cli");
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
    let error = serde_json::from_slice::<Value>(&output.stderr).expect("json error");
    assert_eq!(error["kind"], "forbidden");
    assert_eq!(error["code"], "read_only_mode");
    assert!(error["recovery"].is_string());
}

#[test]
fn cli_reports_unsupported_transport_for_connection_test_only_profile() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-cli-unsupported-transport-{}-{unique}",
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

    let explicit_arguments = json!({
        "profile_id": "http-probe",
        "working_directory": "."
    })
    .to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .env("KITE_AGENT_PROFILE_PATH", &config)
        .args([
            "--confirm",
            "call",
            "agent_session_start",
            "--args",
            explicit_arguments.as_str(),
        ])
        .output()
        .expect("run kite-cli");

    let default_arguments = json!({ "working_directory": "." }).to_string();
    let default_output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .env("KITE_AGENT_PROFILE_PATH", &config)
        .args([
            "--confirm",
            "call",
            "agent_session_start",
            "--args",
            default_arguments.as_str(),
        ])
        .output()
        .expect("run kite-cli with the stored default");

    let _ = fs::remove_dir_all(&root);
    assert_eq!(output.status.code(), Some(5));
    assert!(output.stdout.is_empty());
    let error = serde_json::from_slice::<Value>(&output.stderr).expect("json error");
    assert_eq!(error["kind"], "precondition_failed");
    assert_eq!(error["code"], "unsupported_transport");
    assert_eq!(error["details"]["transport"], "acp_http");
    assert!(
        error["recovery"]
            .as_str()
            .is_some_and(|value| { value.contains("ACP / JSON-RPC stdio") })
    );

    assert_eq!(default_output.status.code(), Some(4));
    let default_error =
        serde_json::from_slice::<Value>(&default_output.stderr).expect("json error");
    assert_eq!(default_error["code"], "profile_not_configured");
    assert!(
        default_error["recovery"]
            .as_str()
            .is_some_and(|value| value.contains("ACP / JSON-RPC stdio"))
    );
}

fn kite_cli_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kite-cli"));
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

fn cli_success(args: &[&str]) -> String {
    let output = kite_cli_command()
        .args(args)
        .output()
        .expect("run kite-cli");
    assert!(
        output.status.success(),
        "kite-cli failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "success must not write stderr");
    assert!(
        output.stdout.ends_with(b"\n"),
        "stdout must end with newline"
    );
    String::from_utf8(output.stdout).expect("stdout must be UTF-8")
}

fn cli_error(args: &[&str], exit_code: i32, kind: &str, code: &str) -> Value {
    let output = kite_cli_command()
        .args(args)
        .output()
        .expect("run kite-cli");
    assert_eq!(output.status.code(), Some(exit_code));
    assert!(output.stdout.is_empty(), "errors must not write stdout");

    let stderr = String::from_utf8(output.stderr).expect("stderr must be UTF-8");
    let error = serde_json::from_str::<Value>(&stderr).expect("stderr must be one JSON value");
    assert_eq!(error["kind"], kind);
    assert_eq!(error["code"], code);
    assert_eq!(
        stderr,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&error).expect("serialize parsed error")
        ),
        "stderr formatting must stay stable"
    );
    error
}

#[test]
fn cli_list_tools_compact_is_an_exact_registry_snapshot() {
    let stdout = cli_success(&["list-tools", "--compact"]);
    let expected = format!(
        "{}\n",
        serde_json::to_string(&kite_core::core_api::tool_specs()).expect("serialize tool specs")
    );
    assert_eq!(stdout, expected);
}

#[test]
fn cli_friendly_command_is_only_arguments_sugar_for_call() {
    let friendly = cli_success(&[
        "--trace-id",
        "contract-trace",
        "files",
        "stat",
        "Cargo.toml",
    ]);
    let baseline = cli_success(&[
        "--trace-id",
        "contract-trace",
        "call",
        "files_stat",
        "--args",
        r#"{"path":"Cargo.toml"}"#,
    ]);
    assert_eq!(friendly, baseline);
}

#[test]
fn cli_contract_error_streams_and_exit_codes_are_stable() {
    let invalid = cli_error(
        &["call", "files_stat", "--args", r#"{"path":42}"#],
        2,
        "invalid_input",
        "invalid_arguments",
    );
    assert!(
        invalid["message"]
            .as_str()
            .is_some_and(|value| value.contains("path"))
    );

    cli_error(&["call", "not_a_tool"], 4, "not_found", "unknown_tool");
    cli_error(
        &["--read-only", "call", "agent_session_start", "--args", "{}"],
        3,
        "forbidden",
        "read_only_mode",
    );
    cli_error(
        &[
            "call",
            "agent_session_close",
            "--args",
            r#"{"session_id":"missing"}"#,
        ],
        3,
        "forbidden",
        "confirmation_required",
    );
    cli_error(
        &[
            "--deadline-ms",
            "0",
            "call",
            "files_stat",
            "--args",
            r#"{"path":"Cargo.toml"}"#,
        ],
        7,
        "timeout",
        "timeout",
    );
}
