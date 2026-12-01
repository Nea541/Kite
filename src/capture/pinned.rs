use serde::{Deserialize, Serialize};

use super::annotation::AnnotationDocument;
use super::asset::CaptureAsset;
use super::model::{CaptureError, CaptureResult};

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
}
