//! Opening and checking an exposure series.

use crate::merge::{merge_placed, Merged, Used};
use crate::{Frame, MergeOptions};
use anyhow::{bail, Context, Result};
use azo_core::color::linear_to_srgb;
use azo_core::image::ImageF32;
use dynamazo_raw::{is_raw, orient, read_info, RawShot, ShotInfo};
use std::path::{Path, PathBuf};

pub const MAX_PHOTOS: usize = 9;
/// Largest step between two neighbouring photos that merges well, in EV.
pub const MAX_STEP: f64 = 3.0;
/// Photos further apart in time than this are suspicious, in seconds.
pub const MAX_GAP: i64 = 30;

pub struct Shot {
    pub path: PathBuf,
    pub info: ShotInfo,
    /// Exposure difference to the reference photo.
    pub ev: f64,
}

/// A checked series, darkest photo first.
pub struct Series {
    pub shots: Vec<Shot>,
    /// Index of the middle exposure.
    pub reference: usize,
    pub warnings: Vec<String>,
}

/// What the file says about the shot (RAW, JPEG, TIFF or PNG).
pub fn shot_info(path: &Path) -> Result<ShotInfo> {
    if is_raw(path) {
        return read_info(path);
    }
    let file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let Ok(e) = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)) else {
        return Ok(ShotInfo::default());
    };
    let field = |t| e.get_field(t, exif::In::PRIMARY);
    let num = |t| match field(t).map(|f| &f.value) {
        Some(exif::Value::Rational(v)) => v.first().filter(|r| r.denom != 0).map(|r| r.to_f64()),
        Some(v) => v.get_uint(0).map(f64::from),
        None => None,
    };
    let text = |t| match field(t).map(|f| &f.value) {
        Some(exif::Value::Ascii(v)) => v
            .first()
            .map(|s| String::from_utf8_lossy(s).trim().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    };
    Ok(ShotInfo {
        camera: format!("{} {}", text(exif::Tag::Make), text(exif::Tag::Model))
            .trim()
            .to_string(),
        lens: text(exif::Tag::LensModel),
        time: num(exif::Tag::ExposureTime),
        f_number: num(exif::Tag::FNumber),
        iso: num(exif::Tag::PhotographicSensitivity),
        focal: num(exif::Tag::FocalLength),
        date: text(exif::Tag::DateTimeOriginal),
        orientation: num(exif::Tag::Orientation).unwrap_or(1.0) as u16,
    })
}

/// "YYYY:MM:DD HH:MM:SS" → seconds on a continuous scale.
pub(crate) fn seconds(date: &str) -> Option<i64> {
    let n: Vec<i64> = date
        .split([':', ' ', '-', 'T'])
        .map_while(|p| p.parse().ok())
        .collect();
    let [y, m, d, h, min, s]: [i64; 6] = n.get(..6)?.try_into().ok()?;
    // Cameras without a set clock write zeros.
    if y == 0 || m == 0 || d == 0 {
        return None;
    }
    // Days from the civil calendar (March-based year).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d;
    Some(((days * 24 + h) * 60 + min) * 60 + s)
}

impl Series {
    /// Opens the photos of one series. `evs` (one per photo, same order as `paths`) replaces the exposures
    /// stored in the files.
    /// Of RAW and JPEG versions of the same shot only the RAW is used.
    pub fn open(paths: &[PathBuf], evs: Option<&[f64]>) -> Result<Self> {
        let keep = without_twins(paths);
        let evs = evs.map(|e| match e.len() == paths.len() {
            true => keep.iter().map(|&i| e[i]).collect::<Vec<_>>(),
            false => e.to_vec(),
        });
        let (paths, evs): (Vec<_>, _) = (
            keep.iter().map(|&i| paths[i].clone()).collect(),
            evs.as_deref(),
        );
        let paths = &paths[..];
        let infos = paths
            .iter()
            .map(|p| shot_info(p))
            .collect::<Result<Vec<_>>>()?;
        Self::build(paths, infos, evs)
    }

    fn build(paths: &[PathBuf], infos: Vec<ShotInfo>, evs: Option<&[f64]>) -> Result<Self> {
        if paths.len() < 2 || paths.len() > MAX_PHOTOS {
            bail!(
                "a series needs 2 to {MAX_PHOTOS} photos, not {}",
                paths.len()
            );
        }
        let raws = paths.iter().filter(|p| is_raw(p)).count();
        if raws != 0 && raws != paths.len() {
            bail!("use either only RAW files or only developed photos in one series");
        }
        let mut infos = infos;
        // Manual lenses report no aperture. It does not change within a series, so any value will do.
        if infos.iter().all(|i| i.f_number.unwrap_or(0.0) <= 0.0) {
            infos.iter_mut().for_each(|i| i.f_number = Some(1.0));
        }
        let ev: Vec<f64> = match evs {
            Some(e) if e.len() == paths.len() => e.to_vec(),
            Some(e) => bail!("{} exposure values for {} photos", e.len(), paths.len()),
            None => infos
                .iter()
                .zip(paths)
                .map(|(i, p)| {
                    i.exposure().map(f64::log2).with_context(|| {
                        format!(
                            "{} does not say how it was exposed; enter the exposure values by hand",
                            p.display()
                        )
                    })
                })
                .collect::<Result<_>>()?,
        };
        let mut shots: Vec<Shot> = paths
            .iter()
            .zip(infos)
            .zip(ev)
            .map(|((p, info), ev)| Shot {
                path: p.clone(),
                info,
                ev,
            })
            .collect();
        shots.sort_by(|a, b| a.ev.total_cmp(&b.ev));
        let reference = (shots.len() - 1) / 2;
        let base = shots[reference].ev;
        shots.iter_mut().for_each(|s| s.ev -= base);

        let mut warnings = Vec::new();
        for p in shots.windows(2) {
            let step = p[1].ev - p[0].ev;
            let (a, b) = (name(&p[0].path), name(&p[1].path));
            if step < 0.1 {
                bail!("{a} and {b} have the same exposure");
            }
            if step > MAX_STEP + 0.1 {
                warnings.push(format!(
                    "{step:.1} EV between {a} and {b}: more than {MAX_STEP} EV can cost quality"
                ));
            }
        }
        let r = &shots[reference].info;
        if shots.iter().any(|s| s.info.camera != r.camera) {
            warnings.push("the photos come from different cameras".into());
        }
        let other_focal = |s: &Shot| {
            let pair = s.info.focal.zip(r.focal);
            pair.is_some_and(|(a, b)| (a / b - 1.0).abs() > 0.01)
        };
        if shots.iter().any(other_focal) {
            warnings.push("the photos have different focal lengths".into());
        }
        let mut t: Vec<i64> = shots.iter().filter_map(|s| seconds(&s.info.date)).collect();
        t.sort_unstable();
        if t.windows(2).any(|w| w[1] - w[0] > MAX_GAP) {
            warnings.push(format!("more than {MAX_GAP} seconds between two photos"));
        }
        Ok(Self {
            shots,
            reference,
            warnings,
        })
    }

    /// White balance of the reference photo, used for the whole series (none for developed photos).
    pub fn white_balance(&self) -> Result<[f32; 3]> {
        let path = &self.shots[self.reference].path;
        Ok(if is_raw(path) {
            RawShot::open(path)?.white_balance()
        } else {
            [1.0; 3]
        })
    }

    /// Develops photo `i` of the series with white balance `wb`.
    pub fn frame(&self, i: usize, wb: [f32; 3]) -> Result<Frame> {
        let path = &self.shots[i].path;
        if !is_raw(path) {
            return load_developed(path, self.shots[i].info.orientation);
        }
        let d = RawShot::open(path)?
            .develop(wb)
            .with_context(|| format!("cannot use {}", path.display()))?;
        Ok(Frame {
            image: d.image,
            level: d.level,
            raw: true,
        })
    }

    /// Develops and merges the series.
    pub fn merge(&self, opt: &MergeOptions) -> Result<Merged> {
        let wb = self.white_balance()?;
        self.merge_with(opt, |i| self.frame(i, wb))
    }

    /// Merges photos that `load` gives, for example smaller versions for a quick preview.
    pub fn merge_with(
        &self,
        opt: &MergeOptions,
        load: impl FnMut(usize) -> Result<Frame>,
    ) -> Result<Merged> {
        self.merge_placed(opt, load, None)
    }

    /// [`Series::merge_with`] that reuses the photo positions of an earlier merge (`Merged::used`).
    pub fn merge_placed(
        &self,
        opt: &MergeOptions,
        load: impl FnMut(usize) -> Result<Frame>,
        known: Option<&[Used]>,
    ) -> Result<Merged> {
        let exposures: Vec<f64> = self.shots.iter().map(|s| s.ev.exp2()).collect();
        let mut merged = merge_placed(&exposures, self.reference, opt, load, known)?;
        for (s, u) in self.shots.iter().zip(&merged.used) {
            if !u.included {
                merged.warnings.push(format!(
                    "{} was left out: it does not match the view of the others",
                    name(&s.path)
                ));
            }
        }
        Ok(merged)
    }

    /// The series without the photos whose `keep` is false. Exposures stay as they are; the reference is chosen
    /// again.
    pub fn select(&self, keep: &[bool]) -> Result<Series> {
        let chosen: Vec<&Shot> = self
            .shots
            .iter()
            .zip(keep)
            .filter(|(_, k)| **k)
            .map(|(s, _)| s)
            .collect();
        let paths: Vec<PathBuf> = chosen.iter().map(|s| s.path.clone()).collect();
        let infos = chosen.iter().map(|s| s.info.clone()).collect();
        let evs: Vec<f64> = chosen.iter().map(|s| s.ev).collect();
        Self::build(&paths, infos, Some(&evs))
    }

    /// Exposures from a fixed step, for photos that do not say how they were exposed. Sorted by file name,
    /// darkest first.
    pub fn open_with_step(paths: &[PathBuf], step: f64) -> Result<Self> {
        let mut sorted = paths.to_vec();
        sorted.sort();
        let keep = without_twins(&sorted);
        let sorted: Vec<PathBuf> = keep.iter().map(|&i| sorted[i].clone()).collect();
        let evs: Vec<f64> = (0..sorted.len()).map(|i| i as f64 * step).collect();
        Self::open(&sorted, Some(&evs))
    }
}

/// Opens one photo. The second value is true for RAW and float files (32-bit TIFF, EXR), whose numbers
/// are scene light.
pub fn open_single(path: &Path) -> Result<(ImageF32, bool)> {
    if azo_io::is_float_file(path) {
        return Ok((azo_io::load_float(path)?.0, true));
    }
    if is_raw(path) {
        let r = RawShot::open(path)?;
        return Ok((r.develop(r.white_balance())?.image, true));
    }
    let f = load_developed(path, shot_info(path)?.orientation)?;
    Ok((f.image, false))
}

/// Indices of the photos without developed versions of RAW files that are there too.
pub(crate) fn without_twins(paths: &[PathBuf]) -> Vec<usize> {
    let raws: Vec<PathBuf> = paths
        .iter()
        .filter(|p| is_raw(p))
        .map(|p| p.with_extension(""))
        .collect();
    (0..paths.len())
        .filter(|&i| is_raw(&paths[i]) || !raws.contains(&paths[i].with_extension("")))
        .collect()
}

pub fn name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn load_developed(path: &Path, orientation: u16) -> Result<Frame> {
    let image = azo_io::load(path)?.image;
    let level = image
        .data
        .iter()
        .map(|p| (linear_to_srgb(p[0].max(p[1]).max(p[2]).clamp(0.0, 1.0)) * 255.0 + 0.5) as u8)
        .collect();
    let (image, level) = orient(image, level, orientation);
    Ok(Frame {
        image,
        level,
        raw: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(t: f64, date: &str) -> ShotInfo {
        ShotInfo {
            time: Some(t),
            f_number: Some(8.0),
            iso: Some(200.0),
            date: date.into(),
            ..Default::default()
        }
    }
    fn paths(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| format!("{i}.jpg").into()).collect()
    }

    #[test]
    fn sorts_dark_to_bright_and_takes_the_middle() {
        let d = "2026:12:20 10:00:00";
        let i = vec![info(0.01, d), info(0.0025, d), info(0.04, d)];
        let s = Series::build(&paths(3), i, None).unwrap();
        let order: Vec<_> = s.shots.iter().map(|s| name(&s.path)).collect();
        assert_eq!(order, ["1.jpg", "0.jpg", "2.jpg"]);
        assert_eq!(s.reference, 1);
        assert!((s.shots[0].ev + 2.0).abs() < 1e-9 && (s.shots[2].ev - 2.0).abs() < 1e-9);
        assert!(s.warnings.is_empty());
        // Two photos: the darker one is the reference.
        let s = Series::build(&paths(2), vec![info(0.04, d), info(0.01, d)], None).unwrap();
        assert_eq!((s.reference, name(&s.shots[0].path)), (0, "1.jpg".into()));
    }

    #[test]
    fn raw_wins_over_its_jpeg() {
        let p = ["a/1.rw2", "a/1.jpg", "a/2.JPG", "a/2.RW2", "a/3.jpg"].map(PathBuf::from);
        assert_eq!(without_twins(&p), [0, 3, 4]);
        assert_eq!(without_twins(&p[1..3]), [0, 1]);
    }

    #[test]
    fn manual_lenses_without_aperture_work() {
        let mk = |t, f| ShotInfo {
            f_number: f,
            ..info(t, "")
        };
        let i = vec![mk(0.01, Some(0.0)), mk(0.04, Some(0.0))];
        let s = Series::build(&paths(2), i, None).unwrap();
        assert!((s.shots[1].ev - 2.0).abs() < 1e-9);
        // But not when only some photos lack it.
        let i = vec![mk(0.01, Some(0.0)), mk(0.04, Some(8.0))];
        assert!(Series::build(&paths(2), i, None).is_err());
    }

    #[test]
    fn warns_about_wide_steps_and_long_gaps() {
        let i = vec![
            info(0.001, "2026:12:31 23:59:50"),
            info(0.1, "2027:01:01 00:00:40"),
        ];
        let s = Series::build(&paths(2), i, None).unwrap();
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings);
    }

    #[test]
    fn refuses_what_cannot_work() {
        let d = "";
        let none = || vec![ShotInfo::default(); 2];
        assert!(Series::build(&paths(1), vec![info(0.1, d)], None).is_err());
        assert!(Series::build(&paths(2), vec![info(0.1, d), info(0.1, d)], None).is_err());
        assert!(Series::build(&paths(2), none(), None).is_err());
        assert!(Series::build(&paths(2), none(), Some(&[0.0, 2.0])).is_ok());
        let mixed = ["a.rw2".into(), "b.jpg".into()];
        assert!(Series::build(&mixed, vec![info(0.1, d), info(0.2, d)], None).is_err());
    }
}
