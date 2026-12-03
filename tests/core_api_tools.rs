use kite_core::core_api::{CoreApi, ExecutionContext};
use serde_json::json;

#[test]
fn tool_definitions_and_catalog_use_the_shared_registry() {
    let mut api = CoreApi::new();
    let definitions = api
        .invoke(
            "tool_definitions",
            json!({ "platform": "windows" }),
            ExecutionContext::default(),
        )
        .expect("list tool definitions");
    let tools = definitions.data["tools"]
        .as_array()
        .expect("definition list");
    assert!(tools.iter().any(|tool| tool["tool_id"] == "editor.vscode"));
    assert!(
        tools
            .iter()
            .any(|tool| tool["tool_id"] == "kite.git-client")
    );
    assert!(tools.iter().all(|tool| tool["launch_kind"].is_string()));

    let catalog = json!({
        "status": "ready",
        "tools": [
            {
                "tool_id": "editor.vscode",
                "status": "available",
                "executable_or_bundle": "C:\\Tools\\Code.exe",
                "version": null
            },
            {
                "tool_id": "diff.winmerge",
                "status": "available",
                "executable_or_bundle": "C:\\Tools\\WinMergeU.exe",
                "version": null
            }
        ]
    });
    let open = api
        .invoke(
            "tool_catalog",
            json!({
                "platform": "windows",
                "role": "open",
                "targets": [{
                    "path": "C:\\work\\README.md",
                    "name": "README.md",
                    "kind": "file"
                }],
                "working_directory": "C:\\work",
                "catalog": catalog,
                "policy": {
                    "pinned": [],
                    "hidden": [],
                    "order": [],
                    "recent": []
                }
            }),
            ExecutionContext::default(),
        )
        .expect("compose open tool catalog");
    let tools = open.data["tools"].as_array().expect("catalog tools");
    assert!(tools.iter().any(|tool| tool["tool_id"] == "editor.vscode"));
    assert!(!tools.iter().any(|tool| tool["tool_id"] == "diff.winmerge"));

    let compare = api
        .invoke(
            "tool_catalog",
            json!({
                "platform": "windows",
                "role": "compare",
                "targets": [
                    { "path": "C:\\work\\a.txt", "name": "a.txt", "kind": "file" },
                    { "path": "C:\\work\\b.txt", "name": "b.txt", "kind": "file" }
                ],
                "working_directory": "C:\\work",
                "catalog": catalog,
                "policy": {
                    "pinned": [],
                    "hidden": [],
                    "order": [],
                    "recent": []
                }
            }),
            ExecutionContext::default(),
        )
        .expect("compose compare tool catalog");
    let tools = compare.data["tools"].as_array().expect("compare tools");
    assert!(tools.iter().any(|tool| tool["tool_id"] == "diff.winmerge"));
    assert!(tools.iter().any(|tool| tool["tool_id"] == "editor.vscode"));
}
