//! Times a 1600 px render with local adjustments: measuring the masks once, then each slider move (the
//! masks are kept, only the changes are mixed and the picture rendered).
use azo_core::image::ImageF32;
use azo_core::settings::LocalShape;
use dynamazo_core::local::{self, LocalAdj};
use dynamazo_core::{render_with, Develop, Layers, Source};
use std::time::Instant;

fn ms(t: Instant, n: u32) -> f32 {
    t.elapsed().as_secs_f32() * 1000.0 / n as f32
}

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
    let mut set = Develop::default();
    let l = Layers::new(&scene, Source::Scene, &set, None);
    let t = Instant::now();
    for _ in 0..5 {
        let _ = render_with(&scene, &l, &set, None);
    }
    println!("no local        {:.1} ms", ms(t, 5));
    for (n, at) in [(1, 0.3), (2, 0.5), (3, 0.7)] {
        let mut a = LocalAdj::new(format!("p{n}"), LocalShape::point([at, 0.5]));
        a.values.exposure = 30.0;
        a.values.structure = 40.0;
        a.values.temperature = 20.0;
        set.local.list.push(a);
    }
    let mut lum = LocalAdj::new("l".into(), LocalShape::luminosity(0.8));
    lum.values.contrast = 30.0;
    set.local.list.push(lum);
    let t = Instant::now();
    let mut refs = local::refs(&scene, &l, &set);
    let masks = local::masks_for(&scene, &l, &set, None, &mut refs);
    println!("measure 4 masks {:.1} ms", ms(t, 1));
    let t = Instant::now();
    for k in 0..5 {
        set.local.list[0].values.exposure = 10.0 * k as f32;
        let f = local::fields(&set, &masks);
        let _ = render_with(&scene, &l, &set, f.as_ref());
    }
    println!("slider move     {:.1} ms", ms(t, 5));
}
