//! The editor window (BUILD_PLAN §8): picture in the middle, loupe, histogram and settings on the right.

use crate::i18n::{tr, trf};
use crate::left::{self, LeftAsk, LeftOut, LeftState};
use crate::library::Library;
use crate::merge::{find_window, Ask, FindUi, MergeUi};
use crate::panel;
use crate::prefs::Prefs;
use crate::worker::{self, Doc, Done, Job, Purpose, Rgb};
use azo_core::image::Region;
use azo_ui::history::{History, Snapshots};
use azo_ui::view::{self, CompareMode, View, ZoomPref};
use crossbeam_channel::{Receiver, Sender};
use dynamazo_core::screen::Histogram;
use dynamazo_core::{presets, Develop, SceneStats};
use egui::{Color32, Key, Modifiers, Pos2, TextureHandle, TextureOptions};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the view and pointer must rest before a sharp part or the loupe is rendered.
const REST: Duration = Duration::from_millis(180);
/// Side of the loupe in points.
const LOUPE: f32 = 300.0;
/// Largest sharp part rendered for the view, in full-size pixels.
const MAX_TILE: u64 = 64_000_000;

/// File types the open dialog offers.
const OPEN_TYPES: &[&str] = &[
    "rw2", "dng", "cr2", "cr3", "nef", "arw", "orf", "raf", "pef", "srw", "jpg", "jpeg", "tif",
    "tiff", "png",
];

/// A sharp render of part of the picture.
struct Part {
    gen: u64,
    region: Region,
    after: TextureHandle,
    before: TextureHandle,
}

/// The opened picture and what the window shows of it.
struct Opened {
    doc: Arc<Doc>,
    before: TextureHandle,
    after: Option<TextureHandle>,
    shown_gen: u64,
    histogram: Option<Histogram>,
    stats: Option<SceneStats>,
    ms: f32,
    tile: Option<Part>,
    tile_asked: Option<(u64, Region, u32)>,
    loupe: Option<Part>,
    loupe_asked: Option<(u64, Region)>,
}

struct Toast {
    text: String,
    error: bool,
    until: Instant,
}

/// Screenshot mode for documentation and checks: `DYNAMAZO_SCREENSHOT=out.png` opens the files given on the
/// command line, waits for the finished preview, saves a picture of the window and quits. Optional:
/// `DYNAMAZO_SET=drama=moody,depth=strong,exposure=20`, `DYNAMAZO_COMPARE=split|side`, `DYNAMAZO_ZOOM=100`,
/// `DYNAMAZO_LOUPE=x,y` (a spot in full-size pixels) and `DYNAMAZO_FULLSCREEN=1`.
struct Demo {
    shot: PathBuf,
    set: Option<String>,
    loupe: Option<Pos2>,
    zoom: Option<f32>,
    compare: Option<CompareMode>,
    fullscreen: bool,
    /// Stay in the merge window and take the picture there.
    merge: bool,
    find: Option<PathBuf>,
    /// Built-in preset number to apply after opening.
    preset: Option<u8>,
    /// Scroll the settings to the end (finishing steps).
    panel_end: bool,
    stage: u8,
    frames: u32,
}

impl Demo {
    fn from_env() -> Option<Self> {
        let shot = std::env::var_os("DYNAMAZO_SCREENSHOT")?;
        let var = |k| std::env::var(k).ok();
        Some(Self {
            shot: PathBuf::from(shot),
            set: var("DYNAMAZO_SET"),
            loupe: var("DYNAMAZO_LOUPE").and_then(|s| {
                let (x, y) = s.split_once(',')?;
                Some(Pos2::new(x.trim().parse().ok()?, y.trim().parse().ok()?))
            }),
            zoom: var("DYNAMAZO_ZOOM").and_then(|z| z.parse().ok()),
            compare: var("DYNAMAZO_COMPARE").and_then(|c| match c.as_str() {
                "split" => Some(CompareMode::Split),
                "side" => Some(CompareMode::Side),
                _ => None,
            }),
            fullscreen: var("DYNAMAZO_FULLSCREEN").is_some(),
            merge: var("DYNAMAZO_MERGE").is_some(),
            find: var("DYNAMAZO_FIND").map(PathBuf::from),
            preset: var("DYNAMAZO_PRESET").and_then(|p| p.parse().ok()),
            panel_end: var("DYNAMAZO_PANEL_END").is_some(),
            stage: 0,
            frames: 0,
        })
    }
}

pub struct DynamazoApp {
    ctx: egui::Context,
    prefs: Prefs,
    jobs: Sender<Job>,
    done: Receiver<Done>,
    doc: Option<Opened>,
    /// What the worker is busy with (shown in the status bar).
    busy: Option<String>,
    set: Develop,
    history: History<Develop>,
    /// Counts setting changes; every preview and sharp part carries the one it was made for.
    gen: u64,
    view: View,
    fullscreen: bool,
    /// Last view position and when it last changed.
    view_key: (f32, f32, f32, f32, f32),
    view_moved: Instant,
    /// Pointer over the picture (full-size pixels) and since when it rests there.
    hover: Option<Pos2>,
    hover_moved: Instant,
    /// The loupe shows this spot instead of the pointer (screenshot mode).
    loupe_spot: Option<Pos2>,
    hold_before: bool,
    toasts: Vec<Toast>,
    demo: Option<Demo>,
    show_about: bool,
    /// The merge window's series; kept after "Create HDR" for "Back to merge".
    merge: Option<MergeUi>,
    /// The merge window is shown instead of the editor.
    in_merge: bool,
    /// The picture in the editor was made in the merge window.
    from_merge: bool,
    find: Option<FindUi>,
    lib: Library,
    left: LeftState,
    snaps: Snapshots<Develop>,
    /// Settings shown while the pointer rests on a preset, Last Edit or snapshot.
    hover_set: Option<Develop>,
    /// Counts opened pictures; preset pictures carry the one they belong to.
    pic: u64,
    /// Settings of the export being written, for Last Edits.
    exporting: Option<Develop>,
}

impl DynamazoApp {
    pub fn new(cc: &eframe::CreationContext, prefs: Prefs, files: Vec<PathBuf>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let wake = {
            let c = ctx.clone();
            move || c.request_repaint()
        };
        let (jobs, done) = worker::spawn(wake);
        let view = View::new(prefs.compare, ZoomPref::Fit);
        let mut app = Self {
            ctx,
            prefs,
            jobs,
            done,
            doc: None,
            busy: None,
            set: Develop::default(),
            history: History::new(tr("history.open"), Develop::default()),
            gen: 0,
            view,
            fullscreen: false,
            view_key: Default::default(),
            view_moved: Instant::now(),
            hover: None,
            hover_moved: Instant::now(),
            loupe_spot: None,
            hold_before: false,
            toasts: Vec::new(),
            demo: Demo::from_env(),
            show_about: false,
            merge: None,
            in_merge: false,
            from_merge: false,
            find: None,
            lib: Library::load_from(&Library::path()),
            left: LeftState::new(),
            snaps: Snapshots::default(),
            hover_set: None,
            pic: 0,
            exporting: None,
        };
        if let Some(d) = &app.demo {
            app.loupe_spot = d.loupe;
        }
        if let Some(dir) = app.demo.as_ref().and_then(|d| d.find.clone()) {
            app.find_in(dir);
        } else if !files.is_empty() {
            app.open(files);
        }
        app
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            error,
            until: Instant::now() + Duration::from_secs(if error { 8 } else { 4 }),
        });
    }

    fn save_prefs(&mut self) {
        self.prefs.compare = self.view.compare;
        if let Err(e) = self.prefs.save_to(&Prefs::path()) {
            self.toast(trf("toast.prefs_failed", &[&e]), true);
        }
    }

    fn open(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if let Some(dir) = paths[0].parent() {
            self.prefs.last_folder = Some(dir.to_path_buf());
        }
        if paths.len() > 1 {
            self.start_merge(paths, None);
            return;
        }
        self.busy = Some(tr("busy.opening").to_string());
        let _ = self.jobs.send(Job::Open(paths));
    }

    /// Opens the merge window with a series.
    fn start_merge(&mut self, paths: Vec<PathBuf>, step: Option<f64>) {
        self.set_fullscreen(false);
        let _ = self.jobs.send(Job::Gather {
            paths: paths.clone(),
            step,
        });
        self.merge = Some(MergeUi::new(paths, step));
        self.in_merge = true;
    }

    fn find_dialog(&mut self) {
        let mut d = rfd::FileDialog::new().set_title(tr("find.title"));
        if let Some(f) = &self.prefs.last_folder {
            d = d.set_directory(f);
        }
        if let Some(dir) = d.pick_folder() {
            self.prefs.last_folder = Some(dir.clone());
            self.find_in(dir);
        }
    }

    fn find_in(&mut self, dir: PathBuf) {
        let _ = self.jobs.send(Job::Find(dir.clone()));
        self.find = Some(FindUi { dir, result: None });
    }

    /// Sends a new merge preview when the merge options changed.
    fn merge_tick(&mut self) {
        let Some(m) = &mut self.merge else {
            return;
        };
        if self.in_merge && !m.loading && !m.rows.is_empty() && m.gen != m.asked_gen {
            m.asked_gen = m.gen;
            let _ = self.jobs.send(Job::MergePreview {
                gen: m.gen,
                opt: m.preview_options(),
                keep: m.keep.clone(),
                look: m.look,
            });
        }
    }

    fn merge_ask(&mut self, ask: Ask) {
        let Some(m) = &mut self.merge else {
            return;
        };
        match ask {
            Ask::Regather(step) => {
                let paths = m.paths.clone();
                self.start_merge(paths, Some(step));
            }
            Ask::Create => {
                m.creating = true;
                let n = m.keep.iter().filter(|k| **k).count();
                self.busy = Some(trf("busy.merging", &[&n]));
                let _ = self.jobs.send(Job::Create {
                    opt: m.opt,
                    keep: m.keep.clone(),
                });
            }
            Ask::BackToEditor => self.in_merge = false,
        }
    }

    fn open_dialog(&mut self) {
        let mut d = rfd::FileDialog::new()
            .set_title(tr("dialog.open_title"))
            .add_filter(tr("dialog.photos"), OPEN_TYPES);
        if let Some(f) = &self.prefs.last_folder {
            d = d.set_directory(f);
        }
        if let Some(files) = d.pick_files() {
            self.open(files);
        }
    }

    fn export_dialog(&mut self) {
        let Some(o) = &self.doc else {
            return;
        };
        let stem = o.doc.paths[0]
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "picture".into());
        let mut d = rfd::FileDialog::new()
            .set_title(tr("dialog.export_title"))
            .set_file_name(format!("{stem}-dynamazo.tif"))
            .add_filter("TIFF 16 bit", &["tif", "tiff"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .add_filter("PNG", &["png"]);
        if let Some(f) = o.doc.paths[0].parent() {
            d = d.set_directory(f);
        }
        if let Some(path) = d.save_file() {
            self.busy = Some(tr("busy.exporting").to_string());
            self.exporting = Some(self.set.clone());
            let _ = self.jobs.send(Job::Export {
                set: self.set.clone(),
                path,
            });
        }
    }

    /// What the picture shows: the settings, or a preset the pointer rests on.
    fn shown(&self) -> &Develop {
        self.hover_set.as_ref().unwrap_or(&self.set)
    }

    /// The settings changed: render a new preview.
    fn changed(&mut self) {
        self.gen += 1;
        if self.doc.is_some() {
            let _ = self.jobs.send(Job::Preview {
                gen: self.gen,
                set: self.shown().clone(),
            });
        }
    }

    fn save_library(&mut self) {
        if let Err(e) = self.lib.save_to(&Library::path()) {
            self.toast(trf("toast.prefs_failed", &[&e]), true);
        }
    }

    fn left_asks(&mut self, out: LeftOut) {
        if out.hover != self.hover_set {
            self.hover_set = out.hover;
            self.changed();
        }
        for a in out.asks {
            match a {
                LeftAsk::Apply { label, set, key } => {
                    self.hover_set = None;
                    self.set = *set;
                    self.changed();
                    self.commit(&label);
                    if let Some(k) = key {
                        self.lib.mark_used(&k);
                        self.save_library();
                    }
                }
                LeftAsk::History(i) => {
                    if let Some(s) = self.history.select(i) {
                        self.set = s;
                        self.changed();
                    }
                }
                LeftAsk::LibraryChanged => self.save_library(),
                LeftAsk::Message(m, error) => self.toast(m, error),
            }
        }
    }

    fn commit(&mut self, label: &str) {
        self.history.commit(label, &self.set);
    }

    fn undo(&mut self) {
        if let Some(s) = self.history.undo() {
            self.set = s;
            self.changed();
        }
    }

    fn redo(&mut self) {
        if let Some(s) = self.history.redo() {
            self.set = s;
            self.changed();
        }
    }

    fn reset_all(&mut self) {
        self.set = Develop::default();
        self.changed();
        self.commit(tr("history.reset_all"));
    }

    fn set_fullscreen(&mut self, on: bool) {
        if on == self.fullscreen || (on && self.doc.is_none()) {
            return;
        }
        self.fullscreen = on;
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        if on {
            self.toast(tr("toast.fullscreen"), false);
        }
    }

    fn texture(&self, name: &str, rgb: &Rgb, sharp: bool) -> TextureHandle {
        let opt = if sharp {
            TextureOptions::NEAREST
        } else {
            TextureOptions::LINEAR
        };
        self.ctx.load_texture(name, rgb.color_image(), opt)
    }

    fn handle_messages(&mut self) {
        while let Ok(d) = self.done.try_recv() {
            match d {
                Done::Opened { doc, original } => {
                    self.busy = None;
                    self.from_merge = self.merge.as_ref().is_some_and(|m| m.creating);
                    if let Some(m) = &mut self.merge {
                        m.creating = false;
                    }
                    if !self.from_merge {
                        self.merge = None;
                    }
                    self.in_merge = false;
                    let before = self.texture("before", &original, false);
                    self.view.reset_for(doc.scene.w, doc.scene.h);
                    for w in &doc.warnings {
                        self.toasts.push(Toast {
                            text: w.clone(),
                            error: false,
                            until: Instant::now() + Duration::from_secs(8),
                        });
                    }
                    self.toast(trf("toast.opened", &[&doc.name]), false);
                    self.doc = Some(Opened {
                        doc,
                        before,
                        after: None,
                        shown_gen: 0,
                        histogram: None,
                        stats: None,
                        ms: 0.0,
                        tile: None,
                        tile_asked: None,
                        loupe: None,
                        loupe_asked: None,
                    });
                    self.set = if self.from_merge {
                        presets::first().settings()
                    } else {
                        Develop::default()
                    };
                    self.pic += 1;
                    self.left.new_picture();
                    self.snaps = Snapshots::default();
                    self.hover_set = None;
                    let preset = self.demo.as_ref().and_then(|d| d.preset);
                    if let Some(p) = presets::PRESETS.iter().find(|p| Some(p.number) == preset) {
                        self.set = p.settings();
                    }
                    if let Some(text) = self.demo.as_ref().and_then(|d| d.set.clone()) {
                        if let Err(e) = self.set.apply_text(&text) {
                            eprintln!("DYNAMAZO_SET: {e}");
                        }
                    }
                    self.history = History::new(tr("history.open"), self.set.clone());
                    self.changed();
                }
                Done::OpenFailed(e) => {
                    self.busy = None;
                    self.toast(trf("toast.open_failed", &[&e]), true);
                    if let Some(d) = &self.demo {
                        eprintln!("cannot open: {e}");
                        let _ = d;
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                Done::Preview {
                    gen,
                    image,
                    histogram,
                    stats,
                    ms,
                } => {
                    let tex = self.texture("after", &image, false);
                    if let Some(o) = &mut self.doc {
                        o.after = Some(tex);
                        o.shown_gen = gen;
                        o.histogram = Some(histogram);
                        o.stats = Some(stats);
                        o.ms = ms;
                    }
                }
                Done::Region {
                    gen,
                    purpose,
                    region,
                    after,
                    before,
                } => {
                    let sharp = purpose == Purpose::Loupe || self.view.zoom >= 2.0;
                    let part = Part {
                        gen,
                        region,
                        after: self.texture("part", &after, sharp),
                        before: self.texture("part_before", &before, sharp),
                    };
                    if let Some(o) = &mut self.doc {
                        match purpose {
                            Purpose::Tile => o.tile = Some(part),
                            Purpose::Loupe => o.loupe = Some(part),
                        }
                    }
                }
                Done::Gathered {
                    rows,
                    reference,
                    warnings,
                } => {
                    if let Some(m) = &mut self.merge {
                        m.gathered(&self.ctx, rows, reference, warnings);
                    }
                }
                Done::GatherFailed {
                    message,
                    needs_step,
                } => {
                    if let Some(m) = &mut self.merge {
                        m.gather_failed(message, needs_step);
                    }
                }
                Done::MergePreview {
                    gen,
                    image,
                    uses,
                    warnings,
                    ms,
                } => {
                    if let Some(m) = &mut self.merge {
                        m.previewed(&self.ctx, gen, &image, uses, warnings, ms);
                    }
                }
                Done::MergeFailed(e) => {
                    self.busy = None;
                    if let Some(m) = &mut self.merge {
                        m.merge_failed(e);
                    }
                }
                Done::Found(r) => {
                    if let Some(f) = &mut self.find {
                        f.result = Some(r);
                    }
                }
                Done::Thumb { pic, key, image } => {
                    if pic == self.pic {
                        let tex = self.texture(&format!("thumb {key}"), &image, false);
                        self.left.thumb_arrived(key, tex);
                    }
                }
                Done::Exported(p) => {
                    self.busy = None;
                    if let Some(s) = self.exporting.take() {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        self.lib.record_last_edit(&name, &s);
                        self.save_library();
                    }
                    self.toast(trf("toast.exported", &[&p.display()]), false);
                }
                Done::ExportFailed(e) => {
                    self.busy = None;
                    self.exporting = None;
                    self.toast(trf("toast.export_failed", &[&e]), true);
                }
            }
        }
    }

    /// Sharp part of the view and the loupe, once the view and the pointer rest.
    fn schedule(&mut self, pointer_down: bool) {
        let shown = self.shown().clone();
        let Some(o) = &mut self.doc else {
            return;
        };
        let v = &self.view;
        let key = (v.zoom, v.center.x, v.center.y, v.pane.x, v.pane.y);
        if key != self.view_key {
            self.view_key = key;
            self.view_moved = Instant::now();
        }
        if pointer_down || o.shown_gen != self.gen {
            return;
        }
        let now = Instant::now();
        // The preview is enlarged on screen: render the visible part at screen sharpness.
        let preview_scale = o.doc.preview.w as f32 / o.doc.scene.w as f32;
        if now - self.view_moved >= REST && v.zoom > preview_scale * 1.05 {
            let region = v.visible_region();
            let scale = v.zoom.min(1.0);
            let level = (scale * 1000.0) as u32;
            let pixels = region.w as u64 * region.h as u64;
            if pixels > 0 && pixels <= MAX_TILE && o.tile_asked != Some((self.gen, region, level)) {
                o.tile_asked = Some((self.gen, region, level));
                let _ = self.jobs.send(Job::Region {
                    gen: self.gen,
                    set: shown.clone(),
                    region,
                    scale,
                    purpose: Purpose::Tile,
                });
            }
        }
        // Loupe: 1:1 around the pointer.
        if self.prefs.show_loupe && !self.fullscreen {
            let spot = self.loupe_spot.or(self.hover);
            if let Some(c) =
                spot.filter(|_| self.loupe_spot.is_some() || now - self.hover_moved >= REST)
            {
                let side = (LOUPE * v.ppp).round() as u32;
                let x = (c.x as i64 - side as i64 / 2)
                    .clamp(0, (o.doc.scene.w as i64 - side as i64).max(0));
                let y = (c.y as i64 - side as i64 / 2)
                    .clamp(0, (o.doc.scene.h as i64 - side as i64).max(0));
                let region = Region {
                    x: x as u32,
                    y: y as u32,
                    w: side,
                    h: side,
                };
                if o.loupe_asked != Some((self.gen, region)) {
                    o.loupe_asked = Some((self.gen, region));
                    let _ = self.jobs.send(Job::Region {
                        gen: self.gen,
                        set: shown.clone(),
                        region,
                        scale: 1.0,
                        purpose: Purpose::Loupe,
                    });
                }
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() {
            return;
        }
        let cmd = Modifiers::COMMAND;
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let (open, export, undo, redo, fit, one, zin, zout, full, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(cmd, Key::O),
                i.consume_key(cmd, Key::E) || i.consume_key(cmd, Key::S),
                i.consume_key(cmd, Key::Z),
                i.consume_key(shift, Key::Z) || i.consume_key(cmd, Key::Y),
                i.consume_key(cmd, Key::Num0),
                i.consume_key(cmd, Key::Num1),
                i.consume_key(cmd, Key::Plus) || i.consume_key(cmd, Key::Equals),
                i.consume_key(cmd, Key::Minus),
                i.consume_key(Modifiers::NONE, Key::F11) || i.consume_key(Modifiers::NONE, Key::F),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if open {
            self.open_dialog();
        }
        if export && self.busy.is_none() && !self.in_merge {
            self.export_dialog();
        }
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if let (true, Some(m)) = (self.in_merge, &mut self.merge) {
            if fit {
                m.fit();
            }
            if one {
                m.one_to_one();
            }
        } else {
            if fit {
                self.view.set_fit();
            }
            if one {
                self.view.set_percent(100.0);
            }
        }
        if zin || zout {
            self.view.step(zin);
        }
        if full {
            self.set_fullscreen(!self.fullscreen);
        } else if esc {
            self.set_fullscreen(false);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            self.open(dropped);
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            let has = self.doc.is_some();
            ui.menu_button(tr("menu.file"), |ui| {
                if ui
                    .button(format!("{}  (Ctrl+O)", tr("menu.open")))
                    .clicked()
                {
                    ui.close();
                    self.open_dialog();
                }
                if ui.button(tr("menu.find")).clicked() {
                    ui.close();
                    self.find_dialog();
                }
                let b = egui::Button::new(format!("{}  (Ctrl+E)", tr("menu.export")));
                if ui
                    .add_enabled(has && self.busy.is_none() && !self.in_merge, b)
                    .clicked()
                {
                    ui.close();
                    self.export_dialog();
                }
                ui.separator();
                if ui.button(tr("menu.quit")).clicked() {
                    ui.close();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button(tr("menu.edit"), |ui| {
                let b = egui::Button::new(format!("{}  (Ctrl+Z)", tr("menu.undo")));
                if ui.add_enabled(self.history.can_undo(), b).clicked() {
                    ui.close();
                    self.undo();
                }
                let b = egui::Button::new(format!("{}  (Ctrl+Y)", tr("menu.redo")));
                if ui.add_enabled(self.history.can_redo(), b).clicked() {
                    ui.close();
                    self.redo();
                }
                ui.separator();
                if ui
                    .add_enabled(has, egui::Button::new(tr("menu.reset_all")))
                    .clicked()
                {
                    ui.close();
                    self.reset_all();
                }
            });
            ui.menu_button(tr("menu.view"), |ui| {
                if ui.button(format!("{}  (Ctrl+0)", tr("zoom.fit"))).clicked() {
                    ui.close();
                    self.view.set_fit();
                }
                if ui.button(tr("zoom.fill")).clicked() {
                    ui.close();
                    self.view.set_fill();
                }
                if ui.button("100 %  (Ctrl+1)").clicked() {
                    ui.close();
                    self.view.set_percent(100.0);
                }
                ui.separator();
                for (m, k) in compare_modes() {
                    if ui.radio(self.view.compare == m, tr(k)).clicked() {
                        ui.close();
                        self.view.compare = m;
                        self.save_prefs();
                    }
                }
                ui.separator();
                if ui
                    .checkbox(&mut self.prefs.show_loupe, tr("menu.loupe"))
                    .changed()
                {
                    self.save_prefs();
                }
                let b = egui::Button::new(format!("{}  (F)", tr("menu.fullscreen")));
                if ui.add_enabled(has, b).clicked() {
                    ui.close();
                    self.set_fullscreen(true);
                }
            });
            ui.menu_button(tr("menu.language"), |ui| {
                for (code, name) in azo_ui::i18n::LANGUAGES {
                    if ui.radio(self.prefs.language == *code, *name).clicked() {
                        ui.close();
                        if self.prefs.language != *code {
                            self.prefs.language = code.to_string();
                            self.save_prefs();
                            self.toast(tr("toast.language"), false);
                        }
                    }
                }
            });
            ui.menu_button(tr("menu.help"), |ui| {
                if ui.button(tr("menu.about")).clicked() {
                    ui.close();
                    self.show_about = true;
                }
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button(tr("menu.open")).clicked() {
                self.open_dialog();
            }
            if ui.button(tr("menu.find")).clicked() {
                self.find_dialog();
            }
            if self.from_merge && self.merge.is_some() {
                let b = ui
                    .button(tr("tool.back_to_merge"))
                    .on_hover_text(tr("tool.back_to_merge_hint"));
                if b.clicked() {
                    self.in_merge = true;
                }
            }
            ui.separator();
            let undo = ui
                .add_enabled(self.history.can_undo(), egui::Button::new("↶"))
                .on_hover_text(format!("{}  (Ctrl+Z)", tr("menu.undo")));
            if undo.clicked() {
                self.undo();
            }
            let redo = ui
                .add_enabled(self.history.can_redo(), egui::Button::new("↷"))
                .on_hover_text(format!("{}  (Ctrl+Y)", tr("menu.redo")));
            if redo.clicked() {
                self.redo();
            }
            ui.separator();
            for (m, k) in compare_modes() {
                if ui.selectable_label(self.view.compare == m, tr(k)).clicked() {
                    self.view.compare = m;
                    self.save_prefs();
                }
            }
            let hold = ui
                .add(egui::Button::new(tr("tool.hold")).sense(egui::Sense::click_and_drag()))
                .on_hover_text(tr("tool.hold_hint"));
            self.hold_before = hold.is_pointer_button_down_on();
            ui.separator();
            if ui.button(tr("zoom.fit")).clicked() {
                self.view.set_fit();
            }
            if ui.button("100 %").clicked() {
                self.view.set_percent(100.0);
            }
            if ui.button("−").clicked() {
                self.view.step(false);
            }
            if ui.button("+").clicked() {
                self.view.step(true);
            }
            ui.separator();
            if ui
                .add_enabled(self.doc.is_some(), egui::Button::new("⛶"))
                .on_hover_text(format!("{}  (F)", tr("menu.fullscreen")))
                .clicked()
            {
                self.set_fullscreen(true);
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            if let Some(b) = &self.busy {
                ui.spinner();
                ui.label(b);
                ui.separator();
            }
            if let Some(o) = &self.doc {
                ui.label(format!("{} × {} px", o.doc.scene.w, o.doc.scene.h));
                if let Some(s) = o.stats {
                    ui.separator();
                    ui.label(trf("status.range", &[&format!("{:.1}", s.high - s.low)]));
                }
                ui.separator();
                ui.label(trf("status.preview", &[&format!("{:.0}", o.ms)]));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.busy.is_some();
                let b = egui::Button::new(tr("button.export")).selected(true);
                if ui.add_enabled(self.doc.is_some() && !busy, b).clicked() {
                    self.export_dialog();
                }
            });
        });
    }

    fn right_panel(&mut self, ui: &mut egui::Ui) {
        let to_end = self.demo.as_ref().is_some_and(|d| d.panel_end);
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(6.0);
            let o = self.doc.as_ref();
            if self.prefs.show_loupe {
                let tex = o
                    .and_then(|o| o.loupe.as_ref())
                    .filter(|p| p.gen == self.gen)
                    .map(|p| {
                        if self.hold_before {
                            &p.before
                        } else {
                            &p.after
                        }
                    });
                ui.vertical_centered(|ui| panel::loupe(ui, tex, LOUPE));
                ui.add_space(6.0);
            }
            panel::histogram(ui, o.and_then(|o| o.histogram.as_ref()));
            ui.add_space(6.0);
            let enabled = self.doc.is_some();
            let mut set = self.set.clone();
            let hist = self.doc.as_ref().and_then(|o| o.histogram.as_ref());
            let out = ui
                .add_enabled_ui(enabled, |ui| panel::settings(ui, &mut set, hist))
                .inner;
            if out.edit.changed && set != self.set {
                self.set = set;
                self.changed();
            }
            if out.edit.committed {
                self.commit(&out.label);
            }
            if to_end {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
        });
    }

    fn image_view(&mut self, ui: &mut egui::Ui) {
        let quick = self.hold_before
            || (ui.input(|i| i.key_down(Key::Backslash)) && !ui.ctx().text_edit_focused());
        let gen = self.gen;
        let layers = self.doc.as_ref().map(|o| view::Layers {
            after: o.after.as_ref(),
            before: &o.before,
            tile: o
                .tile
                .as_ref()
                .filter(|t| t.gen == gen)
                .map(|t| (&t.after, &t.before, t.region)),
            overlay: None,
            quick_before: quick,
            bg: Color32::from_gray(30),
            info: if self.fullscreen {
                String::new()
            } else {
                o.doc.name.clone()
            },
        });
        let out = view::show(ui, &mut self.view, layers);
        if out.hover != self.hover {
            self.hover = out.hover;
            self.hover_moved = Instant::now();
        }
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -44.0))
            .show(ctx, |ui| {
                for t in &self.toasts {
                    let fill = if t.error {
                        Color32::from_rgb(120, 30, 30)
                    } else {
                        Color32::from_gray(50)
                    };
                    egui::Frame::popup(ui.style()).fill(fill).show(ui, |ui| {
                        ui.label(&t.text);
                    });
                }
            });
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn about(&mut self, ctx: &egui::Context) {
        let mut open = self.show_about;
        egui::Window::new("Dynamazo")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(tr("about.text"));
                ui.label(format!(
                    "{} {}",
                    tr("about.version"),
                    env!("CARGO_PKG_VERSION")
                ));
            });
        self.show_about = open;
    }

    fn take_screenshot(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.demo else {
            return;
        };
        if d.stage == 2 {
            return;
        }
        let path = d.shot.clone();
        let wake = ctx.clone();
        let cb = egui::ScreenshotCallback::new(move |img| {
            let mut out = azo_core::image::ImageF32::new(img.width() as u32, img.height() as u32);
            for (o, c) in out.data.iter_mut().zip(img.pixels()) {
                *o = [c.r(), c.g(), c.b()].map(|v| v as f32 / 255.0);
            }
            let opt = azo_io::SaveOptions {
                bit_depth: 8,
                transfer: azo_io::Transfer::Encoded,
                ..Default::default()
            };
            if let Err(e) = azo_io::save(&path, &out, opt) {
                eprintln!("screenshot: {e:#}");
            }
            wake.send_viewport_cmd(egui::ViewportCommand::Close);
            wake.request_repaint();
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(cb));
        d.stage = 2;
    }

    fn demo_tick(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.demo.take() else {
            return;
        };
        match d.stage {
            0 if d.find.is_some() => {
                if self.find.as_ref().is_some_and(|f| f.result.is_some()) {
                    d.stage = 1;
                }
            }
            0 if self.in_merge => {
                if let Some(m) = &mut self.merge {
                    if m.ready() {
                        if d.merge {
                            d.stage = 1;
                        } else if !m.creating {
                            self.demo = Some(d);
                            self.merge_ask(Ask::Create);
                            return;
                        }
                    } else if m.error.is_some() && !m.loading && m.shown_gen == m.gen {
                        eprintln!("merge: {}", m.error.clone().unwrap_or_default());
                        d.stage = 1;
                    }
                }
            }
            0 => {
                if let Some(o) = &self.doc {
                    if o.shown_gen == self.gen && self.gen > 0 {
                        if let Some(z) = d.zoom {
                            self.view.set_percent(z);
                        }
                        if let Some(c) = d.compare {
                            self.view.compare = c;
                        }
                        if d.fullscreen {
                            self.set_fullscreen(true);
                        }
                        d.stage = 1;
                    }
                }
            }
            1 => {
                d.frames += 1;
                let Some(o) = self
                    .doc
                    .as_ref()
                    .filter(|_| !self.in_merge && d.find.is_none())
                else {
                    if d.frames > 10 {
                        self.demo = Some(d);
                        self.take_screenshot(ctx);
                        return;
                    }
                    ctx.request_repaint();
                    self.demo = Some(d);
                    return;
                };
                let preview_scale = o.doc.preview.w as f32 / o.doc.scene.w as f32;
                let tile_ok = self.view.zoom <= preview_scale * 1.05
                    || o.tile.as_ref().is_some_and(|t| t.gen == self.gen);
                let loupe_ok = d.loupe.is_none()
                    || self.fullscreen
                    || o.loupe.as_ref().is_some_and(|t| t.gen == self.gen);
                let thumbs_ok = self.left.complete();
                if (tile_ok && loupe_ok && thumbs_ok && d.frames > 10) || d.frames > 3000 {
                    self.demo = Some(d);
                    self.take_screenshot(ctx);
                    return;
                }
            }
            _ => {}
        }
        ctx.request_repaint();
        self.demo = Some(d);
    }
}

fn compare_modes() -> [(CompareMode, &'static str); 3] {
    [
        (CompareMode::Single, "compare.single"),
        (CompareMode::Split, "compare.split"),
        (CompareMode::Side, "compare.side"),
    ]
}

impl eframe::App for DynamazoApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_messages();
        self.demo_tick(ctx);
        self.shortcuts(ctx);
        self.merge_tick();
        let down = ctx.input(|i| i.pointer.any_down());
        self.schedule(down);
        let waiting = self.doc.as_ref().is_some_and(|o| o.shown_gen != self.gen)
            || self
                .merge
                .as_ref()
                .is_some_and(|m| m.loading || m.shown_gen != m.gen)
            || self.find.as_ref().is_some_and(|f| f.result.is_none());
        if self.busy.is_some() || waiting || self.hover.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.in_merge && self.merge.is_some() {
            self.merge_ui(ui);
            self.find_ui(&ctx);
            self.about(&ctx);
            self.toasts(&ctx);
            return;
        }
        if !self.fullscreen {
            egui::Panel::top("menu").show(ui, |ui| self.menu(ui));
            egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
            egui::Panel::bottom("status")
                .exact_size(32.0)
                .show(ui, |ui| self.status_bar(ui));
            egui::Panel::right("right")
                .exact_size(360.0)
                .resizable(false)
                .show(ui, |ui| self.right_panel(ui));
            let has = self.doc.is_some();
            let out = egui::Panel::left("left")
                .exact_size(300.0)
                .resizable(false)
                .show(ui, |ui| {
                    left::show(
                        ui,
                        &mut self.left,
                        &mut self.lib,
                        &self.history,
                        &mut self.snaps,
                        &self.set,
                        has,
                    )
                })
                .inner;
            self.left_asks(out);
            if has {
                let list = self.left.wanted(&self.lib);
                if !list.is_empty() {
                    let _ = self.jobs.send(Job::Thumbs {
                        pic: self.pic,
                        list,
                    });
                }
            }
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.image_view(ui));
        self.find_ui(&ctx);
        self.about(&ctx);
        self.toasts(&ctx);
    }
}

impl DynamazoApp {
    fn merge_ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menu").show(ui, |ui| self.menu(ui));
        egui::Panel::top("merge_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(tr("merge.title"));
                ui.separator();
                if ui.button(tr("menu.open")).clicked() {
                    self.open_dialog();
                }
                if ui.button(tr("menu.find")).clicked() {
                    self.find_dialog();
                }
                ui.separator();
                let m = self.merge.as_mut().unwrap();
                if ui.button(tr("zoom.fit")).clicked() {
                    m.fit();
                }
                if ui.button("100 %").clicked() {
                    m.one_to_one();
                }
            });
        });
        egui::Panel::bottom("status")
            .exact_size(32.0)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if let Some(b) = &self.busy {
                        ui.spinner();
                        ui.label(b);
                    }
                });
            });
        let can_back = self.doc.is_some() && self.from_merge;
        let mut ask = None;
        egui::Panel::left("photos")
            .exact_size(260.0)
            .resizable(false)
            .show(ui, |ui| self.merge.as_mut().unwrap().left(ui));
        egui::Panel::right("merge_right")
            .exact_size(330.0)
            .resizable(false)
            .show(ui, |ui| {
                ask = self.merge.as_mut().unwrap().right(ui, can_back)
            });
        egui::CentralPanel::no_frame().show(ui, |ui| self.merge.as_mut().unwrap().center(ui));
        if let Some(a) = ask {
            self.merge_ask(a);
        }
    }

    fn find_ui(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.find else {
            return;
        };
        let mut open = true;
        let chosen = find_window(ctx, f, &mut open);
        if !open {
            self.find = None;
        }
        if let Some(paths) = chosen {
            self.find = None;
            self.start_merge(paths, None);
        }
    }
}
