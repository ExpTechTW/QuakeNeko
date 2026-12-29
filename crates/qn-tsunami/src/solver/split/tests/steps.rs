//! Length of a step and its limit.

use super::*;
use crate::Error;

/// A sea of 9000 m with a grid four times finer in it.
fn nested(depth: f64, inner_depth: f64) -> Vec<Level> {
    let outer = Grid::spherical(140.0, 150.0, 30.0, 40.0, 10).unwrap();
    let inner = Grid::spherical(144.4, 145.6, 34.4, 35.6, 40).unwrap();
    let hill = |x: f64, y: f64| (-((x - 145.0).powi(2) + (y - 35.0).powi(2))).exp();
    vec![
        level(
            Field::new(outer.clone(), depth as f32),
            Field::from_fn(outer, hill),
        ),
        Level {
            parent: Some(0),
            earliest_s: Vec::new(),
            ..level(
                Field::new(inner.clone(), inner_depth as f32),
                Field::from_fn(inner, hill),
            )
        },
    ]
}

#[test]
fn the_step_is_the_courant_number_over_the_long_wave_speed() {
    let grid = nested(9000.0, 9000.0)[0].depth.grid.clone();
    for model in MODELS {
        let rate = courant_rate(model, grid.dx_m(grid.ny - 1), grid.dy_m(), 9000.0);
        for courant in [0.5, most_courant(model)] {
            let options = Options {
                courant,
                ..Options::default()
            };
            let s = start(model, nested(9000.0, 9000.0), Vec::new(), &options).unwrap();
            let expected = courant / rate;
            // The hill of 1 m makes the water a little deeper.
            println!(
                "{model:?} C {courant}: step {:.4} s, formula {expected:.4} s",
                s.step_s()
            );
            assert!((s.step_s() / expected - 1.0).abs() < 1e-4);
        }
    }
}

#[test]
fn a_long_run_at_the_highest_courant_number_does_not_grow() {
    for model in MODELS {
        for courant in [0.8, most_courant(model)] {
            let options = Options {
                courant,
                manning: 0.0,
                edge: Edge::Wall,
                ..Options::default()
            };
            let mut s = start(model, nested(9000.0, 9000.0), Vec::new(), &options).unwrap();
            let size = |s: &dyn Solver| {
                (0..2)
                    .flat_map(|k| s.surface(k).data)
                    .fold(0.0f32, |a, v| a.max(v.abs()))
            };
            let mut top = 0.0f32;
            s.advance(500);
            for _ in 0..10 {
                s.advance(50);
                top = top.max(size(&*s));
            }
            println!(
                "{model:?} C {courant}: highest |eta| after 500 to 1000 steps {top:.3} m, Courant {:.4}, volume {:+.2e}",
                s.courant(),
                s.volume_m3()
            );
            assert!(top < 1.0, "{model:?} {courant}: {top}");
            assert!(s.courant() < most_courant(model) + 1e-4);
        }
    }
}

#[test]
fn a_step_beyond_the_limit_is_refused() {
    for model in MODELS {
        let with = |step| Options {
            step_s: Some(step),
            ..Options::default()
        };
        let limit = {
            let s = start(
                model,
                nested(9000.0, 9000.0),
                Vec::new(),
                &Options::default(),
            )
            .unwrap();
            s.step_s() / Options::default().courant * most_courant(model)
        };
        assert!(
            start(
                model,
                nested(9000.0, 9000.0),
                Vec::new(),
                &with(limit * 0.999)
            )
            .is_ok()
        );
        let refused = start(
            model,
            nested(9000.0, 9000.0),
            Vec::new(),
            &with(limit * 1.001),
        );
        assert!(matches!(refused, Err(Error::Input("step_s", _))));
    }
}

/// The number that is asked for is that of still water; a wave adds its own speed
/// and height to it, and a step that would go beyond the limit is cut.
#[test]
fn the_courant_number_passes_the_asked_one_by_the_speed_of_the_water_only() {
    for model in MODELS {
        for (depth, more) in [(4000.0, 1.001), (20.0, 1.1)] {
            let mut s =
                start(model, nested(depth, depth), Vec::new(), &Options::default()).unwrap();
            s.advance(100);
            // |u| ≤ η·√(g/h) and √(g(h + η)) ≤ √(gh)·(1 + η/2h), with η ≤ 1 m.
            let ratio = s.courant() / Options::default().courant;
            println!("{model:?} {depth} m: {ratio:.5} of the asked number");
            assert!((1.0 - 1e-6..more).contains(&ratio), "{model:?}: {ratio}");
        }
    }
}
