use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::annotation::AnnotationDocument;
use super::asset::{CaptureAsset, unix_ms};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};

pub const DEFAULT_HISTORY_MAX_ENTRIES: usize = 50;
pub const DEFAULT_HISTORY_MAX_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_HISTORY_MAX_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureHistoryConfig {
    pub max_entries: u32,
    pub max_total_bytes: u64,
    pub max_age_ms: u64,
    pub enabled: bool,
}

impl Default for CaptureHistoryConfig {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_HISTORY_MAX_ENTRIES as u32,
            max_total_bytes: DEFAULT_HISTORY_MAX_BYTES,
            max_age_ms: DEFAULT_HISTORY_MAX_AGE_MS,
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureHistoryEntry {
    pub entry_id: String,
    pub asset: CaptureAsset,
    #[serde(default)]
    pub document: Option<AnnotationDocument>,
    #[serde(default)]
    pub output_paths: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    pub created_at_unix_ms: u64,
}

impl CaptureHistoryEntry {
    pub fn from_asset(asset: CaptureAsset, document: Option<AnnotationDocument>) -> Self {
        Self {
            entry_id: asset.asset_id.clone(),
            created_at_unix_ms: asset.captured_at_unix_ms,
            asset,
            document,
            output_paths: Vec::new(),
            pinned: false,
        }
    }

    pub fn byte_len(&self) -> u64 {
        self.asset.byte_len
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct CaptureHistory {
    pub schema_version: u32,
    pub config: CaptureHistoryConfig,
    pub entries: Vec<CaptureHistoryEntry>,
}

impl Default for CaptureHistory {
    fn default() -> Self {
        Self::new(CaptureHistoryConfig::default())
    }
}

impl CaptureHistory {
    pub fn new(config: CaptureHistoryConfig) -> Self {
        Self {
            schema_version: 1,
            config,
            entries: Vec::new(),
        }
    }

    pub fn load(path: &Path) -> CaptureResult<Self> {
        let bytes = fs::read(path)?;
        let history: Self = serde_json::from_slice(&bytes).map_err(|error| {
            CaptureError::invalid(
                "history_corrupt",
                format!("invalid capture history {}: {error}", path.display()),
            )
        })?;
        history.validate()?;
        Ok(history)
    }

    pub fn save(&self, path: &Path) -> CaptureResult<()> {
        write_history_atomic(path, self)
    }

    pub fn push(&mut self, entry: CaptureHistoryEntry) -> CaptureResult<()> {
        self.push_at(entry, unix_ms()).map(|_| ())
    }

    pub fn push_at(
        &mut self,
        entry: CaptureHistoryEntry,
        now_unix_ms: u64,
    ) -> CaptureResult<Vec<CaptureHistoryEntry>> {
        if !self.config.enabled {
            return Ok(Vec::new());
        }
        entry.asset.validate()?;
        if let Some(document) = &entry.document {
            document.validate()?;
            if document.asset_id != entry.asset.asset_id {
                return Err(CaptureError::invalid(
                    "history_asset_mismatch",
                    "history document must reference the entry asset",
                ));
            }
        }
        self.entries
            .retain(|existing| existing.entry_id != entry.entry_id);
        self.entries.insert(0, entry);
        Ok(self.prune(now_unix_ms))
    }

    pub fn prune(&mut self, now_unix_ms: u64) -> Vec<CaptureHistoryEntry> {
        let mut removed = Vec::new();
        if !self.config.enabled {
            removed.append(&mut self.entries);
            return removed;
        }
        let max_age = self.config.max_age_ms;
        let mut retained = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            let expired =
                max_age > 0 && now_unix_ms.saturating_sub(entry.created_at_unix_ms) > max_age;
            if expired {
                removed.push(entry);
            } else {
                retained.push(entry);
            }
        }
        self.entries = retained;
        let max_entries = self.config.max_entries as usize;
        if max_entries == 0 {
            removed.append(&mut self.entries);
        } else if self.entries.len() > max_entries {
            removed.extend(self.entries.drain(max_entries..));
        }
        let mut total_bytes = self.total_bytes();
        while total_bytes > self.config.max_total_bytes && !self.entries.is_empty() {
            let removed_entry = self.entries.pop().expect("history is not empty");
            total_bytes = total_bytes.saturating_sub(removed_entry.byte_len());
            removed.push(removed_entry);
        }
        removed
    }

    pub fn clear(&mut self) -> Vec<CaptureHistoryEntry> {
        std::mem::take(&mut self.entries)
    }

    pub fn disable(&mut self) -> Vec<CaptureHistoryEntry> {
        self.config.enabled = false;
        self.clear()
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(CaptureHistoryEntry::byte_len).sum()
    }

    pub fn get(&self, entry_id: &str) -> Option<&CaptureHistoryEntry> {
        self.entries.iter().find(|entry| entry.entry_id == entry_id)
    }

    pub fn get_mut(&mut self, entry_id: &str) -> Option<&mut CaptureHistoryEntry> {
        self.entries
            .iter_mut()
            .find(|entry| entry.entry_id == entry_id)
    }

    pub fn validate(&self) -> CaptureResult<()> {
        if self.schema_version != 1 {
            return Err(CaptureError::invalid(
                "unsupported_schema_version",
                format!("unsupported capture history schema {}", self.schema_version),
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for entry in &self.entries {
            entry.asset.validate()?;
            if !ids.insert(entry.entry_id.as_str()) {
                return Err(CaptureError::invalid(
                    "duplicate_history_entry",
                    format!("duplicate capture history entry: {}", entry.entry_id),
                ));
            }
            if let Some(document) = &entry.document {
                document.validate()?;
                if document.asset_id != entry.asset.asset_id {
                    return Err(CaptureError::invalid(
                        "history_asset_mismatch",
                        "history document must reference the entry asset",
                    ));
                }
            }
        }
        Ok(())
    }
}

static NEXT_HISTORY_TEMP: AtomicU64 = AtomicU64::new(1);

struct CaptureHistoryLock {
    path: PathBuf,
}

impl Drop for CaptureHistoryLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone, Debug)]
pub struct CaptureHistoryStore {
    path: PathBuf,
}

impl CaptureHistoryStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn from_environment() -> Self {
        Self::new(default_capture_history_path())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn assets_directory(&self) -> PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("assets")
    }

    fn lock_path(&self) -> PathBuf {
        let file_name = self
            .path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| "capture-history.json".to_string());
        self.path.with_file_name(format!(".{file_name}.lock"))
    }

    fn temporary_path(&self) -> PathBuf {
        let file_name = self
            .path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| "capture-history.json".to_string());
        self.path.with_file_name(format!(
            ".{file_name}.{}.{}.{}.tmp",
            std::process::id(),
            unix_ms(),
            NEXT_HISTORY_TEMP.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn acquire_lock(&self) -> CaptureResult<CaptureHistoryLock> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let path = self.lock_path();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "pid={}", std::process::id());
                    return Ok(CaptureHistoryLock { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|metadata| metadata.modified())
                        .ok()
                        .and_then(|modified| modified.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(300));
                    if stale {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(CaptureError::new(
                            CaptureErrorKind::External,
                            "history_store_unavailable",
                            "timed out waiting for the capture-history store lock",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    return Err(CaptureError::new(
                        CaptureErrorKind::External,
                        "history_store_unavailable",
                        format!("cannot acquire capture-history store lock: {error}"),
                    ));
                }
            }
        }
    }

    fn load_unlocked(&self) -> CaptureResult<CaptureHistory> {
        match fs::read(&self.path) {
            Ok(bytes) => {
                let history: CaptureHistory = serde_json::from_slice(&bytes).map_err(|error| {
                    CaptureError::invalid(
                        "history_corrupt",
                        format!("invalid capture history {}: {error}", self.path.display()),
                    )
                })?;
                history.validate()?;
                Ok(history)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(CaptureHistory::default())
            }
            Err(error) => Err(CaptureError::from(error)),
        }
    }

    fn write_unlocked(&self, history: &CaptureHistory) -> CaptureResult<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        history.validate()?;
        let bytes = serde_json::to_vec_pretty(history)?;
        let temporary = self.temporary_path();
        {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        if let Err(error) = fs::rename(&temporary, &self.path) {
            #[cfg(target_os = "windows")]
            {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    fs::remove_file(&self.path)?;
                    if let Err(second) = fs::rename(&temporary, &self.path) {
                        let _ = fs::remove_file(&temporary);
                        return Err(second.into());
                    }
                    return Ok(());
                }
            }
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        Ok(())
    }

    fn persist_entry_asset(&self, entry: &mut CaptureHistoryEntry) -> CaptureResult<()> {
        verify_history_asset(&entry.asset)?;
        let assets_directory = self.assets_directory();
        fs::create_dir_all(&assets_directory)?;
        let destination = assets_directory.join(format!(
            "{}.{}",
            entry.asset.content_sha256,
            entry.asset.format.extension()
        ));
        let source = entry.asset.path();
        let already_persisted = source == destination;
        let destination_exists = destination.exists();
        let needs_write = !already_persisted
            && (!destination_exists
                || verify_history_asset_path(&destination, &entry.asset).is_err());
        if needs_write {
            let temporary = assets_directory.join(format!(
                ".asset-{}-{}-{}.tmp",
                std::process::id(),
                unix_ms(),
                NEXT_HISTORY_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::copy(&source, &temporary)?;
            if destination_exists {
                fs::remove_file(&destination)?;
            }
            if let Err(error) = fs::rename(&temporary, &destination) {
                let _ = fs::remove_file(&temporary);
                return Err(error.into());
            }
        }
        entry.asset.temp_path = super::asset::normalized_path(&destination);
        entry.asset.validate()?;
        verify_history_asset(&entry.asset)
    }

    fn persist_entry_assets(&self, history: &mut CaptureHistory) -> CaptureResult<()> {
        for entry in &mut history.entries {
            self.persist_entry_asset(entry)?;
        }
        Ok(())
    }

    fn remove_owned_assets(
        &self,
        entries: &[CaptureHistoryEntry],
        retained: &[CaptureHistoryEntry],
    ) {
        let assets_directory = dunce::canonicalize(self.assets_directory())
            .unwrap_or_else(|_| self.assets_directory());
        let retained_paths = retained
            .iter()
            .map(|entry| entry.asset.path())
            .collect::<std::collections::HashSet<_>>();
        for entry in entries {
            let path = entry.asset.path();
            let owned = path
                .parent()
                .and_then(|parent| dunce::canonicalize(parent).ok())
                .is_some_and(|parent| parent == assets_directory);
            if owned && !retained_paths.contains(&path) {
                let _ = fs::remove_file(path);
            }
        }
    }

    pub fn load(&self) -> CaptureResult<CaptureHistory> {
        // Readers rely on atomic manifest replacement and do not create a lock file,
        // keeping capture.history.inspect genuinely read-only.
        self.load_unlocked()
    }

    pub fn save(&self, mut history: CaptureHistory) -> CaptureResult<CaptureHistory> {
        let _lock = self.acquire_lock()?;
        let previous = self.load_unlocked()?;
        self.persist_entry_assets(&mut history)?;
        self.write_unlocked(&history)?;
        let retained_paths = history
            .entries
            .iter()
            .map(|entry| entry.asset.path())
            .collect::<std::collections::HashSet<_>>();
        let removed = previous
            .entries
            .into_iter()
            .filter(|entry| !retained_paths.contains(&entry.asset.path()))
            .collect::<Vec<_>>();
        self.remove_owned_assets(&removed, &history.entries);
        Ok(history)
    }

    pub fn push(
        &self,
        mut entry: CaptureHistoryEntry,
        now_unix_ms: u64,
    ) -> CaptureResult<(CaptureHistory, Vec<CaptureHistoryEntry>, bool)> {
        let _lock = self.acquire_lock()?;
        let mut history = self.load_unlocked()?;
        if !history.config.enabled {
            return Ok((history, Vec::new(), false));
        }
        self.persist_entry_asset(&mut entry)?;
        let removed = history.push_at(entry, now_unix_ms)?;
        self.write_unlocked(&history)?;
        self.remove_owned_assets(&removed, &history.entries);
        Ok((history, removed, true))
    }

    pub fn prune(
        &self,
        now_unix_ms: u64,
    ) -> CaptureResult<(CaptureHistory, Vec<CaptureHistoryEntry>, bool)> {
        let _lock = self.acquire_lock()?;
        let mut history = self.load_unlocked()?;
        let removed = history.prune(now_unix_ms);
        let changed = !removed.is_empty();
        if changed {
            self.write_unlocked(&history)?;
            self.remove_owned_assets(&removed, &history.entries);
        }
        Ok((history, removed, changed))
    }

    pub fn clear(&self) -> CaptureResult<(CaptureHistory, Vec<CaptureHistoryEntry>, bool)> {
        let _lock = self.acquire_lock()?;
        let mut history = self.load_unlocked()?;
        let removed = history.clear();
        let changed = !removed.is_empty();
        if changed {
            self.write_unlocked(&history)?;
            self.remove_owned_assets(&removed, &history.entries);
        }
        Ok((history, removed, changed))
    }

    pub fn disable(&self) -> CaptureResult<(CaptureHistory, Vec<CaptureHistoryEntry>, bool)> {
        let _lock = self.acquire_lock()?;
        let mut history = self.load_unlocked()?;
        let was_enabled = history.config.enabled;
        let removed = history.disable();
        let changed = was_enabled || !removed.is_empty();
        if changed {
            self.write_unlocked(&history)?;
            self.remove_owned_assets(&removed, &history.entries);
        }
        Ok((history, removed, changed))
    }
}

pub fn default_capture_history_path() -> PathBuf {
    std::env::var_os("KITE_CAPTURE_HISTORY_PATH")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| {
            dirs::data_local_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("Kite")
                .join("capture-history")
                .join("history.json")
        })
}

fn verify_history_asset(asset: &CaptureAsset) -> CaptureResult<()> {
    verify_history_asset_path(&asset.path(), asset)
}

fn verify_history_asset_path(path: &Path, expected: &CaptureAsset) -> CaptureResult<()> {
    expected.validate()?;
    let actual = CaptureAsset::from_path(
        path,
        expected.source.clone(),
        expected.scale_factor,
        Some(expected.captured_at_unix_ms),
    )
    .map_err(|error| {
        if error.kind == CaptureErrorKind::NotFound {
            CaptureError::new(
                CaptureErrorKind::NotFound,
                "history_asset_missing",
                format!("capture-history asset is missing: {}", path.display()),
            )
        } else {
            CaptureError::new(
                CaptureErrorKind::Conflict,
                "history_asset_mismatch",
                format!("capture-history asset is no longer readable: {error}"),
            )
        }
    })?;
    if actual.width != expected.width
        || actual.height != expected.height
        || actual.format != expected.format
        || actual.byte_len != expected.byte_len
        || actual.content_sha256 != expected.content_sha256
    {
        return Err(CaptureError::new(
            CaptureErrorKind::Conflict,
            "history_asset_mismatch",
            "capture-history asset content no longer matches its recorded identity",
        ));
    }
    Ok(())
}

fn write_history_atomic(path: &Path, history: &CaptureHistory) -> CaptureResult<()> {
    history.validate()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(history)?;
    let temporary = sidecar_temp_path(path);
    {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        #[cfg(target_os = "windows")]
        {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                fs::remove_file(path)?;
                if let Err(second) = fs::rename(&temporary, path) {
                    let _ = fs::remove_file(&temporary);
                    return Err(second.into());
                }
                return Ok(());
            }
        }
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

fn sidecar_temp_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "capture-history.json".to_string());
    path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        unix_ms()
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::capture::annotation::AnnotationDocument;
    use crate::capture::asset::CaptureSource;

    fn temp_root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kite-capture-history-{label}-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir_all(&path).expect("temp directory");
        path
    }

    fn asset(root: &Path, name: &str, captured_at: u64) -> CaptureAsset {
        let path = root.join(name);
        RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255]))
            .save(&path)
            .expect("fixture");
        CaptureAsset::from_path(&path, CaptureSource::file(), 1.0, Some(captured_at))
            .expect("asset")
    }

    #[test]
    fn history_enforces_entry_size_and_age_limits() {
        let root = temp_root("limits");
        let now = unix_ms();
        let first = asset(&root, "first.png", now.saturating_sub(3_000));
        let second = asset(&root, "second.png", now.saturating_sub(2_000));
        let third = asset(&root, "third.png", now.saturating_sub(1_000));
        let mut history = CaptureHistory::new(CaptureHistoryConfig {
            max_entries: 2,
            max_total_bytes: u64::MAX,
            max_age_ms: 10_000,
            enabled: true,
        });
        history
            .push(CaptureHistoryEntry::from_asset(first, None))
            .expect("first");
        history
            .push(CaptureHistoryEntry::from_asset(second, None))
            .expect("second");
        history
            .push(CaptureHistoryEntry::from_asset(third, None))
            .expect("third");
        assert_eq!(history.entries.len(), 2);
        let removed = history.prune(now.saturating_add(20_000));
        assert_eq!(removed.len(), 2);
        assert!(history.entries.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn history_store_persists_assets_and_honors_age_without_deleting_shared_files() {
        let root = temp_root("store");
        let history_path = root.join("history.json");
        let store = CaptureHistoryStore::new(&history_path);
        store
            .save(CaptureHistory::new(CaptureHistoryConfig {
                max_entries: 1,
                max_total_bytes: u64::MAX,
                max_age_ms: 5_000,
                enabled: true,
            }))
            .expect("save config");
        let first = CaptureHistoryEntry::from_asset(asset(&root, "first.png", 1_000), None);
        let second = CaptureHistoryEntry::from_asset(asset(&root, "second.png", 2_000), None);
        let (_, removed, changed) = store.push(first, 1_000).expect("push first");
        assert!(changed);
        assert!(removed.is_empty());
        let (history, removed, changed) = store.push(second, 2_000).expect("push second");
        assert!(changed);
        assert_eq!(removed.len(), 1);
        assert_eq!(history.entries.len(), 1);
        let retained_asset = history.entries[0].asset.path();
        assert!(
            retained_asset.exists(),
            "retained shared asset must survive"
        );

        let (history, removed, changed) = store.prune(10_000).expect("prune");
        assert!(changed);
        assert_eq!(removed.len(), 1);
        assert!(history.entries.is_empty());
        assert!(
            !retained_asset.exists(),
            "unreferenced owned asset is removed"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn history_round_trips_and_can_be_disabled() {
        let root = temp_root("roundtrip");
        let capture = asset(&root, "source.png", unix_ms());
        let document =
            AnnotationDocument::new(capture.asset_id.clone(), capture.width, capture.height);
        let entry = CaptureHistoryEntry::from_asset(capture, Some(document));
        let mut history = CaptureHistory::default();
        history.push(entry).expect("push");
        let path = root.join("history.json");
        history.save(&path).expect("save");
        let mut loaded = CaptureHistory::load(&path).expect("load");
        assert_eq!(loaded, history);
        assert_eq!(loaded.disable().len(), 1);
        assert!(loaded.entries.is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
