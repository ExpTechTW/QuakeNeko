//! Writes the global first-arrival tables [`qn_velocity::GlobalTravelTimes`]
//! reads: P and S travel times for a surface receiver through a 1-D Earth
//! model, IASP91 (the default) or AK135, gzip-compressed
//! ([`qn_velocity::gz::compress`]: no time stamp or file name, so the same
//! table compresses to the same bytes) into the travel-time catalogue's
//! file for that model (`assets/traveltime/global/iasp91.tt.gz`,
//! `ak135.tt.gz`), or into `--out <path>`.
//!
//! ```text
//! cargo run --release -p qn-velocity --example iasp91_table
//! cargo run --release -p qn-velocity --example iasp91_table -- ak135
//! cargo run --release -p qn-velocity --example iasp91_table -- [ak135] --check
//! ```
//!
//! (The example keeps the name of the first table it wrote, which its
//! header names.) Its test (`cargo test -p qn-velocity --example
//! iasp91_table`, part of `cargo test --workspace`) regenerates both tables
//! and compares them with the committed files, byte for byte.
//!
//! A model is its velocities above the core as a function of depth:
//! IASP91 (Kennett & Engdahl 1991) from its published polynomials, AK135
//! (Kennett, Engdahl & Buland 1995) from its velocity–depth nodes, linear
//! in depth between them ([`AK135_NODES`]); any other model given as nodes
//! traces the same way ([`Model`]). Rays are traced exactly through the
//! model cut into 0.5 km spherical shells of constant velocity (the
//! shell's mid-depth value): a ray of slowness `p` (s/rad) has impact
//! parameter `b = p·v` in a shell, and crossing it from radius `r1` down to
//! `r2` covers `acos(b/r1) − acos(b/r2)` rad in `(√(r1²−b²) − √(r2²−b²))/v`
//! s. Both the up-going and the down-going branch from the source are
//! traced for 30 000 slownesses and the first arrival at a distance is the
//! earliest crossing of any branch (triplications included). Beyond the ray
//! that grazes the core–mantle boundary the time continues along that ray's
//! slowness (Pdiff, Sdiff). No core phases (PKP, SKS).
//!
//! `--check` prints, instead of the table, the tracer's error on a
//! homogeneous sphere (straight chords) and the table's linear
//! interpolation error at the midpoints between its nodes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use qn_velocity::{Catalog, gz};
use rayon::prelude::*;

/// Earth radius, km (both models').
const R: f64 = 6371.0;
/// Distance step of the table, degrees.
const DELTA_STEP: f64 = 0.5;
/// Largest distance of the table, degrees.
const DELTA_MAX: f64 = 100.0;
/// The depths of the table, km: every 5 km through the crust, then denser
/// around IASP91's first-order changes (20, 35, 120, 210, 410, 660 km).
/// AK135's tables use the same grid.
const DEPTHS: &[f64] = &[
    0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 120.0,
    135.0, 150.0, 165.0, 180.0, 195.0, 210.0, 230.0, 250.0, 275.0, 300.0, 330.0, 360.0, 385.0,
    410.0, 440.0, 470.0, 500.0, 550.0, 600.0, 630.0, 660.0, 680.0, 700.0,
];

/// A 1-D Earth model above the core.
struct Model {
    /// The model's id in the travel-time catalogue.
    id: &'static str,
    /// The table's `name`.
    name: &'static str,
    /// The depth of the core–mantle boundary, km.
    cmb_km: f64,
    /// Vp, Vs (km/s) at a depth (km) above the core–mantle boundary.
    velocity: fn(f64) -> (f64, f64),
}

/// IASP91 (Kennett & Engdahl 1991).
const IASP91: Model = Model {
    id: "iasp91",
    name: "IASP91",
    cmb_km: 2889.0,
    velocity: iasp91,
};

/// AK135 (Kennett, Engdahl & Buland 1995).
const AK135: Model = Model {
    id: "ak135",
    name: "AK135",
    cmb_km: 2891.5,
    velocity: ak135,
};

/// The upper-crust velocities [`qn_velocity::GlobalTravelTimes`] assumes
/// when a table does not give its own (`surface_velocity_kms`): IASP91's.
const DEFAULT_SURFACE: (f64, f64) = (5.8, 3.36);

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

/// AK135 (Kennett, Engdahl & Buland 1995, Geophys. J. Int. 122, 108–124)
/// above the core: depth km, Vp, Vs km/s, linear in depth between nodes; a
/// depth given twice is a discontinuity (the second line below it). The
/// values are those of `obspy/taup/data/ak135.tvel` in ObsPy 1.5.2 (TauP's
/// AK135, the published model), down to the core–mantle boundary at
/// 2891.5 km; the densities are left out.
const AK135_NODES: &[(f64, f64, f64)] = &[
    (0.000, 5.8000, 3.4600),
    (20.000, 5.8000, 3.4600),
    (20.000, 6.5000, 3.8500),
    (35.000, 6.5000, 3.8500),
    (35.000, 8.0400, 4.4800),
    (77.500, 8.0450, 4.4900),
    (120.000, 8.0500, 4.5000),
    (165.000, 8.1750, 4.5090),
    (210.000, 8.3000, 4.5180),
    (210.000, 8.3000, 4.5230),
    (260.000, 8.4825, 4.6090),
    (310.000, 8.6650, 4.6960),
    (360.000, 8.8475, 4.7830),
    (410.000, 9.0300, 4.8700),
    (410.000, 9.3600, 5.0800),
    (460.000, 9.5280, 5.1860),
    (510.000, 9.6960, 5.2920),
    (560.000, 9.8640, 5.3980),
    (610.000, 10.0320, 5.5040),
    (660.000, 10.2000, 5.6100),
    (660.000, 10.7900, 5.9600),
    (710.000, 10.9229, 6.0897),
    (760.000, 11.0558, 6.2095),
    (809.500, 11.1353, 6.2426),
    (859.000, 11.2221, 6.2798),
    (908.500, 11.3068, 6.3160),
    (958.000, 11.3896, 6.3512),
    (1007.500, 11.4705, 6.3854),
    (1057.000, 11.5495, 6.4187),
    (1106.500, 11.6269, 6.4510),
    (1156.000, 11.7026, 6.4828),
    (1205.500, 11.7766, 6.5138),
    (1255.000, 11.8491, 6.5439),
    (1304.500, 11.9200, 6.5727),
    (1354.000, 11.9895, 6.6008),
    (1403.500, 12.0577, 6.6285),
    (1453.000, 12.1245, 6.6555),
    (1502.500, 12.1912, 6.6815),
    (1552.000, 12.2550, 6.7073),
    (1601.500, 12.3185, 6.7326),
    (1651.000, 12.3819, 6.7573),
    (1700.500, 12.4426, 6.7815),
    (1750.000, 12.5031, 6.8052),
    (1799.500, 12.5631, 6.8286),
    (1849.000, 12.6221, 6.8515),
    (1898.500, 12.6804, 6.8742),
    (1948.000, 12.7382, 6.8972),
    (1997.500, 12.7956, 6.9194),
    (2047.000, 12.8526, 6.9418),
    (2096.500, 12.9096, 6.9627),
    (2146.000, 12.9668, 6.9855),
    (2195.500, 13.0222, 7.0063),
    (2245.000, 13.0783, 7.0281),
    (2294.500, 13.1336, 7.0500),
    (2344.000, 13.1894, 7.0720),
    (2393.500, 13.2465, 7.0931),
    (2443.000, 13.3018, 7.1144),
    (2492.500, 13.3585, 7.1369),
    (2542.000, 13.4156, 7.1586),
    (2591.500, 13.4741, 7.1807),
    (2640.000, 13.5312, 7.2031),
    (2690.000, 13.5900, 7.2258),
    (2740.000, 13.6494, 7.2490),
    (2740.000, 13.6494, 7.2490),
    (2789.670, 13.6530, 7.2597),
    (2839.330, 13.6566, 7.2704),
    (2891.500, 13.6602, 7.2811),
];

/// AK135 Vp, Vs (km/s) at depth `z` km ([`AK135_NODES`]).
fn ak135(z: f64) -> (f64, f64) {
    nodes_velocity(AK135_NODES, z)
}

/// Vp, Vs at depth `z` from velocity–depth `nodes` (depth increasing, a
/// repeated depth a discontinuity): linear between the two nodes around
/// `z`, the deeper side at a discontinuity, the last node's below the last.
fn nodes_velocity(nodes: &[(f64, f64, f64)], z: f64) -> (f64, f64) {
    for w in nodes.windows(2) {
        let ((z0, p0, s0), (z1, p1, s1)) = (w[0], w[1]);
        if z >= z0 && z < z1 {
            let f = (z - z0) / (z1 - z0);
            return (p0 + f * (p1 - p0), s0 + f * (s1 - s0));
        }
    }
    let (_, p, s) = nodes[nodes.len() - 1];
    (p, s)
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
    /// `model`'s shells of `dz` km for a source at `zs` km.
    fn model(model: &Model, zs: f64, s_wave: bool, dz: f64) -> Self {
        Self::new(zs, dz, model.cmb_km, |z| {
            let (vp, vs) = (model.velocity)(z);
            if s_wave { vs } else { vp }
        })
    }

    fn new(zs: f64, dz: f64, cmb: f64, velocity: impl Fn(f64) -> f64) -> Self {
        let mut bounds: Vec<f64> = (0..=(cmb / dz).round() as usize)
            .map(|i| (i as f64 * dz).min(cmb))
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
fn row(model: &Model, z: f64, s_wave: bool) -> Vec<f64> {
    let tr = Tracer::model(model, z, s_wave, 0.5);
    let n = (DELTA_MAX / DELTA_STEP).round() as usize;
    (0..=n)
        .map(|i| tr.first_arrival(i as f64 * DELTA_STEP))
        .collect()
}

fn check(model: &Model) {
    // A homogeneous sphere: every ray is a straight chord.
    let v = 8.0;
    let tr = Tracer::new(0.0, 0.5, model.cmb_km, |_| v);
    let mut worst: f64 = 0.0;
    for deg in [1.0, 10.0, 30.0, 60.0, 90.0] {
        let chord = 2.0 * R * (f64::to_radians(deg) / 2.0).sin() / v;
        worst = worst.max((tr.first_arrival(deg) - chord).abs());
    }
    eprintln!("homogeneous sphere: max |t − chord/v| = {worst:.4} s");
    // Shell thickness: 0.5 km against 0.25 km.
    let mut worst: f64 = 0.0;
    for &(z, s) in &[(0.0, false), (0.0, true), (100.0, false), (600.0, true)] {
        let a = Tracer::model(model, z, s, 0.5);
        let b = Tracer::model(model, z, s, 0.25);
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
        let t = Tracer::model(model, z, s, 0.5).first_arrival(deg);
        eprintln!(
            "{} depth {z} km, {deg}°: {t:.2} s",
            if s { "S" } else { "P" }
        );
    }
    // Interpolation error at the midpoints between nodes.
    for s_wave in [false, true] {
        let nodes: Vec<Tracer> = DEPTHS
            .par_iter()
            .map(|&z| Tracer::model(model, z, s_wave, 0.5))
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
            let mid = Tracer::model(model, 0.5 * (w[0] + w[1]), s_wave, 0.5);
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

/// The table file's text for `model`.
fn table_text(model: &Model) -> String {
    let mut out = String::new();
    let mut line = |text: String| {
        out.push_str(&text);
        out.push('\n');
    };
    let name = model.name;
    let n = (DELTA_MAX / DELTA_STEP).round() as usize + 1;
    line(format!(
        "# {name} first-arrival travel times (s) for a surface receiver."
    ));
    line("# Written by crates/qn-velocity/examples/iasp91_table.rs (see".into());
    line("# assets/traveltime/README.md): exact rays through 0.5 km shells, no core".into());
    line("# phases, Pdiff/Sdiff beyond the core-grazing ray. One row per phase and".into());
    line("# depth: `P|S <depth km>` then the times at 0, 0.5, ... 100 degrees.".into());
    line(format!("name {name}"));
    let surface = (model.velocity)(0.0);
    if surface != DEFAULT_SURFACE {
        line(format!("surface_velocity_kms {} {}", surface.0, surface.1));
    }
    line(format!("delta_step_deg {DELTA_STEP}"));
    line(format!("delta_count {n}"));
    let depths: Vec<String> = DEPTHS.iter().map(|d| format!("{d}")).collect();
    line(format!("depths_km {}", depths.join(" ")));
    for (phase, s_wave) in [("P", false), ("S", true)] {
        let rows: Vec<Vec<f64>> = DEPTHS.par_iter().map(|&z| row(model, z, s_wave)).collect();
        for (&z, row) in DEPTHS.iter().zip(rows) {
            let mut text = format!("{phase} {z}");
            for t in row {
                let _ = write!(text, " {t:.1}");
            }
            line(text);
        }
    }
    out
}

/// The catalogue's file for `model` in the source tree.
fn catalogue_path(model: &Model) -> PathBuf {
    let entry = Catalog::bundled()
        .get(model.id)
        .expect("the model is in the travel-time catalogue");
    entry.path(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut model = &IASP91;
    let mut check_only = false;
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "iasp91" => model = &IASP91,
            "ak135" => model = &AK135,
            "--check" => check_only = true,
            "--out" => match it.next() {
                Some(p) => out = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--out needs a path");
                    std::process::exit(2);
                }
            },
            other => {
                eprintln!(
                    "unknown argument {other:?}: expected iasp91, ak135, --check or --out <path>"
                );
                std::process::exit(2);
            }
        }
    }
    if check_only {
        eprintln!("{}", model.name);
        check(model);
        return;
    }
    let path = out.unwrap_or_else(|| catalogue_path(model));
    let bytes = gz::compress(table_text(model).as_bytes());
    if let Err(e) = std::fs::write(&path, bytes) {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    }
    eprintln!("wrote {}", path.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regenerating_gives_the_committed_tables() {
        for model in [&IASP91, &AK135] {
            let path = catalogue_path(model);
            let committed = std::fs::read(&path).expect("the committed table");
            let text = table_text(model);
            assert_eq!(
                gz::decompress(&committed).expect("gzip"),
                text.as_bytes(),
                "{}: the committed table is not what the generator writes",
                path.display()
            );
            assert!(
                gz::compress(text.as_bytes()) == committed,
                "{}: the same table, compressed differently",
                path.display()
            );
        }
    }
}
