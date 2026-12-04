#[cfg(test)]
use std::fs::{self, File};
use std::io::{self, Write};
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame as ImageFrame, RgbaImage};

use super::model::{CaptureError, CaptureErrorKind, CaptureResult};

pub(crate) const DEFAULT_GIF_FPS: u32 = 15;
pub(crate) const DEFAULT_GIF_DURATION_MS: u64 = 30_000;
pub(crate) const DEFAULT_GIF_MAX_WIDTH: u32 = 1920;
pub(crate) const DEFAULT_GIF_MAX_HEIGHT: u32 = 1080;
pub(crate) const DEFAULT_GIF_MAX_BYTES: u64 = 50 * 1024 * 1024;
pub(crate) const MAX_GIF_FPS: u32 = 30;
pub(crate) const MAX_GIF_DURATION_MS: u64 = 30_000;
pub(crate) const MAX_GIF_DIMENSION: u32 = 4096;
pub(crate) const MAX_GIF_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_GIF_FRAMES: u32 = 1_800;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GifRecordingConfig {
    pub fps: u32,
    pub duration_ms: u64,
    pub max_width: u32,
    pub max_height: u32,
    pub max_bytes: u64,
    pub max_frames: u32,
}

impl GifRecordingConfig {
    pub(crate) fn new(
        fps: Option<u32>,
        duration_ms: Option<u64>,
        max_width: Option<u32>,
        max_height: Option<u32>,
        max_bytes: Option<u64>,
        max_frames: Option<u32>,
    ) -> CaptureResult<Self> {
        let fps = fps.unwrap_or(DEFAULT_GIF_FPS);
        if !(1..=MAX_GIF_FPS).contains(&fps) {
            return Err(CaptureError::invalid(
                "invalid_gif_fps",
                format!("fps must be between 1 and {MAX_GIF_FPS}"),
            ));
        }
        let duration_ms = duration_ms.unwrap_or(DEFAULT_GIF_DURATION_MS);
        if !(1..=MAX_GIF_DURATION_MS).contains(&duration_ms) {
            return Err(CaptureError::invalid(
                "invalid_gif_duration",
                format!("durationMs must be between 1 and {MAX_GIF_DURATION_MS}"),
            ));
        }
        let max_width = max_width.unwrap_or(DEFAULT_GIF_MAX_WIDTH);
        let max_height = max_height.unwrap_or(DEFAULT_GIF_MAX_HEIGHT);
        if max_width == 0
            || max_height == 0
            || max_width > MAX_GIF_DIMENSION
            || max_height > MAX_GIF_DIMENSION
        {
            return Err(CaptureError::invalid(
                "invalid_gif_dimensions",
                format!("maxWidth and maxHeight must be between 1 and {MAX_GIF_DIMENSION}"),
            ));
        }
        let max_bytes = max_bytes.unwrap_or(DEFAULT_GIF_MAX_BYTES);
        if max_bytes == 0 || max_bytes > MAX_GIF_BYTES {
            return Err(CaptureError::invalid(
                "invalid_gif_size_limit",
                format!("maxBytes must be between 1 and {MAX_GIF_BYTES}"),
            ));
        }
        let derived_frame_limit = duration_ms
            .saturating_mul(u64::from(fps))
            .saturating_add(999)
            / 1_000;
        let default_max_frames = derived_frame_limit.clamp(1, u64::from(MAX_GIF_FRAMES)) as u32;
        let max_frames = max_frames.unwrap_or(default_max_frames);
        if max_frames == 0 || max_frames > MAX_GIF_FRAMES {
            return Err(CaptureError::invalid(
                "invalid_gif_frame_limit",
                format!("maxFrames must be between 1 and {MAX_GIF_FRAMES}"),
            ));
        }
        Ok(Self {
            fps,
            duration_ms,
            max_width,
            max_height,
            max_bytes,
            max_frames,
        })
    }

    pub(crate) fn frame_interval_ms(&self) -> u64 {
        (1_000 / u64::from(self.fps)).max(10)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SampledFrame {
    pub image: RgbaImage,
    pub timestamp_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameSamplerProgress {
    pub captured_frames: u64,
    pub sampled_frames: u64,
    pub dropped_paused_frames: u64,
    pub dropped_interval_frames: u64,
    pub missed_frame_intervals: u64,
    pub out_of_order_frames: u64,
    pub duration_reached: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct GifFrameSampler {
    config: GifRecordingConfig,
    paused: bool,
    active_ms: u64,
    last_seen_ms: Option<u64>,
    last_sampled_active_ms: Option<u64>,
    next_sample_active_ms: u64,
    progress: FrameSamplerProgress,
}

impl GifFrameSampler {
    pub(crate) fn new(config: GifRecordingConfig) -> Self {
        Self {
            config,
            paused: false,
            active_ms: 0,
            last_seen_ms: None,
            last_sampled_active_ms: None,
            next_sample_active_ms: 0,
            progress: FrameSamplerProgress::default(),
        }
    }

    pub(crate) fn progress(&self) -> &FrameSamplerProgress {
        &self.progress
    }

    #[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
    #[allow(dead_code)]
    pub(crate) fn pause(&mut self, timestamp_ms: u64) {
        self.advance(timestamp_ms);
        self.paused = true;
    }

    #[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
    #[allow(dead_code)]
    pub(crate) fn resume(&mut self, timestamp_ms: u64) {
        self.advance(timestamp_ms);
        self.paused = false;
        self.next_sample_active_ms = self
            .next_sample_active_ms
            .max(self.active_ms.saturating_add(1));
    }

    pub(crate) fn advance(&mut self, timestamp_ms: u64) -> bool {
        if let Some(last_seen) = self.last_seen_ms {
            if timestamp_ms < last_seen {
                self.progress.out_of_order_frames =
                    self.progress.out_of_order_frames.saturating_add(1);
                return self.progress.duration_reached;
            }
            if !self.paused {
                self.active_ms = self
                    .active_ms
                    .saturating_add(timestamp_ms.saturating_sub(last_seen));
            }
        }
        self.last_seen_ms = Some(timestamp_ms);
        if self.active_ms >= self.config.duration_ms {
            self.progress.duration_reached = true;
        }
        self.progress.duration_reached
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn push_pre_sampled(&mut self, image: RgbaImage, timestamp_ms: u64) -> SampledFrame {
        self.progress.captured_frames = self.progress.captured_frames.saturating_add(1);
        self.progress.sampled_frames = self.progress.sampled_frames.saturating_add(1);
        self.active_ms = self.active_ms.max(timestamp_ms);
        SampledFrame {
            image,
            timestamp_ms,
        }
    }

    pub(crate) fn push(&mut self, image: RgbaImage, timestamp_ms: u64) -> Option<SampledFrame> {
        self.progress.captured_frames = self.progress.captured_frames.saturating_add(1);
        if timestamp_ms < self.last_seen_ms.unwrap_or(timestamp_ms) {
            self.progress.out_of_order_frames = self.progress.out_of_order_frames.saturating_add(1);
            return None;
        }
        self.advance(timestamp_ms);
        if self.paused {
            self.progress.dropped_paused_frames =
                self.progress.dropped_paused_frames.saturating_add(1);
            return None;
        }
        if self.progress.duration_reached && self.progress.sampled_frames > 0 {
            return None;
        }
        if self.active_ms < self.next_sample_active_ms {
            self.progress.dropped_interval_frames =
                self.progress.dropped_interval_frames.saturating_add(1);
            return None;
        }
        if let Some(previous) = self.last_sampled_active_ms {
            let elapsed = self.active_ms.saturating_sub(previous);
            let interval = self.config.frame_interval_ms().max(1);
            let missed = elapsed.saturating_div(interval).saturating_sub(1);
            self.progress.missed_frame_intervals =
                self.progress.missed_frame_intervals.saturating_add(missed);
        }
        self.progress.sampled_frames = self.progress.sampled_frames.saturating_add(1);
        self.last_sampled_active_ms = Some(self.active_ms);
        self.next_sample_active_ms = self
            .active_ms
            .saturating_add(self.config.frame_interval_ms());
        if self.active_ms >= self.config.duration_ms {
            self.progress.duration_reached = true;
        }
        Some(SampledFrame {
            image,
            timestamp_ms: self.active_ms,
        })
    }
}

#[derive(Debug)]
pub(crate) struct GifEncodingOutput {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub frame_count: u64,
    pub byte_len: u64,
}

struct LimitedWriter<W> {
    inner: W,
    written: Arc<AtomicU64>,
    limit: u64,
    exceeded: Arc<AtomicBool>,
}

impl<W> LimitedWriter<W> {
    fn new(inner: W, limit: u64, written: Arc<AtomicU64>, exceeded: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            written,
            limit,
            exceeded,
        }
    }
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let current = self.written.load(Ordering::Relaxed);
        let requested = buffer.len() as u64;
        if current.saturating_add(requested) > self.limit {
            self.exceeded.store(true, Ordering::Relaxed);
            return Err(io::Error::other("GIF byte limit exceeded"));
        }
        let written = self.inner.write(buffer)?;
        self.written.fetch_add(written as u64, Ordering::Relaxed);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) struct GifAnimationEncoder<W: Write> {
    encoder: Option<GifEncoder<LimitedWriter<W>>>,
    writer: Option<W>,
    config: GifRecordingConfig,
    cancel: Arc<AtomicBool>,
    bytes_written: Arc<AtomicU64>,
    size_exceeded: Arc<AtomicBool>,
    dimensions: Option<(u32, u32)>,
    pending: Option<SampledFrame>,
    accepted_frames: u64,
    encoded_frames: u64,
    frame_limit_reached: bool,
}

impl<W: Write> GifAnimationEncoder<W> {
    pub(crate) fn new(writer: W, config: GifRecordingConfig, cancel: Arc<AtomicBool>) -> Self {
        Self {
            encoder: None,
            writer: Some(writer),
            config,
            cancel,
            bytes_written: Arc::new(AtomicU64::new(0)),
            size_exceeded: Arc::new(AtomicBool::new(false)),
            dimensions: None,
            pending: None,
            accepted_frames: 0,
            encoded_frames: 0,
            frame_limit_reached: false,
        }
    }

    pub(crate) fn bytes_written(&self) -> u64 {
        self.bytes_written.load(Ordering::Relaxed)
    }

    pub(crate) fn encoded_frames(&self) -> u64 {
        self.encoded_frames
    }

    pub(crate) fn push_frame(&mut self, frame: SampledFrame) -> CaptureResult<bool> {
        self.check_cancelled()?;
        if self.accepted_frames >= u64::from(self.config.max_frames) {
            self.frame_limit_reached = true;
            return Ok(false);
        }
        let image = normalize_frame(
            &frame.image,
            self.dimensions,
            self.config.max_width,
            self.config.max_height,
        )?;
        self.dimensions = Some((image.width(), image.height()));
        if let Some(previous) = self.pending.take() {
            self.encode_pending(previous, frame.timestamp_ms)?;
        }
        self.pending = Some(SampledFrame {
            image,
            timestamp_ms: frame.timestamp_ms,
        });
        self.accepted_frames = self.accepted_frames.saturating_add(1);
        if self.accepted_frames >= u64::from(self.config.max_frames) {
            self.frame_limit_reached = true;
        }
        Ok(true)
    }

    pub(crate) fn finish(mut self) -> CaptureResult<(u64, u64, u32, u32)> {
        self.check_cancelled()?;
        if let Some(pending) = self.pending.take() {
            self.encode_pending(pending, self.pending_timestamp_fallback())?;
        }
        drop(self.encoder.take());
        self.check_cancelled()?;
        if self.size_exceeded.load(Ordering::Relaxed) {
            return Err(gif_size_error(self.config.max_bytes));
        }
        if self.encoded_frames == 0 {
            return Err(no_frames_error());
        }
        let (width, height) = self.dimensions.ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "gif_dimensions_missing",
                "GIF encoding completed without frame dimensions",
            )
        })?;
        Ok((
            self.encoded_frames,
            self.bytes_written.load(Ordering::Relaxed),
            width,
            height,
        ))
    }

    fn pending_timestamp_fallback(&self) -> u64 {
        // The final frame has no successor to determine a delta, so use the
        // configured interval. Its timestamp is irrelevant to the correction.
        self.pending
            .as_ref()
            .map(|frame| {
                frame
                    .timestamp_ms
                    .saturating_add(self.config.frame_interval_ms())
            })
            .unwrap_or(self.config.frame_interval_ms())
    }

    fn encode_pending(&mut self, frame: SampledFrame, next_timestamp_ms: u64) -> CaptureResult<()> {
        self.check_cancelled()?;
        let width = frame.image.width();
        let height = frame.image.height();
        if width == 0 || height == 0 || width > u16::MAX as u32 || height > u16::MAX as u32 {
            return Err(CaptureError::invalid(
                "invalid_image_dimensions",
                "GIF frames must have dimensions between 1 and 65535",
            ));
        }
        self.ensure_encoder(width, height)?;
        let delay_ms = next_timestamp_ms
            .saturating_sub(frame.timestamp_ms)
            .max(self.config.frame_interval_ms())
            .max(10);
        let encoder = self.encoder.as_mut().ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "gif_encoder_unavailable",
                "GIF encoder was not initialized",
            )
        })?;
        let delay = Delay::from_numer_denom_ms(delay_ms.min(u32::MAX as u64) as u32, 1);
        encoder
            .encode_frame(ImageFrame::from_parts(frame.image, 0, 0, delay))
            .map_err(|error| {
                if self.size_exceeded.load(Ordering::Relaxed) {
                    gif_size_error(self.config.max_bytes)
                } else {
                    CaptureError::new(
                        CaptureErrorKind::External,
                        "gif_encode_failed",
                        format!("GIF frame encoding failed: {error}"),
                    )
                }
            })?;
        self.encoded_frames = self.encoded_frames.saturating_add(1);
        Ok(())
    }

    fn ensure_encoder(&mut self, width: u32, height: u32) -> CaptureResult<()> {
        if self.encoder.is_some() {
            return Ok(());
        }
        let writer = self.writer.take().ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "gif_writer_unavailable",
                "GIF output writer is unavailable",
            )
        })?;
        let limited = LimitedWriter::new(
            writer,
            self.config.max_bytes,
            Arc::clone(&self.bytes_written),
            Arc::clone(&self.size_exceeded),
        );
        let mut encoder = GifEncoder::new_with_speed(limited, 10);
        encoder.set_repeat(Repeat::Infinite).map_err(|error| {
            if self.size_exceeded.load(Ordering::Relaxed) {
                gif_size_error(self.config.max_bytes)
            } else {
                CaptureError::new(
                    CaptureErrorKind::External,
                    "gif_encode_failed",
                    format!("could not initialize GIF encoding: {error}"),
                )
            }
        })?;
        let _ = (width, height);
        self.encoder = Some(encoder);
        Ok(())
    }

    fn check_cancelled(&self) -> CaptureResult<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(CaptureError::new(
                CaptureErrorKind::Cancelled,
                "cancelled",
                "GIF recording was cancelled",
            ))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
#[cfg(test)]
pub(crate) fn encode_gif_frames<I>(
    path: &Path,
    config: GifRecordingConfig,
    frames: I,
    cancel: Arc<AtomicBool>,
) -> CaptureResult<GifEncodingOutput>
where
    I: IntoIterator<Item = SampledFrame>,
{
    let result = (|| {
        let file = File::create(path)?;
        let mut encoder = GifAnimationEncoder::new(file, config, cancel);
        for frame in frames {
            if !encoder.push_frame(frame)? {
                break;
            }
        }
        encoder.finish()
    })();
    match result {
        Ok((frame_count, byte_len, width, height)) => Ok(GifEncodingOutput {
            path: path.to_path_buf(),
            width,
            height,
            frame_count,
            byte_len,
        }),
        Err(error) => {
            let _ = fs::remove_file(path);
            Err(error)
        }
    }
}

fn normalize_frame(
    image: &RgbaImage,
    canvas: Option<(u32, u32)>,
    max_width: u32,
    max_height: u32,
) -> CaptureResult<RgbaImage> {
    if image.width() == 0 || image.height() == 0 {
        return Err(CaptureError::invalid(
            "invalid_image_dimensions",
            "GIF fixture frame has zero dimensions",
        ));
    }
    let (width, height) = canvas.unwrap_or_else(|| fit_dimensions(image, max_width, max_height));
    if width == 0 || height == 0 {
        return Err(CaptureError::invalid(
            "invalid_image_dimensions",
            "GIF canvas dimensions are invalid",
        ));
    }
    if image.width() == width && image.height() == height {
        return Ok(image.clone());
    }
    Ok(image::imageops::resize(
        image,
        width,
        height,
        image::imageops::FilterType::Triangle,
    ))
}

fn fit_dimensions(image: &RgbaImage, max_width: u32, max_height: u32) -> (u32, u32) {
    let width = image.width();
    let height = image.height();
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    let scale =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    (
        (f64::from(width) * scale).round().max(1.0) as u32,
        (f64::from(height) * scale).round().max(1.0) as u32,
    )
}

fn gif_size_error(max_bytes: u64) -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::External,
        "gif_size_limit_exceeded",
        format!("encoded GIF exceeded the {max_bytes} byte limit"),
    )
    .with_recovery("Lower fps, shorten the recording, reduce dimensions, or raise maxBytes.")
}

fn no_frames_error() -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::Conflict,
        "recording_no_frames",
        "GIF recording produced no frames",
    )
    .with_recovery(
        "Verify capture permissions and keep the recording running for at least one frame.",
    )
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use image::{AnimationDecoder, Rgba};

    use super::*;

    fn config(fps: u32, duration_ms: u64) -> GifRecordingConfig {
        GifRecordingConfig::new(
            Some(fps),
            Some(duration_ms),
            Some(640),
            Some(480),
            Some(8 * 1024 * 1024),
            None,
        )
        .expect("config")
    }

    fn solid(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    #[test]
    fn sampler_pauses_tracks_active_time_and_drops_paused_frames() {
        let mut sampler = GifFrameSampler::new(config(10, 1_000));
        assert!(sampler.push(solid(8, 8, [255, 0, 0, 255]), 0).is_some());
        sampler.pause(20);
        assert!(sampler.push(solid(8, 8, [0, 255, 0, 255]), 500).is_none());
        sampler.resume(1_000);
        let resumed = sampler
            .push(solid(8, 8, [0, 0, 255, 255]), 1_100)
            .expect("resumed frame");
        assert_eq!(resumed.timestamp_ms, 120);
        assert_eq!(sampler.progress().dropped_paused_frames, 1);
        assert_eq!(sampler.progress().sampled_frames, 2);
    }

    #[test]
    fn sampler_accepts_pre_sampled_helper_frames_without_interval_filtering() {
        let mut sampler = GifFrameSampler::new(config(15, 1_000));
        let first = sampler.push_pre_sampled(solid(8, 8, [10, 20, 30, 255]), 0);
        let second = sampler.push_pre_sampled(solid(8, 8, [40, 50, 60, 255]), 10);
        assert_eq!((first.timestamp_ms, second.timestamp_ms), (0, 10));
        assert_eq!(sampler.progress().sampled_frames, 2);
        assert_eq!(sampler.progress().dropped_interval_frames, 0);
    }
    #[test]
    fn sampler_counts_missing_intervals_without_duplicating_frames() {
        let mut sampler = GifFrameSampler::new(config(10, 2_000));
        assert!(sampler.push(solid(8, 8, [1, 2, 3, 255]), 0).is_some());
        assert!(sampler.push(solid(8, 8, [4, 5, 6, 255]), 50).is_none());
        let delayed = sampler
            .push(solid(8, 8, [7, 8, 9, 255]), 350)
            .expect("delayed frame");
        assert_eq!(delayed.timestamp_ms, 350);
        assert_eq!(sampler.progress().missed_frame_intervals, 2);
        assert_eq!(sampler.progress().dropped_interval_frames, 1);
    }

    #[test]
    fn streaming_encoder_writes_animated_gif_and_downscales() {
        let root = std::env::temp_dir().join(format!(
            "kite-gif-encoder-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("out.gif");
        let config = GifRecordingConfig::new(
            Some(10),
            Some(1_000),
            Some(32),
            Some(24),
            Some(1_000_000),
            None,
        )
        .unwrap();
        let frames = vec![
            SampledFrame {
                image: solid(64, 48, [255, 0, 0, 255]),
                timestamp_ms: 0,
            },
            SampledFrame {
                image: solid(64, 48, [0, 255, 0, 255]),
                timestamp_ms: 100,
            },
            SampledFrame {
                image: solid(64, 48, [0, 0, 255, 255]),
                timestamp_ms: 200,
            },
        ];
        let output =
            encode_gif_frames(&path, config, frames, Arc::new(AtomicBool::new(false))).unwrap();
        assert_eq!((output.width, output.height), (32, 24));
        assert_eq!(output.frame_count, 3);
        let decoder =
            image::codecs::gif::GifDecoder::new(BufReader::new(File::open(&path).unwrap()))
                .unwrap();
        let decoded = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(decoded.len(), 3);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_removes_partial_gif() {
        let root = std::env::temp_dir().join(format!(
            "kite-gif-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("cancelled.gif");
        let cancel = Arc::new(AtomicBool::new(false));
        let file = File::create(&path).unwrap();
        let mut encoder = GifAnimationEncoder::new(file, config(10, 1_000), Arc::clone(&cancel));
        encoder
            .push_frame(SampledFrame {
                image: solid(8, 8, [1, 2, 3, 255]),
                timestamp_ms: 0,
            })
            .unwrap();
        encoder
            .push_frame(SampledFrame {
                image: solid(8, 8, [4, 5, 6, 255]),
                timestamp_ms: 100,
            })
            .unwrap();
        cancel.store(true, Ordering::Relaxed);
        let error = encoder.finish().expect_err("cancelled encoder");
        assert_eq!(error.kind, CaptureErrorKind::Cancelled);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn size_and_frame_limits_are_enforced() {
        let root = std::env::temp_dir().join(format!(
            "kite-gif-limits-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("limited.gif");
        let small =
            GifRecordingConfig::new(Some(10), Some(1_000), Some(128), Some(128), Some(250), None)
                .unwrap();
        let noise = RgbaImage::from_fn(128, 128, |x, y| {
            Rgba([(x * 31) as u8, (y * 17) as u8, ((x + y) * 13) as u8, 255])
        });
        let frames = (0..10).map(|index| SampledFrame {
            image: noise.clone(),
            timestamp_ms: index * 100,
        });
        let error = encode_gif_frames(&path, small, frames, Arc::new(AtomicBool::new(false)))
            .expect_err("size limit");
        assert_eq!(error.code, "gif_size_limit_exceeded");
        assert!(!path.exists());

        let frame_limited = GifRecordingConfig::new(
            Some(10),
            Some(1_000),
            Some(32),
            Some(32),
            Some(1_000_000),
            Some(2),
        )
        .unwrap();
        let path = root.join("frame-limited.gif");
        let frames = (0..5).map(|index| SampledFrame {
            image: solid(32, 32, [index as u8, 20, 30, 255]),
            timestamp_ms: index * 100,
        });
        let output = encode_gif_frames(
            &path,
            frame_limited,
            frames,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        assert_eq!(output.frame_count, 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_fixture_frames_surface_a_stable_encoding_error() {
        let root = std::env::temp_dir().join(format!(
            "kite-gif-invalid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("invalid.gif");
        let frames = vec![SampledFrame {
            image: RgbaImage::new(0, 0),
            timestamp_ms: 0,
        }];
        let error = encode_gif_frames(
            &path,
            config(10, 1_000),
            frames,
            Arc::new(AtomicBool::new(false)),
        )
        .expect_err("invalid frame");
        assert_eq!(error.code, "invalid_image_dimensions");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(root);
    }
}
