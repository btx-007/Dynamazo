//! The merge window (BUILD_PLAN §4.8): the photos of a series on the left, a merged preview in the middle,
//! merge options and the loupe on the right, and the "Find series" list.

use crate::i18n::{tr, trf};
use crate::worker::{Rgb, ShotRow, Use};
use azo_core::settings::Range;
use azo_ui::view::{self, CompareMode, View, ZoomPref};
use azo_ui::widgets::Slider;
use dynamazo_merge::find::Found;
use dynamazo_merge::series::MAX_STEP;
use dynamazo_merge::settings::FRINGE_RANGE;
use dynamazo_merge::MergeOptions;
use egui::{vec2, Color32, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui};
use std::path::PathBuf;

/// Exposure steps offered when the files do not say how they were exposed, in EV.
pub const STEPS: [f64; 13] = [
    0.3, 0.5, 0.7, 1.0, 1.3, 1.7, 2.0, 2.3, 2.7, 3.0, 3.3, 3.7, 4.0,
];
/// The look-only exposure slider goes this far either way, in EV.
const LOOK_EV: f32 = 4.0;
/// Ghost reduction strengths offered, in %.
const STRENGTHS: [f32; 5] = [20.0, 40.0, 60.0, 80.0, 100.0];
/// Side of the loupe in points.
const LOUPE: f32 = 280.0;

/// What the window asks the app to do.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// Read the photos again with this exposure step.
    Regather(f64),
    Create,
    BackToEditor,
}

pub struct MergeUi {
    pub paths: Vec<PathBuf>,
    pub step: Option<f64>,
    /// The files do not say how they were exposed: the step menu must be used.
    pub needs_step: bool,
    pub rows: Vec<ShotRow>,
    thumbs: Vec<TextureHandle>,
    pub keep: Vec<bool>,
    reference: usize,
    pub opt: MergeOptions,
    /// Exposure of the preview, for looking only, in EV.
    pub look: f32,
    /// Fringe correction hidden in the preview while the eye button is held.
    pub hide_fringes: bool,
    preview: Option<TextureHandle>,
    /// Counts option changes; the preview that comes back carries the one it was made for.
    pub gen: u64,
    pub shown_gen: u64,
    pub asked_gen: u64,
    ms: f32,
    uses: Vec<Use>,
    series_warnings: Vec<String>,
    warnings: Vec<String>,
    pub error: Option<String>,
    pub loading: bool,
    pub creating: bool,
    view: View,
    hover: Option<Pos2>,
    /// The loupe stays on this spot (preview pixels) after a click.
    pinned: Option<Pos2>,
}

impl MergeUi {
    pub fn new(paths: Vec<PathBuf>, step: Option<f64>) -> Self {
        Self {
            paths,
            step,
            needs_step: false,
            rows: Vec::new(),
            thumbs: Vec::new(),
            keep: Vec::new(),
            reference: 0,
            opt: MergeOptions::default(),
            look: 0.0,
            hide_fringes: false,
            preview: None,
            gen: 0,
            shown_gen: 0,
            asked_gen: 0,
            ms: 0.0,
            uses: Vec::new(),
            series_warnings: Vec::new(),
            warnings: Vec::new(),
            error: None,
            loading: true,
            creating: false,
            view: View::new(CompareMode::Single, ZoomPref::Fit),
            hover: None,
            pinned: None,
        }
    }

    /// The options the preview is merged with (the eye button shows it without fringe correction).
    pub fn preview_options(&self) -> MergeOptions {
        let mut o = self.opt;
        if self.hide_fringes {
            o.red_cyan = 0.0;
            o.blue_yellow = 0.0;
        }
        o
    }

    pub fn gathered(
        &mut self,
        ctx: &egui::Context,
        rows: Vec<ShotRow>,
        reference: usize,
        warnings: Vec<String>,
    ) {
        self.loading = false;
        self.error = None;
        self.thumbs = rows
            .iter()
            .map(|r| ctx.load_texture("thumb", r.thumb.color_image(), TextureOptions::LINEAR))
            .collect();
        self.keep = vec![true; rows.len()];
        self.uses = vec![Use::default(); rows.len()];
        self.rows = rows;
        self.reference = reference;
        self.series_warnings = warnings;
        self.preview = None;
        self.pinned = None;
        self.gen += 1;
    }

    pub fn gather_failed(&mut self, message: String, needs_step: bool) {
        self.loading = false;
        self.needs_step = needs_step;
        self.error = Some(message);
        self.rows.clear();
        self.thumbs.clear();
        self.preview = None;
    }

    pub fn previewed(
        &mut self,
        ctx: &egui::Context,
        gen: u64,
        image: &Rgb,
        uses: Vec<Use>,
        warnings: Vec<String>,
        ms: f32,
    ) {
        if self.preview.is_none() {
            self.view.reset_for(image.w, image.h);
        }
        self.preview = Some(ctx.load_texture("merge", image.color_image(), TextureOptions::LINEAR));
        self.shown_gen = gen;
        self.uses = uses;
        self.warnings = warnings;
        self.ms = ms;
        self.error = None;
    }

    pub fn merge_failed(&mut self, message: String) {
        self.creating = false;
        self.shown_gen = self.gen;
        self.error = Some(message);
    }

    pub fn ready(&self) -> bool {
        self.preview.is_some() && self.shown_gen == self.gen
    }

    /// Why a photo carries a warning sign, if it does.
    fn row_warning(&self, i: usize) -> Option<String> {
        if !self.keep[i] {
            return None;
        }
        let u = self.uses.get(i).copied().unwrap_or_default();
        if self.shown_gen > 0 && !u.included {
            return Some(tr("merge.left_out").into());
        }
        let kept: Vec<usize> = (0..self.rows.len()).filter(|&k| self.keep[k]).collect();
        let pos = kept.iter().position(|&k| k == i)?;
        let gap = |a: usize, b: usize| (self.rows[b].ev - self.rows[a].ev).abs();
        let far = [pos.checked_sub(1), Some(pos + 1)]
            .into_iter()
            .flatten()
            .filter_map(|p| kept.get(p))
            .any(|&k| gap(i, k) > MAX_STEP + 0.1);
        if far {
            return Some(trf("merge.far_step", &[&MAX_STEP]));
        }
        if self.shown_gen > 0 && self.opt.align && !u.fine && i != self.reference {
            return Some(tr("merge.coarse").into());
        }
        None
    }

    /// The photo list.
    pub fn left(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        ui.heading(tr("merge.photos"));
        if self.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("merge.reading"));
            });
        }
        let mut changed = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for i in 0..self.rows.len() {
                let warn = self.row_warning(i);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let tex = &self.thumbs[i];
                    let size = tex.resolution_vec2();
                    let w = ui.available_width().min(220.0);
                    let img =
                        egui::Image::new((tex.id(), size * (w / size.x))).tint(if self.keep[i] {
                            Color32::WHITE
                        } else {
                            Color32::from_gray(90)
                        });
                    ui.add(img);
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut self.keep[i], "")
                            .on_hover_text(tr("merge.keep_hint"))
                            .changed()
                        {
                            changed = true;
                        }
                        let r = &self.rows[i];
                        ui.label(egui::RichText::new(format!("{:+.1} EV", r.ev)).strong());
                        if i == self.reference {
                            ui.weak(tr("merge.reference"));
                        }
                        if let Some(w) = &warn {
                            ui.colored_label(Color32::from_rgb(250, 200, 40), "⚠")
                                .on_hover_text(w);
                        }
                    });
                    let r = &self.rows[i];
                    ui.small(format!("{}  ·  {}", r.name, r.exposure));
                    let moved = self.uses.get(i).map_or(0.0, |u| u.moved);
                    if self.keep[i] && self.opt.ghosts && moved >= 0.001 {
                        ui.small(trf("merge.moved", &[&format!("{:.1}", moved * 100.0)]))
                            .on_hover_text(tr("merge.moved_hint"));
                    }
                });
                ui.add_space(2.0);
            }
        });
        if changed {
            self.gen += 1;
        }
    }

    /// Options, loupe, warnings and "Create HDR". Returns what the app should do.
    pub fn right(&mut self, ui: &mut Ui, can_go_back: bool) -> Option<Ask> {
        let mut ask = None;
        let mut changed = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(6.0);
            ui.vertical_centered(|ui| self.loupe(ui));
            ui.small(tr("merge.loupe_hint"));
            ui.add_space(8.0);

            if self.needs_step || self.step.is_some() {
                ui.label(tr("merge.step"));
                let shown = self
                    .step
                    .map_or(tr("merge.step_choose").to_string(), |s| format!("{s} EV"));
                egui::ComboBox::from_id_salt("step")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for s in STEPS {
                            if ui
                                .selectable_label(self.step == Some(s), format!("{s} EV"))
                                .clicked()
                            {
                                ask = Some(Ask::Regather(s));
                            }
                        }
                    });
                ui.add_space(6.0);
            }

            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                changed |= ui
                    .checkbox(&mut self.opt.align, tr("merge.align"))
                    .on_hover_text(tr("merge.align_hint"))
                    .changed();
                changed |= ui
                    .checkbox(&mut self.opt.ghosts, tr("merge.ghosts"))
                    .on_hover_text(tr("merge.ghosts_hint"))
                    .changed();
                ui.add_enabled_ui(self.opt.ghosts, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("merge.strength"));
                        for s in STRENGTHS {
                            if ui
                                .selectable_label(self.opt.ghost_strength == s, format!("{s:.0} %"))
                                .clicked()
                            {
                                self.opt.ghost_strength = s;
                                changed = true;
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.strong(tr("merge.fringes"));
                    let eye = ui
                        .add(egui::Button::new("👁").sense(Sense::click_and_drag()))
                        .on_hover_text(tr("merge.fringes_eye"));
                    let hide = eye.is_pointer_button_down_on();
                    if hide != self.hide_fringes {
                        self.hide_fringes = hide;
                        changed = true;
                    }
                });
                let range = Range::new(FRINGE_RANGE.0, FRINGE_RANGE.1, 0.0);
                for (key, v) in [
                    ("merge.red_cyan", &mut self.opt.red_cyan),
                    ("merge.blue_yellow", &mut self.opt.blue_yellow),
                ] {
                    let e = Slider::pct(tr(key), range).unit("").show(ui, v);
                    changed |= e.committed || (e.changed && !e.dragging);
                }
            });
            ui.add_space(6.0);
            let range = Range::new(-LOOK_EV, LOOK_EV, 0.0);
            let e = Slider::pct(tr("merge.look"), range)
                .unit(" EV")
                .decimals(1, 0.1)
                .show(ui, &mut self.look);
            changed |= e.committed || (e.changed && !e.dragging);
            ui.small(tr("merge.look_hint"));
            ui.add_space(8.0);

            for w in self.series_warnings.iter().chain(&self.warnings) {
                ui.colored_label(Color32::from_rgb(250, 200, 40), format!("⚠ {w}"));
            }
            if let Some(e) = &self.error {
                ui.colored_label(Color32::from_rgb(240, 110, 100), e);
            }
            ui.add_space(8.0);
            let enough = self.keep.iter().filter(|k| **k).count() >= 2;
            ui.vertical_centered_justified(|ui| {
                let b = egui::Button::new(egui::RichText::new(tr("merge.create")).size(17.0))
                    .selected(true)
                    .min_size(vec2(0.0, 36.0));
                if ui
                    .add_enabled(enough && !self.loading && !self.creating, b)
                    .clicked()
                {
                    ask = Some(Ask::Create);
                }
                if can_go_back && ui.button(tr("merge.back_to_editor")).clicked() {
                    ask = Some(Ask::BackToEditor);
                }
            });
            if !enough && !self.rows.is_empty() {
                ui.small(tr("merge.need_two"));
            }
        });
        if changed {
            self.gen += 1;
        }
        ask
    }

    /// The loupe shows the preview at one preview pixel per screen pixel around the pointer or the pinned spot.
    fn loupe(&mut self, ui: &mut Ui) {
        let (rect, resp) = ui.allocate_exact_size(vec2(LOUPE, LOUPE), Sense::drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 3.0, Color32::from_gray(24));
        let (Some(tex), Some(spot)) = (&self.preview, self.pinned.or(self.hover)) else {
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                tr("loupe.hint"),
                egui::FontId::proportional(12.5),
                Color32::from_gray(140),
            );
            return;
        };
        // Dragging a pinned loupe moves its spot.
        let ppp = ui.ctx().pixels_per_point();
        if let (Some(s), true) = (&mut self.pinned, resp.dragged()) {
            *s -= resp.drag_delta() * ppp;
        }
        let size = tex.resolution_vec2();
        let half = LOUPE * ppp / 2.0;
        let c = Pos2::new(
            spot.x
                .clamp(half.min(size.x / 2.0), (size.x - half).max(size.x / 2.0)),
            spot.y
                .clamp(half.min(size.y / 2.0), (size.y - half).max(size.y / 2.0)),
        );
        if let Some(s) = &mut self.pinned {
            *s = c;
        }
        let uv = Rect::from_min_max(
            Pos2::new((c.x - half) / size.x, (c.y - half) / size.y),
            Pos2::new((c.x + half) / size.x, (c.y + half) / size.y),
        );
        p.image(tex.id(), rect, uv, Color32::WHITE);
        if self.pinned.is_some() {
            p.rect_stroke(
                rect,
                3.0,
                Stroke::new(2.0, Color32::from_rgb(250, 210, 40)),
                egui::StrokeKind::Inside,
            );
        }
    }

    /// The merged preview.
    pub fn center(&mut self, ui: &mut Ui) {
        let Some(tex) = &self.preview else {
            let rect = ui.available_rect_before_wrap();
            ui.painter().rect_filled(rect, 0.0, Color32::from_gray(30));
            let text = if self.loading {
                tr("merge.reading")
            } else {
                tr("merge.merging_preview")
            };
            if self.error.is_none() {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional(18.0),
                    Color32::from_gray(150),
                );
            }
            return;
        };
        let layers = view::Layers {
            after: Some(tex),
            before: tex,
            tile: None,
            overlay: None,
            quick_before: false,
            bg: Color32::from_gray(30),
            info: trf(
                "merge.info",
                &[&self.rows.len(), &format!("{:.0}", self.ms)],
            ),
        };
        let out = view::show(ui, &mut self.view, Some(layers));
        self.hover = out.hover;
        if out.click.is_some() {
            self.pinned = if self.pinned.is_some() {
                None
            } else {
                out.click
            };
        }
        if self.shown_gen != self.gen {
            let r = ui.max_rect();
            ui.painter().text(
                r.right_bottom() - vec2(16.0, 16.0),
                egui::Align2::RIGHT_BOTTOM,
                tr("merge.updating"),
                egui::FontId::proportional(14.0),
                Color32::from_gray(220),
            );
        }
    }

    pub fn fit(&mut self) {
        self.view.set_fit();
    }

    pub fn one_to_one(&mut self) {
        self.view.set_percent(100.0);
    }
}

/// The list of series "Find series" found in a folder.
pub struct FindUi {
    pub dir: PathBuf,
    pub result: Option<Result<Vec<Found>, String>>,
}

/// Shows the list; returns the photos of the series the user opens. `open` becomes false when closed.
pub fn find_window(ctx: &egui::Context, f: &FindUi, open: &mut bool) -> Option<Vec<PathBuf>> {
    let mut chosen = None;
    egui::Window::new(tr("find.title"))
        .open(open)
        .default_size(vec2(640.0, 520.0))
        .show(ctx, |ui| {
            ui.label(f.dir.display().to_string());
            ui.separator();
            match &f.result {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("find.looking"));
                    });
                }
                Some(Err(e)) => {
                    ui.colored_label(Color32::from_rgb(240, 110, 100), e);
                }
                Some(Ok(list)) if list.is_empty() => {
                    ui.label(tr("find.none"));
                }
                Some(Ok(list)) => {
                    ui.label(trf("find.count", &[&list.len()]));
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        egui::Grid::new("found").striped(true).show(ui, |ui| {
                            for s in list {
                                let first = s.paths[0].file_name().unwrap_or_default();
                                let last =
                                    s.paths[s.paths.len() - 1].file_name().unwrap_or_default();
                                ui.label(&s.date);
                                ui.label(trf("find.photos", &[&s.paths.len()]));
                                ui.label(format!("{:+.1} … {:+.1} EV", s.range.0, s.range.1));
                                ui.label(format!(
                                    "{} – {}",
                                    first.to_string_lossy(),
                                    last.to_string_lossy()
                                ));
                                if ui.button(tr("find.open")).clicked() {
                                    chosen = Some(s.paths.clone());
                                }
                                ui.end_row();
                            }
                        });
                    });
                }
            }
        });
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_button_hides_only_the_fringe_correction() {
        let mut m = MergeUi::new(Vec::new(), None);
        m.opt.red_cyan = 40.0;
        m.opt.blue_yellow = -20.0;
        m.opt.ghost_strength = 60.0;
        assert_eq!(m.preview_options(), m.opt);
        m.hide_fringes = true;
        let o = m.preview_options();
        assert_eq!((o.red_cyan, o.blue_yellow), (0.0, 0.0));
        assert_eq!(o.ghost_strength, 60.0);
    }

    #[test]
    fn a_far_step_gets_a_warning() {
        let mut m = MergeUi::new(Vec::new(), None);
        let row = |ev| ShotRow {
            name: String::new(),
            ev,
            exposure: String::new(),
            thumb: Rgb {
                w: 1,
                h: 1,
                px: vec![0; 3],
            },
        };
        m.rows = vec![row(-4.0), row(0.0), row(1.0)];
        m.keep = vec![true; 3];
        m.uses = vec![Use::default(); 3];
        m.reference = 1;
        assert!(m.row_warning(0).is_some());
        assert!(m.row_warning(2).is_none());
        // Leaving the far photo out removes the warning from its neighbour too.
        m.keep[0] = false;
        assert!(m.row_warning(0).is_none() && m.row_warning(1).is_none());
    }
}
