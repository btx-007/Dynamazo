use super::*;
use azo_core::color::linear_to_srgb;
use azo_core::noise::{fbm, uniform};

/// Grey steps over `ev` EV from left to right.
fn steps(ev: f32) -> ImageF32 {
    let mut img = ImageF32::new(480, 64);
    for (i, p) in img.data.iter_mut().enumerate() {
        let s = (i % 480 / 40) as f32 / 11.0;
        *p = [exp2((s - 0.5) * ev - 2.0); 3];
    }
    img
}

fn row(out: &ImageF32) -> Vec<f32> {
    (0..12)
        .map(|i| out.data[32 * 480 + i * 40 + 20][1])
        .collect()
}

/// The default settings with one change.
fn with(f: impl Fn(&mut Develop)) -> Develop {
    let mut d = Develop::default();
    f(&mut d);
    d
}

/// Every menu choice and every slider at both ends, at full method strength.
fn all_settings() -> Vec<Develop> {
    let mut v = Vec::new();
    v.extend(Depth::ALL.iter().map(|&o| with(|d| d.depth = o)));
    v.extend(Detail::ALL.iter().map(|&o| with(|d| d.detail = o)));
    v.extend(Drama::ALL.iter().map(|&o| with(|d| d.drama = o)));
    for s in [-100.0, 100.0] {
        v.push(with(|d| d.tone_compression = s));
        v.push(with(|d| d.exposure = s));
        v.push(with(|d| d.shadows = s));
        v.push(with(|d| d.highlights = s));
        v.push(with(|d| d.contrast = s));
        v.push(with(|d| d.structure = s));
        v.push(with(|d| (d.blacks, d.whites) = (s, -s)));
        v.push(with(|d| (d.saturation, d.temperature, d.tint) = (s, s, s)));
        v.push(with(|d| {
            (d.shadows, d.highlights, d.contrast) = (s, -s, -s);
            (d.blacks, d.whites) = (s, -s);
        }));
    }
    v.iter_mut().for_each(|d| d.method_strength = 100.0);
    v
}

fn photo() -> ImageF32 {
    let mut img = ImageF32::new(300, 200);
    for (i, p) in img.data.iter_mut().enumerate() {
        let (x, y) = ((i % 300) as f32, (i / 300) as f32);
        let n = exp2(-5.0 * fbm(x / 40.0, y / 40.0, 4, 1));
        let c = uniform((x / 50.0) as i32, (y / 50.0) as i32, 2);
        *p = [n, n * (0.4 + 0.6 * c), n * (1.0 - 0.7 * c)];
    }
    img
}

#[test]
fn a_finished_photo_stays_unchanged() {
    let img = photo();
    let (out, st) = develop(&img, Source::Photo, &with(|d| d.method_strength = 0.0));
    assert!(st.high - st.low < TARGET);
    for (a, b) in img.data.iter().flatten().zip(out.data.iter().flatten()) {
        let d = linear_to_srgb(*a) - linear_to_srgb(*b);
        assert!(d.abs() < 1.0 / 255.0, "{a} {b}");
    }
}

#[test]
fn the_curve_never_reverses_tones() {
    for range in [5.0, 9.0, 16.0] {
        let st = SceneStats {
            anchor: -3.0,
            low: -0.6 * range,
            high: 0.4 * range,
        };
        for set in all_settings() {
            let c = Curve::new(&set, &Method::new(&set), &st);
            assert!(c.v.windows(2).all(|w| w[1] > w[0]), "{set:?}");
            for source in [Source::Scene, Source::Photo] {
                let d = Display::new(source, c.at(st.high));
                let y: Vec<f32> = c.v.iter().map(|&e| d.at(e)).collect();
                assert!(y.windows(2).all(|w| w[1] >= w[0] - 1e-6), "{set:?}");
            }
        }
    }
}

#[test]
fn wide_range_fits_and_keeps_its_order() {
    for tc in [-100.0, 0.0, 100.0] {
        let set = with(|d| d.tone_compression = tc);
        let (out, st) = develop(&steps(14.0), Source::Scene, &set);
        assert!(st.high - st.low > 12.0);
        let r = row(&out);
        assert!(r.windows(2).all(|w| w[1] >= w[0]), "{r:?}");
        assert!(r[11] > 0.75 && r[0] < 0.1, "{r:?}");
    }
}

#[test]
fn hard_edges_get_no_rims() {
    // Near the edge, neither side may become darker or brighter than far away.
    for ev in [1.0f32, 3.0, 8.0] {
        let mut img = ImageF32::new(900, 600);
        for (i, p) in img.data.iter_mut().enumerate() {
            let half = if i % 900 >= 450 { ev / 2.0 } else { -ev / 2.0 };
            *p = [0.1 * exp2(half); 3];
        }
        let (out, _) = develop(&img, Source::Scene, &Develop::default());
        let y: Vec<f32> = (0..900)
            .map(|x| linear_to_srgb(out.data[300 * 900 + x][1]))
            .collect();
        let over = y[450..].iter().fold(0f32, |m, v| m.max(v - y[890]));
        let under = y[..450].iter().fold(0f32, |m, v| m.max(y[10] - v));
        assert!(over < 0.02 && under < 0.02, "{ev} EV: {over} {under}");
    }
}

#[test]
fn sliders_do_what_they_say() {
    let img = steps(10.0);
    let get = |s: &Develop| row(&develop(&img, Source::Scene, s).0);
    let base = get(&Develop::default());
    // Setting, and the step that must become brighter.
    for (s, i) in [
        (with(|d| d.tone_compression = 100.0), 2),
        (with(|d| d.exposure = 25.0), 5),
        (with(|d| d.shadows = 60.0), 3),
        (with(|d| d.highlights = 60.0), 8),
        (with(|d| d.contrast = 60.0), 8),
        (with(|d| d.blacks = 60.0), 0),
        (with(|d| d.whites = 60.0), 9),
    ] {
        let r = get(&s);
        assert!(r[i] > base[i] * 1.02, "{s:?} {r:?} {base:?}");
    }
    let sat = |s: f32| {
        let (o, _) = develop(&photo(), Source::Scene, &with(|d| d.saturation = s));
        o.data.iter().map(|p| (p[0] - p[2]).abs()).sum::<f32>()
    };
    assert!(sat(50.0) > sat(0.0) && sat(-100.0) < 0.01 * sat(0.0));
    let (warm, _) = develop(&img, Source::Scene, &with(|d| d.temperature = 50.0));
    let p = warm.data[32 * 480 + 220];
    assert!(p[0] > p[2] * 1.2);
}

#[test]
fn every_pixel_is_valid_with_every_setting() {
    let mut img = steps(14.0);
    img.data[0] = [0.0; 3];
    img.data[1] = [-0.1, 0.0, 1000.0];
    img.data[2] = [3.0, -0.5, -0.2];
    for s in all_settings() {
        let (out, _) = develop(&img, Source::Scene, &s);
        let ok = |v: &f32| (0.0..=1.0).contains(v);
        assert!(out.data.iter().flatten().all(ok), "{s:?}");
    }
}

#[test]
fn nonsense_settings_are_repaired() {
    let s = with(|d| {
        d.exposure = f32::NAN;
        d.shadows = 900.0;
        d.method_strength = -5.0;
    })
    .clamped();
    assert_eq!(
        (s.exposure, s.shadows, s.method_strength),
        (0.0, 100.0, 0.0)
    );
    assert_eq!(Detail::from_key("rich"), Some(Detail::Rich));
}

#[test]
fn a_region_matches_the_whole_picture() {
    let mut scene = ImageF32::new(90, 60);
    for (i, p) in scene.data.iter_mut().enumerate() {
        let (x, y) = ((i % 90) as f32, (i / 90) as f32);
        *p = [
            0.02 + x * 0.03,
            0.05 + y * 0.01,
            0.4 * (x * 0.3).sin().abs(),
        ];
    }
    let set = Develop {
        drama: crate::Drama::Rough,
        ..Develop::default()
    };
    let l = Layers::new(&scene, Source::Scene, &set, None);
    let all = render(&scene, &l, &set);
    let r = Region {
        x: 31,
        y: 7,
        w: 40,
        h: 50,
    };
    let part = render_region(&scene, &l, &set, r);
    assert_eq!((part.w, part.h), (40, 50));
    for y in 0..50 {
        for x in 0..40 {
            let a = all.data[(y + 7) * 90 + x + 31];
            assert_eq!(part.data[y * 40 + x], a);
        }
    }
    // A region over the edge is clipped.
    let edge = render_region(
        &scene,
        &l,
        &set,
        Region {
            x: 80,
            y: 50,
            w: 40,
            h: 40,
        },
    );
    assert_eq!((edge.w, edge.h), (10, 10));
}
