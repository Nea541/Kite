use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::annotation::AnnotationDocument;
use super::asset::{CaptureAsset, normalized_path, unix_ms};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum PinnedImageStatus {
    #[default]
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct PinnedImageSessionState {
    pub session_id: String,
    pub asset: CaptureAsset,
    #[serde(default)]
    pub document: Option<AnnotationDocument>,
    pub status: PinnedImageStatus,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub opacity: f64,
    pub layer: i32,
    pub created_at_unix_ms: u64,
    #[serde(default)]
    pub closed_at_unix_ms: Option<u64>,
}

pub type PinnedImageSession = PinnedImageSessionState;

impl PinnedImageSessionState {
    pub fn new(
        session_id: impl Into<String>,
        asset: CaptureAsset,
        document: Option<AnnotationDocument>,
        created_at_unix_ms: u64,
    ) -> CaptureResult<Self> {
        asset.validate()?;
        if let Some(document) = &document {
            document.validate()?;
            if document.asset_id != asset.asset_id {
                return Err(CaptureError::invalid(
                    "pinned_asset_mismatch",
                    "pinned image document must reference the pinned asset",
                ));
            }
        }
        let scale = if asset.scale_factor > 0.0 {
            asset.scale_factor
        } else {
            1.0
        };
        Ok(Self {
            session_id: session_id.into(),
            width: f64::from(asset.width) / scale,
            height: f64::from(asset.height) / scale,
            asset,
            document,
            status: PinnedImageStatus::Open,
            x: 0.0,
            y: 0.0,
            opacity: 1.0,
            layer: 0,
            created_at_unix_ms,
            closed_at_unix_ms: None,
        })
    }

    pub fn validate(&self) -> CaptureResult<()> {
        if self.session_id.trim().is_empty() {
            return Err(CaptureError::invalid(
                "invalid_pinned_session",
                "pinned image session id must not be empty",
            ));
        }
        self.asset.validate()?;
        if self.width <= 0.0
            || self.height <= 0.0
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return Err(CaptureError::invalid(
                "invalid_pinned_size",
                "pinned image size must be finite and greater than zero",
            ));
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err(CaptureError::invalid(
                "invalid_pinned_opacity",
                "pinned image opacity must be between 0 and 1",
            ));
        }
        if !self.x.is_finite() || !self.y.is_finite() {
            return Err(CaptureError::invalid(
                "invalid_pinned_position",
                "pinned image position must be finite",
            ));
        }
        if self.status == PinnedImageStatus::Closed && self.closed_at_unix_ms.is_none() {
            return Err(CaptureError::invalid(
                "invalid_pinned_session",
                "closed pinned image session must have a close timestamp",
            ));
        }
        if self.status == PinnedImageStatus::Open && self.closed_at_unix_ms.is_some() {
            return Err(CaptureError::invalid(
                "invalid_pinned_session",
                "open pinned image session must not have a close timestamp",
            ));
        }
        if let Some(document) = &self.document {
            document.validate()?;
            if document.asset_id != self.asset.asset_id {
                return Err(CaptureError::invalid(
                    "pinned_asset_mismatch",
                    "pinned image document must reference the pinned asset",
                ));
            }
        }
        Ok(())
    }

    pub fn move_to(&mut self, x: f64, y: f64) -> CaptureResult<()> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CaptureError::invalid(
                "invalid_pinned_position",
                "pinned image position must be finite",
            ));
        }
        self.x = x;
        self.y = y;
        Ok(())
    }

    pub fn resize(&mut self, width: f64, height: f64) -> CaptureResult<()> {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(CaptureError::invalid(
                "invalid_pinned_size",
                "pinned image size must be finite and greater than zero",
            ));
        }
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn set_opacity(&mut self, opacity: f64) -> CaptureResult<()> {
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(CaptureError::invalid(
                "invalid_pinned_opacity",
                "pinned image opacity must be between 0 and 1",
            ));
        }
        self.opacity = opacity;
        Ok(())
    }

    pub fn set_layer(&mut self, layer: i32) {
        self.layer = layer;
    }

    pub fn close(&mut self, closed_at_unix_ms: u64) {
        if self.status != PinnedImageStatus::Closed {
            self.status = PinnedImageStatus::Closed;
            self.closed_at_unix_ms = Some(closed_at_unix_ms);
        }
    }

    pub fn restore(&mut self) -> CaptureResult<()> {
        self.validate()?;
        self.status = PinnedImageStatus::Open;
        self.closed_at_unix_ms = None;
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct PinnedImageUpdate {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub opacity: Option<f64>,
    pub layer: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinnedImageManifest {
    schema_version: u32,
    sessions: Vec<PinnedImageSessionState>,
}

impl Default for PinnedImageManifest {
    fn default() -> Self {
        Self {
            schema_version: 1,
            sessions: Vec::new(),
        }
    }
}

impl PinnedImageManifest {
    fn validate(&self) -> CaptureResult<()> {
        if self.schema_version != 1 {
            return Err(CaptureError::invalid(
                "pin_store_corrupt",
                format!("unsupported pinned-image schema {}", self.schema_version),
            ));
        }
        let mut ids = HashSet::new();
        for session in &self.sessions {
            if !ids.insert(session.session_id.as_str()) {
                return Err(CaptureError::invalid(
                    "pin_store_corrupt",
                    "pinned-image manifest contains a duplicate session id",
                ));
            }
            session.validate()?;
        }
        Ok(())
    }
}

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

struct PinnedStoreLock {
    path: PathBuf,
}

impl Drop for PinnedStoreLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone, Debug)]
pub struct PinnedImageStore {
    root: PathBuf,
}

impl PinnedImageStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn from_environment() -> Self {
        Self::new(default_pinned_state_root())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn manifest_path(&self) -> PathBuf {
        self.root.join("sessions.json")
    }

    fn assets_directory(&self) -> PathBuf {
        self.root.join("assets")
    }

    fn temporary_path(&self, prefix: &str) -> PathBuf {
        self.root.join(format!(
            ".{prefix}-{}-{}-{}.tmp",
            std::process::id(),
            unix_ms(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn acquire_lock(&self) -> CaptureResult<PinnedStoreLock> {
        fs::create_dir_all(&self.root)?;
        let path = self.root.join(".sessions.lock");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "pid={}", std::process::id());
                    return Ok(PinnedStoreLock { path });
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
                            "pin_store_unavailable",
                            "timed out waiting for the pinned-image store lock",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => {
                    return Err(CaptureError::new(
                        CaptureErrorKind::External,
                        "pin_store_unavailable",
                        format!("cannot acquire pinned-image store lock: {error}"),
                    ));
                }
            }
        }
    }

    fn load_manifest(&self) -> CaptureResult<PinnedImageManifest> {
        let path = self.manifest_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PinnedImageManifest::default());
            }
            Err(error) => {
                return Err(CaptureError::new(
                    CaptureErrorKind::External,
                    "pin_store_unavailable",
                    format!(
                        "cannot read pinned-image manifest {}: {error}",
                        path.display()
                    ),
                ));
            }
        };
        let manifest: PinnedImageManifest = serde_json::from_slice(&bytes).map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::InvalidInput,
                "pin_store_corrupt",
                format!("invalid pinned-image manifest: {error}"),
            )
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn save_manifest(&self, manifest: &PinnedImageManifest) -> CaptureResult<()> {
        manifest.validate()?;
        fs::create_dir_all(&self.root)?;
        let bytes = serde_json::to_vec_pretty(manifest)?;
        let path = self.manifest_path();
        let temporary = self.temporary_path("sessions");
        {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        if let Err(error) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(CaptureError::new(
                CaptureErrorKind::External,
                "pin_store_unavailable",
                format!("cannot replace pinned-image manifest: {error}"),
            ));
        }
        Ok(())
    }

    pub fn create(
        &self,
        session: PinnedImageSessionState,
    ) -> CaptureResult<(PinnedImageSessionState, bool)> {
        session.validate()?;
        let _lock = self.acquire_lock()?;
        let mut manifest = self.load_manifest()?;
        if let Some(existing) = manifest
            .sessions
            .iter()
            .find(|existing| existing.session_id == session.session_id)
        {
            if existing.asset.content_sha256 == session.asset.content_sha256
                && existing.document == session.document
            {
                verify_pinned_asset(&existing.asset)?;
                return Ok((existing.clone(), false));
            }
            return Err(CaptureError::new(
                CaptureErrorKind::Conflict,
                "pin_session_conflict",
                "pinned-image session id already exists with different content",
            ));
        }

        verify_pinned_asset(&session.asset)?;
        fs::create_dir_all(self.assets_directory())?;
        let destination = self.assets_directory().join(format!(
            "{}.{}",
            session.asset.content_sha256,
            session.asset.format.extension()
        ));
        let destination_existed = destination.exists();
        let destination_asset = CaptureAsset {
            temp_path: normalized_path(&destination),
            ..session.asset.clone()
        };
        let needs_asset_write = if destination_existed {
            verify_pinned_asset(&destination_asset).is_err()
        } else {
            true
        };
        if needs_asset_write {
            let temporary = self.assets_directory().join(format!(
                ".asset-{}-{}-{}.tmp",
                std::process::id(),
                unix_ms(),
                NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::copy(session.asset.path(), &temporary)?;
            if destination_existed {
                fs::remove_file(&destination)?;
            }
            if let Err(error) = fs::rename(&temporary, &destination) {
                let _ = fs::remove_file(&temporary);
                return Err(error.into());
            }
        }

        let mut persisted = session;
        persisted.asset.temp_path = normalized_path(&destination);
        persisted.validate()?;
        verify_pinned_asset(&persisted.asset)?;
        manifest.sessions.push(persisted.clone());
        if let Err(error) = self.save_manifest(&manifest) {
            if !destination_existed {
                let _ = fs::remove_file(&destination);
            }
            return Err(error);
        }
        Ok((persisted, true))
    }

    pub fn get(&self, session_id: &str) -> CaptureResult<PinnedImageSessionState> {
        let manifest = self.load_manifest()?;
        let session = manifest
            .sessions
            .into_iter()
            .find(|session| session.session_id == session_id)
            .ok_or_else(|| pin_session_not_found(session_id))?;
        verify_pinned_asset(&session.asset)?;
        Ok(session)
    }

    pub fn list(&self, include_closed: bool) -> CaptureResult<Vec<PinnedImageSessionState>> {
        let manifest = self.load_manifest()?;
        let mut sessions = manifest
            .sessions
            .into_iter()
            .filter(|session| include_closed || session.status != PinnedImageStatus::Closed)
            .collect::<Vec<_>>();
        for session in &sessions {
            verify_pinned_asset(&session.asset)?;
        }
        sessions.sort_by_key(|session| (session.layer, session.created_at_unix_ms));
        Ok(sessions)
    }

    pub fn update(
        &self,
        session_id: &str,
        update: PinnedImageUpdate,
    ) -> CaptureResult<(PinnedImageSessionState, bool)> {
        if update.x.is_some() != update.y.is_some() {
            return Err(CaptureError::invalid(
                "invalid_arguments",
                "pinned x and y must be provided together",
            ));
        }
        if update.width.is_some() != update.height.is_some() {
            return Err(CaptureError::invalid(
                "invalid_arguments",
                "pinned width and height must be provided together",
            ));
        }
        if update.x.is_none()
            && update.y.is_none()
            && update.width.is_none()
            && update.height.is_none()
            && update.opacity.is_none()
            && update.layer.is_none()
        {
            return Err(CaptureError::invalid(
                "invalid_arguments",
                "pin.session update requires at least one mutable field",
            ));
        }
        let _lock = self.acquire_lock()?;
        let mut manifest = self.load_manifest()?;
        let session_index = manifest
            .sessions
            .iter()
            .position(|session| session.session_id == session_id)
            .ok_or_else(|| pin_session_not_found(session_id))?;
        if manifest.sessions[session_index].status != PinnedImageStatus::Open {
            return Err(CaptureError::new(
                CaptureErrorKind::Conflict,
                "invalid_operation_state",
                "closed pinned-image session cannot be updated",
            ));
        }
        let previous = manifest.sessions[session_index].clone();
        {
            let session = &mut manifest.sessions[session_index];
            if let (Some(x), Some(y)) = (update.x, update.y) {
                session.move_to(x, y)?;
            }
            if let (Some(width), Some(height)) = (update.width, update.height) {
                session.resize(width, height)?;
            }
            if let Some(opacity) = update.opacity {
                session.set_opacity(opacity)?;
            }
            if let Some(layer) = update.layer {
                session.set_layer(layer);
            }
        }
        let changed = manifest.sessions[session_index] != previous;
        if changed {
            self.save_manifest(&manifest)?;
        }
        Ok((manifest.sessions[session_index].clone(), changed))
    }

    pub fn close(
        &self,
        session_id: &str,
        closed_at_unix_ms: u64,
    ) -> CaptureResult<(PinnedImageSessionState, bool)> {
        let _lock = self.acquire_lock()?;
        let mut manifest = self.load_manifest()?;
        let session_index = manifest
            .sessions
            .iter()
            .position(|session| session.session_id == session_id)
            .ok_or_else(|| pin_session_not_found(session_id))?;
        let changed = manifest.sessions[session_index].status != PinnedImageStatus::Closed;
        if changed {
            manifest.sessions[session_index].close(closed_at_unix_ms);
            self.save_manifest(&manifest)?;
        }
        Ok((manifest.sessions[session_index].clone(), changed))
    }

    pub fn restore(&self, session_id: &str) -> CaptureResult<(PinnedImageSessionState, bool)> {
        let _lock = self.acquire_lock()?;
        let mut manifest = self.load_manifest()?;
        let session_index = manifest
            .sessions
            .iter()
            .position(|session| session.session_id == session_id)
            .ok_or_else(|| pin_session_not_found(session_id))?;
        verify_pinned_asset(&manifest.sessions[session_index].asset)?;
        let changed = manifest.sessions[session_index].status != PinnedImageStatus::Open;
        if changed {
            manifest.sessions[session_index].restore()?;
            self.save_manifest(&manifest)?;
        }
        Ok((manifest.sessions[session_index].clone(), changed))
    }
}

pub fn default_pinned_state_root() -> PathBuf {
    std::env::var_os("KITE_CAPTURE_PIN_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::data_local_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("Kite")
                .join("capture-pins")
        })
}

fn verify_pinned_asset(asset: &CaptureAsset) -> CaptureResult<()> {
    asset.validate()?;
    let path = asset.path();
    let actual = CaptureAsset::from_path(
        &path,
        asset.source.clone(),
        asset.scale_factor,
        Some(asset.captured_at_unix_ms),
    )
    .map_err(|error| {
        if error.kind == CaptureErrorKind::NotFound {
            CaptureError::new(
                CaptureErrorKind::NotFound,
                "pin_asset_missing",
                format!("pinned-image asset is missing: {}", path.display()),
            )
        } else {
            CaptureError::new(
                CaptureErrorKind::Conflict,
                "pin_asset_mismatch",
                format!("pinned-image asset is no longer readable as its stored format: {error}"),
            )
        }
    })?;
    if actual.width != asset.width
        || actual.height != asset.height
        || actual.format != asset.format
        || actual.byte_len != asset.byte_len
        || actual.content_sha256 != asset.content_sha256
    {
        return Err(CaptureError::new(
            CaptureErrorKind::Conflict,
            "pin_asset_mismatch",
            "pinned-image asset no longer matches its persisted fingerprint",
        ));
    }
    Ok(())
}

fn pin_session_not_found(session_id: &str) -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::NotFound,
        "pin_session_not_found",
        format!("pinned-image session not found: {session_id}"),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::capture::asset::CaptureSource;

    #[test]
    fn pinned_state_round_trips_and_closes() {
        let root = std::env::temp_dir().join(format!(
            "kite-capture-pinned-{}-{}",
            std::process::id(),
            crate::capture::asset::unix_ms()
        ));
        fs::create_dir_all(&root).expect("temp dir");
        let path = root.join("source.png");
        RgbaImage::from_pixel(40, 20, Rgba([0, 0, 0, 255]))
            .save(&path)
            .expect("fixture");
        let asset =
            CaptureAsset::from_path(&path, CaptureSource::file(), 2.0, Some(100)).expect("asset");
        let mut session =
            PinnedImageSessionState::new("pin-1", asset, None, 100).expect("pinned session");
        assert_eq!((session.width, session.height), (20.0, 10.0));
        session.resize(30.0, 15.0).expect("resize");
        session.set_opacity(0.7).expect("opacity");
        session.set_layer(4);
        session.close(200);
        let json = serde_json::to_string(&session).expect("serialize");
        let mut restored: PinnedImageSessionState =
            serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored.status, PinnedImageStatus::Closed);
        restored.restore().expect("restore");
        assert_eq!(restored.status, PinnedImageStatus::Open);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pinned_store_persists_sessions_and_verifies_asset_fingerprints() {
        let root = std::env::temp_dir().join(format!(
            "kite-capture-pin-store-{}-{}",
            std::process::id(),
            crate::capture::asset::unix_ms()
        ));
        let source_root = root.join("source");
        let state_root = root.join("state");
        fs::create_dir_all(&source_root).expect("source directory");
        let path = source_root.join("source.png");
        RgbaImage::from_pixel(40, 20, Rgba([12, 34, 56, 255]))
            .save(&path)
            .expect("fixture");
        let asset =
            CaptureAsset::from_path(&path, CaptureSource::file(), 2.0, Some(100)).expect("asset");
        let session = PinnedImageSessionState::new("pin-persisted", asset.clone(), None, 100)
            .expect("session");

        let store = PinnedImageStore::new(state_root.clone());
        let (created, changed) = store.create(session.clone()).expect("create pin");
        assert!(changed);
        assert_ne!(created.asset.temp_path, asset.temp_path);
        fs::remove_file(&path).expect("remove original temporary asset");
        let (replayed, changed) = store.create(session).expect("create replay");
        assert!(!changed);
        assert_eq!(replayed, created);

        let reopened = PinnedImageStore::new(state_root.clone());
        assert_eq!(
            reopened.get("pin-persisted").expect("reopened pin"),
            created
        );
        let (moved, changed) = reopened
            .update(
                "pin-persisted",
                PinnedImageUpdate {
                    x: Some(25.0),
                    y: Some(40.0),
                    width: Some(50.0),
                    height: Some(25.0),
                    opacity: Some(0.6),
                    layer: Some(3),
                },
            )
            .expect("update pin");
        assert!(changed);
        assert_eq!(
            (moved.x, moved.y, moved.width, moved.height),
            (25.0, 40.0, 50.0, 25.0)
        );

        let (closed, changed) = reopened.close("pin-persisted", 200).expect("close pin");
        assert!(changed);
        assert_eq!(closed.status, PinnedImageStatus::Closed);
        let (closed_again, changed) = reopened.close("pin-persisted", 201).expect("close replay");
        assert!(!changed);
        assert_eq!(closed_again.status, PinnedImageStatus::Closed);

        let (restored, changed) = reopened.restore("pin-persisted").expect("restore pin");
        assert!(changed);
        assert_eq!(restored.status, PinnedImageStatus::Open);
        let (_, changed) = reopened.restore("pin-persisted").expect("restore replay");
        assert!(!changed);

        RgbaImage::from_pixel(40, 20, Rgba([0, 0, 0, 255]))
            .save(&closed.asset.temp_path)
            .expect("tamper pin asset");
        let error = reopened
            .get("pin-persisted")
            .expect_err("tampered pin must fail");
        assert_eq!(error.kind, CaptureErrorKind::Conflict);
        assert_eq!(error.code, "pin_asset_mismatch");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pinned_store_serializes_concurrent_writes_and_repairs_corrupt_assets() {
        let root = std::env::temp_dir().join(format!(
            "kite-capture-pin-concurrent-{}-{}",
            std::process::id(),
            crate::capture::asset::unix_ms()
        ));
        let source_root = root.join("source");
        let state_root = root.join("state");
        fs::create_dir_all(&source_root).expect("source directory");
        let path = source_root.join("source.png");
        RgbaImage::from_pixel(20, 10, Rgba([3, 4, 5, 255]))
            .save(&path)
            .expect("fixture");
        let asset =
            CaptureAsset::from_path(&path, CaptureSource::file(), 1.0, Some(100)).expect("asset");
        let store = PinnedImageStore::new(state_root.clone());
        let mut joins = Vec::new();
        for session_id in ["pin-concurrent-a", "pin-concurrent-b"] {
            let store = store.clone();
            let asset = asset.clone();
            joins.push(std::thread::spawn(move || {
                let session =
                    PinnedImageSessionState::new(session_id, asset, None, 100).expect("session");
                store.create(session)
            }));
        }
        for join in joins {
            join.join().expect("pin writer thread").expect("create pin");
        }
        assert_eq!(
            store.list(true).expect("list pins").len(),
            2,
            "concurrent writers must not lose manifest entries"
        );

        let persisted = store.get("pin-concurrent-a").expect("persisted pin");
        fs::write(&persisted.asset.temp_path, b"corrupt").expect("corrupt shared asset");
        let replacement = PinnedImageSessionState::new("pin-concurrent-c", asset, None, 101)
            .expect("replacement");
        store
            .create(replacement)
            .expect("repair corrupt content-addressed asset");
        store
            .get("pin-concurrent-a")
            .expect("existing session must see repaired asset");
        let _ = fs::remove_dir_all(root);
    }
}
