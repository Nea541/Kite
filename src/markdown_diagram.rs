use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use mermaid_svg::Theme;

const MERMAID_CACHE_LIMIT: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidDiagramError {
    pub message: String,
}

impl MermaidDiagramError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for MermaidDiagramError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for MermaidDiagramError {}

#[derive(Clone, Debug, PartialEq)]
pub struct MermaidDiagram {
    pub svg: String,
    pub width: f32,
    pub height: f32,
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MermaidRenderResult {
    Rendered(MermaidDiagram),
    Failed(MermaidDiagramError),
}

pub fn mermaid_diagram_kind(source: &str) -> &'static str {
    let header = source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("%%"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    if header.starts_with("flowchart") || header.starts_with("graph") {
        "Flowchart"
    } else if header.starts_with("sequencediagram") {
        "Sequence"
    } else if header.starts_with("statediagram") {
        "State"
    } else if header.starts_with("classdiagram") {
        "Class"
    } else if header.starts_with("erdiagram") {
        "ER"
    } else if header.starts_with("gantt") {
        "Gantt"
    } else if header.starts_with("pie") {
        "Pie"
    } else if header.starts_with("journey") {
        "Journey"
    } else if header.starts_with("timeline") {
        "Timeline"
    } else if header.starts_with("mindmap") {
        "Mindmap"
    } else if header.starts_with("gitgraph") {
        "Git graph"
    } else if header.starts_with("sankey") {
        "Sankey"
    } else if header.starts_with("quadrantchart") {
        "Quadrant"
    } else if header.starts_with("xychart") {
        "XY chart"
    } else if header.starts_with("radar") {
        "Radar"
    } else if header.starts_with("packet") {
        "Packet"
    } else if header.starts_with("requirementdiagram") {
        "Requirement"
    } else if header.starts_with("c4") {
        "C4"
    } else if header.starts_with("block") {
        "Block"
    } else if header.starts_with("architecture") {
        "Architecture"
    } else if header.starts_with("kanban") {
        "Kanban"
    } else if header.starts_with("treemap") {
        "Treemap"
    } else if header.starts_with("zenuml") {
        "ZenUML"
    } else {
        "Mermaid"
    }
}

pub fn parse_mermaid_svg_dimensions(svg: &str) -> Option<(f32, f32)> {
    let view_box = svg.split("viewBox=\"").nth(1)?.split('"').next()?;
    let values = view_box
        .split(|character: char| character.is_whitespace() || character == ',')
        .filter(|value| !value.is_empty())
        .filter_map(|value| value.parse::<f32>().ok())
        .collect::<Vec<_>>();
    if values.len() == 4 && values[2] > 0.0 && values[3] > 0.0 {
        return Some((values[2], values[3]));
    }

    let attribute = |name: &str| {
        svg.split(&format!("{name}=\""))
            .nth(1)?
            .split('"')
            .next()?
            .trim_end_matches("px")
            .parse::<f32>()
            .ok()
    };
    let width = attribute("width")?;
    let height = attribute("height")?;
    (width > 0.0 && height > 0.0).then_some((width, height))
}

pub fn render_mermaid_diagram(source: &str, dark: bool) -> MermaidRenderResult {
    let source = source.trim();
    if source.is_empty() {
        return MermaidRenderResult::Failed(MermaidDiagramError::new("Mermaid 图表内容为空"));
    }
    let theme = if dark {
        Theme::dark()
    } else {
        Theme::default_theme()
    };
    let svg = match mermaid_svg::render_with(source, &theme) {
        Ok(svg) => svg,
        Err(error) => {
            return MermaidRenderResult::Failed(MermaidDiagramError::new(error.to_string()));
        }
    };
    let (width, height) = parse_mermaid_svg_dimensions(&svg).unwrap_or((640.0, 360.0));
    MermaidRenderResult::Rendered(MermaidDiagram {
        svg,
        width,
        height,
        kind: mermaid_diagram_kind(source),
    })
}

#[derive(Default)]
pub struct MermaidDiagramEngine {
    cache: Mutex<HashMap<(bool, String), Arc<MermaidRenderResult>>>,
}

impl MermaidDiagramEngine {
    pub fn render(&self, source: &str, dark: bool) -> Arc<MermaidRenderResult> {
        let normalized = source.trim();
        let key = (dark, normalized.to_string());
        if let Ok(cache) = self.cache.lock()
            && let Some(cached) = cache.get(&key)
        {
            return cached.clone();
        }

        let result = Arc::new(render_mermaid_diagram(normalized, dark));
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= MERMAID_CACHE_LIMIT {
                cache.clear();
            }
            cache.insert(key, result.clone());
        }
        result
    }

    pub fn cached_count(&self) -> usize {
        self.cache.lock().map_or(0, |cache| cache.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn rendered(result: MermaidRenderResult) -> MermaidDiagram {
        match result {
            MermaidRenderResult::Rendered(diagram) => diagram,
            MermaidRenderResult::Failed(error) => panic!("expected diagram: {error}"),
        }
    }

    #[test]
    fn renders_flowchart_sequence_state_and_class_diagrams() {
        let cases = [
            (
                "flowchart LR\n  Start[Open] --> Check{Ready?}\n  Check -->|Yes| Render[Render SVG]",
                "Flowchart",
                "Render SVG",
            ),
            (
                "sequenceDiagram\n  participant User\n  participant Editor\n  User->>Editor: Edit diagram\n  Editor-->>User: SVG preview",
                "Sequence",
                "Edit diagram",
            ),
            (
                "stateDiagram-v2\n  [*] --> Editing\n  Editing --> Ready: Render\n  Ready --> [*]",
                "State",
                "Editing",
            ),
            (
                "classDiagram\n  class Diagram {\n    +String source\n    +render() SVG\n  }\n  Diagram <|-- Flowchart",
                "Class",
                "Diagram",
            ),
        ];
        for (source, kind, label) in cases {
            let diagram = rendered(render_mermaid_diagram(source, false));
            assert_eq!(diagram.kind, kind);
            assert!(diagram.svg.starts_with("<svg"));
            assert!(diagram.svg.contains(label), "missing label {label}");
            assert!(diagram.width > 0.0 && diagram.height > 0.0);
        }
    }

    #[test]
    fn invalid_or_empty_mermaid_returns_diagnostic() {
        let invalid = render_mermaid_diagram("flowchart LR\n  A -->", false);
        match invalid {
            MermaidRenderResult::Failed(error) => {
                assert!(!error.message.is_empty());
                assert!(error.message.to_ascii_lowercase().contains("parse"));
            }
            MermaidRenderResult::Rendered(_) => panic!("invalid Mermaid must not render"),
        }
        assert!(matches!(
            render_mermaid_diagram("  \n", false),
            MermaidRenderResult::Failed(_)
        ));
    }

    #[test]
    fn dark_theme_changes_svg_palette_and_keeps_valid_dimensions() {
        let source = "flowchart LR\n  A[Start] --> B[Finish]";
        let light = rendered(render_mermaid_diagram(source, false));
        let dark = rendered(render_mermaid_diagram(source, true));
        assert_ne!(light.svg, dark.svg);
        assert!(light.svg.to_ascii_lowercase().contains("#ececff"));
        assert!(dark.svg.to_ascii_lowercase().contains("#3b3b5b"));
        assert_eq!((light.width, light.height), (dark.width, dark.height));
    }

    #[test]
    fn large_flowchart_renders_within_budget_and_cache_reuses_svg() {
        let mut source = String::from("flowchart LR\n");
        for index in 0..90 {
            source.push_str(&format!(
                "  N{index}[Node {index}] --> N{}[Node {}]\n",
                index + 1,
                index + 1
            ));
        }
        let engine = MermaidDiagramEngine::default();
        let start = Instant::now();
        let first = engine.render(&source, false);
        let elapsed = start.elapsed();
        let diagram = match first.as_ref() {
            MermaidRenderResult::Rendered(diagram) => diagram,
            MermaidRenderResult::Failed(error) => panic!("large graph failed: {error}"),
        };
        assert!(diagram.svg.starts_with("<svg"));
        assert!(diagram.svg.len() < 8_000_000);
        assert!(
            elapsed < Duration::from_secs(5),
            "large Mermaid graph took {elapsed:?}"
        );

        let second = engine.render(&source, false);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(engine.cached_count(), 1);
    }

    #[test]
    fn diagram_kind_detection_covers_common_mermaid_headers() {
        assert_eq!(mermaid_diagram_kind("flowchart TD\nA-->B"), "Flowchart");
        assert_eq!(mermaid_diagram_kind("graph LR\nA-->B"), "Flowchart");
        assert_eq!(
            mermaid_diagram_kind("sequenceDiagram\nA->>B: x"),
            "Sequence"
        );
        assert_eq!(mermaid_diagram_kind("stateDiagram-v2\n[*]-->A"), "State");
        assert_eq!(mermaid_diagram_kind("erDiagram\nA ||--o{ B : has"), "ER");
        assert_eq!(mermaid_diagram_kind("unknown"), "Mermaid");
    }

    #[test]
    fn mermaid_fixture_covers_valid_types_and_invalid_fallback() {
        let fixture = include_str!("../tests/fixtures/markdown/mermaid-diagrams.md");
        let mut blocks = Vec::new();
        let mut current = None::<String>;
        for line in fixture.lines() {
            if line.trim() == "```mermaid" {
                current = Some(String::new());
            } else if current.is_some() && line.trim() == "```" {
                blocks.push(current.take().unwrap_or_default());
            } else if let Some(block) = current.as_mut() {
                block.push_str(line);
                block.push('\n');
            }
        }
        assert_eq!(blocks.len(), 5);
        for block in &blocks[..4] {
            assert!(matches!(
                render_mermaid_diagram(block, false),
                MermaidRenderResult::Rendered(_)
            ));
        }
        assert!(matches!(
            render_mermaid_diagram(&blocks[4], false),
            MermaidRenderResult::Failed(_)
        ));
    }
}
