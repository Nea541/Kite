use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::model::{CaptureError, CaptureResult};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotationPoint {
    pub x: f64,
    pub y: f64,
}

impl Default for AnnotationPoint {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotationRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Default for AnnotationRect {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }
    }
}

impl AnnotationRect {
    pub fn is_positive(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotationColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Default for AnnotationColor {
    fn default() -> Self {
        Self {
            r: 239,
            g: 68,
            b: 68,
            a: 255,
        }
    }
}

impl AnnotationColor {
    pub const fn rgba(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotationStyle {
    pub color: AnnotationColor,
    pub stroke_width: f64,
    pub fill: bool,
    pub opacity: f64,
}

impl Default for AnnotationStyle {
    fn default() -> Self {
        Self {
            color: AnnotationColor::default(),
            stroke_width: 3.0,
            fill: false,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "camelCase")]
pub enum AnnotationOperationKind {
    Crop,
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Highlight,
    Text,
    Number,
    Mosaic,
    Blur,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnotationGeometry {
    pub rect: Option<AnnotationRect>,
    pub points: Vec<AnnotationPoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationOperation {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: AnnotationOperationKind,
    #[serde(default)]
    pub geometry: AnnotationGeometry,
    #[serde(default)]
    pub style: AnnotationStyle,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub number: Option<u32>,
    #[serde(default)]
    pub block_size: Option<u32>,
    #[serde(default)]
    pub blur_radius: Option<u32>,
    #[serde(default)]
    pub font_size: Option<f64>,
}

impl AnnotationOperation {
    pub fn new(id: impl Into<String>, kind: AnnotationOperationKind) -> Self {
        Self {
            id: id.into(),
            kind,
            geometry: AnnotationGeometry::default(),
            style: AnnotationStyle::default(),
            text: None,
            number: None,
            block_size: None,
            blur_radius: None,
            font_size: None,
        }
    }

    pub fn with_rect(mut self, rect: AnnotationRect) -> Self {
        self.geometry.rect = Some(rect);
        self
    }

    pub fn with_points(mut self, points: impl IntoIterator<Item = AnnotationPoint>) -> Self {
        self.geometry.points = points.into_iter().collect();
        self
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    pub fn with_font_size(mut self, font_size: f64) -> Self {
        self.font_size = Some(font_size);
        self
    }

    pub fn validate(&self) -> CaptureResult<()> {
        if self.id.trim().is_empty() {
            return Err(CaptureError::invalid(
                "invalid_annotation_id",
                "annotation operation id must not be empty",
            ));
        }
        if !self.style.stroke_width.is_finite() || self.style.stroke_width <= 0.0 {
            return Err(CaptureError::invalid(
                "invalid_stroke_width",
                format!("annotation {} has an invalid stroke width", self.id),
            ));
        }
        if !self.style.opacity.is_finite() || self.style.opacity < 0.0 || self.style.opacity > 1.0 {
            return Err(CaptureError::invalid(
                "invalid_opacity",
                format!("annotation {} opacity must be between 0 and 1", self.id),
            ));
        }
        match self.kind {
            AnnotationOperationKind::Crop
            | AnnotationOperationKind::Rect
            | AnnotationOperationKind::Ellipse
            | AnnotationOperationKind::Mosaic
            | AnnotationOperationKind::Blur => {
                if !self.geometry.rect.is_some_and(AnnotationRect::is_positive) {
                    return Err(CaptureError::invalid(
                        "invalid_annotation_geometry",
                        format!("annotation {} requires a positive rectangle", self.id),
                    ));
                }
            }
            AnnotationOperationKind::Arrow
            | AnnotationOperationKind::Line
            | AnnotationOperationKind::Pen
            | AnnotationOperationKind::Highlight => {
                if self.geometry.points.len() < 2
                    || self
                        .geometry
                        .points
                        .iter()
                        .any(|point| !point.x.is_finite() || !point.y.is_finite())
                {
                    return Err(CaptureError::invalid(
                        "invalid_annotation_geometry",
                        format!("annotation {} requires at least two finite points", self.id),
                    ));
                }
            }
            AnnotationOperationKind::Text => {
                if self.text.as_deref().is_none_or(str::is_empty) {
                    return Err(CaptureError::invalid(
                        "invalid_annotation_text",
                        format!("text annotation {} must not be empty", self.id),
                    ));
                }
                if self.geometry.points.is_empty()
                    || self
                        .geometry
                        .points
                        .iter()
                        .any(|point| !point.x.is_finite() || !point.y.is_finite())
                {
                    return Err(CaptureError::invalid(
                        "invalid_annotation_geometry",
                        format!("text annotation {} requires a finite anchor point", self.id),
                    ));
                }
            }
            AnnotationOperationKind::Number => {
                if self.number.unwrap_or(0) == 0 {
                    return Err(CaptureError::invalid(
                        "invalid_annotation_number",
                        format!("number annotation {} requires a positive number", self.id),
                    ));
                }
                if self.geometry.points.is_empty()
                    || self
                        .geometry
                        .points
                        .iter()
                        .any(|point| !point.x.is_finite() || !point.y.is_finite())
                {
                    return Err(CaptureError::invalid(
                        "invalid_annotation_geometry",
                        format!(
                            "number annotation {} requires a finite anchor point",
                            self.id
                        ),
                    ));
                }
            }
        }
        if self
            .font_size
            .is_some_and(|size| !size.is_finite() || size <= 0.0)
        {
            return Err(CaptureError::invalid(
                "invalid_font_size",
                format!("annotation {} font size must be greater than zero", self.id),
            ));
        }
        if self.kind == AnnotationOperationKind::Mosaic && self.block_size == Some(0) {
            return Err(CaptureError::invalid(
                "invalid_mosaic_block_size",
                "mosaic blockSize must be greater than zero",
            ));
        }
        if self.kind == AnnotationOperationKind::Blur && self.blur_radius == Some(0) {
            return Err(CaptureError::invalid(
                "invalid_blur_radius",
                "blur radius must be greater than zero",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationDocument {
    pub schema_version: u32,
    pub asset_id: String,
    pub base_width: u32,
    pub base_height: u32,
    #[serde(default)]
    pub operations: Vec<AnnotationOperation>,
    #[serde(default)]
    pub redo_operations: Vec<AnnotationOperation>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default = "default_next_number")]
    pub next_number: u32,
}

fn default_next_number() -> u32 {
    1
}

impl AnnotationDocument {
    pub fn new(asset_id: impl Into<String>, width: u32, height: u32) -> Self {
        Self {
            schema_version: 1,
            asset_id: asset_id.into(),
            base_width: width,
            base_height: height,
            operations: Vec::new(),
            redo_operations: Vec::new(),
            revision: 0,
            next_number: 1,
        }
    }

    pub fn from_json(json: &str) -> CaptureResult<Self> {
        let document: Self = serde_json::from_str(json)?;
        document.validate()?;
        Ok(document)
    }

    pub fn to_json(&self) -> CaptureResult<String> {
        self.validate()?;
        Ok(serde_json::to_string(self)?)
    }

    /// Maps a rectangle in the current rendered image back to the original
    /// source image. Crop operations are applied sequentially during render, so
    /// their floored top-left origins accumulate in operation order.
    pub fn map_rendered_rect_to_source(
        &self,
        rect: AnnotationRect,
    ) -> CaptureResult<AnnotationRect> {
        if !rect.is_positive() {
            return Err(CaptureError::invalid(
                "invalid_capture_region",
                "rendered region must have positive dimensions",
            ));
        }
        let mut origin_x = 0.0;
        let mut origin_y = 0.0;
        for operation in &self.operations {
            if operation.kind != AnnotationOperationKind::Crop {
                continue;
            }
            let crop = operation.geometry.rect.ok_or_else(|| {
                CaptureError::invalid(
                    "invalid_annotation_geometry",
                    format!("crop annotation {} requires a rectangle", operation.id),
                )
            })?;
            origin_x += crop.x.floor();
            origin_y += crop.y.floor();
        }
        let mapped = AnnotationRect {
            x: rect.x + origin_x,
            y: rect.y + origin_y,
            width: rect.width,
            height: rect.height,
        };
        let right = mapped.x + mapped.width;
        let bottom = mapped.y + mapped.height;
        if mapped.x < 0.0
            || mapped.y < 0.0
            || right > self.base_width as f64
            || bottom > self.base_height as f64
        {
            return Err(CaptureError::invalid(
                "invalid_capture_region",
                "rendered region maps outside the source image",
            ));
        }
        Ok(mapped)
    }

    pub fn push(&mut self, mut operation: AnnotationOperation) -> CaptureResult<()> {
        if operation.kind == AnnotationOperationKind::Number && operation.number.is_none() {
            operation.number = Some(self.next_number);
            self.next_number = self.next_number.saturating_add(1);
        } else if let Some(number) = operation.number {
            self.next_number = self.next_number.max(number.saturating_add(1));
        }
        operation.validate()?;
        if self
            .operations
            .iter()
            .chain(self.redo_operations.iter())
            .any(|existing| existing.id == operation.id)
        {
            return Err(CaptureError::invalid(
                "duplicate_annotation_id",
                format!("annotation id already exists: {}", operation.id),
            ));
        }
        self.operations.push(operation);
        self.redo_operations.clear();
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    pub fn undo(&mut self) -> CaptureResult<Option<AnnotationOperation>> {
        let Some(operation) = self.operations.pop() else {
            return Ok(None);
        };
        self.redo_operations.push(operation.clone());
        self.revision = self.revision.saturating_add(1);
        Ok(Some(operation))
    }

    pub fn redo(&mut self) -> CaptureResult<Option<AnnotationOperation>> {
        let Some(operation) = self.redo_operations.pop() else {
            return Ok(None);
        };
        operation.validate()?;
        self.operations.push(operation.clone());
        self.revision = self.revision.saturating_add(1);
        Ok(Some(operation))
    }

    pub fn validate(&self) -> CaptureResult<()> {
        if self.schema_version != 1 {
            return Err(CaptureError::invalid(
                "unsupported_schema_version",
                format!(
                    "unsupported annotation document schema {}",
                    self.schema_version
                ),
            ));
        }
        if self.base_width == 0 || self.base_height == 0 {
            return Err(CaptureError::invalid(
                "invalid_document_dimensions",
                "annotation document dimensions must be greater than zero",
            ));
        }
        if self.next_number == 0 {
            return Err(CaptureError::invalid(
                "invalid_next_number",
                "nextNumber must be greater than zero",
            ));
        }
        let mut ids = HashSet::new();
        for operation in self.operations.iter().chain(self.redo_operations.iter()) {
            operation.validate()?;
            if !ids.insert(operation.id.as_str()) {
                return Err(CaptureError::invalid(
                    "duplicate_annotation_id",
                    format!("duplicate annotation id: {}", operation.id),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_operation() -> AnnotationOperation {
        AnnotationOperation::new("focus", AnnotationOperationKind::Rect).with_rect(AnnotationRect {
            x: 4.0,
            y: 5.0,
            width: 30.0,
            height: 20.0,
        })
    }

    #[test]
    fn operation_list_round_trips_and_supports_undo_redo() {
        let mut document = AnnotationDocument::new("asset-1", 120, 80);
        document.push(rect_operation()).expect("push annotation");
        document
            .push(
                AnnotationOperation::new("label", AnnotationOperationKind::Text)
                    .with_points([AnnotationPoint { x: 12.0, y: 16.0 }])
                    .with_text("Kite"),
            )
            .expect("push text");
        assert_eq!(document.operations.len(), 2);
        assert_eq!(
            document.undo().expect("undo").map(|op| op.id),
            Some("label".into())
        );
        assert_eq!(
            document.redo().expect("redo").map(|op| op.id),
            Some("label".into())
        );

        let json = document.to_json().expect("serialize annotations");
        let decoded = AnnotationDocument::from_json(&json).expect("deserialize annotations");
        assert_eq!(decoded, document);
    }

    #[test]
    fn number_annotations_advance_automatically() {
        let mut document = AnnotationDocument::new("asset-1", 120, 80);
        document
            .push(
                AnnotationOperation::new("one", AnnotationOperationKind::Number)
                    .with_points([AnnotationPoint { x: 2.0, y: 2.0 }]),
            )
            .expect("first number");
        document
            .push(
                AnnotationOperation::new("two", AnnotationOperationKind::Number)
                    .with_points([AnnotationPoint { x: 20.0, y: 2.0 }]),
            )
            .expect("second number");
        assert_eq!(document.operations[0].number, Some(1));
        assert_eq!(document.operations[1].number, Some(2));
    }

    #[test]
    fn overlaps_are_retained_verbatim() {
        let mut document = AnnotationDocument::new("asset-1", 120, 80);
        document.push(rect_operation()).expect("first annotation");
        document
            .push(
                AnnotationOperation::new("overlap", AnnotationOperationKind::Ellipse).with_rect(
                    AnnotationRect {
                        x: 10.0,
                        y: 10.0,
                        width: 30.0,
                        height: 20.0,
                    },
                ),
            )
            .expect("overlap annotation");
        assert_eq!(document.operations.len(), 2);
        document.validate().expect("overlaps are valid");
    }

    #[test]
    fn rendered_rect_maps_through_cumulative_crop_origins() {
        let mut document = AnnotationDocument::new("asset-1", 120, 80);
        document
            .push(
                AnnotationOperation::new("crop-one", AnnotationOperationKind::Crop).with_rect(
                    AnnotationRect {
                        x: 10.0,
                        y: 5.0,
                        width: 80.0,
                        height: 60.0,
                    },
                ),
            )
            .expect("first crop");
        document
            .push(rect_operation())
            .expect("annotation between crops");
        document
            .push(
                AnnotationOperation::new("crop-two", AnnotationOperationKind::Crop).with_rect(
                    AnnotationRect {
                        x: 7.0,
                        y: 3.0,
                        width: 40.0,
                        height: 30.0,
                    },
                ),
            )
            .expect("second crop");

        let mapped = document
            .map_rendered_rect_to_source(AnnotationRect {
                x: 2.0,
                y: 4.0,
                width: 10.0,
                height: 8.0,
            })
            .expect("mapped OCR region");
        assert_eq!(
            mapped,
            AnnotationRect {
                x: 19.0,
                y: 12.0,
                width: 10.0,
                height: 8.0,
            }
        );

        document.undo().expect("undo second crop");
        let mapped = document
            .map_rendered_rect_to_source(AnnotationRect {
                x: 2.0,
                y: 4.0,
                width: 10.0,
                height: 8.0,
            })
            .expect("mapped after undo");
        assert_eq!((mapped.x, mapped.y), (12.0, 9.0));
    }
}
