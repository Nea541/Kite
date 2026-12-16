//! Platform-neutral scene protocol, deterministic layout, and hit testing.
//!
//! Native renderers consume this contract instead of reimplementing tree or
//! layout rules. The protocol contains no SwiftUI, AppKit, or GPUI types.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use super::document::{MindmapDocument, MindmapSheet, MindmapTopic};

const NODE_HEIGHT: f32 = 44.0;
const VERTICAL_GAP: f32 = 18.0;
const HORIZONTAL_GAP: f32 = 64.0;
const ORG_ROW_GAP: f32 = 46.0;
const MIN_NODE_WIDTH: f32 = 140.0;
const MAX_NODE_WIDTH: f32 = 520.0;

#[derive(Clone, Copy, Debug)]
struct NodeMetrics {
    width: f32,
    height: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct VerticalBounds {
    min_y: f32,
    max_y: f32,
}

impl VerticalBounds {
    fn height(self) -> f32 {
        self.max_y - self.min_y
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct HorizontalBounds {
    min_x: f32,
    max_x: f32,
}

impl HorizontalBounds {
    fn width(self) -> f32 {
        self.max_x - self.min_x
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneStructure {
    MindMap,
    LogicRight,
    LogicLeft,
    OrgChart,
    Tree,
    Unknown,
}

impl SceneStructure {
    pub fn from_class(value: Option<&str>) -> Self {
        match value {
            Some("org.xmind.ui.logic.right" | "org.xmind.ui.logic-chart.right") => Self::LogicRight,
            Some("org.xmind.ui.logic.left" | "org.xmind.ui.logic-chart.left") => Self::LogicLeft,
            Some("org.xmind.ui.org-chart.down") => Self::OrgChart,
            Some("org.xmind.ui.tree.right" | "org.xmind.ui.tree.left") => Self::Tree,
            Some(value) if value.starts_with("org.xmind.ui.map") => Self::MindMap,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneConnectorKind {
    Curved,
    Straight,
    Elbow,
    RoundedElbow,
    Unknown,
}

impl SceneConnectorKind {
    pub fn from_class(value: Option<&str>) -> Self {
        match value {
            Some("org.xmind.branchConnection.curve") => Self::Curved,
            Some("org.xmind.branchConnection.straight") => Self::Straight,
            Some("org.xmind.branchConnection.elbow") => Self::Elbow,
            Some("org.xmind.branchConnection.roundedElbow") => Self::RoundedElbow,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneLayoutOptions {
    pub structure: SceneStructure,
    pub connector: SceneConnectorKind,
    pub zoom: f32,
}

impl Default for SceneLayoutOptions {
    fn default() -> Self {
        Self {
            structure: SceneStructure::LogicRight,
            connector: SceneConnectorKind::Curved,
            zoom: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenePoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl SceneRect {
    pub fn contains(&self, point: ScenePoint) -> bool {
        point.x >= self.x
            && point.x <= self.x + self.width
            && point.y >= self.y
            && point.y <= self.y + self.height
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub title: String,
    pub rect: SceneRect,
    pub detached: bool,
    pub collapsed: bool,
    pub style: Option<Value>,
    pub markers: Vec<String>,
    pub has_notes: bool,
    pub href: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneEdge {
    pub parent_id: String,
    pub child_id: String,
    pub start: ScenePoint,
    pub end: ScenePoint,
}

/// Compact layout-only scene consumed by native editors.
///
/// The full [`MindmapScene`] carries topic metadata for inspection and tests,
/// while native canvases only need stable geometry. Keeping this wire record
/// separate avoids cloning and shipping titles, styles, markers, and opaque
/// objects through the FFI boundary on every edit.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MindmapSceneLayout {
    pub schema_version: u32,
    pub sheet_index: usize,
    pub sheet_id: String,
    pub sheet_title: String,
    pub structure: SceneStructure,
    pub connector: SceneConnectorKind,
    pub zoom: f32,
    pub bounds: SceneRect,
    pub nodes: Vec<SceneLayoutNode>,
    pub edges: Vec<SceneEdge>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneLayoutNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub rect: SceneRect,
    pub detached: bool,
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MindmapScene {
    pub schema_version: u32,
    pub sheet_index: usize,
    pub sheet_id: String,
    pub sheet_title: String,
    pub structure: SceneStructure,
    pub connector: SceneConnectorKind,
    pub zoom: f32,
    pub bounds: SceneRect,
    pub nodes: Vec<SceneNode>,
    pub edges: Vec<SceneEdge>,
}

#[derive(Debug, Error)]
pub enum SceneError {
    #[error("sheet {0} 不存在")]
    MissingSheet(usize),
    #[error("root topic {topic_id:?} 不存在")]
    MissingRootTopic { topic_id: String },
    #[error("layout zoom 必须是有限正数")]
    InvalidZoom,
}

impl MindmapScene {
    pub fn from_document(
        document: &MindmapDocument,
        sheet_index: usize,
        collapsed: &BTreeSet<String>,
        options: SceneLayoutOptions,
    ) -> Result<Self, SceneError> {
        let layout = MindmapSceneLayout::from_document(document, sheet_index, collapsed, options)?;
        let sheet = document
            .sheet(sheet_index)
            .ok_or(SceneError::MissingSheet(sheet_index))?;
        Ok(layout.into_scene(sheet))
    }

    pub fn to_layout_json(&self) -> Result<String, serde_json::Error> {
        let layout = MindmapSceneLayout {
            schema_version: self.schema_version,
            sheet_index: self.sheet_index,
            sheet_id: self.sheet_id.clone(),
            sheet_title: self.sheet_title.clone(),
            structure: self.structure,
            connector: self.connector,
            zoom: self.zoom,
            bounds: self.bounds,
            nodes: self
                .nodes
                .iter()
                .map(|node| SceneLayoutNode {
                    id: node.id.clone(),
                    parent_id: node.parent_id.clone(),
                    depth: node.depth,
                    rect: node.rect,
                    detached: node.detached,
                    collapsed: node.collapsed,
                })
                .collect(),
            edges: self.edges.clone(),
        };
        layout.to_json()
    }
}

impl MindmapSceneLayout {
    pub fn from_document(
        document: &MindmapDocument,
        sheet_index: usize,
        collapsed: &BTreeSet<String>,
        options: SceneLayoutOptions,
    ) -> Result<Self, SceneError> {
        if !options.zoom.is_finite() || options.zoom <= 0.0 {
            return Err(SceneError::InvalidZoom);
        }
        let sheet = document
            .sheet(sheet_index)
            .ok_or(SceneError::MissingSheet(sheet_index))?;
        let root =
            sheet
                .topics
                .get(&sheet.root_topic_id)
                .ok_or_else(|| SceneError::MissingRootTopic {
                    topic_id: sheet.root_topic_id.clone(),
                })?;

        let zoom = options.zoom.clamp(0.25, 2.5);
        let topic_count = sheet.topic_order.len();
        let ordered_topics = sheet
            .topic_order
            .iter()
            .map(|id| sheet.topics.get(id))
            .collect::<Vec<_>>();
        let mut index_by_id = HashMap::with_capacity(topic_count);
        for (index, id) in sheet.topic_order.iter().enumerate() {
            if sheet.topics.contains_key(id) {
                index_by_id.insert(id.as_str(), index);
            }
        }
        let metrics = ordered_topics
            .iter()
            .map(|topic| {
                topic
                    .map(|topic| node_metrics(topic, zoom))
                    .unwrap_or(NodeMetrics {
                        width: MIN_NODE_WIDTH,
                        height: NODE_HEIGHT,
                    })
            })
            .collect::<Vec<_>>();

        let max_depth = sheet
            .topics
            .values()
            .map(|topic| topic.depth)
            .max()
            .unwrap_or(0);
        let mut widths_by_depth = vec![MIN_NODE_WIDTH; max_depth + 1];
        let mut heights_by_depth = vec![NODE_HEIGHT; max_depth + 1];
        for (topic_index, topic) in ordered_topics.iter().enumerate() {
            let Some(topic) = topic else { continue };
            let metrics = metrics[topic_index];
            if let Some(width) = widths_by_depth.get_mut(topic.depth) {
                *width = width.max(metrics.width);
            }
            if let Some(height) = heights_by_depth.get_mut(topic.depth) {
                *height = height.max(metrics.height);
            }
        }
        let x_positions = axis_positions(&widths_by_depth, HORIZONTAL_GAP * zoom);
        let y_positions = axis_positions(&heights_by_depth, ORG_ROW_GAP * zoom);

        let mut vertical_bounds = vec![None; topic_count];
        let mut horizontal_bounds = vec![None; topic_count];
        let mut child_dy = vec![0.0; topic_count];
        let mut child_dx = vec![0.0; topic_count];
        let mut positions = vec![None; topic_count];
        let vertical_gap = VERTICAL_GAP * zoom;
        let horizontal_gap = HORIZONTAL_GAP * zoom;

        let root_index = index_by_id
            .get(root.id.as_str())
            .copied()
            .unwrap_or_default();
        match options.structure {
            SceneStructure::MindMap => {
                positions[root_index] = Some(ScenePoint { x: 0.0, y: 0.0 });
                if !collapsed.contains(&root.id) {
                    let children = root
                        .child_ids
                        .iter()
                        .filter_map(|id| index_by_id.get(id.as_str()).copied())
                        .collect::<Vec<_>>();
                    let split = children.len().div_ceil(2);
                    for (range, direction) in
                        [(0..split, 1.0_f32), (split..children.len(), -1.0_f32)]
                    {
                        let side = &children[range];
                        if side.is_empty() {
                            continue;
                        }
                        for &child_index in side {
                            compute_vertical_bounds(
                                child_index,
                                &ordered_topics,
                                &index_by_id,
                                collapsed,
                                &metrics,
                                vertical_gap,
                                &mut vertical_bounds,
                                &mut child_dy,
                            );
                        }
                        let total_height = side
                            .iter()
                            .map(|&index| vertical_bounds[index].unwrap_or_default().height())
                            .sum::<f32>()
                            + vertical_gap * side.len().saturating_sub(1) as f32;
                        let mut cursor = -total_height / 2.0;
                        for &child_index in side {
                            let bounds = vertical_bounds[child_index].unwrap_or_default();
                            child_dy[child_index] = cursor - bounds.min_y;
                            cursor = cursor - bounds.min_y + bounds.max_y + vertical_gap;
                            assign_vertical_positions(
                                child_index,
                                0.0,
                                child_dy[child_index],
                                direction,
                                &ordered_topics,
                                &index_by_id,
                                collapsed,
                                &x_positions,
                                &child_dy,
                                &mut positions,
                            );
                        }
                    }
                }
            }
            SceneStructure::OrgChart => {
                compute_horizontal_bounds(
                    root_index,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &metrics,
                    horizontal_gap,
                    &mut horizontal_bounds,
                    &mut child_dx,
                );
                assign_org_positions(
                    root_index,
                    0.0,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &y_positions,
                    &child_dx,
                    &mut positions,
                );
            }
            SceneStructure::LogicLeft => {
                compute_vertical_bounds(
                    root_index,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &metrics,
                    vertical_gap,
                    &mut vertical_bounds,
                    &mut child_dy,
                );
                assign_vertical_positions(
                    root_index,
                    0.0,
                    0.0,
                    -1.0,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &x_positions,
                    &child_dy,
                    &mut positions,
                );
            }
            SceneStructure::LogicRight | SceneStructure::Tree | SceneStructure::Unknown => {
                compute_vertical_bounds(
                    root_index,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &metrics,
                    vertical_gap,
                    &mut vertical_bounds,
                    &mut child_dy,
                );
                assign_vertical_positions(
                    root_index,
                    0.0,
                    0.0,
                    1.0,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &x_positions,
                    &child_dy,
                    &mut positions,
                );
            }
        }

        let mut detached_flags = vec![false; topic_count];
        for topic in ordered_topics.iter().flatten() {
            for detached_id in &topic.detached_child_ids {
                if let Some(&index) = index_by_id.get(detached_id.as_str()) {
                    detached_flags[index] = true;
                }
            }
        }

        // Detached topics are independent visual roots. Lay their attached
        // subtrees out below the main tree so native canvases can render them.
        let mut detached_leaf = positions
            .iter()
            .enumerate()
            .filter_map(|(index, position)| {
                position.map(|position| position.y + metrics[index].height / 2.0)
            })
            .fold(0.0_f32, f32::max)
            + vertical_gap * 3.0;
        for topic_index in 0..topic_count {
            if !detached_flags[topic_index] || positions[topic_index].is_some() {
                continue;
            }
            let Some(topic) = ordered_topics[topic_index] else {
                continue;
            };
            compute_vertical_bounds(
                topic_index,
                &ordered_topics,
                &index_by_id,
                collapsed,
                &metrics,
                vertical_gap,
                &mut vertical_bounds,
                &mut child_dy,
            );
            let bounds = vertical_bounds[topic_index].unwrap_or_default();
            if let Some(position) = stored_position(topic) {
                let root_x = x_positions.get(topic.depth).copied().unwrap_or(0.0);
                assign_vertical_positions(
                    topic_index,
                    position.x - root_x,
                    position.y,
                    1.0,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &x_positions,
                    &child_dy,
                    &mut positions,
                );
            } else {
                let base_y = detached_leaf - bounds.min_y;
                assign_vertical_positions(
                    topic_index,
                    0.0,
                    base_y,
                    1.0,
                    &ordered_topics,
                    &index_by_id,
                    collapsed,
                    &x_positions,
                    &child_dy,
                    &mut positions,
                );
                detached_leaf = base_y + bounds.max_y + vertical_gap;
            }
        }

        let mut nodes = Vec::with_capacity(topic_count);
        let mut node_index_by_topic = vec![None; topic_count];
        for (topic_index, id) in sheet.topic_order.iter().enumerate() {
            let (Some(topic), Some(position)) =
                (ordered_topics[topic_index], positions[topic_index])
            else {
                continue;
            };
            node_index_by_topic[topic_index] = Some(nodes.len());
            nodes.push(SceneLayoutNode {
                id: topic.id.clone(),
                parent_id: topic.parent_id.clone(),
                depth: topic.depth,
                rect: SceneRect {
                    x: position.x - metrics[topic_index].width / 2.0,
                    y: position.y - metrics[topic_index].height / 2.0,
                    width: metrics[topic_index].width,
                    height: metrics[topic_index].height,
                },
                detached: detached_flags[topic_index],
                collapsed: collapsed.contains(id),
            });
        }
        let mut edges = Vec::with_capacity(nodes.len().saturating_sub(1));
        for child in &nodes {
            let Some(parent_id) = child.parent_id.as_deref() else {
                continue;
            };
            if child.detached {
                continue;
            }
            let Some(&parent_topic_index) = index_by_id.get(parent_id) else {
                continue;
            };
            let Some(parent_node_index) = node_index_by_topic[parent_topic_index] else {
                continue;
            };
            let parent = &nodes[parent_node_index];
            edges.push(scene_edge(
                &parent.id,
                parent.rect,
                &child.id,
                child.rect,
                options.structure,
                options.connector,
            ));
        }

        let bounds = scene_bounds_from_rects(nodes.iter().map(|node| node.rect));
        Ok(Self {
            schema_version: 1,
            sheet_index,
            sheet_id: sheet.id.clone(),
            sheet_title: sheet.title.clone(),
            structure: options.structure,
            connector: options.connector,
            zoom,
            bounds,
            nodes,
            edges,
        })
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn into_scene(self, sheet: &MindmapSheet) -> MindmapScene {
        let nodes = self
            .nodes
            .into_iter()
            .map(|node| {
                let topic = sheet.topics.get(&node.id);
                SceneNode {
                    id: node.id,
                    parent_id: node.parent_id,
                    depth: node.depth,
                    title: topic.map(|topic| topic.title.clone()).unwrap_or_default(),
                    rect: node.rect,
                    detached: node.detached,
                    collapsed: node.collapsed,
                    style: topic.and_then(|topic| topic.opaque_fields.get("style").cloned()),
                    markers: topic
                        .map(|topic| marker_ids(&topic.opaque_fields))
                        .unwrap_or_default(),
                    has_notes: topic.is_some_and(|topic| topic.opaque_fields.contains_key("notes")),
                    href: topic
                        .and_then(|topic| topic.opaque_fields.get("href"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                }
            })
            .collect();
        MindmapScene {
            schema_version: self.schema_version,
            sheet_index: self.sheet_index,
            sheet_id: self.sheet_id,
            sheet_title: self.sheet_title,
            structure: self.structure,
            connector: self.connector,
            zoom: self.zoom,
            bounds: self.bounds,
            nodes,
            edges: self.edges,
        }
    }
}

impl MindmapScene {
    pub fn node(&self, id: &str) -> Option<&SceneNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Return the topmost node under a scene-space point.
    pub fn hit_test(&self, point: ScenePoint) -> Option<&SceneNode> {
        self.nodes
            .iter()
            .rev()
            .find(|node| node.rect.contains(point))
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

fn stored_position(topic: &MindmapTopic) -> Option<ScenePoint> {
    let position = topic.opaque_fields.get("position")?;
    let x = position.get("x")?.as_f64()?;
    let y = position.get("y")?.as_f64()?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(ScenePoint {
        x: x as f32,
        y: y as f32,
    })
}

fn marker_ids(fields: &Map<String, Value>) -> Vec<String> {
    fields
        .get("markers")
        .and_then(Value::as_array)
        .map(|markers| {
            markers
                .iter()
                .filter_map(|marker| {
                    marker
                        .get("markerId")
                        .or_else(|| marker.get("marker-id"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn node_metrics(topic: &MindmapTopic, zoom: f32) -> NodeMetrics {
    let chars = topic.title.chars().count().max(1) as f32;
    let width = (36.0 + chars * 7.2).clamp(MIN_NODE_WIDTH, MAX_NODE_WIDTH) * zoom;
    let lines = ((chars + 31.0) / 32.0).clamp(1.0, 3.0);
    let marker_row = if marker_ids(&topic.opaque_fields).is_empty() {
        0.0
    } else {
        14.0
    };
    let height = (NODE_HEIGHT + (lines - 1.0) * 18.0 + marker_row) * zoom;
    NodeMetrics { width, height }
}

fn axis_positions(extents: &[f32], gap: f32) -> Vec<f32> {
    let mut positions = vec![0.0; extents.len()];
    for depth in 1..positions.len() {
        positions[depth] =
            positions[depth - 1] + extents[depth - 1] / 2.0 + gap + extents[depth] / 2.0;
    }
    positions
}

#[allow(clippy::too_many_arguments)]
fn compute_vertical_bounds(
    root_index: usize,
    topics: &[Option<&MindmapTopic>],
    index_by_id: &HashMap<&str, usize>,
    collapsed: &BTreeSet<String>,
    metrics: &[NodeMetrics],
    gap: f32,
    bounds: &mut [Option<VerticalBounds>],
    child_dy: &mut [f32],
) {
    if bounds[root_index].is_some() {
        return;
    }
    let mut stack = vec![(root_index, false)];
    while let Some((topic_index, expanded)) = stack.pop() {
        if bounds[topic_index].is_some() {
            continue;
        }
        let Some(topic) = topics.get(topic_index).and_then(|topic| *topic) else {
            bounds[topic_index] = Some(VerticalBounds::default());
            continue;
        };
        let node_height = metrics[topic_index].height;
        if !expanded {
            if !collapsed.contains(&topic.id) {
                let mut has_child = false;
                for child_id in &topic.child_ids {
                    let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                        continue;
                    };
                    if topics.get(child_index).and_then(|topic| *topic).is_some() {
                        has_child = true;
                    }
                }
                if has_child {
                    stack.push((topic_index, true));
                    for child_id in topic.child_ids.iter().rev() {
                        let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                            continue;
                        };
                        if topics.get(child_index).and_then(|topic| *topic).is_some()
                            && bounds[child_index].is_none()
                        {
                            stack.push((child_index, false));
                        }
                    }
                    continue;
                }
            }
            bounds[topic_index] = Some(VerticalBounds {
                min_y: -node_height / 2.0,
                max_y: node_height / 2.0,
            });
            continue;
        }

        let mut total_height = 0.0_f32;
        let mut child_count = 0_usize;
        for child_id in &topic.child_ids {
            let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                continue;
            };
            if topics.get(child_index).and_then(|topic| *topic).is_none() {
                continue;
            }
            if let Some(child_bounds) = bounds[child_index] {
                total_height += child_bounds.height();
                child_count += 1;
            }
        }
        if child_count == 0 {
            bounds[topic_index] = Some(VerticalBounds {
                min_y: -node_height / 2.0,
                max_y: node_height / 2.0,
            });
            continue;
        }
        total_height += gap * child_count.saturating_sub(1) as f32;
        let mut cursor = -total_height / 2.0;
        for child_id in &topic.child_ids {
            let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                continue;
            };
            let Some(child_bounds) = bounds[child_index] else {
                continue;
            };
            child_dy[child_index] = cursor - child_bounds.min_y;
            cursor = cursor - child_bounds.min_y + child_bounds.max_y + gap;
        }
        bounds[topic_index] = Some(VerticalBounds {
            min_y: (-node_height / 2.0).min(-total_height / 2.0),
            max_y: (node_height / 2.0).max(total_height / 2.0),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn assign_vertical_positions(
    root_index: usize,
    base_x: f32,
    base_y: f32,
    direction: f32,
    topics: &[Option<&MindmapTopic>],
    index_by_id: &HashMap<&str, usize>,
    collapsed: &BTreeSet<String>,
    x_positions: &[f32],
    child_dy: &[f32],
    positions: &mut [Option<ScenePoint>],
) {
    let mut stack = vec![(root_index, base_y)];
    while let Some((topic_index, current_y)) = stack.pop() {
        let Some(topic) = topics.get(topic_index).and_then(|topic| *topic) else {
            continue;
        };
        let depth_x = x_positions.get(topic.depth).copied().unwrap_or(0.0);
        positions[topic_index] = Some(ScenePoint {
            x: base_x + direction * depth_x,
            y: current_y,
        });
        if collapsed.contains(&topic.id) {
            continue;
        }
        for child_id in topic.child_ids.iter().rev() {
            let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                continue;
            };
            if topics.get(child_index).and_then(|topic| *topic).is_none() {
                continue;
            }
            stack.push((child_index, current_y + child_dy[child_index]));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_horizontal_bounds(
    root_index: usize,
    topics: &[Option<&MindmapTopic>],
    index_by_id: &HashMap<&str, usize>,
    collapsed: &BTreeSet<String>,
    metrics: &[NodeMetrics],
    gap: f32,
    bounds: &mut [Option<HorizontalBounds>],
    child_dx: &mut [f32],
) {
    if bounds[root_index].is_some() {
        return;
    }
    let mut stack = vec![(root_index, false)];
    while let Some((topic_index, expanded)) = stack.pop() {
        if bounds[topic_index].is_some() {
            continue;
        }
        let Some(topic) = topics.get(topic_index).and_then(|topic| *topic) else {
            bounds[topic_index] = Some(HorizontalBounds::default());
            continue;
        };
        let node_width = metrics[topic_index].width;
        if !expanded {
            if !collapsed.contains(&topic.id) {
                let mut has_child = false;
                for child_id in &topic.child_ids {
                    let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                        continue;
                    };
                    if topics.get(child_index).and_then(|topic| *topic).is_some() {
                        has_child = true;
                    }
                }
                if has_child {
                    stack.push((topic_index, true));
                    for child_id in topic.child_ids.iter().rev() {
                        let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                            continue;
                        };
                        if topics.get(child_index).and_then(|topic| *topic).is_some()
                            && bounds[child_index].is_none()
                        {
                            stack.push((child_index, false));
                        }
                    }
                    continue;
                }
            }
            bounds[topic_index] = Some(HorizontalBounds {
                min_x: -node_width / 2.0,
                max_x: node_width / 2.0,
            });
            continue;
        }

        let mut total_width = 0.0_f32;
        let mut child_count = 0_usize;
        for child_id in &topic.child_ids {
            let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                continue;
            };
            if topics.get(child_index).and_then(|topic| *topic).is_none() {
                continue;
            }
            if let Some(child_bounds) = bounds[child_index] {
                total_width += child_bounds.width();
                child_count += 1;
            }
        }
        if child_count == 0 {
            bounds[topic_index] = Some(HorizontalBounds {
                min_x: -node_width / 2.0,
                max_x: node_width / 2.0,
            });
            continue;
        }
        total_width += gap * child_count.saturating_sub(1) as f32;
        let mut cursor = -total_width / 2.0;
        for child_id in &topic.child_ids {
            let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                continue;
            };
            let Some(child_bounds) = bounds[child_index] else {
                continue;
            };
            child_dx[child_index] = cursor - child_bounds.min_x;
            cursor = cursor - child_bounds.min_x + child_bounds.max_x + gap;
        }
        bounds[topic_index] = Some(HorizontalBounds {
            min_x: (-node_width / 2.0).min(-total_width / 2.0),
            max_x: (node_width / 2.0).max(total_width / 2.0),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn assign_org_positions(
    root_index: usize,
    base_x: f32,
    topics: &[Option<&MindmapTopic>],
    index_by_id: &HashMap<&str, usize>,
    collapsed: &BTreeSet<String>,
    y_positions: &[f32],
    child_dx: &[f32],
    positions: &mut [Option<ScenePoint>],
) {
    let mut stack = vec![(root_index, base_x)];
    while let Some((topic_index, current_x)) = stack.pop() {
        let Some(topic) = topics.get(topic_index).and_then(|topic| *topic) else {
            continue;
        };
        let depth_y = y_positions.get(topic.depth).copied().unwrap_or(0.0);
        positions[topic_index] = Some(ScenePoint {
            x: current_x,
            y: depth_y,
        });
        if collapsed.contains(&topic.id) {
            continue;
        }
        for child_id in topic.child_ids.iter().rev() {
            let Some(&child_index) = index_by_id.get(child_id.as_str()) else {
                continue;
            };
            if topics.get(child_index).and_then(|topic| *topic).is_none() {
                continue;
            }
            stack.push((child_index, current_x + child_dx[child_index]));
        }
    }
}

fn scene_edge(
    parent_id: &str,
    parent_rect: SceneRect,
    child_id: &str,
    child_rect: SceneRect,
    structure: SceneStructure,
    connector: SceneConnectorKind,
) -> SceneEdge {
    let _ = connector;
    if structure == SceneStructure::OrgChart {
        return SceneEdge {
            parent_id: parent_id.to_owned(),
            child_id: child_id.to_owned(),
            start: ScenePoint {
                x: parent_rect.x + parent_rect.width / 2.0,
                y: parent_rect.y + parent_rect.height,
            },
            end: ScenePoint {
                x: child_rect.x + child_rect.width / 2.0,
                y: child_rect.y,
            },
        };
    }
    if child_rect.x < parent_rect.x {
        SceneEdge {
            parent_id: parent_id.to_owned(),
            child_id: child_id.to_owned(),
            start: ScenePoint {
                x: parent_rect.x,
                y: parent_rect.y + parent_rect.height / 2.0,
            },
            end: ScenePoint {
                x: child_rect.x + child_rect.width,
                y: child_rect.y + child_rect.height / 2.0,
            },
        }
    } else {
        SceneEdge {
            parent_id: parent_id.to_owned(),
            child_id: child_id.to_owned(),
            start: ScenePoint {
                x: parent_rect.x + parent_rect.width,
                y: parent_rect.y + parent_rect.height / 2.0,
            },
            end: ScenePoint {
                x: child_rect.x,
                y: child_rect.y + child_rect.height / 2.0,
            },
        }
    }
}

fn scene_bounds_from_rects(rects: impl Iterator<Item = SceneRect>) -> SceneRect {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for rect in rects {
        min_x = min_x.min(rect.x);
        min_y = min_y.min(rect.y);
        max_x = max_x.max(rect.x + rect.width);
        max_y = max_y.max(rect.y + rect.height);
    }
    if !min_x.is_finite() {
        return SceneRect::default();
    }
    SceneRect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: &str = r#"[
      {
        "id": "sheet",
        "title": "Scene",
        "rootTopic": {
          "id": "root",
          "title": "Root",
          "structureClass": "org.xmind.ui.logic.right",
          "children": {"attached": [
            {"id": "a", "title": "Alpha", "style": {"id": "s"}},
            {"id": "b", "title": "Beta", "markers": [{"markerId": "priority-1"}]}
          ]}
        }
      }
    ]"#;

    #[test]
    fn scene_is_serializable_and_hit_testable() {
        let document = MindmapDocument::from_content_json(CONTENT).unwrap();
        let scene = MindmapScene::from_document(
            &document,
            0,
            &BTreeSet::new(),
            SceneLayoutOptions::default(),
        )
        .unwrap();
        assert_eq!(scene.schema_version, 1);
        assert_eq!(scene.nodes.len(), 3);
        assert_eq!(scene.edges.len(), 2);
        let a = scene.node("a").unwrap();
        let hit = scene
            .hit_test(ScenePoint {
                x: a.rect.x + 1.0,
                y: a.rect.y + 1.0,
            })
            .unwrap();
        assert_eq!(hit.id, "a");
        let json = scene.to_json().unwrap();
        let decoded: MindmapScene = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, scene);
    }

    #[test]
    fn compact_layout_wire_omits_unrendered_topic_metadata() {
        let document = MindmapDocument::from_content_json(CONTENT).unwrap();
        let layout = MindmapSceneLayout::from_document(
            &document,
            0,
            &BTreeSet::new(),
            SceneLayoutOptions::default(),
        )
        .unwrap();
        let json = layout.to_json().unwrap();
        let decoded: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded["sheetId"], "sheet");
        assert_eq!(decoded["nodes"].as_array().unwrap().len(), 3);
        for node in decoded["nodes"].as_array().unwrap() {
            assert!(node.get("id").is_some());
            assert!(node.get("rect").is_some());
            assert!(node.get("title").is_none());
            assert!(node.get("style").is_none());
            assert!(node.get("markers").is_none());
            assert!(node.get("hasNotes").is_none());
        }
    }

    fn deep_chain_document(nodes: usize) -> MindmapDocument {
        let mut topics = std::collections::BTreeMap::new();
        let mut topic_order = Vec::with_capacity(nodes);
        for index in 0..nodes {
            let id = format!("topic-{index:05}");
            let child_ids = if index + 1 < nodes {
                vec![format!("topic-{:05}", index + 1)]
            } else {
                Vec::new()
            };
            let parent_id = index
                .checked_sub(1)
                .map(|parent| format!("topic-{parent:05}"));
            topics.insert(
                id.clone(),
                MindmapTopic {
                    sheet_index: 0,
                    id: id.clone(),
                    title: format!("Topic {index}"),
                    parent_id,
                    depth: index,
                    child_ids,
                    detached_child_ids: Vec::new(),
                    opaque_fields: Map::new(),
                    search_title: String::new(),
                    search_id: String::new(),
                },
            );
            topic_order.push(id);
        }
        MindmapDocument {
            sheets: vec![MindmapSheet {
                index: 0,
                id: "sheet".to_string(),
                title: "Deep".to_string(),
                root_topic_id: "topic-00000".to_string(),
                topics,
                topic_order,
                opaque_fields: Map::new(),
            }],
        }
    }

    #[test]
    fn deep_chain_layout_is_linear_and_bounded() {
        use std::time::{Duration, Instant};

        for nodes in [500usize, 20_000] {
            let document = deep_chain_document(nodes);
            let started = Instant::now();
            let scene = MindmapScene::from_document(
                &document,
                0,
                &BTreeSet::new(),
                SceneLayoutOptions::default(),
            )
            .unwrap();
            let elapsed = started.elapsed();
            eprintln!(
                "mindmap-scene deep_chain nodes={} layout_ms={:.3}",
                scene.nodes.len(),
                elapsed.as_secs_f64() * 1_000.0
            );
            assert_eq!(scene.nodes.len(), nodes);
            assert_eq!(scene.edges.len(), nodes - 1);
            assert!(
                elapsed < Duration::from_secs(2),
                "{nodes}-node deep chain layout took {elapsed:?}; expected linear time"
            );
        }
    }

    #[test]
    fn collapse_hides_descendants_and_their_edges() {
        let document = MindmapDocument::from_content_json(CONTENT).unwrap();
        let mut collapsed = BTreeSet::new();
        collapsed.insert("root".to_string());
        let scene =
            MindmapScene::from_document(&document, 0, &collapsed, SceneLayoutOptions::default())
                .unwrap();
        assert_eq!(scene.nodes.len(), 1);
        assert!(scene.edges.is_empty());
        assert!(scene.nodes[0].collapsed);
    }
}
