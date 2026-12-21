use super::*;
use crate::tone::{render, render_region, Source};
use azo_core::color::luma709;
use azo_core::settings::LocalShape;

/// A soft colourful scene with a wide brightness range.
fn scene() -> ImageF32 {
    let mut img = ImageF32::new(120, 80);
    for (i, p) in img.data.iter_mut().enumerate() {
        let (x, y) = ((i % 120) as f32, (i / 120) as f32);
        let v = libm::exp2f(-7.0 + x / 12.0);
        *p = [v * (0.6 + y / 160.0), v * 0.8, v * (1.1 - y / 160.0)];
    }
    img
}

fn point(at: [f32; 2], f: impl Fn(&mut LocalValues)) -> LocalAdj {
    let mut a = LocalAdj::new("p".into(), LocalShape::point(at));
    if let LocalShape::Point { size, .. } = &mut a.shape {
        *size = 15.0;
    }
    f(&mut a.values);
    a
}

fn develop(set: &Develop) -> ImageF32 {
    let s = scene();
    let l = Layers::new(&s, Source::Scene, set, None);
    render(&s, &l, set)
}

const MIDDLE: usize = 40 * 120 + 60;
const CORNER: usize = 79 * 120 + 119;

#[test]
fn without_changes_the_picture_stays_the_same() {
    let plain = develop(&Develop::default());
    let mut set = Develop::default();
    set.local.list.push(point([0.5, 0.5], |_| {}));
    assert!(!active(&Develop::default()));
    assert_eq!(
        develop(&set).data,
        plain.data,
        "a neutral point changes nothing"
    );
    set.local.list[0].values.exposure = 60.0;
    set.local.enabled = false;
    assert_eq!(develop(&set).data, plain.data, "switched off");
}

#[test]
fn a_point_changes_only_its_area() {
    let plain = develop(&Develop::default());
    for (k, name) in LOCAL_KEYS.iter().enumerate() {
        for v in [-100.0, 100.0] {
            let mut set = Develop::default();
            set.local
                .list
                .push(point([0.5, 0.5], |lv| *lv.get_mut(k) = v));
            let out = develop(&set);
            assert!(
                out.data
                    .iter()
                    .flatten()
                    .all(|c| c.is_finite() && (0.0..=1.0).contains(c)),
                "{} {v}",
                name
            );
            assert_eq!(out.data[CORNER], plain.data[CORNER], "{} {v}", name);
            assert_ne!(out.data[MIDDLE], plain.data[MIDDLE], "{} {v}", name);
        }
    }
    // Exposure brightens, saturation adds colour, temperature warms.
    let one = |f: fn(&mut LocalValues)| {
        let mut set = Develop::default();
        set.local.list.push(point([0.5, 0.5], f));
        develop(&set).data[MIDDLE]
    };
    let p = plain.data[MIDDLE];
    assert!(luma709(one(|v| v.exposure = 50.0)) > luma709(p) * 1.2);
    let chroma = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    assert!(chroma(one(|v| v.saturation = 80.0)) > chroma(p) * 1.2);
    let warm = one(|v| v.temperature = 80.0);
    assert!(warm[0] / warm[2] > p[0] / p[2] * 1.1);
}

#[test]
fn overlapping_adjustments_share_their_area() {
    let mut set = Develop::default();
    set.local
        .list
        .push(point([0.5, 0.5], |v| v.exposure = 80.0));
    set.local.list.push(point([0.5, 0.5], |_| {}));
    let s = scene();
    let l = Layers::new(&s, Source::Scene, &set, None);
    let mut refs = refs(&s, &l, &set);
    let f = fields_for(&s, &l, &set, None, &mut refs).unwrap();
    // A neutral point on top halves the change in the middle.
    assert!((f.at(EXPOSURE, MIDDLE) - 0.4).abs() < 0.02);
    assert!(!f.has(CONTRAST));
}

#[test]
fn masks_do_not_move_while_sliders_change() {
    let s = scene();
    let mut a = Develop::default();
    a.local
        .list
        .push(LocalAdj::new("l".into(), LocalShape::luminosity(0.6)));
    a.local.list[0].values.contrast = 40.0;
    let mut b = a.clone();
    (b.exposure, b.contrast, b.method_strength) = (60.0, -30.0, 90.0);
    b.local.list[0].values.contrast = -70.0;
    let mask = |set: &Develop| {
        let l = Layers::new(&s, Source::Scene, set, None);
        let mut refs = refs(&s, &l, set);
        masks_for(&s, &l, set, None, &mut refs)
    };
    assert_eq!(mask(&a), mask(&b));
}

#[test]
fn a_region_matches_the_whole_picture() {
    let mut set = Develop::default();
    set.local.list.push(point([0.4, 0.5], |v| {
        (v.exposure, v.structure, v.method_strength) = (40.0, 60.0, -50.0);
    }));
    set.local.list.push(point([0.6, 0.3], |v| {
        (v.contrast, v.blacks, v.temperature) = (50.0, -40.0, 30.0);
    }));
    let mut lum = LocalAdj::new("l".into(), LocalShape::luminosity(0.3));
    lum.values.whites = 70.0;
    set.local.list.push(lum);
    let s = scene();
    let l = Layers::new(&s, Source::Scene, &set, None);
    let all = render(&s, &l, &set);
    let r = Region {
        x: 33,
        y: 11,
        w: 50,
        h: 44,
    };
    let part = render_region(&s, &l, &set, r);
    for y in 0..44 {
        for x in 0..50 {
            assert_eq!(part.data[y * 50 + x], all.data[(y + 11) * 120 + x + 33]);
        }
    }
}

#[test]
fn local_adjustments_survive_a_file() {
    let mut set = Develop::default();
    set.local.list.push(point([0.3, 0.7], |v| v.tint = -25.0));
    set.local.list[0].values.method_strength = 500.0;
    let set = set.clamped();
    assert_eq!(set.local.list[0].values.method_strength, 100.0);
    let text = serde_json::to_string(&set).unwrap();
    let back: Develop = serde_json::from_str(&text).unwrap();
    assert_eq!(back, set);
}
