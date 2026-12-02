use std::path::Path;

use image::RgbaImage;
use serde::{Deserialize, Serialize};

use super::model::{CaptureError, CaptureErrorKind, CaptureResult};
use super::source::CaptureRect;

const MAX_OCR_LANGUAGES: usize = 16;
const MAX_OCR_LANGUAGE_TAG_BYTES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrLanguage {
    pub tag: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrRegion {
    pub text: String,
    pub bounding_box: OcrRect,
    pub confidence: Option<f64>,
    pub line_index: u32,
    pub word_index: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrLine {
    pub text: String,
    pub bounding_box: OcrRect,
    pub confidence: Option<f64>,
    pub regions: Vec<OcrRegion>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrRecognition {
    pub text: String,
    pub lines: Vec<OcrLine>,
    pub regions: Vec<OcrRegion>,
    pub confidence: Option<f64>,
    pub language: Option<String>,
    pub local_only: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawOcrResult {
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub lines: Vec<RawOcrLine>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawOcrLine {
    pub text: String,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub bounding_box: Option<RawOcrRect>,
    #[serde(default)]
    pub regions: Vec<RawOcrRegion>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawOcrRegion {
    pub text: String,
    #[serde(default)]
    pub confidence: Option<f64>,
    pub bounding_box: RawOcrRect,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawOcrRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub(crate) struct PreparedOcrImage {
    pub bytes: Vec<u8>,
    pub offset_x: f64,
    pub offset_y: f64,
}

pub(crate) fn normalize_languages(languages: Vec<String>) -> CaptureResult<Vec<String>> {
    if languages.len() > MAX_OCR_LANGUAGES {
        return Err(CaptureError::invalid(
            "too_many_ocr_languages",
            format!("at most {MAX_OCR_LANGUAGES} OCR languages may be requested"),
        ));
    }
    let mut normalized = Vec::new();
    for language in languages {
        let tag = language.trim().replace('_', "-");
        if tag.is_empty() {
            continue;
        }
        if tag.len() > MAX_OCR_LANGUAGE_TAG_BYTES
            || !tag
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-')
        {
            return Err(CaptureError::invalid(
                "invalid_ocr_language",
                format!("invalid OCR language tag: {language}"),
            ));
        }
        if !normalized
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&tag))
        {
            normalized.push(tag);
        }
    }
    Ok(normalized)
}

pub(crate) fn validate_minimum_confidence(value: Option<f64>) -> CaptureResult<f64> {
    let value = value.unwrap_or(0.0);
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(CaptureError::invalid(
            "invalid_ocr_confidence",
            "minimumConfidence must be between 0 and 1",
        ));
    }
    Ok(value)
}

pub(crate) fn prepare_ocr_image(
    path: &Path,
    region: Option<CaptureRect>,
) -> CaptureResult<PreparedOcrImage> {
    if !path.is_file() {
        return Err(CaptureError::new(
            CaptureErrorKind::NotFound,
            "asset_not_found",
            format!("OCR asset does not exist: {}", path.display()),
        ));
    }
    let source = image::open(path)
        .map_err(|error| {
            CaptureError::new(
                CaptureErrorKind::External,
                "image_decode_failed",
                format!("cannot decode the OCR image: {error}"),
            )
        })?
        .into_rgba8();
    let (image, offset_x, offset_y) = crop_ocr_region(source, region)?;
    let bytes = encode_png(&image)?;
    Ok(PreparedOcrImage {
        bytes,
        offset_x,
        offset_y,
    })
}

pub(crate) fn normalize_ocr_result(
    raw: RawOcrResult,
    minimum_confidence: f64,
    offset_x: f64,
    offset_y: f64,
) -> CaptureResult<OcrRecognition> {
    if !minimum_confidence.is_finite() || !(0.0..=1.0).contains(&minimum_confidence) {
        return Err(CaptureError::invalid(
            "invalid_ocr_confidence",
            "minimumConfidence must be between 0 and 1",
        ));
    }

    let mut lines = Vec::new();
    let mut all_regions = Vec::new();
    for raw_line in raw.lines {
        let text = normalize_text(&raw_line.text);
        if text.is_empty() {
            continue;
        }
        let line_confidence = normalize_confidence(raw_line.confidence);
        if confidence_below_threshold(line_confidence, minimum_confidence) {
            continue;
        }

        let mut regions = Vec::new();
        for raw_region in raw_line.regions {
            let region_text = normalize_text(&raw_region.text);
            if region_text.is_empty() {
                continue;
            }
            let confidence = normalize_confidence(raw_region.confidence);
            if confidence_below_threshold(confidence, minimum_confidence) {
                continue;
            }
            regions.push(OcrRegion {
                text: region_text,
                bounding_box: normalize_rect(raw_region.bounding_box, offset_x, offset_y),
                confidence,
                line_index: lines.len() as u32,
                word_index: Some(regions.len() as u32),
            });
        }

        let bounding_box = raw_line
            .bounding_box
            .map(|rect| normalize_rect(rect, offset_x, offset_y))
            .or_else(|| union_region_rects(&regions))
            .unwrap_or(OcrRect {
                x: offset_x,
                y: offset_y,
                width: 0.0,
                height: 0.0,
            });
        if regions.is_empty() {
            regions.push(OcrRegion {
                text: text.clone(),
                bounding_box: bounding_box.clone(),
                confidence: line_confidence,
                line_index: lines.len() as u32,
                word_index: None,
            });
        }
        let line_confidence = line_confidence.or_else(|| average_confidence(&regions));
        all_regions.extend(regions.iter().cloned());
        lines.push(OcrLine {
            text,
            bounding_box: bounding_box.clone(),
            confidence: line_confidence,
            regions,
        });
    }

    let text = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let confidence = average_confidence(&lines);
    Ok(OcrRecognition {
        text,
        lines,
        regions: all_regions,
        confidence,
        language: raw.language.and_then(|language| {
            let language = language.trim().to_string();
            (!language.is_empty()).then_some(language)
        }),
        local_only: true,
    })
}

pub(crate) fn ocr_backend_error(
    code: &str,
    message: impl Into<String>,
    retryable: bool,
) -> CaptureError {
    let kind = match code {
        "ocr_language_unsupported" | "ocr_engine_unavailable" => CaptureErrorKind::Unsupported,
        "ocr_permission_denied" => CaptureErrorKind::Unauthorized,
        _ => CaptureErrorKind::External,
    };
    CaptureError::new(kind, code, message).retryable(retryable)
}

fn crop_ocr_region(
    image: RgbaImage,
    region: Option<CaptureRect>,
) -> CaptureResult<(RgbaImage, f64, f64)> {
    let Some(region) = region else {
        return Ok((image, 0.0, 0.0));
    };
    if region.x < 0 || region.y < 0 || region.width == 0 || region.height == 0 {
        return Err(CaptureError::invalid(
            "invalid_capture_region",
            "OCR region must have non-negative coordinates and non-zero dimensions",
        ));
    }
    let x = region.x as u32;
    let y = region.y as u32;
    if x >= image.width()
        || y >= image.height()
        || x.saturating_add(region.width) > image.width()
        || y.saturating_add(region.height) > image.height()
    {
        return Err(CaptureError::invalid(
            "invalid_capture_region",
            format!(
                "OCR region {}x{}+{},{} is outside the {}x{} image",
                region.width,
                region.height,
                region.x,
                region.y,
                image.width(),
                image.height()
            ),
        ));
    }
    Ok((
        image::imageops::crop_imm(&image, x, y, region.width, region.height).to_image(),
        x as f64,
        y as f64,
    ))
}

fn encode_png(image: &RgbaImage) -> CaptureResult<Vec<u8>> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(CaptureError::from)?;
    Ok(bytes.into_inner())
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string()
}

fn normalize_confidence(confidence: Option<f64>) -> Option<f64> {
    confidence
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 1.0))
        .map(round_confidence)
}

fn confidence_below_threshold(confidence: Option<f64>, minimum: f64) -> bool {
    confidence.is_some_and(|confidence| confidence < minimum)
}

fn normalize_rect(rect: RawOcrRect, offset_x: f64, offset_y: f64) -> OcrRect {
    OcrRect {
        x: (rect.x + offset_x).max(0.0),
        y: (rect.y + offset_y).max(0.0),
        width: rect.width.max(0.0),
        height: rect.height.max(0.0),
    }
}

fn union_region_rects(regions: &[OcrRegion]) -> Option<OcrRect> {
    let first = regions.first()?.bounding_box.clone();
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
    Some(OcrRect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    })
}

trait ConfidenceItems {
    fn confidence(&self) -> Option<f64>;
}

impl ConfidenceItems for OcrRegion {
    fn confidence(&self) -> Option<f64> {
        self.confidence
    }
}

impl ConfidenceItems for OcrLine {
    fn confidence(&self) -> Option<f64> {
        self.confidence
    }
}

fn average_confidence<T: ConfidenceItems>(items: &[T]) -> Option<f64> {
    let values = items
        .iter()
        .filter_map(ConfidenceItems::confidence)
        .collect::<Vec<_>>();
    (!values.is_empty()).then(|| round_confidence(values.iter().sum::<f64>() / values.len() as f64))
}

fn round_confidence(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use std::fs;

    use image::{Rgba, RgbaImage};

    use super::*;

    fn raw_rect(x: f64, y: f64, width: f64, height: f64) -> RawOcrRect {
        RawOcrRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn ocr_result_fixture_is_normalized_without_network_or_translation_fields() {
        let raw = RawOcrResult {
            language: Some(" en-US ".to_string()),
            lines: vec![
                RawOcrLine {
                    text: " Hello\nworld ".to_string(),
                    confidence: Some(0.93),
                    bounding_box: None,
                    regions: vec![
                        RawOcrRegion {
                            text: "Hello".to_string(),
                            confidence: Some(0.95),
                            bounding_box: raw_rect(10.0, 20.0, 40.0, 18.0),
                        },
                        RawOcrRegion {
                            text: "world".to_string(),
                            confidence: Some(0.91),
                            bounding_box: raw_rect(55.0, 20.0, 42.0, 18.0),
                        },
                    ],
                },
                RawOcrLine {
                    text: "low".to_string(),
                    confidence: Some(0.20),
                    bounding_box: Some(raw_rect(0.0, 50.0, 20.0, 10.0)),
                    regions: vec![],
                },
                RawOcrLine {
                    text: "unknown confidence".to_string(),
                    confidence: None,
                    bounding_box: Some(raw_rect(0.0, 70.0, 90.0, 10.0)),
                    regions: vec![],
                },
            ],
        };
        let result = normalize_ocr_result(raw, 0.5, 100.0, 200.0).expect("normalized OCR fixture");
        assert_eq!(result.text, "Hello\nworld\nunknown confidence");
        assert_eq!(result.language.as_deref(), Some("en-US"));
        assert!(result.local_only);
        assert_eq!(result.lines.len(), 2);
        assert_eq!(result.lines[0].regions.len(), 2);
        assert_eq!(result.lines[0].bounding_box.x, 110.0);
        assert_eq!(result.lines[0].bounding_box.y, 220.0);
        assert_eq!(result.lines[0].confidence, Some(0.93));
        assert_eq!(result.regions[0].line_index, 0);
        assert_eq!(result.regions[0].word_index, Some(0));
        assert_eq!(result.confidence, Some(0.93));
        let json = serde_json::to_value(&result).expect("serialize OCR result");
        assert!(json.get("translation").is_none());
        assert_eq!(json["localOnly"], true);
    }

    #[test]
    fn ocr_region_crop_keeps_original_coordinates() {
        let root = std::env::temp_dir().join(format!(
            "kite-ocr-region-{}-{}",
            std::process::id(),
            super::super::asset::unix_ms()
        ));
        fs::create_dir_all(&root).expect("temp root");
        let path = root.join("source.png");
        RgbaImage::from_pixel(20, 10, Rgba([10, 20, 30, 255]))
            .save(&path)
            .expect("fixture");
        let prepared = prepare_ocr_image(
            &path,
            Some(CaptureRect {
                x: 3,
                y: 2,
                width: 7,
                height: 4,
            }),
        )
        .expect("crop");
        let image = image::load_from_memory(&prepared.bytes).expect("cropped image");
        assert_eq!((image.width(), image.height()), (7, 4));
        assert_eq!((prepared.offset_x, prepared.offset_y), (3.0, 2.0));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn ocr_validation_and_error_mapping_are_stable() {
        assert_eq!(
            normalize_languages(vec!["zh_CN".to_string(), "zh-cn".to_string()]).expect("languages"),
            vec!["zh-CN".to_string()]
        );
        assert_eq!(
            validate_minimum_confidence(Some(0.7)).expect("confidence"),
            0.7
        );
        assert_eq!(
            validate_minimum_confidence(Some(1.1))
                .expect_err("invalid confidence")
                .code,
            "invalid_ocr_confidence"
        );
        let permission = ocr_backend_error("ocr_permission_denied", "denied", false);
        assert_eq!(permission.kind, CaptureErrorKind::Unauthorized);
        let unsupported = ocr_backend_error("ocr_language_unsupported", "missing", false);
        assert_eq!(unsupported.kind, CaptureErrorKind::Unsupported);
    }
}
