//! Right panel: loupe and histogram on top, then the develop settings in four sections (BUILD_PLAN §5.2).

use crate::i18n::{tr, trf};
use azo_core::settings::Range;
use azo_ui::widgets::{paint_histogram, Edit, Slider};
use dynamazo_core::screen::Histogram;
use dynamazo_core::settings::{EXPOSURE_EV, SLIDER, STRENGTH};
use dynamazo_core::{Depth, Detail, Develop, Drama};
use egui::{vec2, Color32, Rect, Sense, Stroke, TextureHandle, Ui};

/// One slider: translation key and the setting it moves.
struct Row {
    key: &'static str,
    field: fn(&mut Develop) -> &mut f32,
    range: (f32, f32),
}

macro_rules! row {
    ($key:literal, $f:ident) => {
        row!($key, $f, SLIDER)
    };
    ($key:literal, $f:ident, $r:expr) => {
        Row {
            key: $key,
            field: |s| &mut s.$f,
            range: $r,
        }
    };
}

const TONE: &[Row] = &[
    row!("dev.tone_compression", tone_compression),
    row!("dev.method_strength", method_strength, STRENGTH),
];
const TONALITY: &[Row] = &[
    row!("dev.exposure", exposure),
    row!("dev.shadows", shadows),
    row!("dev.highlights", highlights),
    row!("dev.contrast", contrast),
    row!("dev.blacks", blacks),
    row!("dev.whites", whites),
    row!("dev.structure", structure),
];
const COLOR: &[Row] = &[
    row!("dev.saturation", saturation),
    row!("dev.temperature", temperature),
    row!("dev.tint", tint),
];

/// What the panel changed this frame; `label` names the last setting touched (for the undo history).
#[derive(Default)]
pub struct PanelOut {
    pub edit: Edit,
    pub label: String,
}

impl PanelOut {
    fn add(&mut self, e: Edit, label: &str) {
        if e.changed || e.committed {
            self.label = label.to_string();
        }
        self.edit |= e;
    }
}

fn slider(ui: &mut Ui, set: &mut Develop, r: &Row, out: &mut PanelOut) {
    let default = *(r.field)(&mut Develop::default());
    let label = tr(r.key);
    let v = (r.field)(set);
    let e = if r.key == "dev.exposure" {
        // Shown in EV; stored as -100..100.
        let k = EXPOSURE_EV / 100.0;
        let mut ev = *v * k;
        let range = Range::new(r.range.0 * k, r.range.1 * k, default * k);
        let e = Slider::pct(label, range)
            .unit(" EV")
            .decimals(2, 0.05)
            .show(ui, &mut ev);
        if e.changed {
            *v = ev / k;
        }
        e
    } else {
        let s = Slider::pct(label, Range::new(r.range.0, r.range.1, default));
        let s = if r.key == "dev.method_strength" {
            s
        } else {
            s.unit("")
        };
        s.show(ui, v)
    };
    out.add(e, label);
}

/// One of the three method menus as a row of buttons.
fn menu<T: Copy + PartialEq>(
    ui: &mut Ui,
    title: &str,
    all: &[T],
    key: impl Fn(T) -> &'static str,
    prefix: &str,
    value: &mut T,
    out: &mut PanelOut,
) {
    ui.label(tr(title));
    ui.horizontal_wrapped(|ui| {
        for &v in all {
            let text = tr(&format!("{prefix}.{}", key(v))).to_string();
            if ui.selectable_label(*value == v, text).clicked() && *value != v {
                *value = v;
                out.add(CLICK, tr(title));
            }
        }
    });
    ui.add_space(4.0);
}

/// A section frame with a title and a reset button. Returns true when reset was clicked.
fn section(ui: &mut Ui, id: &str, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    let mut reset = false;
    let state_id = ui.make_persistent_id(("section", id));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), state_id, true);
    egui::Frame::group(ui.style())
        .inner_margin(6.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
                let t = ui.add(
                    egui::Label::new(egui::RichText::new(title).strong().size(14.5))
                        .sense(Sense::click()),
                );
                if t.clicked() {
                    state.toggle(ui);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    reset = ui
                        .small_button("⟲")
                        .on_hover_text(tr("section.reset"))
                        .clicked();
                });
            });
            state.show_body_unindented(ui, |ui| {
                ui.add_space(2.0);
                body(ui);
            });
            state.store(ui.ctx());
        });
    ui.add_space(4.0);
    reset
}

const CLICK: Edit = Edit {
    changed: true,
    committed: true,
    dragging: false,
};

fn slider_section(
    ui: &mut Ui,
    id: &str,
    title: &str,
    rows: &[Row],
    set: &mut Develop,
    out: &mut PanelOut,
) {
    let reset = section(ui, id, tr(title), |ui| {
        for r in rows {
            slider(ui, set, r, out);
        }
    });
    if reset {
        for r in rows {
            *(r.field)(set) = *(r.field)(&mut Develop::default());
        }
        out.add(CLICK, &trf("history.reset", &[&tr(title)]));
    }
}

/// The develop settings.
pub fn settings(ui: &mut Ui, set: &mut Develop) -> PanelOut {
    let mut out = PanelOut::default();
    slider_section(ui, "tone", "sec.tone", TONE, set, &mut out);
    let reset = section(ui, "method", tr("sec.method"), |ui| {
        menu(
            ui,
            "dev.depth",
            Depth::ALL,
            Depth::key,
            "depth",
            &mut set.depth,
            &mut out,
        );
        menu(
            ui,
            "dev.detail",
            Detail::ALL,
            Detail::key,
            "detail",
            &mut set.detail,
            &mut out,
        );
        menu(
            ui,
            "dev.drama",
            Drama::ALL,
            Drama::key,
            "drama",
            &mut set.drama,
            &mut out,
        );
    });
    if reset {
        let d = Develop::default();
        (set.depth, set.detail, set.drama) = (d.depth, d.detail, d.drama);
        out.add(CLICK, &trf("history.reset", &[&tr("sec.method")]));
    }
    slider_section(ui, "tonality", "sec.tonality", TONALITY, set, &mut out);
    slider_section(ui, "color", "sec.color", COLOR, set, &mut out);
    out
}

/// Every translation key the panel builds at run time.
#[cfg(test)]
pub fn built_keys() -> Vec<String> {
    let mut k: Vec<String> = [TONE, TONALITY, COLOR]
        .iter()
        .flat_map(|rows| rows.iter().map(|r| r.key.to_string()))
        .collect();
    k.extend(Depth::ALL.iter().map(|v| format!("depth.{}", v.key())));
    k.extend(Detail::ALL.iter().map(|v| format!("detail.{}", v.key())));
    k.extend(Drama::ALL.iter().map(|v| format!("drama.{}", v.key())));
    k.extend(["dev.depth", "dev.detail", "dev.drama"].map(String::from));
    k.extend(["sec.tone", "sec.tonality", "sec.color", "sec.method"].map(String::from));
    k
}

/// Histogram of the preview with the share of clipped pixels.
pub fn histogram(ui: &mut Ui, h: Option<&Histogram>) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 90.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, Color32::from_gray(24));
    let Some(h) = h else {
        return;
    };
    let inner = rect.shrink(3.0);
    for (bins, c) in [
        (&h.r, Color32::from_rgba_unmultiplied(230, 60, 60, 90)),
        (&h.g, Color32::from_rgba_unmultiplied(60, 210, 80, 90)),
        (&h.b, Color32::from_rgba_unmultiplied(70, 110, 240, 90)),
        (&h.luma, Color32::from_rgba_unmultiplied(220, 220, 220, 70)),
    ] {
        paint_histogram(&p, inner, bins, c);
    }
    ui.horizontal(|ui| {
        ui.small(trf(
            "hist.clipped",
            &[
                &format!("{:.1}", h.clipped_dark * 100.0),
                &format!("{:.1}", h.clipped_bright * 100.0),
            ],
        ));
    });
}

/// The loupe: a 1:1 view around the pointer. `texture` is `None` until the first one has arrived.
pub fn loupe(ui: &mut Ui, texture: Option<&TextureHandle>, side: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, Color32::from_gray(24));
    match texture {
        Some(t) => {
            let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            p.image(t.id(), rect, uv, Color32::WHITE);
            let c = rect.center();
            let s = Stroke::new(1.0, Color32::from_white_alpha(140));
            p.line_segment([c - vec2(8.0, 0.0), c + vec2(8.0, 0.0)], s);
            p.line_segment([c - vec2(0.0, 8.0), c + vec2(0.0, 8.0)], s);
        }
        None => {
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                tr("loupe.hint"),
                egui::FontId::proportional(12.5),
                Color32::from_gray(140),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_slider_moves_its_own_setting() {
        let mut seen = std::collections::HashSet::new();
        for r in TONE.iter().chain(TONALITY).chain(COLOR) {
            let mut s = Develop::default();
            *(r.field)(&mut s) = 77.0;
            assert_ne!(s, Develop::default(), "{}", r.key);
            assert!(seen.insert(format!("{s:?}")), "{} shares a setting", r.key);
        }
        assert_eq!(seen.len(), 12);
    }
}
