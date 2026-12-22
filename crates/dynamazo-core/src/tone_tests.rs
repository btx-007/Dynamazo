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
        v.push(with(|d| {
            (d.graduated.upper, d.graduated.lower) = (s, -s);
            d.graduated.rotation = s;
            d.vignette.amount = s;
            d.levels.midtones = 50.0 + s / 2.0;
        }));
        v.push(with(|d| {
            d.curves.rgb = vec![[0.0, 0.1], [0.5, 0.7], [1.0, 0.9]];
            d.curves.blue = vec![[0.0, 0.0], [0.5, 0.3], [1.0, 1.0]];
            d.saturation = s;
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
    let mut set = Develop {
        drama: crate::Drama::Rough,
        ..Develop::default()
    };
    set.apply_text("grad_upper=-60, grad_rotation=20, vignette=-50, levels_midtones=60")
        .unwrap();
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

/// Brightness of a flat grey picture after the finishing steps.
fn finished(f: impl Fn(&mut Develop)) -> ImageF32 {
    let scene = ImageF32 {
        w: 60,
        h: 40,
        data: vec![[0.2, 0.15, 0.1]; 2400],
    };
    let set = with(f);
    develop(&scene, Source::Photo, &set).0
}

#[test]
fn the_graduated_filter_darkens_above_and_keeps_the_colour() {
    let plain = finished(|_| {});
    let out = finished(|d| d.graduated.upper = -50.0);
    let (top, bottom) = (out.data[30], out.data[39 * 60 + 30]);
    let p = plain.data[30];
    assert!(
        (luma709(top) / luma709(p) - 0.5).abs() < 0.02,
        "1 EV darker"
    );
    assert!((luma709(bottom) - luma709(p)).abs() < 0.002);
    assert!((top[0] / top[2] - p[0] / p[2]).abs() < 0.01, "same hue");
    // Turned upside down, the bottom gets darker.
    let out = finished(|d| (d.graduated.upper, d.graduated.rotation) = (-50.0, 180.0));
    assert!(luma709(out.data[39 * 60 + 30]) < luma709(p) * 0.6);
    // Shift moves the edge.
    let low = finished(|d| (d.graduated.upper, d.graduated.shift) = (-50.0, 80.0));
    assert!(luma709(low.data[20 * 60 + 30]) < luma709(out.data[20 * 60 + 30]) + 0.001);
}

#[test]
fn vignette_levels_and_curves_work_on_the_finished_picture() {
    let plain = finished(|_| {});
    let p = luma709(plain.data[20 * 60 + 30]);
    let v = finished(|d| d.vignette.amount = -80.0);
    assert!(luma709(v.data[0]) < luma709(plain.data[0]) * 0.5);
    assert!((luma709(v.data[20 * 60 + 30]) - p).abs() < 0.002);
    let lv = finished(|d| d.levels.midtones = 80.0);
    assert!(luma709(lv.data[0]) > p * 1.2, "lighter middle");
    let c = finished(|d| d.curves.rgb = vec![[0.0, 0.0], [0.5, 0.3], [1.0, 1.0]]);
    assert!(luma709(c.data[0]) < p);
    let r = finished(|d| d.curves.red = vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]);
    assert!(
        r.data[0][0] > plain.data[0][0] * 1.3 && (r.data[0][2] - plain.data[0][2]).abs() < 1e-4
    );
}

#[test]
fn settings_survive_a_file_and_text() {
    let mut s = Develop::default();
    s.apply_text(
        "drama=moody, depth=strong, exposure=20, shadows=500, grad_lower=30, curve=0:0 0.4:0.5 1:1",
    )
    .unwrap();
    assert_eq!(s.drama, Drama::Moody);
    assert_eq!(s.depth, Depth::Strong);
    assert_eq!(
        (s.exposure, s.shadows, s.graduated.lower),
        (20.0, 100.0, 30.0)
    );
    assert_eq!(s.curves.rgb.len(), 3);
    assert!(s.apply_text("drama=loud").is_err());
    assert!(s.apply_text("colour=3").is_err());
    assert!(s.apply_text("exposure").is_err());
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"moody\""));
    let back: Develop = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    // Missing values take their defaults.
    let part: Develop = serde_json::from_str(r#"{"exposure": 10}"#).unwrap();
    assert_eq!(part, with(|d| d.exposure = 10.0));
}

#[test]
fn quick_log_and_power_are_exact_enough() {
    for i in -1400..1400 {
        let e = i as f32 / 100.0;
        let v = libm::exp2f(e);
        assert!((exp2(e) / v - 1.0).abs() < 1e-6, "exp2 {e}");
        assert!((log2(v) - e).abs() < 3e-6, "log2 {v}");
    }
}
