//! The tone curve of a camera's JPEGs, measured from the series itself.
//!
//! A JPEG's values are not proportional to light. The same spot seen at several known exposures tells how value
//! and light belong together (after Debevec and Malik, 1997). One curve serves all three colours. It is described
//! as a smooth deviation from the sRGB curve, so it falls back to sRGB where the photos say nothing.

use azo_core::color::{linear_to_srgb, srgb_to_linear};
use azo_core::image::ImageF32;
use rayon::prelude::*;

/// Points of the curve, evenly spread over the encoded values 0..1.
const K: usize = 64;
/// Stiffness of the deviation from sRGB, relative to the number of samples *(tune)*.
const SMOOTH: f64 = 0.05;
/// Encoded values that are used for measuring.
const USED: (f32, f32) = (0.03, 0.97);
/// Exposure range below which measuring makes no sense, in EV.
pub const MIN_RANGE: f64 = 1.0;

/// One spot and colour in every photo: encoded value 0..1, or NaN where it was not seen.
pub type Spot = Vec<f32>;

#[derive(Clone, Debug)]
pub struct Curve {
    /// log2 of light at each point; 0 at white.
    g: [f64; K],
}

fn srgb_log2(i: usize) -> f64 {
    // The darkest points would run to minus infinity.
    (srgb_to_linear(i as f32 / (K - 1) as f32).max(2e-4) as f64).log2()
}

/// Position on the curve: lower point and distance to it.
fn locate(z: f32) -> (usize, f64) {
    let p = z.clamp(0.0, 1.0) as f64 * (K - 1) as f64;
    let i = (p as usize).min(K - 2);
    (i, p - i as f64)
}

impl Curve {
    /// Measures the curve. `ev` are the exposures of the photos.
    pub fn measure(spots: &[Spot], ev: &[f64]) -> Option<Self> {
        let range = ev.iter().copied().fold(f64::MIN, f64::max)
            - ev.iter().copied().fold(f64::MAX, f64::min);
        if range < MIN_RANGE {
            return None;
        }
        let mut keep: Vec<&Spot> = spots.iter().collect();
        let mut curve = Self::fit(&keep, ev)?;
        // Spots where something moved disagree with the curve; drop them and measure again.
        for _ in 0..2 {
            let mut e: Vec<f64> = keep.iter().map(|s| curve.error(s, ev)).collect();
            let all = e.clone();
            e.sort_unstable_by(f64::total_cmp);
            let limit = (3.0 * e[e.len() / 2]).max(0.03);
            let mut it = all.iter();
            keep.retain(|_| *it.next().unwrap_or(&0.0) <= limit);
            curve = Self::fit(&keep, ev)?;
        }
        Some(curve)
    }

    fn used(spot: &Spot) -> impl Iterator<Item = (usize, f32)> + '_ {
        spot.iter()
            .copied()
            .enumerate()
            .filter(|(_, z)| (USED.0..=USED.1).contains(z))
    }

    /// Mean disagreement of a spot's photos in EV.
    fn error(&self, spot: &Spot, ev: &[f64]) -> f64 {
        let e: Vec<f64> = Self::used(spot)
            .map(|(j, z)| self.log2(z) - ev[j])
            .collect();
        if e.len() < 2 {
            return 0.0;
        }
        let m = e.iter().sum::<f64>() / e.len() as f64;
        e.iter().map(|v| (v - m).abs()).sum::<f64>() / e.len() as f64
    }

    fn fit(spots: &[&Spot], ev: &[f64]) -> Option<Self> {
        let base: [f64; K] = std::array::from_fn(srgb_log2);
        let base_at = |(i, t): (usize, f64)| base[i] + (base[i + 1] - base[i]) * t;
        let mut a = vec![[0f64; K]; K];
        let mut b = [0f64; K];
        let mut n = 0.0;
        for s in spots {
            // The unknown light of the spot is eliminated by subtracting the spot's mean.
            let seen: Vec<((usize, f64), f64)> = Self::used(s)
                .map(|(j, z)| (locate(z), ev[j]))
                .map(|(p, e)| (p, e - base_at(p)))
                .collect();
            if seen.len() < 2 {
                continue;
            }
            let c = seen.len() as f64;
            let mean_r = seen.iter().map(|s| s.1).sum::<f64>() / c;
            let mut mean = [0f64; K];
            for ((i, t), _) in &seen {
                mean[*i] += (1.0 - t) / c;
                mean[i + 1] += t / c;
            }
            let at: Vec<usize> = (0..K).filter(|&k| mean[k] != 0.0).collect();
            for ((i, t), r) in &seen {
                let row = |k: usize| {
                    let v = if k == *i {
                        1.0 - t
                    } else if k == i + 1 {
                        *t
                    } else {
                        0.0
                    };
                    v - mean[k]
                };
                for &p in &at {
                    let vp = row(p);
                    at.iter().for_each(|&q| a[p][q] += vp * row(q));
                    b[p] += vp * (r - mean_r);
                }
            }
            n += c;
        }
        if n < 200.0 {
            return None;
        }
        let k = SMOOTH * n;
        for i in 1..K - 1 {
            for (p, vp) in [(i - 1, 1.0), (i, -2.0), (i + 1, 1.0)] {
                for (q, vq) in [(i - 1, 1.0), (i, -2.0), (i + 1, 1.0)] {
                    a[p][q] += k * vp * vq;
                }
            }
        }
        // The overall level is free: white is white. A weak pull keeps unseen slopes at sRGB.
        a[K - 1][K - 1] += n;
        for (i, row) in a.iter_mut().enumerate() {
            row[i] += 1e-5 * n;
        }
        let x = crate::refine::solve::<K>(a.try_into().ok()?, b)?;
        let mut g: [f64; K] = std::array::from_fn(|i| base[i] + x[i]);
        // More light never gives a darker value.
        for i in (0..K - 1).rev() {
            g[i] = g[i].min(g[i + 1] - 1e-4);
        }
        Some(Self { g })
    }

    fn log2(&self, z: f32) -> f64 {
        let (i, t) = locate(z);
        self.g[i] + (self.g[i + 1] - self.g[i]) * t
    }

    /// Encoded value → light, 1 = white. Runs to 0 at black.
    pub fn light(&self, z: f32) -> f32 {
        let first = 1.0 / (K - 1) as f32;
        if z < first {
            return (z.max(0.0) / first) * self.g[1].exp2() as f32;
        }
        self.log2(z).exp2() as f32
    }

    /// Turns a picture decoded with the sRGB curve into real light.
    pub fn apply(&self, img: &mut ImageF32) {
        const N: usize = 4096;
        let lut: Vec<f32> = (0..=N).map(|i| self.light(i as f32 / N as f32)).collect();
        img.data.par_iter_mut().for_each(|p| {
            *p = p.map(|v| {
                let x = linear_to_srgb(v.clamp(0.0, 1.0)) * N as f32;
                let i = (x as usize).min(N - 1);
                lut[i] + (lut[i + 1] - lut[i]) * (x - i as f32)
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use azo_core::noise::uniform;

    /// A camera with a strong contrast curve.
    fn camera(light: f32) -> f32 {
        let z = linear_to_srgb(light.clamp(0.0, 1.0));
        let s = z * z * (3.0 - 2.0 * z);
        let v = 0.5 * z + 0.5 * s;
        (v * 255.0).round() / 255.0
    }

    #[test]
    fn a_strong_camera_curve_is_recovered() {
        let ev = [-1.4, -0.7, 0.0, 0.7, 1.4];
        let spots: Vec<Spot> = (0..4000)
            .map(|i| {
                let light = (uniform(i, 0, 1) * 9.0 - 8.5).exp2();
                // Every twentieth spot moved.
                let moved = i % 20 == 0;
                (0..5)
                    .map(|j| {
                        let k = if moved { uniform(i, j, 2) * 3.0 } else { 1.0 };
                        camera(light * k * (ev[j as usize] as f32).exp2())
                    })
                    .collect()
            })
            .collect();
        let c = Curve::measure(&spots, &ev).unwrap();
        // Proportional light over 6 EV, where sRGB alone is far off.
        let ratio = |f: &dyn Fn(f32) -> f32| {
            let v: Vec<f32> = (0..25)
                .map(|i| (i as f32 * 0.25 - 6.5).exp2())
                .map(|l| (f(camera(l)) / l).log2())
                .collect();
            let m = v.iter().sum::<f32>() / v.len() as f32;
            v.iter().map(|x| (x - m).abs()).fold(0.0, f32::max)
        };
        let (with, without) = (ratio(&|z| c.light(z)), ratio(&|z| srgb_to_linear(z)));
        assert!(with < 0.12, "{with} EV (sRGB: {without} EV)");
        assert!(without > 0.5);
        assert!((c.light(1.0) - 1.0).abs() < 0.02);
    }

    #[test]
    fn too_little_to_go_on() {
        assert!(Curve::measure(&[], &[-2.0, 0.0]).is_none());
        let spots = vec![vec![0.5, 0.6]; 1000];
        assert!(Curve::measure(&spots, &[0.0, 0.3]).is_none());
    }
}
