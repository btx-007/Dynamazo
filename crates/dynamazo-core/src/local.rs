//! Local adjustments (BUILD_PLAN §6): masks from the shared engine (`azo_core::local::mask`), combined into
//! one change per slider and pixel.
//!
//! Masks are measured on the *default rendering* of the picture (default settings, the picture's white
//! balance, no local adjustments), so they stay put while sliders move. Where several adjustments overlap,
//! their values are averaged by mask weight: `Δ = Σ wᵢ·vᵢ / max(1, Σ wᵢ)`, as in the sister apps; a neutral
//! adjustment (all values 0) therefore protects its area.

use crate::settings::{Develop, LOCAL};
use crate::tone::{self, Layers};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use azo_core::filters::Canvas;
use azo_core::image::{GrayF32, ImageF32, Region};
use azo_core::local::mask::adjustment_mask;
pub use azo_core::local::mask::{MaskSource, RefColor};
use azo_core::settings::{LocalAdjustments, LocalValueSet};
use serde::{Deserialize, Serialize};

/// The sliders of a local adjustment, in [`LocalValues::get`] order, with their text keys.
pub const LOCAL_KEYS: [&str; 9] = [
    "exposure",
    "contrast",
    "saturation",
    "structure",
    "blacks",
    "whites",
    "temperature",
    "tint",
    "method_strength",
];
pub const EXPOSURE: usize = 0;
pub const CONTRAST: usize = 1;
pub const SATURATION: usize = 2;
pub const STRUCTURE: usize = 3;
pub const BLACKS: usize = 4;
pub const WHITES: usize = 5;
pub const TEMPERATURE: usize = 6;
pub const TINT: usize = 7;
pub const METHOD_STRENGTH: usize = 8;

/// Changes a local adjustment makes, each -100..100 (0 = none). They add to the global sliders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalValues {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub structure: f32,
    pub blacks: f32,
    pub whites: f32,
    pub temperature: f32,
    pub tint: f32,
    pub method_strength: f32,
}

impl LocalValues {
    pub fn get(&self, k: usize) -> f32 {
        let mut c = *self;
        *c.get_mut(k)
    }

    pub fn get_mut(&mut self, k: usize) -> &mut f32 {
        match k {
            EXPOSURE => &mut self.exposure,
            CONTRAST => &mut self.contrast,
            SATURATION => &mut self.saturation,
            STRUCTURE => &mut self.structure,
            BLACKS => &mut self.blacks,
            WHITES => &mut self.whites,
            TEMPERATURE => &mut self.temperature,
            TINT => &mut self.tint,
            _ => &mut self.method_strength,
        }
    }
}

impl LocalValueSet for LocalValues {
    fn clamp_values(&mut self) {
        for k in 0..LOCAL_KEYS.len() {
            let v = self.get_mut(k);
            *v = if v.is_finite() {
                LOCAL.clamp(*v)
            } else {
                LOCAL.default
            };
        }
    }
}

pub type LocalAdj = azo_core::settings::LocalAdj<LocalValues>;
pub type Locals = LocalAdjustments<LocalValues>;

/// Per-pixel changes of each slider, as fractions (value / 100), for the pixels being rendered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fields {
    pub(crate) d: [Option<Vec<f32>>; 9],
}

impl Fields {
    /// Change of slider `k` at rendered pixel `i`.
    #[inline]
    pub(crate) fn at(&self, k: usize, i: usize) -> f32 {
        self.d[k].as_ref().map_or(0.0, |v| v[i])
    }

    pub(crate) fn has(&self, k: usize) -> bool {
        self.d[k].is_some()
    }
}

/// True when any local adjustment changes the picture.
pub fn active(set: &Develop) -> bool {
    set.local.enabled && set.local.list.iter().any(|a| a.enabled)
}

/// The settings of the picture the masks are measured on: defaults with the picture's white balance.
pub fn mask_settings(set: &Develop) -> Develop {
    Develop {
        temperature: set.temperature,
        tint: set.tint,
        ..Develop::default()
    }
}

/// What the masks depend on: the white balance, the master switch and the adjustments without their slider
/// values. Masks made for an equal key can be used again.
#[derive(Clone, Debug, PartialEq)]
pub struct MaskKey {
    wb: (f32, f32),
    enabled: bool,
    list: Vec<LocalAdj>,
}

pub fn mask_key(set: &Develop) -> MaskKey {
    MaskKey {
        wb: (set.temperature, set.tint),
        enabled: set.local.enabled,
        list: set
            .local
            .list
            .iter()
            .map(|a| LocalAdj {
                name: String::new(),
                values: LocalValues::default(),
                link: None,
                ..a.clone()
            })
            .collect(),
    }
}

/// Masks of every active adjustment, with its index in the list.
pub fn masks(
    set: &Develop,
    ms: &mut MaskSource,
    refs: &mut Vec<RefColor>,
) -> Vec<(usize, GrayF32)> {
    if !set.local.enabled {
        return Vec::new();
    }
    set.local
        .list
        .iter()
        .enumerate()
        .filter(|(_, a)| a.enabled)
        .map(|(i, a)| (i, adjustment_mask(a, ms, refs)))
        .collect()
}

/// The masks combined into slider changes. `None` when nothing changes.
pub fn fields(set: &Develop, masks: &[(usize, GrayF32)]) -> Option<Fields> {
    let (w, h) = masks.first().map(|(_, m)| (m.w, m.h))?;
    let n = (w * h) as usize;
    let used: Vec<usize> = (0..LOCAL_KEYS.len())
        .filter(|&k| {
            masks.iter().any(|(i, _)| {
                set.local
                    .list
                    .get(*i)
                    .is_some_and(|a| a.values.get(k) != 0.0)
            })
        })
        .collect();
    if used.is_empty() {
        return None;
    }
    let mut sum_w = vec![0.0f32; n];
    for (_, m) in masks {
        for (a, b) in sum_w.iter_mut().zip(&m.data) {
            *a += b;
        }
    }
    let mut out = Fields::default();
    for k in used {
        let mut acc = vec![0.0f32; n];
        for (i, m) in masks {
            let v = set.local.list[*i].values.get(k) / 100.0;
            if v != 0.0 {
                for (a, b) in acc.iter_mut().zip(&m.data) {
                    *a += b * v;
                }
            }
        }
        for (a, s) in acc.iter_mut().zip(&sum_w) {
            *a /= s.max(1.0);
        }
        out.d[k] = Some(acc);
    }
    Some(out)
}

/// Sum of the masks, at most 1 (the black-and-white mask view).
pub fn combined(masks: &[(usize, GrayF32)], w: u32, h: u32) -> GrayF32 {
    let mut out = GrayF32::new(w, h);
    for (_, m) in masks {
        for (a, b) in out.data.iter_mut().zip(&m.data) {
            *a = (*a + b).min(1.0);
        }
    }
    out
}

/// Reference colours of every active adjustment, measured on the default rendering at full size (3×3
/// pixels each), so the whole picture, a region and every resolution use the same colours.
pub fn refs(scene: &ImageF32, l: &Layers, set: &Develop) -> Vec<RefColor> {
    let base = mask_settings(set);
    let (w, h) = (scene.w, scene.h);
    let mut out: Vec<RefColor> = Vec::new();
    for a in set.local.list.iter().filter(|a| a.enabled) {
        let Some(pos) = a.pick_pos() else { continue };
        if out.iter().any(|r| r.pos == pos) {
            continue;
        }
        let px = ((pos[0] * w as f32) as i64).clamp(0, w as i64 - 1) as u32;
        let py = ((pos[1] * h as f32) as i64).clamp(0, h as i64 - 1) as u32;
        let r = Region {
            x: px.saturating_sub(1),
            y: py.saturating_sub(1),
            w: 3,
            h: 3,
        }
        .clip(w, h);
        let img = tone::render_region_with(scene, l, &base, r, None);
        let ms = MaskSource::new(&img, tone::region_canvas(scene, r));
        out.push(RefColor {
            pos,
            lab: ms.measure(pos),
        });
    }
    out
}

/// The default rendering of the picture (`r` = `None`) or of region `r`, with its canvas: what the masks
/// are measured on.
pub fn mask_image(
    scene: &ImageF32,
    l: &Layers,
    set: &Develop,
    r: Option<Region>,
) -> (ImageF32, Canvas) {
    let base = mask_settings(set);
    match r {
        None => (
            tone::render_with(scene, l, &base, None),
            Canvas::whole(scene.w, scene.h),
        ),
        Some(r) => {
            let r = r.clip(scene.w, scene.h);
            (
                tone::render_region_with(scene, l, &base, r, None),
                tone::region_canvas(scene, r),
            )
        }
    }
}

/// Masks of the active adjustments for the picture or region `r`. `refs` should come from [`refs`].
pub fn masks_for(
    scene: &ImageF32,
    l: &Layers,
    set: &Develop,
    r: Option<Region>,
    refs: &mut Vec<RefColor>,
) -> Vec<(usize, GrayF32)> {
    if !active(set) {
        return Vec::new();
    }
    let (img, canvas) = mask_image(scene, l, set, r);
    let mut ms = MaskSource::new(&img, canvas);
    masks(set, &mut ms, refs)
}

/// The local changes for the picture or region `r`; `None` when nothing changes.
pub fn fields_for(
    scene: &ImageF32,
    l: &Layers,
    set: &Develop,
    r: Option<Region>,
    refs: &mut Vec<RefColor>,
) -> Option<Fields> {
    fields(set, &masks_for(scene, l, set, r, refs))
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
