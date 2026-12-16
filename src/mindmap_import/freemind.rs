//! FreeMind / Freeplane `.mm` XML to outline adapter.

use roxmltree::{Document, Node};

use crate::mindmap_import::adapter_support::{
    decode_utf8, fallback_title, provenance, source_location, truncate_title,
};
use crate::mindmap_import::model::{
    AdapterDescriptor, ConversionOptions, ConversionStats, ConversionWarning,
    ConversionWarningCode, ImportError, LinkKind, NoteFormat, OutlineAdapter, OutlineDocument,
    OutlineLink, OutlineNode, OutlineNote, SourceFormat, SourceInput, SourceLocation,
    StructureKind, TaskState,
};

const KNOWN_NODE_CHILDREN: &[&str] = &[
    "node",
    "edge",
    "font",
    "icon",
    "richcontent",
    "attribute",
    "attribute_layout",
    "attribute_registry",
    "hook",
    "arrowlink",
    "cloud",
];

pub struct FreeMindAdapter;

impl OutlineAdapter for FreeMindAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "freemind-xml".to_string(),
            version: "1".to_string(),
            formats: vec![SourceFormat::FreeMind],
        }
    }

    fn extract(
        &self,
        source: SourceInput<'_>,
        options: &ConversionOptions,
    ) -> Result<OutlineDocument, ImportError> {
        options.validate()?;
        if !matches!(source.format, SourceFormat::FreeMind) {
            return Err(ImportError::UnsupportedFormat(source.format.clone()));
        }
        let text = decode_utf8(source.bytes)?;
        let xml = Document::parse(&text).map_err(|error| {
            ImportError::InvalidDocument(format!(
                "invalid FreeMind XML at line {}, column {}: {error}",
                error.pos().row,
                error.pos().col
            ))
        })?;
        let root = xml.root_element();
        if !root.tag_name().name().eq_ignore_ascii_case("map") {
            return Err(ImportError::InvalidDocument(format!(
                "expected FreeMind <map> root element, found <{}>",
                root.tag_name().name()
            )));
        }

        let root_nodes = root
            .children()
            .filter(|node| node.is_element() && is_element(*node, "node"))
            .collect::<Vec<_>>();
        let Some(root_node) = root_nodes.first().copied() else {
            let title = fallback_title(source.path, "Untitled document");
            let mut document = OutlineDocument::new(
                title,
                provenance(SourceFormat::FreeMind, "freemind-xml", source.path, &text),
            );
            document.warnings.push(ConversionWarning::warning(
                ConversionWarningCode::EmptyInput,
                "FreeMind document has no root <node> element",
                Some(document_location(&xml, root)),
            ));
            return Ok(document);
        };

        let mut stats = ConversionStats::default();
        let mut warnings = Vec::new();
        let root_title = node_title(root_node)
            .unwrap_or_else(|| fallback_title(source.path, "Untitled document"));
        let root_source = location(&xml, root_node);
        let title = truncate_title(
            &root_title,
            Some(root_source.clone()),
            options,
            &mut stats,
            &mut warnings,
        );
        let mut document = OutlineDocument::new(
            title,
            provenance(SourceFormat::FreeMind, "freemind-xml", source.path, &text),
        );
        document.stats = stats;
        document.warnings = warnings;
        document.notes = notes_for(root_node, &root_source);
        document.links = links_for(root_node, &root_source);

        if root_nodes.len() > 1 {
            document.warnings.push(ConversionWarning::warning(
                ConversionWarningCode::InvalidStructure,
                "FreeMind map has multiple root nodes; the first is used as the document root",
                Some(location(&xml, root_nodes[1])),
            ));
        }

        let mut children = Vec::new();
        {
            let mut processor = FreeMindProcessor {
                document: &mut document,
                options,
                xml: &xml,
                imported_nodes: 0,
                limit_warned: false,
            };
            for extra_root in root_nodes.iter().skip(1) {
                processor.import_node(*extra_root, &mut children, 1);
            }
            for child in root_node
                .children()
                .filter(|child| child.is_element() && is_element(*child, "node"))
            {
                processor.import_node(child, &mut children, 1);
            }
        }
        document.children = children;
        Ok(document)
    }
}

struct FreeMindProcessor<'a, 'input> {
    document: &'a mut OutlineDocument,
    options: &'a ConversionOptions,
    xml: &'a Document<'input>,
    imported_nodes: usize,
    limit_warned: bool,
}

impl FreeMindProcessor<'_, '_> {
    fn import_node(&mut self, node: Node<'_, '_>, parent: &mut Vec<OutlineNode>, depth: u8) {
        if self.imported_nodes >= self.options.max_nodes {
            if !self.limit_warned {
                self.document.warnings.push(ConversionWarning::warning(
                    ConversionWarningCode::NodeLimitExceeded,
                    format!(
                        "FreeMind import stopped at the configured {} node limit",
                        self.options.max_nodes
                    ),
                    Some(self.location(node)),
                ));
                self.limit_warned = true;
            }
            return;
        }
        if usize::from(depth) > usize::from(self.options.max_depth) {
            self.document.warnings.push(ConversionWarning::warning(
                ConversionWarningCode::DepthLimitExceeded,
                format!(
                    "Skipped FreeMind subtree deeper than the configured {} levels",
                    self.options.max_depth
                ),
                Some(self.location(node)),
            ));
            return;
        }

        let source = self.location(node);
        let raw_title = node_title(node).unwrap_or_else(|| "Untitled topic".to_string());
        let title = truncate_title(
            &raw_title,
            Some(source.clone()),
            self.options,
            &mut self.document.stats,
            &mut self.document.warnings,
        );
        let mut outline =
            OutlineNode::structure(title, StructureKind::OutlineItem).with_source(source.clone());
        outline.task = task_state(node);
        outline.notes = notes_for(node, &source);
        outline.links = links_for(node, &source);

        for child in node.children().filter(|node| node.is_element()) {
            let name = child.tag_name().name().to_ascii_lowercase();
            if name == "node" || KNOWN_NODE_CHILDREN.contains(&name.as_str()) {
                continue;
            }
            self.document.warnings.push(ConversionWarning::warning(
                ConversionWarningCode::UnsupportedElement,
                format!("Ignored unsupported FreeMind element <{name}>"),
                Some(self.location(child)),
            ));
        }

        let mut children = Vec::new();
        for child in node
            .children()
            .filter(|child| child.is_element() && is_element(*child, "node"))
        {
            self.import_node(child, &mut children, depth.saturating_add(1));
        }
        outline.children = children;
        parent.push(outline);
        self.imported_nodes += 1;
    }

    fn location(&self, node: Node<'_, '_>) -> SourceLocation {
        location(self.xml, node)
    }
}

fn is_element(node: Node<'_, '_>, name: &str) -> bool {
    node.is_element() && node.tag_name().name().eq_ignore_ascii_case(name)
}

fn node_title(node: Node<'_, '_>) -> Option<String> {
    for attribute in ["TEXT", "text", "LOCALIZED_TEXT", "localized_text"] {
        if let Some(value) = node.attribute(attribute) {
            let title = normalize_inline(value);
            if !title.is_empty() {
                return Some(title);
            }
        }
    }
    node.children()
        .filter(|child| child.is_element() && is_element(*child, "richcontent"))
        .find(|child| {
            child
                .attribute("TYPE")
                .or_else(|| child.attribute("type"))
                .is_none_or(|value| value.eq_ignore_ascii_case("NODE"))
        })
        .map(element_text)
        .filter(|title| !title.is_empty())
}

fn notes_for(node: Node<'_, '_>, source: &SourceLocation) -> Vec<OutlineNote> {
    let mut notes = Vec::new();
    for child in node.children().filter(|node| node.is_element()) {
        if is_element(child, "richcontent")
            && child
                .attribute("TYPE")
                .or_else(|| child.attribute("type"))
                .is_some_and(|value| value.eq_ignore_ascii_case("NOTE"))
        {
            let text = element_text(child);
            if !text.is_empty() {
                notes.push(OutlineNote {
                    text,
                    format: NoteFormat::Plain,
                    label: Some("FreeMind note".to_string()),
                    source: Some(source.clone()),
                });
            }
        } else if is_element(child, "hook")
            && child
                .attribute("NAME")
                .or_else(|| child.attribute("name"))
                .is_some_and(|value| {
                    value.eq_ignore_ascii_case("accessories/plugins/NodeNote.properties")
                })
        {
            let text = element_text(child);
            if !text.is_empty() {
                notes.push(OutlineNote {
                    text,
                    format: NoteFormat::Plain,
                    label: Some("FreeMind note".to_string()),
                    source: Some(source.clone()),
                });
            }
        } else if is_element(child, "attribute") {
            let name = child
                .attribute("NAME")
                .or_else(|| child.attribute("name"))
                .unwrap_or_default();
            if name.eq_ignore_ascii_case("note") {
                if let Some(value) = child
                    .attribute("VALUE")
                    .or_else(|| child.attribute("value"))
                {
                    let text = normalize_inline(value);
                    if !text.is_empty() {
                        notes.push(OutlineNote {
                            text,
                            format: NoteFormat::Plain,
                            label: Some(name.to_string()),
                            source: Some(source.clone()),
                        });
                    }
                }
            }
        }
    }
    notes
}

fn links_for(node: Node<'_, '_>, source: &SourceLocation) -> Vec<OutlineLink> {
    let mut links = Vec::new();
    if let Some(target) = node.attribute("LINK").or_else(|| node.attribute("link")) {
        let target = target.trim();
        if !target.is_empty() {
            links.push(OutlineLink {
                label: Some("FreeMind link".to_string()),
                target: target.to_string(),
                kind: LinkKind::Hyperlink,
                source: Some(source.clone()),
            });
        }
    }
    links
}

fn task_state(node: Node<'_, '_>) -> Option<TaskState> {
    for child in node
        .children()
        .filter(|child| child.is_element() && is_element(*child, "icon"))
    {
        let builtin = child
            .attribute("BUILTIN")
            .or_else(|| child.attribute("builtin"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match builtin.as_str() {
            "button_ok" | "checked" => return Some(TaskState::Done),
            "button_cancel" | "unchecked" => return Some(TaskState::Todo),
            _ => {}
        }
    }
    None
}

fn element_text(node: Node<'_, '_>) -> String {
    let mut chunks = Vec::new();
    for descendant in node.descendants().filter(|node| node.is_text()) {
        if let Some(text) = descendant.text() {
            let value = normalize_inline(text);
            if !value.is_empty() {
                chunks.push(value);
            }
        }
    }
    chunks.join(" ")
}

fn normalize_inline(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn location(xml: &Document<'_>, node: Node<'_, '_>) -> SourceLocation {
    let range = node.range();
    let position = xml.text_pos_at(range.start);
    source_location(
        Vec::new(),
        Some(position.row as usize),
        Some(position.col as usize),
        Some(range.start),
    )
}

fn document_location(xml: &Document<'_>, node: Node<'_, '_>) -> SourceLocation {
    location(xml, node)
}
