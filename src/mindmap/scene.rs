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

        let mut positions = BTreeMap::new();
        match options.structure {
            SceneStructure::MindMap => layout_mindmap(
                root,
                &sheet.topics,
                collapsed,
                &metrics,
                &x_positions,
                zoom,
                &mut positions,
            ),
            SceneStructure::OrgChart => {
                let mut next_leaf = 0.0;
                layout_org_chart(
                    root,
                    &sheet.topics,
                    collapsed,
                    &metrics,
                    &y_positions,
                    zoom,
                    &mut next_leaf,
                    &mut positions,
                );
            }
            SceneStructure::LogicLeft => {
                let mut next_leaf = 0.0;
                layout_vertical(
                    root,
                    &sheet.topics,
                    collapsed,
                    &metrics,
                    &x_positions,
                    -1.0,
                    zoom,
                    &mut next_leaf,
                    &mut positions,
                );
            }
            SceneStructure::LogicRight | SceneStructure::Tree | SceneStructure::Unknown => {
                let mut next_leaf = 0.0;
                layout_vertical(
                    root,
                    &sheet.topics,
                    collapsed,
                    &metrics,
                    &x_positions,
                    1.0,
                    zoom,
                    &mut next_leaf,
                    &mut positions,
                );
            }
        }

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
            layout_vertical(
                topic,
                &sheet.topics,
                collapsed,
                &metrics,
                &x_positions,
                1.0,
                zoom,
                &mut detached_leaf,
                &mut positions,
            );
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
    next_leaf: &mut f32,
    positions: &mut BTreeMap<String, ScenePoint>,
) -> f32 {
    let children = visible_children(topic, topics, collapsed);
    let height = metrics
        .get(&topic.id)
        .map(|metrics| metrics.height)
        .unwrap_or(NODE_HEIGHT * zoom);
    let y = if children.is_empty() {
        let y = *next_leaf;
        *next_leaf += height + VERTICAL_GAP * zoom;
        y
    } else {
        let ys = children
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
                    next_leaf,
                    positions,
                )
            })
            .collect::<Vec<_>>();
        (ys.first().copied().unwrap_or(0.0) + ys.last().copied().unwrap_or(0.0)) / 2.0
    };
    positions.insert(
        topic.id.clone(),
        ScenePoint {
            x: x_positions.get(topic.depth).copied().unwrap_or(0.0) * direction,
            y,
        },
    );
    y
}

#[allow(clippy::too_many_arguments)]
fn layout_mindmap(
    root: &MindmapTopic,
    topics: &BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
    metrics: &BTreeMap<String, NodeMetrics>,
    x_positions: &[f32],
    zoom: f32,
    positions: &mut BTreeMap<String, ScenePoint>,
) {
    positions.insert(root.id.clone(), ScenePoint { x: 0.0, y: 0.0 });
    let children = visible_children(root, topics, collapsed);
    if children.is_empty() {
        return;
    }

    let split = children.len().div_ceil(2);
    for (direction, side_children) in [(1.0, &children[..split]), (-1.0, &children[split..])] {
        if side_children.is_empty() {
            continue;
        }
        let mut next_leaf = 0.0;
        let mut side_ids = Vec::new();
        for child in side_children {
            layout_vertical(
                child,
                topics,
                collapsed,
                metrics,
                x_positions,
                direction,
                zoom,
                &mut next_leaf,
                positions,
            );
            collect_visible_subtree(child, topics, collapsed, &mut side_ids);
        }
        let (min_y, max_y) = side_ids
            .iter()
            .filter_map(|id| positions.get(id))
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), point| {
                (min.min(point.y), max.max(point.y))
            });
        let center = if min_y.is_finite() {
            (min_y + max_y) / 2.0
        } else {
            0.0
        };
        for id in side_ids {
            if let Some(position) = positions.get_mut(&id) {
                position.y -= center;
            }
        }
    }
}

fn collect_visible_subtree(
    topic: &MindmapTopic,
    topics: &BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
    output: &mut Vec<String>,
) {
    output.push(topic.id.clone());
    for child in visible_children(topic, topics, collapsed) {
        collect_visible_subtree(child, topics, collapsed, output);
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_org_chart(
    topic: &MindmapTopic,
    topics: &BTreeMap<String, MindmapTopic>,
    collapsed: &BTreeSet<String>,
    metrics: &BTreeMap<String, NodeMetrics>,
    y_positions: &[f32],
    zoom: f32,
    next_leaf: &mut f32,
    positions: &mut BTreeMap<String, ScenePoint>,
) -> f32 {
    let children = visible_children(topic, topics, collapsed);
    let width = metrics
        .get(&topic.id)
        .map(|metrics| metrics.width)
        .unwrap_or(MIN_NODE_WIDTH * zoom);
    let x = if children.is_empty() {
        let x = *next_leaf + width / 2.0;
        *next_leaf += width + HORIZONTAL_GAP * zoom;
        x
    } else {
        let xs = children
            .into_iter()
            .map(|child| {
                layout_org_chart(
                    child,
                    topics,
                    collapsed,
                    metrics,
                    y_positions,
                    zoom,
                    next_leaf,
                    positions,
                )
            })
            .collect::<Vec<_>>();
        (xs.first().copied().unwrap_or(0.0) + xs.last().copied().unwrap_or(0.0)) / 2.0
    };
    positions.insert(
        topic.id.clone(),
        ScenePoint {
            x,
            y: y_positions.get(topic.depth).copied().unwrap_or(0.0),
        },
    );
    x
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
