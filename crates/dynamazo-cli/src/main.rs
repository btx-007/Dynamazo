//! Headless Dynamazo: inspect, merge and develop photos.

mod look;

use anyhow::Result;
use azo_core::color::{linear_to_srgb, srgb_to_linear};
use clap::{Parser, Subcommand};
use dynamazo_core::lite::{self, LiteParams, Tile};
use dynamazo_core::Source;
use dynamazo_merge::series::{name, open_single, shot_info};
use dynamazo_merge::{MergeOptions, Series};
use look::Look;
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
    /// List the probable exposure series in a folder
    Find { dir: PathBuf },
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
        /// Also save the merged scene before tone mapping (32-bit .tif or .exr)
        #[arg(long)]
        scene_out: Option<PathBuf>,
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
        #[command(flatten)]
        look: Look,
    },
    /// Develop a single photo (RAW, JPEG, TIFF, PNG, 32-bit TIFF or EXR)
    Apply {
        file: PathBuf,
        /// Result (.tif, .jpg or .png)
        #[arg(short, long)]
        out: PathBuf,
        #[command(flatten)]
        look: Look,
    },
    /// Render a photo exactly as the PhotoCraft plug-in does
    Lite {
        file: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        /// Plug-in parameters as JSON, e.g. '{"look":"10 Heavy Sky","shadows":20}'
        #[arg(long, default_value = "{}")]
        params: String,
        /// Make the saved picture smaller (long side in pixels)
        #[arg(long)]
        size: Option<u32>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Info { files } => files.iter().try_for_each(|f| info(f)),
        Cmd::Find { dir } => {
            let t = Instant::now();
            let found = dynamazo_merge::find::find_series(&dir)?;
            for f in &found {
                let names: Vec<String> = f.paths.iter().map(|p| name(p)).collect();
                println!(
                    "{} | {} photos, {:+.1} to {:+.1} EV | {}",
                    f.date,
                    f.paths.len(),
                    f.range.0,
                    f.range.1,
                    names.join(" ")
                );
            }
            println!(
                "{} series in {:.1} s",
                found.len(),
                t.elapsed().as_secs_f32()
            );
            Ok(())
        }
        Cmd::Merge {
            files,
            out,
            reference_out,
            scene_out,
            ev,
            no_align,
            no_ghosts,
            ghost_strength,
            red_cyan,
            blue_yellow,
            look,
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
            println!("merged in {:.1} s", t.elapsed().as_secs_f32());
            look.finish(&m.image, Source::Scene, &out)?;
            if let Some(p) = &reference_out {
                look.save(p, &m.reference)?;
            }
            if let Some(p) = &scene_out {
                azo_io::save_float(p, &m.image)?;
                println!("scene saved to {}", p.display());
            }
            Ok(())
        }
        Cmd::Apply { file, out, look } => {
            let (img, raw) = open_single(&file)?;
            let source = if raw { Source::Scene } else { Source::Photo };
            look.finish(&img, source, &out)
        }
        Cmd::Lite {
            file,
            out,
            params,
            size,
        } => {
            let p: LiteParams = serde_json::from_str(&params)?;
            let img = open_single(&file)?.0;
            let mut buf: Vec<f32> = img
                .data
                .iter()
                .flatten()
                .map(|&v| linear_to_srgb(v))
                .collect();
            lite::render_tile(&mut buf, 3, true, &Tile::whole(img.w, img.h), &p)
                .map_err(|e| anyhow::anyhow!("cannot render: {e:?}"))?;
            let mut res = img;
            for (d, s) in res.data.iter_mut().zip(buf.as_chunks::<3>().0) {
                *d = s.map(srgb_to_linear);
            }
            let res = res.downscale_to(size.unwrap_or(u32::MAX));
            azo_io::save(&out, &res, azo_io::SaveOptions::default())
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
