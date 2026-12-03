use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use kite_core::core_api::{CORE_API_CONTRACT_VERSION, contract_snapshot, tool_specs};
use serde_json::{Value, json};

fn snapshot_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("core_api_contract.json")
}

fn update_requested() -> bool {
    [
        "KITE_UPDATE_CAPABILITY_SNAPSHOT",
        "UPDATE_CORE_API_SNAPSHOT",
    ]
    .into_iter()
    .any(|name| {
        std::env::var(name)
            .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
    })
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("serialize JSON")
}

#[test]
fn contract_snapshot_matches_committed_snapshot() {
    assert_eq!(
        contract_snapshot()["schemaVersion"],
        CORE_API_CONTRACT_VERSION
    );
    let path = snapshot_path();
    let actual = pretty_json(&contract_snapshot());
    let update_snapshot = std::env::var("UPDATE_CORE_API_SNAPSHOT").ok().as_deref() == Some("1");
    assert!(
        !(update_snapshot && std::env::var_os("CI").is_some()),
        "refusing to update the Core API contract snapshot in CI; regenerate it locally after review"
    );

    if update_requested() {
        fs::create_dir_all(path.parent().expect("snapshot parent")).expect("create fixture dir");
        fs::write(&path, format!("{actual}\n")).expect("write contract snapshot");
    }

    let expected = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "cannot read {}: {error}; run KITE_UPDATE_CAPABILITY_SNAPSHOT=1 cargo test --locked --test core_api_contract contract_snapshot_matches_committed_snapshot",
            path.display()
        )
    });
    assert_eq!(
        expected.replace("\r\n", "\n").trim_end(),
        actual.replace("\r\n", "\n").trim_end(),
        "Core API contract snapshot drifted. Review the schema change, bump CORE_API_CONTRACT_VERSION when required, then regenerate with KITE_UPDATE_CAPABILITY_SNAPSHOT=1."
    );
}

#[test]
fn every_tool_has_complete_contract_metadata() {
    let tools = tool_specs();
    assert!(!tools.is_empty(), "Core API must expose at least one tool");

    let mut names = HashSet::new();
    for tool in tools {
        assert!(
            names.insert(tool.name.clone()),
            "duplicate capability name: {}",
            tool.name
        );
        assert!(!tool.name.is_empty(), "capability name must not be empty");
        assert!(
            tool.name.split('.').all(|segment| {
                !segment.is_empty()
                    && segment
                        .chars()
                        .next()
                        .is_some_and(|ch| ch.is_ascii_lowercase())
                    && segment
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            }),
            "capability name must use dot-separated ASCII identifiers: {}",
            tool.name
        );
        assert!(
            !tool.description.trim().is_empty(),
            "capability {} needs a description",
            tool.name
        );

        assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
        assert_eq!(
            tool.input_schema["additionalProperties"], false,
            "{} must reject undeclared arguments",
            tool.name
        );
        let properties = tool.input_schema["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{} properties must be an object", tool.name));
        let required = tool.input_schema["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{} required must be an array", tool.name));
        for field in required {
            let field = field
                .as_str()
                .unwrap_or_else(|| panic!("{} required entries must be strings", tool.name));
            assert!(
                properties.contains_key(field),
                "{} requires missing property {}",
                tool.name,
                field
            );
        }

        assert_eq!(tool.annotations["title"], tool.name, "{}", tool.name);
        for key in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                tool.annotations[key].is_boolean(),
                "{} is missing boolean annotation {}",
                tool.name,
                key
            );
        }
        if tool.annotations["readOnlyHint"] == true {
            assert_eq!(
                tool.annotations["destructiveHint"], false,
                "read-only capability {} cannot be destructive",
                tool.name
            );
        }
    }
}

#[test]
fn capture_capabilities_are_part_of_the_shared_contract() {
    let names = tool_specs()
        .into_iter()
        .map(|tool| tool.name)
        .collect::<HashSet<_>>();
    for capability in [
        "capture.sources",
        "capture.image",
        "annotation.apply",
        "annotation.edit",
        "ocr.recognize",
        "ocr.languages",
        "capture.long",
        "recording.gif",
        "output.copy",
        "output.save",
        "output.saveText",
        "output.share",
        "preview.inspect",
        "document.read",
        "document.save",
        "pin.inspect",
        "pin.session",
        "capture.history.inspect",
        "capture.history",
    ] {
        assert!(
            names.contains(capability),
            "missing capture contract: {capability}"
        );
    }

    let history_inspect = tool_specs()
        .into_iter()
        .find(|tool| tool.name == "capture.history.inspect")
        .expect("capture.history.inspect contract");
    assert!(history_inspect.effects.read_only);
    assert!(!history_inspect.effects.destructive);
    assert_eq!(
        history_inspect.input_schema["properties"]["action"]["enum"],
        json!(["load"])
    );
    assert_eq!(
        history_inspect.output_schema["required"],
        json!(["path", "history", "removed", "totalBytes", "changed"])
    );

    let history = tool_specs()
        .into_iter()
        .find(|tool| tool.name == "capture.history")
        .expect("capture.history contract");
    assert!(history.effects.destructive);
    assert!(history.effects.idempotent);
    assert!(!history.effects.read_only);
    assert!(
        history
            .errors
            .iter()
            .any(|error| error.code == "history_corrupt")
    );
    assert!(
        history
            .errors
            .iter()
            .any(|error| error.code == "history_asset_mismatch")
    );
    assert_eq!(
        history.input_schema["properties"]["action"]["enum"],
        json!(["save", "push", "prune", "clear", "disable"])
    );
    assert_eq!(
        history.output_schema["required"],
        json!(["path", "history", "removed", "totalBytes", "changed"])
    );
}
#[test]
fn cli_and_mcp_expose_the_shared_registry() {
    let expected = serde_json::to_value(tool_specs()).expect("serialize tool specs");

    let output = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args(["list-tools", "--compact"])
        .output()
        .expect("run kite-cli list-tools");
    assert!(
        output.status.success(),
        "kite-cli failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "kite-cli wrote to stderr");
    let cli_tools: Value = serde_json::from_slice(&output.stdout).expect("parse CLI tools");
    assert_eq!(
        cli_tools, expected,
        "CLI registry drifted from tool_specs()"
    );

    let mcp_tools = run_mcp_tools_list();
    assert_eq!(
        mcp_tools, expected,
        "MCP registry drifted from tool_specs()"
    );
}

fn run_mcp_tools_list() -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kite-mcp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kite-mcp");
    let mut stdin = child.stdin.take().expect("mcp stdin");
    let stdout = child.stdout.take().expect("mcp stdout");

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
            "method": "tools/list",
            "params": {}
        }),
    ] {
        writeln!(stdin, "{request}").expect("write MCP request");
    }
    drop(stdin);

    let responses = BufReader::new(stdout)
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(&line.expect("MCP response line"))
                .expect("parse MCP JSON")
        })
        .collect::<Vec<_>>();
    assert!(child.wait().expect("wait for kite-mcp").success());
    assert_eq!(responses.len(), 2, "unexpected MCP response count");
    responses[1]["result"]["tools"].clone()
}
