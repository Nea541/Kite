use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::asset::{CaptureAsset, CaptureSource, MAX_CAPTURE_FILE_BYTES, normalized_path, unix_ms};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};

static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(1);

pub fn default_capture_temp_root() -> PathBuf {
    std::env::var_os("KITE_CAPTURE_TEMP_DIR")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| std::env::temp_dir().join("kite-capture"))
}

pub fn persist_temp_image(
    bytes: &[u8],
    extension: &str,
    source: CaptureSource,
    scale_factor: f64,
) -> CaptureResult<CaptureAsset> {
    if bytes.len() as u64 > MAX_CAPTURE_FILE_BYTES {
        return Err(CaptureError::invalid(
            "asset_too_large",
            "capture bytes exceed the temporary asset limit",
        ));
    }
    let extension = sanitize_extension(extension)?;
    let path = create_unique_file(&default_capture_temp_root(), "capture", extension, bytes)?;
    CaptureAsset::from_path(&path, source, scale_factor, Some(unix_ms()))
}

pub fn create_unique_file(
    directory: &Path,
    stem: &str,
    extension: &str,
    bytes: &[u8],
) -> CaptureResult<PathBuf> {
    fs::create_dir_all(directory)?;
    let stem = sanitize_stem(stem);
    let extension = sanitize_extension(extension)?;
    for attempt in 0..10_000u32 {
        let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let path = directory.join(format!(
            "{stem}-{}-{sequence}{suffix}.{extension}",
            unix_ms()
        ));
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
        {
            Ok(mut file) => {
                use std::io::Write as _;
                if let Err(error) = file.write_all(bytes) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(CaptureError::from(error));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(CaptureError::from(error)),
        }
    }
    Err(CaptureError::new(
        CaptureErrorKind::Conflict,
        "temp_name_exhausted",
        "could not allocate a unique temporary capture path",
    ))
}

pub fn cleanup_temp_assets(
    root: &Path,
    max_age_ms: u64,
    max_total_bytes: u64,
    now_unix_ms: u64,
) -> CaptureResult<Vec<String>> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        files.push((path, metadata.len(), modified_ms));
    }
    files.sort_by_key(|(_, _, modified_ms)| *modified_ms);
    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    let mut removed = Vec::new();
    for (path, size, modified_ms) in files {
        let expired = now_unix_ms.saturating_sub(modified_ms) > max_age_ms;
        let over_budget = total > max_total_bytes;
        if (expired || over_budget) && fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
            removed.push(normalized_path(&path));
        }
    }
    Ok(removed)
}

fn sanitize_extension(extension: &str) -> CaptureResult<&str> {
    let extension = extension.trim().trim_start_matches('.');
    if extension.is_empty()
        || extension.len() > 10
        || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(CaptureError::invalid(
            "invalid_file_extension",
            "file extension must contain only ASCII letters and digits",
        ));
    }
    Ok(match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "jpg",
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "bmp" => "bmp",
        "ico" => "ico",
        _ => {
            return Err(CaptureError::invalid(
                "unsupported_image_format",
                format!("unsupported temporary image extension: {extension}"),
            ));
        }
    })
}

fn sanitize_stem(stem: &str) -> String {
    let stem = stem
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string();
    if stem.is_empty() {
        "capture".to_string()
    } else {
        stem.chars().take(80).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_and_stem_sanitization_are_safe() {
        let root = std::env::temp_dir().join(format!(
            "kite-capture-temp-safe-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let file = create_unique_file(&root, "../bad:name", "png", b"payload").expect("temp file");
        let name = file.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("bad_name-"));
        assert!(!name.contains(':'));
        assert!(file.starts_with(&root));
        assert!(sanitize_extension("../png").is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cleanup_removes_expired_files_and_respects_size_budget() {
        let root = std::env::temp_dir().join(format!(
            "kite-capture-temp-cleanup-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        let old = create_unique_file(&root, "old", "png", &[0u8; 8]).expect("old file");
        let new = create_unique_file(&root, "new", "png", &[0u8; 8]).expect("new file");
        let now = unix_ms();
        let removed = cleanup_temp_assets(&root, 1, 0, now).expect("cleanup");
        assert_eq!(removed.len(), 2);
        assert!(!old.exists());
        assert!(!new.exists());
        let _ = fs::remove_dir_all(root);
    }
}
