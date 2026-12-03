use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::core_api::{CoreApi, ExecutionContext};
use serde_json::json;

fn context(key: &str) -> ExecutionContext {
    ExecutionContext {
        trace_id: format!("favorites-test-{key}"),
        idempotency_key: Some(key.to_string()),
        confirmed: true,
        ..ExecutionContext::default()
    }
}

#[test]
fn favorites_round_trip_uses_a_capability_owned_store() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-favorites-capability-{}-{unique}",
        std::process::id()
    ));
    fs::create_dir_all(&root).expect("create fixture root");
    let mut api = CoreApi::new().with_favorites_path(root.join("favorites.json"));

    let added = api
        .invoke(
            "favorites_add",
            json!({
                "path": root.to_string_lossy(),
                "name": "Workspace",
                "is_directory": true
            }),
            context("add"),
        )
        .expect("add favorite");
    assert!(added.changed);
    assert_eq!(added.data["added"], true);
    assert_eq!(added.data["entries"][0]["name"], "Workspace");

    let duplicate = api
        .invoke(
            "favorites_add",
            json!({
                "path": root.to_string_lossy(),
                "name": "Workspace duplicate",
                "is_directory": true
            }),
            context("duplicate"),
        )
        .expect("add duplicate favorite");
    assert!(!duplicate.changed);
    assert_eq!(duplicate.data["added"], false);

    let listed = api
        .invoke("favorites_list", json!({}), ExecutionContext::default())
        .expect("list favorites");
    assert_eq!(listed.data["entries"].as_array().unwrap().len(), 1);

    let removed = api
        .invoke(
            "favorites_remove",
            json!({ "path": root.to_string_lossy() }),
            context("remove"),
        )
        .expect("remove favorite");
    assert!(removed.changed);
    assert_eq!(removed.data["removed"], true);

    fs::remove_dir_all(root).expect("cleanup");
}
