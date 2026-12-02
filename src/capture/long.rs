//! UI-independent long-capture operation state and image stitching.
//!
//! Platform shells only supply ordered frames. This module owns overlap
//! detection, duplicate handling, breakpoints, persistence, cancellation,
//! progress, recovery, and the final stitched asset.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use atomicwrites::{AllowOverwrite, AtomicFile};
use image::{ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::asset::{
    CaptureSource, CaptureSourceKind, MAX_CAPTURE_DECODE_BYTES, MAX_CAPTURE_EDGE,
    load_capture_rgba, normalized_path, unix_ms,
};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};
use super::source::CaptureRect;
use super::temp::{create_unique_file, default_capture_temp_root, persist_temp_image};

const OPERATION_SCHEMA_VERSION: u32 = 1;
static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LongCaptureDirection {
    #[default]
    Vertical,
    Horizontal,
}

impl LongCaptureDirection {
    pub fn parse(value: &str) -> CaptureResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "vertical" => Ok(Self::Vertical),
            "horizontal" => Ok(Self::Horizontal),
            _ => Err(CaptureError::invalid(
                "invalid_capture_direction",
                "direction must be vertical or horizontal",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LongCaptureMode {
    #[default]
    Manual,
    Automatic,
}

impl LongCaptureMode {
    pub fn parse(value: &str) -> CaptureResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "manual" => Ok(Self::Manual),
            "automatic" => Ok(Self::Automatic),
            _ => Err(CaptureError::invalid(
                "invalid_capture_mode",
                "mode must be manual or automatic",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LongCaptureStatus {
    #[default]
    Running,
    Paused,
    Finished,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LongCaptureBreakpointPolicy {
    #[default]
    Append,
    Fail,
}

impl LongCaptureBreakpointPolicy {
    pub fn parse(value: &str) -> CaptureResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "append" => Ok(Self::Append),
            "fail" => Ok(Self::Fail),
            _ => Err(CaptureError::invalid(
                "invalid_breakpoint_policy",
                "breakpointPolicy must be append or fail",
            )),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LongCaptureOptions {
    pub direction: LongCaptureDirection,
    pub mode: LongCaptureMode,
    pub frame_interval_ms: u64,
    pub scroll_amount: u32,
    pub max_frames: u32,
    pub min_overlap_pixels: u32,
    pub fixed_leading_pixels: u32,
    pub fixed_trailing_pixels: u32,
    pub breakpoint_policy: LongCaptureBreakpointPolicy,
    pub stop_after_duplicate_frames: u32,
    pub include_cursor: bool,
}

impl Default for LongCaptureOptions {
    fn default() -> Self {
        Self {
            direction: LongCaptureDirection::Vertical,
            mode: LongCaptureMode::Manual,
            frame_interval_ms: 500,
            scroll_amount: 3,
            max_frames: 200,
            min_overlap_pixels: 8,
            fixed_leading_pixels: 0,
            fixed_trailing_pixels: 0,
            breakpoint_policy: LongCaptureBreakpointPolicy::Append,
            stop_after_duplicate_frames: 2,
            include_cursor: false,
        }
    }
}

impl LongCaptureOptions {
    pub fn validate(&self) -> CaptureResult<()> {
        if self.frame_interval_ms == 0 || self.frame_interval_ms > 60_000 {
            return Err(CaptureError::invalid(
                "invalid_frame_interval",
                "frameIntervalMs must be between 1 and 60000",
            ));
        }
        if !(1..=100).contains(&self.scroll_amount) {
            return Err(CaptureError::invalid(
                "invalid_scroll_amount",
                "scrollAmount must be between 1 and 100",
            ));
        }
        if !(2..=10_000).contains(&self.max_frames) {
            return Err(CaptureError::invalid(
                "invalid_max_frames",
                "maxFrames must be between 2 and 10000",
            ));
        }
        if self.min_overlap_pixels == 0 || self.min_overlap_pixels > MAX_CAPTURE_EDGE {
            return Err(CaptureError::invalid(
                "invalid_min_overlap",
                "minOverlapPixels must be greater than zero",
            ));
        }
        if self.fixed_leading_pixels > MAX_CAPTURE_EDGE
            || self.fixed_trailing_pixels > MAX_CAPTURE_EDGE
        {
            return Err(CaptureError::invalid(
                "invalid_fixed_capture_pixels",
                "fixed leading/trailing pixels exceed the supported image limit",
            ));
        }
        if self.stop_after_duplicate_frames == 0 || self.stop_after_duplicate_frames > 100 {
            return Err(CaptureError::invalid(
                "invalid_duplicate_stop",
                "stopAfterDuplicateFrames must be between 1 and 100",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongCaptureFixtureFrame {
    pub path: String,
    #[serde(default)]
    pub captured_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub scale_factor: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LongCaptureFixture {
    pub frames: Vec<LongCaptureFixtureFrame>,
    pub fail_at_frame: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongCaptureProgress {
    pub captured_frames: u32,
    pub unique_frames: u32,
    pub duplicate_frames: u32,
    pub breakpoint_count: u32,
    pub captured_pixels: u64,
    pub estimated_width: u32,
    pub estimated_height: u32,
    pub percent: Option<f64>,
    pub at_end: bool,
    pub message: String,
    pub updated_at_unix_ms: u64,
}

impl LongCaptureProgress {
    fn initial() -> Self {
        Self {
            captured_frames: 0,
            unique_frames: 0,
            duplicate_frames: 0,
            breakpoint_count: 0,
            captured_pixels: 0,
            estimated_width: 0,
            estimated_height: 0,
            percent: Some(0.0),
            at_end: false,
            message: "waiting_for_frames".to_string(),
            updated_at_unix_ms: unix_ms(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongCaptureFrame {
    pub index: u32,
    pub captured_at_unix_ms: u64,
    pub source_path: String,
    pub asset_path: String,
    pub scale_factor: f64,
    pub width: u32,
    pub height: u32,
    pub content_start: u32,
    pub content_length: u32,
    pub content_sha256: String,
    pub overlap_pixels: u32,
    pub duplicate: bool,
    pub accepted: bool,
    pub breakpoint: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongCaptureBreakpoint {
    pub frame_index: u32,
    pub reason: String,
    pub overlap_pixels: u32,
    pub minimum_overlap_pixels: u32,
    pub recovery: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongCaptureFailure {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub recovery: String,
    pub frame_index: Option<u32>,
    pub occurred_at_unix_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongCaptureOperation {
    pub schema_version: u32,
    pub operation_id: String,
    #[serde(rename = "state")]
    pub status: LongCaptureStatus,
    pub direction: LongCaptureDirection,
    pub mode: LongCaptureMode,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub region: Option<CaptureRect>,
    pub options: LongCaptureOptions,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
    pub progress: LongCaptureProgress,
    pub cancellable: bool,
    pub recovery_point: String,
    #[serde(default)]
    pub asset: Option<super::asset::CaptureAsset>,
    #[serde(default)]
    pub frames: Vec<LongCaptureFrame>,
    #[serde(default)]
    pub breakpoints: Vec<LongCaptureBreakpoint>,
    #[serde(default)]
    pub failure: Option<LongCaptureFailure>,
    #[serde(default)]
    pub duplicate_streak: u32,
    #[serde(default)]
    pub total_expected_frames: Option<u32>,
    pub changed: bool,
}

impl LongCaptureOperation {
    pub fn is_active(&self) -> bool {
        matches!(
            self.status,
            LongCaptureStatus::Running | LongCaptureStatus::Paused
        )
    }

    pub fn next_frame_index(&self) -> u32 {
        self.frames.len().saturating_add(1) as u32
    }

    fn refresh_progress(&mut self, message: impl Into<String>) {
        self.updated_at_unix_ms = unix_ms();
        self.progress.captured_frames = self.frames.len() as u32;
        self.progress.unique_frames =
            self.frames.iter().filter(|frame| frame.accepted).count() as u32;
        self.progress.duplicate_frames =
            self.frames.iter().filter(|frame| frame.duplicate).count() as u32;
        self.progress.breakpoint_count = self.breakpoints.len() as u32;
        let (width, height) = estimated_output_dimensions(self);
        self.progress.estimated_width = width;
        self.progress.estimated_height = height;
        self.progress.captured_pixels = u64::from(width).saturating_mul(u64::from(height));
        self.progress.percent = match self.total_expected_frames {
            Some(total) if total > 0 => {
                Some((self.frames.len() as f64 / f64::from(total)).clamp(0.0, 1.0))
            }
            _ if self.status == LongCaptureStatus::Finished => Some(1.0),
            _ => None,
        };
        self.progress.updated_at_unix_ms = self.updated_at_unix_ms;
        self.progress.message = message.into();
    }

    fn max_frames_reached(&self) -> bool {
        self.frames.len() >= self.options.max_frames as usize
    }
}

#[derive(Clone, Debug, Default)]
pub struct LongCaptureStartInput {
    pub operation_id: Option<String>,
    pub source_id: Option<String>,
    pub region: Option<CaptureRect>,
    pub options: LongCaptureOptions,
    pub fixture: Option<LongCaptureFixture>,
}

pub struct LongCaptureEngine {
    root: PathBuf,
}

impl Default for LongCaptureEngine {
    fn default() -> Self {
        Self::new(default_long_capture_state_root())
    }
}

impl LongCaptureEngine {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn start(&self, input: LongCaptureStartInput) -> CaptureResult<LongCaptureOperation> {
        input.options.validate()?;
        fs::create_dir_all(&self.root)?;
        let operation_id = match input.operation_id {
            Some(operation_id) => validate_operation_id(&operation_id)?,
            None => new_operation_id(),
        };
        let path = self.operation_path(&operation_id);
        if path.exists() {
            let mut operation = self.load(&operation_id)?;
            if operation.status == LongCaptureStatus::Finished {
                return Err(CaptureError::new(
                    CaptureErrorKind::Conflict,
                    "invalid_operation_state",
                    "capture.long operation is already finished",
                )
                .with_recovery("Start a new long-capture operation."));
            }
            if operation.direction != input.options.direction
                || operation.mode != input.options.mode
            {
                return Err(CaptureError::new(
                    CaptureErrorKind::Conflict,
                    "long_capture_options_mismatch",
                    "resumed long-capture operation must keep its direction and mode",
                ));
            }
            let _ = fs::remove_file(self.cancel_marker_path(&operation_id));
            operation.status = LongCaptureStatus::Running;
            operation.failure = None;
            operation.changed = true;
            operation.refresh_progress("running");
            self.save(&operation)?;
            return Ok(operation);
        }

        let now = unix_ms();
        let mut progress = LongCaptureProgress::initial();
        progress.message = "running".to_string();
        let operation = LongCaptureOperation {
            schema_version: OPERATION_SCHEMA_VERSION,
            operation_id: operation_id.clone(),
            status: LongCaptureStatus::Running,
            direction: input.options.direction,
            mode: input.options.mode,
            source_id: input.source_id,
            region: input.region,
            options: input.options,
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
            progress,
            cancellable: true,
            recovery_point: normalized_path(&path),
            asset: None,
            frames: Vec::new(),
            breakpoints: Vec::new(),
            failure: None,
            duplicate_streak: 0,
            total_expected_frames: None,
            changed: true,
        };
        fs::create_dir_all(self.frames_directory(&operation_id))?;
        self.save(&operation)?;
        Ok(operation)
    }

    pub fn status(&self, operation_id: &str) -> CaptureResult<LongCaptureOperation> {
        let mut operation = self.load(operation_id)?;
        operation.changed = false;
        Ok(operation)
    }

    pub fn ingest_fixture_frames(
        &self,
        operation_id: &str,
        fixture: &LongCaptureFixture,
        deadline_unix_ms: Option<u64>,
    ) -> CaptureResult<LongCaptureOperation> {
        if fixture.frames.is_empty() {
            return self.status(operation_id);
        }
        let mut operation = self.load(operation_id)?;
        if !operation.is_active() {
            return Ok(operation);
        }
        operation.total_expected_frames =
            Some(operation.frames.len().saturating_add(fixture.frames.len()) as u32);
        operation.refresh_progress("capturing");
        self.save(&operation)?;

        for fixture_frame in &fixture.frames {
            let mut operation = self.load(operation_id)?;
            if !operation.is_active() {
                return Ok(operation);
            }
            if self.cancel_marker_path(operation_id).exists() {
                return self.mark_cancelled(operation);
            }
            let frame_index = operation.next_frame_index();
            if deadline_expired(deadline_unix_ms) {
                let error = CaptureError::new(
                    CaptureErrorKind::Timeout,
                    "timeout",
                    "long-capture deadline expired while ingesting frames",
                )
                .retryable(true)
                .with_recovery("Resume the same operationId with a later deadline.");
                return self.mark_failed(operation, error, Some(frame_index));
            }
            if fixture.fail_at_frame == Some(frame_index) {
                let error = CaptureError::new(
                    CaptureErrorKind::External,
                    "fixture_capture_failed",
                    format!("fixture capture failure injected at frame {frame_index}"),
                )
                .retryable(true)
                .with_recovery("Resume the operation to provide the next frame.");
                return self.mark_failed(operation, error, Some(frame_index));
            }
            let captured_at = fixture_frame.captured_at_unix_ms.unwrap_or_else(unix_ms);
            match self.ingest_frame(
                &mut operation,
                Path::new(&fixture_frame.path),
                fixture_frame.scale_factor.unwrap_or(1.0),
                captured_at,
            ) {
                Ok(()) => {
                    operation.changed = true;
                    operation.refresh_progress(if operation.status == LongCaptureStatus::Paused {
                        "at_end"
                    } else {
                        "capturing"
                    });
                    self.save(&operation)?;
                }
                Err(error) => return self.mark_failed(operation, error, Some(frame_index)),
            }
        }
        self.status(operation_id)
    }

    pub fn ingest_asset(
        &self,
        operation_id: &str,
        asset_path: &Path,
        scale_factor: f64,
        captured_at_unix_ms: u64,
    ) -> CaptureResult<LongCaptureOperation> {
        let mut operation = self.load(operation_id)?;
        if !operation.is_active() {
            return Ok(operation);
        }
        if self.cancel_marker_path(operation_id).exists() {
            return self.mark_cancelled(operation);
        }
        if operation.max_frames_reached() {
            operation.status = LongCaptureStatus::Paused;
            operation.progress.at_end = true;
            operation.changed = true;
            operation.refresh_progress("max_frames_reached");
            self.save(&operation)?;
            return Ok(operation);
        }
        let frame_index = operation.next_frame_index();
        match self.ingest_frame(
            &mut operation,
            asset_path,
            scale_factor,
            captured_at_unix_ms,
        ) {
            Ok(()) => {
                operation.changed = true;
                operation.refresh_progress(if operation.status == LongCaptureStatus::Paused {
                    "at_end"
                } else {
                    "capturing"
                });
                self.save(&operation)?;
                Ok(operation)
            }
            Err(error) => self.mark_failed(operation, error, Some(frame_index)),
        }
    }

    pub fn finish(&self, operation_id: &str) -> CaptureResult<LongCaptureOperation> {
        let mut operation = self.load(operation_id)?;
        if operation.status == LongCaptureStatus::Finished {
            operation.changed = false;
            return Ok(operation);
        }
        if operation.status == LongCaptureStatus::Cancelled {
            operation.changed = false;
            return Ok(operation);
        }
        if operation.status == LongCaptureStatus::Failed {
            return Err(CaptureError::new(
                CaptureErrorKind::Conflict,
                "invalid_operation_state",
                "failed long-capture operation must be resumed before it can be finished",
            )
            .with_recovery("Call action=start with the same operationId to retry."));
        }
        let asset = match stitch_operation(&operation) {
            Ok(asset) => asset,
            Err(error) => return self.mark_failed(operation, error, None),
        };
        operation.asset = Some(asset);
        operation.status = LongCaptureStatus::Finished;
        operation.failure = None;
        operation.changed = true;
        operation.refresh_progress("finished");
        operation.progress.percent = Some(1.0);
        self.save(&operation)?;
        Ok(operation)
    }

    pub fn cancel(&self, operation_id: &str) -> CaptureResult<LongCaptureOperation> {
        let mut operation = self.load(operation_id)?;
        if matches!(
            operation.status,
            LongCaptureStatus::Finished | LongCaptureStatus::Cancelled
        ) {
            operation.changed = false;
            return Ok(operation);
        }
        fs::write(self.cancel_marker_path(operation_id), unix_ms().to_string())?;
        self.mark_cancelled(operation)
    }

    pub fn mark_platform_failure(
        &self,
        operation_id: &str,
        error: CaptureError,
    ) -> CaptureResult<LongCaptureOperation> {
        let operation = self.load(operation_id)?;
        if !operation.is_active() {
            return Ok(operation);
        }
        self.mark_failed(operation, error, None)
    }

    fn ingest_frame(
        &self,
        operation: &mut LongCaptureOperation,
        input_path: &Path,
        scale_factor: f64,
        captured_at_unix_ms: u64,
    ) -> CaptureResult<()> {
        if !scale_factor.is_finite() || scale_factor <= 0.0 {
            return Err(CaptureError::invalid(
                "invalid_scale_factor",
                "frame scale factor must be greater than zero",
            ));
        }
        if operation.max_frames_reached() {
            operation.status = LongCaptureStatus::Paused;
            operation.progress.at_end = true;
            return Ok(());
        }
        let image = load_capture_rgba(input_path)?;
        let frame_index = operation.next_frame_index();
        let (content_start, content_length) = content_bounds(
            operation.direction,
            image.width(),
            image.height(),
            operation.options.fixed_leading_pixels,
            operation.options.fixed_trailing_pixels,
        )?;
        let content = content_image(&image, operation.direction, content_start, content_length);
        let content_sha256 = format!("{:x}", Sha256::digest(content.as_raw()));
        let previous = operation
            .frames
            .iter()
            .rev()
            .find(|frame| frame.accepted)
            .cloned();

        let (duplicate, overlap_pixels, breakpoint) = if let Some(previous) = previous {
            ensure_compatible_frame(operation.direction, &image, &previous)?;
            let previous_image = load_capture_rgba(Path::new(&previous.asset_path))?;
            let previous_content = content_image(
                &previous_image,
                operation.direction,
                previous.content_start,
                previous.content_length,
            );
            if content_sha256 == previous.content_sha256 {
                (true, content_length, false)
            } else {
                let overlap = find_overlap(operation.direction, &previous_content, &content);
                if overlap == content_length {
                    (true, overlap, false)
                } else {
                    let breakpoint = overlap < operation.options.min_overlap_pixels;
                    (false, overlap, breakpoint)
                }
            }
        } else {
            (false, 0, false)
        };

        let fail_on_breakpoint =
            breakpoint && operation.options.breakpoint_policy == LongCaptureBreakpointPolicy::Fail;
        let accepted = !duplicate && !fail_on_breakpoint;
        let bytes = fs::read(input_path)?;
        let staged = create_unique_file(
            &self.frames_directory(&operation.operation_id),
            &format!(
                "frame-{frame_index}-{}",
                &content_sha256[..content_sha256.len().min(12)]
            ),
            "png",
            &bytes,
        )?;
        operation.frames.push(LongCaptureFrame {
            index: frame_index,
            captured_at_unix_ms,
            source_path: normalized_path(input_path),
            asset_path: normalized_path(&staged),
            scale_factor,
            width: image.width(),
            height: image.height(),
            content_start,
            content_length,
            content_sha256,
            overlap_pixels,
            duplicate,
            accepted,
            breakpoint,
        });
        if duplicate {
            operation.duplicate_streak = operation.duplicate_streak.saturating_add(1);
        } else {
            operation.duplicate_streak = 0;
        }
        if breakpoint {
            operation.breakpoints.push(LongCaptureBreakpoint {
                frame_index,
                reason: "no_reliable_overlap".to_string(),
                overlap_pixels,
                minimum_overlap_pixels: operation.options.min_overlap_pixels,
                recovery: "Recapture this frame or crop the recorded breakpoint before export."
                    .to_string(),
            });
        }
        if operation.duplicate_streak >= operation.options.stop_after_duplicate_frames {
            operation.status = LongCaptureStatus::Paused;
            operation.progress.at_end = true;
        }
        estimate_and_validate_dimensions(operation, &image)?;
        if fail_on_breakpoint {
            return Err(CaptureError::new(
                CaptureErrorKind::Conflict,
                "long_capture_breakpoint",
                format!(
                    "frame {frame_index} has only {overlap_pixels}px overlap; {}px required",
                    operation.options.min_overlap_pixels
                ),
            )
            .with_recovery("Recapture the scrolling page or use breakpointPolicy=append.")
            .with_details(serde_json::json!({
                "operationId": operation.operation_id,
                "frameIndex": frame_index,
                "overlapPixels": overlap_pixels,
                "minimumOverlapPixels": operation.options.min_overlap_pixels,
            })));
        }
        Ok(())
    }

    fn mark_failed(
        &self,
        mut operation: LongCaptureOperation,
        error: CaptureError,
        frame_index: Option<u32>,
    ) -> CaptureResult<LongCaptureOperation> {
        let recovery = error.recovery.clone().unwrap_or_else(|| {
            "Resume the same operationId or inspect retained frames.".to_string()
        });
        operation.failure = Some(LongCaptureFailure {
            code: error.code.clone(),
            message: error.message.clone(),
            retryable: error.retryable,
            recovery,
            frame_index,
            occurred_at_unix_ms: unix_ms(),
        });
        operation.status = LongCaptureStatus::Failed;
        operation.changed = true;
        operation.progress.at_end = false;
        if operation.asset.is_none() {
            operation.asset = stitch_operation(&operation).ok();
        }
        operation.refresh_progress("failed");
        self.save(&operation)?;
        Ok(operation)
    }

    fn mark_cancelled(
        &self,
        mut operation: LongCaptureOperation,
    ) -> CaptureResult<LongCaptureOperation> {
        if operation.asset.is_none() {
            operation.asset = stitch_operation(&operation).ok();
        }
        operation.status = LongCaptureStatus::Cancelled;
        operation.failure = None;
        operation.changed = true;
        operation.progress.at_end = false;
        operation.refresh_progress("cancelled");
        self.save(&operation)?;
        Ok(operation)
    }

    fn load(&self, operation_id: &str) -> CaptureResult<LongCaptureOperation> {
        let operation_id = validate_operation_id(operation_id)?;
        let path = self.operation_path(&operation_id);
        let bytes = fs::read(&path).map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::NotFound,
                "long_operation_not_found",
                format!("long-capture operation {operation_id} is not available: {error}"),
            )
            .with_recovery("Check operationId or start a new long-capture operation.")
        })?;
        let operation: LongCaptureOperation = serde_json::from_slice(&bytes)?;
        if operation.schema_version != OPERATION_SCHEMA_VERSION {
            return Err(CaptureError::invalid(
                "unsupported_schema_version",
                format!(
                    "unsupported long-capture operation schema {}",
                    operation.schema_version
                ),
            ));
        }
        Ok(operation)
    }

    fn save(&self, operation: &LongCaptureOperation) -> CaptureResult<()> {
        fs::create_dir_all(&self.root)?;
        let path = self.operation_path(&operation.operation_id);
        let bytes = serde_json::to_vec_pretty(operation)?;
        AtomicFile::new(path, AllowOverwrite)
            .write(|file| {
                use std::io::Write as _;
                file.write_all(&bytes)
            })
            .map_err(|error| {
                CaptureError::new(
                    CaptureErrorKind::External,
                    "long_operation_persist_failed",
                    format!("cannot persist long-capture operation: {error}"),
                )
                .retryable(true)
            })
    }

    fn operation_path(&self, operation_id: &str) -> PathBuf {
        self.root.join(format!("{operation_id}.json"))
    }

    fn frames_directory(&self, operation_id: &str) -> PathBuf {
        self.root.join(operation_id).join("frames")
    }

    fn cancel_marker_path(&self, operation_id: &str) -> PathBuf {
        self.root.join(operation_id).join("cancelled")
    }
}

pub fn default_long_capture_state_root() -> PathBuf {
    std::env::var_os("KITE_CAPTURE_LONG_STATE_DIR")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| default_capture_temp_root().join("long-operations"))
}

fn new_operation_id() -> String {
    let sequence = NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed);
    format!("long-{}-{}-{}", std::process::id(), unix_ms(), sequence)
}

fn validate_operation_id(operation_id: &str) -> CaptureResult<String> {
    let operation_id = operation_id.trim();
    if operation_id.is_empty()
        || operation_id.len() > 96
        || operation_id == "."
        || operation_id == ".."
        || !operation_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(CaptureError::invalid(
            "invalid_operation_id",
            "operationId must be 1-96 ASCII letters, digits, '.', '-', or '_'",
        ));
    }
    Ok(operation_id.to_string())
}

fn deadline_expired(deadline_unix_ms: Option<u64>) -> bool {
    deadline_unix_ms.is_some_and(|deadline| deadline <= unix_ms())
}

fn content_bounds(
    direction: LongCaptureDirection,
    width: u32,
    height: u32,
    leading: u32,
    trailing: u32,
) -> CaptureResult<(u32, u32)> {
    if width == 0 || height == 0 || width > MAX_CAPTURE_EDGE || height > MAX_CAPTURE_EDGE {
        return Err(CaptureError::invalid(
            "invalid_image_dimensions",
            "long-capture frame dimensions are unsupported",
        ));
    }
    let axis = match direction {
        LongCaptureDirection::Vertical => height,
        LongCaptureDirection::Horizontal => width,
    };
    let fixed = leading.saturating_add(trailing);
    if fixed >= axis {
        return Err(CaptureError::invalid(
            "invalid_fixed_capture_pixels",
            "fixed leading/trailing pixels leave no scrollable capture content",
        ));
    }
    Ok((leading, axis - fixed))
}

fn content_image(
    image: &RgbaImage,
    direction: LongCaptureDirection,
    start: u32,
    length: u32,
) -> RgbaImage {
    match direction {
        LongCaptureDirection::Vertical => {
            image::imageops::crop_imm(image, 0, start, image.width(), length).to_image()
        }
        LongCaptureDirection::Horizontal => {
            image::imageops::crop_imm(image, start, 0, length, image.height()).to_image()
        }
    }
}

fn ensure_compatible_frame(
    direction: LongCaptureDirection,
    image: &RgbaImage,
    previous: &LongCaptureFrame,
) -> CaptureResult<()> {
    let compatible = match direction {
        LongCaptureDirection::Vertical => image.width() == previous.width,
        LongCaptureDirection::Horizontal => image.height() == previous.height,
    };
    if compatible {
        Ok(())
    } else {
        Err(CaptureError::invalid(
            "capture_frame_dimensions_mismatch",
            "long-capture frames must keep a fixed cross-axis size",
        )
        .with_details(serde_json::json!({
            "previousWidth": previous.width,
            "previousHeight": previous.height,
            "width": image.width(),
            "height": image.height(),
        })))
    }
}

fn find_overlap(direction: LongCaptureDirection, previous: &RgbaImage, current: &RgbaImage) -> u32 {
    let previous_hashes = line_hashes(direction, previous);
    let current_hashes = line_hashes(direction, current);
    if previous_hashes.is_empty() || current_hashes.is_empty() {
        return 0;
    }
    let prefix = prefix_function(&current_hashes);
    let mut matched = 0usize;
    for hash in previous_hashes.iter().copied() {
        while matched > 0 && current_hashes[matched] != hash {
            matched = prefix[matched - 1];
        }
        if current_hashes[matched] == hash {
            matched += 1;
            if matched == current_hashes.len() {
                break;
            }
        }
    }
    while matched > 0 && !exact_overlap(direction, previous, current, matched as u32) {
        matched = prefix[matched.saturating_sub(1)];
    }
    matched as u32
}

fn prefix_function(values: &[u64]) -> Vec<usize> {
    let mut prefix = vec![0usize; values.len()];
    for index in 1..values.len() {
        let mut matched = prefix[index - 1];
        while matched > 0 && values[index] != values[matched] {
            matched = prefix[matched - 1];
        }
        if values[index] == values[matched] {
            matched += 1;
        }
        prefix[index] = matched;
    }
    prefix
}

fn line_hashes(direction: LongCaptureDirection, image: &RgbaImage) -> Vec<u64> {
    match direction {
        LongCaptureDirection::Vertical => (0..image.height())
            .map(|y| hash_bytes(row_bytes(image, y)))
            .collect(),
        LongCaptureDirection::Horizontal => (0..image.width())
            .map(|x| hash_bytes(&column_bytes(image, x)))
            .collect(),
    }
}

fn row_bytes(image: &RgbaImage, y: u32) -> &[u8] {
    let start = y as usize * image.width() as usize * 4;
    let end = start + image.width() as usize * 4;
    &image.as_raw()[start..end]
}

fn column_bytes(image: &RgbaImage, x: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(image.height() as usize * 4);
    for y in 0..image.height() {
        let pixel = image.get_pixel(x, y).0;
        bytes.extend_from_slice(&pixel);
    }
    bytes
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn exact_overlap(
    direction: LongCaptureDirection,
    previous: &RgbaImage,
    current: &RgbaImage,
    overlap: u32,
) -> bool {
    match direction {
        LongCaptureDirection::Vertical => {
            let start = previous.height().saturating_sub(overlap);
            (0..overlap)
                .all(|offset| row_bytes(previous, start + offset) == row_bytes(current, offset))
        }
        LongCaptureDirection::Horizontal => {
            let start = previous.width().saturating_sub(overlap);
            (0..overlap).all(|offset| {
                column_bytes(previous, start + offset) == column_bytes(current, offset)
            })
        }
    }
}

fn estimated_output_dimensions(operation: &LongCaptureOperation) -> (u32, u32) {
    let accepted = operation
        .frames
        .iter()
        .filter(|frame| frame.accepted)
        .collect::<Vec<_>>();
    let Some(first) = accepted.first() else {
        return (0, 0);
    };
    let axis = first.content_start
        + accepted
            .iter()
            .skip(1)
            .map(|frame| frame.content_length.saturating_sub(frame.overlap_pixels))
            .fold(first.content_length, u32::saturating_add)
        + operation
            .options
            .fixed_trailing_pixels
            .min(match operation.direction {
                LongCaptureDirection::Vertical => first.height,
                LongCaptureDirection::Horizontal => first.width,
            });
    match operation.direction {
        LongCaptureDirection::Vertical => (first.width, axis),
        LongCaptureDirection::Horizontal => (axis, first.height),
    }
}

fn estimate_and_validate_dimensions(
    operation: &LongCaptureOperation,
    image: &RgbaImage,
) -> CaptureResult<()> {
    let (width, height) = estimated_output_dimensions(operation);
    if width == 0 || height == 0 || width > MAX_CAPTURE_EDGE || height > MAX_CAPTURE_EDGE {
        return Err(CaptureError::invalid(
            "long_capture_too_large",
            format!(
                "stitched long capture would be {width}x{height}; maximum edge is {MAX_CAPTURE_EDGE}"
            ),
        )
        .with_recovery(
            "Reduce the capture region or split the long capture into multiple operations.",
        ));
    }
    let decoded = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    if decoded > MAX_CAPTURE_DECODE_BYTES {
        return Err(CaptureError::invalid(
            "long_capture_decode_budget_exceeded",
            "stitched long capture exceeds the RGBA decode budget",
        ));
    }
    let _ = image;
    Ok(())
}

fn stitch_operation(operation: &LongCaptureOperation) -> CaptureResult<super::asset::CaptureAsset> {
    let accepted = operation
        .frames
        .iter()
        .filter(|frame| frame.accepted)
        .collect::<Vec<_>>();
    let first = accepted.first().ok_or_else(|| {
        CaptureError::new(
            CaptureErrorKind::Conflict,
            "long_capture_has_no_frames",
            "long-capture operation has no accepted frames to stitch",
        )
    })?;
    let first_image = load_capture_rgba(Path::new(&first.asset_path))?;
    let (width, height) = estimated_output_dimensions(operation);
    estimate_and_validate_dimensions(operation, &first_image)?;
    let mut output = RgbaImage::new(width, height);
    let first_length = first.content_start.saturating_add(first.content_length);
    copy_axis_segment(
        &mut output,
        &first_image,
        operation.direction,
        0,
        first_length,
        0,
    )?;
    let mut dest = first_length;

    for frame in accepted.iter().skip(1) {
        let image = load_capture_rgba(Path::new(&frame.asset_path))?;
        let skip = frame.overlap_pixels.min(frame.content_length);
        let source_start = frame.content_start.saturating_add(skip);
        let length = frame.content_length.saturating_sub(skip);
        copy_axis_segment(
            &mut output,
            &image,
            operation.direction,
            source_start,
            length,
            dest,
        )?;
        dest = dest.saturating_add(length);
    }

    let last = accepted.last().expect("accepted long-capture frames");
    let last_image = load_capture_rgba(Path::new(&last.asset_path))?;
    let last_axis = match operation.direction {
        LongCaptureDirection::Vertical => last_image.height(),
        LongCaptureDirection::Horizontal => last_image.width(),
    };
    let trailing_start = last
        .content_start
        .saturating_add(last.content_length)
        .min(last_axis);
    let trailing_length = last_axis.saturating_sub(trailing_start);
    copy_axis_segment(
        &mut output,
        &last_image,
        operation.direction,
        trailing_start,
        trailing_length,
        dest,
    )?;

    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            output.as_raw(),
            output.width(),
            output.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "long_capture_encode_failed",
                format!("cannot encode the stitched long capture: {error}"),
            )
            .retryable(true)
        })?;
    persist_temp_image(
        &bytes,
        "png",
        CaptureSource {
            kind: CaptureSourceKind::Derived,
            id: Some(operation.operation_id.clone()),
            display_name: Some("Long capture".to_string()),
        },
        first.scale_factor,
    )
}

fn copy_axis_segment(
    output: &mut RgbaImage,
    source: &RgbaImage,
    direction: LongCaptureDirection,
    source_start: u32,
    length: u32,
    destination_start: u32,
) -> CaptureResult<()> {
    if length == 0 {
        return Ok(());
    }
    let segment = match direction {
        LongCaptureDirection::Vertical => {
            if source_start.saturating_add(length) > source.height()
                || destination_start.saturating_add(length) > output.height()
            {
                return Err(CaptureError::new(
                    CaptureErrorKind::Internal,
                    "long_capture_stitch_bounds",
                    "vertical stitch segment is outside the output image",
                ));
            }
            image::imageops::crop_imm(source, 0, source_start, source.width(), length).to_image()
        }
        LongCaptureDirection::Horizontal => {
            if source_start.saturating_add(length) > source.width()
                || destination_start.saturating_add(length) > output.width()
            {
                return Err(CaptureError::new(
                    CaptureErrorKind::Internal,
                    "long_capture_stitch_bounds",
                    "horizontal stitch segment is outside the output image",
                ));
            }
            image::imageops::crop_imm(source, source_start, 0, length, source.height()).to_image()
        }
    };
    let (x, y) = match direction {
        LongCaptureDirection::Vertical => (0, destination_start),
        LongCaptureDirection::Horizontal => (destination_start, 0),
    };
    image::imageops::replace(output, &segment, i64::from(x), i64::from(y));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "kite-long-{name}-{}-{}",
                std::process::id(),
                unix_ms()
            ));
            fs::create_dir_all(&path).expect("test root");
            Self(path)
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn vertical_canvas() -> RgbaImage {
        RgbaImage::from_fn(12, 24, |x, y| {
            Rgba([(y * 9) as u8, (x * 17) as u8, 80, 255])
        })
    }

    fn horizontal_canvas() -> RgbaImage {
        RgbaImage::from_fn(24, 12, |x, y| {
            Rgba([(x * 9) as u8, (y * 17) as u8, 90, 255])
        })
    }

    fn crop(path: &Path, image: &RgbaImage, x: u32, y: u32, width: u32, height: u32) -> String {
        let path = path.join(format!("{x}-{y}.png"));
        image::imageops::crop_imm(image, x, y, width, height)
            .to_image()
            .save(&path)
            .expect("save fixture frame");
        path.to_string_lossy().into_owned()
    }

    fn fixture(paths: impl IntoIterator<Item = String>) -> LongCaptureFixture {
        LongCaptureFixture {
            frames: paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| LongCaptureFixtureFrame {
                    path,
                    captured_at_unix_ms: Some(1_000 + index as u64),
                    scale_factor: Some(1.0),
                })
                .collect(),
            fail_at_frame: None,
        }
    }

    fn start_engine(
        engine: &LongCaptureEngine,
        direction: LongCaptureDirection,
        mode: LongCaptureMode,
    ) -> LongCaptureOperation {
        engine
            .start(LongCaptureStartInput {
                operation_id: Some(format!(
                    "test-{}-{}-{}",
                    std::process::id(),
                    unix_ms(),
                    NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed)
                )),
                options: LongCaptureOptions {
                    direction,
                    mode,
                    min_overlap_pixels: 2,
                    ..LongCaptureOptions::default()
                },
                ..LongCaptureStartInput::default()
            })
            .expect("start operation")
    }

    #[test]
    fn vertical_automatic_fixture_stitches_with_overlap() {
        let root = TestRoot::new("vertical");
        let canvas = vertical_canvas();
        let paths = [
            crop(&root.0, &canvas, 0, 0, 12, 10),
            crop(&root.0, &canvas, 0, 7, 12, 10),
            crop(&root.0, &canvas, 0, 14, 12, 10),
        ];
        let engine = LongCaptureEngine::new(root.0.join("state"));
        let operation = start_engine(
            &engine,
            LongCaptureDirection::Vertical,
            LongCaptureMode::Automatic,
        );
        let operation = engine
            .ingest_fixture_frames(&operation.operation_id, &fixture(paths), None)
            .expect("ingest frames");
        let operation = engine.finish(&operation.operation_id).expect("finish");
        assert_eq!(operation.status, LongCaptureStatus::Finished);
        let asset = operation.asset.expect("stitched asset");
        let image = image::open(&asset.temp_path).expect("decode stitch");
        assert_eq!((image.width(), image.height()), (12, 24));
        assert_eq!(operation.progress.captured_frames, 3);
        assert_eq!(operation.progress.duplicate_frames, 0);
        assert_eq!(operation.progress.breakpoint_count, 0);
    }

    #[test]
    fn horizontal_manual_fixture_stitches_with_overlap() {
        let root = TestRoot::new("horizontal");
        let canvas = horizontal_canvas();
        let paths = vec![
            crop(&root.0, &canvas, 0, 0, 10, 12),
            crop(&root.0, &canvas, 7, 0, 10, 12),
            crop(&root.0, &canvas, 14, 0, 10, 12),
        ];
        let engine = LongCaptureEngine::new(root.0.join("state"));
        let operation = start_engine(
            &engine,
            LongCaptureDirection::Horizontal,
            LongCaptureMode::Manual,
        );
        let operation = engine
            .ingest_fixture_frames(&operation.operation_id, &fixture(paths), None)
            .expect("ingest frames");
        let operation = engine.finish(&operation.operation_id).expect("finish");
        let asset = operation.asset.expect("stitched asset");
        let image = image::open(&asset.temp_path).expect("decode stitch");
        assert_eq!((image.width(), image.height()), (24, 12));
        assert!(operation.breakpoints.is_empty());
    }

    #[test]
    fn duplicate_frames_are_skipped_and_gaps_are_recorded_as_breakpoints() {
        let root = TestRoot::new("duplicate-breakpoint");
        let canvas = RgbaImage::from_fn(10, 40, |x, y| {
            Rgba([(y * 5) as u8, (x * 19) as u8, 40, 255])
        });
        let frame_a = crop(&root.0, &canvas, 0, 0, 10, 10);
        let duplicate = frame_a.clone();
        let frame_b = crop(&root.0, &canvas, 0, 20, 10, 10);
        let paths = vec![frame_a, duplicate, frame_b];
        let engine = LongCaptureEngine::new(root.0.join("state"));
        let operation = start_engine(
            &engine,
            LongCaptureDirection::Vertical,
            LongCaptureMode::Manual,
        );
        let operation = engine
            .ingest_fixture_frames(&operation.operation_id, &fixture(paths), None)
            .expect("ingest frames");
        assert_eq!(operation.progress.captured_frames, 3);
        assert_eq!(operation.progress.duplicate_frames, 1);
        assert_eq!(operation.breakpoints.len(), 1);
        let operation = engine.finish(&operation.operation_id).expect("finish");
        let asset = operation.asset.expect("stitched asset");
        let image = image::open(&asset.temp_path).expect("decode stitch");
        assert_eq!((image.width(), image.height()), (10, 20));
    }

    #[test]
    fn cancel_and_failure_keep_partial_assets_and_frames() {
        let root = TestRoot::new("cancel-failure");
        let canvas = vertical_canvas();
        let paths = [
            crop(&root.0, &canvas, 0, 0, 12, 10),
            crop(&root.0, &canvas, 0, 7, 12, 10),
            crop(&root.0, &canvas, 0, 14, 12, 10),
        ];
        let engine = LongCaptureEngine::new(root.0.join("state"));

        let cancel_operation = start_engine(
            &engine,
            LongCaptureDirection::Vertical,
            LongCaptureMode::Manual,
        );
        let cancel_operation = engine
            .ingest_fixture_frames(
                &cancel_operation.operation_id,
                &fixture(paths[..1].to_vec()),
                None,
            )
            .expect("ingest first frame");
        let cancelled = engine
            .cancel(&cancel_operation.operation_id)
            .expect("cancel");
        assert_eq!(cancelled.status, LongCaptureStatus::Cancelled);
        assert_eq!(cancelled.frames.len(), 1);
        assert!(cancelled.asset.is_some());

        let failed_operation = start_engine(
            &engine,
            LongCaptureDirection::Vertical,
            LongCaptureMode::Manual,
        );
        let mut failing = fixture(paths);
        failing.fail_at_frame = Some(2);
        let failed = engine
            .ingest_fixture_frames(&failed_operation.operation_id, &failing, None)
            .expect("fixture failure returns retained state");
        assert_eq!(failed.status, LongCaptureStatus::Failed);
        assert_eq!(failed.frames.len(), 1);
        assert!(failed.asset.is_some());
        assert_eq!(
            failed.failure.as_ref().map(|failure| failure.code.as_str()),
            Some("fixture_capture_failed")
        );
    }

    #[test]
    fn failed_operation_can_resume_from_recovery_point() {
        let root = TestRoot::new("recovery");
        let canvas = vertical_canvas();
        let paths = [
            crop(&root.0, &canvas, 0, 0, 12, 10),
            crop(&root.0, &canvas, 0, 7, 12, 10),
            crop(&root.0, &canvas, 0, 14, 12, 10),
        ];
        let engine = LongCaptureEngine::new(root.0.join("state"));
        let operation = start_engine(
            &engine,
            LongCaptureDirection::Vertical,
            LongCaptureMode::Manual,
        );
        let operation = engine
            .ingest_fixture_frames(&operation.operation_id, &fixture(paths[..1].to_vec()), None)
            .expect("ingest first frame");
        let mut failing = fixture(paths[1..2].to_vec());
        failing.fail_at_frame = Some(2);
        let failed = engine
            .ingest_fixture_frames(&operation.operation_id, &failing, None)
            .expect("inject failure");
        assert_eq!(failed.status, LongCaptureStatus::Failed);
        let resumed = engine
            .start(LongCaptureStartInput {
                operation_id: Some(failed.operation_id.clone()),
                options: failed.options.clone(),
                ..LongCaptureStartInput::default()
            })
            .expect("resume operation");
        let resumed = engine
            .ingest_fixture_frames(&resumed.operation_id, &fixture(paths[1..].to_vec()), None)
            .expect("ingest remaining frames");
        let finished = engine.finish(&resumed.operation_id).expect("finish");
        let asset = finished.asset.expect("stitched asset");
        let image = image::open(&asset.temp_path).expect("decode stitch");
        assert_eq!((image.width(), image.height()), (12, 24));
        assert_eq!(finished.frames.len(), 3);
    }

    #[test]
    fn expired_deadline_fails_without_losing_the_operation() {
        let root = TestRoot::new("deadline");
        let canvas = vertical_canvas();
        let paths = vec![crop(&root.0, &canvas, 0, 0, 12, 10)];
        let engine = LongCaptureEngine::new(root.0.join("state"));
        let operation = start_engine(
            &engine,
            LongCaptureDirection::Vertical,
            LongCaptureMode::Manual,
        );
        let failed = engine
            .ingest_fixture_frames(&operation.operation_id, &fixture(paths), Some(1))
            .expect("deadline is represented as a recoverable operation failure");
        assert_eq!(failed.status, LongCaptureStatus::Failed);
        assert_eq!(
            failed.failure.as_ref().map(|failure| failure.code.as_str()),
            Some("timeout")
        );
        assert!(failed.recovery_point.ends_with(".json"));
        assert!(engine.status(&failed.operation_id).is_ok());
    }
    #[test]
    fn fixed_header_and_footer_are_kept_once() {
        let root = TestRoot::new("fixed-chrome");
        let content = RgbaImage::from_fn(10, 18, |x, y| {
            Rgba([(y * 11) as u8, (x * 21) as u8, 120, 255])
        });
        let mut paths = Vec::new();
        for (index, start_y) in [0u32, 5, 10].into_iter().enumerate() {
            let mut frame = RgbaImage::new(10, 12);
            for y in 0..2 {
                for x in 0..10 {
                    frame.put_pixel(x, y, Rgba([1, 2, 3, 255]));
                }
            }
            for y in 0..8 {
                for x in 0..10 {
                    frame.put_pixel(x, y + 2, *content.get_pixel(x, start_y + y));
                }
            }
            for y in 10..12 {
                for x in 0..10 {
                    frame.put_pixel(x, y, Rgba([9, 8, 7, 255]));
                }
            }
            let path = root.0.join(format!("chrome-{index}.png"));
            frame.save(&path).expect("save chrome fixture");
            paths.push(path.to_string_lossy().into_owned());
        }
        let engine = LongCaptureEngine::new(root.0.join("state"));
        let operation = engine
            .start(LongCaptureStartInput {
                operation_id: Some(format!("fixed-{}", unix_ms())),
                options: LongCaptureOptions {
                    direction: LongCaptureDirection::Vertical,
                    mode: LongCaptureMode::Manual,
                    min_overlap_pixels: 2,
                    fixed_leading_pixels: 2,
                    fixed_trailing_pixels: 2,
                    ..LongCaptureOptions::default()
                },
                ..LongCaptureStartInput::default()
            })
            .expect("start fixed chrome operation");
        let operation = engine
            .ingest_fixture_frames(&operation.operation_id, &fixture(paths), None)
            .expect("ingest fixed chrome frames");
        let finished = engine.finish(&operation.operation_id).expect("finish");
        let asset = finished.asset.expect("stitched asset");
        let image = image::open(&asset.temp_path)
            .expect("decode fixed chrome stitch")
            .to_rgba8();
        assert_eq!((image.width(), image.height()), (10, 22));
        assert_eq!(image.get_pixel(0, 0).0, [1, 2, 3, 255]);
        assert_eq!(image.get_pixel(0, 21).0, [9, 8, 7, 255]);
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LongCaptureArguments {
    pub action: String,
    pub operation_id: Option<String>,
    pub source_id: Option<String>,
    pub region: Option<CaptureRect>,
    pub direction: Option<String>,
    pub mode: Option<String>,
    pub frame_interval_ms: Option<u64>,
    pub scroll_amount: Option<u32>,
    pub max_frames: Option<u32>,
    pub min_overlap_pixels: Option<u32>,
    pub fixed_leading_pixels: Option<u32>,
    pub fixed_trailing_pixels: Option<u32>,
    pub breakpoint_policy: Option<String>,
    pub stop_after_duplicate_frames: Option<u32>,
    pub include_cursor: Option<bool>,
    pub fixture: Option<LongCaptureFixture>,
}

impl LongCaptureArguments {
    pub fn options(&self) -> CaptureResult<LongCaptureOptions> {
        let defaults = LongCaptureOptions::default();
        Ok(LongCaptureOptions {
            direction: self
                .direction
                .as_deref()
                .map(LongCaptureDirection::parse)
                .transpose()?
                .unwrap_or(defaults.direction),
            mode: self
                .mode
                .as_deref()
                .map(LongCaptureMode::parse)
                .transpose()?
                .unwrap_or(defaults.mode),
            frame_interval_ms: self.frame_interval_ms.unwrap_or(defaults.frame_interval_ms),
            scroll_amount: self.scroll_amount.unwrap_or(defaults.scroll_amount),
            max_frames: self.max_frames.unwrap_or(defaults.max_frames),
            min_overlap_pixels: self
                .min_overlap_pixels
                .unwrap_or(defaults.min_overlap_pixels),
            fixed_leading_pixels: self
                .fixed_leading_pixels
                .unwrap_or(defaults.fixed_leading_pixels),
            fixed_trailing_pixels: self
                .fixed_trailing_pixels
                .unwrap_or(defaults.fixed_trailing_pixels),
            breakpoint_policy: self
                .breakpoint_policy
                .as_deref()
                .map(LongCaptureBreakpointPolicy::parse)
                .transpose()?
                .unwrap_or(defaults.breakpoint_policy),
            stop_after_duplicate_frames: self
                .stop_after_duplicate_frames
                .unwrap_or(defaults.stop_after_duplicate_frames),
            include_cursor: self.include_cursor.unwrap_or(defaults.include_cursor),
        })
    }
}
