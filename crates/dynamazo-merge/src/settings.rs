//! Every merge setting with its range and default.

/// Ghost reduction strength in %.
pub const GHOST_STRENGTH_RANGE: (f32, f32) = (20.0, 100.0);
/// Fringe sliders Red/Cyan and Blue/Yellow.
pub const FRINGE_RANGE: (f32, f32) = (-100.0, 100.0);
/// Change of size of a colour at slider value 100 *(tune)*.
pub const FRINGE_SCALE: f64 = 0.002;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MergeOptions {
    /// Line up photos taken without a tripod.
    pub align: bool,
    /// Remove things that moved between the photos.
    pub ghosts: bool,
    /// 20..100 %; higher values also remove weaker differences.
    pub ghost_strength: f32,
    /// Enlarges (+) or shrinks (-) the red picture.
    pub red_cyan: f32,
    /// Enlarges (+) or shrinks (-) the blue picture.
    pub blue_yellow: f32,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            align: true,
            ghosts: true,
            ghost_strength: 100.0,
            red_cyan: 0.0,
            blue_yellow: 0.0,
        }
    }
}

impl MergeOptions {
    pub fn clamped(self) -> Self {
        let c = |v: f32, r: (f32, f32)| {
            if v.is_finite() {
                v.clamp(r.0, r.1)
            } else {
                r.1
            }
        };
        Self {
            ghost_strength: c(self.ghost_strength, GHOST_STRENGTH_RANGE),
            red_cyan: c(self.red_cyan, FRINGE_RANGE),
            blue_yellow: c(self.blue_yellow, FRINGE_RANGE),
            ..self
        }
    }

    /// Size factors of red, green and blue when reading a photo.
    pub fn color_scale(&self) -> [f64; 3] {
        let s = |v: f32| 1.0 - v as f64 / 100.0 * FRINGE_SCALE;
        [s(self.red_cyan), 1.0, s(self.blue_yellow)]
    }
}
