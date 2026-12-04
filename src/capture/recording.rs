use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::asset::{CaptureAsset, CaptureSource, CaptureSourceKind, unix_ms};
use super::gif::{
    GifAnimationEncoder, GifEncodingOutput, GifFrameSampler, GifRecordingConfig, SampledFrame,
};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};
use super::output::OutputConflictPolicy;
use super::source::CaptureRect;
use super::temp::{default_capture_temp_root, persist_temp_image};

const OPERATIONS_DIR: &str = "recordings";
const STATUS_FILE: &str = "status.json";
const CONTROL_FILE: &str = "control.json";
const DRAFT_FILE: &str = "draft.gif";
const ENCODER_QUEUE_CAPACITY: usize = 8;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const WORKER_POLL: Duration = Duration::from_millis(50);

static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);
static RECORDING_MANAGER: OnceLock<Mutex<GifRecordingManager>> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GifRecordingState {
    Pending,
    Running,
    Paused,
    Finalizing,
    Finished,
    Cancelled,
    Failed,
}

impl GifRecordingState {
    fn terminal(self) -> bool {
        matches!(self, Self::Finished | Self::Cancelled | Self::Failed)
    }

    fn cancellable(self) -> bool {
        !self.terminal()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifRecordingProgress {
    pub captured_frames: u64,
    pub sampled_frames: u64,
    pub encoded_frames: u64,
    pub queued_frames: u64,
    pub dropped_frames: u64,
    pub missed_frame_intervals: u64,
    pub encoded_bytes: u64,
    pub elapsed_ms: u64,
    pub message: String,
}

impl Default for GifRecordingProgress {
    fn default() -> Self {
        Self {
            captured_frames: 0,
            sampled_frames: 0,
            encoded_frames: 0,
            queued_frames: 0,
            dropped_frames: 0,
            missed_frame_intervals: 0,
            encoded_bytes: 0,
            elapsed_ms: 0,
            message: "Recording operation is being prepared.".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifRecordingPublicConfig {
    pub source_id: Option<String>,
    #[serde(default)]
    pub region: Option<CaptureRect>,
    pub fps: u32,
    pub duration_ms: u64,
    pub include_cursor: bool,
    pub max_width: u32,
    pub max_height: u32,
    pub max_bytes: u64,
    pub max_frames: u32,
    #[serde(default)]
    pub output_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GifRecordingStatus {
    pub operation_id: String,
    pub state: GifRecordingState,
    pub progress: GifRecordingProgress,
    pub cancellable: bool,
    pub recovery_point: String,
    pub config: GifRecordingPublicConfig,
    #[serde(default)]
    pub asset: Option<CaptureAsset>,
    #[serde(default)]
    pub error: Option<CaptureError>,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureFrameInput {
    path: String,
    timestamp_ms: u64,
}

#[derive(Clone, Debug)]
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
enum RecordingSource {
    Fixture(Vec<FixtureFrameInput>),
    Platform {
        source_id: String,
        region: Option<CaptureRect>,
        include_cursor: bool,
    },
}

struct GifOperation {
    status: Mutex<GifRecordingStatus>,
    cancel: AtomicBool,
    pause: AtomicBool,
    stop: AtomicBool,
    operation_dir: PathBuf,
    control_path: PathBuf,
    source: RecordingSource,
    config: GifRecordingConfig,
    output_path: Option<String>,
    conflict_policy: OutputConflictPolicy,
}

#[derive(Default)]
struct GifRecordingManager {
    operations: HashMap<String, Arc<GifOperation>>,
}

struct EncoderHandle {
    sender: Option<SyncSender<SampledFrame>>,
    result: Receiver<CaptureResult<GifEncodingOutput>>,
    join: thread::JoinHandle<()>,
}

enum FrameSendOutcome {
    Queued,
    QueueFull,
    Disconnected,
}

impl EncoderHandle {
    fn send(&self, frame: SampledFrame) -> FrameSendOutcome {
        match self
            .sender
            .as_ref()
            .expect("encoder sender present")
            .try_send(frame)
        {
            Ok(()) => FrameSendOutcome::Queued,
            Err(TrySendError::Full(_)) => FrameSendOutcome::QueueFull,
            Err(TrySendError::Disconnected(_)) => FrameSendOutcome::Disconnected,
        }
    }

    fn close_and_join(mut self) -> CaptureResult<GifEncodingOutput> {
        self.sender.take();
        let _ = self.join.join();
        self.result.recv().unwrap_or_else(|_| {
            Err(CaptureError::new(
                CaptureErrorKind::Internal,
                "gif_encoder_thread_missing",
                "GIF encoder thread exited without a result",
            ))
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RecordingControlState {
    Run,
    Pause,
    Stop,
    Cancel,
}

pub fn invoke(arguments: &Map<String, Value>) -> CaptureResult<Value> {
    let action = arguments
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("start")
        .trim()
        .to_ascii_lowercase();
    match action.as_str() {
        "start" => start(arguments),
        "pause" => transition(arguments, ControlTransition::Pause),
        "resume" => transition(arguments, ControlTransition::Resume),
        "status" => status(arguments),
        "cancel" => transition(arguments, ControlTransition::Cancel),
        "stop" => transition(arguments, ControlTransition::Stop),
        _ => Err(CaptureError::invalid(
            "invalid_gif_action",
            "action must be start, pause, resume, status, cancel, or stop",
        )),
    }
}

fn start(arguments: &Map<String, Value>) -> CaptureResult<Value> {
    let operation_id = match optional_string(arguments, "operationId")? {
        Some(value) if !value.is_empty() => sanitize_operation_id(value)?,
        _ => new_operation_id(),
    };
    let config = GifRecordingConfig::new(
        optional_u32(arguments, "fps")?,
        optional_u64(arguments, "durationMs")?,
        optional_u32(arguments, "maxWidth")?,
        optional_u32(arguments, "maxHeight")?,
        optional_u64(arguments, "maxBytes")?,
        optional_u32(arguments, "maxFrames")?,
    )?;
    let fixture_frames = parse_fixture_frames(arguments)?;
    let source_id = optional_string(arguments, "sourceId")?.map(str::to_string);
    let region = parse_region(arguments)?;
    let include_cursor = optional_bool(arguments, "includeCursor")?.unwrap_or(false);
    let source = match fixture_frames {
        Some(frames) if !frames.is_empty() => RecordingSource::Fixture(frames),
        Some(_) => {
            return Err(CaptureError::invalid(
                "recording_fixture_empty",
                "fixtureFrames must contain at least one frame",
            ));
        }
        None => {
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            {
                let source_id = source_id.ok_or_else(|| {
                    CaptureError::invalid(
                        "recording_source_required",
                        "recording.gif requires sourceId or fixtureFrames",
                    )
                })?;
                RecordingSource::Platform {
                    source_id,
                    region,
                    include_cursor,
                }
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            {
                let _ = (source_id, region, include_cursor);
                return Err(CaptureError::unsupported(
                    "recording.gif",
                    std::env::consts::OS,
                ));
            }
        }
    };
    let output_path = optional_string(arguments, "outputPath")?.map(str::to_string);
    let conflict_policy = parse_conflict_policy(arguments)?;
    let root = default_capture_temp_root()
        .join(OPERATIONS_DIR)
        .join(&operation_id);
    if root.exists() {
        return Err(CaptureError::new(
            CaptureErrorKind::Conflict,
            "recording_operation_exists",
            format!("recording operation already exists: {operation_id}"),
        ));
    }
    fs::create_dir_all(&root)?;
    let control_path = root.join(CONTROL_FILE);
    write_control_file(&control_path, RecordingControlState::Run)?;
    let now = unix_ms();
    let public_config = GifRecordingPublicConfig {
        source_id: match &source {
            RecordingSource::Fixture(_) => None,
            RecordingSource::Platform { source_id, .. } => Some(source_id.clone()),
        },
        region,
        fps: config.fps,
        duration_ms: config.duration_ms,
        include_cursor,
        max_width: config.max_width,
        max_height: config.max_height,
        max_bytes: config.max_bytes,
        max_frames: config.max_frames,
        output_path: output_path.clone(),
    };
    let status = GifRecordingStatus {
        operation_id: operation_id.clone(),
        state: GifRecordingState::Running,
        progress: GifRecordingProgress {
            message: match &source {
                RecordingSource::Fixture(_) => "Encoding fixture frames.".to_string(),
                RecordingSource::Platform { .. } => "Recording platform frames.".to_string(),
            },
            ..GifRecordingProgress::default()
        },
        cancellable: true,
        recovery_point: operation_id.clone(),
        config: public_config,
        asset: None,
        error: None,
        created_at_unix_ms: now,
        updated_at_unix_ms: now,
    };
    let operation = Arc::new(GifOperation {
        status: Mutex::new(status.clone()),
        cancel: AtomicBool::new(false),
        pause: AtomicBool::new(false),
        stop: AtomicBool::new(false),
        operation_dir: root,
        control_path,
        source,
        config,
        output_path,
        conflict_policy,
    });
    persist_operation_status(&operation, &status)?;
    manager()?
        .lock()
        .map_err(|_| manager_poisoned())?
        .operations
        .insert(operation_id.clone(), Arc::clone(&operation));

    match operation.source {
        RecordingSource::Fixture(_) => match run_fixture_operation(Arc::clone(&operation)) {
            Ok(status) => with_changed(status, true),
            Err(error) => {
                mark_failed(&operation, error.clone());
                Err(error)
            }
        },
        RecordingSource::Platform { .. } => {
            let worker = Arc::clone(&operation);
            thread::Builder::new()
                .name(format!("kite-gif-{operation_id}"))
                .spawn(move || {
                    if let Err(error) = run_platform_operation(Arc::clone(&worker)) {
                        mark_failed(&worker, error);
                    }
                })
                .map_err(|error| {
                    let error = CaptureError::new(
                        CaptureErrorKind::External,
                        "recording_worker_spawn_failed",
                        format!("could not start GIF recording worker: {error}"),
                    )
                    .retryable(true);
                    mark_failed(&operation, error.clone());
                    error
                })?;
            with_changed(status.clone(), true)
        }
    }
}

fn status(arguments: &Map<String, Value>) -> CaptureResult<Value> {
    let operation_id = required_string(arguments, "operationId")?.to_string();
    let operation =
        get_operation(&operation_id)?.ok_or_else(|| operation_not_found(&operation_id))?;
    with_changed(read_status(&operation)?, false)
}

enum ControlTransition {
    Pause,
    Resume,
    Stop,
    Cancel,
}

fn transition(
    arguments: &Map<String, Value>,
    transition: ControlTransition,
) -> CaptureResult<Value> {
    let operation_id = required_string(arguments, "operationId")?.to_string();
    let operation =
        get_operation(&operation_id)?.ok_or_else(|| operation_not_found(&operation_id))?;
    let mut status = read_status(&operation)?;
    if status.state.terminal() {
        return Err(invalid_state(&status, transition_name(&transition)));
    }
    match transition {
        ControlTransition::Pause => {
            if status.state != GifRecordingState::Running {
                return Err(invalid_state(&status, "pause"));
            }
            operation.pause.store(true, Ordering::Relaxed);
            status.state = GifRecordingState::Paused;
            status.progress.message = "Recording paused; frames are being dropped.".to_string();
            write_control_file(&operation.control_path, RecordingControlState::Pause)?;
        }
        ControlTransition::Resume => {
            if status.state != GifRecordingState::Paused {
                return Err(invalid_state(&status, "resume"));
            }
            operation.pause.store(false, Ordering::Relaxed);
            status.state = GifRecordingState::Running;
            status.progress.message = "Recording resumed.".to_string();
            write_control_file(&operation.control_path, RecordingControlState::Run)?;
        }
        ControlTransition::Stop => {
            operation.pause.store(false, Ordering::Relaxed);
            operation.stop.store(true, Ordering::Relaxed);
            status.state = GifRecordingState::Finalizing;
            status.progress.message = "Finalizing GIF encoding.".to_string();
            write_control_file(&operation.control_path, RecordingControlState::Stop)?;
        }
        ControlTransition::Cancel => {
            operation.cancel.store(true, Ordering::Relaxed);
            operation.stop.store(true, Ordering::Relaxed);
            status.state = GifRecordingState::Cancelled;
            status.cancellable = false;
            status.progress.message =
                "Recording cancelled; temporary frames are being removed.".to_string();
            write_control_file(&operation.control_path, RecordingControlState::Cancel)?;
        }
    }
    status.cancellable = status.state.cancellable();
    status.updated_at_unix_ms = unix_ms();
    persist_operation_status(&operation, &status)?;
    with_changed(status, true)
}

fn run_fixture_operation(operation: Arc<GifOperation>) -> CaptureResult<GifRecordingStatus> {
    let RecordingSource::Fixture(frames) = &operation.source else {
        return Err(CaptureError::new(
            CaptureErrorKind::Internal,
            "recording_source_mismatch",
            "fixture worker received a platform source",
        ));
    };
    let started = Instant::now();
    let mut sampler = GifFrameSampler::new(operation.config.clone());
    let encoder = spawn_encoder(&operation)?;
    for input in frames {
        if operation.cancel.load(Ordering::Relaxed) {
            break;
        }
        let image = load_fixture_image(Path::new(&input.path))?;
        if let Some(frame) = sampler.push(image, input.timestamp_ms) {
            match encoder.send(frame) {
                FrameSendOutcome::Queued => {}
                FrameSendOutcome::QueueFull => {
                    increment_dropped(&operation, 1, Some("Encoder queue reached its capacity."));
                }
                FrameSendOutcome::Disconnected => {
                    return Err(CaptureError::new(
                        CaptureErrorKind::External,
                        "gif_encoder_stopped",
                        "GIF encoder stopped while fixture frames were being queued",
                    ));
                }
            }
        }
        update_sampler_progress(&operation, &sampler, started);
        if sampler.progress().duration_reached || encoder_frame_limit_reached(&operation) {
            break;
        }
    }
    let encoding = encoder.close_and_join()?;
    finalize_operation(operation, encoding, &sampler, started)
}

#[allow(dead_code, unused_variables, unused_mut, unreachable_code)]
fn run_platform_operation(operation: Arc<GifOperation>) -> CaptureResult<GifRecordingStatus> {
    let RecordingSource::Platform {
        source_id,
        region,
        include_cursor,
    } = &operation.source
    else {
        return Err(CaptureError::new(
            CaptureErrorKind::Internal,
            "recording_source_mismatch",
            "platform worker received fixture frames",
        ));
    };
    let started = Instant::now();
    let mut sampler = GifFrameSampler::new(operation.config.clone());
    let encoder = spawn_encoder(&operation)?;
    let mut was_paused = false;

    #[cfg(target_os = "windows")]
    {
        let (frames, control) = crate::capture::windows::start_frame_stream(
            source_id,
            *region,
            *include_cursor,
            operation.config.fps,
        )?;
        let mut last_frame: Option<RgbaImage> = None;
        loop {
            if operation.cancel.load(Ordering::Relaxed) || operation.stop.load(Ordering::Relaxed) {
                break;
            }
            let now = started.elapsed().as_millis() as u64;
            if operation.pause.load(Ordering::Relaxed) {
                if !was_paused {
                    sampler.pause(now);
                    was_paused = true;
                    set_runtime_state(
                        &operation,
                        GifRecordingState::Paused,
                        "Recording paused; frames are being dropped.",
                    );
                }
            } else if was_paused {
                sampler.resume(now);
                was_paused = false;
                set_runtime_state(&operation, GifRecordingState::Running, "Recording resumed.");
            }
            if sampler.advance(now) && sampler.progress().sampled_frames > 0 {
                break;
            }
            match frames.recv_timeout(WORKER_POLL) {
                Ok(Ok(image)) => last_frame = Some(image),
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if !operation.stop.load(Ordering::Relaxed)
                        && !operation.cancel.load(Ordering::Relaxed)
                    {
                        return Err(CaptureError::new(
                            CaptureErrorKind::External,
                            "capture_stream_closed",
                            "platform capture stream closed before recording stopped",
                        ));
                    }
                    break;
                }
            }
            if let Some(image) = last_frame.as_ref() {
                if let Some(frame) = sampler.push(image.clone(), now) {
                    match encoder.send(frame) {
                        FrameSendOutcome::Queued => {}
                        FrameSendOutcome::QueueFull => {
                            increment_dropped(
                                &operation,
                                1,
                                Some("Encoder queue reached its capacity."),
                            );
                        }
                        FrameSendOutcome::Disconnected => break,
                    }
                }
                update_sampler_progress(&operation, &sampler, started);
            }
            if encoder_frame_limit_reached(&operation) {
                break;
            }
        }
        control.stop();
    }

    #[cfg(target_os = "macos")]
    {
        let request = json!({
            "sourceId": source_id,
            "region": region,
            "includeCursor": include_cursor,
            "fps": operation.config.fps,
            "durationMs": operation.config.duration_ms,
            "maxWidth": operation.config.max_width,
            "maxHeight": operation.config.max_height,
            "maxFrames": operation.config.max_frames,
            "framesDirectory": operation.operation_dir.join("frames").to_string_lossy(),
            "controlPath": operation.control_path.to_string_lossy(),
        });
        let collected = crate::capture::macos::collect_recording_frames(&request)?;
        let helper_duration_ms = collected.duration_ms;
        let _ = update_operation_status(&operation, |status| {
            status.progress.elapsed_ms = status.progress.elapsed_ms.max(helper_duration_ms);
        });
        if collected.cancelled || operation.cancel.load(Ordering::Relaxed) {
            operation.cancel.store(true, Ordering::Relaxed);
        } else {
            for frame in collected.frames {
                if operation.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let image = load_fixture_image(Path::new(&frame.path))?;
                let sampled = sampler.push_pre_sampled(image, frame.timestamp_ms);
                match encoder.send(sampled) {
                    FrameSendOutcome::Queued => {}
                    FrameSendOutcome::QueueFull => {
                        increment_dropped(
                            &operation,
                            1,
                            Some("Encoder queue reached its capacity."),
                        );
                    }
                    FrameSendOutcome::Disconnected => break,
                }
                update_sampler_progress(&operation, &sampler, started);
                if encoder_frame_limit_reached(&operation) {
                    break;
                }
            }
        }
        if let Some(directory) = collected.frames_directory {
            let _ = fs::remove_dir_all(directory);
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (source_id, region, include_cursor, &mut sampler);
        return Err(CaptureError::unsupported(
            "recording.gif",
            std::env::consts::OS,
        ));
    }

    let encoding = encoder.close_and_join()?;
    finalize_operation(operation, encoding, &sampler, started)
}

fn spawn_encoder(operation: &Arc<GifOperation>) -> CaptureResult<EncoderHandle> {
    let draft_path = operation.operation_dir.join(DRAFT_FILE);
    let file = File::create(&draft_path)?;
    let (sender, receiver) = mpsc::sync_channel::<SampledFrame>(ENCODER_QUEUE_CAPACITY);
    let (result_sender, result_receiver) = mpsc::channel();
    let operation = Arc::clone(operation);
    let thread_name = operation
        .status
        .lock()
        .map(|status| format!("kite-gif-encoder-{}", status.operation_id))
        .unwrap_or_else(|_| "kite-gif-encoder".to_string());
    let join = thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            let cancel = Arc::new(AtomicBool::new(false));
            let mut encoder =
                GifAnimationEncoder::new(file, operation.config.clone(), Arc::clone(&cancel));
            let mut failure = None;
            while let Ok(frame) = receiver.recv() {
                if operation.cancel.load(Ordering::Relaxed) {
                    cancel.store(true, Ordering::Relaxed);
                    failure = Some(CaptureError::new(
                        CaptureErrorKind::Cancelled,
                        "cancelled",
                        "GIF recording was cancelled",
                    ));
                    break;
                }
                match encoder.push_frame(frame) {
                    Ok(true) => set_encoded_progress(
                        &operation,
                        encoder.encoded_frames(),
                        encoder.bytes_written(),
                    ),
                    Ok(false) => break,
                    Err(error) => {
                        cancel.store(true, Ordering::Relaxed);
                        failure = Some(error);
                        break;
                    }
                }
            }
            if operation.cancel.load(Ordering::Relaxed) && failure.is_none() {
                cancel.store(true, Ordering::Relaxed);
                failure = Some(CaptureError::new(
                    CaptureErrorKind::Cancelled,
                    "cancelled",
                    "GIF recording was cancelled",
                ));
            }
            let result = match failure {
                Some(error) => {
                    let _ = fs::remove_file(&draft_path);
                    Err(error)
                }
                None => encoder
                    .finish()
                    .map(|(frames, bytes, width, height)| {
                        set_encoded_progress(&operation, frames, bytes);
                        GifEncodingOutput {
                            path: draft_path.clone(),
                            width,
                            height,
                            frame_count: frames,
                            byte_len: bytes,
                        }
                    })
                    .inspect_err(|_| {
                        let _ = fs::remove_file(&draft_path);
                    }),
            };
            let _ = result_sender.send(result);
        })
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "gif_encoder_spawn_failed",
                format!("could not start GIF encoder thread: {error}"),
            )
        })?;
    Ok(EncoderHandle {
        sender: Some(sender),
        result: result_receiver,
        join,
    })
}

fn finalize_operation(
    operation: Arc<GifOperation>,
    encoding: GifEncodingOutput,
    sampler: &GifFrameSampler,
    started: Instant,
) -> CaptureResult<GifRecordingStatus> {
    if operation.cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&encoding.path);
        let status = update_operation_status(&operation, |status| {
            status.state = GifRecordingState::Cancelled;
            status.cancellable = false;
            status.progress.message =
                "Recording cancelled and temporary frames removed.".to_string();
        })?;
        return Ok(status);
    }
    if encoding.byte_len > operation.config.max_bytes {
        let _ = fs::remove_file(&encoding.path);
        return Err(CaptureError::new(
            CaptureErrorKind::External,
            "gif_size_limit_exceeded",
            format!(
                "encoded GIF exceeded the {} byte limit",
                operation.config.max_bytes
            ),
        ));
    }
    let bytes = fs::read(&encoding.path)?;
    let asset = match operation.output_path.as_deref() {
        Some(output_path) => {
            let final_path = persist_gif_bytes(&bytes, output_path, operation.conflict_policy)?;
            CaptureAsset::from_path(
                &final_path,
                CaptureSource {
                    kind: CaptureSourceKind::Derived,
                    id: Some(operation.config.fps.to_string()),
                    display_name: Some("Kite GIF recording".to_string()),
                },
                1.0,
                None,
            )?
        }
        None => persist_temp_image(
            &bytes,
            "gif",
            CaptureSource {
                kind: CaptureSourceKind::Derived,
                id: None,
                display_name: Some("Kite GIF recording".to_string()),
            },
            1.0,
        )?,
    };
    let _ = fs::remove_file(&encoding.path);
    let _ = fs::remove_dir_all(operation.operation_dir.join("frames"));
    let progress = sampler.progress().clone();
    let status = update_operation_status(&operation, |status| {
        status.state = GifRecordingState::Finished;
        status.cancellable = false;
        status.progress.captured_frames = progress.captured_frames;
        status.progress.sampled_frames = progress.sampled_frames;
        status.progress.missed_frame_intervals = progress.missed_frame_intervals;
        status.progress.encoded_frames = encoding.frame_count;
        status.progress.encoded_bytes = encoding.byte_len;
        status.progress.elapsed_ms = started.elapsed().as_millis() as u64;
        status.progress.message = format!(
            "GIF ready at {}x{} with {} frames.",
            encoding.width, encoding.height, encoding.frame_count
        );
        status.asset = Some(asset);
        status.error = None;
    })?;
    Ok(status)
}

fn mark_failed(operation: &Arc<GifOperation>, error: CaptureError) {
    let _ = fs::remove_file(operation.operation_dir.join(DRAFT_FILE));
    let _ = fs::remove_dir_all(operation.operation_dir.join("frames"));
    let _ = update_operation_status(operation, |status| {
        status.state = if error.kind == CaptureErrorKind::Cancelled {
            GifRecordingState::Cancelled
        } else {
            GifRecordingState::Failed
        };
        status.cancellable = false;
        status.error = Some(error.clone());
        status.progress.message = error.message.clone();
    });
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
#[allow(dead_code)]
fn set_runtime_state(operation: &Arc<GifOperation>, state: GifRecordingState, message: &str) {
    let _ = update_operation_status(operation, |status| {
        status.state = state;
        status.cancellable = state.cancellable();
        status.progress.message = message.to_string();
    });
}

fn set_encoded_progress(operation: &Arc<GifOperation>, encoded_frames: u64, encoded_bytes: u64) {
    let _ = update_operation_status(operation, |status| {
        status.progress.encoded_frames = encoded_frames;
        status.progress.encoded_bytes = encoded_bytes;
    });
}

fn update_sampler_progress(
    operation: &Arc<GifOperation>,
    sampler: &GifFrameSampler,
    started: Instant,
) {
    let progress = sampler.progress().clone();
    let _ = update_operation_status(operation, |status| {
        status.progress.captured_frames = progress.captured_frames;
        status.progress.sampled_frames = progress.sampled_frames;
        status.progress.dropped_frames = progress
            .dropped_paused_frames
            .saturating_add(progress.dropped_interval_frames)
            .saturating_add(progress.out_of_order_frames);
        status.progress.missed_frame_intervals = progress.missed_frame_intervals;
        status.progress.queued_frames = progress
            .sampled_frames
            .saturating_sub(status.progress.encoded_frames);
        status.progress.elapsed_ms = started.elapsed().as_millis() as u64;
    });
}

fn increment_dropped(operation: &Arc<GifOperation>, amount: u64, message: Option<&str>) {
    let _ = update_operation_status(operation, |status| {
        status.progress.dropped_frames = status.progress.dropped_frames.saturating_add(amount);
        if let Some(message) = message {
            status.progress.message = message.to_string();
        }
    });
}

fn encoder_frame_limit_reached(operation: &Arc<GifOperation>) -> bool {
    operation
        .status
        .lock()
        .map(|status| status.progress.encoded_frames >= u64::from(operation.config.max_frames))
        .unwrap_or(false)
}

fn update_operation_status<F>(
    operation: &Arc<GifOperation>,
    update: F,
) -> CaptureResult<GifRecordingStatus>
where
    F: FnOnce(&mut GifRecordingStatus),
{
    let mut status = operation.status.lock().map_err(|_| {
        CaptureError::new(
            CaptureErrorKind::Internal,
            "recording_status_poisoned",
            "GIF recording status lock is poisoned",
        )
    })?;
    update(&mut status);
    status.updated_at_unix_ms = unix_ms();
    status.cancellable = status.state.cancellable();
    persist_operation_status(operation, &status)?;
    Ok(status.clone())
}

fn read_status(operation: &Arc<GifOperation>) -> CaptureResult<GifRecordingStatus> {
    operation
        .status
        .lock()
        .map(|status| status.clone())
        .map_err(|_| {
            CaptureError::new(
                CaptureErrorKind::Internal,
                "recording_status_poisoned",
                "GIF recording status lock is poisoned",
            )
        })
}

fn persist_operation_status(
    operation: &GifOperation,
    status: &GifRecordingStatus,
) -> CaptureResult<()> {
    let path = operation.operation_dir.join(STATUS_FILE);
    let bytes = serde_json::to_vec_pretty(status)?;
    fs::write(path, bytes)?;
    Ok(())
}

fn manager() -> CaptureResult<&'static Mutex<GifRecordingManager>> {
    Ok(RECORDING_MANAGER.get_or_init(|| Mutex::new(GifRecordingManager::default())))
}

fn get_operation(operation_id: &str) -> CaptureResult<Option<Arc<GifOperation>>> {
    let mut manager = manager()?.lock().map_err(|_| manager_poisoned())?;
    if let Some(operation) = manager.operations.get(operation_id) {
        return Ok(Some(Arc::clone(operation)));
    }
    let safe_id = sanitize_operation_id(operation_id)?;
    let operation_dir = default_capture_temp_root()
        .join(OPERATIONS_DIR)
        .join(&safe_id);
    let status_path = operation_dir.join(STATUS_FILE);
    let Ok(bytes) = fs::read(&status_path) else {
        return Ok(None);
    };
    let mut status: GifRecordingStatus = serde_json::from_slice(&bytes).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::Internal,
            "recording_status_invalid",
            format!("could not decode persisted GIF operation status: {error}"),
        )
    })?;
    if !status.state.terminal() {
        status.state = GifRecordingState::Failed;
        status.error = Some(
            CaptureError::new(
                CaptureErrorKind::External,
                "recording_worker_interrupted",
                "GIF recording worker is no longer running in this process",
            )
            .retryable(true)
            .with_recovery(
                "Start a new recording operation; completed operations remain queryable.",
            ),
        );
        status.progress.message = "Recording worker was interrupted.".to_string();
        status.cancellable = false;
    }
    let operation = Arc::new(GifOperation {
        status: Mutex::new(status),
        cancel: AtomicBool::new(true),
        pause: AtomicBool::new(false),
        stop: AtomicBool::new(true),
        operation_dir,
        control_path: default_capture_temp_root()
            .join(OPERATIONS_DIR)
            .join(safe_id)
            .join(CONTROL_FILE),
        source: RecordingSource::Fixture(Vec::new()),
        config: GifRecordingConfig::new(None, None, None, None, None, None)?,
        output_path: None,
        conflict_policy: OutputConflictPolicy::Append,
    });
    persist_operation_status(&operation, &read_status(&operation)?)?;
    manager
        .operations
        .insert(operation_id.to_string(), Arc::clone(&operation));
    Ok(Some(operation))
}

fn load_fixture_image(path: &Path) -> CaptureResult<RgbaImage> {
    let metadata = fs::metadata(path).map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::NotFound,
            "gif_frame_not_found",
            format!(
                "GIF fixture frame is not accessible: {} ({error})",
                path.display()
            ),
        )
    })?;
    if !metadata.is_file() {
        return Err(CaptureError::invalid(
            "gif_frame_not_file",
            format!("GIF fixture frame is not a file: {}", path.display()),
        ));
    }
    let mut reader = image::ImageReader::open(path)
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "gif_frame_decode_failed",
                format!(
                    "could not open GIF fixture frame {}: {error}",
                    path.display()
                ),
            )
        })?
        .with_guessed_format()
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "gif_frame_decode_failed",
                format!(
                    "could not detect GIF fixture frame format {}: {error}",
                    path.display()
                ),
            )
        })?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map(|image| image.into_rgba8())
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "gif_frame_decode_failed",
                format!(
                    "could not decode GIF fixture frame {}: {error}",
                    path.display()
                ),
            )
        })
}

fn persist_gif_bytes(
    bytes: &[u8],
    requested_path: &str,
    conflict_policy: OutputConflictPolicy,
) -> CaptureResult<PathBuf> {
    let requested = PathBuf::from(requested_path);
    let mut target = if requested.is_dir() {
        requested.join(format!("Kite-Recording-{}.gif", unix_ms()))
    } else {
        requested
    };
    if target
        .extension()
        .and_then(|value| value.to_str())
        .is_none()
    {
        target.set_extension("gif");
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let target = unique_gif_path(&target, conflict_policy)?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&target)?;
    use std::io::Write as _;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(target)
}

fn unique_gif_path(target: &Path, conflict_policy: OutputConflictPolicy) -> CaptureResult<PathBuf> {
    if !target.exists() {
        return Ok(target.to_path_buf());
    }
    if conflict_policy == OutputConflictPolicy::Error {
        return Err(CaptureError::new(
            CaptureErrorKind::Conflict,
            "output_conflict",
            format!("GIF output already exists: {}", target.display()),
        )
        .with_recovery("Choose another outputPath or use append conflictPolicy."));
    }
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stem = target
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Kite-Recording".to_string());
    for index in 1..=10_000u32 {
        let candidate = parent.join(format!("{stem}-{index}.gif"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CaptureError::new(
        CaptureErrorKind::Conflict,
        "output_name_exhausted",
        "could not allocate a non-conflicting GIF output name",
    ))
}

fn parse_fixture_frames(
    arguments: &Map<String, Value>,
) -> CaptureResult<Option<Vec<FixtureFrameInput>>> {
    let Some(value) = arguments.get("fixtureFrames") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|error| {
            CaptureError::invalid(
                "invalid_fixture_frames",
                format!("fixtureFrames must contain path and timestampMs entries: {error}"),
            )
        })
}

fn parse_region(arguments: &Map<String, Value>) -> CaptureResult<Option<CaptureRect>> {
    match arguments.get("region") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|error| {
                CaptureError::invalid(
                    "invalid_capture_region",
                    format!("region is invalid: {error}"),
                )
            }),
    }
}

fn parse_conflict_policy(arguments: &Map<String, Value>) -> CaptureResult<OutputConflictPolicy> {
    match optional_string(arguments, "conflictPolicy")? {
        None | Some("") => Ok(OutputConflictPolicy::Append),
        Some("append") => Ok(OutputConflictPolicy::Append),
        Some("error") => Ok(OutputConflictPolicy::Error),
        Some(_) => Err(CaptureError::invalid(
            "invalid_conflict_policy",
            "conflictPolicy must be append or error",
        )),
    }
}

fn optional_string<'a>(
    arguments: &'a Map<String, Value>,
    key: &str,
) -> CaptureResult<Option<&'a str>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.trim())),
        Some(_) => Err(CaptureError::invalid(
            "invalid_arguments",
            format!("{key} must be a string"),
        )),
    }
}

fn required_string<'a>(arguments: &'a Map<String, Value>, key: &str) -> CaptureResult<&'a str> {
    optional_string(arguments, key)?
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CaptureError::invalid(
                "invalid_arguments",
                format!("{key} must be a non-empty string"),
            )
        })
}

fn optional_bool(arguments: &Map<String, Value>, key: &str) -> CaptureResult<Option<bool>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(CaptureError::invalid(
            "invalid_arguments",
            format!("{key} must be a boolean"),
        )),
    }
}

fn optional_u32(arguments: &Map<String, Value>, key: &str) -> CaptureResult<Option<u32>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                CaptureError::invalid(
                    "invalid_arguments",
                    format!("{key} must be a non-negative integer"),
                )
            }),
    }
}

fn optional_u64(arguments: &Map<String, Value>, key: &str) -> CaptureResult<Option<u64>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            CaptureError::invalid(
                "invalid_arguments",
                format!("{key} must be a non-negative integer"),
            )
        }),
    }
}

fn write_control_file(path: &Path, state: RecordingControlState) -> CaptureResult<()> {
    let bytes = serde_json::to_vec(&json!({
        "state": state,
        "updatedAtUnixMs": unix_ms(),
    }))?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(path);
        fs::rename(&temporary, path).map_err(|second| {
            CaptureError::new(
                CaptureErrorKind::External,
                "recording_control_write_failed",
                format!("could not atomically update recording control file: {error}; {second}"),
            )
        })?;
    }
    Ok(())
}

fn with_changed(status: GifRecordingStatus, changed: bool) -> CaptureResult<Value> {
    let mut value = serde_json::to_value(status)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("changed".to_string(), Value::Bool(changed));
    }
    Ok(value)
}

fn operation_not_found(operation_id: &str) -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::NotFound,
        "recording_operation_not_found",
        format!("GIF recording operation was not found: {operation_id}"),
    )
    .with_recovery("Call recording.gif with action=start to create a new operation.")
}

fn invalid_state(status: &GifRecordingStatus, action: &str) -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::Conflict,
        "invalid_operation_state",
        format!(
            "cannot {action} recording operation while it is {:?}",
            status.state
        ),
    )
    .with_details(json!({
        "operationId": status.operation_id,
        "state": status.state,
    }))
}

fn transition_name(transition: &ControlTransition) -> &'static str {
    match transition {
        ControlTransition::Pause => "pause",
        ControlTransition::Resume => "resume",
        ControlTransition::Stop => "stop",
        ControlTransition::Cancel => "cancel",
    }
}

fn manager_poisoned() -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::Internal,
        "recording_manager_poisoned",
        "GIF recording manager lock is poisoned",
    )
}

fn new_operation_id() -> String {
    format!(
        "gif-{}-{}",
        unix_ms(),
        NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn sanitize_operation_id(value: &str) -> CaptureResult<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(CaptureError::invalid(
            "invalid_operation_id",
            "operationId must be 1-128 ASCII letters, digits, '.', '-', or '_'",
        ));
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_ids_reject_path_traversal() {
        assert!(sanitize_operation_id("../escape").is_err());
        assert!(sanitize_operation_id("gif-42_ok").is_ok());
    }

    #[test]
    fn output_conflicts_append_without_overwrite() {
        let root = std::env::temp_dir().join(format!(
            "kite-gif-output-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        let target = root.join("capture.gif");
        fs::write(&target, b"existing").unwrap();
        let appended = persist_gif_bytes(
            b"new",
            target.to_string_lossy().as_ref(),
            OutputConflictPolicy::Append,
        )
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert!(appended.ends_with("capture-1.gif"));
        let _ = fs::remove_dir_all(root);
    }
}
