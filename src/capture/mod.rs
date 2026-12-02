//! UI-independent capture, annotation, output, history, pinned-image, and
//! preview models shared by the Core API, CLI, MCP, and native UI shells.

mod annotation;
mod asset;
pub(crate) mod contracts;
mod gif;
mod history;
mod long;
pub(crate) mod long_platform;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod macos;
mod model;
#[cfg_attr(
    not(any(target_os = "windows", target_os = "macos", test)),
    allow(dead_code)
)]
pub(crate) mod ocr;
mod output;
mod pinned;
mod preview;
pub(crate) mod recording;
mod render;
mod source;
mod temp;

pub use annotation::{
    AnnotationColor, AnnotationDocument, AnnotationGeometry, AnnotationOperation,
    AnnotationOperationKind, AnnotationPoint, AnnotationRect, AnnotationStyle,
};
pub use asset::{CaptureAsset, CaptureSource, CaptureSourceKind};
pub use history::{
    CaptureHistory, CaptureHistoryConfig, CaptureHistoryEntry, CaptureHistoryStore,
    default_capture_history_path,
};
pub use long::{
    LongCaptureArguments, LongCaptureBreakpoint, LongCaptureBreakpointPolicy, LongCaptureDirection,
    LongCaptureEngine, LongCaptureFailure, LongCaptureFixture, LongCaptureFixtureFrame,
    LongCaptureFrame, LongCaptureMode, LongCaptureOperation, LongCaptureOptions,
    LongCaptureProgress, LongCaptureStartInput, LongCaptureStatus, default_long_capture_state_root,
};
pub use model::{CaptureError, CaptureErrorKind, CaptureImageFormat, CaptureResult};
pub use ocr::{OcrLanguage, OcrLine, OcrRecognition, OcrRect, OcrRegion};
pub use output::{
    OutputArtifact, OutputConflictPolicy, OutputDestination, OutputDestinationKind,
    OutputSaveInput, OutputTextArtifact, OutputTextSaveInput,
    annotation_apply_with_optional_output, save_output, save_text_output,
};
pub use pinned::{
    PinnedImageSession, PinnedImageSessionState, PinnedImageStatus, PinnedImageStore,
    PinnedImageUpdate, default_pinned_state_root,
};
pub use preview::{
    DocumentReadResult, DocumentSaveInput, PreviewCapabilities, PreviewDocument, PreviewKind,
    inspect_preview, read_document, save_document,
};
pub use render::{AnnotationApplyInput, RenderedImage, apply_annotation_document};
pub use source::{CapturePermission, CaptureRect, CaptureSourceDescriptor};
pub use temp::{cleanup_temp_assets, default_capture_temp_root, persist_temp_image};

#[cfg(target_os = "windows")]
pub(crate) mod windows;
