//! Opt-in JSONL trace for physical Windows Mindmap keyboard acceptance.
//!
//! The trace is active only in `mindmap-acceptance` builds and only when
//! `KITE_MINDMAP_ACCEPTANCE_TRACE` names an output file. Normal application
//! builds compile this module to a no-op.

use serde_json::Value;

#[cfg(feature = "mindmap-acceptance")]
use std::{
    env,
    fs::{File, OpenOptions},
    io::Write as _,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

#[cfg(feature = "mindmap-acceptance")]
static ENABLED: OnceLock<bool> = OnceLock::new();
#[cfg(feature = "mindmap-acceptance")]
static WRITER: OnceLock<Mutex<Option<File>>> = OnceLock::new();

#[cfg(feature = "mindmap-acceptance")]
pub(crate) fn enabled() -> bool {
    *ENABLED.get_or_init(|| {
        env::var_os("KITE_MINDMAP_ACCEPTANCE_TRACE").is_some_and(|value| !value.is_empty())
    })
}

#[cfg(not(feature = "mindmap-acceptance"))]
#[allow(dead_code)]
pub(crate) fn enabled() -> bool {
    false
}

#[cfg(feature = "mindmap-acceptance")]
fn trace_path() -> Option<PathBuf> {
    env::var_os("KITE_MINDMAP_ACCEPTANCE_TRACE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(feature = "mindmap-acceptance")]
pub(crate) fn record(mut record: Value) {
    if !enabled() {
        return;
    }
    if let Some(object) = record.as_object_mut() {
        let timestamp_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or_default();
        object.insert("timestamp_unix_ms".to_string(), timestamp_ms.into());
        object.insert("pid".to_string(), std::process::id().into());
    }
    let writer = WRITER.get_or_init(|| {
        let file = trace_path().and_then(|path| {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            OpenOptions::new().create(true).append(true).open(path).ok()
        });
        Mutex::new(file)
    });
    let Ok(mut guard) = writer.lock() else {
        return;
    };
    let Some(file) = guard.as_mut() else {
        return;
    };
    if serde_json::to_writer(&mut *file, &record).is_ok() {
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

#[cfg(not(feature = "mindmap-acceptance"))]
#[allow(dead_code)]
pub(crate) fn record(_record: Value) {}
