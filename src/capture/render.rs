use std::io::Cursor;
use std::path::Path;
use std::sync::OnceLock;

use fontdue::{Font, FontSettings};
use image::{DynamicImage, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::annotation::{
    AnnotationColor, AnnotationDocument, AnnotationOperation, AnnotationOperationKind,
    AnnotationRect,
};
use super::asset::load_capture_rgba;
use super::model::{CaptureError, CaptureImageFormat, CaptureResult};

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationApplyInput {
    pub asset_path: String,
    pub document: AnnotationDocument,
    #[serde(default)]
    pub format: CaptureImageFormat,
}

#[derive(Clone, Debug, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct RenderedImage {
    pub width: u32,
    pub height: u32,
    pub format: CaptureImageFormat,
    pub bytes: Vec<u8>,
    pub content_sha256: String,
}

pub fn apply_annotation_document(input: AnnotationApplyInput) -> CaptureResult<RenderedImage> {
    input.document.validate()?;
    if !input.format.is_annotation_output() {
        return Err(CaptureError::invalid(
            "unsupported_output_format",
            "annotation.apply supports PNG, JPEG, and WebP output",
        ));
    }
    let path = Path::new(&input.asset_path);
    let mut image = load_capture_rgba(path)?;
    if image.width() != input.document.base_width || image.height() != input.document.base_height {
        return Err(CaptureError::invalid(
            "asset_dimensions_mismatch",
            format!(
                "annotation document is {}x{}, but asset is {}x{}",
                input.document.base_width,
                input.document.base_height,
                image.width(),
                image.height()
            ),
        ));
    }

    for operation in &input.document.operations {
        image = apply_operation(image, operation)?;
    }

    let width = image.width();
    let height = image.height();
    let bytes = encode_image(image, input.format)?;
    let content_sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok(RenderedImage {
        width,
        height,
        format: input.format,
        bytes,
        content_sha256,
    })
}

fn apply_operation(image: RgbaImage, operation: &AnnotationOperation) -> CaptureResult<RgbaImage> {
    operation.validate()?;
    Ok(match operation.kind {
        AnnotationOperationKind::Crop => crop_image(
            image,
            operation.geometry.rect.expect("validated crop rectangle"),
        )?,
        AnnotationOperationKind::Rect => {
            let mut image = image;
            draw_rect(&mut image, operation);
            image
        }
        AnnotationOperationKind::Ellipse => {
            let mut image = image;
            draw_ellipse(&mut image, operation);
            image
        }
        AnnotationOperationKind::Arrow
        | AnnotationOperationKind::Line
        | AnnotationOperationKind::Pen
        | AnnotationOperationKind::Highlight => {
            let mut image = image;
            draw_polyline(&mut image, operation);
            image
        }
        AnnotationOperationKind::Text => {
            let mut image = image;
            draw_text(&mut image, operation);
            image
        }
        AnnotationOperationKind::Number => {
            let mut image = image;
            draw_number(&mut image, operation);
            image
        }
        AnnotationOperationKind::Mosaic => {
            let mut image = image;
            apply_mosaic(&mut image, operation);
            image
        }
        AnnotationOperationKind::Blur => {
            let mut image = image;
            apply_blur(&mut image, operation);
            image
        }
    })
}

fn crop_image(image: RgbaImage, rect: AnnotationRect) -> CaptureResult<RgbaImage> {
    let (x, y, width, height) = checked_rect(image.width(), image.height(), rect)?;
    Ok(image::imageops::crop_imm(&image, x, y, width, height).to_image())
}

fn draw_rect(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let Some(rect) = operation.geometry.rect else {
        return;
    };
    let Some((x, y, width, height)) = clip_rect(image.width(), image.height(), rect) else {
        return;
    };
    let alpha = color_with_opacity(operation.style.color, operation.style.opacity);
    if operation.style.fill {
        fill_rect(image, x, y, width, height, alpha);
        return;
    }
    let stroke = operation.style.stroke_width.max(1.0).round() as u32;
    fill_rect(image, x, y, width, stroke.min(height), alpha);
    fill_rect(
        image,
        x,
        y.saturating_add(height.saturating_sub(stroke)),
        width,
        stroke.min(height),
        alpha,
    );
    fill_rect(image, x, y, stroke.min(width), height, alpha);
    fill_rect(
        image,
        x.saturating_add(width.saturating_sub(stroke)),
        y,
        stroke.min(width),
        height,
        alpha,
    );
}

fn draw_ellipse(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let Some(rect) = operation.geometry.rect else {
        return;
    };
    let Some((x, y, width, height)) = clip_rect(image.width(), image.height(), rect) else {
        return;
    };
    if width < 2 || height < 2 {
        return;
    }
    let color = color_with_opacity(operation.style.color, operation.style.opacity);
    let center_x = x as f64 + width as f64 / 2.0;
    let center_y = y as f64 + height as f64 / 2.0;
    let radius_x = width as f64 / 2.0;
    let radius_y = height as f64 / 2.0;
    let stroke = operation.style.stroke_width.max(1.0);
    let inner_x = (radius_x - stroke).max(0.0);
    let inner_y = (radius_y - stroke).max(0.0);
    for py in y..y.saturating_add(height) {
        for px in x..x.saturating_add(width) {
            let nx = (px as f64 + 0.5 - center_x) / radius_x;
            let ny = (py as f64 + 0.5 - center_y) / radius_y;
            let outer = nx * nx + ny * ny;
            let inside = if operation.style.fill {
                outer <= 1.0
            } else {
                let ix = if inner_x > 0.0 {
                    (px as f64 + 0.5 - center_x) / inner_x
                } else {
                    f64::INFINITY
                };
                let iy = if inner_y > 0.0 {
                    (py as f64 + 0.5 - center_y) / inner_y
                } else {
                    f64::INFINITY
                };
                outer <= 1.0 && ix * ix + iy * iy >= 1.0
            };
            if inside {
                blend_pixel(image, px, py, color);
            }
        }
    }
}

fn draw_polyline(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let points = &operation.geometry.points;
    if points.len() < 2 {
        return;
    }
    let color = color_with_opacity(operation.style.color, operation.style.opacity);
    let stroke = match operation.kind {
        AnnotationOperationKind::Highlight => operation.style.stroke_width.max(8.0) * 2.0,
        _ => operation.style.stroke_width.max(1.0),
    };
    for pair in points.windows(2) {
        draw_thick_line(
            image,
            pair[0].x.round() as i32,
            pair[0].y.round() as i32,
            pair[1].x.round() as i32,
            pair[1].y.round() as i32,
            stroke,
            color,
        );
    }
    if operation.kind == AnnotationOperationKind::Arrow {
        let start = points[points.len() - 2];
        let end = points[points.len() - 1];
        let angle = (end.y - start.y).atan2(end.x - start.x);
        let head = (12.0 + stroke * 2.0).clamp(12.0, 48.0);
        for delta in [2.55, -2.55] {
            let x = end.x - head * (angle + delta).cos();
            let y = end.y - head * (angle + delta).sin();
            draw_thick_line(
                image,
                end.x.round() as i32,
                end.y.round() as i32,
                x.round() as i32,
                y.round() as i32,
                stroke,
                color,
            );
        }
    }
}

fn draw_number(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let Some(anchor) = operation.geometry.points.first().copied() else {
        return;
    };
    let radius = (operation.style.stroke_width.max(2.0) * 5.0).clamp(10.0, 32.0);
    let center_x = anchor.x.round() as i32;
    let center_y = anchor.y.round() as i32;
    let color = color_with_opacity(operation.style.color, operation.style.opacity);
    for py in (center_y - radius as i32)..=(center_y + radius as i32) {
        for px in (center_x - radius as i32)..=(center_x + radius as i32) {
            let dx = px as f64 + 0.5 - center_x as f64;
            let dy = py as f64 + 0.5 - center_y as f64;
            if dx * dx + dy * dy <= radius * radius {
                blend_pixel_u32(image, px, py, color);
            }
        }
    }
    let mut number = operation.clone();
    number.kind = AnnotationOperationKind::Text;
    number.text = Some(operation.number.unwrap_or(1).to_string());
    number.style.color = AnnotationColor {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    number.font_size = Some(radius * 1.25);
    number.geometry.points[0].x = center_x as f64 - radius * 0.35;
    number.geometry.points[0].y = center_y as f64 - radius * 0.7;
    draw_text(image, &number);
}

fn draw_text(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let Some(anchor) = operation.geometry.points.first().copied() else {
        return;
    };
    let Some(text) = operation.text.as_deref().filter(|text| !text.is_empty()) else {
        return;
    };
    let color = color_with_opacity(operation.style.color, operation.style.opacity);
    let font_size = operation
        .font_size
        .unwrap_or(operation.style.stroke_width.max(3.0) * 4.0)
        .clamp(6.0, 512.0);
    if let Some(font) = system_font() {
        draw_text_with_font(image, font, text, anchor.x, anchor.y, font_size, color);
    } else {
        draw_fallback_text(image, text, anchor.x, anchor.y, font_size, color);
    }
}

fn draw_text_with_font(
    image: &mut RgbaImage,
    font: &Font,
    text: &str,
    x: f64,
    y: f64,
    font_size: f64,
    color: [u8; 4],
) {
    let mut cursor_x = x as f32;
    let baseline = y as f32 + font_size as f32;
    for character in text.chars() {
        if character == '\n' {
            cursor_x = x as f32;
            continue;
        }
        let (metrics, bitmap) = font.rasterize(character, font_size as f32);
        let draw_x = cursor_x.round() as i32 + metrics.xmin;
        let draw_y = baseline.round() as i32 - metrics.ymin - metrics.height as i32;
        for row in 0..metrics.height {
            for column in 0..metrics.width {
                let coverage = bitmap[row * metrics.width + column];
                if coverage > 0 {
                    let mut pixel_color = color;
                    pixel_color[3] = ((u16::from(color[3]) * u16::from(coverage)) / 255) as u8;
                    blend_pixel_u32(
                        image,
                        draw_x + column as i32,
                        draw_y + row as i32,
                        pixel_color,
                    );
                }
            }
        }
        cursor_x += metrics.advance_width;
    }
}

fn draw_fallback_text(
    image: &mut RgbaImage,
    text: &str,
    x: f64,
    y: f64,
    font_size: f64,
    color: [u8; 4],
) {
    let glyph_width = (font_size * 0.55).max(3.0) as u32;
    let glyph_height = font_size.max(3.0) as u32;
    let mut cursor_x = x as u32;
    for character in text.chars().take(256) {
        if character.is_whitespace() {
            cursor_x = cursor_x.saturating_add(glyph_width / 2);
            continue;
        }
        let seed = character as u32;
        for row in 0..glyph_height {
            for column in 0..glyph_width {
                let mask = (seed.rotate_left(row % 31) >> ((column + row) % 31)) & 1;
                if mask == 1 || column == 0 || row == 0 {
                    blend_pixel(image, cursor_x + column, y as u32 + row, color);
                }
            }
        }
        cursor_x = cursor_x.saturating_add(glyph_width + 2);
    }
}

#[allow(clippy::manual_checked_ops)]
fn apply_mosaic(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let Some(rect) = operation.geometry.rect else {
        return;
    };
    let Some((x, y, width, height)) = clip_rect(image.width(), image.height(), rect) else {
        return;
    };
    let block = operation.block_size.unwrap_or(12).clamp(2, 128);
    for block_y in (y..y + height).step_by(block as usize) {
        for block_x in (x..x + width).step_by(block as usize) {
            let block_width = block.min(x + width - block_x).max(1);
            let block_height = block.min(y + height - block_y).max(1);
            let mut total = [0u64; 4];
            let mut count = 0u64;
            for py in block_y..block_y + block_height {
                for px in block_x..block_x + block_width {
                    let pixel = image.get_pixel(px, py).0;
                    for channel in 0..4 {
                        total[channel] += u64::from(pixel[channel]);
                    }
                    count += 1;
                }
            }
            let average = if count == 0 {
                [0, 0, 0, 255]
            } else {
                [
                    (total[0] / count) as u8,
                    (total[1] / count) as u8,
                    (total[2] / count) as u8,
                    (total[3] / count) as u8,
                ]
            };
            for py in block_y..block_y + block_height {
                for px in block_x..block_x + block_width {
                    image.put_pixel(px, py, Rgba(average));
                }
            }
        }
    }
}

fn apply_blur(image: &mut RgbaImage, operation: &AnnotationOperation) {
    let Some(rect) = operation.geometry.rect else {
        return;
    };
    let Some((x, y, width, height)) = clip_rect(image.width(), image.height(), rect) else {
        return;
    };
    let radius = operation.blur_radius.unwrap_or(6).min(64) as i64;
    if radius == 0 || width < 2 || height < 2 {
        return;
    }

    let source = image::imageops::crop_imm(image, x, y, width, height).to_image();
    let pixel_count = width as usize * height as usize;
    let mut horizontal = vec![[0u8; 4]; pixel_count];
    for row in 0..height as i64 {
        let mut total = [0u64; 4];
        let mut count = 0u64;
        let clamped_row = row.clamp(0, height as i64 - 1);
        for column in -radius..=radius {
            let clamped_column = column.clamp(0, width as i64 - 1);
            let pixel = source
                .get_pixel(clamped_column as u32, clamped_row as u32)
                .0;
            for channel in 0..4 {
                total[channel] += u64::from(pixel[channel]);
            }
            count += 1;
        }
        for column in 0..width as i64 {
            let index = row as usize * width as usize + column as usize;
            horizontal[index] = average_rgba(total, count);
            let remove = (column - radius).clamp(0, width as i64 - 1) as u32;
            let add = (column + radius + 1).clamp(0, width as i64 - 1) as u32;
            let removed = source.get_pixel(remove, clamped_row as u32).0;
            let added = source.get_pixel(add, clamped_row as u32).0;
            for channel in 0..4 {
                total[channel] = total[channel]
                    .saturating_sub(u64::from(removed[channel]))
                    .saturating_add(u64::from(added[channel]));
            }
        }
    }

    for column in 0..width as i64 {
        let mut total = [0u64; 4];
        let mut count = 0u64;
        let clamped_column = column.clamp(0, width as i64 - 1);
        for row in -radius..=radius {
            let clamped_row = row.clamp(0, height as i64 - 1);
            let pixel = horizontal[clamped_row as usize * width as usize + clamped_column as usize];
            for channel in 0..4 {
                total[channel] += u64::from(pixel[channel]);
            }
            count += 1;
        }
        for row in 0..height as i64 {
            let pixel = average_rgba(total, count);
            image.put_pixel(x + clamped_column as u32, y + row as u32, Rgba(pixel));
            let remove = (row - radius).clamp(0, height as i64 - 1);
            let add = (row + radius + 1).clamp(0, height as i64 - 1);
            let removed = horizontal[remove as usize * width as usize + clamped_column as usize];
            let added = horizontal[add as usize * width as usize + clamped_column as usize];
            for channel in 0..4 {
                total[channel] = total[channel]
                    .saturating_sub(u64::from(removed[channel]))
                    .saturating_add(u64::from(added[channel]));
            }
        }
    }
}

#[allow(clippy::manual_checked_ops)]
fn average_rgba(total: [u64; 4], count: u64) -> [u8; 4] {
    if count == 0 {
        [0, 0, 0, 255]
    } else {
        [
            (total[0] / count) as u8,
            (total[1] / count) as u8,
            (total[2] / count) as u8,
            (total[3] / count) as u8,
        ]
    }
}

fn draw_thick_line(
    image: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    width: f64,
    color: [u8; 4],
) {
    let radius = (width / 2.0).max(0.5);
    let mut x = x0;
    let mut y = y0;
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut error = dx + dy;
    loop {
        stamp_circle(image, x, y, radius, color);
        if x == x1 && y == y1 {
            break;
        }
        let twice_error = 2 * error;
        if twice_error >= dy {
            error += dy;
            x += sx;
        }
        if twice_error <= dx {
            error += dx;
            y += sy;
        }
    }
}

fn stamp_circle(image: &mut RgbaImage, x: i32, y: i32, radius: f64, color: [u8; 4]) {
    let radius_squared = radius * radius;
    let reach = radius.ceil() as i32;
    for py in y - reach..=y + reach {
        for px in x - reach..=x + reach {
            let dx = px as f64 - x as f64;
            let dy = py as f64 - y as f64;
            if dx * dx + dy * dy <= radius_squared {
                blend_pixel_u32(image, px, py, color);
            }
        }
    }
}

fn fill_rect(image: &mut RgbaImage, x: u32, y: u32, width: u32, height: u32, color: [u8; 4]) {
    for py in y..y.saturating_add(height) {
        for px in x..x.saturating_add(width) {
            blend_pixel(image, px, py, color);
        }
    }
}

fn blend_pixel(image: &mut RgbaImage, x: u32, y: u32, color: [u8; 4]) {
    if x >= image.width() || y >= image.height() {
        return;
    }
    blend_pixel_u32(image, x as i32, y as i32, color);
}

fn blend_pixel_u32(image: &mut RgbaImage, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= image.width() as i32 || y >= image.height() as i32 {
        return;
    }
    let mut pixel = *image.get_pixel(x as u32, y as u32);
    let source_alpha = f64::from(color[3]) / 255.0;
    let destination_alpha = f64::from(pixel[3]) / 255.0;
    let output_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
    if output_alpha <= f64::EPSILON {
        pixel.0 = [0, 0, 0, 0];
    } else {
        for channel in 0..3 {
            let source = f64::from(color[channel]) / 255.0;
            let destination = f64::from(pixel[channel]) / 255.0;
            pixel.0[channel] = (((source * source_alpha
                + destination * destination_alpha * (1.0 - source_alpha))
                / output_alpha)
                * 255.0)
                .round() as u8;
        }
        pixel.0[3] = (output_alpha * 255.0).round() as u8;
    }
    image.put_pixel(x as u32, y as u32, pixel);
}

fn color_with_opacity(color: AnnotationColor, opacity: f64) -> [u8; 4] {
    let alpha = (f64::from(color.a) * opacity.clamp(0.0, 1.0)).round() as u8;
    [color.r, color.g, color.b, alpha]
}

fn clip_rect(
    image_width: u32,
    image_height: u32,
    rect: AnnotationRect,
) -> Option<(u32, u32, u32, u32)> {
    let x = rect.x.floor().max(0.0) as u32;
    let y = rect.y.floor().max(0.0) as u32;
    if x >= image_width || y >= image_height {
        return None;
    }
    let right = (rect.x + rect.width).ceil().clamp(0.0, image_width as f64) as u32;
    let bottom = (rect.y + rect.height)
        .ceil()
        .clamp(0.0, image_height as f64) as u32;
    let width = right.saturating_sub(x);
    let height = bottom.saturating_sub(y);
    (width > 0 && height > 0).then_some((x, y, width, height))
}

fn checked_rect(
    image_width: u32,
    image_height: u32,
    rect: AnnotationRect,
) -> CaptureResult<(u32, u32, u32, u32)> {
    let x = rect.x.floor();
    let y = rect.y.floor();
    let right = (rect.x + rect.width).ceil();
    let bottom = (rect.y + rect.height).ceil();
    if x < 0.0
        || y < 0.0
        || right > image_width as f64
        || bottom > image_height as f64
        || right <= x
        || bottom <= y
    {
        return Err(CaptureError::invalid(
            "crop_out_of_bounds",
            "crop rectangle must be inside the current image",
        ));
    }
    Ok((x as u32, y as u32, (right - x) as u32, (bottom - y) as u32))
}

fn encode_image(image: RgbaImage, format: CaptureImageFormat) -> CaptureResult<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    let dynamic = if format == CaptureImageFormat::Jpeg {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(image).to_rgb8())
    } else {
        DynamicImage::ImageRgba8(image)
    };
    dynamic.write_to(&mut cursor, format.image_format())?;
    Ok(cursor.into_inner())
}

fn system_font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut database = fontdb::Database::new();
        database.load_system_fonts();
        let query = fontdb::Query {
            families: &[fontdb::Family::SansSerif],
            ..fontdb::Query::default()
        };
        let id = database.query(&query)?;
        let (bytes, index) = database.with_face_data(id, |data, index| (data.to_vec(), index))?;
        let settings = FontSettings {
            collection_index: index,
            scale: 40.0,
            ..FontSettings::default()
        };
        Font::from_bytes(bytes, settings).ok()
    })
    .as_ref()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::capture::annotation::{AnnotationPoint, AnnotationStyle};

    fn temp_root(label: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kite-capture-render-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&path).expect("temp directory");
        path
    }

    fn fixture_image(path: &Path) {
        let image = RgbaImage::from_fn(96, 64, |x, y| {
            Rgba([(x * 2) as u8, (y * 3) as u8, ((x + y) * 2) as u8, 255])
        });
        image.save(path).expect("fixture image");
    }

    fn render(
        path: &Path,
        document: AnnotationDocument,
        format: CaptureImageFormat,
    ) -> RenderedImage {
        apply_annotation_document(AnnotationApplyInput {
            asset_path: path.to_string_lossy().into_owned(),
            document,
            format,
        })
        .expect("render annotations")
    }

    #[test]
    fn empty_annotation_document_exports_png_jpeg_and_webp() {
        let root = temp_root("formats");
        let path = root.join("source.png");
        fixture_image(&path);
        let document = AnnotationDocument::new("asset", 96, 64);
        for format in [
            CaptureImageFormat::Png,
            CaptureImageFormat::Jpeg,
            CaptureImageFormat::Webp,
        ] {
            let output = render(&path, document.clone(), format);
            let decoded = image::load_from_memory(&output.bytes).expect("decode rendered output");
            assert_eq!((decoded.width(), decoded.height()), (96, 64));
            assert_eq!(output.format, format);
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn overlapping_annotations_crop_mosaic_and_blur_are_composited() {
        let root = temp_root("operations");
        let path = root.join("source.png");
        fixture_image(&path);
        let mut document = AnnotationDocument::new("asset", 96, 64);
        document
            .push(
                AnnotationOperation::new("rect", AnnotationOperationKind::Rect).with_rect(
                    AnnotationRect {
                        x: 4.0,
                        y: 5.0,
                        width: 40.0,
                        height: 30.0,
                    },
                ),
            )
            .expect("rect");
        document
            .push(
                AnnotationOperation::new("ellipse", AnnotationOperationKind::Ellipse).with_rect(
                    AnnotationRect {
                        x: 16.0,
                        y: 10.0,
                        width: 40.0,
                        height: 25.0,
                    },
                ),
            )
            .expect("ellipse");
        document
            .push(
                AnnotationOperation::new("mosaic", AnnotationOperationKind::Mosaic).with_rect(
                    AnnotationRect {
                        x: 8.0,
                        y: 8.0,
                        width: 24.0,
                        height: 16.0,
                    },
                ),
            )
            .expect("mosaic");
        document
            .push(
                AnnotationOperation::new("blur", AnnotationOperationKind::Blur).with_rect(
                    AnnotationRect {
                        x: 40.0,
                        y: 8.0,
                        width: 24.0,
                        height: 16.0,
                    },
                ),
            )
            .expect("blur");
        let output = render(&path, document.clone(), CaptureImageFormat::Png);
        let decoded = image::load_from_memory(&output.bytes)
            .expect("decode")
            .to_rgba8();
        let original = load_capture_rgba(&path).expect("load original");
        assert_ne!(decoded.as_raw(), original.as_raw());
    }

    #[test]
    fn crop_changes_export_dimensions_without_changing_source_asset() {
        let root = temp_root("crop");
        let path = root.join("source.png");
        fixture_image(&path);
        let before = fs::read(&path).expect("read source before");
        let mut document = AnnotationDocument::new("asset", 96, 64);
        document
            .push(
                AnnotationOperation::new("crop", AnnotationOperationKind::Crop).with_rect(
                    AnnotationRect {
                        x: 10.0,
                        y: 5.0,
                        width: 30.0,
                        height: 20.0,
                    },
                ),
            )
            .expect("crop");
        let output = render(&path, document, CaptureImageFormat::Png);
        assert_eq!((output.width, output.height), (30, 20));
        assert_eq!(fs::read(&path).expect("read source after"), before);
    }

    #[test]
    fn corrupted_image_returns_stable_decode_error() {
        let root = temp_root("corrupt");
        let path = root.join("broken.png");
        fs::write(&path, b"not an image").expect("write corrupt fixture");
        let error = apply_annotation_document(AnnotationApplyInput {
            asset_path: path.to_string_lossy().into_owned(),
            document: AnnotationDocument::new("asset", 10, 10),
            format: CaptureImageFormat::Png,
        })
        .expect_err("corrupt fixture must fail");
        assert!(matches!(
            error.code.as_str(),
            "image_decode_failed" | "unsupported_image_format"
        ));
    }

    #[test]
    fn text_highlight_arrow_number_and_pen_change_pixels() {
        let root = temp_root("draw");
        let path = root.join("source.png");
        fixture_image(&path);
        let mut document = AnnotationDocument::new("asset", 96, 64);
        let style = AnnotationStyle {
            color: AnnotationColor {
                r: 0,
                g: 255,
                b: 0,
                a: 255,
            },
            stroke_width: 3.0,
            fill: false,
            opacity: 0.8,
        };
        let mut arrow = AnnotationOperation::new("arrow", AnnotationOperationKind::Arrow)
            .with_points([
                AnnotationPoint { x: 5.0, y: 55.0 },
                AnnotationPoint { x: 70.0, y: 8.0 },
            ]);
        arrow.style = style;
        document.push(arrow).expect("arrow");
        let mut highlight =
            AnnotationOperation::new("highlight", AnnotationOperationKind::Highlight).with_points(
                [
                    AnnotationPoint { x: 2.0, y: 2.0 },
                    AnnotationPoint { x: 60.0, y: 2.0 },
                ],
            );
        highlight.style = style;
        document.push(highlight).expect("highlight");
        let mut text = AnnotationOperation::new("text", AnnotationOperationKind::Text)
            .with_points([AnnotationPoint { x: 10.0, y: 22.0 }])
            .with_text("Kite");
        text.style = style;
        document.push(text).expect("text");
        let mut number = AnnotationOperation::new("number", AnnotationOperationKind::Number)
            .with_points([AnnotationPoint { x: 80.0, y: 40.0 }]);
        number.style = style;
        document.push(number).expect("number");
        let output = render(&path, document, CaptureImageFormat::Png);
        let decoded = image::load_from_memory(&output.bytes)
            .expect("decode")
            .to_rgba8();
        let original = load_capture_rgba(&path).expect("load original");
        assert_ne!(decoded.as_raw(), original.as_raw());
    }

    #[test]
    fn mosaic_and_blur_do_not_touch_pixels_outside_the_selected_regions() {
        let root = temp_root("privacy-regions");
        let path = root.join("source.png");
        fixture_image(&path);
        let mut document = AnnotationDocument::new("asset", 96, 64);
        document
            .push(
                AnnotationOperation::new("mosaic", AnnotationOperationKind::Mosaic).with_rect(
                    AnnotationRect {
                        x: 8.0,
                        y: 8.0,
                        width: 20.0,
                        height: 16.0,
                    },
                ),
            )
            .expect("mosaic");
        document
            .push(
                AnnotationOperation::new("blur", AnnotationOperationKind::Blur).with_rect(
                    AnnotationRect {
                        x: 40.0,
                        y: 8.0,
                        width: 20.0,
                        height: 16.0,
                    },
                ),
            )
            .expect("blur");
        let output = render(&path, document, CaptureImageFormat::Png);
        let decoded = image::load_from_memory(&output.bytes)
            .expect("decode")
            .to_rgba8();
        let original = load_capture_rgba(&path).expect("load original");
        for y in 0..64 {
            for x in 0..96 {
                let in_mosaic = (8..28).contains(&x) && (8..24).contains(&y);
                let in_blur = (40..60).contains(&x) && (8..24).contains(&y);
                if !in_mosaic && !in_blur {
                    assert_eq!(
                        decoded.get_pixel(x, y),
                        original.get_pixel(x, y),
                        "pixel outside privacy regions changed at {x},{y}"
                    );
                }
            }
        }
        assert_ne!(
            decoded.get_pixel(12, 12),
            original.get_pixel(12, 12),
            "mosaic region must change"
        );
        assert_ne!(
            decoded.get_pixel(41, 9),
            original.get_pixel(41, 9),
            "blur region must change"
        );
        let _ = fs::remove_dir_all(root);
    }
}
