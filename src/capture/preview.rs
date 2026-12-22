use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::asset::hash_file;
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};
use crate::text_editor::{self, TextDocument, TextLineEnding};

const PREVIEW_HASH_LIMIT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum PreviewKind {
    Image,
    Video,
    Text,
    Code,
    Markdown,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct PreviewCapabilities {
    pub preview: bool,
    pub edit: bool,
    pub zoom: bool,
    pub line_numbers: bool,
    pub markdown_preview: bool,
    pub external_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct PreviewDocument {
    pub path: String,
    pub display_name: String,
    pub kind: PreviewKind,
    pub mime_type: String,
    pub byte_len: u64,
    pub modified_unix_ms: Option<u64>,
    pub content_sha256: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub language: Option<String>,
    pub capabilities: PreviewCapabilities,
    pub read_only_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct DocumentReadResult {
    pub path: String,
    pub text: String,
    pub language: String,
    pub line_ending: String,
    pub has_bom: bool,
    pub content_sha256: String,
    pub byte_len: u64,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSaveInput {
    pub path: String,
    pub text: String,
    pub expected_sha256: String,
    #[serde(default)]
    pub line_ending: Option<String>,
    #[serde(default)]
    pub has_bom: Option<bool>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub destination_path: Option<String>,
    #[serde(default)]
    pub overwrite: Option<bool>,
    #[serde(default)]
    pub expected_target_disk_sha256: Option<String>,
}

pub fn inspect_preview(path: &Path) -> CaptureResult<PreviewDocument> {
    let metadata = fs::metadata(path).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::NotFound,
            "preview_not_found",
            format!(
                "preview target is not accessible: {} ({error})",
                path.display()
            ),
        )
    })?;
    if !metadata.is_file() {
        return Err(CaptureError::invalid(
            "preview_not_file",
            "preview target must be a regular file",
        ));
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let language = text_editor::language_for_path(path);
    let (kind, mime_type, capabilities, image_dimensions, read_only_reason) =
        if crate::preview::is_raster_image_preview_path(path) {
            let dimensions = image_dimensions(path)?;
            (
                PreviewKind::Image,
                image_mime_type(&extension).to_string(),
                PreviewCapabilities {
                    preview: true,
                    edit: false,
                    zoom: true,
                    line_numbers: false,
                    markdown_preview: false,
                    external_open: true,
                },
                Some(dimensions),
                None,
            )
        } else if crate::preview::is_video_preview_path(path) {
            (
                PreviewKind::Video,
                video_mime_type(&extension).to_string(),
                PreviewCapabilities {
                    preview: true,
                    edit: false,
                    zoom: false,
                    line_numbers: false,
                    markdown_preview: false,
                    external_open: true,
                },
                None,
                None,
            )
        } else if text_editor::is_markdown_path(path) {
            (
                PreviewKind::Markdown,
                "text/markdown".to_string(),
                text_capabilities(true),
                None,
                None,
            )
        } else if text_editor::is_text_path(path) {
            let kind = if language == "text" {
                PreviewKind::Text
            } else {
                PreviewKind::Code
            };
            (
                kind,
                "text/plain".to_string(),
                text_capabilities(false),
                None,
                None,
            )
        } else {
            (
                PreviewKind::Unsupported,
                mime_type_for_extension(&extension).to_string(),
                PreviewCapabilities {
                    preview: false,
                    edit: false,
                    zoom: false,
                    line_numbers: false,
                    markdown_preview: false,
                    external_open: true,
                },
                None,
                Some("No Kite provider supports this format yet; open it with the system application.".to_string()),
            )
        };

    // Video preview renders a bounded OS thumbnail and hands playback to the
    // platform player. Hashing the entire media file would add latency without
    // contributing to preview correctness or the editor conflict model.
    let content_sha256 = if kind != PreviewKind::Video && metadata.len() <= PREVIEW_HASH_LIMIT_BYTES
    {
        Some(hash_file(path)?)
    } else {
        None
    };
    let modified_unix_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64);

    Ok(PreviewDocument {
        path: absolute_path(path),
        display_name: path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned()),
        kind,
        mime_type,
        byte_len: metadata.len(),
        modified_unix_ms,
        content_sha256,
        image_width: image_dimensions.map(|dimensions| dimensions.0),
        image_height: image_dimensions.map(|dimensions| dimensions.1),
        language: if matches!(
            kind,
            PreviewKind::Unsupported | PreviewKind::Image | PreviewKind::Video
        ) {
            None
        } else {
            Some(language)
        },
        capabilities,
        read_only_reason,
    })
}

pub fn read_document(path: &Path, max_bytes: Option<u64>) -> CaptureResult<DocumentReadResult> {
    let document = TextDocument::open_editable(path).map_err(map_text_error)?;
    let mut text = document.text.to_string();
    let limit = max_bytes.unwrap_or(text_editor::MAX_TEXT_FILE_BYTES);
    if limit == 0 {
        return Err(CaptureError::invalid(
            "invalid_max_bytes",
            "maxBytes must be greater than zero",
        ));
    }
    let mut truncated = false;
    if text.len() as u64 > limit {
        let end = floor_char_boundary(&text, limit.min(usize::MAX as u64) as usize);
        text.truncate(end);
        truncated = true;
    }
    Ok(document_result(document, text, truncated))
}

pub fn save_document(input: DocumentSaveInput) -> CaptureResult<DocumentReadResult> {
    let limit = input.max_bytes.unwrap_or(text_editor::MAX_TEXT_FILE_BYTES);
    if limit == 0 {
        return Err(CaptureError::invalid(
            "invalid_max_bytes",
            "maxBytes must be greater than zero",
        ));
    }
    if input.expected_sha256.trim().is_empty() {
        return Err(CaptureError::invalid(
            "expected_hash_required",
            "document.save requires expectedSha256 to prevent overwriting external changes",
        ));
    }
    let mode = input.mode.as_deref().unwrap_or("save");
    if !matches!(mode, "save" | "save_as") {
        return Err(CaptureError::invalid(
            "invalid_document_save_mode",
            "document.save mode must be save or save_as",
        ));
    }

    let document = TextDocument::open_editable(Path::new(&input.path)).map_err(map_text_error)?;
    if document.content_sha256 != input.expected_sha256 {
        return Err(CaptureError::new(
            CaptureErrorKind::Conflict,
            "document_conflict",
            "document changed outside Kite; reload before saving",
        )
        .with_recovery("Read the document again and retry with its current content hash."));
    }

    let saved = if mode == "save_as" {
        let destination = input
            .destination_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                CaptureError::invalid(
                    "document_destination_required",
                    "document.save mode=save_as requires destinationPath",
                )
            })?;
        let destination = Path::new(destination);
        if destination.exists() {
            if !input.overwrite.unwrap_or(false) {
                return Err(CaptureError::new(
                    CaptureErrorKind::Conflict,
                    "document_save_target_exists",
                    "save-as target already exists; confirm overwrite before retrying",
                )
                .with_recovery("Confirm overwrite or choose a different destination."));
            }
            if let Some(expected) = input.expected_target_disk_sha256.as_deref() {
                let current = hash_file(destination)?;
                if current != expected {
                    return Err(CaptureError::new(
                        CaptureErrorKind::Conflict,
                        "document_target_changed",
                        "save-as target changed outside Kite; reload the target before overwriting",
                    )
                    .with_recovery(
                        "Choose another destination or refresh the target fingerprint.",
                    ));
                }
            }
        }
        document
            .save_as(destination, &input.text)
            .map_err(map_text_error)?
    } else if !text_editor::is_packaged_document_path(Path::new(&input.path))
        && (input.line_ending.is_some() || input.has_bom.is_some())
    {
        let line_ending = input
            .line_ending
            .as_deref()
            .and_then(TextLineEnding::parse)
            .unwrap_or(document.line_ending);
        text_editor::save_text_document(
            Path::new(&input.path),
            &input.text,
            line_ending,
            input.has_bom.unwrap_or(document.has_bom),
            &input.expected_sha256,
        )
        .map_err(map_text_error)?
    } else {
        document.save(&input.text).map_err(map_text_error)?
    };

    let mut text = saved.text.to_string();
    let truncated = text.len() as u64 > limit;
    if truncated {
        let end = floor_char_boundary(&text, limit.min(usize::MAX as u64) as usize);
        text.truncate(end);
    }
    Ok(document_result(saved, text, truncated))
}
fn text_capabilities(markdown: bool) -> PreviewCapabilities {
    PreviewCapabilities {
        preview: true,
        edit: true,
        zoom: false,
        line_numbers: true,
        markdown_preview: markdown,
        external_open: true,
    }
}

fn document_result(document: TextDocument, text: String, truncated: bool) -> DocumentReadResult {
    DocumentReadResult {
        path: absolute_path(&document.path),
        text,
        language: document.language,
        line_ending: document.line_ending.as_str().to_string(),
        has_bom: document.has_bom,
        content_sha256: document.content_sha256,
        byte_len: document.byte_len,
        truncated,
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn image_dimensions(path: &Path) -> CaptureResult<(u32, u32)> {
    let reader = image::ImageReader::open(path)
        .map_err(CaptureError::from)?
        .with_guessed_format()
        .map_err(CaptureError::from)?;
    let dimensions = reader.into_dimensions().map_err(CaptureError::from)?;
    if dimensions.0 == 0 || dimensions.1 == 0 {
        return Err(CaptureError::invalid(
            "invalid_image_dimensions",
            "preview image has invalid dimensions",
        ));
    }
    Ok(dimensions)
}

fn map_text_error(message: String) -> CaptureError {
    let lower = message.to_ascii_lowercase();
    let kind = if message.contains("已在 Kite 外被修改") {
        CaptureErrorKind::Conflict
    } else if message.contains("超过") {
        CaptureErrorKind::InvalidInput
    } else if lower.contains("no such file") || lower.contains("not found") {
        CaptureErrorKind::NotFound
    } else {
        CaptureErrorKind::External
    };
    let code = match kind {
        CaptureErrorKind::Conflict => "document_conflict",
        CaptureErrorKind::InvalidInput => "invalid_document",
        CaptureErrorKind::NotFound => "document_not_found",
        _ => "document_io",
    };
    CaptureError::new(kind, code, message)
}

fn absolute_path(path: &Path) -> String {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|directory| directory.join(path))
            .unwrap_or_else(|_| PathBuf::from(path))
    };
    path.to_string_lossy().into_owned()
}

fn image_mime_type(extension: &str) -> &'static str {
    match extension {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn video_mime_type(extension: &str) -> &'static str {
    match extension {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "mpg" | "mpeg" => "video/mpeg",
        "3gp" => "video/3gpp",
        "ts" => "video/mp2t",
        _ => "video/octet-stream",
    }
}

fn mime_type_for_extension(extension: &str) -> &'static str {
    match extension {
        "md" | "markdown" => "text/markdown",
        "txt" | "log" => "text/plain",
        "pdf" => "application/pdf",
        "svg" => "image/svg+xml",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::capture::asset::unix_ms;

    fn temp_root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kite-capture-preview-{label}-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir_all(&path).expect("temp directory");
        path
    }

    #[test]
    fn preview_inspect_classifies_images_text_code_and_markdown() {
        let root = temp_root("inspect");
        let image_path = root.join("image.png");
        RgbaImage::from_pixel(12, 8, Rgba([0, 0, 0, 255]))
            .save(&image_path)
            .expect("image");
        let text_path = root.join("notes.txt");
        fs::write(&text_path, "hello").expect("text");
        let code_path = root.join("main.rs");
        fs::write(&code_path, "fn main() {}").expect("code");
        let markdown_path = root.join("README.md");
        fs::write(&markdown_path, "# Kite").expect("markdown");
        let video_path = root.join("clip.mp4");
        fs::write(&video_path, "video fixture").expect("video");

        let image = inspect_preview(&image_path).expect("image preview");
        assert_eq!(image.kind, PreviewKind::Image);
        assert_eq!((image.image_width, image.image_height), (Some(12), Some(8)));
        assert_eq!(
            inspect_preview(&text_path).expect("text").kind,
            PreviewKind::Text
        );
        assert_eq!(
            inspect_preview(&code_path).expect("code").kind,
            PreviewKind::Code
        );
        assert_eq!(
            inspect_preview(&markdown_path).expect("markdown").kind,
            PreviewKind::Markdown
        );
        let video = inspect_preview(&video_path).expect("video preview");
        assert_eq!(video.kind, PreviewKind::Video);
        assert!(video.capabilities.preview);
        assert!(!video.capabilities.edit);
        assert_eq!(video.language, None);
        assert_eq!(
            video.content_sha256, None,
            "video preview must not hash the whole media file"
        );
        assert_eq!(
            inspect_preview(&code_path)
                .expect("capabilities")
                .language
                .as_deref(),
            Some("rust")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn document_read_save_round_trip_guards_external_changes() {
        let root = temp_root("document");
        let path = root.join("notes.txt");
        fs::write(&path, "first line\r\nsecond line\r\n").expect("write fixture");
        let read = read_document(&path, None).expect("read document");
        assert_eq!(read.line_ending, "crlf");
        assert_eq!(read.text, "first line\nsecond line\n");
        let saved = save_document(DocumentSaveInput {
            path: path.to_string_lossy().into_owned(),
            text: "updated\n".to_string(),
            expected_sha256: read.content_sha256.clone(),
            line_ending: Some("lf".to_string()),
            has_bom: Some(false),
            max_bytes: None,
            mode: None,
            destination_path: None,
            overwrite: None,
            expected_target_disk_sha256: None,
        })
        .expect("save document");
        assert_eq!(saved.text.as_str(), "updated\n");
        assert_eq!(fs::read_to_string(&path).expect("saved bytes"), "updated\n");

        let conflict = save_document(DocumentSaveInput {
            path: path.to_string_lossy().into_owned(),
            text: "stale\n".to_string(),
            expected_sha256: read.content_sha256,
            line_ending: None,
            has_bom: None,
            max_bytes: None,
            mode: None,
            destination_path: None,
            overwrite: None,
            expected_target_disk_sha256: None,
        })
        .expect_err("stale hash must conflict");
        assert_eq!(conflict.code, "document_conflict");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn document_read_bounds_utf8_without_splitting_a_codepoint() {
        let root = temp_root("bounded");
        let path = root.join("unicode.txt");
        fs::write(&path, "Kite截图预览").expect("write unicode");
        let read = read_document(&path, Some(5)).expect("bounded read");
        assert!(read.truncated);
        assert_eq!(read.text, "Kite");
        let _ = fs::remove_dir_all(root);
    }
}
