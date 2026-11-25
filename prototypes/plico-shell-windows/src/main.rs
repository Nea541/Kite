macro_rules! shell_text {
    ($ui:expr, $value:expr) => {
        text($ui, $value).min_width(1.)
    };
}
use plico::prelude::*;
use plico_desktop::{NativeApp, Source};
use plico_dev::App;
use std::env;
use std::fs;
use std::path::PathBuf;

const FOLDER: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/></svg>"#,
);
const FILE: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Z"/><path d="M14 2v6h6"/></svg>"#,
);
const SEARCH: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/></svg>"#,
);
const STAR: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m12 2 3.1 6.3 6.9 1-5 4.9 1.2 6.8L12 17.8 5.8 21l1.2-6.8-5-4.9 6.9-1Z"/></svg>"#,
);
const PLUS: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"/></svg>"#,
);
const REFRESH: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 11a8 8 0 0 0-14.8-3L3 11"/><path d="M3 5v6h6"/><path d="M4 13a8 8 0 0 0 14.8 3L21 13"/><path d="M21 19v-6h-6"/></svg>"#,
);
const SETTINGS: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Z"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1-1.7 1.7-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V20h-2.4v-.2a1.7 1.7 0 0 0-1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1-1.7-1.7.1-.1A1.7 1.7 0 0 0 8.6 15a1.7 1.7 0 0 0-1.5-1H7v-2.4h.1a1.7 1.7 0 0 0 1.5-1 1.7 1.7 0 0 0-.3-1.9l-.1-.1 1.7-1.7.1.1a1.7 1.7 0 0 0 1.9.3 1.7 1.7 0 0 0 1-1.5V5h2.4v.2a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1 1.7 1.7-.1.1a1.7 1.7 0 0 0-.3 1.9 1.7 1.7 0 0 0 1.5 1h.2v2.4h-.2a1.7 1.7 0 0 0-1.5 1Z"/></svg>"#,
);
const WIND: SvgAsset = SvgAsset::new(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8h11a3 3 0 1 0-3-3"/><path d="M3 12h15a3 3 0 1 1-3 3"/><path d="M3 16h8"/></svg>"#,
);

#[derive(Clone, Debug, PartialEq, Eq)]
enum EntryKind {
    Folder,
    File,
}

#[derive(Clone, Debug)]
struct FileEntry {
    name: String,
    kind: EntryKind,
    size: String,
}

impl FileEntry {
    fn is_folder(&self) -> bool {
        self.kind == EntryKind::Folder
    }
}

struct KiteShell {
    dark: bool,
    clear: bool,
    compact: bool,
    opaque: bool,
    islands: bool,
    selected: usize,
    tab: usize,
    files: Vec<FileEntry>,
}

impl Default for KiteShell {
    fn default() -> Self {
        let files = load_fixture_files();
        let selected = 3.min(files.len().saturating_sub(1));
        Self {
            dark: false,
            clear: false,
            compact: false,
            opaque: false,
            islands: false,
            selected,
            tab: 0,
            files,
        }
    }
}

impl App for KiteShell {
    fn theme(&self) -> Theme {
        let mut theme = if self.dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        if self.compact {
            theme.metrics = Metrics::compact();
        }
        theme
    }

    fn show(&mut self, ui: &mut UiContext<'_>) {
        let glass = self.glass();
        row(ui)
            .width_percent(100.)
            .height_percent(100.)
            .box_sizing(BoxSizing::BorderBox)
            .position(Position::Relative)
            .align(Align::Stretch)
            .children(|ui| {
                self.backdrop(ui);
                row(ui)
                    .width_percent(100.)
                    .height_percent(100.)
                    .box_sizing(BoxSizing::BorderBox)
                    .padding(12.)
                    .gap(10.)
                    .align(Align::Stretch)
                    .children(|ui| {
                        self.sidebar(ui, glass);
                        column(ui)
                            .grow(1.)
                            .min_width(0.)
                            .height_percent(100.)
                            .min_height(0.)
                            .box_sizing(BoxSizing::BorderBox)
                            .gap(10.)
                            .children(|ui| {
                                self.toolbar(ui, glass);
                                self.content(ui, self.content_glass());
                                self.status_bar(ui, self.content_glass());
                            });
                    });
            });
    }
}

impl KiteShell {
    fn glass(&self) -> LiquidGlass {
        let mut glass = if self.clear {
            LiquidGlass {
                clarity: 0.0,
                frost: 0.35,
                tint_opacity: 0.0,
                refraction: 1.8,
                saturation: 1.1,
                rim: 0.8,
                bevel: 64.0,
                ..LiquidGlass::clear()
            }
        } else {
            LiquidGlass {
                clarity: 0.0,
                frost: 1.0,
                tint_opacity: 0.05,
                refraction: 4.0,
                saturation: 1.5,
                rim: 1.0,
                bevel: 96.0,
                ..LiquidGlass::regular()
            }
        };
        glass = glass.validated();
        glass.tint = if self.dark {
            Color::Literal(0x9fc4ff)
        } else {
            Color::Literal(0x8fb8ff)
        };
        if self.opaque {
            glass.enabled = false;
        }
        glass
    }

    fn content_glass(&self) -> LiquidGlass {
        let mut glass = self.glass();
        glass.clarity = 0.1;
        glass.frost = if self.clear { 0.5 } else { 0.82 };
        glass.tint_opacity = if self.clear { 0.04 } else { 0.16 };
        glass.refraction = if self.clear { 1.4 } else { 2.2 };
        glass.saturation = 1.2;
        glass.rim = 0.7;
        glass.bevel = 56.0;
        glass
    }

    fn backdrop(&self, ui: &mut UiContext<'_>) {
        let base = if self.dark {
            Color::Literal(0x090d15)
        } else {
            Color::Literal(0xf1f5fb)
        };
        let orange = if self.dark {
            Color::Literal(0x9a4b2c)
        } else {
            Color::Literal(0xff8a5b)
        };
        let blue = if self.dark {
            Color::Literal(0x19365a)
        } else {
            Color::Literal(0x8db8ff)
        };
        column(ui)
            .absolute(0., 0.)
            .width_percent(100.)
            .height_percent(100.)
            .background(base)
            .children(|ui| {
                column(ui)
                    .absolute(-120., -140.)
                    .width(620.)
                    .height(620.)
                    .radius(310.)
                    .background(orange)
                    .opacity(if self.dark { 0.24 } else { 0.18 })
                    .end();
                column(ui)
                    .absolute(620., 280.)
                    .width(820.)
                    .height(820.)
                    .radius(410.)
                    .background(blue)
                    .opacity(if self.dark { 0.28 } else { 0.18 })
                    .end();
                column(ui)
                    .absolute(280., 520.)
                    .width(540.)
                    .height(18.)
                    .radius(9.)
                    .background(Color::Literal(0xffffff))
                    .opacity(if self.dark { 0.06 } else { 0.22 })
                    .end();
                column(ui)
                    .absolute(180., 560.)
                    .width(880.)
                    .height(1.)
                    .background(Color::Literal(0xffffff))
                    .opacity(if self.dark { 0.08 } else { 0.18 })
                    .end();
                column(ui)
                    .absolute(760., 80.)
                    .width(1.)
                    .height(760.)
                    .background(Color::Literal(0xffffff))
                    .opacity(if self.dark { 0.04 } else { 0.10 })
                    .end();
            });
    }

    fn sidebar(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        column(ui)
            .width(218.)
            .height_percent(100.)
            .min_height(0.)
            .box_sizing(BoxSizing::BorderBox)
            .padding(12.)
            .gap(12.)
            .material(glass)
            .elevation(Elevation::PANEL)
            .children(|ui| {
                row(ui)
                    .height(42.)
                    .gap(10.)
                    .align(Align::Center)
                    .children(|ui| {
                        column(ui)
                            .width(30.)
                            .height(30.)
                            .radius(10.)
                            .background(Color::Accent)
                            .align(Align::Center)
                            .justify(Justify::Center)
                            .children(|ui| {
                                svg(ui, &WIND).size(17., 17.).color(Color::OnAccent);
                            });
                        column(ui).gap(1.).children(|ui| {
                            shell_text!(ui, "Kite").font_size(15).weight(700);
                            shell_text!(ui, "Plico shell lab")
                                .font_size(10)
                                .color(Color::Muted);
                        });
                    });
                divider(ui);
                shell_text!(ui, "位置")
                    .font_size(10)
                    .weight(650)
                    .color(Color::Muted);
                let _ = nav_item(ui, "个人", &FOLDER, true, glass);
                let _ = nav_item(ui, "桌面", &FOLDER, false, glass);
                let _ = nav_item(ui, "文稿", &FOLDER, false, glass);
                let _ = nav_item(ui, "下载", &FOLDER, false, glass);
                shell_text!(ui, "收藏")
                    .font_size(10)
                    .weight(650)
                    .color(Color::Muted);
                let _ = nav_item(ui, "Kite", &STAR, false, glass);
                let _ = nav_item(ui, "Design system", &STAR, false, glass);
                column(ui).grow(1.).end();
                divider(ui);
                row(ui)
                    .height(34.)
                    .padding_x(8.)
                    .radius(9.)
                    .material(LiquidGlass::clear())
                    .align(Align::Center)
                    .gap(8.)
                    .children(|ui| {
                        svg(ui, &SETTINGS).size(14., 14.).color(Color::Muted);
                        shell_text!(ui, "设置")
                            .font_size(12)
                            .color(Color::Muted)
                            .grow(1.);
                        shell_text!(ui, "⌘,").font_size(10).color(Color::Muted);
                    });
            });
    }

    fn toolbar(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        if self.islands {
            self.island_toolbar(ui, glass);
        } else {
            self.continuous_toolbar(ui, glass);
        }
    }

    fn continuous_toolbar(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        row(ui)
            .height(58.)
            .shrink(0.)
            .padding_x(10.)
            .gap(8.)
            .radius(16.)
            .material(glass)
            .elevation(Elevation::CONTROL)
            .children(|ui| {
                self.tab_strip(ui, glass);
                self.path_strip(ui, glass);
                self.actions(ui);
            });
    }

    fn island_toolbar(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        row(ui).height(58.).shrink(0.).gap(8.).children(|ui| {
            row(ui)
                .height(58.)
                .padding_x(10.)
                .radius(16.)
                .material(glass)
                .elevation(Elevation::CONTROL)
                .children(|ui| self.tab_strip(ui, glass));
            row(ui)
                .grow(1.)
                .min_width(0.)
                .height(58.)
                .padding_x(10.)
                .radius(16.)
                .material(glass)
                .elevation(Elevation::CONTROL)
                .children(|ui| self.path_strip(ui, glass));
            row(ui)
                .height(58.)
                .padding_x(8.)
                .radius(16.)
                .material(glass)
                .elevation(Elevation::CONTROL)
                .children(|ui| self.actions(ui));
        });
    }

    fn tab_strip(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        row(ui).gap(4.).align(Align::Center).children(|ui| {
            for (index, label) in ["Home", "Design", "Screens"].iter().enumerate() {
                ui.keyed(index as u64, |ui| {
                    if tab_button(ui, label, self.tab == index, glass) {
                        self.tab = index;
                    }
                });
            }
            icon_button(ui, &PLUS, "New tab");
        });
    }

    fn path_strip(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        row(ui)
            .grow(1.)
            .min_width(0.)
            .height(34.)
            .padding_x(11.)
            .radius(10.)
            .material(glass)
            .align(Align::Center)
            .gap(7.)
            .children(|ui| {
                svg(ui, &FOLDER).size(14., 14.).color(Color::Muted);
                shell_text!(ui, "Kite").font_size(12).color(Color::Muted);
                shell_text!(ui, "/").font_size(12).color(Color::Muted);
                shell_text!(ui, "Design").font_size(12).weight(650);
                shell_text!(ui, "/").font_size(12).color(Color::Muted);
                shell_text!(ui, "Liquid Glass")
                    .font_size(12)
                    .color(Color::Muted)
                    .grow(1.);
                shell_text!(ui, "⌘L").font_size(10).color(Color::Muted);
            });
    }

    fn actions(&mut self, ui: &mut UiContext<'_>) {
        row(ui).gap(4.).align(Align::Center).children(|ui| {
            icon_button(ui, &SEARCH, "Search");
            if ui.viewport_width() >= 1650. {
                icon_button(ui, &STAR, "Favorite");
                icon_button(ui, &REFRESH, "Refresh");
                row(ui)
                    .height(32.)
                    .padding_x(4.)
                    .radius(9.)
                    .material(LiquidGlass::clear())
                    .gap(2.)
                    .align(Align::Center)
                    .children(|ui| {
                        if mode_button(ui, "Regular", !self.clear) {
                            self.clear = false;
                        }
                        if mode_button(ui, "Clear", self.clear) {
                            self.clear = true;
                        }
                    });
            }
            if icon_button(ui, &SETTINGS, "Toggle density") {
                self.compact = !self.compact;
            }
            if icon_button(
                ui,
                if self.dark { &STAR } else { &WIND },
                "Toggle appearance",
            ) {
                self.dark = !self.dark;
            }
            if icon_button(ui, &WIND, "Toggle glass fallback") {
                self.opaque = !self.opaque;
            }
        });
    }

    fn content(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        let files = self.files.clone();
        let selected = self.selected;
        grid(ui)
            .grow(1.)
            .width_percent(100.)
            .height(0.)
            .min_height(0.)
            .grid_columns([fr(1.), Track::Px(320.)])
            .grid_rows([fr(1.)])
            .gap(10.)
            .children(|ui| {
                Self::column_browser(ui, &files, &mut self.selected, glass);
                Self::preview(ui, files.get(selected), self.dark, glass);
            });
    }

    fn column_browser(
        ui: &mut UiContext<'_>,
        files: &[FileEntry],
        selected: &mut usize,
        glass: LiquidGlass,
    ) {
        let column_count: usize = if ui.viewport_width() >= 1450. {
            4
        } else if ui.viewport_width() >= 1050. {
            3
        } else {
            2
        };
        let selected_column = column_count.saturating_sub(2);
        let tracks = vec![fr(1.); column_count];
        grid(ui)
            .width_percent(100.)
            .height_percent(100.)
            .min_width(0.)
            .min_height(0.)
            .grid_columns(tracks)
            .grid_rows([fr(1.)])
            .gap(8.)
            .children(|ui| {
                for column_index in 0..column_count {
                    ui.keyed(column_index as u64, |ui| {
                        column(ui)
                            .width_percent(100.)
                            .height_percent(100.)
                            .min_height(0.)
                            .box_sizing(BoxSizing::BorderBox)
                            .material(glass)
                            .border(0.5, Color::Border)
                            .radius(18.)
                            .clip(true)
                            .children(|ui| {
                                row(ui)
                                    .height(38.)
                                    .shrink(0.)
                                    .padding_x(10.)
                                    .material(LiquidGlass::clear())
                                    .align(Align::Center)
                                    .gap(7.)
                                    .children(|ui| {
                                        svg(ui, &FOLDER).size(14., 14.).color(Color::Accent);
                                        shell_text!(
                                            ui,
                                            [
                                                "Home",
                                                "Design",
                                                "Components",
                                                "Liquid Glass",
                                                "Assets",
                                            ][column_index.min(4)]
                                        )
                                        .width(120.)
                                        .font_size(11)
                                        .weight(650)
                                        .grow(1.);
                                        shell_text!(ui, "24").font_size(10).color(Color::Muted);
                                    });
                                column(ui)
                                    .grow(1.)
                                    .min_height(0.)
                                    .scroll_y(true)
                                    .padding(5.)
                                    .gap(2.)
                                    .children(|ui| {
                                        for (index, entry) in files.iter().enumerate() {
                                            ui.keyed(index as u64, |ui| {
                                                let is_selected = column_index == selected_column
                                                    && *selected == index;
                                                if file_row(ui, entry, is_selected, glass) {
                                                    *selected = index;
                                                }
                                            });
                                        }
                                    });
                            });
                    });
                }
            });
    }

    fn preview(ui: &mut UiContext<'_>, entry: Option<&FileEntry>, dark: bool, glass: LiquidGlass) {
        let preview_glass = if glass.enabled {
            LiquidGlass::lens()
        } else {
            glass
        };
        let floating_glass = if glass.enabled {
            LiquidGlass::clear()
        } else {
            glass
        };
        let name = entry.map_or("README.md", |entry| entry.name.as_str());
        let size = entry.map_or("-", |entry| entry.size.as_str());
        let kind = entry.map_or("文件", |entry| {
            if entry.is_folder() {
                "文件夹"
            } else {
                "文件"
            }
        });
        column(ui)
            .width_percent(100.)
            .height_percent(100.)
            .min_height(0.)
            .box_sizing(BoxSizing::BorderBox)
            .material(glass)
            .border(0.5, Color::Border)
            .radius(18.)
            .clip(true)
            .children(|ui| {
                row(ui)
                    .height(38.)
                    .shrink(0.)
                    .padding_x(10.)
                    .material(LiquidGlass::clear())
                    .align(Align::Center)
                    .gap(7.)
                    .children(|ui| {
                        svg(ui, &FILE).size(14., 14.).color(Color::Accent);
                        shell_text!(ui, "Preview")
                            .font_size(11)
                            .weight(650)
                            .grow(1.);
                        icon_button(ui, &WIND, "Close preview");
                    });
                column(ui)
                    .grow(1.)
                    .min_height(0.)
                    .padding(10.)
                    .gap(10.)
                    .children(|ui| {
                        column(ui)
                            .height(190.)
                            .shrink(0.)
                            .radius(14.)
                            .material(preview_glass)
                            .position(Position::Relative)
                            .clip(true)
                            .children(|ui| {
                                column(ui)
                                    .absolute(-40., -70.)
                                    .width(220.)
                                    .height(220.)
                                    .radius(110.)
                                    .background(Color::Accent)
                                    .opacity(if dark { 0.20 } else { 0.14 })
                                    .end();
                                column(ui)
                                    .absolute(150., 100.)
                                    .width(180.)
                                    .height(180.)
                                    .radius(90.)
                                    .background(Color::Literal(0xffffff))
                                    .opacity(if dark { 0.08 } else { 0.42 })
                                    .end();
                                column(ui)
                                    .absolute(0., 0.)
                                    .width_percent(100.)
                                    .height_percent(100.)
                                    .align(Align::Center)
                                    .justify(Justify::Center)
                                    .children(|ui| {
                                        svg(ui, &FILE)
                                            .size(46., 46.)
                                            .color(Color::Accent)
                                            .opacity(0.75);
                                    });
                                row(ui)
                                    .absolute(10., 10.)
                                    .height(28.)
                                    .padding_x(9.)
                                    .radius(14.)
                                    .material(floating_glass)
                                    .align(Align::Center)
                                    .gap(6.)
                                    .children(|ui| {
                                        svg(ui, &WIND).size(12., 12.).color(Color::Foreground);
                                        shell_text!(ui, "Clear glass").font_size(10).weight(600);
                                    });
                                column(ui)
                                    .absolute(20., 78.)
                                    .width(250.)
                                    .height(1.)
                                    .background(Color::Accent)
                                    .opacity(0.35)
                                    .end();
                                column(ui)
                                    .absolute(20., 106.)
                                    .width(190.)
                                    .height(1.)
                                    .background(Color::Accent)
                                    .opacity(0.22)
                                    .end();
                                column(ui)
                                    .absolute(20., 134.)
                                    .width(220.)
                                    .height(1.)
                                    .background(Color::Accent)
                                    .opacity(0.16)
                                    .end();
                            });
                        shell_text!(ui, name).font_size(13).weight(650).grow(1.);
                        shell_text!(ui, format!("{} - {}", size, kind))
                            .font_size(10)
                            .color(Color::Muted);
                        divider(ui);
                        metadata_row(ui, "Created", "Today, 10:42");
                        metadata_row(ui, "Modified", "Today, 11:08");
                        metadata_row(ui, "Kind", kind);
                        metadata_row(ui, "Location", "Design / Assets");
                        column(ui).grow(1.).end();
                        row(ui).gap(6.).children(|ui| {
                            let _ = button(ui).text("Open").primary().material(glass).clicked();
                            let _ = button(ui).text("Reveal").ghost().material(glass).clicked();
                            let _ = button(ui).text("Share").ghost().material(glass).clicked();
                        });
                    });
            });
    }

    fn status_bar(&mut self, ui: &mut UiContext<'_>, glass: LiquidGlass) {
        row(ui)
            .height(34.)
            .shrink(0.)
            .padding_x(11.)
            .gap(8.)
            .radius(12.)
            .material(glass)
            .border(0.5, Color::Border)
            .align(Align::Center)
            .children(|ui| {
                svg(ui, &WIND).size(13., 13.).color(Color::Accent);
                shell_text!(
                    ui,
                    format!("{} 个分栏 · {} 个项目 · 1.8 GB", 4, self.files.len())
                )
                .font_size(10)
                .color(Color::Muted)
                .grow(1.);
                status_badge(ui, "Git", Color::Success);
                status_badge(ui, "SVN", Color::Muted);
                shell_text!(ui, "Plico wgpu")
                    .font_size(10)
                    .color(Color::Muted);
            });
    }
}

fn nav_item(
    ui: &mut UiContext<'_>,
    label: &str,
    icon: &SvgAsset,
    selected: bool,
    glass: LiquidGlass,
) -> bool {
    let mut item = button_base(ui, label)
        .height(34.)
        .padding_x(8.)
        .radius(9.)
        .selected(selected)
        .hover_background(Color::ControlHover)
        .pressed_background(Color::ControlPressed)
        .transition(120);
    if selected {
        item = item.material(LiquidGlass {
            tint: Color::Accent,
            tint_opacity: 0.18,
            ..glass
        });
    }
    item.children(|ui| {
        row(ui).gap(9.).align(Align::Center).children(|ui| {
            svg(ui, icon).size(15., 15.).color(if selected {
                Color::Accent
            } else {
                Color::Muted
            });
            shell_text!(ui, label)
                .font_size(12)
                .weight(if selected { 650 } else { 450 })
                .color(if selected {
                    Color::Foreground
                } else {
                    Color::Muted
                });
        });
    })
    .response
    .clicked()
}

fn tab_button(ui: &mut UiContext<'_>, label: &str, selected: bool, glass: LiquidGlass) -> bool {
    let mut tab = button_base(ui, label)
        .height(32.)
        .min_width(56.)
        .padding_x(10.)
        .radius(9.)
        .selected(selected)
        .hover_background(Color::ControlHover)
        .pressed_background(Color::ControlPressed)
        .transition(120);
    if selected {
        tab = tab.material(LiquidGlass {
            tint: Color::Accent,
            tint_opacity: 0.18,
            ..glass
        });
    }
    tab.children(|ui| {
        row(ui)
            .width(56.)
            .gap(6.)
            .align(Align::Center)
            .children(|ui| {
                column(ui)
                    .width(6.)
                    .height(6.)
                    .radius(3.)
                    .background(if selected {
                        Color::Accent
                    } else {
                        Color::Muted
                    })
                    .opacity(0.8)
                    .end();
                shell_text!(ui, label)
                    .width(44.)
                    .font_size(11)
                    .weight(if selected { 650 } else { 500 })
                    .color(if selected {
                        Color::Foreground
                    } else {
                        Color::Muted
                    });
            });
    })
    .response
    .clicked()
}

fn icon_button(ui: &mut UiContext<'_>, icon: &SvgAsset, label: &str) -> bool {
    button_base(ui, label)
        .width(32.)
        .height(32.)
        .radius(9.)
        .hover_background(Color::ControlHover)
        .pressed_background(Color::ControlPressed)
        .transition(120)
        .children(|ui| {
            svg(ui, icon).size(14., 14.).color(Color::Foreground);
        })
        .response
        .clicked()
}

fn mode_button(ui: &mut UiContext<'_>, label: &str, selected: bool) -> bool {
    let mut button = button_base(ui, label)
        .height(24.)
        .padding_x(7.)
        .radius(7.)
        .selected(selected)
        .transition(120);
    if selected {
        button = button.material(LiquidGlass::clear());
    }
    button
        .children(|ui| {
            shell_text!(ui, label)
                .font_size(9)
                .weight(if selected { 650 } else { 500 })
                .color(if selected {
                    Color::Foreground
                } else {
                    Color::Muted
                });
        })
        .response
        .clicked()
}

fn file_row(ui: &mut UiContext<'_>, entry: &FileEntry, selected: bool, glass: LiquidGlass) -> bool {
    let mut item = button_base(ui, entry.name.as_str())
        .height(30.)
        .padding_x(7.)
        .radius(8.)
        .selected(selected)
        .hover_background(Color::ControlHover)
        .pressed_background(Color::ControlPressed)
        .transition(100);
    if selected {
        item = item.material(LiquidGlass {
            tint: Color::Accent,
            tint_opacity: 0.18,
            ..glass
        });
    }
    item.children(|ui| {
        row(ui).gap(7.).align(Align::Center).children(|ui| {
            svg(ui, if entry.is_folder() { &FOLDER } else { &FILE })
                .size(14., 14.)
                .color(if entry.is_folder() {
                    Color::Accent
                } else {
                    Color::Muted
                });
            shell_text!(ui, entry.name.as_str())
                .font_size(11)
                .weight(if selected { 650 } else { 450 })
                .color(Color::Foreground)
                .grow(1.);
            shell_text!(ui, entry.size.as_str())
                .font_size(9)
                .color(Color::Muted);
        });
    })
    .response
    .clicked()
}

fn divider(ui: &mut UiContext<'_>) {
    column(ui)
        .height(1.)
        .background(Color::Border)
        .opacity(0.7)
        .end();
}

fn status_badge(ui: &mut UiContext<'_>, label: &str, color: Color) {
    row(ui)
        .height(18.)
        .padding_x(6.)
        .radius(9.)
        .background(color)
        .align(Align::Center)
        .children(|ui| {
            shell_text!(ui, label)
                .font_size(9)
                .weight(650)
                .color(Color::OnAccent);
        });
}

fn metadata_row(ui: &mut UiContext<'_>, label: &str, value: &str) {
    row(ui)
        .height(24.)
        .gap(8.)
        .align(Align::Center)
        .children(|ui| {
            shell_text!(ui, label)
                .font_size(10)
                .color(Color::Muted)
                .width(68.);
            shell_text!(ui, value)
                .font_size(10)
                .color(Color::Foreground)
                .grow(1.);
        });
}

fn load_fixture_files() -> Vec<FileEntry> {
    let root = env::var_os("KITE_PLICO_FIXTURE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let mut entries = Vec::new();
    if let Ok(read_dir) = fs::read_dir(&root) {
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "target" {
                continue;
            }
            let kind = if entry
                .file_type()
                .map(|file_type| file_type.is_dir())
                .unwrap_or(false)
            {
                EntryKind::Folder
            } else {
                EntryKind::File
            };
            let size = if kind == EntryKind::Folder {
                "-".to_string()
            } else {
                entry
                    .metadata()
                    .map(|metadata| human_size(metadata.len()))
                    .unwrap_or_else(|_| "-".to_string())
            };
            entries.push(FileEntry { name, kind, size });
        }
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    if entries.is_empty() {
        fallback_files()
    } else {
        entries.truncate(14);
        entries
    }
}

fn fallback_files() -> Vec<FileEntry> {
    [
        ("apps", EntryKind::Folder, "-"),
        ("assets", EntryKind::Folder, "-"),
        ("docs", EntryKind::Folder, "-"),
        ("prototypes", EntryKind::Folder, "-"),
        ("src", EntryKind::Folder, "-"),
        ("Cargo.toml", EntryKind::File, "2 KB"),
        ("Cargo.lock", EntryKind::File, "84 KB"),
        ("README.md", EntryKind::File, "12 KB"),
        ("LICENSE", EntryKind::File, "1 KB"),
    ]
    .into_iter()
    .map(|(name, kind, size)| FileEntry {
        name: name.to_string(),
        kind,
        size: size.to_string(),
    })
    .collect()
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut shell = KiteShell::default();
    let mut capture_path = None;
    let mut width = 1800u32;
    let mut height = 1000u32;
    let mut scale = 1.0f64;
    let args = env::args().skip(1).collect::<Vec<_>>();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--clear" => shell.clear = true,
            "--dark" => shell.dark = true,
            "--compact" => shell.compact = true,
            "--opaque" => shell.opaque = true,
            "--islands" => shell.islands = true,
            "--capture" => {
                index += 1;
                capture_path = args.get(index).cloned();
            }
            "--width" => {
                index += 1;
                if let Some(value) = args.get(index) {
                    width = value.parse()?;
                }
            }
            "--height" => {
                index += 1;
                if let Some(value) = args.get(index) {
                    height = value.parse()?;
                }
            }
            "--scale" => {
                index += 1;
                if let Some(value) = args.get(index) {
                    scale = value.parse()?;
                }
            }
            _ => {}
        }
        index += 1;
    }

    if let Some(path) = capture_path {
        let mut source = Source::new(NativeApp(shell));
        plico_desktop::capture(&mut source)
            .size(width, height)
            .scale(scale)
            .write_png(path)?;
        return Ok(());
    }

    plico_desktop::run_with_options(
        shell,
        plico_desktop::WindowOptions::new()
            .title("Kite × Plico — Windows Shell Lab")
            .initial_inner_size(800, 600)
            .min_inner_size(980, 640),
    )?;
    Ok(())
}
