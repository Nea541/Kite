use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use atomicwrites::{AllowOverwrite, AtomicFile, DisallowOverwrite};
use chrono::Local;
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
// gpui_kit::* re-exports GPUI's `test` attribute. Keep Rust's built-in
// test attribute in scope so #[test] and #[gpui_kit::test] expand once.
use kite_core::core_api::{
    MindmapBoundaryEditDto, MindmapConnectorKindDto, MindmapCoreDocumentDto, MindmapDateKindDto,
    MindmapDatePlacementDto, MindmapDatePrecisionDto, MindmapDateRequestDto, MindmapDateStyleDto,
    MindmapDateTargetDto, MindmapDocumentDto, MindmapDocumentStylePatchDto, MindmapEditDto,
    MindmapFieldValueDto, MindmapGraphStructureDto, MindmapObjectFieldPatchDto,
    MindmapRelationshipEditDto, MindmapSceneDto, MindmapSheetEditDto, MindmapSummaryEditDto,
    MindmapTodoDto, MindmapTodoStatusDto, MindmapTopicMarkerDto, MindmapTopicMarkersDto,
    MindmapTopicStyleDto, new_topic_id, paths_refer_to_same_file,
};
use kite_core::mindmap_ui_perf::{MindmapFrameInteraction, MindmapRenderCounts, MindmapUiMetrics};
use serde_json::{Value, json};
#[cfg(test)]
use std::prelude::v1::test;

use crate::actions::*;
use crate::mindmap_actions::MindmapToggleTodo;
use crate::mindmap_content_ui::{self, MindmapAttachmentRef, MindmapContentSnapshot};
use crate::mindmap_ui_model::{
    MINDMAP_CANVAS_OVERSCAN, MindmapBoundaryVisual, MindmapLayout, MindmapNavigationDirection,
    MindmapNodeLayout, MindmapOutlineRow, MindmapOverlayRect, MindmapRange,
    MindmapRelationshipVisual, MindmapSceneIndex, MindmapSelection, MindmapSummaryVisual,
    MindmapTopic, MindmapTree, MindmapViewport, letter_spacing_preview, measurement_number,
    missing_font_family, overlay_rect_for_topic_ids_indexed, resolve_render_font,
    system_date_pattern, system_font_families, topic_json,
};
use crate::windows_capability_ui as capability;

const MINDMAP_MIN_ZOOM: f32 = 0.05;
const MINDMAP_EXTREME_OVERVIEW_ZOOM: f32 = 0.08;
const MINDMAP_OVERVIEW_MARKER_CELL_PX: f32 = 3.0;
const MINDMAP_DENSE_CANVAS_ZOOM: f32 = 0.12;
const MINDMAP_DENSE_CANVAS_NODES: usize = 160;

fn clamp_mindmap_zoom(zoom: f32, max_zoom: f32) -> f32 {
    zoom.clamp(MINDMAP_MIN_ZOOM, max_zoom)
}

fn should_use_dense_canvas(zoom: f32, visible_nodes: usize) -> bool {
    zoom <= MINDMAP_DENSE_CANVAS_ZOOM || visible_nodes > MINDMAP_DENSE_CANVAS_NODES
}

fn use_clustered_dense_markers(zoom: f32) -> bool {
    zoom <= MINDMAP_EXTREME_OVERVIEW_ZOOM
}

fn should_paint_dense_edges(zoom: f32) -> bool {
    !use_clustered_dense_markers(zoom)
}

#[derive(Clone, Debug)]
struct MindmapSnapshot {
    content_json: String,
}

impl MindmapSnapshot {
    fn from_document(document: &MindmapDocumentDto) -> Self {
        Self {
            content_json: document.content_json.clone(),
        }
    }
}

#[derive(Clone, Debug)]
struct PreparedContentState {
    path: PathBuf,
    core_document: MindmapCoreDocumentDto,
    sheet_index: usize,
    recovery_path: PathBuf,
    collapsed: BTreeSet<String>,
    document: MindmapDocumentDto,
    tree: MindmapTree,
    layout: MindmapLayout,
    selection: MindmapSelection,
    graph: GraphDraft,
    outline_rows: Vec<MindmapOutlineRow>,
    outline_total_matches: usize,
    outline_truncated: bool,
    style_draft: MindmapTopicStyleDto,
    markers: MindmapTopicMarkersDto,
    todo: MindmapTodoDto,
    date: DateDraft,
    content_snapshot: MindmapContentSnapshot,
    active_relationship_id: Option<String>,
    active_boundary_id: Option<String>,
    active_summary_id: Option<String>,
}

#[derive(Clone, Debug)]
struct GraphDraft {
    structure: MindmapGraphStructureDto,
    connector: MindmapConnectorKindDto,
    corner_radius: u16,
    width: String,
    color: String,
    pattern: String,
}

fn input_event_kind(event: &InputEvent) -> &'static str {
    match event {
        InputEvent::Change => "change",
        InputEvent::PressEnter { .. } => "press_enter",
        InputEvent::Focus => "focus",
        InputEvent::Blur => "blur",
    }
}

fn navigation_direction_kind(direction: MindmapNavigationDirection) -> &'static str {
    match direction {
        MindmapNavigationDirection::Up => "up",
        MindmapNavigationDirection::Down => "down",
        MindmapNavigationDirection::Left => "left",
        MindmapNavigationDirection::Right => "right",
    }
}

impl Default for GraphDraft {
    fn default() -> Self {
        Self {
            structure: MindmapGraphStructureDto::LogicRight,
            connector: MindmapConnectorKindDto::Curved,
            corner_radius: 12,
            width: "2pt".to_string(),
            color: "#8F9BA8".to_string(),
            pattern: "solid".to_string(),
        }
    }
}

#[derive(Clone, Debug)]
struct DateDraft {
    style: MindmapDateStyleDto,
    precision: MindmapDatePrecisionDto,
    target: MindmapDateTargetDto,
    placement: MindmapDatePlacementDto,
    kind: MindmapDateKindDto,
}

impl Default for DateDraft {
    fn default() -> Self {
        Self {
            style: MindmapDateStyleDto::Iso,
            precision: MindmapDatePrecisionDto::DateOnly,
            target: MindmapDateTargetDto::Title,
            placement: MindmapDatePlacementDto::End,
            kind: MindmapDateKindDto::Date,
        }
    }
}

#[derive(Clone, Debug)]
struct EdgeRender {
    from_x: f32,
    from_y: f32,
    to_x: f32,
    to_y: f32,
    color: Hsla,
}

#[derive(Clone, Debug)]
struct EdgePaintStyle {
    width: f32,
    connector: MindmapConnectorKindDto,
    corner_radius: f32,
    pattern: String,
}

#[derive(Clone, Debug)]
struct DenseNodeRender {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct DenseMarkerCell {
    column: i32,
    row: i32,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct DenseMarkerPlan {
    node_count: usize,
    cells: Vec<DenseMarkerCell>,
    selected: Vec<usize>,
}

fn plan_dense_markers(nodes: &[DenseNodeRender]) -> DenseMarkerPlan {
    let mut cells = BTreeSet::new();
    let mut selected = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.selected {
            selected.push(index);
            continue;
        }
        let center_x = node.left + node.width / 2.0;
        let center_y = node.top + node.height / 2.0;
        cells.insert(DenseMarkerCell {
            column: (center_x / MINDMAP_OVERVIEW_MARKER_CELL_PX).floor() as i32,
            row: (center_y / MINDMAP_OVERVIEW_MARKER_CELL_PX).floor() as i32,
        });
    }
    DenseMarkerPlan {
        node_count: nodes.len(),
        cells: cells.into_iter().collect(),
        selected,
    }
}

#[cfg(test)]
impl DenseMarkerPlan {
    fn marker_component_count(&self) -> usize {
        self.cells.len() + self.selected.len()
    }

    fn scene_primitive_count(&self) -> usize {
        usize::from(!self.cells.is_empty()) + self.selected.len()
    }
}

fn dense_marker_cell_bounds(origin: Point<Pixels>, cell: DenseMarkerCell) -> Bounds<Pixels> {
    Bounds {
        origin: point(
            px(origin.x.as_f32() + cell.column as f32 * MINDMAP_OVERVIEW_MARKER_CELL_PX),
            px(origin.y.as_f32() + cell.row as f32 * MINDMAP_OVERVIEW_MARKER_CELL_PX),
        ),
        size: size(
            px(MINDMAP_OVERVIEW_MARKER_CELL_PX),
            px(MINDMAP_OVERVIEW_MARKER_CELL_PX),
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DenseNodePaintLayer {
    Fill,
    Selection,
}

fn dense_node_paint_layer(selected: bool) -> DenseNodePaintLayer {
    if selected {
        DenseNodePaintLayer::Selection
    } else {
        DenseNodePaintLayer::Fill
    }
}

fn push_rect_path(builder: &mut PathBuilder, rect: Bounds<Pixels>) {
    let right = rect.origin + point(rect.size.width, px(0.0));
    let bottom_left = rect.origin + point(px(0.0), rect.size.height);
    let bottom_right = rect.origin + rect.size.into();
    builder.move_to(rect.origin);
    builder.line_to(right);
    builder.line_to(bottom_right);
    builder.line_to(bottom_left);
    builder.close();
}

#[allow(clippy::too_many_arguments)]
fn clip_segment_to_bounds(
    start_x: f32,
    start_y: f32,
    end_x: f32,
    end_y: f32,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
) -> Option<(f32, f32, f32, f32)> {
    let dx = end_x - start_x;
    let dy = end_y - start_y;
    let p = [-dx, dx, -dy, dy];
    let q = [
        start_x - min_x,
        max_x - start_x,
        start_y - min_y,
        max_y - start_y,
    ];
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;
    for index in 0..4 {
        if p[index].abs() <= f32::EPSILON {
            if q[index] < 0.0 {
                return None;
            }
            continue;
        }
        let ratio = q[index] / p[index];
        if p[index] < 0.0 {
            if ratio > t1 {
                return None;
            }
            t0 = t0.max(ratio);
        } else {
            if ratio < t0 {
                return None;
            }
            t1 = t1.min(ratio);
        }
    }
    Some((
        start_x + t0 * dx,
        start_y + t0 * dy,
        start_x + t1 * dx,
        start_y + t1 * dy,
    ))
}

#[derive(Clone, Debug)]
struct RelationshipOverlayRender {
    id: String,
    start_x: f32,
    start_y: f32,
    end_x: f32,
    end_y: f32,
    label_x: f32,
    label_y: f32,
    label: String,
    active: bool,
    complete: bool,
}

#[derive(Clone, Debug)]
struct BoundaryOverlayRender {
    id: String,
    rect: MindmapOverlayRect,
    label: String,
    active: bool,
    complete: bool,
}

#[derive(Clone, Debug)]
struct SummaryOverlayRender {
    id: String,
    rect: MindmapOverlayRect,
    badge_x: f32,
    badge_y: f32,
    badge_width: f32,
    badge_height: f32,
    label: String,
    active: bool,
    complete: bool,
}

#[derive(Clone, Debug, Default)]
struct AdvancedOverlayRender {
    relationships: Vec<RelationshipOverlayRender>,
    boundaries: Vec<BoundaryOverlayRender>,
    summaries: Vec<SummaryOverlayRender>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MindmapViewportCacheKey {
    layout_revision: u64,
    canvas_width: f32,
    canvas_height: f32,
    pan_x: f32,
    pan_y: f32,
    zoom: f32,
    edge_padding: f32,
}

pub struct MindmapWindow {
    path: PathBuf,
    embedded: bool,
    allow_close: bool,
    document: MindmapDocumentDto,
    core_document: MindmapCoreDocumentDto,
    sheet_index: usize,
    tree: MindmapTree,
    layout: MindmapLayout,
    scene_index: MindmapSceneIndex,
    layout_revision: u64,
    viewport_cache_key: Option<MindmapViewportCacheKey>,
    visible_node_indices: Vec<usize>,
    visible_edge_indices: Vec<usize>,
    render_edges: Rc<Vec<EdgeRender>>,
    selection: MindmapSelection,
    collapsed: BTreeSet<String>,
    search_input: Entity<InputState>,
    inline_input: Entity<InputState>,
    date_input: Entity<InputState>,
    time_input: Entity<InputState>,
    relationship_end1_input: Entity<InputState>,
    relationship_end2_input: Entity<InputState>,
    boundary_owner_input: Entity<InputState>,
    boundary_range_input: Entity<InputState>,
    summary_owner_input: Entity<InputState>,
    summary_range_input: Entity<InputState>,
    summary_title_input: Entity<InputState>,
    note_plain_input: Entity<InputState>,
    note_html_input: Entity<InputState>,
    hyperlink_input: Entity<InputState>,
    image_src_input: Entity<InputState>,
    attachment_topic_id_input: Entity<InputState>,
    attachment_title_input: Entity<InputState>,
    attachment_href_input: Entity<InputState>,
    editing_id: Option<String>,
    graph: GraphDraft,
    style_draft: MindmapTopicStyleDto,
    markers: MindmapTopicMarkersDto,
    todo: MindmapTodoDto,
    date: DateDraft,
    content_snapshot: MindmapContentSnapshot,
    zoom: f32,
    pan: Point<Pixels>,
    panning: bool,
    last_pointer: Option<Point<Pixels>>,
    canvas_size: (f32, f32),
    outline_rows: Vec<MindmapOutlineRow>,
    outline_total_matches: usize,
    outline_truncated: bool,
    outline_scroll: UniformListScrollHandle,
    inspector_scroll: ScrollHandle,
    opened_at: Instant,
    pending_interaction: Option<(MindmapFrameInteraction, Instant)>,
    metrics: Rc<RefCell<MindmapUiMetrics>>,
    show_inspector: bool,
    zen_mode: bool,
    copied_topic_json: Option<String>,
    copied_style: Option<MindmapTopicStyleDto>,
    active_relationship_id: Option<String>,
    active_boundary_id: Option<String>,
    active_summary_id: Option<String>,
    system_fonts: Vec<String>,
    session: Option<capability::MindmapUiSession>,
    undo_stack: Vec<MindmapSnapshot>,
    redo_stack: Vec<MindmapSnapshot>,
    recovery_path: PathBuf,
    status: SharedString,
    error: Option<SharedString>,
    focus_handle: FocusHandle,
    _search_subscription: Subscription,
    _inline_subscription: Subscription,
    _note_plain_subscription: Subscription,
    _date_subscription: Subscription,
    _time_subscription: Subscription,
}

#[derive(Clone, Debug)]
pub(crate) enum MindmapDocumentEvent {
    OpenRequested(PathBuf),
    NewRequested(PathBuf),
    SaveAsRequested,
    Saved(Result<(), String>),
    SavedAs(Result<PathBuf, String>),
}

thread_local! {
    static OPEN_MINDMAP_WINDOWS: RefCell<Vec<(PathBuf, AnyWindowHandle)>> = const { RefCell::new(Vec::new()) };
}

fn mindmap_window_paths_match(first: &Path, second: &Path) -> bool {
    same_file_path(first, second).unwrap_or_else(|_| {
        let first = first.to_string_lossy();
        let second = second.to_string_lossy();
        if cfg!(windows) {
            first.eq_ignore_ascii_case(&second)
        } else {
            first == second
        }
    })
}

fn forget_open_mindmap_window(path: &Path, window_id: gpui_kit::WindowId) {
    OPEN_MINDMAP_WINDOWS.with(|windows| {
        windows.borrow_mut().retain(|(registered_path, handle)| {
            handle.window_id() != window_id || !mindmap_window_paths_match(registered_path, path)
        });
    });
}

pub(crate) fn open_mindmap_window(path: PathBuf, cx: &mut App) -> Result<(), String> {
    let existing = OPEN_MINDMAP_WINDOWS.with(|windows| {
        windows
            .borrow()
            .iter()
            .find(|(registered_path, _)| mindmap_window_paths_match(registered_path, &path))
            .map(|(_, handle)| *handle)
    });
    if let Some(handle) = existing {
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            return Ok(());
        }
        OPEN_MINDMAP_WINDOWS.with(|windows| {
            windows
                .borrow_mut()
                .retain(|(_, registered)| registered.window_id() != handle.window_id());
        });
    }

    let title = path
        .file_name()
        .map(|name| format!("Kite Mindmap · {}", name.to_string_lossy()))
        .unwrap_or_else(|| "Kite Mindmap".to_string());
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::centered(size(px(1320.), px(860.)), cx)),
        window_min_size: Some(size(px(860.), px(600.))),
        ..Default::default()
    };
    let path_for_window = path.clone();
    let (handle, _) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| MindmapWindow::new(path_for_window, window, cx))
    })
    .map_err(|error| format!("无法打开 Mindmap 编辑器：{error}"))?;
    OPEN_MINDMAP_WINDOWS.with(|windows| {
        windows.borrow_mut().push((path, handle));
    });
    let _ = handle.update(cx, |_, window, _| window.activate_window());
    Ok(())
}

impl MindmapWindow {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_mode(path, false, window, cx)
    }

    pub(crate) fn new_embedded(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_mode(path, true, window, cx)
    }

    fn new_with_mode(
        path: PathBuf,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索主题")
                .clean_on_escape()
        });
        let inline_input = cx.new(|cx| InputState::new(window, cx).clean_on_escape());
        let now = Local::now();
        let date_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder("YYYY-MM-DD")
                .clean_on_escape();
            input.set_value(now.format("%Y-%m-%d").to_string(), window, cx);
            input
        });
        let time_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder("HH:MM:SS")
                .clean_on_escape();
            input.set_value(now.format("%H:%M:%S").to_string(), window, cx);
            input
        });
        let relationship_end1_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("关系起点 topic id")
                .clean_on_escape()
        });
        let relationship_end2_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("关系终点 topic id")
                .clean_on_escape()
        });
        let boundary_owner_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("外框所属父主题 id")
                .clean_on_escape()
        });
        let boundary_range_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("(start,end)")
                .clean_on_escape()
        });
        let summary_owner_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("概要所属父主题 id")
                .clean_on_escape()
        });
        let summary_range_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("(start,end)")
                .clean_on_escape()
        });
        let summary_title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("概要标题")
                .clean_on_escape()
        });
        let note_plain_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("纯文本备注")
                .clean_on_escape()
        });
        let note_html_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("realHTML 备注片段")
                .clean_on_escape()
        });
        let hyperlink_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://、mailto: 或本地路径")
                .clean_on_escape()
        });
        let image_src_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("xap:resources/image.png")
                .clean_on_escape()
        });
        let attachment_topic_id_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("附件子主题 id")
                .clean_on_escape()
        });
        let attachment_title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("附件名称")
                .clean_on_escape()
        });
        let attachment_href_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("xap:resources/... 或 URL")
                .clean_on_escape()
        });
        let search_subscription = cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    this.refresh_outline(cx);
                    cx.notify();
                }
                this.trace_acceptance(cx, "input_event", || {
                    serde_json::json!({
                        "input": "search",
                        "event": input_event_kind(event),
                        "value": this.search_input.read(cx).value().to_string(),
                    })
                });
            },
        );
        let inline_subscription = cx.subscribe_in(
            &inline_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        this.commit_inline_edit(window, cx);
                    }
                    InputEvent::Blur if this.editing_id.is_some() => {
                        this.commit_inline_edit(window, cx);
                    }
                    _ => {}
                }
                this.trace_acceptance(cx, "input_event", || {
                    serde_json::json!({
                        "input": "inline",
                        "event": input_event_kind(event),
                        "value": this.inline_input.read(cx).value().to_string(),
                    })
                });
            },
        );
        let note_plain_subscription = cx.subscribe_in(
            &note_plain_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                this.trace_acceptance(cx, "input_event", || {
                    serde_json::json!({
                        "input": "note_plain",
                        "event": input_event_kind(event),
                        "value": this.note_plain_input.read(cx).value().to_string(),
                    })
                });
            },
        );
        let date_subscription =
            cx.subscribe_in(&date_input, window, |this, _, event: &InputEvent, _, cx| {
                this.trace_acceptance(cx, "input_event", || {
                    serde_json::json!({
                        "input": "date",
                        "event": input_event_kind(event),
                        "value": this.date_input.read(cx).value().to_string(),
                    })
                });
            });
        let time_subscription =
            cx.subscribe_in(&time_input, window, |this, _, event: &InputEvent, _, cx| {
                this.trace_acceptance(cx, "input_event", || {
                    serde_json::json!({
                        "input": "time",
                        "event": input_event_kind(event),
                        "value": this.time_input.read(cx).value().to_string(),
                    })
                });
            });
        let recovery_path = capability::mindmap_recovery_path(&path);
        let mut this = Self {
            path: path.clone(),
            embedded,
            allow_close: false,
            document: MindmapDocumentDto {
                path: path.display().to_string(),
                content_json: "[]".to_string(),
                source_sha256: String::new(),
                sheet_count: 0,
                entry_count: 0,
            },
            core_document: MindmapCoreDocumentDto {
                source_sha256: String::new(),
                sheet_count: 0,
                topic_count: 0,
                max_depth: 0,
                sheets: Vec::new(),
            },
            sheet_index: 0,
            tree: MindmapTree::default(),
            layout: MindmapLayout::default(),
            scene_index: MindmapSceneIndex::default(),
            layout_revision: 0,
            viewport_cache_key: None,
            visible_node_indices: Vec::new(),
            visible_edge_indices: Vec::new(),
            render_edges: Rc::new(Vec::new()),
            selection: MindmapSelection::default(),
            collapsed: BTreeSet::new(),
            search_input,
            inline_input,
            date_input,
            time_input,
            relationship_end1_input,
            relationship_end2_input,
            boundary_owner_input,
            boundary_range_input,
            summary_owner_input,
            summary_range_input,
            summary_title_input,
            note_plain_input,
            note_html_input,
            hyperlink_input,
            image_src_input,
            attachment_topic_id_input,
            attachment_title_input,
            attachment_href_input,
            editing_id: None,
            graph: GraphDraft::default(),
            style_draft: default_topic_style_dto(),
            markers: empty_markers(),
            todo: MindmapTodoDto {
                status: MindmapTodoStatusDto::NotStarted,
                progress_eighths: None,
                is_complete: false,
                task_presentation: None,
                todo_status: Some("todo".to_string()),
                todo_progress: Some(0.0),
            },
            date: DateDraft::default(),
            content_snapshot: MindmapContentSnapshot::default(),
            zoom: 0.82,
            pan: point(px(0.), px(0.)),
            panning: false,
            last_pointer: None,
            canvas_size: (980.0, 680.0),
            outline_rows: Vec::new(),
            outline_total_matches: 0,
            outline_truncated: false,
            outline_scroll: UniformListScrollHandle::new(),
            inspector_scroll: ScrollHandle::new(),
            opened_at: Instant::now(),
            pending_interaction: None,
            metrics: Rc::new(RefCell::new(MindmapUiMetrics::new())),
            show_inspector: true,
            zen_mode: false,
            copied_topic_json: None,
            copied_style: None,
            active_relationship_id: None,
            active_boundary_id: None,
            active_summary_id: None,
            system_fonts: system_font_families(),
            session: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            recovery_path,
            status: "正在通过 Rust Core 读取 XMind…".into(),
            error: None,
            focus_handle: cx.focus_handle(),
            _search_subscription: search_subscription,
            _inline_subscription: inline_subscription,
            _note_plain_subscription: note_plain_subscription,
            _date_subscription: date_subscription,
            _time_subscription: time_subscription,
        };
        this.reload(cx);
        this.sync_advanced_inputs(window, cx);
        this.sync_content_inputs(window, cx);
        if !embedded {
            this.install_close_guard(window, cx);
        }
        cx.defer_in(window, move |this, window, cx| {
            this.fit_canvas(cx);
            if !embedded {
                window.activate_window();
            }
            this.focus_canvas(window, cx);
            cx.notify();
        });
        this
    }

    fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let window_id = window.window_handle().window_id();
        window.on_window_should_close(cx, move |window, app| {
            let Some(entity) = weak.upgrade() else {
                return true;
            };
            let (allow_close, dirty, path) = entity.read_with(app, |this, _| {
                (this.allow_close, this.is_dirty(), this.path.clone())
            });
            if allow_close || !dirty {
                forget_open_mindmap_window(&path, window_id);
                return true;
            }
            if window.has_active_dialog(app) {
                return false;
            }
            let dialog_entity = entity.downgrade();
            let path_for_discard = path.clone();
            let path_for_save = path;
            window.open_dialog(app, move |_dialog, _, cx| {
                let discard = dialog_entity.clone();
                let save = dialog_entity.clone();
                let path_for_discard = path_for_discard.clone();
                let path_for_save = path_for_save.clone();
                Dialog::new(cx)
                    .title("有未保存的更改")
                    .content(|content, _, _| {
                        content.child("这个 Mindmap 尚未保存。关闭前要保存吗？")
                    })
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("mindmap-close-cancel")
                                    .label("取消")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("mindmap-close-discard")
                                    .danger()
                                    .label("不保存")
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let discarded = discard
                                            .update(cx, |this, cx| {
                                                if !this.is_dirty() {
                                                    this.allow_close = true;
                                                    return true;
                                                }
                                                let Some(session) = this.session.clone() else {
                                                    this.fail("Mindmap capability session 不可用");
                                                    cx.notify();
                                                    return false;
                                                };
                                                match capability::mindmap_recovery_discard(
                                                    &this.recovery_path,
                                                    session.content.content_json.clone(),
                                                ) {
                                                    Ok(()) => {
                                                        this.allow_close = true;
                                                        true
                                                    }
                                                    Err(error) => {
                                                        this.fail(format!(
                                                            "无法丢弃未保存改动：{error}"
                                                        ));
                                                        cx.notify();
                                                        false
                                                    }
                                                }
                                            })
                                            .unwrap_or(false);
                                        if discarded {
                                            forget_open_mindmap_window(
                                                &path_for_discard,
                                                window_id,
                                            );
                                            window.remove_window();
                                        }
                                    }),
                            )
                            .child(
                                Button::new("mindmap-close-save")
                                    .primary()
                                    .label("保存并关闭")
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let saved = save
                                            .update(cx, |this, cx| {
                                                if this.flush_dirty(cx) {
                                                    this.allow_close = true;
                                                    true
                                                } else {
                                                    false
                                                }
                                            })
                                            .unwrap_or(false);
                                        if saved {
                                            forget_open_mindmap_window(&path_for_save, window_id);
                                            window.remove_window();
                                        }
                                    }),
                            ),
                    )
            });
            false
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let session = match capability::open_mindmap_document(&self.path) {
            Ok(session) => session,
            Err(error) => {
                self.fail(error.to_string());
                cx.notify();
                return;
            }
        };
        self.session = Some(session.clone());
        let core = session.content.core_document.clone();
        let document = session.content.document.clone();
        let candidate_sheet = self.sheet_index.min(core.sheets.len().saturating_sub(1));
        let search_query = self.search_input.read(cx).value().to_string();
        let prepared = match self.prepare_document_state(
            document,
            self.path.clone(),
            core,
            candidate_sheet,
            &self.collapsed,
            &search_query,
            None,
            true,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail(format!("无法重新载入 Mindmap：{error}"));
                cx.notify();
                return;
            }
        };
        let topic_count = prepared.tree.topics.len();
        let sheet_count = prepared.core_document.sheet_count;
        let recovery_pending = session.recovery_pending;
        self.session = Some(session);
        self.commit_prepared_state(
            prepared,
            format!("Rust Core 已读取 {topic_count} 个主题 · {sheet_count} 个 sheet · 显式保存")
                .into(),
            cx,
        );
        if recovery_pending {
            self.status = "发现可恢复的未保存 Mindmap 改动".into();
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_loaded_document(
        &mut self,
        document: MindmapDocumentDto,
        path: PathBuf,
        core_document: MindmapCoreDocumentDto,
        sheet_index: usize,
        collapsed: &BTreeSet<String>,
        reset_selection: bool,
        status: SharedString,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let search_query = self.search_input.read(cx).value().to_string();
        let prepared = self.prepare_document_state(
            document,
            path,
            core_document,
            sheet_index,
            collapsed,
            &search_query,
            None,
            reset_selection,
        )?;
        self.commit_prepared_state(prepared, status, cx);
        Ok(())
    }

    fn fail(&mut self, error: impl Into<SharedString>) {
        self.error = Some(error.into());
        self.status = "操作失败".into();
    }

    fn refresh_outline(&mut self, cx: &mut Context<Self>) {
        let snapshot = self
            .tree
            .outline_snapshot(&self.search_input.read(cx).value(), &self.collapsed);
        self.outline_rows = snapshot.rows;
        self.outline_total_matches = snapshot.total_matches;
        self.outline_truncated = snapshot.truncated;
    }

    fn load_inspector(&mut self, _cx: &mut Context<Self>) {
        self.load_inspector_from_tree();
    }

    fn selected_topic(&self) -> Option<&MindmapTopic> {
        self.tree.selected(self.selection.primary())
    }

    fn primary_id(&self) -> Option<String> {
        self.selection.primary().map(ToOwned::to_owned)
    }

    fn select(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = id {
            self.selection.replace(&self.tree, id);
        } else {
            self.selection.clear();
        }
        self.editing_id = None;
        self.sync_advanced_inputs(window, cx);
        self.load_inspector(cx);
        self.sync_content_inputs(window, cx);
        self.trace_acceptance(cx, "selection_changed", || serde_json::json!({}));
        cx.notify();
    }

    fn select_with_focus(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(id, window, cx);
        self.focus_canvas(window, cx);
    }

    fn navigate_topic(
        &mut self,
        direction: MindmapNavigationDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        let direction_kind = navigation_direction_kind(direction);
        let Some(target_id) = self
            .tree
            .navigation_target(&topic_id, direction, &self.collapsed)
        else {
            self.trace_acceptance(cx, "navigation", || {
                serde_json::json!({
                    "direction": direction_kind,
                    "from": topic_id,
                    "to": null,
                    "changed": false,
                })
            });
            self.focus_canvas(window, cx);
            return;
        };
        self.select(Some(target_id.clone()), window, cx);
        self.ensure_topic_visible(&target_id, window);
        self.trace_acceptance(cx, "navigation", || {
            serde_json::json!({
                "direction": direction_kind,
                "from": topic_id,
                "to": target_id,
                "changed": true,
            })
        });
        self.focus_canvas(window, cx);
        cx.notify();
    }

    fn update_canvas_size(&mut self, window: &Window) {
        let viewport = window.viewport_size();
        let (outline_width, inspector_width, vertical_chrome) =
            canvas_chrome_insets(self.zen_mode, self.show_inspector);
        self.canvas_size = (
            (viewport.width.as_f32() - outline_width - inspector_width).max(320.0),
            (viewport.height.as_f32() - vertical_chrome).max(260.0),
        );
    }

    fn ensure_topic_visible(&mut self, topic_id: &str, window: &Window) {
        self.update_canvas_size(window);
        let Some(node) = self
            .scene_index
            .node(topic_id)
            .and_then(|index| self.layout.nodes.get(index))
        else {
            return;
        };
        let (delta_x, delta_y) = reveal_pan_delta(
            self.canvas_size.0,
            self.canvas_size.1,
            &self.layout,
            self.pan.x.as_f32(),
            self.pan.y.as_f32(),
            node,
        );
        if delta_x.abs() > 0.5 || delta_y.abs() > 0.5 {
            self.pan.x += px(delta_x);
            self.pan.y += px(delta_y);
        }
    }

    fn select_with_modifiers(
        &mut self,
        id: String,
        shift: bool,
        toggle: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tree = self.tree.clone();
        if shift {
            self.selection.extend_sibling(&tree, &id);
        } else if toggle {
            self.selection.toggle_sibling(&tree, &id);
        } else {
            self.selection.replace(&tree, id);
        }
        self.editing_id = None;
        self.sync_advanced_inputs(window, cx);
        self.load_inspector(cx);
        self.sync_content_inputs(window, cx);
        self.focus_canvas(window, cx);
        cx.notify();
    }

    fn sync_advanced_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        let ordered = self.selection.ordered_ids(&self.tree);
        let primary = self.selection.primary().map(ToOwned::to_owned);
        let second = ordered
            .iter()
            .find(|id| Some(id.as_str()) != primary.as_deref())
            .cloned()
            .unwrap_or_default();
        let range_target = self.selection.range_target(&self.tree);
        let owner = range_target
            .as_ref()
            .map(|target| target.owner_id.clone())
            .unwrap_or_default();
        let range = range_target
            .as_ref()
            .map(|target| target.range_string())
            .unwrap_or_default();
        self.relationship_end1_input.update(cx, |input, cx| {
            input.set_value(primary.clone().unwrap_or_default(), window, cx)
        });
        self.relationship_end2_input
            .update(cx, |input, cx| input.set_value(second.clone(), window, cx));
        self.boundary_owner_input
            .update(cx, |input, cx| input.set_value(owner.clone(), window, cx));
        self.boundary_range_input
            .update(cx, |input, cx| input.set_value(range.clone(), window, cx));
        self.summary_owner_input
            .update(cx, |input, cx| input.set_value(owner, window, cx));
        self.summary_range_input
            .update(cx, |input, cx| input.set_value(range, window, cx));
        self.summary_title_input
            .update(cx, |input, cx| input.set_value("概要", window, cx));
    }

    fn sync_content_inputs(&self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = &self.content_snapshot;
        self.note_plain_input.update(cx, |input, cx| {
            input.set_value(snapshot.plain_note.clone().unwrap_or_default(), window, cx)
        });
        self.note_html_input.update(cx, |input, cx| {
            input.set_value(
                snapshot.real_html_note.clone().unwrap_or_default(),
                window,
                cx,
            )
        });
        self.hyperlink_input.update(cx, |input, cx| {
            input.set_value(snapshot.hyperlink.clone().unwrap_or_default(), window, cx)
        });
        self.image_src_input.update(cx, |input, cx| {
            input.set_value(snapshot.image_src.clone().unwrap_or_default(), window, cx)
        });
        let attachment = snapshot.attachments.first();
        self.attachment_topic_id_input.update(cx, |input, cx| {
            input.set_value(
                attachment
                    .map(|attachment| attachment.topic_id.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.attachment_title_input.update(cx, |input, cx| {
            input.set_value(
                attachment
                    .map(|attachment| attachment.title.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.attachment_href_input.update(cx, |input, cx| {
            input.set_value(
                attachment
                    .map(|attachment| attachment.href.clone())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
    }
    fn rebuild_layout(&mut self) {
        let result = self.layout_from_content_scene(
            &self.document.content_json,
            &self.tree,
            self.sheet_index,
            &self.collapsed,
            &self.graph,
        );
        match result {
            Ok(layout) => {
                self.replace_layout(layout);
                self.reconcile_selection_to_layout();
                if self
                    .error
                    .as_ref()
                    .is_some_and(|error| error.to_string().starts_with("无法更新 Mindmap 布局："))
                {
                    self.error = None;
                }
            }
            Err(error) => {
                self.error = Some(format!("无法更新 Mindmap 布局：{error}").into());
                self.status = "布局更新失败".into();
            }
        }
    }

    fn layout_from_content_scene(
        &self,
        content_json: &str,
        tree: &MindmapTree,
        sheet_index: usize,
        collapsed: &BTreeSet<String>,
        graph: &GraphDraft,
    ) -> Result<MindmapLayout, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "Mindmap capability session is unavailable".to_string())?;
        let scene = capability::mindmap_scene(
            session,
            sheet_index as u32,
            collapsed.iter().cloned().collect(),
            graph.structure,
            graph.connector,
            f64::from(self.zoom),
        )
        .map_err(|error| error.to_string())?;
        if scene.scene_json.is_empty() || content_json.is_empty() {
            return Err("Core 返回了空 Mindmap 场景".to_string());
        }
        self.layout_from_scene_dto(tree, &scene, sheet_index, collapsed)
    }

    fn layout_from_scene_dto(
        &self,
        tree: &MindmapTree,
        scene: &MindmapSceneDto,
        sheet_index: usize,
        collapsed: &BTreeSet<String>,
    ) -> Result<MindmapLayout, String> {
        if scene.sheet_index != sheet_index as u32 {
            return Err(format!(
                "Core 返回了 sheet {}，当前 sheet 是 {}",
                scene.sheet_index, sheet_index
            ));
        }
        let layout = MindmapLayout::from_scene_json(&scene.scene_json)?;
        let node_count = usize::try_from(scene.node_count)
            .map_err(|_| "Core scene node_count 超出平台范围".to_string())?;
        let edge_count = usize::try_from(scene.edge_count)
            .map_err(|_| "Core scene edge_count 超出平台范围".to_string())?;
        if node_count != layout.nodes.len() {
            return Err(format!(
                "Core scene node_count={} 与投影节点数 {} 不一致",
                node_count,
                layout.nodes.len()
            ));
        }
        if edge_count != layout.edges.len() {
            return Err(format!(
                "Core scene edge_count={} 与投影连线数 {} 不一致",
                edge_count,
                layout.edges.len()
            ));
        }
        validate_layout_projection(tree, &layout, collapsed)?;
        Ok(layout)
    }

    fn reconcile_selection_to_layout(&mut self) {
        if let Some(selected) = self.selection.primary().map(ToOwned::to_owned)
            && self.scene_index.node(&selected).is_none()
        {
            if let Some(root_id) = self.tree.root_id.clone() {
                self.selection.replace(&self.tree, root_id);
            } else {
                self.selection.clear();
            }
        }
        self.selection.retain_valid(&self.tree);
    }

    #[cfg(test)]
    fn record_success(
        &mut self,
        previous: MindmapDocumentDto,
        next: MindmapDocumentDto,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous_ids = self.tree.topics.keys().cloned().collect::<BTreeSet<_>>();
        let search_query = self.search_input.read(cx).value().to_string();
        let prepared = match self.prepare_document_state(
            next,
            self.path.clone(),
            self.core_document.clone(),
            self.sheet_index,
            &self.collapsed,
            &search_query,
            Some(&previous_ids),
            false,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail(format!("无法提交 Mindmap 保存结果：{error}"));
                cx.notify();
                return false;
            }
        };
        let recovery_path = prepared.recovery_path.clone();

        self.undo_stack
            .push(MindmapSnapshot::from_document(&previous));
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        if let Some(session) = self.session.as_mut() {
            session.state.dirty = false;
            session.state.external_changed = false;
            session.recovery_pending = false;
        }
        self.commit_prepared_state(prepared, "已通过 Rust Core 原子保存".into(), cx);
        let _ = fs::remove_file(recovery_path);
        true
    }

    fn inspector_drafts_for(
        tree: &MindmapTree,
        selection: &MindmapSelection,
    ) -> (MindmapTopicStyleDto, MindmapTopicMarkersDto, MindmapTodoDto) {
        if let Some((style, markers, todo)) = tree.selected(selection.primary()).map(|topic| {
            (
                style_dto_from_topic(topic),
                markers_dto_from_topic(topic),
                todo_dto_from_topic(topic),
            )
        }) {
            return (style, markers, todo);
        }
        (
            default_topic_style_dto(),
            empty_markers(),
            MindmapTodoDto {
                status: MindmapTodoStatusDto::NotStarted,
                progress_eighths: None,
                is_complete: false,
                task_presentation: None,
                todo_status: Some("todo".to_string()),
                todo_progress: Some(0.0),
            },
        )
    }

    fn content_snapshot_for(
        content_json: &str,
        sheet_index: usize,
        selection: &MindmapSelection,
    ) -> Result<MindmapContentSnapshot, String> {
        let Some(topic_id) = selection.primary() else {
            return Ok(MindmapContentSnapshot::default());
        };
        MindmapContentSnapshot::from_content_json(content_json, sheet_index, topic_id)
            .map_err(|error| format!("无法读取主题内容：{error}"))
    }
    #[cfg(test)]
    fn prepare_content_state(
        &self,
        next_content: String,
        search_query: &str,
        previous_topic_ids: Option<&BTreeSet<String>>,
    ) -> Result<PreparedContentState, String> {
        let mut document = self.document.clone();
        document.content_json = next_content;
        self.prepare_document_state(
            document,
            self.path.clone(),
            self.core_document.clone(),
            self.sheet_index,
            &self.collapsed,
            search_query,
            previous_topic_ids,
            false,
        )
    }

    #[cfg(test)]
    fn apply_local_content(
        &mut self,
        previous: MindmapDocumentDto,
        next_content: String,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let previous_ids = self.tree.topics.keys().cloned().collect::<BTreeSet<_>>();
        let search_query = self.search_input.read(cx).value().to_string();
        let prepared =
            match self.prepare_content_state(next_content, &search_query, Some(&previous_ids)) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.fail(format!("无法应用 Mindmap 内容：{error}"));
                    cx.notify();
                    return false;
                }
            };
        self.undo_stack
            .push(MindmapSnapshot::from_document(&previous));
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        if let Some(session) = self.session.as_mut() {
            session.state.dirty = true;
        }
        self.commit_prepared_state(prepared, format!("{label} · 测试快照").into(), cx);
        self.sync_advanced_inputs(window, cx);
        self.sync_content_inputs(window, cx);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_document_state(
        &self,
        document: MindmapDocumentDto,
        path: PathBuf,
        core_document: MindmapCoreDocumentDto,
        sheet_index: usize,
        collapsed: &BTreeSet<String>,
        search_query: &str,
        previous_topic_ids: Option<&BTreeSet<String>>,
        reset_selection: bool,
    ) -> Result<PreparedContentState, String> {
        let tree = MindmapTree::from_content_json_sheet(&document.content_json, sheet_index)?;
        let graph = graph_draft_from_tree(&tree);
        let layout = self.layout_from_content_scene(
            &document.content_json,
            &tree,
            sheet_index,
            collapsed,
            &graph,
        )?;

        let new_topic_id = previous_topic_ids.and_then(|previous| {
            tree.preorder_topic_ids()
                .into_iter()
                .find(|id| !previous.contains(id))
        });
        let mut selection = self.selection.clone();
        if reset_selection {
            selection.clear();
        } else if let Some(new_topic_id) = new_topic_id {
            selection.replace(&tree, new_topic_id);
        } else {
            selection.retain_valid(&tree);
        }
        if selection
            .primary()
            .is_none_or(|selected| layout.node(selected).is_none())
        {
            if let Some(root_id) = tree.root_id.clone() {
                selection.replace(&tree, root_id);
            } else {
                selection.clear();
            }
        }
        selection.retain_valid(&tree);
        let content_snapshot =
            Self::content_snapshot_for(&document.content_json, sheet_index, &selection)?;

        let outline = tree.outline_snapshot(search_query, collapsed);
        let (style_draft, markers, todo) = Self::inspector_drafts_for(&tree, &selection);
        let active_relationship_id = self.active_relationship_id.clone().filter(|id| {
            tree.advanced
                .relationships
                .iter()
                .any(|relationship| relationship.id == *id)
        });
        let active_boundary_id = self.active_boundary_id.clone().filter(|id| {
            tree.advanced
                .boundaries
                .iter()
                .any(|boundary| boundary.id == *id)
        });
        let active_summary_id = self.active_summary_id.clone().filter(|id| {
            tree.advanced
                .summaries
                .iter()
                .any(|summary| summary.id == *id)
        });

        Ok(PreparedContentState {
            path: path.clone(),
            core_document,
            sheet_index,
            recovery_path: capability::mindmap_recovery_path(&path),
            collapsed: collapsed.clone(),
            document,
            tree,
            layout,
            selection,
            graph,
            outline_rows: outline.rows,
            outline_total_matches: outline.total_matches,
            outline_truncated: outline.truncated,
            style_draft,
            markers,
            todo,
            date: self.date.clone(),
            content_snapshot,
            active_relationship_id,
            active_boundary_id,
            active_summary_id,
        })
    }

    fn commit_prepared_state(
        &mut self,
        prepared: PreparedContentState,
        status: SharedString,
        cx: &mut Context<Self>,
    ) {
        self.path = prepared.path;
        self.core_document = prepared.core_document;
        self.sheet_index = prepared.sheet_index;
        self.recovery_path = prepared.recovery_path;
        self.collapsed = prepared.collapsed;
        self.document = prepared.document;
        self.tree = prepared.tree;
        self.replace_layout(prepared.layout);
        self.selection = prepared.selection;
        self.graph = prepared.graph;
        self.outline_rows = prepared.outline_rows;
        self.outline_total_matches = prepared.outline_total_matches;
        self.outline_truncated = prepared.outline_truncated;
        self.style_draft = prepared.style_draft;
        self.markers = prepared.markers;
        self.todo = prepared.todo;
        self.date = prepared.date;
        self.content_snapshot = prepared.content_snapshot;
        self.active_relationship_id = prepared.active_relationship_id;
        self.active_boundary_id = prepared.active_boundary_id;
        self.active_summary_id = prepared.active_summary_id;
        self.error = None;
        self.status = status;
        cx.notify();
    }

    fn apply_capability_session(
        &mut self,
        mut session: capability::MindmapUiSession,
        status: &str,
        previous_topic_ids: Option<&BTreeSet<String>>,
        reset_selection: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let core_document = session.content.core_document.clone();
        let document = session.content.document.clone();
        let path = session
            .descriptor
            .path
            .clone()
            .unwrap_or_else(|| self.path.clone());
        if session.state.dirty {
            if let Err(error) = capability::mindmap_recovery_write(
                &path,
                &session.content.source_sha256,
                &session.content.content_json,
                &self.recovery_path,
            ) {
                self.fail(format!("写入恢复日志失败：{error}"));
                cx.notify();
                return false;
            }
            session.recovery_pending = true;
        }
        let candidate_sheet = self
            .sheet_index
            .min(core_document.sheets.len().saturating_sub(1));
        let search_query = self.search_input.read(cx).value().to_string();
        let mut session = session;
        session.content.can_undo = !self.undo_stack.is_empty();
        session.content.can_redo = !self.redo_stack.is_empty();
        session.content.undo_depth = self.undo_stack.len();
        session.content.redo_depth = self.redo_stack.len();
        self.session = Some(session);
        let prepared = match self.prepare_document_state(
            document,
            path,
            core_document,
            candidate_sheet,
            &self.collapsed,
            &search_query,
            previous_topic_ids,
            reset_selection,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.fail(format!("无法提交 Mindmap capability 结果：{error}"));
                cx.notify();
                return false;
            }
        };
        self.commit_prepared_state(prepared, status.into(), cx);
        true
    }

    fn remember_undo(&mut self) {
        self.undo_stack
            .push(MindmapSnapshot::from_document(&self.document));
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        if let Some(session) = self.session.as_mut() {
            session.content.can_undo = !self.undo_stack.is_empty();
            session.content.can_redo = !self.redo_stack.is_empty();
            session.content.undo_depth = self.undo_stack.len();
            session.content.redo_depth = self.redo_stack.len();
        }
    }

    fn load_inspector_from_tree(&mut self) {
        let Some((style, markers, todo)) = self.selected_topic().map(|topic| {
            (
                style_dto_from_topic(topic),
                markers_dto_from_topic(topic),
                todo_dto_from_topic(topic),
            )
        }) else {
            self.style_draft = default_topic_style_dto();
            self.markers = empty_markers();
            self.content_snapshot = MindmapContentSnapshot::default();
            return;
        };
        self.style_draft = style;
        self.markers = markers;
        self.todo = todo;
        match Self::content_snapshot_for(
            &self.document.content_json,
            self.sheet_index,
            &self.selection,
        ) {
            Ok(snapshot) => self.content_snapshot = snapshot,
            Err(error) => {
                self.content_snapshot = MindmapContentSnapshot::default();
                self.error = Some(error.into());
            }
        }
    }

    fn run_edit(&mut self, edit: MindmapEditDto, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            self.fail("Mindmap capability session 不可用");
            cx.notify();
            return;
        };
        let previous_ids = self.tree.topics.keys().cloned().collect::<BTreeSet<_>>();
        #[cfg(feature = "mindmap-acceptance")]
        let edit_for_trace = format!("{edit:?}");
        let edit = match legacy_edit_as_sheet_edit(edit) {
            Ok(edit) => edit,
            Err(error) => {
                self.fail(error);
                cx.notify();
                return;
            }
        };
        let next = match capability::mindmap_edit(
            &session,
            self.sheet_index as u32,
            json!({"operation": "sheet_edit", "edit": edit}),
        ) {
            Ok(next) => next,
            Err(error) => {
                self.fail(error.to_string());
                cx.notify();
                return;
            }
        };
        self.remember_undo();
        if self.apply_capability_session(
            next,
            "有未保存改动 · 恢复日志已更新",
            Some(&previous_ids),
            false,
            cx,
        ) {
            self.focus_canvas(window, cx);
            #[cfg(feature = "mindmap-acceptance")]
            self.trace_acceptance(
                cx,
                "edit_committed",
                || serde_json::json!({"edit": edit_for_trace}),
            );
        }
        cx.notify();
    }

    fn run_sheet_edit(
        &mut self,
        edit: MindmapSheetEditDto,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.session.clone() else {
            self.fail("Mindmap capability session 不可用");
            cx.notify();
            return false;
        };
        let previous_ids = self.tree.topics.keys().cloned().collect::<BTreeSet<_>>();
        let next = match capability::mindmap_edit(
            &session,
            self.sheet_index as u32,
            json!({"operation": "sheet_edit", "edit": edit}),
        ) {
            Ok(next) => next,
            Err(error) => {
                self.fail(error.to_string());
                cx.notify();
                return false;
            }
        };
        self.remember_undo();
        if self.apply_capability_session(next, label, Some(&previous_ids), false, cx) {
            self.focus_canvas(window, cx);
            true
        } else {
            false
        }
    }

    fn run_capability_edit(
        &mut self,
        operation: Value,
        label: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.session.clone() else {
            self.fail("Mindmap capability session 不可用");
            cx.notify();
            return false;
        };
        let previous_ids = self.tree.topics.keys().cloned().collect::<BTreeSet<_>>();
        let next = match capability::mindmap_edit(&session, self.sheet_index as u32, operation) {
            Ok(next) => next,
            Err(error) => {
                self.fail(error.to_string());
                cx.notify();
                return false;
            }
        };
        self.remember_undo();
        self.apply_capability_session(next, label, Some(&previous_ids), false, cx)
    }

    fn apply_note_from_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(topic_id) = self.primary_id() else {
            self.fail("请先选择主题");
            cx.notify();
            return false;
        };
        let plain = self.note_plain_input.read(cx).value().to_string();
        let real_html = self.note_html_input.read(cx).value().to_string();
        let edit = if plain.is_empty() && real_html.is_empty() {
            mindmap_content_ui::note_delete_edit(&topic_id)
        } else {
            mindmap_content_ui::note_set_edit(&topic_id, Some(&plain), Some(&real_html))
        };
        self.run_sheet_edit(edit, "已更新备注", window, cx)
    }

    fn delete_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            self.fail("请先选择主题");
            cx.notify();
            return;
        };
        self.run_sheet_edit(
            mindmap_content_ui::note_delete_edit(&topic_id),
            "已删除备注",
            window,
            cx,
        );
    }

    fn convert_plain_note_to_html(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plain = self.note_plain_input.read(cx).value().to_string();
        let html = mindmap_content_ui::plain_text_to_real_html(&plain);
        self.note_html_input
            .update(cx, |input, cx| input.set_value(html, window, cx));
        self.status = "已将 plain 文本转换为 realHTML".into();
        cx.notify();
    }

    fn apply_hyperlink_from_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(topic_id) = self.primary_id() else {
            self.fail("请先选择主题");
            cx.notify();
            return false;
        };
        let href = self.hyperlink_input.read(cx).value().to_string();
        self.run_sheet_edit(
            mindmap_content_ui::hyperlink_set_edit(&topic_id, &href),
            "已更新超链接",
            window,
            cx,
        )
    }

    fn delete_hyperlink(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            self.fail("请先选择主题");
            cx.notify();
            return;
        };
        self.run_sheet_edit(
            mindmap_content_ui::hyperlink_delete_edit(&topic_id),
            "已删除超链接",
            window,
            cx,
        );
    }

    fn apply_image_from_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(topic_id) = self.primary_id() else {
            self.fail("请先选择主题");
            cx.notify();
            return false;
        };
        let src = self.image_src_input.read(cx).value().to_string();
        self.run_sheet_edit(
            mindmap_content_ui::image_set_edit(&topic_id, &src),
            "已更新图片引用",
            window,
            cx,
        )
    }

    fn delete_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            self.fail("请先选择主题");
            cx.notify();
            return;
        };
        self.run_sheet_edit(
            mindmap_content_ui::image_delete_edit(&topic_id),
            "已删除图片引用",
            window,
            cx,
        );
    }

    fn add_attachment_from_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(parent_id) = self.primary_id() else {
            self.fail("请先选择附件所属主题");
            cx.notify();
            return false;
        };
        let title = self.attachment_title_input.read(cx).value().to_string();
        let href = self.attachment_href_input.read(cx).value().to_string();
        let edit = match mindmap_content_ui::attachment_add_edit(
            &parent_id,
            &new_ui_topic_id(),
            &title,
            &href,
        ) {
            Ok(edit) => edit,
            Err(error) => {
                self.fail(error.to_string());
                cx.notify();
                return false;
            }
        };
        if !self.run_sheet_edit(edit, "已新增附件", window, cx) {
            return false;
        }
        self.selection.replace(&self.tree, &parent_id);
        self.load_inspector_from_tree();
        self.sync_advanced_inputs(window, cx);
        self.sync_content_inputs(window, cx);
        self.status = "已新增附件子主题".into();
        true
    }

    fn update_attachment_from_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let topic_id = self
            .attachment_topic_id_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(attachment) = self
            .content_snapshot
            .attachments
            .iter()
            .find(|attachment| attachment.topic_id == topic_id)
            .cloned()
        else {
            self.fail("只能更新当前主题的直接附件子主题");
            cx.notify();
            return false;
        };
        let title = self.attachment_title_input.read(cx).value().to_string();
        let href = self.attachment_href_input.read(cx).value().to_string();
        let title = (!title.trim().is_empty()).then_some(title.as_str());
        let href = (!href.trim().is_empty()).then_some(href.as_str());
        if title.is_none() && href.is_none() {
            self.fail("附件更新至少需要名称或链接");
            cx.notify();
            return false;
        }
        let edit =
            match mindmap_content_ui::attachment_update_edit(&attachment.topic_id, title, href) {
                Ok(edit) => edit,
                Err(error) => {
                    self.fail(error.to_string());
                    cx.notify();
                    return false;
                }
            };
        self.run_sheet_edit(edit, "已更新附件", window, cx)
    }

    fn delete_attachment_from_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let topic_id = self
            .attachment_topic_id_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if !self
            .content_snapshot
            .attachments
            .iter()
            .any(|attachment| attachment.topic_id == topic_id)
        {
            self.fail("只能删除当前主题的直接附件子主题");
            cx.notify();
            return false;
        }
        self.run_sheet_edit(
            mindmap_content_ui::attachment_delete_edit(&topic_id),
            "已删除附件",
            window,
            cx,
        )
    }

    fn activate_attachment(
        &mut self,
        attachment: MindmapAttachmentRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attachment_topic_id_input.update(cx, |input, cx| {
            input.set_value(attachment.topic_id, window, cx)
        });
        self.attachment_title_input.update(cx, |input, cx| {
            input.set_value(attachment.title, window, cx)
        });
        self.attachment_href_input
            .update(cx, |input, cx| input.set_value(attachment.href, window, cx));
        self.status = "已载入附件字段".into();
        cx.notify();
    }

    fn open_attachment_from_inputs(&mut self, cx: &mut Context<Self>) {
        let topic_id = self
            .attachment_topic_id_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        self.open_attachment_by_id(&topic_id, cx);
    }

    fn open_attachment_by_id(&mut self, topic_id: &str, cx: &mut Context<Self>) {
        let Some(attachment) = self
            .content_snapshot
            .attachments
            .iter()
            .find(|attachment| attachment.topic_id == topic_id)
            .cloned()
        else {
            self.fail("只能打开当前主题的直接附件子主题");
            cx.notify();
            return;
        };
        self.open_attachment_ref(&attachment, cx);
    }

    fn open_attachment_ref(&mut self, attachment: &MindmapAttachmentRef, cx: &mut Context<Self>) {
        let result = match mindmap_content_ui::classify_href(&attachment.href) {
            Ok(mindmap_content_ui::MindmapHrefTarget::SystemUrl(url)) => {
                open::that(url.as_str()).map_err(|error| format!("无法打开附件 URL：{error}"))
            }
            Ok(mindmap_content_ui::MindmapHrefTarget::LocalPath(path)) => {
                let path = if path.is_absolute() {
                    path
                } else {
                    self.path
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(path)
                };
                crate::windows_capability_ui::open_file(&path)
                    .map_err(|error| format!("无法打开本地附件：{error}"))
            }
            Ok(mindmap_content_ui::MindmapHrefTarget::CoreResource(_)) => self
                .materialize_core_attachment(attachment)
                .and_then(|path| {
                    crate::windows_capability_ui::open_file(&path)
                        .map_err(|error| format!("无法打开 Core 附件资源：{error}"))
                }),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(()) => {
                self.error = None;
                self.status = format!("已打开附件：{}", attachment.title).into();
            }
            Err(error) => self.fail(error),
        }
        cx.notify();
    }

    fn materialize_core_attachment(
        &self,
        attachment: &MindmapAttachmentRef,
    ) -> Result<PathBuf, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "Mindmap capability session 不可用".to_string())?;
        let bytes = capability::mindmap_resource(session, &attachment.href)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("附件资源不存在：{}", attachment.href))?;
        let file_name =
            mindmap_content_ui::safe_attachment_temp_file_name(&attachment.title, &attachment.href)
                .map_err(|error| error.to_string())?;
        let directory = attachment_temp_directory();
        fs::create_dir_all(&directory).map_err(|error| format!("无法创建附件临时目录：{error}"))?;
        let path = directory.join(file_name);
        write_save_as_bytes(&path, &bytes, false)
            .map_err(|error| format!("无法写入附件临时文件：{error}"))?;
        Ok(path)
    }
    fn add_relationship_from_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let end1 = self
            .relationship_end1_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let end2 = self
            .relationship_end2_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if end1.is_empty() || end2.is_empty() || end1 == end2 {
            self.status = "关系线需要两个不同的主题 id".into();
            self.error = None;
            cx.notify();
            return false;
        }
        let relationship_id = new_ui_topic_id();
        let succeeded = self.run_sheet_edit(
            MindmapSheetEditDto::Relationship {
                edit: MindmapRelationshipEditDto::Add {
                    relationship_id,
                    end1_topic_id: end1,
                    end2_topic_id: end2,
                    fields: Vec::new(),
                },
            },
            "已添加关系线",
            window,
            cx,
        );
        if succeeded {
            self.active_relationship_id = self
                .tree
                .advanced
                .relationships
                .last()
                .map(|relationship| relationship.id.clone());
        }
        succeeded
    }

    fn add_relationship_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.len() != 2 {
            self.status = "选择两个主题后按 Ctrl+L 创建关系线".into();
            self.error = None;
            self.sync_advanced_inputs(window, cx);
            cx.notify();
            return;
        }
        self.add_relationship_from_inputs(window, cx);
    }

    fn add_boundary_from_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let owner_id = self.boundary_owner_input.read(cx).value().trim().to_owned();
        let range = self.boundary_range_input.read(cx).value().trim().to_owned();
        if owner_id.is_empty() || MindmapRange::parse(&range).is_none() {
            self.status = "外框需要有效的所属主题和 (start,end) 范围".into();
            self.error = None;
            cx.notify();
            return false;
        }
        let boundary_id = new_ui_topic_id();
        let succeeded = self.run_sheet_edit(
            MindmapSheetEditDto::Boundary {
                edit: MindmapBoundaryEditDto::Add {
                    owner_topic_id: owner_id,
                    boundary_id,
                    range,
                    fields: Vec::new(),
                },
            },
            "已添加外框",
            window,
            cx,
        );
        if succeeded {
            self.active_boundary_id = self
                .tree
                .advanced
                .boundaries
                .last()
                .map(|boundary| boundary.id.clone());
        }
        succeeded
    }

    fn add_summary_from_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let owner_id = self.summary_owner_input.read(cx).value().trim().to_owned();
        let range = self.summary_range_input.read(cx).value().trim().to_owned();
        let title = self.summary_title_input.read(cx).value().trim().to_owned();
        if owner_id.is_empty() || MindmapRange::parse(&range).is_none() || title.is_empty() {
            self.status = "概要需要所属主题、有效范围和标题".into();
            self.error = None;
            cx.notify();
            return false;
        }
        let summary_id = new_ui_topic_id();
        let topic_id = new_ui_topic_id();
        let succeeded = self.run_sheet_edit(
            MindmapSheetEditDto::Summary {
                edit: MindmapSummaryEditDto::Add {
                    owner_topic_id: owner_id,
                    summary_id,
                    topic_id,
                    range,
                    title,
                    summary_fields: Vec::new(),
                    topic_fields: Vec::new(),
                },
            },
            "已添加概要",
            window,
            cx,
        );
        if succeeded {
            self.active_summary_id = self
                .tree
                .advanced
                .summaries
                .last()
                .map(|summary| summary.id.clone());
        }
        succeeded
    }

    fn activate_relationship(
        &mut self,
        relationship: MindmapRelationshipVisual,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_relationship_id = Some(relationship.id.clone());
        self.relationship_end1_input.update(cx, |input, cx| {
            input.set_value(relationship.end1_id.clone(), window, cx)
        });
        self.relationship_end2_input.update(cx, |input, cx| {
            input.set_value(relationship.end2_id.clone(), window, cx)
        });
        self.status = format!("正在编辑关系线 {}", relationship.id).into();
        cx.notify();
    }

    fn activate_relationship_by_id(
        &mut self,
        relationship_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(relationship) = self
            .tree
            .advanced
            .relationships
            .iter()
            .find(|relationship| relationship.id == relationship_id)
            .cloned()
        {
            self.activate_relationship(relationship, window, cx);
        }
    }

    fn update_relationship(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(relationship_id) = self.active_relationship_id.clone() else {
            self.status = "先从列表选择一条关系线".into();
            cx.notify();
            return false;
        };
        let end1 = self
            .relationship_end1_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let end2 = self
            .relationship_end2_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if end1.is_empty() || end2.is_empty() || end1 == end2 {
            self.status = "关系线需要两个不同的主题 id".into();
            cx.notify();
            return false;
        }
        self.run_sheet_edit(
            MindmapSheetEditDto::Relationship {
                edit: MindmapRelationshipEditDto::Update {
                    relationship_id,
                    fields: vec![
                        json_string_patch(&["end1Id"], &end1),
                        json_string_patch(&["end2Id"], &end2),
                    ],
                },
            },
            "已更新关系线端点",
            window,
            cx,
        )
    }

    fn delete_relationship(
        &mut self,
        relationship_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run_sheet_edit(
            MindmapSheetEditDto::Relationship {
                edit: MindmapRelationshipEditDto::Delete { relationship_id },
            },
            "已删除关系线",
            window,
            cx,
        ) {
            self.active_relationship_id = None;
        }
    }

    fn activate_boundary(
        &mut self,
        boundary: MindmapBoundaryVisual,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_boundary_id = Some(boundary.id.clone());
        self.boundary_owner_input.update(cx, |input, cx| {
            input.set_value(boundary.owner_id.clone(), window, cx)
        });
        self.boundary_range_input.update(cx, |input, cx| {
            input.set_value(boundary.range.clone(), window, cx)
        });
        self.status = format!("正在编辑外框 {}", boundary.id).into();
        cx.notify();
    }

    fn activate_boundary_by_id(
        &mut self,
        boundary_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(boundary) = self
            .tree
            .advanced
            .boundaries
            .iter()
            .find(|boundary| boundary.id == boundary_id)
            .cloned()
        {
            self.activate_boundary(boundary, window, cx);
        }
    }

    fn update_boundary(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(boundary_id) = self.active_boundary_id.clone() else {
            self.status = "先从列表选择一个外框".into();
            cx.notify();
            return false;
        };
        let range = self.boundary_range_input.read(cx).value().trim().to_owned();
        if MindmapRange::parse(&range).is_none() {
            self.status = "外框范围必须形如 (start,end)".into();
            cx.notify();
            return false;
        }
        self.run_sheet_edit(
            MindmapSheetEditDto::Boundary {
                edit: MindmapBoundaryEditDto::Update {
                    boundary_id,
                    fields: vec![json_value_patch(&["range"], serde_json::json!(range))],
                },
            },
            "已更新外框范围",
            window,
            cx,
        )
    }

    fn delete_boundary(
        &mut self,
        boundary_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run_sheet_edit(
            MindmapSheetEditDto::Boundary {
                edit: MindmapBoundaryEditDto::Delete { boundary_id },
            },
            "已删除外框",
            window,
            cx,
        ) {
            self.active_boundary_id = None;
        }
    }

    fn activate_summary(
        &mut self,
        summary: MindmapSummaryVisual,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_summary_id = Some(summary.id.clone());
        self.summary_owner_input.update(cx, |input, cx| {
            input.set_value(summary.owner_id.clone(), window, cx)
        });
        self.summary_range_input.update(cx, |input, cx| {
            input.set_value(summary.range.clone(), window, cx)
        });
        self.summary_title_input.update(cx, |input, cx| {
            input.set_value(summary.title.clone(), window, cx)
        });
        self.status = format!("正在编辑概要 {}", summary.id).into();
        cx.notify();
    }

    fn activate_summary_by_id(
        &mut self,
        summary_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(summary) = self
            .tree
            .advanced
            .summaries
            .iter()
            .find(|summary| summary.id == summary_id)
            .cloned()
        {
            self.activate_summary(summary, window, cx);
        }
    }

    fn update_summary(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(summary_id) = self.active_summary_id.clone() else {
            self.status = "先从列表选择一个概要".into();
            cx.notify();
            return false;
        };
        let range = self.summary_range_input.read(cx).value().trim().to_owned();
        let title = self.summary_title_input.read(cx).value().trim().to_owned();
        if MindmapRange::parse(&range).is_none() || title.is_empty() {
            self.status = "概要需要有效范围和标题".into();
            cx.notify();
            return false;
        }
        self.run_sheet_edit(
            MindmapSheetEditDto::Summary {
                edit: MindmapSummaryEditDto::Update {
                    summary_id,
                    summary_fields: vec![json_value_patch(&["range"], serde_json::json!(range))],
                    topic_title: Some(title),
                    topic_fields: Vec::new(),
                },
            },
            "已更新概要范围与标题",
            window,
            cx,
        )
    }

    fn delete_summary(&mut self, summary_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.run_sheet_edit(
            MindmapSheetEditDto::Summary {
                edit: MindmapSummaryEditDto::Delete { summary_id },
            },
            "已删除概要主题与引用",
            window,
            cx,
        ) {
            self.active_summary_id = None;
        }
    }

    fn flush_dirty(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_dirty() {
            return true;
        }
        let Some(session) = self.session.clone() else {
            let error = "Mindmap capability session 不可用".to_string();
            self.fail(error.clone());
            cx.emit(MindmapDocumentEvent::Saved(Err(error)));
            cx.notify();
            return false;
        };
        let saved = match capability::save_mindmap_document(&session) {
            Ok(saved) => saved,
            Err(error) => {
                let error = error.to_string();
                self.handle_operation_error(error.clone());
                cx.emit(MindmapDocumentEvent::Saved(Err(error)));
                cx.notify();
                return false;
            }
        };
        let journal_cleanup = capability::mindmap_recovery_discard(
            &self.recovery_path,
            saved.content.content_json.clone(),
        );
        if !self.apply_capability_session(saved, "保存完成 · 恢复日志已清理", None, false, cx)
        {
            let error = "无法提交 Mindmap 保存结果".to_string();
            cx.emit(MindmapDocumentEvent::Saved(Err(error)));
            return false;
        }
        if let Err(error) = journal_cleanup {
            self.status = format!("保存完成，但恢复日志未删除：{error}").into();
        }
        cx.emit(MindmapDocumentEvent::Saved(Ok(())));
        cx.notify();
        true
    }

    fn trace_acceptance<F>(&self, cx: &gpui_kit::App, kind: &str, details: F)
    where
        F: FnOnce() -> Value,
    {
        #[cfg(feature = "mindmap-acceptance")]
        {
            if !crate::mindmap_acceptance_trace::enabled() {
                return;
            }
            let payload = serde_json::json!({
                "schema_version": 1,
                "kind": kind,
                "path": self.path.display().to_string(),
                "sheet_index": self.sheet_index,
                "topic_count": self.tree.topics.len(),
                "selected_ids": self.selection.ordered_ids(&self.tree),
                "primary_id": self.primary_id(),
                "preorder": self.tree.preorder_topic_ids(),
                "editing_id": self.editing_id,
                "dirty": self.is_dirty(),
                "status": self.status.to_string(),
                "search_value": self.search_input.read(cx).value().to_string(),
                "inline_value": self.inline_input.read(cx).value().to_string(),
                "date_value": self.date_input.read(cx).value().to_string(),
                "time_value": self.time_input.read(cx).value().to_string(),
                "inspector_visible": self.show_inspector,
                "details": details(),
            });
            crate::mindmap_acceptance_trace::record(payload);
        }
        #[cfg(not(feature = "mindmap-acceptance"))]
        {
            let _ = (cx, kind, details);
        }
    }

    fn toggle_inspector_visibility(&mut self, cx: &mut Context<Self>) {
        self.show_inspector = !self.show_inspector;
        self.trace_acceptance(
            cx,
            "inspector_visibility",
            || serde_json::json!({ "visible": self.show_inspector }),
        );
        cx.notify();
    }
    fn focus_canvas(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.trace_acceptance(cx, "canvas_focus", || serde_json::json!({}));
    }

    fn select_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(self.tree.root_id.clone(), window, cx);
        self.pan = point(px(0.), px(0.));
        cx.notify();
    }

    fn replace_layout(&mut self, layout: MindmapLayout) {
        self.layout = layout;
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.scene_index.rebuild(&self.layout);
        self.invalidate_viewport_cache();
    }

    fn invalidate_viewport_cache(&mut self) {
        self.viewport_cache_key = None;
        self.visible_node_indices.clear();
        self.visible_edge_indices.clear();
        if let Some(edges) = Rc::get_mut(&mut self.render_edges) {
            edges.clear();
        } else {
            self.render_edges = Rc::new(Vec::new());
        }
    }

    fn refresh_viewport_cache(&mut self, viewport: &MindmapViewport, edge_padding: f32) {
        let key = MindmapViewportCacheKey {
            layout_revision: self.layout_revision,
            canvas_width: self.canvas_size.0,
            canvas_height: self.canvas_size.1,
            pan_x: self.pan.x.as_f32(),
            pan_y: self.pan.y.as_f32(),
            zoom: self.zoom,
            edge_padding,
        };
        if self.viewport_cache_key == Some(key) {
            return;
        }
        self.scene_index.collect_visible_node_indices(
            &self.layout,
            viewport,
            &mut self.visible_node_indices,
        );
        self.scene_index.collect_visible_edge_indices(
            &self.layout,
            viewport,
            edge_padding,
            &mut self.visible_edge_indices,
        );
        self.viewport_cache_key = Some(key);
    }

    fn mark_interaction(&mut self, interaction: MindmapFrameInteraction) {
        if self.pending_interaction.is_none() {
            self.pending_interaction = Some((interaction, Instant::now()));
        }
    }

    fn fit_canvas(&mut self, cx: &mut Context<Self>) {
        self.rebuild_layout();
        if self.layout.width > 0.0 && self.layout.height > 0.0 {
            let scale = ((self.canvas_size.0 - 160.0) / self.layout.width)
                .min((self.canvas_size.1 - 120.0) / self.layout.height)
                .clamp(0.35, 1.6);
            self.set_zoom_reusing_layout(clamp_mindmap_zoom(self.zoom * scale, 2.2));
            self.pan = point(px(0.), px(0.));
        }
        cx.notify();
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let next_zoom = clamp_mindmap_zoom(self.zoom * factor, 2.5);
        if !next_zoom.is_finite() || (next_zoom - self.zoom).abs() <= f32::EPSILON {
            return;
        }
        self.mark_interaction(MindmapFrameInteraction::Zoom);
        self.set_zoom_reusing_layout(next_zoom);
        cx.notify();
    }

    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_zoom_reusing_layout(1.0);
        self.pan = point(px(0.), px(0.));
        cx.notify();
    }

    fn set_zoom_reusing_layout(&mut self, next_zoom: f32) {
        if !next_zoom.is_finite() || (next_zoom - self.zoom).abs() <= f32::EPSILON {
            return;
        }
        let factor = next_zoom / self.zoom;
        self.zoom = next_zoom;
        self.layout.scale_in_place(factor);
        self.scene_index.scale_in_place(factor);
        self.invalidate_viewport_cache();
    }

    fn toggle_branch(&mut self, expand_all: bool, cx: &mut Context<Self>) {
        let Some(selected) = self.primary_id() else {
            return;
        };
        if expand_all {
            let mut stack = vec![selected];
            while let Some(id) = stack.pop() {
                self.collapsed.remove(&id);
                if let Some(topic) = self.tree.topics.get(&id) {
                    stack.extend(topic.child_ids.iter().cloned());
                }
            }
        } else if !self.collapsed.remove(&selected) {
            self.collapsed.insert(selected);
        }
        self.refresh_outline(cx);
        self.rebuild_layout();
        cx.notify();
    }

    fn begin_inline_edit(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic) = self.tree.topics.get(&id) else {
            return;
        };
        let title = topic.title.clone();
        let trace_topic_id = id.clone();
        let trace_title = title.clone();
        self.selection.replace(&self.tree, &id);
        self.sync_advanced_inputs(window, cx);
        self.editing_id = Some(id);
        self.inline_input.update(cx, |input, cx| {
            input.set_value(title, window, cx);
            input.focus(window, cx);
        });
        self.load_inspector(cx);
        self.sync_content_inputs(window, cx);
        self.trace_acceptance(
            cx,
            "inline_edit_begin",
            || serde_json::json!({"topic_id": trace_topic_id, "value": trace_title}),
        );
        cx.notify();
    }

    fn commit_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing_id.take() else {
            return;
        };
        let title = self.inline_input.read(cx).value().trim().to_string();
        let current = self.tree.topics.get(&id).map(|topic| topic.title.clone());
        if !title.is_empty() && current.as_deref() != Some(title.as_str()) {
            self.trace_acceptance(cx, "inline_edit_commit", || {
                serde_json::json!({"topic_id": id.clone(), "title": title.clone(), "changed": true})
            });
            self.run_edit(
                MindmapEditDto::Rename {
                    topic_id: id,
                    title,
                },
                window,
                cx,
            );
        } else {
            self.trace_acceptance(cx, "inline_edit_commit", || {
                serde_json::json!({"topic_id": id.clone(), "title": title.clone(), "changed": false})
            });
            self.focus_canvas(window, cx);
            cx.notify();
        }
    }

    fn add_child(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent_id) = self.primary_id().or_else(|| self.tree.root_id.clone()) else {
            return;
        };
        self.run_edit(
            MindmapEditDto::AddChild {
                parent_id,
                title: "新主题".to_string(),
            },
            window,
            cx,
        );
    }

    fn add_sibling(&mut self, before: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        let edit = if before {
            MindmapEditDto::InsertSiblingBefore {
                topic_id,
                title: "新主题".to_string(),
            }
        } else {
            MindmapEditDto::AddSibling {
                topic_id,
                title: "新主题".to_string(),
            }
        };
        self.run_edit(edit, window, cx);
    }

    fn new_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_edit(
            MindmapEditDto::NewParent {
                topic_id,
                title: "新父主题".to_string(),
            },
            window,
            cx,
        );
    }

    fn delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        if self.tree.root_id.as_deref() == Some(topic_id.as_str()) {
            self.error = Some("中心主题不能删除".into());
            cx.notify();
            return;
        }
        self.run_edit(MindmapEditDto::Delete { topic_id }, window, cx);
    }

    fn move_selected(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_edit(
            if up {
                MindmapEditDto::MoveUp { topic_id }
            } else {
                MindmapEditDto::MoveDown { topic_id }
            },
            window,
            cx,
        );
    }

    fn copy_selected(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        let Some(json) = topic_json(&self.document.content_json, &topic_id) else {
            self.error = Some("无法复制当前主题".into());
            cx.notify();
            return;
        };
        self.copied_topic_json = Some(json.clone());
        cx.write_to_clipboard(ClipboardItem::new_string(json));
        if cut {
            self.delete_selected(window, cx);
        } else {
            self.status = "已复制主题子树".into();
            cx.notify();
        }
    }

    fn paste_selected(&mut self, plain_text: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent_id) = self.primary_id().or_else(|| self.tree.root_id.clone()) else {
            return;
        };
        let clipboard = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .or_else(|| self.copied_topic_json.clone());
        let Some(text) = clipboard else {
            self.status = "剪贴板为空".into();
            cx.notify();
            return;
        };
        let topic_json = if plain_text {
            None
        } else {
            serde_json::from_str::<Value>(&text)
                .ok()
                .filter(|value| value.get("id").is_some() && value.get("title").is_some())
                .map(|value| value.to_string())
        };
        let edit = if let Some(topic_json) = topic_json {
            MindmapEditDto::Paste {
                parent_id,
                topic_json,
            }
        } else {
            let title = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("粘贴的主题")
                .chars()
                .take(160)
                .collect::<String>();
            MindmapEditDto::AddChild { parent_id, title }
        };
        self.run_edit(edit, window, cx);
    }

    fn copy_style(&mut self, cx: &mut Context<Self>) {
        if self.selection.primary().is_some() {
            self.copied_style = Some(self.style_draft.clone());
            self.status = "已复制主题样式".into();
        } else {
            self.status = "请先选择主题".into();
        }
        cx.notify();
    }

    fn paste_style(&mut self, cx: &mut Context<Self>) {
        let Some(style) = self.copied_style.clone() else {
            self.status = "尚未复制主题样式".into();
            cx.notify();
            return;
        };
        self.update_style(style, cx);
    }

    fn update_style(&mut self, style: MindmapTopicStyleDto, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            self.status = "请先选择主题".into();
            cx.notify();
            return;
        };
        self.run_capability_edit(
            json!({"operation": "topic_style", "topic_id": topic_id, "style": style}),
            "已更新主题样式 · 恢复日志已更新",
            cx,
        );
    }

    fn mutate_style(
        &mut self,
        mutate: impl FnOnce(&mut MindmapTopicStyleDto),
        cx: &mut Context<Self>,
    ) {
        let mut style = self.style_draft.clone();
        mutate(&mut style);
        self.update_style(style, cx);
    }

    fn update_graph(&mut self, graph: GraphDraft, cx: &mut Context<Self>) {
        let patch = MindmapDocumentStylePatchDto {
            structure: graph.structure,
            connector_kind: graph.connector,
            connector_corner_radius: Some(graph.corner_radius),
            connector_width: Some(graph.width.clone()),
            connector_color: Some(graph.color.clone()),
            connector_pattern: Some(graph.pattern.clone()),
        };
        self.run_capability_edit(
            json!({"operation": "graph_style", "patch": patch}),
            "已更新图结构 · 恢复日志已更新",
            cx,
        );
    }

    fn set_priority(&mut self, level: u8, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_capability_edit(
            json!({"operation": "priority", "topic_id": topic_id, "level": level}),
            "已更新优先级 · 恢复日志已更新",
            cx,
        );
    }

    fn set_progress(&mut self, marker_id: &str, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_capability_edit(
            json!({"operation": "task_progress", "topic_id": topic_id, "marker_id": marker_id}),
            "已更新任务进度 · 恢复日志已更新",
            cx,
        );
    }

    fn add_marker(&mut self, marker_id: &str, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_capability_edit(
            json!({"operation": "add_marker", "topic_id": topic_id, "marker_id": marker_id}),
            "已添加 marker · 恢复日志已更新",
            cx,
        );
    }

    fn remove_marker(&mut self, marker_id: &str, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_capability_edit(
            json!({"operation": "remove_marker", "topic_id": topic_id, "marker_id": marker_id}),
            "已移除 marker · 恢复日志已更新",
            cx,
        );
    }

    fn toggle_todo(&mut self, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        self.run_capability_edit(
            json!({"operation": "toggle_todo", "topic_id": topic_id}),
            "已更新待办状态 · 恢复日志已更新",
            cx,
        );
    }

    fn shift_date(&mut self, days: i64, window: &mut Window, cx: &mut Context<Self>) {
        let today = Local::now().date_naive();
        let current = self.date_input.read(cx).value().trim().to_string();
        let base = if days == 0 {
            today
        } else {
            chrono::NaiveDate::parse_from_str(&current, "%Y-%m-%d").unwrap_or(today)
        };
        let next = base
            .checked_add_signed(chrono::Duration::days(days))
            .unwrap_or(today);
        self.date_input.update(cx, |input, cx| {
            input.set_value(next.format("%Y-%m-%d").to_string(), window, cx);
        });
        cx.notify();
    }

    fn insert_date(&mut self, cx: &mut Context<Self>) {
        let Some(topic_id) = self.primary_id() else {
            return;
        };
        let date = self.date_input.read(cx).value().trim().to_string();
        let time = if matches!(self.date.precision, MindmapDatePrecisionDto::DateOnly) {
            None
        } else {
            Some(self.time_input.read(cx).value().trim().to_string())
        };
        let precision = self.date.precision;
        let (system_date_order, system_date_separator) =
            if matches!(self.date.style, MindmapDateStyleDto::System) {
                let (order, separator) = system_date_pattern();
                (Some(order), Some(separator))
            } else {
                (None, None)
            };
        let request = MindmapDateRequestDto {
            date,
            time,
            style: self.date.style,
            precision,
            target: self.date.target,
            placement: self.date.placement,
            kind: self.date.kind,
            system_date_order,
            system_date_separator,
        };
        let due = matches!(self.date.kind, MindmapDateKindDto::Due);
        let status = if due {
            "已插入截止文本（未映射 XMind deadline）· 恢复日志已更新"
        } else {
            "已插入日期 · 恢复日志已更新"
        };
        self.run_capability_edit(
            json!({"operation": "insert_date", "topic_id": topic_id, "request": request}),
            status,
            cx,
        );
        cx.notify();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.undo_stack.pop() else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        match capability::mindmap_working_copy(&session, snapshot.content_json) {
            Ok(next) => {
                self.redo_stack
                    .push(MindmapSnapshot::from_document(&self.document));
                if self.apply_capability_session(next, "已撤销", None, false, cx) {
                    self.focus_canvas(window, cx);
                }
            }
            Err(error) => self.fail(error.to_string()),
        }
        cx.notify();
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snapshot) = self.redo_stack.pop() else {
            return;
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        match capability::mindmap_working_copy(&session, snapshot.content_json) {
            Ok(next) => {
                self.undo_stack
                    .push(MindmapSnapshot::from_document(&self.document));
                if self.apply_capability_session(next, "已重做", None, false, cx) {
                    self.focus_canvas(window, cx);
                }
            }
            Err(error) => self.fail(error.to_string()),
        }
        cx.notify();
    }

    pub(crate) fn save_now(&mut self, cx: &mut Context<Self>) {
        if self.is_dirty() {
            let _ = self.flush_dirty(cx);
        } else {
            self.status = "文档没有未保存改动".into();
            cx.emit(MindmapDocumentEvent::Saved(Ok(())));
            cx.notify();
        }
    }

    fn handle_operation_error(&mut self, message: String) {
        if message.contains("外部") || message.contains("已在 Kite 外") {
            if let Some(session) = self.session.as_mut() {
                session.state.external_changed = true;
            }
            self.error = Some(format!("{message}。可重新载入磁盘版本，或另存为当前改动。").into());
            self.status = "检测到外部修改".into();
        } else {
            self.fail(message);
        }
    }

    fn check_external_change(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            self.fail("Mindmap capability session 不可用");
            cx.notify();
            return;
        };
        match capability::mindmap_status(&session) {
            Ok(status) => {
                if let Some(current) = self.session.as_mut() {
                    current.state = status.state;
                }
                if self.has_external_change() {
                    self.error = Some(
                        "文件已在 Kite 外被修改。重新载入会丢弃当前未保存改动；另存为会保留当前内容。"
                            .into(),
                    );
                    self.status = "检测到外部修改".into();
                } else {
                    self.error = None;
                    self.status = "源文件哈希仍与当前会话一致".into();
                }
            }
            Err(error) => {
                if let Some(session) = self.session.as_mut() {
                    session.state.external_changed = true;
                }
                self.error = Some(format!("无法重新校验源文件：{error}").into());
                self.status = "源文件不可读".into();
            }
        }
        cx.notify();
    }

    fn request_reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_dirty() && !self.has_pending_recovery() {
            self.reload(cx);
            self.sync_content_inputs(window, cx);
            self.fit_canvas(cx);
            return;
        }
        let entity = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            alert
                .title("放弃未保存改动并重新载入？")
                .description("磁盘上的源文件会成为当前版本，未保存的恢复日志将被删除。")
                .confirm()
                .ok_text("重新载入")
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    if let Some(entity) = entity.upgrade() {
                        entity.update(cx, |this, cx| {
                            this.discard_pending_changes(cx);
                            this.reload(cx);
                            this.sync_content_inputs(window, cx);
                            this.fit_canvas(cx);
                            window.activate_window();
                        });
                    }
                    true
                })
        });
    }

    fn discard_pending_changes(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if let Err(error) = capability::mindmap_recovery_discard(
            &self.recovery_path,
            session.content.content_json.clone(),
        ) {
            self.fail(format!("删除恢复日志失败：{error}"));
            cx.notify();
            return;
        }
        self.reload(cx);
        cx.notify();
    }

    fn restore_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_pending_recovery() {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let recovery = match capability::mindmap_recovery_read(&self.recovery_path) {
            Ok(recovery) => recovery,
            Err(error) => {
                self.fail(format!("无法读取未保存改动：{error}"));
                cx.notify();
                return;
            }
        };
        let Some(content_json) = recovery.get("content_json").and_then(Value::as_str) else {
            self.fail("恢复日志缺少 content_json");
            cx.notify();
            return;
        };
        match capability::mindmap_working_copy(&session, content_json.to_string()) {
            Ok(next) => {
                if self.apply_capability_session(
                    next,
                    "已恢复未保存改动；保存后清理恢复日志",
                    None,
                    false,
                    cx,
                ) {
                    self.sync_advanced_inputs(window, cx);
                    self.sync_content_inputs(window, cx);
                }
            }
            Err(error) => self.fail(format!("无法恢复未保存改动：{error}")),
        }
        cx.notify();
    }

    fn switch_sheet(&mut self, sheet_index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if sheet_index == self.sheet_index || sheet_index >= self.core_document.sheets.len() {
            return;
        }
        if !self.flush_dirty(cx) {
            return;
        }
        let empty_collapsed = BTreeSet::new();
        let status = format!(
            "已切换到 sheet {} · {}/{}",
            sheet_index + 1,
            sheet_index + 1,
            self.core_document.sheets.len()
        )
        .into();
        match self.apply_loaded_document(
            self.document.clone(),
            self.path.clone(),
            self.core_document.clone(),
            sheet_index,
            &empty_collapsed,
            true,
            status,
            cx,
        ) {
            Ok(()) => {
                self.sync_advanced_inputs(window, cx);
                self.sync_content_inputs(window, cx);
                self.fit_canvas(cx);
                cx.notify();
            }
            Err(error) => {
                self.fail(format!("无法切换 Mindmap sheet：{error}"));
                cx.notify();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn test_switch_sheet(
        &mut self,
        sheet_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_sheet(sheet_index, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn test_note_plain_value(&self, cx: &App) -> String {
        self.note_plain_input.read(cx).value().to_string()
    }
    fn request_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.embedded {
            cx.emit(MindmapDocumentEvent::SaveAsRequested);
        } else {
            self.choose_save_as(window, cx);
        }
    }

    fn choose_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file_name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.xmind".to_string());
        let directory = self.path.parent().unwrap_or(Path::new(".")).to_path_buf();
        self.trace_acceptance(
            cx,
            "dialog_requested",
            || serde_json::json!({"dialog": "save_as", "file_name": file_name.clone()}),
        );
        let receiver = cx.prompt_for_new_path(&directory, Some(&file_name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.save_as_to(path, window, cx));
        })
        .detach();
    }

    fn save_as_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = ensure_xmind_extension(path);
        if same_file_path(&self.path, &path).unwrap_or(true) {
            let error = "另存为路径与原文件相同或无法证明不同，请选择新文件名".to_string();
            self.status = error.clone().into();
            cx.emit(MindmapDocumentEvent::SavedAs(Err(error)));
            cx.notify();
            return;
        }
        match path.try_exists() {
            Ok(true) => {
                self.confirm_save_as_overwrite(path, window, cx);
                return;
            }
            Ok(false) => {}
            Err(error) => {
                let error = format!("无法确认另存为目标：{error}");
                self.fail(error.clone());
                cx.emit(MindmapDocumentEvent::SavedAs(Err(error)));
                cx.notify();
                return;
            }
        }
        self.save_as_to_confirmed(path, false, window, cx);
    }

    fn confirm_save_as_overwrite(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let path = path.clone();
            alert
                .title("覆盖已有文件？")
                .description(format!("{} 已存在。继续会替换该文件。", path.display()))
                .confirm()
                .ok_text("覆盖")
                .cancel_text("取消")
                .on_ok(move |_, window, cx| {
                    if let Some(entity) = entity.upgrade() {
                        entity.update(cx, |this, cx| {
                            this.save_as_to_confirmed(path.clone(), true, window, cx);
                        });
                    }
                    true
                })
        });
    }

    fn save_as_to_confirmed(
        &mut self,
        path: PathBuf,
        overwrite_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.perform_save_as(&path, overwrite_confirmed);
        match result {
            Ok(session) => match self.install_saved_as_session(path.clone(), session, cx) {
                true => {
                    self.status = format!("已另存为 {}", path.display()).into();
                    self.sync_advanced_inputs(window, cx);
                    self.sync_content_inputs(window, cx);
                    window.set_window_title(&window_title_for_path(&path));
                    cx.emit(MindmapDocumentEvent::SavedAs(Ok(path)));
                }
                false => {
                    let error = self
                        .error
                        .as_ref()
                        .map_or_else(|| "无法安装另存为结果".to_string(), ToString::to_string);
                    self.fail(error.clone());
                    cx.emit(MindmapDocumentEvent::SavedAs(Err(error)));
                }
            },
            Err(error) => {
                self.handle_operation_error(error.clone());
                cx.emit(MindmapDocumentEvent::SavedAs(Err(error)));
            }
        }
        cx.notify();
    }

    fn perform_save_as(
        &self,
        path: &Path,
        overwrite_confirmed: bool,
    ) -> Result<capability::MindmapUiSession, String> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| "Mindmap capability session 不可用".to_string())?;
        capability::save_mindmap_document_as(session, path, overwrite_confirmed)
            .map_err(|error| error.to_string())
    }

    fn install_saved_as_session(
        &mut self,
        path: PathBuf,
        session: capability::MindmapUiSession,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_capability_session(
            session,
            &format!("已另存为 {}", path.display()),
            None,
            false,
            cx,
        )
    }

    pub(crate) fn save_as(
        &mut self,
        path: PathBuf,
        overwrite_confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let path = ensure_xmind_extension(path);
        if same_file_path(&self.path, &path).unwrap_or(false) {
            self.save_now(cx);
            if self.error.is_none() && !self.is_dirty() {
                cx.emit(MindmapDocumentEvent::SavedAs(Ok(path)));
            } else {
                cx.emit(MindmapDocumentEvent::SavedAs(Err(self
                    .error
                    .as_ref()
                    .map_or_else(
                        || "保存当前 Mindmap 失败".to_string(),
                        ToString::to_string,
                    ))));
            }
            return;
        }
        match self.perform_save_as(&path, overwrite_confirmed) {
            Ok(session) => match self.install_saved_as_session(path.clone(), session, cx) {
                true => {
                    self.status = format!("已另存为 {}", path.display()).into();
                    cx.emit(MindmapDocumentEvent::SavedAs(Ok(path)));
                }
                false => {
                    let error = self
                        .error
                        .as_ref()
                        .map_or_else(|| "无法安装另存为结果".to_string(), ToString::to_string);
                    self.fail(error.clone());
                    cx.emit(MindmapDocumentEvent::SavedAs(Err(error)));
                }
            },
            Err(error) => {
                self.fail(error.clone());
                cx.emit(MindmapDocumentEvent::SavedAs(Err(error)));
            }
        }
        cx.notify();
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.state.dirty)
    }

    fn has_external_change(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.state.external_changed)
    }

    fn has_pending_recovery(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.recovery_pending)
    }

    pub(crate) fn focus_embedded(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    fn choose_new_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        self.trace_acceptance(
            cx,
            "dialog_requested",
            || serde_json::json!({"dialog": "new", "file_name": "Untitled.xmind"}),
        );
        let receiver = cx.prompt_for_new_path(&directory, Some("Untitled.xmind"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.create_new_document(path, window, cx);
            });
        })
        .detach();
    }

    fn create_new_document(
        &mut self,
        destination: PathBuf,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.embedded {
            self.error = None;
            self.status = "正在 Documents 中新建 Mindmap".into();
            cx.emit(MindmapDocumentEvent::NewRequested(destination));
            cx.notify();
            return;
        }
        match create_new_mindmap_file(destination) {
            Ok(destination) => match open_mindmap_window(destination.clone(), cx) {
                Ok(()) => {
                    self.error = None;
                    self.status = format!("已新建 {}", destination.display()).into();
                }
                Err(error) => self.fail(error),
            },
            Err(error) => self.fail(error),
        }
        cx.notify();
    }

    fn choose_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trace_acceptance(
            cx,
            "dialog_requested",
            || serde_json::json!({"dialog": "open", "prompt": "打开 XMind 文件"}),
        );
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开 XMind 文件".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, _, cx| {
                if this.embedded {
                    this.error = None;
                    this.status = "正在 Documents 中打开 Mindmap".into();
                    cx.emit(MindmapDocumentEvent::OpenRequested(path));
                } else {
                    match open_mindmap_window(path, cx) {
                        Ok(()) => this.status = "已打开新的 Mindmap 窗口".into(),
                        Err(error) => this.fail(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择要转换为 Mindmap 的文档".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, _, cx| {
                match crate::mindmap_import_window::open_mindmap_import_window(path, cx) {
                    Ok(()) => this.status = "已打开转换预览".into(),
                    Err(error) => this.fail(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal_in_folder(&mut self, cx: &mut Context<Self>) {
        cx.reveal_path(&self.path);
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string());
        h_flex()
            .h(px(54.))
            .flex_shrink_0()
            .w_full()
            .px_3()
            .gap_2()
            .items_center()
            .bg(cx.theme().title_bar)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .size(px(28.))
                    .rounded_md()
                    .bg(rgb(0xB85D28))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(0xFFFFFF))
                    .font_weight(FontWeight::BOLD)
                    .child("M"),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family("monospace")
                            .text_color(cx.theme().muted_foreground)
                            .child("XMind · Rust Core · 原子保存"),
                    ),
            )
            .children(
                self.core_document
                    .sheets
                    .iter()
                    .enumerate()
                    .map(|(index, sheet)| {
                        Button::new(SharedString::from(format!("mindmap-sheet-{index}")))
                            .ghost()
                            .compact()
                            .label(sheet.title.clone())
                            .selected(index == self.sheet_index)
                            .tooltip(format!(
                                "切换到 sheet {} / {}",
                                index + 1,
                                self.core_document.sheets.len()
                            ))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.switch_sheet(index, window, cx)
                            }))
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("mindmap-undo")
                    .ghost()
                    .compact()
                    .icon(IconName::Undo)
                    .tooltip("撤销 Ctrl+Z")
                    .disabled(self.undo_stack.is_empty())
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.undo(window, cx)),
                    ),
            )
            .child(
                Button::new("mindmap-redo")
                    .ghost()
                    .compact()
                    .icon(IconName::Redo)
                    .tooltip("重做 Ctrl+Y")
                    .disabled(self.redo_stack.is_empty())
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.redo(window, cx)),
                    ),
            )
            .child(
                Button::new("mindmap-open")
                    .ghost()
                    .compact()
                    .icon(IconName::FolderOpen)
                    .label("打开")
                    .tooltip("打开 Ctrl+O")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.choose_open_file(window, cx)
                    })),
            )
            .child(
                Button::new("mindmap-import")
                    .ghost()
                    .compact()
                    .icon(IconName::FileText)
                    .label("转换")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.choose_import_file(window, cx)
                    })),
            )
            .child(
                Button::new("mindmap-reveal")
                    .ghost()
                    .compact()
                    .icon(IconName::FolderOpen)
                    .label("定位")
                    .tooltip("在资源管理器中显示")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reveal_in_folder(cx))),
            )
            .child(
                Button::new("mindmap-save")
                    .ghost()
                    .compact()
                    .icon(IconName::Save)
                    .label("保存")
                    .tooltip("保存 Ctrl+S")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_now(cx))),
            )
            .child(
                Button::new("mindmap-save-as")
                    .ghost()
                    .compact()
                    .icon(IconName::Save)
                    .label("另存为")
                    .tooltip("另存为 Ctrl+Shift+S")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.request_save_as(window, cx)
                    })),
            )
            .child(
                Button::new("mindmap-check-external")
                    .ghost()
                    .compact()
                    .label("校验")
                    .tooltip("检查文件是否在 Kite 外被修改")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.check_external_change(cx)),
                    ),
            )
            .child(div().w(px(1.)).h(px(22.)).bg(cx.theme().border))
            .child(
                Button::new("mindmap-fit")
                    .ghost()
                    .compact()
                    .label("适应")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fit_canvas(cx))),
            )
            .child(
                Button::new("mindmap-inspector")
                    .ghost()
                    .compact()
                    .icon(IconName::PanelRightOpen)
                    .tooltip("显示或隐藏检查器 Ctrl+Alt+F")
                    .selected(self.show_inspector)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_inspector_visibility(cx)
                    })),
            )
            .into_any_element()
    }

    fn render_recovery_banner(&mut self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .bg(rgb(0x3A2A18))
            .border_b_1()
            .border_color(rgb(0xB7791F))
            .child(div().flex_1().text_xs().child(if self.has_pending_recovery() {
                "发现上次会话的恢复日志。恢复后可继续编辑，丢弃会删除恢复日志。"
            } else {
                "源文件已在 Kite 外被修改。重新载入会丢弃当前内存改动，另存为会保留当前内容。"
            }))
            .when(self.has_pending_recovery(), |this| {
                this.child(
                    Button::new("mindmap-restore-recovery")
                        .compact()
                        .label("恢复")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.restore_recovery(window, cx)
                        })),
                )
                .child(
                    Button::new("mindmap-discard-recovery")
                        .ghost()
                        .compact()
                        .label("丢弃")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.discard_pending_changes(cx)
                        })),
                )
            })
            .when(self.has_external_change(), |this| {
                this.child(
                    Button::new("mindmap-reload-external")
                        .compact()
                        .label("重新载入")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.request_reload(window, cx)
                        })),
                )
                .child(
                    Button::new("mindmap-save-as-external")
                        .ghost()
                        .compact()
                        .label("另存为")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.request_save_as(window, cx)
                        })),
                )
            })
            .into_any_element()
    }

    fn render_outline(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let row_count = self.outline_rows.len();
        let count_label = if self.outline_truncated {
            format!("{}+", self.outline_total_matches)
        } else {
            self.outline_total_matches.to_string()
        };
        let rows = uniform_list(
            "mindmap-outline-list",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range
                    .filter_map(|index| {
                        let row = this.outline_rows.get(index)?;
                        let selected = this.primary_id();
                        let is_selected = selected.as_deref() == Some(row.id.as_str());
                        let is_collapsed = this.collapsed.contains(&row.id);
                        let id = row.id.clone();
                        Some(
                            h_flex()
                                .id(SharedString::from(format!("outline-{}", row.id)))
                                .h(px(28.))
                                .w_full()
                                .pl(px(8. + row.depth.min(12) as f32 * 12.))
                                .pr_2()
                                .gap_1()
                                .items_center()
                                .rounded_md()
                                .cursor_pointer()
                                .when(is_selected, |this| {
                                    this.bg(cx.theme().primary.opacity(0.18))
                                })
                                .hover(|style| style.bg(cx.theme().muted.opacity(0.28)))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.select_with_focus(Some(id.clone()), window, cx)
                                }))
                                .child(
                                    div()
                                        .w(px(14.))
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(if row.child_count == 0 {
                                            "·"
                                        } else if is_collapsed {
                                            "▸"
                                        } else {
                                            "▾"
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .when(row.is_complete, |this| {
                                            this.line_through()
                                                .text_color(cx.theme().muted_foreground)
                                        })
                                        .child(row.title.clone()),
                                )
                                .when(!row.marker_summary.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_xs()
                                            .font_family("monospace")
                                            .text_color(cx.theme().primary)
                                            .child(row.marker_summary.clone()),
                                    )
                                })
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .track_scroll(&self.outline_scroll);

        v_flex()
            .h_full()
            .min_h_0()
            .w(px(286.))
            .flex_shrink_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar.opacity(0.92))
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .justify_between()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .child("OUTLINE · VIRTUAL"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family("monospace")
                                    .text_color(cx.theme().muted_foreground)
                                    .child(count_label),
                            ),
                    )
                    .child(
                        Input::new(&self.search_input)
                            .aria_label("搜索主题")
                            .cleanable(true),
                    ),
            )
            .child(v_flex().flex_1().min_h_0().w_full().p_2().child(rows))
            .into_any_element()
    }

    fn render_inspector(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(topic) = self.selected_topic() else {
            return v_flex()
                .w(px(300.))
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("选择一个主题"),
                )
                .into_any_element();
        };
        let topic_id = topic.id.clone();
        let title = topic.title.clone();
        let plain = self.style_draft.clone();
        let body = v_flex()
            .gap_4()
            .child(section_title("主题"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("edit-selected-topic")
                            .outline()
                            .small()
                            .label("编辑标题 F2")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.begin_inline_edit(topic_id.clone(), window, cx)
                            })),
                    )
                    .child(
                        Button::new("toggle-todo")
                            .outline()
                            .small()
                            .selected(self.todo.is_complete)
                            .label(if self.todo.is_complete {
                                "已完成 ✓"
                            } else {
                                "标记完成"
                            })
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_todo(cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .min_w_0()
                    .when(self.todo.is_complete, |this| this.line_through())
                    .child(title),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(todo_status_label(&self.todo)),
            )
            .child(section_title("内容"))
            .child(content_controls(self, cx))
            .child(section_title("高级对象"))
            .child(advanced_object_controls(self, cx))
            .child(section_title("图结构与连线"))
            .child(structure_controls(self, cx))
            .child(connector_controls(self, cx))
            .child(section_title("标记"))
            .child(priority_controls(self, cx))
            .child(progress_controls(self, cx))
            .child(generic_marker_controls(self, cx))
            .when(self.markers.opaque_count > 0, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child(format!(
                            "保留 {} 个未知/非对象 marker；Kite 不会改写其内容",
                            self.markers.opaque_count
                        )),
                )
            })
            .child(section_title("日期"))
            .child(date_controls(self, cx))
            .child(section_title("字体与节点格式"))
            .child(font_controls(self, cx))
            .child(color_controls(self, cx))
            .child(node_controls(self, cx));
        v_flex()
            .w(px(310.))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar.opacity(0.92))
            .child(
                h_flex()
                    .h(px(44.))
                    .px_3()
                    .justify_between()
                    .items_center()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child("INSPECTOR"),
                    )
                    .child(
                        div()
                            .max_w(px(170.))
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                plain
                                    .font_family
                                    .clone()
                                    .unwrap_or_else(|| "系统字体".to_string()),
                            ),
                    ),
            )
            .child(
                div()
                    .id("mindmap-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.inspector_scroll)
                    .p_3()
                    .child(body),
            )
            .into_any_element()
    }

    fn render_canvas(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let interaction = self.pending_interaction.take();
        let render_started_at = Instant::now();
        let input_to_render_start_ms = interaction
            .map(|(_, started)| started.elapsed().as_secs_f64() * 1_000.0)
            .unwrap_or(0.0);
        self.update_canvas_size(window);
        let zoom = self.zoom;
        let viewport_rect = MindmapViewport::from_canvas(
            self.canvas_size.0,
            self.canvas_size.1,
            &self.layout,
            self.pan.x.as_f32(),
            self.pan.y.as_f32(),
            MINDMAP_CANVAS_OVERSCAN,
        );
        let origin_x = (self.canvas_size.0 - self.layout.width) / 2.0 - self.layout.min_x
            + self.pan.x.as_f32();
        let origin_y = (self.canvas_size.1 - self.layout.height) / 2.0 - self.layout.min_y
            + self.pan.y.as_f32();
        let edge_style = EdgePaintStyle {
            width: measurement_number(Some(&self.graph.width))
                .unwrap_or(2.0)
                .clamp(0.5, 12.0) as f32
                * self.zoom,
            connector: self.graph.connector,
            corner_radius: self.graph.corner_radius as f32 * self.zoom,
            pattern: self.graph.pattern.clone(),
        };
        let edge_cull_padding = edge_style.width.max(1.0) * 2.0 + edge_style.corner_radius.max(0.0);
        self.refresh_viewport_cache(&viewport_rect, edge_cull_padding);
        self.refresh_render_edges(origin_x, origin_y, &viewport_rect, &edge_style, cx);
        let edges = self.render_edges.clone();
        let advanced = self.render_advanced_overlays(origin_x, origin_y);

        let visible_nodes = self.visible_node_indices.len();
        let dense_canvas = should_use_dense_canvas(zoom, visible_nodes);
        let paint_dense_edges = should_paint_dense_edges(zoom);
        let paint_clustered_markers = use_clustered_dense_markers(zoom);
        let dense_edge_color =
            parse_hex_color(&self.graph.color).unwrap_or_else(|| cx.theme().border);
        let dense_selection_color = cx.theme().primary;
        let mut rendered_nodes = 0usize;
        let mut nodes = Vec::with_capacity(visible_nodes);
        let mut dense_nodes = Vec::with_capacity(visible_nodes);
        for node_index in &self.visible_node_indices {
            let Some(node) = self.layout.nodes.get(*node_index) else {
                continue;
            };
            let Some(topic) = self.tree.topics.get(&node.id) else {
                continue;
            };
            rendered_nodes += 1;
            if dense_canvas {
                dense_nodes.push(DenseNodeRender {
                    left: node.center_x + origin_x - node.width / 2.0,
                    top: node.center_y + origin_y - node.height / 2.0,
                    width: node.width,
                    height: node.height,
                    selected: self.selection.contains(&node.id),
                });
            } else {
                nodes.push(self.render_node(node, origin_x, origin_y, topic, cx));
            }
        }
        let dense_marker_plan = paint_clustered_markers.then(|| plan_dense_markers(&dense_nodes));
        debug_assert_eq!(
            dense_marker_plan
                .as_ref()
                .map_or(rendered_nodes, |plan| plan.node_count),
            rendered_nodes,
            "marker clustering must not reduce the culled topic count"
        );
        let counts = MindmapRenderCounts {
            total_nodes: self.tree.topics.len(),
            unfolded_nodes: self.layout.nodes.len(),
            rendered_nodes,
            rendered_edges: edges.len(),
            canvas_width: self.canvas_size.0,
            canvas_height: self.canvas_size.1,
            layout_width: self.layout.width,
            layout_height: self.layout.height,
            zoom: self.zoom,
            pan_x: self.pan.x.as_f32(),
            pan_y: self.pan.y.as_f32(),
        };
        let render_build_ms = render_started_at.elapsed().as_secs_f64() * 1_000.0;
        let shared_metrics = self.metrics.clone();
        {
            let mut metrics = shared_metrics.borrow_mut();
            metrics.observe_static_frame(counts);
            if counts.total_nodes > 0 && counts.unfolded_nodes > 0 && metrics.schedule_ready_probe()
            {
                let ready_metrics = shared_metrics.clone();
                let opened_at = self.opened_at;
                let total_nodes = counts.total_nodes;
                window.on_next_frame(move |_, _| {
                    ready_metrics
                        .borrow_mut()
                        .mark_ready(opened_at.elapsed().as_secs_f64() * 1_000.0, total_nodes);
                });
            }
        }
        if let Some((interaction, started)) = interaction {
            let frame_metrics = shared_metrics.clone();
            window.on_next_frame(move |_, _| {
                let render_cycle_ms = render_started_at.elapsed().as_secs_f64() * 1_000.0;
                frame_metrics.borrow_mut().record_frame(
                    interaction,
                    started.elapsed().as_secs_f64() * 1_000.0,
                    input_to_render_start_ms,
                    render_build_ms,
                    render_cycle_ms,
                    counts,
                );
            });
        }

        let boundary_elements = advanced
            .boundaries
            .iter()
            .map(|boundary| {
                let id = boundary.id.clone();
                let color: Hsla = if boundary.active {
                    cx.theme().primary
                } else if boundary.complete {
                    rgb(0x8B6E4B).into()
                } else {
                    rgb(0xC2772C).into()
                };
                div()
                    .id(SharedString::from(format!("mindmap-boundary-{id}")))
                    .absolute()
                    .left(px(boundary.rect.x))
                    .top(px(boundary.rect.y))
                    .w(px(boundary.rect.width))
                    .h(px(boundary.rect.height))
                    .rounded(px(12.0 * zoom))
                    .border(px(if boundary.active { 2.0 } else { 1.4 } * zoom))
                    .border_dashed()
                    .border_color(color.opacity(if boundary.complete { 0.45 } else { 0.82 }))
                    .bg(color.opacity(0.045))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate_boundary_by_id(id.clone(), window, cx)
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(8.0 * zoom))
                            .top(px(-9.0 * zoom))
                            .px_1p5()
                            .rounded_sm()
                            .bg(rgb(0x171A1D))
                            .text_xs()
                            .font_family("monospace")
                            .text_color(color)
                            .child(boundary.label.clone()),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let relationship_badges = advanced
            .relationships
            .iter()
            .map(|relationship| {
                let id = relationship.id.clone();
                div()
                    .id(SharedString::from(format!("mindmap-relationship-{id}")))
                    .absolute()
                    .left(px(relationship.label_x - 42.0 * zoom))
                    .top(px(relationship.label_y))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(if relationship.active {
                        cx.theme().primary
                    } else {
                        rgb(0x4A84CA)
                            .opacity(if relationship.complete { 0.35 } else { 0.72 })
                            .into()
                    })
                    .bg(rgb(0x161A1F).opacity(0.94))
                    .text_xs()
                    .font_family("monospace")
                    .text_color(if relationship.active {
                        cx.theme().primary
                    } else {
                        rgb(0x8CB6EA).into()
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate_relationship_by_id(id.clone(), window, cx)
                    }))
                    .child(relationship.label.clone())
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let summary_badges = advanced
            .summaries
            .iter()
            .map(|summary| {
                let id = summary.id.clone();
                div()
                    .id(SharedString::from(format!("mindmap-summary-{id}")))
                    .absolute()
                    .left(px(summary.badge_x))
                    .top(px(summary.badge_y))
                    .w(px(summary.badge_width))
                    .h(px(summary.badge_height))
                    .rounded_full()
                    .border_1()
                    .border_color(if summary.active {
                        cx.theme().primary
                    } else {
                        rgb(0x8B67C7)
                            .opacity(if summary.complete { 0.35 } else { 0.78 })
                            .into()
                    })
                    .bg(rgb(0x2B2038).opacity(0.96))
                    .text_xs()
                    .text_color(if summary.active {
                        cx.theme().primary
                    } else {
                        rgb(0xC5A9EC).into()
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(summary.complete, |this| this.opacity(0.58))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate_summary_by_id(id.clone(), window, cx)
                    }))
                    .child(summary.label.clone())
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let has_visible = self.layout.nodes.len();
        let empty = has_visible == 0;
        let paint_style = edge_style.clone();
        div()
            .id("mindmap-canvas")
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(rgb(0x141619))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus_canvas(window, cx);
                    this.panning = true;
                    this.last_pointer = Some(event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.panning = false;
                    this.last_pointer = None;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.panning {
                    if let Some(last) = this.last_pointer {
                        this.pan.x += event.position.x - last.x;
                        this.pan.y += event.position.y - last.y;
                        this.pending_interaction =
                            Some((MindmapFrameInteraction::Pan, Instant::now()));
                    }
                    this.last_pointer = Some(event.position);
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                if event.modifiers.secondary() {
                    this.zoom_by(if delta.y.as_f32() > 0.0 { 1.08 } else { 0.92 }, cx);
                } else {
                    this.pan.x -= delta.x;
                    this.pan.y -= delta.y;
                    this.pending_interaction = Some((MindmapFrameInteraction::Pan, Instant::now()));
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .children(boundary_elements)
            .child(
                canvas(
                    move |_, _, _| (),
                    move |bounds, _, window, _| {
                        if dense_canvas {
                            // At the extreme overview zoom, node markers carry the
                            // spatial structure. A full anti-aliased stroke mesh for
                            // every visible edge is the dominant raster cost while
                            // individual connectors are sub-pixel and unreadable.
                            if paint_dense_edges {
                                let stroke_width = (paint_style.width * 0.7).max(0.75);
                                let clip_padding = stroke_width.max(1.0);
                                let canvas_width = bounds.size.width.as_f32();
                                let canvas_height = bounds.size.height.as_f32();
                                let mut builder = PathBuilder::stroke(px(stroke_width));
                                for edge in edges.iter() {
                                    let Some((from_x, from_y, to_x, to_y)) = clip_segment_to_bounds(
                                        edge.from_x,
                                        edge.from_y,
                                        edge.to_x,
                                        edge.to_y,
                                        -clip_padding,
                                        -clip_padding,
                                        canvas_width + clip_padding,
                                        canvas_height + clip_padding,
                                    ) else {
                                        continue;
                                    };
                                    builder.move_to(point(
                                        px(bounds.origin.x.as_f32() + from_x),
                                        px(bounds.origin.y.as_f32() + from_y),
                                    ));
                                    builder.line_to(point(
                                        px(bounds.origin.x.as_f32() + to_x),
                                        px(bounds.origin.y.as_f32() + to_y),
                                    ));
                                }
                                if let Ok(path) = builder.build() {
                                    window.paint_path(path, dense_edge_color.opacity(0.55));
                                }
                            }
                        } else {
                            for edge in edges.iter() {
                                let mut builder = PathBuilder::stroke(px(paint_style.width));
                                if let Some(dash_array) =
                                    connector_dash_array(&paint_style.pattern, paint_style.width)
                                {
                                    builder = builder.dash_array(&dash_array);
                                }
                                let start = point(
                                    px(bounds.origin.x.as_f32() + edge.from_x),
                                    px(bounds.origin.y.as_f32() + edge.from_y),
                                );
                                let end = point(
                                    px(bounds.origin.x.as_f32() + edge.to_x),
                                    px(bounds.origin.y.as_f32() + edge.to_y),
                                );
                                builder.move_to(start);
                                match paint_style.connector {
                                    MindmapConnectorKindDto::Straight => builder.line_to(end),
                                    MindmapConnectorKindDto::Curved => {
                                        let control = point(
                                            px((start.x.as_f32() + end.x.as_f32()) / 2.0),
                                            px(start.y.as_f32()),
                                        );
                                        builder.curve_to(end, control);
                                    }
                                    MindmapConnectorKindDto::Elbow => {
                                        let mid_x = (start.x.as_f32() + end.x.as_f32()) / 2.0;
                                        builder.line_to(point(
                                            px(bounds.origin.x.as_f32() + mid_x),
                                            start.y,
                                        ));
                                        builder.line_to(point(
                                            px(bounds.origin.x.as_f32() + mid_x),
                                            end.y,
                                        ));
                                        builder.line_to(end);
                                    }
                                    MindmapConnectorKindDto::RoundedElbow
                                    | MindmapConnectorKindDto::Unknown => {
                                        let mid_x = (start.x.as_f32() + end.x.as_f32()) / 2.0;
                                        let r = paint_style
                                            .corner_radius
                                            .min((end.x.as_f32() - start.x.as_f32()).abs() / 2.0)
                                            .max(0.0);
                                        if r > 0.5 {
                                            builder.line_to(point(
                                                px(bounds.origin.x.as_f32() + mid_x - r),
                                                start.y,
                                            ));
                                            builder.curve_to(
                                                point(
                                                    px(bounds.origin.x.as_f32() + mid_x),
                                                    px(start.y.as_f32() + r),
                                                ),
                                                point(
                                                    px(bounds.origin.x.as_f32() + mid_x),
                                                    start.y,
                                                ),
                                            );
                                            builder.line_to(point(
                                                px(bounds.origin.x.as_f32() + mid_x),
                                                px(end.y.as_f32() - r),
                                            ));
                                            builder.curve_to(
                                                point(
                                                    px(bounds.origin.x.as_f32() + mid_x + r),
                                                    end.y,
                                                ),
                                                point(px(bounds.origin.x.as_f32() + mid_x), end.y),
                                            );
                                            builder.line_to(end);
                                        } else {
                                            builder.line_to(point(
                                                px(bounds.origin.x.as_f32() + mid_x),
                                                start.y,
                                            ));
                                            builder.line_to(point(
                                                px(bounds.origin.x.as_f32() + mid_x),
                                                end.y,
                                            ));
                                            builder.line_to(end);
                                        }
                                    }
                                }
                                if let Ok(path) = builder.build() {
                                    window.paint_path(path, edge.color);
                                }
                            }
                        }
                        if dense_canvas {
                            let mut selected_nodes = Vec::new();
                            if let Some(plan) = &dense_marker_plan {
                                let mut marker_builder = PathBuilder::fill();
                                for cell in &plan.cells {
                                    push_rect_path(
                                        &mut marker_builder,
                                        dense_marker_cell_bounds(bounds.origin, *cell),
                                    );
                                }
                                if let Ok(path) = marker_builder.build() {
                                    window.paint_path(path, rgb(0x202328));
                                }
                                selected_nodes.extend(plan.selected.iter().map(|index| {
                                    let node = &dense_nodes[*index];
                                    Bounds {
                                        origin: point(
                                            px(bounds.origin.x.as_f32() + node.left),
                                            px(bounds.origin.y.as_f32() + node.top),
                                        ),
                                        size: size(px(node.width), px(node.height)),
                                    }
                                }));
                            } else {
                                let mut fill_builder = PathBuilder::fill();
                                for node in &dense_nodes {
                                    let node_bounds = Bounds {
                                        origin: point(
                                            px(bounds.origin.x.as_f32() + node.left),
                                            px(bounds.origin.y.as_f32() + node.top),
                                        ),
                                        size: size(px(node.width), px(node.height)),
                                    };
                                    match dense_node_paint_layer(node.selected) {
                                        DenseNodePaintLayer::Fill => {
                                            push_rect_path(&mut fill_builder, node_bounds)
                                        }
                                        DenseNodePaintLayer::Selection => {
                                            selected_nodes.push(node_bounds)
                                        }
                                    }
                                }
                                if let Ok(path) = fill_builder.build() {
                                    window.paint_path(path, rgb(0x202328));
                                }
                            }
                            for node_bounds in selected_nodes {
                                window.paint_quad(quad(
                                    node_bounds,
                                    px(2.0),
                                    rgb(0x2C3138),
                                    Edges::all(px(1.0)),
                                    dense_selection_color,
                                    BorderStyle::default(),
                                ));
                            }
                        }
                        for relationship in &advanced.relationships {
                            let start = point(
                                px(bounds.origin.x.as_f32() + relationship.start_x),
                                px(bounds.origin.y.as_f32() + relationship.start_y),
                            );
                            let end = point(
                                px(bounds.origin.x.as_f32() + relationship.end_x),
                                px(bounds.origin.y.as_f32() + relationship.end_y),
                            );
                            let control = point(
                                px(bounds.origin.x.as_f32() + relationship.label_x),
                                px(bounds.origin.y.as_f32() + relationship.label_y + 14.0),
                            );
                            let mut builder = PathBuilder::stroke(px(if relationship.active {
                                2.2
                            } else {
                                1.5
                            }))
                            .dash_array(&[px(7.), px(4.)]);
                            builder.move_to(start);
                            builder.curve_to(end, control);
                            if let Ok(path) = builder.build() {
                                window.paint_path(
                                    path,
                                    rgb(0x65A2E8).opacity(if relationship.complete {
                                        0.3
                                    } else {
                                        if relationship.active { 0.96 } else { 0.72 }
                                    }),
                                );
                            }
                        }
                        for summary in &advanced.summaries {
                            let start = point(
                                px(bounds.origin.x.as_f32() + summary.rect.center_x()),
                                px(bounds.origin.y.as_f32() + summary.rect.bottom()),
                            );
                            let end = point(
                                px(bounds.origin.x.as_f32()
                                    + summary.badge_x
                                    + summary.badge_width / 2.0),
                                px(bounds.origin.y.as_f32() + summary.badge_y),
                            );
                            let mut builder =
                                PathBuilder::stroke(px(
                                    if summary.active { 2.0 } else { 1.3 } * zoom
                                ));
                            builder.move_to(start);
                            builder.line_to(point(end.x, start.y));
                            builder.line_to(end);
                            if let Ok(path) = builder.build() {
                                window.paint_path(
                                    path,
                                    rgb(0x9C78D4).opacity(if summary.complete {
                                        0.3
                                    } else {
                                        if summary.active { 0.95 } else { 0.72 }
                                    }),
                                );
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(nodes)
            .children(relationship_badges)
            .children(summary_badges)
            .when(empty, |this| {
                this.child(
                    v_flex()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .child("没有可见主题"),
                )
            })
            .child(
                h_flex()
                    .absolute()
                    .right_2()
                    .bottom_2()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .bg(cx.theme().title_bar.opacity(0.92))
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("zoom-out")
                            .ghost()
                            .compact()
                            .label("−")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_by(0.9, cx)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(46.))
                            .text_center()
                            .text_xs()
                            .font_family("monospace")
                            .child(format!("{:.0}%", zoom * 100.0)),
                    )
                    .child(
                        Button::new("zoom-in")
                            .ghost()
                            .compact()
                            .label("+")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_by(1.1, cx)),
                            ),
                    )
                    .child(
                        Button::new("center-root")
                            .ghost()
                            .compact()
                            .label("中心")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.select_root(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_node(
        &self,
        node: &MindmapNodeLayout,
        origin_x: f32,
        origin_y: f32,
        topic: &MindmapTopic,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = node.id.clone();
        let debug_id = id.clone();
        let x = node.center_x + origin_x;
        let y = node.center_y + origin_y;
        let width = node.width;
        let height = node.height;
        let selected = self.selection.contains(&id);
        let primary_selected = self.selection.primary() == Some(id.as_str());
        let editing = self.editing_id.as_deref() == Some(id.as_str());
        let style = &topic.style;
        let fill = style_color(
            style.fill_color.as_deref(),
            if primary_selected {
                rgb(0x2C3138).into()
            } else if selected {
                rgb(0x252C34).into()
            } else {
                rgb(0x202328).into()
            },
        );
        let border = style_color(
            style.border_color.as_deref(),
            if primary_selected {
                cx.theme().primary
            } else if selected {
                rgb(0x5A9FE8).into()
            } else {
                rgb(0x4B535D).into()
            },
        );
        let text = style_color(
            style.text_color.as_deref(),
            if topic.is_complete {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            },
        );
        let base_font_size = style.font_size.unwrap_or(13.0).clamp(8.0, 48.0);
        let font_size = (base_font_size * f64::from(self.zoom)).max(3.0) as f32;
        let line_height = measurement_number(style.line_height.as_deref())
            .unwrap_or(1.25)
            .clamp(0.8, 2.5) as f32;
        let letter_spacing = measurement_number(style.letter_spacing.as_deref());
        let display_title = letter_spacing_preview(&topic.title, letter_spacing);
        let alignment = text_align_for(style.alignment.as_deref());
        let render_font =
            resolve_render_font(style.font_family.as_deref(), &self.system_fonts, "Segoe UI");
        let marker = topic.marker_summary();
        let left = x - width / 2.0;
        let top = y - height / 2.0;
        let checkbox_id = id.clone();
        let checkbox_debug_id = checkbox_id.clone();
        let checkbox = div()
            .id(SharedString::from(format!("mindmap-todo-{id}")))
            .debug_selector(move || format!("mindmap-todo-{checkbox_debug_id}"))
            .flex_shrink_0()
            .size(px(15.))
            .rounded_sm()
            .border_1()
            .border_color(if topic.is_complete { text } else { border })
            .when(topic.is_complete, |this| this.bg(text))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(rgb(0x111315))
            .cursor_pointer()
            .when(topic.is_complete, |this| this.child("✓"))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.selection.replace(&this.tree, checkbox_id.clone());
                this.toggle_todo(cx);
            }));
        let body = if editing {
            Input::new(&self.inline_input)
                .aria_label("主题标题")
                .w_full()
                .text_size(px(font_size))
                .into_any_element()
        } else {
            h_flex()
                .min_w_0()
                .w_full()
                .gap_1p5()
                .items_center()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .items_start()
                        .child(
                            div()
                                .w_full()
                                .max_w_full()
                                .truncate()
                                .text_size(px(font_size))
                                .line_height(relative(line_height))
                                .text_align(alignment)
                                .text_color(text)
                                .font_family(render_font)
                                .when(style.italic, |this| this.italic())
                                .when(style.underline, |this| this.underline())
                                .when(style.strike || topic.is_complete, |this| {
                                    this.line_through()
                                })
                                .when(is_bold_weight(style.font_weight.as_deref()), |this| {
                                    this.font_weight(FontWeight::BOLD)
                                })
                                .when(topic.is_complete, |this| this.opacity(0.62))
                                .child(display_title),
                        )
                        .when(!marker.is_empty(), |this| {
                            this.child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_xs()
                                    .font_family("monospace")
                                    .text_color(if topic.is_complete {
                                        cx.theme().muted_foreground
                                    } else {
                                        cx.theme().primary
                                    })
                                    .child(marker),
                            )
                        }),
                )
                .when(topic.is_task(), |this| this.child(checkbox))
                .into_any_element()
        };

        let border_width = style
            .border_width
            .unwrap_or(if selected { 2.0 } else { 1.0 })
            .clamp(0.0, 12.0) as f32
            * self.zoom;
        let border_pattern = style.border_pattern.as_deref().unwrap_or("solid");
        let corner_radius = style.corner_radius.unwrap_or(8) as f32 * self.zoom;

        div()
            .id(SharedString::from(format!("mindmap-node-{id}")))
            .debug_selector(move || format!("mindmap-node-{debug_id}"))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(corner_radius))
            .bg(if topic.is_complete {
                fill.opacity(0.55)
            } else {
                fill
            })
            .when(border_width <= 0.0 || border_pattern == "none", |this| {
                this.border_0()
            })
            .when(border_width > 0.0 && border_pattern != "none", |this| {
                this.border(px(border_width))
                    .border_color(if primary_selected {
                        cx.theme().primary
                    } else if selected {
                        rgb(0x5A9FE8).into()
                    } else {
                        border
                    })
                    .when(
                        matches!(border_pattern, "dash" | "dot" | "dash-dot"),
                        |this| this.border_dashed(),
                    )
            })
            .shadow_sm()
            .cursor_pointer()
            .when(selected, |this| {
                this.child(
                    div()
                        .absolute()
                        .right(px(4.0))
                        .top(px(3.0))
                        .text_xs()
                        .font_family("monospace")
                        .text_color(if primary_selected {
                            cx.theme().primary
                        } else {
                            rgb(0x74B3F2).into()
                        })
                        .child(if primary_selected { "●" } else { "○" }),
                )
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    this.begin_inline_edit(id.clone(), window, cx);
                } else {
                    let modifiers = event.modifiers();
                    this.select_with_modifiers(
                        id.clone(),
                        modifiers.shift,
                        modifiers.secondary(),
                        window,
                        cx,
                    );
                }
            }))
            .child(body)
            .into_any_element()
    }

    fn refresh_render_edges(
        &mut self,
        origin_x: f32,
        origin_y: f32,
        viewport: &MindmapViewport,
        style: &EdgePaintStyle,
        cx: &App,
    ) {
        let base_color = parse_hex_color(&self.graph.color).unwrap_or_else(|| cx.theme().border);
        let cull_padding = style.width.max(1.0) * 2.0 + style.corner_radius.max(0.0);
        let rendered = Rc::make_mut(&mut self.render_edges);
        rendered.clear();
        rendered.reserve(if self.layout.edges.is_empty() {
            self.visible_node_indices.len()
        } else {
            self.visible_edge_indices.len()
        });

        let mut push_edge = |child_id: &str, start_x: f32, start_y: f32, end_x: f32, end_y: f32| {
            if !viewport.intersects_segment(start_x, start_y, end_x, end_y, cull_padding) {
                return;
            }
            let Some(topic) = self.tree.topics.get(child_id) else {
                return;
            };
            let color = if topic.is_complete {
                base_color.opacity(0.38)
            } else {
                base_color
            };
            rendered.push(EdgeRender {
                from_x: start_x + origin_x,
                from_y: start_y + origin_y,
                to_x: end_x + origin_x,
                to_y: end_y + origin_y,
                color,
            });
        };

        if !self.layout.edges.is_empty() {
            for edge_index in &self.visible_edge_indices {
                let Some(edge) = self.layout.edges.get(*edge_index) else {
                    continue;
                };
                push_edge(
                    &edge.child_id,
                    edge.anchors.start_x,
                    edge.anchors.start_y,
                    edge.anchors.end_x,
                    edge.anchors.end_y,
                );
            }
        } else {
            // Fallback layouts used for unsaved edits do not carry a Core edge
            // array. Reuse the retained node-id index instead of allocating a
            // temporary map on every interaction frame.
            for child in &self.layout.nodes {
                let Some(parent_id) = child.parent_id.as_deref() else {
                    continue;
                };
                let Some(parent) = self
                    .scene_index
                    .node(parent_id)
                    .and_then(|index| self.layout.nodes.get(index))
                else {
                    continue;
                };
                if self.graph.structure == MindmapGraphStructureDto::OrgChart {
                    push_edge(
                        &child.id,
                        parent.center_x,
                        parent.center_y + parent.height / 2.0,
                        child.center_x,
                        child.center_y - child.height / 2.0,
                    );
                } else if child.center_x < parent.center_x {
                    push_edge(
                        &child.id,
                        parent.center_x - parent.width / 2.0,
                        parent.center_y,
                        child.center_x + child.width / 2.0,
                        child.center_y,
                    );
                } else {
                    push_edge(
                        &child.id,
                        parent.center_x + parent.width / 2.0,
                        parent.center_y,
                        child.center_x - child.width / 2.0,
                        child.center_y,
                    );
                }
            }
        }
    }

    fn render_advanced_overlays(&self, origin_x: f32, origin_y: f32) -> AdvancedOverlayRender {
        let mut overlays = AdvancedOverlayRender::default();
        for boundary in &self.tree.advanced.boundaries {
            let Some(range) = MindmapRange::parse(&boundary.range) else {
                continue;
            };
            let topic_ids = self.tree.range_topic_ids(&boundary.owner_id, range);
            let Some(rect) =
                overlay_rect_for_topic_ids_indexed(&self.layout, &self.scene_index, &topic_ids)
            else {
                continue;
            };
            let rect = rect.outset(10.0 * self.zoom);
            let complete = !topic_ids.is_empty()
                && topic_ids.iter().all(|id| {
                    self.tree
                        .topics
                        .get(id)
                        .is_some_and(|topic| topic.is_complete)
                });
            overlays.boundaries.push(BoundaryOverlayRender {
                id: boundary.id.clone(),
                rect: MindmapOverlayRect {
                    x: rect.x + origin_x,
                    y: rect.y + origin_y,
                    width: rect.width,
                    height: rect.height,
                },
                label: boundary
                    .title
                    .clone()
                    .unwrap_or_else(|| "BOUNDARY".to_owned()),
                active: self.active_boundary_id.as_deref() == Some(boundary.id.as_str()),
                complete,
            });
        }
        for relationship in &self.tree.advanced.relationships {
            let (Some(start), Some(end)) = (
                self.scene_index
                    .node(&relationship.end1_id)
                    .and_then(|index| self.layout.nodes.get(index)),
                self.scene_index
                    .node(&relationship.end2_id)
                    .and_then(|index| self.layout.nodes.get(index)),
            ) else {
                continue;
            };
            let start_x = start.center_x + origin_x;
            let start_y = start.center_y + origin_y;
            let end_x = end.center_x + origin_x;
            let end_y = end.center_y + origin_y;
            let complete = self
                .tree
                .topics
                .get(&relationship.end1_id)
                .is_some_and(|topic| topic.is_complete)
                || self
                    .tree
                    .topics
                    .get(&relationship.end2_id)
                    .is_some_and(|topic| topic.is_complete);
            overlays.relationships.push(RelationshipOverlayRender {
                id: relationship.id.clone(),
                start_x,
                start_y,
                end_x,
                end_y,
                label_x: (start_x + end_x) / 2.0,
                label_y: start_y.min(end_y) - 42.0 * self.zoom,
                label: relationship
                    .title
                    .clone()
                    .unwrap_or_else(|| "RELATION".to_owned()),
                active: self.active_relationship_id.as_deref() == Some(relationship.id.as_str()),
                complete,
            });
        }
        for summary in &self.tree.advanced.summaries {
            let Some(range) = MindmapRange::parse(&summary.range) else {
                continue;
            };
            let topic_ids = self.tree.range_topic_ids(&summary.owner_id, range);
            let Some(rect) =
                overlay_rect_for_topic_ids_indexed(&self.layout, &self.scene_index, &topic_ids)
            else {
                continue;
            };
            let rect = MindmapOverlayRect {
                x: rect.x + origin_x,
                y: rect.y + origin_y,
                width: rect.width,
                height: rect.height,
            };
            let complete = !topic_ids.is_empty()
                && topic_ids.iter().all(|id| {
                    self.tree
                        .topics
                        .get(id)
                        .is_some_and(|topic| topic.is_complete)
                });
            let badge_width = ((summary.title.chars().count() as f32 * 7.5) + 34.0)
                .clamp(54.0, 220.0)
                * self.zoom;
            let badge_height = 24.0 * self.zoom;
            overlays.summaries.push(SummaryOverlayRender {
                id: summary.id.clone(),
                rect,
                badge_x: rect.right() - badge_width,
                badge_y: rect.bottom() + 8.0 * self.zoom,
                badge_width,
                badge_height,
                label: format!("Σ {}", summary.title),
                active: self.active_summary_id.as_deref() == Some(summary.id.as_str()),
                complete,
            });
        }
        overlays
    }

    fn render_status(&self, cx: &App) -> AnyElement {
        h_flex()
            .h(px(28.))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .items_center()
            .bg(cx.theme().status_bar)
            .border_t_1()
            .border_color(cx.theme().status_bar_border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .when(self.error.is_some(), |this| {
                        this.text_color(cx.theme().danger)
                    })
                    .child(self.error.clone().unwrap_or_else(|| self.status.clone())),
            )
            .child(self.metrics.borrow().status_text())
            .child(format!(
                "{} 主题 · {} 可见 · {} 已选 · 关系 {} / 外框 {} / 概要 {} · 撤销 {} / 重做 {}",
                self.tree.topics.len(),
                self.layout.nodes.len(),
                self.selection.len(),
                self.tree.advanced.relationships.len(),
                self.tree.advanced.boundaries.len(),
                self.tree.advanced.summaries.len(),
                self.undo_stack.len(),
                self.redo_stack.len()
            ))
            .child(self.path.display().to_string())
            .into_any_element()
    }
}

impl Focusable for MindmapWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<MindmapDocumentEvent> for MindmapWindow {}

impl Render for MindmapWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = (!self.zen_mode).then(|| self.render_header(cx));
        let outline = (!self.zen_mode).then(|| self.render_outline(cx));
        let inspector = (self.show_inspector && !self.zen_mode).then(|| self.render_inspector(cx));
        let status = (!self.zen_mode).then(|| self.render_status(cx));
        let recovery = (self.has_pending_recovery() || self.has_external_change())
            .then(|| self.render_recovery_banner(cx));
        let canvas = self.render_canvas(window, cx);
        v_flex()
            .id("kite-mindmap-root")
            .key_context("KiteMindmap")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(0x101214))
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &MindmapAddSibling, window, cx| {
                this.add_sibling(false, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MindmapAddChild, window, cx| this.add_child(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MindmapInsertSiblingBefore, window, cx| {
                    this.add_sibling(true, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &MindmapNewParent, window, cx| this.new_parent(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MindmapSelectPreviousSibling, window, cx| {
                    this.navigate_topic(MindmapNavigationDirection::Up, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &MindmapSelectNextSibling, window, cx| {
                    this.navigate_topic(MindmapNavigationDirection::Down, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MindmapSelectParent, window, cx| {
                this.navigate_topic(MindmapNavigationDirection::Left, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MindmapSelectFirstChild, window, cx| {
                    this.navigate_topic(MindmapNavigationDirection::Right, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MindmapEditTopic, window, cx| {
                if let Some(id) = this.primary_id() {
                    this.begin_inline_edit(id, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &MindmapDeleteTopic, window, cx| {
                this.delete_selected(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapMoveTopicUp, window, cx| {
                this.move_selected(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapMoveTopicDown, window, cx| {
                this.move_selected(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapCopyTopic, window, cx| {
                this.copy_selected(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapCutTopic, window, cx| {
                this.copy_selected(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapPasteTopic, window, cx| {
                this.paste_selected(false, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MindmapPasteTextAsTopic, window, cx| {
                    this.paste_selected(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MindmapCopyTopicStyle, _, cx| this.copy_style(cx)))
            .on_action(cx.listener(|this, _: &MindmapPasteTopicStyle, _, cx| this.paste_style(cx)))
            .on_action(cx.listener(|this, _: &MindmapToggleTodo, _, cx| this.toggle_todo(cx)))
            .on_action(cx.listener(|this, _: &MindmapZoomIn, _, cx| this.zoom_by(1.1, cx)))
            .on_action(cx.listener(|this, _: &MindmapZoomOut, _, cx| this.zoom_by(0.9, cx)))
            .on_action(cx.listener(|this, _: &MindmapResetZoom, _, cx| this.reset_zoom(cx)))
            .on_action(cx.listener(|this, _: &MindmapFitCanvas, _, cx| this.fit_canvas(cx)))
            .on_action(
                cx.listener(|this, _: &MindmapCenterRoot, window, cx| this.select_root(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MindmapToggleBranch, _, cx| this.toggle_branch(false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MindmapExpandBranch, _, cx| this.toggle_branch(true, cx)),
            )
            .on_action(cx.listener(|this, _: &MindmapToggleZenMode, _, cx| {
                this.zen_mode = !this.zen_mode;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &MindmapToggleInspector, _, cx| {
                this.toggle_inspector_visibility(cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapFindTopic, window, cx| {
                this.search_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &MindmapOpenFile, window, cx| {
                this.choose_open_file(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapNewDocument, window, cx| {
                this.choose_new_document(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MindmapSaveAs, window, cx| this.request_save_as(window, cx)),
            )
            .on_action(cx.listener(|this, _: &MindmapSave, _, cx| this.save_now(cx)))
            .on_action(cx.listener(|this, _: &MindmapUndo, window, cx| this.undo(window, cx)))
            .on_action(cx.listener(|this, _: &MindmapRedo, window, cx| this.redo(window, cx)))
            .on_action(cx.listener(|this, _: &MindmapAddRelation, window, cx| {
                this.add_relationship_from_selection(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MindmapAddBoundary, window, cx| {
                this.add_boundary_from_inputs(window, cx);
            }))
            .on_action(cx.listener(|this, _: &MindmapAddSummary, window, cx| {
                this.add_summary_from_inputs(window, cx);
            }))
            .on_action(cx.listener(|this, _: &MindmapInsertNote, window, cx| {
                let input = this.note_plain_input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &MindmapInsertLink, window, cx| {
                let input = this.hyperlink_input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }))
            .when_some(header, |this, header| this.child(header))
            .when_some(recovery, |this, recovery| this.child(recovery))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when_some(outline, |this, outline| this.child(outline))
                    .child(canvas)
                    .when_some(inspector, |this, inspector| this.child(inspector)),
            )
            .when_some(status, |this, status| this.child(status))
    }
}

fn graph_draft_from_tree(tree: &MindmapTree) -> GraphDraft {
    let defaults = GraphDraft::default();
    GraphDraft {
        structure: match tree.structure.as_str() {
            "mind-map" => MindmapGraphStructureDto::MindMap,
            "logic-left" => MindmapGraphStructureDto::LogicLeft,
            "org-chart" => MindmapGraphStructureDto::OrgChart,
            "tree" => MindmapGraphStructureDto::Tree,
            "logic-right" => MindmapGraphStructureDto::LogicRight,
            _ => MindmapGraphStructureDto::Unknown,
        },
        connector: match tree.connector.kind.as_deref() {
            Some("curved") => MindmapConnectorKindDto::Curved,
            Some("straight") => MindmapConnectorKindDto::Straight,
            Some("elbow") => MindmapConnectorKindDto::Elbow,
            Some("rounded-elbow") => MindmapConnectorKindDto::RoundedElbow,
            Some(_) => MindmapConnectorKindDto::Unknown,
            None => defaults.connector,
        },
        corner_radius: measurement_number(tree.connector.corner_radius.as_deref())
            .map(|value| value.round().clamp(0.0, u16::MAX as f64) as u16)
            .unwrap_or(defaults.corner_radius),
        width: tree.connector.width.clone().unwrap_or(defaults.width),
        color: tree.connector.color.clone().unwrap_or(defaults.color),
        pattern: tree.connector.pattern.clone().unwrap_or(defaults.pattern),
    }
}

fn style_dto_from_topic(topic: &MindmapTopic) -> MindmapTopicStyleDto {
    MindmapTopicStyleDto {
        font_family: topic.style.font_family.clone(),
        font_size: topic.style.font_size,
        font_weight: topic.style.font_weight.clone(),
        italic: Some(topic.style.italic),
        underline: Some(topic.style.underline),
        strike: Some(topic.style.strike),
        text_color: topic.style.text_color.clone(),
        alignment: topic.style.alignment.clone(),
        line_height: topic.style.line_height.clone(),
        letter_spacing: topic.style.letter_spacing.clone(),
        node_fill: topic.style.fill_color.clone(),
        border_color: topic.style.border_color.clone(),
        border_width: topic.style.border_width,
        border_pattern: topic.style.border_pattern.clone(),
        corner_radius: topic.style.corner_radius,
    }
}

fn markers_dto_from_topic(topic: &MindmapTopic) -> MindmapTopicMarkersDto {
    let priority_marker_id = topic
        .markers
        .iter()
        .find(|marker| marker.family == "priority")
        .map(|marker| marker.marker_id.clone());
    let task_progress_marker_id = topic
        .markers
        .iter()
        .find(|marker| {
            marker.marker_id.starts_with("task-")
                && marker.marker_id != "task-pause"
                && marker.marker_id != "task-done"
        })
        .map(|marker| marker.marker_id.clone());
    MindmapTopicMarkersDto {
        priority_marker_id,
        task_progress_marker_id,
        markers: topic
            .markers
            .iter()
            .map(|marker| MindmapTopicMarkerDto {
                marker_id: marker.marker_id.clone(),
                family: marker.family.clone(),
                label: marker.label.clone(),
            })
            .collect(),
        opaque_count: u32::try_from(topic.opaque_marker_count).unwrap_or(u32::MAX),
    }
}

fn todo_dto_from_topic(topic: &MindmapTopic) -> MindmapTodoDto {
    let task = topic.task.as_ref();
    let effective_status = task
        .and_then(|task| task.effective_status.as_deref())
        .or(topic.todo_status.as_deref());
    let effective_progress = task
        .and_then(|task| task.effective_progress)
        .or(topic.todo_progress);
    let is_complete = topic.is_complete
        || effective_status.is_some_and(|status| status.eq_ignore_ascii_case("done"))
        || effective_progress.is_some_and(|progress| progress >= 1.0);
    let status = if is_complete {
        MindmapTodoStatusDto::Done
    } else if effective_status.is_some_and(|status| status.eq_ignore_ascii_case("paused")) {
        MindmapTodoStatusDto::Paused
    } else if effective_progress.is_some_and(|progress| progress > 0.0) {
        MindmapTodoStatusDto::InProgress
    } else {
        MindmapTodoStatusDto::NotStarted
    };
    MindmapTodoDto {
        status,
        progress_eighths: effective_progress
            .map(|progress| (progress.clamp(0.0, 1.0) * 8.0).round() as u32),
        is_complete,
        task_presentation: task.and_then(|task| task.task_presentation.clone()),
        todo_status: task
            .and_then(|task| task.todo_status.clone())
            .or(topic.todo_status.clone()),
        todo_progress: task
            .and_then(|task| task.todo_progress)
            .or(topic.todo_progress),
    }
}

fn empty_markers() -> MindmapTopicMarkersDto {
    MindmapTopicMarkersDto {
        priority_marker_id: None,
        task_progress_marker_id: None,
        markers: Vec::new(),
        opaque_count: 0,
    }
}

fn parse_hex_color(value: &str) -> Option<Hsla> {
    let value = value.trim().trim_start_matches('#');
    match value.len() {
        6 => u32::from_str_radix(value, 16)
            .ok()
            .map(|value| rgb(value).into()),
        8 => u32::from_str_radix(value, 16)
            .ok()
            .map(rgba)
            .map(Into::into),
        _ => None,
    }
}

fn style_color(value: Option<&str>, fallback: Hsla) -> Hsla {
    value.and_then(parse_hex_color).unwrap_or(fallback)
}

fn section_title(label: &'static str) -> AnyElement {
    div()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(0x8F9BA8))
        .child(label)
        .into_any_element()
}

fn structure_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let structures = [
        (MindmapGraphStructureDto::MindMap, "思维导图"),
        (MindmapGraphStructureDto::LogicRight, "逻辑右"),
        (MindmapGraphStructureDto::LogicLeft, "逻辑左"),
        (MindmapGraphStructureDto::OrgChart, "组织架构"),
        (MindmapGraphStructureDto::Tree, "树形"),
    ];
    h_flex()
        .flex_wrap()
        .gap_1()
        .children(structures.into_iter().map(|(structure, label)| {
            let mut graph = view.graph.clone();
            graph.structure = structure;
            Button::new(SharedString::from(format!("structure-{label}")))
                .small()
                .outline()
                .selected(view.graph.structure == structure)
                .label(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.update_graph(graph.clone(), cx);
                }))
        }))
        .into_any_element()
}

fn connector_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let connectors = [
        (MindmapConnectorKindDto::Curved, "曲线"),
        (MindmapConnectorKindDto::Straight, "直线"),
        (MindmapConnectorKindDto::Elbow, "直角"),
        (MindmapConnectorKindDto::RoundedElbow, "圆角"),
    ];
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(connectors.into_iter().map(|(connector, label)| {
                    let mut graph = view.graph.clone();
                    graph.connector = connector;
                    Button::new(SharedString::from(format!("connector-{label}")))
                        .small()
                        .outline()
                        .selected(view.graph.connector == connector)
                        .label(label)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.update_graph(graph.clone(), cx);
                        }))
                })),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(div().text_xs().text_color(rgb(0x8F9BA8)).child("圆角"))
                .child(
                    Button::new("corner-minus")
                        .small()
                        .ghost()
                        .label("−")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let mut graph = this.graph.clone();
                            graph.corner_radius = graph.corner_radius.saturating_sub(4);
                            this.update_graph(graph, cx);
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family("monospace")
                        .child(view.graph.corner_radius.to_string()),
                )
                .child(
                    Button::new("corner-plus")
                        .small()
                        .ghost()
                        .label("+")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let mut graph = this.graph.clone();
                            graph.corner_radius = (graph.corner_radius + 4).min(256);
                            this.update_graph(graph, cx);
                        })),
                ),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(div().text_xs().text_color(rgb(0x8F9BA8)).child("线宽"))
                .child(
                    Button::new("connector-width")
                        .small()
                        .outline()
                        .label(view.graph.width.clone())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let mut graph = this.graph.clone();
                            graph.width = next_graph_width(&graph.width);
                            this.update_graph(graph, cx);
                        })),
                )
                .child(
                    Button::new("connector-color")
                        .small()
                        .outline()
                        .label("线色")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let mut graph = this.graph.clone();
                            graph.color = next_color(
                                Some(&graph.color),
                                &["#8F9BA8", "#7FB4FF", "#B85D28", "#5A8F73", "#B76E79AA"],
                            );
                            this.update_graph(graph, cx);
                        })),
                )
                .child(
                    Button::new("connector-pattern")
                        .small()
                        .outline()
                        .selected(view.graph.pattern != "solid")
                        .label(match view.graph.pattern.as_str() {
                            "dash" => "虚线",
                            "dot" => "点线",
                            "dash-dot" => "点划线",
                            _ => "实线",
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let mut graph = this.graph.clone();
                            graph.pattern = next_graph_pattern(&graph.pattern);
                            this.update_graph(graph, cx);
                        })),
                ),
        )
        .into_any_element()
}

fn priority_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let current = view.markers.priority_marker_id.clone();
    h_flex()
        .flex_wrap()
        .gap_1()
        .children((0u8..=3).map(|level| {
            let current = current.clone();
            let priority_id = format!("priority-{level}");
            let selected = if level == 0 {
                current.is_none()
            } else {
                current.as_deref() == Some(priority_id.as_str())
            };
            Button::new(SharedString::from(format!("priority-{level}")))
                .small()
                .outline()
                .selected(selected)
                .label(if level == 0 {
                    "P—".to_string()
                } else {
                    format!("P{level}")
                })
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_priority(level, cx)),
                )
        }))
        .into_any_element()
}

fn progress_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let current = view.markers.task_progress_marker_id.clone();
    let options = [
        ("", "无"),
        ("task-start", "0%"),
        ("task-quarter", "25%"),
        ("task-half", "50%"),
        ("task-3quar", "75%"),
        ("task-done", "100%"),
        ("task-pause", "暂停"),
    ];
    h_flex()
        .flex_wrap()
        .gap_1()
        .children(options.into_iter().map(|(marker, label)| {
            let selected = current.as_deref().unwrap_or_default() == marker;
            let marker = marker.to_string();
            Button::new(SharedString::from(format!("progress-{label}")))
                .small()
                .outline()
                .selected(selected)
                .label(label)
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.set_progress(&marker, cx)),
                )
        }))
        .into_any_element()
}

fn content_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let attachments = view.content_snapshot.attachments.clone();
    let note_present = view.content_snapshot.plain_note.is_some()
        || view.content_snapshot.real_html_note.is_some();
    let hyperlink_present = view.content_snapshot.hyperlink.is_some();
    let image_present = view.content_snapshot.image_src.is_some();
    let attachment_present = !attachments.is_empty();
    let note_plain_input = view.note_plain_input.clone();
    let note_html_input = view.note_html_input.clone();
    let hyperlink_input = view.hyperlink_input.clone();
    let image_src_input = view.image_src_input.clone();
    let attachment_topic_id_input = view.attachment_topic_id_input.clone();
    let attachment_title_input = view.attachment_title_input.clone();
    let attachment_href_input = view.attachment_href_input.clone();

    let attachment_rows = attachments
        .iter()
        .map(|attachment| {
            let attachment = attachment.clone();
            let select_attachment = attachment.clone();
            let open_attachment = attachment.clone();
            h_flex()
                .w_full()
                .gap_1()
                .items_center()
                .child(
                    Button::new(SharedString::from(format!(
                        "content-attachment-select-{}",
                        attachment.topic_id
                    )))
                    .ghost()
                    .compact()
                    .label("载入")
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.activate_attachment(select_attachment.clone(), window, cx)
                        },
                    )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .child(format!("{} · {}", attachment.title, attachment.href)),
                )
                .child(
                    Button::new(SharedString::from(format!(
                        "content-attachment-open-{}",
                        open_attachment.topic_id
                    )))
                    .ghost()
                    .compact()
                    .label("打开")
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.open_attachment_by_id(&open_attachment.topic_id, cx)
                        },
                    )),
                )
                .into_any_element()
        })
        .collect::<Vec<_>>();

    v_flex()
        .gap_2()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("备注 · plain"),
                )
                .child(Input::new(&note_plain_input).aria_label("纯文本备注"))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("备注 · realHTML"),
                )
                .child(Input::new(&note_html_input).aria_label("realHTML 备注"))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("content-note-apply")
                                .small()
                                .outline()
                                .label("设置备注")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.apply_note_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("content-note-html-from-plain")
                                .small()
                                .ghost()
                                .label("plain → HTML")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.convert_plain_note_to_html(window, cx)
                                })),
                        )
                        .child(
                            Button::new("content-note-delete")
                                .small()
                                .ghost()
                                .disabled(!note_present)
                                .label("删除备注")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.delete_note(window, cx)
                                })),
                        ),
                ),
        )
        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
        .child(
            v_flex()
                .gap_1()
                .child(Input::new(&hyperlink_input).aria_label("主题超链接"))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("content-hyperlink-apply")
                                .small()
                                .outline()
                                .label("设置超链接")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.apply_hyperlink_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("content-hyperlink-delete")
                                .small()
                                .ghost()
                                .disabled(!hyperlink_present)
                                .label("删除超链接")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.delete_hyperlink(window, cx)
                                })),
                        ),
                ),
        )
        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
        .child(
            v_flex()
                .gap_1()
                .child(Input::new(&image_src_input).aria_label("图片资源引用"))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("content-image-apply")
                                .small()
                                .outline()
                                .label("设置图片")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.apply_image_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("content-image-delete")
                                .small()
                                .ghost()
                                .disabled(!image_present)
                                .label("删除图片")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.delete_image(window, cx)
                                })),
                        ),
                ),
        )
        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("附件子主题 · {}", attachments.len())),
                )
                .child(Input::new(&attachment_topic_id_input).aria_label("附件子主题 id"))
                .child(Input::new(&attachment_title_input).aria_label("附件名称"))
                .child(Input::new(&attachment_href_input).aria_label("附件链接"))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("content-attachment-add")
                                .small()
                                .outline()
                                .label("新增附件")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.add_attachment_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("content-attachment-update")
                                .small()
                                .outline()
                                .disabled(!attachment_present)
                                .label("更新附件")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.update_attachment_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("content-attachment-delete")
                                .small()
                                .ghost()
                                .disabled(!attachment_present)
                                .label("删除附件")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.delete_attachment_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("content-attachment-open")
                                .small()
                                .ghost()
                                .disabled(!attachment_present)
                                .label("打开附件")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.open_attachment_from_inputs(cx)
                                })),
                        ),
                )
                .children(attachment_rows)
                .when(!attachment_present, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("当前主题暂无直接附件子主题"),
                    )
                }),
        )
        .into_any_element()
}
fn advanced_object_controls(
    view: &mut MindmapWindow,
    cx: &mut Context<MindmapWindow>,
) -> AnyElement {
    let relationships = view.tree.advanced.relationships.clone();
    let boundaries = view.tree.advanced.boundaries.clone();
    let summaries = view.tree.advanced.summaries.clone();
    let topic_title = |id: &str| {
        view.tree
            .topics
            .get(id)
            .map(|topic| topic.title.clone())
            .unwrap_or_else(|| id.to_owned())
    };
    let relationship_rows = relationships
        .iter()
        .map(|relationship| {
            let relationship = relationship.clone();
            let edit_relationship = relationship.clone();
            let selected = view.active_relationship_id.as_deref() == Some(relationship.id.as_str());
            let label = format!(
                "{} → {}{}",
                topic_title(&relationship.end1_id),
                topic_title(&relationship.end2_id),
                relationship
                    .title
                    .as_deref()
                    .map(|title| format!(" · {title}"))
                    .unwrap_or_default()
            );
            h_flex()
                .w_full()
                .gap_1()
                .items_center()
                .rounded_sm()
                .px_1()
                .when(selected, |this| this.bg(cx.theme().primary.opacity(0.12)))
                .child(
                    Button::new(SharedString::from(format!(
                        "relationship-edit-{}",
                        relationship.id
                    )))
                    .ghost()
                    .compact()
                    .selected(selected)
                    .label("编辑")
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.activate_relationship(edit_relationship.clone(), window, cx)
                        },
                    )),
                )
                .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
                .child({
                    let relationship_id = relationship.id.clone();
                    let debug_id = relationship.id.clone();
                    Button::new(SharedString::from(format!(
                        "relationship-delete-{}",
                        relationship.id
                    )))
                    .ghost()
                    .compact()
                    .debug_selector(move || {
                        if selected {
                            "relationship-delete-active".to_string()
                        } else {
                            format!("relationship-delete-{debug_id}")
                        }
                    })
                    .label("删除")
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.delete_relationship(relationship_id.clone(), window, cx)
                        },
                    ))
                })
                .into_any_element()
        })
        .collect::<Vec<_>>();
    let boundary_rows = boundaries
        .iter()
        .map(|boundary| {
            let boundary = boundary.clone();
            let edit_boundary = boundary.clone();
            let selected = view.active_boundary_id.as_deref() == Some(boundary.id.as_str());
            let label = format!("{} · {}", topic_title(&boundary.owner_id), boundary.range);
            h_flex()
                .w_full()
                .gap_1()
                .items_center()
                .rounded_sm()
                .px_1()
                .when(selected, |this| this.bg(cx.theme().warning.opacity(0.12)))
                .child(
                    Button::new(SharedString::from(format!("boundary-edit-{}", boundary.id)))
                        .ghost()
                        .compact()
                        .selected(selected)
                        .label("编辑")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.activate_boundary(edit_boundary.clone(), window, cx)
                        })),
                )
                .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
                .child({
                    let boundary_id = boundary.id.clone();
                    let debug_id = boundary.id.clone();
                    Button::new(SharedString::from(format!(
                        "boundary-delete-{}",
                        boundary.id
                    )))
                    .ghost()
                    .compact()
                    .debug_selector(move || {
                        if selected {
                            "boundary-delete-active".to_string()
                        } else {
                            format!("boundary-delete-{debug_id}")
                        }
                    })
                    .label("删除")
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            this.delete_boundary(boundary_id.clone(), window, cx)
                        },
                    ))
                })
                .into_any_element()
        })
        .collect::<Vec<_>>();
    let summary_rows = summaries
        .iter()
        .map(|summary| {
            let summary = summary.clone();
            let edit_summary = summary.clone();
            let selected = view.active_summary_id.as_deref() == Some(summary.id.as_str());
            let label = format!(
                "{} · {} · {}",
                summary.title,
                topic_title(&summary.owner_id),
                summary.range
            );
            h_flex()
                .w_full()
                .gap_1()
                .items_center()
                .rounded_sm()
                .px_1()
                .when(selected, |this| this.bg(cx.theme().primary.opacity(0.12)))
                .child(
                    Button::new(SharedString::from(format!("summary-edit-{}", summary.id)))
                        .ghost()
                        .compact()
                        .selected(selected)
                        .label("编辑")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.activate_summary(edit_summary.clone(), window, cx)
                        })),
                )
                .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
                .child({
                    let summary_id = summary.id.clone();
                    let debug_id = summary.id.clone();
                    Button::new(SharedString::from(format!("summary-delete-{}", summary.id)))
                        .ghost()
                        .compact()
                        .debug_selector(move || {
                            if selected {
                                "summary-delete-active".to_string()
                            } else {
                                format!("summary-delete-{debug_id}")
                            }
                        })
                        .label("删除")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.delete_summary(summary_id.clone(), window, cx)
                        }))
                })
                .into_any_element()
        })
        .collect::<Vec<_>>();

    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Ctrl/Cmd 点击切换同级多选，Shift 点击连选；主选主题用于编辑与导航。"),
        )
        .child(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&view.relationship_end1_input)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&view.relationship_end2_input)),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("relationship-add")
                                .small()
                                .outline()
                                .debug_selector(|| "relationship-add".to_string())
                                .label("添加关系")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.add_relationship_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("relationship-update")
                                .small()
                                .outline()
                                .debug_selector(|| "relationship-update".to_string())
                                .disabled(view.active_relationship_id.is_none())
                                .label("更新端点")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.update_relationship(window, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{} 条", relationships.len())),
                        ),
                )
                .children(relationship_rows),
        )
        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
        .child(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().flex_1().child(Input::new(&view.boundary_owner_input)))
                        .child(
                            div()
                                .w(px(96.))
                                .child(Input::new(&view.boundary_range_input)),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("boundary-add")
                                .small()
                                .outline()
                                .label("添加外框")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.add_boundary_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("boundary-update")
                                .small()
                                .outline()
                                .debug_selector(|| "boundary-update".to_string())
                                .disabled(view.active_boundary_id.is_none())
                                .label("更新范围")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.update_boundary(window, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("{} 个", boundaries.len())),
                        ),
                )
                .children(boundary_rows),
        )
        .child(div().h(px(1.)).w_full().bg(cx.theme().border))
        .child(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().flex_1().child(Input::new(&view.summary_owner_input)))
                        .child(
                            div()
                                .w(px(96.))
                                .child(Input::new(&view.summary_range_input)),
                        ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().flex_1().child(Input::new(&view.summary_title_input)))
                        .child(
                            Button::new("summary-add")
                                .small()
                                .outline()
                                .label("添加概要")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.add_summary_from_inputs(window, cx);
                                })),
                        )
                        .child(
                            Button::new("summary-update")
                                .small()
                                .outline()
                                .debug_selector(|| "summary-update".to_string())
                                .disabled(view.active_summary_id.is_none())
                                .label("更新")
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.update_summary(window, cx);
                                })),
                        ),
                )
                .children(summary_rows),
        )
        .into_any_element()
}

fn generic_marker_controls(
    view: &mut MindmapWindow,
    cx: &mut Context<MindmapWindow>,
) -> AnyElement {
    let markers = view.markers.markers.clone();
    let has = |id: &str| markers.iter().any(|marker| marker.marker_id == id);
    let choices = [
        ("flag-red", "⚑"),
        ("star-yellow", "★"),
        ("tag-purple", "#"),
        ("symbol-wrong", "阻滞"),
        ("symbol-attention", "风险"),
        ("symbol-pause", "等待"),
    ];
    h_flex()
        .flex_wrap()
        .gap_1()
        .children(choices.into_iter().map(|(id, label)| {
            let present = has(id);
            let id = id.to_string();
            Button::new(SharedString::from(format!("marker-{label}")))
                .small()
                .outline()
                .selected(present)
                .label(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if present {
                        this.remove_marker(&id, cx);
                    } else {
                        this.add_marker(&id, cx);
                    }
                }))
        }))
        .into_any_element()
}

fn date_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(div().text_xs().text_color(rgb(0x8F9BA8)).child("格式"))
                .child(
                    Button::new("date-style")
                        .small()
                        .outline()
                        .label(date_style_label(view.date.style))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.date.style = next_date_style(this.date.style);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("date-target")
                        .small()
                        .outline()
                        .label(if matches!(view.date.target, MindmapDateTargetDto::Title) {
                            "标题"
                        } else {
                            "备注"
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.date.target = match this.date.target {
                                MindmapDateTargetDto::Title => MindmapDateTargetDto::Note,
                                MindmapDateTargetDto::Note => MindmapDateTargetDto::Title,
                            };
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("date-kind")
                        .small()
                        .outline()
                        .selected(matches!(view.date.kind, MindmapDateKindDto::Due))
                        .label(match view.date.kind {
                            MindmapDateKindDto::Date => "普通日期",
                            MindmapDateKindDto::Due => "截止文本",
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.date.kind = match this.date.kind {
                                MindmapDateKindDto::Date => MindmapDateKindDto::Due,
                                MindmapDateKindDto::Due => MindmapDateKindDto::Date,
                            };
                            cx.notify();
                        })),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(Input::new(&view.date_input).aria_label("日期 YYYY-MM-DD"))
                .child(Input::new(&view.time_input).aria_label("时间 HH:MM:SS")),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(
                    Button::new("date-minus-day")
                        .small()
                        .ghost()
                        .label("−1天")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.shift_date(-1, window, cx)
                        })),
                )
                .child(
                    Button::new("date-today")
                        .small()
                        .ghost()
                        .label("今天")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.shift_date(0, window, cx)
                        })),
                )
                .child(
                    Button::new("date-plus-day")
                        .small()
                        .ghost()
                        .label("+1天")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.shift_date(1, window, cx)
                        })),
                )
                .child(
                    Button::new("date-precision")
                        .small()
                        .outline()
                        .label(date_precision_label(view.date.precision))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.date.precision = next_date_precision(this.date.precision);
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("date-placement")
                        .small()
                        .outline()
                        .label(
                            if matches!(view.date.placement, MindmapDatePlacementDto::Start) {
                                "插入开头"
                            } else {
                                "插入结尾"
                            },
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.date.placement = match this.date.placement {
                                MindmapDatePlacementDto::Start => MindmapDatePlacementDto::End,
                                MindmapDatePlacementDto::End => MindmapDatePlacementDto::Start,
                            };
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("insert-date")
                        .small()
                        .outline()
                        .label("插入")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.insert_date(cx))),
                ),
        )
        .when(matches!(view.date.kind, MindmapDateKindDto::Due), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child("“截止”当前写为可编辑文本前缀，不冒充 XMind 结构化 deadline。"),
            )
        })
        .into_any_element()
}

fn font_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let font = view
        .style_draft
        .font_family
        .clone()
        .unwrap_or_else(|| "Segoe UI".to_string());
    let size = view.style_draft.font_size.unwrap_or(13.0);
    let system_fonts = view.system_fonts.clone();
    let missing_font = missing_font_family(view.style_draft.font_family.as_deref(), &system_fonts);
    let font_for_picker = system_fonts.clone();
    let line_height = measurement_number(view.style_draft.line_height.as_deref()).unwrap_or(1.25);
    let letter_spacing =
        measurement_number(view.style_draft.letter_spacing.as_deref()).unwrap_or(0.0);
    let alignment = view
        .style_draft
        .alignment
        .clone()
        .unwrap_or_else(|| "center".to_string());
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    Button::new("font-family")
                        .small()
                        .outline()
                        .label(format!("{font}（系统）"))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let fonts = font_for_picker.clone();
                            this.mutate_style(
                                |style| {
                                    style.font_family = Some(next_system_font(
                                        style.font_family.as_deref(),
                                        &fonts,
                                    ));
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("font-minus")
                        .small()
                        .ghost()
                        .label("A−")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.font_size = Some(
                                        (style.font_size.unwrap_or(13.0) - 1.0).clamp(8.0, 48.0),
                                    );
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("font-size")
                        .small()
                        .ghost()
                        .label(format!("{size:.0}")),
                )
                .child(
                    Button::new("font-plus")
                        .small()
                        .ghost()
                        .label("A+")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.font_size = Some(
                                        (style.font_size.unwrap_or(13.0) + 1.0).clamp(8.0, 48.0),
                                    );
                                },
                                cx,
                            );
                        })),
                ),
        )
        .when_some(missing_font, |this, missing| {
            this.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(format!(
                        "字体缺失：{missing}；当前显示回退到系统字体，保存仍保留原字体族"
                    )),
            )
        })
        .child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new("font-bold")
                        .small()
                        .outline()
                        .selected(view.style_draft.font_weight.as_deref() == Some("bold"))
                        .label("B")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.font_weight =
                                        Some(if style.font_weight.as_deref() == Some("bold") {
                                            "normal".to_string()
                                        } else {
                                            "bold".to_string()
                                        });
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("font-italic")
                        .small()
                        .outline()
                        .selected(view.style_draft.italic.unwrap_or(false))
                        .label("I")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.italic = Some(!style.italic.unwrap_or(false));
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("font-underline")
                        .small()
                        .outline()
                        .selected(view.style_draft.underline.unwrap_or(false))
                        .label("U")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.underline = Some(!style.underline.unwrap_or(false));
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("font-strike")
                        .small()
                        .outline()
                        .selected(view.style_draft.strike.unwrap_or(false))
                        .label("S")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.strike = Some(!style.strike.unwrap_or(false));
                                },
                                cx,
                            );
                        })),
                ),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(
                    Button::new("text-alignment")
                        .small()
                        .outline()
                        .label(format!("对齐：{}", alignment_label(&alignment)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    style.alignment =
                                        Some(next_alignment(style.alignment.as_deref()))
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("line-height-minus")
                        .small()
                        .ghost()
                        .label("行高−")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    let value = measurement_number(style.line_height.as_deref())
                                        .unwrap_or(1.25);
                                    style.line_height =
                                        Some((value - 0.1).clamp(0.8, 2.5).to_string());
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family("monospace")
                        .child(format!("{line_height:.2}")),
                )
                .child(
                    Button::new("line-height-plus")
                        .small()
                        .ghost()
                        .label("行高+")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    let value = measurement_number(style.line_height.as_deref())
                                        .unwrap_or(1.25);
                                    style.line_height =
                                        Some((value + 0.1).clamp(0.8, 2.5).to_string());
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("letter-spacing-minus")
                        .small()
                        .ghost()
                        .label("字距−")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    let value = measurement_number(style.letter_spacing.as_deref())
                                        .unwrap_or(0.0);
                                    style.letter_spacing =
                                        Some(format!("{}pt", (value - 0.05).clamp(0.0, 2.0)));
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family("monospace")
                        .child(format!("{letter_spacing:.2}pt")),
                )
                .child(
                    Button::new("letter-spacing-plus")
                        .small()
                        .ghost()
                        .label("字距+")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.mutate_style(
                                |style| {
                                    let value = measurement_number(style.letter_spacing.as_deref())
                                        .unwrap_or(0.0);
                                    style.letter_spacing =
                                        Some(format!("{}pt", (value + 0.05).clamp(0.0, 2.0)));
                                },
                                cx,
                            );
                        })),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("行高/字距为 Kite UI 实验能力；XMind 27.1 静态资源未确认视觉支持。"),
        )
        .into_any_element()
}

fn color_controls(_view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    h_flex()
        .flex_wrap()
        .gap_1()
        .child(
            Button::new("text-color")
                .small()
                .outline()
                .label("文字色")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.text_color = Some(next_color(
                                style.text_color.as_deref(),
                                &["#E7ECF2", "#F8C471", "#7FB4FF", "#EF8A8A"],
                            ))
                        },
                        cx,
                    );
                })),
        )
        .child(
            Button::new("fill-color")
                .small()
                .outline()
                .label("填充")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.node_fill = Some(next_color(
                                style.node_fill.as_deref(),
                                &["#202328", "#2C3138", "#2D3B32", "#3B2D32"],
                            ))
                        },
                        cx,
                    );
                })),
        )
        .child(
            Button::new("border-color")
                .small()
                .outline()
                .label("边框色")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.border_color = Some(next_color(
                                style.border_color.as_deref(),
                                &["#4B535D", "#B85D28", "#5A8F73", "#7B6BB3"],
                            ))
                        },
                        cx,
                    );
                })),
        )
        .into_any_element()
}

fn node_controls(view: &mut MindmapWindow, cx: &mut Context<MindmapWindow>) -> AnyElement {
    let width = view.style_draft.border_width.unwrap_or(1.0);
    let radius = view.style_draft.corner_radius.unwrap_or(4);
    h_flex()
        .flex_wrap()
        .gap_1()
        .items_center()
        .child(div().text_xs().text_color(rgb(0x8F9BA8)).child("边框"))
        .child(
            Button::new("border-minus")
                .small()
                .ghost()
                .label("−")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.border_width =
                                Some((style.border_width.unwrap_or(1.0) - 1.0).max(0.0))
                        },
                        cx,
                    );
                })),
        )
        .child(
            div()
                .text_xs()
                .font_family("monospace")
                .child(format!("{width:.0}")),
        )
        .child(
            Button::new("border-plus")
                .small()
                .ghost()
                .label("+")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.border_width =
                                Some((style.border_width.unwrap_or(1.0) + 1.0).min(12.0))
                        },
                        cx,
                    );
                })),
        )
        .child(
            Button::new("border-pattern")
                .small()
                .outline()
                .label(border_pattern_label(
                    view.style_draft.border_pattern.as_deref(),
                ))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.border_pattern =
                                Some(next_border_pattern(style.border_pattern.as_deref()))
                        },
                        cx,
                    );
                })),
        )
        .child(div().text_xs().text_color(rgb(0x8F9BA8)).child("圆角"))
        .child(
            Button::new("node-corner-minus")
                .small()
                .ghost()
                .label("−")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.corner_radius =
                                Some(style.corner_radius.unwrap_or(4).saturating_sub(2))
                        },
                        cx,
                    );
                })),
        )
        .child(
            div()
                .text_xs()
                .font_family("monospace")
                .child(radius.to_string()),
        )
        .child(
            Button::new("node-corner-plus")
                .small()
                .ghost()
                .label("+")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.mutate_style(
                        |style| {
                            style.corner_radius =
                                Some((style.corner_radius.unwrap_or(4) + 2).min(64))
                        },
                        cx,
                    );
                })),
        )
        .into_any_element()
}

fn next_system_font(current: Option<&str>, fonts: &[String]) -> String {
    if fonts.is_empty() {
        return "Segoe UI".to_string();
    }
    let current = current
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .unwrap_or_default();
    let index = fonts
        .iter()
        .position(|font| font.eq_ignore_ascii_case(current))
        .map_or(0, |index| (index + 1) % fonts.len());
    fonts[index].clone()
}

fn next_color(current: Option<&str>, palette: &[&str]) -> String {
    let index = current
        .and_then(|value| {
            palette
                .iter()
                .position(|color| color.eq_ignore_ascii_case(value))
        })
        .unwrap_or(0);
    palette[(index + 1) % palette.len()].to_string()
}

fn next_date_style(style: MindmapDateStyleDto) -> MindmapDateStyleDto {
    match style {
        MindmapDateStyleDto::Iso => MindmapDateStyleDto::Chinese,
        MindmapDateStyleDto::Chinese => MindmapDateStyleDto::EnglishUs,
        MindmapDateStyleDto::EnglishUs => MindmapDateStyleDto::System,
        MindmapDateStyleDto::System => MindmapDateStyleDto::Iso,
    }
}

fn date_style_label(style: MindmapDateStyleDto) -> &'static str {
    match style {
        MindmapDateStyleDto::Iso => "ISO",
        MindmapDateStyleDto::Chinese => "中文",
        MindmapDateStyleDto::EnglishUs => "English US",
        MindmapDateStyleDto::System => "系统",
    }
}

fn next_date_precision(value: MindmapDatePrecisionDto) -> MindmapDatePrecisionDto {
    match value {
        MindmapDatePrecisionDto::DateOnly => MindmapDatePrecisionDto::Minutes,
        MindmapDatePrecisionDto::Minutes => MindmapDatePrecisionDto::Seconds,
        MindmapDatePrecisionDto::Seconds => MindmapDatePrecisionDto::DateOnly,
    }
}

fn date_precision_label(value: MindmapDatePrecisionDto) -> &'static str {
    match value {
        MindmapDatePrecisionDto::DateOnly => "仅日期",
        MindmapDatePrecisionDto::Minutes => "到分钟",
        MindmapDatePrecisionDto::Seconds => "到秒",
    }
}

fn todo_status_label(todo: &MindmapTodoDto) -> String {
    let legacy = match todo.status {
        MindmapTodoStatusDto::NotStarted => "待办 · 未开始".to_string(),
        MindmapTodoStatusDto::InProgress => format!(
            "待办 · 进行中 {}%",
            todo.progress_eighths.unwrap_or(0) * 100 / 8
        ),
        MindmapTodoStatusDto::Paused => "待办 · 已暂停（marker）".to_string(),
        MindmapTodoStatusDto::Done => "待办 · 已完成".to_string(),
    };
    let mut parts = vec![legacy];
    if let Some(status) = todo.todo_status.as_deref() {
        let progress = todo
            .todo_progress
            .map(|value| format!(" {:.0}%", value.clamp(0.0, 1.0) * 100.0))
            .unwrap_or_default();
        parts.push(format!("27.1 todoStatus={status}{progress}"));
    }
    if let Some(presentation) = todo.task_presentation.as_deref() {
        parts.push(format!("taskPresentation={presentation}"));
    }
    parts.join(" · ")
}

fn text_align_for(alignment: Option<&str>) -> TextAlign {
    match alignment.unwrap_or("center") {
        "left" => TextAlign::Left,
        "right" => TextAlign::Right,
        _ => TextAlign::Center,
    }
}

fn alignment_label(alignment: &str) -> &'static str {
    match alignment {
        "inherited" => "继承",
        "left" => "左",
        "right" => "右",
        "justify" => "两端",
        _ => "居中",
    }
}

fn next_alignment(current: Option<&str>) -> String {
    match current.unwrap_or("center") {
        "inherited" => "left",
        "left" => "center",
        "center" => "right",
        "right" => "justify",
        _ => "left",
    }
    .to_string()
}

fn is_bold_weight(weight: Option<&str>) -> bool {
    match weight.unwrap_or_default() {
        "bold" | "bolder" | "semibold" => true,
        value => value.parse::<u16>().is_ok_and(|weight| weight >= 600),
    }
}

fn next_graph_width(current: &str) -> String {
    const WIDTHS: &[&str] = &["1pt", "2pt", "3pt", "4pt", "6pt"];
    let index = WIDTHS
        .iter()
        .position(|width| width.eq_ignore_ascii_case(current))
        .unwrap_or(1);
    WIDTHS[(index + 1) % WIDTHS.len()].to_string()
}

fn next_graph_pattern(current: &str) -> String {
    match current {
        "solid" => "dash",
        "dash" => "dot",
        "dot" => "dash-dot",
        _ => "solid",
    }
    .to_string()
}

fn next_border_pattern(current: Option<&str>) -> String {
    match current.unwrap_or("solid") {
        "solid" => "dash",
        "dash" => "dot",
        "dot" => "none",
        _ => "solid",
    }
    .to_string()
}

fn json_value_patch(path: &[&str], value: Value) -> MindmapObjectFieldPatchDto {
    MindmapObjectFieldPatchDto {
        path: path.iter().map(|segment| (*segment).to_owned()).collect(),
        value: MindmapFieldValueDto::Set {
            value_json: value.to_string(),
        },
    }
}

fn json_string_patch(path: &[&str], value: &str) -> MindmapObjectFieldPatchDto {
    json_value_patch(path, Value::String(value.to_owned()))
}

fn border_pattern_label(pattern: Option<&str>) -> &'static str {
    match pattern.unwrap_or("solid") {
        "dash" => "虚线",
        "dot" => "点线",
        "dash-dot" => "点划线",
        "none" => "无边框",
        _ => "实线",
    }
}

fn connector_dash_array(pattern: &str, width: f32) -> Option<Vec<Pixels>> {
    let unit = width.max(1.0);
    match pattern {
        "dash" => Some(vec![px(unit * 3.0), px(unit * 2.0)]),
        "dot" => Some(vec![px((unit * 0.5).max(1.0)), px(unit * 2.0)]),
        "dash-dot" => Some(vec![
            px(unit * 4.0),
            px(unit * 2.0),
            px((unit * 0.5).max(1.0)),
            px(unit * 2.0),
        ]),
        _ => None,
    }
}

fn validate_layout_projection(
    tree: &MindmapTree,
    layout: &MindmapLayout,
    collapsed: &BTreeSet<String>,
) -> Result<(), String> {
    if !layout.width.is_finite()
        || !layout.height.is_finite()
        || !layout.min_x.is_finite()
        || !layout.min_y.is_finite()
        || !layout.max_x.is_finite()
        || !layout.max_y.is_finite()
    {
        return Err("Core scene 布局边界不是有限数值".to_string());
    }

    let visible = tree.visible_topics(collapsed);
    let expected = visible
        .iter()
        .map(|topic| topic.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let mut actual = std::collections::HashSet::with_capacity(layout.nodes.len());
    for node in &layout.nodes {
        if !actual.insert(node.id.as_str()) {
            return Err(format!("Core scene 包含重复主题节点：{}", node.id));
        }
        if !expected.contains(node.id.as_str()) {
            return Err(format!("Core scene 包含不可见主题节点：{}", node.id));
        }
    }
    if let Some(missing) = expected.difference(&actual).next() {
        return Err(format!("Core scene 缺少可见主题节点：{missing}"));
    }
    let mut incoming = std::collections::HashMap::with_capacity(layout.edges.len());
    for edge in &layout.edges {
        if !actual.contains(edge.parent_id.as_str()) || !actual.contains(edge.child_id.as_str()) {
            return Err(format!(
                "Core scene 连线引用了不可见节点：{} -> {}",
                edge.parent_id, edge.child_id
            ));
        }
        *incoming.entry(edge.child_id.as_str()).or_insert(0usize) += 1;
    }
    for topic in visible {
        if topic.parent_id.is_none() || topic.detached {
            continue;
        }
        let count = incoming.get(topic.id.as_str()).copied().unwrap_or_default();
        if count != 1 {
            return Err(format!(
                "可见主题 {} 必须有且仅有一条父连线，实际为 {}",
                topic.id, count
            ));
        }
    }
    Ok(())
}

fn new_ui_topic_id() -> String {
    new_topic_id()
}

fn legacy_edit_as_sheet_edit(edit: MindmapEditDto) -> Result<MindmapSheetEditDto, String> {
    Ok(match edit {
        MindmapEditDto::Rename { topic_id, title } => {
            MindmapSheetEditDto::Rename { topic_id, title }
        }
        MindmapEditDto::AddChild { parent_id, title } => MindmapSheetEditDto::AddChild {
            parent_id,
            topic_id: new_topic_id(),
            title,
        },
        MindmapEditDto::AddSibling { topic_id, title } => {
            MindmapSheetEditDto::AddSibling { topic_id, title }
        }
        MindmapEditDto::InsertSiblingBefore { topic_id, title } => {
            MindmapSheetEditDto::InsertSiblingBefore { topic_id, title }
        }
        MindmapEditDto::NewParent { topic_id, title } => {
            MindmapSheetEditDto::NewParent { topic_id, title }
        }
        MindmapEditDto::MoveUp { topic_id } => MindmapSheetEditDto::MoveUp { topic_id },
        MindmapEditDto::MoveDown { topic_id } => MindmapSheetEditDto::MoveDown { topic_id },
        MindmapEditDto::Paste {
            parent_id,
            topic_json,
        } => MindmapSheetEditDto::Paste {
            parent_id,
            topic_json,
        },
        MindmapEditDto::Delete { topic_id } => MindmapSheetEditDto::Delete { topic_id },
    })
}

fn default_topic_style_dto() -> MindmapTopicStyleDto {
    MindmapTopicStyleDto::default()
}
fn canvas_chrome_insets(zen_mode: bool, show_inspector: bool) -> (f32, f32, f32) {
    if zen_mode {
        return (0.0, 0.0, 0.0);
    }
    (286.0, if show_inspector { 310.0 } else { 0.0 }, 112.0)
}

fn reveal_pan_delta(
    canvas_width: f32,
    canvas_height: f32,
    layout: &MindmapLayout,
    pan_x: f32,
    pan_y: f32,
    node: &MindmapNodeLayout,
) -> (f32, f32) {
    const MARGIN: f32 = 36.0;
    let origin_x = (canvas_width - layout.width) / 2.0 - layout.min_x + pan_x;
    let origin_y = (canvas_height - layout.height) / 2.0 - layout.min_y + pan_y;
    let left = origin_x + node.center_x - node.width / 2.0;
    let right = origin_x + node.center_x + node.width / 2.0;
    let top = origin_y + node.center_y - node.height / 2.0;
    let bottom = origin_y + node.center_y + node.height / 2.0;

    let delta_x = if node.width + MARGIN * 2.0 > canvas_width {
        canvas_width / 2.0 - (left + right) / 2.0
    } else if left < MARGIN {
        MARGIN - left
    } else if right > canvas_width - MARGIN {
        canvas_width - MARGIN - right
    } else {
        0.0
    };
    let delta_y = if node.height + MARGIN * 2.0 > canvas_height {
        canvas_height / 2.0 - (top + bottom) / 2.0
    } else if top < MARGIN {
        MARGIN - top
    } else if bottom > canvas_height - MARGIN {
        canvas_height - MARGIN - bottom
    } else {
        0.0
    };
    (delta_x, delta_y)
}

fn write_save_as_bytes(path: &Path, bytes: &[u8], overwrite_confirmed: bool) -> Result<(), String> {
    let write = |file: &mut fs::File| -> std::io::Result<()> { file.write_all(bytes) };
    if overwrite_confirmed {
        AtomicFile::new(path, AllowOverwrite)
            .write(write)
            .map_err(|error| format!("写入另存为目标失败：{error}"))
    } else {
        AtomicFile::new(path, DisallowOverwrite)
            .write(write)
            .map_err(|error| format!("目标文件已存在或无法安全写入：{error}"))
    }
}

fn same_file_path(first: &Path, second: &Path) -> std::io::Result<bool> {
    paths_refer_to_same_file(first, second)
}

pub(crate) fn ensure_xmind_extension(path: PathBuf) -> PathBuf {
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xmind"))
    {
        return path;
    }
    let mut candidate = path;
    candidate.set_extension("xmind");
    candidate
}

pub(crate) fn create_new_mindmap_file(destination: PathBuf) -> Result<PathBuf, String> {
    let destination = ensure_xmind_extension(destination);
    if destination.exists() {
        return Err(format!("目标文件已存在：{}", destination.display()));
    }
    let starter = attachment_temp_directory().with_extension("md");
    fs::write(&starter, "# 未命名主题\n\n从这里开始整理你的想法。\n")
        .map_err(|error| format!("无法创建临时 Mindmap 起始文档：{error}"))?;
    let result = (|| {
        let preview = capability::mindmap_import_preview(&starter, Default::default())
            .map_err(|error| error.to_string())?;
        capability::mindmap_import_convert(
            &starter,
            &preview.source_sha256,
            &destination,
            false,
            Default::default(),
        )
        .map_err(|error| error.to_string())?;
        Ok::<(), String>(())
    })();
    let _ = fs::remove_file(&starter);
    result
        .map(|()| destination)
        .map_err(|error| format!("无法新建 Mindmap：{error}"))
}

fn attachment_temp_directory() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(
        "kite-mindmap-attachment-{}-{nanos}",
        std::process::id()
    ))
}
fn window_title_for_path(path: &Path) -> String {
    path.file_name()
        .map(|name| format!("Kite Mindmap · {}", name.to_string_lossy()))
        .unwrap_or_else(|| "Kite Mindmap".to_string())
}

#[cfg(test)]
mod save_as_and_viewport_tests {
    use super::*;

    fn temporary_directory(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let directory = std::env::temp_dir().join(format!(
            "kite-mindmap-save-as-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).expect("create temp directory");
        directory
    }

    #[test]
    fn xmind_extension_is_normalized_before_overwrite_checks() {
        assert_eq!(
            ensure_xmind_extension(PathBuf::from("report.txt")),
            PathBuf::from("report.xmind")
        );
        assert_eq!(
            ensure_xmind_extension(PathBuf::from("report.XMIND")),
            PathBuf::from("report.XMIND")
        );
    }

    #[test]
    fn xmind_path_detection_is_case_insensitive() {
        assert!(is_xmind_path(Path::new("map.xmind")));
        assert!(is_xmind_path(Path::new("MAP.XMIND")));
        assert!(!is_xmind_path(Path::new("map.md")));
    }

    #[test]
    fn save_as_writer_refuses_an_existing_target_without_confirmation() {
        let directory = temporary_directory("overwrite");
        let path = directory.join("report.xmind");
        fs::write(&path, b"original").expect("seed target");

        let error = write_save_as_bytes(&path, b"unconfirmed", false)
            .expect_err("existing target must require confirmation");
        assert!(error.contains("已存在") || error.contains("存在"));
        assert_eq!(fs::read(&path).unwrap(), b"original");

        write_save_as_bytes(&path, b"confirmed", true).expect("confirmed overwrite");
        assert_eq!(fs::read(&path).unwrap(), b"confirmed");
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn overview_zoom_and_dense_canvas_thresholds_are_contractual() {
        assert_eq!(MINDMAP_MIN_ZOOM, 0.05);
        assert_eq!(clamp_mindmap_zoom(0.01, 2.5), 0.05);
        assert_eq!(clamp_mindmap_zoom(3.0, 2.5), 2.5);
        assert!(should_use_dense_canvas(MINDMAP_DENSE_CANVAS_ZOOM, 0));
        assert!(!should_use_dense_canvas(
            MINDMAP_DENSE_CANVAS_ZOOM + 0.001,
            MINDMAP_DENSE_CANVAS_NODES
        ));
        assert!(should_use_dense_canvas(1.0, MINDMAP_DENSE_CANVAS_NODES + 1));
    }

    #[test]
    fn dense_overview_paints_each_node_with_one_path_layer() {
        assert_eq!(
            dense_node_paint_layer(false),
            DenseNodePaintLayer::Fill,
            "unselected overview nodes must not add a second stroke pass"
        );
        assert_eq!(
            dense_node_paint_layer(true),
            DenseNodePaintLayer::Selection,
            "selection emphasis is emitted as a separate quad only for selected nodes"
        );
    }

    #[test]
    fn extreme_overview_keeps_nodes_but_omits_edge_stroke() {
        assert!(should_use_dense_canvas(MINDMAP_MIN_ZOOM, 500));
        assert!(use_clustered_dense_markers(MINDMAP_MIN_ZOOM));
        assert!(use_clustered_dense_markers(MINDMAP_EXTREME_OVERVIEW_ZOOM));
        assert!(!use_clustered_dense_markers(
            MINDMAP_EXTREME_OVERVIEW_ZOOM + 0.001
        ));
        assert!(!should_paint_dense_edges(MINDMAP_MIN_ZOOM));
        assert!(!should_paint_dense_edges(MINDMAP_EXTREME_OVERVIEW_ZOOM));
        assert!(should_paint_dense_edges(
            MINDMAP_EXTREME_OVERVIEW_ZOOM + 0.001
        ));
    }

    #[test]
    fn dense_marker_clustering_reduces_primitives_without_reducing_topics() {
        let node = |left: f32, top: f32, selected: bool| DenseNodeRender {
            left,
            top,
            width: 1.0,
            height: 1.0,
            selected,
        };
        let nodes = vec![
            node(0.1, 0.1, false),
            node(1.0, 0.2, false),
            node(1.9, 0.3, false),
            node(100.1, 100.1, false),
            node(101.0, 100.2, false),
            node(200.1, 200.1, false),
            node(0.2, 0.2, true),
        ];
        let plan = plan_dense_markers(&nodes);
        assert_eq!(plan.node_count, nodes.len());
        assert_eq!(plan.cells.len(), 3);
        assert_eq!(plan.selected, vec![6]);
        assert_eq!(plan.marker_component_count(), 4);
        assert_eq!(
            plan.scene_primitive_count(),
            2,
            "all clustered cells must share one fill path; only selected nodes add quads"
        );
        assert!(plan.marker_component_count() < plan.node_count);
    }

    #[test]
    fn dense_overview_clips_edges_to_canvas_bounds() {
        assert_eq!(
            clip_segment_to_bounds(-100.0, 50.0, 200.0, 50.0, 0.0, 0.0, 100.0, 100.0),
            Some((0.0, 50.0, 100.0, 50.0))
        );
        assert_eq!(
            clip_segment_to_bounds(-100.0, -100.0, 200.0, 200.0, 0.0, 0.0, 100.0, 100.0),
            Some((0.0, 0.0, 100.0, 100.0))
        );
        assert_eq!(
            clip_segment_to_bounds(0.0, -100.0, 0.0, -1.0, 0.0, 0.0, 100.0, 100.0),
            None
        );
    }

    #[test]
    fn zen_mode_culling_uses_only_visible_chrome() {
        assert_eq!(canvas_chrome_insets(false, true), (286.0, 310.0, 112.0));
        assert_eq!(canvas_chrome_insets(false, false), (286.0, 0.0, 112.0));
        assert_eq!(canvas_chrome_insets(true, true), (0.0, 0.0, 0.0));
        assert_eq!(canvas_chrome_insets(true, false), (0.0, 0.0, 0.0));
    }

    #[test]
    fn keyboard_reveal_delta_brings_an_offscreen_node_into_view() {
        let layout = MindmapLayout {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 800.0,
            max_y: 600.0,
            width: 800.0,
            height: 600.0,
            ..MindmapLayout::default()
        };
        let node = MindmapNodeLayout {
            id: "offscreen".to_string(),
            center_x: 2000.0,
            center_y: 300.0,
            width: 100.0,
            height: 40.0,
            ..MindmapNodeLayout::default()
        };
        let (delta_x, delta_y) = reveal_pan_delta(800.0, 600.0, &layout, 0.0, 0.0, &node);
        assert!(delta_x < 0.0);
        assert_eq!(delta_y, 0.0);
        let screen_right = 2000.0 + 50.0 + delta_x;
        assert!(screen_right <= 800.0 - 36.0 + 0.01);
    }
}

pub(crate) fn is_xmind_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xmind"))
}

#[cfg(all(test, target_os = "windows"))]
mod keyboard_tests {
    use super::*;
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{Entity, TestAppContext, VisualTestContext};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    struct FixtureCopy {
        directory: PathBuf,
        path: PathBuf,
    }

    impl FixtureCopy {
        fn new(label: &str) -> Self {
            Self::from_fixture(label, "kite-rust-gpui-capability.xmind")
        }

        fn from_fixture(label: &str, fixture_name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default();
            let directory = std::env::temp_dir().join(format!(
                "kite-mindmap-296-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).expect("create fixture directory");
            let path = directory.join("keyboard.xmind");
            fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/mindmap")
                    .join(fixture_name),
                &path,
            )
            .expect("copy Mindmap fixture");
            Self { directory, path }
        }

        fn from_content(label: &str, content: serde_json::Value) -> Self {
            Self::from_content_with_entries(label, content, &[])
        }

        fn from_content_with_entries(
            label: &str,
            content: serde_json::Value,
            entries: &[(&str, Vec<u8>)],
        ) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default();
            let directory = std::env::temp_dir().join(format!(
                "kite-mindmap-301-{label}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).expect("create fixture directory");
            let path = directory.join("content.xmind");
            let file = fs::File::create(&path).expect("create xmind fixture");
            let mut archive = ZipWriter::new(file);
            archive
                .start_file("content.json", SimpleFileOptions::default())
                .expect("start content.json");
            archive
                .write_all(
                    serde_json::to_vec(&content)
                        .expect("serialize fixture content")
                        .as_slice(),
                )
                .expect("write fixture content");
            for (name, bytes) in entries {
                archive
                    .start_file(*name, SimpleFileOptions::default())
                    .expect("start resource entry");
                archive.write_all(bytes).expect("write resource entry");
            }
            archive.finish().expect("finish xmind fixture");
            Self { directory, path }
        }
    }

    impl Drop for FixtureCopy {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn open_fixture<'a>(
        cx: &'a mut TestAppContext,
        fixture: &FixtureCopy,
    ) -> (Entity<MindmapWindow>, &'a mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            crate::app::KiteApp::bind_keys(cx);
        });
        let path = fixture.path.clone();
        let (view, cx) =
            cx.add_window_view(move |window, cx| MindmapWindow::new(path.clone(), window, cx));
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        (view, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    fn selected_id(cx: &VisualTestContext, view: &Entity<MindmapWindow>) -> Option<String> {
        view.read_with(cx, |view, _| {
            view.selection.primary().map(ToOwned::to_owned)
        })
    }

    fn focus_is(cx: &mut VisualTestContext, handle: &FocusHandle) -> bool {
        cx.update(|window, _| handle.is_focused(window))
    }

    fn detached_content() -> serde_json::Value {
        serde_json::json!([
            {
                "id": "sheet-main",
                "title": "Main",
                "rootTopic": {
                    "id": "root",
                    "title": "Root",
                    "structureClass": "org.xmind.ui.logic.right",
                    "style": {
                        "properties": {
                            "line-class": "org.xmind.branchConnection.curve"
                        }
                    },
                    "children": {
                        "attached": [{"id": "attached", "title": "Attached"}],
                        "detached": [{
                            "id": "detached-root",
                            "title": "Detached Root",
                            "children": {
                                "attached": [{"id": "detached-child", "title": "Detached Child"}]
                            }
                        }]
                    }
                }
            },
            {
                "id": "sheet-other",
                "title": "Other",
                "rootTopic": {"id": "other-root", "title": "Other Root"}
            }
        ])
    }

    fn rich_content_with_advanced() -> String {
        let mut content = detached_content();
        let root = &mut content[0]["rootTopic"];
        root["structureClass"] = serde_json::json!("org.xmind.ui.org-chart.down");
        root["style"] = serde_json::json!({
            "properties": {
                "fo:font-weight": "bold",
                "fo:color": "#112233",
                "fill-color": "#AABBCC",
                "line-class": "org.xmind.branchConnection.elbow",
                "line-width": "3pt",
                "line-color": "#445566",
                "line-pattern": "dash"
            }
        });
        root["markers"] = serde_json::json!([
            {"markerId": "priority-1"},
            {"markerId": "task-done"}
        ]);
        root["todoStatus"] = serde_json::json!("done");
        root["todoProgress"] = serde_json::json!(1.0);
        root["taskPresentation"] = serde_json::json!("todo-checkbox");
        root["title"] = serde_json::json!("Root 2026-12-02");

        let with_relationship = capability::test_apply_mindmap_sheet_edit_content(
            serde_json::to_string(&content).unwrap(),
            0,
            MindmapSheetEditDto::Relationship {
                edit: MindmapRelationshipEditDto::Add {
                    relationship_id: "rel-rich".to_string(),
                    end1_topic_id: "root".to_string(),
                    end2_topic_id: "attached".to_string(),
                    fields: Vec::new(),
                },
            },
        )
        .expect("add relationship");
        let with_boundary = capability::test_apply_mindmap_sheet_edit_content(
            with_relationship,
            0,
            MindmapSheetEditDto::Boundary {
                edit: MindmapBoundaryEditDto::Add {
                    owner_topic_id: "root".to_string(),
                    boundary_id: "boundary-rich".to_string(),
                    range: "(0,0)".to_string(),
                    fields: Vec::new(),
                },
            },
        )
        .expect("add boundary");
        capability::test_apply_mindmap_sheet_edit_content(
            with_boundary,
            0,
            MindmapSheetEditDto::Summary {
                edit: MindmapSummaryEditDto::Add {
                    owner_topic_id: "root".to_string(),
                    summary_id: "summary-rich".to_string(),
                    topic_id: "summary-topic-rich".to_string(),
                    range: "(0,0)".to_string(),
                    title: "Rich Summary".to_string(),
                    summary_fields: Vec::new(),
                    topic_fields: Vec::new(),
                },
            },
        )
        .expect("add summary")
    }

    fn content_editor_content() -> serde_json::Value {
        serde_json::json!([{
            "id": "sheet-content",
            "title": "Content",
            "rootTopic": {
                "id": "root",
                "title": "Root",
                "children": {"attached": [{
                    "id": "content-topic",
                    "title": "Content Topic",
                    "style": {"properties": {"fill-color": "#ABCDEF", "fo:color": "#112233"}}
                }, {
                    "id": "style-target",
                    "title": "Style Target"
                }]}
            }
        }])
    }
    fn multi_sheet_content_editor_content() -> serde_json::Value {
        serde_json::json!([
            {
                "id": "sheet-one",
                "title": "One",
                "rootTopic": {
                    "id": "root-one",
                    "title": "Root One",
                    "notes": {"plain": {"content": "sheet one note"}}
                }
            },
            {
                "id": "sheet-two",
                "title": "Two",
                "rootTopic": {
                    "id": "root-two",
                    "title": "Root Two",
                    "notes": {"plain": {"content": "sheet two note"}}
                }
            }
        ])
    }

    fn snapshot_for_topic(view: &MindmapWindow, topic_id: &str) -> MindmapContentSnapshot {
        MindmapContentSnapshot::from_content_json(
            &view.document.content_json,
            view.sheet_index,
            topic_id,
        )
        .expect("content snapshot")
    }
    fn advanced_interaction_content() -> serde_json::Value {
        serde_json::json!([
            {
                "id": "sheet-main",
                "title": "Main",
                "relationships": [],
                "rootTopic": {
                    "id": "root",
                    "title": "Root",
                    "children": {
                        "attached": [
                            {"id": "a", "title": "A"},
                            {"id": "b", "title": "B"},
                            {"id": "c", "title": "C"},
                            {"id": "d", "title": "D"}
                        ]
                    }
                }
            },
            {
                "id": "sheet-other",
                "title": "Other",
                "rootTopic": {
                    "id": "root-other",
                    "title": "Other Root",
                    "children": {"attached": [{"id": "other-a", "title": "Other A"}]}
                }
            }
        ])
    }

    fn advanced_overlay_content() -> serde_json::Value {
        let content = serde_json::to_string(&advanced_interaction_content()).unwrap();
        let content = mindmap_ffi::apply_mindmap_sheet_edit_content(
            content,
            0,
            MindmapSheetEditDto::Relationship {
                edit: MindmapRelationshipEditDto::Add {
                    relationship_id: "rel-state".to_string(),
                    end1_topic_id: "a".to_string(),
                    end2_topic_id: "d".to_string(),
                    fields: Vec::new(),
                },
            },
        )
        .expect("add relationship overlay");
        let content = mindmap_ffi::apply_mindmap_sheet_edit_content(
            content,
            0,
            MindmapSheetEditDto::Boundary {
                edit: MindmapBoundaryEditDto::Add {
                    owner_topic_id: "root".to_string(),
                    boundary_id: "boundary-state".to_string(),
                    range: "(0,2)".to_string(),
                    fields: Vec::new(),
                },
            },
        )
        .expect("add boundary overlay");
        let content = mindmap_ffi::apply_mindmap_sheet_edit_content(
            content,
            0,
            MindmapSheetEditDto::Summary {
                edit: MindmapSummaryEditDto::Add {
                    owner_topic_id: "root".to_string(),
                    summary_id: "summary-state".to_string(),
                    topic_id: "summary-topic-state".to_string(),
                    range: "(0,2)".to_string(),
                    title: "State summary".to_string(),
                    summary_fields: Vec::new(),
                    topic_fields: Vec::new(),
                },
            },
        )
        .expect("add summary overlay");
        serde_json::from_str(&content).expect("parse advanced overlay fixture")
    }

    fn click_debug_selector(
        cx: &mut VisualTestContext,
        selector: &'static str,
        modifiers: Modifiers,
    ) {
        draw(cx);
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing debug selector {selector}"));
        cx.simulate_click(bounds.center(), modifiers);
        draw(cx);
        cx.run_until_parked();
    }

    fn value_contains_id(value: &serde_json::Value, id: &str) -> bool {
        match value {
            serde_json::Value::Object(object) => {
                object.get("id").and_then(serde_json::Value::as_str) == Some(id)
                    || object.values().any(|value| value_contains_id(value, id))
            }
            serde_json::Value::Array(values) => {
                values.iter().any(|value| value_contains_id(value, id))
            }
            _ => false,
        }
    }

    #[gpui_kit::test]
    fn advanced_object_canvas_workflow_is_multiselect_aware_and_atomic(cx: &mut TestAppContext) {
        let fixture =
            FixtureCopy::from_content("advanced-workflow", advanced_interaction_content());
        let (view, cx) = open_fixture(cx, &fixture);

        click_debug_selector(cx, "mindmap-node-a", Modifiers::default());
        click_debug_selector(
            cx,
            "mindmap-node-c",
            Modifiers {
                control: true,
                ..Default::default()
            },
        );

        view.read_with(cx, |view, cx| {
            assert_eq!(view.selection.ordered_ids(&view.tree), vec!["a", "c"]);
            assert_eq!(view.selection.primary(), Some("c"));
            assert_eq!(view.relationship_end1_input.read(cx).value().as_ref(), "c");
            assert_eq!(view.relationship_end2_input.read(cx).value().as_ref(), "a");
            assert_eq!(view.boundary_owner_input.read(cx).value().as_ref(), "root");
            assert_eq!(view.boundary_range_input.read(cx).value().as_ref(), "(0,2)");
        });

        let before_failed_edit = view.read_with(cx, |view, cx| {
            (
                view.document.content_json.clone(),
                view.dirty,
                view.undo_stack.len(),
                view.recovery_path.exists(),
                view.error.clone(),
            )
        });
        let invalid_end2 = view.read_with(cx, |view, _| view.relationship_end2_input.clone());
        cx.update(|window, cx| {
            invalid_end2.update(cx, |input, cx| {
                input.set_value("missing".to_string(), window, cx)
            });
        });
        cx.simulate_keystrokes("ctrl-l");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("找不到主题 missing"))
            );
            assert_eq!(view.document.content_json, before_failed_edit.0);
            assert_eq!(view.dirty, before_failed_edit.1);
            assert_eq!(view.undo_stack.len(), before_failed_edit.2);
            assert_eq!(view.recovery_path.exists(), before_failed_edit.3);
            assert!(view.tree.advanced.relationships.is_empty());
        });

        let valid_end2 = view.read_with(cx, |view, _| view.relationship_end2_input.clone());
        cx.update(|window, cx| {
            valid_end2.update(cx, |input, cx| input.set_value("a".to_string(), window, cx));
        });
        cx.simulate_keystrokes("ctrl-l");
        cx.run_until_parked();
        let relationship_id = view.read_with(cx, |view, _| {
            let relationship = view
                .tree
                .advanced
                .relationships
                .last()
                .expect("relationship created through GPUI shortcut");
            assert_eq!(relationship.end1_id, "c");
            assert_eq!(relationship.end2_id, "a");
            assert_eq!(
                view.active_relationship_id.as_deref(),
                Some(relationship.id.as_str())
            );
            assert_eq!(
                view.render_advanced_overlays(0.0, 0.0).relationships.len(),
                1
            );
            relationship.id.clone()
        });

        let (end1, end2) = view.read_with(cx, |view, _| {
            (
                view.relationship_end1_input.clone(),
                view.relationship_end2_input.clone(),
            )
        });
        cx.update(|window, cx| {
            end1.update(cx, |input, cx| input.set_value("b".to_string(), window, cx));
            end2.update(cx, |input, cx| input.set_value("d".to_string(), window, cx));
        });
        click_debug_selector(cx, "relationship-update", Modifiers::default());
        view.read_with(cx, |view, _| {
            let relationship = view
                .tree
                .advanced
                .relationships
                .iter()
                .find(|relationship| relationship.id == relationship_id)
                .expect("updated relationship");
            assert_eq!(relationship.end1_id, "b");
            assert_eq!(relationship.end2_id, "d");
        });

        cx.simulate_keystrokes("ctrl-b");
        cx.run_until_parked();
        let boundary_id = view.read_with(cx, |view, _| {
            let boundary = view
                .tree
                .advanced
                .boundaries
                .last()
                .expect("boundary created through GPUI shortcut");
            assert_eq!(boundary.owner_id, "root");
            assert_eq!(boundary.range, "(0,2)");
            assert_eq!(
                view.active_boundary_id.as_deref(),
                Some(boundary.id.as_str())
            );
            boundary.id.clone()
        });
        let boundary_range = view.read_with(cx, |view, _| view.boundary_range_input.clone());
        cx.update(|window, cx| {
            boundary_range.update(cx, |input, cx| {
                input.set_value("(1,2)".to_string(), window, cx)
            });
        });
        click_debug_selector(cx, "boundary-update", Modifiers::default());
        view.read_with(cx, |view, _| {
            let boundary = view
                .tree
                .advanced
                .boundaries
                .iter()
                .find(|boundary| boundary.id == boundary_id)
                .expect("updated boundary");
            assert_eq!(boundary.range, "(1,2)");
            assert_eq!(view.render_advanced_overlays(0.0, 0.0).boundaries.len(), 1);
        });

        cx.simulate_keystrokes("ctrl-]");
        cx.run_until_parked();
        let (summary_id, summary_topic_id) = view.read_with(cx, |view, _| {
            let summary = view
                .tree
                .advanced
                .summaries
                .last()
                .expect("summary created through GPUI shortcut");
            assert_eq!(summary.owner_id, "root");
            assert_eq!(summary.range, "(0,2)");
            assert_eq!(view.active_summary_id.as_deref(), Some(summary.id.as_str()));
            (summary.id.clone(), summary.topic_id.clone())
        });
        let (summary_range, summary_title) = view.read_with(cx, |view, _| {
            (
                view.summary_range_input.clone(),
                view.summary_title_input.clone(),
            )
        });
        cx.update(|window, cx| {
            summary_range.update(cx, |input, cx| {
                input.set_value("(1,2)".to_string(), window, cx)
            });
            summary_title.update(cx, |input, cx| {
                input.set_value("交互概要".to_string(), window, cx)
            });
        });
        click_debug_selector(cx, "summary-update", Modifiers::default());
        view.read_with(cx, |view, _| {
            let summary = view
                .tree
                .advanced
                .summaries
                .iter()
                .find(|summary| summary.id == summary_id)
                .expect("updated summary");
            assert_eq!(summary.range, "(1,2)");
            assert_eq!(summary.title, "交互概要");
            assert_eq!(view.render_advanced_overlays(0.0, 0.0).summaries.len(), 1);
        });

        assert!(view.update(cx, |view, cx| view.flush_dirty(cx)));
        view.update(cx, |view, cx| view.reload(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.advanced.relationships.len(), 1);
            assert_eq!(view.tree.advanced.boundaries.len(), 1);
            assert_eq!(view.tree.advanced.summaries.len(), 1);
            assert_eq!(view.tree.advanced.summaries[0].title, "交互概要");
            assert_eq!(view.tree.advanced.boundaries[0].range, "(1,2)");
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.activate_summary_by_id(summary_id.clone(), window, cx)
            });
        });
        click_debug_selector(cx, "summary-delete-active", Modifiers::default());
        view.read_with(cx, |view, _| {
            let content: serde_json::Value =
                serde_json::from_str(&view.document.content_json).unwrap();
            assert!(view.tree.advanced.summaries.is_empty());
            assert!(!value_contains_id(&content, &summary_id));
            assert!(!value_contains_id(&content, &summary_topic_id));
        });
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.advanced.summaries.len(), 1);
            let content: serde_json::Value =
                serde_json::from_str(&view.document.content_json).unwrap();
            assert!(value_contains_id(&content, &summary_id));
            assert!(value_contains_id(&content, &summary_topic_id));
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.activate_boundary_by_id(boundary_id.clone(), window, cx)
            });
        });
        click_debug_selector(cx, "boundary-delete-active", Modifiers::default());
        view.read_with(cx, |view, _| {
            assert!(view.tree.advanced.boundaries.is_empty())
        });
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.advanced.boundaries.len(), 1)
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.activate_relationship_by_id(relationship_id.clone(), window, cx)
            });
        });
        click_debug_selector(cx, "relationship-delete-active", Modifiers::default());
        view.read_with(cx, |view, _| {
            assert!(view.tree.advanced.relationships.is_empty())
        });
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.advanced.relationships.len(), 1)
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.switch_sheet(1, window, cx));
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.sheet_index, 1);
            assert!(view.tree.advanced.relationships.is_empty());
            assert!(view.tree.advanced.boundaries.is_empty());
            assert!(view.tree.advanced.summaries.is_empty());
            assert!(view.active_relationship_id.is_none());
            assert!(view.active_boundary_id.is_none());
            assert!(view.active_summary_id.is_none());
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert!(overlays.relationships.is_empty());
            assert!(overlays.boundaries.is_empty());
            assert!(overlays.summaries.is_empty());
        });
    }

    #[gpui_kit::test]
    fn advanced_overlays_track_zoom_collapse_search_todo_and_sheet_switch(cx: &mut TestAppContext) {
        let fixture =
            FixtureCopy::from_content("advanced-overlay-state", advanced_overlay_content());
        let (view, cx) = open_fixture(cx, &fixture);

        let base_geometry = view.read_with(cx, |view, _| {
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert_eq!(overlays.relationships.len(), 1);
            assert_eq!(overlays.boundaries.len(), 1);
            assert_eq!(overlays.summaries.len(), 1);
            overlays.boundaries[0].rect.width
        });
        view.update(cx, |view, cx| view.zoom_by(1.5, cx));
        draw(cx);
        view.read_with(cx, |view, _| {
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert_eq!(overlays.relationships.len(), 1);
            assert_eq!(overlays.boundaries.len(), 1);
            assert_eq!(overlays.summaries.len(), 1);
            assert!(overlays.boundaries[0].rect.width > base_geometry);
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("root".to_string()), window, cx);
                view.toggle_branch(false, cx);
            });
        });
        draw(cx);
        view.read_with(cx, |view, _| {
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert!(overlays.relationships.is_empty());
            assert!(overlays.boundaries.is_empty());
            assert!(overlays.summaries.is_empty());
        });
        cx.simulate_keystrokes("/");
        cx.run_until_parked();
        draw(cx);
        view.read_with(cx, |view, _| {
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert_eq!(overlays.relationships.len(), 1);
            assert_eq!(overlays.boundaries.len(), 1);
            assert_eq!(overlays.summaries.len(), 1);
        });

        cx.simulate_keystrokes("ctrl-f");
        cx.simulate_keystrokes("b");
        cx.run_until_parked();
        draw(cx);
        view.read_with(cx, |view, cx| {
            assert_eq!(view.search_input.read(cx).value().as_ref(), "b");
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert_eq!(overlays.relationships.len(), 1);
            assert_eq!(overlays.boundaries.len(), 1);
            assert_eq!(overlays.summaries.len(), 1);
        });

        for node in ["a", "b", "c"] {
            let selector = match node {
                "a" => "mindmap-todo-a",
                "b" => "mindmap-todo-b",
                "c" => "mindmap-todo-c",
                _ => unreachable!(),
            };
            click_debug_selector(cx, selector, Modifiers::default());
        }
        draw(cx);
        view.read_with(cx, |view, _| {
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert!(overlays.boundaries[0].complete);
            assert!(overlays.summaries[0].complete);
            assert!(overlays.relationships[0].complete);
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.switch_sheet(1, window, cx));
        });
        draw(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.sheet_index, 1);
            let overlays = view.render_advanced_overlays(0.0, 0.0);
            assert!(overlays.relationships.is_empty());
            assert!(overlays.boundaries.is_empty());
            assert!(overlays.summaries.is_empty());
        });
    }

    #[gpui_kit::test]
    fn loaded_window_focuses_canvas_and_arrow_navigation_matches_macos(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("arrows");
        let (view, cx) = open_fixture(cx, &fixture);
        let (root_id, first_id, second_id, root_focus) = view.read_with(cx, |view, _| {
            (
                view.tree.root_id.clone().expect("root id"),
                view.tree.topics[view.tree.root_id.as_deref().unwrap()].child_ids[0].clone(),
                view.tree.topics[view.tree.root_id.as_deref().unwrap()].child_ids[1].clone(),
                view.focus_handle.clone(),
            )
        });

        assert!(
            focus_is(cx, &root_focus),
            "loading the editor must focus KiteMindmap without a pointer click"
        );

        cx.simulate_keystrokes("right");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(first_id.as_str()));
        cx.simulate_keystrokes("left");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(root_id.as_str()));
        cx.simulate_keystrokes("right down");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(second_id.as_str()));
        cx.simulate_keystrokes("up");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(first_id.as_str()));

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.collapsed.insert(first_id.clone());
                view.select_with_focus(Some(first_id.clone()), window, cx);
            });
        });
        cx.simulate_keystrokes("right");
        assert_eq!(
            selected_id(cx, &view).as_deref(),
            Some(second_id.as_str()),
            "collapsed Right must fall back to the next sibling"
        );
    }
    #[gpui_kit::test]
    fn keyboard_navigation_pans_an_offscreen_target_into_view(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("reveal-target");
        let (view, cx) = open_fixture(cx, &fixture);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.pan = point(px(10_000.), px(10_000.));
                cx.notify();
            });
        });

        cx.simulate_keystrokes("right");
        let visible = view.read_with(cx, |view, _| {
            let viewport = MindmapViewport::from_canvas(
                view.canvas_size.0,
                view.canvas_size.1,
                &view.layout,
                view.pan.x.as_f32(),
                view.pan.y.as_f32(),
                0.0,
            );
            let selected = view.primary_id().expect("navigation selection");
            let node = view.layout.node(&selected).expect("selected node layout");
            viewport.intersects_rect(node.center_x, node.center_y, node.width, node.height)
        });
        assert!(visible, "keyboard selection must pan its target into view");
    }
    #[gpui_kit::test]
    fn switching_sheets_clears_active_advanced_objects_and_inputs(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_fixture("sheet-state", "xmind-zen-multisheet.xmind");
        let (view, cx) = open_fixture(cx, &fixture);
        assert!(view.read_with(cx, |view, _| view.core_document.sheets.len()) > 1);

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.active_relationship_id = Some("stale-relationship".into());
                view.active_boundary_id = Some("stale-boundary".into());
                view.active_summary_id = Some("stale-summary".into());
                view.switch_sheet(1, window, cx);
            });
        });

        view.read_with(cx, |view, cx| {
            assert!(view.active_relationship_id.is_none());
            assert!(view.active_boundary_id.is_none());
            assert!(view.active_summary_id.is_none());
            let primary = view.primary_id().expect("new sheet selection");
            assert_eq!(
                view.relationship_end1_input.read(cx).value().as_ref(),
                primary
            );
        });
    }
    #[gpui_kit::test]
    fn outline_and_canvas_pointer_selection_restore_canvas_focus(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("pointer-focus");
        let (view, cx) = open_fixture(cx, &fixture);
        let (search_focus, canvas_focus) = view.read_with(cx, |view, cx| {
            (
                view.search_input.focus_handle(cx),
                view.focus_handle.clone(),
            )
        });

        cx.update(|window, cx| search_focus.focus(window, cx));
        assert!(focus_is(cx, &search_focus));
        cx.simulate_click(point(px(80.), px(154.)), Modifiers::default());
        draw(cx);
        assert!(
            focus_is(cx, &canvas_focus),
            "clicking an outline row must restore KiteMindmap focus"
        );

        cx.update(|window, cx| search_focus.focus(window, cx));
        assert!(focus_is(cx, &search_focus));
        cx.simulate_click(point(px(500.), px(500.)), Modifiers::default());
        draw(cx);
        assert!(
            focus_is(cx, &canvas_focus),
            "clicking the canvas or a node must restore KiteMindmap focus"
        );
    }
    #[gpui_kit::test]
    fn inspector_and_note_shortcuts_reach_the_keyboard_route(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("inspector-note-shortcuts");
        let (view, cx) = open_fixture(cx, &fixture);
        assert!(view.read_with(cx, |view, _| view.show_inspector));

        cx.simulate_keystrokes("ctrl-alt-f");
        draw(cx);
        assert!(!view.read_with(cx, |view, _| view.show_inspector));
        cx.simulate_keystrokes("ctrl-alt-f");
        draw(cx);
        assert!(view.read_with(cx, |view, _| view.show_inspector));

        cx.simulate_keystrokes("ctrl-shift-n");
        let note_focus = view.read_with(cx, |view, cx| view.note_plain_input.focus_handle(cx));
        assert!(focus_is(cx, &note_focus));
    }

    #[gpui_kit::test]
    fn keyboard_chain_creates_edits_navigates_and_reorders_topics(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("chain");
        let (view, cx) = open_fixture(cx, &fixture);
        let root_id = view
            .read_with(cx, |view, _| view.tree.root_id.clone())
            .expect("root id");

        cx.simulate_keystrokes("tab");
        let first_new = selected_id(cx, &view).expect("new child selection");
        cx.simulate_keystrokes("enter");
        let second_new = selected_id(cx, &view).expect("new sibling selection");
        assert_ne!(first_new, second_new);

        cx.simulate_keystrokes("up");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(first_new.as_str()));
        cx.simulate_keystrokes("down");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(second_new.as_str()));

        cx.simulate_keystrokes("f2");
        let (editing, inline_focus) = view.read_with(cx, |view, cx| {
            (view.editing_id.clone(), view.inline_input.focus_handle(cx))
        });
        assert_eq!(editing.as_deref(), Some(second_new.as_str()));
        assert!(focus_is(cx, &inline_focus));
        cx.simulate_keystrokes("x enter");
        assert!(focus_is(
            cx,
            &view.read_with(cx, |view, _| view.focus_handle.clone())
        ));

        let before = view.read_with(cx, |view, _| view.tree.topics[&root_id].child_ids.clone());
        cx.simulate_keystrokes("alt-up");
        let after = view.read_with(cx, |view, _| view.tree.topics[&root_id].child_ids.clone());
        assert_ne!(before, after, "Alt+Up must reorder the selected topic");
        assert_eq!(
            selected_id(cx, &view).as_deref(),
            Some(second_new.as_str()),
            "reordering must keep the moved topic selected"
        );
    }
    #[gpui_kit::test]
    fn inline_input_owns_text_navigation_and_blocks_topic_shortcuts(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("inline");
        let (view, cx) = open_fixture(cx, &fixture);
        let selected = selected_id(cx, &view).expect("initial selection");
        let topic_count = view.read_with(cx, |view, _| view.tree.topics.len());
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.begin_inline_edit(selected.clone(), window, cx);
            });
        });
        let (inline_focus, cursor_before) = view.read_with(cx, |view, cx| {
            (
                view.inline_input.focus_handle(cx),
                view.inline_input.read(cx).cursor(),
            )
        });
        assert!(focus_is(cx, &inline_focus));

        cx.simulate_keystrokes("left");
        let cursor_after = view.read_with(cx, |view, cx| view.inline_input.read(cx).cursor());
        assert!(
            cursor_after < cursor_before,
            "Left must move the text cursor"
        );
        assert_eq!(selected_id(cx, &view).as_deref(), Some(selected.as_str()));

        cx.simulate_keystrokes("left down up right space backspace delete enter");
        assert_eq!(
            selected_id(cx, &view).as_deref(),
            Some(selected.as_str()),
            "editing must not let topic shortcuts mutate the tree"
        );
        assert_eq!(
            view.read_with(cx, |view, _| view.tree.topics.len()),
            topic_count,
            "Enter while editing must commit text, not create a sibling"
        );
    }
    #[gpui_kit::test]
    fn search_and_inspector_inputs_do_not_move_topic_selection(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("inputs");
        let (view, cx) = open_fixture(cx, &fixture);
        let selected = selected_id(cx, &view).expect("initial selection");

        cx.simulate_keystrokes("ctrl-f");
        let search_focus = view.read_with(cx, |view, cx| view.search_input.focus_handle(cx));
        assert!(focus_is(cx, &search_focus));
        cx.simulate_keystrokes("down up left right");
        assert_eq!(selected_id(cx, &view).as_deref(), Some(selected.as_str()));

        let date_focus = view.read_with(cx, |view, cx| view.date_input.focus_handle(cx));
        cx.update(|window, cx| {
            view.update(cx, |_, cx| {
                date_focus.focus(window, cx);
            });
        });
        assert!(focus_is(cx, &date_focus));
        cx.simulate_keystrokes("down up left right");
        assert_eq!(
            selected_id(cx, &view).as_deref(),
            Some(selected.as_str()),
            "Inspector inputs must own arrow-key handling"
        );
    }
    #[gpui_kit::test]
    fn file_shortcuts_open_the_expected_native_dialogs(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("open-dialog");
        let (_, cx) = open_fixture(cx, &fixture);
        cx.simulate_keystrokes("ctrl-o");
        assert!(cx.did_prompt_for_paths(), "Ctrl+O must open XMind picker");
    }
    #[gpui_kit::test]
    fn new_and_save_as_shortcuts_open_save_dialogs(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("save-dialogs");
        let (_, cx) = open_fixture(cx, &fixture);
        cx.simulate_keystrokes("ctrl-n");
        assert!(
            cx.did_prompt_for_new_path(),
            "Ctrl+N must open the new-document save dialog"
        );
    }
    #[gpui_kit::test]
    fn save_as_shortcut_opens_save_dialog(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::new("save-as-dialog");
        let (_, cx) = open_fixture(cx, &fixture);
        cx.simulate_keystrokes("ctrl-shift-s");
        assert!(
            cx.did_prompt_for_new_path(),
            "Ctrl+Shift+S must open the Save As dialog"
        );
    }
    #[gpui_kit::test]
    fn detached_topic_edits_survive_dirty_layout_undo_redo_save_and_reopen(
        cx: &mut TestAppContext,
    ) {
        let fixture = FixtureCopy::from_content("detached-edit", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);

        view.read_with(cx, |view, _| {
            assert!(view.layout.node("detached-root").is_some());
            assert!(view.layout.node("detached-child").is_some());
            assert_eq!(view.sheet_index, 0);
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("detached-root".to_string()), window, cx);
                view.run_edit(
                    MindmapEditDto::Rename {
                        topic_id: "detached-root".to_string(),
                        title: "Detached Renamed".to_string(),
                    },
                    window,
                    cx,
                );
                view.run_edit(
                    MindmapEditDto::AddChild {
                        parent_id: "detached-root".to_string(),
                        title: "New Detached Child".to_string(),
                    },
                    window,
                    cx,
                );
            });
        });
        cx.run_until_parked();

        let new_child_id = view.read_with(cx, |view, _| {
            assert!(
                view.is_dirty(),
                "detached edit was not dirty: {:?}",
                view.error
            );
            assert_eq!(view.tree.topics["detached-root"].title, "Detached Renamed");
            let new_child_id = view
                .selection
                .primary()
                .expect("new detached child selection")
                .to_string();
            assert_eq!(
                view.tree.topics[&new_child_id].parent_id.as_deref(),
                Some("detached-root")
            );
            assert!(view.layout.node(&new_child_id).is_some());
            assert!(view.layout.edges.iter().any(|edge| {
                edge.parent_id == "detached-root" && edge.child_id == new_child_id
            }));
            new_child_id
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            assert!(view.is_dirty());
            assert!(view.tree.topics.get(&new_child_id).is_none());
            assert!(view.layout.node(&new_child_id).is_none());
            assert_eq!(view.tree.topics["detached-root"].title, "Detached Renamed");
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        view.read_with(cx, |view, _| {
            assert!(view.is_dirty());
            assert_eq!(view.tree.topics[&new_child_id].title, "New Detached Child");
            assert!(view.layout.node(&new_child_id).is_some());
        });

        view.update(cx, |view, cx| view.save_now(cx));
        view.read_with(cx, |view, _| {
            assert!(!view.is_dirty());
            assert!(view.error.is_none());
        });

        view.update(cx, |view, cx| view.reload(cx));
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.topics["detached-root"].title, "Detached Renamed");
            assert_eq!(
                view.tree.topics[&new_child_id].parent_id.as_deref(),
                Some("detached-root")
            );
            assert!(view.layout.node("detached-root").is_some());
            assert!(view.layout.node(&new_child_id).is_some());
            assert!(view.layout.edges.iter().any(|edge| {
                edge.parent_id == "detached-root" && edge.child_id == new_child_id
            }));
            assert!(!view.is_dirty());
        });
    }
    #[gpui_kit::test]
    fn local_content_scene_failure_is_transactional_and_keeps_stable_layout(
        cx: &mut TestAppContext,
    ) {
        let fixture = FixtureCopy::from_content("content-transaction", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);
        let before = view.read_with(cx, |view, _| {
            (
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.selection.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.style_draft.clone(),
                view.markers.clone(),
                view.todo.clone(),
            )
        });
        let recovery_path = view.read_with(cx, |view, _| view.recovery_path.clone());
        assert!(!recovery_path.exists());
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let previous = view.document.clone();
                view.apply_local_content(previous, "[]".to_string(), "invalid content", window, cx);
            });
        });

        view.read_with(cx, |view, _| {
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("无法应用 Mindmap 内容"))
            );
            assert!(
                !recovery_path.exists(),
                "failed scene validation must not publish a recovery journal"
            );
            let after = (
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.selection.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.style_draft.clone(),
                view.markers.clone(),
                view.todo.clone(),
            );
            assert_eq!(after, before);
        });

        view.update(cx, |view, _| {
            view.zoom = 0.82;
            view.session
                .as_mut()
                .expect("capability session")
                .state
                .dirty = true;
            view.document.content_json = "[]".to_string();
        });
        let stable_layout = view.read_with(cx, |view, _| view.layout.clone());
        view.update(cx, |view, _| view.rebuild_layout());
        view.read_with(cx, |view, _| {
            assert_eq!(view.layout, stable_layout);
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("无法更新 Mindmap 布局"))
            );
        });
    }
    #[gpui_kit::test]
    fn failed_save_commit_preserves_dirty_recovery_layout_and_undo(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("failed-save-commit", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("detached-root".to_string()), window, cx);
                view.run_edit(
                    MindmapEditDto::Rename {
                        topic_id: "detached-root".to_string(),
                        title: "Unsaved Detached".to_string(),
                    },
                    window,
                    cx,
                );
            });
        });
        view.update(cx, |view, _| view.sheet_index = 99);
        let before = view.read_with(cx, |view, _| {
            (
                view.path.clone(),
                view.core_document.clone(),
                view.sheet_index,
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.is_dirty(),
                view.recovery_path.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
            )
        });

        let saved = view.update(cx, |view, cx| view.flush_dirty(cx));
        assert!(!saved);
        view.read_with(cx, |view, _| {
            let after = (
                view.path.clone(),
                view.core_document.clone(),
                view.sheet_index,
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.is_dirty(),
                view.recovery_path.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
            );
            assert_eq!(after, before);
            assert!(view.recovery_path.exists());
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("无法提交 Mindmap 保存结果"))
            );
        });
    }
    #[gpui_kit::test]
    fn failed_load_and_save_as_leave_editor_metadata_unchanged(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("failed-load-save-as", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);
        let before = view.read_with(cx, |view, _| {
            (
                view.path.clone(),
                view.core_document.clone(),
                view.sheet_index,
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.is_dirty(),
                view.recovery_path.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
            )
        });
        view.update(cx, |view, _| view.zoom = f32::NAN);

        let load_result = view.update(cx, |view, cx| {
            let document = view.document.clone();
            let path = view.path.clone();
            let core_document = view.core_document.clone();
            let sheet_index = view.sheet_index;
            let collapsed = view.collapsed.clone();
            let dirty = view.is_dirty();
            view.apply_loaded_document(
                document,
                path,
                core_document,
                sheet_index,
                &collapsed,
                false,
                "load failed".into(),
                cx,
            )
        });
        assert!(load_result.is_err());
        view.update(cx, |view, _| view.error = Some("sentinel error".into()));

        let target = fixture.directory.join("save-as-target.xmind");
        fs::copy(&fixture.path, &target).expect("copy save-as target");
        let save_as_result = view.update(cx, |view, cx| {
            let session = view.session.clone().expect("capability session");
            view.install_saved_as_session(target, session, cx)
        });
        assert!(!save_as_result);

        view.read_with(cx, |view, _| {
            let after = (
                view.path.clone(),
                view.core_document.clone(),
                view.sheet_index,
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.is_dirty(),
                view.recovery_path.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
            );
            assert_eq!(after, before);
            assert_eq!(view.error.as_deref(), Some("sentinel error"));
        });
    }
    #[gpui_kit::test]
    fn record_success_failure_preserves_undo_and_candidate_state(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("record-transaction", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);
        let previous = view.read_with(cx, |view, _| view.document.clone());
        let next = {
            let mut document = previous.clone();
            document.content_json = rich_content_with_advanced();
            document
        };
        let before = view.read_with(cx, |view, _| {
            (
                view.path.clone(),
                view.core_document.clone(),
                view.sheet_index,
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.is_dirty(),
                view.recovery_path.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.style_draft.clone(),
                view.markers.clone(),
                view.todo.clone(),
                view.graph.structure,
                view.graph.connector,
            )
        });
        view.update(cx, |view, _| view.zoom = f32::NAN);
        let committed = view.update(cx, |view, cx| view.record_success(previous, next, cx));
        assert!(!committed);
        view.read_with(cx, |view, _| {
            let after = (
                view.path.clone(),
                view.core_document.clone(),
                view.sheet_index,
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.is_dirty(),
                view.recovery_path.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.style_draft.clone(),
                view.markers.clone(),
                view.todo.clone(),
                view.graph.structure,
                view.graph.connector,
            );
            assert_eq!(
                (
                    &after.0, &after.1, &after.2, &after.3, &after.4, &after.5, &after.6, &after.7,
                    &after.8, &after.9,
                ),
                (
                    &before.0, &before.1, &before.2, &before.3, &before.4, &before.5, &before.6,
                    &before.7, &before.8, &before.9,
                )
            );
            assert_eq!(
                (&after.10, &after.11, &after.12, &after.13, &after.14),
                (&before.10, &before.11, &before.12, &before.13, &before.14)
            );
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("无法提交 Mindmap 保存结果"))
            );
        });
    }
    #[gpui_kit::test]
    fn content_restore_rebuilds_graph_inspector_and_advanced_state(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("rich-restore", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);
        let previous = view.read_with(cx, |view, _| view.document.clone());
        view.update(cx, |view, _| {
            view.active_relationship_id = Some("stale-relation".to_string());
            view.active_boundary_id = Some("stale-boundary".to_string());
            view.active_summary_id = Some("stale-summary".to_string());
        });

        let accepted = cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.apply_local_content(
                    previous,
                    rich_content_with_advanced(),
                    "rich restore",
                    window,
                    cx,
                )
            })
        });
        assert!(accepted);

        view.read_with(cx, |view, _| {
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::OrgChart);
            assert_eq!(view.graph.connector, MindmapConnectorKindDto::Elbow);
            assert!(view.active_relationship_id.is_none());
            assert!(view.active_boundary_id.is_none());
            assert!(view.active_summary_id.is_none());
            assert_eq!(view.tree.advanced.relationships.len(), 1);
            assert_eq!(view.tree.advanced.boundaries.len(), 1);
            assert_eq!(view.tree.advanced.summaries.len(), 1);
            assert_eq!(view.style_draft.font_weight.as_deref(), Some("bold"));
            assert_eq!(view.style_draft.node_fill.as_deref(), Some("#AABBCC"));
            assert_eq!(
                view.markers.priority_marker_id.as_deref(),
                Some("priority-1")
            );
            assert!(view.todo.is_complete);
            assert_eq!(view.tree.topics["root"].title, "Root 2026-12-02");

            let edge = view
                .layout
                .edges
                .iter()
                .find(|edge| edge.parent_id == "root" && edge.child_id == "attached")
                .expect("org chart edge");
            let parent = view.layout.node("root").expect("root layout");
            let child = view.layout.node("attached").expect("child layout");
            assert!((edge.anchors.start_y - (parent.center_y + parent.height / 2.0)).abs() < 0.01);
            assert!((edge.anchors.end_y - (child.center_y - child.height / 2.0)).abs() < 0.01);
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::LogicRight);
            assert_eq!(view.graph.connector, MindmapConnectorKindDto::Curved);
            assert!(view.tree.advanced.relationships.is_empty());
            assert!(view.tree.advanced.boundaries.is_empty());
            assert!(view.tree.advanced.summaries.is_empty());
            assert!(view.markers.priority_marker_id.is_none());
            assert!(!view.todo.is_complete);
            assert_eq!(view.tree.topics["root"].title, "Root");
            let edge = view
                .layout
                .edges
                .iter()
                .find(|edge| edge.parent_id == "root" && edge.child_id == "attached")
                .expect("logic-right edge");
            let parent = view.layout.node("root").unwrap();
            let child = view.layout.node("attached").unwrap();
            assert!((edge.anchors.start_x - (parent.center_x + parent.width / 2.0)).abs() < 0.01);
            assert!((edge.anchors.end_x - (child.center_x - child.width / 2.0)).abs() < 0.01);
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::OrgChart);
            assert_eq!(view.graph.connector, MindmapConnectorKindDto::Elbow);
            assert_eq!(view.tree.advanced.relationships.len(), 1);
            assert!(view.todo.is_complete);
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("root".to_string()), window, cx);
                view.run_edit(
                    MindmapEditDto::Rename {
                        topic_id: "root".to_string(),
                        title: "Root edited".to_string(),
                    },
                    window,
                    cx,
                );
            });
        });
        view.read_with(cx, |view, _| {
            assert!(view.redo_stack.is_empty());
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::OrgChart);
            assert_eq!(view.graph.connector, MindmapConnectorKindDto::Elbow);
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.topics["root"].title, "Root 2026-12-02");
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::OrgChart);
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.topics["root"].title, "Root");
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::LogicRight);
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(view.tree.topics["root"].title, "Root edited");
            assert_eq!(view.tree.advanced.relationships.len(), 1);
            assert_eq!(view.graph.structure, MindmapGraphStructureDto::OrgChart);
            assert_eq!(view.graph.connector, MindmapConnectorKindDto::Elbow);
        });
    }
    #[gpui_kit::test]
    fn undo_failure_preserves_document_visual_state_and_stacks(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("undo-transaction", detached_content());
        let (view, cx) = open_fixture(cx, &fixture);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("detached-root".to_string()), window, cx);
                view.run_edit(
                    MindmapEditDto::Rename {
                        topic_id: "detached-root".to_string(),
                        title: "Undo Candidate".to_string(),
                    },
                    window,
                    cx,
                );
            });
        });
        cx.run_until_parked();
        view.update(cx, |view, _| view.sheet_index = 99);
        let before = view.read_with(cx, |view, _| {
            (
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.selection.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.style_draft.clone(),
                view.markers.clone(),
                view.todo.clone(),
            )
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            let after = (
                view.document.content_json.clone(),
                view.tree.clone(),
                view.layout.clone(),
                view.selection.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.style_draft.clone(),
                view.markers.clone(),
                view.todo.clone(),
            );
            assert_eq!(after, before);
            assert!(
                view.error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("无法恢复 Mindmap 快照"))
            );
        });
    }
    #[gpui_kit::test]
    fn content_inputs_refresh_when_switching_sheets(cx: &mut TestAppContext) {
        let fixture =
            FixtureCopy::from_content("content-sheet-switch", multi_sheet_content_editor_content());
        let (view, cx) = open_fixture(cx, &fixture);
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.note_plain_input.read(cx).value().as_ref(),
                "sheet one note"
            );
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.switch_sheet(1, window, cx));
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.note_plain_input.read(cx).value().as_ref(),
                "sheet two note"
            );
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.switch_sheet(0, window, cx));
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.note_plain_input.read(cx).value().as_ref(),
                "sheet one note"
            );
        });
    }

    #[gpui_kit::test]
    fn content_inspector_edits_save_reload_and_undo_redo(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content_with_entries(
            "content-edits",
            content_editor_content(),
            &[("resources/report.txt", b"attachment payload".to_vec())],
        );
        let (view, cx) = open_fixture(cx, &fixture);

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("content-topic".into()), window, cx);
                view.note_plain_input
                    .update(cx, |input, cx| input.set_value("plain note", window, cx));
                view.note_html_input.update(cx, |input, cx| {
                    input.set_value("<p>rich note</p>", window, cx)
                });
                assert!(view.apply_note_from_inputs(window, cx));
            });
        });
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.content_snapshot.plain_note.as_deref(),
                Some("plain note")
            );
            assert_eq!(
                view.content_snapshot.real_html_note.as_deref(),
                Some("<p>rich note</p>")
            );
            assert_eq!(
                view.note_plain_input.read(cx).value().as_ref(),
                "plain note"
            );
            assert_eq!(
                view.note_html_input.read(cx).value().as_ref(),
                "<p>rich note</p>"
            );
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, cx| {
            assert!(view.content_snapshot.plain_note.is_none());
            assert!(view.content_snapshot.real_html_note.is_none());
            assert!(view.note_plain_input.read(cx).value().is_empty());
            assert!(view.note_html_input.read(cx).value().is_empty());
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.content_snapshot.plain_note.as_deref(),
                Some("plain note")
            );
            assert_eq!(
                view.content_snapshot.real_html_note.as_deref(),
                Some("<p>rich note</p>")
            );
            assert_eq!(
                view.note_plain_input.read(cx).value().as_ref(),
                "plain note"
            );
            assert_eq!(
                view.note_html_input.read(cx).value().as_ref(),
                "<p>rich note</p>"
            );
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.delete_note(window, cx));
        });
        view.read_with(cx, |view, _| {
            assert!(view.content_snapshot.plain_note.is_none());
            assert!(view.content_snapshot.real_html_note.is_none());
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.hyperlink_input.update(cx, |input, cx| {
                    input.set_value("https://example.com/content", window, cx)
                });
                assert!(view.apply_hyperlink_from_inputs(window, cx));
                view.delete_hyperlink(window, cx);
            });
        });
        view.read_with(cx, |view, _| {
            assert!(view.content_snapshot.hyperlink.is_none())
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.image_src_input.update(cx, |input, cx| {
                    input.set_value("xap:resources/report.txt", window, cx)
                });
                assert!(view.apply_image_from_inputs(window, cx));
                view.delete_image(window, cx);
            });
        });
        view.read_with(cx, |view, _| {
            assert!(view.content_snapshot.image_src.is_none())
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.attachment_title_input
                    .update(cx, |input, cx| input.set_value("Spec Sheet", window, cx));
                view.attachment_href_input.update(cx, |input, cx| {
                    input.set_value("xap:resources/report.txt", window, cx)
                });
                assert!(view.add_attachment_from_inputs(window, cx));
            });
        });

        let attachment = view.read_with(cx, |view, _| {
            assert_eq!(view.content_snapshot.topic_id, "content-topic");
            let attachment = view
                .content_snapshot
                .attachments
                .first()
                .expect("added attachment")
                .clone();
            assert_eq!(attachment.title, "Spec Sheet");
            assert_eq!(attachment.href, "xap:resources/report.txt");
            attachment
        });
        let materialized = view.read_with(cx, |view, _| {
            view.materialize_core_attachment(&attachment)
                .expect("materialize Core resource")
        });
        assert_eq!(
            fs::read(&materialized).expect("read materialized attachment"),
            b"attachment payload"
        );
        if let Some(directory) = materialized.parent() {
            let _ = fs::remove_dir_all(directory);
        }

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.attachment_topic_id_input.update(cx, |input, cx| {
                    input.set_value(attachment.topic_id.clone(), window, cx)
                });
                view.attachment_title_input
                    .update(cx, |input, cx| input.set_value("Renamed Spec", window, cx));
                view.attachment_href_input.update(cx, |input, cx| {
                    input.set_value("https://example.com/spec", window, cx)
                });
                assert!(view.update_attachment_from_inputs(window, cx));
            });
        });
        view.read_with(cx, |view, _| {
            let snapshot = snapshot_for_topic(view, "content-topic");
            assert_eq!(snapshot.attachments[0].title, "Renamed Spec");
            assert_eq!(snapshot.attachments[0].href, "https://example.com/spec");
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.attachment_topic_id_input.update(cx, |input, cx| {
                    input.set_value(attachment.topic_id.clone(), window, cx)
                });
                assert!(view.delete_attachment_from_inputs(window, cx));
            });
        });
        view.read_with(cx, |view, _| {
            assert!(
                snapshot_for_topic(view, "content-topic")
                    .attachments
                    .is_empty()
            );
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(
                snapshot_for_topic(view, "content-topic").attachments.len(),
                1
            );
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        view.read_with(cx, |view, _| {
            assert!(
                snapshot_for_topic(view, "content-topic")
                    .attachments
                    .is_empty()
            );
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));

        let saved = view.update(cx, |view, cx| view.flush_dirty(cx));
        assert!(saved, "content edits must save");
        let document = capability::open_mindmap_document(&fixture.path).unwrap();
        let reopened = MindmapContentSnapshot::from_content_json(
            &document.content.content_json,
            0,
            "content-topic",
        )
        .unwrap();
        assert_eq!(reopened.plain_note.as_deref(), Some("plain note"));
        assert_eq!(reopened.real_html_note.as_deref(), Some("<p>rich note</p>"));
        assert_eq!(
            reopened.hyperlink.as_deref(),
            Some("https://example.com/content")
        );
        assert_eq!(
            reopened.image_src.as_deref(),
            Some("xap:resources/report.txt")
        );
        assert_eq!(reopened.attachments.len(), 1);
        assert_eq!(reopened.attachments[0].title, "Renamed Spec");
    }

    #[gpui_kit::test]
    fn failed_content_edits_preserve_recovery_undo_and_snapshot(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("content-failure", content_editor_content());
        let (view, cx) = open_fixture(cx, &fixture);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("content-topic".into()), window, cx);
                view.note_plain_input
                    .update(cx, |input, cx| input.set_value("stable note", window, cx));
                assert!(view.apply_note_from_inputs(window, cx));
            });
        });
        let before = view.read_with(cx, |view, _| {
            (
                view.document.content_json.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.content_snapshot.clone(),
                fs::read(&view.recovery_path).expect("recovery journal"),
            )
        });

        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.hyperlink_input
                    .update(cx, |input, cx| input.set_value("   ", window, cx));
                assert!(!view.apply_hyperlink_from_inputs(window, cx));
                view.attachment_title_input.update(cx, |input, cx| {
                    input.set_value("Bad attachment", window, cx)
                });
                view.attachment_href_input.update(cx, |input, cx| {
                    input.set_value("javascript:alert(1)", window, cx)
                });
                assert!(!view.add_attachment_from_inputs(window, cx));
            });
        });

        view.read_with(cx, |view, _| {
            let after = (
                view.document.content_json.clone(),
                view.undo_stack.len(),
                view.redo_stack.len(),
                view.content_snapshot.clone(),
                fs::read(&view.recovery_path).expect("recovery journal"),
            );
            assert_eq!(after, before);
            assert!(view.error.is_some());
        });
    }

    #[gpui_kit::test]
    fn style_copy_paste_targets_selected_topic_and_undo_redo(cx: &mut TestAppContext) {
        let fixture = FixtureCopy::from_content("style-copy", content_editor_content());
        let (view, cx) = open_fixture(cx, &fixture);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.select(Some("content-topic".into()), window, cx);
                view.copy_style(cx);
                view.select(Some("style-target".into()), window, cx);
                view.paste_style(cx);
            });
        });
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.tree.topics["style-target"].style.fill_color.as_deref(),
                Some("#ABCDEF")
            );
            assert_eq!(
                view.tree.topics["style-target"].style.text_color.as_deref(),
                Some("#112233")
            );
        });

        cx.update(|window, cx| view.update(cx, |view, cx| view.undo(window, cx)));
        view.read_with(cx, |view, _| {
            assert!(view.tree.topics["style-target"].style.fill_color.is_none());
            assert!(view.tree.topics["style-target"].style.text_color.is_none());
        });
        cx.update(|window, cx| view.update(cx, |view, cx| view.redo(window, cx)));
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.tree.topics["style-target"].style.fill_color.as_deref(),
                Some("#ABCDEF")
            );
            assert_eq!(
                view.tree.topics["style-target"].style.text_color.as_deref(),
                Some("#112233")
            );
        });
    }
}
