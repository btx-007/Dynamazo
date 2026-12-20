//! Every develop setting with its range and default.

/// All sliders except Method Strength.
pub const SLIDER: (f32, f32) = (-100.0, 100.0);
pub const STRENGTH: (f32, f32) = (0.0, 100.0);
/// Exposure at slider value 100, in EV.
pub const EXPOSURE_EV: f32 = 4.0;

macro_rules! choice {
    ($(#[$doc:meta])* $name:ident, $default:ident: $($item:ident $key:literal),+) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Copy, Debug, PartialEq)]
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
        self
    }
}
