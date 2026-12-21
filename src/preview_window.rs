use std::cell::RefCell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::actions::{CloseTab, SaveEditor};
use crate::app::KiteApp;
use crate::windows_capability_ui::preview_window_ui::PreviewCapabilities;
use crate::windows_capability_ui::preview_window_ui::{
    DocumentReadResult, LoadedPreview, MAX_PREVIEW_WINDOW_TABS, PreviewClient, PreviewClientError,
    PreviewDocument, PreviewImageData, PreviewKind, PreviewTabSessionDto, PreviewWindowBoundsDto,
    PreviewWindowSessionDto, SaveDocumentAsRequest, clear_preview_window_state,
    load_preview_window_state, save_preview_window_state,
};
use crate::windows_capability_ui::{
    self, CoreErrorKind, DocumentUiSession, EntryKind, FileEntry, PreviewUiImage, text_editor,
};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, Redo, TextDecoration, TextDecorationCollection, Undo,
};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar, ScrollbarMode};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const IMAGE_MAX_EDGE: u32 = 8_192;
const MARKDOWN_DELAY: Duration = Duration::from_millis(150);
const PERSIST_DELAY: Duration = Duration::from_millis(180);
const ZOOM_MIN: f32 = 0.1;
const ZOOM_MAX: f32 = 8.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreviewOpenTarget {
    pub path: PathBuf,
    pub display_name: String,
}

impl PreviewOpenTarget {
    pub(crate) fn new(path: PathBuf, display_name: impl Into<String>) -> Self {
        Self {
            path,
            display_name: display_name.into(),
        }
    }

    fn into_file_entry(self) -> FileEntry {
        let metadata = std::fs::metadata(&self.path).ok();
        let extension = self
            .path
            .extension()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        FileEntry {
            path: self.path,
            name: self.display_name,
            kind: EntryKind::File,
            size: metadata.as_ref().map_or(0, std::fs::Metadata::len),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
            extension,
            git_status: None,
            svn_status: None,
        }
    }
}

impl From<FileEntry> for PreviewOpenTarget {
    fn from(entry: FileEntry) -> Self {
        Self::new(entry.path, entry.name)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum PreviewDocumentEvent {
    DirtyChanged,
    SaveFinished(Result<(), String>),
    SaveConflict(String),
    CloseRequested,
    SaveAsRequested,
    SavedAs(Result<PathBuf, String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkdownLayout {
    Live,
    Source,
    Preview,
}

impl MarkdownLayout {
    fn parse(value: &str) -> Self {
        match value {
            "source" => Self::Source,
            "preview" => Self::Preview,
            // `split` was the old persisted default. Migrate it to the
            // single-pane live editor instead of resurrecting two panes.
            "live" | "split" => Self::Live,
            _ => Self::Live,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Source => "source",
            Self::Preview => "preview",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MarkdownLiveBlock {
    range: Range<usize>,
    source: String,
}

fn is_markdown_atx_heading(line: &str) -> bool {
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
struct MarkdownLiveHeading {
    level: usize,
    prefix_len: usize,
}

fn markdown_live_heading(source: &str) -> Option<MarkdownLiveHeading> {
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

fn markdown_live_inline_heading(source: &str, theme_font_size: f32) -> Option<MarkdownLiveHeading> {
    let heading = markdown_live_heading(source)?;
    let content = &source[heading.prefix_len..];
    if content.chars().any(|character| {
        matches!(
            character,
            '*' | '_' | '~' | '`' | '[' | ']' | '\\' | '<' | '>' | '&'
        )
    }) {
        return None;
    }
    let (scale, _) = markdown_heading_metrics(heading.level);
    let font_size = theme_font_size * 0.875 * scale;
    (markdown_visual_rows(content, font_size, 0.56) == 1).then_some(heading)
}

fn markdown_heading_metrics(level: usize) -> (f32, f32) {
    match level {
        1 => (1.8, 1.25),
        2 => (4.0 / 3.0, 1.35),
        3 => (17.0 / 15.0, 1.35),
        4 => (1.0, 1.35),
        5 => (14.0 / 15.0, 1.35),
        _ => (13.0 / 15.0, 1.35),
    }
}

fn markdown_live_heading_decorations(
    heading: Option<MarkdownLiveHeading>,
    source_len: usize,
    foreground: Hsla,
) -> Vec<TextDecoration> {
    heading.map_or_else(Vec::new, |heading| {
        let mut decorations = vec![TextDecoration::new(
            0..heading.prefix_len,
            HighlightStyle {
                fade_out: Some(1.0),
                ..Default::default()
            },
        )];
        if heading.prefix_len < source_len {
            decorations.push(TextDecoration::new(
                heading.prefix_len..source_len,
                HighlightStyle {
                    color: Some(foreground),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ));
        }
        decorations
    })
}

fn markdown_visual_rows(source: &str, font_size: f32, ascii_em: f32) -> usize {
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

fn push_markdown_live_block(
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

fn split_markdown_live_blocks(source: &str) -> Vec<MarkdownLiveBlock> {
    if source.trim().is_empty() {
        return vec![MarkdownLiveBlock {
            range: 0..source.len(),
            source: source.to_string(),
        }];
    }

    let mut blocks = Vec::new();
    let mut block_start = None;
    let mut block_is_heading = false;
    let mut close_block_after_line = false;
    let mut fence: Option<&'static str> = None;
    let mut offset = 0usize;

    for line in source.split_inclusive('\n') {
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
                fence = Some(marker);
            }
        }

        let blank = trimmed.is_empty();
        if blank && fence.is_none() && !was_in_fence {
            if let Some(start) = block_start.take() {
                push_markdown_live_block(&mut blocks, source, start..line_start);
            }
            block_is_heading = false;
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
            } else if heading {
                block_is_heading = true;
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

#[derive(Clone, Debug, PartialEq)]
struct ImageViewState {
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    fit: bool,
    panning: bool,
    pointer_x: Option<f32>,
    pointer_y: Option<f32>,
}

impl Default for ImageViewState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            fit: true,
            panning: false,
            pointer_x: None,
            pointer_y: None,
        }
    }
}

impl ImageViewState {
    fn fit(&mut self) {
        *self = Self::default();
    }

    fn actual(&mut self) {
        self.fit = false;
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    fn zoom_by(&mut self, factor: f32) {
        self.fit = false;
        self.zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    }

    fn percent(&self) -> u32 {
        (self.zoom * 100.0).round() as u32
    }
}

struct PreviewTab {
    id: u64,
    path: PathBuf,
    name: SharedString,
    path_label: SharedString,
    preview: Option<PreviewDocument>,
    document: Option<DocumentReadResult>,
    untitled_session: Option<DocumentUiSession>,
    loading: bool,
    loaded: bool,
    saving: bool,
    dirty: bool,
    can_edit: bool,
    editing: bool,
    editing_explicit: bool,
    markdown_layout: MarkdownLayout,
    word_wrap: bool,
    line_numbers: bool,
    show_whitespace: bool,
    editor: Option<Entity<EditorState>>,
    markdown_view: Option<Entity<TextViewState>>,
    live_blocks: Vec<MarkdownLiveBlock>,
    live_active_block: Option<usize>,
    live_editor: Option<Entity<EditorState>>,
    live_decorations: Option<TextDecorationCollection>,
    live_revision: u64,
    image: Option<Arc<RenderImage>>,
    image_size: (u32, u32),
    image_view: ImageViewState,
    transparent_background: bool,
    message: Option<SharedString>,
    error: Option<PreviewClientError>,
    close_after_save: bool,
    subscriptions: Vec<Subscription>,
    _load_task: Task<()>,
    _save_task: Task<()>,
    _markdown_task: Task<()>,
}

impl PreviewTab {
    fn new(entry: &FileEntry, saved: Option<&PreviewTabSessionDto>, id: u64) -> Self {
        let name = if entry.name.is_empty() {
            entry.path.file_name().map_or_else(
                || entry.path.to_string_lossy().into_owned(),
                |name| name.to_string_lossy().into_owned(),
            )
        } else {
            entry.name.clone()
        };
        Self {
            id,
            path: entry.path.clone(),
            name: name.into(),
            path_label: entry.path.display().to_string().into(),
            preview: None,
            document: None,
            untitled_session: None,
            loading: false,
            loaded: false,
            saving: false,
            dirty: false,
            can_edit: false,
            editing: saved.is_some_and(|tab| tab.editing),
            editing_explicit: saved.is_some(),
            markdown_layout: saved
                .map(|tab| MarkdownLayout::parse(&tab.markdown_layout))
                .unwrap_or(MarkdownLayout::Live),
            word_wrap: saved.is_none_or(|tab| tab.word_wrap),
            line_numbers: saved.is_none_or(|tab| tab.line_numbers),
            show_whitespace: false,
            editor: None,
            markdown_view: None,
            live_blocks: Vec::new(),
            live_active_block: None,
            live_editor: None,
            live_decorations: None,
            live_revision: 0,
            image: None,
            image_size: (0, 0),
            image_view: ImageViewState::default(),
            transparent_background: true,
            message: None,
            error: None,
            close_after_save: false,
            subscriptions: Vec::new(),
            _load_task: Task::ready(()),
            _save_task: Task::ready(()),
            _markdown_task: Task::ready(()),
        }
    }

    fn from_session(tab: &PreviewTabSessionDto, id: u64) -> Self {
        let path = PathBuf::from(&tab.path);
        let name = path.file_name().map_or_else(
            || path.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self::new(
            &FileEntry {
                path,
                name,
                kind: EntryKind::File,
                size: 0,
                modified: None,
                extension: String::new(),
                git_status: None,
                svn_status: None,
            },
            Some(tab),
            id,
        )
    }

    fn new_untitled(session: DocumentUiSession, id: u64) -> Self {
        let descriptor = session.descriptor.clone();
        let content = session.content.as_ref();
        let text = content.map_or_else(String::new, |content| content.text.clone());
        let is_markdown = descriptor.content_class == "markdown"
            || descriptor.provider_id == crate::windows_capability_ui::PROVIDER_MARKDOWN;
        let kind = if is_markdown {
            PreviewKind::Markdown
        } else {
            PreviewKind::Text
        };
        let can_edit = descriptor.can_edit && !session.state.read_only;
        let content_sha256 = session
            .state
            .working_copy_sha256
            .clone()
            .or_else(|| content.map(|content| content.logical_sha256.clone()))
            .unwrap_or_else(|| session.state.baseline_logical_sha256.clone());
        let preview = PreviewDocument {
            path: String::new(),
            display_name: descriptor.display_name.clone(),
            kind,
            mime_type: if is_markdown {
                "text/markdown".to_string()
            } else {
                "text/plain".to_string()
            },
            byte_len: text.len() as u64,
            modified_unix_ms: None,
            content_sha256: None,
            image_width: None,
            image_height: None,
            language: Some(descriptor.language.clone()),
            capabilities: PreviewCapabilities {
                preview: true,
                edit: can_edit,
                zoom: false,
                line_numbers: !is_markdown,
                markdown_preview: is_markdown,
                external_open: false,
            },
            read_only_reason: None,
        };
        let document = DocumentReadResult {
            path: String::new(),
            text: text.clone(),
            language: descriptor.language.clone(),
            line_ending: content
                .map(|content| content.line_ending.clone())
                .unwrap_or_else(|| "lf".to_string()),
            has_bom: content.is_some_and(|content| content.has_bom),
            content_sha256,
            byte_len: text.len() as u64,
            truncated: content.is_some_and(|content| content.truncated),
        };
        Self {
            id,
            path: PathBuf::new(),
            name: descriptor.display_name.into(),
            path_label: "尚未保存".into(),
            preview: Some(preview),
            document: Some(document),
            untitled_session: Some(session),
            loading: false,
            loaded: true,
            saving: false,
            dirty: false,
            can_edit,
            editing: true,
            editing_explicit: true,
            markdown_layout: if is_markdown {
                MarkdownLayout::Live
            } else {
                MarkdownLayout::Source
            },
            word_wrap: true,
            line_numbers: !is_markdown,
            show_whitespace: false,
            editor: None,
            markdown_view: None,
            live_blocks: Vec::new(),
            live_active_block: None,
            live_editor: None,
            live_decorations: None,
            live_revision: 0,
            image: None,
            image_size: (0, 0),
            image_view: ImageViewState::default(),
            transparent_background: true,
            message: None,
            error: None,
            close_after_save: false,
            subscriptions: Vec::new(),
            _load_task: Task::ready(()),
            _save_task: Task::ready(()),
            _markdown_task: Task::ready(()),
        }
    }

    fn is_untitled(&self) -> bool {
        self.untitled_session.is_some()
    }

    fn kind(&self) -> PreviewKind {
        self.preview
            .as_ref()
            .map_or(PreviewKind::Unsupported, |preview| preview.kind)
    }

    fn is_markdown(&self) -> bool {
        self.kind() == PreviewKind::Markdown
    }

    fn is_text(&self) -> bool {
        matches!(
            self.kind(),
            PreviewKind::Text | PreviewKind::Code | PreviewKind::Markdown
        )
    }

    fn readonly(&self) -> bool {
        !self.editing || !self.can_edit
    }

    fn baseline(&self) -> &str {
        self.document
            .as_ref()
            .map_or("", |document| document.text.as_ref())
    }

    fn refresh_dirty(&mut self, text: &str) {
        self.dirty = self.can_edit && text != self.baseline();
    }

    fn session_dto(&self) -> PreviewTabSessionDto {
        PreviewTabSessionDto {
            path: self.path.to_string_lossy().into_owned(),
            markdown_layout: self.markdown_layout.as_str().to_string(),
            editing: self.editing,
            word_wrap: self.word_wrap,
            line_numbers: self.line_numbers,
        }
    }
}

#[derive(Clone)]
struct WindowRegistration {
    entity: WeakEntity<PreviewWindow>,
    window: AnyWindowHandle,
}

thread_local! {
    static PREVIEW_WINDOW: RefCell<Option<WindowRegistration>> = const { RefCell::new(None) };
}

pub(crate) struct PreviewWindow {
    client: PreviewClient,
    tabs: Vec<PreviewTab>,
    active_id: Option<u64>,
    next_id: u64,
    standalone: bool,
    allow_close: bool,
    notice: Option<SharedString>,
    _bounds_subscription: Option<Subscription>,
    _persist_task: Task<()>,
}
impl PreviewWindow {
    pub(crate) fn new(
        target: impl Into<PreviewOpenTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_session(target.into().into_file_entry(), None, false, window, cx)
    }

    pub(crate) fn new_embedded(
        target: impl Into<PreviewOpenTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_session(target.into().into_file_entry(), None, false, window, cx)
    }

    pub(crate) fn new_untitled_embedded(
        session: DocumentUiSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            client: PreviewClient::new(),
            tabs: Vec::new(),
            active_id: None,
            next_id: 1,
            standalone: false,
            allow_close: false,
            notice: None,
            _bounds_subscription: None,
            _persist_task: Task::ready(()),
        };
        let id = this.allocate_id();
        let is_markdown = session.descriptor.content_class == "markdown"
            || session.descriptor.provider_id == crate::windows_capability_ui::PROVIDER_MARKDOWN;
        this.tabs.push(PreviewTab::new_untitled(session, id));
        this.active_id = Some(id);
        this.ensure_editor(id, window, cx);
        if is_markdown {
            this.refresh_live_blocks(id, cx);
            this.begin_live_block_edit(id, 0, window, cx);
        } else {
            this.focus_editor(id, window, cx);
        }
        this.update_title(window);
        this
    }
    fn new_with_session(
        entry: FileEntry,
        saved: Option<PreviewWindowSessionDto>,
        standalone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            client: PreviewClient::new(),
            tabs: Vec::new(),
            active_id: None,
            next_id: 1,
            standalone,
            allow_close: false,
            notice: None,
            _bounds_subscription: None,
            _persist_task: Task::ready(()),
        };
        if standalone && let Some(saved) = saved {
            for tab in saved.tabs {
                let id = this.allocate_id();
                this.tabs.push(PreviewTab::from_session(&tab, id));
            }
        }
        this.open_or_activate(entry, window, cx);
        if standalone {
            this._bounds_subscription =
                Some(cx.observe_window_bounds(window, |this, window, cx| {
                    this.schedule_persist(window, cx);
                }));
            this.install_close_guard(window, cx);
            this.schedule_persist(window, cx);
        }
        this.update_title(window);
        this
    }

    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn active_index(&self) -> Option<usize> {
        let id = self.active_id?;
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn active_tab(&self) -> Option<&PreviewTab> {
        self.active_index().and_then(|index| self.tabs.get(index))
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn tab(&self, id: u64) -> Option<&PreviewTab> {
        self.tab_index(id).and_then(|index| self.tabs.get(index))
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut PreviewTab> {
        self.tab_index(id)
            .and_then(|index| self.tabs.get_mut(index))
    }

    fn open_or_activate(&mut self, entry: FileEntry, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .tabs
            .iter()
            .find(|tab| same_path(&tab.path, &entry.path))
            .map(|tab| tab.id)
        {
            self.active_id = Some(id);
            self.ensure_loaded(id, cx);
        } else if self.tabs.len() >= MAX_PREVIEW_WINDOW_TABS {
            self.notice =
                Some(format!("最多同时打开 {} 个预览标签。", MAX_PREVIEW_WINDOW_TABS).into());
        } else {
            let id = self.allocate_id();
            self.tabs.push(PreviewTab::new(&entry, None, id));
            self.active_id = Some(id);
            self.ensure_loaded(id, cx);
        }
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn activate(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab(id).is_none() {
            return;
        }
        self.active_id = Some(id);
        self.ensure_loaded(id, cx);
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn ensure_loaded(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.tab(id).is_some_and(|tab| !tab.loaded && !tab.loading) {
            self.start_load(id, cx);
        }
    }

    fn start_load(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(decorations) = self.tab(id).and_then(|tab| tab.live_decorations.clone()) {
            decorations.clear(cx);
        }
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.loading = true;
        tab.loaded = false;
        tab.error = None;
        tab.live_active_block = None;
        tab.live_blocks.clear();
        tab.live_revision = tab.live_revision.wrapping_add(1);
        tab.message = Some("正在通过 Core 载入…".into());
        let path = tab.path.clone();
        let client = self.client.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { client.load(&path, IMAGE_MAX_EDGE, IMAGE_MAX_EDGE) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_load(id, result, window, cx)
            });
        });
        if let Some(tab) = self.tab_mut(id) {
            tab._load_task = task;
        }
    }

    fn finish_load(
        &mut self,
        id: u64,
        result: Result<LoadedPreview, PreviewClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(decorations) = self.tab(id).and_then(|tab| tab.live_decorations.clone()) {
            decorations.clear(cx);
        }
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.loading = false;
        tab.loaded = true;
        match result {
            Ok(loaded) => {
                let kind = loaded.preview.kind;
                tab.can_edit = loaded.preview.capabilities.edit;
                if !tab.can_edit {
                    tab.editing = false;
                } else if !tab.editing_explicit {
                    tab.editing = kind == PreviewKind::Markdown;
                }
                tab.image = loaded.image.map(preview_render_image);
                tab.image_size = (
                    loaded.preview.image_width.unwrap_or(0),
                    loaded.preview.image_height.unwrap_or(0),
                );
                tab.image_view.fit();
                tab.preview = Some(loaded.preview);
                tab.document = loaded.document;
                tab.dirty = false;
                tab.error = None;
                tab.message = None;
                if kind != PreviewKind::Markdown {
                    tab.markdown_layout = MarkdownLayout::Source;
                }
            }
            Err(error) => {
                tab.preview = None;
                tab.document = None;
                tab.image = None;
                tab.can_edit = false;
                tab.message = Some(error.message.clone().into());
                tab.error = Some(error);
            }
        }
        if self
            .tab(id)
            .is_some_and(|tab| tab.is_text() && tab.document.is_some())
        {
            self.ensure_editor(id, window, cx);
        }
        self.update_markdown(id, cx);
        if self.tab(id).is_some_and(PreviewTab::is_markdown) {
            self.refresh_live_blocks(id, cx);
        }
        self.update_title(window);
        cx.notify();
    }

    fn ensure_editor(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let Some(document) = tab.document.clone() else {
            return;
        };
        if tab.editor.is_none() {
            let language = document.language.clone();
            let editor = cx.new(|cx| EditorState::new(window, cx).language(language));
            let subscription = cx.subscribe_in(
                &editor,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.on_change(id, window, cx);
                    }
                },
            );
            if let Some(tab) = self.tab_mut(id) {
                tab.editor = Some(editor);
                tab.subscriptions.push(subscription);
            }
        }
        if self.tab(id).is_some_and(PreviewTab::is_markdown)
            && self.tab(id).is_some_and(|tab| tab.markdown_view.is_none())
        {
            let view = cx.new(|cx| {
                TextViewState::markdown("", cx)
                    .selectable(true)
                    .scrollable(false)
            });
            if let Some(tab) = self.tab_mut(id) {
                tab.markdown_view = Some(view);
            }
        }
        if self.tab(id).is_some_and(PreviewTab::is_markdown)
            && self.tab(id).is_some_and(|tab| tab.live_editor.is_none())
        {
            let editor = cx.new(|cx| EditorState::new(window, cx).language("markdown"));
            let subscription = cx.subscribe_in(
                &editor,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.on_live_block_change(id, window, cx);
                    }
                },
            );
            editor.update(cx, |editor, cx| {
                editor.set_soft_wrap(true, window, cx);
                editor.set_line_number(false, window, cx);
                editor.set_folding(false, window, cx);
                editor.set_show_whitespaces(false, window, cx);
            });
            let decorations = editor.update(cx, |editor, cx| {
                editor.create_decorations_collection(Vec::new(), cx)
            });
            if let Some(tab) = self.tab_mut(id) {
                tab.live_editor = Some(editor);
                tab.live_decorations = Some(decorations);
                tab.subscriptions.push(subscription);
            }
        }
        let Some(tab) = self.tab(id) else {
            return;
        };
        if let Some(editor) = tab.editor.clone() {
            let wrap = tab.word_wrap;
            let lines = tab.line_numbers;
            let whitespace = tab.show_whitespace;
            editor.update(cx, |editor, cx| {
                editor.set_value(document.text.to_string(), window, cx);
                editor.set_soft_wrap(wrap, window, cx);
                editor.set_line_number(lines, window, cx);
                editor.set_show_whitespaces(whitespace, window, cx);
            });
        }
    }

    fn on_change(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if tab.loading {
            return;
        }
        let Some(text) = tab
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string())
        else {
            return;
        };
        let was_dirty = tab.dirty;
        tab.refresh_dirty(&text);
        if was_dirty != tab.dirty {
            cx.emit(PreviewDocumentEvent::DirtyChanged);
        }
        let refresh_live_blocks = tab.is_markdown()
            && tab.markdown_layout == MarkdownLayout::Live
            && tab.live_active_block.is_none();
        let update_markdown = tab.is_markdown() && tab.markdown_layout != MarkdownLayout::Source;
        if refresh_live_blocks {
            self.refresh_live_blocks(id, cx);
        }
        if update_markdown {
            self.schedule_markdown(id, cx);
        }
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn schedule_markdown(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if !tab.is_markdown() || tab.markdown_layout == MarkdownLayout::Source {
            return;
        }
        tab._markdown_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARKDOWN_DELAY).await;
            let _ = this.update(cx, |this, cx| this.update_markdown(id, cx));
        });
    }

    fn update_markdown(&self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if !tab.is_markdown() || tab.markdown_layout == MarkdownLayout::Source {
            return;
        }
        let (Some(editor), Some(view)) = (&tab.editor, &tab.markdown_view) else {
            return;
        };
        let source = editor.read(cx).value();
        view.update(cx, |view, cx| {
            view.set_text(
                windows_capability_ui::markdown_preview_source(source.as_ref()),
                cx,
            )
        });
    }

    fn refresh_live_blocks(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(decorations) = self.tab(id).and_then(|tab| tab.live_decorations.clone()) {
            decorations.clear(cx);
        }
        let source = self
            .tab(id)
            .and_then(|tab| tab.editor.as_ref())
            .map(|editor| editor.read(cx).value().to_string())
            .unwrap_or_default();
        if let Some(tab) = self.tab_mut(id) {
            tab.live_blocks = split_markdown_live_blocks(&source);
            tab.live_active_block = None;
            tab.live_revision = tab.live_revision.wrapping_add(1);
        }
    }

    fn on_live_block_change(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((live_editor, main_editor, block_index, block_range)) =
            self.tab(id).and_then(|tab| {
                if tab.loading
                    || !tab.is_markdown()
                    || tab.markdown_layout != MarkdownLayout::Live
                    || tab.readonly()
                {
                    return None;
                }
                let block_index = tab.live_active_block?;
                let block = tab.live_blocks.get(block_index)?;
                Some((
                    tab.live_editor.clone()?,
                    tab.editor.clone()?,
                    block_index,
                    block.range.clone(),
                ))
            })
        else {
            return;
        };

        let new_text = live_editor.read(cx).value().to_string();
        let decorations = markdown_live_heading_decorations(
            markdown_live_inline_heading(&new_text, cx.theme().font_size.as_f32()),
            new_text.len(),
            cx.theme().foreground,
        );
        if let Some(collection) = self.tab(id).and_then(|tab| tab.live_decorations.clone()) {
            collection.set(decorations, cx);
        }
        let mut source = main_editor.read(cx).value().to_string();
        if block_range.end > source.len()
            || !source.is_char_boundary(block_range.start)
            || !source.is_char_boundary(block_range.end)
        {
            return;
        }
        let old_len = block_range.end - block_range.start;
        let new_len = new_text.len();
        source.replace_range(block_range.clone(), &new_text);
        main_editor.update(cx, |editor, cx| {
            editor.set_value(source.clone(), window, cx)
        });

        let was_dirty = self.tab(id).is_some_and(|tab| tab.dirty);
        let delta = new_len as isize - old_len as isize;
        if let Some(tab) = self.tab_mut(id) {
            if let Some(block) = tab.live_blocks.get_mut(block_index) {
                block.range = block_range.start..block_range.start + new_len;
                block.source = new_text;
            }
            for block in tab.live_blocks.iter_mut().skip(block_index + 1) {
                block.range.start = (block.range.start as isize + delta) as usize;
                block.range.end = (block.range.end as isize + delta) as usize;
            }
            tab.refresh_dirty(&source);
            tab.live_revision = tab.live_revision.wrapping_add(1);
            if was_dirty != tab.dirty {
                cx.emit(PreviewDocumentEvent::DirtyChanged);
            }
        }
        self.schedule_markdown(id, cx);
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn begin_live_block_edit(
        &mut self,
        id: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((editor, source, decorations)) = self.tab(id).and_then(|tab| {
            if tab.markdown_layout != MarkdownLayout::Live || tab.readonly() {
                return None;
            }
            let block = tab.live_blocks.get(index)?;
            let decorations = markdown_live_heading_decorations(
                markdown_live_inline_heading(&block.source, cx.theme().font_size.as_f32()),
                block.source.len(),
                cx.theme().foreground,
            );
            Some((tab.live_editor.clone()?, block.source.clone(), decorations))
        }) else {
            return;
        };
        let source_len = source.len();
        editor.update(cx, |editor, cx| {
            editor.set_value(source, window, cx);
            editor.set_selected_range(source_len..source_len, cx);
            editor.set_soft_wrap(true, window, cx);
            editor.set_line_number(false, window, cx);
        });
        if let Some(collection) = self.tab(id).and_then(|tab| tab.live_decorations.clone()) {
            collection.set(decorations, cx);
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.live_active_block = Some(index);
            tab.live_revision = tab.live_revision.wrapping_add(1);
        }
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn finish_live_block_edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let finished = self
            .tab_mut(id)
            .is_some_and(|tab| tab.live_active_block.take().is_some());
        if !finished {
            return;
        }
        self.refresh_live_blocks(id, cx);
        self.schedule_markdown(id, cx);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn save_tab(
        &mut self,
        id: u64,
        close_after: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if tab.loading || tab.saving || !tab.can_edit {
            return;
        }
        if tab.is_untitled() {
            if let Some(tab) = self.tab_mut(id) {
                tab.close_after_save = close_after;
                tab.error = None;
                tab.message = Some("请选择保存位置…".into());
            }
            cx.emit(PreviewDocumentEvent::SaveAsRequested);
            cx.notify();
            return;
        }
        if !tab.dirty {
            return;
        }
        let Some(document) = tab.document.clone() else {
            return;
        };
        let Some(editor) = tab.editor.clone() else {
            return;
        };
        let path = tab.path.clone();
        let text = editor.read(cx).value().to_string();
        let client = self.client.clone();
        if let Some(tab) = self.tab_mut(id) {
            tab.saving = true;
            tab.close_after_save = close_after;
            tab.error = None;
            tab.message = Some("正在通过 Core 保存…".into());
        }
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    client.save_document(
                        &path,
                        text,
                        document.content_sha256,
                        Some(document.line_ending),
                        Some(document.has_bom),
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_save(id, result, window, cx)
            });
        });
        if let Some(tab) = self.tab_mut(id) {
            tab._save_task = task;
        }
    }

    fn finish_save(
        &mut self,
        id: u64,
        result: Result<DocumentReadResult, PreviewClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.saving = false;
        let close_after = std::mem::take(&mut tab.close_after_save);
        let event = match result {
            Ok(document) => {
                tab.document = Some(document);
                let text = tab
                    .editor
                    .as_ref()
                    .map(|editor| editor.read(cx).value().to_string())
                    .unwrap_or_default();
                tab.refresh_dirty(&text);
                tab.message = Some(
                    if tab.dirty {
                        "已保存，但仍有新更改"
                    } else {
                        "已保存"
                    }
                    .into(),
                );
                tab.error = None;
                if close_after && !tab.dirty {
                    self.close_tab(id, window, cx);
                    return;
                }
                PreviewDocumentEvent::SaveFinished(Ok(()))
            }
            Err(error) => {
                let conflict = error.is_conflict();
                tab.message = Some(if conflict {
                    "文件已在 Kite 外被修改，保存已阻止。请重新加载。".into()
                } else {
                    error.message.clone().into()
                });
                if conflict {
                    PreviewDocumentEvent::SaveConflict(error.message.clone())
                } else {
                    PreviewDocumentEvent::SaveFinished(Err(error.message.clone()))
                }
            }
        };
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.emit(PreviewDocumentEvent::DirtyChanged);
        cx.emit(event);
        cx.notify();
    }

    fn save_active_as(
        &mut self,
        id: u64,
        target: PathBuf,
        overwrite_confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        if target.exists() && !overwrite_confirmed {
            cx.emit(PreviewDocumentEvent::SavedAs(Err(
                "目标文件已存在，需要确认覆盖".to_string(),
            )));
            return;
        }
        let Some(tab) = self.tab(id) else {
            return;
        };
        if tab.loading || tab.saving || !tab.can_edit {
            cx.emit(PreviewDocumentEvent::SavedAs(Err(
                "当前文档不可另存为".to_string()
            )));
            return;
        }
        let Some(editor) = tab.editor.clone() else {
            cx.emit(PreviewDocumentEvent::SavedAs(Err(
                "当前文档没有可保存的文本缓冲区".to_string(),
            )));
            return;
        };
        let text = editor.read(cx).value().to_string();
        if let Some(untitled) = tab.untitled_session.clone() {
            let client = self.client.clone();
            if let Some(tab) = self.tab_mut(id) {
                tab.saving = true;
                tab.error = None;
                tab.message = Some("正在通过 Core 另存为…".into());
            }
            cx.notify();
            let task = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        let saved = windows_capability_ui::save_document_as(
                            &untitled,
                            &text,
                            &target,
                            overwrite_confirmed,
                        )
                        .map_err(preview_capability_error)?;
                        let saved_path = saved
                            .descriptor
                            .path
                            .clone()
                            .unwrap_or_else(|| target.clone());
                        let _ = windows_capability_ui::close_document(&saved, false);
                        client.read_document(&saved_path)
                    })
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.finish_save_as(id, result, window, cx)
                });
            });
            if let Some(tab) = self.tab_mut(id) {
                tab._save_task = task;
            }
            return;
        }
        let Some(document) = tab.document.clone() else {
            cx.emit(PreviewDocumentEvent::SavedAs(Err(
                "当前文档缺少可校验的磁盘指纹，请重新加载后再保存".to_string(),
            )));
            return;
        };
        let source_path = tab.path.clone();
        let expected_source_sha256 = document.content_sha256.clone();
        let line_ending = Some(document.line_ending);
        let has_bom = Some(document.has_bom);
        let client = self.client.clone();
        if let Some(tab) = self.tab_mut(id) {
            tab.saving = true;
            tab.error = None;
            tab.message = Some("正在通过 Core 另存为…".into());
        }
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    client.save_document_as(
                        &source_path,
                        SaveDocumentAsRequest {
                            target,
                            text,
                            expected_source_sha256,
                            line_ending,
                            has_bom,
                            overwrite_confirmed,
                        },
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_save_as(id, result, window, cx)
            });
        });
        if let Some(tab) = self.tab_mut(id) {
            tab._save_task = task;
        }
    }

    fn finish_save_as(
        &mut self,
        id: u64,
        result: Result<DocumentReadResult, PreviewClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.saving = false;
        match result {
            Ok(document) => {
                tab.path = PathBuf::from(&document.path);
                tab.name = tab
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tab.path.display().to_string())
                    .into();
                tab.path_label = tab.path.display().to_string().into();
                if let Some(preview) = tab.preview.as_mut() {
                    preview.path = document.path.clone();
                    preview.display_name = tab.name.to_string();
                    preview.byte_len = document.byte_len;
                    preview.content_sha256 = Some(document.content_sha256.clone());
                    preview.modified_unix_ms = None;
                }
                tab.document = Some(document);
                tab.untitled_session = None;
                let text = tab
                    .editor
                    .as_ref()
                    .map(|editor| editor.read(cx).value().to_string())
                    .unwrap_or_default();
                tab.refresh_dirty(&text);
                tab.message = Some("已另存为".into());
                tab.error = None;
                let path = tab.path.clone();
                self.update_title(window);
                self.schedule_persist(window, cx);
                cx.emit(PreviewDocumentEvent::DirtyChanged);
                cx.emit(PreviewDocumentEvent::SavedAs(Ok(path)));
            }
            Err(error) => {
                tab.message = Some(error.message.clone().into());
                tab.error = Some(error.clone());
                cx.emit(PreviewDocumentEvent::SavedAs(Err(error.message)));
            }
        }
        cx.notify();
    }

    fn overwrite_active(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if tab.loading || tab.saving || !tab.can_edit {
            return;
        }
        let Some(document) = tab.document.clone() else {
            return;
        };
        let Some(editor) = tab.editor.clone() else {
            return;
        };
        let path = tab.path.clone();
        let text = editor.read(cx).value().to_string();
        let line_ending = Some(document.line_ending);
        let has_bom = Some(document.has_bom);
        let client = self.client.clone();
        if let Some(tab) = self.tab_mut(id) {
            tab.saving = true;
            tab.error = None;
            tab.message = Some("正在覆盖磁盘文件…".into());
        }
        cx.notify();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    client.overwrite_document(&path, text, line_ending, has_bom)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_save(id, result, window, cx)
            });
        });
        if let Some(tab) = self.tab_mut(id) {
            tab._save_task = task;
        }
    }
    fn save_all_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut requests = Vec::new();
        for tab in &mut self.tabs {
            if !tab.dirty {
                continue;
            }
            let (Some(document), Some(editor)) = (tab.document.clone(), tab.editor.clone()) else {
                self.notice = Some(format!("{} 不是可保存的文本标签。", tab.name).into());
                return;
            };
            tab.saving = true;
            tab.error = None;
            tab.message = Some("正在通过 Core 保存…".into());
            requests.push((
                tab.id,
                tab.path.clone(),
                editor.read(cx).value().to_string(),
                document.content_sha256,
                Some(document.line_ending),
                Some(document.has_bom),
            ));
        }
        if requests.is_empty() {
            self.allow_close = true;
            clear_registration();
            window.remove_window();
            return;
        }
        let client = self.client.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_spawn(async move {
                    requests
                        .into_iter()
                        .map(|(id, path, text, hash, line_ending, has_bom)| {
                            (
                                id,
                                client.save_document(&path, text, hash, line_ending, has_bom),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_save_all_and_close(results, window, cx)
            });
        })
        .detach();
    }

    fn finish_save_all_and_close(
        &mut self,
        results: Vec<(u64, Result<DocumentReadResult, PreviewClientError>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut failed = false;
        for (id, result) in results {
            let Some(tab) = self.tab_mut(id) else {
                continue;
            };
            tab.saving = false;
            match result {
                Ok(document) => {
                    tab.document = Some(document);
                    let text = tab
                        .editor
                        .as_ref()
                        .map(|editor| editor.read(cx).value().to_string())
                        .unwrap_or_default();
                    tab.refresh_dirty(&text);
                    tab.message = Some("已保存".into());
                    tab.error = None;
                }
                Err(error) => {
                    failed = true;
                    tab.message = Some(error.message.clone().into());
                    tab.error = Some(error);
                }
            }
        }
        if failed || self.tabs.iter().any(|tab| tab.dirty) {
            self.notice = Some("部分标签未能保存，窗口保持打开。".into());
            cx.notify();
            return;
        }
        self.allow_close = true;
        clear_registration();
        window.remove_window();
    }

    fn close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(id) else {
            return;
        };
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active_id = None;
            if self.standalone {
                self.allow_close = true;
                clear_registration();
                clear_preview_window_state();
                window.remove_window();
            }
            cx.notify();
            return;
        }
        let next = index.min(self.tabs.len() - 1);
        self.active_id = Some(self.tabs[next].id);
        self.ensure_loaded(self.tabs[next].id, cx);
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn request_close(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if !tab.dirty {
            self.close_tab(id, window, cx);
            return;
        }
        let name = tab.name.clone();
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |_dialog, _, cx| {
            let discard = weak.clone();
            let save = weak.clone();
            let description = format!("\"{name}\" 有未保存的更改。");
            Dialog::new(cx)
                .title("保存更改？")
                .content(move |content, _, _| content.child(description.clone()))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("preview-cancel-close")
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("preview-discard-close")
                                .danger()
                                .label("放弃")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    if let Some(entity) = discard.upgrade() {
                                        entity
                                            .update(cx, |this, cx| this.close_tab(id, window, cx));
                                    }
                                }),
                        )
                        .child(
                            Button::new("preview-save-close")
                                .primary()
                                .label("保存")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    if let Some(entity) = save.upgrade() {
                                        entity.update(cx, |this, cx| {
                                            this.save_tab(id, true, window, cx)
                                        });
                                    }
                                }),
                        ),
                )
        });
    }

    fn reload(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if !tab.dirty {
            self.start_load(id, cx);
            return;
        }
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |_dialog, _, cx| {
            let confirm = weak.clone();
            Dialog::new(cx)
                .title("重新加载文件？")
                .content(|content, _, _| content.child("本地未保存更改会被放弃。"))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("preview-cancel-reload")
                                .label("取消")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("preview-confirm-reload")
                                .danger()
                                .label("重新加载")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    if let Some(entity) = confirm.upgrade() {
                                        entity.update(cx, |this, cx| this.start_load(id, cx));
                                    }
                                }),
                        ),
                )
        });
    }

    fn toggle_edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if !tab.can_edit {
            return;
        }
        tab.editing = !tab.editing;
        tab.editing_explicit = true;
        if tab.editing && tab.is_markdown() && tab.markdown_layout == MarkdownLayout::Preview {
            tab.markdown_layout = MarkdownLayout::Live;
            tab.live_active_block = None;
        }
        if !tab.editing {
            tab.live_active_block = None;
            tab.live_revision = tab.live_revision.wrapping_add(1);
        }
        if tab.editing {
            self.focus_editor(id, window, cx);
        }
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn toggle_wrap(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.word_wrap = !tab.word_wrap;
        let wrap = tab.word_wrap;
        for editor in [tab.editor.as_ref(), tab.live_editor.as_ref()]
            .into_iter()
            .flatten()
        {
            editor.update(cx, |editor, cx| editor.set_soft_wrap(wrap, window, cx));
        }
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn toggle_lines(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.line_numbers = !tab.line_numbers;
        let lines = tab.line_numbers;
        if let Some(editor) = tab.editor.as_ref() {
            editor.update(cx, |editor, cx| editor.set_line_number(lines, window, cx));
        }
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn toggle_whitespace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.show_whitespace = !tab.show_whitespace;
        let show = tab.show_whitespace;
        for editor in [tab.editor.as_ref(), tab.live_editor.as_ref()]
            .into_iter()
            .flatten()
        {
            editor.update(cx, |editor, cx| {
                editor.set_show_whitespaces(show, window, cx)
            });
        }
        cx.notify();
    }

    fn set_layout(
        &mut self,
        id: u64,
        layout: MarkdownLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(decorations) = self.tab(id).and_then(|tab| tab.live_decorations.clone()) {
            decorations.clear(cx);
        }
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if !tab.is_markdown() || tab.markdown_layout == layout {
            return;
        }
        tab.markdown_layout = layout;
        tab.live_active_block = None;
        tab.live_revision = tab.live_revision.wrapping_add(1);
        if layout == MarkdownLayout::Source && tab.can_edit {
            tab.editing = true;
        } else if layout == MarkdownLayout::Preview {
            tab.editing = false;
        } else if layout == MarkdownLayout::Live && tab.can_edit {
            tab.editing = true;
        }
        if layout == MarkdownLayout::Live {
            self.refresh_live_blocks(id, cx);
        }
        self.update_markdown(id, cx);
        if layout == MarkdownLayout::Source {
            self.focus_editor(id, window, cx);
        }
        self.update_title(window);
        self.schedule_persist(window, cx);
        cx.notify();
    }

    fn focus_editor(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.tab(id).and_then(|tab| {
            if tab.markdown_layout == MarkdownLayout::Live && tab.live_active_block.is_some() {
                tab.live_editor.clone()
            } else {
                tab.editor.clone()
            }
        }) {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    fn search(&self, id: u64, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.tab(id).and_then(|tab| {
            if tab.markdown_layout == MarkdownLayout::Live && tab.live_active_block.is_some() {
                tab.live_editor.clone()
            } else {
                tab.editor.clone()
            }
        }) {
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                editor.open_search(replace, cx);
            });
        }
    }

    fn undo(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_editor(id, window, cx);
        window.dispatch_action(Box::new(Undo), cx);
    }

    fn redo(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_editor(id, window, cx);
        window.dispatch_action(Box::new(Redo), cx);
    }

    fn fit_image(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.image_view.fit();
            cx.notify();
        }
    }

    fn actual_image(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.image_view.actual();
            cx.notify();
        }
    }

    fn zoom_image(&mut self, id: u64, factor: f32, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.image_view.zoom_by(factor);
            cx.notify();
        }
    }

    fn toggle_background(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.transparent_background = !tab.transparent_background;
            cx.notify();
        }
    }

    fn image_mouse_down(&mut self, id: u64, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.image_view.panning = true;
            tab.image_view.pointer_x = Some(event.position.x.as_f32());
            tab.image_view.pointer_y = Some(event.position.y.as_f32());
            cx.notify();
        }
    }

    fn image_mouse_move(&mut self, id: u64, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id)
            && tab.image_view.panning
        {
            if let (Some(x), Some(y)) = (tab.image_view.pointer_x, tab.image_view.pointer_y) {
                tab.image_view.pan_x += event.position.x.as_f32() - x;
                tab.image_view.pan_y += event.position.y.as_f32() - y;
            }
            tab.image_view.pointer_x = Some(event.position.x.as_f32());
            tab.image_view.pointer_y = Some(event.position.y.as_f32());
            cx.notify();
        }
    }

    fn image_mouse_up(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.image_view.panning = false;
            tab.image_view.pointer_x = None;
            tab.image_view.pointer_y = None;
            cx.notify();
        }
    }

    fn image_scroll(
        &mut self,
        id: u64,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height());
        if event.modifiers.secondary() {
            self.zoom_image(id, if delta.y.as_f32() > 0.0 { 1.1 } else { 0.9 }, cx);
        } else if let Some(tab) = self.tab_mut(id) {
            tab.image_view.fit = false;
            tab.image_view.pan_x -= delta.x.as_f32();
            tab.image_view.pan_y -= delta.y.as_f32();
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn copy_path(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab(id) {
            cx.write_to_clipboard(ClipboardItem::new_string(
                tab.path.to_string_lossy().into_owned(),
            ));
            self.notice = Some("已复制文件路径".into());
            cx.notify();
        }
    }

    fn copy_image(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let Some(format) = image_format_for_path(&tab.path) else {
            self.notice = Some("此格式暂不支持复制图片内容，可复制路径。".into());
            cx.notify();
            return;
        };
        let path = tab.path.clone();
        self.notice = Some("正在复制图片…".into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { std::fs::read(&path) })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(bytes) => {
                        let image = Image::from_bytes(format, bytes);
                        cx.write_to_clipboard(ClipboardItem::new_image(&image));
                        this.notice = Some("已复制图片".into());
                    }
                    Err(error) => this.notice = Some(format!("无法复制图片：{error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal(&self, id: u64, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab(id) {
            cx.reveal_path(&tab.path);
        }
    }

    fn update_title(&self, window: &mut Window) {
        if !self.standalone {
            return;
        }
        if let Some(tab) = self.active_tab() {
            let dirty = if tab.dirty { "● " } else { "" };
            window.set_window_title(&format!("{dirty}{} — Kite Preview", tab.name));
        } else {
            window.set_window_title("Kite Preview");
        }
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.active_tab().is_some_and(|tab| tab.dirty)
    }

    pub(crate) fn close_document_session(&mut self, discard_dirty: bool) -> Result<(), String> {
        let dirty_count = self.tabs.iter().filter(|tab| tab.dirty).count();
        if dirty_count > 0 && !discard_dirty {
            return Err(format!(
                "{dirty_count} document tab(s) have unsaved changes"
            ));
        }
        for session in self
            .tabs
            .iter()
            .filter_map(|tab| tab.untitled_session.as_ref())
        {
            windows_capability_ui::close_document(session, discard_dirty)
                .map_err(|error| error.to_string())?;
        }
        self.tabs.clear();
        self.active_id = None;
        self.notice = None;
        if self.standalone {
            clear_preview_window_state();
        }
        Ok(())
    }

    pub(crate) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_id {
            self.save_tab(id, false, window, cx);
        }
    }

    pub(crate) fn save_as(
        &mut self,
        path: PathBuf,
        overwrite_confirmed: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active_id else {
            cx.emit(PreviewDocumentEvent::SavedAs(Err(
                "当前没有可保存的文档".to_string()
            )));
            return;
        };
        self.save_active_as(id, path, overwrite_confirmed, cx);
    }

    pub(crate) fn overwrite_current(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_id else {
            return;
        };
        self.overwrite_active(id, cx);
    }

    pub(crate) fn reload_from_disk(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active_id {
            self.start_load(id, cx);
        }
    }

    pub(crate) fn focus_embedded(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_id {
            self.focus_editor(id, window, cx);
        }
    }
    fn snapshot(&self, window: &Window) -> Option<PreviewWindowSessionDto> {
        let tabs = self
            .tabs
            .iter()
            .filter(|tab| !tab.is_untitled())
            .collect::<Vec<_>>();
        if tabs.is_empty() {
            return None;
        }
        let bounds = window.window_bounds();
        let maximized = matches!(bounds, WindowBounds::Maximized(_));
        let bounds = bounds.get_bounds();
        let active_tab = tabs
            .iter()
            .position(|tab| Some(tab.id) == self.active_id)
            .unwrap_or(0) as u32;
        Some(PreviewWindowSessionDto {
            bounds: PreviewWindowBoundsDto {
                x: bounds.origin.x.as_f32().round() as i32,
                y: bounds.origin.y.as_f32().round() as i32,
                width: bounds.size.width.as_f32().round().max(640.0) as u32,
                height: bounds.size.height.as_f32().round().max(480.0) as u32,
                maximized,
            },
            active_tab,
            tabs: tabs.into_iter().map(PreviewTab::session_dto).collect(),
        })
    }

    fn schedule_persist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.standalone {
            return;
        }
        self._persist_task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PERSIST_DELAY).await;
            let state = this
                .update_in(cx, |this, window, _| this.snapshot(window))
                .ok()
                .flatten();
            if let Some(state) = state {
                cx.background_spawn(async move {
                    let _ = save_preview_window_state(&state);
                })
                .await;
            }
        });
    }

    fn persist_now(&self, window: &Window) {
        if self.standalone
            && let Some(state) = self.snapshot(window)
        {
            let _ = save_preview_window_state(&state);
        }
    }

    fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, app| {
            let Some(entity) = weak.upgrade() else {
                return true;
            };
            let (allow_close, dirty_count) = entity.read_with(app, |this, _| {
                (
                    this.allow_close,
                    this.tabs.iter().filter(|tab| tab.dirty).count(),
                )
            });
            if allow_close || dirty_count == 0 {
                entity.update(app, |this, _| this.persist_now(window));
                return true;
            }
            if window.has_active_dialog(app) {
                return false;
            }
            let dialog_entity = entity.downgrade();
            window.open_dialog(app, move |_dialog, _, cx| {
                let discard = dialog_entity.clone();
                let save_all = dialog_entity.clone();
                Dialog::new(cx)
                    .title("有未保存的更改")
                    .content(move |content, _, _| {
                        content.child(format!("{dirty_count} 个标签尚未保存。"))
                    })
                    .footer(
                        DialogFooter::new()
                            .child(
                                Button::new("preview-window-cancel")
                                    .label("取消")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("preview-window-discard")
                                    .danger()
                                    .label("放弃并关闭")
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        if let Some(entity) = discard.upgrade() {
                                            entity.update(cx, |this, _| {
                                                this.allow_close = true;
                                                clear_registration();
                                            });
                                            window.remove_window();
                                        }
                                    }),
                            )
                            .child(
                                Button::new("preview-window-save-all")
                                    .primary()
                                    .label("保存全部并关闭")
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        if let Some(entity) = save_all.upgrade() {
                                            entity.update(cx, |this, cx| {
                                                this.save_all_and_close(window, cx)
                                            });
                                        }
                                    }),
                            ),
                    )
            });
            false
        });
    }
    fn render_tab_bar(&self, cx: &Context<Self>) -> AnyElement {
        if !self.standalone {
            return div().into_any_element();
        }
        let mut tabs = h_flex().h_full().items_center().gap_1();
        for tab in &self.tabs {
            let id = tab.id;
            let active = self.active_id == Some(id);
            let dirty = tab.dirty;
            tabs = tabs.child(
                h_flex()
                    .id(format!("preview-tab-{id}"))
                    .h(px(30.))
                    .max_w(px(240.))
                    .min_w(px(100.))
                    .px_2()
                    .gap_1()
                    .items_center()
                    .rounded_md()
                    .when(active, |this| this.bg(cx.theme().muted))
                    .hover(|this| this.bg(cx.theme().muted.opacity(0.65)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.activate(id, window, cx)
                    }))
                    .child(Icon::new(icon_for_kind(tab.kind())).size_3p5())
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_xs()
                            .child(tab.name.clone()),
                    )
                    .when(dirty, |this| {
                        this.child(div().size(px(6.)).rounded_full().bg(cx.theme().primary))
                    })
                    .child(
                        Button::new(format!("preview-tab-close-{id}"))
                            .ghost()
                            .compact()
                            .icon(IconName::X)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.request_close(id, window, cx);
                            })),
                    ),
            );
        }
        h_flex()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .px_2()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().min_w_0().overflow_x_scrollbar().child(tabs))
            .into_any_element()
    }

    fn render_toolbar(&self, id: u64, cx: &Context<Self>) -> AnyElement {
        let Some(tab) = self.tab(id) else {
            return div().into_any_element();
        };
        let mut bar = h_flex()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border);
        if tab.is_text() {
            bar = bar
                .child(
                    Button::new(format!("preview-save-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Save)
                        .label("保存")
                        .disabled(tab.saving || !tab.can_edit || (!tab.dirty && !tab.is_untitled()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.save_tab(id, false, window, cx)
                        })),
                )
                .when(!self.standalone, |bar| {
                    bar.child(
                        Button::new(format!("preview-save-as-{id}"))
                            .ghost()
                            .compact()
                            .icon(IconName::Save)
                            .label("另存为")
                            .disabled(tab.saving || tab.loading || !tab.can_edit)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                cx.emit(PreviewDocumentEvent::SaveAsRequested);
                            })),
                    )
                })
                .child(
                    Button::new(format!("preview-undo-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Undo)
                        .disabled(!tab.can_edit)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.undo(id, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-redo-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Redo)
                        .disabled(!tab.can_edit)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.redo(id, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-find-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Search)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.search(id, false, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-replace-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Replace)
                        .disabled(!tab.can_edit)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.search(id, true, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-wrap-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::TextWrap)
                        .selected(tab.word_wrap)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.toggle_wrap(id, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-lines-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::ListOrdered)
                        .selected(tab.line_numbers)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.toggle_lines(id, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-whitespace-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Pilcrow)
                        .selected(tab.show_whitespace)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.toggle_whitespace(id, window, cx)
                        })),
                );
        }
        if tab.is_text() && !tab.is_markdown() {
            bar = bar.child(
                Button::new(format!("preview-edit-{id}"))
                    .ghost()
                    .compact()
                    .icon(if tab.editing {
                        IconName::Eye
                    } else {
                        IconName::Pencil
                    })
                    .label(if tab.editing { "只读" } else { "编辑" })
                    .disabled(!tab.can_edit)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.toggle_edit(id, window, cx)
                    })),
            );
        }
        if tab.is_markdown() {
            bar = bar
                .child(
                    Button::new(format!("preview-md-live-{id}"))
                        .ghost()
                        .compact()
                        .label("实时")
                        .selected(tab.markdown_layout == MarkdownLayout::Live)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.set_layout(id, MarkdownLayout::Live, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-md-source-{id}"))
                        .ghost()
                        .compact()
                        .label("源码")
                        .selected(tab.markdown_layout == MarkdownLayout::Source)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.set_layout(id, MarkdownLayout::Source, window, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-md-preview-{id}"))
                        .ghost()
                        .compact()
                        .label("预览")
                        .selected(tab.markdown_layout == MarkdownLayout::Preview)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.set_layout(id, MarkdownLayout::Preview, window, cx)
                        })),
                );
            if tab.markdown_layout == MarkdownLayout::Live && tab.live_active_block.is_some() {
                bar = bar.child(
                    Button::new(format!("preview-md-live-done-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Check)
                        .label("完成编辑")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.finish_live_block_edit(id, window, cx)
                        })),
                );
            }
        }
        if tab.kind() == PreviewKind::Image {
            bar = bar
                .child(
                    Button::new(format!("preview-fit-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Maximize2)
                        .label("适配")
                        .selected(tab.image_view.fit)
                        .on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.fit_image(id, cx)),
                        ),
                )
                .child(
                    Button::new(format!("preview-actual-{id}"))
                        .ghost()
                        .compact()
                        .label("100%")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.actual_image(id, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-zoom-out-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::ZoomOut)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.zoom_image(id, 0.9, cx)
                        })),
                )
                .child(
                    div()
                        .min_w(px(50.))
                        .text_xs()
                        .text_center()
                        .child(format!("{}%", tab.image_view.percent())),
                )
                .child(
                    Button::new(format!("preview-zoom-in-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::ZoomIn)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.zoom_image(id, 1.1, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-bg-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Grid2x2)
                        .label("透明背景")
                        .selected(tab.transparent_background)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.toggle_background(id, cx)
                        })),
                )
                .child(
                    Button::new(format!("preview-copy-image-{id}"))
                        .ghost()
                        .compact()
                        .icon(IconName::Copy)
                        .label("复制图片")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.copy_image(id, window, cx)
                        })),
                );
        }
        bar.child(
            Button::new(format!("preview-copy-path-{id}"))
                .ghost()
                .compact()
                .icon(IconName::Link)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.copy_path(id, cx))),
        )
        .child(
            Button::new(format!("preview-reveal-{id}"))
                .ghost()
                .compact()
                .icon(IconName::FolderOpen)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.reveal(id, cx))),
        )
        .child(
            div()
                .ml_auto()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(metadata_label(tab)),
        )
        .into_any_element()
    }
    fn render_editor(&self, tab: &PreviewTab, cx: &App) -> AnyElement {
        let Some(editor) = tab.editor.as_ref() else {
            return centered("正在准备编辑器…", cx);
        };
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .child(
                Editor::new(editor)
                    .appearance(false)
                    .bordered(false)
                    .readonly(tab.readonly())
                    .h_full()
                    .w_full()
                    .aria_label(format!("{} 编辑器", tab.name)),
            )
            .into_any_element()
    }

    fn render_markdown_preview(&self, tab: &PreviewTab, cx: &App) -> AnyElement {
        let Some(view) = tab.markdown_view.as_ref() else {
            return centered("正在准备 Markdown 预览…", cx);
        };
        let scroll = ScrollHandle::new();
        let scroll_for_layout = scroll.clone();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .child(
                div()
                    .id(SharedString::from(format!("preview-md-scroll-{}", tab.id)))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll_for_layout)
                    .px_8()
                    .py_6()
                    .child(
                        div().w_full().max_w(px(920.)).mx_auto().child(
                            gpui_kit::base::TextView::new(view)
                                .w_full()
                                .text_sm()
                                .selectable(true)
                                .scrollable(false)
                                .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
                                .on_link_click(|url, _, _, cx| {
                                    if url.starts_with("https://") || url.starts_with("http://") {
                                        cx.open_url(url);
                                    }
                                }),
                        ),
                    ),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&scroll)
                        .id(SharedString::from(format!(
                            "preview-md-scrollbar-{}",
                            tab.id
                        )))
                        .mode(ScrollbarMode::Always)
                        .styles(|styles| {
                            let track = cx.theme().muted.opacity(0.55);
                            let thumb = cx.theme().muted_foreground.opacity(0.75);
                            let hover = cx.theme().muted_foreground.opacity(0.95);
                            styles
                                .track(|style| style.bg(track).width(px(10.)))
                                .thumb(|style| {
                                    style.bg(thumb).width(px(6.)).inset(px(2.)).radius(px(99.))
                                })
                                .thumb_hover(|style| style.bg(hover))
                        })
                        .viewport_from_layout(),
                ),
            )
            .into_any_element()
    }

    fn render_live_markdown(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        let id = tab.id;
        let scroll = ScrollHandle::new();
        let scroll_for_layout = scroll.clone();
        let hover_surface = cx.theme().muted.opacity(0.24);
        let blocks = tab
            .live_blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                if tab.live_active_block == Some(index)
                    && let Some(editor) = tab.live_editor.as_ref()
                {
                    let source = block.source.clone();
                    let heading =
                        markdown_live_inline_heading(&source, cx.theme().font_size.as_f32());
                    let live_preview =
                        (!source.trim().is_empty() && heading.is_none()).then(|| {
                            render_live_markdown_preview(
                                id,
                                index,
                                tab.live_revision,
                                source.clone(),
                            )
                        });
                    let mut editor_element = Editor::new(editor)
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .aria_label(format!("{} Markdown 块编辑器", tab.name));
                    if let Some(heading) = heading {
                        let (scale, line_height) = markdown_heading_metrics(heading.level);
                        let font_size = cx.theme().font_size * 0.875 * scale;
                        let prefix_em = heading.level as f32 * 0.56
                            + (heading.prefix_len - heading.level) as f32 * 0.28;
                        let editor_inset = px(12.0 + font_size.as_f32() * prefix_em);
                        let line_pixels = font_size * line_height;
                        editor_element = editor_element
                            .font_family(cx.theme().font_family.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(font_size)
                            .line_height(relative(line_height))
                            .h(px(line_pixels.as_f32() + 16.0))
                            .ml(-editor_inset)
                            .mt(px(-8.0))
                            .mb(px(-8.0));
                    } else {
                        let font_size = cx.theme().mono_font_size.as_f32();
                        let rows = markdown_visual_rows(&source, font_size, 0.6).clamp(2, 24);
                        let line_pixels = font_size * 1.5;
                        editor_element = editor_element.h(px(rows as f32 * line_pixels + 16.0));
                    }
                    let container = v_flex()
                        .id(SharedString::from(format!(
                            "preview-md-live-editor-{id}-{index}"
                        )))
                        .w_full()
                        .px_2()
                        .py_1();
                    if heading.is_some() {
                        return container
                            .child(div().w_full().child(editor_element))
                            .into_any_element();
                    }
                    return container
                        .gap_2()
                        .when_some(live_preview, |this, preview| {
                            this.child(div().w_full().child(preview))
                        })
                        .child(
                            div()
                                .w_full()
                                .pl_3()
                                .border_l_2()
                                .border_color(cx.theme().primary.opacity(0.38))
                                .child(editor_element),
                        )
                        .into_any_element();
                }

                let source = block.source.clone();
                let preview = if source.trim().is_empty() {
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("点击开始编辑 Markdown…")
                        .into_any_element()
                } else {
                    render_live_markdown_preview(id, index, tab.live_revision, source)
                };
                let mut element = div()
                    .id(SharedString::from(format!(
                        "preview-md-live-block-wrap-{id}-{index}"
                    )))
                    .w_full()
                    .rounded(px(8.))
                    .px_2()
                    .py_1()
                    .child(preview);
                if !tab.readonly() {
                    element = element
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover_surface))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.begin_live_block_edit(id, index, window, cx)
                        }));
                }
                element.into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .child(
                div()
                    .id(SharedString::from(format!("preview-md-live-scroll-{id}")))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll_for_layout)
                    .px_6()
                    .py_5()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(920.))
                            .mx_auto()
                            .gap_2()
                            .children(blocks),
                    ),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&scroll)
                        .id(SharedString::from(format!(
                            "preview-md-live-scrollbar-{id}"
                        )))
                        .mode(ScrollbarMode::Always)
                        .styles(|styles| {
                            let track = cx.theme().muted.opacity(0.55);
                            let thumb = cx.theme().muted_foreground.opacity(0.75);
                            let hover = cx.theme().muted_foreground.opacity(0.95);
                            styles
                                .track(|style| style.bg(track).width(px(10.)))
                                .thumb(|style| {
                                    style.bg(thumb).width(px(6.)).inset(px(2.)).radius(px(99.))
                                })
                                .thumb_hover(|style| style.bg(hover))
                        })
                        .viewport_from_layout(),
                ),
            )
            .into_any_element()
    }

    fn render_markdown(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        match tab.markdown_layout {
            MarkdownLayout::Live => self.render_live_markdown(tab, cx),
            MarkdownLayout::Source => self.render_editor(tab, cx),
            MarkdownLayout::Preview => self.render_markdown_preview(tab, cx),
        }
    }

    fn render_image(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        let Some(image) = tab.image.clone() else {
            return centered(tab.message.as_deref().unwrap_or("无法载入图片。"), cx);
        };
        let id = tab.id;
        let width = tab
            .preview
            .as_ref()
            .and_then(|preview| preview.image_width)
            .unwrap_or(tab.image_size.0) as f32;
        let height = tab
            .preview
            .as_ref()
            .and_then(|preview| preview.image_height)
            .unwrap_or(tab.image_size.1) as f32;
        let fit = tab.image_view.fit;
        let zoom = tab.image_view.zoom;
        let pan_x = tab.image_view.pan_x;
        let pan_y = tab.image_view.pan_y;
        let transparent = tab.transparent_background;
        let checker = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let base = cx.theme().muted.opacity(0.28);
                let alternate = cx.theme().background.opacity(0.58);
                window.paint_quad(fill(bounds, base));
                let tile = px(12.);
                let columns = (bounds.size.width.as_f32() / 12.0).ceil() as usize;
                let rows = (bounds.size.height.as_f32() / 12.0).ceil() as usize;
                for row in 0..rows {
                    for column in (row % 2..columns).step_by(2) {
                        let origin = point(
                            bounds.origin.x + tile * column as f32,
                            bounds.origin.y + tile * row as f32,
                        );
                        window.paint_quad(fill(Bounds::new(origin, size(tile, tile)), alternate));
                    }
                }
            },
        );
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .bg(cx.theme().muted.opacity(0.18))
            .when(transparent, |this| {
                this.child(div().absolute().inset_0().child(checker))
            })
            .child(
                h_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.image_mouse_down(id, event, cx)
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                            this.image_mouse_up(id, cx)
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        this.image_mouse_move(id, event, cx)
                    }))
                    .on_scroll_wheel(cx.listener(
                        move |this, event: &ScrollWheelEvent, window, cx| {
                            this.image_scroll(id, event, window, cx)
                        },
                    ))
                    .child(if fit {
                        img(image)
                            .id(SharedString::from(format!("preview-image-{id}")))
                            .max_w_full()
                            .max_h_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else {
                        img(image)
                            .id(SharedString::from(format!("preview-image-{id}")))
                            .w(px((width * zoom).max(1.0)))
                            .h(px((height * zoom).max(1.0)))
                            .object_fit(ObjectFit::Fill)
                            .relative()
                            .left(px(pan_x))
                            .top(px(pan_y))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    fn render_error(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        let id = tab.id;
        let message = tab.error.as_ref().map_or_else(
            || tab.message.as_deref().unwrap_or("无法载入预览。"),
            |error| error.message.as_str(),
        );
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_8()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(40.))
                    .text_color(cx.theme().danger),
            )
            .child(
                div()
                    .max_w(px(680.))
                    .text_sm()
                    .text_center()
                    .child(message.to_string()),
            )
            .child(
                Button::new(format!("preview-retry-{id}"))
                    .label("重新加载")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.reload(id, window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_body(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        if tab.loading {
            return centered("正在通过 Core 载入…", cx);
        }
        if tab.error.is_some() {
            return self.render_error(tab, cx);
        }
        match tab.kind() {
            PreviewKind::Image => self.render_image(tab, cx),
            PreviewKind::Markdown => self.render_markdown(tab, cx),
            PreviewKind::Text | PreviewKind::Code => self.render_editor(tab, cx),
            PreviewKind::Unsupported => v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    Icon::new(IconName::File)
                        .size(px(56.))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            tab.preview
                                .as_ref()
                                .and_then(|preview| preview.read_only_reason.clone())
                                .unwrap_or_else(|| "此格式暂不支持内置预览".to_string()),
                        ),
                )
                .into_any_element(),
        }
    }

    fn render_status(&self, tab: &PreviewTab, cx: &App) -> AnyElement {
        let lines = tab.editor.as_ref().map_or(1, |editor| {
            editor
                .read(cx)
                .text()
                .chars()
                .filter(|character| *character == '\n')
                .count()
                + 1
        });
        let mut status = h_flex()
            .h(px(28.))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(if tab.dirty {
                "● 未保存"
            } else if tab.is_untitled() {
                "新文档"
            } else if tab.can_edit {
                "已保存"
            } else {
                "只读"
            })
            .child(
                div()
                    .min_w_0()
                    .max_w(px(420.))
                    .truncate()
                    .child(tab.path_label.clone()),
            );
        if tab.is_text() {
            status = status
                .child(format!("{lines} 行"))
                .child(metadata_label(tab));
        } else if tab.kind() == PreviewKind::Image {
            status = status.child(format!(
                "{} × {} px · {}%",
                tab.preview
                    .as_ref()
                    .and_then(|preview| preview.image_width)
                    .unwrap_or(0),
                tab.preview
                    .as_ref()
                    .and_then(|preview| preview.image_height)
                    .unwrap_or(0),
                tab.image_view.percent()
            ));
        }
        status
            .when(tab.saving, |this| this.child("正在写入磁盘…"))
            .when_some(tab.message.clone(), |this, message| {
                this.child(div().ml_auto().truncate().child(message))
            })
            .when_some(self.notice.clone(), |this, message| {
                this.child(div().ml_auto().truncate().child(message))
            })
            .into_any_element()
    }
}

impl EventEmitter<PreviewDocumentEvent> for PreviewWindow {}

impl Render for PreviewWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_bar = self.render_tab_bar(cx);
        let Some(id) = self.active_id else {
            return v_flex()
                .size_full()
                .bg(cx.theme().background)
                .child(tab_bar)
                .child(centered("没有打开的预览标签。", cx));
        };
        let Some(tab) = self.tab(id) else {
            return v_flex()
                .size_full()
                .bg(cx.theme().background)
                .child(tab_bar);
        };
        let toolbar = self.render_toolbar(id, cx);
        let body = self.render_body(tab, cx);
        let status = self.render_status(tab, cx);
        v_flex()
            .key_context("KiteEditor")
            .on_action(cx.listener(|this, _: &SaveEditor, window, cx| {
                if let Some(id) = this.active_id {
                    this.save_tab(id, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if this.standalone {
                    if let Some(id) = this.active_id {
                        this.request_close(id, window, cx);
                    }
                } else {
                    cx.emit(PreviewDocumentEvent::CloseRequested);
                }
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(tab_bar)
            .child(toolbar)
            .child(body)
            .child(status)
    }
}
pub(crate) fn open_preview_window(
    entry: FileEntry,
    cx: &mut Context<KiteApp>,
) -> Result<(), String> {
    let existing = PREVIEW_WINDOW.with(|registration| registration.borrow().clone());
    if let Some(existing) = existing
        && let Some(entity) = existing.entity.upgrade()
    {
        let weak = entity.downgrade();
        cx.update_window(existing.window, move |_, window, app| {
            if let Some(entity) = weak.upgrade() {
                entity.update(app, |this, cx| this.open_or_activate(entry, window, cx));
                window.activate_window();
            }
        })
        .map_err(|error| format!("无法聚焦预览窗口：{error}"))?;
        return Ok(());
    }
    let saved = load_preview_window_state();
    let bounds = saved
        .as_ref()
        .map(window_bounds)
        .unwrap_or_else(|| WindowBounds::centered(size(px(1_080.), px(800.)), cx));
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Kite Preview".into()),
            ..Default::default()
        }),
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(640.), px(480.))),
        ..Default::default()
    };
    let (window, entity) = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| PreviewWindow::new_with_session(entry, saved, true, window, cx))
    })
    .map_err(|error| format!("无法打开预览窗口：{error}"))?;
    PREVIEW_WINDOW.with(|registration| {
        *registration.borrow_mut() = Some(WindowRegistration {
            entity: entity.downgrade(),
            window,
        });
    });
    Ok(())
}

pub(crate) fn should_open_in_preview_window(entry: &FileEntry) -> bool {
    !entry.is_dir()
        && !text_editor::is_packaged_document_path(&entry.path)
        && !text_editor::is_mind_map_path(&entry.path)
        && (crate::app::is_image_preview_entry(entry)
            || crate::app::is_text_preview_entry(entry)
            || crate::app::is_editor_preview_entry(entry))
}

fn clear_registration() {
    PREVIEW_WINDOW.with(|registration| *registration.borrow_mut() = None);
}

fn window_bounds(state: &PreviewWindowSessionDto) -> WindowBounds {
    let bounds = Bounds {
        origin: point(px(state.bounds.x as f32), px(state.bounds.y as f32)),
        size: size(
            px(state.bounds.width as f32),
            px(state.bounds.height as f32),
        ),
    };
    if state.bounds.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = left.to_string_lossy();
    let right = right.to_string_lossy();
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

fn icon_for_kind(kind: PreviewKind) -> IconName {
    match kind {
        PreviewKind::Image => IconName::FileImage,
        PreviewKind::Code => IconName::FileCode,
        PreviewKind::Markdown | PreviewKind::Text => IconName::FileText,
        PreviewKind::Unsupported => IconName::File,
    }
}

fn metadata_label(tab: &PreviewTab) -> SharedString {
    let Some(document) = tab.document.as_ref() else {
        return "Core preview".into();
    };
    let line_ending = if document.line_ending.eq_ignore_ascii_case("crlf") {
        "CRLF"
    } else {
        "LF"
    };
    format!(
        "{} · UTF-8{} · {line_ending}",
        display_language(&document.language),
        if document.has_bom { " · BOM" } else { "" }
    )
    .into()
}

fn display_language(language: &str) -> &'static str {
    match language {
        "rust" => "Rust",
        "javascript" => "JavaScript",
        "typescript" => "TypeScript",
        "tsx" => "TSX",
        "python" => "Python",
        "json" => "JSON",
        "toml" => "TOML",
        "yaml" => "YAML",
        "markdown" => "Markdown",
        "html" => "HTML",
        "css" => "CSS",
        "c" => "C",
        "cpp" => "C++",
        "csharp" => "C#",
        "java" => "Java",
        "go" => "Go",
        "kotlin" => "Kotlin",
        "bash" => "Shell",
        "sql" => "SQL",
        "swift" => "Swift",
        "lua" => "Lua",
        "ruby" => "Ruby",
        "php" => "PHP",
        "proto" => "Protocol Buffers",
        "cmake" => "CMake",
        "make" => "Make",
        "diff" => "Diff",
        _ => "纯文本",
    }
}

fn image_format_for_path(path: &Path) -> Option<ImageFormat> {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "bmp" => Some(ImageFormat::Bmp),
        "ico" => Some(ImageFormat::Ico),
        _ => None,
    }
}

pub(crate) trait RenderablePreviewImage {
    fn into_preview_image(self) -> (u32, u32, Vec<u8>);
}

impl RenderablePreviewImage for PreviewImageData {
    fn into_preview_image(self) -> (u32, u32, Vec<u8>) {
        (self.width, self.height, self.bgra)
    }
}

impl RenderablePreviewImage for PreviewUiImage {
    fn into_preview_image(self) -> (u32, u32, Vec<u8>) {
        (self.width, self.height, self.bgra)
    }
}

pub(crate) fn preview_render_image<T: RenderablePreviewImage>(data: T) -> Arc<RenderImage> {
    let (width, height, bgra) = data.into_preview_image();
    let buffer = image::RgbaImage::from_raw(width, height, bgra)
        .expect("preview image dimensions must match its BGRA buffer");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

fn centered(message: &str, cx: &App) -> AnyElement {
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .items_center()
        .justify_center()
        .p_8()
        .child(
            div()
                .max_w(px(560.))
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(message.to_string()),
        )
        .into_any_element()
}

fn render_live_markdown_preview(
    id: u64,
    index: usize,
    revision: u64,
    source: String,
) -> AnyElement {
    gpui_kit::base::TextView::markdown(
        SharedString::from(format!("preview-md-live-block-{id}-{revision}-{index}")),
        source,
    )
    .w_full()
    .text_sm()
    .selectable(true)
    .scrollable(false)
    .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
    .on_link_click(|url, _, _, cx| {
        if url.starts_with("https://") || url.starts_with("http://") {
            cx.open_url(url);
        }
    })
    .into_any_element()
}

fn preview_capability_error(
    error: crate::windows_capability_ui::UiCapabilityError,
) -> PreviewClientError {
    let kind = if error.code == "document_conflict"
        || error.code.ends_with("_exists")
        || error.code.contains("target_changed")
    {
        CoreErrorKind::Conflict
    } else if error.code.contains("read_only") {
        CoreErrorKind::Forbidden
    } else {
        CoreErrorKind::Internal
    };
    PreviewClientError {
        kind,
        code: error.code,
        message: error.message,
        retryable: false,
        recovery: error.recovery,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        ImageViewState, MarkdownLayout, PreviewOpenTarget, display_language, markdown_live_heading,
        markdown_live_inline_heading, markdown_visual_rows, should_open_in_preview_window,
        split_markdown_live_blocks,
    };
    use crate::windows_capability_ui::{EntryKind, FileEntry};

    fn entry(path: &str, extension: &str, size: u64) -> FileEntry {
        FileEntry {
            path: path.into(),
            name: path.rsplit(['/', '\\']).next().unwrap_or(path).to_string(),
            kind: EntryKind::File,
            size,
            modified: None,
            extension: extension.to_string(),
            git_status: None,
            svn_status: None,
        }
    }

    #[test]
    fn preview_open_target_accepts_typed_file_entries() {
        let target: PreviewOpenTarget = entry("C:/notes.md", "md", 12).into();
        assert_eq!(target.path, PathBuf::from("C:/notes.md"));
        assert_eq!(target.display_name, "notes.md");
    }

    #[test]
    fn markdown_layouts_round_trip() {
        for layout in [
            MarkdownLayout::Live,
            MarkdownLayout::Source,
            MarkdownLayout::Preview,
        ] {
            assert_eq!(MarkdownLayout::parse(layout.as_str()), layout);
        }
        assert_eq!(MarkdownLayout::parse("split"), MarkdownLayout::Live);
        assert_eq!(MarkdownLayout::parse("unknown"), MarkdownLayout::Live);
    }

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
    fn live_atx_headings_keep_their_level_and_hidden_prefix() {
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

        assert!(markdown_live_inline_heading("# 普通标题", 16.0).is_some());
        assert!(markdown_live_inline_heading("# **强调**标题", 16.0).is_none());
        assert!(markdown_live_inline_heading("# `代码`标题", 16.0).is_none());
        assert!(markdown_live_inline_heading(&format!("# {}", "长".repeat(80)), 16.0).is_none());
    }

    #[test]
    fn live_visual_rows_estimate_wrapping() {
        assert_eq!(markdown_visual_rows("", 13.0, 0.6), 1);
        assert_eq!(markdown_visual_rows("第一行\n第二行\n第三行", 13.0, 0.6), 3);
        assert_eq!(markdown_visual_rows(&"a".repeat(1000), 13.0, 0.6), 11);
        assert!(markdown_visual_rows(&"a\n".repeat(40), 13.0, 0.6) >= 40);
    }

    #[test]
    fn image_view_tracks_fit_actual_and_zoom_bounds() {
        let mut view = ImageViewState::default();
        assert!(view.fit);
        view.zoom_by(2.0);
        assert!(!view.fit);
        assert_eq!(view.percent(), 200);
        view.zoom_by(100.0);
        assert_eq!(view.percent(), 800);
        view.fit();
        assert!(view.fit);
        assert_eq!(view.percent(), 100);
        view.actual();
        assert!(!view.fit);
        assert_eq!(view.percent(), 100);
    }

    #[test]
    fn file_list_routes_previewable_files_but_not_packages_or_mindmaps() {
        assert!(should_open_in_preview_window(&entry(
            "C:/notes.md",
            "md",
            10
        )));
        assert!(should_open_in_preview_window(&entry(
            "C:/image.png",
            "png",
            10
        )));
        assert!(should_open_in_preview_window(&entry(
            "C:/main.rs",
            "rs",
            10
        )));
        assert!(!should_open_in_preview_window(&entry(
            "C:/book.docx",
            "docx",
            10
        )));
        assert!(!should_open_in_preview_window(&entry(
            "C:/map.xmind",
            "xmind",
            10
        )));
        assert!(!should_open_in_preview_window(&entry(
            "C:/notes.mm",
            "mm",
            10
        )));
    }

    #[test]
    fn editor_language_labels_are_stable() {
        assert_eq!(display_language("rust"), "Rust");
        assert_eq!(display_language("unknown"), "纯文本");
    }
}
