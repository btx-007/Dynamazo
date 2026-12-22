//! Every develop setting with its range and default.

use alloc::format;
use alloc::string::String;
pub use azo_core::settings::{CurveChannel, Curves, Levels, Range};
use azo_core::settings::{
    LEVELS_HIGHLIGHTS_RANGE, LEVELS_MIDTONES_RANGE, LEVELS_SHADOWS_RANGE, VIGNETTE_AMOUNT_RANGE,
    VIGNETTE_CENTER_RANGE, VIGNETTE_SHAPE_RANGE, VIGNETTE_SIZE_RANGE,
};
use serde::{Deserialize, Serialize};

/// All sliders except Method Strength.
pub const SLIDER: (f32, f32) = (-100.0, 100.0);
pub const STRENGTH: (f32, f32) = (0.0, 100.0);
/// The sliders of a local adjustment: changes added to the global ones.
pub const LOCAL: Range = Range::new(-100.0, 100.0, 0.0);
/// The plug-in's Strength: opacity of the result over the original, %.
pub const LITE_STRENGTH: Range = Range::new(0.0, 100.0, 100.0);
/// The plug-in's sliders: changes added to the look's values.
pub const LITE_ADJUST: Range = Range::new(-100.0, 100.0, 0.0);
/// Exposure at slider value 100, in EV.
pub const EXPOSURE_EV: f32 = 4.0;
/// Graduated filter: Upper and Lower (100 = 2 EV), Blend, Shift and Rotation.
pub const GRAD: (f32, f32) = (-100.0, 100.0);
pub const GRAD_EV: f32 = 2.0;
pub const BLEND: Range = Range::new(0.0, 100.0, 50.0);
pub const SHIFT: Range = Range::new(-100.0, 100.0, 0.0);
pub const ROTATION: Range = Range::new(-180.0, 180.0, 0.0);
/// Vignette ranges come from the shared engine, so all apps behave alike.
pub const VIGNETTE_AMOUNT: Range = VIGNETTE_AMOUNT_RANGE;
pub const VIGNETTE_SIZE: Range = VIGNETTE_SIZE_RANGE;
pub const VIGNETTE_SHAPE: Range = VIGNETTE_SHAPE_RANGE;
pub const VIGNETTE_CENTER: Range = VIGNETTE_CENTER_RANGE;
pub const LEVELS_SHADOWS: Range = LEVELS_SHADOWS_RANGE;
pub const LEVELS_MIDTONES: Range = LEVELS_MIDTONES_RANGE;
pub const LEVELS_HIGHLIGHTS: Range = LEVELS_HIGHLIGHTS_RANGE;

macro_rules! choice {
    ($(#[$doc:meta])* $name:ident, $default:ident: $($item:ident $key:literal),+) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name { $($item),+ }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$item),+];
            /// Fixed lower-case name for files and the command line.
            pub fn key(self) -> &'static str {
                match self { $(Self::$item => $key),+ }
            }
            pub fn from_key(key: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.key() == key)
            }
        }
        impl Default for $name {
            fn default() -> Self { Self::$default }
        }
    };
}

choice!(
    /// How much of the compression works locally, which keeps the contrast inside bright and dark areas.
    Depth, Normal: Off "off", Subtle "subtle", Normal "normal", Strong "strong");
choice!(
    /// Strength of fine, medium and large structures.
    Detail, Natural: Soft "soft", Natural "natural", Clear "clear", Rich "rich", Gritty "gritty");
choice!(
    /// Mood: contrast of the middle tones and weight of the shadows.
    Drama, Natural: Flat "flat", Natural "natural", Deep "deep", Moody "moody", Crisp "crisp", Rough "rough");

/// Graduated filter: an exposure change above and below a soft, turnable edge.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Graduated {
    pub upper: f32,
    pub lower: f32,
    pub blend: f32,
    pub shift: f32,
    pub rotation: f32,
}

impl Default for Graduated {
    fn default() -> Self {
        Self {
            upper: 0.0,
            lower: 0.0,
            blend: BLEND.default,
            shift: SHIFT.default,
            rotation: ROTATION.default,
        }
    }
}

impl Graduated {
    pub fn is_off(&self) -> bool {
        self.upper == 0.0 && self.lower == 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vignette {
    /// Negative darkens the edges.
    pub amount: f32,
    pub size: f32,
    /// 0 round, 100 nearly rectangular.
    pub shape: f32,
    /// Centre as fractions of width and height.
    pub center: [f32; 2],
}

impl Default for Vignette {
    fn default() -> Self {
        Self {
            amount: VIGNETTE_AMOUNT.default,
            size: VIGNETTE_SIZE.default,
            shape: VIGNETTE_SHAPE.default,
            center: [VIGNETTE_CENTER.default; 2],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Develop {
    pub tone_compression: f32,
    pub method_strength: f32,
    pub depth: Depth,
    pub detail: Detail,
    pub drama: Drama,
    pub exposure: f32,
    pub shadows: f32,
    pub highlights: f32,
    pub contrast: f32,
    pub blacks: f32,
    pub whites: f32,
    pub structure: f32,
    pub saturation: f32,
    pub temperature: f32,
    pub tint: f32,
    pub graduated: Graduated,
    pub vignette: Vignette,
    pub levels: Levels,
    pub curves: Curves,
    /// Local adjustments (control points, lines, polygons, range and AI masks).
    pub local: crate::local::Locals,
}

impl Default for Develop {
    fn default() -> Self {
        Self {
            tone_compression: 0.0,
            method_strength: 50.0,
            depth: Depth::default(),
            detail: Detail::default(),
            drama: Drama::default(),
            exposure: 0.0,
            shadows: 0.0,
            highlights: 0.0,
            contrast: 0.0,
            blacks: 0.0,
            whites: 0.0,
            structure: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            tint: 0.0,
            graduated: Graduated::default(),
            vignette: Vignette::default(),
            levels: Levels::default(),
            curves: Curves::default(),
            local: Default::default(),
        }
    }
}

impl Develop {
    /// Every value inside its range; anything that is not a number becomes the default.
    pub fn clamped(mut self) -> Self {
        let fix = |v: &mut f32, r: (f32, f32), d: f32| {
            *v = if v.is_finite() { v.clamp(r.0, r.1) } else { d };
        };
        let strength = Self::default().method_strength;
        fix(&mut self.method_strength, STRENGTH, strength);
        for v in [
            &mut self.tone_compression,
            &mut self.exposure,
            &mut self.shadows,
            &mut self.highlights,
            &mut self.contrast,
            &mut self.blacks,
            &mut self.whites,
            &mut self.structure,
            &mut self.saturation,
            &mut self.temperature,
            &mut self.tint,
        ] {
            fix(v, SLIDER, 0.0);
        }
        let g = &mut self.graduated;
        fix(&mut g.upper, GRAD, 0.0);
        fix(&mut g.lower, GRAD, 0.0);
        for (v, r) in [
            (&mut g.blend, BLEND),
            (&mut g.shift, SHIFT),
            (&mut g.rotation, ROTATION),
        ] {
            fix(v, (r.min, r.max), r.default);
        }
        let v = &mut self.vignette;
        let [cx, cy] = &mut v.center;
        for (v, r) in [
            (&mut v.amount, VIGNETTE_AMOUNT),
            (&mut v.size, VIGNETTE_SIZE),
            (&mut v.shape, VIGNETTE_SHAPE),
            (cx, VIGNETTE_CENTER),
            (cy, VIGNETTE_CENTER),
        ] {
            fix(v, (r.min, r.max), r.default);
        }
        let l = &mut self.levels;
        for (v, r) in [
            (&mut l.shadows, LEVELS_SHADOWS),
            (&mut l.midtones, LEVELS_MIDTONES),
            (&mut l.highlights, LEVELS_HIGHLIGHTS),
        ] {
            fix(v, (r.min, r.max), r.default);
        }
        for a in &mut self.local.list {
            a.clamp();
        }
        self
    }

    /// Changes settings from text such as `drama=moody, exposure=20, grad_upper=-40`. Used by presets, the
    /// command line and the screenshot mode.
    pub fn apply_text(&mut self, text: &str) -> Result<(), String> {
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = part
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim()))
                .ok_or(format!("no value in {part}"))?;
            let num = || v.parse::<f32>().map_err(|_| format!("not a number: {v}"));
            let bad = || format!("unknown value: {part}");
            match k {
                "depth" => self.depth = Depth::from_key(v).ok_or_else(bad)?,
                "detail" => self.detail = Detail::from_key(v).ok_or_else(bad)?,
                "drama" => self.drama = Drama::from_key(v).ok_or_else(bad)?,
                "curve" => self.curves.rgb = points(v).ok_or_else(bad)?,
                "curve_red" => self.curves.red = points(v).ok_or_else(bad)?,
                "curve_green" => self.curves.green = points(v).ok_or_else(bad)?,
                "curve_blue" => self.curves.blue = points(v).ok_or_else(bad)?,
                _ => *self.number(k).ok_or(format!("unknown setting: {k}"))? = num()?,
            }
        }
        *self = self.clone().clamped();
        Ok(())
    }

    /// The number a text key names.
    fn number(&mut self, key: &str) -> Option<&mut f32> {
        Some(match key {
            "tone_compression" => &mut self.tone_compression,
            "method_strength" => &mut self.method_strength,
            "exposure" => &mut self.exposure,
            "shadows" => &mut self.shadows,
            "highlights" => &mut self.highlights,
            "contrast" => &mut self.contrast,
            "blacks" => &mut self.blacks,
            "whites" => &mut self.whites,
            "structure" => &mut self.structure,
            "saturation" => &mut self.saturation,
            "temperature" => &mut self.temperature,
            "tint" => &mut self.tint,
            "grad_upper" => &mut self.graduated.upper,
            "grad_lower" => &mut self.graduated.lower,
            "grad_blend" => &mut self.graduated.blend,
            "grad_shift" => &mut self.graduated.shift,
            "grad_rotation" => &mut self.graduated.rotation,
            "vignette" => &mut self.vignette.amount,
            "vignette_size" => &mut self.vignette.size,
            "vignette_shape" => &mut self.vignette.shape,
            "levels_shadows" => &mut self.levels.shadows,
            "levels_midtones" => &mut self.levels.midtones,
            "levels_highlights" => &mut self.levels.highlights,
            _ => return None,
        })
    }
}

/// Curve points written as `x:y x:y …` in 0..1.
fn points(v: &str) -> Option<alloc::vec::Vec<[f32; 2]>> {
    let mut p = alloc::vec::Vec::new();
    for pair in v.split_whitespace() {
        let (x, y) = pair.split_once(':')?;
        p.push([x.parse().ok()?, y.parse().ok()?]);
    }
    (p.len() >= 2).then_some(p)
}
