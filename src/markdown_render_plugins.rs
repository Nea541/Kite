use std::sync::{Arc, OnceLock};

use gpui_kit::assets::IconName;
use gpui_kit::base::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, markdown_ast,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kite_core::markdown_diagram::{
    MermaidDiagramEngine, MermaidRenderResult, mermaid_diagram_kind,
};
use kite_core::markdown_live::{
    MarkdownFootnoteRegistry, MarkdownFrontmatterProperty, MarkdownFrontmatterValue,
    MarkdownMathNode, MarkdownMathStyle, parse_markdown_frontmatter, parse_markdown_math,
};

type Callback<T> = Arc<dyn Fn(T, &mut Window, &mut App) + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct MarkdownPresentationCallbacks {
    pub footnote_click: Option<Callback<String>>,
    pub source_click: Option<Callback<usize>>,
    pub frontmatter_edit: Option<Callback<usize>>,
    pub frontmatter_toggle: Option<Callback<String>>,
    pub hide_footnote_definitions: bool,
}

#[derive(Clone)]
struct FrontmatterPlugin {
    callbacks: MarkdownPresentationCallbacks,
}

#[derive(Clone, Debug, Default)]
struct FrontmatterData {
    properties: Vec<MarkdownFrontmatterProperty>,
}

impl MarkdownPlugin for FrontmatterPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "kite-frontmatter"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Yaml(yaml) = node else {
            return None;
        };
        let source = cx.node_source(node).unwrap_or_default();
        let mut properties = parse_markdown_frontmatter(source);
        if properties.is_empty() {
            properties = parse_markdown_frontmatter(&format!("---\n{}\n---", yaml.value));
        }
        Some(
            MarkdownNode::new(self.name(), FrontmatterData { properties }).text(yaml.value.clone()),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let data = node.data::<FrontmatterData>().cloned().unwrap_or_default();
        let callbacks = self.callbacks.clone();
        let source_id = node
            .source_range()
            .map(|range| format!("{}-{}", range.start, range.end))
            .unwrap_or_else(|| node.as_text().len().to_string());

        let mut header = h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .child(
                Icon::new(IconName::FileText)
                    .size(px(14.))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("属性"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} 项", data.properties.len())),
            );
        if let Some(edit) = callbacks.frontmatter_edit.clone() {
            header = header.child(div().flex_1()).child(
                Button::new(SharedString::from(format!(
                    "kite-frontmatter-edit-{source_id}"
                )))
                .ghost()
                .compact()
                .icon(IconName::Pencil)
                .label("编辑 YAML")
                .on_click(move |_, window, cx| edit(0, window, cx)),
            );
        }

        let mut card = v_flex()
            .w_full()
            .rounded(px(12.))
            .border_1()
            .border_color(cx.theme().border.opacity(0.72))
            .bg(cx.theme().muted.opacity(0.16))
            .p(px(12.))
            .gap_1()
            .child(header);

        if data.properties.is_empty() {
            card = card.child(
                div()
                    .px_2()
                    .py_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("点击编辑 YAML frontmatter"),
            );
        }

        for (index, property) in data.properties.into_iter().enumerate() {
            let row_id = SharedString::from(format!("kite-frontmatter-row-{source_id}-{index}"));
            let key = property.key.clone();
            let line_offset = property.line_offset;
            let edit = callbacks.frontmatter_edit.clone();
            let toggle = callbacks.frontmatter_toggle.clone();
            let value = match property.value {
                MarkdownFrontmatterValue::Boolean(value) => {
                    let toggle_key = key.clone();
                    let toggle = toggle.clone();
                    h_flex()
                        .id(SharedString::from(format!(
                            "kite-frontmatter-bool-{source_id}-{index}"
                        )))
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_0p5()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(value, |this| this.bg(cx.theme().primary.opacity(0.12)))
                        .hover(|style| style.bg(cx.theme().primary.opacity(0.08)))
                        .on_click(move |_, window, cx| {
                            if let Some(toggle) = toggle.as_ref() {
                                toggle(toggle_key.clone(), window, cx);
                            }
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .size(px(15.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(if value {
                                    cx.theme().primary
                                } else {
                                    cx.theme().border
                                })
                                .when(value, |this| this.bg(cx.theme().primary))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(value, |this| {
                                    this.child(
                                        Icon::new(IconName::Check)
                                            .size(px(11.))
                                            .text_color(cx.theme().primary_foreground),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(if value {
                                    cx.theme().foreground
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .child(if value { "true" } else { "false" }),
                        )
                        .into_any_element()
                }
                MarkdownFrontmatterValue::List(items) => h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(items.into_iter().map(|item| {
                        div()
                            .rounded(px(999.))
                            .bg(cx.theme().primary.opacity(0.11))
                            .px_2()
                            .py_0p5()
                            .text_xs()
                            .text_color(cx.theme().primary)
                            .child(item)
                    }))
                    .into_any_element(),
                MarkdownFrontmatterValue::Number(number) => div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_sm()
                    .text_color(cx.theme().primary)
                    .child(number)
                    .into_any_element(),
                MarkdownFrontmatterValue::Null => div()
                    .text_sm()
                    .italic()
                    .text_color(cx.theme().muted_foreground)
                    .child("null")
                    .into_any_element(),
                MarkdownFrontmatterValue::Text(text) if text.is_empty() => div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("—")
                    .into_any_element(),
                MarkdownFrontmatterValue::Text(text) => div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(text)
                    .into_any_element(),
                MarkdownFrontmatterValue::Raw(raw) => div()
                    .text_sm()
                    .text_color(cx.theme().foreground)
                    .child(raw)
                    .into_any_element(),
            };

            let mut row = h_flex()
                .id(row_id)
                .w_full()
                .items_start()
                .gap_4()
                .rounded(px(7.))
                .px_2()
                .py_1()
                .hover(|style| style.bg(cx.theme().muted.opacity(0.28)))
                .child(
                    div()
                        .w(px(148.))
                        .flex_shrink_0()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child(key),
                )
                .child(div().flex_1().min_w_0().child(value));
            if let Some(edit) = edit {
                row = row.cursor_pointer().on_click(move |_, window, cx| {
                    edit(line_offset, window, cx);
                    cx.stop_propagation();
                });
            }
            card = card.child(row);
        }

        card.into_any_element()
    }
}

#[derive(Clone)]
struct FootnoteReferencePlugin {
    registry: MarkdownFootnoteRegistry,
    callbacks: MarkdownPresentationCallbacks,
}

#[derive(Clone, Debug)]
struct FootnoteReferenceData {
    identifier: String,
    number: usize,
}

impl MarkdownPlugin for FootnoteReferencePlugin {
    fn name(&self) -> &str {
        "kite-footnote-reference"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        _cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::FootnoteReference(reference) = node else {
            return None;
        };
        let entry = self.registry.get(&reference.identifier);
        let number = entry.map_or(1, |entry| entry.number);
        let text = entry.map_or_else(String::new, |entry| entry.text.clone());
        let accessibility = if text.is_empty() {
            format!("脚注 {number}")
        } else {
            format!("脚注 {number}：{text}")
        };
        let data = FootnoteReferenceData {
            identifier: reference.identifier.clone(),
            number,
        };
        Some(
            MarkdownNode::new(self.name(), data)
                .text(format!("[^{}]", reference.identifier))
                .accessibility_label(accessibility),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<FootnoteReferenceData>()?.clone();
        let click = self.callbacks.footnote_click.clone();
        let identifier = data.identifier.clone();
        let label = superscript_number(data.number);
        let source_id = node
            .source_range()
            .map(|range| range.start)
            .unwrap_or(data.number);
        let element = h_flex()
            .id(SharedString::from(format!(
                "kite-footnote-reference-{source_id}"
            )))
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(4.))
            .px(px(2.))
            .text_size(context.font_size() * 0.78)
            .line_height(relative(1.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().primary)
            .hover(|style| style.bg(cx.theme().primary.opacity(0.13)))
            .aria_label(node.accessibility_name().to_string())
            .child(label)
            .on_click(move |_, window, cx| {
                if let Some(click) = click.as_ref() {
                    click(identifier.clone(), window, cx);
                }
                cx.stop_propagation();
            });
        Some(InlineElement::new(element))
    }
}

#[derive(Clone)]
struct FootnoteDefinitionPlugin {
    registry: MarkdownFootnoteRegistry,
    hide: bool,
}

#[derive(Clone, Debug)]
struct FootnoteDefinitionData {
    number: usize,
    text: String,
}

impl MarkdownPlugin for FootnoteDefinitionPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "kite-footnote-definition"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        _cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::FootnoteDefinition(definition) = node else {
            return None;
        };
        let entry = self.registry.get(&definition.identifier);
        let number = entry.map_or(1, |entry| entry.number);
        let text = entry
            .map(|entry| entry.text.clone())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| mdast_plain_text(&definition.children));
        let data = FootnoteDefinitionData {
            number,
            text: text.clone(),
        };
        Some(
            MarkdownNode::new(self.name(), data)
                .text(text)
                .accessibility_label(format!("脚注定义 {number}")),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let data = node.data::<FootnoteDefinitionData>().cloned();
        if self.hide {
            return div().into_any_element();
        }
        let Some(data) = data else {
            return div().into_any_element();
        };
        let source_id = node
            .source_range()
            .map(|range| range.start)
            .unwrap_or(data.number);
        let body = if data.text.trim().is_empty() {
            div()
                .text_sm()
                .italic()
                .text_color(cx.theme().muted_foreground)
                .child("空脚注")
                .into_any_element()
        } else {
            TextView::markdown(
                SharedString::from(format!("kite-footnote-definition-body-{source_id}")),
                data.text.clone(),
            )
            .w_full()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .selectable(true)
            .scrollable(false)
            .into_any_element()
        };
        h_flex()
            .id(SharedString::from(format!(
                "kite-footnote-definition-{source_id}"
            )))
            .w_full()
            .items_start()
            .gap_2()
            .rounded(px(8.))
            .px_2()
            .py_1()
            .child(
                div()
                    .w(px(28.))
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().primary)
                    .child(format!("[{}]", data.number)),
            )
            .child(div().flex_1().min_w_0().child(body))
            .into_any_element()
    }
}

#[derive(Clone)]
struct InlineMathPlugin {
    callbacks: MarkdownPresentationCallbacks,
}

#[derive(Clone)]
struct MathBlockPlugin;

#[derive(Clone, Debug)]
struct MathData {
    source: String,
    tree: MarkdownMathNode,
}

impl MarkdownPlugin for InlineMathPlugin {
    fn name(&self) -> &str {
        "kite-inline-math"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::InlineMath(math) = node else {
            return None;
        };
        let source = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("${}$", math.value));
        let tree = parse_markdown_math(&math.value);
        Some(
            MarkdownNode::new(
                self.name(),
                MathData {
                    source: source.clone(),
                    tree,
                },
            )
            .text(math.value.clone())
            .markdown(source)
            .accessibility_label(format!("数学公式：{}", math.value)),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<MathData>()?;
        let click = self.callbacks.source_click.clone();
        let offset = node.source_range().map(|range| range.start).unwrap_or(0);
        let source_id = node
            .source_range()
            .map(|range| range.start)
            .unwrap_or_default();
        let element = div()
            .id(SharedString::from(format!("kite-inline-math-{source_id}")))
            .rounded(px(4.))
            .px(px(1.))
            .cursor_pointer()
            .hover(|style| style.bg(cx.theme().primary.opacity(0.08)))
            .on_click(move |_, window, cx| {
                if let Some(click) = click.as_ref() {
                    click(offset, window, cx);
                }
                cx.stop_propagation();
            })
            .child(render_math_node(&data.tree, context.font_size(), cx));
        Some(InlineElement::new(element))
    }
}

impl MarkdownPlugin for MathBlockPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "kite-math-block"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Math(math) = node else {
            return None;
        };
        let source = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| math.value.clone());
        let tree = parse_markdown_math(&math.value);
        Some(
            MarkdownNode::new(
                self.name(),
                MathData {
                    source: source.clone(),
                    tree,
                },
            )
            .text(math.value.clone())
            .markdown(source)
            .accessibility_label(format!("数学公式：{}", math.value)),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<MathData>() else {
            return div().into_any_element();
        };
        let source_id = node
            .source_range()
            .map(|range| format!("{}-{}", range.start, range.end))
            .unwrap_or_else(|| data.source.len().to_string());
        v_flex()
            .id(SharedString::from(format!("kite-math-block-{source_id}")))
            .w_full()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(cx.theme().muted.opacity(0.16))
            .px_6()
            .py_4()
            .child(render_math_node(
                &data.tree,
                cx.theme().font_size * 1.12,
                cx,
            ))
            .into_any_element()
    }
}

#[derive(Clone)]
struct MermaidPlugin {
    dark: bool,
}

#[derive(Clone, Debug)]
struct MermaidData {
    source: String,
    result: Arc<MermaidRenderResult>,
}

fn mermaid_engine() -> &'static MermaidDiagramEngine {
    static ENGINE: OnceLock<MermaidDiagramEngine> = OnceLock::new();
    ENGINE.get_or_init(MermaidDiagramEngine::default)
}

fn fit_mermaid_display_size(width: f32, height: f32) -> (f32, f32) {
    const MAX_WIDTH: f32 = 880.0;
    const MAX_HEIGHT: f32 = 560.0;
    let width = width.max(1.0);
    let height = height.max(1.0);
    let scale = (MAX_WIDTH / width)
        .min(MAX_HEIGHT / height)
        .clamp(0.01, 1.5);
    (width * scale, height * scale)
}

impl MarkdownPlugin for MermaidPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "kite-mermaid"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Code(code) = node else {
            return None;
        };
        let is_mermaid = code
            .lang
            .as_deref()
            .is_some_and(|language| language.eq_ignore_ascii_case("mermaid"));
        if !is_mermaid {
            return None;
        }
        let source = code.value.clone();
        let result = mermaid_engine().render(&source, self.dark);
        let markdown = cx
            .node_source(node)
            .map(str::to_string)
            .unwrap_or_else(|| format!("```mermaid\n{source}\n```"));
        Some(
            MarkdownNode::new(self.name(), MermaidData { source, result })
                .text(code.value.clone())
                .markdown(markdown)
                .accessibility_label(format!(
                    "Mermaid {} 图表",
                    mermaid_diagram_kind(&code.value)
                )),
        )
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<MermaidData>() else {
            return div().into_any_element();
        };
        let source_id = node
            .source_range()
            .map(|range| format!("{}-{}", range.start, range.end))
            .unwrap_or_else(|| data.source.len().to_string());
        match data.result.as_ref() {
            MermaidRenderResult::Rendered(diagram) => {
                let image = Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    diagram.svg.as_bytes().to_vec(),
                ));
                let (display_width, display_height) =
                    fit_mermaid_display_size(diagram.width, diagram.height);
                v_flex()
                    .id(SharedString::from(format!("kite-mermaid-{source_id}")))
                    .w_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.72))
                    .bg(if self.dark {
                        cx.theme().muted.opacity(0.18)
                    } else {
                        cx.theme().muted.opacity(0.11)
                    })
                    .p(px(12.))
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::Network)
                                    .size(px(14.))
                                    .text_color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().foreground)
                                    .child(format!("Mermaid · {}", diagram.kind)),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "SVG · {:.0}×{:.0}",
                                        diagram.width, diagram.height
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_h(px(80.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .p_2()
                            .child(
                                img(image)
                                    .w(px(display_width))
                                    .h(px(display_height))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .into_any_element()
            }
            MermaidRenderResult::Failed(error) => {
                let fallback = TextView::markdown(
                    SharedString::from(format!("kite-mermaid-fallback-{source_id}")),
                    format!("```mermaid\n{}\n```", data.source),
                )
                .w_full()
                .text_sm()
                .selectable(true)
                .scrollable(false)
                .into_any_element();
                v_flex()
                    .id(SharedString::from(format!(
                        "kite-mermaid-error-{source_id}"
                    )))
                    .w_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(cx.theme().danger.opacity(0.48))
                    .bg(cx.theme().danger.opacity(0.06))
                    .p(px(12.))
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(15.))
                                    .text_color(cx.theme().danger),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cx.theme().danger)
                                    .child("Mermaid 渲染失败"),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("已降级为源码"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(error.message.clone()),
                    )
                    .child(fallback)
                    .into_any_element()
            }
        }
    }
}

pub(crate) fn markdown_extensions(
    footnotes: MarkdownFootnoteRegistry,
    callbacks: MarkdownPresentationCallbacks,
    dark: bool,
) -> MarkdownExtensions {
    let hide_footnote_definitions = callbacks.hide_footnote_definitions;
    let parser_revision = if dark {
        0x4b49_5445_0002
    } else {
        0x4b49_5445_0001
    };
    MarkdownExtensions::default()
        .frontmatter()
        .plugin(FrontmatterPlugin {
            callbacks: callbacks.clone(),
        })
        .plugin(FootnoteReferencePlugin {
            registry: footnotes.clone(),
            callbacks: callbacks.clone(),
        })
        .plugin(FootnoteDefinitionPlugin {
            registry: footnotes,
            hide: hide_footnote_definitions,
        })
        .plugin(InlineMathPlugin { callbacks })
        .plugin(MathBlockPlugin)
        .plugin(MermaidPlugin { dark })
        .parser_revision(parser_revision)
}

fn superscript_number(number: usize) -> String {
    number
        .to_string()
        .chars()
        .map(|digit| match digit {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            _ => digit,
        })
        .collect()
}

fn mdast_plain_text(nodes: &[markdown_ast::Node]) -> String {
    let mut output = String::new();
    for node in nodes {
        match node {
            markdown_ast::Node::Text(text) => output.push_str(&text.value),
            markdown_ast::Node::InlineCode(code) => output.push_str(&code.value),
            markdown_ast::Node::Code(code) => output.push_str(&code.value),
            markdown_ast::Node::Break(_) => output.push(' '),
            _ => {
                if let Some(children) = node.children() {
                    output.push_str(&mdast_plain_text(children));
                }
            }
        }
    }
    output
}

fn math_estimated_em(node: &MarkdownMathNode) -> f32 {
    match node {
        MarkdownMathNode::Row(children) => children.iter().map(math_estimated_em).sum(),
        MarkdownMathNode::Text(text) => text
            .chars()
            .map(|character| if character.is_ascii() { 0.58 } else { 0.92 })
            .sum(),
        MarkdownMathNode::Space(width) => *width,
        MarkdownMathNode::LineBreak => 0.0,
        MarkdownMathNode::Scripts {
            base,
            superscript,
            subscript,
        } => {
            math_estimated_em(base)
                + superscript
                    .as_deref()
                    .map(math_estimated_em)
                    .unwrap_or(0.0)
                    .max(subscript.as_deref().map(math_estimated_em).unwrap_or(0.0))
                    * 0.72
        }
        MarkdownMathNode::Fraction {
            numerator,
            denominator,
        } => math_estimated_em(numerator).max(math_estimated_em(denominator)),
        MarkdownMathNode::SquareRoot { index, body } => {
            0.8 + math_estimated_em(body)
                + index.as_deref().map(math_estimated_em).unwrap_or(0.0) * 0.65
        }
        MarkdownMathNode::Styled { body, .. } => math_estimated_em(body),
        MarkdownMathNode::Accent { body, .. } => math_estimated_em(body),
    }
}

fn render_math_node(node: &MarkdownMathNode, font_size: Pixels, cx: &mut App) -> AnyElement {
    let foreground = cx.theme().foreground;
    let family = cx.theme().font_family.clone();
    let mono_family = cx.theme().mono_font_family.clone();
    match node {
        MarkdownMathNode::Row(children) => render_math_sequence(children, font_size, cx),
        MarkdownMathNode::Text(text) => div()
            .font_family(family)
            .text_size(font_size)
            .line_height(relative(1.22))
            .text_color(foreground)
            .child(text.clone())
            .into_any_element(),
        MarkdownMathNode::Space(width) => div()
            .w(px(font_size.as_f32() * *width))
            .flex_shrink_0()
            .into_any_element(),
        MarkdownMathNode::LineBreak => div()
            .w_full()
            .h(px(font_size.as_f32() * 0.4))
            .into_any_element(),
        MarkdownMathNode::Scripts {
            base,
            superscript,
            subscript,
        } => {
            let scripts = v_flex()
                .items_start()
                .gap_0()
                .when_some(superscript.as_deref(), |this, superscript| {
                    this.child(
                        div()
                            .relative()
                            .top(px(-font_size.as_f32() * 0.16))
                            .child(render_math_node(superscript, font_size * 0.68, cx)),
                    )
                })
                .when_some(subscript.as_deref(), |this, subscript| {
                    this.child(
                        div()
                            .relative()
                            .top(px(font_size.as_f32() * 0.08))
                            .child(render_math_node(subscript, font_size * 0.68, cx)),
                    )
                });
            h_flex()
                .items_center()
                .gap_0()
                .child(render_math_node(base, font_size, cx))
                .child(scripts)
                .into_any_element()
        }
        MarkdownMathNode::Fraction {
            numerator,
            denominator,
        } => {
            let width = (math_estimated_em(numerator).max(math_estimated_em(denominator)) * 1.12)
                .max(1.1)
                * font_size.as_f32();
            v_flex()
                .items_center()
                .gap(px(2.))
                .w(px(width))
                .child(h_flex().w_full().justify_center().child(render_math_node(
                    numerator,
                    font_size * 0.93,
                    cx,
                )))
                .child(div().w_full().h(px(1.2)).bg(foreground))
                .child(h_flex().w_full().justify_center().child(render_math_node(
                    denominator,
                    font_size * 0.93,
                    cx,
                )))
                .into_any_element()
        }
        MarkdownMathNode::SquareRoot { index, body } => {
            let radical = h_flex()
                .items_center()
                .gap(px(1.))
                .font_family(family)
                .text_size(font_size)
                .line_height(relative(1.0))
                .text_color(foreground)
                .child("√");
            let index = index.as_deref().map(|index| {
                div()
                    .relative()
                    .top(px(-font_size.as_f32() * 0.34))
                    .mr(px(-4.))
                    .child(render_math_node(index, font_size * 0.62, cx))
            });
            let body = h_flex()
                .items_center()
                .border_t_1()
                .border_color(foreground)
                .px(px(3.))
                .pb(px(2.))
                .child(render_math_node(body, font_size * 0.96, cx));
            h_flex()
                .items_end()
                .gap_0()
                .when_some(index, |this, index| this.child(index))
                .child(radical)
                .child(body)
                .into_any_element()
        }
        MarkdownMathNode::Styled { style, body } => {
            let wrapper = div()
                .when(*style == MarkdownMathStyle::Bold, |this| {
                    this.font_weight(FontWeight::BOLD)
                })
                .when(*style == MarkdownMathStyle::Italic, |this| this.italic())
                .when(*style == MarkdownMathStyle::Monospace, |this| {
                    this.font_family(mono_family)
                });
            wrapper
                .child(render_math_node(body, font_size, cx))
                .into_any_element()
        }
        MarkdownMathNode::Accent { accent, body } => v_flex()
            .items_center()
            .gap_0()
            .child(
                div()
                    .text_size(font_size * 0.58)
                    .line_height(relative(0.7))
                    .text_color(foreground)
                    .child(accent.to_string()),
            )
            .child(render_math_node(body, font_size, cx))
            .into_any_element(),
    }
}

fn render_math_sequence(
    children: &[MarkdownMathNode],
    font_size: Pixels,
    cx: &mut App,
) -> AnyElement {
    if children
        .iter()
        .any(|child| matches!(child, MarkdownMathNode::LineBreak))
    {
        let mut lines = Vec::<Vec<&MarkdownMathNode>>::new();
        let mut current = Vec::new();
        for child in children {
            if matches!(child, MarkdownMathNode::LineBreak) {
                lines.push(std::mem::take(&mut current));
            } else {
                current.push(child);
            }
        }
        lines.push(current);
        return v_flex()
            .items_center()
            .gap_1()
            .children(lines.into_iter().map(|line| {
                h_flex().items_center().gap_0().children(
                    line.into_iter()
                        .map(|node| render_math_node(node, font_size, cx)),
                )
            }))
            .into_any_element();
    }
    h_flex()
        .items_center()
        .gap_0()
        .children(
            children
                .iter()
                .map(|node| render_math_node(node, font_size, cx)),
        )
        .into_any_element()
}
