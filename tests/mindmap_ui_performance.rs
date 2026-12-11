use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use kite_core::mindmap::XmindPackage;
use kite_core::mindmap_ffi::MindmapGraphStructureDto;
use kite_core::mindmap_ui_model::{
    MINDMAP_CANVAS_OVERSCAN, MINDMAP_OUTLINE_SEARCH_LIMIT, MindmapSceneIndex, MindmapTree,
    MindmapViewport,
};
use serde_json::json;
use sha2::{Digest, Sha256};

const CAPABILITY_FIXTURE: &str = "tests/fixtures/mindmap/kite-rust-gpui-capability.xmind";
const CAPABILITY_SHA256: &str = "46030710c6396bd99a322c67c1f048d1820dde2abdf751bfc9c4678ed1a93a8e";

fn fixture_path(relative: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn synthetic_tree(total_nodes: usize) -> MindmapTree {
    let children = (1..total_nodes)
        .map(|index| json!({"id": format!("topic-{index:04}"), "title": format!("Topic {index:04}")}))
        .collect::<Vec<_>>();
    let content = json!([{
        "id": "sheet",
        "rootTopic": {
            "id": "root",
            "title": "Synthetic 5000",
            "children": {"attached": children}
        }
    }]);
    MindmapTree::from_content_json(&content.to_string()).expect("parse synthetic tree")
}

fn count_visible(
    layout: &kite_core::mindmap_ui_model::MindmapLayout,
    canvas_width: f32,
    canvas_height: f32,
    pan_x: f32,
    pan_y: f32,
) -> usize {
    let viewport = MindmapViewport::from_canvas(
        canvas_width,
        canvas_height,
        layout,
        pan_x,
        pan_y,
        MINDMAP_CANVAS_OVERSCAN,
    );
    layout
        .nodes
        .iter()
        .filter(|node| {
            viewport.intersects_rect(node.center_x, node.center_y, node.width, node.height)
        })
        .count()
}

fn count_visible_indexed(
    layout: &kite_core::mindmap_ui_model::MindmapLayout,
    index: &MindmapSceneIndex,
    visible: &mut Vec<usize>,
    canvas_width: f32,
    canvas_height: f32,
    pan_x: f32,
    pan_y: f32,
) -> usize {
    let viewport = MindmapViewport::from_canvas(
        canvas_width,
        canvas_height,
        layout,
        pan_x,
        pan_y,
        MINDMAP_CANVAS_OVERSCAN,
    );
    index.collect_visible_node_indices(layout, &viewport, visible);
    visible.len()
}

fn percentile_95(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[(samples.len() * 95).div_ceil(100).saturating_sub(1)]
}

#[test]
fn capability_fixture_is_culling_ready_within_two_seconds_on_the_model_path() {
    let path = fixture_path(CAPABILITY_FIXTURE);
    let bytes = fs::read(&path).expect("read capability fixture");
    let digest = format!("{:x}", Sha256::digest(&bytes));
    assert_eq!(digest, CAPABILITY_SHA256, "fixture hash changed");

    let started = Instant::now();
    let package = XmindPackage::open(&path).expect("open capability fixture");
    let content = serde_json::to_string(package.content()).expect("serialize content");
    let tree = MindmapTree::from_content_json(&content).expect("parse capability tree");
    let layout = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 0.82);
    let elapsed = started.elapsed();
    assert_eq!(tree.topics.len(), 3_019);
    assert!(count_visible(&layout, 1180.0, 760.0, 0.0, 0.0) > 0);
    eprintln!(
        "mindmap-ui-model capability nodes={} layout_nodes={} parse_layout_ms={:.3}",
        tree.topics.len(),
        layout.nodes.len(),
        elapsed.as_secs_f64() * 1_000.0
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "model-side open/layout exceeded the 2s allocation: {elapsed:?}"
    );
}

#[test]
fn search_is_canonical_preorder_and_materialization_is_bounded() {
    let tree = synthetic_tree(300);
    let collapsed = BTreeSet::new();
    let matches = tree.outline_snapshot("Topic", &collapsed);
    assert_eq!(matches.rows.len(), MINDMAP_OUTLINE_SEARCH_LIMIT);
    assert_eq!(matches.total_matches, 299);
    assert!(matches.truncated);
    assert_eq!(matches.rows[0].id, "topic-0001");
    assert_eq!(
        matches.rows.last().map(|row| row.id.as_str()),
        Some("topic-0080")
    );

    let all = tree.outline_snapshot("", &collapsed);
    assert_eq!(all.rows[0].id, "root");
    assert_eq!(all.rows[1].id, "topic-0001");
    assert!(!all.truncated);
}

#[test]
fn collapsed_descendants_are_absent_from_canvas_layout() {
    let content = json!([{
        "id": "sheet",
        "rootTopic": {
            "id": "root",
            "title": "Root",
            "children": {"attached": [{
                "id": "branch",
                "title": "Branch",
                "children": {"attached": [
                    {"id": "leaf-1", "title": "Leaf 1"},
                    {"id": "leaf-2", "title": "Leaf 2"}
                ]}
            }]}
        }
    }]);
    let tree = MindmapTree::from_content_json(&content.to_string()).expect("parse tree");
    let collapsed = BTreeSet::from(["branch".to_string()]);
    let layout = tree.layout(&collapsed, MindmapGraphStructureDto::LogicRight, 1.0);
    assert!(layout.node("root").is_some());
    assert!(layout.node("branch").is_some());
    assert!(layout.node("leaf-1").is_none());
    assert!(layout.node("leaf-2").is_none());
}

#[test]
fn five_thousand_nodes_remain_visible_and_culling_meets_frame_budgets() {
    let started = Instant::now();
    let tree = synthetic_tree(5_000);
    let layout = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 0.82);
    let open_elapsed = started.elapsed();
    assert_eq!(layout.nodes.len(), 5_000);
    let index = MindmapSceneIndex::new(&layout);
    let mut visible_indices = Vec::new();
    let initial_visible = count_visible_indexed(
        &layout,
        &index,
        &mut visible_indices,
        1180.0,
        760.0,
        0.0,
        0.0,
    );
    assert!(initial_visible > 0, "5000-node canvas must not be blank");
    let allocation_capacity = visible_indices.capacity();

    for (target_visible, budget_ms) in [(500usize, 16.7), (2_000usize, 33.0)] {
        let ratio = target_visible as f32 / layout.nodes.len() as f32;
        let canvas_height = (layout.height * ratio).max(200.0);
        let mut samples = Vec::with_capacity(120);
        let mut rendered_peak = 0usize;
        let mut rendered_min = usize::MAX;
        for frame in 0..120 {
            let progress = frame as f32 / 119.0;
            let pan_y = (progress - 0.5) * layout.height.max(1.0);
            let started = Instant::now();
            let rendered = count_visible_indexed(
                &layout,
                &index,
                &mut visible_indices,
                1180.0,
                canvas_height,
                0.0,
                pan_y,
            );
            rendered_peak = rendered_peak.max(rendered);
            rendered_min = rendered_min.min(rendered);
            samples.push(started.elapsed().as_secs_f64() * 1_000.0);
        }
        let p95 = percentile_95(samples);
        eprintln!(
            "mindmap-ui-model culling target_visible={target_visible} rendered_min={rendered_min} rendered_peak={rendered_peak} p95_ms={p95:.4}"
        );
        assert!(
            p95 <= budget_ms,
            "culling p95 {p95:.4}ms exceeded {budget_ms}ms"
        );
        assert!(
            rendered_peak >= target_visible * 8 / 10,
            "viewport only reached {rendered_peak} rendered nodes for a ~{target_visible}-node window"
        );
        assert!(
            rendered_peak <= target_visible + 20,
            "viewport rendered {rendered_peak} nodes for a ~{target_visible}-node window"
        );
    }
    assert!(
        visible_indices.capacity() >= allocation_capacity,
        "viewport query unexpectedly discarded its reusable allocation"
    );
    assert!(
        open_elapsed < Duration::from_secs(10),
        "5000-node synthetic model setup took {open_elapsed:?}"
    );
}
