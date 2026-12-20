//! "Find series": which photos of a folder are probably exposure series.
//!
//! Photos belong together when each was taken soon after the one before (two seconds plus its shutter time,
//! never more than [`WITHIN`] seconds), with the same camera and focal length, and when their exposures
//! differ by at least [`MIN_RANGE`] in all. A repeated exposure starts the next series, so brackets taken right
//! after each other stay apart.

use crate::series::{seconds, shot_info, without_twins, MAX_PHOTOS};
use anyhow::{Context, Result};
use dynamazo_raw::{is_raw, ShotInfo};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// Most seconds between two photos of one series.
pub const WITHIN: i64 = 10;
/// Smallest difference between the darkest and the brightest photo, in EV; less is ordinary auto exposure.
pub const MIN_RANGE: f64 = 1.0;
/// Pause the camera needs between two photos of a bracket, in seconds, on top of the shutter time *(tune)*.
const PAUSE: f64 = 2.0;
/// Exposures closer than this count as the same, in EV.
const SAME_EV: f64 = 0.15;

/// A probable series.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// In the order they were taken.
    pub paths: Vec<PathBuf>,
    /// Darkest and brightest exposure relative to the middle one, in EV.
    pub range: (f64, f64),
    pub camera: String,
    pub date: String,
}

fn ev(i: &ShotInfo) -> Option<f64> {
    let mut i = i.clone();
    // Manual lenses report no aperture; it stays the same within a bracket.
    if i.f_number.unwrap_or(0.0) <= 0.0 {
        i.f_number = Some(1.0);
    }
    i.exposure().map(f64::log2)
}

fn same_view(a: &ShotInfo, b: &ShotInfo) -> bool {
    let focal = match (a.focal, b.focal) {
        (Some(x), Some(y)) if y > 0.0 => (x / y - 1.0).abs() <= 0.01,
        _ => true,
    };
    // The aperture is not compared: some lenses report a different one for every photo of a bracket.
    a.camera == b.camera && focal
}

/// Longest pause after a photo for the next one to belong to the same bracket, in seconds.
fn pause_after(i: &ShotInfo) -> i64 {
    (PAUSE + 1.5 * i.time.unwrap_or(0.0))
        .ceil()
        .min(WITHIN as f64) as i64
}

/// Groups photos into probable series. Photos without capture time or exposure are left out.
pub fn group(shots: Vec<(PathBuf, ShotInfo)>) -> Vec<Found> {
    let mut timed: Vec<(i64, PathBuf, ShotInfo, f64)> = shots
        .into_iter()
        .filter_map(|(p, i)| Some((seconds(&i.date)?, ev(&i)?, p, i)))
        .map(|(t, e, p, i)| (t, p, i, e))
        .collect();
    timed.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut out = Vec::new();
    let mut cur: Vec<(i64, PathBuf, ShotInfo, f64)> = Vec::new();
    let mut flush = |cur: &mut Vec<(i64, PathBuf, ShotInfo, f64)>| {
        let spread = |c: &[(i64, PathBuf, ShotInfo, f64)]| {
            let (lo, hi) = c
                .iter()
                .fold((f64::MAX, f64::MIN), |(l, h), s| (l.min(s.3), h.max(s.3)));
            hi - lo
        };
        if cur.len() >= 2 && spread(cur) >= MIN_RANGE - 0.05 {
            let mut evs: Vec<f64> = cur.iter().map(|c| c.3).collect();
            evs.sort_by(f64::total_cmp);
            let mid = evs[(evs.len() - 1) / 2];
            out.push(Found {
                paths: cur.iter().map(|c| c.1.clone()).collect(),
                range: (evs[0] - mid, evs[evs.len() - 1] - mid),
                camera: cur[0].2.camera.clone(),
                date: cur[0].2.date.clone(),
            });
        }
        cur.clear();
    };
    for s in timed {
        let fits = cur.last().is_some_and(|last| {
            s.0 - last.0 <= pause_after(&last.2)
                && same_view(&last.2, &s.2)
                && cur.len() < MAX_PHOTOS
                && cur.iter().all(|c| (c.3 - s.3).abs() > SAME_EV)
        });
        if !fits {
            flush(&mut cur);
        }
        cur.push(s);
    }
    flush(&mut cur);
    out
}

fn is_photo(p: &Path) -> bool {
    is_raw(p)
        || p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["jpg", "jpeg", "tif", "tiff", "png"].contains(&e.to_ascii_lowercase().as_str())
        })
}

/// Looks through the photos of one folder (not its subfolders). Developed versions of RAW files are left out.
pub fn find_series(dir: &Path) -> Result<Vec<Found>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read the folder {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_photo(p))
        .collect();
    paths.sort();
    let keep = without_twins(&paths);
    let shots: Vec<(PathBuf, ShotInfo)> = keep
        .par_iter()
        .filter_map(|&i| Some((paths[i].clone(), shot_info(&paths[i]).ok()?)))
        .collect();
    Ok(group(shots))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(name: &str, sec: u32, time: f64, focal: f64) -> (PathBuf, ShotInfo) {
        (
            PathBuf::from(name),
            ShotInfo {
                camera: "Cam".into(),
                time: Some(time),
                f_number: Some(8.0),
                iso: Some(100.0),
                focal: Some(focal),
                date: format!("2026:05:01 10:{:02}:{:02}", sec / 60, sec % 60),
                ..Default::default()
            },
        )
    }

    #[test]
    fn series_are_found_and_kept_apart() {
        let found = group(vec![
            // A bracket of three, then the same bracket again right away.
            shot("a1", 0, 1.0 / 250.0, 20.0),
            shot("a2", 1, 4.0 / 250.0, 20.0),
            shot("a3", 2, 1.0 / 1000.0, 20.0),
            shot("b1", 4, 1.0 / 250.0, 20.0),
            shot("b2", 5, 1.0 / 60.0, 20.0),
            shot("b3", 6, 1.0 / 1000.0, 20.0),
            // Single photos: too late, another focal length, the same exposure twice, too little difference.
            shot("c", 60, 1.0 / 60.0, 20.0),
            shot("d", 62, 1.0 / 250.0, 35.0),
            shot("e1", 120, 1.0 / 250.0, 20.0),
            shot("e2", 121, 1.0 / 250.0, 20.0),
            shot("f1", 200, 1.0 / 250.0, 20.0),
            shot("f2", 201, 1.0 / 200.0, 20.0),
            // A night bracket with long exposures.
            shot("g1", 300, 2.0, 20.0),
            shot("g2", 303, 8.0, 20.0),
            shot("g3", 313, 0.5, 20.0),
            // Next bracket after a short break.
            shot("h1", 320, 1.0 / 250.0, 20.0),
            shot("h2", 321, 4.0 / 250.0, 20.0),
            shot("i1", 327, 1.0 / 250.0, 20.0),
            shot("i2", 328, 4.0 / 250.0, 20.0),
        ]);
        let names: Vec<Vec<String>> = found
            .iter()
            .map(|f| f.paths.iter().map(|p| p.display().to_string()).collect())
            .collect();
        assert_eq!(
            names,
            [
                vec!["a1", "a2", "a3"],
                vec!["b1", "b2", "b3"],
                vec!["g1", "g2", "g3"],
                vec!["h1", "h2"],
                vec!["i1", "i2"]
            ]
        );
        assert_eq!(found[0].range, (-2.0, 2.0));
    }

    #[test]
    fn photos_without_time_or_exposure_are_skipped() {
        let mut a = shot("a", 0, 1.0 / 250.0, 20.0);
        a.1.date = "0000:00:00 00:00:00".into();
        let mut b = shot("b", 1, 1.0 / 60.0, 20.0);
        b.1.time = None;
        // A manual lens without aperture still counts.
        let mut m: Vec<_> = (0..3)
            .map(|k| shot("m", 50 + k, 0.01 * 4f64.powi(k as i32), 0.0))
            .collect();
        m.iter_mut().for_each(|s| s.1.f_number = Some(0.0));
        assert_eq!(group(m).len(), 1);
        assert!(group(vec![a, b, shot("c", 2, 1.0 / 15.0, 20.0)]).is_empty());
    }
}
