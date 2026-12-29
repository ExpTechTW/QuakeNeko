//! Long runs over real bathymetry. The depths are raw little-endian `f32` files
//! that are not in the repository; `QN_DEPTHS` names their folder.

use super::*;

/// name, west, east, south, north, cells per degree, and the place of the source.
type Region = (&'static str, f64, f64, f64, f64, u32, f64, f64);

const REGIONS: [Region; 3] = [
    ("japan4", 130.0, 156.0, 24.0, 46.0, 15, 143.5, 38.0),
    ("japan1", 138.0, 148.0, 33.0, 43.0, 60, 143.5, 38.0),
    ("taiwan1", 118.0, 130.0, 18.0, 28.0, 60, 123.0, 23.3),
];

fn load((name, w, e, s, n, per_degree, x, y): Region, height: f64) -> Option<Level> {
    let dir = std::env::var_os("QN_DEPTHS")?;
    let bytes = std::fs::read(std::path::Path::new(&dir).join(format!("{name}.f32"))).ok()?;
    let grid = Grid::spherical(w, e, s, n, per_degree).unwrap();
    let (values, _) = bytes.as_chunks::<4>();
    let data: Vec<f32> = values.iter().map(|b| f32::from_le_bytes(*b)).collect();
    assert_eq!(data.len(), grid.len());
    // A hump over the fault and a trough on its landward side.
    let hill = |x0: f64, a: f64| {
        move |px: f64, py: f64| a * (-((px - x0) / 0.35).powi(2) - ((py - y) / 1.0).powi(2)).exp()
    };
    let (up, down) = (hill(x, height), hill(x - 0.8, -0.4 * height));
    let initial = Field::from_fn(grid.clone(), |px, py| up(px, py) + down(px, py));
    Some(level(Field { grid, data }, initial))
}

#[test]
#[ignore = "needs depths that are not in the repository, and minutes"]
fn twelve_hours_over_real_bathymetry() {
    let hours: usize = std::env::var("QN_HOURS").map_or(12, |v| v.parse().unwrap());
    let only = std::env::var("QN_REGION").unwrap_or_default();
    let scheme = std::env::var("QN_SCHEME").unwrap_or_default();
    let height: f64 = std::env::var("QN_HEIGHT").map_or(5.0, |v| v.parse().unwrap());
    for region in REGIONS.into_iter().filter(|r| r.0.contains(&only)) {
        for model in MODELS
            .into_iter()
            .filter(|m| format!("{m:?}").contains(&scheme))
        {
            let Some(level) = load(region, height) else {
                return;
            };
            let grid = level.depth.grid.clone();
            let depth = level.depth.clone();
            let options = Options {
                courant: 0.8,
                ..Options::default()
            };
            let clock = std::time::Instant::now();
            let mut s = start(model, vec![level], Vec::new(), &options).unwrap();
            println!("{model:?} {} step {:.2} s", region.0, s.step_s());
            for hour in 1..=hours {
                until(&mut *s, hour as f64 * 3600.0);
                let eta = s.surface(0);
                assert!(eta.data.iter().all(|v| !v.is_infinite()));
                let (mut top, mut at, mut square, mut wet) = (0.0f32, 0, 0.0f64, 0);
                for (k, v) in eta.data.iter().enumerate().filter(|(_, v)| !v.is_nan()) {
                    if depth.data[k] > 0.0 && v.abs() > top {
                        (top, at) = (v.abs(), k);
                    }
                    square += if depth.data[k] > 0.0 {
                        f64::from(v * v)
                    } else {
                        0.0
                    };
                    wet += usize::from(depth.data[k] < 0.0);
                }
                let fastest = s
                    .extremes(0)
                    .max_speed
                    .iter()
                    .fold(0.0f32, |a, v| a.max(*v));
                if hour <= 2 || hour % 3 == 0 {
                    println!(
                        "  {hour:2} h: |eta| up to {top:.2} m at {:.2} {:.2} (depth {:.0}), rms {:.4} m, land wet {wet}, highest speed so far {fastest:.1} m/s, Courant {:.2}, volume {:+.3e} m3, {:.1} s",
                        grid.x(at % grid.nx),
                        grid.y(at / grid.nx),
                        depth.data[at],
                        (square / grid.len() as f64).sqrt(),
                        s.courant(),
                        s.volume_m3(),
                        clock.elapsed().as_secs_f64()
                    );
                }
            }
        }
    }
}
