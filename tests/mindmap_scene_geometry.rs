use std::collections::BTreeSet;

use kite_core::mindmap::{
    MindmapDocument, MindmapScene, SceneConnectorKind, SceneLayoutOptions, SceneStructure,
};
use serde_json::{Value, json};

#[test]
fn long_titles_do_not_overlap_at_zoom_extremes() {
    let document = MindmapDocument::from_content_value(&long_title_document())
        .expect("parse geometry fixture");
    for zoom in [0.5, 2.5] {
        for structure in [
            SceneStructure::LogicRight,
            SceneStructure::LogicLeft,
            SceneStructure::Tree,
            SceneStructure::MindMap,
        ] {
            let scene = MindmapScene::from_document(
                &document,
                0,
                &BTreeSet::new(),
                SceneLayoutOptions {
                    structure,
                    connector: SceneConnectorKind::Curved,
                    zoom,
                },
            )
            .unwrap();
            assert_no_overlap(&scene, &format!("{structure:?} zoom {zoom}"));
        }
    }
}

#[test]
fn nested_long_internal_siblings_do_not_overlap() {
    let document =
        MindmapDocument::from_content_value(&nested_long_parent_document()).expect("parse fixture");
    for zoom in [0.5, 1.0, 2.5] {
        for structure in [
            SceneStructure::LogicRight,
            SceneStructure::LogicLeft,
            SceneStructure::OrgChart,
            SceneStructure::Tree,
            SceneStructure::MindMap,
        ] {
            let scene = MindmapScene::from_document(
                &document,
                0,
                &BTreeSet::new(),
                SceneLayoutOptions {
                    structure,
                    connector: SceneConnectorKind::Curved,
                    zoom,
                },
            )
            .unwrap();
            assert_no_overlap(&scene, &format!("nested {structure:?} zoom {zoom}"));
        }
    }
}

#[test]
fn org_chart_spacing_accounts_for_title_width_and_zoom() {
    let document = MindmapDocument::from_content_value(&long_title_document())
        .expect("parse geometry fixture");
    for zoom in [0.5, 1.0, 2.5] {
        let scene = MindmapScene::from_document(
            &document,
            0,
            &BTreeSet::new(),
            SceneLayoutOptions {
                structure: SceneStructure::OrgChart,
                connector: SceneConnectorKind::Elbow,
                zoom,
            },
        )
        .unwrap();
        assert_no_overlap(&scene, &format!("org chart zoom {zoom}"));
        let children = scene
            .nodes
            .iter()
            .filter(|node| node.depth == 1)
            .collect::<Vec<_>>();
        assert_eq!(children.len(), 4);
        for pair in children.windows(2) {
            assert!(
                pair[0].rect.x + pair[0].rect.width <= pair[1].rect.x,
                "org-chart siblings overlap at zoom {zoom}"
            );
        }
    }
}

#[test]
fn unbalanced_mindmap_centers_each_side_on_the_root() {
    let document = MindmapDocument::from_content_value(&unbalanced_mindmap_document()).unwrap();
    let scene = MindmapScene::from_document(
        &document,
        0,
        &BTreeSet::new(),
        SceneLayoutOptions {
            structure: SceneStructure::MindMap,
            connector: SceneConnectorKind::Curved,
            zoom: 1.0,
        },
    )
    .unwrap();
    assert_no_overlap(&scene, "unbalanced mindmap");

    let root = scene.node("root").unwrap();
    let root_y = root.rect.y + root.rect.height / 2.0;
    for sign in [-1.0_f32, 1.0_f32] {
        let side = scene
            .nodes
            .iter()
            .filter(|node| node.id != "root")
            .filter(|node| (node.rect.x + node.rect.width / 2.0 - 0.0).signum() == sign)
            .collect::<Vec<_>>();
        assert!(!side.is_empty());
        let min = side
            .iter()
            .map(|node| node.rect.y)
            .fold(f32::INFINITY, f32::min);
        let max = side
            .iter()
            .map(|node| node.rect.y + node.rect.height)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            ((min + max) / 2.0 - root_y).abs() < 0.01,
            "side {sign} visual extent is not centered on root: min={min} max={max} root={root_y}"
        );
    }
}

fn long_title_document() -> Value {
    json!([{
        "id": "sheet",
        "title": "Geometry",
        "rootTopic": {
            "id": "root",
            "title": "A very long root topic title that should reserve enough horizontal and vertical space",
            "children": {"attached": [
                {"id": "a", "title": "A very long child topic title used to verify width-aware scene spacing at multiple zoom levels"},
                {"id": "b", "title": "Another very long child topic title with enough characters to wrap across several visual lines"},
                {"id": "c", "title": "Short"},
                {"id": "d", "title": "A fourth long child title that must not overlap its siblings"}
            ]}
        }
    }])
}

fn nested_long_parent_document() -> Value {
    json!([{
        "id": "sheet",
        "title": "Nested geometry",
        "rootTopic": {
            "id": "root",
            "title": "A very long root topic title that reserves a wide internal node rectangle",
            "children": {"attached": [
                {
                    "id": "branch-a",
                    "title": "First nested internal parent with a very long title that previously overlapped its sibling",
                    "children": {"attached": [
                        {
                            "id": "branch-a-child",
                            "title": "First nested child parent with another long title and its own descendant",
                            "children": {"attached": [
                                {"id": "branch-a-leaf", "title": "Deep leaf A with a long descriptive title"}
                            ]}
                        }
                    ]}
                },
                {
                    "id": "branch-b",
                    "title": "Second nested internal parent with an equally long title that must remain isolated",
                    "children": {"attached": [
                        {
                            "id": "branch-b-child",
                            "title": "Second nested child parent with a long title and sibling leaves",
                            "children": {"attached": [
                                {"id": "branch-b-leaf-1", "title": "Deep leaf B1 with a long descriptive title"},
                                {"id": "branch-b-leaf-2", "title": "Deep leaf B2 with a long descriptive title"}
                            ]}
                        }
                    ]}
                }
            ]}
        }
    }])
}

fn unbalanced_mindmap_document() -> Value {
    let right_descendants = (1..=8)
        .map(|index| {
            json!({
                "id": format!("right-{index}"),
                "title": format!("Right descendant {index} with a moderately long title")
            })
        })
        .collect::<Vec<_>>();
    json!([{
        "id": "sheet",
        "title": "Unbalanced",
        "rootTopic": {
            "id": "root",
            "title": "Root",
            "children": {"attached": [
                {
                    "id": "right-branch",
                    "title": "Right branch",
                    "children": {"attached": right_descendants}
                },
                {"id": "right-two", "title": "Right two"},
                {"id": "left-branch", "title": "Left branch"}
            ]}
        }
    }])
}

fn assert_no_overlap(scene: &MindmapScene, label: &str) {
    for (index, left) in scene.nodes.iter().enumerate() {
        for right in scene.nodes.iter().skip(index + 1) {
            let separated = left.rect.x + left.rect.width <= right.rect.x
                || right.rect.x + right.rect.width <= left.rect.x
                || left.rect.y + left.rect.height <= right.rect.y
                || right.rect.y + right.rect.height <= left.rect.y;
            assert!(
                separated,
                "{label}: nodes {} and {} overlap: {:?} vs {:?}",
                left.id, right.id, left.rect, right.rect
            );
        }
    }
}
