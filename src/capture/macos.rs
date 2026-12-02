#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

use super::asset::{CaptureSource, CaptureSourceKind};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};
use super::ocr::{OcrLanguage, RawOcrResult};
use super::temp::persist_temp_image;

const HELPER_ENV: &str = "KITE_MACOS_CAPTURE_HELPER";
const HELPER_NAME: &str = "kite-capture-macos";

#[derive(Debug, Deserialize)]
struct HelperEnvelope {
    ok: bool,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    error: Option<HelperError>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelperError {
    kind: String,
    code: String,
    message: String,
    #[serde(default)]
    retryable: bool,
    #[serde(default)]
    recovery: Option<String>,
    #[serde(default)]
    details: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelperCaptureImage {
    png_path: String,
    scale_factor: f64,
    source_kind: String,
    #[serde(default)]
    source_id: Option<String>,
    #[serde(default)]
    source_name: Option<String>,
}

pub(crate) fn capture_sources(arguments: &Value) -> CaptureResult<Value> {
    let data = invoke_helper("capture.sources", arguments)?;
    if !data.get("sources").is_some_and(Value::is_array) {
        return Err(CaptureError::new(
            CaptureErrorKind::Internal,
            "invalid_capture_helper_response",
            "macOS capture helper returned an invalid sources payload",
        ));
    }
    Ok(data)
}

pub(crate) fn capture_image(arguments: &Value) -> CaptureResult<Value> {
    let data = invoke_helper("capture.image", arguments)?;
    let image: HelperCaptureImage = serde_json::from_value(data).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::Internal,
            "invalid_capture_helper_response",
            format!("macOS capture helper returned an invalid image payload: {error}"),
        )
    })?;
    let _guard = HelperFileGuard::new(PathBuf::from(&image.png_path));
    let bytes = fs::read(&image.png_path).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::External,
            "capture_helper_temp_missing",
            format!("cannot read the macOS capture helper image: {error}"),
        )
    })?;
    let source_kind = match image.source_kind.as_str() {
        "display" => CaptureSourceKind::Display,
        "window" => CaptureSourceKind::Window,
        "region" => CaptureSourceKind::Region,
        other => {
            return Err(CaptureError::new(
                CaptureErrorKind::Internal,
                "invalid_capture_source_kind",
                format!("macOS capture helper returned an unsupported source kind: {other}"),
            ));
        }
    };
    let asset = persist_temp_image(
        &bytes,
        "png",
        CaptureSource {
            kind: source_kind,
            id: image.source_id,
            display_name: image.source_name,
        },
        image.scale_factor,
    )?;
    Ok(serde_json::json!({
        "asset": asset,
        "permission": "granted",
        "changed": false,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecordingFrame {
    pub path: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecordingFrames {
    #[serde(default)]
    pub frames: Vec<RecordingFrame>,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub frames_directory: Option<String>,
    #[serde(default)]
    pub duration_ms: u64,
}

pub(crate) fn collect_recording_frames(arguments: &Value) -> CaptureResult<RecordingFrames> {
    let data = invoke_helper("recording.gif", arguments)?;
    serde_json::from_value(data).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::Internal,
            "invalid_capture_helper_response",
            format!("macOS capture helper returned an invalid recording payload: {error}"),
        )
    })
}
pub(crate) fn scroll(
    direction: super::long::LongCaptureDirection,
    amount: u32,
) -> CaptureResult<()> {
    let direction = match direction {
        super::long::LongCaptureDirection::Vertical => "vertical",
        super::long::LongCaptureDirection::Horizontal => "horizontal",
    };
    let data = invoke_helper(
        "capture.long.scroll",
        &serde_json::json!({
            "direction": direction,
            "amount": amount,
        }),
    )?;
    if data.get("posted").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(CaptureError::new(
            CaptureErrorKind::External,
            "long_capture_scroll_failed",
            "macOS capture helper did not post the long-capture scroll event",
        )
        .retryable(true)
        .with_recovery("Grant Accessibility permission to Kite and retry automatic long capture."))
    }
}

pub(crate) fn copy_image(path: &str, mime_type: &str) -> CaptureResult<Value> {
    let data = invoke_helper(
        "output.copy",
        &serde_json::json!({
            "path": path,
            "mimeType": mime_type,
        }),
    )?;
    let mut payload = data.as_object().cloned().unwrap_or_default();
    payload.insert("changed".to_string(), Value::Bool(false));
    Ok(Value::Object(payload))
}

pub(crate) fn copy_text(text: &str) -> CaptureResult<Value> {
    let data = invoke_helper(
        "output.copy",
        &serde_json::json!({
            "text": text,
        }),
    )?;
    let mut payload = data.as_object().cloned().unwrap_or_default();
    payload.insert("changed".to_string(), Value::Bool(false));
    Ok(Value::Object(payload))
}

pub(crate) fn recognize_ocr(path: &str, languages: &[String]) -> CaptureResult<RawOcrResult> {
    let data = invoke_helper(
        "ocr.recognize",
        &serde_json::json!({
            "path": path,
            "languages": languages,
        }),
    )?;
    serde_json::from_value(data).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::Internal,
            "invalid_capture_helper_response",
            format!("macOS OCR helper returned an invalid result: {error}"),
        )
    })
}

pub(crate) fn ocr_languages() -> CaptureResult<Vec<OcrLanguage>> {
    let data = invoke_helper("ocr.languages", &serde_json::json!({}))?;
    serde_json::from_value(
        data.get("languages")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    )
    .map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::Internal,
            "invalid_capture_helper_response",
            format!("macOS OCR helper returned invalid language capabilities: {error}"),
        )
    })
}

pub(crate) fn share_image(path: &str) -> CaptureResult<Value> {
    let data = invoke_helper(
        "output.share",
        &serde_json::json!({
            "path": path,
        }),
    )?;
    let mut payload = data.as_object().cloned().unwrap_or_default();
    payload.insert("changed".to_string(), Value::Bool(false));
    Ok(Value::Object(payload))
}

fn invoke_helper(capability: &str, arguments: &Value) -> CaptureResult<Value> {
    let helper = helper_path().ok_or_else(|| {
        CaptureError::unsupported(capability, "macOS ScreenCaptureKit helper").with_recovery(format!(
            "Build apps/macos/build.sh so {HELPER_NAME} is installed next to the Kite executable, or set {HELPER_ENV}."
        ))
    })?;
    let mut child = Command::new(&helper)
        .arg(capability)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "capture_helper_spawn_failed",
                format!(
                    "cannot start macOS capture helper {}: {error}",
                    helper.display()
                ),
            )
            .retryable(true)
            .with_recovery("Rebuild the macOS app and verify the helper executable exists.")
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(arguments.to_string().as_bytes())
            .map_err(|error| {
                CaptureError::new(
                    CaptureErrorKind::External,
                    "capture_helper_write_failed",
                    format!("cannot send a request to the macOS capture helper: {error}"),
                )
            })?;
    }
    let stdout_reader = child.stdout.take().map(|mut stdout| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).map(|_| bytes)
        })
    });
    let stderr_reader = child.stderr.take().map(|mut stderr| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).map(|_| bytes)
        })
    });
    let timeout = match capability {
        "capture.sources" => Duration::from_secs(30),
        "capture.image" | "capture.long.scroll" => Duration::from_secs(60),
        "output.copy" => Duration::from_secs(60),
        "ocr.recognize" => Duration::from_secs(120),
        "ocr.languages" => Duration::from_secs(30),
        "output.share" => Duration::from_secs(120),
        "recording.gif" => Duration::from_secs(30 * 60),
        _ => Duration::from_secs(60),
    };
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.map(|reader| reader.join());
                let _ = stderr_reader.map(|reader| reader.join());
                return Err(CaptureError::new(
                    CaptureErrorKind::Timeout,
                    "capture_helper_timeout",
                    format!(
                        "macOS capture helper timed out after {} seconds",
                        timeout.as_secs()
                    ),
                )
                .retryable(true)
                .with_recovery(
                    "Retry after checking Screen Recording permission and the helper executable.",
                ));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.map(|reader| reader.join());
                let _ = stderr_reader.map(|reader| reader.join());
                return Err(CaptureError::new(
                    CaptureErrorKind::External,
                    "capture_helper_wait_failed",
                    format!("cannot wait for the macOS capture helper: {error}"),
                )
                .retryable(true));
            }
        }
    };
    let stdout = stdout_reader
        .and_then(|reader| reader.join().ok())
        .and_then(Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let stderr = stderr_reader
        .and_then(|reader| reader.join().ok())
        .and_then(Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let envelope = serde_json::from_str::<HelperEnvelope>(stdout.trim()).ok();
    if let Some(envelope) = envelope {
        if !envelope.ok {
            return Err(envelope.error.map(helper_error).unwrap_or_else(|| {
                CaptureError::new(
                    CaptureErrorKind::External,
                    "capture_helper_failed",
                    "macOS capture helper reported an unspecified failure",
                )
            }));
        }
        return envelope.data.ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "invalid_capture_helper_response",
                "macOS capture helper succeeded without a data payload",
            )
        });
    }
    let stderr = stderr.trim().to_string();
    let detail = if stderr.is_empty() {
        format!("helper exited with status {status}")
    } else {
        stderr
    };
    Err(CaptureError::new(
        CaptureErrorKind::External,
        "capture_helper_protocol_error",
        format!("macOS capture helper returned no valid JSON: {detail}"),
    )
    .with_details(serde_json::json!({
        "capability": capability,
        "status": status.code(),
        "stdout": stdout.chars().take(2_048).collect::<String>(),
    })))
}

fn helper_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(HELPER_ENV) {
        let path = PathBuf::from(path);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    let executable = std::env::current_exe().ok()?;
    let candidate = executable.parent()?.join(HELPER_NAME);
    candidate.is_file().then_some(candidate)
}

fn helper_error(error: HelperError) -> CaptureError {
    let kind = match error.kind.as_str() {
        "invalid_input" | "invalidInput" => CaptureErrorKind::InvalidInput,
        "unauthorized" => CaptureErrorKind::Unauthorized,
        "not_found" | "notFound" => CaptureErrorKind::NotFound,
        "conflict" => CaptureErrorKind::Conflict,
        "unsupported" => CaptureErrorKind::Unsupported,
        "cancelled" => CaptureErrorKind::Cancelled,
        "timeout" => CaptureErrorKind::Timeout,
        "internal" => CaptureErrorKind::Internal,
        _ => CaptureErrorKind::External,
    };
    let mut mapped = CaptureError::new(kind, error.code, error.message).retryable(error.retryable);
    if let Some(recovery) = error.recovery {
        mapped = mapped.with_recovery(recovery);
    }
    if let Some(details) = error.details {
        mapped = mapped.with_details(details);
    }
    mapped
}

struct HelperFileGuard {
    path: PathBuf,
}

impl HelperFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for HelperFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_errors_map_to_stable_capture_kinds() {
        let permission = helper_error(HelperError {
            kind: "external".to_string(),
            code: "screen_capture_permission_denied".to_string(),
            message: "permission denied".to_string(),
            retryable: false,
            recovery: Some("Open System Settings".to_string()),
            details: None,
        });
        assert_eq!(permission.kind, CaptureErrorKind::External);
        assert_eq!(permission.code, "screen_capture_permission_denied");
        assert_eq!(permission.recovery.as_deref(), Some("Open System Settings"));
    }

    #[test]
    fn share_authorization_and_failure_errors_remain_distinct() {
        let denied = helper_error(HelperError {
            kind: "unauthorized".to_string(),
            code: "share_permission_denied".to_string(),
            message: "sharing is not authorized".to_string(),
            retryable: false,
            recovery: Some("Allow sharing for Kite.".to_string()),
            details: None,
        });
        assert_eq!(denied.kind, CaptureErrorKind::Unauthorized);
        assert_eq!(denied.code, "share_permission_denied");

        let failed = helper_error(HelperError {
            kind: "external".to_string(),
            code: "share_ui_failed".to_string(),
            message: "share sheet failed".to_string(),
            retryable: true,
            recovery: None,
            details: None,
        });
        assert_eq!(failed.kind, CaptureErrorKind::External);
        assert_eq!(failed.code, "share_ui_failed");
        assert!(failed.retryable);
    }

    #[test]
    fn image_payload_parser_keeps_source_identity() {
        let payload = serde_json::json!({
            "pngPath": "/tmp/kite-capture.png",
            "scaleFactor": 2.0,
            "sourceKind": "window",
            "sourceId": "window:42",
            "sourceName": "Notes"
        });
        let parsed: HelperCaptureImage = serde_json::from_value(payload).expect("image payload");
        assert_eq!(parsed.source_kind, "window");
        assert_eq!(parsed.source_id.as_deref(), Some("window:42"));
        assert_eq!(parsed.scale_factor, 2.0);
    }

    #[test]
    fn helper_temp_guard_removes_the_file() {
        let path = std::env::temp_dir().join(format!(
            "kite-helper-guard-{}-{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::write(&path, b"png").expect("temp image");
        {
            let _guard = HelperFileGuard::new(path.clone());
        }
        assert!(!path.exists());
    }
}
