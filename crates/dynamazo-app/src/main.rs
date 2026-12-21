//! Dynamazo desktop editor (BUILD_PLAN §8).
//!
//! `dynamazo [photo…]`: one photo opens on its own; several photos of one scene are merged.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod ai;
mod app;
mod i18n;
mod left;
mod library;
mod local;
mod merge;
mod panel;
mod prefs;
mod worker;

use prefs::Prefs;
use std::path::PathBuf;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> eframe::Result {
    let files: Vec<PathBuf> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .collect();
    let prefs = Prefs::load_from(&Prefs::path());
    // DYNAMAZO_LANG picks the language for screenshots without touching the preferences.
    let lang = std::env::var("DYNAMAZO_LANG").unwrap_or_else(|_| prefs.language.clone());
    i18n::init(&lang);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Dynamazo")
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(egui::IconData {
                rgba: icon_rgba(64),
                width: 64,
                height: 64,
            })
            .with_drag_and_drop(true),
        persist_window: false,
        persistence_path: eframe::storage_dir("Dynamazo").map(|d| d.join("ui-state.ron")),
        ..Default::default()
    };
    eframe::run_native(
        "Dynamazo",
        options,
        Box::new(move |cc| {
            add_symbol_font(&cc.egui_ctx);
            Ok(Box::new(app::DynamazoApp::new(cc, prefs, files)))
        }),
    )
}

/// The window icon: a round picture going from deep shadow to bright light, with a sun.
fn icon_rgba(size: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((size * size * 4) as usize);
    let c = (size as f32 - 1.0) / 2.0;
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = ((x as f32 - c) / c, (y as f32 - c) / c);
            let r = (dx * dx + dy * dy).sqrt();
            let alpha = ((1.0 - r) * c).clamp(0.0, 1.0);
            let t = ((dx - dy) * 0.5 + 0.5).clamp(0.0, 1.0);
            let (sx, sy) = (dx - 0.32, dy + 0.32);
            let sun = (1.0 - ((sx * sx + sy * sy).sqrt() - 0.22) * 12.0).clamp(0.0, 1.0);
            let mix = |a: f32, b: f32| a + (b - a) * t;
            let rgb = [mix(30.0, 250.0), mix(40.0, 170.0), mix(90.0, 60.0)]
                .map(|v| v + (255.0 - v) * sun);
            px.extend(rgb.map(|v| v as u8));
            px.push((alpha * 255.0) as u8);
        }
    }
    px
}

/// The built-in fonts lack some icons (reset arrow, full screen). Use the system's symbol font as a fallback
/// when it exists.
fn add_symbol_font(ctx: &egui::Context) {
    let candidates = [
        "C:\\Windows\\Fonts\\seguisym.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/System/Library/Fonts/Apple Symbols.ttf",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symbols".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("symbols".into());
    }
    ctx.set_fonts(fonts);
}
