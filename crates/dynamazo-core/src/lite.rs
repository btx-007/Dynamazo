//! The tile version of the engine for the PhotoCraft filter plug-in: one finished photo, no merge.
//!
//! PhotoCraft calls a plug-in once per tile (about 1024 × 256 pixels plus a border of [`OVERLAP`] pixels) with
//! interleaved floats as the document stores them (sRGB-encoded). Nothing can be measured on the whole
//! picture and nothing is kept between tiles. Hence:
//!
//! * The brightness range is not measured ([`tone::photo_stats`]): the automatic compression of very
//!   contrasty photos is missing. The Tone Compression slider works.
//! * The three smoothing sizes are limited so that a tile's border holds everything its inside needs
//!   ([`radii`]). On large photos the effect of Depth is therefore more local than in the app.
//!
//! A whole picture is the special case of one tile, which is how `dynamazo-cli lite` renders.

use crate::presets::PRESETS;
use crate::settings::{Depth, Detail, Develop, Drama, LITE_ADJUST, LITE_STRENGTH};
use crate::tone::{self, Layers, RADII};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use azo_core::blur::{box_mean, radius_px};
use azo_core::color::{linear_to_srgb, luma709, srgb_to_linear};
use azo_core::filters::Canvas;
use azo_core::image::{GrayF32, ImageF32, Region};
use serde::Deserialize;

/// Tile border the plug-in asks for: PhotoCraft's maximum. Only the smoothing runs on the border, so it costs
/// far less than its size suggests.
pub const OVERLAP: u32 = 256;
/// Look that changes nothing.
pub const NO_LOOK: &str = "00 None";
/// Menu entry that keeps the look's own choice.
pub const FROM_LOOK: &str = "Look";

/// The plug-in's parameters as PhotoCraft sends them; missing ones take their defaults.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiteParams {
    /// "00 None" or a built-in preset such as "10 Heavy Sky".
    pub look: String,
    pub strength: f32,
    pub depth: String,
    pub detail: String,
    pub drama: String,
    pub tone_compression: f32,
    pub exposure: f32,
    pub shadows: f32,
    pub highlights: f32,
    pub contrast: f32,
    pub structure: f32,
    pub saturation: f32,
}

impl Default for LiteParams {
    fn default() -> Self {
        let a = LITE_ADJUST.default;
        Self {
            look: PRESETS[0].label(),
            strength: LITE_STRENGTH.default,
            depth: FROM_LOOK.to_string(),
            detail: FROM_LOOK.to_string(),
            drama: FROM_LOOK.to_string(),
            tone_compression: a,
            exposure: a,
            shadows: a,
            highlights: a,
            contrast: a,
            structure: a,
            saturation: a,
        }
    }
}

/// Why a tile cannot be rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiteError {
    /// Unknown look or menu entry.
    Choice,
    /// The pixel buffer is smaller than width × height × channels.
    Buffer,
}

/// Choices of the `look` menu.
pub fn look_choices() -> Vec<String> {
    core::iter::once(NO_LOOK.to_string())
        .chain(PRESETS.iter().map(|p| p.label()))
        .collect()
}

/// "strong" → "Strong".
fn title(key: &str) -> String {
    let mut c = key.chars();
    c.next()
        .map(|f| f.to_ascii_uppercase())
        .into_iter()
        .chain(c)
        .collect()
}

fn menu<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<String> {
    core::iter::once(FROM_LOOK.to_string())
        .chain(keys.map(title))
        .collect()
}
pub fn depth_choices() -> Vec<String> {
    menu(Depth::ALL.iter().map(|v| v.key()))
}
pub fn detail_choices() -> Vec<String> {
    menu(Detail::ALL.iter().map(|v| v.key()))
}
pub fn drama_choices() -> Vec<String> {
    menu(Drama::ALL.iter().map(|v| v.key()))
}

/// The menu's value, or the look's own for "Look".
fn pick<T>(own: T, choice: &str, from: impl Fn(&str) -> Option<T>) -> Result<T, LiteError> {
    if choice == FROM_LOOK {
        return Ok(own);
    }
    from(&choice.to_ascii_lowercase()).ok_or(LiteError::Choice)
}

impl LiteParams {
    /// The look with the menus and sliders applied.
    pub fn settings(&self) -> Result<Develop, LiteError> {
        let mut s = if self.look == NO_LOOK {
            // The default method lifts large structures a little. "None" really changes nothing, until a
            // method menu is used.
            let menus = [&self.depth, &self.detail, &self.drama];
            let mut s = Develop::default();
            if menus.iter().all(|m| m.as_str() == FROM_LOOK) {
                s.method_strength = 0.0;
            }
            s
        } else {
            PRESETS
                .iter()
                .find(|p| p.label() == self.look)
                .ok_or(LiteError::Choice)?
                .settings()
        };
        s.depth = pick(s.depth, &self.depth, Depth::from_key)?;
        s.detail = pick(s.detail, &self.detail, Detail::from_key)?;
        s.drama = pick(s.drama, &self.drama, Drama::from_key)?;
        for (v, add) in [
            (&mut s.tone_compression, self.tone_compression),
            (&mut s.exposure, self.exposure),
            (&mut s.shadows, self.shadows),
            (&mut s.highlights, self.highlights),
            (&mut s.contrast, self.contrast),
            (&mut s.structure, self.structure),
            (&mut s.saturation, self.saturation),
        ] {
            *v += LITE_ADJUST.clamp(add);
        }
        Ok(s.clamped())
    }
}

/// Where a tile sits: the `_image` object PhotoCraft adds to the parameters. `x` and `y` can be negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tile {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
    pub canvas_width: u32,
    pub canvas_height: u32,
    #[serde(default = "default_overlap")]
    pub overlap: u32,
}

fn default_overlap() -> u32 {
    OVERLAP
}

impl Tile {
    /// One tile covering a whole picture, with the smoothing sizes of the plug-in.
    pub fn whole(w: u32, h: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width: w,
            height: h,
            canvas_width: w,
            canvas_height: h,
            overlap: OVERLAP,
        }
    }
}

/// The smoothing sizes in pixels for a `w`×`h` picture. Smoothing with radius `r` looks at `2r` pixels, plus up to
/// three steps of its reduced grid (`r / 4`), all of which must lie inside the border.
pub fn radii(w: u32, h: u32, overlap: u32) -> [usize; 3] {
    let max = (overlap as f32 / 2.75).max(4.0);
    let own = RADII.map(|r| radius_px(r, w, h).max(1.0));
    // When the large size is cut, the medium one keeps apart from it, or its band would vanish *(tune)*.
    let mid = if own[2] > max { max / 2.5 } else { max };
    [own[0].min(max / 6.0), own[1].min(mid), own[2].min(max)].map(|r| r as usize)
}

/// Part of a plane: columns and rows `x0..x1`, `y0..y1`.
#[derive(Clone, Copy)]
struct Part {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

/// The shared engine's edge-preserving smoothing (`guided_filter`), computed for `inner` only. `x` starts at
/// (`ox`, `oy`) of the whole picture; the reduced grid is lined up with the picture, so neighbouring tiles
/// agree, and only as much of the border is read as radius `r` needs.
fn smoothed(x: &GrayF32, r: usize, (ox, oy): (usize, usize), inner: Part) -> GrayF32 {
    let step = if r / 4 < 2 { 1 } else { r / 4 };
    let (w, h) = (x.w as usize, x.h as usize);
    let rr = (r / step).max(1);
    // Two box means of `rr` grid cells each, one cell for the enlargement and one for a cut one.
    let need = (2 * rr + 2) * step;
    let first = |a: usize, o: usize| {
        let a = a.saturating_sub(need) + o;
        a / step
    };
    let (gx0, gy0) = (first(inner.x0, ox), first(inner.y0, oy));
    let gx1 = ((inner.x1 + need).min(w) + ox).div_ceil(step);
    let gy1 = ((inner.y1 + need).min(h) + oy).div_ceil(step);
    let (gw, gh) = (gx1 - gx0, gy1 - gy0);

    // Averages over the grid cells (cells cut by the edge use the pixels they have).
    let mut mean = GrayF32::new(gw as u32, gh as u32);
    let cell = |g: usize, o: usize, len: usize| {
        let a = (g * step).max(o) - o;
        (a, ((g + 1) * step - o).min(len))
    };
    let cols: Vec<(usize, usize)> = (gx0..gx1).map(|g| cell(g, ox, w)).collect();
    for (row, g) in mean.data.chunks_exact_mut(gw).zip(gy0..) {
        let (ya, yb) = cell(g, oy, h);
        for line in x.data[ya * w..yb * w].chunks_exact(w) {
            for (v, &(a, b)) in row.iter_mut().zip(&cols) {
                *v += line[a..b].iter().sum::<f32>();
            }
        }
        for (v, &(a, b)) in row.iter_mut().zip(&cols) {
            *v /= ((b - a) * (yb - ya)) as f32;
        }
    }
    // The guided filter's coefficients with the picture as its own guide: `smooth = a·x + b`.
    let mi = box_mean(&mean, rr);
    let mut a = mean;
    for v in &mut a.data {
        *v *= *v;
    }
    let mut a = box_mean(&a, rr);
    let mut b = mi;
    for (a, b) in a.data.iter_mut().zip(&mut b.data) {
        let var = *a - *b * *b;
        *a = var / (var + tone::EDGE);
        *b -= *a * *b;
    }
    let (a, b) = (box_mean(&a, rr), box_mean(&b, rr));

    // Bilinear enlargement: first between two grid rows, then along the row.
    let place = |p: usize, o: usize, g0: usize, n: usize| {
        let c = ((p + o) as f32 - (step as f32 - 1.0) / 2.0) / step as f32 - g0 as f32;
        let c = c.clamp(0.0, (n - 1) as f32);
        (c as usize, c - c as usize as f32)
    };
    let xs: Vec<(usize, f32)> = (inner.x0..inner.x1)
        .map(|p| place(p, ox, gx0, gw))
        .collect();
    let iw = inner.x1 - inner.x0;
    let mut out = GrayF32::new(iw as u32, (inner.y1 - inner.y0) as u32);
    // Per grid column: a, b and their steps to the next column.
    let mut line: Vec<[f32; 4]> = alloc::vec![[0.0; 4]; gw];
    for (row, y) in out.data.chunks_exact_mut(iw).zip(inner.y0..) {
        let (j, fy) = place(y, oy, gy0, gh);
        let (r0, r1) = (j * gw, (j + 1).min(gh - 1) * gw);
        for (i, l) in line.iter_mut().enumerate() {
            let mix = |p: &GrayF32| p.data[r0 + i] + (p.data[r1 + i] - p.data[r0 + i]) * fy;
            (l[0], l[1]) = (mix(&a), mix(&b));
        }
        for i in 0..gw - 1 {
            let n = line[i + 1];
            line[i][2] = n[0] - line[i][0];
            line[i][3] = n[1] - line[i][1];
        }
        let src = &x.data[y * w + inner.x0..][..iw];
        for ((v, s), &(i, fx)) in row.iter_mut().zip(src).zip(&xs) {
            let l = line[i];
            *v = (l[0] + l[2] * fx) * s + l[1] + l[3] * fx;
        }
    }
    out
}

/// Renders one tile in place. `buf` holds `width × height` pixels of `channels` interleaved floats; `color` = RGB,
/// otherwise grey in channel 0. Other channels (alpha), the border and pixels beyond the canvas are kept.
pub fn render_tile(
    buf: &mut [f32],
    channels: usize,
    color: bool,
    tile: &Tile,
    p: &LiteParams,
) -> Result<(), LiteError> {
    let set = p.settings()?;
    let k = LITE_STRENGTH.clamp(p.strength) / 100.0;
    let (tw, th) = (tile.width as usize, tile.height as usize);
    if channels == 0 || (color && channels < 3) || buf.len() < tw * th * channels {
        return Err(LiteError::Buffer);
    }
    if k == 0.0 {
        return Ok(());
    }
    // The part of the tile on the canvas: first and last + 1 in tile coordinates.
    let span = |pos: i64, len: usize, canvas: u32| {
        let a = (-pos).clamp(0, len as i64);
        (
            a as usize,
            (canvas as i64 - pos).clamp(a, len as i64) as usize,
        )
    };
    let (x0, x1) = span(tile.x, tw, tile.canvas_width);
    let (y0, y1) = span(tile.y, th, tile.canvas_height);
    let (w, h) = (x1 - x0, y1 - y0);
    if w == 0 || h == 0 {
        return Ok(());
    }
    let (ox, oy) = ((tile.x + x0 as i64) as usize, (tile.y + y0 as i64) as usize);
    // The inside: all of it where the tile ends at the canvas edge, else without the border.
    let inside = |pos: i64, a: usize, b: usize, canvas: u32, len: usize| {
        let o = tile.overlap as usize;
        let whole = pos == 0 && len as u32 == canvas;
        if whole {
            (a, b)
        } else {
            (a.max(o.min(len)), b.min(len.saturating_sub(o)))
        }
    };
    let (ix0, ix1) = inside(tile.x, x0, x1, tile.canvas_width, tw);
    let (iy0, iy1) = inside(tile.y, y0, y1, tile.canvas_height, th);
    if ix0 >= ix1 || iy0 >= iy1 {
        return Ok(());
    }

    // 32-bit documents can hold values above white; Highlights brings them back.
    let lin = |v: f32| srgb_to_linear(if v > 0.0 { v.min(100.0) } else { 0.0 });
    let light = |s: &[f32]| {
        if color {
            [lin(s[0]), lin(s[1]), lin(s[2])]
        } else {
            [lin(s[0]); 3]
        }
    };
    let gains = tone::white_balance(&set);
    let inner = Part {
        x0: ix0 - x0,
        x1: ix1 - x0,
        y0: iy0 - y0,
        y1: iy1 - y0,
    };
    let (iw, ih) = (ix1 - ix0, iy1 - iy0);
    // The border only needs the brightness, the inside also the colours.
    let mut x = GrayF32::new(w as u32, h as u32);
    let mut scene = ImageF32::new(iw as u32, ih as u32);
    let mut own = GrayF32::new(iw as u32, ih as u32);
    for (y, row) in x.data.chunks_exact_mut(w).enumerate() {
        let line = &buf[((y0 + y) * tw + x0) * channels..];
        for (v, s) in row.iter_mut().zip(line.chunks_exact(channels)) {
            *v = tone::log_light(light(s), gains);
        }
        if (inner.y0..inner.y1).contains(&y) {
            let at = (y - inner.y0) * iw;
            own.data[at..at + iw].copy_from_slice(&row[inner.x0..inner.x1]);
            let line = line.chunks_exact(channels).skip(inner.x0);
            for (d, s) in scene.data[at..at + iw].iter_mut().zip(line) {
                *d = light(s);
            }
        }
    }
    let smooth = radii(tile.canvas_width, tile.canvas_height, tile.overlap)
        .map(|r| smoothed(&x, r.max(1), (ox, oy), inner));
    let l = Layers::of_tile(own, smooth, gains);
    let r = Region {
        x: 0,
        y: 0,
        w: iw as u32,
        h: ih as u32,
    };
    let canvas = Canvas {
        ox: (ox + inner.x0) as u32,
        oy: (oy + inner.y0) as u32,
        ..Canvas::whole(tile.canvas_width, tile.canvas_height)
    };
    let out = tone::render_part(&scene, &l, &set, r, canvas, None);
    // Exact at k = 1.
    let blend = |old: f32, new: f32| old * (1.0 - k) + new * k;
    for (row, y) in out.data.chunks_exact(r.w as usize).zip(iy0..) {
        let line = &mut buf[(y * tw + ix0) * channels..];
        for (p, d) in row.iter().zip(line.chunks_exact_mut(channels)) {
            if color {
                for c in 0..3 {
                    d[c] = blend(d[c], linear_to_srgb(p[c]));
                }
            } else {
                d[0] = blend(d[0], linear_to_srgb(luma709(*p)));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use azo_core::math::sqrtf;

    fn picture(w: usize, h: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let t = if (x / 3 + y / 2) % 2 == 0 {
                    0.05
                } else {
                    -0.05
                };
                let edge = if x * 2 + y > w { 0.4 } else { 0.0 };
                let g = sqrtf(x as f32 / w as f32) * 0.5 + edge + t;
                v.extend([g, g * 0.8 + 0.05, 0.3 + t, 0.7].map(|c: f32| c.clamp(0.0, 1.0)));
            }
        }
        v
    }

    #[test]
    fn no_look_changes_nothing() {
        let img = picture(200, 120);
        let mut out = img.clone();
        let p = LiteParams {
            look: NO_LOOK.into(),
            ..Default::default()
        };
        render_tile(&mut out, 4, true, &Tile::whole(200, 120), &p).unwrap();
        for (a, b) in out.iter().zip(&img) {
            assert!((a - b).abs() < 1.0 / 255.0, "{a} {b}");
        }
    }

    #[test]
    fn smoothing_equals_the_shared_filter() {
        let mut x = GrayF32::new(300, 220);
        for (i, v) in x.data.iter_mut().enumerate() {
            let (px, py) = (i % 300, i / 300);
            *v = if px + py > 250 { 2.0 } else { -3.0 } + (px * py % 17) as f32 * 0.05;
        }
        let all = Part {
            x0: 0,
            x1: 300,
            y0: 0,
            y1: 220,
        };
        for r in [1, 5, 9, 22, 40] {
            let a = smoothed(&x, r, (0, 0), all);
            let b = azo_core::blur::guided_filter(&x, &x, r, tone::EDGE);
            for (a, b) in a.data.iter().zip(&b.data) {
                assert!((a - b).abs() < 1e-3, "r {r}: {a} {b}");
            }
        }
    }

    #[test]
    fn small_photos_use_the_sizes_of_the_app() {
        assert_eq!(
            radii(1500, 1000, OVERLAP),
            RADII.map(|r| radius_px(r, 1500, 1000) as usize)
        );
        let r = radii(6000, 4000, OVERLAP);
        assert!(
            r[0] < r[1] && r[1] < r[2] && 2 * r[2] + 3 * (r[2] / 4) <= 256,
            "{r:?}"
        );
    }

    #[test]
    fn tiles_join_without_seams() {
        let (w, h) = (1500usize, 1700usize);
        let img = picture(w, h);
        let p = LiteParams {
            look: "26 Full Force".into(),
            ..Default::default()
        };
        // The same small tiles and border everywhere, as on a much larger photo.
        let o = 64usize;
        let mut whole = img.clone();
        let t = Tile {
            overlap: o as u32,
            ..Tile::whole(w as u32, h as u32)
        };
        render_tile(&mut whole, 4, true, &t, &p).unwrap();
        let (sw, sh) = (500, 256);
        for ty in (0..h).step_by(sh) {
            for tx in (0..w).step_by(sw) {
                let (bw, bh) = (sw.min(w - tx) + 2 * o, sh.min(h - ty) + 2 * o);
                let mut b = alloc::vec![0.7f32; bw * bh * 4];
                let src = |i: usize, j: usize| {
                    let (x, y) = ((tx + i).checked_sub(o)?, (ty + j).checked_sub(o)?);
                    (x < w && y < h).then_some((y * w + x) * 4)
                };
                for j in 0..bh {
                    for i in 0..bw {
                        if let Some(s) = src(i, j) {
                            b[(j * bw + i) * 4..][..4].copy_from_slice(&img[s..s + 4]);
                        }
                    }
                }
                let tile = Tile {
                    x: tx as i64 - o as i64,
                    y: ty as i64 - o as i64,
                    width: bw as u32,
                    height: bh as u32,
                    ..t
                };
                render_tile(&mut b, 4, true, &tile, &p).unwrap();
                for j in o..bh - o {
                    for i in o..bw - o {
                        let s = src(i, j).unwrap();
                        for c in 0..4 {
                            let (a, e) = (b[(j * bw + i) * 4 + c], whole[s + c]);
                            assert!((a - e).abs() < 0.5 / 255.0, "{tx},{ty} {i},{j}: {a} {e}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn menus_sliders_and_errors() {
        let p = LiteParams {
            look: "10 Heavy Sky".into(),
            drama: "Moody".into(),
            saturation: 30.0,
            ..Default::default()
        };
        let s = p.settings().unwrap();
        assert_eq!((s.drama, s.detail), (Drama::Moody, Detail::Clear));
        assert_eq!((s.saturation, s.graduated.upper), (40.0, -40.0));
        let bad = LiteParams {
            depth: "nope".into(),
            ..p
        };
        assert_eq!(bad.settings(), Err(LiteError::Choice));
        for l in look_choices() {
            let p = LiteParams {
                look: l,
                ..Default::default()
            };
            p.settings().unwrap();
        }
        // Strength 0 keeps the original bit for bit, grey documents stay one channel.
        let img = picture(40, 30);
        let mut out = img.clone();
        let p = LiteParams {
            strength: 0.0,
            ..Default::default()
        };
        render_tile(&mut out, 4, true, &Tile::whole(40, 30), &p).unwrap();
        assert_eq!(out, img);
        let mut grey = [0.2f32, 1.0, 0.8, 0.5];
        let p = LiteParams {
            exposure: 20.0,
            ..Default::default()
        };
        render_tile(&mut grey, 2, false, &Tile::whole(2, 1), &p).unwrap();
        assert!(grey[0] > 0.2 && grey[1] == 1.0 && grey[3] == 0.5);
    }
}
