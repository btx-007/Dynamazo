//! AI masks in the editor: Object / Area Selection and Depth Mask (adapted from the sister apps).
//!
//! The panel only records what the user asked for (the clicks of an AI selection, a new depth mask). This
//! module notices adjustments whose mask is missing or out of date and computes them on one worker thread,
//! so the editor never waits:
//! * an AI selection needs work while its `made_from` differs from its `prompts`;
//! * a depth mask needs work while its depth map is empty.
//!
//! Results are written into the settings and into every History step holding the same clicks
//! ([`apply`]), so undo / redo never bring back an empty mask. The models look at the default rendering
//! of the picture, the same image the other masks are measured on.
//!
//! The models are downloaded once, after the user agrees, into the folder shared by all azo apps
//! (`<data dir>/azo/models`), and checked against their SHA-256 (`azo_ai::models`).

use azo_ai::models::{ModelFile, DEPTH, SEGMENT};
use azo_ai::{DepthEstimator, Embedding, Map, Pick, Prompt, Rgb8, Segmenter};
use azo_core::color::linear_to_srgb;
use azo_core::image::ImageF32;
use azo_core::settings::{AiPrompt, LocalShape, MaskImage, AI_MASK_LONG_EDGE};
use crossbeam_channel::{unbounded, Receiver, Sender};
use dynamazo_core::local::LocalAdj;
use dynamazo_core::Develop as Settings;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// The two models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Segment,
    Depth,
}

impl Model {
    pub fn file(self) -> ModelFile {
        match self {
            Model::Segment => SEGMENT,
            Model::Depth => DEPTH,
        }
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// What the worker is asked to compute.
#[derive(Clone, Debug, PartialEq)]
enum Key {
    Mask {
        image_id: u64,
        area: bool,
        prompts: Vec<AiPrompt>,
    },
    Depth {
        image_id: u64,
    },
}

struct Job {
    key: Key,
    img: Arc<ImageF32>,
}

/// A finished computation.
pub struct Done {
    key: Key,
    result: Result<MaskImage, String>,
}

/// A running download.
pub struct Download {
    pub model: Model,
    pub received: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<(), String>>,
}

impl Download {
    /// 0..1.
    pub fn fraction(&self) -> f32 {
        self.received.load(Ordering::Relaxed) as f32 / self.model.file().size.max(1) as f32
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// What the Local Adjustments section shows about the AI tools.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AiStatus {
    /// Computing a mask or depth map now.
    pub working: bool,
    /// A model needed by an adjustment is missing (and the user said "not now").
    pub missing: Option<Model>,
    /// Download progress 0..1.
    pub downloading: Option<f32>,
}

pub struct AiState {
    dir: PathBuf,
    tx: Sender<Job>,
    rx: Receiver<Done>,
    wake: Arc<dyn Fn() + Send + Sync>,
    pending: Option<Key>,
    pub download: Option<Download>,
    /// Ask the user whether to download this model.
    pub ask: Option<Model>,
    declined: [bool; 2],
    /// Requests that failed (not retried until the clicks change).
    failed: Vec<Key>,
    /// Depth map of the last image (a new depth mask on the same picture reuses it).
    depth_cache: Option<(u64, MaskImage)>,
}

/// Where the models live: the folder shared by all azo apps (a model Silverazo downloaded is reused).
pub fn models_dir() -> PathBuf {
    azo_ai::models::models_dir(&[])
}

/// Every local adjustment.
fn all(s: &Settings) -> impl Iterator<Item = &LocalAdj> {
    s.local.list.iter()
}

fn all_mut(s: &mut Settings) -> impl Iterator<Item = &mut LocalAdj> {
    s.local.list.iter_mut()
}

impl AiState {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_dir(models_dir(), wake)
    }

    /// With the models in `dir` (tests).
    pub fn with_dir(dir: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let (tx, job_rx) = unbounded::<Job>();
        let (done_tx, rx) = unbounded::<Done>();
        {
            let dir = dir.clone();
            let wake = wake.clone();
            std::thread::Builder::new()
                .name("azo-ai".into())
                .spawn(move || worker(dir, job_rx, done_tx, wake))
                .expect("AI worker thread");
        }
        Self {
            dir,
            tx,
            rx,
            wake,
            pending: None,
            download: None,
            ask: None,
            declined: [false; 2],
            failed: Vec::new(),
            depth_cache: None,
        }
    }

    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    pub fn status(&self, s: &Settings) -> AiStatus {
        let missing = needed_models(s)
            .into_iter()
            .find(|m| !m.file().is_present(&self.dir) && self.declined[m.index()]);
        AiStatus {
            working: self.pending.is_some(),
            missing,
            downloading: self.download.as_ref().map(|d| d.fraction()),
        }
    }

    /// The user wants the model after all (button in the section).
    pub fn want(&mut self, m: Model) {
        self.declined[m.index()] = false;
        if self.download.is_none() {
            self.ask = Some(m);
        }
    }

    /// "Not now" in the download dialog.
    pub fn decline(&mut self, m: Model) {
        self.declined[m.index()] = true;
        self.ask = None;
    }

    pub fn start_download(&mut self, m: Model) {
        self.ask = None;
        if self.download.is_some() {
            return;
        }
        let received = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = unbounded();
        {
            let (dir, received, cancel, wake) = (
                self.dir.clone(),
                received.clone(),
                cancel.clone(),
                self.wake.clone(),
            );
            std::thread::spawn(move || {
                let mut last = 0u64;
                let r = m.file().ensure(
                    &dir,
                    |done, _| {
                        received.store(done, Ordering::Relaxed);
                        // Repaint about every megabyte.
                        if done - last > 1 << 20 {
                            last = done;
                            wake();
                        }
                    },
                    &cancel,
                );
                let _ = tx.send(r.map(|_| ()).map_err(|e| format!("{e:#}")));
                wake();
            });
        }
        self.download = Some(Download {
            model: m,
            received,
            cancel,
            rx,
        });
    }

    /// Download finished? `Some(Ok)` / `Some(Err(message))`.
    pub fn poll_download(&mut self) -> Option<(Model, Result<(), String>)> {
        let d = self.download.as_ref()?;
        let r = d.rx.try_recv().ok()?;
        let m = d.model;
        self.download = None;
        if r.is_err() {
            // Cancelled or failed: don't ask again by itself.
            self.declined[m.index()] = true;
        }
        Some((m, r))
    }

    /// Finished masks / depth maps.
    pub fn poll(&mut self) -> Vec<Done> {
        let mut out = Vec::new();
        while let Ok(d) = self.rx.try_recv() {
            if self.pending.as_ref() == Some(&d.key) {
                self.pending = None;
            }
            match (&d.key, &d.result) {
                (Key::Depth { image_id }, Ok(m)) => self.depth_cache = Some((*image_id, m.clone())),
                (_, Err(_)) => self.failed.push(d.key.clone()),
                _ => {}
            }
            out.push(d);
        }
        out
    }

    /// Fills empty depth maps from the cache. Returns true when `s` changed.
    pub fn fill_cached_depth(&self, s: &mut Settings, image_id: u64) -> bool {
        match &self.depth_cache {
            Some((id, m)) if *id == image_id => fill_depth(s, m),
            _ => false,
        }
    }

    /// Starts the next computation `s` needs (one at a time). Call once per frame for the active image.
    pub fn request(&mut self, s: &Settings, image_id: u64, img: &Arc<ImageF32>) {
        if self.pending.is_some() {
            return;
        }
        for a in all(s) {
            let (key, model) = match &a.shape {
                LocalShape::Ai {
                    area,
                    prompts,
                    made_from,
                    ..
                } if prompts != made_from => (
                    Key::Mask {
                        image_id,
                        area: *area,
                        prompts: prompts.clone(),
                    },
                    Model::Segment,
                ),
                LocalShape::Depth { depth, .. } if depth.w == 0 => {
                    (Key::Depth { image_id }, Model::Depth)
                }
                _ => continue,
            };
            if self.failed.contains(&key) {
                continue;
            }
            if !model.file().is_present(&self.dir) {
                if self.download.is_none() && self.ask.is_none() && !self.declined[model.index()] {
                    self.ask = Some(model);
                }
                continue;
            }
            self.pending = Some(key.clone());
            let _ = self.tx.send(Job {
                key,
                img: img.clone(),
            });
            return;
        }
    }
}

/// Models the adjustments in `s` still need.
fn needed_models(s: &Settings) -> Vec<Model> {
    let mut v = Vec::new();
    for a in all(s) {
        match &a.shape {
            LocalShape::Ai {
                prompts, made_from, ..
            } if prompts != made_from => v.push(Model::Segment),
            LocalShape::Depth { depth, .. } if depth.w == 0 => v.push(Model::Depth),
            _ => {}
        }
    }
    v.dedup();
    v
}

fn fill_depth(s: &mut Settings, m: &MaskImage) -> bool {
    let mut changed = false;
    for a in all_mut(s) {
        if let LocalShape::Depth { depth, .. } = &mut a.shape {
            if depth.w == 0 {
                *depth = m.clone();
                changed = true;
            }
        }
    }
    changed
}

impl Done {
    pub fn image_id(&self) -> u64 {
        match self.key {
            Key::Mask { image_id, .. } | Key::Depth { image_id } => image_id,
        }
    }
    pub fn error(&self) -> Option<&str> {
        self.result.as_ref().err().map(|s| s.as_str())
    }
}

/// Writes a finished result into `s`. Returns true when `s` changed.
pub fn apply(s: &mut Settings, d: &Done) -> bool {
    let Ok(m) = &d.result else { return false };
    match &d.key {
        Key::Depth { .. } => fill_depth(s, m),
        Key::Mask { area, prompts, .. } => {
            let mut changed = false;
            for a in all_mut(s) {
                if let LocalShape::Ai {
                    area: ar,
                    prompts: p,
                    made_from,
                    mask,
                    ..
                } = &mut a.shape
                {
                    if ar == area && p == prompts && made_from != prompts {
                        *mask = m.clone();
                        *made_from = prompts.clone();
                        changed = true;
                    }
                }
            }
            changed
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Worker thread.

fn worker(dir: PathBuf, rx: Receiver<Job>, tx: Sender<Done>, wake: Arc<dyn Fn() + Send + Sync>) {
    let mut seg: Option<Segmenter> = None;
    let mut depth: Option<DepthEstimator> = None;
    let mut emb: Option<(u64, Embedding)> = None;
    for job in rx {
        let result = (|| -> anyhow::Result<MaskImage> {
            match &job.key {
                Key::Mask {
                    image_id,
                    area,
                    prompts,
                } => {
                    if !prompts.iter().any(|p| p.include) {
                        // Nothing added (only removals): an empty selection.
                        return Ok(empty_like(&job.img));
                    }
                    if seg.is_none() {
                        seg = Some(Segmenter::load(&SEGMENT.path(&dir))?);
                    }
                    let model = seg.as_ref().expect("loaded above");
                    if emb.as_ref().map(|e| e.0) != Some(*image_id) {
                        emb = None; // free the old one first
                        let (w, h, px) = to_rgb8(&job.img);
                        let e = model.embed(Rgb8 {
                            width: w,
                            height: h,
                            data: &px,
                        })?;
                        emb = Some((*image_id, e));
                    }
                    let e = &emb.as_ref().expect("set above").1;
                    let pts: Vec<Prompt> = prompts
                        .iter()
                        .map(|p| Prompt {
                            x: p.pos[0],
                            y: p.pos[1],
                            include: p.include,
                        })
                        .collect();
                    let pick = if *area { Pick::Area } else { Pick::Object };
                    Ok(to_mask(&model.mask(e, &pts, pick)?))
                }
                Key::Depth { .. } => {
                    if depth.is_none() {
                        depth = Some(DepthEstimator::load(&DEPTH.path(&dir))?);
                    }
                    let (w, h, px) = to_rgb8(&job.img);
                    let d = depth.as_ref().expect("loaded above").estimate(Rgb8 {
                        width: w,
                        height: h,
                        data: &px,
                    })?;
                    Ok(to_mask(&d))
                }
            }
        })();
        let _ = tx.send(Done {
            key: job.key,
            result: result.map_err(|e| format!("{e:#}")),
        });
        wake();
    }
}

/// The picture (linear light) as 8-bit sRGB, at most [`AI_MASK_LONG_EDGE`] on its long side.
fn to_rgb8(img: &ImageF32) -> (usize, usize, Vec<u8>) {
    let small = img.downscale_to(AI_MASK_LONG_EDGE);
    let px = small
        .data
        .iter()
        .flat_map(|p| p.map(|v| (linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8))
        .collect();
    (small.w as usize, small.h as usize, px)
}

fn to_mask(m: &Map) -> MaskImage {
    MaskImage {
        w: m.width as u32,
        h: m.height as u32,
        data: Arc::new(
            m.data
                .iter()
                .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                .collect(),
        ),
    }
}

fn empty_like(img: &ImageF32) -> MaskImage {
    let s = img.downscale_to(AI_MASK_LONG_EDGE);
    MaskImage {
        w: s.w,
        h: s.h,
        data: Arc::new(vec![0; (s.w * s.h) as usize]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(v: u8) -> MaskImage {
        MaskImage {
            w: 2,
            h: 1,
            data: Arc::new(vec![v; 2]),
        }
    }

    #[test]
    fn results_fill_only_the_matching_selection() {
        let mut s = Settings::default();
        s.local.list = vec![
            LocalAdj::new("a".into(), LocalShape::ai(false, [0.2, 0.2], true)),
            LocalAdj::new("b".into(), LocalShape::ai(false, [0.7, 0.7], true)),
            LocalAdj::new("d".into(), LocalShape::depth()),
        ];
        assert_eq!(needed_models(&s), vec![Model::Segment, Model::Depth]);
        let prompts = match &s.local.list[1].shape {
            LocalShape::Ai { prompts, .. } => prompts.clone(),
            _ => unreachable!(),
        };
        let d = Done {
            key: Key::Mask {
                image_id: 1,
                area: false,
                prompts,
            },
            result: Ok(mask(200)),
        };
        assert!(apply(&mut s, &d));
        // Applying again changes nothing (the mask is now up to date).
        assert!(!apply(&mut s, &d));
        match (&s.local.list[0].shape, &s.local.list[1].shape) {
            (
                LocalShape::Ai { mask: a, .. },
                LocalShape::Ai {
                    mask: b,
                    made_from,
                    prompts,
                    ..
                },
            ) => {
                assert_eq!(a.w, 0);
                assert_eq!(b.data[0], 200);
                assert_eq!(made_from, prompts);
            }
            _ => unreachable!(),
        }
        let dd = Done {
            key: Key::Depth { image_id: 1 },
            result: Ok(mask(90)),
        };
        assert!(apply(&mut s, &dd));
        assert_eq!(needed_models(&s), vec![Model::Segment]);
    }

    #[test]
    fn pictures_are_shrunk_and_encoded_for_the_models() {
        let img = ImageF32 {
            w: 3000,
            h: 1500,
            data: vec![[0.214, 0.214, 0.214]; 3000 * 1500],
        };
        let (w, h, px) = to_rgb8(&img);
        assert_eq!((w, h), (1024, 512));
        assert_eq!(px.len(), w * h * 3);
        // Linear 0.214 is about half brightness in sRGB.
        assert!((126..=130).contains(&px[0]), "{}", px[0]);
    }
}
