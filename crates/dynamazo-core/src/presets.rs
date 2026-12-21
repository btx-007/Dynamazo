//! The 32 built-in presets (BUILD_PLAN §7) and the preset file format.
//!
//! A recipe changes the default settings with the text of [`Develop::apply_text`]. Names and recipes are our
//! own; each was judged on several of the user's series (`docs/tuning.md`).

use crate::settings::Develop;
use alloc::format;
use alloc::string::String;
use serde::{Deserialize, Serialize};

/// Built-in categories with their fixed keys, in the order the app lists them.
pub const CATEGORIES: [&str; 6] = [
    "natural",
    "landscape",
    "architecture",
    "dramatic",
    "interior",
    "artistic",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub number: u8,
    pub name: &'static str,
    pub category: &'static str,
    pub recipe: &'static str,
}

impl Preset {
    /// "01 Balanced".
    pub fn label(&self) -> String {
        format!("{:02} {}", self.number, self.name)
    }

    pub fn settings(&self) -> Develop {
        let mut s = Develop::default();
        // The table is checked by a test, so a recipe never fails here.
        let _ = s.apply_text(self.recipe);
        s
    }
}

macro_rules! presets {
    ($($n:literal $name:literal $cat:literal $recipe:literal),+ $(,)?) => {
        &[$(Preset { number: $n, name: $name, category: $cat, recipe: $recipe }),+]
    };
}

pub const PRESETS: &[Preset] = presets![
    1 "Balanced" "natural" "structure=10, vignette=-10",
    2 "Soft Light" "natural" "depth=subtle, detail=soft, contrast=-10, highlights=-10",
    3 "True to Scene" "natural" "depth=subtle, method_strength=30, tone_compression=-20",
    4 "Open Shadows" "natural" "shadows=40, blacks=10",
    5 "Gentle Contrast" "natural" "drama=deep, method_strength=40, contrast=15, shadows=10",
    6 "Bright Day" "natural" "exposure=8, whites=15, highlights=-15, saturation=10",
    7 "Evening Calm" "natural" "drama=flat, contrast=-10, temperature=15, saturation=-5, vignette=-15",
    8 "Quiet Colour" "natural" "detail=clear, contrast=5, saturation=-30",
    9 "Mountain Air" "landscape" "detail=clear, structure=20, highlights=-20, temperature=-5, saturation=10",
    10 "Heavy Sky" "landscape" "detail=clear, saturation=10, grad_upper=-40, grad_blend=60",
    11 "Golden Hour" "landscape" "drama=deep, shadows=10, temperature=20, saturation=15, grad_upper=-15, vignette=-10",
    12 "Forest Floor" "landscape" "detail=rich, shadows=30, tint=-5, saturation=10",
    13 "Coastline" "landscape" "detail=clear, whites=10, temperature=-10, saturation=15, grad_upper=-20",
    14 "Stormy" "landscape" "drama=moody, detail=rich, shadows=15, saturation=-15, grad_upper=-40",
    15 "Wide Valley" "landscape" "depth=strong, detail=clear, tone_compression=30, structure=15",
    16 "Stone and Glass" "architecture" "detail=clear, structure=25, contrast=10, saturation=-10",
    17 "Facade" "architecture" "depth=strong, detail=rich, structure=35",
    18 "City Lights" "architecture" "depth=strong, drama=crisp, tone_compression=20, blacks=-15, saturation=15",
    19 "Concrete" "architecture" "detail=rich, drama=crisp, saturation=-50",
    20 "Street Canyon" "architecture" "depth=strong, drama=deep, shadows=35, vignette=-25",
    21 "Thundercloud" "dramatic" "drama=moody, detail=gritty, saturation=-10, grad_upper=-40",
    22 "Hard Light" "dramatic" "drama=crisp, detail=rich, method_strength=70, contrast=25",
    23 "Night Shade" "dramatic" "drama=moody, exposure=-8, saturation=-20, vignette=-30",
    24 "Iron" "dramatic" "drama=rough, detail=gritty, method_strength=75, saturation=-60",
    25 "Ember" "dramatic" "drama=deep, contrast=15, temperature=25, saturation=20, vignette=-25",
    26 "Full Force" "dramatic" "depth=strong, detail=gritty, drama=rough, method_strength=90, tone_compression=40",
    27 "Window Light" "interior" "depth=strong, tone_compression=40, shadows=30, highlights=-30",
    28 "Warm Room" "interior" "detail=soft, shadows=25, temperature=20",
    29 "Hall" "interior" "depth=strong, detail=clear, structure=15, whites=10, temperature=-5",
    30 "Brushwork" "artistic" "detail=gritty, drama=flat, method_strength=80, structure=40, saturation=30",
    31 "Faded Print" "artistic" "contrast=-10, temperature=10, saturation=-25, curve=0:0.08 1:0.95",
    32 "Split Light" "artistic" "drama=deep, curve_blue=0:0.03 0.5:0.49 1:0.96",
];

/// The preset applied to a new merge.
pub fn first() -> &'static Preset {
    &PRESETS[0]
}

/// Value of the `format` field of a preset file.
pub const FORMAT: &str = "dynamazo-preset";
pub const VERSION: u32 = 1;

/// A saved or exported preset (`*.dynpreset`, JSON).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresetFile {
    pub format: String,
    pub version: u32,
    pub id: String,
    pub name: String,
    pub settings: Develop,
}

impl PresetFile {
    pub fn new(id: String, name: String, settings: Develop) -> Self {
        Self {
            format: FORMAT.into(),
            version: VERSION,
            id,
            name,
            settings,
        }
    }

    /// The format tag is right and this build reads the version.
    pub fn is_supported(&self) -> bool {
        self.format == FORMAT && (1..=VERSION).contains(&self.version)
    }

    /// The settings, every value inside its range.
    pub fn settings(&self) -> Develop {
        self.settings.clone().clamped()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_complete_and_every_recipe_works() {
        assert_eq!(PRESETS.len(), 32);
        let want = [8, 7, 5, 6, 3, 3];
        for (cat, n) in CATEGORIES.iter().zip(want) {
            assert_eq!(
                PRESETS.iter().filter(|p| p.category == *cat).count(),
                n,
                "{cat}"
            );
        }
        let mut names = alloc::vec::Vec::new();
        for (i, p) in PRESETS.iter().enumerate() {
            assert_eq!(p.number as usize, i + 1);
            let mut s = Develop::default();
            s.apply_text(p.recipe)
                .unwrap_or_else(|e| panic!("{}: {e}", p.name));
            assert_ne!(s, Develop::default(), "{} changes nothing", p.name);
            assert!(!names.contains(&p.name), "{} twice", p.name);
            names.push(p.name);
        }
        assert_eq!(first().label(), "01 Balanced");
    }

    #[test]
    fn a_preset_file_round_trip() {
        let f = PresetFile::new("u-1".into(), "Mine".into(), PRESETS[13].settings());
        let json = serde_json::to_string_pretty(&f).unwrap();
        let back: PresetFile = serde_json::from_str(&json).unwrap();
        assert!(back.is_supported());
        assert_eq!(back.settings(), PRESETS[13].settings());
        let other = PresetFile {
            format: "other".into(),
            ..back
        };
        assert!(!other.is_supported());
    }
}
