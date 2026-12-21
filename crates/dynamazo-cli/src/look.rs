//! The develop settings on the command line.

use anyhow::Result;
use azo_core::image::ImageF32;
use azo_io::SaveOptions;
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::Args;
use dynamazo_core::presets::{Preset, PRESETS};
use dynamazo_core::{render, Depth, Detail, Develop, Drama, Layers, Source};
use std::path::{Path, PathBuf};
use std::time::Instant;

macro_rules! menu {
    ($t:ident) => {
        PossibleValuesParser::new($t::ALL.iter().map(|v| v.key()))
            .map(|s| $t::from_key(&s).unwrap_or_default())
    };
}

/// Sliders run from -100 to 100 unless noted.
#[derive(Args)]
pub struct Look {
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    tone_compression: f32,
    /// 0 to 100
    #[arg(long, default_value_t = 50.0)]
    method_strength: f32,
    /// Share of the compression that keeps local contrast
    #[arg(long, default_value = "normal", value_parser = menu!(Depth))]
    depth: Depth,
    /// Strength of structures
    #[arg(long, default_value = "natural", value_parser = menu!(Detail))]
    detail: Detail,
    /// Mood
    #[arg(long, default_value = "natural", value_parser = menu!(Drama))]
    drama: Drama,
    /// 100 = 4 EV
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    exposure: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    shadows: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    highlights: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    contrast: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    blacks: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    whites: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    structure: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    saturation: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    temperature: f32,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    tint: f32,
    /// Make the saved pictures smaller (long side in pixels)
    #[arg(long)]
    size: Option<u32>,
    /// Start from a built-in preset (number or name); the sliders above are then ignored
    #[arg(long)]
    preset: Option<String>,
    /// More settings as text, e.g. "grad_upper=-40, vignette=-20"
    #[arg(long, allow_hyphen_values = true)]
    set: Option<String>,
    /// Also save one picture per menu choice into this folder, for comparing
    #[arg(long)]
    each_option: Option<PathBuf>,
    /// Also save one picture per built-in preset into this folder
    #[arg(long)]
    each_preset: Option<PathBuf>,
}

impl Look {
    fn settings(&self) -> Result<Develop> {
        let mut s = match &self.preset {
            Some(p) => find_preset(p)?.settings(),
            None => self.sliders(),
        };
        if let Some(text) = &self.set {
            s.apply_text(text).map_err(anyhow::Error::msg)?;
        }
        Ok(s)
    }

    fn sliders(&self) -> Develop {
        Develop {
            tone_compression: self.tone_compression,
            method_strength: self.method_strength,
            depth: self.depth,
            detail: self.detail,
            drama: self.drama,
            exposure: self.exposure,
            shadows: self.shadows,
            highlights: self.highlights,
            contrast: self.contrast,
            blacks: self.blacks,
            whites: self.whites,
            structure: self.structure,
            saturation: self.saturation,
            temperature: self.temperature,
            tint: self.tint,
            ..Develop::default()
        }
    }

    pub fn save(&self, path: &Path, img: &ImageF32) -> Result<()> {
        let img = img.downscale_to(self.size.unwrap_or(u32::MAX));
        azo_io::save(path, &img, SaveOptions::default())
    }

    /// Develops and saves.
    pub fn finish(&self, scene: &ImageF32, source: Source, out: &Path) -> Result<()> {
        let t = Instant::now();
        let set = self.settings()?;
        let layers = Layers::new(scene, source, &set, None);
        let pic = render(scene, &layers, &set);
        println!(
            "{} × {} px, range {:.1} EV, tones in {:.1} s",
            pic.w,
            pic.h,
            layers.stats.high - layers.stats.low,
            t.elapsed().as_secs_f32()
        );
        self.save(out, &pic)?;
        if let Some(dir) = &self.each_preset {
            std::fs::create_dir_all(dir)?;
            for p in PRESETS {
                let s = p.settings();
                let l = Layers::new(scene, source, &s, Some(layers.stats));
                self.save(
                    &dir.join(format!("{}.png", p.label())),
                    &render(scene, &l, &s),
                )?;
            }
        }
        let Some(dir) = &self.each_option else {
            return Ok(());
        };
        std::fs::create_dir_all(dir)?;
        let mut all = Vec::new();
        for &depth in Depth::ALL {
            all.push((
                format!("depth-{}", depth.key()),
                Develop {
                    depth,
                    ..set.clone()
                },
            ));
        }
        for &detail in Detail::ALL {
            all.push((
                format!("detail-{}", detail.key()),
                Develop {
                    detail,
                    ..set.clone()
                },
            ));
        }
        for &drama in Drama::ALL {
            all.push((
                format!("drama-{}", drama.key()),
                Develop {
                    drama,
                    ..set.clone()
                },
            ));
        }
        for tone_compression in [-100.0, 0.0, 100.0] {
            all.push((
                format!("compression-{tone_compression}"),
                Develop {
                    tone_compression,
                    ..set.clone()
                },
            ));
        }
        for (name, s) in all {
            self.save(
                &dir.join(format!("{name}.png")),
                &render(scene, &layers, &s),
            )?;
        }
        Ok(())
    }
}

/// A built-in preset by number ("7") or name ("Golden Hour", any case).
fn find_preset(key: &str) -> Result<&'static Preset> {
    let k = key.trim().to_lowercase();
    PRESETS
        .iter()
        .find(|p| k.parse::<u8>().ok() == Some(p.number) || p.name.to_lowercase() == k)
        .ok_or_else(|| anyhow::anyhow!("no preset called {key}"))
}
