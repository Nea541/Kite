//! Platform-neutral view model shared by native Mindmap renderers.
//!
//! XMind remains the source of truth. This module only derives an ordered tree,
//! outline rows, copyable topic JSON, and a deterministic screen layout from the
//! lossless `content.json` document supplied by Rust Core.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::mindmap_ffi::{
    MindmapDatePartOrderDto, MindmapGraphStructureDto, MindmapTopicMarkerDto, MindmapTopicStyleDto,
};

const MIN_NODE_WIDTH: f32 = 168.0;
const MAX_NODE_WIDTH: f32 = 320.0;
const NODE_HEIGHT: f32 = 42.0;
const HORIZONTAL_GAP: f32 = 74.0;
const VERTICAL_GAP: f32 = 18.0;
const VISIBLE_MARKER_LIMIT: usize = 8;
pub const MINDMAP_OUTLINE_SEARCH_LIMIT: usize = 80;
pub const MINDMAP_CANVAS_OVERSCAN: f32 = 80.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapVisualStyle {
    pub font_family: Option<String>,
    pub font_size: Option<f64>,
    pub font_weight: Option<String>,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub text_color: Option<String>,
    pub fill_color: Option<String>,
    pub border_color: Option<String>,
    pub border_width: Option<f64>,
    pub border_pattern: Option<String>,
    pub corner_radius: Option<u16>,
    pub alignment: Option<String>,
    pub line_height: Option<String>,
    pub letter_spacing: Option<String>,
}

impl MindmapVisualStyle {
    pub fn from_dto(style: &MindmapTopicStyleDto) -> Self {
        Self {
            font_family: style.font_family.clone(),
            font_size: style.font_size,
            font_weight: style.font_weight.clone(),
            italic: style.italic.unwrap_or(false),
            underline: style.underline.unwrap_or(false),
            strike: style.strike.unwrap_or(false),
            text_color: style.text_color.clone(),
            fill_color: style.node_fill.clone(),
            border_color: style.border_color.clone(),
            border_width: style.border_width,
            border_pattern: style.border_pattern.clone(),
            corner_radius: style.corner_radius,
            alignment: style.alignment.clone(),
            line_height: style.line_height.clone(),
            letter_spacing: style.letter_spacing.clone(),
        }
    }

    fn from_properties(properties: Option<&serde_json::Map<String, Value>>) -> Self {
        let family = properties
            .and_then(|value| value.get("fo:font-family"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let font_size = properties
            .and_then(|value| value.get("fo:font-size"))
            .and_then(parse_measurement);
        let font_weight = properties
            .and_then(|value| value.get("fo:font-weight"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let font_style = properties
            .and_then(|value| value.get("fo:font-style"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let decoration = properties
            .and_then(|value| value.get("fo:text-decoration"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let text_color = properties
            .and_then(|value| value.get("fo:color"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let fill_color = properties
            .and_then(|value| value.get("svg:fill").or_else(|| value.get("fill-color")))
            .and_then(Value::as_str)
            .filter(|value| !value.eq_ignore_ascii_case("none"))
            .map(ToOwned::to_owned);
        let border_color = properties
            .and_then(|value| value.get("border-line-color"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let border_width = properties
            .and_then(|value| value.get("border-line-width"))
            .and_then(parse_measurement);
        let border_pattern = properties
            .and_then(|value| value.get("border-line-pattern"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let corner_radius = properties
            .and_then(|value| value.get("shape-corner"))
            .and_then(parse_measurement)
            .map(|value| value.clamp(0.0, u16::MAX as f64) as u16);
        let alignment = properties
            .and_then(|value| value.get("fo:text-align"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let line_height = properties
            .and_then(|value| value.get("fo:line-height"))
            .and_then(xmind_string);
        let letter_spacing = properties
            .and_then(|value| value.get("fo:letter-spacing"))
            .and_then(xmind_string);
        Self {
            font_family: family,
            font_size,
            font_weight,
            italic: font_style == "italic" || font_style == "oblique",
            underline: decoration
                .split_whitespace()
                .any(|value| value == "underline"),
            strike: decoration
                .split_whitespace()
                .any(|value| value == "line-through"),
            text_color,
            fill_color,
            border_color,
            border_width,
            border_pattern,
            corner_radius,
            alignment,
            line_height,
            letter_spacing,
        }
    }
}

fn xmind_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

/// Parse the numeric portion of an XMind measurement while preserving the raw
/// value in the DTO for lossless writes.
pub fn measurement_number(value: Option<&str>) -> Option<f64> {
    let value = value?.trim();
    let numeric = value
        .trim_end_matches(|character: char| character.is_ascii_alphabetic() || character == '%')
        .trim();
    numeric.parse().ok()
}

/// GPUI does not expose CSS-like letter spacing. This produces a visual-only
/// approximation with thin spaces while the persisted title remains unchanged.
pub fn letter_spacing_preview(text: &str, spacing: Option<f64>) -> String {
    let Some(spacing) = spacing.filter(|value| *value > 0.05) else {
        return text.to_owned();
    };
    let spacer = if spacing >= 0.35 {
        "\u{2009}\u{2009}"
    } else {
        "\u{2009}"
    };
    let mut output = String::with_capacity(text.len() + text.chars().count() * 2);
    for (index, character) in text.chars().enumerate() {
        if index > 0 {
            output.push_str(spacer);
        }
        output.push(character);
    }
    output
}

/// Resolve the host's short-date order into a stable request for Core.
pub fn system_date_pattern() -> (MindmapDatePartOrderDto, String) {
    #[cfg(target_os = "windows")]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        if let Ok(international) =
            RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Control Panel\International")
        {
            let short_date = international
                .get_value::<String, _>("sShortDate")
                .unwrap_or_default();
            let separator = international
                .get_value::<String, _>("sDate")
                .unwrap_or_else(|_| "/".to_string());
            return parse_system_date_pattern(&short_date, &separator);
        }
    }
    (MindmapDatePartOrderDto::YearMonthDay, "/".to_string())
}

/// Pure parser used by the Windows locale reader and regression tests.
pub fn parse_system_date_pattern(
    short_date: &str,
    separator_hint: &str,
) -> (MindmapDatePartOrderDto, String) {
    let lower = short_date.to_ascii_lowercase();
    let year = lower.find('y');
    let month = lower.find('m');
    let day = lower.find('d');
    let order = match (year, month, day) {
        (Some(year), Some(month), Some(day)) if year < month && month < day => {
            MindmapDatePartOrderDto::YearMonthDay
        }
        (Some(year), Some(month), Some(day)) if month < day && day < year => {
            MindmapDatePartOrderDto::MonthDayYear
        }
        (Some(year), Some(month), Some(day)) if day < month && month < year => {
            MindmapDatePartOrderDto::DayMonthYear
        }
        _ => MindmapDatePartOrderDto::YearMonthDay,
    };
    let separator = separator_hint
        .trim()
        .chars()
        .find(|character| !character.is_ascii_alphanumeric() && !character.is_whitespace())
        .unwrap_or('/')
        .to_string();
    (order, separator)
}

/// Installed font families, cached for the lifetime of the process. The raw
/// requested family remains in the document; this list is only for rendering
/// fallback and the picker.
pub fn system_font_families() -> Vec<String> {
    static FONTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut database = fontdb::Database::new();
            database.load_system_fonts();
            let mut families = database
                .faces()
                .flat_map(|face| face.families.iter().map(|(family, _)| family.clone()))
                .collect::<Vec<_>>();
            families.sort_by_key(|family| family.to_ascii_lowercase());
            families.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
            if families.is_empty() {
                families = vec![
                    "Segoe UI".to_string(),
                    "Arial".to_string(),
                    "Calibri".to_string(),
                    "Consolas".to_string(),
                ];
            }
            families
        })
        .clone()
}

pub fn missing_font_family(requested: Option<&str>, available: &[String]) -> Option<String> {
    let requested = requested?.trim();
    if requested.is_empty() {
        return None;
    }
    let generic = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
    ];
    let found = requested.split(',').map(str::trim).any(|candidate| {
        generic
            .iter()
            .any(|name| candidate.eq_ignore_ascii_case(name))
            || available
                .iter()
                .any(|family| family.eq_ignore_ascii_case(candidate))
    });
    (!found).then(|| requested.to_string())
}

pub fn resolve_render_font(
    requested: Option<&str>,
    available: &[String],
    fallback: &str,
) -> String {
    let Some(requested) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return fallback.to_string();
    };
    for candidate in requested.split(',').map(str::trim) {
        if [
            "serif",
            "sans-serif",
            "monospace",
            "cursive",
            "fantasy",
            "system-ui",
        ]
        .iter()
        .any(|name| candidate.eq_ignore_ascii_case(name))
            || available
                .iter()
                .any(|family| family.eq_ignore_ascii_case(candidate))
        {
            return candidate.to_string();
        }
    }
    fallback.to_string()
}

fn parse_measurement(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(value) => {
            let numeric = value
                .chars()
                .skip_while(|character| !character.is_ascii_digit() && *character != '.')
                .collect::<String>();
            let numeric = numeric.trim_end_matches(|character: char| {
                character.is_ascii_alphabetic() || character == '%'
            });
            numeric.parse().ok()
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapMarker {
    pub marker_id: String,
    pub family: String,
    pub label: String,
}

impl MindmapMarker {
    pub fn from_dto(marker: &MindmapTopicMarkerDto) -> Self {
        Self {
            marker_id: marker.marker_id.clone(),
            family: marker.family.clone(),
            label: marker.label.clone(),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        let marker_id = value
            .get("markerId")?
            .as_str()
            .filter(|value| !value.is_empty())?
            .to_owned();
        let family = marker_family(&marker_id).to_owned();
        Some(Self {
            marker_id: marker_id.clone(),
            family,
            label: marker_label(&marker_id),
        })
    }

    pub fn is_task(&self) -> bool {
        self.family == "task"
    }
}

fn marker_family(marker_id: &str) -> &'static str {
    if marker_id.starts_with("priority-") {
        "priority"
    } else if marker_id.starts_with("task-") {
        "task"
    } else if marker_id.starts_with("tag-") {
        "tag"
    } else if marker_id.starts_with("flag-") {
        "flag"
    } else if marker_id.starts_with("star-") {
        "star"
    } else if marker_id.starts_with("people-") {
        "people"
    } else if marker_id.starts_with("smiley-") {
        "smiley"
    } else if marker_id.starts_with("symbol-") || marker_id.starts_with("symbol_") {
        "symbol"
    } else {
        "other"
    }
}

fn marker_label(marker_id: &str) -> String {
    if let Some(level) = marker_id.strip_prefix("priority-") {
        return format!("P{level}");
    }
    match marker_id {
        "task-start" => "○".to_string(),
        "task-oct" => "12%".to_string(),
        "task-quarter" => "25%".to_string(),
        "task-3oct" => "38%".to_string(),
        "task-half" => "50%".to_string(),
        "task-5oct" => "62%".to_string(),
        "task-3quar" => "75%".to_string(),
        "task-7oct" => "88%".to_string(),
        "task-done" => "✓".to_string(),
        "task-pause" => "Ⅱ".to_string(),
        "symbol-wrong" => "⛔".to_string(),
        "symbol-attention" => "⚠".to_string(),
        "symbol-pause" => "Ⅱ".to_string(),
        "symbol-ok" => "✓".to_string(),
        value if value.starts_with("flag-") => "⚑".to_string(),
        value if value.starts_with("star-") => "★".to_string(),
        value if value.starts_with("tag-") => "#".to_string(),
        value if value.starts_with("people-") => "●".to_string(),
        value if value.starts_with("smiley-") => "☺".to_string(),
        value if value.starts_with("symbol-") || value.starts_with("symbol_") => "!".to_string(),
        value => value
            .rsplit('-')
            .next()
            .unwrap_or(value)
            .chars()
            .take(2)
            .collect::<String>()
            .to_uppercase(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MindmapTopic {
    pub id: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub child_ids: Vec<String>,
    /// True only for the root of a detached topic group. Descendants remain on
    /// the same visual subtree, matching the Core scene contract.
    pub detached: bool,
    pub style: MindmapVisualStyle,
    pub shape_class: Option<String>,
    pub markers: Vec<MindmapMarker>,
    pub opaque_marker_count: usize,
    pub is_complete: bool,
    /// Flat read-only convenience fields consumed by the Windows inspector.
    pub task_presentation: Option<String>,
    pub todo_status: Option<String>,
    pub todo_progress: Option<f64>,
    /// Full normalized task semantics shared by the Windows and macOS parity
    /// projections.
    pub task: Option<MindmapTaskSemantics>,
}

/// XMind 27.1 task fields retained verbatim for canonical UI parity checks.
///
/// Modern top-level task fields take precedence over legacy `task-*` marker
/// fallbacks. Unknown or conflicting values are normalized without rewriting the
/// source document so both native renderers make the same decision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapTaskSemantics {
    pub task_presentation: Option<String>,
    pub todo_status: Option<String>,
    pub todo_progress: Option<f64>,
    pub task_progress: Option<f64>,
    pub task_start_date: Option<String>,
    pub task_due_date: Option<String>,
    pub legacy_status: Option<String>,
    pub legacy_progress: Option<f64>,
    pub effective_status: Option<String>,
    pub effective_progress: Option<f64>,
    pub source: Option<String>,
    pub has_conflict: bool,
}

impl MindmapTaskSemantics {
    fn from_topic(object: &Map<String, Value>, markers: &[MindmapMarker]) -> Option<Self> {
        let task_presentation = string_field(object, "taskPresentation");
        let todo_status = string_field(object, "todoStatus");
        let todo_progress = number_field(object, "todoProgress");
        let task_progress = number_field(object, "taskProgress");
        let task_start_date = string_field(object, "taskStartDate");
        let task_due_date = string_field(object, "taskDueDate");

        let (legacy_status, legacy_progress) = markers
            .iter()
            .find(|marker| marker.marker_id.starts_with("task-"))
            .map(|marker| task_marker_state(&marker.marker_id))
            .unwrap_or((None, None));

        let modern_present = task_presentation.is_some()
            || todo_status.is_some()
            || todo_progress.is_some()
            || task_progress.is_some()
            || task_start_date.is_some()
            || task_due_date.is_some();
        let modern_progress = todo_progress.or(task_progress).map(normalize_progress);
        let modern_status = todo_status
            .as_deref()
            .and_then(normalize_task_status)
            .map(ToOwned::to_owned)
            .or_else(|| modern_progress.and_then(status_from_progress))
            .or_else(|| modern_present.then(|| "not-started".to_owned()));

        if !modern_present && legacy_status.is_none() && legacy_progress.is_none() {
            return None;
        }

        let effective_status = modern_status.clone().or_else(|| legacy_status.clone());
        let effective_progress = modern_progress.or(legacy_progress);
        let status_conflict = modern_status
            .as_deref()
            .zip(legacy_status.as_deref())
            .is_some_and(|(modern, legacy)| modern != legacy);
        let progress_conflict = modern_progress
            .zip(legacy_progress)
            .is_some_and(|(modern, legacy)| (modern - legacy).abs() > 0.000_001);
        let source = match (
            modern_present,
            legacy_status.is_some() || legacy_progress.is_some(),
        ) {
            (true, true) => "modern+legacy",
            (true, false) => "modern",
            (false, true) => "legacy",
            (false, false) => unreachable!(),
        };

        Some(Self {
            task_presentation,
            todo_status,
            todo_progress: todo_progress.map(normalize_progress),
            task_progress: task_progress.map(normalize_progress),
            task_start_date,
            task_due_date,
            legacy_status,
            legacy_progress,
            effective_status,
            effective_progress,
            source: Some(source.to_owned()),
            has_conflict: status_conflict || progress_conflict,
        })
    }

    fn to_canonical_json(&self) -> Value {
        canonical_object(vec![
            (
                "effectiveProgress",
                optional_number(self.effective_progress),
            ),
            ("effectiveStatus", optional_string(&self.effective_status)),
            ("hasConflict", Value::Bool(self.has_conflict)),
            ("legacyProgress", optional_number(self.legacy_progress)),
            ("legacyStatus", optional_string(&self.legacy_status)),
            ("source", optional_string(&self.source)),
            ("taskDueDate", optional_string(&self.task_due_date)),
            ("taskPresentation", optional_string(&self.task_presentation)),
            ("taskProgress", optional_number(self.task_progress)),
            ("taskStartDate", optional_string(&self.task_start_date)),
            ("todoProgress", optional_number(self.todo_progress)),
            ("todoStatus", optional_string(&self.todo_status)),
        ])
    }
}

impl MindmapTopic {
    pub fn title_draft(&self) -> String {
        self.title.clone()
    }

    pub fn is_task(&self) -> bool {
        self.task.is_some()
    }

    pub fn marker_summary(&self) -> String {
        let mut visible = self
            .markers
            .iter()
            .filter(|marker| {
                !marker.is_task() || matches!(marker.marker_id.as_str(), "task-done" | "task-pause")
            })
            .map(|marker| marker.label.clone())
            .collect::<Vec<_>>();
        if self.is_complete && !visible.iter().any(|label| label == "✓") {
            visible.insert(0, "✓".to_string());
        }
        let total = visible.len();
        let mut summary = visible
            .into_iter()
            .take(VISIBLE_MARKER_LIMIT)
            .collect::<Vec<_>>()
            .join(" ");
        if total > VISIBLE_MARKER_LIMIT {
            summary.push_str(&format!(" +{}", total - VISIBLE_MARKER_LIMIT));
        }
        summary
    }

    fn to_canonical_json(&self) -> Value {
        let marker_values = self
            .markers
            .iter()
            .map(|marker| {
                canonical_object(vec![
                    ("family", Value::String(marker.family.clone())),
                    ("id", Value::String(marker.marker_id.clone())),
                    ("label", Value::String(marker.label.clone())),
                    ("opaque", Value::Bool(marker.family == "other")),
                ])
            })
            .collect::<Vec<_>>();
        canonical_object(vec![
            (
                "children",
                Value::Array(
                    self.child_ids
                        .iter()
                        .map(|id| Value::String(id.clone()))
                        .collect(),
                ),
            ),
            ("depth", json!(self.depth)),
            ("id", Value::String(self.id.clone())),
            ("markers", Value::Array(marker_values)),
            ("opaque_marker_count", json!(self.opaque_marker_count)),
            ("parent_id", optional_string(&self.parent_id)),
            ("shape_class", optional_string(&self.shape_class)),
            ("style", self.style.to_canonical_json()),
            (
                "task",
                self.task
                    .as_ref()
                    .map_or(Value::Null, MindmapTaskSemantics::to_canonical_json),
            ),
            ("title", Value::String(self.title.clone())),
        ])
    }
}

impl MindmapVisualStyle {
    fn to_canonical_json(&self) -> Value {
        canonical_object(vec![
            ("alignment", optional_string(&self.alignment)),
            ("border_color", optional_string(&self.border_color)),
            ("border_pattern", optional_string(&self.border_pattern)),
            (
                "border_width",
                optional_number(Some(self.border_width.unwrap_or(1.0))),
            ),
            ("corner_radius", json!(self.corner_radius)),
            ("fill_color", optional_string(&self.fill_color)),
            ("font_family", optional_string(&self.font_family)),
            (
                "font_size",
                optional_number(Some(self.font_size.unwrap_or(12.5))),
            ),
            ("font_weight", optional_string(&self.font_weight)),
            ("italic", Value::Bool(self.italic)),
            ("strike", Value::Bool(self.strike)),
            ("text_color", optional_string(&self.text_color)),
            ("underline", Value::Bool(self.underline)),
        ])
    }
}

impl MindmapCanonicalConnector {
    fn to_canonical_json(&self) -> Value {
        canonical_object(vec![
            ("color", optional_string(&self.color)),
            ("corner_radius", optional_string(&self.corner_radius)),
            ("kind", optional_string(&self.kind)),
            ("pattern", optional_string(&self.pattern)),
            ("width", optional_string(&self.width)),
        ])
    }
}

fn string_field(object: &Map<String, Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn number_field(object: &Map<String, Value>, key: &str) -> Option<f64> {
    let value = object.get(key)?;
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(value) => parse_percent_or_number(value),
        _ => None,
    }
}

fn parse_percent_or_number(value: &str) -> Option<f64> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .trim()
            .parse::<f64>()
            .ok()
            .map(|value| value / 100.0);
    }
    value.parse().ok()
}

fn normalize_progress(value: f64) -> f64 {
    let value = if value > 1.0 && value <= 100.0 {
        value / 100.0
    } else {
        value
    };
    value.clamp(0.0, 1.0)
}

fn normalize_task_status(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "todo" | "not-started" | "not_started" | "notstarted" | "open" => Some("not-started"),
        "in-progress" | "in_progress" | "inprogress" | "progress" | "started" => {
            Some("in-progress")
        }
        "paused" | "blocked" | "on-hold" | "on_hold" => Some("paused"),
        "done" | "completed" | "complete" => Some("done"),
        _ => None,
    }
}

fn status_from_progress(progress: f64) -> Option<String> {
    let status = if progress >= 1.0 {
        "done"
    } else if progress > 0.0 {
        "in-progress"
    } else {
        "not-started"
    };
    Some(status.to_owned())
}

fn task_marker_state(marker_id: &str) -> (Option<String>, Option<f64>) {
    let progress = match marker_id {
        "task-start" => Some(0.0),
        "task-oct" => Some(1.0 / 8.0),
        "task-quarter" => Some(2.0 / 8.0),
        "task-3oct" => Some(3.0 / 8.0),
        "task-half" => Some(4.0 / 8.0),
        "task-5oct" => Some(5.0 / 8.0),
        "task-3quar" => Some(6.0 / 8.0),
        "task-7oct" => Some(7.0 / 8.0),
        "task-done" => Some(1.0),
        "task-pause" => None,
        _ => None,
    };
    let status = if marker_id == "task-pause" {
        "paused"
    } else if progress.is_some_and(|progress| progress >= 1.0) {
        "done"
    } else if progress.is_some_and(|progress| progress > 0.0) {
        "in-progress"
    } else if progress.is_some() {
        "not-started"
    } else {
        "in-progress"
    };
    (Some(status.to_owned()), progress)
}

fn optional_string(value: &Option<String>) -> Value {
    value
        .as_ref()
        .map_or(Value::Null, |value| Value::String(value.clone()))
}

fn optional_number(value: Option<f64>) -> Value {
    let Some(value) = value else {
        return Value::Null;
    };
    if value.is_finite()
        && value.fract() == 0.0
        && value >= i64::MIN as f64
        && value <= i64::MAX as f64
    {
        return json!(value as i64);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

fn canonical_object(entries: Vec<(&str, Value)>) -> Value {
    let mut entries = entries;
    entries.sort_by_key(|(key, _)| *key);
    let mut object = Map::new();
    for (key, value) in entries {
        object.insert(key.to_owned(), value);
    }
    Value::Object(object)
}

fn structure_name(value: Option<&str>) -> String {
    match value {
        Some("org.xmind.ui.logic.right" | "org.xmind.ui.logic-chart.right") => "logic-right",
        Some("org.xmind.ui.logic.left" | "org.xmind.ui.logic-chart.left") => "logic-left",
        Some("org.xmind.ui.org-chart.down") => "org-chart",
        Some("org.xmind.ui.tree.right") => "tree",
        Some(value) if value.starts_with("org.xmind.ui.map") => "mind-map",
        Some(_) => "unknown",
        None => "unknown",
    }
    .to_owned()
}

fn connector_from_sheet(sheet: &Value) -> MindmapCanonicalConnector {
    let properties = sheet
        .pointer("/rootTopic/style/properties")
        .and_then(Value::as_object)
        .or_else(|| {
            sheet
                .pointer("/theme/centralTopic/properties")
                .and_then(Value::as_object)
        });
    let Some(properties) = properties else {
        return MindmapCanonicalConnector::default();
    };
    MindmapCanonicalConnector {
        kind: properties
            .get("line-class")
            .and_then(Value::as_str)
            .map(connector_kind_name),
        corner_radius: property_string(properties, "line-corner"),
        width: property_string(properties, "line-width"),
        color: property_string(properties, "line-color"),
        pattern: property_string(properties, "line-pattern"),
    }
}

fn connector_kind_name(value: &str) -> String {
    match value {
        "org.xmind.branchConnection.curve" => "curved",
        "org.xmind.branchConnection.straight" => "straight",
        "org.xmind.branchConnection.elbow" => "elbow",
        "org.xmind.branchConnection.roundedElbow" => "rounded-elbow",
        _ => value,
    }
    .to_owned()
}

fn property_string(properties: &Map<String, Value>, key: &str) -> Option<String> {
    match properties.get(key)? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MindmapNavigationDirection {
    Up,
    Down,
    Left,
    Right,
}

fn parse_relationship_visuals(value: Option<&Value>) -> Vec<MindmapRelationshipVisual> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let object = value.as_object()?;
            let id = string_field(object, "id")?;
            let end1_id = string_field(object, "end1Id")?;
            let end2_id = string_field(object, "end2Id")?;
            Some(MindmapRelationshipVisual {
                id,
                end1_id,
                end2_id,
                title: string_field(object, "title"),
            })
        })
        .collect()
}

fn parse_boundary_visuals(owner_id: &str, value: Option<&Value>) -> Vec<MindmapBoundaryVisual> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let object = value.as_object()?;
            Some(MindmapBoundaryVisual {
                id: string_field(object, "id")?,
                owner_id: owner_id.to_owned(),
                range: string_field(object, "range")?,
                title: string_field(object, "title"),
            })
        })
        .collect()
}

fn parse_summary_visuals(
    owner_id: &str,
    value: Option<&Value>,
    owner: &Map<String, Value>,
) -> Vec<MindmapSummaryVisual> {
    let summary_topics = owner
        .get("children")
        .and_then(Value::as_object)
        .and_then(|children| children.get("summary"))
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| {
                    let object = value.as_object()?;
                    let id = string_field(object, "id")?;
                    let title = string_field(object, "title").unwrap_or_else(|| "概要".to_owned());
                    Some((id, title))
                })
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let object = value.as_object()?;
            let topic_id = string_field(object, "topicId")?;
            Some(MindmapSummaryVisual {
                id: string_field(object, "id")?,
                owner_id: owner_id.to_owned(),
                range: string_field(object, "range")?,
                title: summary_topics
                    .get(&topic_id)
                    .cloned()
                    .unwrap_or_else(|| "概要".to_owned()),
                topic_id,
            })
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapTree {
    pub topics: BTreeMap<String, MindmapTopic>,
    pub root_id: Option<String>,
    pub detached_root_ids: Vec<String>,
    pub structure: String,
    pub structure_class: Option<String>,
    pub connector: MindmapCanonicalConnector,
    pub advanced: MindmapAdvancedObjects,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MindmapAdvancedObjects {
    pub relationships: Vec<MindmapRelationshipVisual>,
    pub boundaries: Vec<MindmapBoundaryVisual>,
    pub summaries: Vec<MindmapSummaryVisual>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapRelationshipVisual {
    pub id: String,
    pub end1_id: String,
    pub end2_id: String,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapBoundaryVisual {
    pub id: String,
    pub owner_id: String,
    pub range: String,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapSummaryVisual {
    pub id: String,
    pub owner_id: String,
    pub range: String,
    pub topic_id: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MindmapRange {
    pub start: usize,
    pub end: usize,
}

impl MindmapRange {
    pub fn new(start: usize, end: usize) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    pub fn parse(value: &str) -> Option<Self> {
        let inner = value.trim().strip_prefix('(')?.strip_suffix(')')?;
        let (start, end) = inner.split_once(',')?;
        Self::new(start.trim().parse().ok()?, end.trim().parse().ok()?)
    }

    pub fn as_string(self) -> String {
        format!("({},{})", self.start, self.end)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapRangeTarget {
    pub owner_id: String,
    pub range: MindmapRange,
    pub topic_ids: Vec<String>,
}

impl MindmapRangeTarget {
    pub fn range_string(&self) -> String {
        self.range.as_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MindmapSelection {
    primary: Option<String>,
    ids: BTreeSet<String>,
    anchor: Option<String>,
}

impl MindmapSelection {
    pub fn from_id(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            primary: Some(id.clone()),
            ids: BTreeSet::from([id.clone()]),
            anchor: Some(id),
        }
    }

    pub fn primary(&self) -> Option<&str> {
        self.primary.as_deref()
    }

    pub fn ids(&self) -> &BTreeSet<String> {
        &self.ids
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    pub fn replace(&mut self, tree: &MindmapTree, id: impl Into<String>) {
        let id = id.into();
        if tree.topics.contains_key(&id) {
            *self = Self::from_id(id);
        } else {
            self.clear();
        }
    }

    /// Toggle a sibling while keeping the primary selection explicit. A
    /// cross-parent toggle starts a new group because advanced-object ranges are
    /// defined relative to one sibling list.
    pub fn toggle_sibling(&mut self, tree: &MindmapTree, id: &str) -> bool {
        if !tree.topics.contains_key(id) {
            return false;
        }
        if !self.is_empty() && !same_sibling_group(tree, self.primary(), id) {
            self.replace(tree, id);
            return true;
        }
        if self.ids.remove(id) {
            if self.primary.as_deref() == Some(id) {
                self.primary = self.ids.iter().next().cloned();
            }
            if self.ids.is_empty() {
                self.anchor = None;
            }
        } else {
            self.ids.insert(id.to_owned());
            self.primary = Some(id.to_owned());
            self.anchor.get_or_insert_with(|| id.to_owned());
        }
        true
    }

    /// Extend a same-level range from the previous primary/anchor. A shift-click
    /// in another branch predictably starts a fresh single selection.
    pub fn extend_sibling(&mut self, tree: &MindmapTree, id: &str) -> bool {
        if !tree.topics.contains_key(id) {
            return false;
        }
        let anchor = self
            .anchor
            .clone()
            .or_else(|| self.primary.clone())
            .unwrap_or_else(|| id.to_owned());
        if !same_sibling_group(tree, Some(&anchor), id) {
            self.replace(tree, id);
            return true;
        }
        let Some((owner_id, start, end)) = sibling_span(tree, &[anchor.clone(), id.to_owned()])
        else {
            self.replace(tree, id);
            return true;
        };
        let Some(owner) = tree.topics.get(&owner_id) else {
            return false;
        };
        self.ids = owner.child_ids[start..=end].iter().cloned().collect();
        self.primary = Some(id.to_owned());
        self.anchor = Some(anchor);
        true
    }

    pub fn ordered_ids(&self, tree: &MindmapTree) -> Vec<String> {
        tree.preorder_topic_ids()
            .into_iter()
            .filter(|id| self.ids.contains(id))
            .collect()
    }

    pub fn range_target(&self, tree: &MindmapTree) -> Option<MindmapRangeTarget> {
        let selected = self.ordered_ids(tree);
        range_target_for_topics(tree, &selected)
    }

    pub fn retain_valid(&mut self, tree: &MindmapTree) {
        self.ids.retain(|id| tree.topics.contains_key(id));
        if self
            .primary
            .as_ref()
            .is_some_and(|id| !self.ids.contains(id))
        {
            self.primary = self.ordered_ids(tree).last().cloned();
        }
        if self
            .anchor
            .as_ref()
            .is_some_and(|id| !self.ids.contains(id))
        {
            self.anchor = self.primary.clone();
        }
    }

    pub fn clear(&mut self) {
        self.primary = None;
        self.ids.clear();
        self.anchor = None;
    }
}

pub fn range_target_for_topics(
    tree: &MindmapTree,
    topic_ids: &[String],
) -> Option<MindmapRangeTarget> {
    let (owner_id, start, end) = sibling_span(tree, topic_ids)?;
    let owner = tree.topics.get(&owner_id)?;
    Some(MindmapRangeTarget {
        owner_id,
        range: MindmapRange::new(start, end)?,
        topic_ids: owner.child_ids[start..=end].to_vec(),
    })
}

fn sibling_span(tree: &MindmapTree, topic_ids: &[String]) -> Option<(String, usize, usize)> {
    let first = topic_ids.first()?;
    let owner_id = tree.topics.get(first)?.parent_id.clone()?;
    let owner = tree.topics.get(&owner_id)?;
    let mut start = usize::MAX;
    let mut end = 0;
    for id in topic_ids {
        let topic = tree.topics.get(id)?;
        if topic.parent_id.as_deref() != Some(owner_id.as_str()) {
            return None;
        }
        let index = owner.child_ids.iter().position(|child| child == id)?;
        start = start.min(index);
        end = end.max(index);
    }
    Some((owner_id, start, end))
}

fn same_sibling_group(tree: &MindmapTree, left: Option<&str>, right: &str) -> bool {
    let Some(left) = left.and_then(|id| tree.topics.get(id)) else {
        return false;
    };
    let Some(right) = tree.topics.get(right) else {
        return false;
    };
    left.parent_id == right.parent_id
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MindmapCanonicalConnector {
    pub kind: Option<String>,
    pub corner_radius: Option<String>,
    pub width: Option<String>,
    pub color: Option<String>,
    pub pattern: Option<String>,
}

impl MindmapTree {
    pub fn from_content_json(content_json: &str) -> Result<Self, String> {
        Self::from_content_json_sheet(content_json, 0)
    }

    /// Parse one sheet while keeping the full pre-order topic set available to
    /// the Windows outline and inspector.
    pub fn from_content_json_sheet(content_json: &str, sheet_index: usize) -> Result<Self, String> {
        let root: Value = serde_json::from_str(content_json)
            .map_err(|error| format!("invalid_json: content.json 不是有效 JSON：{error}"))?;
        let sheets = root
            .as_array()
            .ok_or_else(|| "invalid_root_shape: content.json 根节点必须是数组".to_string())?;
        let sheet = sheets
            .get(sheet_index)
            .ok_or_else(|| format!("missing_sheet: sheet {sheet_index} 不存在"))?;
        let root_topic = sheet
            .get("rootTopic")
            .ok_or_else(|| "missing_root_topic: content.json 不包含 rootTopic".to_string())?;
        let mut tree = Self {
            structure: structure_name(
                sheet
                    .get("rootTopic")
                    .and_then(|root| root.get("structureClass"))
                    .and_then(Value::as_str),
            ),
            structure_class: sheet
                .get("rootTopic")
                .and_then(|root| root.get("structureClass"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            connector: connector_from_sheet(sheet),
            ..Self::default()
        };
        tree.advanced.relationships = parse_relationship_visuals(sheet.get("relationships"));
        tree.walk_topic(root_topic, None, 0, false)?;
        if tree.root_id.is_none() {
            return Err("missing_root_topic: rootTopic 无效".to_string());
        }
        Ok(tree)
    }

    fn walk_topic(
        &mut self,
        value: &Value,
        parent_id: Option<&str>,
        depth: usize,
        detached: bool,
    ) -> Result<(), String> {
        let object = value
            .as_object()
            .ok_or_else(|| "invalid_topic: topic 必须是对象".to_string())?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "missing_topic_id: topic 缺少 id".to_string())?
            .to_owned();
        if self.topics.contains_key(&id) {
            return Err(format!("duplicate_topic_id: topic id 重复：{id}"));
        }
        if depth == 0 {
            self.root_id = Some(id.clone());
        }
        self.advanced
            .boundaries
            .extend(parse_boundary_visuals(&id, object.get("boundaries")));
        self.advanced
            .summaries
            .extend(parse_summary_visuals(&id, object.get("summaries"), object));
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or("未命名主题")
            .to_owned();
        let properties = object
            .get("style")
            .and_then(Value::as_object)
            .and_then(|style| style.get("properties"))
            .and_then(Value::as_object);
        let style = MindmapVisualStyle::from_properties(properties);
        let shape_class = object
            .get("shape-class")
            .and_then(Value::as_str)
            .or_else(|| {
                properties
                    .and_then(|value| value.get("shape-class"))
                    .and_then(Value::as_str)
            })
            .map(ToOwned::to_owned);
        let marker_values = object
            .get("markers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let markers = marker_values
            .iter()
            .filter_map(MindmapMarker::from_json)
            .collect::<Vec<_>>();
        let opaque_marker_count = marker_values.len().saturating_sub(markers.len());
        let child_values = object
            .get("children")
            .and_then(Value::as_object)
            .and_then(|children| children.get("attached"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let child_ids = child_values
            .iter()
            .filter_map(|child| child.get("id").and_then(Value::as_str))
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        let detached_values = object
            .get("children")
            .and_then(Value::as_object)
            .and_then(|children| children.get("detached"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let task = MindmapTaskSemantics::from_topic(object, &markers);
        let task_presentation = task
            .as_ref()
            .and_then(|task| task.task_presentation.clone());
        let todo_status = task.as_ref().and_then(|task| task.todo_status.clone());
        let todo_progress = task.as_ref().and_then(|task| task.todo_progress);
        let is_complete = task
            .as_ref()
            .and_then(|task| task.effective_status.as_deref())
            .is_some_and(|status| status == "done");
        self.topics.insert(
            id.clone(),
            MindmapTopic {
                id: id.clone(),
                title,
                parent_id: parent_id.map(ToOwned::to_owned),
                depth,
                child_ids,
                detached,
                style,
                shape_class,
                markers,
                opaque_marker_count,
                is_complete,
                task_presentation,
                todo_status,
                todo_progress,
                task,
            },
        );
        for child in child_values {
            self.walk_topic(&child, Some(&id), depth + 1, false)?;
        }
        for child in detached_values {
            let child_id = child
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing_topic_id: detached topic 缺少 id".to_string())?
                .to_owned();
            if !self.detached_root_ids.contains(&child_id) {
                self.detached_root_ids.push(child_id);
            }
            self.walk_topic(&child, Some(&id), depth + 1, true)?;
        }
        Ok(())
    }

    /// Stable projection consumed by the macOS and Windows UI parity tests.
    ///
    /// The projection walks sibling order (not map order), uses document IDs,
    /// excludes paths/timestamps/random values, and embeds XMind 27.1 task and
    /// graph fields so both native parsers can be checked against one golden.
    pub fn canonical_projection(&self) -> Value {
        let mut topics = Vec::new();
        if let Some(root_id) = self.root_id.as_deref() {
            self.collect_canonical_topics(root_id, &mut topics);
        }
        canonical_object(vec![
            ("connector", self.connector.to_canonical_json()),
            ("root_id", optional_string(&self.root_id)),
            ("schema_version", json!(1)),
            ("structure", Value::String(self.structure.clone())),
            ("structure_class", optional_string(&self.structure_class)),
            ("topics", Value::Array(topics)),
        ])
    }

    pub fn canonical_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.canonical_projection()).map_err(|error| error.to_string())
    }

    pub fn canonical_sha256(&self) -> Result<String, String> {
        let canonical = self.canonical_json()?;
        Ok(format!("{:x}", Sha256::digest(canonical.as_bytes())))
    }

    fn collect_canonical_topics(&self, id: &str, output: &mut Vec<Value>) {
        let Some(topic) = self.topics.get(id) else {
            return;
        };
        output.push(topic.to_canonical_json());
        for child_id in &topic.child_ids {
            self.collect_canonical_topics(child_id, output);
        }
    }

    pub fn selected(&self, id: Option<&str>) -> Option<&MindmapTopic> {
        id.and_then(|id| self.topics.get(id))
    }

    /// Build the outline snapshot used by virtualized renderers.
    ///
    /// Search traverses the canonical pre-order rather than the `BTreeMap` key
    /// order, caps materialized rows, and reports the complete match count so
    /// the UI can disclose truncation without constructing every row view.
    pub fn outline_snapshot(
        &self,
        query: &str,
        collapsed: &BTreeSet<String>,
    ) -> MindmapOutlineSnapshot {
        let query = query.trim().to_lowercase();
        let Some(root_id) = self.root_id.as_ref() else {
            return MindmapOutlineSnapshot::default();
        };

        if query.is_empty() {
            let mut rows = Vec::new();
            self.append_outline(root_id, collapsed, &mut rows);
            for detached_id in &self.detached_root_ids {
                if detached_id != root_id {
                    self.append_outline(detached_id, collapsed, &mut rows);
                }
            }
            let total_matches = rows.len();
            return MindmapOutlineSnapshot {
                rows,
                total_matches,
                truncated: false,
            };
        }

        let mut rows = Vec::with_capacity(MINDMAP_OUTLINE_SEARCH_LIMIT);
        let mut total_matches = 0usize;
        self.visit_preorder(root_id, &mut |topic| {
            if topic.title.to_lowercase().contains(&query)
                || topic.id.to_lowercase().contains(&query)
            {
                total_matches += 1;
                if rows.len() < MINDMAP_OUTLINE_SEARCH_LIMIT {
                    rows.push(MindmapOutlineRow::from_topic(topic));
                }
            }
        });
        for detached_id in &self.detached_root_ids {
            if detached_id != root_id {
                self.visit_preorder(detached_id, &mut |topic| {
                    if topic.title.to_lowercase().contains(&query)
                        || topic.id.to_lowercase().contains(&query)
                    {
                        total_matches += 1;
                        if rows.len() < MINDMAP_OUTLINE_SEARCH_LIMIT {
                            rows.push(MindmapOutlineRow::from_topic(topic));
                        }
                    }
                });
            }
        }
        MindmapOutlineSnapshot {
            truncated: total_matches > rows.len(),
            rows,
            total_matches,
        }
    }

    pub fn range_topic_ids(&self, owner_id: &str, range: MindmapRange) -> Vec<String> {
        let Some(owner) = self.topics.get(owner_id) else {
            return Vec::new();
        };
        owner
            .child_ids
            .get(range.start..=range.end)
            .map(ToOwned::to_owned)
            .unwrap_or_default()
    }

    pub fn outline_rows(
        &self,
        query: &str,
        collapsed: &std::collections::BTreeSet<String>,
    ) -> Vec<MindmapOutlineRow> {
        self.outline_snapshot(query, collapsed).rows
    }

    /// Stable document order used whenever the UI needs to choose a topic or
    /// present search results. The backing topic map is keyed by opaque IDs and
    /// must never leak its UUID ordering into navigation.
    pub fn preorder_topic_ids(&self) -> Vec<String> {
        let Some(root_id) = self.root_id.as_deref() else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        self.append_preorder(root_id, &mut ids);
        for detached_id in &self.detached_root_ids {
            if detached_id != root_id {
                self.append_preorder(detached_id, &mut ids);
            }
        }
        ids
    }

    fn append_preorder(&self, id: &str, ids: &mut Vec<String>) {
        let Some(topic) = self.topics.get(id) else {
            return;
        };
        ids.push(topic.id.clone());
        for child_id in &topic.child_ids {
            self.append_preorder(child_id, ids);
        }
    }

    /// Resolve the macOS keyboard navigation contract against document order.
    /// Up/down move between adjacent siblings, left returns to the parent, and
    /// right enters the first visible child or falls back to the next sibling.
    pub fn navigation_target(
        &self,
        id: &str,
        direction: MindmapNavigationDirection,
        collapsed: &std::collections::BTreeSet<String>,
    ) -> Option<String> {
        let topic = self.topics.get(id)?;
        match direction {
            MindmapNavigationDirection::Up => self.adjacent_sibling_id(topic, -1),
            MindmapNavigationDirection::Down => self.adjacent_sibling_id(topic, 1),
            MindmapNavigationDirection::Left => topic.parent_id.clone(),
            MindmapNavigationDirection::Right => {
                if !collapsed.contains(id)
                    && let Some(child_id) = topic
                        .child_ids
                        .iter()
                        .find(|child_id| self.topics.contains_key(*child_id))
                {
                    return Some(child_id.clone());
                }
                self.adjacent_sibling_id(topic, 1)
            }
        }
    }

    fn adjacent_sibling_id(&self, topic: &MindmapTopic, offset: isize) -> Option<String> {
        let parent_id = topic.parent_id.as_deref()?;
        let siblings = &self.topics.get(parent_id)?.child_ids;
        let index = siblings.iter().position(|id| id == &topic.id)?;
        let target_index = index.checked_add_signed(offset)?;
        siblings.get(target_index).cloned()
    }

    fn append_outline(
        &self,
        id: &str,
        collapsed: &std::collections::BTreeSet<String>,
        rows: &mut Vec<MindmapOutlineRow>,
    ) {
        let Some(topic) = self.topics.get(id) else {
            return;
        };
        rows.push(MindmapOutlineRow::from_topic(topic));
        if collapsed.contains(id) {
            return;
        }
        for child_id in &topic.child_ids {
            self.append_outline(child_id, collapsed, rows);
        }
    }

    pub fn visit_preorder(&self, id: &str, visit: &mut impl FnMut(&MindmapTopic)) {
        let Some(topic) = self.topics.get(id) else {
            return;
        };
        visit(topic);
        for child_id in &topic.child_ids {
            self.visit_preorder(child_id, visit);
        }
    }

    pub fn visible_topics<'a>(
        &'a self,
        collapsed: &std::collections::BTreeSet<String>,
    ) -> Vec<&'a MindmapTopic> {
        let Some(root_id) = self.root_id.as_deref() else {
            return Vec::new();
        };
        let mut topics = Vec::new();
        self.append_visible(root_id, collapsed, &mut topics);
        for detached_id in &self.detached_root_ids {
            if detached_id != root_id {
                self.append_visible(detached_id, collapsed, &mut topics);
            }
        }
        topics
    }

    fn append_visible<'a>(
        &'a self,
        id: &str,
        collapsed: &std::collections::BTreeSet<String>,
        topics: &mut Vec<&'a MindmapTopic>,
    ) {
        let Some(topic) = self.topics.get(id) else {
            return;
        };
        topics.push(topic);
        if collapsed.contains(id) {
            return;
        }
        for child_id in &topic.child_ids {
            self.append_visible(child_id, collapsed, topics);
        }
    }

    pub fn layout(
        &self,
        collapsed: &std::collections::BTreeSet<String>,
        structure: MindmapGraphStructureDto,
        zoom: f32,
    ) -> MindmapLayout {
        let Some(root_id) = self.root_id.as_deref() else {
            return MindmapLayout::default();
        };
        let mut engine = LayoutEngine::new(self, collapsed, zoom);
        let _ = match structure {
            MindmapGraphStructureDto::MindMap => engine.layout_mindmap(root_id),
            MindmapGraphStructureDto::OrgChart => engine.layout_org_chart(root_id),
            MindmapGraphStructureDto::LogicLeft => engine.layout_tree(root_id, -1.0),
            MindmapGraphStructureDto::LogicRight
            | MindmapGraphStructureDto::Tree
            | MindmapGraphStructureDto::Unknown => engine.layout_tree(root_id, 1.0),
        };
        engine.finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MindmapOutlineRow {
    pub id: String,
    pub title: String,
    pub depth: usize,
    pub child_count: usize,
    pub detached: bool,
    pub is_collapsed: bool,
    pub marker_summary: String,
    pub is_complete: bool,
}

impl MindmapOutlineRow {
    fn from_topic(topic: &MindmapTopic) -> Self {
        Self {
            id: topic.id.clone(),
            title: topic.title.clone(),
            depth: topic.depth,
            child_count: topic.child_ids.len(),
            detached: topic.detached,
            is_collapsed: false,
            marker_summary: topic.marker_summary(),
            is_complete: topic.is_complete,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MindmapOutlineSnapshot {
    pub rows: Vec<MindmapOutlineRow>,
    pub total_matches: usize,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapNodeLayout {
    pub id: String,
    pub center_x: f32,
    pub center_y: f32,
    pub width: f32,
    pub height: f32,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub detached: bool,
    pub collapsed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MindmapEdgeAnchors {
    pub start_x: f32,
    pub start_y: f32,
    pub end_x: f32,
    pub end_y: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapEdgeLayout {
    pub parent_id: String,
    pub child_id: String,
    pub anchors: MindmapEdgeAnchors,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapLayout {
    pub nodes: Vec<MindmapNodeLayout>,
    pub edges: Vec<MindmapEdgeLayout>,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MindmapOverlayRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl MindmapOverlayRect {
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    pub fn center_x(self) -> f32 {
        self.x + self.width / 2.0
    }

    pub fn center_y(self) -> f32 {
        self.y + self.height / 2.0
    }

    pub fn inset(self, amount: f32) -> Self {
        Self {
            x: self.x + amount,
            y: self.y + amount,
            width: (self.width - amount * 2.0).max(0.0),
            height: (self.height - amount * 2.0).max(0.0),
        }
    }

    pub fn outset(self, amount: f32) -> Self {
        self.inset(-amount)
    }
}

pub fn overlay_rect_for_topic_ids(
    layout: &MindmapLayout,
    topic_ids: &[String],
) -> Option<MindmapOverlayRect> {
    let mut nodes = topic_ids
        .iter()
        .filter_map(|id| layout.node(id))
        .map(|node| MindmapOverlayRect {
            x: node.center_x - node.width / 2.0,
            y: node.center_y - node.height / 2.0,
            width: node.width,
            height: node.height,
        });
    let first = nodes.next()?;
    Some(nodes.fold(first, |mut bounds, node| {
        let left = bounds.x.min(node.x);
        let top = bounds.y.min(node.y);
        let right = bounds.right().max(node.right());
        let bottom = bounds.bottom().max(node.bottom());
        bounds.x = left;
        bounds.y = top;
        bounds.width = right - left;
        bounds.height = bottom - top;
        bounds
    }))
}

impl MindmapLayout {
    /// Scene layout geometry is linear in zoom. Reuse the current core or tree
    /// layout while changing zoom instead of reopening and reparsing the XMind
    /// package on every wheel or keyboard zoom step.
    pub fn scaled(&self, factor: f32) -> Self {
        let mut layout = self.clone();
        layout.scale_in_place(factor);
        layout
    }

    /// Apply a uniform zoom transform to the retained scene without allocating
    /// replacement node/edge vectors. The relative ordering of nodes and edge
    /// bounds is preserved, so a `MindmapSceneIndex` remains valid across zoom.
    pub fn scale_in_place(&mut self, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() <= f32::EPSILON {
            return;
        }
        let scale_point = |x: f32, y: f32| (x * factor, y * factor);
        for node in &mut self.nodes {
            (node.center_x, node.center_y) = scale_point(node.center_x, node.center_y);
            node.width = (node.width * factor).max(0.0);
            node.height = (node.height * factor).max(0.0);
        }
        for edge in &mut self.edges {
            (edge.anchors.start_x, edge.anchors.start_y) =
                scale_point(edge.anchors.start_x, edge.anchors.start_y);
            (edge.anchors.end_x, edge.anchors.end_y) =
                scale_point(edge.anchors.end_x, edge.anchors.end_y);
        }
        (self.min_x, self.min_y) = scale_point(self.min_x, self.min_y);
        (self.max_x, self.max_y) = scale_point(self.max_x, self.max_y);
        self.width = (self.width * factor).max(0.0);
        self.height = (self.height * factor).max(0.0);
    }

    /// Project the Core-owned scene JSON into the existing GPUI renderer types.
    /// Node positions, edge anchors, zoom, and detached groups are therefore
    /// shared with the macOS renderer rather than recomputed in the UI.
    pub fn from_scene_json(scene_json: &str) -> Result<Self, String> {
        let scene: Value = serde_json::from_str(scene_json)
            .map_err(|error| format!("invalid_scene_json: {error}"))?;
        let node_values = scene
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| "invalid_scene_nodes: scene.nodes 必须是数组".to_string())?;
        let mut nodes = Vec::with_capacity(node_values.len());
        for value in node_values {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| "invalid_scene_node: node 缺少 id".to_string())?
                .to_owned();
            let rect = value
                .get("rect")
                .and_then(Value::as_object)
                .ok_or_else(|| format!("invalid_scene_node: {id} 缺少 rect"))?;
            let x = scene_number(rect.get("x"), "rect.x")?;
            let y = scene_number(rect.get("y"), "rect.y")?;
            let width = scene_number(rect.get("width"), "rect.width")?.max(0.0);
            let height = scene_number(rect.get("height"), "rect.height")?.max(0.0);
            let depth = value
                .get("depth")
                .and_then(Value::as_u64)
                .unwrap_or_default() as usize;
            nodes.push(MindmapNodeLayout {
                id,
                center_x: x + width / 2.0,
                center_y: y + height / 2.0,
                width,
                height,
                parent_id: value
                    .get("parentId")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                depth,
                detached: value
                    .get("detached")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                collapsed: value
                    .get("collapsed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }

        let mut edges = Vec::new();
        if let Some(edge_values) = scene.get("edges").and_then(Value::as_array) {
            for value in edge_values {
                let parent_id = value
                    .get("parentId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "invalid_scene_edge: edge 缺少 parentId".to_string())?
                    .to_owned();
                let child_id = value
                    .get("childId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "invalid_scene_edge: edge 缺少 childId".to_string())?
                    .to_owned();
                let start = value
                    .get("start")
                    .and_then(Value::as_object)
                    .ok_or_else(|| "invalid_scene_edge: edge 缺少 start".to_string())?;
                let end = value
                    .get("end")
                    .and_then(Value::as_object)
                    .ok_or_else(|| "invalid_scene_edge: edge 缺少 end".to_string())?;
                edges.push(MindmapEdgeLayout {
                    parent_id,
                    child_id,
                    anchors: MindmapEdgeAnchors {
                        start_x: scene_number(start.get("x"), "start.x")?,
                        start_y: scene_number(start.get("y"), "start.y")?,
                        end_x: scene_number(end.get("x"), "end.x")?,
                        end_y: scene_number(end.get("y"), "end.y")?,
                    },
                });
            }
        }

        let bounds = scene.get("bounds").and_then(Value::as_object);
        let min_x = bounds
            .and_then(|bounds| scene_number(bounds.get("x"), "bounds.x").ok())
            .unwrap_or_else(|| {
                nodes
                    .iter()
                    .map(|node| node.center_x - node.width / 2.0)
                    .fold(f32::INFINITY, f32::min)
            });
        let min_y = bounds
            .and_then(|bounds| scene_number(bounds.get("y"), "bounds.y").ok())
            .unwrap_or_else(|| {
                nodes
                    .iter()
                    .map(|node| node.center_y - node.height / 2.0)
                    .fold(f32::INFINITY, f32::min)
            });
        let width = bounds
            .and_then(|bounds| scene_number(bounds.get("width"), "bounds.width").ok())
            .unwrap_or_else(|| {
                nodes
                    .iter()
                    .map(|node| node.center_x + node.width / 2.0)
                    .fold(f32::NEG_INFINITY, f32::max)
                    - min_x
            })
            .max(0.0);
        let height = bounds
            .and_then(|bounds| scene_number(bounds.get("height"), "bounds.height").ok())
            .unwrap_or_else(|| {
                nodes
                    .iter()
                    .map(|node| node.center_y + node.height / 2.0)
                    .fold(f32::NEG_INFINITY, f32::max)
                    - min_y
            })
            .max(0.0);
        let (min_x, min_y) = if nodes.is_empty() {
            (0.0, 0.0)
        } else {
            (min_x, min_y)
        };
        Ok(Self {
            nodes,
            edges,
            min_x,
            min_y,
            max_x: min_x + width,
            max_y: min_y + height,
            width,
            height,
        })
    }

    pub fn node(&self, id: &str) -> Option<&MindmapNodeLayout> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<&MindmapNodeLayout> {
        self.nodes.iter().rev().find(|node| {
            let left = node.center_x - node.width / 2.0;
            let top = node.center_y - node.height / 2.0;
            x >= left && x <= left + node.width && y >= top && y <= top + node.height
        })
    }

    /// Choose connectors on the node side that faces the other node. Org charts
    /// and tree charts use vertical anchors; side layouts use the actual branch
    /// direction so left-side mindmap branches and logic-left never cut through
    /// their nodes.
    pub fn edge_anchors(
        &self,
        parent_id: &str,
        child_id: &str,
        structure: MindmapGraphStructureDto,
    ) -> Option<MindmapEdgeAnchors> {
        if let Some(edge) = self
            .edges
            .iter()
            .find(|edge| edge.parent_id == parent_id && edge.child_id == child_id)
        {
            return Some(edge.anchors);
        }
        let parent = self.node(parent_id)?;
        let child = self.node(child_id)?;
        if structure == MindmapGraphStructureDto::OrgChart {
            return Some(MindmapEdgeAnchors {
                start_x: parent.center_x,
                start_y: parent.center_y + parent.height / 2.0,
                end_x: child.center_x,
                end_y: child.center_y - child.height / 2.0,
            });
        }
        if child.center_x < parent.center_x {
            Some(MindmapEdgeAnchors {
                start_x: parent.center_x - parent.width / 2.0,
                start_y: parent.center_y,
                end_x: child.center_x + child.width / 2.0,
                end_y: child.center_y,
            })
        } else {
            Some(MindmapEdgeAnchors {
                start_x: parent.center_x + parent.width / 2.0,
                start_y: parent.center_y,
                end_x: child.center_x - child.width / 2.0,
                end_y: child.center_y,
            })
        }
    }
}

/// Immutable broad-phase index for a retained mindmap scene.
///
/// Native renderers can reuse this index across pan/zoom frames. Queries keep
/// the scene's stable render order and only inspect the vertical band that can
/// intersect the viewport plus the narrow overscan allowance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MindmapSceneIndex {
    nodes_by_min_y: Vec<usize>,
    nodes_by_id: HashMap<String, usize>,
    edges_by_child: HashMap<String, usize>,
    edges_by_min_y: Vec<usize>,
    max_node_height: f32,
    max_edge_height: f32,
}

impl MindmapSceneIndex {
    pub fn new(layout: &MindmapLayout) -> Self {
        let mut index = Self::default();
        index.rebuild(layout);
        index
    }

    pub fn rebuild(&mut self, layout: &MindmapLayout) {
        self.nodes_by_min_y.clear();
        self.nodes_by_min_y.extend(0..layout.nodes.len());
        self.nodes_by_id.clear();
        self.nodes_by_id.reserve(layout.nodes.len());
        for (index, node) in layout.nodes.iter().enumerate() {
            self.nodes_by_id.entry(node.id.clone()).or_insert(index);
        }
        self.max_node_height = layout
            .nodes
            .iter()
            .map(|node| node.height.max(0.0))
            .fold(0.0, f32::max);
        self.nodes_by_min_y.sort_unstable_by(|left, right| {
            let left = &layout.nodes[*left];
            let right = &layout.nodes[*right];
            (left.center_y - left.height / 2.0).total_cmp(&(right.center_y - right.height / 2.0))
        });

        self.edges_by_child.clear();
        self.edges_by_child.reserve(layout.edges.len());
        for (edge_index, edge) in layout.edges.iter().enumerate() {
            self.edges_by_child
                .entry(edge.child_id.clone())
                .or_insert(edge_index);
        }
        self.edges_by_min_y.clear();
        self.edges_by_min_y.extend(0..layout.edges.len());
        self.max_edge_height = layout
            .edges
            .iter()
            .map(|edge| (edge.anchors.start_y - edge.anchors.end_y).abs().max(0.0))
            .fold(0.0, f32::max);
        self.edges_by_min_y.sort_unstable_by(|left, right| {
            let left = &layout.edges[*left].anchors;
            let right = &layout.edges[*right].anchors;
            left.start_y
                .min(left.end_y)
                .total_cmp(&right.start_y.min(right.end_y))
        });
    }

    /// Scale cached vertical extents after `MindmapLayout::scale_in_place`.
    pub fn scale_in_place(&mut self, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() <= f32::EPSILON {
            return;
        }
        self.max_node_height = (self.max_node_height * factor).max(0.0);
        self.max_edge_height = (self.max_edge_height * factor).max(0.0);
    }

    pub fn node_count(&self) -> usize {
        self.nodes_by_min_y.len()
    }

    pub fn node(&self, id: &str) -> Option<usize> {
        self.nodes_by_id.get(id).copied()
    }

    pub fn edge(&self, child_id: &str) -> Option<usize> {
        self.edges_by_child.get(child_id).copied()
    }

    pub fn collect_visible_node_indices(
        &self,
        layout: &MindmapLayout,
        viewport: &MindmapViewport,
        output: &mut Vec<usize>,
    ) {
        output.clear();
        if self.nodes_by_min_y.len() != layout.nodes.len() || layout.nodes.is_empty() {
            return;
        }
        let first_top = viewport.min_y - self.max_node_height;
        let start = self.nodes_by_min_y.partition_point(|index| {
            let node = &layout.nodes[*index];
            node.center_y - node.height / 2.0 < first_top
        });
        for index in &self.nodes_by_min_y[start..] {
            let node = &layout.nodes[*index];
            let top = node.center_y - node.height / 2.0;
            if top > viewport.max_y {
                break;
            }
            if viewport.intersects_rect(node.center_x, node.center_y, node.width, node.height) {
                output.push(*index);
            }
        }
        // Rendering iterates the retained layout order; keep that exact order
        // so culling never changes overlap/z-order or selection hit order.
        output.sort_unstable();
    }

    pub fn collect_visible_edge_indices(
        &self,
        layout: &MindmapLayout,
        viewport: &MindmapViewport,
        padding: f32,
        output: &mut Vec<usize>,
    ) {
        output.clear();
        if self.edges_by_min_y.len() != layout.edges.len() || layout.edges.is_empty() {
            return;
        }
        let padding = padding.max(0.0);
        let first_top = viewport.min_y - self.max_edge_height - padding;
        let start = self.edges_by_min_y.partition_point(|index| {
            let anchors = &layout.edges[*index].anchors;
            anchors.start_y.min(anchors.end_y) < first_top
        });
        for index in &self.edges_by_min_y[start..] {
            let edge = &layout.edges[*index];
            let top = edge.anchors.start_y.min(edge.anchors.end_y);
            if top > viewport.max_y + padding {
                break;
            }
            if viewport.intersects_segment(
                edge.anchors.start_x,
                edge.anchors.start_y,
                edge.anchors.end_x,
                edge.anchors.end_y,
                padding,
            ) {
                output.push(*index);
            }
        }
        output.sort_unstable();
    }
}

/// Layout-space rectangle used to cull GPUI canvas nodes and connector paths.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MindmapViewport {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl MindmapViewport {
    pub fn from_canvas(
        canvas_width: f32,
        canvas_height: f32,
        layout: &MindmapLayout,
        pan_x: f32,
        pan_y: f32,
        overscan: f32,
    ) -> Self {
        let origin_x = (canvas_width - layout.width) / 2.0 - layout.min_x + pan_x;
        let origin_y = (canvas_height - layout.height) / 2.0 - layout.min_y + pan_y;
        Self {
            min_x: -overscan - origin_x,
            min_y: -overscan - origin_y,
            max_x: canvas_width + overscan - origin_x,
            max_y: canvas_height + overscan - origin_y,
        }
    }

    pub fn intersects_rect(&self, center_x: f32, center_y: f32, width: f32, height: f32) -> bool {
        let half_width = width.max(0.0) / 2.0;
        let half_height = height.max(0.0) / 2.0;
        center_x + half_width >= self.min_x
            && center_x - half_width <= self.max_x
            && center_y + half_height >= self.min_y
            && center_y - half_height <= self.max_y
    }

    pub fn intersects_segment(
        &self,
        start_x: f32,
        start_y: f32,
        end_x: f32,
        end_y: f32,
        padding: f32,
    ) -> bool {
        let min_x = start_x.min(end_x) - padding.max(0.0);
        let max_x = start_x.max(end_x) + padding.max(0.0);
        let min_y = start_y.min(end_y) - padding.max(0.0);
        let max_y = start_y.max(end_y) + padding.max(0.0);
        max_x >= self.min_x && min_x <= self.max_x && max_y >= self.min_y && min_y <= self.max_y
    }
}

struct LayoutEngine<'a> {
    tree: &'a MindmapTree,
    collapsed: &'a std::collections::BTreeSet<String>,
    zoom: f32,
    nodes: BTreeMap<String, MindmapNodeLayout>,
    next_leaf: f32,
}

impl<'a> LayoutEngine<'a> {
    fn new(
        tree: &'a MindmapTree,
        collapsed: &'a std::collections::BTreeSet<String>,
        zoom: f32,
    ) -> Self {
        Self {
            tree,
            collapsed,
            zoom: zoom.clamp(0.25, 2.5),
            nodes: BTreeMap::new(),
            next_leaf: 0.0,
        }
    }

    fn node_width(&self, topic: &MindmapTopic) -> f32 {
        let marker_chars = topic.marker_summary().chars().count().min(18) as f32;
        let chars = (topic.title.chars().count() as f32 + marker_chars / 2.0).min(34.0);
        ((MIN_NODE_WIDTH + chars * 5.6) * self.zoom)
            .clamp(MIN_NODE_WIDTH * self.zoom, MAX_NODE_WIDTH * self.zoom)
    }

    fn node_height(&self, topic: &MindmapTopic) -> f32 {
        let marker_row = if topic.marker_summary().is_empty() {
            0.0
        } else {
            14.0
        };
        (NODE_HEIGHT + marker_row) * self.zoom
    }

    fn child_y_gap(&self) -> f32 {
        (NODE_HEIGHT + VERTICAL_GAP) * self.zoom
    }

    fn horizontal_step(&self) -> f32 {
        (MAX_NODE_WIDTH + HORIZONTAL_GAP) * self.zoom * 0.78
    }

    fn layout_tree(&mut self, root_id: &str, direction: f32) -> f32 {
        self.layout_vertical_branch(root_id, 0, direction)
    }

    fn layout_vertical_branch(&mut self, id: &str, depth: usize, direction: f32) -> f32 {
        let Some(topic) = self.tree.topics.get(id) else {
            return 0.0;
        };
        let children = if self.collapsed.contains(id) {
            &[][..]
        } else {
            topic.child_ids.as_slice()
        };
        let y = if children.is_empty() {
            let y = self.next_leaf;
            self.next_leaf += self.child_y_gap();
            y
        } else {
            let child_centers = children
                .iter()
                .map(|child| self.layout_vertical_branch(child, depth + 1, direction))
                .collect::<Vec<_>>();
            child_centers.iter().sum::<f32>() / child_centers.len().max(1) as f32
        };
        self.nodes.insert(
            id.to_owned(),
            MindmapNodeLayout {
                id: id.to_owned(),
                center_x: direction * depth as f32 * self.horizontal_step(),
                center_y: y,
                width: self.node_width(topic),
                height: self.node_height(topic),
                parent_id: topic.parent_id.clone(),
                depth,
                detached: topic.detached,
                collapsed: self.collapsed.contains(id),
            },
        );
        y
    }

    fn layout_mindmap(&mut self, root_id: &str) -> f32 {
        let Some(root) = self.tree.topics.get(root_id) else {
            return 0.0;
        };
        let children = if self.collapsed.contains(root_id) {
            Vec::new()
        } else {
            root.child_ids.clone()
        };
        let split = children.len().div_ceil(2);
        let mut right_centers = Vec::new();
        for child in &children[..split] {
            self.next_leaf = 0.0;
            right_centers.push(self.layout_mindmap_branch(child, 1, 1.0));
        }
        let right_top = right_centers.iter().copied().fold(f32::INFINITY, f32::min);
        let right_bottom = right_centers
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let mut left_centers = Vec::new();
        for child in &children[split..] {
            self.next_leaf = 0.0;
            left_centers.push(self.layout_mindmap_branch(child, 1, -1.0));
        }
        let left_top = left_centers.iter().copied().fold(f32::INFINITY, f32::min);
        let left_bottom = left_centers
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        let y = if left_centers.is_empty() && right_centers.is_empty() {
            0.0
        } else if left_centers.is_empty() {
            (right_top + right_bottom) / 2.0
        } else if right_centers.is_empty() {
            (left_top + left_bottom) / 2.0
        } else {
            let right_mid = (right_top + right_bottom) / 2.0;
            let left_mid = (left_top + left_bottom) / 2.0;
            (right_mid + left_mid) / 2.0
        };
        self.nodes.insert(
            root_id.to_owned(),
            MindmapNodeLayout {
                id: root_id.to_owned(),
                center_x: 0.0,
                center_y: y,
                width: self.node_width(root),
                height: self.node_height(root),
                parent_id: None,
                depth: 0,
                detached: false,
                collapsed: self.collapsed.contains(root_id),
            },
        );
        y
    }

    fn layout_mindmap_branch(&mut self, id: &str, depth: usize, direction: f32) -> f32 {
        let Some(topic) = self.tree.topics.get(id) else {
            return 0.0;
        };
        let children = if self.collapsed.contains(id) {
            &[][..]
        } else {
            topic.child_ids.as_slice()
        };
        let y = if children.is_empty() {
            let y = self.next_leaf;
            self.next_leaf += self.child_y_gap();
            y
        } else {
            let child_centers = children
                .iter()
                .map(|child| self.layout_mindmap_branch(child, depth + 1, direction))
                .collect::<Vec<_>>();
            child_centers.iter().sum::<f32>() / child_centers.len().max(1) as f32
        };
        self.nodes.insert(
            id.to_owned(),
            MindmapNodeLayout {
                id: id.to_owned(),
                center_x: direction * depth as f32 * self.horizontal_step(),
                center_y: y,
                width: self.node_width(topic),
                height: self.node_height(topic),
                parent_id: topic.parent_id.clone(),
                depth,
                detached: topic.detached,
                collapsed: self.collapsed.contains(id),
            },
        );
        y
    }

    fn layout_org_chart(&mut self, root_id: &str) -> f32 {
        self.layout_org_branch(root_id, 0)
    }

    fn layout_org_branch(&mut self, id: &str, depth: usize) -> f32 {
        let Some(topic) = self.tree.topics.get(id) else {
            return 0.0;
        };
        let children = if self.collapsed.contains(id) {
            &[][..]
        } else {
            topic.child_ids.as_slice()
        };
        let center_x = if children.is_empty() {
            let x = self.next_leaf;
            self.next_leaf += self.node_width(topic) + 28.0 * self.zoom;
            x
        } else {
            let child_centers = children
                .iter()
                .map(|child| self.layout_org_branch(child, depth + 1))
                .collect::<Vec<_>>();
            child_centers.iter().sum::<f32>() / child_centers.len().max(1) as f32
        };
        let center_y = depth as f32 * (NODE_HEIGHT + 76.0) * self.zoom;
        self.nodes.insert(
            id.to_owned(),
            MindmapNodeLayout {
                id: id.to_owned(),
                center_x,
                center_y,
                width: self.node_width(topic),
                height: self.node_height(topic),
                parent_id: topic.parent_id.clone(),
                depth,
                detached: topic.detached,
                collapsed: self.collapsed.contains(id),
            },
        );
        center_x
    }

    fn finish(self) -> MindmapLayout {
        let mut nodes = self.nodes.into_values().collect::<Vec<_>>();
        nodes.sort_by(|left, right| {
            left.depth
                .cmp(&right.depth)
                .then_with(|| left.center_y.total_cmp(&right.center_y))
                .then_with(|| left.center_x.total_cmp(&right.center_x))
                .then_with(|| left.id.cmp(&right.id))
        });
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for node in &nodes {
            min_x = min_x.min(node.center_x - node.width / 2.0);
            max_x = max_x.max(node.center_x + node.width / 2.0);
            min_y = min_y.min(node.center_y - node.height / 2.0);
            max_y = max_y.max(node.center_y + node.height / 2.0);
        }
        if nodes.is_empty() {
            min_x = 0.0;
            min_y = 0.0;
            max_x = 0.0;
            max_y = 0.0;
        }
        MindmapLayout {
            nodes,
            edges: Vec::new(),
            min_x,
            min_y,
            max_x,
            max_y,
            width: (max_x - min_x).max(0.0),
            height: (max_y - min_y).max(0.0),
        }
    }
}

fn scene_number(value: Option<&Value>, field: &str) -> Result<f32, String> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map(|value| value as f32)
        .ok_or_else(|| format!("invalid_scene_number: {field} 必须是有限数字"))
}

pub fn topic_json(content_json: &str, topic_id: &str) -> Option<String> {
    let root: Value = serde_json::from_str(content_json).ok()?;
    fn find(value: &Value, topic_id: &str) -> Option<Value> {
        if value.get("id").and_then(Value::as_str) == Some(topic_id) {
            return Some(value.clone());
        }
        if let Some(object) = value.as_object() {
            for child in object.values() {
                if let Some(found) = find(child, topic_id) {
                    return Some(found);
                }
            }
        }
        if let Some(values) = value.as_array() {
            for child in values {
                if let Some(found) = find(child, topic_id) {
                    return Some(found);
                }
            }
        }
        None
    }
    serde_json::to_string(&find(&root, topic_id)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: &str = r#"[
      {
        "id": "sheet-1",
        "rootTopic": {
          "id": "root",
          "title": "Root",
          "children": {
            "attached": [
              {
                "id": "a",
                "title": "Alpha",
                "markers": [{"markerId": "priority-2"}],
                "children": {"attached": [{"id": "a1", "title": "Alpha child"}]}
              },
              {
                "id": "b",
                "title": "Beta",
                "markers": [{"markerId": "task-done"}]
              }
            ]
          }
        }
      }
    ]"#;

    #[test]
    fn parses_tree_markers_and_copyable_topic_json() {
        let tree = MindmapTree::from_content_json(CONTENT).unwrap();
        assert_eq!(tree.root_id.as_deref(), Some("root"));
        assert_eq!(tree.topics.len(), 4);
        assert_eq!(tree.topics["a"].child_ids, vec!["a1".to_string()]);
        assert_eq!(tree.topics["a"].markers[0].label, "P2");
        assert!(tree.topics["b"].is_complete);
        let copied = topic_json(CONTENT, "a").unwrap();
        assert!(copied.contains("\"a1\""));
    }

    #[test]
    fn preorder_and_search_follow_document_order_not_topic_map_order() {
        let content = r#"[{
          "id": "sheet",
          "rootTopic": {
            "id": "root",
            "title": "Root",
            "children": {"attached": [
              {
                "id": "z-first",
                "title": "First topic",
                "children": {"attached": [
                  {"id": "m-child", "title": "Topic child"}
                ]}
              },
              {"id": "a-second", "title": "Second topic"}
            ]}
          }
        }]"#;
        let tree = MindmapTree::from_content_json(content).unwrap();
        assert_eq!(
            tree.preorder_topic_ids(),
            vec!["root", "z-first", "m-child", "a-second"]
        );
        let rows = tree.outline_rows("topic", &std::collections::BTreeSet::new());
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            vec!["z-first", "m-child", "a-second"]
        );
    }

    #[test]
    fn keyboard_navigation_matches_macos_sibling_and_child_contract() {
        let content = r#"[{
          "id": "sheet",
          "rootTopic": {
            "id": "root",
            "title": "Root",
            "children": {"attached": [
              {
                "id": "first",
                "title": "First",
                "children": {"attached": [{"id": "child", "title": "Child"}]}
              },
              {"id": "second", "title": "Second"},
              {"id": "third", "title": "Third"}
            ]}
          }
        }]"#;
        let tree = MindmapTree::from_content_json(content).unwrap();
        let collapsed = std::collections::BTreeSet::new();
        let target = |id, direction| tree.navigation_target(id, direction, &collapsed);

        assert_eq!(
            target("second", MindmapNavigationDirection::Up).as_deref(),
            Some("first")
        );
        assert_eq!(
            target("first", MindmapNavigationDirection::Down).as_deref(),
            Some("second")
        );
        assert_eq!(
            target("first", MindmapNavigationDirection::Left).as_deref(),
            Some("root")
        );
        assert_eq!(
            target("first", MindmapNavigationDirection::Right).as_deref(),
            Some("child")
        );
        assert_eq!(
            target("child", MindmapNavigationDirection::Left).as_deref(),
            Some("first")
        );
        assert_eq!(target("root", MindmapNavigationDirection::Left), None);

        let mut collapsed = collapsed;
        collapsed.insert("first".to_string());
        assert_eq!(
            tree.navigation_target("first", MindmapNavigationDirection::Right, &collapsed)
                .as_deref(),
            Some("second")
        );
    }

    #[test]
    fn outline_respects_collapse_and_search() {
        let tree = MindmapTree::from_content_json(CONTENT).unwrap();
        let mut collapsed = std::collections::BTreeSet::new();
        assert_eq!(tree.outline_rows("", &collapsed).len(), 4);
        collapsed.insert("a".to_string());
        let rows = tree.outline_rows("", &collapsed);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.id != "a1"));
        let matches = tree.outline_rows("child", &collapsed);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "a1");
    }

    #[test]
    fn layouts_cover_every_visible_topic_without_duplicate_nodes() {
        let tree = MindmapTree::from_content_json(CONTENT).unwrap();
        let collapsed = std::collections::BTreeSet::new();
        for structure in [
            MindmapGraphStructureDto::MindMap,
            MindmapGraphStructureDto::LogicRight,
            MindmapGraphStructureDto::LogicLeft,
            MindmapGraphStructureDto::OrgChart,
            MindmapGraphStructureDto::Tree,
        ] {
            let layout = tree.layout(&collapsed, structure, 0.82);
            assert_eq!(layout.nodes.len(), 4);
            let ids = layout
                .nodes
                .iter()
                .map(|node| node.id.as_str())
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(ids.len(), layout.nodes.len());
            assert!(layout.width > 0.0);
            assert!(layout.height > 0.0);
        }
    }

    #[test]
    fn zoom_changes_layout_geometry() {
        let tree = MindmapTree::from_content_json(CONTENT).unwrap();
        let collapsed = std::collections::BTreeSet::new();
        let small = tree.layout(&collapsed, MindmapGraphStructureDto::LogicRight, 0.5);
        let large = tree.layout(&collapsed, MindmapGraphStructureDto::LogicRight, 1.5);
        assert!(large.width > small.width);
        assert!(large.height > small.height);
    }

    #[test]
    fn retained_scene_index_matches_linear_viewport_culling_in_layout_order() {
        let children = (1..=512)
            .map(|index| {
                json!({
                    "id": format!("node-{index:04}"),
                    "title": format!("Topic {index:04}"),
                })
            })
            .collect::<Vec<_>>();
        let content = json!([{
            "id": "sheet",
            "rootTopic": {
                "id": "root",
                "title": "Root",
                "children": {"attached": children}
            }
        }]);
        let tree = MindmapTree::from_content_json(&content.to_string()).unwrap();
        let mut layout = tree.layout(&BTreeSet::new(), MindmapGraphStructureDto::LogicRight, 0.82);
        let node_positions = layout
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect::<HashMap<_, _>>();
        layout.edges = layout
            .nodes
            .iter()
            .filter_map(|node| {
                let parent_id = node.parent_id.clone()?;
                let parent = node_positions.get(parent_id.as_str())?;
                Some(MindmapEdgeLayout {
                    parent_id,
                    child_id: node.id.clone(),
                    anchors: MindmapEdgeAnchors {
                        start_x: parent.center_x + parent.width / 2.0,
                        start_y: parent.center_y,
                        end_x: node.center_x - node.width / 2.0,
                        end_y: node.center_y,
                    },
                })
            })
            .collect();
        let mut index = MindmapSceneIndex::new(&layout);
        let mut actual_nodes = Vec::new();
        let mut actual_edges = Vec::new();
        for (canvas_height, pan_y) in [
            (180.0, 0.0),
            (320.0, -1_200.0),
            (540.0, 900.0),
            (760.0, 2_400.0),
        ] {
            let viewport =
                MindmapViewport::from_canvas(1180.0, canvas_height, &layout, 0.0, pan_y, 80.0);
            index.collect_visible_node_indices(&layout, &viewport, &mut actual_nodes);
            let expected_nodes = layout
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| {
                    viewport.intersects_rect(node.center_x, node.center_y, node.width, node.height)
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            assert_eq!(actual_nodes, expected_nodes);

            index.collect_visible_edge_indices(&layout, &viewport, 4.0, &mut actual_edges);
            let expected_edges = layout
                .edges
                .iter()
                .enumerate()
                .filter(|(_, edge)| {
                    viewport.intersects_segment(
                        edge.anchors.start_x,
                        edge.anchors.start_y,
                        edge.anchors.end_x,
                        edge.anchors.end_y,
                        4.0,
                    )
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            assert_eq!(actual_edges, expected_edges);
        }

        layout.scale_in_place(1.5);
        index.scale_in_place(1.5);
        let viewport = MindmapViewport::from_canvas(1180.0, 760.0, &layout, 0.0, 0.0, 80.0);
        index.collect_visible_node_indices(&layout, &viewport, &mut actual_nodes);
        let expected_nodes = layout
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                viewport.intersects_rect(node.center_x, node.center_y, node.width, node.height)
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        assert_eq!(actual_nodes, expected_nodes);
    }

    #[test]
    fn scaled_layout_matches_a_fresh_zoom_layout() {
        let tree = MindmapTree::from_content_json(CONTENT).unwrap();
        let collapsed = std::collections::BTreeSet::new();
        let base = tree.layout(&collapsed, MindmapGraphStructureDto::LogicRight, 1.0);
        let scaled = base.scaled(1.5);
        let direct = tree.layout(&collapsed, MindmapGraphStructureDto::LogicRight, 1.5);

        assert!((scaled.width - direct.width).abs() < 0.01);
        assert!((scaled.height - direct.height).abs() < 0.01);
        assert_eq!(scaled.nodes.len(), direct.nodes.len());
        for (scaled_node, direct_node) in scaled.nodes.iter().zip(&direct.nodes) {
            assert_eq!(scaled_node.id, direct_node.id);
            assert!((scaled_node.center_x - direct_node.center_x).abs() < 0.01);
            assert!((scaled_node.center_y - direct_node.center_y).abs() < 0.01);
            assert!((scaled_node.width - direct_node.width).abs() < 0.01);
            assert!((scaled_node.height - direct_node.height).abs() < 0.01);
        }
    }
}
