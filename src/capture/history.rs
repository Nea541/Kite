use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::annotation::AnnotationDocument;
use super::asset::{CaptureAsset, unix_ms};
use super::model::{CaptureError, CaptureResult};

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
        let history: Self = serde_json::from_slice(&bytes)?;
        history.validate()?;
        Ok(history)
    }

    pub fn save(&self, path: &Path) -> CaptureResult<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self)?;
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
        fs::rename(&temporary, path)?;
        Ok(())
    }

    pub fn push(&mut self, entry: CaptureHistoryEntry) -> CaptureResult<()> {
        if !self.config.enabled {
            return Ok(());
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
        self.prune(unix_ms());
        Ok(())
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
