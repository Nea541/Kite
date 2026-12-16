use std::collections::BTreeSet;
use std::time::Instant;

use kite_core::mindmap_ffi::{
    MindmapConnectorKindDto, MindmapGraphStructureDto, MindmapSheetEditDto,
    apply_mindmap_sheet_edit_content, build_mindmap_scene_from_content,
};
use kite_core::mindmap_ui_model::{
    MINDMAP_CANVAS_OVERSCAN, MindmapSceneIndex, MindmapTree, MindmapViewport,
};
use serde_json::json;

fn wide_document(node_count: usize, revision: usize) -> String {
    let children = (1..node_count)
        .map(|index| {
            json!({
                "id": format!("topic-{index:05}"),
                "title": format!("Topic {index:05}"),
                "style": {"properties": {"fo:font-size": "12pt"}},
            })
        })
        .collect::<Vec<_>>();
    json!([{
        "id": "sheet",
        "title": "Wide performance sheet",
        "rootTopic": {
            "id": "root",
            "title": format!("Root revision {revision}"),
            "structureClass": "org.xmind.ui.logic.right",
            "children": {"attached": children},
        }
    }])
    .to_string()
}

fn percentile(samples: &mut [f64], quantile: f64) -> f64 {
    samples.sort_by(f64::total_cmp);
    let index = ((samples.len() as f64 * quantile).ceil() as usize)
        .saturating_sub(1)
        .min(samples.len() - 1);
    samples[index]
}

fn measure(name: &str, iterations: usize, mut run: impl FnMut(usize) -> usize) {
    let mut samples = Vec::with_capacity(iterations);
    let mut units = 0usize;
    for index in 0..iterations {
        let started = Instant::now();
        units += run(index);
        samples.push(started.elapsed().as_secs_f64() * 1_000.0);
    }
    let max = samples.iter().copied().fold(0.0_f64, f64::max);
    let p50 = percentile(&mut samples, 0.50);
    let p95 = percentile(&mut samples, 0.95);
    println!(
        "{{\"scenario\":\"{name}\",\"n\":{iterations},\"units\":{units},\"p50_ms\":{p50:.4},\"p95_ms\":{p95:.4},\"max_ms\":{max:.4}}}"
    );
}

fn scene(content: &str, collapsed: Vec<String>, structure: MindmapGraphStructureDto) -> usize {
    build_mindmap_scene_from_content(
        content.to_owned(),
        0,
        collapsed,
        structure,
        MindmapConnectorKindDto::Curved,
        1.0,
    )
    .expect("build scene")
    .node_count as usize
}

#[test]
#[ignore = "run explicitly with --ignored --nocapture for the capability matrix"]
fn xmind_editor_capability_matrix_benchmark() {
    let revisions = 4usize;
    let wide_contents = (0..revisions)
        .map(|i| wide_document(5_000, i))
        .collect::<Vec<_>>();
    measure("wide_5000_open_scene", revisions, |index| {
        scene(
            &wide_contents[index],
            Vec::new(),
            MindmapGraphStructureDto::LogicRight,
        )
    });
    measure("wide_5000_reproject_scene", 40, |_| {
        scene(
            &wide_contents[0],
            Vec::new(),
            MindmapGraphStructureDto::LogicRight,
        )
    });
    measure("wide_5000_tree_parse_layout", 10, |_| {
        let tree = MindmapTree::from_content_json(&wide_contents[0]).expect("parse tree");
        let layout = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 0.82);
        layout.nodes.len()
    });
    measure("wide_5000_edit_then_scene", 10, |index| {
        let edited = apply_mindmap_sheet_edit_content(
            wide_contents[0].clone(),
            0,
            MindmapSheetEditDto::Rename {
                topic_id: "topic-00001".to_owned(),
                title: format!("End-to-end {index}"),
            },
        )
        .expect("rename then scene");
        scene(&edited, Vec::new(), MindmapGraphStructureDto::LogicRight)
    });
    measure("wide_5000_rename_edit", 20, |index| {
        let edited = apply_mindmap_sheet_edit_content(
            wide_contents[0].clone(),
            0,
            MindmapSheetEditDto::Rename {
                topic_id: "topic-00001".to_owned(),
                title: format!("Renamed {index}"),
            },
        )
        .expect("rename");
        edited.len()
    });

    let tree = MindmapTree::from_content_json(&wide_contents[0]).expect("parse wide tree");
    let layout = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 0.82);
    measure("wide_5000_search", 200, |_| {
        tree.outline_snapshot("Topic 4999", &BTreeSet::new())
            .rows
            .len()
    });
    measure("wide_5000_scene_index", 60, |_| {
        MindmapSceneIndex::new(&layout).node_count()
    });
    let scene_json = build_mindmap_scene_from_content(
        wide_contents[0].clone(),
        0,
        Vec::new(),
        MindmapGraphStructureDto::LogicRight,
        MindmapConnectorKindDto::Curved,
        1.0,
    )
    .expect("scene for index")
    .scene_json;
    measure("wide_5000_layout_from_scene_json", 20, |_| {
        kite_core::mindmap_ui_model::MindmapLayout::from_scene_json(&scene_json)
            .expect("layout from scene")
            .nodes
            .len()
    });

    let index = MindmapSceneIndex::new(&layout);
    let mut visible = Vec::new();
    measure("wide_5000_viewport_cull", 1_000, |iteration| {
        let progress = (iteration % 100) as f32 / 99.0;
        let viewport = MindmapViewport::from_canvas(
            1_180.0,
            2_000.0,
            &layout,
            0.0,
            (progress - 0.5) * layout.height.max(1.0),
            MINDMAP_CANVAS_OVERSCAN,
        );
        index.collect_visible_node_indices(&layout, &viewport, &mut visible);
        visible.len()
    });
}
