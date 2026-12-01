//! UI-independent adapter for the Preview/Edit capability family.
//!
//! Renderers use this client instead of re-implementing format classification,
//! text decoding, line-ending preservation, or SHA-256 conflict detection.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::capture::{DocumentReadResult, DocumentSaveInput, PreviewDocument, PreviewKind};
use crate::core_api::{CoreClient, CoreError, CoreErrorKind, CoreRequest, CoreResult};
use crate::preview::{PreviewImageData, load_image_preview};

#[derive(Clone)]
pub struct PreviewClient {
    core: CoreClient,
}

#[derive(Clone, Debug)]
pub struct LoadedPreview {
    pub preview: PreviewDocument,
    pub document: Option<DocumentReadResult>,
    pub image: Option<PreviewImageData>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewClientError {
    pub kind: CoreErrorKind,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub recovery: Option<String>,
}

impl PreviewClientError {
    pub fn is_conflict(&self) -> bool {
        self.kind == CoreErrorKind::Conflict || self.code == "document_conflict"
    }

    fn internal(code: &str, message: impl Into<String>) -> Self {
        Self {
            kind: CoreErrorKind::Internal,
            code: code.to_string(),
            message: message.into(),
            retryable: false,
            recovery: None,
        }
    }

    fn image_decode(message: impl Into<String>) -> Self {
        Self {
            kind: CoreErrorKind::External,
            code: "preview_image_decode_failed".to_string(),
            message: message.into(),
            retryable: true,
            recovery: Some("Verify the image file and try loading it again.".to_string()),
        }
    }
}

impl From<CoreError> for PreviewClientError {
    fn from(error: CoreError) -> Self {
        Self {
            kind: error.kind,
            code: error.code,
            message: error.message,
            retryable: error.retryable,
            recovery: error.recovery.map(|value| value.into_string()),
        }
    }
}

impl Default for PreviewClient {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewClient {
    pub fn new() -> Self {
        Self {
            core: CoreClient::new(),
        }
    }

    pub fn with_core_client(core: CoreClient) -> Self {
        Self { core }
    }

    /// Inspects a file through `preview.inspect`, then reads text or an image
    /// through the owning Core capabilities. Format decisions stay in Core.
    pub fn load(
        &self,
        path: &Path,
        max_image_width: u32,
        max_image_height: u32,
    ) -> Result<LoadedPreview, PreviewClientError> {
        let result = self
            .core
            .invoke_request(CoreRequest::CapturePreviewInspect {
                path: path.to_string_lossy().into_owned(),
            })?;
        let preview: PreviewDocument = extract_field(&result, "preview")?;
        let document = if preview.capabilities.preview
            && matches!(
                preview.kind,
                PreviewKind::Text | PreviewKind::Code | PreviewKind::Markdown
            ) {
            Some(self.read_document(path)?)
        } else {
            None
        };
        let image = if preview.capabilities.preview
            && preview.kind == PreviewKind::Image
            && crate::preview::is_raster_image_preview_path(path)
        {
            Some(
                load_image_preview(path, max_image_width, max_image_height)
                    .map_err(PreviewClientError::image_decode)?,
            )
        } else {
            None
        };
        Ok(LoadedPreview {
            preview,
            document,
            image,
        })
    }

    pub fn read_document(&self, path: &Path) -> Result<DocumentReadResult, PreviewClientError> {
        let result = self.core.invoke_request(CoreRequest::DocumentRead {
            path: path.to_string_lossy().into_owned(),
            max_bytes: None,
        })?;
        extract_field(&result, "document")
    }

    /// Save the active buffer to a new or existing destination while keeping
    /// `document.save` as the only write path and conflict guard.
    pub fn save_document_as(
        &self,
        target: &Path,
        text: String,
        line_ending: Option<String>,
        has_bom: Option<bool>,
    ) -> Result<DocumentReadResult, PreviewClientError> {
        use std::fs::OpenOptions;
        let created = !target.exists();
        if created {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)
                .map_err(|error| {
                    PreviewClientError::internal(
                        "preview_save_as_target",
                        format!("cannot create save-as destination: {error}"),
                    )
                })?;
        }
        let result = self.read_document(target).and_then(|current| {
            self.save_document(target, text, current.content_sha256, line_ending, has_bom)
        });
        if result.is_err() && created {
            let _ = std::fs::remove_file(target);
        }
        result
    }

    pub fn overwrite_document(
        &self,
        path: &Path,
        text: String,
        line_ending: Option<String>,
        has_bom: Option<bool>,
    ) -> Result<DocumentReadResult, PreviewClientError> {
        let current = self.read_document(path)?;
        self.save_document(path, text, current.content_sha256, line_ending, has_bom)
    }
    pub fn save_document(
        &self,
        path: &Path,
        text: String,
        expected_sha256: String,
        line_ending: Option<String>,
        has_bom: Option<bool>,
    ) -> Result<DocumentReadResult, PreviewClientError> {
        let result = self.core.invoke_request(CoreRequest::CaptureDocumentSave {
            input: DocumentSaveInput {
                path: path.to_string_lossy().into_owned(),
                text,
                expected_sha256,
                line_ending,
                has_bom,
                max_bytes: None,
            },
        })?;
        extract_field(&result, "document")
    }
}

fn extract_field<T: DeserializeOwned>(
    result: &CoreResult,
    field: &str,
) -> Result<T, PreviewClientError> {
    let value: Value = result.data.get(field).cloned().ok_or_else(|| {
        PreviewClientError::internal(
            "preview_result_missing_field",
            format!("Core result did not contain {field}"),
        )
    })?;
    serde_json::from_value(value).map_err(|error| {
        PreviewClientError::internal(
            "preview_result_invalid",
            format!("Core result field {field} was invalid: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::capture::PreviewKind;

    use super::PreviewClient;

    fn temporary_root(label: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "kite-preview-client-{label}-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("create preview fixture directory");
        root
    }

    #[test]
    fn load_classifies_markdown_and_reads_through_core() {
        let root = temporary_root("markdown");
        let path = root.join("notes.md");
        fs::write(&path, "# Hello\n").expect("write Markdown fixture");
        let loaded = PreviewClient::new()
            .load(&path, 640, 480)
            .expect("load Markdown preview");
        assert_eq!(loaded.preview.kind, PreviewKind::Markdown);
        assert_eq!(loaded.document.expect("document payload").text, "# Hello\n");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn save_as_creates_a_new_destination_without_changing_the_source() {
        let root = temporary_root("save-as");
        let source = root.join("source.txt");
        let destination = root.join("copy.txt");
        fs::write(&source, "original\n").expect("write source fixture");
        let client = PreviewClient::new();
        let loaded = client.load(&source, 640, 480).expect("load source");
        let saved = client
            .save_document_as(
                &destination,
                "copied\n".to_string(),
                loaded
                    .document
                    .as_ref()
                    .map(|document| document.line_ending.clone()),
                loaded.document.as_ref().map(|document| document.has_bom),
            )
            .expect("save as through Core");
        assert_eq!(saved.path, destination.to_string_lossy());
        assert_eq!(
            fs::read_to_string(&source).expect("read source"),
            "original\n"
        );
        assert_eq!(
            fs::read_to_string(&destination).expect("read destination"),
            "copied\n"
        );
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn save_preserves_bom_and_crlf_and_rejects_external_changes() {
        let root = temporary_root("save");
        let path = root.join("notes.txt");
        fs::write(&path, b"\xEF\xBB\xBFfirst\r\n").expect("write text fixture");
        let client = PreviewClient::new();
        let loaded = client.load(&path, 640, 480).expect("load text preview");
        let document = loaded.document.expect("document payload");
        let saved = client
            .save_document(
                &path,
                "first\nsecond\n".to_string(),
                document.content_sha256,
                Some(document.line_ending),
                Some(document.has_bom),
            )
            .expect("save through Core");
        assert!(saved.has_bom);
        assert_eq!(
            fs::read(&path).expect("read saved fixture"),
            b"\xEF\xBB\xBFfirst\r\nsecond\r\n"
        );

        let stale = saved.content_sha256;
        fs::write(&path, "outside edit").expect("modify fixture externally");
        let error = client
            .save_document(
                &path,
                "inside edit".to_string(),
                stale,
                Some(saved.line_ending),
                Some(saved.has_bom),
            )
            .expect_err("external change must conflict");
        assert!(error.is_conflict());
        assert_eq!(error.code, "document_conflict");
        let _ = fs::remove_dir_all(root);
    }
}
