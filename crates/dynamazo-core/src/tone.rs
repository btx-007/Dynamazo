//! Scene light → picture.
//!
//! Brightness is handled in EV. Edge-preserving filters split it into a smooth base and three sizes of detail.
//! One curve compresses the base and carries the tonality sliders; details are added back with their own
//! strength. A display curve with toe and shoulder ends the chain. Colours follow the brightness.

use crate::local::{self as loc, Fields};
use crate::settings::{Depth, Detail, Develop, Drama, EXPOSURE_EV, GRAD_EV};
use alloc::vec::Vec;
use azo_core::blur::{guided_filter, radius_px};
use azo_core::color::{linear_to_oklab, linear_to_srgb, luma709, oklab_to_linear, srgb_to_linear};
use azo_core::filters::curves::CurveLut;
use azo_core::filters::vignette::{VignetteMap, VignetteParams};
use azo_core::filters::Canvas;
use azo_core::image::{GrayF32, ImageF32, Region};
use azo_core::math::{clamp01, cosf, expf, powf, smooth, sqrtf};
use azo_core::par;
use azo_core::settings::curve_is_identity;
use azo_core::tables::PowFixed;

/// Smallest light value that is told apart from black.
const FLOOR: f32 = 1.0 / 4096.0;
/// Sizes of fine, medium and large details, % of the short side *(tune)*.
pub(crate) const RADII: [f32; 3] = [0.4, 2.0, 8.0];
/// Edges stronger than about the square root of this many EV² stay in the base *(tune)*.
pub(crate) const EDGE: f32 = 0.15;
/// Brightness range of the base that fits a picture, in EV *(tune)*.
const TARGET: f32 = 6.2;
/// Middle grey of the picture.
const GREY: f32 = 0.18;
/// log2 brightness a well exposed middle exposure has on average *(tune)*.
const USUAL_KEY: f32 = -3.3;
/// How far unusually dark or bright scenes are moved to middle grey *(tune)*.
const ADAPT: f32 = 0.65;
/// Contrast of the display curve for scene light. The second value is the most it may rise to so that pictures
/// without bright tones still reach white *(tune)*.
const CONTRAST: (f32, f32) = (1.3, 1.55);
/// Brightness the brightest base tone gets at least; the rest up to white is for small highlights *(tune)*.
const TOP: f32 = 0.8;
/// Colourfulness of scene light before the contrast correction *(tune)*.
const COLOR: f32 = 1.1;
/// Colourfulness follows the overall contrast with this exponent *(tune)*.
const COLOR_FOLLOW: f32 = 0.4;
/// Extra strength of details levels off at these many EV, which keeps rims off edges *(tune)*.
const DETAIL_LIMIT: [f32; 3] = [0.5, 0.5, 0.6];
/// Extra detail fades out towards this log2 brightness, where noise lives *(tune)*.
const NOISE: (f32, f32) = (-11.0, -8.0);

/// log2 of a positive, normal number (error below 3e-6 EV for −14..14 EV). Much cheaper than the library's.
#[inline]
fn log2(v: f32) -> f32 {
    // Mantissa in √½..√2, exponent beside it.
    const HALF_ROOT: u32 = 0x3f35_04f3;
    let b = v.to_bits().wrapping_sub(HALF_ROOT);
    let e = (b as i32) >> 23;
    let m = f32::from_bits((b & 0x007f_ffff) + HALF_ROOT);
    let t = (m - 1.0) / (m + 1.0);
    let q = t * t;
    let series = t * (2.0 + q * (2.0 / 3.0 + q * (2.0 / 5.0 + q * (2.0 / 7.0))));
    e as f32 + series * core::f32::consts::LOG2_E
}

/// 2 to the power `v` (relative error below 1e-6), for `v` within ±125.
#[inline]
fn exp2(v: f32) -> f32 {
    let v = v.clamp(-125.0, 125.0);
    let i = (v + 126.5) as i32 - 126;
    let u = (v - i as f32) * core::f32::consts::LN_2;
    let p = 1.0
        + u * (1.0
            + u * (0.5 + u * (1.0 / 6.0 + u * (1.0 / 24.0 + u * (1.0 / 120.0 + u / 720.0)))));
    p * f32::from_bits(((i + 127) as u32) << 23)
}

/// What the numbers in the image mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Light of the scene, from RAW files or a merge. It needs a display curve.
    Scene,
    /// A finished photo. It stays as it is unless a setting asks for a change.
    Photo,
}

/// Measured once on the whole picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneStats {
    /// log2 brightness that becomes middle grey.
    pub anchor: f32,
    /// Darkest and brightest base tones in EV around the anchor.
    pub low: f32,
    pub high: f32,
}

/// The picture split into base and details. Depends on the scene, Temperature and Tint only, so an editor can
/// keep it while other sliders move.
pub struct Layers {
    /// log2 brightness.
    x: GrayF32,
    /// `x` smoothed at the three sizes; the last one is the base.
    smooth: [GrayF32; 3],
    pub stats: SceneStats,
    source: Source,
    gains: [f32; 3],
}

/// Channel factors for Temperature (+ warmer) and Tint (+ magenta); grey keeps its brightness.
pub(crate) fn white_balance(s: &Develop) -> [f32; 3] {
    wb_gains(s.temperature / 100.0, s.tint / 100.0)
}

/// Channel gains of temperature `t` and tint `m` (-1..1), normalised so brightness stays.
#[inline]
fn wb_gains(t: f32, m: f32) -> [f32; 3] {
    if t == 0.0 && m == 0.0 {
        return [1.0; 3];
    }
    let g = [exp2(0.4 * t), exp2(-0.3 * m), exp2(-0.5 * t)];
    let l = luma709(g);
    g.map(|v| v / l)
}

fn percentile(sorted: &[f32], p: f32) -> f32 {
    sorted[((sorted.len() - 1) as f32 * p) as usize]
}

impl Layers {
    /// `stats` from the full picture may be given for a smaller preview.
    pub fn new(scene: &ImageF32, source: Source, set: &Develop, stats: Option<SceneStats>) -> Self {
        let gains = white_balance(&set.clone().clamped());
        let mut x = GrayF32::new(scene.w, scene.h);
        par::for_each_chunk_mut(&mut x.data, |start, chunk| {
            for (v, p) in chunk.iter_mut().zip(&scene.data[start..]) {
                *v = log_light(*p, gains);
            }
        });
        let smooth = RADII.map(|r| {
            let r = radius_px(r, scene.w, scene.h).max(1.0) as usize;
            guided_filter(&x, &x, r, EDGE)
        });
        let stats = stats.unwrap_or_else(|| measure(&x, &smooth[2], source));
        Self {
            x,
            smooth,
            stats,
            source,
            gains,
        }
    }
}

impl Layers {
    /// Ready-made parts for a finished photo that is rendered in tiles.
    pub(crate) fn of_tile(x: GrayF32, smooth: [GrayF32; 3], gains: [f32; 3]) -> Self {
        Self {
            x,
            smooth,
            stats: photo_stats(),
            source: Source::Photo,
            gains,
        }
    }
}

/// log2 brightness of a linear pixel after white balance.
#[inline]
pub(crate) fn log_light(p: [f32; 3], gains: [f32; 3]) -> f32 {
    let l = luma709([p[0] * gains[0], p[1] * gains[1], p[2] * gains[2]]);
    log2(l.max(0.0) + FLOOR)
}

/// Fixed numbers for a finished photo that cannot be measured as a whole (the plug-in's tiles): its tones
/// reach from white down to exactly the range that fits, so no setting means no change.
fn photo_stats() -> SceneStats {
    let anchor = log2(GREY + FLOOR);
    let high = log2(1.0 + FLOOR) - anchor;
    SceneStats {
        anchor,
        low: high - TARGET,
        high,
    }
}

fn measure(x: &GrayF32, base: &GrayF32, source: Source) -> SceneStats {
    let step = (x.data.len() / 200_000).max(1) | 1;
    let sorted = |g: &GrayF32| {
        let mut s: Vec<f32> = g.data.iter().step_by(step).copied().collect();
        s.sort_unstable_by(f32::total_cmp);
        s
    };
    let anchor = match source {
        Source::Photo => log2(GREY + FLOOR),
        Source::Scene => {
            let s = sorted(x);
            let cut = s.len() / 100;
            let mid = &s[cut..s.len() - cut];
            let key = mid.iter().sum::<f32>() / mid.len() as f32;
            USUAL_KEY + ADAPT * (key - USUAL_KEY)
        }
    };
    let b = sorted(base);
    SceneStats {
        anchor,
        low: percentile(&b, 0.005) - anchor,
        high: percentile(&b, 0.995) - anchor,
    }
}

/// Numbers behind the three method menus, already scaled by Method Strength.
struct Method {
    /// Share of the compression that spares details.
    local: f32,
    /// Extra strength of fine, medium and large details.
    extra: [f32; 3],
    /// Contrast of the middle tones.
    mid: f32,
    /// Change of the shadows in EV.
    shadow: f32,
    /// Local share and extra detail strength at strength 1 without Structure, so a local adjustment can
    /// change Method Strength and Structure per pixel.
    unit_local: f32,
    unit_extra: [f32; 3],
}

/// Extra detail strength from Structure (`t` = -1..1) *(tune)*.
#[inline]
fn structure_gain(t: f32) -> [f32; 3] {
    if t > 0.0 {
        [0.9 * t, 0.9 * t, 0.2 * t]
    } else {
        [0.6 * t, 0.5 * t, 0.1 * t]
    }
}

impl Method {
    /// Local share and extra detail strength at strength `k` (0..2) and structure `t` (-1..1).
    #[inline]
    fn at(&self, k: f32, t: f32) -> (f32, [f32; 3]) {
        let s = structure_gain(t);
        (
            clamp01(self.unit_local * k),
            core::array::from_fn(|i| (self.unit_extra[i] * k + s[i]).max(-1.0)),
        )
    }

    fn new(s: &Develop) -> Self {
        let k = s.method_strength / 50.0;
        // Local share, and extra strength of large structures *(tune)*.
        let (local, large) = match s.depth {
            Depth::Off => (0.0, -0.2),
            Depth::Subtle => (0.35, 0.0),
            Depth::Normal => (0.65, 0.25),
            Depth::Strong => (1.0, 1.0),
        };
        // Factors for fine, medium and large details *(tune)*.
        let detail: [f32; 3] = match s.detail {
            Detail::Soft => [0.7, 0.75, 0.9],
            Detail::Natural => [1.0, 1.0, 1.0],
            Detail::Clear => [1.25, 1.35, 1.1],
            Detail::Rich => [1.5, 1.75, 1.3],
            Detail::Gritty => [2.1, 2.4, 1.5],
        };
        // Middle contrast, factor for large details, shadows in EV, factor for fine details *(tune)*.
        let (mid, d3, shadow, d1) = match s.drama {
            Drama::Flat => (-0.3, 0.7, 0.9, 1.0),
            Drama::Natural => (0.0, 1.0, 0.0, 1.0),
            Drama::Deep => (0.45, 1.3, -0.9, 1.0),
            Drama::Moody => (0.1, 1.9, -1.8, 1.0),
            Drama::Crisp => (0.55, 1.2, 0.3, 1.5),
            Drama::Rough => (0.6, 2.0, -0.8, 2.2),
        };
        let m = [
            detail[0] * d1,
            detail[1] + 0.3 * large,
            detail[2] * d3 + large,
        ];
        let mut me = Self {
            local: 0.0,
            extra: [0.0; 3],
            mid: mid * k,
            shadow: shadow * k,
            unit_local: local,
            unit_extra: m.map(|v| v - 1.0),
        };
        (me.local, me.extra) = me.at(k, s.structure / 100.0);
        me
    }
}

/// Smallest slope of the curve. Keeps every tone apart from its neighbours, whatever the sliders say.
const MIN_SLOPE: f32 = 0.05;
const FROM: f32 = -16.0;
const TO: f32 = 16.0;
const STEPS: usize = 2048;

/// Curve from EV around the anchor to EV around middle grey.
struct Curve {
    v: Vec<f32>,
    /// Slope at middle grey.
    slope: f32,
}

impl Curve {
    fn new(s: &Develop, m: &Method, st: &SceneStats) -> Self {
        let fit = (TARGET / (st.high - st.low).max(1e-3)).min(1.0);
        let tc = s.tone_compression / 100.0;
        // The second factor lets the slider work on pictures that fit anyway *(tune)*.
        let c = if tc > 0.0 {
            powf(fit, 1.0 + 0.5 * tc) * (1.0 - 0.3 * tc)
        } else {
            powf(fit, 1.0 + tc) * (1.0 - 0.15 * tc)
        };
        let [shadows, highlights, contrast, blacks, whites] =
            [s.shadows, s.highlights, s.contrast, s.blacks, s.whites].map(|v| v / 100.0);
        // 0 at `a`, 1 at the lower value `b`.
        let down = |a: f32, b: f32, e: f32| 1.0 - smooth(b, a, e);
        let f = |e: f32| {
            let e = c * e;
            // Contrast around middle grey that leaves the ends alone.
            let mid = e * expf(-e * e / 9.0);
            e + (m.mid + 0.6 * contrast) * mid
                + m.shadow * down(0.0, -3.0, e)
                + 1.6 * shadows * down(0.5, -3.0, e) * (1.0 - 0.6 * down(-5.0, -8.0, e))
                + 1.6 * highlights * smooth(-0.5, 2.5, e)
                + 2.5 * blacks * down(-2.0, -5.5, e)
                + 1.2 * whites * smooth(1.0, 3.0, e)
        };
        let dx = (TO - FROM) / STEPS as f32;
        let mut v: Vec<f32> = (0..=STEPS).map(|i| f(FROM + i as f32 * dx)).collect();
        // From middle grey outwards, no step may be flatter than the minimum.
        let mid = STEPS / 2;
        for i in mid + 1..=STEPS {
            v[i] = v[i].max(v[i - 1] + MIN_SLOPE * dx);
        }
        for i in (0..mid).rev() {
            v[i] = v[i].min(v[i + 1] - MIN_SLOPE * dx);
        }
        let slope = (v[mid + 16] - v[mid - 16]) / (32.0 * dx);
        Self { v, slope }
    }

    #[inline]
    fn at(&self, e: f32) -> f32 {
        let p = (e.clamp(FROM, TO) - FROM) * (STEPS as f32 / (TO - FROM));
        let i = (p as usize).min(STEPS - 1);
        self.v[i] + (self.v[i + 1] - self.v[i]) * (p - i as f32)
    }
}

/// Last step: EV around middle grey → brightness 0..1.
#[derive(Clone, Copy)]
enum Display {
    /// Toe and shoulder: `white · t^a / (t^a + k)`.
    Film { a: f32, k: f32, white: f32 },
    /// Straight, with a shoulder only if the brightest tones exceed white.
    Straight { over: f32 },
}

/// Where the shoulder of [`Display::Straight`] begins.
const KNEE: f32 = 0.6;

impl Display {
    /// `high` is where the curve puts the brightest base tone.
    fn new(source: Source, high: f32) -> Self {
        match source {
            Source::Scene => {
                // The brightest base tone reaches `TOP`, middle grey stays.
                let a = (2.6 / high.max(0.1)).clamp(CONTRAST.0, CONTRAST.1);
                let t = exp2(a * high).max(5.8);
                let k = (TOP - GREY) * t / (GREY * t - TOP);
                // Very bright tones must still be able to reach white.
                let k = k.max((1.0 - GREY) / GREY);
                Self::Film {
                    a,
                    k,
                    white: GREY * (1.0 + k),
                }
            }
            Source::Photo => {
                let top = exp2(high) * (GREY + FLOOR) - FLOOR;
                Self::Straight {
                    over: ((top - KNEE) / (1.0 - KNEE)).max(1.0),
                }
            }
        }
    }

    #[inline]
    fn at(self, ev: f32) -> f32 {
        let y = match self {
            Self::Film { a, k, white } => {
                let t = exp2(a * ev.min(40.0));
                white * t / (t + k)
            }
            Self::Straight { over } => {
                let y = exp2(ev.min(40.0)) * (GREY + FLOOR) - FLOOR;
                let u = (y - KNEE) / (1.0 - KNEE);
                if u <= 0.0 {
                    y
                } else {
                    KNEE + (1.0 - KNEE) * u * (1.0 + u / (over * over)) / (1.0 + u)
                }
            }
        };
        clamp01(y)
    }

    /// Contrast at middle grey.
    fn slope(self) -> f32 {
        match self {
            Self::Film { a, white, .. } => a * (1.0 - GREY / white),
            Self::Straight { .. } => 1.0,
        }
    }
}

/// Approaches ±`limit` for large values; small ones stay.
#[inline]
fn soft(d: f32, limit: f32) -> f32 {
    d / sqrtf(1.0 + (d / limit) * (d / limit))
}

/// Everything a pixel needs, worked out once per render.
struct Pass<'a> {
    scene: &'a ImageF32,
    l: &'a Layers,
    m: Method,
    curve: Curve,
    display: Display,
    shift: f32,
    color: f32,
    finish: Option<Finish>,
    /// Local adjustments: per-pixel slider changes of the rendered part (row width `w`).
    local: Option<LocalPass<'a>>,
}

/// The global values local changes are added to.
struct LocalPass<'a> {
    f: &'a Fields,
    w: usize,
    /// Method strength as a factor 0..2, structure -1..1, temperature and tint -1..1.
    k: f32,
    t: f32,
    temp: f32,
    tint: f32,
    /// 1 + saturation, and the colour factor that multiplies it.
    sat: f32,
    color_unit: f32,
}

/// How strongly local Contrast, Blacks and Whites act on the encoded brightness *(tune)*.
const LOCAL_CONTRAST: f32 = 0.5;
const LOCAL_ENDS: f32 = 0.25;

/// Local Contrast `c`, Blacks `b` and Whites `wh` (-1..1) on linear brightness `y`. Each keeps black and
/// white in place and the tones in order.
#[inline]
fn local_tone(y: f32, c: f32, b: f32, wh: f32) -> f32 {
    let mut v = sqrtf(y.max(0.0));
    if c != 0.0 {
        v += c * LOCAL_CONTRAST * (v - 0.5) * 4.0 * v * (1.0 - v);
    }
    if b != 0.0 {
        let u = 1.0 - v;
        v += b * LOCAL_ENDS * u * u * u * u;
    }
    if wh != 0.0 {
        v += wh * LOCAL_ENDS * v * v * v * v;
    }
    let v = clamp01(v);
    v * v
}

impl<'a> Pass<'a> {
    /// `canvas` places the pixels being rendered on the whole picture; `fields` holds the local changes
    /// of exactly these `w`×`h` pixels.
    fn new(
        scene: &'a ImageF32,
        l: &'a Layers,
        set: &Develop,
        canvas: Canvas,
        (w, h): (usize, usize),
        fields: Option<&'a Fields>,
    ) -> Self {
        let set = set.clone().clamped();
        let m = Method::new(&set);
        let curve = Curve::new(&set, &m, &l.stats);
        // White depends on the picture and the curve, not on Exposure, which would cancel itself otherwise.
        let display = Display::new(l.source, curve.at(l.stats.high));
        let shift = set.exposure / 100.0 * EXPOSURE_EV - l.stats.anchor;
        let follow = powf(
            (curve.slope * display.slope()).clamp(0.2, 2.0),
            COLOR_FOLLOW,
        );
        let own = match l.source {
            Source::Scene => COLOR,
            Source::Photo => 1.0,
        };
        let sat = 1.0 + set.saturation / 100.0;
        let color = sat * own * follow;
        let local = fields
            .filter(|f| {
                f.d.iter()
                    .any(|d| d.as_ref().is_some_and(|v| v.len() == w * h))
            })
            .map(|f| LocalPass {
                f,
                w,
                k: set.method_strength / 50.0,
                t: set.structure / 100.0,
                temp: set.temperature / 100.0,
                tint: set.tint / 100.0,
                sat,
                color_unit: own * follow,
            });
        Self {
            scene,
            l,
            m,
            curve,
            display,
            shift,
            color,
            finish: Finish::new(&set, canvas, w, h),
            local,
        }
    }

    /// Pixel `i` of the scene, which is pixel (`x`, `y`) of the rendered part.
    #[inline]
    fn pixel(&self, i: usize, x: usize, y: usize) -> [f32; 3] {
        let p = match &self.local {
            None => self.tone(i),
            Some(lp) => self.tone_local(i, lp, y * lp.w + x),
        };
        match &self.finish {
            Some(f) => f.apply(p, x, y),
            None => p,
        }
    }

    /// Brightness in EV before the display curve.
    #[inline]
    fn ev(&self, i: usize, local: f32, extra: [f32; 3], shift: f32) -> f32 {
        let l = self.l;
        let (x, b) = (l.x.data[i], l.smooth[2].data[i]);
        let (s1, s2) = (l.smooth[0].data[i], l.smooth[1].data[i]);
        let d = [x - s1, s1 - s2, s2 - b];
        let all = x - b;
        let mut ev = self.curve.at(b + (1.0 - local) * all + shift) + local * all;
        let calm = smooth(NOISE.0, NOISE.1, b);
        for c in 0..3 {
            let k = if extra[c] > 0.0 { calm } else { 1.0 };
            ev += extra[c] * k * soft(d[c], DETAIL_LIMIT[c]);
        }
        ev
    }

    #[inline]
    fn tone(&self, i: usize) -> [f32; 3] {
        let ev = self.ev(i, self.m.local, self.m.extra, self.shift);
        let (s, g) = (self.scene.data[i], self.l.gains);
        recolor(
            [s[0] * g[0], s[1] * g[1], s[2] * g[2]],
            self.display.at(ev),
            self.color,
        )
    }

    /// [`Self::tone`] with the local changes at rendered pixel `j`.
    #[inline]
    fn tone_local(&self, i: usize, lp: &LocalPass, j: usize) -> [f32; 3] {
        let f = lp.f;
        let at = |k: usize| f.at(k, j);
        let (local, extra) = if f.has(loc::METHOD_STRENGTH) || f.has(loc::STRUCTURE) {
            let k = (lp.k + 2.0 * at(loc::METHOD_STRENGTH)).clamp(0.0, 2.0);
            let t = (lp.t + at(loc::STRUCTURE)).clamp(-1.0, 1.0);
            self.m.at(k, t)
        } else {
            (self.m.local, self.m.extra)
        };
        let ev = self.ev(
            i,
            local,
            extra,
            self.shift + at(loc::EXPOSURE) * EXPOSURE_EV,
        );
        let mut y = self.display.at(ev);
        let (c, b, wh) = (at(loc::CONTRAST), at(loc::BLACKS), at(loc::WHITES));
        if c != 0.0 || b != 0.0 || wh != 0.0 {
            y = local_tone(y, c, b, wh);
        }
        let g = if f.has(loc::TEMPERATURE) || f.has(loc::TINT) {
            wb_gains(
                (lp.temp + at(loc::TEMPERATURE)).clamp(-1.0, 1.0),
                (lp.tint + at(loc::TINT)).clamp(-1.0, 1.0),
            )
        } else {
            self.l.gains
        };
        let color = if f.has(loc::SATURATION) {
            (lp.sat + at(loc::SATURATION)).max(0.0) * lp.color_unit
        } else {
            self.color
        };
        let s = self.scene.data[i];
        recolor([s[0] * g[0], s[1] * g[1], s[2] * g[2]], y, color)
    }
}

/// Develops a picture; the result is linear, 0..1. `l` must belong to `scene` and the same white balance.
/// Local adjustments are measured and applied here; [`render_with`] takes them ready-made.
pub fn render(scene: &ImageF32, l: &Layers, set: &Develop) -> ImageF32 {
    let f = loc::active(set)
        .then(|| {
            let mut refs = loc::refs(scene, l, set);
            loc::fields_for(scene, l, set, None, &mut refs)
        })
        .flatten();
    render_with(scene, l, set, f.as_ref())
}

/// [`render`] with the local changes of the whole picture (`None` = none).
pub fn render_with(scene: &ImageF32, l: &Layers, set: &Develop, f: Option<&Fields>) -> ImageF32 {
    let (w, h) = (scene.w as usize, scene.h as usize);
    let pass = Pass::new(scene, l, set, Canvas::whole(scene.w, scene.h), (w, h), f);
    let mut out = ImageF32::new(scene.w, scene.h);
    par::for_each_chunk_mut(&mut out.data, |start, chunk| {
        for (j, p) in chunk.iter_mut().enumerate() {
            let i = start + j;
            *p = pass.pixel(i, i % w.max(1), i / w.max(1));
        }
    });
    out
}

/// The canvas of region `r` (already clipped) of `scene`.
pub(crate) fn region_canvas(scene: &ImageF32, r: Region) -> Canvas {
    Canvas {
        ox: r.x,
        oy: r.y,
        ..Canvas::whole(scene.w, scene.h)
    }
}

/// Develops only part of a picture, for a sharp view of a zoomed-in area. Same result as cutting the region
/// out of [`render`].
pub fn render_region(scene: &ImageF32, l: &Layers, set: &Develop, r: Region) -> ImageF32 {
    let r = r.clip(scene.w, scene.h);
    let f = loc::active(set)
        .then(|| {
            let mut refs = loc::refs(scene, l, set);
            loc::fields_for(scene, l, set, Some(r), &mut refs)
        })
        .flatten();
    render_region_with(scene, l, set, r, f.as_ref())
}

/// [`render_region`] with the local changes of the region (`None` = none).
pub fn render_region_with(
    scene: &ImageF32,
    l: &Layers,
    set: &Develop,
    r: Region,
    f: Option<&Fields>,
) -> ImageF32 {
    let r = r.clip(scene.w, scene.h);
    render_part(scene, l, set, r, region_canvas(scene, r), f)
}

/// Region `r` of `scene`, whose top left pixel sits at `canvas`'s offset on the whole picture.
pub(crate) fn render_part(
    scene: &ImageF32,
    l: &Layers,
    set: &Develop,
    r: Region,
    canvas: Canvas,
    f: Option<&Fields>,
) -> ImageF32 {
    let pass = Pass::new(scene, l, set, canvas, (r.w as usize, r.h as usize), f);
    let mut out = ImageF32::new(r.w, r.h);
    let w = r.w.max(1) as usize;
    par::for_each_chunk_mut(&mut out.data, |start, chunk| {
        for (j, p) in chunk.iter_mut().enumerate() {
            let k = start + j;
            let (lx, ly) = (k % w, k / w);
            let (x, y) = (r.x as usize + lx, r.y as usize + ly);
            *p = pass.pixel(y * scene.w as usize + x, lx, ly);
        }
    });
    out
}

/// The colour of `src` at brightness `y`, brought into range by fading towards grey.
#[inline]
fn recolor(src: [f32; 3], y: f32, color: f32) -> [f32; 3] {
    let l = luma709(src).max(0.0);
    let gain = (y + FLOOR) / (l + FLOOR);
    let mut p = src.map(|v| v * gain);
    if (color - 1.0).abs() > 0.005 {
        let lab = linear_to_oklab(p.map(|v| v.max(0.0)));
        p = oklab_to_linear([lab[0], lab[1] * color, lab[2] * color]);
    }
    let l = luma709(p);
    let d = p.map(|v| v - l);
    let mut k = 1.0f32;
    for v in d {
        if y + v > 1.0 {
            k = k.min((1.0 - y) / v);
        } else if y + v < 0.0 {
            k = k.min(y / -v);
        }
    }
    d.map(|v| clamp01(y + v * k))
}

/// Graduated filter, vignette, levels and curves: the last steps, on the finished picture.
struct Finish {
    /// Graduated filter: edge position `d = a·x + b·y + c` in short sides, edge half width, EV above and below.
    grad: Option<([f32; 3], f32, f32, f32)>,
    canvas: Canvas,
    vignette: Option<VignetteMap>,
    /// Levels: black, white and the power for the middle.
    levels: Option<(f32, f32, PowFixed)>,
    curve: Option<CurveLut>,
    channels: Option<[CurveLut; 3]>,
}

impl Finish {
    fn new(s: &Develop, canvas: Canvas, w: usize, h: usize) -> Option<Self> {
        let g = &s.graduated;
        let grad = (!g.is_off()).then(|| {
            let short = canvas.short();
            let (sin, cos) = {
                let a = g.rotation.to_radians();
                (libm::sinf(a), cosf(a))
            };
            // Distance below the edge, measured across it; Shift ±100 moves the edge to the top or bottom.
            let (a, b) = (-sin / short, cos / short);
            let half = 0.5 * canvas.h / short;
            let c = -(a * canvas.w + b * canvas.h) / 2.0 - g.shift / 100.0 * half;
            let width = (g.blend / 100.0 * 2.0 * half).max(1e-3) / 2.0;
            (
                [a, b, c],
                width,
                g.upper / 100.0 * GRAD_EV,
                g.lower / 100.0 * GRAD_EV,
            )
        });
        let v = &s.vignette;
        let params = VignetteParams {
            amount: (v.amount / 100.0).clamp(-1.0, 1.0),
            shape: v.shape,
            size: v.size,
            center: v.center,
        };
        let vignette = VignetteMap::new(&params, &canvas, w, h);
        let lv = &s.levels;
        let levels = (!lv.is_identity()).then(|| {
            let black = lv.shadows / 100.0;
            let white = (lv.highlights / 100.0).max(black + 1e-4);
            (
                black,
                white,
                PowFixed::new(1.0 / powf(2.0, (lv.midtones - 50.0) / 25.0)),
            )
        });
        let c = &s.curves;
        let curve = (!curve_is_identity(&c.rgb)).then(|| CurveLut::new(&c.rgb));
        let channels = c
            .has_channel_curves()
            .then(|| [&c.red, &c.green, &c.blue].map(|p| CurveLut::new(p)));
        let any = grad.is_some() || vignette.is_some() || levels.is_some() || curve.is_some();
        (any || channels.is_some()).then_some(Self {
            grad,
            canvas,
            vignette,
            levels,
            curve,
            channels,
        })
    }

    #[inline]
    fn apply(&self, p: [f32; 3], x: usize, y: usize) -> [f32; 3] {
        let mut p = p;
        let y0 = luma709(p);
        let mut v = y0;
        if let Some(([a, b, c], width, up, low)) = self.grad {
            let d = a * self.canvas.x(x) + b * self.canvas.y(y) + c;
            let ev = up + (low - up) * smooth(-width, width, d);
            if ev != 0.0 {
                v = exposure(v, exp2(ev));
            }
        }
        if self.vignette.is_some() || self.levels.is_some() || self.curve.is_some() {
            let mut e = linear_to_srgb(clamp01(v));
            if let Some(m) = &self.vignette {
                e = m.tone(x, y, e);
            }
            if let Some((black, white, pow)) = &self.levels {
                e = pow.pow(clamp01((e - black) / (white - black)));
            }
            if let Some(c) = &self.curve {
                e = c.eval(e);
            }
            v = srgb_to_linear(clamp01(e));
        }
        if v != y0 {
            p = recolor(p, v, 1.0);
        }
        if let Some(ch) = &self.channels {
            for (v, c) in p.iter_mut().zip(ch) {
                *v = srgb_to_linear(c.eval(linear_to_srgb(clamp01(*v))));
            }
        }
        p
    }
}

/// Brightness `v` times `gain`; brightening eases into white instead of clipping.
#[inline]
fn exposure(v: f32, gain: f32) -> f32 {
    if gain > 1.0 {
        v * gain / (1.0 + (gain - 1.0) * v)
    } else {
        v * gain
    }
}

/// Splits and renders in one go.
pub fn develop(scene: &ImageF32, source: Source, set: &Develop) -> (ImageF32, SceneStats) {
    let l = Layers::new(scene, source, set, None);
    (render(scene, &l, set), l.stats)
}

#[cfg(test)]
#[path = "tone_tests.rs"]
mod tests;
