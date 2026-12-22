use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownLiveBlock {
    pub range: Range<usize>,
    pub source: String,
}

pub fn is_markdown_atx_heading(line: &str) -> bool {
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    (1..=6).contains(&hashes)
        && line
            .chars()
            .nth(hashes)
            .is_some_and(|character| character == ' ' || character == '\t')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkdownLiveHeading {
    pub level: usize,
    pub prefix_len: usize,
}

pub fn markdown_live_heading(source: &str) -> Option<MarkdownLiveHeading> {
    let line = source.trim_end_matches(['\r', '\n']);
    if line.contains('\r') || line.contains('\n') {
        return None;
    }
    let leading_spaces = line.bytes().take_while(|byte| *byte == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let hashes = line[leading_spaces..]
        .bytes()
        .take_while(|byte| *byte == b'#')
        .count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let separator = leading_spaces + hashes;
    let boundary = *line.as_bytes().get(separator)?;
    if boundary != b' ' && boundary != b'\t' {
        return None;
    }
    Some(MarkdownLiveHeading {
        level: hashes,
        prefix_len: separator + 1,
    })
}

pub fn markdown_heading_metrics(level: usize) -> (f32, f32) {
    match level {
        1 => (1.8, 1.25),
        2 => (4.0 / 3.0, 1.35),
        3 => (17.0 / 15.0, 1.35),
        4 => (1.0, 1.35),
        5 => (14.0 / 15.0, 1.35),
        _ => (13.0 / 15.0, 1.35),
    }
}

pub fn markdown_visual_rows(source: &str, font_size: f32, ascii_em: f32) -> usize {
    const WRAP_WIDTH: f32 = 760.0;
    source
        .split('\n')
        .map(|line| {
            let width_em = line
                .chars()
                .map(|character| if character.is_ascii() { ascii_em } else { 1.0 })
                .sum::<f32>();
            ((width_em * font_size) / WRAP_WIDTH).ceil().max(1.0) as usize
        })
        .sum::<usize>()
        .max(1)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownContinuation {
    pub line_start: usize,
    pub line_end: usize,
    pub insertion: String,
    pub cursor_offset: usize,
    pub has_content: bool,
    pub insert_at_line_end: bool,
}

pub fn markdown_line_bounds(source: &str, cursor: usize) -> Option<(usize, usize)> {
    let cursor = cursor.min(source.len());
    if !source.is_char_boundary(cursor) {
        return None;
    }
    let line_start = source[..cursor].rfind('\n').map_or(0, |offset| offset + 1);
    let line_end = source[cursor..]
        .find('\n')
        .map_or(source.len(), |offset| cursor + offset);
    Some((line_start, line_end))
}

pub fn markdown_task_content(content: &str) -> Option<&str> {
    ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|prefix| content.strip_prefix(prefix))
}

pub fn markdown_list_continuation(source: &str, cursor: usize) -> Option<MarkdownContinuation> {
    let (line_start, line_end) = markdown_line_bounds(source, cursor)?;
    let line = &source[line_start..line_end];
    let indent_len = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];

    let (next_list_marker, content) = if let Some((bullet, after_bullet)) = ["-", "*", "+"]
        .iter()
        .find_map(|bullet| rest.strip_prefix(bullet).map(|after| (*bullet, after)))
        .filter(|(_, after)| after.starts_with(' ') || after.starts_with('\t'))
    {
        let whitespace = after_bullet.chars().next()?;
        (
            format!("{indent}{bullet} "),
            &after_bullet[whitespace.len_utf8()..],
        )
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let number = rest[..digits].parse::<u64>().ok()?;
        let delimiter = rest[digits..].chars().next()?;
        if delimiter != '.' && delimiter != ')' {
            return None;
        }
        let after_delimiter = &rest[digits + delimiter.len_utf8()..];
        let whitespace = after_delimiter.chars().next()?;
        if whitespace != ' ' && whitespace != '\t' {
            return None;
        }
        (
            format!("{indent}{}{delimiter} ", number.saturating_add(1)),
            &after_delimiter[whitespace.len_utf8()..],
        )
    };

    let (next_marker, has_content) = if let Some(task_content) = markdown_task_content(content) {
        (
            format!("{next_list_marker}[ ] "),
            !task_content.trim().is_empty(),
        )
    } else {
        (next_list_marker, !content.trim().is_empty())
    };
    let insertion = format!("\n{next_marker}");
    let cursor_offset = insertion.len();
    Some(MarkdownContinuation {
        line_start,
        line_end,
        insertion,
        cursor_offset,
        has_content,
        insert_at_line_end: false,
    })
}

pub fn markdown_blockquote_continuation(
    source: &str,
    cursor: usize,
) -> Option<MarkdownContinuation> {
    let (line_start, line_end) = markdown_line_bounds(source, cursor)?;
    let line = &source[line_start..line_end];
    let indent_len = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    let after_indent = &line[indent_len..];
    let mut offset = 0;
    let mut levels = 0;
    loop {
        let remaining = &after_indent[offset..];
        if !remaining.starts_with('>') {
            break;
        }
        offset += 1;
        levels += 1;
        if after_indent[offset..].starts_with(' ') {
            offset += 1;
        }
    }
    if levels == 0 {
        return None;
    }
    let content = &after_indent[offset..];
    let content_cursor = cursor.saturating_sub(line_start + indent_len + offset);
    let quote_prefix = format!("{}{}", &line[..indent_len], "> ".repeat(levels));
    let (next_marker, has_content) =
        if let Some(list) = markdown_list_continuation(content, content_cursor) {
            let next_list = list.insertion.strip_prefix('\n').unwrap_or(&list.insertion);
            (format!("{quote_prefix}{next_list}"), list.has_content)
        } else {
            (quote_prefix, !content.trim().is_empty())
        };
    let insertion = format!("\n{next_marker}");
    let cursor_offset = insertion.len();
    Some(MarkdownContinuation {
        line_start,
        line_end,
        insertion,
        cursor_offset,
        has_content,
        insert_at_line_end: false,
    })
}

pub fn markdown_table_cells(line: &str) -> Option<Vec<&str>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let body = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let body = body.strip_suffix('|').unwrap_or(body);
    Some(body.split('|').collect())
}

pub fn markdown_table_separator(line: &str) -> bool {
    let Some(cells) = markdown_table_cells(line) else {
        return false;
    };
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim();
            !cell.is_empty()
                && cell.contains('-')
                && cell
                    .trim_matches(':')
                    .chars()
                    .all(|character| character == '-')
        })
}

pub fn markdown_block_is_table(source: &str) -> bool {
    let lines = source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    !lines.is_empty() && lines.iter().all(|line| line.trim_start().starts_with('|'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownTableAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownTableCell {
    pub text: String,
    /// Byte offset of the trimmed cell content within the table block source.
    pub content_offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownTable {
    pub headers: Vec<MarkdownTableCell>,
    pub alignments: Vec<MarkdownTableAlign>,
    pub rows: Vec<Vec<MarkdownTableCell>>,
}

fn parse_markdown_table_line(line: &str, line_start: usize) -> Vec<MarkdownTableCell> {
    let trimmed_end = line.trim_end();
    let Some(first_pipe) = trimmed_end.find('|') else {
        return Vec::new();
    };
    let mut start = first_pipe + 1;
    let mut end = trimmed_end.len();
    if trimmed_end.ends_with('|') && end > start {
        end -= 1;
    }
    let mut spans = Vec::<(usize, usize)>::new();
    let mut cursor = start;
    let bytes = trimmed_end.as_bytes();
    while cursor <= end {
        if cursor == end {
            spans.push((start, end));
            break;
        }
        if bytes[cursor] == b'\\' {
            cursor = (cursor + 2).min(end);
            continue;
        }
        if bytes[cursor] == b'|' {
            spans.push((start, cursor));
            start = cursor + 1;
        }
        cursor += 1;
    }

    spans
        .into_iter()
        .map(|(segment_start, segment_end)| {
            let raw = &trimmed_end[segment_start..segment_end];
            let leading = raw.len() - raw.trim_start().len();
            let text = raw.trim().to_string();
            MarkdownTableCell {
                text,
                content_offset: line_start + segment_start + leading,
            }
        })
        .collect()
}

pub fn parse_markdown_table(source: &str) -> Option<MarkdownTable> {
    if !markdown_block_is_table(source) {
        return None;
    }
    let mut line_start = 0usize;
    let mut parsed_lines = Vec::new();
    for line in source.split('\n') {
        parsed_lines.push((
            line_start,
            parse_markdown_table_line(line, line_start),
            markdown_table_separator(line),
        ));
        line_start += line.len() + 1;
    }
    let separator_index = parsed_lines
        .iter()
        .position(|(_, _, separator)| *separator)?;
    if separator_index == 0 {
        return None;
    }
    let headers = parsed_lines[separator_index - 1].1.clone();
    let alignments = parsed_lines[separator_index]
        .1
        .iter()
        .map(|cell| {
            let text = cell.text.trim();
            match (text.starts_with(':'), text.ends_with(':')) {
                (true, true) => MarkdownTableAlign::Center,
                (true, false) => MarkdownTableAlign::Left,
                (false, true) => MarkdownTableAlign::Right,
                (false, false) => MarkdownTableAlign::None,
            }
        })
        .collect::<Vec<_>>();
    let columns = headers.len().max(alignments.len()).max(1);
    let mut rows = Vec::new();
    for (start, mut cells, separator) in parsed_lines.into_iter().skip(separator_index + 1) {
        if separator || cells.is_empty() {
            continue;
        }
        cells.resize_with(columns, || MarkdownTableCell {
            text: String::new(),
            content_offset: start,
        });
        cells.truncate(columns);
        rows.push(cells);
    }
    Some(MarkdownTable {
        headers,
        alignments,
        rows,
    })
}

pub fn markdown_block_is_html(source: &str) -> bool {
    source.trim_start().starts_with('<')
}

pub fn markdown_block_is_indented_code(source: &str) -> bool {
    let lines = source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let Some(first) = lines.first() else {
        return false;
    };
    if (first.starts_with("    ") || first.starts_with('\t'))
        && markdown_list_continuation(first, first.len()).is_none()
        && markdown_blockquote_continuation(first, first.len()).is_none()
    {
        return lines
            .iter()
            .all(|line| line.starts_with("    ") || line.starts_with('\t'));
    }
    false
}

pub fn markdown_table_row_continuation(
    source: &str,
    cursor: usize,
) -> Option<MarkdownContinuation> {
    if !markdown_block_is_table(source) {
        return None;
    }
    let (line_start, line_end) = markdown_line_bounds(source, cursor)?;
    let line = &source[line_start..line_end];
    let columns = markdown_table_cells(line)?.len().max(1);
    let line_index = source[..line_start]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count();
    let non_empty_lines = source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();
    if line_index == 0 && non_empty_lines == 1 {
        let separator = format!(
            "| {} |",
            std::iter::repeat_n("---", columns)
                .collect::<Vec<_>>()
                .join(" | ")
        );
        let insertion = format!("\n{separator}");
        let cursor_offset = insertion.len();
        return Some(MarkdownContinuation {
            line_start,
            line_end,
            insertion,
            cursor_offset,
            has_content: true,
            insert_at_line_end: true,
        });
    }
    if line_index >= 1 && !markdown_table_separator(line) {
        let empty_row = format!("|{}|", vec!["  "; columns].join("|"));
        let insertion = format!("\n{empty_row}");
        return Some(MarkdownContinuation {
            line_start,
            line_end,
            insertion,
            cursor_offset: 3,
            has_content: true,
            insert_at_line_end: true,
        });
    }
    if line_index == 1 && markdown_table_separator(line) {
        let empty_row = format!("|{}|", vec!["  "; columns].join("|"));
        let insertion = format!("\n{empty_row}");
        return Some(MarkdownContinuation {
            line_start,
            line_end,
            insertion,
            cursor_offset: 3,
            has_content: true,
            insert_at_line_end: true,
        });
    }
    None
}

pub fn markdown_table_append_row(source: &str, cursor: usize) -> Option<(String, usize)> {
    if !markdown_block_is_table(source) {
        return None;
    }
    let (line_start, line_end) = markdown_line_bounds(source, cursor)?;
    let is_header = source[..line_start].bytes().all(|byte| byte != b'\n');
    if !is_header
        || source
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
            <= 1
    {
        return None;
    }
    let columns = markdown_table_cells(&source[line_start..line_end])?
        .len()
        .max(1);
    let row = format!("|{}|", vec!["  "; columns].join("|"));
    let mut new_text = source.to_string();
    if !new_text.ends_with('\n') {
        new_text.push('\n');
    }
    let row_start = new_text.len();
    new_text.push_str(&row);
    Some((new_text, row_start + 2))
}

pub fn markdown_line_continuation(source: &str, cursor: usize) -> Option<MarkdownContinuation> {
    markdown_blockquote_continuation(source, cursor)
        .or_else(|| markdown_list_continuation(source, cursor))
        .or_else(|| markdown_table_row_continuation(source, cursor))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownFenceInfo {
    pub marker: String,
    pub opening_start: usize,
    pub opening_end: usize,
    pub closing_start: Option<usize>,
    pub closing_end: Option<usize>,
}

pub fn markdown_fence_info(source: &str) -> Option<MarkdownFenceInfo> {
    let leading = source.len() - source.trim_start_matches([' ', '\t']).len();
    let rest = &source[leading..];
    let marker_character = rest.chars().next()?;
    if marker_character != '`' && marker_character != '~' {
        return None;
    }
    let marker_len = rest
        .chars()
        .take_while(|character| *character == marker_character)
        .count();
    if marker_len < 3 {
        return None;
    }
    let marker = marker_character.to_string().repeat(marker_len);
    let opening_end = source[leading..]
        .find('\n')
        .map_or(source.len(), |offset| leading + offset);
    let mut position = opening_end.saturating_add(1);
    while position < source.len() {
        let line_end = source[position..]
            .find('\n')
            .map_or(source.len(), |offset| position + offset);
        let trimmed = source[position..line_end].trim();
        if trimmed.len() >= marker_len
            && trimmed
                .chars()
                .all(|character| character == marker_character)
        {
            return Some(MarkdownFenceInfo {
                marker,
                opening_start: leading,
                opening_end,
                closing_start: Some(position),
                closing_end: Some(line_end),
            });
        }
        position = line_end.saturating_add(1);
    }
    Some(MarkdownFenceInfo {
        marker,
        opening_start: leading,
        opening_end,
        closing_start: None,
        closing_end: None,
    })
}

pub fn markdown_block_is_code(source: &str) -> bool {
    let trimmed = source.trim_start();
    trimmed.starts_with("```") || trimmed.starts_with("~~~") || trimmed.starts_with("$$")
}

pub fn markdown_incomplete_heading(source: &str) -> bool {
    let trimmed = source.trim();
    !trimmed.is_empty() && trimmed.len() <= 6 && trimmed.bytes().all(|byte| byte == b'#')
}

pub fn markdown_reference_definitions(source: &str) -> String {
    let mut definitions = Vec::new();
    let mut collecting = false;
    for line in source.lines() {
        let trimmed = line.trim_start();
        let is_definition = trimmed.starts_with('[')
            && !trimmed.starts_with("[^")
            && trimmed.find("]:").is_some_and(|offset| offset > 1);
        if is_definition {
            definitions.push(line);
            collecting = true;
        } else if collecting
            && !line.trim().is_empty()
            && (line.starts_with("    ") || line.starts_with('\t'))
        {
            definitions.push(line);
        } else {
            collecting = false;
        }
    }
    definitions.join("\n")
}

pub fn insert_empty_live_block(blocks: &mut Vec<MarkdownLiveBlock>, position: usize) -> usize {
    let index = blocks.partition_point(|block| block.range.start < position);
    blocks.insert(
        index,
        MarkdownLiveBlock {
            range: position..position,
            source: String::new(),
        },
    );
    index
}

pub fn live_block_index_for_cursor(blocks: &[MarkdownLiveBlock], cursor: usize) -> Option<usize> {
    if blocks.is_empty() {
        return None;
    }
    blocks
        .iter()
        .position(|block| block.range.start <= cursor && cursor <= block.range.end)
        .or_else(|| blocks.iter().rposition(|block| block.range.end <= cursor))
        .or(Some(0))
}

pub fn markdown_cursor_at_column(source: &str, line_start: usize, column: usize) -> usize {
    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |offset| line_start + offset);
    source[line_start..line_end]
        .char_indices()
        .nth(column)
        .map_or(line_end, |(offset, _)| line_start + offset)
}

/// Return the source cursor in the adjacent live block when the current
/// selection is at the matching block boundary. `None` means navigation should
/// stay inside the current block and be handled by the text editor.
pub fn markdown_cross_block_cursor(
    source: &str,
    selection: Range<usize>,
    delta: isize,
    horizontal: bool,
    target_source: &str,
) -> Option<usize> {
    let selection = clamp_markdown_selection(source, selection);
    if delta == 0 {
        return None;
    }
    let can_leave = if horizontal {
        selection.start == selection.end
            && ((delta < 0 && selection.start == 0) || (delta > 0 && selection.end == source.len()))
    } else if delta < 0 {
        !source[..selection.start].contains('\n')
    } else {
        !source[selection.end..].contains('\n')
    };
    if !can_leave {
        return None;
    }
    if horizontal {
        return Some(if delta < 0 { target_source.len() } else { 0 });
    }

    let column = source[..selection.start]
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count();
    let target_line_start = if delta < 0 {
        target_source.rfind('\n').map_or(0, |offset| offset + 1)
    } else {
        0
    };
    Some(markdown_cursor_at_column(
        target_source,
        target_line_start,
        column,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownFormattingCommand {
    Bold,
    Italic,
    Strikethrough,
    Heading2,
    InlineCode,
    CodeBlock,
    Link,
    Image,
    UnorderedList,
    OrderedList,
    TaskList,
    Blockquote,
    Table,
    ThematicBreak,
}

impl MarkdownFormattingCommand {
    pub const ALL: [Self; 14] = [
        Self::Bold,
        Self::Italic,
        Self::Strikethrough,
        Self::Heading2,
        Self::InlineCode,
        Self::CodeBlock,
        Self::Link,
        Self::Image,
        Self::UnorderedList,
        Self::OrderedList,
        Self::TaskList,
        Self::Blockquote,
        Self::Table,
        Self::ThematicBreak,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bold => "粗体",
            Self::Italic => "斜体",
            Self::Strikethrough => "删除线",
            Self::Heading2 => "二级标题",
            Self::InlineCode => "行内代码",
            Self::CodeBlock => "代码块",
            Self::Link => "链接",
            Self::Image => "图片",
            Self::UnorderedList => "无序列表",
            Self::OrderedList => "有序列表",
            Self::TaskList => "任务列表",
            Self::Blockquote => "引用",
            Self::Table => "表格",
            Self::ThematicBreak => "分隔线",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownListFormat {
    Unordered,
    Ordered,
    Task,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownFormatResult {
    pub text: String,
    pub selection: Range<usize>,
}

pub fn clamp_markdown_selection(text: &str, selection: Range<usize>) -> Range<usize> {
    let mut start = selection.start.min(text.len());
    let mut end = selection.end.min(text.len()).max(start);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    while !text.is_char_boundary(end) {
        end += 1;
    }
    start..end.max(start)
}

pub fn markdown_longest_tick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for character in text.chars() {
        if character == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

pub fn toggle_markdown_inline_marker(
    text: &str,
    selection: Range<usize>,
    marker: &str,
) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let selected = &text[selection.clone()];
    let marker_len = marker.len();
    if selected.len() >= marker_len * 2
        && selected.starts_with(marker)
        && selected.ends_with(marker)
    {
        let inner = &selected[marker_len..selected.len() - marker_len];
        let new_text = format!(
            "{}{}{}",
            &text[..selection.start],
            inner,
            &text[selection.end..]
        );
        let start = selection.start;
        return MarkdownFormatResult {
            text: new_text,
            selection: start..start + inner.len(),
        };
    }
    if selection.start >= marker_len
        && text[..selection.start].ends_with(marker)
        && text[selection.end..].starts_with(marker)
    {
        let outer_start = selection.start - marker_len;
        let outer_end = selection.end + marker_len;
        let new_text = format!("{}{}{}", &text[..outer_start], selected, &text[outer_end..]);
        let start = outer_start;
        return MarkdownFormatResult {
            text: new_text,
            selection: start..start + selected.len(),
        };
    }
    let start = selection.start + marker_len;
    let new_text = format!(
        "{}{}{}{}{}",
        &text[..selection.start],
        marker,
        selected,
        marker,
        &text[selection.end..]
    );
    MarkdownFormatResult {
        text: new_text,
        selection: start..start + selected.len(),
    }
}

pub fn transform_markdown_lines<F>(
    text: &str,
    selection: Range<usize>,
    mut transform: F,
) -> MarkdownFormatResult
where
    F: FnMut(&str, usize) -> String,
{
    let selection = clamp_markdown_selection(text, selection);
    let line_start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |offset| offset + 1);
    let selected_end = if selection.end > selection.start && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let line_end = text[selected_end..]
        .find('\n')
        .map_or(text.len(), |offset| selected_end + offset);
    let block = &text[line_start..line_end];
    let transformed = block
        .split('\n')
        .enumerate()
        .map(|(index, line)| transform(line, index))
        .collect::<Vec<_>>()
        .join("\n");
    let new_text = format!(
        "{}{}{}",
        &text[..line_start],
        transformed,
        &text[line_end..]
    );
    let first_line_len = transformed.split('\n').next().unwrap_or_default().len();
    let new_selection = if selection.start == selection.end {
        let caret = line_start + first_line_len;
        caret..caret
    } else {
        line_start..line_start + transformed.len()
    };
    MarkdownFormatResult {
        text: new_text,
        selection: new_selection,
    }
}

pub fn markdown_line_indent(line: &str) -> &str {
    let indent_len = line
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    &line[..indent_len]
}

pub fn markdown_list_format(line: &str) -> Option<MarkdownListFormat> {
    let rest = line.trim_start();
    let after_bullet = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| rest.strip_prefix(marker));
    if let Some(content) = after_bullet {
        return Some(
            if content.starts_with("[ ] ")
                || content.starts_with("[x] ")
                || content.starts_with("[X] ")
            {
                MarkdownListFormat::Task
            } else {
                MarkdownListFormat::Unordered
            },
        );
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        let delimiter = rest[digits..].chars().next()?;
        let after = &rest[digits + delimiter.len_utf8()..];
        if (delimiter == '.' || delimiter == ')')
            && (after.starts_with(' ') || after.starts_with('\t'))
        {
            return Some(MarkdownListFormat::Ordered);
        }
    }
    None
}

pub fn strip_markdown_list_prefix(line: &str) -> (&str, &str) {
    let indent = markdown_line_indent(line);
    let mut rest = &line[indent.len()..];
    if let Some(after_bullet) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| rest.strip_prefix(marker))
    {
        rest = after_bullet;
        for task in ["[ ] ", "[x] ", "[X] "] {
            if let Some(content) = rest.strip_prefix(task) {
                rest = content;
                break;
            }
        }
        return (indent, rest);
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(delimiter) = rest[digits..].chars().next()
    {
        let after = &rest[digits + delimiter.len_utf8()..];
        if (delimiter == '.' || delimiter == ')')
            && (after.starts_with(' ') || after.starts_with('\t'))
        {
            rest = &after[1..];
        }
    }
    (indent, rest)
}

fn map_offset_through_text_edits(offset: usize, edits: &[(usize, usize, usize)]) -> usize {
    let mut mapped = offset as isize;
    for &(position, old_len, new_len) in edits {
        let position = position as isize;
        let old_end = position + old_len as isize;
        if old_len == 0 {
            if offset as isize >= position {
                mapped += new_len as isize;
            }
        } else if offset as isize >= old_end {
            mapped += new_len as isize - old_len as isize;
        } else if offset as isize > position {
            mapped = position;
        }
    }
    mapped.max(0) as usize
}

fn transform_selected_markdown_list_lines(
    text: &str,
    selection: Range<usize>,
    indent: bool,
) -> Option<MarkdownFormatResult> {
    let selection = clamp_markdown_selection(text, selection);
    let line_start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |offset| offset + 1);
    let selected_end = if selection.end > selection.start && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let line_end = text[selected_end..]
        .find('\n')
        .map_or(text.len(), |offset| selected_end + offset);
    let block = &text[line_start..line_end];
    let non_empty_lines = block
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    if non_empty_lines.is_empty()
        || non_empty_lines
            .iter()
            .any(|line| markdown_list_format(line).is_none())
    {
        return None;
    }

    let mut transformed =
        String::with_capacity(block.len().saturating_add(2 * block.lines().count()));
    let mut edits = Vec::new();
    let mut relative_line_start = 0usize;
    for (index, line) in block.split('\n').enumerate() {
        if index > 0 {
            transformed.push('\n');
        }
        if line.trim().is_empty() {
            transformed.push_str(line);
            relative_line_start += line.len() + 1;
            continue;
        }

        if indent {
            edits.push((line_start + relative_line_start, 0, 2));
            transformed.push_str("  ");
            transformed.push_str(line);
        } else {
            let removed = if line.starts_with('\t') {
                1
            } else {
                line.bytes().take_while(|byte| *byte == b' ').count().min(2)
            };
            if removed > 0 {
                edits.push((line_start + relative_line_start, removed, 0));
                transformed.push_str(&line[removed..]);
            } else {
                transformed.push_str(line);
            }
        }
        relative_line_start += line.len() + 1;
    }

    if edits.is_empty() {
        return None;
    }

    let new_text = format!(
        "{}{}{}",
        &text[..line_start],
        transformed,
        &text[line_end..]
    );
    let start = map_offset_through_text_edits(selection.start, &edits);
    let end = map_offset_through_text_edits(selection.end, &edits);
    Some(MarkdownFormatResult {
        text: new_text,
        selection: start..end.max(start),
    })
}

pub fn indent_markdown_list(text: &str, selection: Range<usize>) -> Option<MarkdownFormatResult> {
    transform_selected_markdown_list_lines(text, selection, true)
}

pub fn outdent_markdown_list(text: &str, selection: Range<usize>) -> Option<MarkdownFormatResult> {
    transform_selected_markdown_list_lines(text, selection, false)
}

pub const MARKDOWN_VISUAL_WRAP_WIDTH: f32 = 760.0;

pub fn markdown_cursor_for_visual_point(
    source: &str,
    x: f32,
    y: f32,
    font_size: f32,
    line_height: f32,
    ascii_em: f32,
) -> usize {
    let font_size = font_size.max(1.0);
    let line_height = line_height.max(1.0);
    let target_row = (y.max(0.0) / line_height).floor() as usize;
    let mut current_row = 0usize;
    let mut line_start = 0usize;
    let mut segment: Option<(usize, usize)> = None;

    'lines: for line in source.split('\n') {
        let line_end = line_start + line.len();
        let mut segment_start = line_start;
        let mut segment_width = 0.0f32;
        for (relative, character) in line.char_indices() {
            let absolute = line_start + relative;
            let advance = font_size * if character.is_ascii() { ascii_em } else { 1.0 };
            if segment_width > 0.0 && segment_width + advance > MARKDOWN_VISUAL_WRAP_WIDTH {
                if current_row == target_row {
                    segment = Some((segment_start, absolute));
                    break 'lines;
                }
                current_row += 1;
                segment_start = absolute;
                segment_width = 0.0;
            }
            segment_width += advance;
        }
        if current_row == target_row {
            segment = Some((segment_start, line_end));
            break;
        }
        current_row += 1;
        line_start = line_end + 1;
    }

    let Some((segment_start, segment_end)) = segment else {
        return source.len();
    };
    if segment_start >= segment_end || x <= 0.0 {
        return segment_start.min(source.len());
    }

    let mut advance = 0.0f32;
    let mut best = segment_start;
    for (relative, character) in source[segment_start..segment_end].char_indices() {
        let width = font_size * if character.is_ascii() { ascii_em } else { 1.0 };
        if x < advance + width * 0.5 {
            return segment_start + relative;
        }
        advance += width;
        best = segment_start + relative + character.len_utf8();
    }
    best
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownMathStyle {
    Normal,
    Bold,
    Italic,
    Monospace,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarkdownMathNode {
    Row(Vec<MarkdownMathNode>),
    Text(String),
    Space(f32),
    LineBreak,
    Scripts {
        base: Box<MarkdownMathNode>,
        superscript: Option<Box<MarkdownMathNode>>,
        subscript: Option<Box<MarkdownMathNode>>,
    },
    Fraction {
        numerator: Box<MarkdownMathNode>,
        denominator: Box<MarkdownMathNode>,
    },
    SquareRoot {
        index: Option<Box<MarkdownMathNode>>,
        body: Box<MarkdownMathNode>,
    },
    Styled {
        style: MarkdownMathStyle,
        body: Box<MarkdownMathNode>,
    },
    Accent {
        accent: char,
        body: Box<MarkdownMathNode>,
    },
}

struct MarkdownMathParser {
    characters: Vec<char>,
    position: usize,
}

impl MarkdownMathParser {
    fn new(source: &str) -> Self {
        Self {
            characters: source.chars().collect(),
            position: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.characters.get(self.position).copied()
    }

    fn next(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.position += 1;
        Some(character)
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.position += 1;
        }
    }

    fn parse_sequence(&mut self, stop: Option<char>) -> MarkdownMathNode {
        let mut nodes = Vec::new();
        while let Some(character) = self.peek() {
            if stop == Some(character) {
                break;
            }
            if character.is_whitespace() {
                self.position += 1;
                if !matches!(nodes.last(), Some(MarkdownMathNode::LineBreak)) {
                    push_math_space(&mut nodes, 0.28);
                }
                continue;
            }
            if character == '&' {
                self.position += 1;
                continue;
            }
            if character == '}' {
                self.position += 1;
                continue;
            }
            let node = self.parse_atom();
            push_math_node(&mut nodes, node);
        }
        collapse_math_nodes(nodes)
    }

    fn parse_atom(&mut self) -> MarkdownMathNode {
        let base = self.parse_primary();
        let mut superscript = None;
        let mut subscript = None;
        loop {
            let saved = self.position;
            self.skip_spaces();
            match self.peek() {
                Some('^') if superscript.is_none() => {
                    self.position += 1;
                    superscript = Some(Box::new(self.parse_script_argument()));
                }
                Some('_') if subscript.is_none() => {
                    self.position += 1;
                    subscript = Some(Box::new(self.parse_script_argument()));
                }
                _ => {
                    self.position = saved;
                    break;
                }
            }
        }
        if superscript.is_some() || subscript.is_some() {
            MarkdownMathNode::Scripts {
                base: Box::new(base),
                superscript,
                subscript,
            }
        } else {
            base
        }
    }

    fn parse_script_argument(&mut self) -> MarkdownMathNode {
        self.skip_spaces();
        if self.peek() == Some('{') {
            return self.parse_primary();
        }
        self.parse_primary()
    }

    fn parse_optional_argument(&mut self) -> Option<MarkdownMathNode> {
        self.skip_spaces();
        if self.peek() != Some('[') {
            return None;
        }
        self.position += 1;
        let node = self.parse_sequence(Some(']'));
        if self.peek() == Some(']') {
            self.position += 1;
        }
        Some(node)
    }

    fn parse_raw_group(&mut self) -> String {
        self.skip_spaces();
        if self.peek() != Some('{') {
            return self
                .next()
                .map(|character| character.to_string())
                .unwrap_or_default();
        }
        self.position += 1;
        let mut depth = 1usize;
        let mut output = String::new();
        while let Some(character) = self.next() {
            match character {
                '{' => {
                    depth += 1;
                    output.push(character);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    output.push(character);
                }
                _ => output.push(character),
            }
        }
        output
    }

    fn parse_primary(&mut self) -> MarkdownMathNode {
        let Some(character) = self.next() else {
            return MarkdownMathNode::Row(Vec::new());
        };
        match character {
            '{' => {
                let node = self.parse_sequence(Some('}'));
                if self.peek() == Some('}') {
                    self.position += 1;
                }
                node
            }
            '\\' => self.parse_command(),
            '-' => MarkdownMathNode::Text("−".to_string()),
            '*' => MarkdownMathNode::Text("∗".to_string()),
            '\'' => MarkdownMathNode::Text("′".to_string()),
            '~' => MarkdownMathNode::Space(0.25),
            character => MarkdownMathNode::Text(character.to_string()),
        }
    }

    fn parse_command(&mut self) -> MarkdownMathNode {
        let Some(first) = self.peek() else {
            return MarkdownMathNode::Text("\\".to_string());
        };
        if !first.is_ascii_alphabetic() {
            self.position += 1;
            return match first {
                '\\' => MarkdownMathNode::LineBreak,
                ',' => MarkdownMathNode::Space(0.16),
                ';' => MarkdownMathNode::Space(0.28),
                ':' => MarkdownMathNode::Space(0.22),
                '!' => MarkdownMathNode::Space(0.0),
                ' ' => MarkdownMathNode::Space(0.25),
                '{' | '}' | '|' => MarkdownMathNode::Text(first.to_string()),
                _ => MarkdownMathNode::Text(first.to_string()),
            };
        }
        let mut command = String::new();
        while self
            .peek()
            .is_some_and(|character| character.is_ascii_alphabetic())
        {
            command.push(self.next().unwrap_or_default());
        }
        match command.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                let numerator = self.parse_group_or_atom();
                let denominator = self.parse_group_or_atom();
                MarkdownMathNode::Fraction {
                    numerator: Box::new(numerator),
                    denominator: Box::new(denominator),
                }
            }
            "sqrt" => {
                let index = self.parse_optional_argument().map(Box::new);
                let body = self.parse_group_or_atom();
                MarkdownMathNode::SquareRoot {
                    index,
                    body: Box::new(body),
                }
            }
            "text" | "operatorname" => MarkdownMathNode::Text(self.parse_raw_group()),
            "mathrm" => MarkdownMathNode::Styled {
                style: MarkdownMathStyle::Normal,
                body: Box::new(self.parse_group_or_atom()),
            },
            "mathbf" | "boldsymbol" | "bm" => MarkdownMathNode::Styled {
                style: MarkdownMathStyle::Bold,
                body: Box::new(self.parse_group_or_atom()),
            },
            "mathit" | "mathcal" | "mathbb" | "mathfrak" => MarkdownMathNode::Styled {
                style: MarkdownMathStyle::Italic,
                body: Box::new(self.parse_group_or_atom()),
            },
            "texttt" | "mathtt" | "mathsf" => MarkdownMathNode::Styled {
                style: MarkdownMathStyle::Monospace,
                body: Box::new(self.parse_group_or_atom()),
            },
            "left" | "right" | "middle" => {
                self.skip_spaces();
                match self.next() {
                    Some('\\') => self.parse_command(),
                    Some(delimiter) => MarkdownMathNode::Text(delimiter.to_string()),
                    None => MarkdownMathNode::Row(Vec::new()),
                }
            }
            "begin" | "end" => {
                self.parse_raw_group();
                MarkdownMathNode::Space(0.08)
            }
            "overline" | "bar" => MarkdownMathNode::Accent {
                accent: '‾',
                body: Box::new(self.parse_group_or_atom()),
            },
            "hat" | "widehat" => MarkdownMathNode::Accent {
                accent: '^',
                body: Box::new(self.parse_group_or_atom()),
            },
            "vec" => MarkdownMathNode::Accent {
                accent: '→',
                body: Box::new(self.parse_group_or_atom()),
            },
            "tilde" | "widetilde" => MarkdownMathNode::Accent {
                accent: '~',
                body: Box::new(self.parse_group_or_atom()),
            },
            "quad" => MarkdownMathNode::Space(1.0),
            "qquad" => MarkdownMathNode::Space(2.0),
            _ => MarkdownMathNode::Text(
                math_command_symbol(&command)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("\\{command}")),
            ),
        }
    }

    fn parse_group_or_atom(&mut self) -> MarkdownMathNode {
        self.skip_spaces();
        self.parse_primary()
    }
}

fn math_command_symbol(command: &str) -> Option<&'static str> {
    Some(match command {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "times" => "×",
        "cdot" => "·",
        "div" => "÷",
        "pm" => "±",
        "mp" => "∓",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "propto" => "∝",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "iff" => "⇔",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "forall" => "∀",
        "exists" => "∃",
        "partial" => "∂",
        "nabla" => "∇",
        "infty" => "∞",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "oint" => "∮",
        "lim" => "lim",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "min" => "min",
        "max" => "max",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        _ => return None,
    })
}

fn push_math_space(nodes: &mut Vec<MarkdownMathNode>, width: f32) {
    if let Some(MarkdownMathNode::Space(existing)) = nodes.last_mut() {
        *existing = (*existing).max(width);
    } else {
        nodes.push(MarkdownMathNode::Space(width));
    }
}

fn push_math_node(nodes: &mut Vec<MarkdownMathNode>, node: MarkdownMathNode) {
    match (nodes.last_mut(), node) {
        (Some(MarkdownMathNode::Text(existing)), MarkdownMathNode::Text(text)) => {
            existing.push_str(&text);
        }
        (_, MarkdownMathNode::LineBreak) => {
            while matches!(nodes.last(), Some(MarkdownMathNode::Space(_))) {
                nodes.pop();
            }
            nodes.push(MarkdownMathNode::LineBreak);
        }
        (_, MarkdownMathNode::Row(children)) => nodes.extend(children),
        (_, node) => nodes.push(node),
    }
}

fn collapse_math_nodes(nodes: Vec<MarkdownMathNode>) -> MarkdownMathNode {
    if nodes.len() == 1 {
        nodes.into_iter().next().unwrap()
    } else {
        MarkdownMathNode::Row(nodes)
    }
}

pub fn parse_markdown_math(source: &str) -> MarkdownMathNode {
    let mut source = source.trim();
    if source.starts_with("$$") && source.ends_with("$$") && source.len() >= 4 {
        source = &source[2..source.len() - 2];
    }
    MarkdownMathParser::new(source).parse_sequence(None)
}

pub fn toggle_markdown_list(
    text: &str,
    selection: Range<usize>,
    target: MarkdownListFormat,
) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let line_start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |offset| offset + 1);
    let selected_end = if selection.end > selection.start && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let line_end = text[selected_end..]
        .find('\n')
        .map_or(text.len(), |offset| selected_end + offset);
    let lines = text[line_start..line_end]
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let remove = !lines.is_empty()
        && lines
            .iter()
            .all(|line| markdown_list_format(line) == Some(target));
    let mut ordered_index = 1usize;
    transform_markdown_lines(text, selection, |line, _| {
        if line.trim().is_empty() {
            return line.to_string();
        }
        let (indent, content) = strip_markdown_list_prefix(line);
        if remove {
            return format!("{indent}{content}");
        }
        let marker = match target {
            MarkdownListFormat::Unordered => "- ".to_string(),
            MarkdownListFormat::Ordered => {
                let marker = format!("{ordered_index}. ");
                ordered_index += 1;
                marker
            }
            MarkdownListFormat::Task => "- [ ] ".to_string(),
        };
        format!("{indent}{marker}{content}")
    })
}

pub fn toggle_markdown_heading(text: &str, selection: Range<usize>) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let line_start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |offset| offset + 1);
    let selected_end = if selection.end > selection.start && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let line_end = text[selected_end..]
        .find('\n')
        .map_or(text.len(), |offset| selected_end + offset);
    let lines = text[line_start..line_end]
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let remove = !lines.is_empty() && lines.iter().all(|line| line.starts_with("## "));
    transform_markdown_lines(text, selection, |line, _| {
        if line.trim().is_empty() {
            return line.to_string();
        }
        let stripped = line
            .chars()
            .take_while(|character| *character == '#')
            .count();
        let content = if (1..=6).contains(&stripped) && line[stripped..].starts_with(' ') {
            &line[stripped + 1..]
        } else {
            line
        };
        if remove {
            content.to_string()
        } else {
            format!("## {content}")
        }
    })
}

pub fn toggle_markdown_blockquote(text: &str, selection: Range<usize>) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let line_start = text[..selection.start]
        .rfind('\n')
        .map_or(0, |offset| offset + 1);
    let selected_end = if selection.end > selection.start && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let line_end = text[selected_end..]
        .find('\n')
        .map_or(text.len(), |offset| selected_end + offset);
    let lines = text[line_start..line_end]
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let remove = !lines.is_empty() && lines.iter().all(|line| line.starts_with("> "));
    transform_markdown_lines(text, selection, |line, _| {
        if line.trim().is_empty() {
            return line.to_string();
        }
        if remove {
            line.strip_prefix("> ").unwrap_or(line).to_string()
        } else {
            format!("> {line}")
        }
    })
}

pub fn format_markdown_link(
    text: &str,
    selection: Range<usize>,
    image: bool,
) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let selected = &text[selection.clone()];
    let (label, select_label) = if selected.is_empty() {
        (
            if image {
                "图片描述"
            } else {
                "链接文字"
            },
            true,
        )
    } else {
        (selected, false)
    };
    let prefix = if image { "![" } else { "[" };
    let insertion = format!("{prefix}{label}](https://)");
    let new_text = format!(
        "{}{}{}",
        &text[..selection.start],
        insertion,
        &text[selection.end..]
    );
    let selection = if select_label {
        let start = selection.start + prefix.len();
        start..start + label.len()
    } else {
        let start = selection.start + prefix.len() + label.len() + 2;
        start..start + "https://".len()
    };
    MarkdownFormatResult {
        text: new_text,
        selection,
    }
}

pub fn insert_markdown_block_snippet(
    text: &str,
    selection: Range<usize>,
    snippet: &str,
    selection_offset: usize,
    selection_len: usize,
) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let before = &text[..selection.start];
    let after = &text[selection.end..];
    let mut insertion = String::new();
    if !before.is_empty() && !before.ends_with('\n') {
        insertion.push_str("\n\n");
    }
    let leading = insertion.len();
    insertion.push_str(snippet);
    if !after.is_empty() && !after.starts_with('\n') {
        insertion.push_str("\n\n");
    }
    let new_text = format!("{before}{insertion}{after}");
    let start = selection.start + leading + selection_offset;
    MarkdownFormatResult {
        text: new_text,
        selection: start..start + selection_len,
    }
}

pub fn format_markdown_code_block(text: &str, selection: Range<usize>) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let selected = &text[selection.clone()];
    let (snippet, selected_len) = if selected.is_empty() {
        ("```\n\n```".to_string(), 0)
    } else {
        (format!("```\n{selected}\n```"), selected.len())
    };
    insert_markdown_block_snippet(text, selection, &snippet, 4, selected_len)
}

pub fn format_markdown_table(text: &str, selection: Range<usize>) -> MarkdownFormatResult {
    let selection = clamp_markdown_selection(text, selection);
    let selected = &text[selection.clone()];
    let first_cell = if !selected.is_empty() && !selected.contains('\n') {
        selected.trim()
    } else {
        "列 1"
    };
    let snippet = format!("| {first_cell} | 列 2 |\n| --- | --- |\n| 内容 | 内容 |");
    let data_offset = snippet.find("内容").unwrap_or(2);
    insert_markdown_block_snippet(text, selection, &snippet, data_offset, "内容".len())
}

pub fn format_markdown_thematic_break(text: &str, selection: Range<usize>) -> MarkdownFormatResult {
    insert_markdown_block_snippet(text, selection, "---", 3, 0)
}

pub fn apply_markdown_formatting(
    text: &str,
    selection: Range<usize>,
    command: MarkdownFormattingCommand,
) -> MarkdownFormatResult {
    match command {
        MarkdownFormattingCommand::Bold => toggle_markdown_inline_marker(text, selection, "**"),
        MarkdownFormattingCommand::Italic => toggle_markdown_inline_marker(text, selection, "*"),
        MarkdownFormattingCommand::Strikethrough => {
            toggle_markdown_inline_marker(text, selection, "~~")
        }
        MarkdownFormattingCommand::InlineCode => {
            let selection = clamp_markdown_selection(text, selection);
            let ticks = markdown_longest_tick_run(&text[selection.clone()]) + 1;
            let marker = "`".repeat(ticks);
            toggle_markdown_inline_marker(text, selection, &marker)
        }
        MarkdownFormattingCommand::Heading2 => toggle_markdown_heading(text, selection),
        MarkdownFormattingCommand::CodeBlock => format_markdown_code_block(text, selection),
        MarkdownFormattingCommand::Link => format_markdown_link(text, selection, false),
        MarkdownFormattingCommand::Image => format_markdown_link(text, selection, true),
        MarkdownFormattingCommand::UnorderedList => {
            toggle_markdown_list(text, selection, MarkdownListFormat::Unordered)
        }
        MarkdownFormattingCommand::OrderedList => {
            toggle_markdown_list(text, selection, MarkdownListFormat::Ordered)
        }
        MarkdownFormattingCommand::TaskList => {
            toggle_markdown_list(text, selection, MarkdownListFormat::Task)
        }
        MarkdownFormattingCommand::Blockquote => toggle_markdown_blockquote(text, selection),
        MarkdownFormattingCommand::Table => format_markdown_table(text, selection),
        MarkdownFormattingCommand::ThematicBreak => format_markdown_thematic_break(text, selection),
    }
}

pub fn push_markdown_live_block(
    blocks: &mut Vec<MarkdownLiveBlock>,
    source: &str,
    mut range: Range<usize>,
) {
    while range.end > range.start
        && source.as_bytes()[range.end - 1].is_ascii_whitespace()
        && source.as_bytes()[range.end - 1] != b' '
        && source.as_bytes()[range.end - 1] != b'\t'
    {
        range.end -= 1;
    }
    if range.start < range.end {
        blocks.push(MarkdownLiveBlock {
            source: source[range.clone()].to_string(),
            range,
        });
    }
}

pub fn markdown_frontmatter_end(source: &str) -> Option<usize> {
    let first_end = source.find('\n')?;
    if source[..first_end].trim_end_matches('\r') != "---" {
        return None;
    }
    let mut offset = first_end + 1;
    while offset < source.len() {
        let line_end = source[offset..]
            .find('\n')
            .map_or(source.len(), |relative| offset + relative);
        let line = source[offset..line_end].trim_end_matches('\r');
        if line == "---" || line == "..." {
            return Some(line_end);
        }
        offset = line_end.saturating_add(1);
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownFrontmatterValue {
    Text(String),
    Boolean(bool),
    Number(String),
    Null,
    List(Vec<String>),
    Raw(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownFrontmatterProperty {
    pub key: String,
    pub value: MarkdownFrontmatterValue,
    /// Byte offset of the property line within the source passed to the parser.
    pub line_offset: usize,
}

fn markdown_frontmatter_body_range(source: &str) -> Option<Range<usize>> {
    let first_end = source.find('\n')?;
    if source[..first_end].trim_end_matches('\r') != "---" {
        return None;
    }
    let body_start = first_end + 1;
    let mut offset = body_start;
    while offset <= source.len() {
        let line_end = source[offset..]
            .find('\n')
            .map_or(source.len(), |relative| offset + relative);
        let line = source[offset..line_end].trim_end_matches('\r');
        if line == "---" || line == "..." {
            return Some(body_start..offset);
        }
        if line_end == source.len() {
            break;
        }
        offset = line_end + 1;
    }
    None
}

fn unquote_markdown_frontmatter_scalar(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let quoted = (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'');
        if quoted {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

fn split_markdown_frontmatter_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    for character in value.chars() {
        match (quote, character) {
            (Some(active), candidate) if candidate == active => {
                quote = None;
                current.push(candidate);
            }
            (None, '"' | '\'') => {
                quote = Some(character);
                current.push(character);
            }
            (None, ',') => {
                let item = unquote_markdown_frontmatter_scalar(&current);
                if !item.is_empty() {
                    items.push(item);
                }
                current.clear();
            }
            _ => current.push(character),
        }
    }
    let item = unquote_markdown_frontmatter_scalar(&current);
    if !item.is_empty() {
        items.push(item);
    }
    items
}

fn parse_markdown_frontmatter_scalar(raw: &str) -> MarkdownFrontmatterValue {
    let value = raw.trim();
    if value.eq_ignore_ascii_case("true") {
        MarkdownFrontmatterValue::Boolean(true)
    } else if value.eq_ignore_ascii_case("false") {
        MarkdownFrontmatterValue::Boolean(false)
    } else if value.eq_ignore_ascii_case("null") || value == "~" {
        MarkdownFrontmatterValue::Null
    } else if value.starts_with('[') && value.ends_with(']') {
        MarkdownFrontmatterValue::List(split_markdown_frontmatter_list(&value[1..value.len() - 1]))
    } else if value.parse::<f64>().is_ok() {
        MarkdownFrontmatterValue::Number(value.to_string())
    } else {
        MarkdownFrontmatterValue::Text(unquote_markdown_frontmatter_scalar(value))
    }
}

#[derive(Default)]
struct PendingFrontmatterProperty {
    key: String,
    line_offset: usize,
    block_scalar: Option<char>,
    list_items: Vec<String>,
    continuation: Vec<String>,
}

impl PendingFrontmatterProperty {
    fn finish(self) -> Option<MarkdownFrontmatterProperty> {
        if self.key.is_empty() {
            return None;
        }
        let value = if let Some(style) = self.block_scalar {
            let separator = if style == '|' { "\n" } else { " " };
            MarkdownFrontmatterValue::Raw(self.continuation.join(separator))
        } else if !self.list_items.is_empty() {
            MarkdownFrontmatterValue::List(self.list_items)
        } else if !self.continuation.is_empty() {
            MarkdownFrontmatterValue::Raw(self.continuation.join("\n"))
        } else {
            MarkdownFrontmatterValue::Text(String::new())
        };
        Some(MarkdownFrontmatterProperty {
            key: self.key,
            value,
            line_offset: self.line_offset,
        })
    }
}

pub fn parse_markdown_frontmatter(source: &str) -> Vec<MarkdownFrontmatterProperty> {
    let Some(range) = markdown_frontmatter_body_range(source) else {
        return Vec::new();
    };
    let mut properties = Vec::new();
    let mut pending: Option<PendingFrontmatterProperty> = None;
    let mut relative = 0usize;
    for line in source[range.clone()].split('\n') {
        let line = line.trim_end_matches('\r');
        let line_offset = range.start + relative;
        relative += line.len() + 1;

        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(property) = pending.as_mut() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    if property.block_scalar.is_some() {
                        property.continuation.push(String::new());
                    }
                    continue;
                }
                if let Some(item) = trimmed.strip_prefix("- ") {
                    property
                        .list_items
                        .push(unquote_markdown_frontmatter_scalar(item));
                } else if property.block_scalar.is_some() || !property.continuation.is_empty() {
                    property.continuation.push(trimmed.to_string());
                } else {
                    property
                        .list_items
                        .push(unquote_markdown_frontmatter_scalar(trimmed));
                }
            }
            continue;
        }

        if line.trim().is_empty() {
            continue;
        }
        let Some((key, raw_value)) = line.split_once(':') else {
            continue;
        };
        if let Some(property) = pending.take().and_then(PendingFrontmatterProperty::finish) {
            properties.push(property);
        }
        let key = unquote_markdown_frontmatter_scalar(key);
        if key.is_empty() {
            continue;
        }
        let raw_value = raw_value.trim();
        let mut next = PendingFrontmatterProperty {
            key,
            line_offset,
            ..Default::default()
        };
        if raw_value == "|" || raw_value == ">" {
            next.block_scalar = raw_value.chars().next();
        } else if raw_value.is_empty() {
            // Continuation lines determine whether this is a list or scalar block.
        } else {
            properties.push(MarkdownFrontmatterProperty {
                key: next.key,
                value: parse_markdown_frontmatter_scalar(raw_value),
                line_offset,
            });
            continue;
        }
        pending = Some(next);
    }
    if let Some(property) = pending.and_then(PendingFrontmatterProperty::finish) {
        properties.push(property);
    }
    properties
}

pub fn toggle_markdown_frontmatter_bool(source: &str, key: &str) -> Option<String> {
    let range = markdown_frontmatter_body_range(source)?;
    let mut offset = range.start;
    for line in source[range.clone()].split_inclusive('\n') {
        let line_without_newline = line.trim_end_matches(['\r', '\n']);
        if !line_without_newline.starts_with(' ')
            && !line_without_newline.starts_with('\t')
            && let Some((candidate, _)) = line_without_newline.split_once(':')
            && unquote_markdown_frontmatter_scalar(candidate) == key
        {
            let colon = line_without_newline.find(':')?;
            let rest = &line[colon + 1..];
            let value_start = colon + 1 + rest.len() - rest.trim_start().len();
            let value_end = line_without_newline[value_start..]
                .find(char::is_whitespace)
                .map_or(line_without_newline.len(), |relative| {
                    value_start + relative
                });
            let value = &line_without_newline[value_start..value_end];
            let replacement = if value.eq_ignore_ascii_case("true") {
                "false"
            } else if value.eq_ignore_ascii_case("false") {
                "true"
            } else {
                return None;
            };
            let mut updated = source.to_string();
            updated.replace_range(offset + value_start..offset + value_end, replacement);
            return Some(updated);
        }
        offset += line.len();
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownFootnote {
    pub identifier: String,
    pub number: usize,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkdownFootnoteRegistry {
    entries: Vec<MarkdownFootnote>,
}

impl MarkdownFootnoteRegistry {
    pub fn from_source(source: &str) -> Self {
        fn definition_line(line: &str) -> Option<(&str, &str)> {
            let trimmed = line.trim_start();
            let rest = trimmed.strip_prefix("[^")?;
            let close = rest.find("]:")?;
            let identifier = rest[..close].trim();
            (!identifier.is_empty()).then_some((identifier, rest[close + 2..].trim()))
        }

        fn normalize(identifier: &str) -> String {
            identifier.trim().to_ascii_lowercase()
        }

        let lines = source.lines().collect::<Vec<_>>();
        let mut definitions = Vec::<(String, String)>::new();
        let mut index = 0usize;
        while index < lines.len() {
            if let Some((identifier, first)) = definition_line(lines[index]) {
                let mut parts = Vec::new();
                if !first.is_empty() {
                    parts.push(first.to_string());
                }
                index += 1;
                while index < lines.len()
                    && (lines[index].starts_with(' ')
                        || lines[index].starts_with('\t')
                        || lines[index].trim().is_empty())
                {
                    if lines[index].trim().is_empty() {
                        index += 1;
                        continue;
                    }
                    parts.push(lines[index].trim().to_string());
                    index += 1;
                }
                definitions.push((normalize(identifier), parts.join(" ")));
                continue;
            }
            index += 1;
        }

        let mut references = Vec::<String>::new();
        let mut fence: Option<char> = None;
        for line in &lines {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let marker = trimmed.chars().next().unwrap_or('`');
                if fence == Some(marker) {
                    fence = None;
                } else if fence.is_none() {
                    fence = Some(marker);
                }
                continue;
            }
            if fence.is_some() || definition_line(line).is_some() {
                continue;
            }
            let bytes = line.as_bytes();
            let mut cursor = 0usize;
            while cursor + 2 < bytes.len() {
                if bytes[cursor] == b'['
                    && bytes[cursor + 1] == b'^'
                    && (cursor == 0 || bytes[cursor - 1] != b'\\')
                    && let Some(relative_close) = line[cursor + 2..].find(']')
                {
                    let close = cursor + 2 + relative_close;
                    let identifier = line[cursor + 2..close].trim();
                    let is_definition = bytes.get(close + 1) == Some(&b':');
                    if !identifier.is_empty() && !is_definition {
                        let normalized = normalize(identifier);
                        if !references.contains(&normalized) {
                            references.push(normalized);
                        }
                    }
                    cursor = close + 1;
                    continue;
                }
                cursor += 1;
            }
        }

        let mut entries = Vec::new();
        let mut used = Vec::<String>::new();
        for reference in references {
            let text = definitions
                .iter()
                .find(|(identifier, _)| identifier == &reference)
                .map(|(_, text)| text.clone())
                .unwrap_or_default();
            entries.push(MarkdownFootnote {
                identifier: reference.clone(),
                number: entries.len() + 1,
                text,
            });
            used.push(reference);
        }
        for (identifier, text) in definitions {
            if used.iter().any(|used| used == &identifier) {
                continue;
            }
            entries.push(MarkdownFootnote {
                identifier,
                number: entries.len() + 1,
                text,
            });
        }
        Self { entries }
    }

    pub fn entries(&self) -> &[MarkdownFootnote] {
        &self.entries
    }

    pub fn get(&self, identifier: &str) -> Option<&MarkdownFootnote> {
        let identifier = identifier.trim();
        self.entries
            .iter()
            .find(|entry| entry.identifier.eq_ignore_ascii_case(identifier))
    }
}

pub fn markdown_contains_footnote_reference(source: &str) -> bool {
    let mut fence: Option<char> = None;
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = trimmed.chars().next().unwrap_or('`');
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            continue;
        }
        if fence.is_some()
            || trimmed
                .strip_prefix("[^")
                .is_some_and(|rest| rest.contains("]:"))
        {
            continue;
        }
        let bytes = line.as_bytes();
        let mut cursor = 0usize;
        while cursor + 2 < bytes.len() {
            if bytes[cursor] == b'['
                && bytes[cursor + 1] == b'^'
                && (cursor == 0 || bytes[cursor - 1] != b'\\')
                && let Some(relative_close) = line[cursor + 2..].find(']')
            {
                let close = cursor + 2 + relative_close;
                if !line[cursor + 2..close].trim().is_empty() && bytes.get(close + 1) != Some(&b':')
                {
                    return true;
                }
                cursor = close + 1;
                continue;
            }
            cursor += 1;
        }
    }
    false
}

pub fn markdown_is_list_line(line: &str) -> bool {
    let line = line.trim_end_matches(['\r', '\n']);
    markdown_list_continuation(line, line.len()).is_some()
}

pub fn split_markdown_live_blocks(source: &str) -> Vec<MarkdownLiveBlock> {
    if source.trim().is_empty() {
        return vec![MarkdownLiveBlock {
            range: 0..source.len(),
            source: source.to_string(),
        }];
    }

    let mut blocks = Vec::new();
    let mut block_start = None;
    let mut block_is_heading = false;
    let mut block_is_list = false;
    let mut close_block_after_line = false;
    let mut fence: Option<&'static str> = None;
    let mut offset = 0usize;

    if let Some(frontmatter_end) = markdown_frontmatter_end(source) {
        push_markdown_live_block(&mut blocks, source, 0..frontmatter_end);
        offset = frontmatter_end;
        if source[offset..].starts_with("\r\n") {
            offset += 2;
        } else if source[offset..].starts_with('\n') {
            offset += 1;
        }
    }

    for line in source[offset..].split_inclusive('\n') {
        let line_start = offset;
        let line_end = line_start + line.len();
        offset = line_end;
        let trimmed = line.trim();
        let was_in_fence = fence.is_some();
        let fence_marker = if trimmed.starts_with("```") {
            Some("```")
        } else if trimmed.starts_with("~~~") {
            Some("~~~")
        } else {
            None
        };
        if let Some(marker) = fence_marker {
            if fence == Some(marker) {
                fence = None;
                close_block_after_line = true;
            } else if fence.is_none() {
                if let Some(start) = block_start.take() {
                    push_markdown_live_block(&mut blocks, source, start..line_start);
                }
                block_start = Some(line_start);
                block_is_heading = false;
                block_is_list = false;
                fence = Some(marker);
            }
        }

        let blank = trimmed.is_empty();
        if blank && fence.is_none() && !was_in_fence {
            let continues_loose_list = block_is_list
                && source[line_end..]
                    .lines()
                    .find(|next| !next.trim().is_empty())
                    .is_some_and(markdown_is_list_line);
            if continues_loose_list {
                continue;
            }
            if let Some(start) = block_start.take() {
                push_markdown_live_block(&mut blocks, source, start..line_start);
            }
            block_is_heading = false;
            block_is_list = false;
            close_block_after_line = false;
            continue;
        }

        if fence_marker.is_none() && was_in_fence {
            continue;
        }

        if fence_marker.is_none() && fence.is_none() {
            let heading = is_markdown_atx_heading(trimmed);
            if let Some(start) = block_start.take() {
                if block_is_heading || close_block_after_line || heading {
                    push_markdown_live_block(&mut blocks, source, start..line_start);
                } else {
                    block_start = Some(start);
                }
            }
            if block_start.is_none() {
                block_start = Some(line_start);
                block_is_heading = heading;
                block_is_list = !heading && markdown_is_list_line(line);
            } else if heading {
                block_is_heading = true;
                block_is_list = false;
            } else {
                block_is_list |= markdown_is_list_line(line);
            }
            close_block_after_line = false;
        }
    }

    if let Some(start) = block_start {
        push_markdown_live_block(&mut blocks, source, start..source.len());
    }

    if blocks.is_empty() {
        vec![MarkdownLiveBlock {
            range: 0..source.len(),
            source: source.to_string(),
        }]
    } else {
        blocks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_markdown_blocks_keep_ranges_and_fenced_code_intact() {
        let source = "# 标题\n\n第一段\n\n```rust\nfn main() {\n\n}\n```\n\n- one\n- two\n";
        let blocks = split_markdown_live_blocks(source);
        assert_eq!(
            blocks
                .iter()
                .map(|block| block.source.as_str())
                .collect::<Vec<_>>(),
            vec![
                "# 标题",
                "第一段",
                "```rust\nfn main() {\n\n}\n```",
                "- one\n- two"
            ]
        );
        for block in blocks {
            assert_eq!(&source[block.range.clone()], block.source);
        }
    }

    #[test]
    fn live_atx_headings_keep_their_level_and_prefix() {
        for (source, level, prefix_len) in [
            ("# 标题", 1, 2),
            ("## 标题", 2, 3),
            ("   ### 标题\r\n", 3, 7),
        ] {
            let heading = markdown_live_heading(source).expect("heading");
            assert_eq!(heading.level, level);
            assert_eq!(heading.prefix_len, prefix_len);
        }

        for source in [
            "",
            "#标题",
            "####### 标题",
            "    # 代码",
            "# 标题\n正文",
            "正文",
        ] {
            assert!(markdown_live_heading(source).is_none(), "{source:?}");
        }

        assert!(markdown_incomplete_heading("#"));
        assert!(markdown_incomplete_heading("##"));
        assert!(!markdown_incomplete_heading("# 标题"));
    }

    #[test]
    fn live_visual_rows_estimate_wrapping() {
        assert_eq!(markdown_visual_rows("", 13.0, 0.6), 1);
        assert_eq!(markdown_visual_rows("第一行\n第二行\n第三行", 13.0, 0.6), 3);
        assert_eq!(markdown_visual_rows(&"a".repeat(1000), 13.0, 0.6), 11);
        assert!(markdown_visual_rows(&"a\n".repeat(40), 13.0, 0.6) >= 40);
    }

    #[test]
    fn live_enter_recognizes_code_tables_and_indented_code() {
        assert!(markdown_fence_info("```rust\nfn main() {}").is_some());
        assert!(markdown_fence_info("~~~\ncode\n~~~").is_some());
        assert!(markdown_block_is_table("| A | B |\n| - | - |"));
        assert!(markdown_block_is_indented_code("    let x = 1;"));
        assert!(!markdown_block_is_indented_code("    - list item"));
        assert!(markdown_block_is_code("$$\nx = y\n$$"));
    }

    #[test]
    fn ordered_and_unordered_lists_generate_the_next_item() {
        let source = "1. 第一项";
        let ordered = markdown_list_continuation(source, source.len()).expect("ordered list");
        assert_eq!(ordered.insertion, "\n2. ");
        assert_eq!(ordered.cursor_offset, 4);
        assert!(ordered.has_content);

        let source = "   9) 第九项";
        let nested = markdown_list_continuation(source, source.len()).expect("nested list");
        assert_eq!(nested.insertion, "\n   10) ");

        let source = "- 项目";
        let unordered = markdown_list_continuation(source, source.len()).expect("unordered list");
        assert_eq!(unordered.insertion, "\n- ");

        let empty = markdown_list_continuation("2. ", 3).expect("empty list item");
        assert!(!empty.has_content);
        let invalid = "2.没有空格";
        assert!(markdown_list_continuation(invalid, invalid.len()).is_none());

        let task_source = "- [x] 已完成";
        let task = markdown_list_continuation(task_source, task_source.len()).expect("task list");
        assert_eq!(task.insertion, "\n- [ ] ");
        assert!(task.has_content);
    }

    #[test]
    fn blockquotes_tables_and_fences_continue_structurally() {
        let quote_source = "> 引用";
        let quote =
            markdown_blockquote_continuation(quote_source, quote_source.len()).expect("blockquote");
        assert_eq!(quote.insertion, "\n> ");
        assert!(quote.has_content);

        let nested_source = ">> 嵌套引用";
        let nested = markdown_blockquote_continuation(nested_source, nested_source.len())
            .expect("nested blockquote");
        assert_eq!(nested.insertion, "\n> > ");

        let list_quote_source = "> - 项目";
        let nested_list =
            markdown_blockquote_continuation(list_quote_source, list_quote_source.len())
                .expect("list in blockquote");
        assert_eq!(nested_list.insertion, "\n> - ");
        assert!(!nested_list.insert_at_line_end);

        let table_source = "| A | B |\n| --- | --- |\n| 1 | 2 |";
        let row =
            markdown_table_row_continuation(table_source, table_source.len()).expect("table row");
        assert_eq!(row.insertion, "\n|  |  |");
        assert_eq!(row.cursor_offset, 3);
        assert!(row.insert_at_line_end);

        let header_only = "| A | B |";
        let separator = markdown_table_row_continuation(header_only, header_only.len())
            .expect("table separator");
        assert_eq!(separator.insertion, "\n| --- | --- |");

        let fence = markdown_fence_info("```rust").expect("open fence");
        assert_eq!(fence.marker, "```");
        assert!(fence.closing_start.is_none());
        let closed = markdown_fence_info("~~~\ncode\n~~~").expect("closed fence");
        assert!(closed.closing_start.is_some());
    }

    #[test]
    fn formatting_commands_cover_inline_and_block_markdown() {
        let result = apply_markdown_formatting("Kite", 0..4, MarkdownFormattingCommand::Bold);
        assert_eq!(result.text, "**Kite**");
        assert_eq!(result.selection, 2..6);
        let result = apply_markdown_formatting(
            &result.text,
            result.selection,
            MarkdownFormattingCommand::Bold,
        );
        assert_eq!(result.text, "Kite");

        let result = apply_markdown_formatting("Kite", 0..4, MarkdownFormattingCommand::Italic);
        assert_eq!(result.text, "*Kite*");
        let result =
            apply_markdown_formatting("Kite", 0..4, MarkdownFormattingCommand::Strikethrough);
        assert_eq!(result.text, "~~Kite~~");
        let result = apply_markdown_formatting("a`b", 0..3, MarkdownFormattingCommand::InlineCode);
        assert_eq!(result.text, "``a`b``");

        let result = apply_markdown_formatting("Title", 0..5, MarkdownFormattingCommand::Heading2);
        assert_eq!(result.text, "## Title");
        let result = apply_markdown_formatting(
            &result.text,
            result.selection,
            MarkdownFormattingCommand::Heading2,
        );
        assert_eq!(result.text, "Title");

        let result =
            apply_markdown_formatting("one\ntwo", 0..7, MarkdownFormattingCommand::UnorderedList);
        assert_eq!(result.text, "- one\n- two");
        let result =
            apply_markdown_formatting("one\ntwo", 0..7, MarkdownFormattingCommand::OrderedList);
        assert_eq!(result.text, "1. one\n2. two");
        let result =
            apply_markdown_formatting("one\ntwo", 0..7, MarkdownFormattingCommand::TaskList);
        assert_eq!(result.text, "- [ ] one\n- [ ] two");
        let result =
            apply_markdown_formatting("one\ntwo", 0..7, MarkdownFormattingCommand::Blockquote);
        assert_eq!(result.text, "> one\n> two");

        let result = apply_markdown_formatting("Kite", 0..4, MarkdownFormattingCommand::Link);
        assert_eq!(result.text, "[Kite](https://)");
        assert_eq!(&result.text[result.selection.clone()], "https://");
        let result = apply_markdown_formatting("图", 0..1, MarkdownFormattingCommand::Image);
        assert!(result.text.starts_with("![图](https://)"));

        let result =
            apply_markdown_formatting("fn main() {}", 0..12, MarkdownFormattingCommand::CodeBlock);
        assert_eq!(result.text, "```\nfn main() {}\n```");
        let result = apply_markdown_formatting("", 0..0, MarkdownFormattingCommand::Table);
        assert!(result.text.starts_with("| 列 1 | 列 2 |\n| --- | --- |"));
        let result = apply_markdown_formatting("", 0..0, MarkdownFormattingCommand::ThematicBreak);
        assert_eq!(result.text, "---");
    }

    #[test]
    fn empty_live_blocks_are_inserted_in_source_order() {
        let mut blocks = split_markdown_live_blocks("# 标题\n\n正文");
        let index = insert_empty_live_block(&mut blocks, 8);
        assert_eq!(index, 1);
        assert!(blocks[index].source.is_empty());
        assert_eq!(blocks[index].range, 8..8);
        assert!(
            blocks
                .windows(2)
                .all(|pair| pair[0].range.start <= pair[1].range.start)
        );
    }

    #[test]
    fn pasted_multi_block_text_maps_the_cursor_to_its_own_block() {
        let source = "# 是的\n\n# 2\n##";
        let blocks = split_markdown_live_blocks(source);
        assert_eq!(blocks.len(), 3);
        assert_eq!(live_block_index_for_cursor(&blocks, 0), Some(0));
        assert_eq!(live_block_index_for_cursor(&blocks, source.len()), Some(2));
        assert_eq!(live_block_index_for_cursor(&[], 0), None);
    }

    #[test]
    fn markdown_cursor_column_clamps_to_line_end() {
        let source = "第一行\n第二行";
        let second_line = "第一行\n".len();
        assert_eq!(markdown_cursor_at_column(source, 0, 1), "第".len());
        assert_eq!(
            markdown_cursor_at_column(source, second_line, 99),
            source.len()
        );
    }

    #[test]
    fn frontmatter_and_loose_lists_remain_coherent_blocks() {
        let source = "---\ntitle: Kite\n---\n\n# 标题";
        let blocks = split_markdown_live_blocks(source);
        assert_eq!(blocks[0].source, "---\ntitle: Kite\n---");
        assert_eq!(blocks[1].source, "# 标题");

        let loose = "1. 第一项\n\n2. 第二项\n\n正文";
        let blocks = split_markdown_live_blocks(loose);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].source, "1. 第一项\n\n2. 第二项");
        assert_eq!(blocks[1].source, "正文");

        let setext = split_markdown_live_blocks("Setext 标题\n===\n\n正文");
        assert_eq!(setext.len(), 2);
        assert_eq!(setext[0].source, "Setext 标题\n===");
    }

    #[test]
    fn reference_and_footnote_definitions_are_extracted_for_block_rendering() {
        let source = "[kite]: https://example.com\n[^1]: 脚注内容\n\n正文";
        assert_eq!(
            markdown_reference_definitions(source),
            "[kite]: https://example.com"
        );
    }

    #[test]
    fn table_header_enter_appends_a_complete_row() {
        let source = "| A | B |\n| --- | --- |\n| 1 | 2 |";
        let (updated, cursor) = markdown_table_append_row(source, 2).expect("append row");
        assert_eq!(updated, format!("{source}\n|  |  |"));
        assert_eq!(&updated[cursor - 2..cursor], "| ");
    }

    #[test]
    fn rich_table_parser_preserves_cell_offsets_and_alignment() {
        let source = "| 左对齐 | 居中 | 右对齐 |\n| :--- | :---: | ---: |\n| L | C | R |";
        let table = parse_markdown_table(source).expect("table");
        assert_eq!(
            table
                .headers
                .iter()
                .map(|cell| cell.text.as_str())
                .collect::<Vec<_>>(),
            vec!["左对齐", "居中", "右对齐"]
        );
        assert_eq!(
            table.alignments,
            vec![
                MarkdownTableAlign::Left,
                MarkdownTableAlign::Center,
                MarkdownTableAlign::Right
            ]
        );
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0][0].text, "L");
        assert_eq!(table.rows[0][2].text, "R");
        for cell in table.headers.iter().chain(table.rows[0].iter()) {
            assert!(source[cell.content_offset..].starts_with(&cell.text));
        }
        assert_eq!(
            table.headers[1].content_offset,
            source.find("居中").expect("center header")
        );
    }

    #[test]
    fn formatting_commands_support_empty_selections_and_list_conversion() {
        let result = apply_markdown_formatting("", 0..0, MarkdownFormattingCommand::Link);
        assert_eq!(result.text, "[链接文字](https://)");
        assert_eq!(&result.text[result.selection.clone()], "链接文字");

        let result = apply_markdown_formatting("", 0..0, MarkdownFormattingCommand::CodeBlock);
        assert_eq!(result.text, "```\n\n```");
        assert_eq!(result.selection, 4..4);

        let result = apply_markdown_formatting("", 0..0, MarkdownFormattingCommand::Table);
        assert_eq!(&result.text[result.selection.clone()], "内容");

        let task = "- [ ] 任务";
        let result = apply_markdown_formatting(
            task,
            0..task.len(),
            MarkdownFormattingCommand::UnorderedList,
        );
        assert_eq!(result.text, "- 任务");
        let result = apply_markdown_formatting(
            &result.text,
            result.selection,
            MarkdownFormattingCommand::UnorderedList,
        );
        assert_eq!(result.text, "任务");
    }

    #[test]
    fn list_indent_and_outdent_keep_selection_and_reject_non_list_blocks() {
        let source = "- 一\n- 二";
        let result = indent_markdown_list(source, 2..source.len()).expect("indent list selection");
        assert_eq!(result.text, "  - 一\n  - 二");
        assert_eq!(&result.text[result.selection.clone()], "一\n  - 二");

        let collapsed = indent_markdown_list(source, 5..5).expect("indent collapsed list line");
        assert_eq!(collapsed.text, "  - 一\n- 二");
        assert_eq!(collapsed.selection, 7..7);

        let nested_source = "  - 一\n  - 二";
        let nested = outdent_markdown_list(nested_source, 0..nested_source.len())
            .expect("outdent nested list");
        assert_eq!(nested.text, "- 一\n- 二");
        assert_eq!(nested.selection, 0..source.len());

        let tabbed = outdent_markdown_list("\t1. 任务", 0.."\t1. 任务".len())
            .expect("outdent tabbed ordered list");
        assert_eq!(tabbed.text, "1. 任务");

        assert!(indent_markdown_list("普通段落", 0..0).is_none());
        assert!(outdent_markdown_list("- 顶层列表", 0..0).is_none());
        assert!(indent_markdown_list("- 列表\n普通段落", 0.."- 列表\n普通段落".len()).is_none());
    }

    #[test]
    fn visual_point_mapping_respects_lines_columns_and_wrapping() {
        let source = "第一行\nabc";
        let second_line = "第一行\n".len();
        assert_eq!(
            markdown_cursor_for_visual_point(source, 0.0, 21.0, 14.0, 21.0, 0.55),
            second_line
        );
        assert_eq!(
            markdown_cursor_for_visual_point(source, 30.0, 0.0, 14.0, 21.0, 0.55),
            "第一".len()
        );
        assert_eq!(
            markdown_cursor_for_visual_point(source, 10.0, 21.0, 14.0, 21.0, 0.55),
            second_line + 1
        );
        assert_eq!(
            markdown_cursor_for_visual_point(source, 999.0, 21.0, 14.0, 21.0, 0.55),
            source.len()
        );

        let wrapped = "a".repeat(180);
        let row_two = markdown_cursor_for_visual_point(&wrapped, 0.0, 21.0, 14.0, 21.0, 0.55);
        assert!(row_two > 0 && row_two < wrapped.len());
    }

    #[test]
    fn frontmatter_properties_parse_lists_booleans_scalars_and_toggle_in_place() {
        let source = "---\ntitle: \"Kite\"\ndraft: false\ncount: 3\nempty:\ntags:\n  - markdown\n  - editor\nbody: |\n  hello\n  world\n---\n# Body";
        let properties = parse_markdown_frontmatter(source);
        assert_eq!(properties.len(), 6);
        assert_eq!(properties[0].key, "title");
        assert_eq!(
            properties[0].value,
            MarkdownFrontmatterValue::Text("Kite".to_string())
        );
        assert_eq!(
            properties[1].value,
            MarkdownFrontmatterValue::Boolean(false)
        );
        assert_eq!(
            properties[2].value,
            MarkdownFrontmatterValue::Number("3".to_string())
        );
        assert_eq!(
            properties[3].value,
            MarkdownFrontmatterValue::Text(String::new())
        );
        assert_eq!(
            properties[4].value,
            MarkdownFrontmatterValue::List(vec!["markdown".to_string(), "editor".to_string()])
        );
        assert_eq!(
            properties[5].value,
            MarkdownFrontmatterValue::Raw("hello\nworld".to_string())
        );
        assert_eq!(
            properties[0].line_offset,
            source.find("title:").expect("title line")
        );

        let toggled = toggle_markdown_frontmatter_bool(source, "draft").expect("toggle draft");
        assert!(toggled.contains("draft: true"));
        assert!(toggled.ends_with("---\n# Body"));
        let toggled_back =
            toggle_markdown_frontmatter_bool(&toggled, "draft").expect("toggle draft back");
        assert_eq!(toggled_back, source);
        assert!(toggle_markdown_frontmatter_bool(source, "missing").is_none());
    }

    #[test]
    fn footnote_registry_assigns_reference_order_and_ignores_definition_as_reference() {
        let source = "# 文档\n\n脚注[^note] 与 [^2]，重复[^note]。\n\n```text\n[^ignored]\n```\n\n[^note]: 第一条脚注\n[^2]: 第二条脚注\n[^unused]: 未被引用";
        let registry = MarkdownFootnoteRegistry::from_source(source);
        assert_eq!(registry.entries().len(), 3);
        assert_eq!(registry.get("note").expect("note").number, 1);
        assert_eq!(registry.get("note").expect("note").text, "第一条脚注");
        assert_eq!(registry.get("2").expect("second").number, 2);
        assert_eq!(registry.get("unused").expect("unused").number, 3);
        assert!(registry.get("ignored").is_none());
    }

    #[test]
    fn math_parser_builds_scripts_fractions_roots_symbols_and_line_breaks() {
        let script = parse_markdown_math("x^2 + y_1");
        let MarkdownMathNode::Row(children) = script else {
            panic!("expected math row: {script:?}");
        };
        assert!(matches!(
            &children[0],
            MarkdownMathNode::Scripts {
                superscript: Some(superscript),
                ..
            } if **superscript == MarkdownMathNode::Text("2".to_string())
        ));
        assert!(matches!(
            children.last(),
            Some(MarkdownMathNode::Scripts {
                subscript: Some(subscript),
                ..
            }) if **subscript == MarkdownMathNode::Text("1".to_string())
        ));

        let fraction = parse_markdown_math("\\frac{a}{b}");
        assert!(matches!(
            fraction,
            MarkdownMathNode::Fraction { numerator, denominator }
                if *numerator == MarkdownMathNode::Text("a".to_string())
                    && *denominator == MarkdownMathNode::Text("b".to_string())
        ));

        let root = parse_markdown_math("\\sqrt[3]{x}");
        assert!(matches!(
            root,
            MarkdownMathNode::SquareRoot { index: Some(index), body }
                if *index == MarkdownMathNode::Text("3".to_string())
                    && *body == MarkdownMathNode::Text("x".to_string())
        ));

        fn math_text(node: &MarkdownMathNode, output: &mut String) {
            match node {
                MarkdownMathNode::Row(children) => {
                    for child in children {
                        math_text(child, output);
                    }
                }
                MarkdownMathNode::Text(text) => output.push_str(text),
                MarkdownMathNode::Space(_) => output.push(' '),
                MarkdownMathNode::LineBreak => output.push('\n'),
                MarkdownMathNode::Scripts {
                    base,
                    superscript,
                    subscript,
                } => {
                    math_text(base, output);
                    if let Some(node) = superscript {
                        math_text(node, output);
                    }
                    if let Some(node) = subscript {
                        math_text(node, output);
                    }
                }
                MarkdownMathNode::Fraction {
                    numerator,
                    denominator,
                } => {
                    math_text(numerator, output);
                    output.push('/');
                    math_text(denominator, output);
                }
                MarkdownMathNode::SquareRoot { index, body } => {
                    output.push('√');
                    if let Some(index) = index {
                        math_text(index, output);
                    }
                    math_text(body, output);
                }
                MarkdownMathNode::Styled { body, .. } => math_text(body, output),
                MarkdownMathNode::Accent { accent, body } => {
                    math_text(body, output);
                    output.push(*accent);
                }
            }
        }

        let symbols = parse_markdown_math("\\alpha \\le \\beta");
        let mut rendered = String::new();
        math_text(&symbols, &mut rendered);
        assert_eq!(rendered, "α ≤ β");

        let aligned = parse_markdown_math("a &= b \\\\ c &= d");
        let mut rendered = String::new();
        math_text(&aligned, &mut rendered);
        assert_eq!(rendered, "a = b\nc = d");
    }

    #[test]
    fn cross_block_navigation_only_leaves_at_first_and_last_lines() {
        let source = (0..64)
            .map(|index| format!("> 第{index}行"))
            .collect::<Vec<_>>()
            .join("\n");
        let target = "- 目标一\n- 目标二";
        let starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect::<Vec<_>>();
        let last_line = starts.len() - 1;
        for (line, start) in starts.iter().copied().enumerate() {
            let cursor = start + source[start..].chars().next().map_or(0, char::len_utf8);
            let up = markdown_cross_block_cursor(&source, cursor..cursor, -1, false, target);
            let down = markdown_cross_block_cursor(&source, cursor..cursor, 1, false, target);
            if line == 0 {
                assert!(up.is_some());
            } else {
                assert!(up.is_none(), "line {line} should stay inside the block");
            }
            if line == last_line {
                assert!(down.is_some());
            } else {
                assert!(down.is_none(), "line {line} should stay inside the block");
            }
        }

        let first_line_cursor = source.find("第0").expect("first line");
        let up = markdown_cross_block_cursor(
            &source,
            first_line_cursor..first_line_cursor,
            -1,
            false,
            target,
        )
        .expect("leave upward");
        let last_target_line = target.rfind('\n').map_or(0, |offset| offset + 1);
        assert_eq!(up, markdown_cursor_at_column(target, last_target_line, 2));
        let down =
            markdown_cross_block_cursor(&source, source.len()..source.len(), 1, false, target)
                .expect("leave downward");
        assert!(down <= target.len());

        assert_eq!(
            markdown_cross_block_cursor(&source, 0..0, -1, true, target),
            Some(target.len())
        );
        assert!(markdown_cross_block_cursor(&source, 1..1, -1, true, target).is_none());
        assert_eq!(
            markdown_cross_block_cursor(&source, source.len()..source.len(), 1, true, target),
            Some(0)
        );
        assert!(markdown_cross_block_cursor(&source, 0..0, 1, true, target).is_none());
    }

    #[test]
    fn obsidian_parity_fixture_preserves_all_supported_constructs() {
        let fixture = include_str!("../tests/fixtures/markdown/obsidian-parity.md");
        let blocks = split_markdown_live_blocks(fixture);
        assert_eq!(
            blocks[0].source,
            "---\ntitle: Obsidian Parity Fixture\ndraft: false\ntags:\n  - markdown\n  - acceptance\n---"
        );
        for block in &blocks {
            assert_eq!(&fixture[block.range.clone()], block.source);
        }
        assert!(
            blocks
                .iter()
                .any(|block| block.source == "Setext 标题\n===")
        );
        assert!(
            blocks
                .iter()
                .any(|block| block.source.contains("1. 第一项\n\n2. 第二项"))
        );
        assert!(
            blocks
                .iter()
                .any(|block| block.source.starts_with("| 列 A | 列 B |"))
        );
        assert!(blocks.iter().any(|block| {
            block.source.contains("| :--- | :---: | ---: |")
                && block.source.contains("| L | C | R |")
        }));
        assert!(blocks.iter().any(|block| {
            block.source.contains("```rust\nfn main()") && block.source.contains("println!")
        }));
        assert!(blocks.iter().any(|block| {
            block.source.starts_with("```mermaid\nflowchart LR")
                && block.source.contains("Diagram[Mermaid SVG]")
        }));
        assert!(
            blocks
                .iter()
                .any(|block| block.source.contains("<div>HTML block</div>"))
        );
        assert!(blocks.iter().any(|block| {
            block.source.contains("<span>Kite Span</span>")
                && block.source.contains("<strong>强调</strong>")
        }));
        assert!(blocks.iter().any(|block| block.source.contains("$$")));
        assert!(blocks.iter().any(|block| {
            block.source.contains("$a^2 + b^2 = c^2$")
                && block.source.contains("$\\frac{a}{b}$")
                && block.source.contains("$\\sqrt{x}$")
        }));
        let footnotes = MarkdownFootnoteRegistry::from_source(fixture);
        assert_eq!(footnotes.get("1").expect("fixture footnote").number, 1);
        assert_eq!(
            footnotes.get("1").expect("fixture footnote").text,
            "这里是脚注内容"
        );
        assert!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/markdown/assets/kite.png")
                .is_file()
        );
        assert_eq!(
            markdown_reference_definitions(fixture),
            "[kite]: https://kite.dev"
        );
    }

    #[test]
    fn markdown_rs_parser_accepts_every_live_block_with_footnote_context() {
        let fixture = include_str!("../tests/fixtures/markdown/obsidian-parity.md");
        let blocks = split_markdown_live_blocks(fixture);
        let registry = MarkdownFootnoteRegistry::from_source(fixture);
        let definitions = registry
            .entries()
            .iter()
            .map(|entry| format!("[^{}]: {}", entry.identifier, entry.text))
            .collect::<Vec<_>>()
            .join("\n");
        let mut options = markdown::ParseOptions::gfm();
        options.constructs.frontmatter = true;
        options.constructs.math_text = true;
        options.constructs.math_flow = true;
        for (index, block) in blocks.iter().enumerate() {
            let has_reference = markdown_contains_footnote_reference(&block.source);
            let mut sources = vec![block.source.clone()];
            if has_reference && !block.source.trim_start().starts_with("[^") {
                sources.push(format!("{}\n\n{definitions}", block.source));
            }
            for source in sources {
                let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    markdown::to_mdast(&source, &options)
                }));
                assert!(
                    parsed.is_ok(),
                    "markdown-rs panicked on block {index}: {source:?}"
                );
                assert!(parsed.unwrap().is_ok());
            }
        }
    }
}
