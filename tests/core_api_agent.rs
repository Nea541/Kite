use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::agent::AgentProfileStore;
use kite_core::core_api::{CoreApi, ExecutionContext};
use serde_json::{Value, json};

struct Batch {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Batch {
    fn start() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "kite-control-plane-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).expect("create temp directory");
        let config = directory.join("agent.json");
        let profile = json!({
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
        });
        fs::write(
            &config,
            serde_json::to_vec_pretty(&profile).expect("encode profile"),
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
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        Self {
            stdin,
            stdout: BufReader::new(stdout),
            child,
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
        writeln!(self.stdin, "{request}").expect("write request");
        self.stdin.flush().expect("flush request");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read response");
        serde_json::from_str(&line).expect("parse response")
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn core_resolves_profile_working_directory_for_the_ui_contract() {
    let mut batch = Batch::start();
    let resolved = batch.request(
        "agent_working_directory_resolve",
        json!({ "primary_path": env!("CARGO_MANIFEST_DIR") }),
    );
    assert_eq!(resolved["ok"], true, "resolve response: {resolved}");
    assert_eq!(resolved["result"]["data"]["status"], "ready");
    let expected = dunce::canonicalize(env!("CARGO_MANIFEST_DIR"))
        .expect("canonical project directory")
        .to_string_lossy()
        .into_owned();
    assert_eq!(resolved["result"]["data"]["path"], Value::String(expected));
}

#[test]
fn cli_batch_keeps_an_agent_session_alive_between_commands() {
    let mut batch = Batch::start();
    let started = batch.request(
        "agent_session_start",
        json!({ "profile_id": "fixture", "working_directory": std::env::temp_dir() }),
    );
    assert_eq!(started["ok"], true, "start response: {started}");
    let session_id = started["result"]["data"]["session_id"]
        .as_str()
        .expect("session id")
        .to_string();

    let prompted = batch.request(
        "agent_session_prompt",
        json!({ "session_id": session_id, "prompt": "fixture prompt" }),
    );
    assert_eq!(prompted["ok"], true, "prompt response: {prompted}");

    let waited = batch.request(
        "agent_session_wait",
        json!({ "session_id": session_id, "timeout_ms": 10_000 }),
    );
    assert_eq!(waited["ok"], true, "wait response: {waited}");
    assert_eq!(waited["result"]["data"]["snapshot"]["state"], "completed");
    let events = waited["result"]["data"]["events"]
        .as_array()
        .expect("events");
    assert!(events.iter().any(|event| {
        event["text"]
            .as_str()
            .is_some_and(|text| text.contains("Fixture answer"))
    }));

    let status = batch.request("agent_session_status", json!({ "session_id": session_id }));
    assert_eq!(status["ok"], true);
    assert_eq!(status["result"]["data"]["profile_id"], "fixture");

    let closed = batch.request_with_context(
        "agent_session_close",
        json!({ "session_id": session_id }),
        json!({ "confirmed": true }),
    );
    assert_eq!(closed["ok"], true, "close response: {closed}");
    assert_eq!(
        closed["result"]["data"]["closed"], true,
        "close response: {closed}"
    );
}

fn agent_profile_fixture(name: &str) -> Value {
    json!({
        "id": "",
        "name": name,
        "transport": "acp_stdio",
        "executable": "fixture-agent",
        "arguments": [],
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
    })
}

#[test]
fn agent_profile_and_conversation_capabilities_share_one_fixture_store() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-agent-capability-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create Agent fixture");
    let store =
        AgentProfileStore::with_path(root.join("agent.json").to_string_lossy().into_owned());
    let mut api = CoreApi::with_agent_capabilities(store, root.join("agent-session.json"));
    let context = ExecutionContext {
        confirmed: true,
        idempotency_key: Some("agent-profile-save-1".to_string()),
        ..ExecutionContext::default()
    };

    let saved = api
        .invoke(
            "agent_profile_save",
            json!({ "profile": agent_profile_fixture("Fixture Agent") }),
            context,
        )
        .expect("save Agent profile");
    assert!(saved.changed);
    let profile_id = saved.data["profiles"][0]["id"]
        .as_str()
        .expect("generated profile id")
        .to_string();
    assert_eq!(saved.data["profiles"][0]["name"], "Fixture Agent");

    let selected = api
        .invoke(
            "agent_profile_set_default",
            json!({ "profile_id": profile_id }),
            ExecutionContext {
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .expect("select default profile");
    assert_eq!(selected.data["default_profile_id"], profile_id);

    let duplicated = api
        .invoke(
            "agent_profile_duplicate",
            json!({ "profile_id": profile_id }),
            ExecutionContext {
                confirmed: true,
                ..ExecutionContext::default()
            },
        )
        .expect("duplicate profile");
    assert_eq!(duplicated.data["profiles"].as_array().unwrap().len(), 2);
    let duplicate_id = duplicated.data["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["id"] != profile_id)
        .and_then(|profile| profile["id"].as_str())
        .expect("duplicate id")
        .to_string();

    api.invoke(
        "agent_profile_delete",
        json!({ "profile_id": duplicate_id }),
        ExecutionContext {
            confirmed: true,
            ..ExecutionContext::default()
        },
    )
    .expect("delete duplicate profile");

    let conversation = json!({
        "id": "conversation-fixture",
        "title": "Fixture conversation",
        "profile_id": profile_id,
        "model": null,
        "working_directory": root.to_string_lossy(),
        "context_paths": [root.to_string_lossy()],
        "follow_selection": false,
        "messages": [{
            "id": "message-1",
            "role": "user",
            "content": "hello",
            "unix_ms": 1,
            "truncated": false
        }],
        "remote_session_id": null,
        "draft": "draft",
        "window_width": 960,
        "window_height": 760,
        "updated_unix_ms": 1
    });
    let conversation_saved = api
        .invoke(
            "agent_conversation_save",
            json!({ "conversation": conversation }),
            ExecutionContext {
                confirmed: true,
                idempotency_key: Some("agent-conversation-save-1".to_string()),
                ..ExecutionContext::default()
            },
        )
        .expect("save Agent conversation");
    assert_eq!(
        conversation_saved.data["active_conversation_id"],
        "conversation-fixture"
    );
    let restored = api
        .invoke(
            "agent_conversation_restore",
            json!({}),
            ExecutionContext::default(),
        )
        .expect("restore Agent conversations");
    assert_eq!(
        restored.data["store"]["conversations"][0]["messages"][0]["content"],
        "hello"
    );

    let presets = api
        .invoke(
            "agent_profile_presets",
            json!({}),
            ExecutionContext::default(),
        )
        .expect("list Agent presets");
    assert!(!presets.data.as_array().unwrap().is_empty());
    let draft = api
        .invoke(
            "agent_profile_new",
            json!({ "transport": "acp_http" }),
            ExecutionContext::default(),
        )
        .expect("new Agent draft");
    assert_eq!(draft.data["transport"], "acp_http");
    assert!(draft.data["id"].as_str().is_some_and(|id| !id.is_empty()));

    fs::remove_dir_all(root).expect("remove Agent fixture");
}
