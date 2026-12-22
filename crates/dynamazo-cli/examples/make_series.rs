//! Makes a synthetic exposure series for the guide's pictures and for trying the merge window:
//! `make_series PHOTO FOLDER`. The photo gets a strong light falloff (bright sun at the top right, deep shade at
//! the bottom left), then three JPEGs 2 EV apart are "exposed" from it, clipped like a camera would.

use azo_core::image::ImageF32;
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(args.len() == 2, "make_series PHOTO FOLDER");
    let mut scene = azo_io::load(Path::new(&args[0]))?.image;
    let (w, h) = (scene.w as f32, scene.h as f32);
    for (i, p) in scene.data.iter_mut().enumerate() {
        let (x, y) = (
            (i as u32 % scene.w) as f32 / w,
            (i as u32 / scene.w) as f32 / h,
        );
        let light = 2f32.powf(-2.6 + 5.2 * (0.6 * x + 0.4 * (1.0 - y)));
        *p = p.map(|v| v * light);
    }
    std::fs::create_dir_all(&args[1])?;
    for (name, ev) in [
        ("scene_1.jpg", 0.0f32),
        ("scene_2.jpg", -2.0),
        ("scene_3.jpg", 2.0),
    ] {
        let gain = 2f32.powf(ev);
        let mut shot = ImageF32::new(scene.w, scene.h);
        for (o, p) in shot.data.iter_mut().zip(&scene.data) {
            *o = p.map(|v| (v * gain).min(1.0));
        }
        azo_io::save(
            &Path::new(&args[1]).join(name),
            &shot,
            azo_io::SaveOptions::default(),
        )?;
    }
    Ok(())
}
