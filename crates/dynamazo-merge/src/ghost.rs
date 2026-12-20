//! Finding things that moved between the photos.
//!
//! Every photo is compared with what is already known about the scene, starting with the reference photo. Where
//! that one is clipped, the next darker photo that fits takes over as the judge, so that a whole area comes
//! from one moment. How much difference is normal is measured from the photos themselves, per brightness:
//! noise and tiny misalignments differ from camera to camera, moving things are the exception.

use crate::Frame;
use azo_core::blur::{box_mean, gaussian_blur, min_filter, upsample};
use azo_core::color::{luma709, srgb_to_linear};
use azo_core::image::GrayF32;
use azo_core::math::smooth;
use rayon::prelude::*;

/// Differences below this many EV are never called a ghost *(tune)*.
const MIN_DIFFERENCE: f32 = 0.25;
/// … nor those below this multiple of the normal difference at that brightness *(tune)*.
const NOISE: f32 = 2.5;
/// From the first suspicion to certainty *(tune)*.
const CERTAIN: f32 = 2.0;
/// Share of sensor white above which a photo cannot judge.
const CLIPPED: f32 = 0.85;
/// Light added before taking logarithms.
const FLOOR: f32 = 0.002;
/// Width of the soft rim around moving things that is covered too, in pixels at half size *(tune)*.
const RIM: usize = 6;
const BINS: usize = 28;

/// A photo at half size in scene light.
struct Small {
    w: usize,
    h: usize,
    /// Scene light; NaN outside the photo.
    v: Vec<[f32; 3]>,
    /// Linear share of sensor white.
    level: Vec<f32>,
}

fn reduce(f: &Frame, exposure: f32, q: usize) -> Small {
    let (fw, fh) = (f.image.w as usize, f.image.h as usize);
    let (w, h) = (fw.div_ceil(q), fh.div_ceil(q));
    let lut: Vec<f32> = (0..256)
        .map(|i| {
            let v = i as f32 / 255.0;
            if f.raw {
                v
            } else {
                srgb_to_linear(v)
            }
        })
        .collect();
    let (v, level) = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w * q, i / w * q);
            let (mut s, mut l, mut n) = ([0f32; 3], 0u8, 0f32);
            for yy in y..(y + q).min(fh) {
                for k in yy * fw + x..yy * fw + (x + q).min(fw) {
                    let p = f.image.data[k];
                    (0..3).for_each(|c| s[c] += p[c]);
                    l = l.max(f.level[k]);
                    n += 1.0;
                }
            }
            (s.map(|v| v / n / exposure), lut[l as usize])
        })
        .unzip();
    Small { w, h, v, level }
}

/// What is known about the scene so far.
pub struct Judge {
    q: usize,
    size: (u32, u32),
    scene: Small,
    /// Exposure of the photo that a still unknown (clipped) area was last seen clipped in.
    clipped_at: Vec<f32>,
}

#[inline]
fn bin(v: [f32; 3]) -> usize {
    let l = (luma709(v).max(0.0) + FLOOR).log2();
    ((l + 9.0) * 2.0).clamp(0.0, BINS as f32 - 1.0) as usize
}

impl Judge {
    pub fn new(reference: &Frame) -> Self {
        let size = (reference.image.w, reference.image.h);
        let q = if size.0.max(size.1) > 1200 { 2 } else { 1 };
        let scene = reduce(reference, 1.0, q);
        Self {
            q,
            size,
            clipped_at: vec![1.0; scene.v.len()],
            scene,
        }
    }

    /// How much of photo `f` to leave out per pixel (0 = use it, 1 = moved), at full size, and the share of the
    /// picture concerned. `strength` is 0..1. The photo must already be in the reference's position.
    pub fn check(&mut self, f: &Frame, exposure: f32, strength: f32) -> (GrayF32, f32) {
        let s = reduce(f, exposure, self.q);
        let (w, h) = (s.w, s.h);
        let j = &self.scene;
        let known = |i: usize| j.level[i] < CLIPPED;
        let usable = |i: usize| s.level[i] < CLIPPED && !s.v[i][0].is_nan() && !j.v[i][0].is_nan();
        let far = |a: f32, b: f32| ((a.max(0.0) + FLOOR) / (b.max(0.0) + FLOOR)).log2();

        // Normal difference per brightness: the median, because most of the picture stands still.
        let step = (w * h / 400_000).max(1);
        let mut d: Vec<Vec<f32>> = vec![Vec::new(); BINS];
        for i in (0..w * h).step_by(step).filter(|&i| known(i) && usable(i)) {
            let m = (0..3)
                .map(|c| far(s.v[i][c], j.v[i][c]).abs())
                .fold(0.0, f32::max);
            d[bin(j.v[i])].push(m);
        }
        let mut normal: Vec<f32> = d
            .iter_mut()
            .map(|v| {
                if v.len() < 100 {
                    return 0.0;
                }
                let mid = v.len() / 2;
                *v.select_nth_unstable_by(mid, f32::total_cmp).1
            })
            .collect();
        // Noise only grows towards the dark, so rarely seen dark tones inherit from brighter ones.
        for k in (0..BINS - 1).rev() {
            if d[k].len() < 100 {
                normal[k] = normal[k + 1];
            }
        }

        let mut mask = GrayF32::new(w as u32, h as u32);
        mask.data.par_iter_mut().enumerate().for_each(|(i, m)| {
            if s.v[i][0].is_nan() || j.v[i][0].is_nan() {
                return;
            }
            let (x, y) = (i % w, i / w);
            let (xs, ys) = (
                x.saturating_sub(1)..(x + 2).min(w),
                y.saturating_sub(1)..(y + 2).min(h),
            );
            let around = ys.flat_map(|yy| xs.clone().map(move |xx| yy * w + xx));
            let mut diff = 0f32;
            let mut limit = MIN_DIFFERENCE;
            if known(i) {
                // Compared with the range of the neighbouring pixels, which forgives small shifts of edges.
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for k in around.filter(|&k| !j.v[k][0].is_nan()) {
                    for c in 0..3 {
                        lo[c] = lo[c].min(j.v[k][c]);
                        hi[c] = hi[c].max(j.v[k][c]);
                    }
                    if !known(k) {
                        hi = [f32::MAX; 3];
                    }
                }
                for c in 0..3 {
                    diff = diff.max(far(s.v[i][c], hi[c]));
                    // A clipped value is only known to be at least this bright.
                    if usable(i) {
                        diff = diff.max(far(lo[c], s.v[i][c]));
                    }
                }
                limit = limit.max(NOISE * normal[bin(j.v[i])]);
            } else if around.clone().all(|k| !known(k)) {
                // Clipped so far: all that is known is that it must be bright here too.
                let need = CLIPPED * exposure / self.clipped_at[i];
                diff = (need / s.level[i].max(1e-3)).log2();
                limit *= 2.0;
            }
            limit /= strength;
            *m = smooth(limit, limit * CERTAIN, diff);
        });

        // Drop single specks, then cover the soft rim of what remains.
        let mut m = box_mean(&mask, 2);
        m.data
            .iter_mut()
            .for_each(|v| *v = 1.0 - smooth(0.25, 0.5, *v));
        let mut m = min_filter(&m, RIM);
        m.data.iter_mut().for_each(|v| *v = 1.0 - *v);
        let m = gaussian_blur(&m, RIM as f32 * 0.5);

        for i in 0..w * h {
            if self.scene.level[i] >= CLIPPED && !s.v[i][0].is_nan() {
                if s.level[i] >= CLIPPED {
                    self.clipped_at[i] = self.clipped_at[i].min(exposure);
                } else if m.data[i] < 0.3 {
                    self.scene.v[i] = s.v[i];
                    self.scene.level[i] = s.level[i];
                }
            }
        }
        let share = m.data.iter().filter(|&&v| v > 0.5).count() as f32 / m.data.len() as f32;
        let full = if self.q == 1 {
            m
        } else {
            upsample(&m, self.q, self.size.0, self.size.1)
        };
        (full, share)
    }
}
