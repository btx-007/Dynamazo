//! Dynamazo desktop editor (BUILD_PLAN §8).
//!
//! `dynamazo [--linked] [--tray] [photo…]`: one photo opens on its own; several photos of one scene are
//! merged.
//!   --linked   started by dynamazo-launch: PhotoCraft is linked (Ctrl+Alt+D, Apply).
//!   --tray     start minimised (a launcher starts the other azo apps this way).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod ai;
mod app;
mod i18n;
mod left;
mod library;
mod link;
mod local;
mod merge;
mod panel;
mod prefs;
mod tray;
mod worker;

use prefs::Prefs;
use std::path::PathBuf;

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> eframe::Result {
    let mut linked = false;
    let mut background = false;
    let mut files: Vec<PathBuf> = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--linked" => linked = true,
            "--tray" => background = true,
            // Options of newer azo versions are not files.
            s if s.starts_with("--") => {}
            _ => files.push(PathBuf::from(a)),
        }
    }
    let prefs = Prefs::load_from(&Prefs::path());
    // DYNAMAZO_LANG picks the language for screenshots without touching the preferences.
    let lang = std::env::var("DYNAMAZO_LANG").unwrap_or_else(|_| prefs.language.clone());
    i18n::init(&lang);

    // Only one Dynamazo: a second start hands its photos to the running one, which comes to the front.
    // Screenshot mode runs on its own.
    let (tx, rx) = crossbeam_channel::unbounded();
    let ctx_slot: std::sync::Arc<std::sync::OnceLock<egui::Context>> = Default::default();
    if std::env::var_os("DYNAMAZO_SCREENSHOT").is_none() {
        let wake = {
            let slot = ctx_slot.clone();
            move || {
                if let Some(c) = slot.get() {
                    c.request_repaint();
                }
            }
        };
        if !link::single_instance(tx.clone(), wake, &files) {
            return Ok(());
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Dynamazo")
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([900.0, 600.0])
            // Started by the launcher next to PhotoCraft: use the whole screen.
            .with_maximized(linked && !background)
            .with_icon(egui::IconData {
                rgba: icon_rgba(64),
                width: 64,
                height: 64,
            })
            .with_drag_and_drop(true),
        persist_window: false,
        persistence_path: if std::env::var_os("DYNAMAZO_SCREENSHOT").is_some() {
            // Pictures always start from a fresh layout and leave the user's alone.
            Some(std::env::temp_dir().join(format!("dynamazo-shot-{}.ron", std::process::id())))
        } else {
            eframe::storage_dir("Dynamazo").map(|d| d.join("ui-state.ron"))
        },
        ..Default::default()
    };
    eframe::run_native(
        "Dynamazo",
        options,
        Box::new(move |cc| {
            let _ = ctx_slot.set(cc.egui_ctx.clone());
            add_symbol_font(&cc.egui_ctx);
            Ok(Box::new(app::DynamazoApp::new(
                cc,
                prefs,
                files,
                app::Start { linked, background },
                (tx, rx),
            )))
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
