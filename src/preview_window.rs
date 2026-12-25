use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::actions::{
    CloseTab, MarkdownBold, MarkdownCodeBlock, MarkdownItalic, MarkdownLink, SaveEditor,
};
use crate::app::KiteApp;
use crate::markdown_render_plugins::{MarkdownPresentationCallbacks, markdown_extensions};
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
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{
    Editor, EditorState, IndentInline, InputEvent, MoveDown, MoveLeft, MoveRight, MoveUp,
    OutdentInline, Redo, Undo,
};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar, ScrollbarMode};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kite_core::markdown_live::{
    MarkdownFootnoteRegistry, MarkdownFormattingCommand, MarkdownLiveBlock, MarkdownTableAlign,
    apply_markdown_formatting, indent_markdown_list, insert_empty_live_block,
    live_block_index_for_cursor, markdown_block_is_code, markdown_block_is_html,
    markdown_block_is_indented_code, markdown_block_is_table, markdown_contains_footnote_reference,
    markdown_cross_block_cursor, markdown_cursor_for_visual_point, markdown_fence_info,
    markdown_heading_metrics, markdown_incomplete_heading, markdown_line_bounds,
    markdown_line_continuation, markdown_live_heading, markdown_reference_definitions,
    markdown_table_append_row, markdown_visual_rows, outdent_markdown_list, parse_markdown_table,
    split_markdown_live_blocks, toggle_markdown_frontmatter_bool,
};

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

fn decode_markdown_data_image(raw: &str) -> Option<Arc<RenderImage>> {
    let (header, encoded) = raw.strip_prefix("data:")?.split_once(',')?;
    if !header.contains(";base64") {
        return None;
    }
    let bytes = BASE64.decode(encoded).ok()?;
    let image = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

fn markdown_image_source(
    base_dir: Option<PathBuf>,
) -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
    move |uri| {
        let raw = uri.as_ref();
        if raw.starts_with("data:") {
            if let Some(image) = decode_markdown_data_image(raw) {
                return ImageSource::Render(image);
            }
            return raw.to_string().into();
        }
        if raw.starts_with("http://") || raw.starts_with("https://") || raw.starts_with("file://") {
            return raw.to_string().into();
        }
        if let Some(base_dir) = base_dir.as_ref() {
            let path = Path::new(raw);
            let resolved = if path.is_absolute() {
                path.to_path_buf()
            } else {
                base_dir.join(path)
            };
            if resolved.exists() {
                return resolved.into();
            }
        }
        raw.to_string().into()
    }
}

fn block_contains_footnote_definition(source: &str, identifier: &str) -> bool {
    source.lines().any(|line| {
        line.trim_start()
            .strip_prefix("[^")
            .and_then(|rest| rest.split_once("]:").map(|(id, _)| id))
            .is_some_and(|id| id.trim().eq_ignore_ascii_case(identifier.trim()))
    })
}

fn block_is_footnote_definition(source: &str) -> bool {
    source.lines().any(|line| {
        line.trim_start()
            .strip_prefix("[^")
            .is_some_and(|rest| rest.contains("]:"))
    })
}

fn markdown_footnote_definitions_source(registry: &MarkdownFootnoteRegistry) -> String {
    registry
        .entries()
        .iter()
        .filter(|entry| !entry.text.trim().is_empty())
        .map(|entry| format!("[^{}]: {}", entry.identifier, entry.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn open_markdown_link(url: &str, base_dir: Option<&Path>, cx: &mut App) {
    if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
        cx.open_url(url);
        return;
    }
    if url.starts_with('#') {
        return;
    }
    let Some(base_dir) = base_dir else {
        return;
    };
    let path = Path::new(url);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    };
    if resolved.exists() {
        cx.open_url(&format!("file://{}", resolved.display()));
    }
}

fn markdown_format_icon(command: MarkdownFormattingCommand) -> IconName {
    match command {
        MarkdownFormattingCommand::Bold => IconName::Bold,
        MarkdownFormattingCommand::Italic => IconName::Italic,
        MarkdownFormattingCommand::Strikethrough => IconName::Strikethrough,
        MarkdownFormattingCommand::Heading2 => IconName::Heading2,
        MarkdownFormattingCommand::InlineCode => IconName::Code,
        MarkdownFormattingCommand::CodeBlock => IconName::SquareCode,
        MarkdownFormattingCommand::Link => IconName::Link,
        MarkdownFormattingCommand::Image => IconName::Image,
        MarkdownFormattingCommand::UnorderedList => IconName::List,
        MarkdownFormattingCommand::OrderedList => IconName::ListOrdered,
        MarkdownFormattingCommand::TaskList => IconName::ListChecks,
        MarkdownFormattingCommand::Blockquote => IconName::TextQuote,
        MarkdownFormattingCommand::Table => IconName::Table,
        MarkdownFormattingCommand::ThematicBreak => IconName::SeparatorHorizontal,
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

    fn pan_by_scroll(&mut self, delta_x: f32, delta_y: f32) {
        self.fit = false;
        // GPUI's list scrolling stores `offset -= delta`, which moves content
        // by `+delta` in window coordinates. Apply the same sign to image pan
        // so macOS and Windows reveal the same edge for a wheel direction.
        self.pan_x += delta_x;
        self.pan_y += delta_y;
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
    live_scroll: ScrollHandle,
    preview_scroll: ScrollHandle,
    live_preserve_block_formatting: bool,
    live_revision: u64,
    image: Option<Arc<RenderImage>>,
    image_size: (u32, u32),
    video_thumbnail: Option<Arc<RenderImage>>,
    video_thumbnail_loading: bool,
    image_view: ImageViewState,
    transparent_background: bool,
    message: Option<SharedString>,
    error: Option<PreviewClientError>,
    close_after_save: bool,
    subscriptions: Vec<Subscription>,
    _load_task: Task<()>,
    _video_thumbnail_task: Task<()>,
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
            live_scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            live_preserve_block_formatting: false,
            live_revision: 0,
            image: None,
            image_size: (0, 0),
            video_thumbnail: None,
            video_thumbnail_loading: false,
            image_view: ImageViewState::default(),
            transparent_background: true,
            message: None,
            error: None,
            close_after_save: false,
            subscriptions: Vec::new(),
            _load_task: Task::ready(()),
            _video_thumbnail_task: Task::ready(()),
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

    fn from_ui_session(session: DocumentUiSession, id: u64) -> Self {
        let DocumentUiSession {
            descriptor,
            state,
            content,
        } = session;
        let path = descriptor.path.clone().unwrap_or_default();
        let (text, line_ending, has_bom, content_logical_sha256, truncated) = content.map_or_else(
            || (String::new(), "lf".to_string(), false, None, false),
            |content| {
                let windows_capability_ui::DocumentUiContent {
                    text,
                    line_ending,
                    has_bom,
                    logical_sha256,
                    truncated,
                } = content;
                (text, line_ending, has_bom, Some(logical_sha256), truncated)
            },
        );
        let is_markdown = descriptor.content_class == "markdown"
            || descriptor.provider_id == crate::windows_capability_ui::PROVIDER_MARKDOWN;
        let kind = if is_markdown {
            PreviewKind::Markdown
        } else if descriptor.language == "text" {
            PreviewKind::Text
        } else {
            PreviewKind::Code
        };
        let can_edit = descriptor.can_edit && !state.read_only;
        let content_sha256 = state
            .working_copy_sha256
            .clone()
            .or(content_logical_sha256)
            .unwrap_or_else(|| state.baseline_logical_sha256.clone());
        let modified_unix_ms = std::fs::metadata(&path)
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64);
        let byte_len = metadata_len(&path).unwrap_or(text.len() as u64);
        let preview = PreviewDocument {
            path: path.display().to_string(),
            display_name: descriptor.display_name.clone(),
            kind,
            mime_type: if is_markdown {
                "text/markdown".to_string()
            } else {
                "text/plain".to_string()
            },
            byte_len,
            modified_unix_ms,
            content_sha256: Some(content_sha256.clone()),
            image_width: None,
            image_height: None,
            language: Some(descriptor.language.clone()),
            capabilities: PreviewCapabilities {
                preview: true,
                edit: can_edit,
                zoom: false,
                line_numbers: !is_markdown,
                markdown_preview: is_markdown,
                external_open: true,
            },
            read_only_reason: None,
        };
        let document = DocumentReadResult {
            path: path.display().to_string(),
            text,
            language: descriptor.language.clone(),
            line_ending,
            has_bom,
            content_sha256,
            byte_len,
            truncated,
        };
        Self {
            id,
            path: path.clone(),
            name: descriptor.display_name.into(),
            path_label: path.display().to_string().into(),
            preview: Some(preview),
            document: Some(document),
            untitled_session: None,
            loading: false,
            loaded: true,
            saving: false,
            dirty: state.dirty,
            can_edit,
            editing: can_edit && is_markdown,
            editing_explicit: false,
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
            live_scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            live_preserve_block_formatting: false,
            live_revision: 0,
            image: None,
            image_size: (0, 0),
            video_thumbnail: None,
            video_thumbnail_loading: false,
            image_view: ImageViewState::default(),
            transparent_background: true,
            message: None,
            error: None,
            close_after_save: false,
            subscriptions: Vec::new(),
            _load_task: Task::ready(()),
            _video_thumbnail_task: Task::ready(()),
            _save_task: Task::ready(()),
            _markdown_task: Task::ready(()),
        }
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
            live_scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            live_preserve_block_formatting: false,
            live_revision: 0,
            image: None,
            image_size: (0, 0),
            video_thumbnail: None,
            video_thumbnail_loading: false,
            image_view: ImageViewState::default(),
            transparent_background: true,
            message: None,
            error: None,
            close_after_save: false,
            subscriptions: Vec::new(),
            _load_task: Task::ready(()),
            _video_thumbnail_task: Task::ready(()),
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

    fn is_video(&self) -> bool {
        self.kind() == PreviewKind::Video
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

#[derive(Clone, Debug)]
struct FootnotePopover {
    identifier: String,
    number: usize,
    text: String,
    block_index: Option<usize>,
}

pub(crate) struct PreviewWindow {
    client: PreviewClient,
    tabs: Vec<PreviewTab>,
    active_id: Option<u64>,
    next_id: u64,
    standalone: bool,
    allow_close: bool,
    notice: Option<SharedString>,
    markdown_format_bar_pressed: bool,
    markdown_context_menu_pressed: bool,
    footnote_popover: Option<FootnotePopover>,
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

    pub(crate) fn new_embedded_session(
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
            markdown_format_bar_pressed: false,
            markdown_context_menu_pressed: false,
            footnote_popover: None,
            _bounds_subscription: None,
            _persist_task: Task::ready(()),
        };
        let id = this.allocate_id();
        this.tabs.push(PreviewTab::from_ui_session(session, id));
        this.active_id = Some(id);
        this.ensure_editor(id, window, cx);
        this.update_markdown(id, cx);
        if this.tab(id).is_some_and(PreviewTab::is_markdown) {
            this.refresh_live_blocks(id, cx);
        }
        this.update_title(window);
        this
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
            markdown_format_bar_pressed: false,
            markdown_context_menu_pressed: false,
            footnote_popover: None,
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
            markdown_format_bar_pressed: false,
            markdown_context_menu_pressed: false,
            footnote_popover: None,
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
        self.footnote_popover = None;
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
                tab.video_thumbnail = None;
                tab.video_thumbnail_loading = false;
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
        if self.tab(id).is_some_and(PreviewTab::is_video) {
            self.start_video_thumbnail(id, cx);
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
                move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.on_live_block_change(id, window, cx),
                    InputEvent::PressEnter { shift: false, .. } => {
                        this.on_live_block_enter(id, window, cx)
                    }
                    InputEvent::PressEnter { shift: true, .. } => {
                        this.on_live_block_shift_enter(id, window, cx)
                    }
                    InputEvent::Blur
                        if !this.markdown_format_bar_pressed
                            && !this.markdown_context_menu_pressed =>
                    {
                        this.finish_live_block_edit(id, window, cx)
                    }
                    _ => {}
                },
            );
            editor.update(cx, |editor, cx| {
                editor.set_soft_wrap(true, window, cx);
                editor.set_line_number(false, window, cx);
                editor.set_folding(false, window, cx);
                editor.set_show_whitespaces(false, window, cx);
                editor.set_submit_on_enter(true, cx);
            });
            if let Some(tab) = self.tab_mut(id) {
                tab.live_editor = Some(editor);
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
        let Some(text) = tab.editor.as_ref().map(|editor| editor.read(cx).value()) else {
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
        let source = self
            .tab(id)
            .and_then(|tab| tab.editor.as_ref())
            .map(|editor| editor.read(cx).value())
            .unwrap_or_default();
        if let Some(tab) = self.tab_mut(id) {
            tab.live_blocks = split_markdown_live_blocks(&source);
            tab.live_active_block = None;
            tab.live_preserve_block_formatting = false;
            tab.live_revision = tab.live_revision.wrapping_add(1);
        }
    }

    fn on_live_block_change(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((live_editor, main_editor, block_index, block_range, preserve_formatting)) =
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
                    tab.live_preserve_block_formatting,
                ))
            })
        else {
            return;
        };

        let new_text = live_editor.read(cx).value();
        let mut source = main_editor.read(cx).value().to_string();
        if block_range.end > source.len()
            || !source.is_char_boundary(block_range.start)
            || !source.is_char_boundary(block_range.end)
        {
            return;
        }
        let old_len = block_range.end - block_range.start;
        let new_len = new_text.len();
        source.replace_range(block_range.clone(), new_text.as_ref());
        let source: SharedString = source.into();
        main_editor.update(cx, |editor, cx| {
            editor.set_value(source.clone(), window, cx)
        });

        if !preserve_formatting && split_markdown_live_blocks(new_text.as_ref()).len() > 1 {
            let blocks = split_markdown_live_blocks(source.as_ref());
            let local_cursor = live_editor.read(cx).selected_range().end.min(new_len);
            let global_cursor = block_range.start + local_cursor;
            let Some(active_index) = live_block_index_for_cursor(&blocks, global_cursor) else {
                return;
            };
            let cursor = global_cursor
                .saturating_sub(blocks[active_index].range.start)
                .min(blocks[active_index].source.len());
            let was_dirty = self.tab(id).is_some_and(|tab| tab.dirty);
            if let Some(tab) = self.tab_mut(id) {
                tab.live_blocks = blocks;
                tab.live_active_block = None;
                tab.live_revision = tab.live_revision.wrapping_add(1);
                tab.refresh_dirty(&source);
                if was_dirty != tab.dirty {
                    cx.emit(PreviewDocumentEvent::DirtyChanged);
                }
            }
            self.schedule_markdown(id, cx);
            self.update_title(window);
            self.activate_live_block(id, active_index, Some(cursor), window, cx);
            return;
        }

        let was_dirty = self.tab(id).is_some_and(|tab| tab.dirty);
        let delta = new_len as isize - old_len as isize;
        if let Some(tab) = self.tab_mut(id) {
            if let Some(block) = tab.live_blocks.get_mut(block_index) {
                block.range = block_range.start..block_range.start + new_len;
                block.source = new_text.to_string();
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

    fn activate_live_block(
        &mut self,
        id: u64,
        index: usize,
        cursor: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((editor, source)) = self.tab(id).and_then(|tab| {
            if tab.markdown_layout != MarkdownLayout::Live || tab.readonly() {
                return None;
            }
            let block = tab.live_blocks.get(index)?;
            Some((tab.live_editor.clone()?, block.source.clone()))
        }) else {
            return;
        };
        let source_len = source.len();
        let cursor = cursor.unwrap_or(source_len).min(source_len);
        editor.update(cx, |editor, cx| {
            editor.set_value(source, window, cx);
            editor.set_selected_range(cursor..cursor, cx);
            editor.set_scroll_offset(point(px(0.), px(0.)), cx);
            editor.set_soft_wrap(true, window, cx);
            editor.set_line_number(false, window, cx);
            editor.set_folding(false, window, cx);
            editor.set_submit_on_enter(true, cx);
        });
        if let Some(tab) = self.tab_mut(id) {
            tab.live_active_block = Some(index);
            tab.live_preserve_block_formatting = false;
            tab.live_revision = tab.live_revision.wrapping_add(1);
        }
        editor.update(cx, |editor, cx| editor.focus(window, cx));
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
        self.activate_live_block(id, index, None, window, cx);
    }

    fn navigate_live_block(
        &mut self,
        id: u64,
        delta: isize,
        horizontal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((editor, active_index, source, block_count)) = self.tab(id).and_then(|tab| {
            if tab.markdown_layout != MarkdownLayout::Live || tab.readonly() {
                return None;
            }
            let active_index = tab.live_active_block?;
            let block = tab.live_blocks.get(active_index)?;
            Some((
                tab.live_editor.clone()?,
                active_index,
                block.source.clone(),
                tab.live_blocks.len(),
            ))
        }) else {
            return false;
        };
        let selection = editor.read(cx).selected_range();
        if selection.end > source.len()
            || !source.is_char_boundary(selection.start)
            || !source.is_char_boundary(selection.end)
        {
            return false;
        }

        let target_index = if delta < 0 {
            active_index.checked_sub(1)
        } else if active_index + 1 < block_count {
            Some(active_index + 1)
        } else {
            None
        };
        let Some(target_index) = target_index else {
            return false;
        };
        let Some(target_source) = self
            .tab(id)
            .and_then(|tab| tab.live_blocks.get(target_index))
            .map(|block| block.source.clone())
        else {
            return false;
        };
        let Some(cursor) =
            markdown_cross_block_cursor(&source, selection, delta, horizontal, &target_source)
        else {
            return false;
        };
        self.activate_live_block(id, target_index, Some(cursor), window, cx);
        true
    }

    fn on_live_block_enter(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((live_editor, main_editor, block_range)) = self.tab(id).and_then(|tab| {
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
                block.range.clone(),
            ))
        }) else {
            return;
        };
        let editor_text = live_editor.read(cx).value().to_string();
        let mut selection = live_editor.read(cx).selected_range();
        if selection.end > editor_text.len()
            || !editor_text.is_char_boundary(selection.start)
            || !editor_text.is_char_boundary(selection.end)
        {
            return;
        }
        if markdown_block_is_table(&editor_text) && selection.start != selection.end {
            selection = selection.end..selection.end;
            live_editor.update(cx, |editor, cx| {
                editor.set_selected_range(selection.clone(), cx)
            });
        }

        let mut closing_fence_enter = false;
        if let Some(fence) = markdown_fence_info(&editor_text) {
            let (line_start, line_end) =
                markdown_line_bounds(&editor_text, selection.start).unwrap_or((0, 0));
            if fence.closing_start.is_none()
                && line_start == fence.opening_start
                && selection.end == line_end
            {
                let insertion = format!("\n\n{}", fence.marker);
                let cursor = selection.start + 1;
                live_editor.update(cx, |editor, cx| {
                    editor.replace(insertion, window, cx);
                    editor.set_selected_range(cursor..cursor, cx);
                });
                return;
            }
            if fence.closing_start == Some(line_start) {
                closing_fence_enter = true;
            } else {
                let line = &editor_text[line_start..line_end];
                let indent = line
                    .chars()
                    .take_while(|character| *character == ' ' || *character == '\t')
                    .collect::<String>();
                let insertion = format!("\n{indent}");
                live_editor.update(cx, |editor, cx| editor.replace(insertion, window, cx));
                return;
            }
        }

        if selection.start == selection.end
            && let Some((new_text, cursor)) =
                markdown_table_append_row(&editor_text, selection.start)
        {
            live_editor.update(cx, |editor, cx| {
                editor.replace_all(new_text, window, cx);
                editor.set_selected_range(cursor..cursor, cx);
                editor.focus(window, cx);
            });
            return;
        }

        let (before, after) = if closing_fence_enter {
            (editor_text.clone(), String::new())
        } else if let Some(continuation) = markdown_line_continuation(&editor_text, selection.start)
        {
            if continuation.has_content {
                let base = if continuation.insert_at_line_end {
                    continuation.line_end
                } else {
                    selection.start
                };
                let cursor = base + continuation.cursor_offset;
                live_editor.update(cx, |editor, cx| {
                    if continuation.insert_at_line_end {
                        editor.set_selected_range(base..base, cx);
                    }
                    editor.replace(continuation.insertion, window, cx);
                    editor.set_selected_range(cursor..cursor, cx);
                    if continuation.insert_at_line_end {
                        editor.set_scroll_offset(point(px(0.), px(0.)), cx);
                    }
                });
                return;
            }
            let before = if continuation.line_start > 0 {
                editor_text[..continuation.line_start - 1].to_string()
            } else {
                String::new()
            };
            let trailing = &editor_text[continuation.line_end..];
            let after = trailing.strip_prefix('\n').unwrap_or(trailing).to_string();
            if before.is_empty() && after.is_empty() {
                let mut source = main_editor.read(cx).value().to_string();
                if block_range.end > source.len()
                    || !source.is_char_boundary(block_range.start)
                    || !source.is_char_boundary(block_range.end)
                {
                    return;
                }
                source.replace_range(block_range.clone(), "");
                main_editor.update(cx, |editor, cx| {
                    editor.set_value(source.clone(), window, cx)
                });
                let mut blocks = split_markdown_live_blocks(&source);
                let active_index = blocks
                    .iter()
                    .position(|block| {
                        block.range.start <= block_range.start
                            && block_range.start <= block.range.end
                    })
                    .unwrap_or_else(|| insert_empty_live_block(&mut blocks, block_range.start));
                let was_dirty = self.tab(id).is_some_and(|tab| tab.dirty);
                if let Some(tab) = self.tab_mut(id) {
                    tab.live_blocks = blocks;
                    tab.live_active_block = None;
                    tab.live_revision = tab.live_revision.wrapping_add(1);
                    tab.refresh_dirty(&source);
                }
                if self.tab(id).is_some_and(|tab| tab.dirty) != was_dirty {
                    cx.emit(PreviewDocumentEvent::DirtyChanged);
                }
                self.schedule_markdown(id, cx);
                self.update_title(window);
                self.activate_live_block(id, active_index, Some(0), window, cx);
                return;
            }
            (before, after)
        } else if markdown_block_is_code(&editor_text) {
            live_editor.update(cx, |editor, cx| editor.replace("\n", window, cx));
            return;
        } else if markdown_block_is_table(&editor_text) {
            live_editor.update(cx, |editor, cx| editor.replace("\n", window, cx));
            return;
        } else if markdown_block_is_html(&editor_text) {
            live_editor.update(cx, |editor, cx| editor.replace("\n", window, cx));
            return;
        } else if markdown_block_is_indented_code(&editor_text) {
            let (line_start, line_end) =
                markdown_line_bounds(&editor_text, selection.start).unwrap_or((0, 0));
            let line = &editor_text[line_start..line_end];
            let indent = if line.trim().is_empty() {
                editor_text
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .map(|line| {
                        line.chars()
                            .take_while(|character| *character == ' ' || *character == '\t')
                            .collect::<String>()
                    })
                    .unwrap_or_else(|| "    ".to_string())
            } else {
                line.chars()
                    .take_while(|character| *character == ' ' || *character == '\t')
                    .collect::<String>()
            };
            let insertion = format!("\n{indent}");
            live_editor.update(cx, |editor, cx| editor.replace(insertion, window, cx));
            return;
        } else {
            (
                editor_text[..selection.start].to_string(),
                editor_text[selection.end..].to_string(),
            )
        };
        if before.is_empty() && after.is_empty() {
            return;
        }

        let mut source = main_editor.read(cx).value().to_string();
        if block_range.end > source.len()
            || !source.is_char_boundary(block_range.start)
            || !source.is_char_boundary(block_range.end)
        {
            return;
        }
        let separator_end = block_range.start + before.len() + 2;
        let replacement = format!("{before}\n\n{after}");
        source.replace_range(block_range.clone(), &replacement);
        main_editor.update(cx, |editor, cx| {
            editor.set_value(source.clone(), window, cx)
        });

        let mut blocks = split_markdown_live_blocks(&source);
        let (active_index, cursor) = if after.trim().is_empty() {
            (insert_empty_live_block(&mut blocks, separator_end), 0)
        } else if before.is_empty() {
            (insert_empty_live_block(&mut blocks, block_range.start), 0)
        } else if let Some(index) = blocks
            .iter()
            .position(|block| block.range.start >= separator_end)
        {
            let block = &blocks[index];
            let cursor = markdown_live_heading(&block.source)
                .map_or(0, |heading| heading.prefix_len.min(block.source.len()));
            (index, cursor)
        } else {
            (insert_empty_live_block(&mut blocks, separator_end), 0)
        };

        let was_dirty = self.tab(id).is_some_and(|tab| tab.dirty);
        if let Some(tab) = self.tab_mut(id) {
            tab.live_blocks = blocks;
            tab.live_active_block = None;
            tab.live_revision = tab.live_revision.wrapping_add(1);
            tab.refresh_dirty(&source);
        }
        let dirty_changed = self.tab(id).is_some_and(|tab| tab.dirty) != was_dirty;
        if dirty_changed {
            cx.emit(PreviewDocumentEvent::DirtyChanged);
        }
        self.schedule_markdown(id, cx);
        self.update_title(window);
        self.activate_live_block(id, active_index, Some(cursor), window, cx);
    }

    fn on_live_block_shift_enter(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(live_editor) = self.tab(id).and_then(|tab| {
            if tab.markdown_layout != MarkdownLayout::Live || tab.readonly() {
                return None;
            }
            tab.live_active_block?;
            tab.live_editor.clone()
        }) else {
            return;
        };
        let text = live_editor.read(cx).value().to_string();
        if markdown_fence_info(&text).is_some() || markdown_block_is_indented_code(&text) {
            return;
        }
        let selection = live_editor.read(cx).selected_range();
        if selection.start == 0 || selection.start > text.len() {
            return;
        }
        let newline = selection.start - 1;
        if text.as_bytes().get(newline) != Some(&b'\n') || text[..newline].ends_with("  ") {
            return;
        }
        live_editor.update(cx, |editor, cx| {
            editor.set_selected_range(newline..selection.start, cx);
            editor.replace("  \n", window, cx);
            let cursor = selection.start + 2;
            editor.set_selected_range(cursor..cursor, cx);
            editor.focus(window, cx);
        });
    }

    fn finish_live_block_edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.markdown_format_bar_pressed = false;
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

    fn format_markdown_command(
        &mut self,
        id: u64,
        command: MarkdownFormattingCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.markdown_format_bar_pressed = false;
        let Some(tab) = self.tab(id) else {
            return;
        };
        if !tab.is_markdown() || !tab.can_edit {
            return;
        }
        let live = tab.markdown_layout == MarkdownLayout::Live && tab.live_active_block.is_some();
        let editor = if tab.markdown_layout == MarkdownLayout::Source {
            tab.editor.clone()
        } else if live {
            tab.live_editor.clone()
        } else {
            return;
        };
        let Some(editor) = editor else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        let selection = editor.read(cx).selected_range();
        let result = apply_markdown_formatting(&text, selection.clone(), command);
        if result.text == text && result.selection == selection {
            return;
        }
        if live && let Some(tab) = self.tab_mut(id) {
            tab.live_preserve_block_formatting = true;
        }
        let selection = result.selection;
        editor.update(cx, |editor, cx| {
            editor.replace_all(result.text, window, cx);
            editor.set_selected_range(selection, cx);
            editor.set_scroll_offset(point(px(0.), px(0.)), cx);
            editor.focus(window, cx);
        });
    }

    fn format_active_markdown_command(
        &mut self,
        command: MarkdownFormattingCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.active_id {
            self.format_markdown_command(id, command, window, cx);
        }
    }

    fn indent_markdown_list_at_selection(
        &mut self,
        indent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.markdown_format_bar_pressed = false;
        let Some(id) = self.active_id else {
            return false;
        };
        let Some(tab) = self.tab(id) else {
            return false;
        };
        if !tab.is_markdown() || !tab.can_edit {
            return false;
        }
        let editor = if tab.markdown_layout == MarkdownLayout::Source {
            tab.editor.clone()
        } else if tab.markdown_layout == MarkdownLayout::Live && tab.live_active_block.is_some() {
            tab.live_editor.clone()
        } else {
            None
        };
        let Some(editor) = editor else {
            return false;
        };
        if !editor.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        let text = editor.read(cx).value().to_string();
        let selection = editor.read(cx).selected_range();
        let result = if indent {
            indent_markdown_list(&text, selection)
        } else {
            outdent_markdown_list(&text, selection)
        };
        let Some(result) = result else {
            return false;
        };
        let selection = result.selection;
        editor.update(cx, |editor, cx| {
            editor.replace_all(result.text, window, cx);
            editor.set_selected_range(selection, cx);
            editor.focus(window, cx);
        });
        true
    }

    fn markdown_presentation_callbacks(
        &self,
        id: u64,
        source_base_offset: usize,
        cx: &Context<Self>,
    ) -> MarkdownPresentationCallbacks {
        let entity = cx.entity().downgrade();
        let footnote_entity = entity.clone();
        let source_entity = entity.clone();
        let edit_entity = entity.clone();
        let toggle_entity = entity;
        MarkdownPresentationCallbacks {
            footnote_click: Some(Arc::new(move |identifier, _window, cx| {
                if let Some(entity) = footnote_entity.upgrade() {
                    entity.update(cx, |this, cx| {
                        this.open_footnote_popover(id, identifier, cx)
                    });
                }
            })),
            source_click: Some(Arc::new(move |offset, window, cx| {
                if let Some(entity) = source_entity.upgrade() {
                    entity.update(cx, |this, cx| {
                        this.activate_source_offset(
                            id,
                            source_base_offset.saturating_add(offset),
                            window,
                            cx,
                        )
                    });
                }
            })),
            frontmatter_edit: Some(Arc::new(move |line_offset, window, cx| {
                if let Some(entity) = edit_entity.upgrade() {
                    entity.update(cx, |this, cx| {
                        this.activate_source_offset(
                            id,
                            source_base_offset.saturating_add(line_offset),
                            window,
                            cx,
                        )
                    });
                }
            })),
            frontmatter_toggle: Some(Arc::new(move |key, window, cx| {
                if let Some(entity) = toggle_entity.upgrade() {
                    entity.update(cx, |this, cx| {
                        this.toggle_frontmatter_boolean(id, &key, window, cx)
                    });
                }
            })),
            hide_footnote_definitions: false,
        }
    }

    fn open_footnote_popover(&mut self, id: u64, identifier: String, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let Some(source) = tab
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string())
        else {
            return;
        };
        let registry = MarkdownFootnoteRegistry::from_source(&source);
        let entry = registry.get(&identifier).cloned();
        let blocks = split_markdown_live_blocks(&source);
        let block_index = blocks
            .iter()
            .position(|block| block_contains_footnote_definition(&block.source, &identifier));
        self.footnote_popover = Some(FootnotePopover {
            number: entry.as_ref().map_or(1, |entry| entry.number),
            text: entry.map_or_else(String::new, |entry| entry.text),
            identifier,
            block_index,
        });
        cx.notify();
    }

    fn jump_to_footnote(
        &mut self,
        id: u64,
        identifier: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let popover_block_index = self.footnote_popover.as_ref().and_then(|popover| {
            (popover.identifier == identifier)
                .then_some(popover.block_index)
                .flatten()
        });
        self.footnote_popover = None;
        if self
            .tab(id)
            .is_some_and(|tab| tab.markdown_layout == MarkdownLayout::Preview)
        {
            self.set_layout(id, MarkdownLayout::Live, window, cx);
        }
        let block_index = self.tab(id).and_then(|tab| {
            popover_block_index
                .filter(|index| *index < tab.live_blocks.len())
                .or_else(|| {
                    tab.live_blocks.iter().position(|block| {
                        block_contains_footnote_definition(&block.source, &identifier)
                    })
                })
        });
        if let Some(block_index) = block_index {
            self.activate_live_block(id, block_index, Some(0), window, cx);
            self.reveal_live_block(id, block_index);
        } else {
            cx.notify();
        }
    }

    fn reveal_live_block(&mut self, id: u64, block_index: usize) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        let block_count = tab.live_blocks.len();
        if block_count <= 1 {
            tab.live_scroll.set_offset(point(px(0.), px(0.)));
            return;
        }
        let max_y = tab.live_scroll.max_offset().y.as_f32().max(0.0);
        if max_y > 0.0 {
            let ratio = block_index as f32 / (block_count - 1) as f32;
            tab.live_scroll
                .set_offset(point(px(0.), px(-max_y * ratio)));
        } else if block_index * 2 >= block_count {
            tab.live_scroll.scroll_to_bottom();
        }
    }

    fn activate_source_offset(
        &mut self,
        id: u64,
        global_offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let came_from_preview = self
            .tab(id)
            .is_some_and(|tab| tab.markdown_layout == MarkdownLayout::Preview);
        if came_from_preview {
            self.set_layout(id, MarkdownLayout::Live, window, cx);
        }
        let Some((index, cursor)) = self.tab(id).and_then(|tab| {
            let index = tab
                .live_blocks
                .iter()
                .position(|block| {
                    block.range.start <= global_offset && global_offset <= block.range.end
                })
                .or_else(|| tab.live_blocks.len().checked_sub(1))?;
            let block = tab.live_blocks.get(index)?;
            let cursor = global_offset
                .saturating_sub(block.range.start)
                .min(block.source.len());
            Some((index, cursor))
        }) else {
            return;
        };
        self.activate_live_block(id, index, Some(cursor), window, cx);
        if came_from_preview {
            self.reveal_live_block(id, index);
        }
    }

    fn toggle_frontmatter_boolean(
        &mut self,
        id: u64,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.tab(id).and_then(|tab| tab.editor.clone()) else {
            return;
        };
        let source = editor.read(cx).value().to_string();
        let Some(updated) = toggle_markdown_frontmatter_bool(&source, key) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.replace_all(updated, window, cx);
        });
    }

    fn render_footnote_popover(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let popover = self.footnote_popover.clone()?;
        let entity = cx.entity().downgrade();
        let jump_entity = entity.clone();
        let id = self.active_id.unwrap_or_default();
        let body = if popover.text.trim().is_empty() {
            div()
                .text_sm()
                .italic()
                .text_color(cx.theme().muted_foreground)
                .child("未找到脚注定义")
                .into_any_element()
        } else {
            gpui_kit::base::TextView::markdown("kite-footnote-popover-body", popover.text.clone())
                .w_full()
                .text_sm()
                .selectable(true)
                .scrollable(false)
                .into_any_element()
        };
        let card = v_flex()
            .id("kite-footnote-popover")
            .absolute()
            .right(px(28.))
            .bottom(px(48.))
            .w(px(380.))
            .rounded(px(12.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .p(px(14.))
            .gap_2()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().primary)
                            .child(format!("脚注 {}", popover.number)),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("kite-footnote-popover-close")
                            .ghost()
                            .compact()
                            .icon(IconName::X)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.footnote_popover = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(body)
            .child(
                h_flex().justify_end().child(
                    Button::new("kite-footnote-popover-jump")
                        .ghost()
                        .compact()
                        .icon(IconName::ArrowRight)
                        .label("跳转到定义")
                        .on_click(move |_, window, cx| {
                            if let Some(entity) = jump_entity.upgrade() {
                                entity.update(cx, |this, cx| {
                                    this.jump_to_footnote(
                                        id,
                                        popover.identifier.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }
                        }),
                ),
            );
        Some(
            div()
                .id("kite-footnote-overlay")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.footnote_popover = None;
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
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
        self.markdown_format_bar_pressed = false;
        self.footnote_popover = None;
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if !tab.is_markdown() || tab.markdown_layout == layout {
            return;
        }
        if layout == MarkdownLayout::Live {
            let preview_offset = tab.preview_scroll.offset();
            tab.live_scroll.set_offset(preview_offset);
        } else if layout == MarkdownLayout::Preview {
            let live_offset = tab.live_scroll.offset();
            tab.preview_scroll.set_offset(live_offset);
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
            tab.image_view
                .pan_by_scroll(delta.x.as_f32(), delta.y.as_f32());
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn start_video_thumbnail(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(path) = self.tab(id).map(|tab| tab.path.clone()) else {
            return;
        };
        if let Some(tab) = self.tab_mut(id) {
            tab.video_thumbnail = None;
            tab.video_thumbnail_loading = true;
        }
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { load_video_thumbnail(&path, 1280, 720) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.tab_mut(id) {
                    tab.video_thumbnail = result.ok().map(preview_render_image);
                    tab.video_thumbnail_loading = false;
                    cx.notify();
                }
            });
        });
        if let Some(tab) = self.tab_mut(id) {
            tab._video_thumbnail_task = task;
        }
    }

    fn play_video(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(path) = self.tab(id).map(|tab| tab.path.clone()) else {
            return;
        };
        match crate::windows_capability_ui::open_file(&path) {
            Ok(()) => self.notice = Some("已在系统视频播放器中打开".into()),
            Err(error) => self.notice = Some(format!("无法打开视频：{error}").into()),
        }
        cx.notify();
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

    fn render_markdown_preview(
        &self,
        tab: &PreviewTab,
        extensions: gpui_kit::base::MarkdownExtensions,
        cx: &App,
    ) -> AnyElement {
        let source = tab
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).value())
            .unwrap_or_default();
        let visible_source = windows_capability_ui::markdown_preview_source(&source);
        let preview_source: SharedString = if visible_source.len() == source.len() {
            source
        } else {
            visible_source.to_owned().into()
        };
        let scroll = tab.preview_scroll.clone();
        let scroll_for_layout = scroll.clone();
        let base_dir = tab.path.parent().map(Path::to_path_buf);
        let link_base_dir = base_dir.clone();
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
                            gpui_kit::base::TextView::markdown(
                                SharedString::from(format!("preview-md-document-{}", tab.id)),
                                preview_source,
                            )
                            .w_full()
                            .text_sm()
                            .selectable(true)
                            .scrollable(false)
                            .markdown_extensions(extensions)
                            .image_source(markdown_image_source(base_dir))
                            .on_link_click(move |url, _, _, cx| {
                                open_markdown_link(url, link_base_dir.as_deref(), cx)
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

    fn render_live_table(
        &self,
        id: u64,
        block_index: usize,
        block_start: usize,
        source: &str,
        footnotes: &MarkdownFootnoteRegistry,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(table) = parse_markdown_table(source) else {
            return div().w_full().child(source.to_string()).into_any_element();
        };
        let columns = table.headers.len().max(table.alignments.len()).max(1);
        let border = cx.theme().border.opacity(0.72);
        let header_background = cx.theme().muted.opacity(0.22);
        let position = |column: usize| match table
            .alignments
            .get(column)
            .copied()
            .unwrap_or(MarkdownTableAlign::None)
        {
            MarkdownTableAlign::Center => TextAlign::Center,
            MarkdownTableAlign::Right => TextAlign::Right,
            MarkdownTableAlign::None | MarkdownTableAlign::Left => TextAlign::Left,
        };
        let render_cell = |cell: &kite_core::markdown_live::MarkdownTableCell,
                           row: usize,
                           column: usize,
                           header: bool| {
            let mut callbacks = self.markdown_presentation_callbacks(
                id,
                block_start.saturating_add(cell.content_offset),
                cx,
            );
            let footnote_definitions = markdown_footnote_definitions_source(footnotes);
            let render_source = if footnote_definitions.is_empty()
                || !markdown_contains_footnote_reference(&cell.text)
            {
                cell.text.clone()
            } else {
                callbacks.hide_footnote_definitions = true;
                format!("{}\n\n{}", cell.text, footnote_definitions)
            };
            let extensions =
                markdown_extensions(footnotes.clone(), callbacks, cx.theme().mode.is_dark());
            let cell_bounds = Rc::new(RefCell::new(None::<Bounds<Pixels>>));
            let bounds_for_prepaint = cell_bounds.clone();
            let hit_area = canvas(
                move |bounds, _, _| {
                    *bounds_for_prepaint.borrow_mut() = Some(bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0();
            let content = if cell.text.is_empty() {
                div().min_h(px(20.)).text_sm().into_any_element()
            } else {
                gpui_kit::base::TextView::markdown(
                    SharedString::from(format!(
                        "preview-md-table-cell-{id}-{block_index}-{row}-{column}"
                    )),
                    render_source,
                )
                .w_full()
                .text_sm()
                .text_align(position(column))
                .font_weight(if header {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .selectable(false)
                .scrollable(false)
                .markdown_extensions(extensions)
                .into_any_element()
            };
            let text = cell.text.clone();
            let content_offset = cell.content_offset;
            let mut element = div()
                .id(SharedString::from(format!(
                    "preview-md-table-cell-wrap-{id}-{block_index}-{row}-{column}"
                )))
                .relative()
                .flex_1()
                .min_w_0()
                .px_3()
                .py_2()
                .cursor_pointer()
                .hover(move |style| style.bg(cx.theme().primary.opacity(0.07)))
                .when(column + 1 < columns, |this| {
                    this.border_r_1().border_color(border)
                })
                .when(!header, |this| this.border_b_1().border_color(border))
                .child(hit_area)
                .child(content);
            if !self
                .tab(id)
                .is_some_and(|tab| tab.can_edit && !tab.readonly())
            {
                return element.into_any_element();
            }
            element = element.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let cursor = cell_bounds
                    .borrow()
                    .as_ref()
                    .map(|bounds| {
                        let position = event.position();
                        let x = (position.x - bounds.origin.x).as_f32() - 12.0;
                        let y = (position.y - bounds.origin.y).as_f32() - 8.0;
                        content_offset
                            + markdown_cursor_for_visual_point(&text, x, y, 14.0, 21.0, 0.52)
                    })
                    .unwrap_or(content_offset + text.len());
                cx.stop_propagation();
                this.activate_live_block(id, block_index, Some(cursor), window, cx);
            }));
            element.into_any_element()
        };

        let header = h_flex()
            .w_full()
            .items_stretch()
            .bg(header_background)
            .children(
                (0..columns)
                    .map(|column| {
                        let cell = table.headers.get(column).cloned().unwrap_or(
                            kite_core::markdown_live::MarkdownTableCell {
                                text: String::new(),
                                content_offset: 0,
                            },
                        );
                        render_cell(&cell, 0, column, true)
                    })
                    .collect::<Vec<_>>(),
            );
        let rows = table
            .rows
            .iter()
            .enumerate()
            .map(|(row_index, cells)| {
                h_flex()
                    .w_full()
                    .items_stretch()
                    .children((0..columns).map(|column| {
                        let cell = cells.get(column).cloned().unwrap_or(
                            kite_core::markdown_live::MarkdownTableCell {
                                text: String::new(),
                                content_offset: 0,
                            },
                        );
                        render_cell(&cell, row_index + 1, column, false)
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        v_flex()
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(header)
            .children(rows)
            .into_any_element()
    }

    fn render_live_markdown(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        let id = tab.id;
        let scroll = tab.live_scroll.clone();
        let scroll_for_layout = scroll.clone();
        let hover_surface = cx.theme().muted.opacity(0.24);
        let base_dir = tab.path.parent().map(Path::to_path_buf);
        let document_source = tab
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).value())
            .unwrap_or_default();
        let reference_definitions = markdown_reference_definitions(&document_source);
        let footnotes = MarkdownFootnoteRegistry::from_source(&document_source);
        let blocks = tab
            .live_blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                if tab.live_active_block == Some(index)
                    && let Some(editor) = tab.live_editor.as_ref()
                {
                    let source = block.source.clone();
                    let heading = markdown_live_heading(&source);
                    let context_menu_entity = cx.entity().downgrade();
                    let mut editor_element = Editor::new(editor)
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .aria_label(format!("{} Markdown 块编辑器", tab.name));
                    if let Some(heading) = heading {
                        let (scale, line_height) = markdown_heading_metrics(heading.level);
                        let font_size = cx.theme().font_size * 0.875 * scale;
                        let line_pixels = font_size * line_height;
                        let rows =
                            markdown_visual_rows(&source, font_size.as_f32(), 0.56).clamp(1, 24);
                        editor_element = editor_element
                            .font_family(cx.theme().font_family.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(font_size)
                            .line_height(relative(line_height))
                            .h(px(rows as f32 * line_pixels.as_f32() + 16.0))
                            .ml(px(-12.0))
                            .mt(px(-8.0))
                            .mb(px(-8.0));
                    } else {
                        let code = markdown_block_is_code(&source);
                        let font_size = if code {
                            cx.theme().mono_font_size
                        } else {
                            cx.theme().font_size * 0.875
                        };
                        let line_height = 1.5;
                        let rows = markdown_visual_rows(
                            &source,
                            font_size.as_f32(),
                            if code { 0.6 } else { 0.52 },
                        )
                        .clamp(1, 24);
                        let line_pixels = font_size.as_f32() * line_height;
                        editor_element = editor_element
                            .font_family(if code {
                                cx.theme().mono_font_family.clone()
                            } else {
                                cx.theme().font_family.clone()
                            })
                            .text_size(font_size)
                            .line_height(relative(line_height))
                            .h(px(rows as f32 * line_pixels + 16.0))
                            .ml(px(-12.0))
                            .mt(px(-8.0))
                            .mb(px(-8.0));
                    }
                    return v_flex()
                        .id(SharedString::from(format!(
                            "preview-md-live-editor-{id}-{index}"
                        )))
                        .w_full()
                        .px_2()
                        .py_1()
                        .capture_action(cx.listener(move |this, _: &MoveUp, window, cx| {
                            if this.navigate_live_block(id, -1, false, window, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(move |this, _: &MoveDown, window, cx| {
                            if this.navigate_live_block(id, 1, false, window, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(move |this, _: &MoveLeft, window, cx| {
                            if this.navigate_live_block(id, -1, true, window, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(move |this, _: &MoveRight, window, cx| {
                            if this.navigate_live_block(id, 1, true, window, cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_any_mouse_down(cx.listener(
                            |this, event: &MouseDownEvent, _, _| {
                                if event.button == MouseButton::Right {
                                    this.markdown_context_menu_pressed = true;
                                }
                            },
                        ))
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.stop_propagation()))
                        .context_menu(move |mut menu, _, _| {
                            let groups = [
                                &[
                                    MarkdownFormattingCommand::Bold,
                                    MarkdownFormattingCommand::Italic,
                                    MarkdownFormattingCommand::Strikethrough,
                                    MarkdownFormattingCommand::InlineCode,
                                ][..],
                                &[
                                    MarkdownFormattingCommand::Heading2,
                                    MarkdownFormattingCommand::UnorderedList,
                                    MarkdownFormattingCommand::OrderedList,
                                    MarkdownFormattingCommand::TaskList,
                                    MarkdownFormattingCommand::Blockquote,
                                ][..],
                                &[
                                    MarkdownFormattingCommand::CodeBlock,
                                    MarkdownFormattingCommand::Link,
                                    MarkdownFormattingCommand::Image,
                                    MarkdownFormattingCommand::Table,
                                    MarkdownFormattingCommand::ThematicBreak,
                                ][..],
                            ];
                            for (group_index, group) in groups.into_iter().enumerate() {
                                if group_index > 0 {
                                    menu = menu.separator();
                                }
                                for command in group.iter().copied() {
                                    let entity = context_menu_entity.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(command.label())
                                            .icon(markdown_format_icon(command))
                                            .on_click(move |_, window, cx| {
                                                if let Some(entity) = entity.upgrade() {
                                                    entity.update(cx, |this, cx| {
                                                        this.format_markdown_command(
                                                            id, command, window, cx,
                                                        );
                                                    });
                                                }
                                            }),
                                    );
                                }
                            }
                            menu
                        })
                        .child(div().w_full().child(editor_element))
                        .into_any_element();
                }

                let source = block.source.clone();
                let code = markdown_block_is_code(&source);
                let (font_size, line_height, ascii_em) =
                    if let Some(heading) = markdown_live_heading(&source) {
                        let (scale, line_height) = markdown_heading_metrics(heading.level);
                        (
                            (cx.theme().font_size * 0.875 * scale).as_f32(),
                            line_height,
                            0.56,
                        )
                    } else {
                        let font_size = if code {
                            cx.theme().mono_font_size
                        } else {
                            cx.theme().font_size * 0.875
                        };
                        (font_size.as_f32(), 1.5, if code { 0.6 } else { 0.52 })
                    };
                let preview = if source.trim().is_empty() {
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("点击开始编辑 Markdown…")
                        .into_any_element()
                } else if markdown_incomplete_heading(&source) {
                    div()
                        .w_full()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(source.clone())
                        .into_any_element()
                } else if markdown_block_is_table(&source) {
                    self.render_live_table(id, index, block.range.start, &source, &footnotes, cx)
                } else {
                    let mut render_source = source.clone();
                    if !reference_definitions.is_empty() {
                        render_source.push_str("\n\n");
                        render_source.push_str(&reference_definitions);
                    }
                    let mut callbacks =
                        self.markdown_presentation_callbacks(id, block.range.start, cx);
                    if !block_is_footnote_definition(&source)
                        && markdown_contains_footnote_reference(&source)
                    {
                        let footnote_definitions = markdown_footnote_definitions_source(&footnotes);
                        if !footnote_definitions.is_empty() {
                            render_source.push_str("\n\n");
                            render_source.push_str(&footnote_definitions);
                            callbacks.hide_footnote_definitions = true;
                        }
                    }
                    render_live_markdown_preview(
                        id,
                        index,
                        tab.live_revision,
                        render_source,
                        base_dir.clone(),
                        markdown_extensions(
                            footnotes.clone(),
                            callbacks,
                            cx.theme().mode.is_dark(),
                        ),
                    )
                };
                let block_bounds = Rc::new(RefCell::new(None::<Bounds<Pixels>>));
                let bounds_for_prepaint = block_bounds.clone();
                let hit_area = canvas(
                    move |bounds, _, _| {
                        *bounds_for_prepaint.borrow_mut() = Some(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0();
                let mut element = div()
                    .id(SharedString::from(format!(
                        "preview-md-live-block-wrap-{id}-{index}"
                    )))
                    .w_full()
                    .rounded(px(8.))
                    .px_2()
                    .py_1()
                    .child(hit_area)
                    .child(preview);
                if !tab.readonly() {
                    let source_for_click = source.clone();
                    element = element
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover_surface))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            let cursor = block_bounds
                                .borrow()
                                .as_ref()
                                .map(|bounds| {
                                    let position = event.position();
                                    let x = (position.x - bounds.origin.x).as_f32() - 8.0;
                                    let y = (position.y - bounds.origin.y).as_f32() - 4.0;
                                    markdown_cursor_for_visual_point(
                                        &source_for_click,
                                        x,
                                        y,
                                        font_size,
                                        font_size * line_height,
                                        ascii_em,
                                    )
                                })
                                .unwrap_or(source_for_click.len());
                            cx.stop_propagation();
                            this.activate_live_block(id, index, Some(cursor), window, cx);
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
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.finish_live_block_edit(id, window, cx);
                    }))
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
            MarkdownLayout::Preview => {
                let source = tab
                    .editor
                    .as_ref()
                    .map(|editor| editor.read(cx).value())
                    .unwrap_or_default();
                let footnotes = MarkdownFootnoteRegistry::from_source(&source);
                let callbacks = self.markdown_presentation_callbacks(tab.id, 0, cx);
                self.render_markdown_preview(
                    tab,
                    markdown_extensions(footnotes, callbacks, cx.theme().mode.is_dark()),
                    cx,
                )
            }
        }
    }

    fn render_video(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        let id = tab.id;
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let border = cx.theme().border;
        let thumbnail = tab.video_thumbnail.clone();
        let extension = tab
            .path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_uppercase())
            .unwrap_or_else(|| "VIDEO".to_string());
        let byte_len = tab.preview.as_ref().map_or(0, |preview| preview.byte_len);
        let metadata = format!(
            "{extension} · {}",
            windows_capability_ui::format_size_label(byte_len)
        );
        let play_id = id;
        let mut stage = div()
            .id(format!("preview-video-{id}"))
            .relative()
            .w_full()
            .max_w(px(720.))
            .aspect_ratio(16. / 9.)
            .overflow_hidden()
            .rounded_xl()
            .border_1()
            .border_color(border)
            .bg(linear_gradient(
                135.,
                linear_color_stop(rgba(0x16171BCF), 0.),
                linear_color_stop(rgba(0x2A2B30E8), 1.),
            ));
        if let Some(thumbnail) = thumbnail {
            stage = stage.child(
                img(thumbnail)
                    .id(format!("preview-video-thumbnail-{id}"))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
        } else {
            stage = stage.child(
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        Icon::new(IconName::FileVideoCamera)
                            .size(px(72.))
                            .text_color(rgba(0xFFFFFF66)),
                    )
                    .child(div().text_sm().text_color(rgba(0xFFFFFFAA)).child(
                        if tab.video_thumbnail_loading {
                            "正在生成视频预览…"
                        } else {
                            "无法生成缩略图，可直接播放视频"
                        },
                    )),
            );
        }
        stage = stage.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Button::new(format!("preview-video-overlay-play-{id}"))
                        .primary()
                        .rounded_full()
                        .size(px(62.))
                        .p_0()
                        .icon(IconName::Play)
                        .tooltip("播放视频")
                        .accessibility_label("播放视频")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.play_video(play_id, cx)
                        })),
                ),
        );

        v_flex()
            .id(format!("preview-video-scroll-{id}"))
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .justify_center()
            .gap_4()
            .p_6()
            .child(stage)
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(720.))
                    .items_center()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Icon::new(IconName::FileVideoCamera)
                                    .size(px(15.))
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .text_color(foreground)
                                    .child(tab.name.clone()),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child(metadata))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted.opacity(0.78))
                            .child("点击播放将在系统视频播放器中打开。"),
                    )
                    .child(
                        Button::new(format!("preview-video-play-{id}"))
                            .primary()
                            .icon(IconName::Play)
                            .label("播放视频")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.play_video(id, cx)
                            })),
                    ),
            )
            .into_any_element()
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

    fn render_markdown_format_bar(&self, tab: &PreviewTab, cx: &Context<Self>) -> AnyElement {
        let enabled = tab.can_edit
            && (tab.markdown_layout == MarkdownLayout::Source || tab.live_active_block.is_some());
        let id = tab.id;
        h_flex()
            .h(px(34.))
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap_0p5()
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, _| {
                    this.markdown_format_bar_pressed = true;
                }),
            )
            .child(
                div()
                    .mr_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().muted_foreground)
                    .child("Markdown"),
            )
            .children(MarkdownFormattingCommand::ALL.into_iter().map(|command| {
                Button::new(format!("preview-md-format-{id}-{command:?}"))
                    .ghost()
                    .compact()
                    .icon(markdown_format_icon(command))
                    .tooltip(command.label())
                    .accessibility_label(command.label())
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.format_markdown_command(id, command, window, cx)
                    }))
            }))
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
            PreviewKind::Video => self.render_video(tab, cx),
            PreviewKind::Markdown => {
                let content = self.render_markdown(tab, cx);
                if tab.markdown_layout != MarkdownLayout::Preview && tab.can_edit {
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(self.render_markdown_format_bar(tab, cx))
                        .child(content)
                        .into_any_element()
                } else {
                    content
                }
            }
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
        } else if tab.kind() == PreviewKind::Video {
            status = status.child(format!(
                "{} · {}",
                tab.path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| extension.to_ascii_uppercase())
                    .unwrap_or_else(|| "VIDEO".to_string()),
                windows_capability_ui::format_size_label(
                    tab.preview.as_ref().map_or(0, |preview| preview.byte_len)
                )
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
                .id(SharedString::from("preview-window-root-empty"))
                .size_full()
                .bg(cx.theme().background)
                .child(tab_bar)
                .child(centered("没有打开的预览标签。", cx));
        };
        let Some(tab) = self.tab(id) else {
            return v_flex()
                .id(SharedString::from("preview-window-root-missing"))
                .size_full()
                .bg(cx.theme().background)
                .child(tab_bar);
        };
        let toolbar = self.render_toolbar(id, cx);
        let body = self.render_body(tab, cx);
        let status = self.render_status(tab, cx);
        let footnote_popover = self.render_footnote_popover(cx);
        v_flex()
            .id(SharedString::from(format!("preview-window-root-{id}")))
            .relative()
            .key_context("KiteEditor")
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.markdown_format_bar_pressed = false;
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.markdown_context_menu_pressed = false;
                }),
            )
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                if this.indent_markdown_list_at_selection(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &OutdentInline, window, cx| {
                if this.indent_markdown_list_at_selection(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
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
            .on_action(cx.listener(|this, _: &MarkdownBold, window, cx| {
                this.format_active_markdown_command(MarkdownFormattingCommand::Bold, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkdownItalic, window, cx| {
                this.format_active_markdown_command(MarkdownFormattingCommand::Italic, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkdownLink, window, cx| {
                this.format_active_markdown_command(MarkdownFormattingCommand::Link, window, cx);
            }))
            .on_action(cx.listener(|this, _: &MarkdownCodeBlock, window, cx| {
                this.format_active_markdown_command(
                    MarkdownFormattingCommand::CodeBlock,
                    window,
                    cx,
                );
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(tab_bar)
            .child(toolbar)
            .child(body)
            .child(status)
            .when_some(footnote_popover, |this, popover| this.child(popover))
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
            || crate::app::is_video_preview_entry(entry)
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
        PreviewKind::Video => IconName::FileVideoCamera,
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

fn metadata_len(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|metadata| metadata.len())
}

fn load_video_thumbnail(
    path: &Path,
    max_width: u32,
    max_height: u32,
) -> Result<PreviewImageData, String> {
    #[cfg(target_os = "macos")]
    {
        return load_video_thumbnail_macos(path, max_width, max_height);
    }
    #[cfg(target_os = "windows")]
    {
        return load_video_thumbnail_windows(path, max_width, max_height);
    }
    #[allow(unreachable_code)]
    {
        let _ = (path, max_width, max_height);
        Err("当前平台暂不支持视频缩略图".to_string())
    }
}

#[cfg(target_os = "macos")]
fn load_video_thumbnail_macos(
    path: &Path,
    max_width: u32,
    max_height: u32,
) -> Result<PreviewImageData, String> {
    use std::process::Command;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("kite-video-thumb-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("无法创建视频预览目录：{error}"))?;
    let result = (|| -> Result<PreviewImageData, String> {
        let requested = max_width.max(max_height).clamp(256, 1920);
        let output = Command::new("/usr/bin/qlmanage")
            .args([
                "-t",
                "-s",
                &requested.to_string(),
                "-o",
                &directory.to_string_lossy(),
                &path.to_string_lossy(),
            ])
            .output()
            .map_err(|error| format!("无法调用 Quick Look 生成视频预览：{error}"))?;
        if !output.status.success() {
            return Err("Quick Look 未能生成视频预览".to_string());
        }
        let thumbnail_path = std::fs::read_dir(&directory)
            .map_err(|error| format!("无法读取视频预览目录：{error}"))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|candidate| candidate.extension().and_then(|value| value.to_str()) == Some("png"))
            .ok_or_else(|| "Quick Look 未返回视频缩略图".to_string())?;
        let image =
            image::open(&thumbnail_path).map_err(|error| format!("无法解码视频缩略图：{error}"))?;
        let image = if image.width() > max_width || image.height() > max_height {
            image.resize(
                max_width.max(1),
                max_height.max(1),
                image::imageops::FilterType::Triangle,
            )
        } else {
            image
        };
        let mut rgba = image.into_rgba8();
        for pixel in rgba.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Ok(PreviewImageData {
            width: rgba.width(),
            height: rgba.height(),
            bgra: rgba.into_raw(),
        })
    })();
    let _ = std::fs::remove_dir_all(&directory);
    result
}

#[cfg(target_os = "windows")]
fn load_video_thumbnail_windows(
    path: &Path,
    max_width: u32,
    max_height: u32,
) -> Result<PreviewImageData, String> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
    };
    use windows::core::HSTRING;

    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let result = (|| -> Result<PreviewImageData, String> {
        let path_text = HSTRING::from(path.to_string_lossy().into_owned());
        let factory: IShellItemImageFactory = unsafe {
            SHCreateItemFromParsingName(&path_text, None)
                .map_err(|error| format!("无法创建视频缩略图请求：{error}"))?
        };
        let bitmap: HBITMAP = unsafe {
            factory
                .GetImage(
                    SIZE {
                        cx: max_width.max(1).min(i32::MAX as u32) as i32,
                        cy: max_height.max(1).min(i32::MAX as u32) as i32,
                    },
                    SIIGBF_THUMBNAILONLY,
                )
                .map_err(|error| format!("Windows 未能生成视频缩略图：{error}"))?
        };
        let mut header = BITMAP::default();
        let read = unsafe {
            GetObjectW(
                HGDIOBJ(bitmap.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut header as *mut _ as *mut core::ffi::c_void),
            )
        };
        if read == 0 || header.bmWidth <= 0 || header.bmHeight <= 0 {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            return Err("Windows 返回了无效的视频缩略图".to_string());
        }
        let width = header.bmWidth;
        let height = header.bmHeight;
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "视频缩略图尺寸过大".to_string())?;
        let device = unsafe { CreateCompatibleDC(None) };
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: byte_len as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; byte_len];
        let lines = unsafe {
            GetDIBits(
                device,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
                &mut info,
                DIB_RGB_COLORS,
            )
        };
        unsafe {
            let _ = DeleteDC(device);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        if lines == 0 {
            return Err("Windows 无法读取视频缩略图像素".to_string());
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(PreviewImageData {
            width: width as u32,
            height: height as u32,
            bgra: pixels,
        })
    })();
    if initialized {
        unsafe { CoUninitialize() };
    }
    result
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
    base_dir: Option<PathBuf>,
    extensions: gpui_kit::base::MarkdownExtensions,
) -> AnyElement {
    let link_base_dir = base_dir.clone();
    gpui_kit::base::TextView::markdown(
        SharedString::from(format!("preview-md-live-block-{id}-{revision}-{index}")),
        source,
    )
    .w_full()
    .text_sm()
    .selectable(true)
    .scrollable(false)
    .markdown_extensions(extensions)
    .image_source(markdown_image_source(base_dir))
    .on_link_click(move |url, _, _, cx| {
        open_markdown_link(url, link_base_dir.as_deref(), cx);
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
        ImageViewState, MarkdownLayout, PreviewOpenTarget, display_language,
        should_open_in_preview_window,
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
    fn image_scroll_matches_gpui_content_offset_convention() {
        let mut view = ImageViewState::default();
        view.pan_by_scroll(3.0, 12.0);
        assert!(!view.fit);
        assert_eq!(view.pan_x, 3.0);
        assert_eq!(view.pan_y, 12.0);

        view.pan_by_scroll(-1.5, -4.0);
        assert_eq!(view.pan_x, 1.5);
        assert_eq!(view.pan_y, 8.0);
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
            "C:/clip.mp4",
            "mp4",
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
