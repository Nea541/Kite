use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use kite_core::core_api::{CoreError, CoreErrorKind, CoreResult, ExecutionContext, tool_specs};
use serde_json::{Value, json};

const SNAPSHOT_PATH: &str = "tests/fixtures/core_capability_contract.snapshot.json";
const UPDATE_ENV: &str = "KITE_UPDATE_CAPABILITY_SNAPSHOT";

fn snapshot_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT_PATH)
}

fn normalize_newlines(value: &str) -> String {
    value.replace("\r\n", "\n")
}

fn update_requested() -> bool {
    std::env::var(UPDATE_ENV)
        .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn error_code(kind: CoreErrorKind) -> &'static str {
    match kind {
        CoreErrorKind::Internal => "internal_error",
        CoreErrorKind::InvalidInput => "invalid_arguments",
        CoreErrorKind::Unauthorized => "unauthorized",
        CoreErrorKind::Forbidden => "forbidden",
        CoreErrorKind::NotFound => "not_found",
        CoreErrorKind::Conflict => "conflict",
        CoreErrorKind::PreconditionFailed => "precondition_failed",
        CoreErrorKind::External => "external",
        CoreErrorKind::Timeout => "timeout",
        CoreErrorKind::Cancelled => "cancelled",
        CoreErrorKind::Unsupported => "unsupported",
    }
}

fn capability_contract_document() -> Value {
    let context = ExecutionContext {
        actor: Some("contract-test".to_string()),
        trace_id: "contract-trace".to_string(),
        deadline_unix_ms: Some(1_800_000_000_000),
        idempotency_key: Some("contract-idempotency".to_string()),
        read_only: true,
        confirmed: true,
    };
    let result = CoreResult {
        trace_id: "contract-trace".to_string(),
        data: json!({ "status": "completed", "session_id": "session-123" }),
        state: Some(json!({ "status": "completed" })),
        changed: true,
        idempotent_replay: false,
        recovery_point: Some("session-123".to_string()),
    };

    let error_kinds = [
        CoreErrorKind::Internal,
        CoreErrorKind::InvalidInput,
        CoreErrorKind::Unauthorized,
        CoreErrorKind::Forbidden,
        CoreErrorKind::NotFound,
        CoreErrorKind::Conflict,
        CoreErrorKind::PreconditionFailed,
        CoreErrorKind::External,
        CoreErrorKind::Timeout,
        CoreErrorKind::Cancelled,
        CoreErrorKind::Unsupported,
    ];
    let errors = error_kinds
        .into_iter()
        .map(|kind| {
            let error = CoreError::new(error_code(kind), "contract error").with_kind(kind);
            json!({
                "kind": kind,
                "exitCode": kind.exit_code(),
                "error": error,
            })
        })
        .collect::<Vec<_>>();

    let deadline_error = CoreError::timeout("execution deadline has expired")
        .with_recovery("Retry with a later deadline or a shorter-running operation.")
        .with_details(json!({ "phase": "pre_dispatch" }));
    let cancellation_error = CoreError::new("cancelled", "operation was cancelled")
        .with_kind(CoreErrorKind::Cancelled)
        .with_recovery("Inspect recovery_point before retrying or resuming.");

    json!({
        "snapshotVersion": 1,
        "tools": tool_specs(),
        "execution": {
            "context": context,
            "result": result,
            "deadline": {
                "error": deadline_error,
                "exitCode": CoreErrorKind::Timeout.exit_code(),
            },
            "cancellation": {
                "error": cancellation_error,
                "exitCode": CoreErrorKind::Cancelled.exit_code(),
            },
            "recoveryPoint": {
                "field": "recovery_point",
                "optional": true,
                "source": "data.session_id",
            },
            "errorKinds": errors,
        },
        "adapters": {
            "cli": {
                "listTools": "list-tools",
                "baselineCall": "call",
                "successStream": "stdout",
                "errorStream": "stderr",
                "structuredBatch": "jsonl",
            },
            "mcp": {
                "listToolsMethod": "tools/list",
                "callMethod": "tools/call",
                "businessErrorFlag": "result.isError",
                "structuredErrorField": "result.structuredContent.error",
            },
        },
    })
}

#[test]
fn capability_contract_snapshot_is_current() {
    let actual = format!(
        "{}\n",
        serde_json::to_string_pretty(&capability_contract_document())
            .expect("serialize capability contract")
    );
    let path = snapshot_path();

    if update_requested() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create snapshot directory");
        }
        fs::write(&path, actual.as_bytes()).expect("write capability contract snapshot");
        return;
    }

    let expected = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "failed to read {SNAPSHOT_PATH}: {error}. Update with {UPDATE_ENV}=1 cargo test --locked --test core_api_contract capability_contract_snapshot_is_current -- --exact"
        )
    });
    let expected = normalize_newlines(&expected);
    assert_eq!(
        actual, expected,
        "capability contract snapshot drift detected. If the registry change is intentional, regenerate {SNAPSHOT_PATH} with {UPDATE_ENV}=1."
    );
}

#[test]
fn capability_registry_schema_and_annotations_are_structurally_complete() {
    let specs = tool_specs();
    assert!(!specs.is_empty(), "tool registry must not be empty");

    let mut names = BTreeSet::new();
    for spec in &specs {
        assert!(!spec.name.is_empty(), "tool name must not be empty");
        assert!(
            names.insert(spec.name.as_str()),
            "duplicate tool {}",
            spec.name
        );

        let schema = spec
            .input_schema
            .as_object()
            .unwrap_or_else(|| panic!("{} input schema must be an object", spec.name));
        assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"));
        assert_eq!(
            schema.get("additionalProperties").and_then(Value::as_bool),
            Some(false),
            "{} must reject undeclared input properties",
            spec.name
        );

        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{} schema properties must be an object", spec.name));
        let required = schema
            .get("required")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("{} schema required must be an array", spec.name));
        for required_name in required {
            let required_name = required_name
                .as_str()
                .unwrap_or_else(|| panic!("{} required names must be strings", spec.name));
            assert!(
                properties.contains_key(required_name),
                "{} requires undeclared property {required_name}",
                spec.name
            );
        }

        let annotations = spec
            .annotations
            .as_object()
            .unwrap_or_else(|| panic!("{} annotations must be an object", spec.name));
        assert_eq!(
            annotations.get("title").and_then(Value::as_str),
            Some(spec.name.as_str())
        );
        for annotation in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                annotations
                    .get(annotation)
                    .and_then(Value::as_bool)
                    .is_some(),
                "{} annotation {annotation} must be boolean",
                spec.name
            );
        }

        let read_only = annotations["readOnlyHint"].as_bool().unwrap_or(false);
        let destructive = annotations["destructiveHint"].as_bool().unwrap_or(false);
        assert!(
            !(read_only && destructive),
            "{} cannot be both read-only and destructive",
            spec.name
        );
    }
}

#[test]
fn error_exit_codes_cancellation_and_recovery_metadata_are_stable() {
    let expected = [
        (CoreErrorKind::Internal, 1),
        (CoreErrorKind::InvalidInput, 2),
        (CoreErrorKind::Unauthorized, 3),
        (CoreErrorKind::Forbidden, 3),
        (CoreErrorKind::NotFound, 4),
        (CoreErrorKind::Conflict, 5),
        (CoreErrorKind::PreconditionFailed, 5),
        (CoreErrorKind::External, 6),
        (CoreErrorKind::Timeout, 7),
        (CoreErrorKind::Cancelled, 130),
        (CoreErrorKind::Unsupported, 5),
    ];
    for (kind, exit_code) in expected {
        assert_eq!(kind.exit_code(), exit_code, "{kind:?} exit code changed");
    }

    let timeout = CoreError::timeout("deadline expired");
    assert_eq!(timeout.kind, CoreErrorKind::Timeout);
    assert_eq!(timeout.code, "timeout");
    assert!(timeout.retryable);
    assert_eq!(
        serde_json::to_value(&timeout).expect("serialize timeout")["kind"],
        "timeout"
    );

    let cancelled =
        CoreError::new("cancelled", "cancelled by caller").with_kind(CoreErrorKind::Cancelled);
    assert_eq!(cancelled.kind.exit_code(), 130);
    assert!(!cancelled.retryable);

    let context = ExecutionContext {
        deadline_unix_ms: Some(42),
        ..ExecutionContext::default()
    };
    let context = serde_json::to_value(context).expect("serialize execution context");
    assert_eq!(context["deadlineUnixMs"], 42);
    assert!(context.get("deadline_unix_ms").is_none());

    let result = CoreResult {
        trace_id: "trace".to_string(),
        data: json!({ "session_id": "session-1" }),
        state: None,
        changed: false,
        idempotent_replay: false,
        recovery_point: Some("session-1".to_string()),
    };
    let result = serde_json::to_value(result).expect("serialize core result");
    assert_eq!(result["recovery_point"], "session-1");
}
