//! Writes `assets/velocity/iasp91_tt.txt`: IASP91 first-arrival P and S
//! travel times for a surface receiver, the table
//! [`qn_velocity::GlobalTravelTimes`] reads.
//!
//! ```text
//! cargo run --release -p qn-velocity --example iasp91_table > assets/velocity/iasp91_tt.txt
//! cargo run --release -p qn-velocity --example iasp91_table -- --check
//! ```
//!
//! Rays are traced exactly through IASP91 (Kennett & Engdahl 1991) cut into
//! 0.5 km spherical shells of constant velocity (the shell's mid-depth
//! value): a ray of slowness `p` (s/rad) has impact parameter `b = p·v` in a
//! shell, and crossing it from radius `r1` down to `r2` covers
//! `acos(b/r1) − acos(b/r2)` rad in `(√(r1²−b²) − √(r2²−b²))/v` s. Both the
//! up-going and the down-going branch from the source are traced for 30 000
//! slownesses and the first arrival at a distance is the earliest crossing
//! of any branch (triplications included). Beyond the ray that grazes the
//! core–mantle boundary the time continues along that ray's slowness (Pdiff,
//! Sdiff). No core phases (PKP, SKS).
//!
//! `--check` prints, instead of the table, the tracer's error on a
//! homogeneous sphere (straight chords) and the table's linear
//! interpolation error at the midpoints between its nodes.

/// Earth radius, km.
const R: f64 = 6371.0;
/// The core–mantle boundary depth, km.
const CMB: f64 = 2889.0;
/// Distance step of the table, degrees.
const DELTA_STEP: f64 = 0.5;
/// Largest distance of the table, degrees.
const DELTA_MAX: f64 = 100.0;
/// The depths of the table, km: every 5 km through the crust, then denser
/// around IASP91's first-order changes (20, 35, 120, 210, 410, 660 km).
const DEPTHS: &[f64] = &[
    0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 120.0,
    135.0, 150.0, 165.0, 180.0, 195.0, 210.0, 230.0, 250.0, 275.0, 300.0, 330.0, 360.0, 385.0,
    410.0, 440.0, 470.0, 500.0, 550.0, 600.0, 630.0, 660.0, 680.0, 700.0,
];

/// IASP91 Vp, Vs (km/s) at depth `z` km, down to the core–mantle boundary.
fn iasp91(z: f64) -> (f64, f64) {
    let x = (R - z) / R;
    if z < 20.0 {
        (5.80, 3.36)
    } else if z < 35.0 {
        (6.50, 3.75)
    } else if z < 120.0 {
        (8.78541 - 0.74953 * x, 6.706231 - 2.248585 * x)
    } else if z < 210.0 {
        (25.41389 - 17.69722 * x, 5.75020 - 1.27420 * x)
    } else if z < 410.0 {
        (30.78765 - 23.25415 * x, 15.24213 - 11.08552 * x)
    } else if z < 660.0 {
        (29.38896 - 21.40656 * x, 17.70732 - 13.50652 * x)
    } else if z < 760.0 {
        (25.96984 - 16.93412 * x, 20.76890 - 16.53147 * x)
    } else if z < 2740.0 {
        (
            25.1486 - 41.1538 * x + 51.9932 * x * x - 26.6083 * x * x * x,
            12.9303 - 21.2590 * x + 27.8988 * x * x - 14.1080 * x * x * x,
        )
    } else {
        (14.49470 - 1.47089 * x, 8.16616 - 1.58206 * x)
    }
}

/// One shell: outer radius, inner radius, velocity.
type Shell = (f64, f64, f64);

/// First arrivals from one source depth, for one wave type.
struct Tracer {
    shells: Vec<Shell>,
    /// Index of the first shell below the source.
    src: usize,
    /// (distance rad, time s) along slowness, per branch.
    branches: Vec<Vec<(f64, f64)>>,
    /// The deepest-turning ray of the down-going branch: distance rad, time
    /// s, slowness s/rad (where diffraction along the core starts).
    graze: Option<(f64, f64, f64)>,
}

impl Tracer {
    /// IASP91 shells of `dz` km for a source at `zs` km.
    fn iasp91(zs: f64, s_wave: bool, dz: f64) -> Self {
        Self::new(zs, dz, |z| {
            let (vp, vs) = iasp91(z);
            if s_wave { vs } else { vp }
        })
    }

    fn new(zs: f64, dz: f64, velocity: impl Fn(f64) -> f64) -> Self {
        let mut bounds: Vec<f64> = (0..=(CMB / dz).round() as usize)
            .map(|i| (i as f64 * dz).min(CMB))
            .collect();
        bounds.push(zs);
        bounds.sort_by(f64::total_cmp);
        bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let mut shells = Vec::new();
        let mut src = 0;
        for w in bounds.windows(2) {
            if (w[0] - zs).abs() < 1e-9 {
                src = shells.len();
            }
            shells.push((R - w[0], R - w[1], velocity(0.5 * (w[0] + w[1]))));
        }
        let mut t = Self {
            shells,
            src,
            branches: Vec::new(),
            graze: None,
        };
        let pmax = (R - zs) / t.shells[src].2;
        let n = 30_000;
        let mut down = Vec::new();
        let mut up = Vec::new();
        for k in 0..=n {
            let p = pmax * k as f64 / n as f64;
            let (da, ta) = t.sum(0, src, p);
            if let Some((db, tb)) = t.below(p) {
                let d = da + 2.0 * db;
                let tt = ta + 2.0 * tb;
                down.push((d, tt));
                if d.is_finite() && t.graze.is_none_or(|g| p < g.2) {
                    t.graze = Some((d, tt, p));
                }
            }
            if src > 0 {
                up.push((da, ta));
            }
        }
        t.branches = vec![down, up];
        t
    }

    /// Distance and time across shells `i0..i1` for slowness `p` (NaN when
    /// the ray turns above them).
    fn sum(&self, i0: usize, i1: usize, p: f64) -> (f64, f64) {
        let (mut d, mut t) = (0.0, 0.0);
        for &(r1, r2, v) in &self.shells[i0..i1] {
            let b = p * v;
            if b >= r1 {
                return (f64::NAN, f64::NAN);
            }
            let r2e = r2.max(b);
            d += (b / r1).acos() - (b / r2e).acos();
            t += ((r1 * r1 - b * b).sqrt() - (r2e * r2e - b * b).max(0.0).sqrt()) / v;
        }
        (d, t)
    }

    /// Distance and time from the source down to the turning point, `None`
    /// when the ray reaches the core.
    fn below(&self, p: f64) -> Option<(f64, f64)> {
        let (mut d, mut t) = (0.0, 0.0);
        for &(r1, r2, v) in &self.shells[self.src..] {
            let b = p * v;
            if b >= r1 {
                return Some((d, t));
            }
            let r2e = r2.max(b);
            d += (b / r1).acos() - (b / r2e).acos();
            t += ((r1 * r1 - b * b).sqrt() - (r2e * r2e - b * b).max(0.0).sqrt()) / v;
            if b > r2 {
                return Some((d, t));
            }
        }
        None
    }

    /// The first arrival at `delta_deg`, s.
    fn first_arrival(&self, delta_deg: f64) -> f64 {
        let target = delta_deg.to_radians();
        let mut best = f64::INFINITY;
        for br in &self.branches {
            for w in br.windows(2) {
                let ((d0, t0), (d1, t1)) = (w[0], w[1]);
                if !(d0.is_finite() && d1.is_finite()) {
                    continue;
                }
                if (d0 - target) * (d1 - target) <= 0.0 && (d1 - d0).abs() > 0.0 {
                    let f = (target - d0) / (d1 - d0);
                    best = best.min(t0 + f * (t1 - t0));
                }
            }
        }
        if let Some((dg, tg, pg)) = self.graze
            && target > dg
        {
            best = best.min(tg + pg * (target - dg));
        }
        best
    }
}

/// The table's row for one depth and wave type.
fn row(z: f64, s_wave: bool) -> Vec<f64> {
    let tr = Tracer::iasp91(z, s_wave, 0.5);
    let n = (DELTA_MAX / DELTA_STEP).round() as usize;
    (0..=n)
        .map(|i| tr.first_arrival(i as f64 * DELTA_STEP))
        .collect()
}

fn check() {
    // A homogeneous sphere: every ray is a straight chord.
    let v = 8.0;
    let tr = Tracer::new(0.0, 0.5, |_| v);
    let mut worst: f64 = 0.0;
    for deg in [1.0, 10.0, 30.0, 60.0, 90.0] {
        let chord = 2.0 * R * (f64::to_radians(deg) / 2.0).sin() / v;
        worst = worst.max((tr.first_arrival(deg) - chord).abs());
    }
    eprintln!("homogeneous sphere: max |t − chord/v| = {worst:.4} s");
    // Shell thickness: 0.5 km against 0.25 km.
    let mut worst: f64 = 0.0;
    for &(z, s) in &[(0.0, false), (0.0, true), (100.0, false), (600.0, true)] {
        let a = Tracer::iasp91(z, s, 0.5);
        let b = Tracer::iasp91(z, s, 0.25);
        for deg in [5.0, 30.0, 60.0, 95.0] {
            worst = worst.max((a.first_arrival(deg) - b.first_arrival(deg)).abs());
        }
    }
    eprintln!("0.5 km vs 0.25 km shells: max difference {worst:.4} s");
    for &(z, s, deg) in &[
        (0.0, false, 30.0),
        (0.0, true, 30.0),
        (0.0, false, 60.0),
        (0.0, false, 90.0),
        (35.0, false, 0.0),
    ] {
        let t = Tracer::iasp91(z, s, 0.5).first_arrival(deg);
        eprintln!(
            "{} depth {z} km, {deg}°: {t:.2} s",
            if s { "S" } else { "P" }
        );
    }
    // Interpolation error at the midpoints between nodes.
    for s_wave in [false, true] {
        let nodes: Vec<Tracer> = DEPTHS
            .iter()
            .map(|&z| Tracer::iasp91(z, s_wave, 0.5))
            .collect();
        let n = (DELTA_MAX / DELTA_STEP).round() as usize;
        let rows: Vec<Vec<f64>> = nodes
            .iter()
            .map(|tr| {
                (0..=n)
                    .map(|i| tr.first_arrival(i as f64 * DELTA_STEP))
                    .collect()
            })
            .collect();
        let (mut near, mut far) = (0.0f64, 0.0f64);
        for (k, w) in DEPTHS.windows(2).enumerate() {
            let mid = Tracer::iasp91(0.5 * (w[0] + w[1]), s_wave, 0.5);
            for i in 0..n {
                for (dd, fz) in [(0.0, 0.5), (0.5, 0.0), (0.5, 0.5)] {
                    let deg = (i as f64 + dd) * DELTA_STEP;
                    let tz = |r: &Vec<f64>| r[i] + dd * (r[i + 1] - r[i]);
                    let interp = tz(&rows[k]) + fz * (tz(&rows[k + 1]) - tz(&rows[k]));
                    let truth = if fz == 0.0 {
                        nodes[k].first_arrival(deg)
                    } else {
                        mid.first_arrival(deg)
                    };
                    let err = (interp - truth).abs();
                    if deg < 5.0 {
                        near = near.max(err);
                    } else {
                        far = far.max(err);
                    }
                }
            }
        }
        eprintln!(
            "{} interpolation: max error {near:.2} s below 5°, {far:.2} s from 5° to {DELTA_MAX}°",
            if s_wave { "S" } else { "P" }
        );
    }
}

fn main() {
    if std::env::args().any(|a| a == "--check") {
        check();
        return;
    }
    let n = (DELTA_MAX / DELTA_STEP).round() as usize + 1;
    println!("# IASP91 first-arrival travel times (s) for a surface receiver.");
    println!("# Written by crates/qn-velocity/examples/iasp91_table.rs (see");
    println!("# assets/velocity/README.md): exact rays through 0.5 km shells, no core");
    println!("# phases, Pdiff/Sdiff beyond the core-grazing ray. One row per phase and");
    println!("# depth: `P|S <depth km>` then the times at 0, 0.5, ... 100 degrees.");
    println!("name IASP91");
    println!("delta_step_deg {DELTA_STEP}");
    println!("delta_count {n}");
    let depths: Vec<String> = DEPTHS.iter().map(|d| format!("{d}")).collect();
    println!("depths_km {}", depths.join(" "));
    for (phase, s_wave) in [("P", false), ("S", true)] {
        for &z in DEPTHS {
            let times: Vec<String> = row(z, s_wave).iter().map(|t| format!("{t:.1}")).collect();
            println!("{phase} {z} {}", times.join(" "));
        }
    }
}
