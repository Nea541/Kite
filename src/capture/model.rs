use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type CaptureResult<T> = Result<T, CaptureError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CaptureErrorKind {
    InvalidInput,
    Unauthorized,
    NotFound,
    Conflict,
    Unsupported,
    External,
    Cancelled,
    Timeout,
    Internal,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureError {
    pub kind: CaptureErrorKind,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<Value>>,
}

impl CaptureError {
    pub fn new(
        kind: CaptureErrorKind,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            code: code.into(),
            message: message.into(),
            retryable: false,
            recovery: None,
            details: None,
        }
    }

    pub fn invalid(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(CaptureErrorKind::InvalidInput, code, message)
    }

    pub fn unsupported(capability: &str, platform: &str) -> Self {
        Self::new(
            CaptureErrorKind::Unsupported,
            "unsupported_platform_backend",
            format!("{capability} has no {platform} backend in this build"),
        )
        .with_recovery("Use the platform implementation once its backend is registered.")
        .with_details(serde_json::json!({
            "capability": capability,
            "platform": platform,
        }))
    }

    pub fn with_recovery(mut self, recovery: impl Into<String>) -> Self {
        self.recovery = Some(recovery.into());
        self
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(Box::new(details));
        self
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}/{}: {}", self.kind, self.code, self.message)
    }
}

impl std::error::Error for CaptureError {}

impl From<std::io::Error> for CaptureError {
    fn from(error: std::io::Error) -> Self {
        let kind = match error.kind() {
            std::io::ErrorKind::NotFound => CaptureErrorKind::NotFound,
            std::io::ErrorKind::AlreadyExists => CaptureErrorKind::Conflict,
            std::io::ErrorKind::PermissionDenied => CaptureErrorKind::External,
            std::io::ErrorKind::TimedOut => CaptureErrorKind::Timeout,
            std::io::ErrorKind::Interrupted => CaptureErrorKind::Cancelled,
            _ => CaptureErrorKind::External,
        };
        Self::new(kind, "io", error.to_string()).retryable(matches!(
            kind,
            CaptureErrorKind::Conflict | CaptureErrorKind::External | CaptureErrorKind::Timeout
        ))
    }
}

impl From<image::ImageError> for CaptureError {
    fn from(error: image::ImageError) -> Self {
        Self::new(
            CaptureErrorKind::External,
            "image_decode_failed",
            error.to_string(),
        )
    }
}

impl From<serde_json::Error> for CaptureError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(
            CaptureErrorKind::InvalidInput,
            "serialization",
            error.to_string(),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum CaptureImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Ico,
}

impl CaptureImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Ico => "ico",
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Bmp => "image/bmp",
            Self::Ico => "image/x-icon",
        }
    }

    pub fn image_format(self) -> image::ImageFormat {
        match self {
            Self::Png => image::ImageFormat::Png,
            Self::Jpeg => image::ImageFormat::Jpeg,
            Self::Webp => image::ImageFormat::WebP,
            Self::Gif => image::ImageFormat::Gif,
            Self::Bmp => image::ImageFormat::Bmp,
            Self::Ico => image::ImageFormat::Ico,
        }
    }

    pub fn from_image_format(format: image::ImageFormat) -> Option<Self> {
        match format {
            image::ImageFormat::Png => Some(Self::Png),
            image::ImageFormat::Jpeg => Some(Self::Jpeg),
            image::ImageFormat::WebP => Some(Self::Webp),
            image::ImageFormat::Gif => Some(Self::Gif),
            image::ImageFormat::Bmp => Some(Self::Bmp),
            image::ImageFormat::Ico => Some(Self::Ico),
            _ => None,
        }
    }

    pub fn parse(value: &str) -> CaptureResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "png" => Ok(Self::Png),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "webp" => Ok(Self::Webp),
            "gif" => Ok(Self::Gif),
            "bmp" => Ok(Self::Bmp),
            "ico" => Ok(Self::Ico),
            _ => Err(CaptureError::invalid(
                "unsupported_image_format",
                format!("unsupported image format: {value}"),
            )),
        }
    }

    pub fn is_annotation_output(self) -> bool {
        matches!(self, Self::Png | Self::Jpeg | Self::Webp)
    }
}
