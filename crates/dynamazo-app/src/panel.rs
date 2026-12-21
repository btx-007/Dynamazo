//! Right panel: loupe and histogram on top, then the develop settings in four sections (BUILD_PLAN §5.2).

use crate::i18n::{tr, trf};
use azo_core::settings::identity_curve;
use azo_core::settings::Range;
use azo_ui::widgets::curve_editor;
use azo_ui::widgets::{paint_histogram, Edit, Slider};
use dynamazo_core::screen::Histogram;
use dynamazo_core::settings::*;
use dynamazo_core::{Depth, Detail, Develop, Drama};
use egui::{vec2, Color32, Rect, Sense, Stroke, TextureHandle, Ui};

/// One slider: translation key, the setting it moves, its range and how the value is shown.
struct Row {
    key: &'static str,
    field: fn(&mut Develop) -> &mut f32,
    range: (f32, f32),
    /// Unit after the number; "%" is the slider's own.
    unit: &'static str,
    /// Shown in EV: the EV at value 100 (0 = shown as stored).
    ev: f32,
}

macro_rules! row {
    ($key:literal, $($f:ident).+) => {
        row!($key, $($f).+, SLIDER, "", 0.0)
    };
    ($key:literal, $($f:ident).+, $r:expr, $unit:literal, $ev:expr) => {
        Row {
            key: $key,
            field: |s| &mut s.$($f).+,
            range: $r,
            unit: $unit,
            ev: $ev,
        }
    };
}

const fn pair(r: azo_core::settings::Range) -> (f32, f32) {
    (r.min, r.max)
}

const TONE: &[Row] = &[
    row!("dev.tone_compression", tone_compression),
    row!("dev.method_strength", method_strength, STRENGTH, "%", 0.0),
];
const TONALITY: &[Row] = &[
    row!("dev.exposure", exposure, SLIDER, " EV", EXPOSURE_EV),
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
const GRADUATED: &[Row] = &[
    row!("grad.upper", graduated.upper, GRAD, " EV", GRAD_EV),
    row!("grad.lower", graduated.lower, GRAD, " EV", GRAD_EV),
    row!("grad.blend", graduated.blend, pair(BLEND), "%", 0.0),
    row!("grad.shift", graduated.shift, pair(SHIFT), "", 0.0),
    row!(
        "grad.rotation",
        graduated.rotation,
        pair(ROTATION),
        "°",
        0.0
    ),
];
const VIGNETTE: &[Row] = &[
    row!(
        "vignette.amount",
        vignette.amount,
        pair(VIGNETTE_AMOUNT),
        "",
        0.0
    ),
    row!("vignette.size", vignette.size, pair(VIGNETTE_SIZE), "", 0.0),
    row!(
        "vignette.shape",
        vignette.shape,
        pair(VIGNETTE_SHAPE),
        "",
        0.0
    ),
];
const LEVELS: &[Row] = &[
    row!(
        "levels.shadows",
        levels.shadows,
        pair(LEVELS_SHADOWS),
        "",
        0.0
    ),
    row!(
        "levels.midtones",
        levels.midtones,
        pair(LEVELS_MIDTONES),
        "",
        0.0
    ),
    row!(
        "levels.highlights",
        levels.highlights,
        pair(LEVELS_HIGHLIGHTS),
        "",
        0.0
    ),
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
    let e = if r.ev > 0.0 {
        // Shown in EV; stored as -100..100.
        let k = r.ev / 100.0;
        let mut ev = *v * k;
        let range = Range::new(r.range.0 * k, r.range.1 * k, default * k);
        let e = Slider::pct(label, range)
            .unit(r.unit)
            .decimals(2, 0.05)
            .show(ui, &mut ev);
        if e.changed {
            *v = ev / k;
        }
        e
    } else {
        let s = Slider::pct(label, Range::new(r.range.0, r.range.1, default));
        let s = if r.unit == "%" { s } else { s.unit(r.unit) };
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

/// The develop settings. `local` draws the local adjustments section between the colour and the finishing
/// sections and returns what it changed.
pub fn settings(
    ui: &mut Ui,
    set: &mut Develop,
    hist: Option<&Histogram>,
    local: impl FnOnce(&mut Ui, &mut Develop) -> (Edit, String),
) -> PanelOut {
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
    let mut local_out = (Edit::default(), String::new());
    let reset = section(ui, "local", tr("sec.local"), |ui| {
        local_out = local(ui, set)
    });
    out.add(local_out.0, &local_out.1);
    if reset && !set.local.list.is_empty() {
        set.local.list.clear();
        set.local.present = false;
        out.add(CLICK, &trf("history.reset", &[&tr("sec.local")]));
    }
    slider_section(ui, "graduated", "sec.graduated", GRADUATED, set, &mut out);
    slider_section(ui, "vignette", "sec.vignette", VIGNETTE, set, &mut out);
    let mut curve_edit = Edit::default();
    let reset = section(ui, "levels", tr("sec.levels"), |ui| {
        for r in LEVELS {
            slider(ui, set, r, &mut out);
        }
        ui.add_space(4.0);
        curve_edit = curves(ui, &mut set.curves, hist);
    });
    out.add(curve_edit, tr("sec.curves"));
    if reset {
        (set.levels, set.curves) = (Levels::default(), Curves::default());
        out.add(CLICK, &trf("history.reset", &[&tr("sec.levels")]));
    }
    out
}

/// Channel buttons and the curve of the chosen channel over its histogram.
fn curves(ui: &mut Ui, c: &mut Curves, hist: Option<&Histogram>) -> Edit {
    let mut e = Edit::default();
    ui.horizontal(|ui| {
        for (ch, name) in [
            (CurveChannel::Rgb, "RGB"),
            (CurveChannel::Red, "R"),
            (CurveChannel::Green, "G"),
            (CurveChannel::Blue, "B"),
        ] {
            ui.selectable_value(&mut c.channel, ch, name);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("⟲")
                .on_hover_text(tr("curve.reset"))
                .clicked()
            {
                *channel(c) = identity_curve();
                e = CLICK;
            }
        });
    });
    let (color, h) = match c.channel {
        CurveChannel::Rgb => (Color32::from_gray(230), hist.map(|h| &h.luma[..])),
        CurveChannel::Red => (Color32::from_rgb(230, 80, 80), hist.map(|h| &h.r[..])),
        CurveChannel::Green => (Color32::from_rgb(80, 200, 80), hist.map(|h| &h.g[..])),
        CurveChannel::Blue => (Color32::from_rgb(90, 130, 240), hist.map(|h| &h.b[..])),
    };
    ui.vertical_centered(|ui| {
        e |= curve_editor(ui, "curve", channel(c), h, color);
    });
    e
}

fn channel(c: &mut Curves) -> &mut Vec<[f32; 2]> {
    match c.channel {
        CurveChannel::Rgb => &mut c.rgb,
        CurveChannel::Red => &mut c.red,
        CurveChannel::Green => &mut c.green,
        CurveChannel::Blue => &mut c.blue,
    }
}

/// Every translation key the panel builds at run time.
#[cfg(test)]
pub fn built_keys() -> Vec<String> {
    let mut k: Vec<String> = [TONE, TONALITY, COLOR, GRADUATED, VIGNETTE, LEVELS]
        .iter()
        .flat_map(|rows| rows.iter().map(|r| r.key.to_string()))
        .collect();
    k.extend(Depth::ALL.iter().map(|v| format!("depth.{}", v.key())));
    k.extend(Detail::ALL.iter().map(|v| format!("detail.{}", v.key())));
    k.extend(Drama::ALL.iter().map(|v| format!("drama.{}", v.key())));
    k.extend(["dev.depth", "dev.detail", "dev.drama"].map(String::from));
    k.extend(
        [
            "sec.tone",
            "sec.tonality",
            "sec.color",
            "sec.method",
            "sec.graduated",
            "sec.vignette",
            "sec.levels",
            "sec.local",
        ]
        .map(String::from),
    );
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
        let all = [TONE, TONALITY, COLOR, GRADUATED, VIGNETTE, LEVELS];
        for r in all.iter().flat_map(|r| r.iter()) {
            let mut s = Develop::default();
            *(r.field)(&mut s) = 7.0;
            assert_ne!(s, Develop::default(), "{}", r.key);
            assert!(seen.insert(format!("{s:?}")), "{} shares a setting", r.key);
        }
        assert_eq!(seen.len(), 23);
    }
}
