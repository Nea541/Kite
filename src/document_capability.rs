//! UI-independent preview and document capability.
//!
//! This module owns editor-provider resolution, preview bounds, document-session
//! identity, logical/disk hashes, dirty and external-change detection, conflict
//! checks, recovery, and atomic text saves. CLI, MCP, and native UIs are
//! adapters over the same Core API registry.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use atomicwrites::{AllowOverwrite, AtomicFile};
use image::{AnimationDecoder as _, ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::core_api::{CoreError, CoreErrorKind};
use crate::document::{
    DocumentDescriptor, DocumentKind, EditorCapabilities, EditorRegistry, EditorViewKind,
    paths_equal,
};
use crate::mindmap::{MindmapDocument, XmindError, XmindPackage};
use crate::text_editor::{MAX_TEXT_FILE_BYTES, TextLineEnding};
use crate::{preview, text_editor};

const DEFAULT_PREVIEW_CHARS: u64 = 6_000;
const MAX_PREVIEW_CHARS: u64 = 65_536;
const PREVIEW_READ_BYTES: u64 = 64 * 1024;
const IMAGE_PREVIEW_PNG_LIMIT: usize = 8 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = preview::IMAGE_PREVIEW_MAX_FILE_BYTES;
const DEFAULT_MAX_IMAGE_WIDTH: u64 = 1920;
const DEFAULT_MAX_IMAGE_HEIGHT: u64 = 1440;
const MAX_IMAGE_EDGE: u64 = 8192;
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);
static NEXT_UNNAMED: AtomicU64 = AtomicU64::new(1);
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UntitledDocumentRequest {
    pub display_name: String,
    pub content_class: String,
    pub language: String,
    #[serde(default)]
    pub initial_content: Option<String>,
}

#[derive(Clone, Debug)]
struct Baseline {
    logical_sha256: String,
    disk_sha256: String,
    byte_len: u64,
    modified_at_unix_ms: Option<u64>,
}

#[derive(Clone, Debug)]
struct DiskSnapshot {
    exists: bool,
    disk_sha256: Option<String>,
    byte_len: Option<u64>,
    modified_at_unix_ms: Option<u64>,
}

#[derive(Clone, Debug)]
struct ExternalChange {
    kind: &'static str,
    expected_disk_sha256: String,
    current_disk_sha256: Option<String>,
    expected_byte_len: u64,
    current_byte_len: Option<u64>,
    change_token: String,
    detected_at_unix_ms: u64,
}

#[derive(Clone, Debug)]
struct DocumentSession {
    document_id: String,
    path: Option<PathBuf>,
    display_name: String,
    kind: DocumentKind,
    content_class: String,
    language: String,
    provider_id: String,
    view_kind: EditorViewKind,
    matched: String,
    capabilities: EditorCapabilities,
    read_only: bool,
    lifecycle: &'static str,
    revision: String,
    line_ending: TextLineEnding,
    has_bom: bool,
    baseline: Baseline,
    disk: DiskSnapshot,
    working_copy_sha256: Option<String>,
    baseline_text: Option<String>,
    mindmap_package: Option<Arc<XmindPackage>>,
    external_change: Option<ExternalChange>,
    external_change_acknowledged: bool,
    save_failed: bool,
    warnings: Vec<String>,
}

impl DocumentSession {
    fn dirty(&self) -> bool {
        self.capabilities.can_edit
            && self
                .working_copy_sha256
                .as_deref()
                .is_some_and(|hash| hash != self.baseline.logical_sha256)
    }

    fn external_changed(&self) -> bool {
        self.external_change.is_some()
    }
}

#[derive(Default)]
struct RegistryState {
    documents: HashMap<String, DocumentSession>,
    path_index: HashMap<String, String>,
}

#[derive(Clone)]
pub struct DocumentCapability {
    inner: Arc<Mutex<RegistryState>>,
    registry: EditorRegistry,
}

impl Default for DocumentCapability {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentCapability {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RegistryState::default())),
            registry: EditorRegistry::builtin(),
        }
    }

    pub fn invoke(
        &self,
        tool: &str,
        arguments: &Map<String, Value>,
        confirmed: bool,
    ) -> Result<(Value, bool), CoreError> {
        match tool {
            "preview_inspect" => self.preview_inspect(arguments).map(|data| (data, false)),
            "document_providers_list" => self
                .document_providers_list(arguments)
                .map(|data| (data, false)),
            "document_resolve" => self.document_resolve(arguments).map(|data| (data, false)),
            "document_open" => self.document_open(arguments),
            "document_status" => self.document_status(arguments).map(|data| (data, false)),
            "document_save" => self.document_save(arguments, confirmed),
            "document_recover" => self.document_recover(arguments, confirmed),
            "document_close" => self.document_close(arguments, confirmed),
            _ => Err(CoreError::not_found(
                "unknown_tool",
                format!("unknown document capability: {tool}"),
            )),
        }
    }

    fn document_providers_list(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let include_extensions = optional_bool(arguments, "include_extensions")?.unwrap_or(true);
        let include_mime_types = optional_bool(arguments, "include_mime_types")?.unwrap_or(true);
        let providers = self
            .registry
            .providers()
            .iter()
            .map(|provider| {
                let mut value = json!({
                    "provider_id": provider.id.as_str(),
                    "display_name": provider.display_name,
                    "document_kind": provider.document_kind,
                    "view_kind": provider.view_kind,
                    "priority": provider.priority,
                    "capabilities": provider.capabilities,
                    "supports_untitled": matches!(provider.id.as_str(), "markdown" | "text"),
                });
                if include_extensions {
                    value["extensions"] = json!(provider.extensions);
                }
                if include_mime_types {
                    value["mime_types"] = json!(provider.mime_types);
                }
                value
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "schema_version": 1,
            "providers": providers,
            "view_kinds": ["text", "image", "video", "mindmap", "external"],
            "capability_schema": {
                "levels": ["preview", "basic_edit", "lossless_edit", "external_open"],
                "flags": {
                    "can_edit": "boolean",
                    "can_save_as": "boolean",
                    "can_export": "boolean",
                    "reload_on_external_change": "boolean",
                    "max_inline_bytes": "integer|null"
                },
                "routing": "Use document_open for an authoritative provider_id, view_kind, capabilities, document_id, and revision. Do not derive provider routing in the UI."
            }
        }))
    }

    fn preview_inspect(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = resolve_input_path(arguments)?;
        let mime_hint = optional_string(arguments, "mime_hint")?;
        let include_content = optional_bool(arguments, "include_content")?.unwrap_or(true);
        let max_text_chars = optional_u64(arguments, "max_text_chars")?
            .unwrap_or(DEFAULT_PREVIEW_CHARS)
            .clamp(1, MAX_PREVIEW_CHARS) as usize;
        let max_image_width = optional_u64(arguments, "max_image_width")?
            .unwrap_or(DEFAULT_MAX_IMAGE_WIDTH)
            .clamp(1, MAX_IMAGE_EDGE) as u32;
        let max_image_height = optional_u64(arguments, "max_image_height")?
            .unwrap_or(DEFAULT_MAX_IMAGE_HEIGHT)
            .clamp(1, MAX_IMAGE_EDGE) as u32;
        let include_image_data = optional_bool(arguments, "include_image_data")?.unwrap_or(false);

        let resolution = self.resolve_existing(&path, mime_hint)?;
        // Video previews are bounded metadata + OS thumbnail work. Do not read
        // and hash the whole media file just to inspect it.
        let disk = disk_snapshot_with_hash(&path, resolution.provider_id.as_str() != "video")?;
        let document = document_json(&path, &resolution)?;
        let mut warnings = Vec::new();
        let preview = match resolution.provider_id.as_str() {
            "markdown" | "text" => {
                let is_log = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case("log"));
                let mode = if resolution.provider_id.as_str() == "markdown" {
                    "markdown"
                } else {
                    "text"
                };
                if include_content {
                    let content = text_preview_content(&path, max_text_chars, is_log)?;
                    json!({"mode": mode, "content": content})
                } else {
                    json!({"mode": mode})
                }
            }
            "video" => json!({"mode": "video"}),
            "image" => {
                let (mut image, image_warnings, supported) = image_preview_metadata(
                    &path,
                    include_image_data,
                    max_image_width,
                    max_image_height,
                )?;
                warnings.extend(image_warnings);
                if !include_image_data {
                    image["data_png_base64"] = Value::Null;
                }
                if supported {
                    json!({"mode": "image", "image": image})
                } else {
                    json!({
                        "mode": "unsupported",
                        "reason": "decoder_unavailable",
                        "image": image
                    })
                }
            }
            _ => json!({"mode": "external", "reason": "unsupported_format"}),
        };

        Ok(json!({
            "path": disk_path_text(&path),
            "document": document,
            "file": disk_json(&disk),
            "preview": preview,
            "warnings": warnings,
        }))
    }

    fn document_resolve(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let path = required_string(arguments, "path")?;
        let path = resolve_path_text(path, optional_string(arguments, "working_directory")?)?;
        let mime_hint = optional_string(arguments, "mime_hint")?;
        let provider_hint = optional_string(arguments, "provider_hint")?;
        let resolution = self.resolve_existing_with_hint(&path, mime_hint, provider_hint)?;
        let document = document_json(&path, &resolution)?;
        let mut warnings = Vec::new();
        if let Some(hint) = provider_hint
            && hint != resolution.provider_id.as_str()
        {
            warnings.push("document_provider_re_resolved".to_string());
        }
        let external_required = matches!(resolution.view_kind, EditorViewKind::External);
        Ok(json!({
            "document": document,
            "provider_id": resolution.provider_id.as_str(),
            "view_kind": resolution.view_kind,
            "capabilities": resolution.capabilities,
            "external_required": external_required,
            "warnings": warnings,
        }))
    }

    fn document_open(&self, arguments: &Map<String, Value>) -> Result<(Value, bool), CoreError> {
        let path = optional_string(arguments, "path")?.filter(|value| !value.is_empty());
        let mode = optional_string(arguments, "mode")?.unwrap_or("preview");
        if !matches!(mode, "preview" | "edit") {
            return Err(document_invalid("mode", "mode must be preview or edit"));
        }
        let mime_hint = optional_string(arguments, "mime_hint")?;
        let provider_hint = optional_string(arguments, "provider_hint")?;
        let include_content = optional_bool(arguments, "include_content")?.unwrap_or(true);

        if let Some(path_text) = path {
            let path =
                resolve_path_text(path_text, optional_string(arguments, "working_directory")?)?;
            let key = path_key(&path)?;
            let mut state = self.lock()?;
            if let Some(document_id) = state.path_index.get(&key).cloned() {
                let session = state.documents.get_mut(&document_id).ok_or_else(|| {
                    document_not_found("document path index points to a missing session")
                })?;
                if mode == "edit" && session.capabilities.can_edit && !disk_read_only(&path) {
                    session.read_only = false;
                }
                refresh_external_change(session, &path)?;
                return Ok((open_data(session, "already_open", include_content), false));
            }
            let resolution = self.resolve_existing_with_hint(&path, mime_hint, provider_hint)?;
            if is_external_provider(&resolution.provider_id) {
                let document = document_json(&path, &resolution)?;
                return Ok((
                    json!({
                        "outcome": "external_required",
                        "document": document,
                        "state": Value::Null,
                        "content": Value::Null,
                    }),
                    false,
                ));
            }
            if mode == "edit" && !resolution.capabilities.can_edit {
                return Err(document_read_only(
                    "document_read_only",
                    "this provider does not support in-app editing",
                )
                .with_details(json!({
                    "provider_id": resolution.provider_id.as_str(),
                    "suggested_mode": "preview"
                })));
            }

            let read = if resolution.capabilities.can_edit {
                Some(read_editable_document(
                    resolution.provider_id.as_str(),
                    &path,
                )?)
            } else {
                None
            };
            let disk = disk_snapshot(&path)?;
            let mut document_id = DocumentDescriptor::from_path(&path, resolution.descriptor.kind)
                .map_err(|error| document_invalid("path", error))?
                .document_id;
            if state.documents.contains_key(&document_id) {
                let sequence = NEXT_DOCUMENT_ID.fetch_add(1, Ordering::Relaxed);
                document_id = format!("{document_id}-{sequence:x}");
            }
            let mut warnings = Vec::new();
            if let Some(hint) = provider_hint
                && hint != resolution.provider_id.as_str()
            {
                warnings.push("document_provider_re_resolved".to_string());
            }
            let read_only =
                mode == "preview" || !resolution.capabilities.can_edit || disk_read_only(&path);
            if read_only && !meta_is_readonly(&path) {
                warnings.push("document_filesystem_read_only".to_string());
            }

            verify_package_snapshot(read.as_ref(), &disk)?;
            let mindmap_package = read.as_ref().and_then(|read| read.package.clone());
            let (line_ending, has_bom, logical_sha256, baseline_text, working_copy_sha256) =
                if let Some(read) = read {
                    (
                        read.line_ending,
                        read.has_bom,
                        read.logical_sha256.clone(),
                        Some(read.text),
                        Some(read.logical_sha256),
                    )
                } else {
                    let digest = disk
                        .disk_sha256
                        .clone()
                        .ok_or_else(|| document_save_failed("document disk hash is unavailable"))?;
                    (
                        TextLineEnding::Lf,
                        false,
                        digest.clone(),
                        None,
                        Some(digest),
                    )
                };
            let session = DocumentSession {
                document_id: document_id.clone(),
                path: Some(path.clone()),
                display_name: resolution.descriptor.display_name.clone(),
                kind: resolution.descriptor.kind,
                content_class: content_class_for(&resolution.provider_id, &path),
                language: language_for(&resolution.provider_id, &path),
                provider_id: resolution.provider_id.as_str().to_string(),
                view_kind: resolution.view_kind,
                matched: match_reason(&resolution.matched),
                capabilities: resolution.capabilities.clone(),
                read_only,
                lifecycle: "open",
                revision: next_revision("doc"),
                line_ending,
                has_bom,
                baseline: Baseline {
                    logical_sha256,
                    disk_sha256: disk.disk_sha256.clone().unwrap_or_default(),
                    byte_len: disk.byte_len.unwrap_or(0),
                    modified_at_unix_ms: disk.modified_at_unix_ms,
                },
                disk,
                working_copy_sha256,
                baseline_text,
                mindmap_package,
                external_change: None,
                external_change_acknowledged: false,
                save_failed: false,
                warnings,
            };
            let data = open_data(&session, "opened", include_content);
            state.path_index.insert(key, document_id.clone());
            state.documents.insert(document_id, session);
            Ok((data, true))
        } else {
            let untitled = arguments
                .get("untitled")
                .cloned()
                .ok_or_else(|| {
                    document_invalid("untitled", "untitled is required when path is null")
                })
                .and_then(|value| {
                    serde_json::from_value::<UntitledDocumentRequest>(value)
                        .map_err(|error| document_invalid("untitled", error.to_string()))
                })?;
            self.document_open_untitled(&untitled, mode, include_content, provider_hint)
        }
    }

    fn document_open_untitled(
        &self,
        untitled: &UntitledDocumentRequest,
        mode: &str,
        include_content: bool,
        provider_hint: Option<&str>,
    ) -> Result<(Value, bool), CoreError> {
        if untitled.display_name.trim().is_empty() {
            return Err(document_invalid(
                "untitled.display_name",
                "display_name must not be empty",
            ));
        }
        if !matches!(
            untitled.content_class.as_str(),
            "markdown" | "code" | "plain_text"
        ) {
            return Err(document_invalid(
                "untitled.content_class",
                "content_class must be markdown, code, or plain_text",
            ));
        }
        let provider = provider_hint
            .and_then(|hint| self.registry.provider(hint))
            .or_else(|| {
                self.registry
                    .resolve_destination(Path::new(&untitled.display_name), None)
                    .ok()
                    .and_then(|resolution| self.registry.provider(resolution.provider_id.as_str()))
            })
            .ok_or_else(|| {
                document_invalid("provider_hint", "untitled document provider is invalid")
            })?;
        if provider.id.as_str() != "markdown" && provider.id.as_str() != "text" {
            return Err(document_invalid(
                "provider_hint",
                "untitled documents require the markdown or text provider",
            ));
        }
        if mode == "edit" && !provider.capabilities.can_edit {
            return Err(document_read_only(
                "document_read_only",
                "untitled document provider is read-only",
            ));
        }
        let initial = untitled.initial_content.clone().unwrap_or_default();
        validate_logical_content(&initial)?;
        let logical_sha256 = hash_bytes(normalize_line_endings(&initial).as_bytes());
        let document_id = format!(
            "document-{:x}",
            Sha256::digest(format!(
                "untitled:{}:{}:{}",
                std::process::id(),
                NEXT_UNNAMED.fetch_add(1, Ordering::Relaxed),
                untitled.display_name
            ))
        );
        let document_id = document_id[..25].to_string();
        let read_only = mode == "preview";
        let session = DocumentSession {
            document_id: document_id.clone(),
            path: None,
            display_name: untitled.display_name.clone(),
            kind: provider.document_kind,
            content_class: untitled.content_class.clone(),
            language: untitled.language.clone(),
            provider_id: provider.id.as_str().to_string(),
            view_kind: provider.view_kind,
            matched: "provider_hint".to_string(),
            capabilities: provider.capabilities.clone(),
            read_only,
            lifecycle: "open",
            revision: next_revision("doc"),
            line_ending: TextLineEnding::Lf,
            has_bom: false,
            baseline: Baseline {
                logical_sha256: logical_sha256.clone(),
                disk_sha256: String::new(),
                byte_len: 0,
                modified_at_unix_ms: None,
            },
            disk: DiskSnapshot {
                exists: false,
                disk_sha256: None,
                byte_len: None,
                modified_at_unix_ms: None,
            },
            working_copy_sha256: Some(logical_sha256),
            baseline_text: Some(normalize_line_endings(&initial)),
            mindmap_package: None,
            external_change: None,
            external_change_acknowledged: false,
            save_failed: false,
            warnings: vec!["document_untitled_requires_save_as".to_string()],
        };
        let data = open_data(&session, "opened", include_content);
        let mut state = self.lock()?;
        state.documents.insert(document_id, session);
        Ok((data, true))
    }

    fn document_status(&self, arguments: &Map<String, Value>) -> Result<Value, CoreError> {
        let document_id = required_string(arguments, "document_id")?;
        let working_copy_sha256 = optional_hash(arguments, "working_copy_sha256")?;
        let check_external = optional_bool(arguments, "check_external")?.unwrap_or(true);
        let mut state = self.lock()?;
        let session = state.documents.get_mut(document_id).ok_or_else(|| {
            document_not_found("document session was not found; open the path again")
        })?;
        if session.lifecycle == "closed" {
            return Ok(json!({
                "document": document_json_from_session(session),
                "state": state_json(session),
            }));
        }
        if !session.read_only && session.capabilities.can_edit && working_copy_sha256.is_none() {
            return Err(document_invalid(
                "working_copy_sha256",
                "working_copy_sha256 is required for an editable document",
            ));
        }
        if let Some(hash) = working_copy_sha256 {
            session.working_copy_sha256 = Some(hash);
        }
        if check_external && let Some(path) = session.path.clone() {
            refresh_external_change(session, &path)?;
        }
        Ok(json!({
            "document": document_json_from_session(session),
            "state": state_json(session),
        }))
    }

    fn document_save(
        &self,
        arguments: &Map<String, Value>,
        confirmed: bool,
    ) -> Result<(Value, bool), CoreError> {
        let document_id = required_string(arguments, "document_id")?.to_string();
        let expected_revision = required_string(arguments, "expected_revision")?.to_string();
        let mode = optional_string(arguments, "mode")?
            .unwrap_or("save")
            .to_string();
        if !matches!(mode.as_str(), "save" | "save_as" | "overwrite_external") {
            return Err(document_invalid(
                "mode",
                "mode must be save, save_as, or overwrite_external",
            ));
        }
        let content = required_string_allow_empty(arguments, "content")?;
        let content_sha256 = required_string(arguments, "content_sha256")?.to_ascii_lowercase();
        let mut state = self.lock()?;
        let RegistryState {
            documents,
            path_index,
        } = &mut *state;
        let session = documents.get_mut(&document_id).ok_or_else(|| {
            document_not_found("document session was not found; save requires an active session")
        })?;
        if session.lifecycle == "closed" {
            return Err(document_not_found(
                "closed document sessions cannot be saved",
            ));
        }
        if session.revision != expected_revision {
            return Err(revision_conflict(&session.revision, &expected_revision));
        }
        if !session.capabilities.can_edit
            || (session.read_only && mode != "save_as")
            || (mode == "save_as" && !session.capabilities.can_save_as)
        {
            return Err(document_read_only(
                "document_read_only",
                "this document does not support the requested save operation",
            ));
        }
        let mindmap = is_mindmap_provider(&session.provider_id);
        let normalized = if mindmap {
            crate::mindmap::MindmapDocument::from_content_json(content).map_err(|error| {
                document_invalid(
                    "document_content_invalid",
                    format!("mindmap content is invalid: {error}"),
                )
            })?;
            content.to_string()
        } else {
            validate_logical_content(content)?;
            normalize_line_endings(content)
        };
        let actual_hash = hash_bytes(normalized.as_bytes());
        if actual_hash != content_sha256 {
            return Err(document_invalid(
                "document_content_hash_mismatch",
                if mindmap {
                    "content_sha256 does not match the mindmap content JSON"
                } else {
                    "content_sha256 does not match the normalized logical content"
                },
            )
            .with_details(json!({
                "expected_sha256": content_sha256,
                "actual_sha256": actual_hash,
            })));
        }
        let content_limit = if mindmap {
            session
                .capabilities
                .max_inline_bytes
                .unwrap_or(64 * 1024 * 1024)
        } else {
            MAX_TEXT_FILE_BYTES
        };
        if normalized.len() as u64 > content_limit {
            return Err(document_too_large(format!(
                "document content exceeds the {content_limit} byte provider limit"
            )));
        }
        let current_path = session.path.clone();
        let destination = match mode.as_str() {
            "save_as" => Some(resolve_destination_path(
                required_string(arguments, "destination_path")?,
                optional_string(arguments, "working_directory")?,
            )?),
            _ => {
                if optional_string(arguments, "destination_path")?.is_some() {
                    return Err(document_invalid(
                        "destination_path",
                        "destination_path is only valid with mode=save_as",
                    ));
                }
                None
            }
        };
        if mode == "save" && current_path.is_none() {
            return Err(document_invalid(
                "destination_path",
                "untitled documents must be saved with mode=save_as",
            ));
        }
        if mode == "overwrite_external" && current_path.is_none() {
            return Err(document_invalid(
                "mode",
                "untitled documents have no external overwrite target",
            ));
        }
        let target_path = destination
            .clone()
            .or_else(|| current_path.clone())
            .ok_or_else(|| document_invalid("destination_path", "save requires a target path"))?;
        let path_changed = current_path
            .as_ref()
            .is_none_or(|path| !paths_equal(path, &target_path));
        if let Some(destination) = &destination {
            let resolution = self
                .registry
                .resolve_destination(destination, None)
                .map_err(|error| document_invalid("destination_path", error))?;
            if resolution.provider_id.as_str() != session.provider_id {
                return Err(document_provider_mismatch(
                    &session.provider_id,
                    resolution.provider_id.as_str(),
                ));
            }
            if let Some(other_id) = path_index.get(&path_key(destination)?).cloned()
                && other_id != document_id
            {
                return Err(document_conflict(
                    "document_save_target_open",
                    "the save-as target is already open in another document session",
                ));
            }
        }

        let target_disk = disk_snapshot(&target_path)?;
        let target_exists = target_disk.exists;
        let overwrite = optional_bool(arguments, "overwrite")?.unwrap_or(false);
        if mode == "save_as" && target_exists && path_changed {
            if !overwrite {
                return Err(document_conflict(
                    "document_save_target_exists",
                    "the save-as target already exists",
                ));
            }
            if !confirmed {
                return Err(confirmation_required(json!({
                    "capability": "document_save",
                    "reason": "overwrite_save_as_target",
                    "document_id": document_id,
                })));
            }
            let expected_target = required_string(arguments, "expected_target_disk_sha256")?;
            if target_disk.disk_sha256.as_deref() != Some(expected_target) {
                return Err(document_conflict(
                    "document_target_changed",
                    "the save-as target changed after it was confirmed",
                ));
            }
        }

        let change_path = current_path.as_deref().unwrap_or(&target_path);
        let current_disk = if path_changed {
            if let Some(current_path) = &current_path {
                disk_snapshot(current_path)?
            } else {
                target_disk.clone()
            }
        } else {
            target_disk.clone()
        };
        if mode == "save" || mode == "save_as" {
            if !path_changed {
                if !current_disk.exists {
                    return Err(document_missing());
                }
                if current_disk.disk_sha256.as_deref()
                    != Some(session.baseline.disk_sha256.as_str())
                {
                    refresh_external_change(session, change_path)?;
                    return Err(external_change_error(session));
                }
            }
        } else {
            if !current_disk.exists {
                return Err(document_missing());
            }
            if !confirmed {
                return Err(confirmation_required(json!({
                    "capability": "document_save",
                    "reason": "overwrite_external",
                    "document_id": document_id,
                })));
            }
            if !session.external_change_acknowledged {
                return Err(document_conflict(
                    "document_recovery_not_applicable",
                    "keep_working_copy must be acknowledged before overwriting external changes",
                ));
            }
            let token = optional_string(arguments, "change_token")?.ok_or_else(|| {
                document_invalid(
                    "change_token",
                    "change_token is required for overwrite_external",
                )
            })?;
            let current = ensure_external_change(session, change_path)?;
            if current.change_token != token {
                return Err(document_conflict(
                    "document_change_token_stale",
                    "the disk changed again after the recovery token was issued",
                ));
            }
        }

        if mindmap {
            // Save-as uses the last accepted package even if the original was
            // moved or externally replaced. Never stage a copy at the target.
            let mut package = if path_changed {
                session.mindmap_package.as_deref().cloned().ok_or_else(|| {
                    document_recovery_not_applicable("the original mindmap package is unavailable")
                })?
            } else {
                let package = XmindPackage::open(&target_path).map_err(|error| {
                    document_save_failed(format!("cannot read mindmap package: {error}"))
                })?;
                if Some(package.source_sha256()) != target_disk.disk_sha256.as_deref() {
                    refresh_external_change(session, change_path)?;
                    return Err(external_change_error(session));
                }
                package
            };
            let value = serde_json::from_str(&normalized)
                .map_err(|error| document_invalid("document_content_invalid", error.to_string()))?;
            package.replace_content(value);
            session.working_copy_sha256 = Some(actual_hash.clone());
            let report =
                match package.save_checked(&target_path, target_disk.disk_sha256.as_deref()) {
                    Ok(report) => report,
                    Err(XmindError::ExternalModification) if path_changed => {
                        return Err(document_conflict(
                            "document_target_changed",
                            "the save-as target changed during save",
                        ));
                    }
                    Err(XmindError::ExternalModification) => {
                        refresh_external_change(session, change_path)?;
                        return Err(external_change_error(session));
                    }
                    Err(error) => {
                        session.save_failed = true;
                        return Err(document_save_failed_with_details(
                            "unable to save mindmap content",
                            json!({
                                "document_id": session.document_id,
                                "provider_id": session.provider_id,
                                "save_failed": true,
                                "dirty": session.dirty(),
                                "provider_error": error.to_string(),
                                "recovery_options": ["retry_save", "save_as"],
                            }),
                        ));
                    }
                };
            let new_disk = DiskSnapshot {
                exists: true,
                disk_sha256: Some(package.source_sha256().to_owned()),
                byte_len: Some(package.source_byte_len()),
                modified_at_unix_ms: fs::metadata(&target_path)
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(system_time_ms),
            };
            let old_disk_hash = session.baseline.disk_sha256.clone();
            let actual_changed =
                path_changed || new_disk.disk_sha256.as_deref() != Some(old_disk_hash.as_str());
            if path_changed {
                if let Some(current_path) = &current_path {
                    path_index.remove(&path_key(current_path)?);
                }
                path_index.insert(path_key(&target_path)?, document_id.clone());
                let resolution = self
                    .registry
                    .resolve_destination(&target_path, None)
                    .map_err(|error| document_invalid("destination_path", error))?;
                session.path = Some(target_path.clone());
                session.display_name = resolution.descriptor.display_name;
                session.kind = resolution.descriptor.kind;
                session.provider_id = resolution.provider_id.as_str().to_string();
                session.matched = match_reason(&resolution.matched);
                session.content_class = content_class_for(&resolution.provider_id, &target_path);
                session.language = language_for(&resolution.provider_id, &target_path);
            }
            session.baseline = Baseline {
                logical_sha256: actual_hash.clone(),
                disk_sha256: new_disk.disk_sha256.clone().unwrap_or_default(),
                byte_len: new_disk.byte_len.unwrap_or(0),
                modified_at_unix_ms: new_disk.modified_at_unix_ms,
            };
            session.disk = new_disk;
            session.working_copy_sha256 = Some(actual_hash.clone());
            session.baseline_text = Some(normalized);
            session.mindmap_package = Some(Arc::new(package));
            session.read_only = disk_read_only(&target_path);
            session.external_change = None;
            session.external_change_acknowledged = false;
            session.save_failed = false;
            if actual_changed {
                session.revision = next_revision("doc");
            }
            let mut data = save_data(
                session,
                &mode,
                actual_changed,
                &actual_hash,
                report.warnings,
            );
            data["content"] = mindmap_content_json(session);
            return Ok((data, actual_changed));
        }

        let bytes = encode_text(&normalized, session.line_ending, session.has_bom);
        let encoded_hash = hash_bytes(&bytes);
        let same_bytes = current_disk.disk_sha256.as_deref() == Some(encoded_hash.as_str());
        if same_bytes && !path_changed {
            session.disk = current_disk;
            session.working_copy_sha256 = Some(actual_hash.clone());
            session.baseline.logical_sha256 = actual_hash.clone();
            session.baseline.disk_sha256 = encoded_hash;
            session.baseline.byte_len = bytes.len() as u64;
            session.baseline.modified_at_unix_ms = session.disk.modified_at_unix_ms;
            session.external_change = None;
            session.external_change_acknowledged = false;
            session.save_failed = false;
            let data = save_data(session, &mode, false, &actual_hash, Vec::new());
            return Ok((data, false));
        }

        if let Err(error) = write_atomic(&target_path, &bytes) {
            session.save_failed = true;
            return Err(document_save_failed_with_details(
                "unable to atomically save the document",
                json!({
                    "document_id": session.document_id,
                    "provider_id": session.provider_id,
                    "save_failed": true,
                    "dirty": session.dirty(),
                    "recovery_options": ["retry_save", "save_as"],
                    "io_kind": format!("{:?}", error.kind()),
                }),
            ));
        }

        let new_disk = disk_snapshot(&target_path)?;
        let old_disk_hash = session.baseline.disk_sha256.clone();
        let actual_changed =
            path_changed || new_disk.disk_sha256.as_deref() != Some(old_disk_hash.as_str());
        if path_changed {
            if let Some(current_path) = &current_path {
                path_index.remove(&path_key(current_path)?);
            }
            path_index.insert(path_key(&target_path)?, document_id.clone());
            let resolution = self
                .registry
                .resolve_destination(&target_path, None)
                .map_err(|error| document_invalid("destination_path", error))?;
            session.path = Some(target_path.clone());
            session.display_name = resolution.descriptor.display_name;
            session.kind = resolution.descriptor.kind;
            session.provider_id = resolution.provider_id.as_str().to_string();
            session.matched = match_reason(&resolution.matched);
            session.content_class = content_class_for(&resolution.provider_id, &target_path);
            session.language = language_for(&resolution.provider_id, &target_path);
            session.read_only = disk_read_only(&target_path);
        }
        session.baseline = Baseline {
            logical_sha256: actual_hash.clone(),
            disk_sha256: new_disk.disk_sha256.clone().unwrap_or_default(),
            byte_len: new_disk.byte_len.unwrap_or(0),
            modified_at_unix_ms: new_disk.modified_at_unix_ms,
        };
        session.disk = new_disk;
        session.working_copy_sha256 = Some(actual_hash.clone());
        session.baseline_text = Some(normalized);
        session.external_change = None;
        session.external_change_acknowledged = false;
        session.save_failed = false;
        if actual_changed {
            session.revision = next_revision("doc");
        }
        let data = save_data(session, &mode, actual_changed, &actual_hash, Vec::new());
        Ok((data, actual_changed))
    }

    fn document_recover(
        &self,
        arguments: &Map<String, Value>,
        confirmed: bool,
    ) -> Result<(Value, bool), CoreError> {
        let document_id = required_string(arguments, "document_id")?.to_string();
        let expected_revision = required_string(arguments, "expected_revision")?.to_string();
        let action = required_string(arguments, "action")?.to_string();
        let working_copy_sha256 = optional_hash(arguments, "working_copy_sha256")?;
        let change_token = optional_string(arguments, "change_token")?;
        let include_content = optional_bool(arguments, "include_content")?.unwrap_or(true);
        let mut state = self.lock()?;
        let RegistryState {
            documents,
            path_index,
        } = &mut *state;
        let session = documents.get_mut(&document_id).ok_or_else(|| {
            document_not_found("document session was not found; open the path again")
        })?;
        if session.lifecycle == "closed" {
            return Err(document_not_found(
                "closed document sessions cannot be recovered",
            ));
        }
        if session.revision != expected_revision {
            return Err(revision_conflict(&session.revision, &expected_revision));
        }
        if !session.read_only && session.capabilities.can_edit && working_copy_sha256.is_none() {
            return Err(document_invalid(
                "working_copy_sha256",
                "working_copy_sha256 is required for an editable document",
            ));
        }
        if let Some(hash) = working_copy_sha256 {
            session.working_copy_sha256 = Some(hash);
        }
        match action.as_str() {
            "reload_from_disk" => {
                let path = session.path.clone().ok_or_else(|| {
                    document_recovery_not_applicable("untitled documents cannot reload from disk")
                })?;
                if session.dirty() && !confirmed {
                    return Err(confirmation_required(json!({
                        "capability": "document_recover",
                        "reason": "reload_dirty_working_copy",
                        "document_id": document_id,
                    })));
                }
                if session.external_changed() {
                    let token = change_token.ok_or_else(|| {
                        document_invalid(
                            "change_token",
                            "change_token is required for external recovery",
                        )
                    })?;
                    let current = ensure_external_change(session, &path)?;
                    if current.change_token != token {
                        return Err(document_conflict(
                            "document_change_token_stale",
                            "the disk changed again after the recovery token was issued",
                        ));
                    }
                }
                let disk = disk_snapshot(&path)?;
                let read = if session.capabilities.can_edit {
                    Some(read_editable_document(&session.provider_id, &path)?)
                } else {
                    None
                };
                verify_package_snapshot(read.as_ref(), &disk)?;
                session.mindmap_package = read.as_ref().and_then(|read| read.package.clone());
                let logical_sha256 = read
                    .as_ref()
                    .map(|read| read.logical_sha256.clone())
                    .or_else(|| disk.disk_sha256.clone())
                    .unwrap_or_default();
                session.baseline = Baseline {
                    logical_sha256: logical_sha256.clone(),
                    disk_sha256: disk.disk_sha256.clone().unwrap_or_default(),
                    byte_len: disk.byte_len.unwrap_or(0),
                    modified_at_unix_ms: disk.modified_at_unix_ms,
                };
                session.disk = disk;
                session.working_copy_sha256 = Some(logical_sha256);
                if let Some(read) = &read {
                    session.baseline_text = Some(read.text.clone());
                    session.line_ending = read.line_ending;
                    session.has_bom = read.has_bom;
                } else {
                    session.baseline_text = None;
                }
                session.external_change = None;
                session.external_change_acknowledged = false;
                session.save_failed = false;
                session.revision = next_revision("doc");
                let content = include_content
                    .then(|| read.as_ref().map(editable_content_json))
                    .flatten();
                Ok((
                    json!({
                        "action": action,
                        "document": document_json_from_session(session),
                        "state": state_json(session),
                        "content": content,
                    }),
                    true,
                ))
            }
            "keep_working_copy" => {
                let path = session.path.clone().ok_or_else(|| {
                    document_recovery_not_applicable("untitled documents have no external change")
                })?;
                let current = ensure_external_change(session, &path)?;
                let token = change_token.ok_or_else(|| {
                    document_invalid(
                        "change_token",
                        "change_token is required for keep_working_copy",
                    )
                })?;
                if current.change_token != token {
                    return Err(document_conflict(
                        "document_change_token_stale",
                        "the disk changed again after the recovery token was issued",
                    ));
                }
                session.external_change_acknowledged = true;
                session.revision = next_revision("doc");
                Ok((
                    json!({
                        "action": action,
                        "document": document_json_from_session(session),
                        "state": state_json(session),
                        "content": Value::Null,
                    }),
                    true,
                ))
            }
            "rebind_path" => {
                let old_path = session.path.clone().ok_or_else(|| {
                    document_recovery_not_applicable("untitled documents cannot rebind a path")
                })?;
                if session
                    .external_change
                    .as_ref()
                    .is_none_or(|change| change.kind != "missing")
                {
                    return Err(document_recovery_not_applicable(
                        "rebind_path requires a missing document path",
                    ));
                }
                let current = ensure_external_change(session, &old_path)?;
                let token = change_token.ok_or_else(|| {
                    document_invalid("change_token", "change_token is required for rebind_path")
                })?;
                if current.change_token != token {
                    return Err(document_conflict(
                        "document_change_token_stale",
                        "the disk changed again after the recovery token was issued",
                    ));
                }
                let new_path = resolve_destination_path(
                    required_string(arguments, "path")?,
                    optional_string(arguments, "working_directory")?,
                )?;
                let metadata = fs::metadata(&new_path).map_err(|error| {
                    document_not_found(format!("rebind path is not available: {error}"))
                })?;
                if !metadata.is_file() {
                    return Err(document_invalid(
                        "document_path_invalid",
                        "rebind path must be a regular file",
                    ));
                }
                let resolution = self.resolve_existing(&new_path, None)?;
                if resolution.provider_id.as_str() != session.provider_id {
                    return Err(document_provider_mismatch(
                        &session.provider_id,
                        resolution.provider_id.as_str(),
                    ));
                }
                if let Some(other_id) = path_index.get(&path_key(&new_path)?).cloned()
                    && other_id != document_id
                {
                    return Err(document_conflict(
                        "document_save_target_open",
                        "the rebind target is already open in another document session",
                    ));
                }
                if let Some(old_path) = &session.path {
                    path_index.remove(&path_key(old_path)?);
                }
                path_index.insert(path_key(&new_path)?, document_id.clone());
                session.path = Some(new_path.clone());
                session.display_name = resolution.descriptor.display_name.clone();
                session.kind = resolution.descriptor.kind;
                session.provider_id = resolution.provider_id.as_str().to_string();
                session.matched = match_reason(&resolution.matched);
                session.content_class = content_class_for(&resolution.provider_id, &new_path);
                session.language = language_for(&resolution.provider_id, &new_path);
                session.disk = disk_snapshot(&new_path)?;
                if session.disk.disk_sha256.as_deref()
                    != Some(session.baseline.disk_sha256.as_str())
                {
                    session.external_change = Some(make_external_change(session));
                    session.external_change_acknowledged = false;
                } else {
                    session.external_change = None;
                    session.external_change_acknowledged = false;
                }
                let content = if include_content && session.capabilities.can_edit {
                    let read = read_editable_document(&session.provider_id, &new_path)?;
                    Some(editable_content_json(&read))
                } else {
                    None
                };
                session.revision = next_revision("doc");
                Ok((
                    json!({
                        "action": action,
                        "document": document_json_from_session(session),
                        "state": state_json(session),
                        "content": content,
                    }),
                    true,
                ))
            }
            _ => Err(document_invalid(
                "action",
                "action must be reload_from_disk, keep_working_copy, or rebind_path",
            )),
        }
    }

    fn document_close(
        &self,
        arguments: &Map<String, Value>,
        confirmed: bool,
    ) -> Result<(Value, bool), CoreError> {
        let document_id = required_string(arguments, "document_id")?.to_string();
        let expected_revision = required_string(arguments, "expected_revision")?.to_string();
        let working_copy_sha256 = optional_hash(arguments, "working_copy_sha256")?;
        let dirty_policy = optional_string(arguments, "dirty_policy")?.unwrap_or("error");
        if !matches!(dirty_policy, "error" | "discard") {
            return Err(document_invalid(
                "dirty_policy",
                "dirty_policy must be error or discard",
            ));
        }
        let mut state = self.lock()?;
        let RegistryState {
            documents,
            path_index,
        } = &mut *state;
        let session = documents.get_mut(&document_id).ok_or_else(|| {
            document_not_found("document session was not found; it may already be closed")
        })?;
        if session.lifecycle == "closed" {
            return Err(document_not_found("document session is already closed"));
        }
        if session.revision != expected_revision {
            return Err(revision_conflict(&session.revision, &expected_revision));
        }
        if !session.read_only && session.capabilities.can_edit && working_copy_sha256.is_none() {
            return Err(document_invalid(
                "working_copy_sha256",
                "working_copy_sha256 is required for an editable document",
            ));
        }
        if let Some(hash) = working_copy_sha256 {
            session.working_copy_sha256 = Some(hash);
        }
        let dirty = session.dirty();
        if dirty && dirty_policy == "error" {
            return Err(document_conflict(
                "document_dirty",
                "document has unsaved changes",
            )
            .with_recovery("Save the document, or request dirty_policy=discard with explicit confirmation.")
            .with_details(json!({
                "document_id": session.document_id,
                "revision": session.revision,
                "dirty": true,
                "recovery_options": ["save", "discard_and_close"],
            })));
        }
        if dirty && dirty_policy == "discard" && !confirmed {
            return Err(confirmation_required(json!({
                "capability": "document_close",
                "reason": "discard_dirty_document",
                "document_id": document_id,
            })));
        }
        if let Some(path) = &session.path {
            path_index.remove(&path_key(path)?);
        }
        session.lifecycle = "closed";
        session.mindmap_package = None;
        session.baseline_text = None;
        session.revision = next_revision("doc");
        Ok((
            json!({
                "closed": true,
                "document_id": session.document_id,
                "revision": session.revision,
                "discarded_dirty": dirty && dirty_policy == "discard",
                "warnings": session.warnings,
            }),
            true,
        ))
    }

    fn resolve_existing(
        &self,
        path: &Path,
        mime_hint: Option<&str>,
    ) -> Result<crate::document::EditorResolution, CoreError> {
        self.resolve_existing_with_hint(path, mime_hint, None)
    }

    fn resolve_existing_with_hint(
        &self,
        path: &Path,
        mime_hint: Option<&str>,
        provider_hint: Option<&str>,
    ) -> Result<crate::document::EditorResolution, CoreError> {
        validate_file(path)?;
        let mut resolution = self
            .registry
            .probe_path(path)
            .map_err(document_provider_unavailable)?;
        if let Some(hint) = provider_hint
            && self.registry.has_provider(hint)
            && resolution.provider_id.as_str() != hint
            && let Some(provider) = self.registry.provider(hint)
        {
            resolution = crate::document::EditorResolution {
                descriptor: DocumentDescriptor {
                    kind: provider.document_kind,
                    ..resolution.descriptor
                },
                provider_id: provider.id.clone(),
                view_kind: provider.view_kind,
                capabilities: provider.capabilities.clone(),
                matched: crate::document::EditorMatchReason::Probe,
            };
        }
        if let Some(mime) = mime_hint
            && resolution.provider_id.as_str() == "external"
        {
            resolution = self
                .registry
                .resolve(path, Some(mime), None)
                .map_err(document_provider_unavailable)?;
        }
        Ok(resolution)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, RegistryState>, CoreError> {
        self.inner.lock().map_err(|_| {
            CoreError::new(
                "document_internal_error",
                "document registry lock is poisoned",
            )
        })
    }
}

struct ReadTextDocument {
    text: String,
    line_ending: TextLineEnding,
    has_bom: bool,
    logical_sha256: String,
    byte_len: u64,
}

struct ReadEditableDocument {
    text: String,
    line_ending: TextLineEnding,
    has_bom: bool,
    logical_sha256: String,
    byte_len: u64,
    package: Option<Arc<XmindPackage>>,
}

fn read_text_document(path: &Path) -> Result<ReadTextDocument, CoreError> {
    let metadata = fs::metadata(path)
        .map_err(|error| document_not_found(format!("cannot read document metadata: {error}")))?;
    if !metadata.is_file() {
        return Err(document_invalid(
            "document_path_invalid",
            "document path is not a regular file",
        ));
    }
    if metadata.len() > MAX_TEXT_FILE_BYTES {
        return Err(document_too_large("document exceeds the 8 MiB edit limit"));
    }
    let bytes = fs::read(path)
        .map_err(|error| document_save_failed(format!("cannot read document bytes: {error}")))?;
    let (has_bom, content) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(content) => (true, content),
        None => (false, bytes.as_slice()),
    };
    let text = decode_utf8_strict(content)?;
    let line_ending = detect_line_ending(&text);
    let normalized = normalize_line_endings(&text);
    Ok(ReadTextDocument {
        text: normalized.clone(),
        line_ending,
        has_bom,
        logical_sha256: hash_bytes(normalized.as_bytes()),
        byte_len: metadata.len(),
    })
}

fn verify_package_snapshot(
    read: Option<&ReadEditableDocument>,
    disk: &DiskSnapshot,
) -> Result<(), CoreError> {
    if let Some(package) = read.and_then(|read| read.package.as_deref())
        && Some(package.source_sha256()) != disk.disk_sha256.as_deref()
    {
        return Err(document_conflict(
            "document_external_changed",
            "the mindmap package changed while being opened",
        ));
    }
    Ok(())
}

fn read_editable_document(
    provider_id: &str,
    path: &Path,
) -> Result<ReadEditableDocument, CoreError> {
    if is_mindmap_provider(provider_id) {
        let package = XmindPackage::open(path).map_err(|error| {
            document_provider_unavailable(format!("cannot open mindmap document: {error}"))
        })?;
        MindmapDocument::from_content_value(package.content()).map_err(|error| {
            document_provider_unavailable(format!(
                "mindmap provider returned invalid content: {error}"
            ))
        })?;
        let text = package.content().to_string();
        Ok(ReadEditableDocument {
            logical_sha256: hash_bytes(text.as_bytes()),
            text,
            line_ending: TextLineEnding::Lf,
            has_bom: false,
            byte_len: package.source_byte_len(),
            package: Some(Arc::new(package)),
        })
    } else {
        let read = read_text_document(path)?;
        Ok(ReadEditableDocument {
            text: read.text,
            line_ending: read.line_ending,
            has_bom: read.has_bom,
            logical_sha256: read.logical_sha256,
            byte_len: read.byte_len,
            package: None,
        })
    }
}

fn text_preview_content(
    path: &Path,
    max_text_chars: usize,
    tail: bool,
) -> Result<Value, CoreError> {
    let metadata = fs::metadata(path)
        .map_err(|error| document_not_found(format!("cannot read preview metadata: {error}")))?;
    let file_len = metadata.len();
    let mut file = File::open(path)
        .map_err(|error| document_preview_decode_failed(format!("cannot open preview: {error}")))?;
    let read_len = PREVIEW_READ_BYTES.min(file_len);
    if tail && file_len > read_len {
        file.seek(SeekFrom::Start(file_len - read_len))
            .map_err(|error| {
                document_preview_decode_failed(format!("cannot seek preview: {error}"))
            })?;
    }
    let mut bytes = Vec::with_capacity(read_len as usize);
    file.take(read_len)
        .read_to_end(&mut bytes)
        .map_err(|error| document_preview_decode_failed(format!("cannot read preview: {error}")))?;
    if bytes.contains(&0) {
        return Err(document_binary_unsupported(
            "the preview contains binary NUL bytes",
        ));
    }
    let (has_bom, content) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(content) => (true, content),
        None => (false, bytes.as_slice()),
    };
    let text = decode_utf8_preview(content, tail)?;
    let line_ending = detect_line_ending(&text);
    let normalized = normalize_line_endings(&text);
    let char_count = normalized.chars().count();
    let excerpt: String = if char_count <= max_text_chars {
        normalized
    } else if tail {
        normalized
            .chars()
            .skip(char_count.saturating_sub(max_text_chars))
            .collect()
    } else {
        normalized.chars().take(max_text_chars).collect()
    };
    let source = if tail { "tail" } else { "head" };
    let truncated = char_count > max_text_chars || (bytes.len() as u64) < file_len;
    Ok(json!({
        "text": excerpt,
        "encoding": "utf-8",
        "decoding": "strict",
        "line_ending": line_ending.as_str(),
        "has_bom": has_bom,
        "chars_returned": excerpt.chars().count(),
        "bytes_read": bytes.len(),
        "truncated": truncated,
        "source": json!(source),
    }))
}

fn image_preview_metadata(
    path: &Path,
    include_data: bool,
    max_width: u32,
    max_height: u32,
) -> Result<(Value, Vec<String>, bool), CoreError> {
    let metadata = fs::metadata(path).map_err(|error| {
        document_preview_decode_failed(format!("cannot read image metadata: {error}"))
    })?;
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(document_too_large("image exceeds the 64 MiB preview limit"));
    }
    let mut reader = ImageReader::open(path)
        .map_err(|error| document_preview_decode_failed(format!("cannot open image: {error}")))?
        .with_guessed_format()
        .map_err(|error| {
            document_preview_decode_failed(format!("cannot detect image format: {error}"))
        })?;
    let format = reader
        .format()
        .ok_or_else(|| document_preview_decode_failed("image format could not be detected"))?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Gif
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Ico
    ) {
        return Ok((
            json!({
                "format": extension_for(path),
                "source_width": Value::Null,
                "source_height": Value::Null,
                "preview_width": Value::Null,
                "preview_height": Value::Null,
                "has_alpha": Value::Null,
                "animated": false,
                "frame_count": Value::Null,
                "data_png_base64": Value::Null,
            }),
            vec!["document_preview_format_unsupported".to_string()],
            false,
        ));
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(preview::IMAGE_PREVIEW_MAX_SOURCE_EDGE);
    limits.max_image_height = Some(preview::IMAGE_PREVIEW_MAX_SOURCE_EDGE);
    limits.max_alloc = Some(preview::IMAGE_PREVIEW_MAX_DECODE_BYTES);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|error| document_preview_decode_failed(format!("cannot decode image: {error}")))?;
    let (source_width, source_height) = (decoded.width(), decoded.height());
    if source_width == 0 || source_height == 0 {
        return Err(document_preview_too_large(
            "image dimensions exceed the preview limits",
        ));
    }
    let preview_size = fitted_size(source_width, source_height, max_width, max_height);
    let has_alpha = decoded.color().has_alpha();
    let mut data_png_base64 = Value::Null;
    if include_data {
        let resized = if (decoded.width(), decoded.height()) == preview_size {
            decoded
        } else {
            decoded.resize_exact(
                preview_size.0,
                preview_size.1,
                image::imageops::FilterType::Triangle,
            )
        };
        let mut encoded = Cursor::new(Vec::new());
        resized
            .write_to(&mut encoded, ImageFormat::Png)
            .map_err(|error| {
                document_preview_decode_failed(format!("cannot encode preview: {error}"))
            })?;
        let encoded = encoded.into_inner();
        if encoded.len() > IMAGE_PREVIEW_PNG_LIMIT {
            return Err(document_preview_too_large(
                "encoded image preview exceeds 8 MiB",
            ));
        }
        data_png_base64 = json!(base64_encode(&encoded));
    }
    let animated = matches!(format, ImageFormat::Gif | ImageFormat::WebP);
    let frame_count = if animated {
        gif_frame_count(path).unwrap_or(1)
    } else {
        1
    };
    Ok((
        json!({
            "format": image_format_name(format),
            "source_width": source_width,
            "source_height": source_height,
            "preview_width": preview_size.0,
            "preview_height": preview_size.1,
            "has_alpha": has_alpha,
            "animated": animated,
            "frame_count": frame_count,
            "data_png_base64": data_png_base64,
        }),
        Vec::new(),
        true,
    ))
}

fn open_data(session: &DocumentSession, outcome: &str, include_content: bool) -> Value {
    let content = if include_content {
        if session.provider_id == "image" {
            Some(json!({
                "kind": "image",
                "format": extension_for(session.path.as_deref().unwrap_or_else(|| Path::new(""))),
                "byte_len": session.baseline.byte_len,
                "truncated": false,
            }))
        } else if is_mindmap_provider(&session.provider_id) {
            Some(mindmap_content_json(session))
        } else if session.capabilities.can_edit {
            session.baseline_text.as_ref().map(|text| {
                json!({
                    "kind": "text",
                    "text": text,
                    "encoding": "utf-8",
                    "line_ending": session.line_ending.as_str(),
                    "has_bom": session.has_bom,
                    "logical_sha256": session.baseline.logical_sha256,
                    "byte_len": session.baseline.byte_len,
                    "truncated": false,
                })
            })
        } else {
            None
        }
    } else {
        None
    };
    json!({
        "outcome": outcome,
        "document": document_json_from_session(session),
        "state": state_json(session),
        "content": content,
    })
}

fn save_data(
    session: &DocumentSession,
    mode: &str,
    saved: bool,
    content_sha256: &str,
    warnings: Vec<String>,
) -> Value {
    json!({
        "saved": saved,
        "mode": mode,
        "document": document_json_from_session(session),
        "state": state_json(session),
        "revision": session.revision,
        "content_sha256": content_sha256,
        "disk": disk_json(&session.disk),
        "warnings": warnings,
        "recovery": {
            "kind": "none",
            "retryable": false,
            "next_action": Value::Null,
        }
    })
}

fn mindmap_content_json(session: &DocumentSession) -> Value {
    json!({
        "kind": "mindmap",
        "content_json": session.baseline_text,
        "entry_count": session.mindmap_package.as_ref().map(|package| package.entries().len()),
        "logical_sha256": session.baseline.logical_sha256,
        "byte_len": session.baseline.byte_len,
        "truncated": false,
    })
}

fn editable_content_json(read: &ReadEditableDocument) -> Value {
    if let Some(package) = &read.package {
        json!({
            "kind": "mindmap",
            "content_json": read.text,
            "entry_count": package.entries().len(),
            "logical_sha256": read.logical_sha256,
            "byte_len": read.byte_len,
            "truncated": false,
        })
    } else {
        json!({
            "kind": "text",
            "text": read.text,
            "encoding": "utf-8",
            "line_ending": read.line_ending.as_str(),
            "has_bom": read.has_bom,
            "logical_sha256": read.logical_sha256,
            "byte_len": read.byte_len,
            "truncated": false,
        })
    }
}

fn refresh_external_change(session: &mut DocumentSession, path: &Path) -> Result<(), CoreError> {
    let disk = disk_snapshot(path)?;
    let changed = if disk.exists {
        disk.disk_sha256.as_deref() != Some(session.baseline.disk_sha256.as_str())
    } else {
        true
    };
    let previous = session.external_change.clone();
    session.disk = disk;
    if changed {
        let mut change = make_external_change(session);
        if let Some(previous) = previous
            && previous.change_token == change.change_token
        {
            change.detected_at_unix_ms = previous.detected_at_unix_ms;
        }
        session.external_change = Some(change);
    } else {
        session.external_change = None;
    }
    Ok(())
}

fn ensure_external_change(
    session: &mut DocumentSession,
    path: &Path,
) -> Result<ExternalChange, CoreError> {
    refresh_external_change(session, path)?;
    session.external_change.clone().ok_or_else(|| {
        document_recovery_not_applicable("the document has no external change to recover")
    })
}

fn make_external_change(session: &DocumentSession) -> ExternalChange {
    let current = session.disk.disk_sha256.clone();
    ExternalChange {
        kind: if session.disk.exists {
            "content_changed"
        } else {
            "missing"
        },
        expected_disk_sha256: session.baseline.disk_sha256.clone(),
        current_disk_sha256: current.clone(),
        expected_byte_len: session.baseline.byte_len,
        current_byte_len: session.disk.byte_len,
        change_token: change_token(
            &session.document_id,
            &session.baseline.disk_sha256,
            current.as_deref(),
        ),
        detected_at_unix_ms: now_ms(),
    }
}

fn external_change_error(session: &DocumentSession) -> CoreError {
    let change = session.external_change.as_ref();
    document_conflict(
        "document_external_change_detected",
        "document changed on disk since it was opened",
    )
    .retryable(true)
    .with_recovery(
        "Call document_status, then reload, keep the working copy, or save as a new path.",
    )
    .with_details(json!({
        "document_id": session.document_id,
        "expected_disk_sha256": change.map(|value| value.expected_disk_sha256.clone()),
        "current_disk_sha256": change.and_then(|value| value.current_disk_sha256.clone()),
        "recovery_options": recovery_options(session),
    }))
}

fn document_json_from_session(session: &DocumentSession) -> Value {
    json!({
        "document_id": session.document_id,
        "path": session.path.as_ref().map(|path| path.to_string_lossy().into_owned()),
        "display_name": session.display_name,
        "document_kind": session.kind,
        "content_class": session.content_class,
        "language": session.language,
        "provider_id": session.provider_id,
        "view_kind": session.view_kind,
        "matched": session.matched,
        "capabilities": session.capabilities,
    })
}

fn document_json(
    path: &Path,
    resolution: &crate::document::EditorResolution,
) -> Result<Value, CoreError> {
    let descriptor = DocumentDescriptor::from_path(path, resolution.descriptor.kind)
        .map_err(|error| document_invalid("path", error))?;
    Ok(json!({
        "document_id": descriptor.document_id,
        "path": path.to_string_lossy(),
        "display_name": descriptor.display_name,
        "document_kind": descriptor.kind,
        "content_class": content_class_for(&resolution.provider_id, path),
        "language": language_for(&resolution.provider_id, path),
        "provider_id": resolution.provider_id.as_str(),
        "view_kind": resolution.view_kind,
        "matched": match_reason(&resolution.matched),
        "capabilities": resolution.capabilities,
    }))
}

fn state_json(session: &DocumentSession) -> Value {
    json!({
        "document_id": session.document_id,
        "revision": session.revision,
        "lifecycle": session.lifecycle,
        "read_only": session.read_only,
        "dirty": session.dirty(),
        "external_changed": session.external_changed(),
        "save_failed": session.save_failed,
        "external_change_acknowledged": session.external_change_acknowledged,
        "baseline": {
            "logical_sha256": session.baseline.logical_sha256,
            "disk_sha256": session.baseline.disk_sha256,
            "byte_len": session.baseline.byte_len,
            "modified_at_unix_ms": session.baseline.modified_at_unix_ms,
        },
        "disk": disk_json(&session.disk),
        "working_copy_sha256": session.working_copy_sha256,
        "external_change": session.external_change.as_ref().map(|change| json!({
            "kind": change.kind,
            "expected_disk_sha256": change.expected_disk_sha256,
            "current_disk_sha256": change.current_disk_sha256,
            "expected_byte_len": change.expected_byte_len,
            "current_byte_len": change.current_byte_len,
            "change_token": change.change_token,
            "detected_at_unix_ms": change.detected_at_unix_ms,
        })),
        "recovery_options": recovery_options(session),
        "warnings": session.warnings,
    })
}

fn recovery_options(session: &DocumentSession) -> Vec<&'static str> {
    if session.save_failed {
        return vec!["retry_save", "save_as"];
    }
    if session.external_change.is_some() {
        if session.disk.exists {
            if session.dirty() {
                return vec!["reload_from_disk", "keep_working_copy", "save_as"];
            }
            return vec!["reload_from_disk", "save_as"];
        }
        return vec!["rebind_path", "save_as"];
    }
    if session.dirty() {
        vec!["save", "discard_and_close"]
    } else {
        Vec::new()
    }
}

fn disk_snapshot(path: &Path) -> Result<DiskSnapshot, CoreError> {
    disk_snapshot_with_hash(path, true)
}

fn disk_snapshot_with_hash(path: &Path, include_hash: bool) -> Result<DiskSnapshot, CoreError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DiskSnapshot {
                exists: false,
                disk_sha256: None,
                byte_len: None,
                modified_at_unix_ms: None,
            });
        }
        Err(error) => {
            return Err(document_save_failed(format!(
                "cannot read disk fingerprint metadata: {error}"
            )));
        }
    };
    if !metadata.is_file() {
        return Err(document_invalid(
            "document_path_invalid",
            "document path is not a regular file",
        ));
    }
    Ok(DiskSnapshot {
        exists: true,
        disk_sha256: include_hash.then(|| hash_file(path)).transpose()?,
        byte_len: Some(metadata.len()),
        modified_at_unix_ms: metadata.modified().ok().and_then(system_time_ms),
    })
}

fn disk_json(disk: &DiskSnapshot) -> Value {
    json!({
        "exists": disk.exists,
        "disk_sha256": disk.disk_sha256,
        "byte_len": disk.byte_len,
        "modified_at_unix_ms": disk.modified_at_unix_ms,
    })
}

fn hash_file(path: &Path) -> Result<String, CoreError> {
    let mut file = File::open(path)
        .map_err(|error| document_save_failed(format!("cannot open file for hashing: {error}")))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| document_save_failed(format!("cannot hash file: {error}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "save path has no parent")
    })?;
    if !parent.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "save destination directory does not exist",
        ));
    }
    AtomicFile::new(path, AllowOverwrite)
        .write(|file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .map_err(|error| match error {
            atomicwrites::Error::User(error) | atomicwrites::Error::Internal(error) => error,
        })
}

fn resolve_path_text(path: &str, working_directory: Option<&str>) -> Result<PathBuf, CoreError> {
    let raw = PathBuf::from(path);
    let resolved = if raw.is_absolute() {
        raw
    } else if let Some(directory) = working_directory {
        PathBuf::from(directory).join(raw)
    } else {
        std::env::current_dir()
            .map_err(|error| document_invalid("working_directory", error.to_string()))?
            .join(raw)
    };
    crate::document::canonical_document_path(&resolved)
        .map_err(|error| document_invalid("document_path_invalid", error))
}

fn resolve_input_path(arguments: &Map<String, Value>) -> Result<PathBuf, CoreError> {
    let path = required_string(arguments, "path")?;
    resolve_path_text(path, optional_string(arguments, "working_directory")?)
}

fn resolve_destination_path(
    path: &str,
    working_directory: Option<&str>,
) -> Result<PathBuf, CoreError> {
    let raw = PathBuf::from(path);
    let resolved = if raw.is_absolute() {
        raw
    } else if let Some(directory) = working_directory {
        PathBuf::from(directory).join(raw)
    } else {
        std::env::current_dir()
            .map_err(|error| document_invalid("working_directory", error.to_string()))?
            .join(raw)
    };
    let parent = resolved.parent().ok_or_else(|| {
        document_invalid("document_path_invalid", "save path has no parent directory")
    })?;
    let parent = crate::document::canonical_document_path(parent)
        .map_err(|error| document_invalid("document_path_invalid", error))?;
    let name = resolved
        .file_name()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| document_invalid("document_path_invalid", "save path has no file name"))?;
    Ok(parent.join(name))
}

fn validate_file(path: &Path) -> Result<(), CoreError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(document_not_found(format!(
                "document path was not found: {error}"
            )));
        }
        Err(error) => {
            return Err(document_path_invalid(format!(
                "cannot access document path: {error}"
            )));
        }
    };
    if !metadata.is_file() {
        return Err(document_invalid(
            "document_is_directory",
            "document path must be a regular file",
        ));
    }
    Ok(())
}

fn path_key(path: &Path) -> Result<String, CoreError> {
    let canonical = crate::document::canonical_document_path(path)
        .map_err(|error| document_invalid("document_path_invalid", error))?;
    let mut key = canonical.to_string_lossy().into_owned();
    if cfg!(windows) {
        key.make_ascii_lowercase();
    }
    Ok(key)
}

fn disk_path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn content_class_for(provider_id: &crate::document::EditorProviderId, path: &Path) -> String {
    match provider_id.as_str() {
        "markdown" => "markdown",
        "image" => "image",
        "video" => "video",
        "xmind" => "mindmap",
        "text" => {
            if text_editor::language_for_path(path) == "text" {
                "plain_text"
            } else {
                "code"
            }
        }
        _ => "external",
    }
    .to_string()
}

fn language_for(provider_id: &crate::document::EditorProviderId, path: &Path) -> String {
    match provider_id.as_str() {
        "markdown" => "markdown".to_string(),
        "image" => "image".to_string(),
        "video" => "video".to_string(),
        "xmind" => "xml".to_string(),
        "text" => text_editor::language_for_path(path),
        _ => "unknown".to_string(),
    }
}

fn is_external_provider(provider_id: &crate::document::EditorProviderId) -> bool {
    matches!(provider_id.as_str(), "external" | "docx" | "xlsx")
}

fn is_mindmap_provider(provider_id: &str) -> bool {
    provider_id == crate::document::PROVIDER_XMIND
}

fn match_reason(value: &crate::document::EditorMatchReason) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "fallback".to_string())
}

fn meta_is_readonly(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.permissions().readonly())
        .unwrap_or(false)
}

fn disk_read_only(path: &Path) -> bool {
    if meta_is_readonly(path) {
        return true;
    }
    OpenOptions::new().write(true).open(path).is_err()
}

fn validate_logical_content(content: &str) -> Result<(), CoreError> {
    if content.as_bytes().contains(&0) {
        return Err(document_invalid(
            "document_invalid_content",
            "document content contains a NUL byte",
        ));
    }
    Ok(())
}

pub fn logical_content_sha256(content: &str) -> String {
    hash_bytes(normalize_line_endings(content).as_bytes())
}

fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn detect_line_ending(text: &str) -> TextLineEnding {
    if text.contains("\r\n") {
        TextLineEnding::CrLf
    } else {
        TextLineEnding::Lf
    }
}

fn encode_text(text: &str, line_ending: TextLineEnding, has_bom: bool) -> Vec<u8> {
    let text = normalize_line_endings(text);
    let text = match line_ending {
        TextLineEnding::Lf => text,
        TextLineEnding::CrLf => text.replace('\n', "\r\n"),
    };
    let mut bytes = Vec::with_capacity(text.len() + usize::from(has_bom) * 3);
    if has_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

fn decode_utf8_strict(bytes: &[u8]) -> Result<String, CoreError> {
    std::str::from_utf8(bytes)
        .map(str::to_string)
        .map_err(|_| document_encoding_unsupported("document is not valid UTF-8"))
}

fn decode_utf8_preview(bytes: &[u8], tail: bool) -> Result<String, CoreError> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.to_string());
    }
    let mut start = 0usize;
    if tail {
        while start < bytes.len().min(3) && bytes[start] & 0b1100_0000 == 0b1000_0000 {
            start += 1;
        }
    }
    match std::str::from_utf8(&bytes[start..]) {
        Ok(text) => Ok(text.to_string()),
        Err(error) if error.error_len().is_none() => {
            let valid = &bytes[start..start + error.valid_up_to()];
            std::str::from_utf8(valid)
                .map(str::to_string)
                .map_err(|_| document_encoding_unsupported("document preview is not valid UTF-8"))
        }
        Err(_) => Err(document_encoding_unsupported(
            "document preview is not valid UTF-8",
        )),
    }
}

fn fitted_size(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    let scale = (max_width as f64 / width as f64).min(max_height as f64 / height as f64);
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

fn image_format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Ico => "ico",
        _ => "unknown",
    }
}

fn extension_for(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_else(|| "unknown".to_string())
}

fn gif_frame_count(path: &Path) -> Option<u32> {
    let file = File::open(path).ok()?;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file)).ok()?;
    u32::try_from(decoder.into_frames().count()).ok()
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        output.push(TABLE[(first >> 2) as usize] as char);
        output.push(
            TABLE[(((first & 0b0000_0011) << 4) | (second.unwrap_or(0) >> 4)) as usize] as char,
        );
        if let Some(second) = second {
            output.push(
                TABLE[(((second & 0b0000_1111) << 2) | (third.unwrap_or(0) >> 6)) as usize] as char,
            );
        } else {
            output.push('=');
        }
        if let Some(third) = third {
            output.push(TABLE[(third & 0b0011_1111) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn change_token(document_id: &str, expected: &str, current: Option<&str>) -> String {
    let digest = Sha256::digest(format!(
        "{document_id}:{expected}:{}",
        current.unwrap_or("<missing>")
    ));
    format!("ext_{:x}", digest)[..36].to_string()
}

fn next_revision(kind: &str) -> String {
    let sequence = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
    format!("rev_{kind}_{:x}_{sequence:x}", now_ms())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn system_time_ms(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

fn required_string<'a>(arguments: &'a Map<String, Value>, key: &str) -> Result<&'a str, CoreError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| document_invalid(key, format!("{key} must be a non-empty string")))
}

fn required_string_allow_empty<'a>(
    arguments: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, CoreError> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| document_invalid(key, format!("{key} must be a string")))
}

fn optional_string<'a>(
    arguments: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.trim())),
        Some(_) => Err(document_invalid(key, format!("{key} must be a string"))),
    }
}

fn optional_bool(arguments: &Map<String, Value>, key: &str) -> Result<Option<bool>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(document_invalid(key, format!("{key} must be a boolean"))),
    }
}

fn optional_u64(arguments: &Map<String, Value>, key: &str) -> Result<Option<u64>, CoreError> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(value)) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| document_invalid(key, format!("{key} must be a non-negative integer"))),
        Some(_) => Err(document_invalid(
            key,
            format!("{key} must be a non-negative integer"),
        )),
    }
}

fn optional_hash(arguments: &Map<String, Value>, key: &str) -> Result<Option<String>, CoreError> {
    let Some(value) = optional_string(arguments, key)? else {
        return Ok(None);
    };
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(document_invalid(
            key,
            format!("{key} must be a 64-character SHA-256 hex string"),
        ));
    }
    Ok(Some(value.to_ascii_lowercase()))
}

fn document_invalid(code: &str, message: impl Into<String>) -> CoreError {
    CoreError::new(code, message)
        .with_kind(CoreErrorKind::InvalidInput)
        .retryable(false)
}

fn document_path_invalid(message: impl Into<String>) -> CoreError {
    document_invalid("document_path_invalid", message)
}

fn document_not_found(message: impl Into<String>) -> CoreError {
    CoreError::not_found("document_not_found", message)
}

fn document_conflict(code: &str, message: impl Into<String>) -> CoreError {
    CoreError::conflict(code, message).retryable(false)
}

fn document_read_only(code: &str, message: impl Into<String>) -> CoreError {
    CoreError::forbidden(code, message)
        .retryable(false)
        .with_recovery("Use preview mode or save as a writable target.")
}

fn document_too_large(message: impl Into<String>) -> CoreError {
    document_invalid("document_too_large", message)
        .with_recovery("Use an external program or reduce the document below the provider limit.")
}

fn document_encoding_unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new("document_encoding_unsupported", message)
        .with_kind(CoreErrorKind::External)
        .retryable(false)
        .with_recovery("Convert the document to UTF-8 or use an external editor.")
}

fn document_binary_unsupported(message: impl Into<String>) -> CoreError {
    CoreError::new("document_binary_unsupported", message)
        .with_kind(CoreErrorKind::External)
        .retryable(false)
        .with_recovery("Use the system external-open path.")
}

fn document_provider_unavailable(message: impl Into<String>) -> CoreError {
    CoreError::new("document_provider_unavailable", message)
        .with_kind(CoreErrorKind::External)
        .retryable(true)
        .with_recovery("Retry document_open so the provider registry can re-resolve the path.")
}

fn document_provider_mismatch(expected: &str, actual: &str) -> CoreError {
    CoreError::conflict(
        "document_provider_mismatch",
        "save-as target resolves to a different document provider",
    )
    .retryable(false)
    .with_details(json!({"expected_provider_id": expected, "actual_provider_id": actual}))
}

fn document_preview_decode_failed(message: impl Into<String>) -> CoreError {
    CoreError::new("document_preview_decode_failed", message)
        .with_kind(CoreErrorKind::External)
        .retryable(true)
        .with_recovery("Retry or use the system image viewer.")
}

fn document_preview_too_large(message: impl Into<String>) -> CoreError {
    document_invalid("document_preview_too_large", message)
        .with_recovery("Reduce the requested preview dimensions or disable image data.")
}

fn document_missing() -> CoreError {
    CoreError::not_found("document_missing", "document file is missing from disk")
        .retryable(true)
        .with_recovery("Call document_recover(rebind_path) or document_save(mode=save_as).")
}

fn document_recovery_not_applicable(message: impl Into<String>) -> CoreError {
    document_conflict("document_recovery_not_applicable", message)
        .retryable(false)
        .with_recovery("Call document_status and choose one of the current recovery options.")
}

fn document_save_failed(message: impl Into<String>) -> CoreError {
    CoreError::new("document_save_failed", message)
        .with_kind(CoreErrorKind::External)
        .retryable(true)
        .with_recovery("Check permissions, disk space, locks, and provider encoding, then retry with a new idempotency key.")
}

fn document_save_failed_with_details(message: impl Into<String>, details: Value) -> CoreError {
    document_save_failed(message).with_details(details)
}

fn revision_conflict(current: &str, expected: &str) -> CoreError {
    document_conflict("document_revision_conflict", "document revision changed")
        .retryable(true)
        .with_recovery("Call document_status, then retry with the current revision.")
        .with_details(json!({"current_revision": current, "expected_revision": expected}))
}

fn confirmation_required(details: Value) -> CoreError {
    CoreError::forbidden(
        "confirmation_required",
        "this document branch requires explicit confirmation",
    )
    .retryable(false)
    .with_recovery("Repeat the call with confirmed execution context.")
    .with_details(details)
}
