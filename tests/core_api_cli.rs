use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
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

#[test]
fn cli_distinguishes_business_changes_from_idempotent_replay() {
    let mut batch = Batch::start();

    let read_only = batch.request("files_stat", json!({ "path": "Cargo.toml" }));
    assert_eq!(read_only["ok"], true, "read response: {read_only}");
    assert_eq!(read_only["result"]["changed"], false);
    assert_eq!(read_only["result"]["idempotent_replay"], false);

    let context = json!({ "idempotencyKey": "p1-result-semantics-session-start" });
    let started = batch.request_with_context(
        "agent_session_start",
        json!({
            "profile_id": "fixture",
            "working_directory": std::env::temp_dir()
        }),
        context.clone(),
    );
    assert_eq!(started["ok"], true, "start response: {started}");
    assert_eq!(started["result"]["changed"], true);
    assert_eq!(started["result"]["idempotent_replay"], false);
    let session_id = started["result"]["data"]["session_id"]
        .as_str()
        .expect("session id")
        .to_string();

    let replayed = batch.request_with_context(
        "agent_session_start",
        json!({
            "profile_id": "fixture",
            "working_directory": std::env::temp_dir()
        }),
        context,
    );
    assert_eq!(replayed["ok"], true, "replay response: {replayed}");
    assert_eq!(replayed["result"]["changed"], false);
    assert_eq!(replayed["result"]["idempotent_replay"], true);
    assert_eq!(replayed["result"]["data"], started["result"]["data"]);
    assert_eq!(
        replayed["result"]["trace_id"],
        started["result"]["trace_id"]
    );

    let closed = batch.request_with_context(
        "agent_session_close",
        json!({ "session_id": session_id }),
        json!({ "confirmed": true }),
    );
    assert_eq!(closed["ok"], true, "close response: {closed}");
    assert_eq!(closed["result"]["changed"], true);
}

struct Batch {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    directory: PathBuf,
}

impl Batch {
    fn start() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "kite-cli-result-semantics-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).expect("create temp directory");
        let config = directory.join("agent.json");
        fs::write(
            &config,
            serde_json::to_vec_pretty(&json!({
                "schema_version": 1,
                "profiles": [{
                    "id": "fixture",
                    "name": "Fixture",
                    "transport": "acp_stdio",
                    "executable": env!("CARGO_BIN_EXE_kite-agent-fixture"),
                    "arguments": ["--scenario", "markdown"],
                    "environment": [],
                    "working_directory": "selected_item",
                    "permission": "read_only",
                    "timeout_seconds": 10,
                    "output_limit_bytes": 8388608,
                    "capabilities": {
                        "read_selection": true,
                        "read_workspace": false,
                        "write_files": false,
                        "execute_commands": false,
                        "network": false,
                        "permission_requests": true
                    }
                }],
                "default_profile_id": "fixture"
            }))
            .expect("serialize profile"),
        )
        .expect("write profile");

        let mut child = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
            .arg("batch")
            .env("KITE_AGENT_PROFILE_PATH", &config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn kite-cli batch");
        let stdin = child.stdin.take().expect("batch stdin");
        let stdout = child.stdout.take().expect("batch stdout");
        Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            directory,
        }
    }

    fn request(&mut self, tool: &str, arguments: Value) -> Value {
        self.request_with_context(tool, arguments, Value::Null)
    }

    fn request_with_context(&mut self, tool: &str, arguments: Value, context: Value) -> Value {
        let mut request = json!({ "tool": tool, "arguments": arguments });
        if !context.is_null() {
            request["context"] = context;
        }
        writeln!(self.stdin, "{request}").expect("write batch request");
        self.stdin.flush().expect("flush batch request");
        let mut line = String::new();
        self.stdout
            .read_line(&mut line)
            .expect("read batch response");
        serde_json::from_str(&line).expect("parse batch response")
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn cli_git_friendly_commands_use_the_shared_vcs_registry() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let repo = std::env::temp_dir().join(format!("kite-cli-vcs-{}-{unique}", std::process::id()));
    fs::create_dir_all(&repo).expect("create git fixture");
    let run_git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.name", "Kite Fixture"]);
    run_git(&["config", "user.email", "fixture@example.com"]);
    fs::write(repo.join("tracked.txt"), b"one\n").expect("write fixture");
    run_git(&["add", "tracked.txt"]);
    run_git(&["commit", "-m", "initial"]);
    fs::write(repo.join("tracked.txt"), b"one\ntwo\n").expect("modify fixture");

    let status = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "git",
            "status",
            repo.to_str().unwrap(),
            "--path",
            "tracked.txt",
        ])
        .output()
        .expect("run git status CLI");
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let value: Value = serde_json::from_slice(&status.stdout).expect("status JSON");
    assert_eq!(
        value["data"]["changes"]["unstaged"][0]["path"],
        "tracked.txt"
    );

    let branch_snapshot = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "call",
            "git_branch_snapshot",
            "--args",
            &format!(
                "{{\"repository\":{}}}",
                serde_json::to_string(repo.to_str().unwrap()).unwrap()
            ),
        ])
        .output()
        .expect("run git branch snapshot CLI");
    assert!(
        branch_snapshot.status.success(),
        "{}",
        String::from_utf8_lossy(&branch_snapshot.stderr)
    );
    let branch_value: Value =
        serde_json::from_slice(&branch_snapshot.stdout).expect("branch snapshot JSON");
    assert_eq!(branch_value["data"]["head_branch"], "main");

    let clean = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "git",
            "clean",
            repo.to_str().unwrap(),
            "--path",
            "tracked.txt",
        ])
        .output()
        .expect("run unconfirmed clean");
    assert_eq!(clean.status.code(), Some(3));
    let error: Value = serde_json::from_slice(&clean.stderr).expect("clean error JSON");
    assert_eq!(error["code"], "confirmation_required");

    let _ = fs::remove_dir_all(repo);
}

#[test]
fn cli_preview_and_document_save_use_shared_core_capabilities() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("kite-cli-document-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).expect("create document CLI fixture");
    let document = root.join("README.md");
    let content_file = root.join("README.next.md");
    fs::write(&document, "# Before\n").expect("write document");
    fs::write(&content_file, "# After\n").expect("write replacement");

    let preview = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "preview",
            "inspect",
            document.to_str().unwrap(),
            "--max-text-chars",
            "4",
        ])
        .output()
        .expect("run preview CLI");
    assert!(
        preview.status.success(),
        "preview failed: {}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview_value: Value = serde_json::from_slice(&preview.stdout).expect("preview JSON");
    assert_eq!(
        preview_value["data"]["document"]["content_class"],
        "markdown"
    );
    assert_eq!(preview_value["data"]["preview"]["content"]["text"], "# Be");

    let save = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--idempotency-key",
            "cli-document-save",
            "document",
            "save",
            document.to_str().unwrap(),
            "--content-file",
            content_file.to_str().unwrap(),
        ])
        .output()
        .expect("run document save CLI");
    assert!(
        save.status.success(),
        "save failed: {}",
        String::from_utf8_lossy(&save.stderr)
    );
    let save_value: Value = serde_json::from_slice(&save.stdout).expect("save JSON");
    assert_eq!(save_value["changed"], true);
    assert_eq!(
        fs::read_to_string(&document).expect("read saved document"),
        "# After\n"
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn cli_exercises_agent_and_tool_capability_queries() {
    let agent = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "call",
            "agent_profile_new",
            "--args",
            r#"{"transport":"acp_stdio"}"#,
        ])
        .output()
        .expect("run Agent draft query");
    assert!(
        agent.status.success(),
        "{}",
        String::from_utf8_lossy(&agent.stderr)
    );
    let agent: Value = serde_json::from_slice(&agent.stdout).expect("Agent JSON");
    assert_eq!(agent["data"]["transport"], "acp_stdio");

    let tools = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--read-only",
            "call",
            "tool_definitions",
            "--args",
            r#"{"platform":"windows"}"#,
        ])
        .output()
        .expect("run tool definitions query");
    assert!(
        tools.status.success(),
        "{}",
        String::from_utf8_lossy(&tools.stderr)
    );
    let tools: Value = serde_json::from_slice(&tools.stdout).expect("tool JSON");
    assert!(
        tools["data"]["tools"]
            .as_array()
            .expect("tool list")
            .iter()
            .any(|tool| tool["tool_id"] == "editor.vscode")
    );
}
