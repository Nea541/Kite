use std::path::Path;

use crate::mindmap::path_identity::paths_refer_to_same_file;
use serde::{Deserialize, Serialize};

use crate::document::{
    DocumentDescriptor, EditorRegistry, EditorResolution, PROVIDER_EXTERNAL, paths_equal,
};

pub const WORKBENCH_TAB_FILES: &str = "files";
pub const WORKBENCH_TAB_GIT: &str = "git";
pub const WORKBENCH_TAB_DOCUMENTS: &str = "documents";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchTabKind {
    Files,
    Git,
    Documents,
}

impl WorkbenchTabKind {
    pub fn stable_id(self) -> &'static str {
        match self {
            Self::Files => WORKBENCH_TAB_FILES,
            Self::Git => WORKBENCH_TAB_GIT,
            Self::Documents => WORKBENCH_TAB_DOCUMENTS,
        }
    }

    pub fn default_title(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Git => "Git",
            Self::Documents => "Documents",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DocumentTab {
    pub document_id: String,
    pub path: String,
    pub provider_id: String,
    #[serde(default)]
    pub view_state: Option<String>,
}

impl DocumentTab {
    pub fn from_path(path: &Path, registry: &EditorRegistry) -> Result<Self, String> {
        let resolution = registry.probe_path(path)?;
        Ok(Self::from_resolution(None, &resolution))
    }

    pub fn from_resolution(document_id: Option<&str>, resolution: &EditorResolution) -> Self {
        let descriptor = &resolution.descriptor;
        Self {
            document_id: document_id
                .filter(|value| !value.trim().is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| descriptor.document_id.clone()),
            path: descriptor
                .path
                .clone()
                .unwrap_or_else(|| descriptor.display_name.clone()),
            provider_id: resolution.provider_id.as_str().to_string(),
            view_state: None,
        }
    }

    pub fn descriptor(&self, registry: &EditorRegistry) -> Option<DocumentDescriptor> {
        let resolution = registry.probe_path(Path::new(&self.path)).ok()?;
        Some(DocumentDescriptor {
            document_id: self.document_id.clone(),
            path: resolution.descriptor.path,
            display_name: resolution.descriptor.display_name,
            kind: resolution.descriptor.kind,
        })
    }

    pub fn normalized(&self, registry: &EditorRegistry) -> Option<Self> {
        let path = self.path.trim();
        if path.is_empty() {
            return None;
        }
        let path = Path::new(path);
        let resolution = registry.probe_path(path).ok()?;
        let provider_id = if registry.has_provider(&self.provider_id) {
            self.provider_id.clone()
        } else {
            resolution.provider_id.as_str().to_string()
        };
        let resolved = Self::from_resolution(Some(&self.document_id), &resolution);
        Some(Self {
            provider_id,
            view_state: self.view_state.clone(),
            ..resolved
        })
    }

    pub fn same_path(&self, other: &Self) -> bool {
        document_paths_equal(Path::new(&self.path), Path::new(&other.path))
    }

    /// Rebinds this tab to a successfully saved path without replacing the
    /// process document identity returned by `document_open`.
    ///
    /// `document_save(mode=save_as)` keeps `document_id` stable; changing the
    /// tab id here would create a second identity for the same Core session.
    pub fn update_saved_path(
        &mut self,
        path: &Path,
        registry: &EditorRegistry,
    ) -> Result<(), String> {
        let resolution = registry.resolve_destination(path, None)?;
        self.path = resolution
            .descriptor
            .path
            .ok_or_else(|| "saved document path is empty".to_string())?;
        self.provider_id = resolution.provider_id.as_str().to_string();
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct WorkbenchTab {
    pub id: String,
    pub kind: WorkbenchTabKind,
    pub title: String,
    pub closable: bool,
    #[serde(default)]
    pub documents: Vec<DocumentTab>,
    #[serde(default)]
    pub active_document_tab: Option<String>,
}

impl WorkbenchTab {
    pub fn new(kind: WorkbenchTabKind) -> Self {
        Self {
            id: kind.stable_id().to_string(),
            kind,
            title: kind.default_title().to_string(),
            closable: false,
            documents: Vec::new(),
            active_document_tab: None,
        }
    }

    pub fn normalized(&self, registry: &EditorRegistry) -> Self {
        self.normalized_with_diagnostics(registry).0
    }

    /// Normalizes a restored tab while retaining the paths that could not be
    /// reopened. Session restore uses this to explain data loss instead of
    /// silently persisting the reduced tab set.
    pub fn normalized_with_diagnostics(&self, registry: &EditorRegistry) -> (Self, Vec<String>) {
        let id = self.kind.stable_id().to_string();
        let title = if self.title.trim().is_empty() {
            self.kind.default_title().to_string()
        } else {
            self.title.trim().to_string()
        };
        let mut documents: Vec<DocumentTab> = Vec::new();
        let mut active_document_tab = None;
        let mut dropped_documents = Vec::new();
        if self.kind == WorkbenchTabKind::Documents {
            for document in &self.documents {
                let Some(normalized) = document.normalized(registry) else {
                    let path = document.path.trim();
                    if !path.is_empty() {
                        dropped_documents.push(path.to_string());
                    }
                    continue;
                };
                // An active alias may be removed by canonicalization or same-file
                // deduplication before the native UI sees the restored session.
                let retained_id = if let Some(existing) = documents.iter().find(|existing| {
                    existing.document_id == normalized.document_id
                        || existing.same_path(&normalized)
                }) {
                    existing.document_id.clone()
                } else {
                    let id = normalized.document_id.clone();
                    documents.push(normalized);
                    id
                };
                if active_document_tab.is_none()
                    && self.active_document_tab.as_deref() == Some(document.document_id.as_str())
                {
                    active_document_tab = Some(retained_id);
                }
            }
        }
        let active_document_tab = active_document_tab.or_else(|| {
            documents
                .first()
                .map(|document| document.document_id.clone())
        });
        (
            Self {
                id,
                kind: self.kind,
                title,
                closable: false,
                documents,
                active_document_tab,
            },
            dropped_documents,
        )
    }

    pub fn open_document(&mut self, document: DocumentTab) -> usize {
        if let Some(index) = self.documents.iter().position(|existing| {
            existing.document_id == document.document_id || existing.same_path(&document)
        }) {
            self.active_document_tab = Some(self.documents[index].document_id.clone());
            return index;
        }
        self.documents.push(document);
        let index = self.documents.len() - 1;
        self.active_document_tab = Some(self.documents[index].document_id.clone());
        index
    }

    pub fn open_document_path(
        &mut self,
        path: &Path,
        registry: &EditorRegistry,
    ) -> Result<usize, String> {
        if self.kind != WorkbenchTabKind::Documents {
            return Err("only the Documents workbench can open document tabs".to_string());
        }
        let document = DocumentTab::from_path(path, registry)?;
        Ok(self.open_document(document))
    }

    pub fn close_document(&mut self, document_id: &str) -> Option<DocumentTab> {
        let index = self
            .documents
            .iter()
            .position(|document| document.document_id == document_id)?;
        let removed = self.documents.remove(index);
        if self.active_document_tab.as_deref() == Some(document_id) {
            self.active_document_tab = self
                .documents
                .get(index)
                .or_else(|| {
                    index
                        .checked_sub(1)
                        .and_then(|index| self.documents.get(index))
                })
                .map(|document| document.document_id.clone());
        }
        Some(removed)
    }

    pub fn close_document_at(&mut self, index: usize) -> Option<DocumentTab> {
        let document_id = self.documents.get(index)?.document_id.clone();
        self.close_document(&document_id)
    }

    pub fn activate_document(&mut self, document_id: &str) -> bool {
        if !self
            .documents
            .iter()
            .any(|document| document.document_id == document_id)
        {
            return false;
        }
        self.active_document_tab = Some(document_id.to_string());
        true
    }

    pub fn activate_document_at(&mut self, index: usize) -> bool {
        let Some(document_id) = self
            .documents
            .get(index)
            .map(|document| document.document_id.clone())
        else {
            return false;
        };
        self.activate_document(&document_id)
    }

    pub fn active_document(&self) -> Option<&DocumentTab> {
        let active = self.active_document_tab.as_deref()?;
        self.documents
            .iter()
            .find(|document| document.document_id == active)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredFilesTabPlan {
    pub slots: Vec<(usize, bool)>,
    pub active_index: Option<usize>,
    pub invalid_paths: Vec<String>,
}

/// Plans file-tab restoration without touching any directory contents.
///
/// The returned slots preserve the saved order while marking exactly one tab
/// for eager hydration. Missing paths are reported exactly as before and do
/// not alter the relative order of the surviving tabs.
pub fn plan_restored_files_tabs(paths: &[String], requested_active: usize) -> RestoredFilesTabPlan {
    let mut slots = Vec::with_capacity(paths.len());
    let mut invalid_paths = Vec::new();
    let mut active_index = None;
    for (index, path) in paths.iter().enumerate() {
        if !Path::new(path).is_dir() {
            invalid_paths.push(path.clone());
            continue;
        }
        let is_active = index == requested_active;
        if is_active {
            active_index = Some(slots.len());
        }
        slots.push((index, is_active));
    }
    RestoredFilesTabPlan {
        slots,
        active_index,
        invalid_paths,
    }
}

pub fn builtin_workbench_tabs() -> Vec<WorkbenchTab> {
    vec![
        WorkbenchTab::new(WorkbenchTabKind::Files),
        WorkbenchTab::new(WorkbenchTabKind::Git),
        WorkbenchTab::new(WorkbenchTabKind::Documents),
    ]
}

pub fn normalize_workbench_tabs(
    tabs: &[WorkbenchTab],
    registry: &EditorRegistry,
) -> Vec<WorkbenchTab> {
    normalize_workbench_tabs_with_diagnostics(tabs, registry).0
}

pub fn normalize_workbench_tabs_with_diagnostics(
    tabs: &[WorkbenchTab],
    registry: &EditorRegistry,
) -> (Vec<WorkbenchTab>, Vec<String>) {
    let mut normalized = Vec::new();
    let mut dropped_documents = Vec::new();
    for tab in tabs {
        let (tab, dropped) = tab.normalized_with_diagnostics(registry);
        dropped_documents.extend(dropped);
        if normalized
            .iter()
            .any(|existing: &WorkbenchTab| existing.id == tab.id || existing.kind == tab.kind)
        {
            continue;
        }
        normalized.push(tab);
    }
    (normalized, dropped_documents)
}

pub fn ensure_builtin_workbench_tabs(
    tabs: &[WorkbenchTab],
    registry: &EditorRegistry,
) -> Vec<WorkbenchTab> {
    ensure_builtin_workbench_tabs_with_diagnostics(tabs, registry).0
}

pub fn ensure_builtin_workbench_tabs_with_diagnostics(
    tabs: &[WorkbenchTab],
    registry: &EditorRegistry,
) -> (Vec<WorkbenchTab>, Vec<String>) {
    let (mut normalized, dropped_documents) =
        normalize_workbench_tabs_with_diagnostics(tabs, registry);
    for builtin in builtin_workbench_tabs() {
        if !normalized.iter().any(|tab| tab.kind == builtin.kind) {
            normalized.push(builtin);
        }
    }
    (normalized, dropped_documents)
}

/// Compare document paths by stable file identity where available.
///
/// Canonical string comparison covers ordinary aliases and missing
/// destinations; `same-file` adds hard-link identity and platform-native file
/// identity so the same document cannot create two editable tabs on Windows.
pub fn document_paths_equal(left: &Path, right: &Path) -> bool {
    paths_equal(left, right) || paths_refer_to_same_file(left, right).unwrap_or(false)
}

pub fn active_workbench_tab<'a>(
    tabs: &'a [WorkbenchTab],
    active_id: Option<&str>,
) -> Option<&'a WorkbenchTab> {
    let active_id = active_id?;
    tabs.iter().find(|tab| tab.id == active_id)
}

pub fn fallback_external_document(path: &Path) -> Option<DocumentTab> {
    let registry = EditorRegistry::builtin();
    let resolution = registry.probe_path(path).ok()?;
    (resolution.provider_id.as_str() == PROVIDER_EXTERNAL)
        .then(|| DocumentTab::from_resolution(None, &resolution))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{PROVIDER_EXTERNAL, PROVIDER_MARKDOWN};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(1);

    fn temp_file(name: &str, text: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let sequence = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "kite-workbench-{}-{unique}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).expect("create temp dir");
        let path = directory.join(name);
        fs::write(&path, text).expect("write temp file");
        path
    }

    #[test]
    fn builtins_have_stable_ids_and_document_tab_is_stable() {
        let tabs = builtin_workbench_tabs();
        assert_eq!(tabs[0].id, WORKBENCH_TAB_FILES);
        assert_eq!(tabs[1].id, WORKBENCH_TAB_GIT);
        assert_eq!(tabs[2].id, WORKBENCH_TAB_DOCUMENTS);
        assert!(tabs.iter().all(|tab| !tab.closable));
    }

    #[test]
    fn opening_the_same_document_deduplicates_and_activates_it() {
        let path = temp_file("README.md", "# Read me");
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);
        let first = tab
            .open_document_path(&path, &registry)
            .expect("open first");
        let first_id = tab.documents[first].document_id.clone();
        assert_eq!(
            tab.open_document_path(&path, &registry)
                .expect("open second"),
            first
        );
        assert_eq!(tab.documents.len(), 1);
        assert_eq!(tab.active_document_tab.as_deref(), Some(first_id.as_str()));
        assert_eq!(tab.documents[0].provider_id, PROVIDER_MARKDOWN);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn opening_a_hard_link_deduplicates_by_file_identity() {
        let path = temp_file("source.xmind", "xmind");
        let alias = path.parent().expect("parent").join("same-file-alias.xmind");
        fs::hard_link(&path, &alias).expect("create hard link");
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);

        let first = tab
            .open_document_path(&path, &registry)
            .expect("open source");
        let first_id = tab.documents[first].document_id.clone();
        let alias_index = tab
            .open_document_path(&alias, &registry)
            .expect("open hard-link alias");

        assert_eq!(alias_index, first);
        assert_eq!(tab.documents.len(), 1, "hard links are the same document");
        assert_eq!(tab.active_document_tab.as_deref(), Some(first_id.as_str()));
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn restoring_an_active_hard_link_selects_the_retained_tab() {
        let path = temp_file("source.xmind", "xmind");
        let directory = path.parent().expect("parent");
        let (other, alias) = (directory.join("other.xmind"), directory.join("alias.xmind"));
        fs::write(&other, "xmind").expect("write unrelated file");
        fs::hard_link(&path, &alias).expect("create hard link");
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);
        tab.open_document_path(&other, &registry)
            .expect("open other");
        tab.open_document_path(&path, &registry)
            .expect("open source");
        let source_id = tab.documents[1].document_id.clone();
        let mut active_alias = DocumentTab::from_path(&alias, &registry).expect("alias tab");
        active_alias.document_id = "saved-active-alias".to_string();
        tab.active_document_tab = Some(active_alias.document_id.clone());
        tab.documents.push(active_alias);

        let restored = tab.normalized(&registry);
        assert_eq!(restored.documents.len(), 2);
        assert_eq!(
            restored.active_document_tab.as_deref(),
            Some(source_id.as_str())
        );
        let _ = fs::remove_dir_all(directory);
    }

    #[cfg(windows)]
    #[test]
    fn opening_a_windows_case_alias_deduplicates_by_file_identity() {
        let path = temp_file("CaseIdentity.xmind", "xmind");
        let alias = std::path::PathBuf::from(path.to_string_lossy().to_ascii_uppercase());
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);

        tab.open_document_path(&path, &registry)
            .expect("open canonical case");
        tab.open_document_path(&alias, &registry)
            .expect("open case alias");

        assert_eq!(tab.documents.len(), 1);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn different_missing_save_as_destination_is_not_a_document_conflict() {
        let source = temp_file("source.xmind", "xmind");
        let destination = source.parent().expect("parent").join("new-copy.xmind");
        assert!(!document_paths_equal(&source, &destination));
        let _ = fs::remove_dir_all(source.parent().expect("parent"));
    }

    #[test]
    fn close_and_activate_helpers_keep_a_valid_active_document() {
        let one = temp_file("one.md", "one");
        let two = temp_file("two.md", "two");
        let registry = EditorRegistry::builtin();
        let mut tab = WorkbenchTab::new(WorkbenchTabKind::Documents);
        tab.open_document_path(&one, &registry).expect("open one");
        tab.open_document_path(&two, &registry).expect("open two");
        let one_id = tab.documents[0].document_id.clone();
        let two_id = tab.documents[1].document_id.clone();
        assert!(tab.activate_document(&one_id));
        assert_eq!(tab.active_document().expect("active").document_id, one_id);
        assert_eq!(
            tab.close_document(&one_id).expect("close").document_id,
            one_id
        );
        assert_eq!(tab.active_document_tab.as_deref(), Some(two_id.as_str()));
        let _ = fs::remove_dir_all(one.parent().expect("parent"));
    }

    #[test]
    fn normalization_drops_empty_and_duplicate_documents() {
        let path = temp_file("same.md", "same");
        let registry = EditorRegistry::builtin();
        let valid = DocumentTab::from_path(&path, &registry).expect("document tab");
        let mut invalid = valid.clone();
        invalid.document_id = "invalid".to_string();
        invalid.path = "  ".to_string();
        let mut duplicate = valid.clone();
        duplicate.document_id = "duplicate-id".to_string();
        let tab = WorkbenchTab {
            id: "not-stable".to_string(),
            kind: WorkbenchTabKind::Documents,
            title: String::new(),
            closable: true,
            documents: vec![valid, invalid, duplicate],
            active_document_tab: Some("invalid".to_string()),
        }
        .normalized(&registry);
        assert_eq!(tab.id, WORKBENCH_TAB_DOCUMENTS);
        assert_eq!(tab.title, "Documents");
        assert!(!tab.closable);
        assert_eq!(tab.documents.len(), 1);
        assert_eq!(
            tab.active_document_tab.as_deref(),
            Some(tab.documents[0].document_id.as_str())
        );
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn unknown_binary_formats_are_external_document_tabs() {
        let path = temp_file("archive.zzz", "\0\x01unknown binary");
        let registry = EditorRegistry::builtin();
        let tab = DocumentTab::from_path(&path, &registry).expect("external fallback tab");
        assert_eq!(tab.provider_id, PROVIDER_EXTERNAL);
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn save_as_preserves_document_identity_before_reopening_source() {
        let source = temp_file("source.md", "source");
        let destination = temp_file("copy.md", "copy");
        let registry = EditorRegistry::builtin();
        let mut saved_as = DocumentTab::from_path(&source, &registry).expect("source tab");
        let original_id = saved_as.document_id.clone();

        saved_as
            .update_saved_path(&destination, &registry)
            .expect("update saved path");
        assert_eq!(saved_as.document_id, original_id);
        assert!(
            saved_as.same_path(
                &DocumentTab::from_path(&destination, &registry).expect("destination tab")
            )
        );
        assert_eq!(saved_as.provider_id, PROVIDER_MARKDOWN);

        let mut documents = WorkbenchTab::new(WorkbenchTabKind::Documents);
        documents.open_document(saved_as);
        let mut reopened_source =
            DocumentTab::from_path(&source, &registry).expect("source identity");
        reopened_source.document_id = "document-source-reopened".to_string();
        let source_index = documents.open_document(reopened_source);
        assert_eq!(documents.documents.len(), 2);
        assert!(
            documents.documents[source_index]
                .same_path(&DocumentTab::from_path(&source, &registry).expect("source identity"))
        );
        assert_eq!(
            documents.active_document(),
            Some(&documents.documents[source_index])
        );
        let _ = fs::remove_dir_all(source.parent().expect("parent"));
    }

    #[test]
    fn restored_files_plan_hydrates_only_the_active_slot() {
        let first = temp_file("first.txt", "first");
        let second = temp_file("second.txt", "second");
        let paths = vec![
            first.parent().unwrap().to_string_lossy().into_owned(),
            second.parent().unwrap().to_string_lossy().into_owned(),
        ];
        let plan = plan_restored_files_tabs(&paths, 1);
        assert_eq!(plan.slots, vec![(0, false), (1, true)]);
        assert_eq!(plan.active_index, Some(1));
        assert!(plan.invalid_paths.is_empty());
        let _ = fs::remove_dir_all(first.parent().expect("parent"));
        let _ = fs::remove_dir_all(second.parent().expect("parent"));
    }

    #[test]
    fn restored_files_plan_matches_missing_active_fallback() {
        let first = temp_file("first.txt", "first");
        let missing = first.parent().unwrap().join("missing");
        let paths = vec![
            first.parent().unwrap().to_string_lossy().into_owned(),
            missing.to_string_lossy().into_owned(),
        ];
        let plan = plan_restored_files_tabs(&paths, 1);
        assert_eq!(plan.slots, vec![(0, false)]);
        assert_eq!(plan.active_index, None);
        assert_eq!(plan.invalid_paths, vec![missing.to_string_lossy()]);
        let _ = fs::remove_dir_all(first.parent().expect("parent"));
    }
}
