use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, ExecutionContext};
use kite_core::document_capability::logical_content_sha256;
use kite_core::settings_capability::{CapabilityPaths, SettingsCapability};
use serde_json::{Value, json};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "kite-workbench-capability-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("home")).expect("create fixture");
        Self { root }
    }

    fn document(&self) -> PathBuf {
        let path = self.root.join("README.md");
        fs::write(&path, "# Workbench\n").expect("write document");
        path
    }

    fn api(&self) -> CoreApi {
        CoreApi::with_settings_capability(SettingsCapability::with_paths(
            CapabilityPaths::for_root(&self.root),
        ))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn context(key: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("workbench-test-{key}"),
        idempotency_key: Some(key.to_string()),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

fn invoke(api: &mut CoreApi, tool: &str, arguments: Value, key: &str) -> Value {
    api.invoke(tool, arguments, context(key))
        .unwrap_or_else(|error| panic!("{tool} failed: {error:?}"))
        .data
}

fn document_session(path: &Path, document_id: &str, provider_id: &str) -> Value {
    json!({
        "schema_version": 2,
        "saved_at_unix_ms": 0,
        "active_workspace_id": "workspace-documents",
        "workspaces": [
            {
                "workspace_id": "workspace-files",
                "kind": "files",
                "project_root": path.parent().map(|value| value.to_string_lossy().into_owned()),
                "active_tab_id": Value::Null,
                "tabs": []
            },
            {
                "workspace_id": "workspace-git",
                "kind": "git",
                "project_root": path.parent().map(|value| value.to_string_lossy().into_owned()),
                "active_tab_id": Value::Null,
                "tabs": []
            },
            {
                "workspace_id": "workspace-documents",
                "kind": "documents",
                "project_root": path.parent().map(|value| value.to_string_lossy().into_owned()),
                "active_tab_id": document_id,
                "tabs": [{
                    "tab_id": document_id,
                    "kind": "documents",
                    "title": "README.md",
                    "context": {},
                    "state": {
                        "schema": "kite.document.tab",
                        "schema_version": 1,
                        "path": path.to_string_lossy(),
                        "provider_id": provider_id
                    }
                }]
            }
        ],
        "git_client_windows": []
    })
}

#[test]
fn provider_declarations_and_workbench_session_share_document_contract() {
    let fixture = Fixture::new("roundtrip");
    let path = fixture.document();
    let mut api = fixture.api();

    let providers = invoke(
        &mut api,
        "document_providers_list",
        json!({"include_extensions": true, "include_mime_types": true}),
        "providers",
    );
    assert_eq!(providers["schema_version"], 1);
    let markdown = providers["providers"]
        .as_array()
        .expect("providers")
        .iter()
        .find(|provider| provider["provider_id"] == "markdown")
        .expect("markdown provider");
    assert_eq!(markdown["view_kind"], "text");
    assert_eq!(markdown["capabilities"]["can_edit"], true);
    assert_eq!(markdown["supports_untitled"], true);
    let mindmap = providers["providers"]
        .as_array()
        .expect("providers")
        .iter()
        .find(|provider| provider["provider_id"] == "xmind")
        .expect("mindmap provider");
    assert_eq!(mindmap["view_kind"], "mindmap");
    assert_eq!(mindmap["capabilities"]["level"], "lossless_edit");
    assert!(providers["view_kinds"].as_array().is_some());
    assert_eq!(
        providers["capability_schema"]["routing"],
        "Use document_open for an authoritative provider_id, view_kind, capabilities, document_id, and revision. Do not derive provider routing in the UI."
    );

    let resolved = invoke(
        &mut api,
        "document_resolve",
        json!({"path": path, "provider_hint": "markdown"}),
        "resolve",
    );
    assert_eq!(resolved["provider_id"], "markdown");
    assert_eq!(resolved["view_kind"], "text");
    assert_eq!(resolved["external_required"], false);
    assert_eq!(resolved["capabilities"]["can_edit"], true);

    let opened = invoke(
        &mut api,
        "document_open",
        json!({"path": path, "mode": "edit", "include_content": true}),
        "open",
    );
    assert_eq!(opened["outcome"], "opened");
    assert_eq!(opened["document"]["provider_id"], "markdown");
    assert_eq!(opened["document"]["view_kind"], "text");
    let document_id = opened["document"]["document_id"]
        .as_str()
        .expect("document id")
        .to_string();
    let provider_id = opened["document"]["provider_id"]
        .as_str()
        .expect("provider id")
        .to_string();
    let revision = opened["state"]["revision"]
        .as_str()
        .expect("revision")
        .to_string();

    let saved_session = invoke(
        &mut api,
        "session_save",
        json!({"session": document_session(&path, &document_id, &provider_id)}),
        "session-save",
    );
    let session_revision = saved_session["session"]["revision"]
        .as_str()
        .expect("session revision")
        .to_string();
    assert_eq!(
        saved_session["session"]["workspaces"][2]["tabs"][0]["state"]["provider_id"],
        "markdown"
    );

    let restored = invoke(
        &mut api,
        "session_restore",
        json!({
            "mode": "strict",
            "fallback_directory": fixture.root.to_string_lossy()
        }),
        "session-restore",
    );
    assert_eq!(
        restored["session"]["workspaces"][2]["tabs"][0]["tab_id"],
        document_id
    );
    assert_eq!(
        restored["session"]["workspaces"][2]["tabs"][0]["state"]["provider_id"],
        "markdown"
    );

    let reused = invoke(
        &mut api,
        "document_open",
        json!({
            "path": path,
            "mode": "edit",
            "provider_hint": provider_id,
            "include_content": false
        }),
        "reopen",
    );
    assert_eq!(reused["outcome"], "already_open");
    assert_eq!(reused["document"]["document_id"], document_id);

    let working = "# Workbench\n\nUnsaved\n";
    let working_hash = logical_content_sha256(working);
    let dirty = invoke(
        &mut api,
        "document_status",
        json!({
            "document_id": document_id,
            "working_copy_sha256": working_hash,
            "check_external": true
        }),
        "status-dirty",
    );
    assert_eq!(dirty["state"]["dirty"], true);
    assert_eq!(dirty["state"]["external_changed"], false);

    let saved = invoke(
        &mut api,
        "document_save",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "mode": "save",
            "content": working,
            "content_sha256": working_hash
        }),
        "document-save",
    );
    assert_eq!(saved["state"]["dirty"], false);
    assert_eq!(saved["state"]["external_changed"], false);
    let saved_revision = saved["revision"].as_str().expect("saved revision");

    let unchanged_session = invoke(
        &mut api,
        "session_save",
        json!({
            "expected_revision": session_revision,
            "session": document_session(&path, &document_id, &provider_id)
        }),
        "session-save-noop",
    );
    assert_eq!(
        unchanged_session["session"]["workspaces"][2]["tabs"][0]["tab_id"],
        document_id
    );

    let closed = invoke(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": saved_revision,
            "working_copy_sha256": working_hash,
            "dirty_policy": "error"
        }),
        "document-close",
    );
    assert_eq!(closed["closed"], true);
}

#[test]
fn session_and_document_capabilities_keep_their_error_contracts() {
    let fixture = Fixture::new("errors");
    let path = fixture.document();
    let mut api = fixture.api();
    let opened = invoke(
        &mut api,
        "document_open",
        json!({"path": path, "mode": "edit", "include_content": false}),
        "open-errors",
    );
    let document_id = opened["document"]["document_id"]
        .as_str()
        .expect("document id");
    let revision = opened["state"]["revision"].as_str().expect("revision");
    let clean_hash = opened["state"]["baseline"]["logical_sha256"]
        .as_str()
        .expect("clean hash");

    let stale_document = api
        .invoke(
            "document_save",
            json!({
                "document_id": document_id,
                "expected_revision": "rev-stale",
                "mode": "save",
                "content": "changed\n",
                "content_sha256": logical_content_sha256("changed\n")
            }),
            context("stale-document"),
        )
        .expect_err("stale document revision");
    assert_eq!(stale_document.code, "document_revision_conflict");

    let invalid_session = api
        .invoke(
            "session_save",
            json!({
                "expected_revision": "rev-stale",
                "session": document_session(&path, document_id, "markdown")
            }),
            context("stale-session"),
        )
        .expect_err("stale session revision");
    assert_eq!(invalid_session.code, "session_revision_conflict");

    let close = invoke(
        &mut api,
        "document_close",
        json!({
            "document_id": document_id,
            "expected_revision": revision,
            "working_copy_sha256": clean_hash,
            "dirty_policy": "error"
        }),
        "close-errors",
    );
    assert_eq!(close["closed"], true);
}

fn run_cli(session_path: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .env("KITE_SESSION_PATH", session_path)
        .args(args)
        .output()
        .expect("run kite-cli");
    assert!(
        output.status.success(),
        "kite-cli failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("kite-cli JSON")
}

struct McpFixture {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpFixture {
    fn new(session_path: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
            .env("KITE_SESSION_PATH", session_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn kite-mcp");
        let stdin = child.stdin.take().expect("mcp stdin");
        let stdout = child.stdout.take().expect("mcp stdout");
        Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(self.stdin, "{request}").expect("write mcp request");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read mcp response");
        serde_json::from_str(&line).expect("mcp response JSON")
    }

    fn tool(&mut self, name: &str, arguments: Value, meta: Option<Value>) -> Value {
        let mut params = json!({"name": name, "arguments": arguments});
        if let Some(meta) = meta {
            params["_meta"] = meta;
        }
        self.request("tools/call", params)
    }

    fn finish(mut self) {
        drop(self.stdin);
        let status = self.child.wait().expect("mcp exit");
        assert!(status.success(), "kite-mcp exited with {status}");
    }
}

fn tool_data(response: &Value) -> &Value {
    &response["result"]["structuredContent"]["data"]
}

#[test]
fn cli_and_mcp_workbench_fixtures_use_the_same_capability_registry() {
    let fixture = Fixture::new("adapters");
    let path = fixture.document();
    let cli_session = fixture.root.join("session-cli.json");

    let providers = run_cli(
        &cli_session,
        &[
            "--read-only",
            "call",
            "document_providers_list",
            "--args",
            "{}",
        ],
    );
    assert!(providers["data"]["providers"].as_array().is_some());
    let resolve_args = json!({"path": path}).to_string();
    let resolved = run_cli(
        &cli_session,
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
    let provider_id = resolved["data"]["provider_id"]
        .as_str()
        .expect("resolved provider id")
        .to_string();
    assert_eq!(resolved["data"]["view_kind"], "text");

    let session = json!({
        "session": document_session(&path, &document_id, &provider_id)
    })
    .to_string();
    let saved = run_cli(
        &cli_session,
        &[
            "--idempotency-key",
            "cli-workbench-session-save",
            "call",
            "session_save",
            "--args",
            &session,
        ],
    );
    assert_eq!(saved["changed"], true);
    let restore_args =
        json!({"mode":"strict","fallback_directory":fixture.root.to_string_lossy()}).to_string();
    let restored = run_cli(
        &cli_session,
        &[
            "--read-only",
            "call",
            "session_restore",
            "--args",
            &restore_args,
        ],
    );
    assert_eq!(
        restored["data"]["session"]["workspaces"][2]["tabs"][0]["tab_id"],
        document_id
    );

    let replacement = fixture.root.join("README.next.md");
    fs::write(&replacement, "# Updated\n").expect("write replacement");
    let save = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .env("KITE_SESSION_PATH", &cli_session)
        .args([
            "--idempotency-key",
            "cli-workbench-document-save",
            "document",
            "save",
            path.to_str().unwrap(),
            "--content-file",
            replacement.to_str().unwrap(),
        ])
        .output()
        .expect("run document save");
    assert!(
        save.status.success(),
        "document save failed: {}",
        String::from_utf8_lossy(&save.stderr)
    );

    let mcp_session = fixture.root.join("session-mcp.json");
    let mut mcp = McpFixture::new(&mcp_session);
    mcp.request("initialize", json!({"protocolVersion":"2024-11-05"}));
    let providers = mcp.tool("document_providers_list", json!({}), None);
    assert_eq!(providers["result"]["isError"], false);
    assert!(tool_data(&providers)["providers"].as_array().is_some());
    let resolved = mcp.tool("document_resolve", json!({"path": path}), None);
    assert_eq!(tool_data(&resolved)["view_kind"], "text");

    let opened = mcp.tool(
        "document_open",
        json!({"path": path, "mode": "edit", "include_content": true}),
        None,
    );
    let opened_data = tool_data(&opened);
    let mcp_document_id = opened_data["document"]["document_id"]
        .as_str()
        .expect("mcp document id")
        .to_string();
    let base_hash = opened_data["state"]["baseline"]["logical_sha256"]
        .as_str()
        .expect("mcp baseline hash")
        .to_string();
    let mcp_revision = opened_data["state"]["revision"]
        .as_str()
        .expect("mcp revision")
        .to_string();
    let status = mcp.tool(
        "document_status",
        json!({"document_id": mcp_document_id, "working_copy_sha256": base_hash}),
        None,
    );
    assert_eq!(tool_data(&status)["state"]["dirty"], false);
    let mcp_session_value = document_session(&path, &mcp_document_id, &provider_id);
    let saved = mcp.tool(
        "session_save",
        json!({"session": mcp_session_value}),
        Some(json!({"idempotencyKey":"mcp-workbench-session-save","confirmed":true})),
    );
    assert_eq!(saved["result"]["isError"], false);
    let restore_args = json!({"mode":"strict","fallback_directory":fixture.root.to_string_lossy()});
    let restored = mcp.tool("session_restore", restore_args, None);
    assert_eq!(
        tool_data(&restored)["session"]["workspaces"][2]["tabs"][0]["tab_id"],
        mcp_document_id
    );
    let closed = mcp.tool(
        "document_close",
        json!({
            "document_id": mcp_document_id,
            "expected_revision": mcp_revision,
            "working_copy_sha256": base_hash,
            "dirty_policy": "error"
        }),
        Some(json!({"idempotencyKey":"mcp-workbench-document-close","confirmed":true})),
    );
    assert_eq!(closed["result"]["isError"], false);
    mcp.finish();
}

#[test]
fn cli_and_mcp_call_mindmap_content_and_import_tools() {
    let fixture = Fixture::new("mindmap-adapters");
    let source = fixture.document();
    let session = fixture.root.join("mindmap-session.json");
    let cli_output = fixture.root.join("cli.xmind");
    let mcp_output = fixture.root.join("mcp.xmind");
    let read = json!({"operation": "preview", "source_path": source}).to_string();
    let preview = run_cli(
        &session,
        &[
            "--read-only",
            "call",
            "mindmap_import_inspect",
            "--args",
            &read,
        ],
    );
    let generate_args = |output: &Path| {
        json!({"source_path": source, "output_path": output,
        "expected_source_sha256": preview["data"]["source_sha256"]})
    };
    let generated = run_cli(
        &session,
        &[
            "--confirm",
            "--idempotency-key",
            "import-cli",
            "call",
            "mindmap_import_convert",
            "--args",
            &generate_args(&cli_output).to_string(),
        ],
    );
    assert_eq!(generated["data"]["source_unchanged"], true);

    let mut mcp = McpFixture::new(&session);
    mcp.request("initialize", json!({"protocolVersion":"2024-11-05"}));
    let detected = mcp.tool(
        "mindmap_import_inspect",
        json!({"operation":"detect", "source_path":source}),
        None,
    );
    assert_eq!(tool_data(&detected)["source"]["format"]["id"], "markdown");
    let imported = mcp.tool(
        "mindmap_import_convert",
        generate_args(&mcp_output),
        Some(json!({"idempotencyKey":"import-mcp", "confirmed":true})),
    );
    assert_eq!(
        tool_data(&imported)["output_sha256"],
        generated["data"]["output_sha256"]
    );
    assert_eq!(
        fs::read(&mcp_output).unwrap(),
        fs::read(&cli_output).unwrap()
    );
    let opened = mcp.tool(
        "document_open",
        json!({"path":mcp_output, "mode":"edit"}),
        None,
    );
    let content_json = &tool_data(&opened)["content"]["content_json"];
    let content: Value = serde_json::from_str(content_json.as_str().unwrap()).unwrap();
    let edit = mcp.tool("mindmap_content", json!({"content_json":content_json,"sheet_index":0,
        "request":{"operation":"sheet_edit","edit":{"rename":{"topic_id":content[0]["rootTopic"]["id"],"title":"MCP working copy"}}}}), None);
    let edited: Value =
        serde_json::from_str(tool_data(&edit)["content_json"].as_str().unwrap()).unwrap();
    assert_eq!(edited[0]["rootTopic"]["title"], "MCP working copy");
    assert_eq!(
        fs::read(&mcp_output).unwrap(),
        fs::read(cli_output).unwrap(),
        "content edit must not write"
    );
    mcp.finish();
}
