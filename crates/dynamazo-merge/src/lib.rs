//! Exposure series → one scene image.
//!
//! * [`series`]: opens the photos, works out their exposures, sorts them and collects warnings.
//! * [`align`]: finds shift and rotation between two photos of different brightness.
//! * [`refine`]: improves that below one pixel, including tilt; [`warp`] moves the photo.
//! * [`response`]: measures the tone curve of developed photos.
//! * [`ghost`]: finds things that moved.
//! * [`merge`]: combines the photos into linear scene light (1.0 = white of the reference photo).

pub mod align;
pub mod find;
pub mod ghost;
pub mod merge;
pub mod refine;
pub mod response;
pub mod series;
pub mod settings;
pub mod warp;

use azo_core::image::ImageF32;

/// One developed photo of a series.
#[derive(Clone)]
pub struct Frame {
    /// Linear sRGB as the photo recorded it (not divided by its exposure).
    pub image: ImageF32,
    /// Closeness to clipping per pixel, 0..255.
    pub level: Vec<u8>,
    /// True for camera RAW (no tone curve, clean dark values).
    pub raw: bool,
}

impl Frame {
    /// A smaller copy whose long edge is at most `edge`: pixels are averaged in square blocks, and each block
    /// keeps the level of its closest-to-clipping pixel.
    pub fn shrink(&self, edge: u32) -> Frame {
        let (w, h) = (self.image.w as usize, self.image.h as usize);
        let f = w.max(h).div_ceil(edge.max(1) as usize).max(1);
        if f == 1 {
            return Frame {
                image: self.image.clone(),
                level: self.level.clone(),
                raw: self.raw,
            };
        }
        let (sw, sh) = (w / f, h / f);
        let mut image = ImageF32::new(sw as u32, sh as u32);
        let mut level = vec![0u8; sw * sh];
        let n = (f * f) as f32;
        for y in 0..sh {
            for x in 0..sw {
                let (mut s, mut l) = ([0.0f32; 3], 0u8);
                for yy in y * f..(y + 1) * f {
                    for xx in x * f..(x + 1) * f {
                        let i = yy * w + xx;
                        let p = self.image.data[i];
                        s = [s[0] + p[0], s[1] + p[1], s[2] + p[2]];
                        l = l.max(self.level[i]);
                    }
                }
                image.data[y * sw + x] = s.map(|v| v / n);
                level[y * sw + x] = l;
            }
        }
        Frame {
            image,
            level,
            raw: self.raw,
        }
    }
}

pub use merge::{merge_frames, merge_placed, Merged, Used};
pub use series::{Series, Shot};
pub use settings::MergeOptions;
pub use warp::Transform;
