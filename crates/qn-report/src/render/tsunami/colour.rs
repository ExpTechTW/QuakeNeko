//! Colours of the wave fields: fixed knots, so that a colour is the same height
//! in every picture and on the page (docs/CHARTS.md §1.4).

use tiny_skia::Color;

use super::super::Theme;

/// Stops of a ramp, evenly spread, sRGB.
pub(super) type Stops = [u32; 8];

/// Height of the water and speed, weak to strong.
const HEIGHT: [Stops; 2] = [
    [
        0x23304f, 0x2f4a7c, 0x35689a, 0x3488a8, 0x3fa9ad, 0x69c8ad, 0xa5e3ba, 0xe6f8e4,
    ],
    [
        0xcfe9dc, 0x9fd6c0, 0x69bdb0, 0x429fa6, 0x357e9b, 0x345d8b, 0x2f3f70, 0x1f1f45,
    ],
];
/// Below the still level, sea floor down.
const DOWN: [Stops; 2] = [
    [
        0x2a3a4e, 0x2c4d73, 0x2f639a, 0x357abd, 0x4d93d6, 0x73ade6, 0x9cc7f2, 0xc9e2fb,
    ],
    [
        0xc3d6ea, 0x9dbfe1, 0x76a6d5, 0x5089c5, 0x336caf, 0x205292, 0x143b72, 0x0c2850,
    ],
];
/// Above the still level, sea floor up.
const UP: [Stops; 2] = [
    [
        0x4a352c, 0x6b4229, 0x8f5127, 0xb36228, 0xd17837, 0xe6945a, 0xf4b487, 0xfcd7ba,
    ],
    [
        0xefd2bd, 0xe8b48f, 0xdd9463, 0xcb743c, 0xb0571f, 0x8e4112, 0x6b2f0c, 0x4a2008,
    ],
];
/// Arrival, early to late.
const ARRIVAL: [Stops; 2] = [
    [
        0xf1e6fa, 0xdcc3f2, 0xc39fe8, 0xa97bdb, 0x8c5cc6, 0x6d43a4, 0x50327d, 0x372758,
    ],
    [
        0x33115f, 0x4d1f86, 0x6936a6, 0x8653bf, 0xa175d1, 0xbb98e0, 0xd2bbec, 0xe6daf5,
    ],
];
/// Height at the coast, one colour for each class above the lowest, which is a
/// hollow mark.
const COAST: [[u32; 5]; 2] = [
    [0xbd373f, 0xe85a13, 0xfa9116, 0xffc65a, 0xfff6b7],
    [0xf2b036, 0xd97c00, 0xb84b03, 0x960708, 0x5b001d],
];

/// Upper limits of the classes of the height at the coast, m; the last class
/// has none.
pub(super) const COAST_LIMITS: [f64; 5] = [0.2, 1.0, 3.0, 5.0, 10.0];
pub(super) const COAST_CLASSES: usize = COAST_LIMITS.len() + 1;

/// Knots of the height of the water, m.
pub(super) const HEIGHT_KNOTS: [f64; 8] = [0.01, 0.05, 0.2, 1.0, 3.0, 5.0, 10.0, 20.0];
/// The knots of a field that stays below [`SMALL_BELOW`]: the fixed ones would
/// leave its map empty.
pub(super) const SMALL_KNOTS: [f64; 8] = [0.0005, 0.002, 0.005, 0.01, 0.02, 0.03, 0.05, 0.1];
pub(super) const SMALL_BELOW: f64 = 0.05;
/// Knots of the speed of the current, m/s.
pub(super) const SPEED_KNOTS: [f64; 8] = [0.01, 0.05, 0.1, 0.5, 1.0, 2.0, 5.0, 10.0];

/// Opacity of a field over the map, reached at the second knot.
const FIELD_ALPHA: f32 = 0.92;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ramp {
    Height,
    Up,
    Down,
    Arrival,
}

fn slot(theme: Theme) -> usize {
    match theme {
        Theme::Dark => 0,
        Theme::Light => 1,
    }
}

pub(super) fn stops(ramp: Ramp, theme: Theme) -> Stops {
    let ramps = match ramp {
        Ramp::Height => HEIGHT,
        Ramp::Up => UP,
        Ramp::Down => DOWN,
        Ramp::Arrival => ARRIVAL,
    };
    ramps[slot(theme)]
}

pub(super) fn rgb(v: u32) -> Color {
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

/// The colour at `t` (0..1) of a ramp, linear in sRGB between the stops.
pub(super) fn ramp_at(stops: &Stops, t: f64) -> Color {
    let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f64;
    let k = (t.floor() as usize).min(stops.len() - 2);
    let f = (t - k as f64) as f32;
    let (a, b) = (rgb(stops[k]), rgb(stops[k + 1]));
    let mix = |a: f32, b: f32| a + (b - a) * f;
    Color::from_rgba(
        mix(a.red(), b.red()),
        mix(a.green(), b.green()),
        mix(a.blue(), b.blue()),
        1.0,
    )
    .unwrap_or(a)
}

/// Where `v` lies on a ramp: the knots are evenly spread, between two of them
/// the position is linear in log(v). `None` below the first knot and for a
/// value that is not finite.
pub(super) fn knot_position(knots: &[f64; 8], v: f64) -> Option<f64> {
    if v.is_nan() || v < knots[0] {
        return None;
    }
    let last = knots.len() - 1;
    if v >= knots[last] {
        return Some(1.0);
    }
    let k = knots.iter().rposition(|&k| k <= v)?;
    let f = (v / knots[k]).ln() / (knots[k + 1] / knots[k]).ln();
    Some((k as f64 + f) / last as f64)
}

/// The knots for a field whose highest |value| is `highest`.
pub(super) fn height_knots(highest: f64) -> &'static [f64; 8] {
    if highest < SMALL_BELOW {
        &SMALL_KNOTS
    } else {
        &HEIGHT_KNOTS
    }
}

/// A field's colour at position `t`: opaque from the second knot on.
pub(super) fn field_colour(stops: &Stops, t: f64) -> Color {
    let mut c = ramp_at(stops, t);
    let first = 1.0 / (stops.len() - 1) as f64;
    c.set_alpha(FIELD_ALPHA * (t / first).clamp(0.0, 1.0) as f32);
    c
}

/// The class of a height at the coast, 0 the lowest. A limit belongs to the class
/// below it, as in Japan's "up to 3 m", but for the 0.2 m of an advisory.
pub(super) fn coast_class(height_m: f64) -> usize {
    let reached = |l: f64| height_m > l || (l < 1.0 && height_m >= l);
    COAST_LIMITS.iter().filter(|&&l| reached(l)).count()
}

/// The fill of a class; `None` for the lowest, a hollow mark.
pub(super) fn coast_colour(class: usize, theme: Theme) -> Option<Color> {
    let k = class.checked_sub(1)?;
    COAST[slot(theme)].get(k).map(|&v| rgb(v))
}

/// The bands of a map of arrivals: seconds of a band, the finest of 10, 15, 30,
/// 60, 120, 180 and 360 minutes with at most `bands` bands up to `latest`.
pub(super) fn arrival_step(latest: f64, bands: usize) -> f64 {
    [10.0, 15.0, 30.0, 60.0, 120.0, 180.0, 360.0]
        .into_iter()
        .map(|m| m * 60.0)
        .find(|s| latest / s <= bands as f64)
        .unwrap_or(21_600.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OKLab of an sRGB colour.
    fn oklab(v: u32) -> [f64; 3] {
        let c = |s: u32| {
            let x = f64::from((v >> s) & 0xff) / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (c(16), c(8), c(0));
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        [
            0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        ]
    }

    /// Strong is the lightest on dark and the darkest on light, and no step is
    /// flat: grey print and a colour-blind reader keep the order.
    #[test]
    fn every_ramp_is_monotone_in_lightness() {
        for (theme, up) in [(Theme::Dark, 1.0), (Theme::Light, -1.0)] {
            for ramp in [Ramp::Height, Ramp::Up, Ramp::Down, Ramp::Arrival] {
                let up = if ramp == Ramp::Arrival { -up } else { up };
                let l: Vec<f64> = stops(ramp, theme).iter().map(|&v| oklab(v)[0]).collect();
                for w in l.windows(2) {
                    assert!((w[1] - w[0]) * up > 0.04, "{ramp:?} {theme:?} {l:?}");
                }
            }
            let l: Vec<f64> = COAST[slot(theme)].iter().map(|&v| oklab(v)[0]).collect();
            for w in l.windows(2) {
                assert!((w[1] - w[0]) * up > 0.08, "coast {theme:?} {l:?}");
            }
        }
    }

    #[test]
    fn a_height_has_one_place_on_the_ramp() {
        let at = |v| knot_position(&HEIGHT_KNOTS, v);
        assert_eq!(at(0.009), None);
        assert_eq!(at(f64::NAN), None);
        assert_eq!(at(f64::NEG_INFINITY), None);
        for (k, &v) in HEIGHT_KNOTS.iter().enumerate() {
            assert!((at(v).expect("a knot") - k as f64 / 7.0).abs() < 1e-12);
        }
        // Halfway between 1 and 3 in the logarithm.
        assert!((at(3f64.sqrt()).expect("a value") - 3.5 / 7.0).abs() < 1e-12);
        assert_eq!(at(40.0), Some(1.0));
    }

    #[test]
    fn small_waves_get_their_own_knots() {
        assert_eq!(height_knots(0.049)[0], 0.0005);
        assert_eq!(height_knots(0.05)[0], 0.01);
        assert_eq!(height_knots(40.0)[7], 20.0);
        assert!(knot_position(height_knots(0.01), 0.01).is_some_and(|t| t > 0.4));
    }

    #[test]
    fn a_limit_belongs_to_the_class_below_it_but_for_the_first() {
        for (h, class) in [
            (0.0, 0),
            (0.19, 0),
            (0.2, 1),
            (1.0, 1),
            (1.01, 2),
            (3.0, 2),
            (5.0, 3),
            (10.0, 4),
            (10.1, 5),
            (41.0, 5),
        ] {
            assert_eq!(coast_class(h), class, "{h}");
        }
        assert!(coast_colour(0, Theme::Dark).is_none());
        assert_eq!(COAST_CLASSES - 1, COAST[0].len());
        for class in 1..COAST_CLASSES {
            assert!(coast_colour(class, Theme::Light).is_some());
        }
    }

    #[test]
    fn arrival_bands_have_round_steps() {
        assert_eq!(arrival_step(3_600.0, 12), 600.0);
        assert_eq!(arrival_step(4.0 * 3_600.0, 12), 1_800.0);
        assert_eq!(arrival_step(24.0 * 3_600.0, 12), 7_200.0);
        assert_eq!(arrival_step(36.0 * 3_600.0, 12), 10_800.0);
        assert_eq!(arrival_step(96.0 * 3_600.0, 12), 21_600.0);
    }

    /// The table of docs/CHARTS.md §1.4 is what the page follows too.
    #[test]
    fn the_scales_are_those_of_the_chart_rules() {
        let charts =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/CHARTS.md"))
                .expect("read CHARTS.md");
        let hexes = |stops: &[u32]| {
            stops
                .iter()
                .map(|v| format!("{v:06x}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        for ramp in [HEIGHT, DOWN, UP, ARRIVAL] {
            for s in ramp {
                assert!(charts.contains(&hexes(&s)), "{}", hexes(&s));
            }
        }
        for s in COAST {
            assert!(charts.contains(&hexes(&s)), "{}", hexes(&s));
        }
        for knots in [HEIGHT_KNOTS, SMALL_KNOTS, SPEED_KNOTS] {
            let list = knots.map(|k| k.to_string()).join(" ");
            assert!(charts.contains(&list), "{list}");
        }
    }
}
