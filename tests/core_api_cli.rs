use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kite_core::capture::{AnnotationDocument, CaptureAsset, CaptureSource};
use kite_core::core_api::tool_specs;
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

#[test]
fn capture_and_preview_capabilities_share_a_negative_semantics_matrix() {
    let capabilities = [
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
    ];
    let specs = tool_specs();
    let mut batch = Batch::start();

    for capability in capabilities {
        let spec = specs
            .iter()
            .find(|spec| spec.name == capability)
            .unwrap_or_else(|| panic!("missing capability spec: {capability}"));
        let invalid = batch.request_with_context(
            capability,
            json!([]),
            json!({
                "confirmed": true,
                "idempotencyKey": format!("capture-matrix-invalid-{capability}")
            }),
        );
        assert_eq!(invalid["ok"], false, "{capability}: {invalid}");
        assert_eq!(
            invalid["error"]["code"], "invalid_arguments",
            "{capability}: {invalid}"
        );

        let read_only = batch.request_with_context(
            capability,
            json!([]),
            json!({
                "readOnly": true,
                "confirmed": true,
                "idempotencyKey": format!("capture-matrix-read-only-{capability}")
            }),
        );
        assert_eq!(read_only["ok"], false, "{capability}: {read_only}");
        let expected_read_only_code = if spec
            .annotations
            .get("readOnlyHint")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            "invalid_arguments"
        } else {
            "read_only_mode"
        };
        assert_eq!(
            read_only["error"]["code"], expected_read_only_code,
            "{capability}: {read_only}"
        );

        let expired = batch.request_with_context(
            capability,
            json!([]),
            json!({
                "deadlineUnixMs": 1,
                "confirmed": true,
                "idempotencyKey": format!("capture-matrix-deadline-{capability}")
            }),
        );
        assert_eq!(expired["ok"], false, "{capability}: {expired}");
        assert_eq!(
            expired["error"]["code"], "timeout",
            "{capability}: {expired}"
        );
    }
}
#[test]
fn cli_lists_and_runs_capture_capabilities_through_the_core_contract() {
    let list = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args(["list-tools", "--compact"])
        .output()
        .expect("list tools");
    assert!(list.status.success());
    let tools = serde_json::from_slice::<Value>(&list.stdout).expect("tool list JSON");
    let names = tools
        .as_array()
        .expect("tool array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();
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
        assert!(names.contains(&capability), "missing {capability}");
    }
    let annotation = tools
        .as_array()
        .expect("tool array")
        .iter()
        .find(|tool| tool["name"] == "annotation.apply")
        .expect("annotation.apply spec");
    assert_eq!(annotation["schemaVersion"], 1);
    assert_eq!(annotation["outputSchema"]["type"], "object");
    assert_eq!(annotation["effects"]["readOnly"], false);
    assert!(!annotation["errors"].as_array().expect("errors").is_empty());

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("kite-cli-capture-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).expect("temp directory");
    let source = root.join("source.png");
    image::RgbaImage::from_pixel(32, 20, image::Rgba([10, 20, 30, 255]))
        .save(&source)
        .expect("fixture image");
    let output = root.join("annotated.webp");
    let arguments = json!({
        "assetPath": source.to_string_lossy(),
        "document": {
            "schemaVersion": 1,
            "assetId": "cli-fixture",
            "baseWidth": 32,
            "baseHeight": 20,
            "operations": [{
                "id": "crop",
                "type": "crop",
                "geometry": {
                    "rect": { "x": 4, "y": 2, "width": 16, "height": 10 }
                }
            }],
            "redoOperations": [],
            "revision": 1,
            "nextNumber": 1
        },
        "format": "webp",
        "outputPath": output.to_string_lossy(),
        "conflictPolicy": "error"
    })
    .to_string();
    let result = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "--trace-id",
            "cli-capture-trace",
            "call",
            "annotation.apply",
            "--args",
            arguments.as_str(),
            "--json",
        ])
        .output()
        .expect("run annotation.apply");
    assert!(
        result.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value = serde_json::from_slice::<Value>(&result.stdout).expect("CoreResult JSON");
    assert_eq!(value["trace_id"], "cli-capture-trace");
    assert_eq!(value["changed"], true);
    assert_eq!(value["data"]["rendered"]["width"], 16);
    assert_eq!(value["data"]["rendered"]["height"], 10);
    let decoded = image::open(&output).expect("decode CLI output").to_rgba8();
    assert_eq!((decoded.width(), decoded.height()), (16, 10));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn cli_recording_gif_encodes_fixture_frames_without_ui() {
    use std::fs::File;
    use std::io::BufReader;

    use image::AnimationDecoder;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("kite-cli-gif-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).expect("temp directory");
    let first = root.join("first.png");
    let second = root.join("second.png");
    image::RgbaImage::from_pixel(32, 24, image::Rgba([240, 40, 20, 255]))
        .save(&first)
        .expect("first fixture frame");
    image::RgbaImage::from_pixel(32, 24, image::Rgba([20, 60, 240, 255]))
        .save(&second)
        .expect("second fixture frame");
    let frames_path = root.join("frames.json");
    fs::write(
        &frames_path,
        serde_json::to_vec(&json!([
            { "path": first.to_string_lossy(), "timestampMs": 0 },
            { "path": second.to_string_lossy(), "timestampMs": 100 }
        ]))
        .expect("frames json"),
    )
    .expect("write frames json");
    let output_path = root.join("recording.gif");
    let result = Command::new(env!("CARGO_BIN_EXE_kite-cli"))
        .args([
            "recording",
            "gif",
            "--frames",
            frames_path.to_string_lossy().as_ref(),
            "--output",
            output_path.to_string_lossy().as_ref(),
            "--fps",
            "10",
            "--max-width",
            "16",
            "--max-height",
            "12",
        ])
        .output()
        .expect("run fixture GIF command");
    assert!(
        result.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let value = serde_json::from_slice::<Value>(&result.stdout).expect("CoreResult JSON");
    assert_eq!(value["data"]["state"], "finished");
    assert_eq!(value["data"]["progress"]["encodedFrames"], 2);
    assert_eq!(value["data"]["asset"]["width"], 16);
    assert_eq!(value["data"]["asset"]["height"], 12);

    let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(
        File::open(&output_path).expect("open GIF"),
    ))
    .expect("GIF decoder");
    let frames = decoder.into_frames().collect_frames().expect("GIF frames");
    assert_eq!(frames.len(), 2);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn cli_runs_persistent_long_capture_fixture_stitching_without_ui() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-cli-long-capture-{}-{unique}",
        std::process::id()
    ));
    let state = root.join("state");
    fs::create_dir_all(&root).expect("long-capture root");
    let canvas = image::RgbaImage::from_fn(16, 28, |x, y| {
        image::Rgba([(y * 7) as u8, (x * 13) as u8, 60, 255])
    });
    let frame_paths = [(0, 12), (8, 12), (16, 12)]
        .into_iter()
        .enumerate()
        .map(|(index, (y, height))| {
            let path = root.join(format!("frame-{index}.png"));
            image::imageops::crop_imm(&canvas, 0, y, 16, height)
                .to_image()
                .save(&path)
                .expect("save long-capture frame");
            path
        })
        .collect::<Vec<_>>();
    let operation_id = format!("cli-long-{unique}");
    let start_arguments = json!({
        "action": "start",
        "operationId": operation_id,
        "direction": "vertical",
        "mode": "automatic",
        "minOverlapPixels": 2,
        "fixture": {
            "frames": frame_paths.iter().enumerate().map(|(index, path)| json!({
                "path": path,
                "capturedAtUnixMs": 10_000 + index as u64
            })).collect::<Vec<_>>()
        }
    })
    .to_string();
    let start = kite_cli_command()
        .env("KITE_CAPTURE_LONG_STATE_DIR", &state)
        .args([
            "--trace-id",
            "cli-long-start",
            "call",
            "capture.long",
            "--args",
            start_arguments.as_str(),
            "--json",
        ])
        .output()
        .expect("start long capture");
    assert!(
        start.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&start.stderr)
    );
    let started = serde_json::from_slice::<Value>(&start.stdout).expect("start JSON");
    assert_eq!(started["data"]["state"], "running");
    assert_eq!(started["data"]["progress"]["capturedFrames"], 3);
    assert!(started["recovery_point"].as_str().is_some());

    let finish_arguments = json!({
        "action": "finish",
        "operationId": operation_id,
    })
    .to_string();
    let finish = kite_cli_command()
        .env("KITE_CAPTURE_LONG_STATE_DIR", &state)
        .args([
            "--trace-id",
            "cli-long-finish",
            "call",
            "capture.long",
            "--args",
            finish_arguments.as_str(),
            "--json",
        ])
        .output()
        .expect("finish long capture");
    assert!(
        finish.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&finish.stderr)
    );
    let finished = serde_json::from_slice::<Value>(&finish.stdout).expect("finish JSON");
    assert_eq!(finished["data"]["state"], "finished");
    assert_eq!(finished["data"]["progress"]["percent"], 1.0);
    let asset_path = finished["data"]["asset"]["tempPath"]
        .as_str()
        .expect("stitched asset path");
    let stitched = image::open(asset_path).expect("decode stitched long capture");
    assert_eq!((stitched.width(), stitched.height()), (16, 28));
    let _ = fs::remove_dir_all(root);
}
#[test]
fn cli_pin_lifecycle_persists_and_reopens_across_processes() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("kite-cli-pin-{}-{unique}", std::process::id()));
    let source = root.join("source.png");
    let state = root.join("state");
    fs::create_dir_all(&root).expect("create pin fixture");
    image::RgbaImage::from_pixel(24, 16, image::Rgba([9, 8, 7, 255]))
        .save(&source)
        .expect("save pin source");
    let asset =
        CaptureAsset::from_path(&source, CaptureSource::file(), 1.0, Some(100)).expect("asset");
    let asset = serde_json::to_value(asset).expect("serialize asset");

    let run = |tool: &str, arguments: Value, read_only: bool| -> Value {
        let mut command = kite_cli_command();
        command.env("KITE_CAPTURE_PIN_STATE_DIR", &state);
        if read_only {
            command.arg("--read-only");
        }
        let arguments = arguments.to_string();
        let output = command
            .args(["call", tool, "--args", arguments.as_str(), "--json"])
            .output()
            .expect("run pin CLI");
        assert!(
            output.status.success(),
            "pin CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("pin CoreResult JSON")
    };

    let created = run(
        "pin.session",
        json!({
            "action": "create",
            "sessionId": "pin-cli",
            "asset": asset,
            "createdAtUnixMs": 100,
            "x": 12.0,
            "y": 24.0,
        }),
        false,
    );
    assert_eq!(created["changed"], true);
    let pin_path = created["data"]["session"]["asset"]["tempPath"]
        .as_str()
        .expect("pinned asset path")
        .to_string();
    assert_ne!(pin_path, source.to_string_lossy());
    fs::remove_file(&source).expect("remove original temporary asset");

    let fetched = run(
        "pin.inspect",
        json!({ "action": "get", "sessionId": "pin-cli" }),
        true,
    );
    assert_eq!(fetched["data"]["session"]["status"], "open");
    assert_eq!(fetched["data"]["session"]["x"], 12.0);

    let updated = run(
        "pin.session",
        json!({
            "action": "update",
            "sessionId": "pin-cli",
            "x": 30.0,
            "y": 40.0,
            "opacity": 0.65,
        }),
        false,
    );
    assert_eq!(updated["changed"], true);
    assert_eq!(updated["data"]["session"]["opacity"], 0.65);

    let closed = run(
        "pin.session",
        json!({ "action": "close", "sessionId": "pin-cli", "closedAtUnixMs": 200 }),
        false,
    );
    assert_eq!(closed["data"]["session"]["status"], "closed");

    let listed = run(
        "pin.inspect",
        json!({ "action": "list", "includeClosed": true }),
        true,
    );
    assert_eq!(listed["data"]["sessions"].as_array().unwrap().len(), 1);

    let restored = run(
        "pin.session",
        json!({ "action": "restore", "sessionId": "pin-cli" }),
        false,
    );
    assert_eq!(restored["data"]["session"]["status"], "open");
    assert!(std::path::Path::new(&pin_path).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn cli_capture_history_persists_prunes_disables_and_clears() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("kite-cli-history-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).expect("create history fixture");
    let history_path = root.join("state").join("history.json");
    let make_asset = |name: &str, color: [u8; 4], captured_at: u64| -> Value {
        let path = root.join(name);
        image::RgbaImage::from_pixel(12, 9, image::Rgba(color))
            .save(&path)
            .expect("save history asset");
        serde_json::to_value(
            CaptureAsset::from_path(&path, CaptureSource::file(), 1.0, Some(captured_at))
                .expect("history asset"),
        )
        .expect("asset JSON")
    };
    let first = make_asset("first.png", [10, 20, 30, 255], 1_000);
    let second = make_asset("second.png", [40, 50, 60, 255], 2_000);
    let third = make_asset("third.png", [70, 80, 90, 255], 3_000);
    let first_id = first["assetId"].clone();
    let first_entry = json!({
        "entryId": first["assetId"],
        "asset": first,
        "createdAtUnixMs": 1_000
    });
    let second_entry = json!({
        "entryId": second["assetId"],
        "asset": second,
        "createdAtUnixMs": 2_000
    });
    let third_entry = json!({
        "entryId": third["assetId"],
        "asset": third,
        "createdAtUnixMs": 3_000
    });
    let run_write = |arguments: Value| -> Value {
        let arguments = arguments.to_string();
        let output = kite_cli_command()
            .env("KITE_CAPTURE_HISTORY_PATH", &history_path)
            .args([
                "--confirm",
                "call",
                "capture.history",
                "--args",
                arguments.as_str(),
                "--json",
            ])
            .output()
            .expect("run capture.history CLI");
        assert!(
            output.status.success(),
            "capture.history failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("capture.history CoreResult")
    };
    let run_load = |arguments: Value| -> Value {
        let arguments = arguments.to_string();
        let output = kite_cli_command()
            .env("KITE_CAPTURE_HISTORY_PATH", &history_path)
            .args([
                "--read-only",
                "call",
                "capture.history.inspect",
                "--args",
                arguments.as_str(),
                "--json",
            ])
            .output()
            .expect("run capture.history.inspect CLI");
        assert!(
            output.status.success(),
            "capture.history.inspect failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("capture.history.inspect CoreResult")
    };
    let run_error = |arguments: Value| -> Value {
        let arguments = arguments.to_string();
        let output = kite_cli_command()
            .env("KITE_CAPTURE_HISTORY_PATH", &history_path)
            .args([
                "--confirm",
                "call",
                "capture.history",
                "--args",
                arguments.as_str(),
                "--json",
            ])
            .output()
            .expect("run invalid capture.history CLI");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        serde_json::from_slice(&output.stderr).expect("capture.history error JSON")
    };

    let saved = run_write(json!({
        "action": "save",
        "history": {
            "schemaVersion": 1,
            "config": {
                "maxEntries": 2,
                "maxTotalBytes": 1048576,
                "maxAgeMs": 5000,
                "enabled": true
            },
            "entries": []
        }
    }));
    assert_eq!(saved["changed"], true);
    assert_eq!(saved["data"]["history"]["config"]["maxEntries"], 2);
    assert_eq!(
        saved["data"]["path"],
        history_path.to_string_lossy().as_ref()
    );

    let first_push = run_write(json!({
        "action": "push",
        "entry": first_entry,
        "nowUnixMs": 1_000
    }));
    assert_eq!(first_push["changed"], true);
    let second_push = run_write(json!({
        "action": "push",
        "entry": second_entry,
        "nowUnixMs": 2_000
    }));
    assert_eq!(second_push["changed"], true);
    let third_push = run_write(json!({
        "action": "push",
        "entry": third_entry,
        "nowUnixMs": 3_000
    }));
    assert_eq!(third_push["changed"], true);
    assert_eq!(
        third_push["data"]["history"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(third_push["data"]["removed"][0]["entryId"], first_id);
    let retained_asset = third_push["data"]["history"]["entries"][0]["asset"]["tempPath"]
        .as_str()
        .expect("persisted asset path")
        .to_string();
    assert!(PathBuf::from(&retained_asset).exists());

    let pruned = run_write(json!({ "action": "prune", "nowUnixMs": 10_000 }));
    assert_eq!(pruned["changed"], true);
    assert_eq!(
        pruned["data"]["history"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(pruned["data"]["removed"].as_array().unwrap().len(), 2);
    assert!(!PathBuf::from(&retained_asset).exists());

    run_write(json!({
        "action": "save",
        "history": {
            "schemaVersion": 1,
            "config": {
                "maxEntries": 50,
                "maxTotalBytes": 1048576,
                "maxAgeMs": 100000,
                "enabled": true
            },
            "entries": [second_entry.clone()]
        }
    }));
    let cleared = run_write(json!({ "action": "clear" }));
    assert_eq!(cleared["changed"], true);
    assert_eq!(cleared["data"]["removed"].as_array().unwrap().len(), 1);
    assert_eq!(
        cleared["data"]["history"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    run_write(json!({
        "action": "save",
        "history": {
            "schemaVersion": 1,
            "config": {
                "maxEntries": 50,
                "maxTotalBytes": 1048576,
                "maxAgeMs": 100000,
                "enabled": true
            },
            "entries": [second_entry.clone()]
        }
    }));
    let disabled = run_write(json!({ "action": "disable" }));
    assert_eq!(disabled["changed"], true);
    assert_eq!(disabled["data"]["history"]["config"]["enabled"], false);
    assert_eq!(
        disabled["data"]["history"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let ignored = run_write(json!({
        "action": "push",
        "entry": second_entry,
        "nowUnixMs": 120_000
    }));
    assert_eq!(ignored["changed"], false);
    assert_eq!(
        ignored["data"]["history"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let loaded = run_load(json!({ "action": "load" }));
    assert_eq!(loaded["changed"], false);
    assert_eq!(loaded["data"]["history"]["config"]["enabled"], false);
    let unknown = run_error(json!({ "action": "unknown" }));
    assert_eq!(unknown["kind"], "invalid_input");
    assert_eq!(unknown["code"], "invalid_arguments");
    let invalid = run_error(json!({ "action": "push" }));
    assert_eq!(invalid["kind"], "invalid_input");
    assert_eq!(invalid["code"], "invalid_arguments");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn cli_output_save_records_the_annotated_asset_in_history() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "kite-cli-output-history-{}-{unique}",
        std::process::id()
    ));
    let output_directory = root.join("outputs");
    let history_path = root.join("state").join("history.json");
    fs::create_dir_all(&root).expect("create output-history fixture");
    let source = root.join("source.png");
    image::RgbaImage::from_pixel(16, 12, image::Rgba([7, 11, 13, 255]))
        .save(&source)
        .expect("save source");
    let asset = CaptureAsset::from_path(&source, CaptureSource::file(), 1.0, Some(10_000))
        .expect("source asset");
    let document = AnnotationDocument::new(asset.asset_id.clone(), asset.width, asset.height);
    let history_arguments = json!({
        "action": "save",
        "history": {
            "schemaVersion": 1,
            "config": {
                "maxEntries": 50,
                "maxTotalBytes": 1048576,
                "maxAgeMs": 100000,
                "enabled": true
            },
            "entries": []
        }
    })
    .to_string();
    let saved_history = kite_cli_command()
        .env("KITE_CAPTURE_HISTORY_PATH", &history_path)
        .args([
            "--confirm",
            "call",
            "capture.history",
            "--args",
            history_arguments.as_str(),
            "--json",
        ])
        .output()
        .expect("initialize output history");
    assert!(
        saved_history.status.success(),
        "initialize history failed: {}",
        String::from_utf8_lossy(&saved_history.stderr)
    );

    let output_arguments = json!({
        "assetPath": asset.temp_path,
        "document": document,
        "format": "png",
        "destination": {
            "kind": "directory",
            "path": output_directory
        },
        "fileName": "saved.png",
        "conflictPolicy": "error"
    })
    .to_string();
    let output = kite_cli_command()
        .env("KITE_CAPTURE_HISTORY_PATH", &history_path)
        .args([
            "call",
            "output.save",
            "--args",
            output_arguments.as_str(),
            "--json",
        ])
        .output()
        .expect("run output.save");
    assert!(
        output.status.success(),
        "output.save failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let saved: Value = serde_json::from_slice(&output.stdout).expect("output.save result");
    assert_eq!(saved["changed"], true);
    assert_eq!(saved["data"]["historyRecorded"], true);
    let artifact_path = saved["data"]["artifact"]["path"]
        .as_str()
        .expect("saved artifact path")
        .to_string();

    fs::remove_file(&source).expect("remove original source");
    let load = kite_cli_command()
        .env("KITE_CAPTURE_HISTORY_PATH", &history_path)
        .args([
            "--read-only",
            "call",
            "capture.history.inspect",
            "--args",
            r#"{"action":"load"}"#,
            "--json",
        ])
        .output()
        .expect("load output history");
    assert!(
        load.status.success(),
        "history load failed: {}",
        String::from_utf8_lossy(&load.stderr)
    );
    let loaded: Value = serde_json::from_slice(&load.stdout).expect("history result");
    let entries = loaded["data"]["history"]["entries"]
        .as_array()
        .expect("history entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["entryId"], asset.asset_id);
    assert_eq!(entries[0]["outputPaths"][0], artifact_path);
    let persisted_asset = entries[0]["asset"]["tempPath"]
        .as_str()
        .expect("persisted history asset");
    assert!(PathBuf::from(persisted_asset).exists());

    let _ = fs::remove_dir_all(root);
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
