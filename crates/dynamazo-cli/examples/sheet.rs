//! Puts pictures side by side for comparing: `sheet OUT COLUMNS FILES…` (no labels: read them in file order).

use azo_core::image::ImageF32;
use std::path::{Path, PathBuf};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(args.len() >= 3, "sheet OUT COLUMNS FILES…");
    let cols: usize = args[1].parse()?;
    let imgs: Vec<ImageF32> = args[2..]
        .iter()
        .map(|f| azo_io::load(Path::new(f)).map(|l| l.image))
        .collect::<anyhow::Result<_>>()?;
    let (cw, ch) = imgs
        .iter()
        .fold((0, 0), |(w, h), i| (w.max(i.w), h.max(i.h)));
    let gap = 6;
    let rows = imgs.len().div_ceil(cols);
    let (w, h) = (cols as u32 * (cw + gap), rows as u32 * (ch + gap));
    let mut out = ImageF32::new(w, h);
    out.data.iter_mut().for_each(|p| *p = [0.03; 3]);
    for (k, img) in imgs.iter().enumerate() {
        let (ox, oy) = (
            (k % cols) as u32 * (cw + gap),
            (k / cols) as u32 * (ch + gap),
        );
        for y in 0..img.h {
            for x in 0..img.w {
                out.data[((oy + y) * w + ox + x) as usize] = img.data[(y * img.w + x) as usize];
            }
        }
    }
    azo_io::save(
        &PathBuf::from(&args[0]),
        &out,
        azo_io::SaveOptions::default(),
    )
}
