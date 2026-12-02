//! Windows Graphics Capture backend with GDI compatibility fallbacks.

use std::ffi::c_void;
use std::io::Cursor;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Once};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use image::{ImageFormat, RgbaImage};
use windows::ApplicationModel::DataTransfer::{
    DataPackage, DataRequestedEventArgs, DataTransferManager,
};
use windows::Foundation::TypedEventHandler;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, SoftwareBitmap,
};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_WINDOW_HANDLE, GlobalFree, HANDLE, HGLOBAL, HWND, RECT,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetDIBits,
    GetMonitorInfoW, HDC, HGDIOBJ, HMONITOR, MONITORINFOEXW, RGBQUAD, ROP_CODE, ReleaseDC, SRCCOPY,
    SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Shell::IDataTransferManagerInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetSystemMetrics, GetWindowDisplayAffinity, GetWindowRect,
    HWND_MESSAGE, IsIconic, PW_RENDERFULLCONTENT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};
use windows_capture::capture::{
    CaptureControl, CaptureControlError, Context, GraphicsCaptureApiError,
    GraphicsCaptureApiHandler,
};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings, TryIntoCaptureItemWithType,
};
use windows_capture::window::Window;

use super::asset::{CaptureAsset, CaptureSource, CaptureSourceKind, normalized_path};
use super::model::{CaptureError, CaptureErrorKind, CaptureResult};
use super::ocr::{
    OcrLanguage, RawOcrLine, RawOcrRect, RawOcrRegion, RawOcrResult, ocr_backend_error,
};
use super::source::{CapturePermission, CaptureRect, CaptureSourceDescriptor};
use super::temp::{create_unique_file, default_capture_temp_root, persist_temp_image};

const WGC_WAIT_TIMEOUT: Duration = Duration::from_secs(4);
const WGC_STREAM_FRAME_CAPACITY: usize = 2;
const WGC_STREAM_POLL_INTERVAL: Duration = Duration::from_millis(25);
const THUMBNAIL_WIDTH: u32 = 320;
const THUMBNAIL_HEIGHT: u32 = 180;
const WINDOWS_SHARE_TITLE: &str = "Kite screenshot";

static DPI_AWARENESS: Once = Once::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParsedSource {
    Display,
    Window(HWND),
    VirtualDesktop,
}

#[derive(Clone, Debug)]
pub(crate) struct CaptureImageRequest {
    pub source_id: String,
    pub region: Option<CaptureRect>,
    pub include_cursor: bool,
    pub delay_ms: u64,
    pub timeout: Duration,
}

pub(crate) struct CaptureImageResult {
    pub asset: CaptureAsset,
    pub permission: CapturePermission,
}

/// Keep this handle alive while consuming frames. Dropping it requests a stop.
#[derive(Debug)]
pub(crate) struct FrameStreamControl {
    stop_requested: Arc<AtomicBool>,
    worker: Thread,
}

impl FrameStreamControl {
    /// Requests an asynchronous stop without waiting for Windows to tear down capture.
    pub(crate) fn stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
        self.worker.unpark();
    }
}

impl Drop for FrameStreamControl {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn enumerate_sources(
    include_thumbnails: bool,
) -> CaptureResult<Vec<CaptureSourceDescriptor>> {
    ensure_dpi_awareness();
    let mut sources = Vec::new();
    let monitors = Monitor::enumerate()
        .map_err(|error| capture_failed("capture_source_enumeration_failed", error.to_string()))?;

    for (index, monitor) in monitors.into_iter().enumerate() {
        let device_name = monitor
            .device_name()
            .unwrap_or_else(|_| format!("DISPLAY{}", index + 1));
        let bounds = monitor_bounds(monitor).ok_or_else(|| {
            capture_failed(
                "capture_source_enumeration_failed",
                format!("failed to read bounds for {device_name}"),
            )
        })?;
        let display_name = monitor
            .name()
            .ok()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("显示器 {}", index + 1));
        let scale_factor = monitor_scale_factor(monitor);
        let thumbnail_path = include_thumbnails
            .then(|| thumbnail_for_monitor(monitor, scale_factor))
            .flatten();
        sources.push(CaptureSourceDescriptor {
            id: format!("display:{device_name}"),
            kind: CaptureSourceKind::Display,
            name: display_name,
            display_bounds: Some(bounds),
            scale_factor,
            thumbnail_path,
            permission: CapturePermission::Unknown,
            process_id: None,
        });
    }

    for window in Window::enumerate()
        .map_err(|error| capture_failed("capture_source_enumeration_failed", error.to_string()))?
    {
        let hwnd = HWND(window.as_raw_hwnd());
        if unsafe { IsIconic(hwnd).as_bool() } || is_cloaked(hwnd) {
            continue;
        }
        let title = window.title().unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let Some(rect) = window_capture_rect(window) else {
            continue;
        };
        if rect.width < 2 || rect.height < 2 {
            continue;
        }
        let scale_factor = window.monitor().map(monitor_scale_factor).unwrap_or(1.0);
        let process_id = window.process_id().ok();
        let thumbnail_path = include_thumbnails
            .then(|| thumbnail_for_window(window, rect))
            .flatten();
        sources.push(CaptureSourceDescriptor {
            id: window_source_id(hwnd),
            kind: CaptureSourceKind::Window,
            name: title,
            display_bounds: Some(rect),
            scale_factor,
            thumbnail_path,
            permission: CapturePermission::Unknown,
            process_id,
        });
    }

    Ok(sources)
}

pub(crate) fn capture_image(request: CaptureImageRequest) -> CaptureResult<CaptureImageResult> {
    let timeout = request.timeout.max(Duration::from_millis(1));
    let (sender, receiver) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    thread::Builder::new()
        .name("kite-capture-image".into())
        .spawn(move || {
            let _ = sender.send(capture_image_inner(request, &worker_cancelled));
        })
        .map_err(|error| {
            capture_failed(
                "capture_worker_start_failed",
                format!("failed to start the Windows capture worker: {error}"),
            )
        })?;

    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::Release);
            Err(capture_timeout(
                "Windows capture did not finish before the execution deadline",
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(capture_failed(
            "capture_worker_failed",
            "Windows capture worker exited without returning a result",
        )),
    }
}

fn capture_image_inner(
    request: CaptureImageRequest,
    cancelled: &AtomicBool,
) -> CaptureResult<CaptureImageResult> {
    ensure_dpi_awareness();
    if request.delay_ms > 0 {
        let delay = Duration::from_millis(request.delay_ms.min(60_000));
        if delay >= request.timeout {
            thread::sleep(request.timeout);
            return Err(capture_timeout(
                "Windows capture delay consumed the execution deadline",
            ));
        }
        thread::sleep(delay);
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(capture_timeout(
            "Windows capture deadline expired before capture",
        ));
    }
    let parsed = parse_source_id(&request.source_id)?;
    let (mut image, source, scale_factor) = match parsed {
        ParsedSource::Display => {
            let monitor = find_monitor(&request.source_id)?;
            let scale_factor = monitor_scale_factor(monitor);
            let image = capture_monitor(monitor, request.include_cursor)?;
            (
                image,
                CaptureSource {
                    kind: CaptureSourceKind::Display,
                    id: Some(request.source_id.clone()),
                    display_name: monitor.name().ok(),
                },
                scale_factor,
            )
        }
        ParsedSource::Window(hwnd) => {
            let window = Window::from_raw_hwnd(hwnd.0);
            let scale_factor = window.monitor().map(monitor_scale_factor).unwrap_or(1.0);
            let image = capture_window(window, request.include_cursor)?;
            (
                image,
                CaptureSource {
                    kind: CaptureSourceKind::Window,
                    id: Some(request.source_id.clone()),
                    display_name: window.title().ok(),
                },
                scale_factor,
            )
        }
        ParsedSource::VirtualDesktop => {
            let bounds = virtual_desktop_bounds()?;
            let region = request.region.ok_or_else(|| {
                CaptureError::invalid(
                    "capture_region_required",
                    "region:virtual-desktop requires a region",
                )
            })?;
            let clipped = region.intersection(bounds).ok_or_else(|| {
                CaptureError::invalid(
                    "capture_region_out_of_bounds",
                    "region does not intersect the virtual desktop",
                )
            })?;
            (
                capture_screen_rect(clipped)?,
                CaptureSource {
                    kind: CaptureSourceKind::Region,
                    id: Some(request.source_id.clone()),
                    display_name: Some("Virtual desktop".to_string()),
                },
                1.0,
            )
        }
    };

    if parsed != ParsedSource::VirtualDesktop
        && let Some(region) = request.region
    {
        image = crop_local_region(image, region)?;
    }

    if image.width() == 0 || image.height() == 0 {
        return Err(capture_failed(
            "capture_empty_frame",
            "capture returned an empty frame",
        ));
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(capture_timeout(
            "Windows capture deadline expired before the result could be committed",
        ));
    }
    let bytes = encode_png(&image)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(capture_timeout(
            "Windows capture deadline expired while encoding the result",
        ));
    }
    let asset = persist_temp_image(&bytes, "png", source, scale_factor)?;
    Ok(CaptureImageResult {
        asset,
        permission: CapturePermission::Granted,
    })
}

/// Starts Windows Graphics Capture without waiting for device or session setup.
/// The optional region uses source-local pixels. FPS caps delivery; unchanged sources
/// may produce no new frame. If the receiver falls behind, new frames are dropped.
/// Setup and capture failures arrive as a terminal `Err` after queued frames.
/// Stopping closes the channel after queued frames, without a terminal error.
pub(crate) fn start_frame_stream(
    source_id: &str,
    region: Option<CaptureRect>,
    include_cursor: bool,
    fps: u32,
) -> CaptureResult<(Receiver<CaptureResult<RgbaImage>>, FrameStreamControl)> {
    if fps == 0 {
        return Err(CaptureError::invalid(
            "invalid_capture_fps",
            "fps must be greater than zero",
        ));
    }
    let frame_interval = Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(fps)));
    let (sender, receiver) = mpsc::sync_channel(WGC_STREAM_FRAME_CAPACITY);
    let stop_requested = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop_requested);
    let source_id = source_id.to_owned();
    let worker = thread::Builder::new()
        .name("kite-wgc-stream".into())
        .spawn(move || {
            if worker_stop.load(Ordering::Acquire) {
                return;
            }
            let flags = FrameStreamFlags {
                sender: sender.clone(),
                window: None,
                region,
                frame_interval,
            };
            if let Err(error) = run_frame_stream(&source_id, include_cursor, flags, &worker_stop) {
                // Windows capture has already stopped. Preserve a terminal error even if
                // the frame queue is full, unless the consumer stops or disconnects.
                let mut terminal = Err(error);
                while !worker_stop.load(Ordering::Acquire) {
                    match sender.try_send(terminal) {
                        Err(TrySendError::Full(pending)) => terminal = pending,
                        Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                    }
                    thread::park_timeout(WGC_STREAM_POLL_INTERVAL);
                }
            }
        })
        .map_err(|error| capture_failed("wgc_capture_worker_start_failed", error.to_string()))?;
    Ok((
        receiver,
        FrameStreamControl {
            stop_requested,
            worker: worker.thread().clone(),
        },
    ))
}

pub(crate) fn copy_image_to_clipboard(bytes: &[u8]) -> CaptureResult<()> {
    let clipboard_format = clipboard_image_format(bytes)?;
    let image = image::load_from_memory_with_format(bytes, clipboard_format.image_format)
        .map_err(CaptureError::from)?
        .into_rgba8();
    let dib = dib_bytes(&image)?;
    let native_formats = clipboard_format
        .clipboard_names
        .iter()
        .map(|name| register_clipboard_format(name))
        .collect::<CaptureResult<Vec<_>>>()?;
    let _clipboard = ClipboardGuard::open().ok_or_else(|| {
        CaptureError::new(
            CaptureErrorKind::External,
            "clipboard_unavailable",
            "the Windows clipboard is busy or unavailable",
        )
        .retryable(true)
        .with_recovery("Close the application holding the clipboard and retry.")
    })?;
    unsafe { EmptyClipboard() }.map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::External,
            "clipboard_write_failed",
            format!("failed to clear the Windows clipboard: {error}"),
        )
        .retryable(true)
    })?;
    set_clipboard_bytes(&dib, CF_DIB.0 as u32)?;
    for format in native_formats {
        set_clipboard_bytes(bytes, format)?;
    }
    Ok(())
}

pub(crate) fn copy_text_to_clipboard(text: &str) -> CaptureResult<()> {
    if text.is_empty() {
        return Err(CaptureError::invalid(
            "empty_clipboard_text",
            "clipboard text must not be empty",
        ));
    }
    let mut utf16 = text.encode_utf16().collect::<Vec<_>>();
    utf16.push(0);
    let bytes = unsafe {
        std::slice::from_raw_parts(
            utf16.as_ptr().cast::<u8>(),
            utf16.len() * std::mem::size_of::<u16>(),
        )
    };
    let _clipboard = ClipboardGuard::open().ok_or_else(|| {
        CaptureError::new(
            CaptureErrorKind::External,
            "clipboard_unavailable",
            "the Windows clipboard is busy or unavailable",
        )
        .retryable(true)
        .with_recovery("Close the application holding the clipboard and retry.")
    })?;
    unsafe { EmptyClipboard() }.map_err(|error| {
        CaptureError::new(
            CaptureErrorKind::External,
            "clipboard_write_failed",
            format!("failed to clear the Windows clipboard: {error}"),
        )
        .retryable(true)
    })?;
    set_clipboard_bytes(bytes, CF_UNICODETEXT.0 as u32)
}

pub(crate) fn ocr_languages() -> CaptureResult<Vec<OcrLanguage>> {
    let languages = OcrEngine::AvailableRecognizerLanguages().map_err(|error| {
        ocr_backend_error(
            "ocr_engine_unavailable",
            format!("Windows OCR is unavailable: {error}"),
            false,
        )
    })?;
    let mut result = Vec::new();
    for language in languages {
        let tag = language
            .LanguageTag()
            .map(|value| value.to_string())
            .unwrap_or_default();
        if tag.is_empty() {
            continue;
        }
        let name = language
            .DisplayName()
            .map(|value| value.to_string())
            .unwrap_or_else(|_| tag.clone());
        result.push(OcrLanguage { tag, name });
    }
    result.sort_by(|left, right| left.tag.cmp(&right.tag));
    Ok(result)
}

pub(crate) fn recognize_ocr(bytes: &[u8], languages: &[String]) -> CaptureResult<RawOcrResult> {
    let bitmap = decode_ocr_bitmap(bytes)?;
    let engine = create_ocr_engine(languages)?;
    let language = engine
        .RecognizerLanguage()
        .ok()
        .and_then(|language| language.LanguageTag().ok())
        .map(|value| value.to_string());
    let result = engine
        .RecognizeAsync(&bitmap)
        .and_then(|operation| operation.join())
        .map_err(|error| {
            ocr_backend_error(
                "ocr_recognition_failed",
                format!("Windows OCR recognition failed: {error}"),
                true,
            )
        })?;
    let mut lines = Vec::new();
    let ocr_lines = result.Lines().map_err(|error| {
        ocr_backend_error(
            "ocr_recognition_failed",
            format!("Windows OCR returned no readable lines: {error}"),
            true,
        )
    })?;
    for line in ocr_lines {
        let text = line
            .Text()
            .map(|value| value.to_string())
            .unwrap_or_default();
        let mut regions = Vec::new();
        if let Ok(words) = line.Words() {
            for word in words {
                let text = word
                    .Text()
                    .map(|value| value.to_string())
                    .unwrap_or_default();
                let rect = word.BoundingRect().unwrap_or_default();
                regions.push(RawOcrRegion {
                    text,
                    confidence: None,
                    bounding_box: RawOcrRect {
                        x: rect.X as f64,
                        y: rect.Y as f64,
                        width: rect.Width.max(0.0) as f64,
                        height: rect.Height.max(0.0) as f64,
                    },
                });
            }
        }
        let bounding_box = union_raw_regions(&regions);
        lines.push(RawOcrLine {
            text,
            confidence: None,
            bounding_box,
            regions,
        });
    }
    Ok(RawOcrResult { language, lines })
}

fn create_ocr_engine(languages: &[String]) -> CaptureResult<OcrEngine> {
    if languages.is_empty() {
        return OcrEngine::TryCreateFromUserProfileLanguages().map_err(|error| {
            ocr_backend_error(
                "ocr_engine_unavailable",
                format!("no Windows OCR language is available: {error}"),
                false,
            )
        });
    }
    for tag in languages {
        let language = Language::CreateLanguage(&HSTRING::from(tag.as_str())).map_err(|error| {
            ocr_backend_error(
                "invalid_ocr_language",
                format!("invalid Windows OCR language {tag}: {error}"),
                false,
            )
        })?;
        let supported = OcrEngine::IsLanguageSupported(&language).unwrap_or(false);
        if supported && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&language) {
            return Ok(engine);
        }
    }
    Err(ocr_backend_error(
        "ocr_language_unsupported",
        format!(
            "none of the requested Windows OCR languages are installed: {}",
            languages.join(", ")
        ),
        false,
    ))
}

fn decode_ocr_bitmap(bytes: &[u8]) -> CaptureResult<SoftwareBitmap> {
    let stream = InMemoryRandomAccessStream::new().map_err(|error| {
        ocr_backend_error(
            "ocr_image_stream_failed",
            format!("cannot create the Windows OCR image stream: {error}"),
            true,
        )
    })?;
    let writer = DataWriter::new().map_err(|error| {
        ocr_backend_error(
            "ocr_image_stream_failed",
            format!("cannot create the Windows OCR data writer: {error}"),
            true,
        )
    })?;
    writer.WriteBytes(bytes).map_err(|error| {
        ocr_backend_error(
            "ocr_image_stream_failed",
            format!("cannot write the Windows OCR image: {error}"),
            true,
        )
    })?;
    let buffer = writer.DetachBuffer().map_err(|error| {
        ocr_backend_error(
            "ocr_image_stream_failed",
            format!("cannot detach the Windows OCR image buffer: {error}"),
            true,
        )
    })?;
    stream
        .WriteAsync(&buffer)
        .and_then(|operation| operation.join())
        .map_err(|error| {
            ocr_backend_error(
                "ocr_image_stream_failed",
                format!("cannot upload the Windows OCR image: {error}"),
                true,
            )
        })?;
    stream.Seek(0).map_err(|error| {
        ocr_backend_error(
            "ocr_image_stream_failed",
            format!("cannot rewind the Windows OCR image stream: {error}"),
            true,
        )
    })?;
    let decoder = BitmapDecoder::CreateAsync(&stream)
        .and_then(|operation| operation.join())
        .map_err(|error| {
            ocr_backend_error(
                "image_decode_failed",
                format!("cannot decode the Windows OCR image: {error}"),
                false,
            )
        })?;
    let bitmap = decoder
        .GetSoftwareBitmapAsync()
        .and_then(|operation| operation.join())
        .map_err(|error| {
            ocr_backend_error(
                "image_decode_failed",
                format!("cannot read the Windows OCR bitmap: {error}"),
                false,
            )
        })?;
    SoftwareBitmap::ConvertWithAlpha(
        &bitmap,
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Premultiplied,
    )
    .map_err(|error| {
        ocr_backend_error(
            "image_decode_failed",
            format!("cannot convert the Windows OCR bitmap: {error}"),
            false,
        )
    })
}

fn union_raw_regions(regions: &[RawOcrRegion]) -> Option<RawOcrRect> {
    let first = regions.first()?.bounding_box;
    let mut min_x = first.x;
    let mut min_y = first.y;
    let mut max_x = first.x + first.width;
    let mut max_y = first.y + first.height;
    for region in regions.iter().skip(1) {
        min_x = min_x.min(region.bounding_box.x);
        min_y = min_y.min(region.bounding_box.y);
        max_x = max_x.max(region.bounding_box.x + region.bounding_box.width);
        max_y = max_y.max(region.bounding_box.y + region.bounding_box.height);
    }
    Some(RawOcrRect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    })
}

pub(crate) fn share_image_to_system(bytes: &[u8], window_handle: u64) -> CaptureResult<()> {
    if window_handle == 0 {
        return Err(CaptureError::new(
            CaptureErrorKind::Unsupported,
            "unsupported_platform_backend",
            "output.share requires a host window on Windows",
        )
        .with_recovery("Invoke system sharing from the Kite capture editor window.")
        .with_details(serde_json::json!({
            "capability": "output.share",
            "platform": "windows",
            "reason": "window_required",
        })));
    }
    let hwnd = HWND(window_handle as usize as *mut c_void);
    let interop: IDataTransferManagerInterop =
        windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>().map_err(
            |error| {
                share_ui_error(format!(
                    "Windows system sharing is unavailable on this system: {error}"
                ))
            },
        )?;
    let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd) }.map_err(|error| {
        share_ui_error(format!(
            "cannot attach Windows system sharing to the Kite window: {error}"
        ))
    })?;
    let stream_reference = png_stream_reference(bytes)?;
    let handler =
        TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(move |_, args| {
            let args = args.ok()?;
            let request = args.Request()?;
            let data = request.Data()?;
            configure_share_package(&data, &stream_reference)?;
            Ok(())
        });
    let token = manager.DataRequested(&handler).map_err(|error| {
        share_ui_error(format!(
            "cannot register the Windows share payload: {error}"
        ))
    })?;
    if let Err(error) = unsafe { interop.ShowShareUIForWindow(hwnd) } {
        let _ = manager.RemoveDataRequested(token);
        return Err(share_ui_error(format!(
            "cannot open the Windows system share UI: {error}"
        )));
    }
    Ok(())
}

fn configure_share_package(
    data: &DataPackage,
    stream_reference: &RandomAccessStreamReference,
) -> windows::core::Result<()> {
    data.Properties()?
        .SetTitle(&HSTRING::from(WINDOWS_SHARE_TITLE))?;
    data.SetBitmap(stream_reference)?;
    Ok(())
}

fn png_stream_reference(bytes: &[u8]) -> CaptureResult<RandomAccessStreamReference> {
    let stream = InMemoryRandomAccessStream::new().map_err(|error| {
        share_ui_error(format!("cannot create the Windows share stream: {error}"))
    })?;
    let writer = DataWriter::new().map_err(|error| {
        share_ui_error(format!("cannot create the Windows share writer: {error}"))
    })?;
    writer.WriteBytes(bytes).map_err(|error| {
        share_ui_error(format!("cannot write the Windows share image: {error}"))
    })?;
    let buffer = writer.DetachBuffer().map_err(|error| {
        share_ui_error(format!(
            "cannot detach the Windows share image buffer: {error}"
        ))
    })?;
    stream
        .WriteAsync(&buffer)
        .and_then(|operation| operation.join())
        .map_err(|error| {
            share_ui_error(format!("cannot upload the Windows share image: {error}"))
        })?;
    stream.Seek(0).map_err(|error| {
        share_ui_error(format!("cannot rewind the Windows share image: {error}"))
    })?;
    RandomAccessStreamReference::CreateFromStream(&stream).map_err(|error| {
        share_ui_error(format!(
            "cannot prepare the Windows share image reference: {error}"
        ))
    })
}

fn share_ui_error(message: impl Into<String>) -> CaptureError {
    CaptureError::new(CaptureErrorKind::External, "share_ui_unavailable", message)
        .retryable(true)
        .with_recovery(
            "Verify Windows sharing is enabled, then retry from the Kite capture editor.",
        )
}

fn ensure_dpi_awareness() {
    DPI_AWARENESS.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

fn parse_source_id(source_id: &str) -> CaptureResult<ParsedSource> {
    if source_id == "region:virtual-desktop" {
        return Ok(ParsedSource::VirtualDesktop);
    }
    if source_id.starts_with("display:") {
        return Ok(ParsedSource::Display);
    }
    if let Some(raw) = source_id.strip_prefix("window:") {
        let value = usize::from_str_radix(raw, 16).map_err(|_| {
            CaptureError::invalid(
                "invalid_capture_source",
                "window source id is not valid hex",
            )
        })?;
        if value == 0 {
            return Err(CaptureError::invalid(
                "invalid_capture_source",
                "window source id must not be zero",
            ));
        }
        return Ok(ParsedSource::Window(HWND(value as *mut c_void)));
    }
    Err(CaptureError::invalid(
        "invalid_capture_source",
        format!("unsupported capture source id: {source_id}"),
    ))
}

fn window_source_id(hwnd: HWND) -> String {
    format!("window:{:x}", hwnd.0 as usize)
}

fn find_monitor(source_id: &str) -> CaptureResult<Monitor> {
    let device = source_id.strip_prefix("display:").unwrap_or(source_id);
    Monitor::enumerate()
        .map_err(|error| capture_failed("capture_source_enumeration_failed", error.to_string()))?
        .into_iter()
        .find(|monitor| monitor.device_name().ok().as_deref() == Some(device))
        .ok_or_else(|| {
            CaptureError::new(
                CaptureErrorKind::NotFound,
                "capture_source_not_found",
                format!("display source is no longer available: {source_id}"),
            )
            .retryable(true)
            .with_recovery("Refresh capture sources and retry.")
        })
}

fn monitor_bounds(monitor: Monitor) -> Option<CaptureRect> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !unsafe {
        GetMonitorInfoW(
            HMONITOR(monitor.as_raw_hmonitor()),
            &mut info as *mut MONITORINFOEXW as *mut _,
        )
    }
    .as_bool()
    {
        return None;
    }
    rect_to_capture_rect(info.monitorInfo.rcMonitor)
}

fn monitor_scale_factor(monitor: Monitor) -> f64 {
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let result = unsafe {
        GetDpiForMonitor(
            HMONITOR(monitor.as_raw_hmonitor()),
            MDT_EFFECTIVE_DPI,
            &mut dpi_x,
            &mut dpi_y,
        )
    };
    if result.is_ok() && dpi_x > 0 {
        dpi_x as f64 / 96.0
    } else {
        1.0
    }
}

fn window_capture_rect(window: Window) -> Option<CaptureRect> {
    let hwnd = HWND(window.as_raw_hwnd());
    let mut rect = RECT::default();
    let dwm_result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            size_of::<RECT>() as u32,
        )
    };
    if dwm_result.is_err() {
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    }
    rect_to_capture_rect(rect)
}

fn rect_to_capture_rect(rect: RECT) -> Option<CaptureRect> {
    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    (width > 0 && height > 0).then_some(CaptureRect {
        x: rect.left,
        y: rect.top,
        width: width as u32,
        height: height as u32,
    })
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

fn thumbnail_for_monitor(monitor: Monitor, _scale_factor: f64) -> Option<String> {
    let image = capture_monitor(monitor, false).ok()?;
    save_thumbnail(image)
}

fn thumbnail_for_window(window: Window, rect: CaptureRect) -> Option<String> {
    if window_protection(HWND(window.as_raw_hwnd())).ok()? != WindowProtection::Capturable {
        return None;
    }
    let image = capture_window_print(HWND(window.as_raw_hwnd()), rect).ok()?;
    save_thumbnail(image)
}

fn save_thumbnail(image: RgbaImage) -> Option<String> {
    let thumbnail = image::imageops::thumbnail(&image, THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT);
    let bytes = encode_png(&thumbnail).ok()?;
    let path = create_unique_file(&default_capture_temp_root(), "thumbnail", "png", &bytes).ok()?;
    Some(normalized_path(&path))
}

fn capture_monitor(monitor: Monitor, include_cursor: bool) -> CaptureResult<RgbaImage> {
    match capture_monitor_wgc(monitor, include_cursor) {
        Ok(image) => Ok(image),
        Err(wgc_error) => {
            let rect = monitor_bounds(monitor).ok_or_else(|| {
                capture_failed(
                    "capture_failed",
                    format!("display bounds unavailable after WGC failed: {wgc_error}"),
                )
            })?;
            capture_screen_rect(rect).map_err(|gdi_error| {
                capture_failed(
                    "capture_failed",
                    format!("WGC failed ({wgc_error}); BitBlt fallback failed ({gdi_error})"),
                )
            })
        }
    }
}

fn capture_window(window: Window, include_cursor: bool) -> CaptureResult<RgbaImage> {
    let hwnd = HWND(window.as_raw_hwnd());
    capturable_window_rect(window)?;
    match capture_window_wgc(window, include_cursor) {
        Ok(image) => Ok(image),
        Err(wgc_error) if !wgc_error_is_fallback_eligible(&wgc_error) => Err(wgc_error),
        Err(wgc_error) => {
            // Re-check the live window before compatibility capture. A window can close or
            // become protected after the WGC attempt starts, and neither case is safe to
            // downgrade into a desktop or stale frame.
            let rect = capturable_window_rect(window)?;
            capture_window_print(hwnd, rect).map_err(|print_error| {
                capture_failed(
                    "window_capture_failed",
                    format!(
                        "WGC failed ({wgc_error}); PrintWindow compatibility fallback failed ({print_error})"
                    ),
                )
            })
        }
    }
}

fn capturable_window_rect(window: Window) -> CaptureResult<CaptureRect> {
    match window_protection(HWND(window.as_raw_hwnd()))? {
        WindowProtection::Capturable => {}
        WindowProtection::Protected => return Err(protected_content()),
    }
    window_capture_rect(window).ok_or_else(|| {
        CaptureError::new(
            CaptureErrorKind::NotFound,
            "capture_source_not_found",
            "window bounds are no longer available",
        )
        .retryable(true)
    })
}

fn capture_monitor_wgc(monitor: Monitor, include_cursor: bool) -> CaptureResult<RgbaImage> {
    one_shot_wgc(monitor, include_cursor, "display")
}

fn capture_window_wgc(window: Window, include_cursor: bool) -> CaptureResult<RgbaImage> {
    one_shot_wgc(window, include_cursor, "window")
}

fn one_shot_wgc<T>(
    item: T,
    include_cursor: bool,
    source_kind: &'static str,
) -> CaptureResult<RgbaImage>
where
    T: TryIntoCaptureItemWithType + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    let settings = Settings::new(
        item,
        cursor_capture_settings(include_cursor),
        // Defaults intentionally avoid optional session properties that are absent on
        // older Windows 10 Graphics Capture implementations. In particular, do not opt
        // into secondary-window or minimum-update-interval settings for one-shot capture.
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        OneShotFlags { sender },
    );
    let deadline = Instant::now() + WGC_WAIT_TIMEOUT;
    let control = start_one_shot_capture(settings, source_kind, deadline)?;
    let remaining = deadline.saturating_duration_since(Instant::now());
    match receiver.recv_timeout(remaining) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            stop_capture_in_background(control, "kite-wgc-oneshot-stop");
            Err(wgc_first_frame_timeout())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            stop_capture_in_background(control, "kite-wgc-oneshot-stop");
            Err(capture_failed(
                "capture_failed",
                "Windows Graphics Capture stopped before delivering a frame",
            ))
        }
    }
}

fn start_one_shot_capture<T>(
    settings: Settings<OneShotFlags, T>,
    source_kind: &'static str,
    deadline: Instant,
) -> CaptureResult<CaptureControl<OneShotCapture, CaptureError>>
where
    T: TryIntoCaptureItemWithType + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("kite-wgc-oneshot-start".into())
        .spawn(move || {
            let result = OneShotCapture::start_free_threaded(settings)
                .map_err(|error| map_wgc_start_error(source_kind, error.to_string()));
            if let Err(error) = sender.send(result)
                && let Ok(control) = error.0
            {
                let _ = control.stop();
            }
        })
        .map_err(|error| {
            capture_failed(
                "wgc_capture_worker_start_failed",
                format!("failed to start the WGC capture worker: {error}"),
            )
        })?;

    receive_capture_control(
        receiver,
        deadline,
        "Windows Graphics Capture startup did not finish before the deadline",
    )
}

fn cursor_capture_settings(include_cursor: bool) -> CursorCaptureSettings {
    if include_cursor {
        CursorCaptureSettings::WithCursor
    } else {
        CursorCaptureSettings::WithoutCursor
    }
}

fn run_frame_stream(
    source_id: &str,
    include_cursor: bool,
    mut flags: FrameStreamFlags,
    stop_requested: &AtomicBool,
) -> CaptureResult<()> {
    ensure_dpi_awareness();
    match parse_source_id(source_id)? {
        ParsedSource::Display => stream_wgc(
            find_monitor(source_id)?,
            include_cursor,
            "display",
            flags,
            stop_requested,
        ),
        ParsedSource::Window(hwnd) => {
            let window = Window::from_raw_hwnd(hwnd.0);
            capturable_window_rect(window)?;
            flags.window = Some(window);
            stream_wgc(window, include_cursor, "window", flags, stop_requested)
        }
        ParsedSource::VirtualDesktop => Err(CaptureError::invalid(
            "invalid_capture_source",
            "Windows frame streams require a display or window source",
        )),
    }
}

fn stream_wgc<T: TryIntoCaptureItemWithType + Send + 'static>(
    item: T,
    include_cursor: bool,
    source_kind: &'static str,
    flags: FrameStreamFlags,
    stop_requested: &AtomicBool,
) -> CaptureResult<()> {
    if stop_requested.load(Ordering::Acquire) {
        return Ok(());
    }
    let deadline = Instant::now() + WGC_WAIT_TIMEOUT;
    let settings = Settings::new(
        item,
        cursor_capture_settings(include_cursor),
        // Keep compatibility settings at their platform defaults. Frame-rate limiting is
        // performed in the frame callback, so WGC never depends on SetMinUpdateInterval or
        // IncludeSecondaryWindows being available on the host Windows version.
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        flags,
    );
    let control = start_frame_stream_capture(settings, source_kind, deadline)?;
    let mut awaiting_first_frame = Some(control.callback());
    while !stop_requested.load(Ordering::Acquire) {
        if control.is_finished() {
            return match control.wait() {
                Err(CaptureControlError::GraphicsCaptureApiError(
                    GraphicsCaptureApiError::FrameHandlerError(error),
                )) => Err(error),
                Err(error) => Err(capture_failed("wgc_frame_stream_failed", error.to_string())),
                Ok(()) => Err(capture_failed(
                    "wgc_frame_stream_failed",
                    "Windows Graphics Capture stopped unexpectedly",
                )),
            };
        }
        if let Some(callback) = &awaiting_first_frame
            && let Some(has_frame) = callback
                .try_lock()
                .map(|handler| handler.delivered_first_frame)
        {
            if has_frame {
                awaiting_first_frame = None;
            } else if Instant::now() >= deadline {
                stop_capture_in_background(control, "kite-wgc-stream-start-stop");
                return Err(wgc_first_frame_timeout());
            }
        }
        thread::park_timeout(WGC_STREAM_POLL_INTERVAL);
    }
    stop_capture_in_background(control, "kite-wgc-stream-stop");
    Ok(())
}

fn start_frame_stream_capture<T>(
    settings: Settings<FrameStreamFlags, T>,
    source_kind: &'static str,
    deadline: Instant,
) -> CaptureResult<CaptureControl<FrameStreamCapture, CaptureError>>
where
    T: TryIntoCaptureItemWithType + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("kite-wgc-stream-start".into())
        .spawn(move || {
            let result = FrameStreamCapture::start_free_threaded(settings)
                .map_err(|error| map_wgc_start_error(source_kind, error.to_string()));
            if let Err(error) = sender.send(result)
                && let Ok(control) = error.0
            {
                let _ = control.stop();
            }
        })
        .map_err(|error| {
            capture_failed(
                "wgc_capture_worker_start_failed",
                format!("failed to start the WGC stream worker: {error}"),
            )
        })?;

    receive_capture_control(
        receiver,
        deadline,
        "Windows Graphics Capture stream startup did not finish before the deadline",
    )
}

fn receive_capture_control<T>(
    receiver: Receiver<CaptureResult<CaptureControl<T, CaptureError>>>,
    deadline: Instant,
    timeout_message: &'static str,
) -> CaptureResult<CaptureControl<T, CaptureError>>
where
    T: GraphicsCaptureApiHandler<Error = CaptureError> + Send + 'static,
{
    let remaining = deadline.saturating_duration_since(Instant::now());
    match receiver.recv_timeout(remaining) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(capture_timeout(timeout_message)),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(capture_failed(
            "wgc_capture_worker_failed",
            "Windows Graphics Capture startup worker exited without a result",
        )),
    }
}

fn stop_capture_in_background<T>(
    control: CaptureControl<T, CaptureError>,
    thread_name: &'static str,
) where
    T: GraphicsCaptureApiHandler<Error = CaptureError> + Send + 'static,
{
    let _ = thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            let _ = control.stop();
        });
}

fn wgc_first_frame_timeout() -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::Timeout,
        "timeout",
        "Windows Graphics Capture did not deliver a frame before the deadline",
    )
    .retryable(true)
    .with_recovery("Retry the capture or choose a different source.")
}

fn map_wgc_start_error(source_kind: &str, message: String) -> CaptureError {
    let lower = message.to_ascii_lowercase();
    if lower.contains("access is denied") || lower.contains("0x80070005") {
        capture_permission_denied(
            source_kind,
            format!("Windows denied Graphics Capture access for {source_kind}: {message}"),
        )
    } else {
        capture_failed(
            "wgc_capture_start_failed",
            format!("Windows Graphics Capture failed for {source_kind}: {message}"),
        )
    }
}

struct OneShotFlags {
    sender: Sender<CaptureResult<RgbaImage>>,
}

struct OneShotCapture {
    sender: Option<Sender<CaptureResult<RgbaImage>>>,
}

struct FrameStreamFlags {
    sender: SyncSender<CaptureResult<RgbaImage>>,
    window: Option<Window>,
    region: Option<CaptureRect>,
    frame_interval: Duration,
}

struct FrameStreamCapture {
    flags: FrameStreamFlags,
    last_sample: Option<Instant>,
    delivered_first_frame: bool,
}

impl GraphicsCaptureApiHandler for FrameStreamCapture {
    type Flags = FrameStreamFlags;
    type Error = CaptureError;

    fn new(context: Context<Self::Flags>) -> CaptureResult<Self> {
        Ok(Self {
            flags: context.flags,
            last_sample: None,
            delivered_first_frame: false,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        capture_control: InternalCaptureControl,
    ) -> CaptureResult<()> {
        let now = Instant::now();
        if self
            .last_sample
            .is_some_and(|last| now.duration_since(last) < self.flags.frame_interval)
        {
            return Ok(());
        }
        self.last_sample = Some(now);
        if let Some(window) = self.flags.window {
            match window_protection(HWND(window.as_raw_hwnd()))? {
                WindowProtection::Capturable => {}
                WindowProtection::Protected => return Err(protected_content()),
            }
        }
        let image = frame_to_rgba(frame)?.into_image()?;
        if !self.delivered_first_frame && image_is_fully_transparent_black(&image) {
            // A zeroed first frame can be delivered while the WGC session is warming up.
            // Keep waiting for a real frame; only display affinity may classify it as
            // protected content.
            return Ok(());
        }
        let image = match self.flags.region {
            Some(region) => crop_local_region(image, region)?,
            None => image,
        };
        match self.flags.sender.try_send(Ok(image)) {
            Ok(()) => self.delivered_first_frame = true,
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => capture_control.stop(),
        }
        Ok(())
    }

    fn on_closed(&mut self) -> CaptureResult<()> {
        Err(CaptureError::new(
            CaptureErrorKind::NotFound,
            "capture_source_closed",
            "Windows Graphics Capture source closed during recording",
        )
        .retryable(true))
    }
}

struct WgcFrame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl WgcFrame {
    fn into_image(self) -> CaptureResult<RgbaImage> {
        RgbaImage::from_raw(self.width, self.height, self.rgba).ok_or_else(|| {
            capture_failed(
                "capture_failed",
                "Windows Graphics Capture returned an invalid pixel buffer",
            )
        })
    }
}

impl GraphicsCaptureApiHandler for OneShotCapture {
    type Flags = OneShotFlags;
    type Error = CaptureError;

    fn new(context: Context<Self::Flags>) -> CaptureResult<Self> {
        Ok(Self {
            sender: Some(context.flags.sender),
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        capture_control: InternalCaptureControl,
    ) -> CaptureResult<()> {
        let image = match frame_to_rgba(frame).and_then(WgcFrame::into_image) {
            Ok(image) if image_is_fully_transparent_black(&image) => return Ok(()),
            Ok(image) => image,
            Err(error) => {
                if let Some(sender) = self.sender.take() {
                    let _ = sender.send(Err(error));
                }
                capture_control.stop();
                return Ok(());
            }
        };
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Ok(image));
        }
        capture_control.stop();
        Ok(())
    }

    fn on_closed(&mut self) -> CaptureResult<()> {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Err(CaptureError::new(
                CaptureErrorKind::NotFound,
                "capture_source_closed",
                "Windows Graphics Capture source closed before delivering a frame",
            )
            .retryable(true)));
        }
        Ok(())
    }
}

fn frame_to_rgba(frame: &mut Frame) -> CaptureResult<WgcFrame> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(capture_failed(
            "capture_empty_frame",
            "capture frame has zero dimensions",
        ));
    }
    let color_format = frame.color_format();
    let mut buffer = frame
        .buffer()
        .map_err(|error| capture_failed("capture_failed", error.to_string()))?;
    let bytes = buffer
        .as_nopadding_buffer()
        .map_err(|error| capture_failed("capture_failed", error.to_string()))?;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    match color_format {
        ColorFormat::Rgba8 => rgba.extend_from_slice(bytes),
        ColorFormat::Bgra8 => {
            rgba.reserve(bytes.len());
            for pixel in bytes.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
        }
        ColorFormat::Rgba16F => {
            return Err(capture_failed(
                "unsupported_capture_color_format",
                "HDR RGBA16F frames are not supported by this screenshot path",
            ));
        }
    }
    if rgba.len() != width as usize * height as usize * 4 {
        return Err(capture_failed(
            "capture_failed",
            "Windows Graphics Capture returned an unexpected row pitch",
        ));
    }
    Ok(WgcFrame {
        width,
        height,
        rgba,
    })
}

fn image_is_fully_transparent_black(image: &RgbaImage) -> bool {
    image.pixels().all(|pixel| pixel.0 == [0, 0, 0, 0])
}

fn capture_screen_rect(rect: CaptureRect) -> CaptureResult<RgbaImage> {
    if rect.width == 0 || rect.height == 0 {
        return Err(CaptureError::invalid(
            "invalid_capture_region",
            "capture region must have positive dimensions",
        ));
    }
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Err(capture_failed(
            "capture_screen_dc_failed",
            "failed to acquire the desktop device context",
        ));
    }
    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    if memory.is_invalid() {
        unsafe { ReleaseDC(None, screen) };
        return Err(capture_failed(
            "capture_screen_dc_failed",
            "failed to create a compatible capture device context",
        ));
    }
    let bitmap = unsafe { CreateCompatibleBitmap(screen, rect.width as i32, rect.height as i32) };
    if bitmap.is_invalid() {
        unsafe {
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }
        return Err(capture_failed(
            "capture_screen_bitmap_failed",
            "failed to create a compatible capture bitmap",
        ));
    }
    let previous = unsafe { SelectObject(memory, HGDIOBJ(bitmap.0)) };
    if previous.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }
        return Err(capture_failed(
            "capture_bitmap_select_failed",
            "failed to select the capture bitmap",
        ));
    }
    let copied = unsafe {
        BitBlt(
            memory,
            0,
            0,
            rect.width as i32,
            rect.height as i32,
            Some(screen),
            rect.x,
            rect.y,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        )
    };
    unsafe {
        SelectObject(memory, previous);
    }
    let result = copied
        .map_err(|error| capture_failed("bitblt_capture_failed", error.to_string()))
        .and_then(|_| read_bitmap_rgba(memory, bitmap, rect.width, rect.height));
    unsafe {
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
    result
}

fn capture_window_print(hwnd: HWND, rect: CaptureRect) -> CaptureResult<RgbaImage> {
    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Err(capture_failed(
            "capture_screen_dc_failed",
            "failed to acquire the desktop device context",
        ));
    }
    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    if memory.is_invalid() {
        unsafe { ReleaseDC(None, screen) };
        return Err(capture_failed(
            "capture_screen_dc_failed",
            "failed to create a compatible capture device context",
        ));
    }
    let bitmap = unsafe { CreateCompatibleBitmap(screen, rect.width as i32, rect.height as i32) };
    if bitmap.is_invalid() {
        unsafe {
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }
        return Err(capture_failed(
            "capture_screen_bitmap_failed",
            "failed to create a compatible capture bitmap",
        ));
    }
    let previous = unsafe { SelectObject(memory, HGDIOBJ(bitmap.0)) };
    if previous.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }
        return Err(capture_failed(
            "capture_bitmap_select_failed",
            "failed to select the capture bitmap",
        ));
    }
    let mut printed =
        unsafe { PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) }.as_bool();
    if !printed {
        // Older applications occasionally reject PW_RENDERFULLCONTENT but still support the
        // legacy PrintWindow path. This remains a window-only capture; never BitBlt desktop
        // pixels here because that can return occluding windows or content from another app.
        printed = unsafe { PrintWindow(hwnd, memory, PRINT_WINDOW_FLAGS(0)) }.as_bool();
    }
    let copied = if printed {
        Ok(())
    } else {
        Err(capture_failed(
            "window_print_failed",
            "PrintWindow could not render the requested window",
        ))
    };
    unsafe {
        SelectObject(memory, previous);
    }
    let result = copied.and_then(|_| read_bitmap_rgba(memory, bitmap, rect.width, rect.height));
    unsafe {
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
    result
}

fn read_bitmap_rgba(
    dc: HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    width: u32,
    height: u32,
) -> CaptureResult<RgbaImage> {
    let stride = width.saturating_mul(4);
    let mut bgra = vec![0u8; stride as usize * height as usize];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: stride.saturating_mul(height),
            ..Default::default()
        },
        bmiColors: [RGBQUAD::default()],
    };
    // GetDIBits requires the bitmap to be deselected from `dc`. Both capture
    // callers restore the previous GDI object before reaching this function.
    // Flush batched GDI drawing so PrintWindow/BitBlt pixels are visible to the read.
    let _ = unsafe { GdiFlush() };
    let lines = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return Err(capture_failed(
            "bitmap_read_failed",
            "GetDIBits returned no scan lines",
        ));
    }
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if pixel[3] == 0 {
            pixel[3] = 255;
        }
    }
    RgbaImage::from_raw(width, height, bgra).ok_or_else(|| {
        capture_failed(
            "capture_failed",
            "failed to construct the captured RGBA image",
        )
    })
}

fn crop_local_region(image: RgbaImage, region: CaptureRect) -> CaptureResult<RgbaImage> {
    if region.x < 0 || region.y < 0 {
        return Err(CaptureError::invalid(
            "invalid_capture_region",
            "display/window region coordinates must not be negative",
        ));
    }
    let x = region.x as u32;
    let y = region.y as u32;
    if x >= image.width()
        || y >= image.height()
        || region.width == 0
        || region.height == 0
        || x.saturating_add(region.width) > image.width()
        || y.saturating_add(region.height) > image.height()
    {
        return Err(CaptureError::invalid(
            "capture_region_out_of_bounds",
            format!(
                "region {}x{}+{},{} is outside the {}x{} capture",
                region.width,
                region.height,
                region.x,
                region.y,
                image.width(),
                image.height()
            ),
        ));
    }
    Ok(image::imageops::crop_imm(&image, x, y, region.width, region.height).to_image())
}

fn virtual_desktop_bounds() -> CaptureResult<CaptureRect> {
    let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width <= 0 || height <= 0 {
        return Err(capture_failed(
            "virtual_desktop_unavailable",
            "Windows reported no virtual desktop bounds",
        ));
    }
    Ok(CaptureRect {
        x,
        y,
        width: width as u32,
        height: height as u32,
    })
}

fn encode_png(image: &RgbaImage) -> CaptureResult<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    image
        .write_to(&mut cursor, ImageFormat::Png)
        .map_err(CaptureError::from)?;
    Ok(cursor.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowProtection {
    Capturable,
    Protected,
}

fn window_protection(hwnd: HWND) -> CaptureResult<WindowProtection> {
    let mut affinity = 0u32;
    unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.map_err(|error| {
        let win32_code = win32_error_code(error.code().0);
        if win32_code == Some(ERROR_ACCESS_DENIED.0) {
            capture_permission_denied(
                "window",
                format!("Windows denied the window display-affinity check: {error}"),
            )
        } else if win32_code == Some(ERROR_INVALID_WINDOW_HANDLE.0) {
            CaptureError::new(
                CaptureErrorKind::NotFound,
                "capture_source_not_found",
                "the selected window is no longer available",
            )
            .retryable(true)
            .with_recovery("Refresh capture sources and choose another window.")
        } else {
            capture_failed(
                "window_affinity_check_failed",
                format!("failed to read the window display affinity: {error}"),
            )
        }
    })?;
    Ok(
        if matches!(affinity, value if value == WDA_MONITOR.0 || value == WDA_EXCLUDEFROMCAPTURE.0)
        {
            WindowProtection::Protected
        } else {
            WindowProtection::Capturable
        },
    )
}

fn capture_failed(code: &str, message: impl Into<String>) -> CaptureError {
    CaptureError::new(CaptureErrorKind::External, code, message).retryable(true)
}

fn capture_timeout(message: impl Into<String>) -> CaptureError {
    CaptureError::new(CaptureErrorKind::Timeout, "timeout", message)
        .retryable(true)
        .with_recovery("Retry with a later deadline or choose a faster capture source.")
}

fn capture_permission_denied(source_kind: &str, message: impl Into<String>) -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::External,
        "capture_permission_denied",
        message,
    )
    .with_recovery(format!(
        "Check Windows capture policy or permissions for the {source_kind} source, then retry."
    ))
}

fn protected_content() -> CaptureError {
    CaptureError::new(
        CaptureErrorKind::External,
        "protected_content",
        "Windows display affinity marks the selected window as protected from capture",
    )
    .with_recovery("Close protected or DRM content, or choose another window and retry.")
}

fn wgc_error_is_fallback_eligible(error: &CaptureError) -> bool {
    !matches!(
        error.code.as_str(),
        "protected_content"
            | "capture_permission_denied"
            | "capture_source_not_found"
            | "capture_source_closed"
    )
}

fn win32_error_code(hresult: i32) -> Option<u32> {
    let code = hresult as u32;
    (code & 0xFFFF_0000 == 0x8007_0000).then_some(code & 0xFFFF)
}

fn dib_bytes(image: &RgbaImage) -> CaptureResult<Vec<u8>> {
    let width = image.width();
    let height = image.height();
    let stride = width.saturating_mul(4);
    let header_size = size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = stride as usize * height as usize;
    let mut bytes = Vec::with_capacity(header_size + pixel_bytes);
    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: width as i32,
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: stride.saturating_mul(height),
        ..Default::default()
    };
    let header_bytes = unsafe {
        std::slice::from_raw_parts(
            (&header as *const BITMAPINFOHEADER).cast::<u8>(),
            header_size,
        )
    };
    bytes.extend_from_slice(header_bytes);
    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = image.get_pixel(x, y);
            bytes.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    Ok(bytes)
}

#[derive(Debug)]
struct ClipboardImageFormat {
    image_format: ImageFormat,
    clipboard_names: &'static [&'static str],
}

fn clipboard_image_format(bytes: &[u8]) -> CaptureResult<ClipboardImageFormat> {
    let image_format = image::guess_format(bytes).map_err(|error| {
        CaptureError::invalid(
            "invalid_clipboard_image",
            format!("clipboard image bytes are not a recognized image: {error}"),
        )
    })?;
    let clipboard_names = match image_format {
        ImageFormat::Png => &["PNG"][..],
        ImageFormat::Jpeg => &["JFIF", "image/jpeg"][..],
        ImageFormat::WebP => &["image/webp"][..],
        _ => {
            return Err(CaptureError::invalid(
                "unsupported_clipboard_image_format",
                "clipboard images must be encoded as PNG, JPEG, or WebP",
            ));
        }
    };
    Ok(ClipboardImageFormat {
        image_format,
        clipboard_names,
    })
}

fn register_clipboard_format(name: &str) -> CaptureResult<u32> {
    let mut wide = name.encode_utf16().collect::<Vec<_>>();
    wide.push(0);
    let format = unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) };
    (format != 0).then_some(format).ok_or_else(|| {
        capture_failed(
            "clipboard_write_failed",
            format!("failed to register clipboard format {name}"),
        )
    })
}

fn set_clipboard_bytes(bytes: &[u8], format: u32) -> CaptureResult<()> {
    let global = hglobal_from_bytes(bytes)?;
    if let Err(error) = unsafe { SetClipboardData(format, Some(HANDLE(global.0))) } {
        let _ = unsafe { GlobalFree(Some(global)) };
        return Err(capture_failed(
            "clipboard_write_failed",
            format!("failed to write clipboard format {format}: {error}"),
        ));
    }
    Ok(())
}

fn hglobal_from_bytes(data: &[u8]) -> CaptureResult<HGLOBAL> {
    if data.is_empty() {
        return Err(capture_failed(
            "clipboard_allocation_failed",
            "clipboard payload is empty",
        ));
    }
    unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE, data.len()).map_err(|error| {
            capture_failed(
                "clipboard_allocation_failed",
                format!("failed to allocate clipboard memory: {error}"),
            )
        })?;
        let pointer = GlobalLock(global);
        if pointer.is_null() {
            let _ = GlobalFree(Some(global));
            return Err(capture_failed(
                "clipboard_allocation_failed",
                "failed to lock clipboard memory",
            ));
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), pointer.cast::<u8>(), data.len());
        let _ = GlobalUnlock(global);
        Ok(global)
    }
}

struct ClipboardGuard {
    hwnd: HWND,
}

impl ClipboardGuard {
    fn open() -> Option<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("KiteClipboardOwner"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .ok()?;
        if unsafe { OpenClipboard(Some(hwnd)) }.is_err() {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        }
        Some(Self { hwnd })
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_source_ids_round_trip() {
        let hwnd = HWND(0x1234 as *mut c_void);
        assert_eq!(
            parse_source_id(&window_source_id(hwnd)).unwrap(),
            ParsedSource::Window(hwnd)
        );
        assert_eq!(
            parse_source_id("display:\\\\\\\\.\\\\DISPLAY1").unwrap(),
            ParsedSource::Display
        );
        assert_eq!(
            parse_source_id("region:virtual-desktop").unwrap(),
            ParsedSource::VirtualDesktop
        );
    }

    #[test]
    fn share_failures_have_stable_codes_and_recovery() {
        let error = share_ui_error("share denied");
        assert_eq!(error.code, "share_ui_unavailable");
        assert_eq!(error.kind, CaptureErrorKind::External);
        assert!(error.retryable);
        assert!(error.recovery.is_some());
    }

    #[test]
    fn share_data_package_sets_the_required_title() {
        let package = DataPackage::new().expect("create Windows share data package");
        let bytes = encode_png(&RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255])))
            .expect("encode share fixture");
        let stream = png_stream_reference(&bytes).expect("share image stream");
        configure_share_package(&package, &stream).expect("configure share package");
        let title = package
            .Properties()
            .expect("share properties")
            .Title()
            .expect("share title")
            .to_string();
        assert_eq!(title, WINDOWS_SHARE_TITLE);
        assert!(!title.trim().is_empty());
    }

    #[test]
    fn frame_stream_rejects_zero_fps() {
        let error = start_frame_stream("display:unused", None, false, 0).unwrap_err();
        assert_eq!(error.code, "invalid_capture_fps");
    }

    #[test]
    fn frame_stream_delivers_startup_error_then_disconnects() {
        let (frames, _control) =
            start_frame_stream("region:virtual-desktop", None, false, 15).unwrap();
        let error = frames.recv_timeout(WGC_WAIT_TIMEOUT).unwrap().unwrap_err();
        assert_eq!(error.code, "invalid_capture_source");
        assert!(matches!(
            frames.recv_timeout(WGC_WAIT_TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn dib_header_is_bottom_up_bgra_without_alpha_loss() {
        let image = RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 0]));
        let bytes = dib_bytes(&image).unwrap();
        assert_eq!(
            &bytes[..4],
            &(size_of::<BITMAPINFOHEADER>() as u32).to_le_bytes()
        );
        assert_eq!(
            i32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            1,
            "DIB clipboard rows are bottom-up and use a positive height"
        );
        assert_eq!(&bytes[40..44], &[3, 2, 1, 255]);
    }

    #[test]
    fn clipboard_format_names_follow_encoded_bytes() {
        let png = clipboard_image_format(b"\x89PNG\r\n\x1a\n\0").unwrap();
        assert_eq!(png.image_format, ImageFormat::Png);
        assert_eq!(png.clipboard_names, &["PNG"]);

        let jpeg = clipboard_image_format(&[0xff, 0xd8, 0xff, 0xe0]).unwrap();
        assert_eq!(jpeg.image_format, ImageFormat::Jpeg);
        assert_eq!(jpeg.clipboard_names, &["JFIF", "image/jpeg"]);

        let webp = clipboard_image_format(b"RIFF\x10\0\0\0WEBP").unwrap();
        assert_eq!(webp.image_format, ImageFormat::WebP);
        assert_eq!(webp.clipboard_names, &["image/webp"]);

        assert_eq!(
            clipboard_image_format(b"not an image")
                .expect_err("unknown bytes must not claim an image clipboard format")
                .code,
            "invalid_clipboard_image"
        );
    }

    #[test]
    fn transparent_startup_frame_is_not_treated_as_protected_content() {
        let transparent = RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 0]));
        assert!(image_is_fully_transparent_black(&transparent));

        let opaque_black = RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        assert!(!image_is_fully_transparent_black(&opaque_black));
        assert_eq!(protected_content().code, "protected_content");
    }

    #[test]
    fn access_denial_is_not_downgraded_to_printwindow_fallback() {
        let denied = capture_permission_denied("window", "access denied");
        assert_eq!(denied.code, "capture_permission_denied");
        assert!(!wgc_error_is_fallback_eligible(&denied));
        assert!(!wgc_error_is_fallback_eligible(&protected_content()));

        let timeout = wgc_first_frame_timeout();
        assert!(wgc_error_is_fallback_eligible(&timeout));
        assert_eq!(win32_error_code(0x8007_0005u32 as i32), Some(5));
        assert_eq!(win32_error_code(0x8007_0578u32 as i32), Some(1400));
        assert_eq!(win32_error_code(0x8000_4005u32 as i32), None);
    }
}
