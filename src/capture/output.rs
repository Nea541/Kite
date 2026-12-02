use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::annotation::AnnotationDocument;
use super::asset::{CaptureAsset, CaptureSource, normalized_path, unix_ms};
use super::model::{CaptureError, CaptureErrorKind, CaptureImageFormat, CaptureResult};
use super::render::{AnnotationApplyInput, RenderedImage, apply_annotation_document};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum OutputDestinationKind {
    File,
    #[default]
    Directory,
    CurrentDirectory,
    Clipboard,
    Share,
    Pin,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", default)]
pub struct OutputDestination {
    pub kind: OutputDestinationKind,
    pub path: Option<String>,
}

impl Default for OutputDestination {
    fn default() -> Self {
        Self {
            kind: OutputDestinationKind::Directory,
            path: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum OutputConflictPolicy {
    #[default]
    Append,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct OutputSaveInput {
    pub asset_path: String,
    #[serde(default)]
    pub document: Option<AnnotationDocument>,
    #[serde(default)]
    pub format: CaptureImageFormat,
    #[serde(default)]
    pub destination: OutputDestination,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub base_directory: Option<String>,
    #[serde(default)]
    pub conflict_policy: OutputConflictPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct OutputArtifact {
    pub path: String,
    pub file_name: String,
    pub format: CaptureImageFormat,
    pub width: u32,
    pub height: u32,
    pub byte_len: u64,
    pub content_sha256: String,
    pub created_at_unix_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct OutputTextSaveInput {
    pub text: String,
    #[serde(default)]
    pub destination: OutputDestination,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub base_directory: Option<String>,
    #[serde(default)]
    pub conflict_policy: OutputConflictPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct OutputTextArtifact {
    pub path: String,
    pub file_name: String,
    pub format: String,
    pub byte_len: u64,
    pub content_sha256: String,
    pub created_at_unix_ms: u64,
}

pub fn save_output(input: OutputSaveInput) -> CaptureResult<OutputArtifact> {
    if !input.format.is_annotation_output() {
        return Err(CaptureError::invalid(
            "unsupported_output_format",
            "output.save supports PNG, JPEG, and WebP",
        ));
    }
    let asset = CaptureAsset::from_path(
        Path::new(&input.asset_path),
        CaptureSource::file(),
        1.0,
        None,
    )?;
    let document = input.document.unwrap_or_else(|| {
        AnnotationDocument::new(asset.asset_id.clone(), asset.width, asset.height)
    });
    let rendered = apply_annotation_document(AnnotationApplyInput {
        asset_path: input.asset_path,
        document,
        format: input.format,
    })?;
    save_rendered_image(
        &rendered,
        &input.destination,
        input.file_name.as_deref(),
        input.base_directory.as_deref(),
        input.conflict_policy,
    )
}

pub fn save_text_output(input: OutputTextSaveInput) -> CaptureResult<OutputTextArtifact> {
    if input.text.is_empty() {
        return Err(CaptureError::invalid(
            "empty_output_text",
            "output.saveText requires non-empty text",
        ));
    }
    let target = resolve_text_output_target(
        &input.destination,
        input.file_name.as_deref(),
        input.base_directory.as_deref(),
    )?;
    let bytes = input.text.as_bytes();
    let path = write_new_file(&target, bytes, input.conflict_policy, "txt")?;
    let file_name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "invalid_output_path",
                "resolved text output path has no file name",
            )
        })?;
    Ok(OutputTextArtifact {
        path: normalized_path(&path),
        file_name,
        format: "txt".to_string(),
        byte_len: bytes.len() as u64,
        content_sha256: format!("{:x}", Sha256::digest(bytes)),
        created_at_unix_ms: unix_ms(),
    })
}

pub fn annotation_apply_with_optional_output(
    input: AnnotationApplyInput,
    output_path: Option<&str>,
    conflict_policy: OutputConflictPolicy,
) -> CaptureResult<(RenderedImage, Option<OutputArtifact>)> {
    let rendered = apply_annotation_document(input)?;
    let artifact = match output_path {
        Some(path) if !path.trim().is_empty() => Some(save_rendered_image(
            &rendered,
            &OutputDestination {
                kind: OutputDestinationKind::File,
                path: Some(path.to_string()),
            },
            None,
            None,
            conflict_policy,
        )?),
        _ => None,
    };
    Ok((rendered, artifact))
}

pub fn save_rendered_image(
    rendered: &RenderedImage,
    destination: &OutputDestination,
    file_name: Option<&str>,
    base_directory: Option<&str>,
    conflict_policy: OutputConflictPolicy,
) -> CaptureResult<OutputArtifact> {
    let target = resolve_output_target(
        destination,
        file_name,
        base_directory,
        rendered.format,
        conflict_policy,
    )?;
    let path = write_new_file(
        &target,
        &rendered.bytes,
        conflict_policy,
        rendered.format.extension(),
    )?;
    let file_name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "invalid_output_path",
                "resolved output path has no file name",
            )
        })?;
    Ok(OutputArtifact {
        path: normalized_path(&path),
        file_name,
        format: rendered.format,
        width: rendered.width,
        height: rendered.height,
        byte_len: rendered.bytes.len() as u64,
        content_sha256: rendered.content_sha256.clone(),
        created_at_unix_ms: unix_ms(),
    })
}

pub fn default_screenshot_directory() -> PathBuf {
    dirs::picture_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Kite Screenshots")
}

fn resolve_output_target(
    destination: &OutputDestination,
    file_name: Option<&str>,
    base_directory: Option<&str>,
    format: CaptureImageFormat,
    _conflict_policy: OutputConflictPolicy,
) -> CaptureResult<PathBuf> {
    let extension = format.extension();
    let default_name = format!(
        "Screenshot_{}.{}",
        Local::now().format("%Y-%m-%d_%H-%M-%S"),
        extension
    );
    let requested_name = file_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(sanitize_file_name)
        .unwrap_or(default_name);
    let requested_name = ensure_extension(&requested_name, extension);
    match destination.kind {
        OutputDestinationKind::File => {
            let path = destination.path.as_deref().ok_or_else(|| {
                CaptureError::invalid(
                    "missing_output_path",
                    "file destination requires destination.path",
                )
            })?;
            let path = PathBuf::from(path);
            if path.is_dir() {
                Ok(path.join(requested_name))
            } else {
                Ok(PathBuf::from(ensure_extension(
                    &path.to_string_lossy(),
                    extension,
                )))
            }
        }
        OutputDestinationKind::Directory => {
            let directory = destination
                .path
                .as_deref()
                .or(base_directory)
                .map(PathBuf::from)
                .unwrap_or_else(default_screenshot_directory);
            Ok(directory.join(requested_name))
        }
        OutputDestinationKind::CurrentDirectory => {
            let directory = base_directory
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .ok_or_else(|| {
                    CaptureError::new(
                        CaptureErrorKind::External,
                        "current_directory_unavailable",
                        "current directory is unavailable",
                    )
                })?;
            Ok(directory.join(requested_name))
        }
        OutputDestinationKind::Clipboard => {
            Err(CaptureError::unsupported("output.save", "clipboard output"))
        }
        OutputDestinationKind::Share => Err(CaptureError::unsupported(
            "output.save",
            "system share output",
        )),
        OutputDestinationKind::Pin => Err(CaptureError::unsupported(
            "output.save",
            "pinned image output",
        )),
    }
}

fn resolve_text_output_target(
    destination: &OutputDestination,
    file_name: Option<&str>,
    base_directory: Option<&str>,
) -> CaptureResult<PathBuf> {
    let default_name = format!("OCR_{}.txt", Local::now().format("%Y-%m-%d_%H-%M-%S"));
    let requested_name = file_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(sanitize_file_name)
        .unwrap_or(default_name);
    let requested_name = ensure_extension(&requested_name, "txt");
    match destination.kind {
        OutputDestinationKind::File => {
            let path = destination.path.as_deref().ok_or_else(|| {
                CaptureError::invalid(
                    "missing_output_path",
                    "file destination requires destination.path",
                )
            })?;
            let path = PathBuf::from(path);
            if path.is_dir() {
                Ok(path.join(requested_name))
            } else {
                Ok(PathBuf::from(ensure_extension(
                    &path.to_string_lossy(),
                    "txt",
                )))
            }
        }
        OutputDestinationKind::Directory => {
            let directory = destination
                .path
                .as_deref()
                .or(base_directory)
                .map(PathBuf::from)
                .unwrap_or_else(default_screenshot_directory);
            Ok(directory.join(requested_name))
        }
        OutputDestinationKind::CurrentDirectory => {
            let directory = base_directory
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .ok_or_else(|| {
                    CaptureError::new(
                        CaptureErrorKind::External,
                        "current_directory_unavailable",
                        "current directory is unavailable",
                    )
                })?;
            Ok(directory.join(requested_name))
        }
        OutputDestinationKind::Clipboard => Err(CaptureError::unsupported(
            "output.saveText",
            "clipboard output",
        )),
        OutputDestinationKind::Share => Err(CaptureError::unsupported(
            "output.saveText",
            "system share output",
        )),
        OutputDestinationKind::Pin => Err(CaptureError::unsupported(
            "output.saveText",
            "pinned image output",
        )),
    }
}

fn write_new_file(
    target: &Path,
    bytes: &[u8],
    conflict_policy: OutputConflictPolicy,
    extension: &str,
) -> CaptureResult<PathBuf> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let candidate = unique_path(target, conflict_policy, extension)?;
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&candidate)
    {
        Ok(mut file) => {
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(candidate)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if conflict_policy == OutputConflictPolicy::Error {
                Err(CaptureError::new(
                    CaptureErrorKind::Conflict,
                    "output_conflict",
                    format!("output already exists: {}", candidate.display()),
                )
                .with_recovery("Choose another file name or use append conflict policy."))
            } else {
                write_new_file(target, bytes, conflict_policy, extension)
            }
        }
        Err(error) => Err(CaptureError::from(error)),
    }
}

fn unique_path(
    target: &Path,
    conflict_policy: OutputConflictPolicy,
    extension: &str,
) -> CaptureResult<PathBuf> {
    if !target.exists() {
        return Ok(target.to_path_buf());
    }
    if conflict_policy == OutputConflictPolicy::Error {
        return Err(CaptureError::new(
            CaptureErrorKind::Conflict,
            "output_conflict",
            format!("output already exists: {}", target.display()),
        )
        .with_recovery("Choose another file name or use append conflict policy."));
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stem = target
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Screenshot".to_string());
    for index in 1..=10_000u32 {
        let candidate = parent.join(format!("{stem}-{index}.{extension}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CaptureError::new(
        CaptureErrorKind::Conflict,
        "output_name_exhausted",
        "could not allocate a non-conflicting output name",
    ))
}

fn sanitize_file_name(name: &str) -> String {
    let sanitized = name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string();
    if sanitized.is_empty() {
        "Screenshot".to_string()
    } else {
        sanitized.chars().take(160).collect()
    }
}

fn ensure_extension(name: &str, extension: &str) -> String {
    let path = Path::new(name);
    if path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
        || path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| extension == "jpg" && value.eq_ignore_ascii_case("jpeg"))
    {
        name.to_string()
    } else if path.extension().is_some() {
        path.with_extension(extension)
            .to_string_lossy()
            .into_owned()
    } else {
        format!("{name}.{extension}")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::capture::annotation::{
        AnnotationOperation, AnnotationOperationKind, AnnotationRect,
    };

    fn temp_root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kite-capture-output-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&path).expect("temp directory");
        path
    }

    fn fixture(root: &Path) -> PathBuf {
        let path = root.join("source.png");
        RgbaImage::from_pixel(20, 10, Rgba([30, 60, 90, 255]))
            .save(&path)
            .expect("fixture");
        path
    }

    #[test]
    fn filename_conflicts_append_without_overwriting() {
        let root = temp_root("conflict");
        let source = fixture(&root);
        let output_dir = root.join("out");
        let mut document = AnnotationDocument::new("asset", 20, 10);
        document
            .push(
                AnnotationOperation::new("crop", AnnotationOperationKind::Crop).with_rect(
                    AnnotationRect {
                        x: 2.0,
                        y: 2.0,
                        width: 10.0,
                        height: 5.0,
                    },
                ),
            )
            .expect("annotation");
        let first = save_output(OutputSaveInput {
            asset_path: source.to_string_lossy().into_owned(),
            document: Some(document.clone()),
            format: CaptureImageFormat::Png,
            destination: OutputDestination {
                kind: OutputDestinationKind::Directory,
                path: Some(output_dir.to_string_lossy().into_owned()),
            },
            file_name: Some("shot.png".to_string()),
            base_directory: None,
            conflict_policy: OutputConflictPolicy::Append,
        })
        .expect("first save");
        let second = save_output(OutputSaveInput {
            asset_path: source.to_string_lossy().into_owned(),
            document: Some(document),
            format: CaptureImageFormat::Png,
            destination: OutputDestination {
                kind: OutputDestinationKind::Directory,
                path: Some(output_dir.to_string_lossy().into_owned()),
            },
            file_name: Some("shot.png".to_string()),
            base_directory: None,
            conflict_policy: OutputConflictPolicy::Append,
        })
        .expect("second save");
        assert_ne!(first.path, second.path);
        assert!(first.path.ends_with("shot.png"));
        assert!(second.path.ends_with("shot-1.png"));
        assert!(Path::new(&first.path).exists());
        assert!(Path::new(&second.path).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn conflict_error_policy_preserves_existing_bytes() {
        let root = temp_root("error");
        let source = fixture(&root);
        let existing = root.join("existing.png");
        fs::write(&existing, b"keep-me").expect("write existing");
        let error = save_output(OutputSaveInput {
            asset_path: source.to_string_lossy().into_owned(),
            document: None,
            format: CaptureImageFormat::Png,
            destination: OutputDestination {
                kind: OutputDestinationKind::File,
                path: Some(existing.to_string_lossy().into_owned()),
            },
            file_name: None,
            base_directory: None,
            conflict_policy: OutputConflictPolicy::Error,
        })
        .expect_err("conflict must fail");
        assert_eq!(error.code, "output_conflict");
        assert_eq!(fs::read(existing).expect("existing bytes"), b"keep-me");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn clipboard_and_share_are_explicitly_unsupported() {
        let root = temp_root("unsupported");
        let source = fixture(&root);
        for kind in [
            OutputDestinationKind::Clipboard,
            OutputDestinationKind::Share,
        ] {
            let error = save_output(OutputSaveInput {
                asset_path: source.to_string_lossy().into_owned(),
                document: None,
                format: CaptureImageFormat::Png,
                destination: OutputDestination { kind, path: None },
                file_name: None,
                base_directory: None,
                conflict_policy: OutputConflictPolicy::Append,
            })
            .expect_err("platform output must be unsupported");
            assert_eq!(error.code, "unsupported_platform_backend");
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn explicit_output_path_is_normalized_to_the_selected_format() {
        let root = temp_root("extension");
        let source = fixture(&root);
        let requested = root.join("capture.jpg");
        let artifact = save_output(OutputSaveInput {
            asset_path: source.to_string_lossy().into_owned(),
            document: None,
            format: CaptureImageFormat::Png,
            destination: OutputDestination {
                kind: OutputDestinationKind::File,
                path: Some(requested.to_string_lossy().into_owned()),
            },
            file_name: None,
            base_directory: None,
            conflict_policy: OutputConflictPolicy::Append,
        })
        .expect("save PNG through a mismatched requested extension");
        assert!(artifact.path.ends_with("capture.png"));
        assert_eq!(
            image::ImageReader::open(&artifact.path)
                .expect("open output")
                .with_guessed_format()
                .expect("guess format")
                .format(),
            Some(image::ImageFormat::Png)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn text_output_uses_txt_suffixes_and_never_overwrites() {
        let root = temp_root("text");
        let output_dir = root.join("out");
        let input = OutputTextSaveInput {
            text: "recognized text\n".to_string(),
            destination: OutputDestination {
                kind: OutputDestinationKind::Directory,
                path: Some(output_dir.to_string_lossy().into_owned()),
            },
            file_name: Some("capture.txt".to_string()),
            base_directory: None,
            conflict_policy: OutputConflictPolicy::Append,
        };
        let first = save_text_output(input.clone()).expect("first text output");
        let second = save_text_output(input).expect("second text output");
        assert!(first.path.ends_with("capture.txt"));
        assert!(second.path.ends_with("capture-1.txt"));
        assert_eq!(
            fs::read_to_string(&first.path).expect("first text"),
            "recognized text\n"
        );
        assert_eq!(first.format, "txt");
        assert_eq!(first.content_sha256.len(), 64);
        let _ = fs::remove_dir_all(root);
    }
}
