//! Left panel (BUILD_PLAN §7, §8): presets with small pictures of the open photo, My Presets, Last Edits,
//! the history and snapshots. Resting the pointer on a preset or Last Edit shows it on the picture until the
//! pointer leaves.

use crate::i18n::{tr, trf};
use crate::library::{category_keys, date, Library, NameStatus, EXT};
use azo_ui::history::{History, Snapshots};
use dynamazo_core::Develop;
use egui::{vec2, Color32, RichText, Sense, TextureHandle, Ui};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// Size of a preset picture in the grid.
const CELL: egui::Vec2 = vec2(128.0, 86.0);
const YELLOW: Color32 = Color32::from_rgb(240, 200, 80);

/// Changes only when the settings change; keys the preset pictures.
pub fn settings_hash(s: &Develop) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(s).unwrap_or_default().hash(&mut h);
    h.finish()
}

#[derive(Default)]
pub struct LeftState {
    pub category: String,
    pub search: String,
    /// Preset pictures by key, with the hash of the settings they show.
    pub thumbs: HashMap<String, (u64, TextureHandle)>,
    asked: HashMap<String, u64>,
    /// The Save Preset dialog with the name typed so far.
    save_name: Option<String>,
    /// A preset being renamed: key and new name.
    rename: Option<(String, String)>,
    /// A snapshot being renamed: index and new name.
    snap_rename: Option<(usize, String)>,
}

impl LeftState {
    pub fn new() -> Self {
        Self {
            category: "all".into(),
            ..Default::default()
        }
    }

    /// A new picture: every preset picture is out of date.
    pub fn new_picture(&mut self) {
        self.thumbs.clear();
        self.asked.clear();
    }

    /// Presets of the shown category whose picture is missing or out of date (and not asked for yet).
    pub fn wanted(&mut self, lib: &Library) -> Vec<(String, Develop)> {
        let mut v = Vec::new();
        for (key, _, s) in shown(self, lib) {
            let h = settings_hash(&s);
            let have = self.thumbs.get(&key).is_some_and(|t| t.0 == h);
            if !have && self.asked.get(&key) != Some(&h) {
                self.asked.insert(key.clone(), h);
                v.push((key, s));
            }
        }
        v
    }

    /// Every asked-for picture has arrived.
    pub fn complete(&self) -> bool {
        self.asked
            .iter()
            .all(|(k, h)| self.thumbs.get(k).is_some_and(|t| t.0 == *h))
    }

    pub fn thumb_arrived(&mut self, key: String, tex: TextureHandle) {
        if let Some(&h) = self.asked.get(&key) {
            self.thumbs.insert(key, (h, tex));
        }
    }
}

/// A snapshot restores the whole state, local adjustments included (even none): marked by `present`.
/// Presets and Last Edits leave it unset, so the picture keeps its own local adjustments.
fn whole(s: &Develop) -> Develop {
    let mut s = s.clone();
    s.local.present = true;
    s
}

/// What the user asked for in the panel.
pub enum LeftAsk {
    /// Use these settings; `key` is set for a preset.
    Apply {
        label: String,
        set: Box<Develop>,
        key: Option<String>,
    },
    History(usize),
    /// The library changed and must be saved.
    LibraryChanged,
    Message(String, bool),
}

#[derive(Default)]
pub struct LeftOut {
    /// Settings shown while the pointer rests on a preset.
    pub hover: Option<Develop>,
    pub asks: Vec<LeftAsk>,
}

/// Presets of the chosen category that match the search: key, name and settings.
fn shown(st: &LeftState, lib: &Library) -> Vec<(String, String, Develop)> {
    let q = st.search.trim().to_lowercase();
    let cat = if q.is_empty() {
        st.category.as_str()
    } else {
        "all"
    };
    lib.members(cat)
        .into_iter()
        .filter_map(|k| lib.resolve(&k).map(|(n, s)| (k, n, s)))
        .filter(|(_, n, _)| q.is_empty() || n.to_lowercase().contains(&q))
        .collect()
}

fn category_name(key: &str) -> String {
    tr(&format!("cat.{key}")).to_string()
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    st: &mut LeftState,
    lib: &mut Library,
    history: &History<Develop>,
    snaps: &mut Snapshots<Develop>,
    current: &Develop,
    has_doc: bool,
) -> LeftOut {
    let mut out = LeftOut::default();
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(6.0);
        ui.add(
            egui::TextEdit::singleline(&mut st.search)
                .hint_text(tr("left.search"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new(tr("left.presets")).strong())
            .id_salt("presets")
            .default_open(true)
            .show(ui, |ui| presets(ui, st, lib, current, has_doc, &mut out));
        egui::CollapsingHeader::new(RichText::new(tr("left.last_edits")).strong())
            .id_salt("last_edits")
            .default_open(false)
            .show(ui, |ui| last_edits(ui, lib, has_doc, &mut out));
        egui::CollapsingHeader::new(RichText::new(tr("left.history")).strong())
            .id_salt("history")
            .default_open(true)
            .show(ui, |ui| history_list(ui, history, &mut out));
        egui::CollapsingHeader::new(RichText::new(tr("left.snapshots")).strong())
            .id_salt("snapshots")
            .default_open(true)
            .show(ui, |ui| {
                snapshots(ui, st, snaps, current, has_doc, &mut out)
            });
    });
    dialogs(ui.ctx(), st, lib, current, &mut out);
    out
}

fn presets(
    ui: &mut Ui,
    st: &mut LeftState,
    lib: &mut Library,
    current: &Develop,
    has_doc: bool,
    out: &mut LeftOut,
) {
    if st.search.trim().is_empty() {
        egui::ComboBox::from_id_salt("category")
            .width(ui.available_width() - 8.0)
            .selected_text(category_name(&st.category))
            .show_ui(ui, |ui| {
                for k in category_keys() {
                    let n = lib.members(k).len();
                    let text = format!("{}  ({n})", category_name(k));
                    ui.selectable_value(&mut st.category, k.to_string(), text);
                }
            });
    } else {
        ui.weak(tr("left.search_all"));
    }
    ui.add_space(4.0);
    let list = shown(st, lib);
    if list.is_empty() {
        ui.weak(tr("left.none"));
    }
    let cols = ((ui.available_width() + 6.0) / (CELL.x + 6.0))
        .floor()
        .max(1.0) as usize;
    egui::Grid::new("preset_grid")
        .spacing(vec2(6.0, 6.0))
        .show(ui, |ui| {
            for (i, (key, name, s)) in list.iter().enumerate() {
                cell(ui, st, lib, key, name, s, current, has_doc, out);
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(has_doc, egui::Button::new(tr("left.save")))
            .clicked()
        {
            st.save_name = Some(String::new());
        }
        if ui.button(tr("left.import")).clicked() {
            import(lib, out);
        }
        let mine = !lib.members("mine").is_empty();
        if ui
            .add_enabled(mine, egui::Button::new(tr("left.export_all")))
            .clicked()
        {
            export_all(lib, out);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn cell(
    ui: &mut Ui,
    st: &mut LeftState,
    lib: &mut Library,
    key: &str,
    name: &str,
    s: &Develop,
    current: &Develop,
    has_doc: bool,
    out: &mut LeftOut,
) {
    ui.vertical(|ui| {
        ui.set_width(CELL.x);
        let (rect, resp) = ui.allocate_exact_size(CELL, Sense::click());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 3.0, Color32::from_gray(36));
        if let Some((_, tex)) = st.thumbs.get(key) {
            let size = tex.resolution_vec2();
            let k = (CELL.x / size.x).min(CELL.y / size.y);
            let r = egui::Rect::from_center_size(rect.center(), size * k);
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            p.image(tex.id(), r, uv, Color32::WHITE);
        }
        let selected = *s == crate::library::look(current);
        if selected || resp.hovered() {
            let c = if selected {
                YELLOW
            } else {
                Color32::from_gray(160)
            };
            p.rect_stroke(
                rect,
                3.0,
                egui::Stroke::new(1.5, c),
                egui::StrokeKind::Inside,
            );
        }
        let fav = lib.is_favorite(key);
        if fav {
            p.text(
                rect.right_top() + vec2(-4.0, 2.0),
                egui::Align2::RIGHT_TOP,
                "★",
                egui::FontId::proportional(15.0),
                YELLOW,
            );
        }
        if has_doc && resp.hovered() {
            out.hover = Some(s.clone());
        }
        if has_doc && resp.clicked() {
            out.asks.push(LeftAsk::Apply {
                label: name.to_string(),
                set: Box::new(s.clone()),
                key: Some(key.to_string()),
            });
        }
        let own = key.starts_with("u:");
        let imported = lib
            .user(key.trim_start_matches("u:"))
            .is_some_and(|p| p.imported);
        resp.on_hover_text(name).context_menu(|ui| {
            let fav_text = if fav {
                tr("left.unfavorite")
            } else {
                tr("left.favorite")
            };
            if ui.button(fav_text).clicked() {
                lib.toggle_favorite(key);
                out.asks.push(LeftAsk::LibraryChanged);
                ui.close();
            }
            if own {
                ui.separator();
                if !imported && ui.button(tr("left.update")).clicked() {
                    lib.update(key, current);
                    out.asks.push(LeftAsk::LibraryChanged);
                    out.asks
                        .push(LeftAsk::Message(trf("left.updated", &[&name]), false));
                    ui.close();
                }
                if ui.button(tr("left.rename")).clicked() {
                    st.rename = Some((key.to_string(), name.to_string()));
                    ui.close();
                }
                if ui.button(tr("left.export")).clicked() {
                    export_one(lib, key, name, out);
                    ui.close();
                }
                if ui.button(tr("left.delete")).clicked() {
                    lib.delete(key);
                    out.asks.push(LeftAsk::LibraryChanged);
                    ui.close();
                }
            }
        });
        ui.add(egui::Label::new(RichText::new(name).small()).truncate());
    });
}

fn last_edits(ui: &mut Ui, lib: &mut Library, has_doc: bool, out: &mut LeftOut) {
    if lib.last_edits.is_empty() {
        ui.weak(tr("left.no_last_edits"));
        return;
    }
    let mut remove = None;
    for (i, e) in lib.last_edits.iter().enumerate() {
        ui.horizontal(|ui| {
            let text = format!("{}  ·  {}", e.picture, date(e.when));
            let r = ui.add(egui::Label::new(text).sense(Sense::click()).truncate());
            if has_doc && r.hovered() {
                out.hover = Some(e.settings.clone());
            }
            if has_doc && r.clicked() {
                out.asks.push(LeftAsk::Apply {
                    label: tr("left.last_edit").to_string(),
                    set: Box::new(e.settings.clone()),
                    key: None,
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("✕")
                    .on_hover_text(tr("left.remove"))
                    .clicked()
                {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        lib.remove_last_edit(i);
        out.asks.push(LeftAsk::LibraryChanged);
    }
}

fn history_list(ui: &mut Ui, h: &History<Develop>, out: &mut LeftOut) {
    let pos = h.pos();
    for (i, step) in h.steps().iter().enumerate() {
        let color = match i.cmp(&pos) {
            std::cmp::Ordering::Equal => YELLOW,
            std::cmp::Ordering::Less => Color32::from_gray(210),
            std::cmp::Ordering::Greater => Color32::from_gray(120),
        };
        let r = ui.add(
            egui::Label::new(RichText::new(format!("{}. {}", i + 1, step.label)).color(color))
                .sense(Sense::click())
                .truncate(),
        );
        if r.clicked() && i != pos {
            out.asks.push(LeftAsk::History(i));
        }
    }
}

fn snapshots(
    ui: &mut Ui,
    st: &mut LeftState,
    snaps: &mut Snapshots<Develop>,
    current: &Develop,
    has_doc: bool,
    out: &mut LeftOut,
) {
    if ui
        .add_enabled(has_doc, egui::Button::new(tr("left.take_snapshot")))
        .clicked()
    {
        snaps.take(tr("left.snapshot"), current);
    }
    let mut action = None;
    for (i, s) in snaps.list.iter().enumerate() {
        let r = ui.add(egui::Label::new(&s.name).sense(Sense::click()).truncate());
        if has_doc && r.hovered() {
            out.hover = Some(whole(&s.settings));
        }
        if has_doc && r.clicked() {
            out.asks.push(LeftAsk::Apply {
                label: s.name.clone(),
                set: Box::new(whole(&s.settings)),
                key: None,
            });
        }
        r.context_menu(|ui| {
            if ui.button(tr("left.update")).clicked() {
                action = Some((i, 0));
                ui.close();
            }
            if ui.button(tr("left.rename")).clicked() {
                st.snap_rename = Some((i, s.name.clone()));
                ui.close();
            }
            if ui.button(tr("left.delete")).clicked() {
                action = Some((i, 1));
                ui.close();
            }
        });
    }
    match action {
        Some((i, 0)) => snaps.update(i, current),
        Some((i, _)) => snaps.delete(i),
        None => {}
    }
    if let Some((i, name)) = &mut st.snap_rename {
        let mut done = false;
        ui.horizontal(|ui| {
            let r = ui.text_edit_singleline(name);
            if r.lost_focus() || ui.button("✓").clicked() {
                done = true;
            }
            r.request_focus();
        });
        if done {
            snaps.rename(*i, name);
            st.snap_rename = None;
        }
    }
}

/// Save Preset and Rename windows.
fn dialogs(
    ctx: &egui::Context,
    st: &mut LeftState,
    lib: &mut Library,
    current: &Develop,
    out: &mut LeftOut,
) {
    let (enter, esc) = azo_ui::widgets::dialog_keys(ctx);
    if let Some(name) = &mut st.save_name {
        let mut close = esc;
        egui::Window::new(tr("left.save_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(tr("left.name"));
                ui.text_edit_singleline(name).request_focus();
                let status = lib.name_status(name);
                match status {
                    NameStatus::UpdatesExisting => {
                        ui.colored_label(YELLOW, tr("left.name_updates"));
                    }
                    NameStatus::Builtin => {
                        ui.colored_label(Color32::from_rgb(230, 90, 90), tr("left.name_builtin"));
                    }
                    _ => {}
                }
                let ok = matches!(status, NameStatus::New | NameStatus::UpdatesExisting);
                ui.horizontal(|ui| {
                    if azo_ui::widgets::default_button_enabled(
                        ui,
                        tr("left.save_button"),
                        enter,
                        ok,
                    ) {
                        match lib.save_preset(name, current) {
                            Ok(_) => {
                                out.asks.push(LeftAsk::LibraryChanged);
                                out.asks.push(LeftAsk::Message(
                                    trf("left.saved", &[&name.trim()]),
                                    false,
                                ));
                                st.category = "mine".into();
                            }
                            Err(e) => out.asks.push(LeftAsk::Message(e.to_string(), true)),
                        }
                        close = true;
                    }
                    if azo_ui::widgets::cancel_button(ui, tr("left.cancel"), false) {
                        close = true;
                    }
                });
            });
        if close {
            st.save_name = None;
        }
    }
    if let Some((key, name)) = &mut st.rename {
        let mut close = esc;
        egui::Window::new(tr("left.rename_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.text_edit_singleline(name).request_focus();
                ui.horizontal(|ui| {
                    if azo_ui::widgets::default_button(ui, tr("left.rename"), enter) {
                        match lib.rename(key, name) {
                            Ok(()) => out.asks.push(LeftAsk::LibraryChanged),
                            Err(e) => out.asks.push(LeftAsk::Message(e.to_string(), true)),
                        }
                        close = true;
                    }
                    if azo_ui::widgets::cancel_button(ui, tr("left.cancel"), false) {
                        close = true;
                    }
                });
            });
        if close {
            st.rename = None;
        }
    }
}

fn import(lib: &mut Library, out: &mut LeftOut) {
    let Some(files) = rfd::FileDialog::new()
        .set_title(tr("left.import_title"))
        .add_filter(tr("left.preset_files"), &[EXT, "json"])
        .pick_files()
    else {
        return;
    };
    let (n, errors) = lib.import(&files);
    if n > 0 {
        out.asks.push(LeftAsk::LibraryChanged);
        out.asks
            .push(LeftAsk::Message(trf("left.imported", &[&n]), false));
    }
    for e in errors {
        out.asks.push(LeftAsk::Message(e, true));
    }
}

fn export_one(lib: &Library, key: &str, name: &str, out: &mut LeftOut) {
    let Some(path) = rfd::FileDialog::new()
        .set_title(tr("left.export"))
        .set_file_name(format!("{}.{EXT}", crate::library::safe_file_name(name)))
        .add_filter(tr("left.preset_files"), &[EXT])
        .save_file()
    else {
        return;
    };
    match lib.export(key, &path) {
        Ok(()) => out.asks.push(LeftAsk::Message(
            trf("left.exported", &[&path.display()]),
            false,
        )),
        Err(e) => out.asks.push(LeftAsk::Message(format!("{e:#}"), true)),
    }
}

fn export_all(lib: &Library, out: &mut LeftOut) {
    let Some(dir) = rfd::FileDialog::new()
        .set_title(tr("left.export_all"))
        .pick_folder()
    else {
        return;
    };
    match lib.export_all(&dir) {
        Ok(n) => out.asks.push(LeftAsk::Message(
            trf("left.exported_all", &[&n, &dir.display()]),
            false,
        )),
        Err(e) => out.asks.push(LeftAsk::Message(format!("{e:#}"), true)),
    }
}

/// Every translation key the panel builds at run time.
#[cfg(test)]
pub fn built_keys() -> Vec<String> {
    category_keys()
        .into_iter()
        .map(|k| format!("cat.{k}"))
        .collect()
}
