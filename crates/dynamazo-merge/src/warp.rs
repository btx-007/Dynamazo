//! Position mapping between photos and resampling.

use crate::align::Rigid;
use crate::Frame;
use azo_core::image::ImageF32;
use rayon::prelude::*;

/// Maps a position in the reference photo to the position in another photo: shift, rotation and tilt
/// (homography). The matrix works on coordinates centred in the picture and divided by `scale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub m: [[f64; 3]; 3],
    pub scale: f64,
}

pub fn mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

pub fn centre(w: usize, h: usize) -> (f64, f64) {
    (w as f64 / 2.0 - 0.5, h as f64 / 2.0 - 0.5)
}

impl Transform {
    pub fn identity() -> Self {
        Self::from_rigid(&Rigid::default(), 1.0)
    }

    /// `scale` should be about half the picture's width.
    pub fn from_rigid(r: &Rigid, scale: f64) -> Self {
        let (s, c) = (r.angle as f64).sin_cos();
        let (dx, dy) = (r.dx as f64 / scale, r.dy as f64 / scale);
        Self {
            m: [[c, -s, dx], [s, c, dy], [0.0, 0.0, 1.0]],
            scale,
        }
    }

    /// For centred coordinates (distance from the picture centre).
    #[inline]
    pub fn map_centred(&self, x: f64, y: f64) -> (f64, f64) {
        let m = &self.m;
        let (u, v) = (x / self.scale, y / self.scale);
        let d = self.scale / (m[2][0] * u + m[2][1] * v + m[2][2]);
        (
            (m[0][0] * u + m[0][1] * v + m[0][2]) * d,
            (m[1][0] * u + m[1][1] * v + m[1][2]) * d,
        )
    }

    /// For pixel positions in a `w` × `h` picture.
    pub fn map(&self, x: f64, y: f64, w: usize, h: usize) -> (f64, f64) {
        let (cx, cy) = centre(w, h);
        let (a, b) = self.map_centred(x - cx, y - cy);
        (a + cx, b + cy)
    }

    /// Positions of the four picture corners in the other photo.
    pub fn corners(&self, w: usize, h: usize) -> [(f64, f64); 4] {
        let (r, b) = (w as f64 - 1.0, h as f64 - 1.0);
        [(0.0, 0.0), (r, 0.0), (0.0, b), (r, b)].map(|(x, y)| self.map(x, y, w, h))
    }

    /// Largest distance between two mappings at the picture corners, in pixels.
    pub fn distance(&self, o: &Self, w: usize, h: usize) -> f64 {
        let (a, b) = (self.corners(w, h), o.corners(w, h));
        (0..4)
            .map(|i| (a[i].0 - b[i].0).hypot(a[i].1 - b[i].1))
            .fold(0.0, f64::max)
    }

    /// A mapping that is a shift by whole pixels for all practical purposes; resampling would only blur.
    pub fn snapped(&self, w: usize, h: usize) -> Self {
        let (dx, dy) = self.map_centred(0.0, 0.0);
        let r = Rigid {
            dx: dx.round() as f32,
            dy: dy.round() as f32,
            angle: 0.0,
        };
        let whole = Self::from_rigid(&r, self.scale);
        if self.distance(&whole, w, h) < 0.12 {
            whole
        } else {
            *self
        }
    }

    /// Shift of the picture centre in pixels and rotation in degrees, for messages.
    pub fn summary(&self) -> (f64, f64, f64) {
        let (dx, dy) = self.map_centred(0.0, 0.0);
        (dx, dy, self.m[1][0].atan2(self.m[0][0]).to_degrees())
    }
}

const STEPS: usize = 256;

/// Lanczos-3 weights for `STEPS` + 1 positions between two pixels.
fn kernel() -> Vec<[f32; 6]> {
    let sinc = |x: f64| {
        if x.abs() < 1e-9 {
            1.0
        } else {
            let p = x * std::f64::consts::PI;
            p.sin() / p
        }
    };
    (0..=STEPS)
        .map(|i| {
            let t = i as f64 / STEPS as f64;
            let k: [f64; 6] = std::array::from_fn(|j| {
                let x = j as f64 - 2.0 - t;
                if x.abs() < 3.0 {
                    sinc(x) * sinc(x / 3.0)
                } else {
                    0.0
                }
            });
            let sum: f64 = k.iter().sum();
            k.map(|v| (v / sum) as f32)
        })
        .collect()
}

struct Sampler<'a> {
    img: &'a ImageF32,
    kernel: Vec<[f32; 6]>,
}

impl Sampler<'_> {
    /// Colours `channels` at a fractional position, limited to the surrounding 4 × 4 pixels so that hard
    /// edges get no dark or bright rims.
    #[inline]
    fn get(&self, x: f64, y: f64, channels: std::ops::Range<usize>, out: &mut [f32; 3]) {
        let (w, h) = (self.img.w as isize, self.img.h as isize);
        let (fx, fy) = (x.floor(), y.floor());
        let (ix, iy) = (fx as isize, fy as isize);
        let px = ((x - fx) * STEPS as f64).round() as usize;
        let py = ((y - fy) * STEPS as f64).round() as usize;
        let (kx, ky) = (&self.kernel[px], &self.kernel[py]);
        let cols: [usize; 6] =
            std::array::from_fn(|i| (ix + i as isize - 2).clamp(0, w - 1) as usize);
        let mut sum = [0f32; 3];
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (j, wy) in ky.iter().enumerate() {
            let row = (iy + j as isize - 2).clamp(0, h - 1) as usize * w as usize;
            let mut line = [0f32; 3];
            for i in 0..6 {
                let p = &self.img.data[row + cols[i]];
                for c in channels.clone() {
                    line[c] += p[c] * kx[i];
                }
                if (1..5).contains(&j) && (1..5).contains(&i) {
                    for c in channels.clone() {
                        lo[c] = lo[c].min(p[c]);
                        hi[c] = hi[c].max(p[c]);
                    }
                }
            }
            for c in channels.clone() {
                sum[c] += line[c] * wy;
            }
        }
        for c in channels {
            out[c] = sum[c].clamp(lo[c], hi[c]);
        }
    }
}

/// Brings a photo into the position of the reference. `color_scale` enlarges the colours separately.
/// Pixels the photo does not cover become NaN.
pub fn warp(f: Frame, t: &Transform, color_scale: [f64; 3]) -> Frame {
    let (w, h) = (f.image.w as usize, f.image.h as usize);
    let plain = color_scale == [1.0; 3];
    if plain && t.distance(&Transform::identity(), w, h) < 1e-6 {
        return f;
    }
    let (dx, dy, angle) = t.summary();
    let whole = plain && angle == 0.0 && dx.fract() == 0.0 && dy.fract() == 0.0;
    let (cx, cy) = centre(w, h);
    let s = Sampler {
        img: &f.image,
        kernel: kernel(),
    };
    let mut image = ImageF32::new(w as u32, h as u32);
    let mut level = vec![0u8; w * h];
    image
        .data
        .par_chunks_mut(w)
        .zip(level.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (row, lv))| {
            for x in 0..w {
                let (ox, oy) = t.map_centred(x as f64 - cx, y as f64 - cy);
                let (sx, sy) = (ox + cx, oy + cy);
                if !covers(sx, w) || !covers(sy, h) {
                    row[x] = [f32::NAN; 3];
                    continue;
                }
                let (x0, y0) = ((sx + 1e-6).max(0.0) as usize, (sy + 1e-6).max(0.0) as usize);
                if whole {
                    (row[x], lv[x]) = (f.image.data[y0 * w + x0], f.level[y0 * w + x0]);
                    continue;
                }
                if plain {
                    s.get(sx, sy, 0..3, &mut row[x]);
                } else {
                    for (c, k) in color_scale.into_iter().enumerate() {
                        s.get(ox * k + cx, oy * k + cy, c..c + 1, &mut row[x]);
                    }
                }
                let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
                lv[x] = [y0 * w + x0, y0 * w + x1, y1 * w + x0, y1 * w + x1]
                    .map(|i| f.level[i])
                    .into_iter()
                    .fold(0, u8::max);
            }
        });
    Frame {
        image,
        level,
        raw: f.raw,
    }
}

/// True when position `v` lies inside a picture of `n` pixels.
pub fn covers(v: f64, n: usize) -> bool {
    v > -0.01 && v < n as f64 - 0.99
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: usize, h: usize, f: impl Fn(f64, f64) -> [f32; 3]) -> Frame {
        Frame {
            image: ImageF32 {
                w: w as u32,
                h: h as u32,
                data: (0..w * h)
                    .map(|i| f((i % w) as f64, (i / w) as f64))
                    .collect(),
            },
            level: vec![100; w * h],
            raw: true,
        }
    }

    #[test]
    fn whole_shifts_copy_pixels_exactly() {
        let f = frame(40, 30, |x, y| [(x * 7.0 + y) as f32 % 5.0; 3]);
        let src = f.image.clone();
        let r = Rigid {
            dx: 3.0,
            dy: -2.0,
            angle: 0.0,
        };
        let o = warp(f, &Transform::from_rigid(&r, 20.0), [1.0; 3]);
        assert_eq!(o.image.data[10 * 40 + 10], src.data[8 * 40 + 13]);
        assert!(o.image.data[10][0].is_nan() && o.image.data[10 * 40 + 39][0].is_nan());
    }

    #[test]
    fn fractional_shifts_are_accurate() {
        let wave = |x: f64| (1.5 + (x * 0.5).sin()) as f32;
        let f = frame(60, 40, |x, _| [wave(x); 3]);
        let r = Rigid {
            dx: 0.4,
            dy: 0.3,
            angle: 0.0,
        };
        let o = warp(f, &Transform::from_rigid(&r, 30.0), [1.0; 3]);
        for x in 5..50 {
            let v = o.image.data[20 * 60 + x][1];
            // The limit to neighbouring pixels may flatten the very top of a wave a little.
            assert!((v - wave(x as f64 + 0.4)).abs() < 0.03, "{x} {v}");
        }
    }

    #[test]
    fn colours_can_be_scaled_separately() {
        // Red is recorded 0.2 % larger than the rest: Red/Cyan = -100 reads it accordingly.
        let wave = |d: f64| (1.5 + (d * 0.3).sin()) as f32;
        let f = frame(1200, 20, |x, _| {
            let d = x - 599.5;
            [wave(d / 1.002), wave(d), wave(d)]
        });
        let o = crate::MergeOptions {
            red_cyan: -100.0,
            ..Default::default()
        };
        let worst = |img: &ImageF32| {
            (12010..12190)
                .map(|i| (img.data[i][0] - img.data[i][1]).abs())
                .fold(0.0, f32::max)
        };
        assert!(worst(&f.image) > 0.25);
        let fixed = warp(f, &Transform::identity(), o.color_scale());
        assert!(worst(&fixed.image) < 0.02, "{}", worst(&fixed.image));
    }
}
