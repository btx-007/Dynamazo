//! Tone compression: the scene is split into a smooth base and fine detail; only the base is compressed.

use alloc::vec::Vec;
use azo_core::blur::{guided_filter, radius_px};
use azo_core::color::luma709;
use azo_core::image::{GrayF32, ImageF32};
use azo_core::math::{clamp01, expf, powf};
use azo_core::par;

/// Tone Compression slider.
pub const COMPRESSION_RANGE: (f32, f32) = (-100.0, 100.0);
/// Smallest light value that is told apart from black.
const FLOOR: f32 = 1.0 / 4096.0;
/// Size of the base layer's neighbourhood, % of the short side *(tune)*.
const RADIUS: f32 = 4.0;
/// Edges stronger than about the square root of this many EV stay in the base *(tune)*.
const EDGE: f32 = 0.15;
/// Brightness range of the base that fits a picture, in EV *(tune)*.
const TARGET: f32 = 7.5;
/// Colourfulness follows brightness changes with this strength *(tune)*.
const COLOR: f32 = 0.9;

fn log2(v: f32) -> f32 {
    libm::log2f(v)
}
fn exp2(v: f32) -> f32 {
    expf(v * core::f32::consts::LN_2)
}

/// Values measured once on the whole picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneStats {
    /// Average brightness (log mean).
    pub key: f32,
    /// Darkest and brightest base tones in EV around `key`.
    pub low: f32,
    pub high: f32,
}

fn percentile(sorted: &[f32], p: f32) -> f32 {
    sorted[((sorted.len() - 1) as f32 * p) as usize]
}

/// Scene light → linear picture values 0..1. `compression` is the slider value.
pub fn compress(scene: &ImageF32, compression: f32) -> (ImageF32, SceneStats) {
    let mut x = GrayF32::new(scene.w, scene.h);
    par::for_each_chunk_mut(&mut x.data, |start, chunk| {
        for (v, p) in chunk.iter_mut().zip(&scene.data[start..]) {
            *v = log2(luma709(*p).max(0.0) + FLOOR);
        }
    });
    let step = (scene.data.len() / 200_000).max(1);
    let sorted = |g: &GrayF32| {
        let mut s: Vec<f32> = g.data.iter().step_by(step).copied().collect();
        s.sort_unstable_by(f32::total_cmp);
        s
    };
    let s = sorted(&x);
    let cut = s.len() / 100;
    let mid = &s[cut..s.len() - cut];
    let key = mid.iter().sum::<f32>() / mid.len() as f32;

    let r = radius_px(RADIUS, scene.w, scene.h).max(1.0) as usize;
    let base = guided_filter(&x, &x, r, EDGE);
    let b = sorted(&base);
    let stats = SceneStats {
        key: exp2(key),
        low: percentile(&b, 0.005) - key,
        high: percentile(&b, 0.995) - key,
    };
    let fit = (TARGET / (stats.high - stats.low).max(1e-3)).min(1.0);
    let slider = compression.clamp(COMPRESSION_RANGE.0, COMPRESSION_RANGE.1);
    let c = powf(fit, 1.0 + slider / 100.0);
    // Highlights roll off towards white, which the brightest base tone reaches.
    let white = 0.18 * exp2(c * stats.high.max(2.5));

    let mut out = ImageF32::new(scene.w, scene.h);
    par::for_each_chunk_mut(&mut out.data, |start, chunk| {
        for (j, p) in chunk.iter_mut().enumerate() {
            let i = start + j;
            let ev = c * (base.data[i] - key) + (x.data[i] - base.data[i]);
            let t = 0.18 * exp2(ev);
            *p = recolor(scene.data[i], shoulder(t, white));
        }
    });
    (out, stats)
}

/// Rolls off highlights: middle grey stays, `white` becomes 1.
fn shoulder(t: f32, white: f32) -> f32 {
    let f = |t: f32| t * (1.0 + t / (white * white)) / (1.0 + t);
    // Lift so that 0.18 stays 0.18, fading out towards white.
    let y = f(t);
    let lift = 0.18 / f(0.18);
    clamp01(y * (lift + (1.0 - lift) * clamp01(y)))
}

/// The colour of `src` at brightness `y`, brought into range by fading towards grey.
fn recolor(src: [f32; 3], y: f32) -> [f32; 3] {
    let l = luma709(src).max(0.0);
    let gain = y / (l + FLOOR) * COLOR;
    let d = src.map(|v| (v - l) * gain);
    let mut k = 1.0f32;
    for v in d {
        if y + v > 1.0 {
            k = k.min((1.0 - y) / v);
        } else if y + v < 0.0 {
            k = k.min(y / -v);
        }
    }
    d.map(|v| clamp01(y + v * k))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grey steps over `ev` EV from left to right.
    fn steps(ev: f32) -> ImageF32 {
        let mut img = ImageF32::new(480, 64);
        for (i, p) in img.data.iter_mut().enumerate() {
            let s = (i % 480 / 40) as f32 / 11.0;
            *p = [exp2((s - 0.5) * ev); 3];
        }
        img
    }

    #[test]
    fn wide_range_fits_and_keeps_its_order() {
        for tc in [-100.0, 0.0, 100.0] {
            let (out, st) = compress(&steps(14.0), tc);
            assert!(st.high - st.low > 12.0);
            let row: Vec<f32> = (0..12)
                .map(|i| out.data[32 * 480 + i * 40 + 20][1])
                .collect();
            assert!(row.windows(2).all(|w| w[1] >= w[0]), "{tc}: {row:?}");
            assert!(row[11] > 0.9 && row[0] < 0.1, "{tc}: {row:?}");
        }
    }

    #[test]
    fn more_compression_lifts_shadows() {
        let dark = |tc| compress(&steps(14.0), tc).0.data[32 * 480 + 60][1];
        assert!(dark(100.0) > dark(0.0) && dark(0.0) > dark(-100.0));
    }

    #[test]
    fn middle_grey_and_white_stay_and_order_is_kept() {
        assert!((shoulder(0.18, 4.0) - 0.18).abs() < 0.005);
        assert!(shoulder(4.0, 4.0) > 0.99);
        let mut last = 0.0;
        for i in 0..500 {
            let v = shoulder(i as f32 * 0.01, 4.0);
            assert!(v >= last);
            last = v;
        }
    }

    #[test]
    fn colours_stay_in_range_and_neutral_stays_neutral() {
        for (src, y) in [
            ([3.0, 0.1, -0.2], 0.9),
            ([0.0, 0.0, 5.0], 0.5),
            ([0.0; 3], 0.3),
        ] {
            assert!(recolor(src, y).iter().all(|v| (0.0..=1.0).contains(v)));
        }
        let g = recolor([2.0; 3], 0.4);
        assert!((g[0] - g[2]).abs() < 1e-6 && (g[0] - 0.4).abs() < 1e-3);
    }

    #[test]
    fn every_pixel_is_finite() {
        let mut img = steps(14.0);
        img.data[0] = [0.0; 3];
        img.data[1] = [-0.1, 0.0, 1000.0];
        let (out, _) = compress(&img, 100.0);
        assert!(out.data.iter().flatten().all(|v| v.is_finite()));
    }
}
