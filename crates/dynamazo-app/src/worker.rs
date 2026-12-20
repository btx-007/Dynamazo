//! The background thread: opens and merges photos, renders previews, sharp parts of the picture and exports.
//! The window only sends jobs and shows what comes back, so it never waits.
//!
//! The split into base and details ([`Layers`]) is kept for the preview and for the full picture and is only
//! made again when the white balance changes. The full picture uses the brightness measured on the preview,
//! so both look the same.

use anyhow::Result;
use azo_core::image::{ImageF32, Region};
use crossbeam_channel::{Receiver, Sender};
use dynamazo_core::screen::{srgb8, Histogram};
use dynamazo_core::{render, render_region, Develop, Layers, SceneStats, Source};
use dynamazo_merge::series::{name, open_single};
use dynamazo_merge::{MergeOptions, Series};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Long edge of the preview the sliders work on (BUILD_PLAN §8).
pub const PREVIEW_EDGE: u32 = 1600;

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
}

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
    },
}

pub enum Done {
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
}

/// Layers and the white balance they were made with.
struct Cached {
    wb: (f32, f32),
    layers: Layers,
}

#[derive(Default)]
struct State {
    doc: Option<Arc<Doc>>,
    preview: Option<Cached>,
    full: Option<Cached>,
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
    let mut exports = Vec::new();
    let mut preview = None;
    let (mut tile, mut loupe) = (None, None);
    for j in jobs {
        match j {
            Job::Open(paths) => {
                open = Some(paths);
                // Older requests belong to the previous picture.
                preview = None;
                tile = None;
                loupe = None;
            }
            Job::Export { set, path } => exports.push((set, path)),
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
    if let Some(paths) = open {
        *st = State::default();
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
    for (set, path) in exports {
        let l = st.full_layers(&doc, &set);
        let img = render(&doc.scene, l, &set);
        out.push(
            match azo_io::save(&path, &img, azo_io::SaveOptions::default()) {
                Ok(()) => Done::Exported(path),
                Err(e) => Done::ExportFailed(format!("{e:#}")),
            },
        );
    }
    if let Some((gen, set)) = preview {
        let t = Instant::now();
        let l = st.preview_layers(&doc, &set);
        let stats = l.stats;
        let img = render(&doc.preview, l, &set);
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
        let l = st.full_layers(&doc, &set);
        let mut after = render_region(&doc.scene, l, &set, region);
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
    out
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
    let preview = scene.downscale_to(PREVIEW_EDGE);
    let preview_original = original.downscale_to(PREVIEW_EDGE);
    Ok(Arc::new(Doc {
        name: title,
        paths,
        source,
        scene,
        original,
        preview,
        preview_original,
        warnings,
    }))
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
        })
    }

    #[test]
    fn only_the_newest_preview_is_rendered() {
        let mut st = State {
            doc: Some(doc()),
            ..Default::default()
        };
        let set = Develop::default();
        let jobs = (1..=5).map(|gen| Job::Preview { gen, set }).collect();
        let out = run(&mut st, jobs);
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Done::Preview { gen: 5, .. }));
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
                set,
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
}
