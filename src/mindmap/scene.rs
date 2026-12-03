//! Platform-neutral scene protocol, deterministic layout, and hit testing.
//!
//! Native renderers consume this contract instead of reimplementing tree or
//! layout rules. The protocol contains no SwiftUI, AppKit, or GPUI types.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use super::document::{MindmapDocument, MindmapTopic};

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

#[derive(Debug, Default)]
struct SubtreeLayout {
    positions: BTreeMap<String, ScenePoint>,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl SubtreeLayout {
    fn include_node(
        &mut self,
        topic: &MindmapTopic,
        position: ScenePoint,
        metrics: &BTreeMap<String, NodeMetrics>,
    ) {
        let node_metrics = metrics.get(&topic.id).copied().unwrap_or(NodeMetrics {
            width: MIN_NODE_WIDTH,
            height: NODE_HEIGHT,
        });
        if self.positions.is_empty() {
            self.min_x = position.x - node_metrics.width / 2.0;
            self.max_x = position.x + node_metrics.width / 2.0;
            self.min_y = position.y - node_metrics.height / 2.0;
            self.max_y = position.y + node_metrics.height / 2.0;
        } else {
            self.min_x = self.min_x.min(position.x - node_metrics.width / 2.0);
            self.max_x = self.max_x.max(position.x + node_metrics.width / 2.0);
            self.min_y = self.min_y.min(position.y - node_metrics.height / 2.0);
            self.max_y = self.max_y.max(position.y + node_metrics.height / 2.0);
        }
        self.positions.insert(topic.id.clone(), position);
    }

    fn merge(&mut self, mut other: Self) {
        if other.positions.is_empty() {
            return;
        }
        if self.positions.is_empty() {
            self.min_x = other.min_x;
            self.min_y = other.min_y;
            self.max_x = other.max_x;
            self.max_y = other.max_y;
        } else {
            self.min_x = self.min_x.min(other.min_x);
            self.min_y = self.min_y.min(other.min_y);
            self.max_x = self.max_x.max(other.max_x);
            self.max_y = self.max_y.max(other.max_y);
        }
        self.positions.append(&mut other.positions);
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        if self.positions.is_empty() {
            return;
        }
        for position in self.positions.values_mut() {
            position.x += dx;
            position.y += dy;
        }
        self.min_x += dx;
        self.max_x += dx;
        self.min_y += dy;
        self.max_y += dy;
    }

    fn width(&self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            self.max_x - self.min_x
        }
    }

    fn height(&self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            self.max_y - self.min_y
        }
    }

    fn center_y(&self) -> f32 {
        if self.positions.is_empty() {
            0.0
        } else {
            (self.min_y + self.max_y) / 2.0
        }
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
        let metrics = sheet
            .topics
            .iter()
            .map(|(id, topic)| (id.clone(), node_metrics(topic, zoom)))
            .collect::<BTreeMap<_, _>>();
        let x_positions = depth_x_positions(&sheet.topics, &metrics, HORIZONTAL_GAP * zoom);
        let y_positions = depth_y_positions(&sheet.topics, &metrics, ORG_ROW_GAP * zoom);

        let mut layout = match options.structure {
            SceneStructure::MindMap => {
                layout_mindmap(root, &sheet.topics, collapsed, &metrics, &x_positions, zoom)
            }
            SceneStructure::OrgChart => {
                layout_org_chart(root, &sheet.topics, collapsed, &metrics, &y_positions, zoom)
            }
            SceneStructure::LogicLeft => layout_vertical(
                root,
                &sheet.topics,
                collapsed,
                &metrics,
                &x_positions,
                -1.0,
                zoom,
            ),
            SceneStructure::LogicRight | SceneStructure::Tree | SceneStructure::Unknown => {
                layout_vertical(
                    root,
                    &sheet.topics,
                    collapsed,
                    &metrics,
                    &x_positions,
                    1.0,
                    zoom,
                )
            }
        };
        let mut positions = std::mem::take(&mut layout.positions);

        // Detached topics are independent visual roots. Lay their subtrees out
        // below the attached tree so native canvases can still render them.
        let detached_ids = sheet
            .topics
            .values()
            .flat_map(|topic| topic.detached_child_ids.iter())
            .collect::<BTreeSet<_>>();
        let mut detached_leaf = positions
            .iter()
            .map(|(id, position)| {
                position.y
                    + metrics
                        .get(id)
                        .map(|metrics| metrics.height / 2.0)
                        .unwrap_or(0.0)
            })
            .fold(0.0_f32, f32::max)
            + VERTICAL_GAP * zoom * 3.0;
        for id in &sheet.topic_order {
            if positions.contains_key(id) || !detached_ids.contains(id) {
                continue;
            }
            let Some(topic) = sheet.topics.get(id) else {
                continue;
            };
            let mut detached = layout_vertical(
                topic,
                &sheet.topics,
                collapsed,
                &metrics,
                &x_positions,
                1.0,
                zoom,
            );
            if let Some(position) = stored_position(topic)
                && let Some(current) = detached.positions.get(id)
            {
                detached.shift(position.x - current.x, position.y - current.y);
            } else {
                detached.shift(0.0, detached_leaf - detached.min_y);
                detached_leaf = detached.max_y + VERTICAL_GAP * zoom;
            }
            positions.append(&mut detached.positions);
        }

        let mut nodes = Vec::with_capacity(positions.len());
        for id in &sheet.topic_order {
            let (Some(topic), Some(position), Some(metrics)) =
                (sheet.topics.get(id), positions.get(id), metrics.get(id))
            else {
                continue;
            };
            let detached = topic.parent_id.as_deref().is_some_and(|parent_id| {
                sheet
                    .topics
                    .get(parent_id)
                    .is_some_and(|parent| parent.detached_child_ids.contains(id))
            });
            nodes.push(scene_node(
                topic,
                *position,
                *metrics,
                detached,
                collapsed.contains(id),
            ));
        }
        let node_index = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id.as_str(), index))
            .collect::<BTreeMap<_, _>>();

        let mut edges = Vec::new();
        for node in &nodes {
            let Some(parent_id) = node.parent_id.as_deref() else {
                continue;
            };
            if node.detached {
                continue;
            }
            let (Some(parent_index), Some(child_index)) =
                (node_index.get(parent_id), node_index.get(node.id.as_str()))
            else {
                continue;
            };
            let parent = &nodes[*parent_index];
            let child = &nodes[*child_index];
            edges.push(scene_edge(
                parent,
                child,
                options.structure,
                options.connector,
            ));
        }

        let bounds = scene_bounds(&nodes);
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

fn visible_children<'a>(
    topic: &MindmapTopic,
    topics: &'a BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
) -> Vec<&'a MindmapTopic> {
    if collapsed.contains(&topic.id) {
        return Vec::new();
    }
    topic
        .child_ids
        .iter()
        .filter_map(|id| topics.get(id))
        .collect()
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

fn depth_x_positions(
    topics: &BTreeMap<String, MindmapTopic>,
    metrics: &BTreeMap<String, NodeMetrics>,
    horizontal_gap: f32,
) -> Vec<f32> {
    let max_depth = topics.values().map(|topic| topic.depth).max().unwrap_or(0);
    let mut widths = vec![MIN_NODE_WIDTH; max_depth + 1];
    for (id, topic) in topics {
        if let Some(metrics) = metrics.get(id) {
            widths[topic.depth] = widths[topic.depth].max(metrics.width);
        }
    }
    let mut positions = vec![0.0; max_depth + 1];
    for depth in 1..positions.len() {
        positions[depth] =
            positions[depth - 1] + widths[depth - 1] / 2.0 + horizontal_gap + widths[depth] / 2.0;
    }
    positions
}

fn depth_y_positions(
    topics: &BTreeMap<String, MindmapTopic>,
    metrics: &BTreeMap<String, NodeMetrics>,
    vertical_gap: f32,
) -> Vec<f32> {
    let max_depth = topics.values().map(|topic| topic.depth).max().unwrap_or(0);
    let mut heights = vec![NODE_HEIGHT; max_depth + 1];
    for (id, topic) in topics {
        if let Some(metrics) = metrics.get(id) {
            heights[topic.depth] = heights[topic.depth].max(metrics.height);
        }
    }
    let mut positions = vec![0.0; max_depth + 1];
    for depth in 1..positions.len() {
        positions[depth] =
            positions[depth - 1] + heights[depth - 1] / 2.0 + vertical_gap + heights[depth] / 2.0;
    }
    positions
}

#[allow(clippy::too_many_arguments)]
fn layout_vertical(
    topic: &MindmapTopic,
    topics: &BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
    metrics: &BTreeMap<String, NodeMetrics>,
    x_positions: &[f32],
    direction: f32,
    zoom: f32,
) -> SubtreeLayout {
    let children = visible_children(topic, topics, collapsed)
        .into_iter()
        .map(|child| {
            layout_vertical(
                child,
                topics,
                collapsed,
                metrics,
                x_positions,
                direction,
                zoom,
            )
        })
        .collect::<Vec<_>>();
    let mut layout = stack_vertical_layouts(children, VERTICAL_GAP * zoom);
    layout.include_node(
        topic,
        ScenePoint {
            x: x_positions.get(topic.depth).copied().unwrap_or(0.0) * direction,
            y: 0.0,
        },
        metrics,
    );
    layout
}

fn stack_vertical_layouts(children: Vec<SubtreeLayout>, gap: f32) -> SubtreeLayout {
    let mut output = SubtreeLayout::default();
    if children.is_empty() {
        return output;
    }
    let total_height = children.iter().map(SubtreeLayout::height).sum::<f32>()
        + gap * children.len().saturating_sub(1) as f32;
    let mut cursor = -total_height / 2.0;
    for mut child in children {
        child.shift(0.0, cursor - child.min_y);
        cursor = child.max_y + gap;
        output.merge(child);
    }
    output
}

#[allow(clippy::too_many_arguments)]
fn layout_mindmap(
    root: &MindmapTopic,
    topics: &BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
    metrics: &BTreeMap<String, NodeMetrics>,
    x_positions: &[f32],
    zoom: f32,
) -> SubtreeLayout {
    let mut output = SubtreeLayout::default();
    let children = visible_children(root, topics, collapsed);
    let split = children.len().div_ceil(2);
    for (direction, side_children) in [(1.0, &children[..split]), (-1.0, &children[split..])] {
        let mut side = stack_vertical_layouts(
            side_children
                .iter()
                .map(|child| {
                    layout_vertical(
                        child,
                        topics,
                        collapsed,
                        metrics,
                        x_positions,
                        direction,
                        zoom,
                    )
                })
                .collect(),
            VERTICAL_GAP * zoom,
        );
        if !side.positions.is_empty() {
            side.shift(0.0, -side.center_y());
            output.merge(side);
        }
    }
    output.include_node(root, ScenePoint { x: 0.0, y: 0.0 }, metrics);
    output
}

#[allow(clippy::too_many_arguments)]
fn layout_org_chart(
    topic: &MindmapTopic,
    topics: &BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
    metrics: &BTreeMap<String, NodeMetrics>,
    y_positions: &[f32],
    zoom: f32,
) -> SubtreeLayout {
    let children = visible_children(topic, topics, collapsed)
        .into_iter()
        .map(|child| layout_org_chart(child, topics, collapsed, metrics, y_positions, zoom))
        .collect::<Vec<_>>();
    let mut layout = stack_horizontal_layouts(children, HORIZONTAL_GAP * zoom);
    layout.include_node(
        topic,
        ScenePoint {
            x: 0.0,
            y: y_positions.get(topic.depth).copied().unwrap_or(0.0),
        },
        metrics,
    );
    layout
}

fn stack_horizontal_layouts(children: Vec<SubtreeLayout>, gap: f32) -> SubtreeLayout {
    let mut output = SubtreeLayout::default();
    if children.is_empty() {
        return output;
    }
    let total_width = children.iter().map(SubtreeLayout::width).sum::<f32>()
        + gap * children.len().saturating_sub(1) as f32;
    let mut cursor = -total_width / 2.0;
    for mut child in children {
        child.shift(cursor - child.min_x, 0.0);
        cursor = child.max_x + gap;
        output.merge(child);
    }
    output
}

fn scene_node(
    topic: &MindmapTopic,
    position: ScenePoint,
    metrics: NodeMetrics,
    detached: bool,
    collapsed: bool,
) -> SceneNode {
    SceneNode {
        id: topic.id.clone(),
        parent_id: topic.parent_id.clone(),
        depth: topic.depth,
        title: topic.title.clone(),
        rect: SceneRect {
            x: position.x - metrics.width / 2.0,
            y: position.y - metrics.height / 2.0,
            width: metrics.width,
            height: metrics.height,
        },
        detached,
        collapsed,
        style: topic.opaque_fields.get("style").cloned(),
        markers: marker_ids(&topic.opaque_fields),
        has_notes: topic.opaque_fields.contains_key("notes"),
        href: topic
            .opaque_fields
            .get("href")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    }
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

fn scene_edge(
    parent: &SceneNode,
    child: &SceneNode,
    structure: SceneStructure,
    connector: SceneConnectorKind,
) -> SceneEdge {
    let _ = connector;
    if structure == SceneStructure::OrgChart {
        return SceneEdge {
            parent_id: parent.id.clone(),
            child_id: child.id.clone(),
            start: ScenePoint {
                x: parent.rect.x + parent.rect.width / 2.0,
                y: parent.rect.y + parent.rect.height,
            },
            end: ScenePoint {
                x: child.rect.x + child.rect.width / 2.0,
                y: child.rect.y,
            },
        };
    }
    if child.rect.x < parent.rect.x {
        SceneEdge {
            parent_id: parent.id.clone(),
            child_id: child.id.clone(),
            start: ScenePoint {
                x: parent.rect.x,
                y: parent.rect.y + parent.rect.height / 2.0,
            },
            end: ScenePoint {
                x: child.rect.x + child.rect.width,
                y: child.rect.y + child.rect.height / 2.0,
            },
        }
    } else {
        SceneEdge {
            parent_id: parent.id.clone(),
            child_id: child.id.clone(),
            start: ScenePoint {
                x: parent.rect.x + parent.rect.width,
                y: parent.rect.y + parent.rect.height / 2.0,
            },
            end: ScenePoint {
                x: child.rect.x,
                y: child.rect.y + child.rect.height / 2.0,
            },
        }
    }
}

fn scene_bounds(nodes: &[SceneNode]) -> SceneRect {
    let Some(first) = nodes.first() else {
        return SceneRect::default();
    };
    let mut min_x = first.rect.x;
    let mut min_y = first.rect.y;
    let mut max_x = first.rect.x + first.rect.width;
    let mut max_y = first.rect.y + first.rect.height;
    for node in nodes.iter().skip(1) {
        min_x = min_x.min(node.rect.x);
        min_y = min_y.min(node.rect.y);
        max_x = max_x.max(node.rect.x + node.rect.width);
        max_y = max_y.max(node.rect.y + node.rect.height);
    }
    SceneRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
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
