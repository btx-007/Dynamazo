//! Combining the photos of a series.
//!
//! Every photo says `scene = value / exposure`. Long exposures are cleaner, so photos count in proportion to
//! their exposure, fading out before the sensor clips. Photos are loaded one at a time to save memory.

use crate::align::{align, gray, pyramid, Transform};
use crate::Frame;
use anyhow::{bail, Result};
use azo_core::color::luma709;
use azo_core::image::ImageF32;
use azo_core::math::smooth;
use rayon::prelude::*;

/// A photo fades out between these levels (share of sensor white) *(tune)*.
const FADE: (f32, f32) = (0.80, 0.95);
/// Developed photos are not trusted near black, where their tone curve crushes values *(tune)*.
const DARK_FADE: (f32, f32) = (0.02, 0.10);
/// The exposure measured from the pictures replaces the one in the file up to this difference, in EV.
const MAX_CORRECTION: f64 = 0.35;

#[derive(Clone, Copy, Debug)]
pub struct MergeOptions {
    pub align: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self { align: true }
    }
}

/// How one photo was used.
#[derive(Clone, Debug)]
pub struct Used {
    pub transform: Transform,
    /// Exposure relative to the reference, as measured.
    pub exposure: f64,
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
fn trust(level: u8, raw: bool, darkest: bool) -> f32 {
    let v = level as f32 / 255.0;
    let mut t = 1.0;
    if !darkest {
        t -= smooth(FADE.0, FADE.1, v);
    }
    if !raw {
        // Never quite 0: a pixel that is black in every photo still needs a value.
        t *= smooth(DARK_FADE.0, DARK_FADE.1, v).max(1e-4);
    }
    t
}

#[inline]
fn cubic(t: f32) -> [f32; 4] {
    let (a, b) = (t * t, t * t * t);
    [
        0.5 * (-b + 2.0 * a - t),
        0.5 * (3.0 * b - 5.0 * a + 2.0),
        0.5 * (-3.0 * b + 4.0 * a + t),
        0.5 * (b - a),
    ]
}

/// The photo at a fractional position: smooth interpolation limited to the neighbouring values.
#[inline]
fn sample(f: &Frame, x: f32, y: f32) -> Option<([f32; 3], u8)> {
    let (w, h) = (f.image.w as isize, f.image.h as isize);
    if x < 0.0 || y < 0.0 || x > (w - 1) as f32 || y > (h - 1) as f32 {
        return None;
    }
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = (x - fx, y - fy);
    let (ix, iy) = (fx as isize, fy as isize);
    let at =
        |dx: isize, dy: isize| ((iy + dy).clamp(0, h - 1) * w + (ix + dx).clamp(0, w - 1)) as usize;
    if tx == 0.0 && ty == 0.0 {
        let i = at(0, 0);
        return Some((f.image.data[i], f.level[i]));
    }
    let (kx, ky) = (cubic(tx), cubic(ty));
    let mut p = [0f32; 3];
    for (j, wy) in ky.iter().enumerate() {
        for (i, wx) in kx.iter().enumerate() {
            let s = f.image.data[at(i as isize - 1, j as isize - 1)];
            for c in 0..3 {
                p[c] += s[c] * wx * wy;
            }
        }
    }
    let near = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
    for (c, v) in p.iter_mut().enumerate() {
        let n = near.map(|i| f.image.data[i][c]);
        let lo = n.iter().copied().fold(f32::MAX, f32::min);
        let hi = n.iter().copied().fold(f32::MIN, f32::max);
        *v = v.clamp(lo, hi);
    }
    let level = near.iter().map(|&i| f.level[i]).max().unwrap_or(0);
    Some((p, level))
}

fn centre(img: &ImageF32) -> (f32, f32) {
    (img.w as f32 / 2.0 - 0.5, img.h as f32 / 2.0 - 0.5)
}

/// Brightness ratio between a photo and the reference, measured where both are well exposed.
fn measure(reference: &Frame, f: &Frame, t: &Transform, nominal: f64) -> f64 {
    let (w, h) = (reference.image.w as usize, reference.image.h as usize);
    let (cx, cy) = centre(&reference.image);
    let ok = |l: u8| (13..=195).contains(&l);
    let step = ((w * h / 400_000) as f64).sqrt().max(1.0) as usize;
    let mut r: Vec<f64> = (0..h)
        .into_par_iter()
        .step_by(step)
        .flat_map_iter(|y| {
            (0..w).step_by(step).filter_map(move |x| {
                let i = y * w + x;
                let (sx, sy) = t.map(x as f32, y as f32, cx, cy);
                let (p, l) = sample(f, sx, sy)?;
                let (a, b) = (luma709(p), luma709(reference.image.data[i]));
                (ok(l) && ok(reference.level[i]) && a > 0.0 && b > 0.0)
                    .then(|| (a as f64 / b as f64).log2())
            })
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

/// Merges photos given from dark to bright. `exposures` are relative to the reference photo; `load(i)`
/// delivers photo `i` and is called for the reference first.
pub fn merge_frames(
    exposures: &[f64],
    reference: usize,
    opt: &MergeOptions,
    mut load: impl FnMut(usize) -> Result<Frame>,
) -> Result<Merged> {
    let rf = load(reference)?;
    let (w, h) = (rf.image.w as usize, rf.image.h as usize);
    let (cx, cy) = centre(&rf.image);
    let open =
        |f: &Frame| f.level.iter().filter(|&&l| l < 245).count() as f32 / f.level.len() as f32;
    let (rf_open, rf_pyramid) = if opt.align {
        (open(&rf), pyramid(gray(&rf.image)))
    } else {
        (1.0, Vec::new())
    };

    // Sum of value · trust (RGB) and of exposure · trust.
    let mut acc = vec![[0f32; 4]; w * h];
    let mut used = Vec::with_capacity(exposures.len());
    let mut warnings = Vec::new();
    for (i, &nominal) in exposures.iter().enumerate() {
        let loaded;
        let f = if i == reference {
            &rf
        } else {
            loaded = load(i)?;
            &loaded
        };
        if (f.image.w as usize, f.image.h as usize) != (w, h) {
            bail!("the photos of a series must all have the same size");
        }
        let mut u = Used {
            transform: Transform::default(),
            exposure: nominal,
            included: true,
        };
        if i != reference {
            if opt.align {
                let a = align(&rf_pyramid, &pyramid(gray(&f.image)), rf_open.min(open(f)));
                u.transform = a.transform;
                if !a.found {
                    u.included = false;
                    used.push(u);
                    continue;
                }
            }
            u.exposure = measure(&rf, f, &u.transform, nominal);
        }
        let (t, e) = (u.transform, u.exposure as f32);
        let darkest = used.iter().all(|u: &Used| !u.included);
        acc.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, a) in row.iter_mut().enumerate() {
                let (mut sx, mut sy) = t.map(x as f32, y as f32, cx, cy);
                if t.angle == 0.0 {
                    // Pure shifts stay whole pixels in spite of rounding.
                    (sx, sy) = (sx.round(), sy.round());
                }
                if let Some((p, l)) = sample(f, sx, sy) {
                    let k = trust(l, f.raw, darkest);
                    a[0] += k * p[0];
                    a[1] += k * p[1];
                    a[2] += k * p[2];
                    a[3] += k * e;
                }
            }
        });
        used.push(u);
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
    let mut image = ImageF32::new(cw as u32, ch as u32);
    let mut refc = ImageF32::new(cw as u32, ch as u32);
    image
        .data
        .par_chunks_mut(cw)
        .zip(refc.data.par_chunks_mut(cw))
        .enumerate()
        .for_each(|(y, (out, r))| {
            let o = (y0 + y) * w + x0;
            r.copy_from_slice(&rf.image.data[o..o + cw]);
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
    let (cx, cy) = (w as f32 / 2.0 - 0.5, h as f32 / 2.0 - 0.5);
    // Column and row limits, both inclusive. A shrinking rectangle only has to be checked at its corners.
    let mut ex = [0.0f32, w as f32 - 1.0];
    let mut ey = [0.0f32, h as f32 - 1.0];
    let outside = |v: f32, n: usize| v < -0.01 || v > n as f32 - 0.99;
    loop {
        let before = (ex, ey);
        for u in used.iter().filter(|u| u.included) {
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = u.transform.map(ex[i], ey[j], cx, cy);
                if outside(sx, w) {
                    ex[i] += 1.0 - 2.0 * i as f32;
                }
                if outside(sy, h) {
                    ey[j] += 1.0 - 2.0 * j as f32;
                }
            }
        }
        if (ex, ey) == before || ex[1] - ex[0] < 16.0 || ey[1] - ey[0] < 16.0 {
            let size = |e: [f32; 2]| (e[1] - e[0]).max(0.0) as usize + 1;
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
        let opt = MergeOptions { align: false };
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
        let opt = MergeOptions { align: false };
        assert!(merge_frames(&[1.0, 2.0], 0, &opt, |i| Ok(mk(40 + i as u32))).is_err());
    }
}
