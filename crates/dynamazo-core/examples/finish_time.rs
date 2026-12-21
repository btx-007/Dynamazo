//! Times a 1600 px render with and without the finishing steps.
use azo_core::image::ImageF32;
use dynamazo_core::{presets::PRESETS, render, Develop, Layers, Source};
use std::time::Instant;

fn main() {
    let mut scene = ImageF32::new(1600, 1200);
    for (i, p) in scene.data.iter_mut().enumerate() {
        let (x, y) = ((i % 1600) as f32, (i / 1600) as f32);
        *p = [
            0.01 + x / 400.0,
            0.02 + y / 900.0,
            0.05 + (x * 0.01).sin().abs(),
        ];
    }
    let base = Develop::default();
    let l = Layers::new(&scene, Source::Scene, &base, None);
    let mut cases = vec![("default", base.clone())];
    for (name, text) in [
        ("vignette", "vignette=-10"),
        ("graduated", "grad_upper=-40"),
        ("levels", "levels_midtones=60"),
        ("curve", "curve=0:0 0.5:0.6 1:1"),
        ("blue curve", "curve_blue=0:0.03 0.5:0.49 1:0.96"),
    ] {
        let mut s = base.clone();
        s.apply_text(text).unwrap();
        cases.push((name, s));
    }
    cases.push(("01 Balanced", PRESETS[0].settings()));
    for (name, s) in cases {
        let _ = render(&scene, &l, &s);
        let t = Instant::now();
        for _ in 0..10 {
            let _ = render(&scene, &l, &s);
        }
        println!("{name:12} {:.1} ms", t.elapsed().as_secs_f32() * 100.0);
    }
}
