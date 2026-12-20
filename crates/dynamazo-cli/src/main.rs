//! Headless Dynamazo: inspect and merge exposure series.

use anyhow::Result;
use azo_core::image::ImageF32;
use azo_io::SaveOptions;
use clap::{Parser, Subcommand};
use dynamazo_merge::series::{name, shot_info};
use dynamazo_merge::{MergeOptions, Series};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(version, about = "Merge differently exposed photos into one picture")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show camera, exposure and time of photos
    Info {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Merge 2 to 9 photos of one scene
    Merge {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Result (.tif, .jpg or .png)
        #[arg(short, long)]
        out: PathBuf,
        /// Also save the middle exposure on its own, for comparing
        #[arg(long)]
        reference_out: Option<PathBuf>,
        /// Exposure of each photo in EV, in the order of the files (e.g. 0,-2,2)
        #[arg(long, value_delimiter = ',', allow_hyphen_values = true)]
        ev: Option<Vec<f64>>,
        /// Do not align the photos
        #[arg(long)]
        no_align: bool,
        /// Keep things that moved between the photos
        #[arg(long)]
        no_ghosts: bool,
        /// Ghost reduction strength, 20 to 100 %
        #[arg(long, default_value_t = 100.0)]
        ghost_strength: f32,
        /// Correct red or cyan colour fringes, -100 to 100
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        red_cyan: f32,
        /// Correct blue or yellow colour fringes, -100 to 100
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        blue_yellow: f32,
        /// Tone compression, -100 to 100
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        tone_compression: f32,
        /// Make the saved pictures smaller (long side in pixels)
        #[arg(long)]
        size: Option<u32>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Info { files } => files.iter().try_for_each(|f| info(f)),
        Cmd::Merge {
            files,
            out,
            reference_out,
            ev,
            no_align,
            no_ghosts,
            ghost_strength,
            red_cyan,
            blue_yellow,
            tone_compression,
            size,
        } => {
            let t = Instant::now();
            let series = Series::open(&files, ev.as_deref())?;
            let m = series.merge(&MergeOptions {
                align: !no_align,
                ghosts: !no_ghosts,
                ghost_strength,
                red_cyan,
                blue_yellow,
            })?;
            for (s, u) in series.shots.iter().zip(&m.used).filter(|(_, u)| u.included) {
                let (dx, dy, turn) = u.transform.summary();
                println!(
                    "{}: {:+.2} EV (measured {:+.2}), shift {dx:+.1} {dy:+.1} px, rotation {turn:+.2}°{}, moved {:.1} %",
                    name(&s.path),
                    s.ev,
                    u.exposure.log2(),
                    if u.fine { "" } else { " (coarse)" },
                    u.moved * 100.0
                );
            }
            for w in series.warnings.iter().chain(&m.warnings) {
                println!("Warning: {w}");
            }
            let merged = t.elapsed().as_secs_f32();
            let (pic, st) = dynamazo_core::tone::compress(&m.image, tone_compression);
            println!(
                "{} × {} px, range {:.1} EV, merged in {merged:.1} s, tones in {:.1} s",
                pic.w,
                pic.h,
                st.high - st.low,
                t.elapsed().as_secs_f32() - merged
            );
            let save = |p: &Path, img: &ImageF32| {
                let img = img.downscale_to(size.unwrap_or(u32::MAX));
                azo_io::save(p, &img, SaveOptions::default())
            };
            save(&out, &pic)?;
            if let Some(p) = &reference_out {
                save(p, &m.reference)?;
            }
            Ok(())
        }
    }
}

fn info(f: &Path) -> Result<()> {
    let i = shot_info(f)?;
    let show = |v: Option<f64>| v.map_or("?".into(), |v| format!("{v}"));
    let time = i.time.map_or("?".into(), |t| {
        if t < 0.5 && t > 0.0 {
            format!("1/{:.0}", 1.0 / t)
        } else {
            format!("{t}")
        }
    });
    println!(
        "{}: {} | {} | {time} s  f/{}  ISO {}  {} mm | {}",
        name(f),
        i.camera,
        i.lens,
        show(i.f_number),
        show(i.iso),
        show(i.focal),
        i.date
    );
    Ok(())
}
