//! Fine alignment below one pixel, including tilt (8 parameters).
//!
//! Starting from the coarse shift and rotation, the mapping is improved step by step so that the logarithmic
//! brightness of both photos agrees (Gauss-Newton, inverse compositional). A common brightness offset is fitted
//! along. Clipped and very dark pixels are ignored and moving things lose their influence.

use crate::warp::{mul, Transform};
use crate::Frame;
use azo_core::color::luma709;
use azo_core::image::GrayF32;
use rayon::prelude::*;

/// Finest size used, long side in pixels *(tune)*. Millions of pixels vote, so half size is precise enough.
const FINEST: u32 = 2600;
/// Light added before taking the logarithm; keeps noise in deep shadows from counting *(tune)*.
const FLOOR: f32 = 0.004;
/// The result may not move the corners further than this share of the picture width from the start.
const MAX_CHANGE: f64 = 0.02;
/// Rough and fine result this close together confirm each other, in full-size pixels.
const AGREES: f64 = 0.5;
const N: usize = 9;

/// One size of a photo: log brightness and which pixels may be used.
pub struct Layer {
    w: usize,
    h: usize,
    v: Vec<f32>,
    ok: Vec<bool>,
}

/// The photo at decreasing sizes, starting with the finest one used. `exposure` is relative to the reference.
pub struct Layers {
    /// How many times the first layer has been halved.
    skip: u32,
    layers: Vec<Layer>,
}

impl Layers {
    pub fn new(pyramid: &[GrayF32], f: &Frame, exposure: f64) -> Self {
        let gain = 1.0 / exposure as f32;
        let mut ok: Vec<bool> = f
            .level
            .iter()
            .zip(&f.image.data)
            .map(|(&l, p)| (2..235).contains(&l) && luma709(*p) > 0.0)
            .collect();
        let mut layers = Vec::new();
        let mut skip = 0;
        for (i, g) in pyramid.iter().enumerate() {
            let (w, h) = (g.w as usize, g.h as usize);
            if i > 0 {
                let pw = pyramid[i - 1].w as usize;
                ok = (0..w * h)
                    .into_par_iter()
                    .map(|k| {
                        let j = k / w * 2 * pw + k % w * 2;
                        ok[j] && ok[j + 1] && ok[j + pw] && ok[j + pw + 1]
                    })
                    .collect();
            }
            if g.w.max(g.h) > FINEST {
                skip += 1;
                continue;
            }
            layers.push(Layer {
                w,
                h,
                v: g.data
                    .par_iter()
                    .map(|&y| (y.max(0.0) * gain + FLOOR).log2())
                    .collect(),
                ok: ok.clone(),
            });
            if layers.len() == 4 {
                break;
            }
        }
        Self { skip, layers }
    }
}

impl Layer {
    /// Bilinear value; `None` outside or next to an unusable pixel.
    #[inline]
    fn at(&self, x: f64, y: f64) -> Option<f32> {
        if x < 0.0 || y < 0.0 || x >= self.w as f64 - 1.0 || y >= self.h as f64 - 1.0 {
            return None;
        }
        let i = y as usize * self.w + x as usize;
        let j = i + self.w;
        if !(self.ok[i] && self.ok[i + 1] && self.ok[j] && self.ok[j + 1]) {
            return None;
        }
        let (tx, ty) = (x.fract() as f32, y.fract() as f32);
        let a = self.v[i] + (self.v[i + 1] - self.v[i]) * tx;
        let b = self.v[j] + (self.v[j + 1] - self.v[j]) * tx;
        Some(a + (b - a) * ty)
    }
}

/// Differences `b(t(x)) - a(x)` on a coarse grid.
fn differences(a: &Layer, b: &Layer, t: &Transform) -> Vec<f32> {
    let step = ((a.w * a.h / 100_000) as f64).sqrt().max(1.0) as usize;
    let (cx, cy) = crate::warp::centre(a.w, a.h);
    (0..a.h)
        .into_par_iter()
        .step_by(step)
        .flat_map_iter(|y| {
            (0..a.w).step_by(step).filter_map(move |x| {
                let i = y * a.w + x;
                let (sx, sy) = t.map_centred(x as f64 - cx, y as f64 - cy);
                let v = b.at(sx + cx, sy + cy)?;
                a.ok[i].then(|| v - a.v[i])
            })
        })
        .collect()
}

fn median(v: &mut [f32]) -> f32 {
    let mid = v.len() / 2;
    *v.select_nth_unstable_by(mid, f32::total_cmp).1
}

/// Offset and spread of the differences; `None` when too few pixels can be compared.
fn spread(a: &Layer, b: &Layer, t: &Transform) -> Option<(f32, f32)> {
    let mut d = differences(a, b, t);
    if d.len() < 2000.min(a.w * a.h / 20) {
        return None;
    }
    let m = median(&mut d);
    d.iter_mut().for_each(|v| *v = (*v - m).abs());
    Some((m, 1.48 * median(&mut d)))
}

/// Solves a symmetric system by elimination with pivoting.
pub fn solve<const M: usize>(mut a: [[f64; M]; M], mut b: [f64; M]) -> Option<[f64; M]> {
    for c in 0..M {
        let p = (c..M).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for r in c + 1..M {
            let f = a[r][c] / a[c][c];
            let pivot = a[c];
            for (v, p) in a[r].iter_mut().zip(pivot).skip(c) {
                *v -= f * p;
            }
            b[r] -= f * b[c];
        }
    }
    let mut x = [0.0; M];
    for r in (0..M).rev() {
        let s: f64 = (r + 1..M).map(|k| a[r][k] * x[k]).sum();
        x[r] = (b[r] - s) / a[r][r];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// One improvement step at one size.
fn step(a: &Layer, b: &Layer, t: &Transform) -> Option<Transform> {
    let (offset, sigma) = spread(a, b, t)?;
    let cut = (4.7 * sigma).max(0.02);
    let (cx, cy) = crate::warp::centre(a.w, a.h);
    let s = t.scale;
    let (m, r) = (1..a.h - 1)
        .into_par_iter()
        .fold(
            || ([[0f64; N]; N], [0f64; N]),
            |mut acc, y| {
                for x in 1..a.w - 1 {
                    let i = y * a.w + x;
                    if !(a.ok[i] && a.ok[i - 1] && a.ok[i + 1] && a.ok[i - a.w] && a.ok[i + a.w]) {
                        continue;
                    }
                    let (px, py) = (x as f64 - cx, y as f64 - cy);
                    let (sx, sy) = t.map_centred(px, py);
                    let Some(v) = b.at(sx + cx, sy + cy) else {
                        continue;
                    };
                    let e = v - a.v[i] - offset;
                    let q = e / cut;
                    if q.abs() >= 1.0 {
                        continue;
                    }
                    let gx = 0.5 * (a.v[i + 1] - a.v[i - 1]) as f64 * s;
                    let gy = 0.5 * (a.v[i + a.w] - a.v[i - a.w]) as f64 * s;
                    let w = ((1.0 - q * q) * (1.0 - q * q)) as f64;
                    let (u, v) = (px / s, py / s);
                    let g = gx * u + gy * v;
                    let j = [gx * u, gx * v, gx, gy * u, gy * v, gy, -g * u, -g * v, 1.0];
                    for r in 0..N {
                        let wj = w * j[r];
                        for c in r..N {
                            acc.0[r][c] += wj * j[c];
                        }
                        acc.1[r] += wj * e as f64;
                    }
                }
                acc
            },
        )
        .reduce(
            || ([[0f64; N]; N], [0f64; N]),
            |mut p, q| {
                for r in 0..N {
                    for c in 0..N {
                        p.0[r][c] += q.0[r][c];
                    }
                    p.1[r] += q.1[r];
                }
                p
            },
        );
    let mut full = m;
    for r in 0..N {
        for c in 0..r {
            full[r][c] = m[c][r];
        }
        // Keeps directions without any structure where they are.
        full[r][r] += 1e-6 * (m[r][r] + 1.0);
    }
    let d = solve(full, r)?;
    let inv = invert(&[
        [1.0 + d[0], d[1], d[2]],
        [d[3], 1.0 + d[4], d[5]],
        [d[6], d[7], 1.0],
    ])?;
    let mut h = mul(&t.m, &inv);
    let k = h[2][2];
    h.iter_mut().flatten().for_each(|v| *v /= k);
    Some(Transform { m: h, scale: s })
}

fn invert(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let cols: Vec<[f64; 3]> = (0..3)
        .map(|c| solve(*m, std::array::from_fn(|r| f64::from(r == c))))
        .collect::<Option<_>>()?;
    Some(std::array::from_fn(|r| std::array::from_fn(|c| cols[c][r])))
}

/// Improves `start` (full-size pixels, picture `w` × `h`). Returns `false`, and `start` unchanged, when the fine step
/// finds nothing usable. When it lands within [`AGREES`] of `start` without being better, `start` was right already.
pub fn refine(a: &Layers, b: &Layers, start: Transform, w: usize, h: usize) -> (Transform, bool) {
    let at_size = |t: &Transform, halvings: u32| Transform {
        m: t.m,
        scale: start.scale / 2f64.powi(halvings as i32),
    };
    let mut t = start;
    for (i, (la, lb)) in a.layers.iter().zip(&b.layers).enumerate().rev() {
        let mut cur = at_size(&t, a.skip + i as u32);
        for _ in 0..10 {
            let Some(next) = step(la, lb, &cur) else {
                break;
            };
            let moved = next.distance(&cur, la.w, la.h);
            if !moved.is_finite() || moved > la.w as f64 * MAX_CHANGE {
                break;
            }
            cur = next;
            if moved < 0.02 {
                break;
            }
        }
        t.m = cur.m;
    }
    let (Some(la), Some(lb)) = (a.layers.first(), b.layers.first()) else {
        return (start, false);
    };
    let quality = |t: &Transform| spread(la, lb, &at_size(t, a.skip)).map_or(f32::MAX, |s| s.1);
    let moved = t.distance(&start, w, h);
    let (before, after) = (quality(&start), quality(&t));
    if moved <= w as f64 * MAX_CHANGE && after <= before {
        (t, true)
    } else {
        (start, moved <= AGREES && before < f32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::{gray, pyramid, tests::scene, Rigid};
    use azo_core::image::ImageF32;

    /// Photographs the test scene so that `t` maps reference positions to this photo.
    fn shoot(w: usize, h: usize, t: &Transform, gain: f32) -> Frame {
        let inv = Transform {
            m: invert(&t.m).unwrap(),
            scale: t.scale,
        };
        let data: Vec<[f32; 3]> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                // Average over the pixel's area, like a sensor.
                let mut s = [0f32; 3];
                for k in 0..9 {
                    let x = (i % w) as f64 + (k % 3) as f64 / 3.0 - 1.0 / 3.0;
                    let y = (i / w) as f64 + (k / 3) as f64 / 3.0 - 1.0 / 3.0;
                    let (u, v) = inv.map(x, y, w, h);
                    let p = scene(u as f32, v as f32);
                    (0..3).for_each(|c| s[c] += p[c] / 9.0);
                }
                s.map(|v| (v * gain).min(1.0))
            })
            .collect();
        let level = data.iter().map(|p| (p[0] * 255.0) as u8).collect();
        Frame {
            image: ImageF32 {
                w: w as u32,
                h: h as u32,
                data,
            },
            level,
            raw: true,
        }
    }

    #[test]
    fn shift_rotation_and_tilt_are_found_within_a_third_of_a_pixel() {
        let (w, h) = (1000, 700);
        let rigid = |dx, dy, deg: f32| {
            let r = Rigid {
                dx,
                dy,
                angle: deg.to_radians(),
            };
            Transform::from_rigid(&r, 500.0)
        };
        let reference = shoot(w, h, &rigid(0.0, 0.0, 0.0), 1.0);
        let ra = pyramid(gray(&reference.image));
        for (gain, tilt) in [(0.25, [0.0, 0.0]), (4.0, [0.004, -0.003])] {
            let mut want = rigid(6.4, -3.7, 0.35);
            want.m[2][0] = tilt[0];
            want.m[2][1] = tilt[1];
            let f = shoot(w, h, &want, gain);
            let la = Layers::new(&ra, &reference, 1.0);
            let lb = Layers::new(&pyramid(gray(&f.image)), &f, gain as f64);
            // The coarse step is right to about a pixel and knows no tilt.
            let start = rigid(6.0, -4.0, 0.3);
            let (got, _) = refine(&la, &lb, start, w, h);
            let err = got.distance(&want, w, h);
            assert!(
                err < 0.3,
                "gain {gain}: off by {err} px, start {}",
                start.distance(&want, w, h)
            );
        }
    }

    #[test]
    fn photos_from_a_tripod_count_as_aligned() {
        let (w, h) = (1000, 700);
        let still = Transform::from_rigid(
            &Rigid {
                dx: 0.0,
                dy: 0.0,
                angle: 0.0,
            },
            500.0,
        );
        let a = shoot(w, h, &still, 1.0);
        for gain in [0.25, 4.0] {
            let b = shoot(w, h, &still, gain);
            let la = Layers::new(&pyramid(gray(&a.image)), &a, 1.0);
            let lb = Layers::new(&pyramid(gray(&b.image)), &b, gain as f64);
            let (got, fine) = refine(&la, &lb, still, w, h);
            assert!(fine, "gain {gain}");
            assert!(got.distance(&still, w, h) < 0.3);
        }
    }

    #[test]
    fn solver_is_exact() {
        let a = [[4.0, 1.0, 0.5], [1.0, 3.0, -1.0], [0.5, -1.0, 5.0]];
        let x = solve(a, [1.0, 2.0, 3.0]).unwrap();
        for (row, b) in a.iter().zip([1.0, 2.0, 3.0]) {
            let v: f64 = row.iter().zip(x).map(|(p, q)| p * q).sum();
            assert!((v - b).abs() < 1e-12);
        }
        assert!(solve([[1.0, 1.0], [1.0, 1.0]], [1.0, 2.0]).is_none());
    }
}
