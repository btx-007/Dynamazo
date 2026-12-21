//! The background thread: opens and merges photos, renders previews, sharp parts of the picture and exports.
//! The window only sends jobs and shows what comes back, so it never waits.
//!
//! The split into base and details ([`Layers`]) is kept for the preview and for the full picture and is only
//! made again when the white balance changes. The full picture uses the brightness measured on the preview,
//! so both look the same.

use anyhow::Result;
use azo_core::filters::Canvas;
use azo_core::image::{GrayF32, ImageF32, Region};
use azo_core::local::mask::MaskSource;
use crossbeam_channel::{Receiver, Sender};
use dynamazo_core::local::{self, MaskKey, RefColor};
use dynamazo_core::screen::{srgb8, Histogram};
use dynamazo_core::{render, render_region_with, render_with, Develop, Layers, SceneStats, Source};
use dynamazo_merge::find::{find_series, Found};
use dynamazo_merge::series::{name, open_single};
use dynamazo_merge::{Frame, MergeOptions, Series};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// Long edge of the preview the sliders work on (BUILD_PLAN §8).
pub const PREVIEW_EDGE: u32 = 1600;
/// Long edge of the photo thumbnails in the merge window.
const THUMB_EDGE: u32 = 240;
/// Long edge of the preset thumbnails.
const PRESET_EDGE: u32 = 220;

/// One photo of a series as the merge window lists it.
#[derive(Clone)]
pub struct ShotRow {
    pub name: String,
    pub ev: f64,
    /// Shutter time, aperture and ISO.
    pub exposure: String,
    pub thumb: Rgb,
}

/// How each photo was used in the last merge preview.
#[derive(Clone, Copy, Debug, Default)]
pub struct Use {
    pub included: bool,
    pub fine: bool,
    pub moved: f32,
}

/// An opened photo or merge.
pub struct Doc {
    pub name: String,
    pub paths: Vec<PathBuf>,
    pub source: Source,
    /// Scene light (merges, RAW) or the photo, at full size.
    pub scene: ImageF32,
    /// What "Before" shows: the middle exposure of a merge, otherwise the photo.
    pub original: ImageF32,
    pub preview: ImageF32,
    pub preview_original: ImageF32,
    pub warnings: Vec<String>,
    /// Settings stored in a "Save and edit later" file.
    pub settings: Option<Develop>,
}

/// What [`Job::Export`] writes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExportKind {
    /// The finished picture: TIFF 16, JPEG or PNG.
    Picture,
    /// The merged scene before tone mapping: 32-bit float TIFF or EXR.
    Scene,
    /// "Save and edit later": the finished picture, the scene and the settings in one TIFF.
    EditLater,
    /// The finished picture for a PhotoCraft layer: TIFF with the document's depth and resolution.
    Layer { bit_depth: u8, dpi: f32 },
}

/// The settings part of a "Save and edit later" file.
#[derive(serde::Serialize, serde::Deserialize)]
struct EditFile {
    format: String,
    version: u32,
    /// `scene` (merge, RAW, float file) or `photo`.
    source: String,
    name: String,
    settings: Develop,
}

const EDIT_FORMAT: &str = "dynamazo-edit";

/// Packed 8-bit sRGB.
#[derive(Clone)]
pub struct Rgb {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Rgb {
    fn of(img: &ImageF32) -> Self {
        Self {
            w: img.w,
            h: img.h,
            px: srgb8(img),
        }
    }
    pub fn color_image(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgb([self.w as usize, self.h as usize], &self.px)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The visible part of the picture, sharper than the preview.
    Tile,
    Loupe,
}

pub enum Job {
    Open(Vec<PathBuf>),
    /// Reads a series for the merge window. `step` gives the exposures when the files do not.
    Gather {
        paths: Vec<PathBuf>,
        step: Option<f64>,
    },
    MergePreview {
        gen: u64,
        opt: MergeOptions,
        keep: Vec<bool>,
        /// Exposure for looking only, in EV.
        look: f32,
    },
    /// The full-size merge, which then opens in the editor.
    Create {
        opt: MergeOptions,
        keep: Vec<bool>,
    },
    Find(PathBuf),
    Preview {
        gen: u64,
        set: Develop,
    },
    /// `scale` below 1 shrinks the result (a sharp view of a zoomed-out picture).
    Region {
        gen: u64,
        set: Develop,
        region: Region,
        scale: f32,
        purpose: Purpose,
    },
    Export {
        set: Develop,
        path: PathBuf,
        kind: ExportKind,
    },
    /// Small pictures of the open picture with other settings (presets, Last Edits); keys come back.
    Thumbs {
        pic: u64,
        list: Vec<(String, Develop)>,
    },
}

pub enum Done {
    Gathered {
        rows: Vec<ShotRow>,
        reference: usize,
        warnings: Vec<String>,
    },
    /// `needs_step`: the files do not say how they were exposed.
    GatherFailed {
        message: String,
        needs_step: bool,
    },
    MergePreview {
        gen: u64,
        image: Rgb,
        uses: Vec<Use>,
        warnings: Vec<String>,
        ms: f32,
    },
    MergeFailed(String),
    Found(Result<Vec<Found>, String>),
    Opened {
        doc: Arc<Doc>,
        original: Rgb,
    },
    OpenFailed(String),
    Preview {
        gen: u64,
        image: Rgb,
        histogram: Histogram,
        stats: SceneStats,
        ms: f32,
    },
    Region {
        gen: u64,
        purpose: Purpose,
        region: Region,
        after: Rgb,
        before: Rgb,
    },
    Exported(PathBuf),
    ExportFailed(String),
    Thumb {
        pic: u64,
        key: String,
        image: Rgb,
    },
    /// The default rendering of the preview (linear): what the masks are measured on. `id` changes with it.
    Base {
        image: Arc<ImageF32>,
        id: u64,
    },
}

/// The default rendering of the preview and the white balance it was made with.
struct Base {
    wb: (f32, f32),
    image: Arc<ImageF32>,
    id: u64,
}

/// Masks of the local adjustments on the preview, with the reference colours they were measured with
/// (sharp parts and exports use the same colours).
struct Masks {
    key: MaskKey,
    refs: Vec<RefColor>,
    masks: Vec<(usize, GrayF32)>,
}

/// Masks of a sharp part.
struct PartMasks {
    purpose: Purpose,
    region: Region,
    key: MaskKey,
    masks: Vec<(usize, GrayF32)>,
}

/// Layers and the white balance they were made with.
struct Cached {
    wb: (f32, f32),
    layers: Layers,
}

/// The series in the merge window with small versions of its photos.
struct Session {
    series: Series,
    frames: Vec<Frame>,
    /// Positions of the chosen photos from the last aligned preview, which only change with the choice.
    placed: Option<(Vec<bool>, Vec<dynamazo_merge::Used>)>,
}

#[derive(Default)]
struct State {
    session: Option<Session>,
    doc: Option<Arc<Doc>>,
    preview: Option<Cached>,
    full: Option<Cached>,
    /// The picture at thumbnail size and its layers.
    small: Option<(ImageF32, Cached)>,
    base: Option<Base>,
    /// Last base id sent to the window.
    base_sent: u64,
    base_count: u64,
    masks: Option<Masks>,
    part_masks: Vec<PartMasks>,
}

fn wb(s: &Develop) -> (f32, f32) {
    (s.temperature, s.tint)
}

impl State {
    fn preview_layers(&mut self, doc: &Doc, set: &Develop) -> &Layers {
        if self.preview.as_ref().is_none_or(|c| c.wb != wb(set)) {
            self.preview = Some(Cached {
                wb: wb(set),
                layers: Layers::new(&doc.preview, doc.source, set, None),
            });
        }
        &self.preview.as_ref().unwrap().layers
    }

    fn full_layers(&mut self, doc: &Doc, set: &Develop) -> &Layers {
        if self.full.as_ref().is_none_or(|c| c.wb != wb(set)) {
            // Free the old split first: the full picture needs a lot of memory.
            self.full = None;
            let stats = self.preview_layers(doc, set).stats;
            self.full = Some(Cached {
                wb: wb(set),
                layers: Layers::new(&doc.scene, doc.source, set, Some(stats)),
            });
        }
        &self.full.as_ref().unwrap().layers
    }

    /// The default rendering of the preview for the white balance of `set`.
    fn base(&mut self, doc: &Doc, set: &Develop) -> Arc<ImageF32> {
        if self.base.as_ref().is_none_or(|b| b.wb != wb(set)) {
            let l = self.preview_layers(doc, set);
            let image = Arc::new(local::mask_image(&doc.preview, l, set, None).0);
            self.base_count += 1;
            self.base = Some(Base {
                wb: wb(set),
                image,
                id: self.base_count,
            });
        }
        self.base.as_ref().unwrap().image.clone()
    }

    /// The local changes for the preview (`None` when there are none). Masks are only measured again
    /// when an adjustment's place or selection changes, not while its sliders move.
    fn preview_fields(&mut self, doc: &Doc, set: &Develop) -> Option<local::Fields> {
        if !local::active(set) {
            return None;
        }
        let key = local::mask_key(set);
        if self.masks.as_ref().is_none_or(|m| m.key != key) {
            let base = self.base(doc, set);
            let l = self.preview_layers(doc, set);
            let mut refs = local::refs(&doc.preview, l, set);
            let mut ms = MaskSource::new(&base, Canvas::whole(base.w, base.h));
            let masks = local::masks(set, &mut ms, &mut refs);
            self.masks = Some(Masks { key, refs, masks });
        }
        local::fields(set, &self.masks.as_ref().unwrap().masks)
    }

    /// Reference colours measured on the preview.
    fn refs(&mut self, doc: &Doc, set: &Develop) -> Vec<RefColor> {
        let _ = self.preview_fields(doc, set);
        self.masks
            .as_ref()
            .map(|m| m.refs.clone())
            .unwrap_or_default()
    }

    /// The local changes for a sharp part of the full picture.
    fn part_fields(
        &mut self,
        doc: &Doc,
        set: &Develop,
        purpose: Purpose,
        region: Region,
    ) -> Option<local::Fields> {
        if !local::active(set) {
            return None;
        }
        let key = local::mask_key(set);
        let cached = self
            .part_masks
            .iter()
            .position(|m| m.purpose == purpose && m.region == region && m.key == key);
        let i = match cached {
            Some(i) => i,
            None => {
                let mut refs = self.refs(doc, set);
                let l = self.full_layers(doc, set);
                let masks = local::masks_for(&doc.scene, l, set, Some(region), &mut refs);
                self.part_masks.retain(|m| m.purpose != purpose);
                self.part_masks.push(PartMasks {
                    purpose,
                    region,
                    key,
                    masks,
                });
                self.part_masks.len() - 1
            }
        };
        local::fields(set, &self.part_masks[i].masks)
    }

    /// The picture at thumbnail size with `set`; brightness measured on the preview, as for the full picture.
    fn thumb(&mut self, doc: &Doc, set: &Develop) -> ImageF32 {
        if self.small.as_ref().is_none_or(|(_, c)| c.wb != wb(set)) {
            let stats = self.preview_layers(doc, set).stats;
            let img = self
                .small
                .take()
                .map(|(i, _)| i)
                .unwrap_or_else(|| doc.preview.downscale_to(PRESET_EDGE));
            let layers = Layers::new(&img, doc.source, set, Some(stats));
            self.small = Some((
                img,
                Cached {
                    wb: wb(set),
                    layers,
                },
            ));
        }
        let (img, c) = self.small.as_ref().unwrap();
        render(img, &c.layers, set)
    }
}

pub fn spawn(wake: impl Fn() + Send + 'static) -> (Sender<Job>, Receiver<Done>) {
    let (job_tx, job_rx) = crossbeam_channel::unbounded::<Job>();
    let (done_tx, done_rx) = crossbeam_channel::unbounded();
    std::thread::Builder::new()
        .name("dynamazo-worker".into())
        .spawn(move || {
            let mut st = State::default();
            while let Ok(first) = job_rx.recv() {
                let mut jobs = vec![first];
                jobs.extend(job_rx.try_iter());
                for d in run(&mut st, jobs) {
                    if done_tx.send(d).is_err() {
                        return;
                    }
                    wake();
                }
            }
        })
        .expect("starting the worker thread");
    (job_tx, done_rx)
}

/// Works through a batch: the newest opening, every export, then only the newest preview and regions.
fn run(st: &mut State, jobs: Vec<Job>) -> Vec<Done> {
    let mut out = Vec::new();
    let mut open = None;
    let mut merge_preview = None;
    let mut exports = Vec::new();
    let mut preview = None;
    let (mut tile, mut loupe) = (None, None);
    let mut thumbs = Vec::new();
    for j in jobs {
        match j {
            Job::Open(paths) => {
                open = Some(paths);
                // Older requests belong to the previous picture.
                preview = None;
                thumbs.clear();
                tile = None;
                loupe = None;
            }
            Job::Export { set, path, kind } => exports.push((set, path, kind)),
            Job::Thumbs { pic, list } => thumbs.extend(list.into_iter().map(|(k, s)| (pic, k, s))),
            Job::Gather { paths, step } => {
                merge_preview = None;
                out.push(gather(st, &paths, step));
            }
            Job::MergePreview {
                gen,
                opt,
                keep,
                look,
            } => merge_preview = Some((gen, opt, keep, look)),
            Job::Create { opt, keep } => {
                if let Some(d) = create(st, &opt, &keep, &mut out) {
                    open = None;
                    preview = None;
                    tile = None;
                    loupe = None;
                    thumbs.clear();
                    let session = st.session.take();
                    *st = State {
                        session,
                        base_count: st.base_count,
                        base_sent: st.base_sent,
                        ..State::default()
                    };
                    st.doc = Some(d);
                }
            }
            Job::Find(dir) => {
                out.push(Done::Found(find_series(&dir).map_err(|e| format!("{e:#}"))))
            }
            Job::Preview { gen, set } => preview = Some((gen, set)),
            Job::Region {
                gen,
                set,
                region,
                scale,
                purpose,
            } => {
                let r = Some((gen, set, region, scale));
                match purpose {
                    Purpose::Tile => tile = r,
                    Purpose::Loupe => loupe = r,
                }
            }
        }
    }
    if let Some((gen, opt, keep, look)) = merge_preview {
        out.push(merge_preview_job(st, gen, &opt, &keep, look));
    }
    if let Some(paths) = open {
        // The merge window's series stays for "Back to merge".
        let session = st.session.take();
        *st = State {
            session,
            base_count: st.base_count,
            base_sent: st.base_sent,
            ..State::default()
        };
        match open_doc(paths) {
            Ok(doc) => {
                let original = Rgb::of(&doc.preview_original);
                st.doc = Some(doc.clone());
                out.push(Done::Opened { doc, original });
            }
            Err(e) => out.push(Done::OpenFailed(format!("{e:#}"))),
        }
    }
    let Some(doc) = st.doc.clone() else {
        return out;
    };
    for (set, path, kind) in exports {
        let r = export(st, &doc, &set, &path, kind);
        out.push(match r {
            Ok(()) => Done::Exported(path),
            Err(e) => Done::ExportFailed(format!("{e:#}")),
        });
    }
    if let Some((gen, set)) = preview {
        let t = Instant::now();
        st.base(&doc, &set);
        let f = st.preview_fields(&doc, &set);
        let l = st.preview_layers(&doc, &set);
        let stats = l.stats;
        let img = render_with(&doc.preview, l, &set, f.as_ref());
        let image = Rgb::of(&img);
        let histogram = Histogram::of(&image.px);
        out.push(Done::Preview {
            gen,
            image,
            histogram,
            stats,
            ms: t.elapsed().as_secs_f32() * 1000.0,
        });
    }
    for (purpose, job) in [(Purpose::Tile, tile), (Purpose::Loupe, loupe)] {
        let Some((gen, set, region, scale)) = job else {
            continue;
        };
        let region = region.clip(doc.scene.w, doc.scene.h);
        if region.w == 0 || region.h == 0 {
            continue;
        }
        let f = st.part_fields(&doc, &set, purpose, region);
        let l = st.full_layers(&doc, &set);
        let mut after = render_region_with(&doc.scene, l, &set, region, f.as_ref());
        let mut before = crop(&doc.original, region);
        if scale < 0.999 {
            let edge = (region.w.max(region.h) as f32 * scale).ceil().max(1.0) as u32;
            after = after.downscale_to(edge);
            before = before.downscale_to(edge);
        }
        out.push(Done::Region {
            gen,
            purpose,
            region,
            after: Rgb::of(&after),
            before: Rgb::of(&before),
        });
    }
    for (pic, key, set) in thumbs {
        let image = Rgb::of(&st.thumb(&doc, &set));
        out.push(Done::Thumb { pic, key, image });
    }
    if let Some(b) = &st.base {
        if b.id != st.base_sent {
            st.base_sent = b.id;
            out.push(Done::Base {
                image: b.image.clone(),
                id: b.id,
            });
        }
    }
    out
}

fn exposure_text(s: &dynamazo_merge::Shot) -> String {
    let i = &s.info;
    let time = match i.time {
        Some(t) if t > 0.0 && t < 0.5 => format!("1/{:.0} s", 1.0 / t),
        Some(t) => format!("{t} s"),
        None => "?".into(),
    };
    let f = i
        .f_number
        .filter(|f| *f > 1.0)
        .map_or(String::new(), |f| format!("  f/{f}"));
    let iso = i.iso.map_or(String::new(), |v| format!("  ISO {v}"));
    format!("{time}{f}{iso}")
}

fn gather(st: &mut State, paths: &[PathBuf], step: Option<f64>) -> Done {
    st.session = None;
    let series = match step {
        Some(s) => Series::open_with_step(paths, s),
        None => Series::open(paths, None),
    };
    let fail = |e: anyhow::Error, needs_step| Done::GatherFailed {
        message: format!("{e:#}"),
        needs_step,
    };
    let series = match series {
        Ok(s) => s,
        Err(e) => {
            let needs_step = format!("{e:#}").contains("does not say how it was exposed")
                || format!("{e:#}").contains("have the same exposure");
            return fail(e, needs_step && step.is_none());
        }
    };
    let wb = match series.white_balance() {
        Ok(w) => w,
        Err(e) => return fail(e, false),
    };
    let mut frames = Vec::new();
    let mut rows = Vec::new();
    for (i, s) in series.shots.iter().enumerate() {
        match series.frame(i, wb) {
            Ok(f) => {
                let small = f.shrink(PREVIEW_EDGE);
                drop(f);
                rows.push(ShotRow {
                    name: name(&s.path),
                    ev: s.ev,
                    exposure: exposure_text(s),
                    thumb: Rgb::of(&small.image.downscale_to(THUMB_EDGE)),
                });
                frames.push(small);
            }
            Err(e) => return fail(e, false),
        }
    }
    let done = Done::Gathered {
        rows,
        reference: series.reference,
        warnings: series.warnings.clone(),
    };
    st.session = Some(Session {
        series,
        frames,
        placed: None,
    });
    done
}

/// The chosen photos as a series, and for each of its photos the index in the whole series.
fn chosen(s: &Session, keep: &[bool]) -> anyhow::Result<(Series, Vec<usize>)> {
    let sub = s.series.select(keep)?;
    let index = sub
        .shots
        .iter()
        .map(|c| {
            s.series
                .shots
                .iter()
                .position(|o| o.path == c.path)
                .unwrap()
        })
        .collect();
    Ok((sub, index))
}

fn merge_preview_job(
    st: &mut State,
    gen: u64,
    opt: &MergeOptions,
    keep: &[bool],
    look: f32,
) -> Done {
    let t = Instant::now();
    let Some(s) = &mut st.session else {
        return Done::MergeFailed("no series".into());
    };
    let mut run = || -> anyhow::Result<Done> {
        let (sub, index) = chosen(s, keep)?;
        let known = s
            .placed
            .as_ref()
            .filter(|(k, _)| opt.align && k == keep)
            .map(|(_, u)| u.as_slice());
        let frames = &s.frames;
        let m = sub.merge_placed(opt, |i| Ok(frames[index[i]].clone()), known)?;
        if opt.align {
            s.placed = Some((keep.to_vec(), m.used.clone()));
        }
        let set = Develop {
            exposure: look / dynamazo_core::settings::EXPOSURE_EV * 100.0,
            ..Develop::default()
        };
        let (img, _) = dynamazo_core::develop(&m.image, Source::Scene, &set);
        let mut uses = vec![Use::default(); s.frames.len()];
        for (u, &k) in m.used.iter().zip(&index) {
            uses[k] = Use {
                included: u.included,
                fine: u.fine,
                moved: u.moved,
            };
        }
        let mut warnings = sub.warnings.clone();
        warnings.extend(m.warnings);
        Ok(Done::MergePreview {
            gen,
            image: Rgb::of(&img),
            uses,
            warnings,
            ms: t.elapsed().as_secs_f32() * 1000.0,
        })
    };
    run().unwrap_or_else(|e| Done::MergeFailed(format!("{e:#}")))
}

/// The full merge; on success the picture is sent as opened and returned.
fn create(
    st: &mut State,
    opt: &MergeOptions,
    keep: &[bool],
    out: &mut Vec<Done>,
) -> Option<Arc<Doc>> {
    let s = st.session.as_ref()?;
    // The editor's split of the last picture is not needed any more.
    st.preview = None;
    st.full = None;
    st.doc = None;
    let run = || -> anyhow::Result<Arc<Doc>> {
        let (sub, _) = chosen(s, keep)?;
        let m = sub.merge(opt)?;
        let mut warnings = sub.warnings.clone();
        warnings.extend(m.warnings);
        let paths: Vec<PathBuf> = sub.shots.iter().map(|x| x.path.clone()).collect();
        let title = format!("{} (+{})", name(&paths[sub.reference]), paths.len() - 1);
        Ok(new_doc(
            title,
            paths,
            m.image,
            m.reference,
            Source::Scene,
            warnings,
        ))
    };
    match run() {
        Ok(doc) => {
            out.push(Done::Opened {
                doc: doc.clone(),
                original: Rgb::of(&doc.preview_original),
            });
            Some(doc)
        }
        Err(e) => {
            out.push(Done::MergeFailed(format!("{e:#}")));
            None
        }
    }
}

/// The finished picture at full size.
fn finished(st: &mut State, doc: &Doc, set: &Develop) -> ImageF32 {
    let mut refs = st.refs(doc, set);
    let l = st.full_layers(doc, set);
    let f = local::active(set)
        .then(|| local::fields_for(&doc.scene, l, set, None, &mut refs))
        .flatten();
    render_with(&doc.scene, l, set, f.as_ref())
}

fn export(st: &mut State, doc: &Doc, set: &Develop, path: &Path, kind: ExportKind) -> Result<()> {
    match kind {
        ExportKind::Picture => {
            let img = finished(st, doc, set);
            azo_io::save(path, &img, azo_io::SaveOptions::default())
        }
        ExportKind::Scene => azo_io::save_float(path, &doc.scene),
        ExportKind::Layer { bit_depth, dpi } => {
            let img = finished(st, doc, set);
            let opt = azo_io::SaveOptions {
                bit_depth,
                dpi: Some(dpi),
                ..Default::default()
            };
            azo_io::save(path, &img, opt)
        }
        ExportKind::EditLater => {
            let img = finished(st, doc, set);
            let file = EditFile {
                format: EDIT_FORMAT.into(),
                version: 1,
                source: match doc.source {
                    Source::Scene => "scene",
                    Source::Photo => "photo",
                }
                .into(),
                name: doc.name.clone(),
                settings: set.clone(),
            };
            azo_io::save_edit_later_scene(
                path,
                &img,
                azo_io::SaveOptions::default(),
                &azo_io::Metadata::default(),
                &doc.scene,
                azo_io::DYNAMAZO_TAG,
                &serde_json::to_string(&file)?,
            )
        }
    }
}

/// A "Save and edit later" file written by Dynamazo, opened with its scene and settings.
fn open_edit_later(path: &Path) -> Result<Option<Arc<Doc>>> {
    let Some(e) = azo_io::read_edit_later(path)? else {
        return Ok(None);
    };
    if e.tag != azo_io::DYNAMAZO_TAG {
        // Another app's file: its first picture opens like any photo.
        return Ok(None);
    }
    let file: EditFile = serde_json::from_str(&e.settings_json)
        .map_err(|err| anyhow::anyhow!("the settings in this file cannot be read: {err}"))?;
    if file.format != EDIT_FORMAT || file.version > 1 {
        anyhow::bail!("this file was saved by a newer Dynamazo");
    }
    let source = if file.source == "photo" {
        Source::Photo
    } else {
        Source::Scene
    };
    let scene = e.original.image;
    let mut doc = new_doc(
        name(path),
        vec![path.to_path_buf()],
        scene.clone(),
        scene,
        source,
        Vec::new(),
    );
    Arc::get_mut(&mut doc).expect("new").settings = Some(file.settings.clamped());
    Ok(Some(doc))
}

fn crop(img: &ImageF32, r: Region) -> ImageF32 {
    let mut out = ImageF32::new(r.w, r.h);
    for y in 0..r.h as usize {
        let src = (r.y as usize + y) * img.w as usize + r.x as usize;
        out.data[y * r.w as usize..(y + 1) * r.w as usize]
            .copy_from_slice(&img.data[src..src + r.w as usize]);
    }
    out
}

/// One photo opens as it is; several are merged with the standard options (the merge window follows in
/// phase 5).
fn open_doc(paths: Vec<PathBuf>) -> Result<Arc<Doc>> {
    if paths.len() == 1 {
        if let Some(doc) = open_edit_later(&paths[0])? {
            return Ok(doc);
        }
    }
    let (scene, original, source, warnings, title) = if paths.len() == 1 {
        let (img, raw) = open_single(&paths[0])?;
        let source = if raw { Source::Scene } else { Source::Photo };
        (img.clone(), img, source, Vec::new(), name(&paths[0]))
    } else {
        let series = Series::open(&paths, None)?;
        let m = series.merge(&MergeOptions::default())?;
        let mut warnings = series.warnings.clone();
        warnings.extend(m.warnings);
        let title = format!("{} (+{})", name(&paths[0]), paths.len() - 1);
        (m.image, m.reference, Source::Scene, warnings, title)
    };
    Ok(new_doc(title, paths, scene, original, source, warnings))
}

fn new_doc(
    name: String,
    paths: Vec<PathBuf>,
    scene: ImageF32,
    original: ImageF32,
    source: Source,
    warnings: Vec<String>,
) -> Arc<Doc> {
    let preview = scene.downscale_to(PREVIEW_EDGE);
    let preview_original = original.downscale_to(PREVIEW_EDGE);
    Arc::new(Doc {
        name,
        paths,
        source,
        scene,
        original,
        preview,
        preview_original,
        warnings,
        settings: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Arc<Doc> {
        let mut scene = ImageF32::new(300, 200);
        for (i, p) in scene.data.iter_mut().enumerate() {
            let x = (i % 300) as f32 / 300.0;
            *p = [0.01 + x * 3.0, 0.02 + x, 0.05];
        }
        Arc::new(Doc {
            name: "test".into(),
            paths: Vec::new(),
            source: Source::Scene,
            original: scene.clone(),
            preview: scene.downscale_to(150),
            preview_original: scene.downscale_to(150),
            scene,
            warnings: Vec::new(),
            settings: None,
        })
    }

    #[test]
    fn only_the_newest_preview_is_rendered() {
        let mut st = State {
            doc: Some(doc()),
            ..Default::default()
        };
        let set = Develop::default();
        let jobs = (1..=5)
            .map(|gen| Job::Preview {
                gen,
                set: set.clone(),
            })
            .collect();
        let out = run(&mut st, jobs);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], Done::Preview { gen: 5, .. }));
        // The image the masks are measured on goes to the window once.
        assert!(matches!(out[1], Done::Base { id: 1, .. }));
        let out = run(&mut st, vec![Job::Preview { gen: 6, set }]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn local_masks_stay_while_sliders_move() {
        use azo_core::settings::LocalShape;
        use dynamazo_core::local::LocalAdj;
        let mut st = State {
            doc: Some(doc()),
            ..Default::default()
        };
        let mut set = Develop::default();
        set.local
            .list
            .push(LocalAdj::new("p".into(), LocalShape::point([0.5, 0.5])));
        set.local.list[0].values.exposure = 30.0;
        let image = |out: Vec<Done>| match out.into_iter().next() {
            Some(Done::Preview { image, .. }) => image.px,
            _ => panic!("no preview"),
        };
        let a = image(run(
            &mut st,
            vec![Job::Preview {
                gen: 1,
                set: set.clone(),
            }],
        ));
        let key = st.masks.as_ref().unwrap().key.clone();
        set.local.list[0].values.exposure = 80.0;
        set.exposure = 20.0;
        let b = image(run(
            &mut st,
            vec![Job::Preview {
                gen: 2,
                set: set.clone(),
            }],
        ));
        assert_ne!(a, b);
        assert_eq!(st.masks.as_ref().unwrap().key, key, "same masks");
        assert_eq!(st.base_count, 1);
        // Moving the point measures again.
        if let LocalShape::Point { center, .. } = &mut set.local.list[0].shape {
            center[0] = 0.3;
        }
        run(
            &mut st,
            vec![Job::Preview {
                gen: 3,
                set: set.clone(),
            }],
        );
        assert_ne!(st.masks.as_ref().unwrap().key, key);
        // A sharp part uses the same adjustment.
        let out = run(
            &mut st,
            vec![Job::Region {
                gen: 3,
                set,
                region: Region {
                    x: 0,
                    y: 0,
                    w: 64,
                    h: 64,
                },
                scale: 1.0,
                purpose: Purpose::Tile,
            }],
        );
        assert!(matches!(out[0], Done::Region { .. }));
        assert_eq!(st.part_masks.len(), 1);
    }

    #[test]
    fn a_region_at_full_size_and_shrunk() {
        let mut st = State {
            doc: Some(doc()),
            ..Default::default()
        };
        let set = Develop::default();
        let region = Region {
            x: 250,
            y: 10,
            w: 100,
            h: 40,
        };
        for (scale, want) in [(1.0, (50, 40)), (0.5, (25, 20))] {
            let jobs = vec![Job::Region {
                gen: 1,
                set: set.clone(),
                region,
                scale,
                purpose: Purpose::Loupe,
            }];
            let out = run(&mut st, jobs);
            let Done::Region { after, before, .. } = &out[0] else {
                panic!("no region");
            };
            assert_eq!((after.w, after.h), want);
            assert_eq!((before.w, before.h), want);
        }
    }

    #[test]
    fn white_balance_makes_new_layers() {
        let d = doc();
        let mut st = State {
            doc: Some(d.clone()),
            ..Default::default()
        };
        let mut set = Develop::default();
        st.preview_layers(&d, &set);
        set.exposure = 30.0;
        st.preview_layers(&d, &set);
        assert_eq!(st.preview.as_ref().unwrap().wb, (0.0, 0.0));
        set.temperature = 40.0;
        st.preview_layers(&d, &set);
        assert_eq!(st.preview.as_ref().unwrap().wb, (40.0, 0.0));
    }

    #[test]
    fn thumbnails_come_back_under_their_keys() {
        let mut st = State {
            doc: Some(doc()),
            ..Default::default()
        };
        let warm = Develop {
            temperature: 60.0,
            ..Develop::default()
        };
        let jobs = vec![Job::Thumbs {
            pic: 1,
            list: vec![("b:01".into(), Develop::default()), ("b:02".into(), warm)],
        }];
        let out = run(&mut st, jobs);
        let keys: Vec<_> = out
            .iter()
            .map(|d| match d {
                Done::Thumb { key, image, .. } => {
                    assert!(image.w <= PRESET_EDGE && image.w > 0);
                    key.clone()
                }
                _ => panic!("not a thumbnail"),
            })
            .collect();
        assert_eq!(keys, ["b:01", "b:02"]);
    }

    #[test]
    fn edit_later_brings_back_scene_and_settings() {
        let dir = std::env::temp_dir().join("dynamazo-worker-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let d = doc();
        let mut st = State {
            doc: Some(d.clone()),
            ..Default::default()
        };
        let set = Develop {
            exposure: 25.0,
            saturation: -40.0,
            ..Develop::default()
        };
        let path = dir.join("edit.tif");
        export(&mut st, &d, &set, &path, ExportKind::EditLater).unwrap();
        let back = open_doc(vec![path.clone()]).unwrap();
        assert_eq!(back.settings.as_ref(), Some(&set.clone().clamped()));
        assert_eq!(back.source, Source::Scene);
        assert_eq!((back.scene.w, back.scene.h), (d.scene.w, d.scene.h));
        for (a, b) in back.scene.data.iter().zip(&d.scene.data) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() <= b[k] * 1e-3 + 1e-6);
            }
        }
        // The merged scene alone, as EXR.
        let exr = dir.join("scene.exr");
        export(&mut st, &d, &set, &exr, ExportKind::Scene).unwrap();
        let back = open_doc(vec![exr]).unwrap();
        assert!(back.settings.is_none());
        assert_eq!(back.scene.data, d.scene.data);
    }
}
