//! Bayer mosaic → RGB with the gradient-corrected linear method of Malvar, He and Cutler (2004).

use azo_core::image::ImageF32;
use rayon::prelude::*;

/// Mirrors an index into 0..n without repeating the edge, which keeps the colour pattern intact.
#[inline]
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    let i = if i < 0 { -i } else { i };
    (if i >= n { 2 * (n - 1) - i } else { i }) as usize
}

/// Keeps an estimated colour near the measured neighbours of that colour. Without this, hard edges next to
/// very bright spots overshoot into black or coloured dots.
#[inline]
fn near<const N: usize>(v: f32, n: [f32; N]) -> f32 {
    let lo = n.iter().copied().fold(f32::MAX, f32::min);
    let hi = n.iter().copied().fold(f32::MIN, f32::max);
    v.max(lo.min(lo * 0.5)).min(hi.max(hi * 2.0))
}

/// `colors[(y % 2) * 2 + x % 2]` is the colour (0 R, 1 G, 2 B) of a sensor pixel.
pub fn bayer(m: &[f32], w: usize, h: usize, colors: [usize; 4]) -> ImageF32 {
    let mut out = ImageF32::new(w as u32, h as u32);
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let r: [&[f32]; 5] = std::array::from_fn(|k| {
            let yy = mirror(y as isize + k as isize - 2, h);
            &m[yy * w..yy * w + w]
        });
        for (x, px) in row.iter_mut().enumerate() {
            let cx: [usize; 5] = if x >= 2 && x + 2 < w {
                [x - 2, x - 1, x, x + 1, x + 2]
            } else {
                std::array::from_fn(|k| mirror(x as isize + k as isize - 2, w))
            };
            let at = |dy: usize, dx: usize| r[dy][cx[dx]];
            let c = at(2, 2);
            let own = colors[(y % 2) * 2 + x % 2];
            let cross = at(1, 2) + at(3, 2) + at(2, 1) + at(2, 3);
            let diag = at(1, 1) + at(1, 3) + at(3, 1) + at(3, 3);
            let (fv, fh) = (at(0, 2) + at(4, 2), at(2, 0) + at(2, 4));
            let mut p = [0f32; 3];
            p[own] = c;
            if own == 1 {
                let side = colors[(y % 2) * 2 + (x + 1) % 2];
                let hor = (5.0 * c + 4.0 * (at(2, 1) + at(2, 3)) - diag - fh + 0.5 * fv) / 8.0;
                let ver = (5.0 * c + 4.0 * (at(1, 2) + at(3, 2)) - diag - fv + 0.5 * fh) / 8.0;
                p[side] = near(hor, [at(2, 1), at(2, 3)]);
                p[2 - side] = near(ver, [at(1, 2), at(3, 2)]);
            } else {
                let g = (4.0 * c + 2.0 * cross - fv - fh) / 8.0;
                p[1] = near(g, [at(1, 2), at(3, 2), at(2, 1), at(2, 3)]);
                let o = (6.0 * c + 2.0 * diag - 1.5 * (fv + fh)) / 8.0;
                p[2 - own] = near(o, [at(1, 1), at(1, 3), at(3, 1), at(3, 3)]);
            }
            *px = p;
        }
    });
    out
}

/// Positions of defective sensor pixels, which cameras store as exactly 0 (real black is well above that).
/// Nothing is returned when zeros are so common that they must mean something else.
pub fn dead_pixels(m: &[f32], w: usize) -> Vec<usize> {
    let dead: Vec<usize> = m
        .par_iter()
        .enumerate()
        .filter(|(i, &v)| v == 0.0 && (2..w - 2).contains(&(i % w)))
        .map(|(i, _)| i)
        .collect();
    if dead.len() > m.len() / 1000 {
        Vec::new()
    } else {
        dead
    }
}

/// Fills defective pixels from the nearest pixels of the same colour, along the direction that varies least.
pub fn repair(m: &mut [f32], w: usize, dead: &[usize]) {
    let n = m.len();
    for &i in dead {
        let at = |j: Option<usize>| j.filter(|&j| j < n).map(|j| m[j]).filter(|&v| v > 0.0);
        let pairs = [
            (at(Some(i - 2)), at(Some(i + 2))),
            (at(i.checked_sub(2 * w)), at(Some(i + 2 * w))),
        ];
        let best = pairs
            .iter()
            .filter_map(|&(a, b)| Some((a?, b?)))
            .min_by(|p, q| (p.0 - p.1).abs().total_cmp(&(q.0 - q.1).abs()));
        let v = best
            .map(|(a, b)| 0.5 * (a + b))
            .or(pairs.iter().find_map(|&(a, b)| a.or(b)));
        if let Some(v) = v {
            m[i] = v;
        }
    }
}

/// Largest value in the 5 × 5 neighbourhood: the sensor pixels one demosaiced pixel depends on.
pub fn spread_max(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut a = vec![0u8; src.len()];
    a.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &src[y * w..y * w + w];
        for (x, v) in row.iter_mut().enumerate() {
            *v = *s[x.saturating_sub(2)..(x + 3).min(w)].iter().max().unwrap();
        }
    });
    let mut b = vec![0u8; src.len()];
    b.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for yy in y.saturating_sub(2)..(y + 3).min(h) {
            for (v, &s) in row.iter_mut().zip(&a[yy * w..yy * w + w]) {
                *v = (*v).max(s);
            }
        }
    });
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mosaic(
        w: usize,
        h: usize,
        colors: [usize; 4],
        f: impl Fn(usize, usize) -> [f32; 3],
    ) -> Vec<f32> {
        (0..w * h)
            .map(|i| f(i % w, i / w)[colors[(i / w % 2) * 2 + i % w % 2]])
            .collect()
    }

    #[test]
    fn flat_colour_is_exact_in_every_pattern() {
        let want = [0.8, 0.3, 1.7];
        for colors in [[0, 1, 1, 2], [2, 1, 1, 0], [1, 0, 2, 1], [1, 2, 0, 1]] {
            let img = bayer(&mosaic(12, 10, colors, |_, _| want), 12, 10, colors);
            for p in &img.data {
                for c in 0..3 {
                    assert!((p[c] - want[c]).abs() < 1e-5, "{colors:?} {p:?}");
                }
            }
        }
    }

    #[test]
    fn gradients_are_exact_inside() {
        let f = |x: usize, y: usize| {
            let t = x as f32 * 0.01 + y as f32 * 0.02;
            [t + 0.1, t + 0.2, t]
        };
        let colors = [2, 1, 1, 0];
        let img = bayer(&mosaic(16, 16, colors, f), 16, 16, colors);
        for y in 2..14 {
            for x in 2..14 {
                let (p, want) = (img.data[y * 16 + x], f(x, y));
                for c in 0..3 {
                    assert!((p[c] - want[c]).abs() < 1e-5);
                }
            }
        }
    }

    #[test]
    fn no_dark_or_coloured_dots_beside_bright_spots() {
        // Small very bright spots on a dim grey wall.
        let f = |x: usize, y: usize| {
            let lit = x % 9 < 3 && y % 7 < 2;
            [if lit { 1.0 } else { 0.01 }; 3]
        };
        for colors in [[0, 1, 1, 2], [2, 1, 1, 0]] {
            let img = bayer(&mosaic(45, 35, colors, f), 45, 35, colors);
            assert!(img.data.iter().flatten().all(|&v| v >= 0.004));
        }
    }

    #[test]
    fn defective_pixels_are_filled_in() {
        let w = 60;
        let good: Vec<f32> = (0..w * 50).map(|i| 200.0 + (i % w) as f32).collect();
        let mut m = good.clone();
        for i in [5 * w + 9, 2, 49 * w + 30] {
            m[i] = 0.0;
        }
        let dead = dead_pixels(&m, w);
        assert_eq!(dead.len(), 3);
        repair(&mut m, w, &dead);
        assert!(m.iter().zip(&good).all(|(a, b)| (a - b).abs() <= 2.0));
        // A file full of zeros is left alone.
        assert!(dead_pixels(&vec![0.0; 600], w).is_empty());
    }

    #[test]
    fn clipping_spreads_two_pixels() {
        let mut l = vec![0u8; 81];
        l[4 * 9 + 4] = 255;
        let s = spread_max(&l, 9, 9);
        assert_eq!(s.iter().filter(|&&v| v == 255).count(), 25);
        assert_eq!(s[2 * 9 + 2], 255);
        assert_eq!(s[9 + 4], 0);
    }
}
