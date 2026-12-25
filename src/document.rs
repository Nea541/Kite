use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt as _;

pub const MAX_PROBE_BYTES: usize = 4 * 1024;

thread_local! {
    static PROBE_BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Cheap file identity used by preview/editor caches. Timestamps alone are not
/// enough: editors and synchronization tools can preserve them while replacing
/// a file, so Unix adds inode/ctime and Windows adds the file index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    change_seconds: i64,
    #[cfg(unix)]
    change_nanoseconds: i64,
    #[cfg(windows)]
    last_write_time: u64,
    #[cfg(windows)]
    volume_serial_number: Option<u32>,
    #[cfg(windows)]
    file_index: Option<u64>,
}

pub(crate) fn file_identity(path: &Path, metadata: &fs::Metadata) -> FileIdentity {
    #[cfg(windows)]
    let windows_id = crate::platform::windows_file_id(path);
    #[cfg(not(windows))]
    let _ = path;
    FileIdentity {
        len: metadata.len(),
        modified: metadata.modified().ok(),
        #[cfg(unix)]
        device: metadata.dev(),
        #[cfg(unix)]
        inode: metadata.ino(),
        #[cfg(unix)]
        change_seconds: metadata.ctime(),
        #[cfg(unix)]
        change_nanoseconds: metadata.ctime_nsec(),
        #[cfg(windows)]
        last_write_time: metadata.last_write_time(),
        #[cfg(windows)]
        volume_serial_number: windows_id.map(|identity| identity.volume_serial_number),
        #[cfg(windows)]
        file_index: windows_id.map(|identity| identity.file_index),
    }
}

pub const PROVIDER_MARKDOWN: &str = "markdown";
pub const PROVIDER_XMIND: &str = "xmind";
pub const PROVIDER_DOCX: &str = "docx";
pub const PROVIDER_XLSX: &str = "xlsx";
pub const PROVIDER_IMAGE: &str = "image";
pub const PROVIDER_VIDEO: &str = "video";
pub const PROVIDER_TEXT: &str = "text";
pub const PROVIDER_EXTERNAL: &str = "external";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    Markdown,
    Mindmap,
    Docx,
    Xlsx,
    Image,
    Video,
    Text,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum EditorViewKind {
    Text,
    Image,
    Video,
    Mindmap,
    External,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Record)]
pub struct EditorProviderId {
    pub value: String,
}

impl EditorProviderId {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }
}

impl From<&str> for EditorProviderId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for EditorProviderId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum DocumentCapability {
    Preview,
    BasicEdit,
    LosslessEdit,
    ExternalOpen,
}

impl DocumentCapability {
    fn rank(self) -> u8 {
        match self {
            Self::LosslessEdit => 4,
            Self::BasicEdit => 3,
            Self::Preview => 2,
            Self::ExternalOpen => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct EditorCapabilities {
    pub level: DocumentCapability,
    pub can_edit: bool,
    pub can_save_as: bool,
    pub can_export: bool,
    pub reload_on_external_change: bool,
    pub max_inline_bytes: Option<u64>,
}

impl EditorCapabilities {
    pub fn external_open() -> Self {
        Self {
            level: DocumentCapability::ExternalOpen,
            can_edit: false,
            can_save_as: false,
            can_export: false,
            reload_on_external_change: false,
            max_inline_bytes: None,
        }
    }

    pub fn preview(max_inline_bytes: Option<u64>) -> Self {
        Self {
            level: DocumentCapability::Preview,
            can_edit: false,
            can_save_as: false,
            can_export: false,
            reload_on_external_change: true,
            max_inline_bytes,
        }
    }

    pub fn basic_edit(max_inline_bytes: Option<u64>) -> Self {
        Self {
            level: DocumentCapability::BasicEdit,
            can_edit: true,
            can_save_as: true,
            can_export: true,
            reload_on_external_change: true,
            max_inline_bytes,
        }
    }

    pub fn lossless_edit(max_inline_bytes: Option<u64>) -> Self {
        Self {
            level: DocumentCapability::LosslessEdit,
            can_edit: true,
            can_save_as: true,
            can_export: true,
            reload_on_external_change: false,
            max_inline_bytes,
        }
    }

    pub fn capability(&self) -> DocumentCapability {
        self.level
    }

    pub fn is_read_only(&self) -> bool {
        !self.can_edit
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DocumentDescriptor {
    pub document_id: String,
    pub path: Option<String>,
    pub display_name: String,
    pub kind: DocumentKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum EditorMatchReason {
    Extension,
    Mime,
    Probe,
    Fallback,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct EditorResolution {
    pub descriptor: DocumentDescriptor,
    pub provider_id: EditorProviderId,
    pub view_kind: EditorViewKind,
    pub capabilities: EditorCapabilities,
    pub matched: EditorMatchReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorProviderDescriptor {
    pub id: EditorProviderId,
    pub display_name: String,
    pub extensions: Vec<String>,
    pub mime_types: Vec<String>,
    pub capabilities: EditorCapabilities,
    pub priority: i32,
    pub document_kind: DocumentKind,
    pub view_kind: EditorViewKind,
}

#[derive(Clone, Debug)]
pub struct EditorRegistry {
    providers: Vec<EditorProviderDescriptor>,
}

impl Default for EditorRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl EditorRegistry {
    pub fn builtin() -> Self {
        let providers = vec![
            provider(
                PROVIDER_MARKDOWN,
                "Markdown",
                &[".md", ".markdown", ".mdx", ".mk"],
                &["text/markdown", "text/x-markdown"],
                EditorCapabilities::basic_edit(Some(crate::text_editor::MAX_TEXT_FILE_BYTES)),
                DocumentKind::Markdown,
                EditorViewKind::Text,
                100,
            ),
            provider(
                PROVIDER_XMIND,
                "Mindmap",
                &[".xmind"],
                &["application/x-xmind", "application/vnd.xmind.workbook"],
                EditorCapabilities::lossless_edit(Some(64 * 1024 * 1024)),
                DocumentKind::Mindmap,
                EditorViewKind::Mindmap,
                90,
            ),
            provider(
                PROVIDER_DOCX,
                "Word document",
                &[".docx"],
                &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
                EditorCapabilities::external_open(),
                DocumentKind::Docx,
                EditorViewKind::External,
                80,
            ),
            provider(
                PROVIDER_XLSX,
                "Excel workbook",
                &[".xlsx"],
                &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"],
                EditorCapabilities::external_open(),
                DocumentKind::Xlsx,
                EditorViewKind::External,
                80,
            ),
            provider(
                PROVIDER_IMAGE,
                "Image",
                &[
                    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp", ".ico", ".tif", ".tiff",
                    ".avif",
                ],
                &[
                    "image/png",
                    "image/jpeg",
                    "image/gif",
                    "image/bmp",
                    "image/webp",
                    "image/x-icon",
                ],
                EditorCapabilities::preview(Some(256 * 1024 * 1024)),
                DocumentKind::Image,
                EditorViewKind::Image,
                70,
            ),
            provider(
                PROVIDER_VIDEO,
                "Video",
                &[
                    ".mp4", ".m4v", ".mov", ".avi", ".mkv", ".webm", ".wmv", ".flv", ".mpg",
                    ".mpeg", ".3gp",
                ],
                &[
                    "video/mp4",
                    "video/quicktime",
                    "video/x-msvideo",
                    "video/x-matroska",
                    "video/webm",
                    "video/x-ms-wmv",
                    "video/mpeg",
                    "video/mp2t",
                ],
                EditorCapabilities::preview(None),
                DocumentKind::Video,
                EditorViewKind::Video,
                68,
            ),
            provider(
                PROVIDER_TEXT,
                "Text",
                &[
                    ".txt",
                    ".log",
                    ".rs",
                    ".js",
                    ".mjs",
                    ".cjs",
                    ".jsx",
                    ".ts",
                    ".tsx",
                    ".py",
                    ".pyw",
                    ".json",
                    ".jsonc",
                    ".toml",
                    ".yaml",
                    ".yml",
                    ".html",
                    ".htm",
                    ".css",
                    ".scss",
                    ".less",
                    ".c",
                    ".h",
                    ".cc",
                    ".cpp",
                    ".cxx",
                    ".hpp",
                    ".hxx",
                    ".cs",
                    ".java",
                    ".go",
                    ".kt",
                    ".kts",
                    ".sh",
                    ".bash",
                    ".zsh",
                    ".sql",
                    ".swift",
                    ".lua",
                    ".rb",
                    ".php",
                    ".proto",
                    ".cmake",
                    ".diff",
                    ".patch",
                    ".ini",
                    ".conf",
                    ".cfg",
                    ".properties",
                    ".env",
                    ".csv",
                    ".tsv",
                    ".svg",
                    ".xml",
                    ".bat",
                    ".cmd",
                    ".ps1",
                    ".psm1",
                    ".psd1",
                ],
                &["text/plain"],
                EditorCapabilities::basic_edit(Some(crate::text_editor::MAX_TEXT_FILE_BYTES)),
                DocumentKind::Text,
                EditorViewKind::Text,
                60,
            ),
            provider(
                PROVIDER_EXTERNAL,
                "System default application",
                &[],
                &[],
                EditorCapabilities::external_open(),
                DocumentKind::Unknown,
                EditorViewKind::External,
                0,
            ),
        ];
        Self { providers }
    }

    pub fn providers(&self) -> &[EditorProviderDescriptor] {
        &self.providers
    }

    pub fn provider(&self, provider_id: &str) -> Option<&EditorProviderDescriptor> {
        self.providers
            .iter()
            .find(|provider| provider.id.as_str() == provider_id)
    }

    pub fn has_provider(&self, provider_id: &str) -> bool {
        self.provider(provider_id).is_some()
    }

    /// Registers a new provider while preserving every built-in provider.
    ///
    /// Provider ids are stable identities. Use [`Self::replace_provider`] when
    /// intentionally changing an existing non-fallback provider.
    pub fn register_provider(&mut self, provider: EditorProviderDescriptor) -> Result<(), String> {
        validate_registered_provider(&provider)?;
        if self.has_provider(provider.id.as_str()) {
            return Err(format!(
                "editor provider '{}' is already registered",
                provider.id.as_str()
            ));
        }
        self.providers.push(provider);
        Ok(())
    }

    /// Replaces an existing provider without changing its stable id.
    ///
    /// The external provider is the final fallback for unknown formats and is
    /// deliberately not replaceable through this API.
    pub fn replace_provider(&mut self, provider: EditorProviderDescriptor) -> Result<(), String> {
        validate_registered_provider(&provider)?;
        if provider.id.as_str() == PROVIDER_EXTERNAL {
            return Err("the external fallback provider cannot be replaced".to_string());
        }
        let Some(existing) = self
            .providers
            .iter_mut()
            .find(|existing| existing.id == provider.id)
        else {
            return Err(format!(
                "editor provider '{}' is not registered",
                provider.id.as_str()
            ));
        };
        *existing = provider;
        Ok(())
    }

    pub fn probe_path(&self, path: &Path) -> Result<EditorResolution, String> {
        validate_document_path(path)?;
        PROBE_BUFFER.with_borrow_mut(|probe| {
            probe.clear();
            probe.reserve(MAX_PROBE_BYTES.saturating_sub(probe.capacity()));
            if read_probe_bytes_into(path, probe).is_err() {
                probe.clear();
            }
            self.resolve(path, None, Some(probe))
        })
    }

    pub fn resolve(
        &self,
        path: &Path,
        mime_hint: Option<&str>,
        probe: Option<&[u8]>,
    ) -> Result<EditorResolution, String> {
        validate_document_path(path)?;
        self.resolve_unchecked(path, mime_hint, probe)
    }

    /// Resolves a path that may not exist yet, such as a Save As destination.
    /// Content probing is intentionally unavailable here.
    pub fn resolve_destination(
        &self,
        path: &Path,
        mime_hint: Option<&str>,
    ) -> Result<EditorResolution, String> {
        if path.to_string_lossy().trim().is_empty() {
            return Err("document path is empty".to_string());
        }
        self.resolve_unchecked(path, mime_hint, None)
    }

    fn resolve_unchecked(
        &self,
        path: &Path,
        mime_hint: Option<&str>,
        probe: Option<&[u8]>,
    ) -> Result<EditorResolution, String> {
        let descriptor = DocumentDescriptor::from_path(path, DocumentKind::Unknown)?;
        if let Some((provider, _)) =
            self.extension_candidates(path)
                .into_iter()
                .max_by_key(|(provider, extension_len)| {
                    (
                        *extension_len,
                        provider.priority,
                        provider.capabilities.level.rank(),
                    )
                })
        {
            return Ok(resolution(
                descriptor,
                provider,
                EditorMatchReason::Extension,
            ));
        }

        if let Some(mime_hint) = mime_hint {
            let mime = mime_hint
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if !mime.is_empty()
                && let Some(provider) = self
                    .mime_candidates(&mime)
                    .into_iter()
                    .max_by_key(|provider| (provider.priority, provider.capabilities.level.rank()))
            {
                return Ok(resolution(descriptor, provider, EditorMatchReason::Mime));
            }
        }

        if crate::text_editor::is_text_path(path)
            && let Some(provider) = self.provider(PROVIDER_TEXT)
        {
            return Ok(resolution(descriptor, provider, EditorMatchReason::Probe));
        }

        if let Some(provider) = probe
            .and_then(probe_image_kind)
            .and_then(|_| self.provider(PROVIDER_IMAGE))
        {
            return Ok(resolution(descriptor, provider, EditorMatchReason::Probe));
        }

        if probe.is_some_and(probe_looks_like_text)
            && let Some(provider) = self.provider(PROVIDER_TEXT)
        {
            return Ok(resolution(descriptor, provider, EditorMatchReason::Probe));
        }

        let provider = self
            .provider(PROVIDER_EXTERNAL)
            .expect("built-in external provider");
        Ok(resolution(
            descriptor,
            provider,
            EditorMatchReason::Fallback,
        ))
    }

    fn extension_candidates<'a>(
        &'a self,
        path: &Path,
    ) -> Vec<(&'a EditorProviderDescriptor, usize)> {
        let name = path
            .file_name()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        self.providers
            .iter()
            .filter(|provider| provider.id.as_str() != PROVIDER_EXTERNAL)
            .flat_map(|provider| {
                provider
                    .extensions
                    .iter()
                    .filter(|extension| name.ends_with(extension.as_str()))
                    .map(|extension| (provider, extension.len()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn mime_candidates(&self, mime: &str) -> Vec<&EditorProviderDescriptor> {
        self.providers
            .iter()
            .filter(|provider| provider.id.as_str() != PROVIDER_EXTERNAL)
            .filter(|provider| {
                provider
                    .mime_types
                    .iter()
                    .any(|candidate| candidate == mime)
                    || (provider.id.as_str() == PROVIDER_IMAGE && mime.starts_with("image/"))
            })
            .collect()
    }
}

fn validate_registered_provider(provider: &EditorProviderDescriptor) -> Result<(), String> {
    if provider.id.as_str().trim().is_empty() {
        return Err("editor provider id is empty".to_string());
    }
    if provider.id.as_str() != provider.id.as_str().trim() {
        return Err("editor provider id cannot have surrounding whitespace".to_string());
    }
    if provider.display_name.trim().is_empty() {
        return Err("editor provider display name is empty".to_string());
    }
    for extension in &provider.extensions {
        if extension.trim().is_empty()
            || !extension.starts_with('.')
            || extension.chars().any(char::is_whitespace)
        {
            return Err(format!(
                "editor provider '{}' has an invalid extension '{extension}'",
                provider.id.as_str()
            ));
        }
    }
    Ok(())
}

impl DocumentDescriptor {
    pub fn from_path(path: &Path, kind: DocumentKind) -> Result<Self, String> {
        let path = canonical_document_path(path)?;
        let display_name = path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| path.display().to_string());
        Ok(Self {
            document_id: stable_document_id(&path),
            path: Some(path.to_string_lossy().into_owned()),
            display_name,
            kind,
        })
    }
}

pub fn builtin_registry() -> EditorRegistry {
    EditorRegistry::builtin()
}

pub fn probe_document(path: &Path) -> Result<EditorResolution, String> {
    builtin_registry().probe_path(path)
}

pub fn canonical_document_path(path: &Path) -> Result<PathBuf, String> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err("document path is empty".to_string());
    }
    let canonical = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if canonical.as_os_str().is_empty() {
        return Err("document path is empty".to_string());
    }
    Ok(canonical)
}

pub fn paths_equal(left: &Path, right: &Path) -> bool {
    let left = canonical_document_path(left).unwrap_or_else(|_| left.to_path_buf());
    let right = canonical_document_path(right).unwrap_or_else(|_| right.to_path_buf());
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

fn validate_document_path(path: &Path) -> Result<(), String> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err("document path is empty".to_string());
    }
    let metadata =
        fs::metadata(path).map_err(|error| format!("cannot read document path: {error}"))?;
    if !metadata.is_file() {
        return Err("document path is not a file".to_string());
    }
    Ok(())
}

fn read_probe_bytes_into(path: &Path, bytes: &mut Vec<u8>) -> Result<(), String> {
    let file = File::open(path).map_err(|error| format!("cannot probe document: {error}"))?;
    file.take(MAX_PROBE_BYTES as u64)
        .read_to_end(bytes)
        .map_err(|error| format!("cannot probe document: {error}"))?;
    Ok(())
}

fn probe_looks_like_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.contains(&0) {
        return false;
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.is_empty() || std::str::from_utf8(bytes).is_ok() {
        return true;
    }
    // A bounded probe can end in the middle of a UTF-8 scalar. Trim at most three
    // trailing bytes and accept the remainder only when it is valid UTF-8.
    (1..=3).any(|trim| {
        bytes
            .len()
            .checked_sub(trim)
            .is_some_and(|len| len > 0 && std::str::from_utf8(&bytes[..len]).is_ok())
    })
}

fn probe_image_kind(bytes: &[u8]) -> Option<DocumentKind> {
    let is_image = bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"BM")
        || (bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]);
    is_image.then_some(DocumentKind::Image)
}

fn resolution(
    descriptor: DocumentDescriptor,
    provider: &EditorProviderDescriptor,
    matched: EditorMatchReason,
) -> EditorResolution {
    EditorResolution {
        descriptor: DocumentDescriptor {
            kind: provider.document_kind,
            ..descriptor
        },
        provider_id: provider.id.clone(),
        view_kind: provider.view_kind,
        capabilities: provider.capabilities.clone(),
        matched,
    }
}

fn stable_document_id(path: &Path) -> String {
    let mut path_text = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        path_text.make_ascii_lowercase();
    }
    let digest = Sha256::digest(path_text.as_bytes());
    format!("document-{:x}", digest)[..25].to_string()
}

#[allow(clippy::too_many_arguments)]
fn provider(
    id: &str,
    display_name: &str,
    extensions: &[&str],
    mime_types: &[&str],
    capabilities: EditorCapabilities,
    document_kind: DocumentKind,
    view_kind: EditorViewKind,
    priority: i32,
) -> EditorProviderDescriptor {
    EditorProviderDescriptor {
        id: EditorProviderId::new(id),
        display_name: display_name.to_string(),
        extensions: extensions
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        mime_types: mime_types
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        capabilities,
        priority,
        document_kind,
        view_kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("kite-document-{}-{unique}", std::process::id()));
        fs::create_dir_all(&directory).expect("create temp dir");
        let path = directory.join(name);
        fs::write(&path, bytes).expect("write temp file");
        path
    }

    #[test]
    fn builtins_resolve_stable_provider_ids_and_capabilities() {
        let registry = builtin_registry();
        let cases = [
            ("notes.md", PROVIDER_MARKDOWN, DocumentKind::Markdown),
            ("map.xmind", PROVIDER_XMIND, DocumentKind::Mindmap),
            ("brief.docx", PROVIDER_DOCX, DocumentKind::Docx),
            ("sheet.xlsx", PROVIDER_XLSX, DocumentKind::Xlsx),
            ("photo.png", PROVIDER_IMAGE, DocumentKind::Image),
            ("clip.mp4", PROVIDER_VIDEO, DocumentKind::Video),
            ("main.rs", PROVIDER_TEXT, DocumentKind::Text),
        ];
        for (name, provider_id, kind) in cases {
            let path = temp_file(name, b"content");
            let resolution = registry.probe_path(&path).expect("resolve document");
            assert_eq!(resolution.provider_id.as_str(), provider_id);
            assert_eq!(resolution.descriptor.kind, kind);
            let _ = fs::remove_dir_all(path.parent().expect("parent"));
        }

        let docx_path = temp_file("brief.docx", b"content");
        let docx = registry
            .resolve(&docx_path, None, Some(b"content"))
            .expect("resolve docx");
        assert_eq!(docx.capabilities.level, DocumentCapability::ExternalOpen);
        assert!(!docx.capabilities.can_edit);
        let _ = fs::remove_dir_all(docx_path.parent().expect("parent"));
    }

    #[test]
    fn save_as_destination_resolves_without_requiring_existing_file() {
        let registry = builtin_registry();
        let destination = std::env::temp_dir().join(format!(
            "kite-save-as-{}-new-document.md",
            std::process::id()
        ));
        let resolution = registry
            .resolve_destination(&destination, None)
            .expect("resolve destination");
        assert_eq!(resolution.provider_id.as_str(), PROVIDER_MARKDOWN);
    }

    #[test]
    fn unknown_binary_format_falls_back_to_external_instead_of_erroring() {
        let path = temp_file("payload.zzz", b"\x00\xff\x10binary");
        let resolution = probe_document(&path).expect("probe should succeed");
        assert_eq!(resolution.provider_id.as_str(), PROVIDER_EXTERNAL);
        assert_eq!(resolution.matched, EditorMatchReason::Fallback);
        assert_eq!(
            resolution.capabilities.level,
            DocumentCapability::ExternalOpen
        );
        assert_eq!(resolution.descriptor.kind, DocumentKind::Unknown);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn unknown_text_extension_opens_in_the_text_editor() {
        let path = temp_file("release-note.1532", "普通文本内容\n第二行".as_bytes());
        let resolution = probe_document(&path).expect("probe text");
        assert_eq!(resolution.provider_id.as_str(), PROVIDER_TEXT);
        assert_eq!(resolution.matched, EditorMatchReason::Probe);
        assert_eq!(resolution.descriptor.kind, DocumentKind::Text);
        assert!(resolution.capabilities.can_edit);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn empty_and_non_file_paths_are_rejected() {
        assert!(probe_document(Path::new("")).is_err());
        assert!(probe_document(Path::new(".")).is_err());
    }

    #[test]
    fn mime_hint_can_resolve_an_extensionless_file() {
        let path = temp_file("README", b"# hello");
        let resolution = builtin_registry()
            .resolve(&path, Some("text/markdown; charset=utf-8"), None)
            .expect("resolve by mime");
        assert_eq!(resolution.provider_id.as_str(), PROVIDER_MARKDOWN);
        assert_eq!(resolution.matched, EditorMatchReason::Mime);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn content_probe_detects_an_unknown_image_extension() {
        let path = temp_file("unknown.bin", b"\x89PNG\r\n\x1a\nrest");
        let resolution = probe_document(&path).expect("probe image");
        assert_eq!(resolution.provider_id.as_str(), PROVIDER_IMAGE);
        assert_eq!(resolution.matched, EditorMatchReason::Probe);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn registered_provider_extends_routing_without_removing_builtins() {
        let mut registry = builtin_registry();
        let builtin_count = registry.providers().len();
        registry
            .register_provider(provider(
                "custom-board",
                "Board",
                &[".board"],
                &["application/x-kite-board"],
                EditorCapabilities::basic_edit(None),
                DocumentKind::Text,
                EditorViewKind::Text,
                110,
            ))
            .expect("register provider");

        assert_eq!(registry.providers().len(), builtin_count + 1);
        for builtin in [
            PROVIDER_MARKDOWN,
            PROVIDER_XMIND,
            PROVIDER_DOCX,
            PROVIDER_XLSX,
            PROVIDER_IMAGE,
            PROVIDER_TEXT,
            PROVIDER_EXTERNAL,
        ] {
            assert!(registry.has_provider(builtin));
        }

        let path = temp_file("plan.board", b"board");
        let resolution = registry.probe_path(&path).expect("resolve custom provider");
        assert_eq!(resolution.provider_id.as_str(), "custom-board");
        assert_eq!(resolution.descriptor.kind, DocumentKind::Text);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn provider_registration_rejects_duplicates_and_explicitly_replaces() {
        let mut registry = builtin_registry();
        registry
            .register_provider(provider(
                "custom-board",
                "Board",
                &[".board"],
                &["application/x-kite-board"],
                EditorCapabilities::basic_edit(None),
                DocumentKind::Text,
                EditorViewKind::Text,
                110,
            ))
            .expect("register provider");
        assert!(
            registry
                .register_provider(provider(
                    "custom-board",
                    "Duplicate",
                    &[".duplicate"],
                    &[],
                    EditorCapabilities::basic_edit(None),
                    DocumentKind::Text,
                    EditorViewKind::Text,
                    110,
                ))
                .is_err()
        );

        registry
            .replace_provider(provider(
                "custom-board",
                "Board 2",
                &[".board2"],
                &[],
                EditorCapabilities::basic_edit(None),
                DocumentKind::Text,
                EditorViewKind::Text,
                110,
            ))
            .expect("replace provider");
        assert!(
            registry
                .provider("custom-board")
                .expect("provider")
                .extensions
                .contains(&".board2".to_string())
        );
        assert!(
            registry
                .replace_provider(provider(
                    PROVIDER_EXTERNAL,
                    "Unsafe fallback",
                    &[],
                    &[],
                    EditorCapabilities::external_open(),
                    DocumentKind::Unknown,
                    EditorViewKind::External,
                    0,
                ))
                .is_err()
        );
    }
}
