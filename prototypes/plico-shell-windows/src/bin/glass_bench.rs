use plico::prelude::*;
use plico_desktop::{NativeApp, Source};
use plico_dev::App;
use std::env;

struct GlassBench;

impl App for GlassBench {
    fn show(&mut self, ui: &mut UiContext<'_>) {
        column(ui)
            .width_percent(100.)
            .height_percent(100.)
            .background(Color::Literal(0x09111f))
            .padding(48.)
            .gap(24.)
            .children(|ui| {
                for (x, y, color) in [
                    (20., 60., 0xf28a5b),
                    (360., 160., 0x4a9bd9),
                    (700., 40., 0x8cc7a4),
                    (520., 480., 0x8d7cf6),
                ] {
                    ui.keyed(color as u64, |ui| {
                        column(ui)
                            .absolute(x, y)
                            .width(360.)
                            .height(360.)
                            .radius(180.)
                            .background(Color::Literal(color))
                            .opacity(0.85)
                            .end();
                    });
                }
                column(ui)
                    .width(680.)
                    .height(460.)
                    .padding(30.)
                    .gap(18.)
                    .radius(30.)
                    .material(LiquidGlass {
                        clarity: 0.0,
                        frost: 1.0,
                        tint_opacity: 0.05,
                        refraction: 4.0,
                        saturation: 1.5,
                        rim: 1.0,
                        bevel: 96.0,
                        ..LiquidGlass::regular()
                    })
                    .elevation(Elevation::OVERLAY)
                    .children(|ui| {
                        text(ui, "Plico Liquid Glass bench")
                            .font_size(32)
                            .weight(750);
                        text(
                            ui,
                            "High-contrast backdrop, one glass pane, sharp foreground.",
                        )
                        .font_size(15)
                        .color(Color::Muted);
                        column(ui).grow(1.).end();
                        row(ui).gap(10.).children(|ui| {
                            let _ = button(ui).text("Primary").primary().clicked();
                            let _ = button(ui).text("Secondary").clicked();
                        });
                    });
            });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut capture = None;
    let args = env::args().skip(1).collect::<Vec<_>>();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--capture" {
            index += 1;
            capture = args.get(index).cloned();
        }
        index += 1;
    }
    if let Some(path) = capture {
        let mut source = Source::new(NativeApp(GlassBench));
        plico_desktop::capture(&mut source)
            .size(1200, 800)
            .write_png(path)?;
        return Ok(());
    }
    plico_desktop::run(GlassBench, "Plico Liquid Glass Bench")?;
    Ok(())
}
