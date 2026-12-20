//! Combining the photos of a series.
//!
//! Every photo says `scene = value / exposure`. Long exposures are cleaner, so photos count in proportion to
//! their exposure, fading out before the sensor clips. Photos are loaded one at a time to save memory.

use crate::align::{align, gray, pyramid, Rigid};
use crate::ghost::Judge;
use crate::refine::{refine, Layers};
use crate::response::{Curve, Spot, MIN_RANGE};
use crate::warp::{covers, warp, Transform};
use crate::{Frame, MergeOptions};
use anyhow::{bail, Result};
use azo_core::color::{linear_to_srgb, luma709};
use azo_core::image::{GrayF32, ImageF32};
use azo_core::math::smooth;
use rayon::prelude::*;

/// A photo fades out between these levels (share of sensor white) *(tune)*.
const FADE: (f32, f32) = (0.80, 0.95);
/// Developed photos are not trusted near black, where their tone curve crushes values *(tune)*.
const DARK_FADE: (f32, f32) = (0.02, 0.10);
/// The reference photo always counts this much, so that no pixel is ever without a value.
const REST: f32 = 1e-4;
/// The exposure measured from the pictures replaces the one in the file up to this difference, in EV.
const MAX_CORRECTION: f64 = 0.35;

/// How one photo was used.
#[derive(Clone, Debug)]
pub struct Used {
    pub transform: Transform,
    /// False when the fine alignment found nothing better than the coarse one.
    pub fine: bool,
    /// Exposure relative to the reference, as measured.
    pub exposure: f64,
    /// Share of the picture where something had moved.
    pub moved: f32,
    /// False when the photo could not be aligned and was left out.
    pub included: bool,
}

pub struct Merged {
    /// Linear scene light; 1.0 = white of the reference photo.
    pub image: ImageF32,
    /// The reference photo, cropped like `image`.
    pub reference: ImageF32,
    pub used: Vec<Used>,
    pub warnings: Vec<String>,
}

/// Weight of a pixel before the exposure factor.
#[inline]
fn trust(level: u8, raw: bool) -> f32 {
    let v = level as f32 / 255.0;
    let t = 1.0 - smooth(FADE.0, FADE.1, v);
    if raw {
        t
    } else {
        // Never quite 0: a pixel that is black in every photo still needs a value.
        t * smooth(DARK_FADE.0, DARK_FADE.1, v).max(1e-4)
    }
}

/// Brightness ratio between an aligned photo and the reference, measured where both are well exposed.
fn measure(reference: &Frame, f: &Frame, nominal: f64) -> f64 {
    let ok = |l: u8| (13..=195).contains(&l);
    // An odd step does not stay in the same columns.
    let step = (f.level.len() / 400_000).max(1) | 1;
    let mut r: Vec<f64> = (0..f.level.len())
        .into_par_iter()
        .step_by(step)
        .filter_map(|i| {
            let (a, b) = (luma709(f.image.data[i]), luma709(reference.image.data[i]));
            (ok(f.level[i]) && ok(reference.level[i]) && a > 0.0 && b > 0.0)
                .then(|| (a as f64 / b as f64).log2())
        })
        .collect();
    if r.len() < 1000 {
        return nominal;
    }
    let mid = r.len() / 2;
    let m = *r.select_nth_unstable_by(mid, f64::total_cmp).1;
    if (m - nominal.log2()).abs() <= MAX_CORRECTION {
        m.exp2()
    } else {
        nominal
    }
}

/// Evenly spread places where the reference photo is smooth.
fn flat_places(img: &ImageF32) -> Vec<(usize, usize)> {
    let (w, h) = (img.w as usize, img.h as usize);
    let cell = (w.min(h) / 50).max(8);
    let rough = |x: usize, y: usize| {
        let v = [(0, 0), (2, 0), (0, 2), (4, 2), (2, 4), (4, 4)]
            .map(|(i, j)| linear_to_srgb(img.data[(y + j - 2) * w + x + i - 2][1]));
        v.iter().copied().fold(f32::MIN, f32::max) - v.iter().copied().fold(f32::MAX, f32::min)
    };
    (cell..h.saturating_sub(2 * cell))
        .step_by(cell)
        .flat_map(|y| {
            (cell..w.saturating_sub(2 * cell))
                .step_by(cell)
                .map(move |x| (x, y))
        })
        .filter_map(|(x, y)| {
            (0..16)
                .map(|k| (x + k % 4 * cell / 4, y + k / 4 * cell / 4))
                .min_by(|a, b| rough(a.0, a.1).total_cmp(&rough(b.0, b.1)))
        })
        .collect()
}

/// Encoded mean colour around a position; NaN outside the photo.
fn spot(img: &ImageF32, (x, y): (f64, f64)) -> [f32; 3] {
    let (w, h) = (img.w as usize, img.h as usize);
    let (x, y) = (x.round(), y.round());
    if x < 2.0 || y < 2.0 || x > w as f64 - 3.0 || y > h as f64 - 3.0 {
        return [f32::NAN; 3];
    }
    let mut s = [0f32; 3];
    for j in 0..5 {
        for i in 0..5 {
            let p = img.data[(y as usize + j - 2) * w + x as usize + i - 2];
            (0..3).for_each(|c| s[c] += linear_to_srgb(p[c].clamp(0.0, 1.0)) / 25.0);
        }
    }
    s
}

struct Merger<'a, L: FnMut(usize) -> Result<Frame>> {
    load: L,
    exposures: &'a [f64],
    reference: usize,
    size: (usize, usize),
    /// Share of unclipped pixels and grey pyramid of the reference, for the coarse alignment.
    open: f32,
    pyramid: Vec<GrayF32>,
    /// Coarse alignment per photo, once known.
    coarse: Vec<Option<(Rigid, bool)>>,
    /// Positions from an earlier merge of the same photos.
    known: Option<&'a [Used]>,
}

fn open_share(f: &Frame) -> f32 {
    f.level.iter().filter(|&&l| l < 245).count() as f32 / f.level.len() as f32
}

impl<L: FnMut(usize) -> Result<Frame>> Merger<'_, L> {
    fn load(&mut self, i: usize) -> Result<Frame> {
        let f = (self.load)(i)?;
        if (f.image.w as usize, f.image.h as usize) != self.size {
            bail!("the photos of a series must all have the same size");
        }
        Ok(f)
    }

    /// Coarse position of photo `i`; `p` is its grey pyramid.
    fn place(&mut self, i: usize, f: &Frame, p: &[GrayF32]) -> (Rigid, bool) {
        *self.coarse[i].get_or_insert_with(|| {
            let a = align(&self.pyramid, p, self.open.min(open_share(f)));
            (a.transform, a.found)
        })
    }

    /// The tone curve of developed photos, measured from the series.
    fn curve(&mut self, rf: &Frame, opt: &MergeOptions) -> Result<Option<Curve>> {
        let ev: Vec<f64> = self.exposures.iter().map(|e| e.log2()).collect();
        if rf.raw || ev[ev.len() - 1] - ev[0] < MIN_RANGE {
            return Ok(None);
        }
        let places = flat_places(&rf.image);
        let mut spots: Vec<Spot> = vec![vec![f32::NAN; ev.len()]; places.len() * 3];
        for (i, _) in ev.iter().enumerate() {
            let loaded;
            let (f, t) = if i == self.reference {
                (rf, Transform::identity())
            } else {
                loaded = self.load(i)?;
                if let (Some(k), true) = (self.known, opt.align) {
                    if !k[i].included {
                        continue;
                    }
                    (&loaded, k[i].transform)
                } else {
                    let mut r = Rigid::default();
                    if opt.align {
                        let p = pyramid(gray(&loaded.image));
                        let (rigid, found) = self.place(i, &loaded, &p);
                        if !found {
                            continue;
                        }
                        r = rigid;
                    }
                    (&loaded, Transform::from_rigid(&r, self.size.0 as f64 / 2.0))
                }
            };
            for (k, &(x, y)) in places.iter().enumerate() {
                let p = spot(
                    &f.image,
                    t.map(x as f64, y as f64, self.size.0, self.size.1),
                );
                (0..3).for_each(|c| spots[k * 3 + c][i] = p[c]);
            }
        }
        Ok(Curve::measure(&spots, &ev))
    }
}

/// Merges photos given from dark to bright. `exposures` are relative to the reference photo; `load(i)`
/// delivers photo `i` and is called for the reference first. Developed photos may be loaded twice.
pub fn merge_frames(
    exposures: &[f64],
    reference: usize,
    opt: &MergeOptions,
    load: impl FnMut(usize) -> Result<Frame>,
) -> Result<Merged> {
    merge_placed(exposures, reference, opt, load, None)
}

/// [`merge_frames`] that takes the positions of the photos from an earlier merge of the same photos at the same
/// size (`known`, one per photo), so that alignment is not done again. A quick preview uses it while only
/// ghost or fringe settings change.
pub fn merge_placed(
    exposures: &[f64],
    reference: usize,
    opt: &MergeOptions,
    mut load: impl FnMut(usize) -> Result<Frame>,
    known: Option<&[Used]>,
) -> Result<Merged> {
    let opt = &opt.clamped();
    let known = known.filter(|k| k.len() == exposures.len());
    let rf = load(reference)?;
    let (w, h) = (rf.image.w as usize, rf.image.h as usize);
    let mut m = Merger {
        load,
        exposures,
        reference,
        size: (w, h),
        open: open_share(&rf),
        pyramid: if opt.align && known.is_none() {
            pyramid(gray(&rf.image))
        } else {
            Vec::new()
        },
        coarse: vec![None; exposures.len()],
        known,
    };
    let curve = m.curve(&rf, opt)?;
    // The reference as it was developed, for showing.
    let shown = curve.as_ref().map(|_| rf.image.clone());
    let mut rf = rf;
    if let Some(c) = &curve {
        c.apply(&mut rf.image);
        if opt.align && known.is_none() {
            m.pyramid = pyramid(gray(&rf.image));
        }
    }
    let rf_layers = (opt.align && known.is_none()).then(|| Layers::new(&m.pyramid, &rf, 1.0));
    let scale = opt.color_scale();
    let shown_raw = match (shown, scale == [1.0; 3]) {
        (Some(s), _) => Some(s),
        (None, true) => None,
        (None, false) => Some(rf.image.clone()),
    };
    let rf = warp(rf, &Transform::identity(), scale);
    let mut judge = opt.ghosts.then(|| Judge::new(&rf));

    let blank = |e: f64| Used {
        transform: Transform::identity(),
        fine: true,
        exposure: e,
        moved: 0.0,
        included: true,
    };
    let mut used: Vec<Used> = exposures.iter().map(|&e| blank(e)).collect();
    let mut warnings = Vec::new();
    // Sum of value · trust (RGB) and of exposure · trust.
    let mut acc = vec![[0f32; 4]; w * h];
    let add = |acc: &mut [[f32; 4]], f: &Frame, e: f32, weight: &(dyn Fn(usize) -> f32 + Sync)| {
        acc.par_iter_mut().enumerate().for_each(|(i, a)| {
            let p = f.image.data[i];
            let k = weight(i);
            if k > 0.0 && !p[0].is_nan() {
                (0..3).for_each(|c| a[c] += k * p[c]);
                a[3] += k * e;
            }
        });
    };
    add(&mut acc, &rf, 1.0, &|i| {
        trust(rf.level[i], rf.raw).max(REST)
    });

    // From the reference to darker photos, so that clipped areas are judged by the closest one; then the brighter.
    let order = (0..reference).rev().chain(reference + 1..exposures.len());
    let mut darkest: Option<(Frame, Option<GrayF32>, f32)> = None;
    let mut dark_done = false;
    let finish_dark = |acc: &mut [[f32; 4]], d: Option<(Frame, Option<GrayF32>, f32)>| {
        // Where everything is clipped the darkest photo is the best there is: it does not fade out.
        let rest = |f: &Frame, i: usize| smooth(FADE.0, FADE.1, f.level[i] as f32 / 255.0);
        match &d {
            Some((f, g, e)) => add(acc, f, *e, &|i| {
                rest(f, i) * g.as_ref().map_or(1.0, |g| 1.0 - g.data[i])
            }),
            None => add(acc, &rf, 1.0, &|i| rest(&rf, i)),
        }
    };
    for i in order {
        if i > reference && !dark_done {
            finish_dark(&mut acc, darkest.take());
            dark_done = true;
        }
        let mut f = m.load(i)?;
        if let Some(c) = &curve {
            c.apply(&mut f.image);
        }
        let u = &mut used[i];
        if let (Some(k), true) = (known, opt.align) {
            if !k[i].included {
                u.included = false;
                continue;
            }
            (u.transform, u.fine) = (k[i].transform, k[i].fine);
        } else if let Some(rl) = &rf_layers {
            let p = pyramid(gray(&f.image));
            let (rigid, found) = m.place(i, &f, &p);
            if !found {
                u.included = false;
                continue;
            }
            let start = Transform::from_rigid(&rigid, w as f64 / 2.0);
            (u.transform, u.fine) = refine(rl, &Layers::new(&p, &f, exposures[i]), start, w, h);
            u.transform = u.transform.snapped(w, h);
        }
        let f = warp(f, &u.transform, scale);
        u.exposure = measure(&rf, &f, exposures[i]);
        let e = u.exposure as f32;
        let ghost = judge.as_mut().map(|j| {
            let (g, share) = j.check(&f, e, opt.ghost_strength / 100.0);
            u.moved = share;
            g
        });
        add(&mut acc, &f, e, &|i| {
            trust(f.level[i], f.raw) * ghost.as_ref().map_or(1.0, |g| 1.0 - g.data[i])
        });
        if i < reference {
            darkest = Some((f, ghost, e));
        }
    }
    if !dark_done {
        finish_dark(&mut acc, darkest);
    }
    if used.iter().filter(|u| u.included).count() < 2 {
        bail!(
            "the photos do not show the same view: none could be aligned with the middle exposure"
        );
    }
    let (x0, y0, cw, ch) = common_area(w, h, &used);
    if cw * ch < w * h * 4 / 5 {
        warnings.push(
            "more than a fifth of the picture is lost because the photos overlap badly".into(),
        );
    }
    let shown = shown_raw.as_ref().unwrap_or(&rf.image);
    let mut image = ImageF32::new(cw as u32, ch as u32);
    let mut refc = ImageF32::new(cw as u32, ch as u32);
    image
        .data
        .par_chunks_mut(cw)
        .zip(refc.data.par_chunks_mut(cw))
        .enumerate()
        .for_each(|(y, (out, r))| {
            let o = (y0 + y) * w + x0;
            r.copy_from_slice(&shown.data[o..o + cw]);
            for (p, a) in out.iter_mut().zip(&acc[o..o + cw]) {
                let d = a[3].max(1e-12);
                *p = [a[0] / d, a[1] / d, a[2] / d];
            }
        });
    Ok(Merged {
        image,
        reference: refc,
        used,
        warnings,
    })
}

/// Rectangle (left, top, width, height) that all photos cover.
fn common_area(w: usize, h: usize, used: &[Used]) -> (usize, usize, usize, usize) {
    // Column and row limits, both inclusive. A shrinking rectangle only has to be checked at its corners.
    let mut ex = [0.0f64, w as f64 - 1.0];
    let mut ey = [0.0f64, h as f64 - 1.0];
    loop {
        let before = (ex, ey);
        for u in used.iter().filter(|u| u.included) {
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = u.transform.map(ex[i], ey[j], w, h);
                if !covers(sx, w) {
                    ex[i] += 1.0 - 2.0 * i as f64;
                }
                if !covers(sy, h) {
                    ey[j] += 1.0 - 2.0 * j as f64;
                }
            }
        }
        if (ex, ey) == before || ex[1] - ex[0] < 16.0 || ey[1] - ey[0] < 16.0 {
            let size = |e: [f64; 2]| (e[1] - e[0]).max(0.0) as usize + 1;
            return (ex[0] as usize, ey[0] as usize, size(ex), size(ey));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::tests::scene;
    use azo_core::noise::gaussian;

    const W: usize = 800;
    const H: usize = 560;

    /// Photographs the test scene like a sensor: exposure, shift, noise, 12 bits, clipping.
    fn shoot(e: f32, dx: i32, dy: i32, seed: u32) -> Frame {
        let mut image = ImageF32::new(W as u32, H as u32);
        let mut level = vec![0; W * H];
        for i in 0..W * H {
            let (x, y) = ((i % W) as i32, (i / W) as i32);
            let s = scene((x - dx) as f32, (y - dy) as f32);
            let p: [f32; 3] = std::array::from_fn(|c| {
                let v = s[c] * e;
                let n = (1e-7 + v * 5e-5).sqrt() * gaussian(x, y, seed + c as u32);
                ((v + n).min(1.0) * 4095.0).round() / 4095.0
            });
            image.data[i] = p;
            level[i] = (p[0].max(p[1]).max(p[2]).clamp(0.0, 1.0) * 255.0) as u8;
        }
        Frame {
            image,
            level,
            raw: true,
        }
    }

    #[test]
    fn known_positions_give_the_same_merge() {
        let moves = [(6, -4), (0, 0), (-9, 5)];
        let shot = |i: usize| {
            Ok(shoot(
                [0.25, 1.0, 4.0][i],
                moves[i].0,
                moves[i].1,
                i as u32 * 10,
            ))
        };
        let opt = MergeOptions::default();
        let a = merge_frames(&[0.25, 1.0, 4.0], 1, &opt, shot).unwrap();
        let b = merge_placed(&[0.25, 1.0, 4.0], 1, &opt, shot, Some(&a.used)).unwrap();
        assert_eq!((a.image.w, a.image.h), (b.image.w, b.image.h));
        assert_eq!(a.image.data, b.image.data);
    }

    #[test]
    fn known_light_comes_back_within_two_percent() {
        // The files claim exactly 2 EV; the real shutter was a little off, as in real cameras.
        let real = [0.25 * 1.06, 1.0, 4.0 * 0.95];
        let moves = [(6, -4), (0, 0), (-9, 5)];
        let m = merge_frames(&[0.25, 1.0, 4.0], 1, &MergeOptions::default(), |i| {
            Ok(shoot(real[i], moves[i].0, moves[i].1, i as u32 * 10))
        })
        .unwrap();
        assert!(m.warnings.is_empty());
        for (u, r) in m.used.iter().zip(real) {
            assert!((u.exposure / r as f64 - 1.0).abs() < 0.01, "{u:?}");
        }
        // Lost to the shifts: 9 columns left and 6 right, 4 rows top and 5 bottom.
        let w = m.image.w as usize;
        assert_eq!((w, m.image.h as usize), (W - 15, H - 9));
        let (mut err, mut worst_cast, mut top) = (Vec::new(), 0f32, 0f32);
        for (i, p) in m.image.data.iter().enumerate() {
            let s = scene((i % w + 9) as f32, (i / w + 4) as f32);
            if s[1] < 0.004 {
                continue;
            }
            top = top.max(p[1]);
            err.push((p[1] / s[1] - 1.0).abs());
            if s[0] < 3.5 && s[1] > 0.05 {
                worst_cast = worst_cast.max((p[0] / p[1] / 1.1 - 1.0).abs());
            }
        }
        err.sort_unstable_by(f32::total_cmp);
        let (median, p95) = (err[err.len() / 2], err[err.len() * 95 / 100]);
        assert!(median < 0.02 && p95 < 0.04, "median {median} p95 {p95}");
        assert!(top > 1.5, "nothing above the reference's white: {top}");
        assert!(worst_cast < 0.15, "colour cast {worst_cast}");
    }

    #[test]
    fn merged_shadows_are_cleaner() {
        let noise = |img: &ImageF32| {
            let (mut s, mut n) = (0f64, 0);
            for (i, p) in img.data.iter().enumerate() {
                let t = scene((i % W) as f32, (i / W) as f32)[1];
                if t < 0.02 {
                    s += ((p[1] / t - 1.0) as f64).powi(2);
                    n += 1;
                }
            }
            (s / n as f64).sqrt()
        };
        let e = [0.25f32, 1.0, 4.0];
        let opt = MergeOptions {
            align: false,
            ..Default::default()
        };
        let m = merge_frames(&e.map(f64::from), 1, &opt, |i| {
            Ok(shoot(e[i], 0, 0, i as u32 * 10))
        })
        .unwrap();
        let (a, b) = (noise(&m.reference), noise(&m.image));
        assert!(b < a * 0.6, "reference {a}, merged {b}");
    }

    #[test]
    fn a_photo_of_something_else_is_left_out() {
        // The darkest photo shows another view; the rest must still give a complete picture.
        let e = [0.25f32, 1.0, 4.0];
        let opt = MergeOptions::default();
        let load = |i: usize, off: i32| Ok(shoot(e[i], off, off, i as u32 * 10));
        let m = merge_frames(&e.map(f64::from), 1, &opt, |i| {
            load(i, if i == 0 { 5000 } else { 0 })
        })
        .unwrap();
        let inc: Vec<bool> = m.used.iter().map(|u| u.included).collect();
        assert_eq!(inc, [false, true, true]);
        for (i, p) in m.image.data.iter().enumerate() {
            let s = scene((i % W) as f32, (i / W) as f32)[1];
            assert!(p[1].is_finite());
            if (0.05..0.8).contains(&s) {
                assert!((p[1] / s - 1.0).abs() < 0.1);
            }
        }
        // Nothing left to merge with.
        let off = |i: usize| if i == 1 { 0 } else { 5000 * (i as i32 + 1) };
        assert!(merge_frames(&e.map(f64::from), 1, &opt, |i| load(i, off(i))).is_err());
    }

    #[test]
    fn different_sizes_are_refused() {
        let mk = |w: u32| Frame {
            image: ImageF32::new(w, 40),
            level: vec![0; w as usize * 40],
            raw: true,
        };
        let opt = MergeOptions {
            align: false,
            ..Default::default()
        };
        assert!(merge_frames(&[1.0, 2.0], 0, &opt, |i| Ok(mk(40 + i as u32))).is_err());
    }

    /// Draws a grey square of the given scene brightness into a photo.
    fn put(f: &mut Frame, x0: usize, y0: usize, v: f32) {
        for y in y0..y0 + 60 {
            for x in x0..x0 + 60 {
                let p = v.min(1.0);
                f.image.data[y * W + x] = [p; 3];
                f.level[y * W + x] = (p * 255.0) as u8;
            }
        }
    }

    #[test]
    fn a_moving_object_appears_once() {
        let e = [0.25f32, 1.0, 4.0];
        let at = [(100, 100), (300, 250), (500, 400)];
        let run = |ghosts: bool| {
            let opt = MergeOptions {
                ghosts,
                ..Default::default()
            };
            merge_frames(&e.map(f64::from), 1, &opt, |i| {
                let mut f = shoot(e[i], 0, 0, i as u32 * 10);
                // Mid grey; also where the reference photo is clipped or dark, the scene must win.
                put(&mut f, at[i].0, at[i].1, 0.2 * e[i]);
                Ok(f)
            })
            .unwrap()
        };
        let wrong = |m: &Merged, (x0, y0): (usize, usize), tol: f32| {
            let bad = (0..3600).filter(|k| {
                let (x, y) = (x0 + k % 60, y0 + k / 60);
                let s = scene(x as f32, y as f32)[1];
                let r = m.image.data[y * W + x][1] / s;
                s > 0.01 && r.log2().abs() > tol
            });
            bad.count() as f32 / 3600.0
        };
        let (on, off) = (run(true), run(false));
        // The dark photo counts too little to show where the others see well.
        assert!(wrong(&off, at[2], 0.4) > 0.2, "the test shows no ghost");
        assert!(wrong(&on, at[2], 0.4) < 0.01);
        // A trace may stay in narrow strips that are clipped in the reference photo.
        assert!(wrong(&on, at[0], 0.5) < 0.04);
        // The object stays where the reference photo saw it.
        let v = on.image.data[280 * W + 330][1];
        assert!((v / 0.2 - 1.0).abs() < 0.05, "{v}");
    }

    #[test]
    fn a_still_scene_has_no_ghosts() {
        let e = [0.25f32, 1.0, 4.0];
        let m = merge_frames(&e.map(f64::from), 1, &MergeOptions::default(), |i| {
            Ok(shoot(e[i], 0, 0, i as u32 * 10))
        })
        .unwrap();
        assert!(m.used.iter().all(|u| u.moved < 0.002), "{:?}", m.used);
    }

    #[test]
    fn developed_photos_give_the_same_light_as_raw() {
        let e = [0.25f32, 1.0, 4.0];
        let ev = e.map(f64::from);
        let opt = MergeOptions::default();
        let raw = merge_frames(&ev, 1, &opt, |i| Ok(shoot(e[i], 0, 0, i as u32 * 10))).unwrap();
        // A camera with a contrast curve and 8 bits.
        let jpeg = merge_frames(&ev, 1, &opt, |i| {
            let mut f = shoot(e[i], 0, 0, i as u32 * 10);
            for (p, l) in f.image.data.iter_mut().zip(&mut f.level) {
                let z = p.map(|v| {
                    let z = linear_to_srgb(v.clamp(0.0, 1.0));
                    let s = 0.5 * z + 0.5 * z * z * (3.0 - 2.0 * z);
                    (s * 255.0).round() / 255.0
                });
                *l = (z.iter().copied().fold(0.0, f32::max) * 255.0) as u8;
                *p = z.map(azo_core::color::srgb_to_linear);
            }
            f.raw = false;
            Ok(f)
        })
        .unwrap();
        let mut d: Vec<f32> = (0..W * H)
            .map(|i| (raw.image.data[i][1], jpeg.image.data[i][1]))
            .filter(|(a, _)| (0.01..3.0).contains(a))
            .map(|(a, b)| (a.max(1e-6) / b.max(1e-6)).log2())
            .collect();
        d.sort_unstable_by(f32::total_cmp);
        let q = |p: f32| d[(d.len() as f32 * p) as usize];
        // A common factor does not matter, the tone mapping takes its own measure.
        let span = q(0.95) - q(0.05);
        assert!(span < 0.35, "{span} EV");
    }
}
