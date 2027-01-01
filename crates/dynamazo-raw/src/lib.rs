//! Camera RAW files → linear sRGB, unclipped, with a map of how close each pixel is to sensor clipping.
//!
//! Decoding is done by `rawler`; black level, white balance, demosaic and colour are done here, because an HDR
//! merge needs values above white and must know which pixels touched the sensor's limit.

mod demosaic;
mod rw2;

use anyhow::{anyhow, bail, Context, Result};
use azo_core::image::ImageF32;
use rawler::decoders::RawDecodeParams;
use rawler::formats::tiff::Rational;
use rawler::imgop::xyz::Illuminant;
use rawler::rawimage::{RawImage, RawImageData, RawPhotometricInterpretation};
use rawler::rawsource::RawSource;
use rayon::prelude::*;
use std::path::Path;

/// Sensor value (0..1 between black and white) from which a pixel counts as clipped *(tune)*.
pub const CLIP: f32 = 0.98;

/// What the file says about the shot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShotInfo {
    pub camera: String,
    pub lens: String,
    /// Seconds.
    pub time: Option<f64>,
    pub f_number: Option<f64>,
    pub iso: Option<f64>,
    /// Millimetres.
    pub focal: Option<f64>,
    /// "YYYY:MM:DD HH:MM:SS".
    pub date: String,
    /// EXIF orientation 1..8.
    pub orientation: u16,
}

impl ShotInfo {
    /// Light collected relative to 1 s, f/1, ISO 100; `None` when the file does not say.
    pub fn exposure(&self) -> Option<f64> {
        let (t, n, iso) = (self.time?, self.f_number?, self.iso?);
        (t > 0.0 && n > 0.0 && iso > 0.0).then_some(t * iso / 100.0 / (n * n))
    }
}

/// A developed photo.
pub struct Developed {
    /// Linear sRGB; 1.0 = sensor white of the green channel. Values may be above 1 or slightly below 0.
    pub image: ImageF32,
    /// Highest sensor value among the pixels each result was computed from, 0..255 = black..white.
    pub level: Vec<u8>,
}

/// A decoded, not yet developed RAW file.
pub struct RawShot {
    pub info: ShotInfo,
    raw: RawImage,
}

/// File types that are treated as camera RAW.
pub fn is_raw(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_uppercase();
    !matches!(ext.as_str(), "TIF" | "TIFF" | "JPG" | "JPEG" | "PNG")
        && rawler::decoders::supported_extensions().contains(&ext.as_str())
}

fn ratio(r: &Option<Rational>) -> Option<f64> {
    r.as_ref()
        .filter(|r| r.d != 0)
        .map(|r| r.n as f64 / r.d as f64)
}

/// Reads only what the file says about the shot.
pub fn read_info(path: &Path) -> Result<ShotInfo> {
    let src = RawSource::new(path).with_context(|| format!("cannot open {}", path.display()))?;
    info_of(&src, path)
}

fn info_of(src: &RawSource, path: &Path) -> Result<ShotInfo> {
    let err = |e| anyhow!("cannot read {}: {e}", path.display());
    let dec = rawler::get_decoder(src).map_err(err)?;
    let md = dec
        .raw_metadata(src, &RawDecodeParams::default())
        .map_err(err)?;
    let e = &md.exif;
    Ok(ShotInfo {
        camera: format!("{} {}", md.make, md.model).trim().to_string(),
        lens: e.lens_model.clone().unwrap_or_default(),
        time: ratio(&e.exposure_time),
        f_number: ratio(&e.fnumber),
        iso: e
            .iso_speed_ratings
            .map(f64::from)
            .or(e.iso_speed.map(f64::from))
            .or(e.recommended_exposure_index.map(f64::from)),
        focal: ratio(&e.focal_length),
        date: e
            .date_time_original
            .clone()
            .or(e.create_date.clone())
            .unwrap_or_default(),
        orientation: e.orientation.unwrap_or(1),
    })
}

impl RawShot {
    pub fn open(path: &Path) -> Result<Self> {
        let src =
            RawSource::new(path).with_context(|| format!("cannot open {}", path.display()))?;
        let info = info_of(&src, path)?;
        let mut raw = rawler::decode(&src, &RawDecodeParams::default())
            .map_err(|e| anyhow!("cannot read {}: {e}", path.display()))?;
        if let (RawImageData::Integer(px), 1) = (&raw.data, raw.cpp) {
            if let Some(better) = rw2::decode(src.buf(), raw.width, px) {
                raw.data = RawImageData::Integer(better);
            }
        }
        Ok(Self { info, raw })
    }

    /// White balance gains (R, G, B) of the shot, green = 1.
    pub fn white_balance(&self) -> [f32; 3] {
        let w = self.raw.wb_coeffs;
        if w[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
            [w[0] / w[1], 1.0, w[2] / w[1]]
        } else {
            [1.0; 3]
        }
    }

    /// Develops with the given white balance (use the same for a whole series).
    pub fn develop(&self, wb: [f32; 3]) -> Result<Developed> {
        let raw = &self.raw;
        let RawPhotometricInterpretation::Cfa(cfg) = &raw.photometric else {
            bail!("this kind of RAW file (already converted to RGB) is not supported yet");
        };
        let cfa = &cfg.cfa;
        if raw.cpp != 1 || !cfa.is_rgb() || cfa.width != 2 || cfa.height != 2 {
            bail!("only cameras with a standard (Bayer) sensor are supported yet");
        }
        let (stride, fh) = (raw.width, raw.height);
        let area = raw.crop_area.or(raw.active_area);
        let (x0, y0, w, h) = match area {
            Some(a) => (a.p.x, a.p.y, a.d.w, a.d.h),
            None => (0, 0, stride, fh),
        };
        if w < 8 || h < 8 || x0 + w > stride || y0 + h > fh {
            bail!("the RAW file has an impossible picture size");
        }
        let colors: [usize; 4] = std::array::from_fn(|i| cfa.color_at(y0 + i / 2, x0 + i % 2));
        if colors.iter().any(|&c| c > 2) {
            bail!("only cameras with a standard (Bayer) sensor are supported yet");
        }
        // Black level per position of the 2 × 2 sensor pattern; white level per colour.
        let bl = raw.blacklevel.as_bayer_array();
        let wl = raw.whitelevel.as_bayer_array();
        let black: [f32; 4] =
            std::array::from_fn(|i| bl[((y0 + i / 2) % 2) * 2 + (x0 + i % 2) % 2]);
        let scale: [f32; 4] = std::array::from_fn(|i| 1.0 / (wl[colors[i]] - black[i]).max(1.0));

        let mut data = raw.data.as_f32();
        if black.iter().all(|&b| b > 16.0) {
            let dead = demosaic::dead_pixels(&data, stride);
            if !dead.is_empty() {
                demosaic::repair(data.to_mut(), stride, &dead);
            }
        }
        let mut mosaic = vec![0f32; w * h];
        let mut level = vec![0u8; w * h];
        mosaic
            .par_chunks_mut(w)
            .zip(level.par_chunks_mut(w))
            .enumerate()
            .for_each(|(y, (m, l))| {
                let src = &data[(y0 + y) * stride + x0..(y0 + y) * stride + x0 + w];
                for x in 0..w {
                    let i = (y % 2) * 2 + x % 2;
                    let v = (src[x] - black[i]) * scale[i];
                    l[x] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    m[x] = v * wb[colors[i]];
                }
            });
        drop(data);
        let level = demosaic::spread_max(&level, w, h);
        let mut image = demosaic::bayer(&mosaic, w, h, colors);
        drop(mosaic);

        let m = self.camera_to_srgb()?;
        let clip = CLIP * 255.0;
        image
            .data
            .par_iter_mut()
            .zip(level.par_iter())
            .for_each(|(p, &l)| {
                let mut c = *p;
                // Where the sensor clipped, the channel ratios are meaningless: fade to white.
                let t = azo_core::math::smooth(clip - 13.0, clip, l as f32);
                if t > 0.0 {
                    let top = c[0].max(c[1]).max(c[2]);
                    c = c.map(|v| v + (top - v) * t);
                }
                *p = std::array::from_fn(|r| m[r][0] * c[0] + m[r][1] * c[1] + m[r][2] * c[2]);
            });
        let (image, level) = orient(image, level, self.info.orientation);
        Ok(Developed { image, level })
    }

    /// White-balanced camera RGB → linear sRGB; neutral stays neutral.
    fn camera_to_srgb(&self) -> Result<[[f32; 3]; 3]> {
        let cm = &self.raw.color_matrix;
        let m = [Illuminant::D65, Illuminant::D55, Illuminant::D50]
            .iter()
            .find_map(|i| cm.get(i))
            .or_else(|| cm.values().next())
            .filter(|m| m.len() >= 9)
            .context("the RAW file has no colour data for this camera")?;
        const SRGB_TO_XYZ: [[f32; 3]; 3] = [
            [0.412_456_4, 0.357_576_1, 0.180_437_5],
            [0.212_672_9, 0.715_152_2, 0.072_175],
            [0.019_333_9, 0.119_192, 0.950_304_1],
        ];
        let mut a = [[0f32; 3]; 3];
        for r in 0..3 {
            for c in 0..3 {
                a[r][c] = (0..3).map(|k| m[r * 3 + k] * SRGB_TO_XYZ[k][c]).sum();
            }
            let s: f32 = a[r].iter().sum();
            a[r].iter_mut().for_each(|v| *v /= s);
        }
        invert(a).context("the colour data of this camera cannot be used")
    }
}

fn invert(m: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let cof = |r: usize, c: usize| {
        let (r1, r2, c1, c2) = ((r + 1) % 3, (r + 2) % 3, (c + 1) % 3, (c + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    let det = (0..3).map(|c| m[0][c] * cof(0, c)).sum::<f32>();
    (det.is_finite() && det.abs() > 1e-6)
        .then(|| std::array::from_fn(|r| std::array::from_fn(|c| cof(c, r) / det)))
}

/// Turns a picture upright according to its EXIF orientation.
pub fn orient(img: ImageF32, level: Vec<u8>, orientation: u16) -> (ImageF32, Vec<u8>) {
    if !(2..=8).contains(&orientation) {
        return (img, level);
    }
    let (w, h) = (img.w as usize, img.h as usize);
    let swap = orientation >= 5;
    let (nw, nh) = if swap { (h, w) } else { (w, h) };
    let from = |x: usize, y: usize| -> usize {
        let (sx, sy) = match orientation {
            2 => (w - 1 - x, y),
            3 => (w - 1 - x, h - 1 - y),
            4 => (x, h - 1 - y),
            5 => (y, x),
            6 => (y, h - 1 - x),
            7 => (w - 1 - y, h - 1 - x),
            _ => (w - 1 - y, x),
        };
        sy * w + sx
    };
    let mut out = ImageF32::new(nw as u32, nh as u32);
    let mut lv = vec![0u8; level.len()];
    out.data
        .par_chunks_mut(nw)
        .zip(lv.par_chunks_mut(nw))
        .enumerate()
        .for_each(|(y, (row, lr))| {
            for x in 0..nw {
                let s = from(x, y);
                row[x] = img.data[s];
                lr[x] = level[s];
            }
        });
    (out, lv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::needless_range_loop)]
    fn inverse_is_exact() {
        let m = [[2.0, 0.5, 0.1], [0.3, 1.5, 0.2], [0.0, 0.4, 1.2]];
        let i = invert(m).unwrap();
        for r in 0..3 {
            for c in 0..3 {
                let v: f32 = (0..3).map(|k| m[r][k] * i[k][c]).sum();
                assert!((v - f32::from(r == c)).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn orientation_turns_the_right_way() {
        // 2 × 1 picture: A B. Orientation 6 = turn 90° clockwise: A on top, B below. 8 = the other way.
        let img = ImageF32 {
            w: 2,
            h: 1,
            data: vec![[1.0; 3], [2.0; 3]],
        };
        let (o, l) = orient(img.clone(), vec![1, 2], 6);
        assert_eq!((o.w, o.h, o.data[0][0], l[0]), (1, 2, 1.0, 1));
        let (o, _) = orient(img, vec![1, 2], 8);
        assert_eq!((o.w, o.h, o.data[0][0]), (1, 2, 2.0));
    }

    #[test]
    fn exposure_follows_time_iso_and_aperture() {
        let s = ShotInfo {
            time: Some(0.01),
            f_number: Some(4.0),
            iso: Some(200.0),
            ..Default::default()
        };
        assert!((s.exposure().unwrap() - 0.00125).abs() < 1e-12);
        assert_eq!(ShotInfo::default().exposure(), None);
    }
}
