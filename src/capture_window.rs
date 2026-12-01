use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::RgbaImage;
use kite_core::capture::{
    AnnotationColor, AnnotationDocument, AnnotationOperation, AnnotationOperationKind,
    AnnotationPoint, AnnotationRect, AnnotationStyle, CaptureAsset, CaptureRect,
    CaptureSourceDescriptor, CaptureSourceKind,
};
use kite_core::core_api::{CoreClient, CoreError};
use kite_core::preview::PreviewImageData;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::preview_window::preview_render_image;

const ERROR_TITLE: &str = "截图失败";
const HANDLE_HIT_RADIUS: f32 = 8.0;
const EDITOR_TOOLBAR_HEIGHT: f32 = 48.0;
const EDITOR_STATUS_HEIGHT: f32 = 28.0;

static OVERLAY_WINDOWS: OnceLock<Mutex<Vec<AnyWindowHandle>>> = OnceLock::new();

fn overlay_windows() -> &'static Mutex<Vec<AnyWindowHandle>> {
    OVERLAY_WINDOWS.get_or_init(|| Mutex::new(Vec::new()))
}

#[derive(Clone)]
struct DisplayCapture {
    source: CaptureSourceDescriptor,
    asset: CaptureAsset,
    rgba: Arc<RgbaImage>,
}

#[derive(Clone)]
struct CaptureDesktopSession {
    displays: Arc<Vec<DisplayCapture>>,
    windows: Arc<Vec<CaptureSourceDescriptor>>,
}

#[derive(Deserialize)]
struct SourcesResult {
    sources: Vec<CaptureSourceDescriptor>,
}

#[derive(Deserialize)]
struct CaptureImageResult {
    asset: CaptureAsset,
}

pub(crate) fn open_capture_overlay(cx: &mut App) {
    close_overlays(cx);
    let core = CoreClient::new();
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move { capture_desktop(&core) })
            .await;
        cx.update(|cx| match result {
            Ok(session) => {
                if let Err(error) = open_overlays(session, cx) {
                    show_capture_error(cx, error);
                }
            }
            Err(error) => show_capture_error(cx, error),
        });
    })
    .detach();
}

fn capture_desktop(core: &CoreClient) -> Result<CaptureDesktopSession, String> {
    let sources_result = core
        .invoke("capture.sources", json!({ "includeThumbnails": false }))
        .map_err(core_error_message)?;
    let sources: SourcesResult = serde_json::from_value(sources_result.data)
        .map_err(|error| format!("无法解析截图来源：{error}"))?;
    let mut displays = Vec::new();
    let mut errors = Vec::new();
    for source in sources
        .sources
        .iter()
        .filter(|source| source.kind == CaptureSourceKind::Display)
    {
        let result = core
            .invoke(
                "capture.image",
                json!({
                    "sourceId": source.id,
                    "includeCursor": false,
                    "delayMs": 0,
                }),
            )
            .map_err(core_error_message)
            .and_then(|result| {
                serde_json::from_value::<CaptureImageResult>(result.data)
                    .map_err(|error| format!("无法解析截图结果：{error}"))
            })
            .and_then(|result| {
                let rgba = image::open(result.asset.path())
                    .map_err(|error| format!("无法读取截图临时文件：{error}"))?
                    .into_rgba8();
                Ok(DisplayCapture {
                    source: source.clone(),
                    asset: result.asset,
                    rgba: Arc::new(rgba),
                })
            });
        match result {
            Ok(display) => displays.push(display),
            Err(error) => errors.push(format!("{}: {error}", source.name)),
        }
    }
    if displays.is_empty() {
        return Err(if errors.is_empty() {
            "没有检测到可截图的显示器".to_string()
        } else {
            errors.join("\n")
        });
    }
    let windows = sources
        .sources
        .into_iter()
        .filter(|source| source.kind == CaptureSourceKind::Window)
        .collect();
    Ok(CaptureDesktopSession {
        displays: Arc::new(displays),
        windows: Arc::new(windows),
    })
}

fn open_overlays(session: CaptureDesktopSession, cx: &mut App) -> Result<(), String> {
    close_overlays(cx);
    let displays = cx.displays();
    let mut handles = Vec::new();
    for (index, display_capture) in session.displays.iter().cloned().enumerate() {
        let source_bounds = display_capture
            .source
            .display_bounds
            .ok_or_else(|| format!("显示器 {} 缺少边界信息", display_capture.source.name))?;
        let scale = display_capture.source.scale_factor.max(0.5);
        let logical_bounds = Bounds {
            origin: point(
                px(source_bounds.x as f32 / scale as f32),
                px(source_bounds.y as f32 / scale as f32),
            ),
            size: size(
                px(source_bounds.width as f32 / scale as f32),
                px(source_bounds.height as f32 / scale as f32),
            ),
        };
        let display_id = displays
            .iter()
            .min_by_key(|display| bounds_distance(display.bounds(), logical_bounds))
            .map(|display| display.id());
        let options = WindowOptions {
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(logical_bounds)),
            window_background: WindowBackgroundAppearance::Opaque,
            focus: index == 0,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id,
            ..Default::default()
        };
        let session_for_window = session.clone();
        let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| CaptureOverlayWindow::new(session_for_window.clone(), index, window, cx))
        })
        .map_err(|error| format!("无法打开截图遮罩：{error}"))?;
        handles.push(handle);
    }
    overlay_windows()
        .lock()
        .map_err(|_| "无法保存截图遮罩窗口状态".to_string())?
        .extend(handles);
    Ok(())
}

fn bounds_distance(left: Bounds<Pixels>, right: Bounds<Pixels>) -> i64 {
    let dx = (left.origin.x.as_f32() - right.origin.x.as_f32()).abs();
    let dy = (left.origin.y.as_f32() - right.origin.y.as_f32()).abs();
    let dw = (left.size.width.as_f32() - right.size.width.as_f32()).abs();
    let dh = (left.size.height.as_f32() - right.size.height.as_f32()).abs();
    (dx + dy + dw + dh).round() as i64
}

fn close_overlays(cx: &mut App) {
    let handles = overlay_windows()
        .lock()
        .map(|mut handles| std::mem::take(&mut *handles))
        .unwrap_or_default();
    for handle in handles {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn show_capture_error(cx: &mut App, message: String) {
    eprintln!("Kite capture failed: {message}");
    if let Some(handle) = cx.active_window() {
        let message = message.clone();
        let _ = handle.update(cx, |_, window, cx| {
            window.open_alert_dialog(cx, move |alert, _, _| {
                alert
                    .title(ERROR_TITLE)
                    .description(message.clone())
                    .confirm()
            });
        });
    }
}

fn core_error_message(error: CoreError) -> String {
    match error.recovery {
        Some(recovery) => format!("{:?}：{}。{recovery}", error.kind, error.message),
        None => format!("{:?}：{}", error.kind, error.message),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeEdge {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

enum DragMode {
    None,
    Create,
    Move {
        origin: CaptureRect,
        start_x: f32,
        start_y: f32,
    },
    Resize {
        origin: CaptureRect,
        edge: ResizeEdge,
    },
}

struct CaptureOverlayWindow {
    core: CoreClient,
    session: CaptureDesktopSession,
    display: DisplayCapture,
    background: Arc<RenderImage>,
    display_windows: Vec<usize>,
    highlighted_window: Option<usize>,
    selection: Option<CaptureRect>,
    drag_mode: DragMode,
    anchor: Option<AnnotationPoint>,
    cursor: Option<AnnotationPoint>,
    busy: bool,
    focus_handle: FocusHandle,
}

impl CaptureOverlayWindow {
    fn new(
        session: CaptureDesktopSession,
        display_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let display = session.displays[display_index].clone();
        let background = render_image_from_rgba((*display.rgba).clone());
        let display_bounds = display.source.display_bounds.unwrap_or(CaptureRect {
            x: 0,
            y: 0,
            width: display.asset.width,
            height: display.asset.height,
        });
        let display_windows = session
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                source
                    .display_bounds
                    .and_then(|bounds| bounds.intersection(display_bounds))
                    .map(|_| index)
            })
            .collect();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        window.set_window_title("Kite 截图");
        Self {
            core: CoreClient::new(),
            session,
            display,
            background,
            display_windows,
            highlighted_window: None,
            selection: None,
            drag_mode: DragMode::None,
            anchor: None,
            cursor: None,
            busy: false,
            focus_handle,
        }
    }

    fn image_size(&self) -> (f32, f32) {
        (
            self.display.rgba.width() as f32,
            self.display.rgba.height() as f32,
        )
    }

    fn pointer_to_image(&self, position: Point<Pixels>, window: &Window) -> AnnotationPoint {
        let viewport = window.viewport_size();
        let (width, height) = self.image_size();
        AnnotationPoint {
            x: (position.x.as_f32() / viewport.width.as_f32().max(1.0) * width).clamp(0.0, width)
                as f64,
            y: (position.y.as_f32() / viewport.height.as_f32().max(1.0) * height).clamp(0.0, height)
                as f64,
        }
    }

    fn global_point(&self, point: AnnotationPoint) -> (i32, i32) {
        let origin = self.display.source.display_bounds.unwrap_or_default();
        (
            origin.x.saturating_add(point.x.round() as i32),
            origin.y.saturating_add(point.y.round() as i32),
        )
    }

    fn hover_window_at(&self, point: AnnotationPoint) -> Option<usize> {
        let (x, y) = self.global_point(point);
        self.display_windows.iter().copied().find(|index| {
            self.session
                .windows
                .get(*index)
                .and_then(|source| source.display_bounds)
                .is_some_and(|bounds| bounds.contains(x, y))
        })
    }

    fn cycle_window(&mut self) {
        if self.display_windows.is_empty() {
            self.highlighted_window = None;
            return;
        }
        self.highlighted_window = Some(match self.highlighted_window {
            Some(current) => {
                let position = self
                    .display_windows
                    .iter()
                    .position(|index| *index == current)
                    .unwrap_or(0);
                self.display_windows[(position + 1) % self.display_windows.len()]
            }
            None => self.display_windows[0],
        });
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || event.button != MouseButton::Left {
            return;
        }
        let point = self.pointer_to_image(event.position, window);
        self.anchor = Some(point);
        self.cursor = Some(point);
        let x = point.x.round() as i32;
        let y = point.y.round() as i32;
        if let Some(selection) = self.selection {
            if let Some(edge) = hit_selection_edge(selection, x, y, HANDLE_HIT_RADIUS) {
                self.drag_mode = DragMode::Resize {
                    origin: selection,
                    edge,
                };
            } else if selection.contains(x, y) {
                self.drag_mode = DragMode::Move {
                    origin: selection,
                    start_x: point.x as f32,
                    start_y: point.y as f32,
                };
            } else {
                self.selection = Some(CaptureRect {
                    x,
                    y,
                    width: 0,
                    height: 0,
                });
                self.drag_mode = DragMode::Create;
            }
        } else {
            self.selection = Some(CaptureRect {
                x,
                y,
                width: 0,
                height: 0,
            });
            self.drag_mode = DragMode::Create;
        }
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let point = self.pointer_to_image(event.position, window);
        self.cursor = Some(point);
        if !self.busy {
            match &self.drag_mode {
                DragMode::Create => {
                    if let Some(anchor) = self.anchor {
                        self.selection = Some(normalized_selection(
                            anchor.x.round() as i32,
                            anchor.y.round() as i32,
                            point.x.round() as i32,
                            point.y.round() as i32,
                            self.display.asset.width,
                            self.display.asset.height,
                        ));
                    }
                }
                DragMode::Move {
                    origin,
                    start_x,
                    start_y,
                } => {
                    let dx = point.x as f32 - *start_x;
                    let dy = point.y as f32 - *start_y;
                    self.selection = Some(move_selection(
                        *origin,
                        dx.round() as i32,
                        dy.round() as i32,
                        self.display.asset.width,
                        self.display.asset.height,
                    ));
                }
                DragMode::Resize { origin, edge } => {
                    self.selection = Some(resize_selection(
                        *origin,
                        *edge,
                        point.x.round() as i32,
                        point.y.round() as i32,
                        self.display.asset.width,
                        self.display.asset.height,
                    ));
                }
                DragMode::None => {
                    self.highlighted_window = self.hover_window_at(point);
                }
            }
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_mode = DragMode::None;
        self.anchor = None;
        if self
            .selection
            .is_some_and(|selection| selection.width < 2 || selection.height < 2)
        {
            self.selection = None;
        }
        if self.selection.is_none() && self.highlighted_window.is_some() {
            self.commit(false, cx);
            return;
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.is_held || self.busy {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => close_overlays(cx),
            "tab" => {
                self.selection = None;
                self.cycle_window();
                cx.notify();
            }
            "enter" => self.commit(true, cx),
            _ => {}
        }
    }

    fn select_full_display(&mut self, cx: &mut Context<Self>) {
        self.highlighted_window = None;
        self.selection = Some(CaptureRect {
            x: 0,
            y: 0,
            width: self.display.asset.width,
            height: self.display.asset.height,
        });
        cx.notify();
    }

    fn commit(&mut self, copy_after_open: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let full = CaptureRect {
            x: 0,
            y: 0,
            width: self.display.asset.width,
            height: self.display.asset.height,
        };
        let display_bounds = self.display.source.display_bounds.unwrap_or(full);
        let selection = self
            .selection
            .filter(|rect| rect.width > 1 && rect.height > 1);
        let highlighted = self
            .highlighted_window
            .and_then(|index| self.session.windows.get(index))
            .and_then(|source| source.display_bounds)
            .and_then(|bounds| bounds.intersection(display_bounds))
            .map(|bounds| CaptureRect {
                x: bounds.x.saturating_sub(display_bounds.x),
                y: bounds.y.saturating_sub(display_bounds.y),
                width: bounds.width,
                height: bounds.height,
            });
        let crop = selection.or(highlighted).unwrap_or(full);
        self.busy = true;
        cx.notify();
        let core = self.core.clone();
        let asset = self.display.asset.clone();
        cx.spawn(async move |_this, cx| {
            let result = cx
                .background_spawn(async move { crop_capture_asset(&core, asset, crop, full) })
                .await;
            cx.update(|cx| match result {
                Ok(asset) => {
                    close_overlays(cx);
                    if let Err(error) = open_capture_editor(asset, copy_after_open, cx) {
                        show_capture_error(cx, error);
                    }
                }
                Err(error) => show_capture_error(cx, error),
            });
        })
        .detach();
    }
}

fn crop_capture_asset(
    core: &CoreClient,
    asset: CaptureAsset,
    crop: CaptureRect,
    full: CaptureRect,
) -> Result<CaptureAsset, String> {
    if crop == full {
        return Ok(asset);
    }
    let mut document = AnnotationDocument::new(asset.asset_id.clone(), asset.width, asset.height);
    document
        .push(
            AnnotationOperation::new("capture-crop", AnnotationOperationKind::Crop).with_rect(
                AnnotationRect {
                    x: crop.x as f64,
                    y: crop.y as f64,
                    width: crop.width as f64,
                    height: crop.height as f64,
                },
            ),
        )
        .map_err(|error| format!("无法创建裁剪标注：{error}"))?;
    let result = core
        .invoke(
            "annotation.apply",
            json!({
                "assetPath": asset.temp_path,
                "document": document,
                "format": "png",
            }),
        )
        .map_err(core_error_message)?;
    serde_json::from_value(
        result
            .data
            .get("asset")
            .cloned()
            .ok_or_else(|| "annotation.apply 未返回截图资源".to_string())?,
    )
    .map_err(|error| format!("无法解析裁剪资源：{error}"))
}

fn normalized_selection(
    start_x: i32,
    start_y: i32,
    end_x: i32,
    end_y: i32,
    width: u32,
    height: u32,
) -> CaptureRect {
    let left = start_x.min(end_x).clamp(0, width as i32);
    let top = start_y.min(end_y).clamp(0, height as i32);
    let right = start_x.max(end_x).clamp(0, width as i32);
    let bottom = start_y.max(end_y).clamp(0, height as i32);
    CaptureRect {
        x: left,
        y: top,
        width: right.saturating_sub(left) as u32,
        height: bottom.saturating_sub(top) as u32,
    }
}

fn hit_selection_edge(rect: CaptureRect, x: i32, y: i32, radius: f32) -> Option<ResizeEdge> {
    let radius = radius.round() as i32;
    let left = (x - rect.x).abs() <= radius;
    let right = (x - rect.right()).abs() <= radius;
    let top = (y - rect.y).abs() <= radius;
    let bottom = (y - rect.bottom()).abs() <= radius;
    let within_x = x >= rect.x - radius && x <= rect.right() + radius;
    let within_y = y >= rect.y - radius && y <= rect.bottom() + radius;
    match (left && top, right && top, left && bottom, right && bottom) {
        (true, _, _, _) => Some(ResizeEdge::TopLeft),
        (_, true, _, _) => Some(ResizeEdge::TopRight),
        (_, _, true, _) => Some(ResizeEdge::BottomLeft),
        (_, _, _, true) => Some(ResizeEdge::BottomRight),
        _ if left && within_y => Some(ResizeEdge::Left),
        _ if right && within_y => Some(ResizeEdge::Right),
        _ if top && within_x => Some(ResizeEdge::Top),
        _ if bottom && within_x => Some(ResizeEdge::Bottom),
        _ => None,
    }
}

fn move_selection(rect: CaptureRect, dx: i32, dy: i32, width: u32, height: u32) -> CaptureRect {
    let max_x = width.saturating_sub(rect.width) as i32;
    let max_y = height.saturating_sub(rect.height) as i32;
    CaptureRect {
        x: rect.x.saturating_add(dx).clamp(0, max_x),
        y: rect.y.saturating_add(dy).clamp(0, max_y),
        ..rect
    }
}

fn resize_selection(
    rect: CaptureRect,
    edge: ResizeEdge,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> CaptureRect {
    let mut left = rect.x;
    let mut top = rect.y;
    let mut right = rect.right();
    let mut bottom = rect.bottom();
    match edge {
        ResizeEdge::Top => top = y,
        ResizeEdge::Bottom => bottom = y,
        ResizeEdge::Left => left = x,
        ResizeEdge::Right => right = x,
        ResizeEdge::TopLeft => {
            left = x;
            top = y;
        }
        ResizeEdge::TopRight => {
            right = x;
            top = y;
        }
        ResizeEdge::BottomLeft => {
            left = x;
            bottom = y;
        }
        ResizeEdge::BottomRight => {
            right = x;
            bottom = y;
        }
    }
    normalized_selection(
        left.clamp(0, width as i32),
        top.clamp(0, height as i32),
        right.clamp(0, width as i32),
        bottom.clamp(0, height as i32),
        width,
        height,
    )
}

fn render_image_from_rgba(mut image: RgbaImage) -> Arc<RenderImage> {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    preview_render_image(PreviewImageData {
        width: image.width(),
        height: image.height(),
        bgra: image.into_raw(),
    })
}

impl Focusable for CaptureOverlayWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CaptureOverlayWindow {
    fn render_info_panel(&self, cx: &App) -> AnyElement {
        let (x, y) = self
            .cursor
            .map(|point| self.global_point(point))
            .unwrap_or((0, 0));
        let size = self
            .selection
            .map(|rect| format!("{} × {}", rect.width, rect.height))
            .or_else(|| {
                self.highlighted_window.and_then(|index| {
                    self.session
                        .windows
                        .get(index)
                        .and_then(|source| source.display_bounds)
                        .map(|bounds| format!("{} × {}", bounds.width, bounds.height))
                })
            })
            .unwrap_or_else(|| "拖动框选 · Tab 选择窗口 · Enter 复制".to_string());
        let color = self.cursor.map(|point| {
            let x = (point.x.round() as u32).min(self.display.rgba.width().saturating_sub(1));
            let y = (point.y.round() as u32).min(self.display.rgba.height().saturating_sub(1));
            let pixel = self.display.rgba.get_pixel(x, y);
            format!("#{:02x}{:02x}{:02x}", pixel[0], pixel[1], pixel[2])
        });
        h_flex()
            .absolute()
            .top(px(18.))
            .left(px(18.))
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgba(0x101418e6))
            .border_1()
            .border_color(rgba(0xffffff30))
            .text_xs()
            .text_color(rgb(0xf4f4f5))
            .child(format!("{x}, {y}"))
            .child(size)
            .when_some(color, |this, color| this.child(div().child(color)))
            .when(self.busy, |this| this.child("正在生成截图…"))
            .when_some(
                self.highlighted_window
                    .and_then(|index| self.session.windows.get(index)),
                |this, source| {
                    this.child(
                        div()
                            .max_w(px(420.))
                            .truncate()
                            .text_color(cx.theme().primary)
                            .child(source.name.clone()),
                    )
                },
            )
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .absolute()
            .bottom(px(24.))
            .left_0()
            .w_full()
            .justify_center()
            .child(
                h_flex()
                    .gap_1()
                    .p_1()
                    .rounded_lg()
                    .bg(rgba(0x181b20f2))
                    .border_1()
                    .border_color(rgba(0xffffff28))
                    .child(
                        Button::new("capture-edit")
                            .small()
                            .primary()
                            .label("编辑")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.commit(false, cx)),
                            ),
                    )
                    .child(
                        Button::new("capture-copy").small().label("复制").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.commit(true, cx)),
                        ),
                    )
                    .child(
                        Button::new("capture-window")
                            .small()
                            .outline()
                            .label("窗口")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.selection = None;
                                this.cycle_window();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("capture-fullscreen")
                            .small()
                            .outline()
                            .label("全屏")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.select_full_display(cx);
                                this.commit(false, cx);
                            })),
                    )
                    .child(
                        Button::new("capture-cancel")
                            .small()
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| close_overlays(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_canvas(&self) -> AnyElement {
        let image_width = self.display.asset.width as f32;
        let image_height = self.display.asset.height as f32;
        let selection = self.selection;
        let highlighted = self
            .highlighted_window
            .and_then(|index| self.session.windows.get(index))
            .and_then(|source| source.display_bounds)
            .and_then(|bounds| {
                self.display
                    .source
                    .display_bounds
                    .and_then(|display| bounds.intersection(display))
            })
            .map(|bounds| {
                let display = self.display.source.display_bounds.unwrap_or_default();
                CaptureRect {
                    x: bounds.x.saturating_sub(display.x),
                    y: bounds.y.saturating_sub(display.y),
                    width: bounds.width,
                    height: bounds.height,
                }
            });
        let cursor = self.cursor;
        let background = self.background.clone();
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let local_selection = selection
                    .map(|rect| image_rect_to_bounds(rect, bounds, image_width, image_height));
                let local_highlight = highlighted
                    .map(|rect| image_rect_to_bounds(rect, bounds, image_width, image_height));
                if let Some(selection) = local_selection {
                    paint_dimmed_outside(bounds, selection, window);
                    window.paint_quad(quad(
                        selection,
                        Corners::default(),
                        transparent_black(),
                        px(2.),
                        rgba(0x3b82f6ff),
                        BorderStyle::default(),
                    ));
                    paint_selection_handles(selection, window);
                } else {
                    window.paint_quad(fill(bounds, rgba(0x00000066)));
                }
                if let Some(highlight) = local_highlight {
                    window.paint_quad(quad(
                        highlight,
                        Corners::default(),
                        rgba(0x3b82f622),
                        px(2.),
                        rgba(0x60a5faff),
                        BorderStyle::default(),
                    ));
                }
                if let Some(cursor) = cursor {
                    let cursor_bounds = image_rect_to_bounds(
                        CaptureRect {
                            x: cursor.x.round() as i32,
                            y: cursor.y.round() as i32,
                            width: 1,
                            height: 1,
                        },
                        bounds,
                        image_width,
                        image_height,
                    );
                    paint_magnifier(
                        bounds,
                        cursor_bounds.origin,
                        background.clone(),
                        image_width,
                        image_height,
                        window,
                    );
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

impl Render for CaptureOverlayWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x0b0d10))
            .track_focus(&self.focus_handle)
            .key_context("KiteCaptureOverlay")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(
                img(self.background.clone())
                    .id("capture-overlay-background")
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .child(self.render_canvas())
            .child(self.render_info_panel(cx))
            .child(self.render_toolbar(cx))
    }
}

fn image_rect_to_bounds(
    rect: CaptureRect,
    canvas: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(canvas.origin.x.as_f32() + rect.x as f32 / image_width * canvas.size.width.as_f32()),
            px(canvas.origin.y.as_f32()
                + rect.y as f32 / image_height * canvas.size.height.as_f32()),
        ),
        size: size(
            px(rect.width as f32 / image_width * canvas.size.width.as_f32()),
            px(rect.height as f32 / image_height * canvas.size.height.as_f32()),
        ),
    }
}

fn paint_dimmed_outside(canvas: Bounds<Pixels>, selection: Bounds<Pixels>, window: &mut Window) {
    let color = rgba(0x0000007a);
    let top_height = (selection.origin.y.as_f32() - canvas.origin.y.as_f32()).max(0.0);
    let bottom_top = selection.origin.y.as_f32() + selection.size.height.as_f32();
    let bottom_height =
        (canvas.origin.y.as_f32() + canvas.size.height.as_f32() - bottom_top).max(0.0);
    let left_width = (selection.origin.x.as_f32() - canvas.origin.x.as_f32()).max(0.0);
    let right_left = selection.origin.x.as_f32() + selection.size.width.as_f32();
    let right_width = (canvas.origin.x.as_f32() + canvas.size.width.as_f32() - right_left).max(0.0);
    if top_height > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: canvas.origin,
                size: size(canvas.size.width, px(top_height)),
            },
            color,
        ));
    }
    if bottom_height > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(canvas.origin.x, px(bottom_top)),
                size: size(canvas.size.width, px(bottom_height)),
            },
            color,
        ));
    }
    if left_width > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(canvas.origin.x, selection.origin.y),
                size: size(px(left_width), selection.size.height),
            },
            color,
        ));
    }
    if right_width > 0.0 {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(right_left), selection.origin.y),
                size: size(px(right_width), selection.size.height),
            },
            color,
        ));
    }
}

fn paint_selection_handles(selection: Bounds<Pixels>, window: &mut Window) {
    const SIZE: f32 = 7.0;
    let points = [
        (selection.origin.x.as_f32(), selection.origin.y.as_f32()),
        (
            selection.origin.x.as_f32() + selection.size.width.as_f32(),
            selection.origin.y.as_f32(),
        ),
        (
            selection.origin.x.as_f32(),
            selection.origin.y.as_f32() + selection.size.height.as_f32(),
        ),
        (
            selection.origin.x.as_f32() + selection.size.width.as_f32(),
            selection.origin.y.as_f32() + selection.size.height.as_f32(),
        ),
        (
            selection.origin.x.as_f32() + selection.size.width.as_f32() / 2.0,
            selection.origin.y.as_f32(),
        ),
        (
            selection.origin.x.as_f32() + selection.size.width.as_f32() / 2.0,
            selection.origin.y.as_f32() + selection.size.height.as_f32(),
        ),
        (
            selection.origin.x.as_f32(),
            selection.origin.y.as_f32() + selection.size.height.as_f32() / 2.0,
        ),
        (
            selection.origin.x.as_f32() + selection.size.width.as_f32(),
            selection.origin.y.as_f32() + selection.size.height.as_f32() / 2.0,
        ),
    ];
    for (x, y) in points {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x - SIZE / 2.0), px(y - SIZE / 2.0)),
                size: size(px(SIZE), px(SIZE)),
            },
            rgb(0xffffff),
        ));
    }
}

fn paint_magnifier(
    canvas: Bounds<Pixels>,
    cursor: Point<Pixels>,
    image: Arc<RenderImage>,
    image_width: f32,
    image_height: f32,
    window: &mut Window,
) {
    const WIDTH: f32 = 154.0;
    const HEIGHT: f32 = 104.0;
    const ZOOM: f32 = 6.0;
    let mut x = cursor.x.as_f32() + 18.0;
    let mut y = cursor.y.as_f32() + 18.0;
    if x + WIDTH > canvas.origin.x.as_f32() + canvas.size.width.as_f32() {
        x = cursor.x.as_f32() - WIDTH - 18.0;
    }
    if y + HEIGHT > canvas.origin.y.as_f32() + canvas.size.height.as_f32() {
        y = cursor.y.as_f32() - HEIGHT - 18.0;
    }
    let mag_bounds = Bounds {
        origin: point(px(x), px(y)),
        size: size(px(WIDTH), px(HEIGHT)),
    };
    let image_bounds = Bounds {
        origin: point(
            px(x + WIDTH / 2.0 - cursor.x.as_f32() * ZOOM),
            px(y + HEIGHT / 2.0 - cursor.y.as_f32() * ZOOM),
        ),
        size: size(px(image_width * ZOOM), px(image_height * ZOOM)),
    };
    let _ = window.paint_image(
        mag_bounds,
        image_bounds,
        Corners::default(),
        image,
        0,
        false,
    );
    window.paint_quad(quad(
        mag_bounds,
        Corners::default(),
        transparent_black(),
        px(2.),
        rgb(0xffffff),
        BorderStyle::default(),
    ));
    let center_x = x + WIDTH / 2.0;
    let center_y = y + HEIGHT / 2.0;
    window.paint_quad(fill(
        Bounds {
            origin: point(px(center_x), px(y)),
            size: size(px(1.), px(HEIGHT)),
        },
        rgba(0xff4d4dcc),
    ));
    window.paint_quad(fill(
        Bounds {
            origin: point(px(x), px(center_y)),
            size: size(px(WIDTH), px(1.)),
        },
        rgba(0xff4d4dcc),
    ));
}

fn open_capture_editor(
    asset: CaptureAsset,
    copy_on_open: bool,
    cx: &mut App,
) -> Result<(), String> {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kite 截图编辑器".into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(1080.), px(780.)), cx)),
        window_min_size: Some(size(px(720.), px(520.))),
        ..Default::default()
    };
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| CaptureEditorWindow::new(asset.clone(), copy_on_open, window, cx))
    })
    .map_err(|error| format!("无法打开截图编辑器：{error}"))?;
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorTool {
    Crop,
    Rect,
    Ellipse,
    Arrow,
    Line,
    Pen,
    Text,
    Mosaic,
    Ocr,
}

impl EditorTool {
    const ALL: [Self; 9] = [
        Self::Crop,
        Self::Rect,
        Self::Ellipse,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Text,
        Self::Mosaic,
        Self::Ocr,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Crop => "裁剪",
            Self::Rect => "矩形",
            Self::Ellipse => "椭圆",
            Self::Arrow => "箭头",
            Self::Line => "直线",
            Self::Pen => "画笔",
            Self::Text => "文字",
            Self::Mosaic => "马赛克",
            Self::Ocr => "OCR选区",
        }
    }
}

struct CaptureEditorWindow {
    core: CoreClient,
    asset: CaptureAsset,
    document: AnnotationDocument,
    render_image: Arc<RenderImage>,
    rendered_width: u32,
    rendered_height: u32,
    tool: EditorTool,
    drag_start: Option<AnnotationPoint>,
    draft_rect: Option<AnnotationRect>,
    pen_points: Vec<AnnotationPoint>,
    text_input: Entity<InputState>,
    ocr_region: Option<AnnotationRect>,
    ocr_text: Option<String>,
    color: AnnotationColor,
    stroke_width: f64,
    busy: bool,
    message: Option<SharedString>,
    focus_handle: FocusHandle,
    generation: u64,
    _task: Task<()>,
}

impl CaptureEditorWindow {
    fn new(
        asset: CaptureAsset,
        copy_on_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let image = image::open(asset.path())
            .map(|image| image.into_rgba8())
            .unwrap_or_else(|_| RgbaImage::new(asset.width, asset.height));
        let render_image = render_image_from_rgba(image);
        let rendered_width = asset.width;
        let rendered_height = asset.height;
        let text_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入标注文字")
                .clean_on_escape()
        });
        text_input.update(cx, |input, cx| {
            input.set_value("文字", window, cx);
        });
        let document = AnnotationDocument::new(asset.asset_id.clone(), asset.width, asset.height);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut this = Self {
            core: CoreClient::new(),
            asset,
            document,
            render_image,
            rendered_width,
            rendered_height,
            tool: EditorTool::Rect,
            drag_start: None,
            draft_rect: None,
            pen_points: Vec::new(),
            text_input,
            ocr_region: None,
            ocr_text: None,
            color: AnnotationColor::default(),
            stroke_width: 3.0,
            busy: false,
            message: None,
            focus_handle,
            generation: 0,
            _task: Task::ready(()),
        };
        if copy_on_open {
            this.copy(cx);
        }
        this
    }

    fn image_size(&self) -> (f32, f32) {
        (
            self.rendered_width.max(1) as f32,
            self.rendered_height.max(1) as f32,
        )
    }

    fn pointer_to_image(
        &self,
        position: Point<Pixels>,
        window: &Window,
    ) -> Option<AnnotationPoint> {
        let viewport = window.viewport_size();
        let body_width = viewport.width.as_f32();
        let body_height =
            (viewport.height.as_f32() - EDITOR_TOOLBAR_HEIGHT - EDITOR_STATUS_HEIGHT).max(1.0);
        let (image_width, image_height) = self.image_size();
        let fit = fitted_bounds(body_width, body_height, image_width, image_height, 24.0);
        let local_y = position.y.as_f32() - EDITOR_TOOLBAR_HEIGHT;
        let x = (position.x.as_f32() - fit.origin.x.as_f32()) / fit.size.width.as_f32();
        let y = (local_y - fit.origin.y.as_f32()) / fit.size.height.as_f32();
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            Some(AnnotationPoint {
                x: (x * image_width) as f64,
                y: (y * image_height) as f64,
            })
        } else {
            None
        }
    }

    fn annotation_style(&self) -> AnnotationStyle {
        AnnotationStyle {
            color: self.color,
            stroke_width: self.stroke_width,
            fill: false,
            opacity: 1.0,
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || event.button != MouseButton::Left {
            return;
        }
        let Some(point) = self.pointer_to_image(event.position, window) else {
            return;
        };
        if self.tool == EditorTool::Text {
            let text = self.text_input.read(cx).value().trim().to_string();
            if text.is_empty() {
                self.message = Some("请先输入文字".into());
                cx.notify();
                return;
            }
            let mut operation =
                AnnotationOperation::new(annotation_id("text"), AnnotationOperationKind::Text)
                    .with_points([point])
                    .with_text(text)
                    .with_font_size(24.0);
            operation.style = self.annotation_style();
            self.apply_edit("push", Some(operation), cx);
            return;
        }
        self.drag_start = Some(point);
        self.draft_rect = Some(AnnotationRect {
            x: point.x,
            y: point.y,
            width: 0.0,
            height: 0.0,
        });
        self.pen_points = vec![point];
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(start), Some(point)) = (
            self.drag_start,
            self.pointer_to_image(event.position, window),
        ) else {
            return;
        };
        match self.tool {
            EditorTool::Arrow | EditorTool::Line => {
                self.pen_points = vec![start, point];
            }
            EditorTool::Pen => {
                if self
                    .pen_points
                    .last()
                    .is_none_or(|last| (last.x - point.x).hypot(last.y - point.y) >= 2.0)
                {
                    self.pen_points.push(point);
                }
            }
            _ => {
                self.draft_rect = Some(normalized_annotation_rect(start, point));
            }
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag_start.take().is_none() {
            return;
        }
        let rect = self.draft_rect.take();
        let points = std::mem::take(&mut self.pen_points);
        if self.tool == EditorTool::Ocr {
            self.ocr_region = rect.filter(|rect| annotation_rect_positive(*rect));
            self.ocr_text = None;
            self.message = self
                .ocr_region
                .map(|_| "已选择 OCR 区域，点击“OCR复制”或“TXT”".into())
                .or_else(|| Some("请拖选 OCR 区域".into()));
            cx.notify();
            return;
        }
        let operation = match self.tool {
            EditorTool::Crop | EditorTool::Rect | EditorTool::Ellipse | EditorTool::Mosaic => rect
                .filter(|rect| annotation_rect_positive(*rect))
                .map(|rect| {
                    let kind = match self.tool {
                        EditorTool::Crop => AnnotationOperationKind::Crop,
                        EditorTool::Rect => AnnotationOperationKind::Rect,
                        EditorTool::Ellipse => AnnotationOperationKind::Ellipse,
                        EditorTool::Mosaic => AnnotationOperationKind::Mosaic,
                        _ => unreachable!(),
                    };
                    let mut operation =
                        AnnotationOperation::new(annotation_id("shape"), kind).with_rect(rect);
                    operation.style = self.annotation_style();
                    if kind == AnnotationOperationKind::Mosaic {
                        operation.block_size = Some(12);
                    }
                    operation
                }),
            EditorTool::Arrow | EditorTool::Line => (points.len() >= 2).then(|| {
                let kind = if self.tool == EditorTool::Arrow {
                    AnnotationOperationKind::Arrow
                } else {
                    AnnotationOperationKind::Line
                };
                let mut operation =
                    AnnotationOperation::new(annotation_id("line"), kind).with_points(points);
                operation.style = self.annotation_style();
                operation
            }),
            EditorTool::Pen => (points.len() >= 2).then(|| {
                let mut operation =
                    AnnotationOperation::new(annotation_id("pen"), AnnotationOperationKind::Pen)
                        .with_points(points);
                operation.style = self.annotation_style();
                operation
            }),
            EditorTool::Text => None,
            EditorTool::Ocr => unreachable!(),
        };
        if let Some(operation) = operation {
            self.apply_edit("push", Some(operation), cx);
        } else {
            cx.notify();
        }
    }

    fn apply_edit(
        &mut self,
        action: &'static str,
        operation: Option<AnnotationOperation>,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        let operation = operation.and_then(|operation| serde_json::to_value(operation).ok());
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    edit_and_render(core, asset_path, document, action, operation)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.busy = false;
                match result {
                    Ok((document, image)) => {
                        this.document = document;
                        this.rendered_width = image.width();
                        this.rendered_height = image.height();
                        this.render_image = render_image_from_rgba(image);
                        this.ocr_region = None;
                        this.ocr_text = None;
                        this.message = None;
                    }
                    Err(error) => this.message = Some(error.into()),
                }
                cx.notify();
            });
        });
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke(
                        "output.copy",
                        json!({
                            "assetPath": asset_path,
                            "document": document,
                            "format": "png",
                        }),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok(_) => "已复制到剪贴板".into(),
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    core.invoke(
                        "output.save",
                        json!({
                            "assetPath": asset_path,
                            "document": document,
                            "format": "png",
                        }),
                    )
                    .map_err(core_error_message)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok(result) => result
                        .data
                        .get("artifact")
                        .and_then(|artifact| artifact.get("path"))
                        .and_then(Value::as_str)
                        .map(|path| format!("已保存：{path}").into())
                        .unwrap_or_else(|| "已保存".into()),
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn ocr_copy(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let region = self.ocr_region.and_then(annotation_rect_value);
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let text = recognize_ocr_text(core.clone(), asset_path, region)?;
                    if text.trim().is_empty() {
                        return Err("没有识别到文字".to_string());
                    }
                    core.invoke("output.copy", json!({ "text": text }))
                        .map_err(core_error_message)?;
                    Ok(text)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok(text) => {
                        let characters = text.chars().count();
                        this.ocr_text = Some(text);
                        format!("已复制 OCR 文本（{characters} 字）").into()
                    }
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn save_ocr_text(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let region = self.ocr_region.and_then(annotation_rect_value);
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let text = recognize_ocr_text(core.clone(), asset_path, region)?;
                    if text.trim().is_empty() {
                        return Err("没有识别到文字".to_string());
                    }
                    let saved = core
                        .invoke("output.saveText", json!({ "text": text }))
                        .map_err(core_error_message)?;
                    let path = saved
                        .data
                        .get("artifact")
                        .and_then(|artifact| artifact.get("path"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(|| "output.saveText 未返回文件路径".to_string())?;
                    Ok((text, path))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.message = Some(match result {
                    Ok((text, path)) => {
                        this.ocr_text = Some(text);
                        format!("OCR 文本已保存：{path}").into()
                    }
                    Err(error) => error.into(),
                });
                cx.notify();
            });
        });
    }

    fn share(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let core = self.core.clone();
        let asset_path = self.asset.temp_path.clone();
        let document = self.document.clone();
        let window_handle = crate::file_clipboard::window_hwnd(window)
            .ok()
            .map(|hwnd| hwnd.0 as usize as u64);
        let result = core
            .invoke(
                "output.share",
                json!({
                    "assetPath": asset_path,
                    "document": document,
                    "format": "png",
                    "windowHandle": window_handle,
                }),
            )
            .map_err(core_error_message);
        self.busy = false;
        self.message = Some(match result {
            Ok(_) => "已打开系统分享".into(),
            Err(error) => format!("系统分享不可用：{error}").into(),
        });
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut toolbar = h_flex()
            .h(px(EDITOR_TOOLBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar);
        for tool in EditorTool::ALL {
            let button = Button::new(format!("capture-tool-{}", tool.label()))
                .small()
                .label(tool.label());
            let button = if self.tool == tool {
                button.primary()
            } else {
                button.outline()
            };
            toolbar = toolbar.child(button.on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.tool = tool;
                    cx.notify();
                },
            )));
        }
        toolbar
            .child(div().w(px(8.)))
            .child(
                Input::new(&self.text_input)
                    .aria_label("标注文字")
                    .w(px(140.)),
            )
            .child(div().w(px(8.)))
            .child(
                Button::new("capture-undo")
                    .small()
                    .outline()
                    .label("撤销")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.apply_edit("undo", None, cx)
                        }),
                    ),
            )
            .child(
                Button::new("capture-redo")
                    .small()
                    .outline()
                    .label("重做")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.apply_edit("redo", None, cx)
                        }),
                    ),
            )
            .child(div().flex_1())
            .child(
                Button::new("capture-editor-ocr-copy")
                    .small()
                    .outline()
                    .label("OCR复制")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ocr_copy(cx))),
            )
            .child(
                Button::new("capture-editor-ocr-txt")
                    .small()
                    .outline()
                    .label("TXT")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_ocr_text(cx))),
            )
            .child(
                Button::new("capture-editor-copy")
                    .small()
                    .label("复制")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy(cx))),
            )
            .child(
                Button::new("capture-editor-save")
                    .small()
                    .primary()
                    .label("保存")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx))),
            )
            .child(
                Button::new("capture-editor-share")
                    .small()
                    .outline()
                    .label("分享")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.share(window, cx)),
                    ),
            )
            .into_any_element()
    }

    fn render_canvas(&self) -> AnyElement {
        let render_image = self.render_image.clone();
        let image_width = self.rendered_width.max(1) as f32;
        let image_height = self.rendered_height.max(1) as f32;
        let draft_rect = self.draft_rect;
        let ocr_region = self.ocr_region;
        let pen_points = self.pen_points.clone();
        let tool = self.tool;
        let color = self.color;
        let stroke_width = self.stroke_width;
        canvas(
            move |_, _, _| (),
            move |bounds, _, window, _| {
                let fit = fitted_bounds(
                    bounds.size.width.as_f32(),
                    bounds.size.height.as_f32(),
                    image_width,
                    image_height,
                    24.0,
                );
                let image_bounds = Bounds {
                    origin: point(
                        bounds.origin.x + fit.origin.x,
                        bounds.origin.y + fit.origin.y,
                    ),
                    size: fit.size,
                };
                let _ = window.paint_image(
                    image_bounds,
                    image_bounds,
                    Corners::default(),
                    render_image,
                    0,
                    false,
                );
                if let Some(rect) = draft_rect {
                    let rect =
                        annotation_rect_to_bounds(rect, image_bounds, image_width, image_height);
                    window.paint_quad(quad(
                        rect,
                        Corners::default(),
                        transparent_black(),
                        px(2.),
                        rgba(0x3b82f6ff),
                        BorderStyle::default(),
                    ));
                }
                if let Some(rect) = ocr_region {
                    let rect =
                        annotation_rect_to_bounds(rect, image_bounds, image_width, image_height);
                    window.paint_quad(quad(
                        rect,
                        Corners::default(),
                        rgba(0xf59e0b12),
                        px(2.),
                        rgba(0xf59e0bff),
                        BorderStyle::default(),
                    ));
                }
                if matches!(tool, EditorTool::Arrow | EditorTool::Line | EditorTool::Pen)
                    && pen_points.len() >= 2
                {
                    let mut builder = PathBuilder::stroke(px(stroke_width as f32));
                    for (index, point) in pen_points.iter().enumerate() {
                        let mapped =
                            image_point_to_local(*point, image_bounds, image_width, image_height);
                        if index == 0 {
                            builder.move_to(mapped);
                        } else {
                            builder.line_to(mapped);
                        }
                    }
                    let path = builder.build();
                    if let Ok(path) = path {
                        window.paint_path(path, annotation_color(color));
                    }
                }
            },
        )
        .size_full()
        .into_any_element()
    }

    fn render_status(&self, cx: &App) -> AnyElement {
        h_flex()
            .h(px(EDITOR_STATUS_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("{} × {}", self.asset.width, self.asset.height))
            .child(format!("{} 个标注", self.document.operations.len()))
            .when_some(self.ocr_text.as_ref(), |this, text| {
                this.child(format!("OCR {} 字", text.chars().count()))
            })
            .when(self.busy, |this| this.child("处理中…"))
            .when_some(self.message.clone(), |this, message| {
                this.child(div().ml_auto().max_w(px(680.)).truncate().child(message))
            })
            .into_any_element()
    }
}

impl Focusable for CaptureEditorWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CaptureEditorWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .key_context("KiteCaptureEditor")
            .child(self.render_toolbar(cx))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .bg(rgb(0x14171b))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .child(self.render_canvas()),
            )
            .child(self.render_status(cx))
    }
}

fn edit_and_render(
    core: CoreClient,
    asset_path: String,
    document: AnnotationDocument,
    action: &'static str,
    operation: Option<Value>,
) -> Result<(AnnotationDocument, RgbaImage), String> {
    let edited = core
        .invoke(
            "annotation.edit",
            json!({
                "document": document,
                "action": action,
                "operation": operation,
            }),
        )
        .map_err(core_error_message)?;
    let document: AnnotationDocument = serde_json::from_value(
        edited
            .data
            .get("document")
            .cloned()
            .ok_or_else(|| "annotation.edit 未返回文档".to_string())?,
    )
    .map_err(|error| format!("无法解析标注文档：{error}"))?;
    let rendered = core
        .invoke(
            "annotation.apply",
            json!({
                "assetPath": asset_path,
                "document": document,
                "format": "png",
            }),
        )
        .map_err(core_error_message)?;
    let asset: CaptureAsset = serde_json::from_value(
        rendered
            .data
            .get("asset")
            .cloned()
            .ok_or_else(|| "annotation.apply 未返回渲染资源".to_string())?,
    )
    .map_err(|error| format!("无法解析渲染资源：{error}"))?;
    let image = image::open(asset.path())
        .map_err(|error| format!("无法读取渲染图片：{error}"))?
        .into_rgba8();
    Ok((document, image))
}

fn annotation_rect_value(rect: AnnotationRect) -> Option<Value> {
    Some(json!({
        "x": rect.x.max(0.0).round() as u64,
        "y": rect.y.max(0.0).round() as u64,
        "width": rect.width.max(0.0).round() as u64,
        "height": rect.height.max(0.0).round() as u64,
    }))
}

fn recognize_ocr_text(
    core: CoreClient,
    asset_path: String,
    region: Option<Value>,
) -> Result<String, String> {
    let result = core
        .invoke(
            "ocr.recognize",
            json!({
                "assetPath": asset_path,
                "region": region,
                "minimumConfidence": 0.0,
            }),
        )
        .map_err(core_error_message)?;
    result
        .data
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "ocr.recognize 未返回文本".to_string())
}

fn fitted_bounds(
    width: f32,
    height: f32,
    image_width: f32,
    image_height: f32,
    padding: f32,
) -> Bounds<Pixels> {
    let available_width = (width - padding * 2.0).max(1.0);
    let available_height = (height - padding * 2.0).max(1.0);
    let scale = (available_width / image_width).min(available_height / image_height);
    let fitted_width = image_width * scale;
    let fitted_height = image_height * scale;
    Bounds {
        origin: point(
            px((width - fitted_width) / 2.0),
            px((height - fitted_height) / 2.0),
        ),
        size: size(px(fitted_width), px(fitted_height)),
    }
}

fn annotation_rect_to_bounds(
    rect: AnnotationRect,
    image_bounds: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(image_bounds.origin.x.as_f32()
                + rect.x as f32 / image_width * image_bounds.size.width.as_f32()),
            px(image_bounds.origin.y.as_f32()
                + rect.y as f32 / image_height * image_bounds.size.height.as_f32()),
        ),
        size: size(
            px(rect.width as f32 / image_width * image_bounds.size.width.as_f32()),
            px(rect.height as f32 / image_height * image_bounds.size.height.as_f32()),
        ),
    }
}

fn image_point_to_local(
    image_point: AnnotationPoint,
    image_bounds: Bounds<Pixels>,
    image_width: f32,
    image_height: f32,
) -> Point<Pixels> {
    point(
        px(image_bounds.origin.x.as_f32()
            + image_point.x as f32 / image_width * image_bounds.size.width.as_f32()),
        px(image_bounds.origin.y.as_f32()
            + image_point.y as f32 / image_height * image_bounds.size.height.as_f32()),
    )
}

fn normalized_annotation_rect(start: AnnotationPoint, end: AnnotationPoint) -> AnnotationRect {
    AnnotationRect {
        x: start.x.min(end.x),
        y: start.y.min(end.y),
        width: (start.x - end.x).abs(),
        height: (start.y - end.y).abs(),
    }
}

fn annotation_rect_positive(rect: AnnotationRect) -> bool {
    rect.width >= 2.0 && rect.height >= 2.0
}

fn annotation_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}

fn annotation_color(color: AnnotationColor) -> Hsla {
    rgba(u32::from_be_bytes([color.r, color.g, color.b, color.a])).into()
}
