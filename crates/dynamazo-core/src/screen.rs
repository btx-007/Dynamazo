//! Pictures for the screen: 8-bit sRGB and the histogram drawn above the sliders.

use alloc::vec;
use alloc::vec::Vec;
use azo_core::color::linear_to_srgb;
use azo_core::image::ImageF32;
use azo_core::par;

/// Steps of the table from linear light to 8-bit sRGB; fine enough for the darkest code values.
const STEPS: usize = 65536;

/// Linear 0..1 RGB as packed 8-bit sRGB (`r, g, b, r, g, b, …`).
pub fn srgb8(img: &ImageF32) -> Vec<u8> {
    let lut: Vec<u8> = (0..STEPS)
        .map(|i| (linear_to_srgb(i as f32 / (STEPS - 1) as f32) * 255.0 + 0.5) as u8)
        .collect();
    let mut out = vec![0u8; img.data.len() * 3];
    par::for_each_chunk_mut(&mut out, |start, chunk| {
        // Chunks may start inside a pixel.
        for (j, o) in chunk.iter_mut().enumerate() {
            let k = start + j;
            let v = img.data[k / 3][k % 3];
            let v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            };
            *o = lut[(v * (STEPS - 1) as f32 + 0.5) as usize];
        }
    });
    out
}

/// 256 bins each for brightness, red, green and blue of packed 8-bit sRGB.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Histogram {
    pub luma: Vec<u32>,
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    /// Share of pixels with a channel at 0 or at 255.
    pub clipped_dark: f32,
    pub clipped_bright: f32,
}

impl Histogram {
    pub fn of(rgb: &[u8]) -> Self {
        let mut h = Histogram {
            luma: vec![0; 256],
            r: vec![0; 256],
            g: vec![0; 256],
            b: vec![0; 256],
            ..Default::default()
        };
        let (mut dark, mut bright) = (0u32, 0u32);
        let px = rgb.as_chunks::<3>().0;
        let n = px.len().max(1) as f32;
        for p in px {
            h.r[p[0] as usize] += 1;
            h.g[p[1] as usize] += 1;
            h.b[p[2] as usize] += 1;
            let y = (54 * p[0] as u32 + 183 * p[1] as u32 + 19 * p[2] as u32 + 128) >> 8;
            h.luma[y.min(255) as usize] += 1;
            dark += p.contains(&0) as u32;
            bright += p.contains(&255) as u32;
        }
        h.clipped_dark = dark as f32 / n;
        h.clipped_bright = bright as f32 / n;
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_colours_match_the_srgb_curve() {
        let mut img = ImageF32::new(64, 4);
        for (i, p) in img.data.iter_mut().enumerate() {
            let v = (i % 64) as f32 / 63.0;
            *p = [v * v * v, v, f32::NAN];
        }
        img.data[1] = [-1.0, 2.0, 0.5];
        let out = srgb8(&img);
        for (i, p) in img.data.iter().enumerate() {
            for c in 0..3 {
                let v = if p[c].is_finite() {
                    p[c].clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let want = (linear_to_srgb(v) * 255.0).round() as i32;
                assert!((out[i * 3 + c] as i32 - want).abs() <= 1, "{i} {c}");
            }
        }
    }

    #[test]
    fn histogram_counts_every_pixel() {
        let rgb = [0, 0, 0, 255, 255, 255, 10, 200, 30, 0, 128, 255];
        let h = Histogram::of(&rgb);
        assert_eq!(h.luma.iter().sum::<u32>(), 4);
        assert_eq!(h.r[0], 2);
        assert_eq!(h.luma[255], 1);
        assert_eq!(h.clipped_dark, 0.5);
        assert_eq!(h.clipped_bright, 0.5);
    }
}
