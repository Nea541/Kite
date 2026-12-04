use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::model::{CaptureError, CaptureErrorKind, CaptureImageFormat, CaptureResult};

pub const MAX_CAPTURE_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_CAPTURE_EDGE: u32 = 32_768;
pub const MAX_CAPTURE_DECODE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSourceKind {
    Display,
    Window,
    Region,
    Clipboard,
    File,
    Derived,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSource {
    pub kind: CaptureSourceKind,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

impl CaptureSource {
    pub fn file() -> Self {
        Self {
            kind: CaptureSourceKind::File,
            id: None,
            display_name: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureAsset {
    pub schema_version: u32,
    pub asset_id: String,
    pub source: CaptureSource,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub captured_at_unix_ms: u64,
    pub temp_path: String,
    pub format: CaptureImageFormat,
    pub byte_len: u64,
    pub content_sha256: String,
}

impl CaptureAsset {
    pub fn from_path(
        path: &Path,
        source: CaptureSource,
        scale_factor: f64,
        captured_at_unix_ms: Option<u64>,
    ) -> CaptureResult<Self> {
        if !scale_factor.is_finite() || scale_factor <= 0.0 {
            return Err(CaptureError::invalid(
                "invalid_scale_factor",
                "scaleFactor must be a finite number greater than zero",
            ));
        }
        let metadata = fs::metadata(path).map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::NotFound,
                "asset_not_found",
                format!(
                    "capture asset is not accessible: {} ({error})",
                    path.display()
                ),
            )
        })?;
        if !metadata.is_file() {
            return Err(CaptureError::invalid(
                "asset_not_file",
                "capture asset path must point to a regular file",
            ));
        }
        if metadata.len() > MAX_CAPTURE_FILE_BYTES {
            return Err(CaptureError::invalid(
                "asset_too_large",
                format!(
                    "capture asset exceeds {} MiB",
                    MAX_CAPTURE_FILE_BYTES / 1024 / 1024
                ),
            ));
        }

        let reader = image::ImageReader::open(path)
            .map_err(CaptureError::from)?
            .with_guessed_format()
            .map_err(CaptureError::from)?;
        let format = reader
            .format()
            .and_then(CaptureImageFormat::from_image_format)
            .ok_or_else(|| {
                CaptureError::invalid(
                    "unsupported_image_format",
                    "capture asset format is not supported",
                )
            })?;
        let (width, height) = reader.into_dimensions().map_err(CaptureError::from)?;
        if width == 0 || height == 0 || width > MAX_CAPTURE_EDGE || height > MAX_CAPTURE_EDGE {
            return Err(CaptureError::invalid(
                "invalid_image_dimensions",
                format!("unsupported capture dimensions: {width}x{height}"),
            ));
        }
        if u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(4)
            > MAX_CAPTURE_DECODE_BYTES
        {
            return Err(CaptureError::invalid(
                "image_decode_budget_exceeded",
                "capture asset exceeds the RGBA decode budget",
            ));
        }

        let content_sha256 = hash_file(path)?;
        let captured_at_unix_ms = captured_at_unix_ms.unwrap_or_else(unix_ms);
        let asset_id = format!("capture-{}-{captured_at_unix_ms}", &content_sha256[..16]);
        Ok(Self {
            schema_version: 1,
            asset_id,
            source,
            width,
            height,
            scale_factor,
            captured_at_unix_ms,
            temp_path: normalized_path(path),
            format,
            byte_len: metadata.len(),
            content_sha256,
        })
    }

    pub fn validate(&self) -> CaptureResult<()> {
        if self.schema_version != 1 {
            return Err(CaptureError::invalid(
                "unsupported_schema_version",
                format!("unsupported capture asset schema {}", self.schema_version),
            ));
        }
        if self.width == 0
            || self.height == 0
            || self.width > MAX_CAPTURE_EDGE
            || self.height > MAX_CAPTURE_EDGE
        {
            return Err(CaptureError::invalid(
                "invalid_image_dimensions",
                "capture asset dimensions are invalid",
            ));
        }
        if !self.scale_factor.is_finite() || self.scale_factor <= 0.0 {
            return Err(CaptureError::invalid(
                "invalid_scale_factor",
                "capture asset scale factor must be greater than zero",
            ));
        }
        if self.content_sha256.len() != 64
            || !self
                .content_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(CaptureError::invalid(
                "invalid_content_hash",
                "capture asset content hash must be a SHA-256 hex string",
            ));
        }
        Ok(())
    }

    pub fn path(&self) -> PathBuf {
        PathBuf::from(&self.temp_path)
    }
}

pub fn load_capture_rgba(path: &Path) -> CaptureResult<image::RgbaImage> {
    let metadata = fs::metadata(path).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::NotFound,
            "asset_not_found",
            format!(
                "capture asset is not accessible: {} ({error})",
                path.display()
            ),
        )
    })?;
    if !metadata.is_file() || metadata.len() > MAX_CAPTURE_FILE_BYTES {
        return Err(CaptureError::invalid(
            "asset_too_large",
            "capture asset must be a regular file within the decode budget",
        ));
    }

    let mut reader = image::ImageReader::open(path)
        .map_err(CaptureError::from)?
        .with_guessed_format()
        .map_err(CaptureError::from)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_CAPTURE_EDGE);
    limits.max_image_height = Some(MAX_CAPTURE_EDGE);
    limits.max_alloc = Some(MAX_CAPTURE_DECODE_BYTES);
    reader.limits(limits);
    use image::GenericImageView as _;
    let decoded = reader.decode().map_err(CaptureError::from)?;
    let (width, height) = decoded.dimensions();
    if width == 0 || height == 0 {
        return Err(CaptureError::invalid(
            "invalid_image_dimensions",
            "capture asset has invalid dimensions",
        ));
    }
    Ok(decoded.into_rgba8())
}

pub fn hash_file(path: &Path) -> CaptureResult<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn normalized_path(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(1);

    fn fixture_asset() -> CaptureAsset {
        let root = std::env::temp_dir().join(format!(
            "kite-capture-asset-{}-{}-{}",
            std::process::id(),
            unix_ms(),
            NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("temp dir");
        let path = root.join("source.png");
        image::RgbaImage::from_pixel(12, 8, image::Rgba([1, 2, 3, 255]))
            .save(&path)
            .expect("fixture");
        let asset =
            CaptureAsset::from_path(&path, CaptureSource::file(), 2.0, Some(42)).expect("asset");
        let _ = fs::remove_dir_all(root);
        asset
    }

    #[test]
    fn capture_asset_records_hash_dimensions_scale_source_and_time() {
        let asset = fixture_asset();
        assert_eq!((asset.width, asset.height), (12, 8));
        assert_eq!(asset.scale_factor, 2.0);
        assert_eq!(asset.captured_at_unix_ms, 42);
        assert_eq!(asset.source.kind, CaptureSourceKind::File);
        assert_eq!(asset.content_sha256.len(), 64);
        assert!(asset.asset_id.starts_with("capture-"));
        asset.validate().expect("valid asset");
    }

    #[test]
    fn oversized_asset_metadata_is_rejected() {
        let mut asset = fixture_asset();
        asset.width = MAX_CAPTURE_EDGE + 1;
        let error = asset.validate().expect_err("oversized asset must fail");
        assert_eq!(error.code, "invalid_image_dimensions");
    }
}
