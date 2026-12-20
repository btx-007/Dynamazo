//! Shift and rotation between two photos of the same scene with different brightness.
//!
//! Both photos are turned into above / below maps at the same brightness *rank*, which does not depend on the
//! exposure. The maps are compared from coarse to fine; pixels close to the threshold are ignored.

use azo_core::color::luma709;
use azo_core::image::{GrayF32, ImageF32};
use rayon::prelude::*;

/// Largest rotation that is searched, in degrees.
pub const MAX_ANGLE: f32 = 3.0;
/// Share of disagreeing pixels above which a match is not trusted (chance = 0.5) *(tune)*.
const MAX_ERROR: f32 = 0.2;

/// Where a pixel of the reference photo lies in the other photo: rotation about the centre, then shift.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transform {
    pub dx: f32,
    pub dy: f32,
    /// Radians.
    pub angle: f32,
}

impl Transform {
    /// Reference position → position in the other photo; `(cx, cy)` is the picture centre.
    #[inline]
    pub fn map(&self, x: f32, y: f32, cx: f32, cy: f32) -> (f32, f32) {
        let (s, c) = self.angle.sin_cos();
        let (x, y) = (x - cx, y - cy);
        (c * x - s * y + cx + self.dx, s * x + c * y + cy + self.dy)
    }
}

pub struct Alignment {
    pub transform: Transform,
    /// Share of disagreeing pixels, 0..1.
    pub error: f32,
    /// False when nothing trustworthy was found (the transform is then zero).
    pub found: bool,
}

pub fn gray(img: &ImageF32) -> GrayF32 {
    GrayF32 {
        w: img.w,
        h: img.h,
        data: img.data.par_iter().map(|&p| luma709(p)).collect(),
    }
}

fn half(g: &GrayF32) -> GrayF32 {
    let (w, h) = (g.w as usize / 2, g.h as usize / 2);
    let mut out = GrayF32::new(w as u32, h as u32);
    let sw = g.w as usize;
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let i = 2 * y * sw + 2 * x;
            *v = 0.25 * (g.data[i] + g.data[i + 1] + g.data[i + sw] + g.data[i + sw + 1]);
        }
    });
    out
}

/// The picture at full size, half, quarter … down to about 200 pixels.
pub fn pyramid(g: GrayF32) -> Vec<GrayF32> {
    let mut v = vec![g];
    while v[v.len() - 1].w.max(v[v.len() - 1].h) > 300 {
        v.push(half(&v[v.len() - 1]));
    }
    v
}

/// 1 above, -1 below, 0 too close to tell; split at brightness rank `rank`.
fn split(g: &GrayF32, rank: f32) -> Vec<i8> {
    let step = (g.data.len() / 100_000).max(1);
    let mut s: Vec<f32> = g.data.iter().step_by(step).copied().collect();
    s.sort_unstable_by(f32::total_cmp);
    let t = s[((s.len() - 1) as f32 * rank) as usize].max(1e-6);
    let (lo, hi) = (t * 0.92, t * 1.087);
    g.data
        .par_iter()
        .map(|&v| (v > hi) as i8 - (v < lo) as i8)
        .collect()
}

/// Share of disagreeing pixels, looking at every `step`-th row.
fn mismatch(a: &[i8], b: &[i8], w: usize, h: usize, t: &Transform, step: usize) -> f32 {
    let (cx, cy) = (w as f32 / 2.0 - 0.5, h as f32 / 2.0 - 0.5);
    let (s, c) = t.angle.sin_cos();
    let (bad, all) = (0..h)
        .into_par_iter()
        .step_by(step)
        .map(|y| {
            let (sx, sy) = t.map(0.0, y as f32, cx, cy);
            let (mut bad, mut all) = (0u64, 0u64);
            for x in 0..w {
                let px = (sx + c * x as f32 + 0.5).floor();
                let py = (sy + s * x as f32 + 0.5).floor();
                if px >= 0.0 && py >= 0.0 && (px as usize) < w && (py as usize) < h {
                    let m = a[y * w + x] * b[py as usize * w + px as usize];
                    bad += (m < 0) as u64;
                    all += (m != 0) as u64;
                }
            }
            (bad, all)
        })
        .reduce(|| (0, 0), |p, q| (p.0 + q.0, p.1 + q.1));
    if all < (w * h / step) as u64 / 20 {
        1.0
    } else {
        bad as f32 / all as f32
    }
}

struct Matcher<'a> {
    a: &'a [GrayF32],
    maps: Vec<(Vec<i8>, Vec<i8>)>,
}

impl Matcher<'_> {
    fn cost(&self, l: usize, t: &Transform) -> f32 {
        let (w, h) = (self.a[l].w as usize, self.a[l].h as usize);
        let m = &self.maps[l];
        mismatch(&m.0, &m.1, w, h, t, (h / 1000).max(1))
    }

    /// Best transform, starting from the given angles (radians) at the coarsest size.
    fn search(&self, angles: &[f32]) -> (f32, Transform) {
        let top = self.a.len() - 1;
        let reach = (self.a[top].w.max(self.a[top].h) as f32 * 0.06).round() as i32;
        let mut best = (f32::MAX, Transform::default());
        for &angle in angles {
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let t = Transform {
                        dx: dx as f32,
                        dy: dy as f32,
                        angle,
                    };
                    // A tiny preference for "no movement" settles ties in featureless pictures.
                    let e = self.cost(top, &t) + 1e-5 * ((dx * dx + dy * dy) as f32 + angle.abs());
                    if e < best.0 {
                        best = (e, t);
                    }
                }
            }
        }
        let mut t = best.1;
        let (turns, mut turn) = if angles.len() > 1 {
            (&[-1.0f32, 0.0, 1.0][..], 0.25f32.to_radians())
        } else {
            (&[0.0f32][..], 0.0)
        };
        for l in (0..=top).rev() {
            if l < top {
                t.dx *= 2.0;
                t.dy *= 2.0;
            }
            let mut e = self.cost(l, &t);
            for _ in 0..6 {
                let mut next = (e, t);
                for &r in turns {
                    for (dx, dy) in (0..9).map(|i| (i % 3 - 1, i / 3 - 1)) {
                        let c = Transform {
                            dx: t.dx + dx as f32,
                            dy: t.dy + dy as f32,
                            angle: t.angle + r * turn,
                        };
                        let e = self.cost(l, &c);
                        if e < next.0 {
                            next = (e, c);
                        }
                    }
                }
                if next.0 >= e {
                    break;
                }
                (e, t) = next;
            }
            turn *= 0.5;
        }
        (self.cost(0, &t), t)
    }
}

/// Finds how `b` lies relative to `a`. `open` is the share of pixels that are unclipped in both photos.
pub fn align(a: &[GrayF32], b: &[GrayF32], open: f32) -> Alignment {
    let none = |error| Alignment {
        transform: Transform::default(),
        error,
        found: false,
    };
    let rank = (0.8 * open).min(0.5);
    if rank < 0.05 {
        return none(1.0);
    }
    let maps = a
        .iter()
        .zip(b)
        .map(|(a, b)| (split(a, rank), split(b, rank)))
        .collect();
    let m = Matcher { a, maps };
    let mut best = m.search(&[0.0]);
    let n = (MAX_ANGLE / 0.5) as i32;
    let angles: Vec<f32> = (-n..=n).map(|i| (i as f32 * 0.5).to_radians()).collect();
    let turned = m.search(&angles);
    // Turning means resampling, so it has to be clearly better.
    if turned.0 < best.0 * 0.97 {
        best = turned;
    }
    if best.0 > MAX_ERROR {
        return none(best.0);
    }
    let still = m.cost(0, &Transform::default());
    Alignment {
        transform: if still <= best.0 {
            Transform::default()
        } else {
            best.1
        },
        error: best.0.min(still),
        found: true,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use azo_core::noise::{fbm, uniform};

    /// A scene without end: soft structure plus hard-edged blocks, about 6 EV of range.
    pub fn scene(x: f32, y: f32) -> [f32; 3] {
        let n = fbm(x / 90.0, y / 90.0, 5, 7);
        let b = uniform((x / 70.0).floor() as i32, (y / 55.0).floor() as i32, 3);
        let v = 0.18 * ((n - 0.5) * 6.0 + (b - 0.5) * 4.0).exp2();
        [v * 1.1, v, v * 0.8]
    }

    #[test]
    fn finds_shift_and_rotation_across_two_ev() {
        let (w, h) = (900usize, 640usize);
        let (cx, cy) = (w as f32 / 2.0 - 0.5, h as f32 / 2.0 - 0.5);
        for (dx, dy, deg) in [(13.0, -7.0, 0.0), (-21.0, 16.0, 1.2f32), (0.0, 0.0, 0.0)] {
            let want = Transform {
                dx,
                dy,
                angle: deg.to_radians(),
            };
            let mk = |gain: f32, t: Transform| {
                let (s, c) = t.angle.sin_cos();
                // `scene` in reference coordinates: undo the transform.
                let data = (0..w * h)
                    .map(|i| {
                        let (x, y) = ((i % w) as f32 - cx - t.dx, (i / w) as f32 - cy - t.dy);
                        let p = scene(c * x + s * y + cx, -s * x + c * y + cy);
                        (luma709(p) * gain).min(1.0)
                    })
                    .collect();
                GrayF32 {
                    w: w as u32,
                    h: h as u32,
                    data,
                }
            };
            let (a, b) = (mk(1.0, Transform::default()), mk(4.0, want));
            let open = b.data.iter().filter(|&&v| v < 1.0).count() as f32 / b.data.len() as f32;
            let r = align(&pyramid(a), &pyramid(b), open);
            assert!(r.found);
            let t = r.transform;
            assert!((t.dx - dx).abs() <= 1.0, "{want:?} {t:?}");
            assert!((t.dy - dy).abs() <= 1.0, "{want:?} {t:?}");
            assert!((t.angle.to_degrees() - deg).abs() < 0.08, "{want:?} {t:?}");
        }
    }

    #[test]
    fn unrelated_pictures_are_refused() {
        let mk = |off: f32| GrayF32 {
            w: 600,
            h: 400,
            data: (0..240_000)
                .map(|i| luma709(scene((i % 600) as f32 + off, (i / 600) as f32 + off)))
                .collect(),
        };
        let r = align(&pyramid(mk(0.0)), &pyramid(mk(5000.0)), 1.0);
        assert!(!r.found, "{}", r.error);
        assert_eq!(r.transform, Transform::default());
    }
}
