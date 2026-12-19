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
//!
//! # Regional tables
//!
//! ```text
//! cargo run --release -p qn-velocity --example iasp91_table -- neic_wus [--check]
//! cargo run --release -p qn-velocity --example iasp91_table -- regional [--check]
//! cargo run --release -p qn-velocity --example iasp91_table -- jma2001
//! ```
//!
//! A catalogue id of a table in QuakeNeko's format with a velocity
//! `profile` (the NEIC models) writes that table from the profile
//! (`regional`: every such table): first P and S for a surface receiver to
//! 2000 km from sources 0-700 km deep, on JMA's grid of depths and a finer
//! one of distances ([`regional_distances`], [`regional_depths`]). The
//! profile is linear between its nodes and cut into spherical shells of
//! 0.5 km (0.1 km above 10 km) and at its discontinuities, down to 1000 km
//! or the liquid core; [`RegionalTracer`] samples every shell's turning
//! rays and continues the rays that bound a shadow (a mantle whose S
//! slowness grows with depth under the Moho: Sn as a head wave). `--check`
//! prints the shell-thickness and interpolation errors instead. A JMA id
//! (an official table, nothing to write) prints how tables traced through
//! its velocity structure — spherical or flat, linear between the nodes or
//! in steps — compare with JMA's (they tell how JMA built it). The tests
//! regenerate the regional tables' header and some rows byte for byte, and
//! check the tracer against JMA2001's official table and AK135.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use qn_velocity::{Catalog, Format, Kind, ModelEntry, VelocityProfile, gz};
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

// ---------------------------------------------------------------------------
// Regional tables: from a catalogue entry's velocity profile.

/// The regional tables' distances, km: every 2 km to 50 km, 5 km to
/// 500 km (JMA's grid has 5 km to 200 km; the finer step to 500 km halves
/// the interpolation error where Pn overtakes Pg), then 10 km to 2000 km
/// (266 values).
fn regional_distances() -> Vec<f64> {
    let mut v: Vec<f64> = (0..=25).map(|i| 2.0 * i as f64).collect();
    v.extend((11..=100).map(|i| 5.0 * i as f64));
    v.extend((51..=200).map(|i| 10.0 * i as f64));
    v
}

/// The regional tables' source depths, km: JMA's grid — every 2 km to
/// 50 km, 5 km to 200 km, then 10 km to 700 km (106 values).
fn regional_depths() -> Vec<f64> {
    let mut v: Vec<f64> = (0..=25).map(|i| 2.0 * i as f64).collect();
    v.extend((11..=40).map(|i| 5.0 * i as f64));
    v.extend((21..=70).map(|i| 10.0 * i as f64));
    v
}

/// How deep the regional tracer's model goes, km: every first arrival to
/// 2000 km from a source above 700 km turns far above it.
const REGIONAL_CUT_KM: f64 = 1000.0;
/// Down to this depth (km) the regional tracer's shells are a fifth as
/// thick.
const FINE_KM: f64 = 10.0;
/// Down-going rays per shell, spread evenly over the slownesses that turn
/// in it.
const RAYS_PER_SHELL: usize = 3;
/// Up-going rays, spread evenly in take-off angle (slowness `p_up·sin θ`,
/// θ from vertical to horizontal), so the near-horizontal rays that reach
/// far are dense.
const UP_RAYS: usize = 4_000;

/// First arrivals from one source depth, for one wave type, through
/// spherical shells of constant velocity down to a cut: the regional
/// tables' tracer. Unlike [`Tracer`] it samples the slownesses shell by
/// shell (every shell's turning rays get [`RAYS_PER_SHELL`]), so the
/// near-source distances are resolved, and it joins two neighbouring rays
/// only when they turn in the same or adjacent shells, so a low-velocity
/// zone leaves its shadow instead of a false arrival across it. The ray
/// that bounds a shadow (the last up-going ray, the last down-going ray
/// before a low-velocity zone) is continued along the surface at its
/// slowness, as [`Tracer`] continues the core-grazing ray (a diffracted
/// wave: Sn under a mantle lid whose S velocity decreases downwards).
struct RegionalTracer {
    /// Up-going rays: (distance rad, time s), slowness increasing.
    up: Vec<(f64, f64)>,
    /// Down-going rays: (distance rad, time s, the shell it turns in),
    /// slowness decreasing.
    down: Vec<(f64, f64, usize)>,
    /// Rays bounding a shadow: (distance rad, time s, slowness s/rad),
    /// continued beyond their distance.
    edges: Vec<(f64, f64, f64)>,
    /// The planet's radius, km.
    radius: f64,
}

impl RegionalTracer {
    /// A source `zs` km deep in a sphere of `radius` km whose velocity at a
    /// depth is `velocity(z)`, cut into shells of `dz` km and at `breaks`
    /// (the model's discontinuities), down to `cut` km.
    fn new(
        radius: f64,
        zs: f64,
        dz: f64,
        cut: f64,
        breaks: &[f64],
        velocity: impl Fn(f64) -> f64,
    ) -> Self {
        let mut bounds: Vec<f64> = (0..=(cut / dz).round() as usize)
            .map(|i| (i as f64 * dz).min(cut))
            .collect();
        // Finer near the surface, where the shallowest rays run.
        let n_fine = (5.0 * FINE_KM / dz).round() as usize;
        bounds.extend((1..n_fine).map(|i| i as f64 * dz / 5.0));
        bounds.extend(breaks.iter().copied().filter(|&b| b > 0.0 && b < cut));
        bounds.push(zs);
        bounds.sort_by(f64::total_cmp);
        bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let mut shells: Vec<Shell> = Vec::with_capacity(bounds.len());
        let mut src = 0;
        for w in bounds.windows(2) {
            if (w[0] - zs).abs() < 1e-9 {
                src = shells.len();
            }
            shells.push((radius - w[0], radius - w[1], velocity(0.5 * (w[0] + w[1]))));
        }
        let geometry = Shells {
            shells: &shells,
            src,
        };
        // The largest slowness that still reaches the surface from the
        // source, and the largest that leaves it downwards too.
        let p_up = shells[..src]
            .iter()
            .map(|&(_, r2, v)| r2 / v)
            .fold(f64::INFINITY, f64::min);
        let p0 = p_up.min(shells[src].0 / shells[src].2);
        let mut up = Vec::new();
        let mut edges = Vec::new();
        if src > 0 {
            for k in 0..=UP_RAYS {
                let theta = std::f64::consts::FRAC_PI_2 * k as f64 / UP_RAYS as f64;
                up.push(geometry.sum(0, src, p_up * theta.sin()));
            }
            let (d, t) = up[UP_RAYS];
            edges.push((d, t, p_up));
        }
        let mut down: Vec<(f64, f64, usize)> = Vec::new();
        let mut slowness = Vec::new();
        // Rays ending in shell j have slownesses in [r2/v, m), m the
        // smallest r2/v above it (and p0): shell by shell, the intervals
        // tile the slownesses downwards. Those above c = r1/v reflect off
        // the shell's top (a wide-angle reflection, never first); those
        // from c down to r2/v turn inside it, the diving waves, which get
        // the rays.
        let mut m = p0;
        let mut ps = Vec::with_capacity(RAYS_PER_SHELL + 2);
        for (j, &(r1, r2, v)) in shells.iter().enumerate().skip(src) {
            let a = r2 / v;
            if a >= m {
                continue;
            }
            let c = (r1 / v).min(m);
            ps.clear();
            if j == src {
                ps.push(m);
            }
            if c < m {
                ps.push(c);
            }
            ps.extend((1..=RAYS_PER_SHELL).map(|k| c - (c - a) * k as f64 / RAYS_PER_SHELL as f64));
            for &p in &ps {
                let (da, ta) = geometry.sum(0, src, p);
                // The ray that leaves the source horizontally turns there
                // (summing it would leave a rounding-sized step).
                let turns_at_source = j == src && p >= r1 / v;
                let below = if turns_at_source {
                    Some((0.0, 0.0, j))
                } else {
                    geometry.below(p)
                };
                if let Some((db, tb, turn)) = below {
                    down.push((da + 2.0 * db, ta + 2.0 * tb, turn));
                    slowness.push(p);
                }
            }
            m = a;
        }
        for (k, w) in down.windows(2).enumerate() {
            if w[0].2.abs_diff(w[1].2) > 1 {
                edges.push((w[0].0, w[0].1, slowness[k]));
            }
        }
        if let (Some(&(d, t, _)), Some(&p)) = (down.last(), slowness.last()) {
            edges.push((d, t, p));
        }
        Self {
            up,
            down,
            edges,
            radius,
        }
    }

    /// The first arrival `x` km away along the surface, s (infinite when no
    /// ray reaches it).
    fn first_arrival(&self, x: f64) -> f64 {
        let target = x / self.radius;
        let mut best = f64::INFINITY;
        let mut cross = |(d0, t0): (f64, f64), (d1, t1): (f64, f64)| {
            if (d0 - target) * (d1 - target) <= 0.0 && (d1 - d0).abs() > 0.0 {
                let f = (target - d0) / (d1 - d0);
                best = best.min(t0 + f * (t1 - t0));
            }
        };
        for w in self.up.windows(2) {
            cross(w[0], w[1]);
        }
        for w in self.down.windows(2) {
            if w[0].2.abs_diff(w[1].2) <= 1 {
                cross((w[0].0, w[0].1), (w[1].0, w[1].1));
            }
        }
        for &(d, t, p) in &self.edges {
            if target >= d {
                best = best.min(t + p * (target - d));
            }
        }
        best
    }
}

/// Shells and the source's place in them, for summing ray paths.
struct Shells<'a> {
    shells: &'a [Shell],
    /// Index of the first shell below the source.
    src: usize,
}

impl Shells<'_> {
    /// Distance (rad) and time (s) across shells `i0..i1` for slowness `p`
    /// (NaN when the ray turns above them).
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

    /// Distance and time from the source down to the turning point, and the
    /// shell the ray turns in; `None` when it passes the last shell.
    fn below(&self, p: f64) -> Option<(f64, f64, usize)> {
        let (mut d, mut t) = (0.0, 0.0);
        for (j, &(r1, r2, v)) in self.shells.iter().enumerate().skip(self.src) {
            let b = p * v;
            if b >= r1 {
                return Some((d, t, j));
            }
            let r2e = r2.max(b);
            d += (b / r1).acos() - (b / r2e).acos();
            t += ((r1 * r1 - b * b).sqrt() - (r2e * r2e - b * b).max(0.0).sqrt()) / v;
            if b > r2 {
                return Some((d, t, j));
            }
        }
        None
    }
}

/// A catalogue model whose table is computed from its velocity profile.
struct Regional {
    entry: &'static ModelEntry,
    profile: VelocityProfile,
}

impl Regional {
    /// The catalogue's model `id`, with its profile.
    fn get(id: &str) -> Result<Self, String> {
        let entry = Catalog::bundled()
            .get(id)
            .ok_or_else(|| format!("no model {id:?} in the travel-time catalogue"))?;
        let profile = entry
            .load_profile(&catalogue_dir())
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{id} has no velocity profile"))?;
        Ok(Self { entry, profile })
    }

    /// Every catalogue model whose table this example writes: a table in
    /// QuakeNeko's format with a profile.
    fn all() -> Vec<Self> {
        Catalog::bundled()
            .models()
            .iter()
            .filter(|m| {
                m.kind == Kind::Table && m.format() == Some(Format::Qn) && m.profile.is_some()
            })
            .map(|m| Self::get(&m.id).expect("a bundled profile"))
            .collect()
    }

    /// The tracer for a source `zs` km deep, P or S, shells of `dz` km.
    fn tracer(&self, zs: f64, s_wave: bool, dz: f64) -> RegionalTracer {
        trace_profile(&self.profile, R, zs, s_wave, dz, false)
    }
}

/// A [`RegionalTracer`] through `profile` in a sphere of `radius` km (a
/// very large one is a flat Earth), its discontinuities kept as shell
/// boundaries; with `steps`, each node's velocity holds down to the next
/// node instead of changing linearly.
fn trace_profile(
    profile: &VelocityProfile,
    radius: f64,
    zs: f64,
    s_wave: bool,
    dz: f64,
    steps: bool,
) -> RegionalTracer {
    let pick = |(vp, vs): (f64, f64)| if s_wave { vs } else { vp };
    let nodes = profile.nodes();
    let at = |z: f64| -> f64 {
        if steps {
            let i = nodes.partition_point(|n| n.0 <= z).max(1) - 1;
            pick((nodes[i].1, nodes[i].2))
        } else {
            pick(profile.at(z).expect("depth ≥ 0"))
        }
    };
    let cut = REGIONAL_CUT_KM.min(profile.liquid_core_depth().unwrap_or(f64::INFINITY));
    RegionalTracer::new(radius, zs, dz, cut, &profile.discontinuities(), at)
}

/// One regional table's rows for a wave type: first arrivals at
/// `distances` (km) per depth of `depths`, with `trace` making each depth's
/// tracer.
fn regional_rows(
    distances: &[f64],
    depths: &[f64],
    trace: impl Fn(f64) -> RegionalTracer + Sync,
) -> Vec<Vec<f64>> {
    depths
        .par_iter()
        .map(|&z| {
            let tr = trace(z);
            distances.iter().map(|&x| tr.first_arrival(x)).collect()
        })
        .collect()
}

/// The table file's text for `model`.
fn regional_text(model: &Regional) -> String {
    let mut out = regional_header(model);
    let depths = regional_depths();
    for s_wave in [false, true] {
        let rows = regional_rows(&regional_distances(), &depths, |z| {
            model.tracer(z, s_wave, 0.5)
        });
        for (&z, row) in depths.iter().zip(&rows) {
            out.push_str(&regional_line(model, s_wave, z, row));
            out.push('\n');
        }
    }
    out
}

/// The table file's lines before its rows: comments, name, surface
/// velocities and the two axes.
fn regional_header(model: &Regional) -> String {
    let name = &model.entry.name;
    let profile = model.entry.profile.as_deref().unwrap_or_default();
    let (vp, vs) = model.profile.surface();
    let list = |v: &[f64]| {
        v.iter()
            .map(|d| format!("{d}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    [
        format!("# {name} first-arrival travel times (s) for a surface receiver."),
        "# Written by crates/qn-velocity/examples/iasp91_table.rs (see".into(),
        format!("# assets/traveltime/README.md) from the velocity profile {profile}:"),
        "# rays traced exactly through spherical shells (0.5 km, 0.1 km above".into(),
        "# 10 km) and the profile's discontinuities, linear between its nodes;".into(),
        "# first P and S to 2000 km from sources 0-700 km deep. One row per".into(),
        "# phase and depth: `P|S <depth km>` then the times at `distances_km`.".into(),
        format!("name {name}"),
        format!("surface_velocity_kms {vp} {vs}"),
        format!("distances_km {}", list(&regional_distances())),
        format!("depths_km {}", list(&regional_depths())),
    ]
    .iter()
    .fold(String::new(), |mut out, l| {
        out.push_str(l);
        out.push('\n');
        out
    })
}

/// One row of the table file: P or S from `z` km deep, the times at the
/// regional distances.
fn regional_line(model: &Regional, s_wave: bool, z: f64, row: &[f64]) -> String {
    let phase = if s_wave { "S" } else { "P" };
    let mut text = format!("{phase} {z}");
    for (t, x) in row.iter().zip(regional_distances()) {
        assert!(
            t.is_finite(),
            "{}: no {phase} at {x} km from {z} km",
            model.entry.name
        );
        let _ = write!(text, " {t:.3}");
    }
    text
}

/// Mean and largest |a − b| over two equally shaped row sets, and where
/// the largest is (row, column).
fn compare(a: &[Vec<f64>], b: &[Vec<f64>]) -> (f64, f64, (usize, usize)) {
    let (mut sum, mut n, mut max, mut at) = (0.0, 0usize, 0.0f64, (0, 0));
    for (k, (ra, rb)) in a.iter().zip(b).enumerate() {
        for (i, (x, y)) in ra.iter().zip(rb).enumerate() {
            let e = (x - y).abs();
            sum += e;
            n += 1;
            if e > max {
                max = e;
                at = (k, i);
            }
        }
    }
    (sum / n.max(1) as f64, max, at)
}

fn check_regional(model: &Regional) {
    let name = &model.entry.name;
    eprintln!("{name}: profile {}", model.profile.name());
    // Shell thickness: 0.5 km against 0.25 km.
    let distances = regional_distances();
    for s_wave in [false, true] {
        let depths = [0.0, 10.0, 30.0, 100.0, 400.0];
        let a = regional_rows(&distances, &depths, |z| model.tracer(z, s_wave, 0.5));
        let b = regional_rows(&distances, &depths, |z| model.tracer(z, s_wave, 0.25));
        let (mean, max, (k, i)) = compare(&a, &b);
        eprintln!(
            "{} 0.5 km vs 0.25 km shells: mean {mean:.4} s, max {max:.4} s at {} km, {} km",
            if s_wave { "S" } else { "P" },
            depths[k],
            distances[i]
        );
    }
    // Interpolation error at the midpoints between nodes: bilinear from
    // the nodes against the traced time, by distance band and source depth.
    let depths = regional_depths();
    let mut xs: Vec<f64> = distances
        .windows(2)
        .flat_map(|w| [w[0], 0.5 * (w[0] + w[1])])
        .collect();
    xs.push(distances[distances.len() - 1]);
    let mid_z: Vec<f64> = depths.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
    for s_wave in [false, true] {
        let n = regional_rows(&xs, &depths, |z| model.tracer(z, s_wave, 0.5));
        let m = regional_rows(&xs, &mid_z, |z| model.tracer(z, s_wave, 0.5));
        // [distance band][shallow source]: below 200 km, 200-1000 km,
        // beyond; sources above 50 km or deeper.
        let mut worst = [[0.0f64; 2]; 3];
        let mut at = [[(0.0, 0.0); 2]; 3];
        for k in 0..mid_z.len() {
            for (i, &x) in distances[..distances.len() - 1].iter().enumerate() {
                let (a, b) = (2 * i, 2 * i + 2);
                let errors = [
                    (n[k][a] + n[k][b]) / 2.0 - n[k][a + 1],
                    (n[k][a] + n[k + 1][a]) / 2.0 - m[k][a],
                    (n[k][a] + n[k][b] + n[k + 1][a] + n[k + 1][b]) / 4.0 - m[k][a + 1],
                ];
                let e = errors.iter().fold(0.0f64, |w, e| w.max(e.abs()));
                let band = match x {
                    x if x < 200.0 => 0,
                    x if x < 1000.0 => 1,
                    _ => 2,
                };
                let deep = usize::from(depths[k] >= 50.0);
                if e > worst[band][deep] {
                    worst[band][deep] = e;
                    at[band][deep] = (depths[k], x);
                }
            }
        }
        eprintln!(
            "{} interpolation, max error, sources above 50 km: {:.3} s below 200 km, {:.3} s 200-1000 km, {:.3} s beyond; deeper: {:.3} / {:.3} / {:.3} s",
            if s_wave { "S" } else { "P" },
            worst[0][0],
            worst[1][0],
            worst[2][0],
            worst[0][1],
            worst[1][1],
            worst[2][1],
        );
        eprintln!("  (cells at depth, distance: {at:?})");
    }
}

/// Compares the official table of the JMA-format model `entry` with
/// tables traced through its velocity structure: spherical and flat Earth,
/// the structure linear between its nodes or in steps.
fn check_jma(entry: &'static ModelEntry) {
    let dir = catalogue_dir();
    let official = entry.load_table(&dir).expect("the official table");
    let profile = entry
        .load_profile(&dir)
        .expect("the velocity structure")
        .expect("a JMA table has its structure");
    let distances: Vec<f64> = official
        .distances_deg()
        .iter()
        .map(|d| d * qn_core::geo::KM_PER_DEG)
        .map(|x| (x * 1e6).round() / 1e6)
        .collect();
    let depths = official.depths_km().to_vec();
    eprintln!(
        "{}: {} distances × {} depths against traces through {}",
        entry.name,
        distances.len(),
        depths.len(),
        profile.name()
    );
    for (label, radius, steps) in [
        ("spherical, linear", R, false),
        ("spherical, steps", R, true),
        ("flat, linear", 1.0e7, false),
    ] {
        for (phase, s_wave) in [(qn_core::Phase::P, false), (qn_core::Phase::S, true)] {
            let ours = regional_rows(&distances, &depths, |z| {
                trace_profile(&profile, radius, z, s_wave, 0.5, steps)
            });
            let theirs: Vec<Vec<f64>> = depths
                .iter()
                .map(|&z| {
                    official
                        .distances_deg()
                        .iter()
                        .map(|&d| official.time(phase, d, z).expect("a node"))
                        .collect()
                })
                .collect();
            let (mean, max, (k, i)) = compare(&ours, &theirs);
            // Signed mean by distance band.
            let band = |lo: f64, hi: f64| {
                let (mut s, mut n) = (0.0, 0);
                for (ro, rt) in ours.iter().zip(&theirs) {
                    for ((o, t), &x) in ro.iter().zip(rt).zip(&distances) {
                        if x >= lo && x < hi {
                            s += o - t;
                            n += 1;
                        }
                    }
                }
                s / n.max(1) as f64
            };
            eprintln!(
                "  {label:18} {phase:?}: mean |d| {mean:.4} s, max {max:.4} s at {} km, {} km; mean d by distance: <200 {:+.4}, 200-1000 {:+.4}, ≥1000 {:+.4} s",
                depths[k],
                distances[i],
                band(0.0, 200.0),
                band(200.0, 1000.0),
                band(1000.0, 1e9),
            );
        }
    }
}

/// The catalogue directory in the source tree.
fn catalogue_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
}

fn write_or_exit(path: &Path, text: &str) {
    if let Err(e) = std::fs::write(path, gz::compress(text.as_bytes())) {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1);
    }
    eprintln!("wrote {}", path.display());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut model = &IASP91;
    let mut regional: Option<String> = None;
    let mut every_regional = false;
    let mut check_only = false;
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "iasp91" => model = &IASP91,
            "ak135" => model = &AK135,
            "regional" => every_regional = true,
            "--check" => check_only = true,
            "--out" => match it.next() {
                Some(p) => out = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--out needs a path");
                    std::process::exit(2);
                }
            },
            other if !other.starts_with('-') && Catalog::bundled().get(other).is_some() => {
                regional = Some(other.to_owned());
            }
            other => {
                eprintln!(
                    "unknown argument {other:?}: expected iasp91, ak135, regional, a catalogue \
                     id, --check or --out <path>"
                );
                std::process::exit(2);
            }
        }
    }
    if every_regional {
        if out.is_some() {
            eprintln!("--out writes one table: give a catalogue id, not regional");
            std::process::exit(2);
        }
        for model in Regional::all() {
            if check_only {
                check_regional(&model);
            } else {
                write_or_exit(&model.entry.path(&catalogue_dir()), &regional_text(&model));
            }
        }
        return;
    }
    if let Some(id) = regional {
        let entry = Catalog::bundled().get(&id).expect("checked above");
        if entry.format() == Some(Format::Jma) {
            // An official table: nothing to write, only to compare.
            check_jma(entry);
            return;
        }
        let model = Regional::get(&id).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(2);
        });
        if check_only {
            check_regional(&model);
            return;
        }
        let path = out.unwrap_or_else(|| model.entry.path(&catalogue_dir()));
        write_or_exit(&path, &regional_text(&model));
        return;
    }
    if check_only {
        eprintln!("{}", model.name);
        check(model);
        return;
    }
    let path = out.unwrap_or_else(|| catalogue_path(model));
    write_or_exit(&path, &table_text(model));
}

#[cfg(test)]
mod tests {
    use qn_core::Phase;
    use qn_velocity::ProfileFormat;

    use super::*;

    /// Mean and largest |a − b| over (a, b, where) triples, and where the
    /// largest is.
    fn stats(pairs: &[(f64, f64, (f64, f64))]) -> (f64, f64, (f64, f64)) {
        let mut max = (0.0f64, (0.0, 0.0));
        let mut sum = 0.0;
        for &(a, b, at) in pairs {
            let e = (a - b).abs();
            sum += e;
            if e > max.0 {
                max = (e, at);
            }
        }
        (sum / pairs.len() as f64, max.0, max.1)
    }

    /// The regional tables the generator writes: the committed files have
    /// its header and, at a few depths (all of them take minutes in a debug
    /// build), its rows, byte for byte; and they are compressed as
    /// `gz::compress` does.
    #[test]
    fn regenerating_gives_the_committed_regional_tables() {
        let models = Regional::all();
        let ids: Vec<&str> = models.iter().map(|m| m.entry.id.as_str()).collect();
        assert_eq!(ids, ["neic_wus", "neic_cus", "neic_ogs", "neic_cia"]);
        for model in &models {
            let path = model.entry.path(&catalogue_dir());
            let committed = std::fs::read(&path).expect("the committed table");
            let plain = gz::decompress(&committed).expect("gzip");
            assert!(gz::compress(&plain) == committed, "{}", path.display());
            let text = String::from_utf8(plain).expect("text");
            let header = regional_header(model);
            assert!(text.starts_with(&header), "{}: header", path.display());
            let lines: Vec<&str> = text[header.len()..].lines().collect();
            let depths = regional_depths();
            assert_eq!(lines.len(), 2 * depths.len());
            for (s_wave, z) in [(false, 0.0), (true, 0.0), (false, 30.0), (true, 300.0)] {
                let row = regional_rows(&regional_distances(), &[z], |z| {
                    model.tracer(z, s_wave, 0.5)
                });
                let k = depths.iter().position(|&d| d == z).expect("a node");
                let k = if s_wave { depths.len() + k } else { k };
                assert_eq!(
                    regional_line(model, s_wave, z, &row[0]),
                    lines[k],
                    "{}: {} from {z} km",
                    path.display(),
                    if s_wave { "S" } else { "P" }
                );
            }
        }
    }

    /// NEIC's AK135 file (`tests/fixtures/neic/ak135.mod.gz`) traced as the
    /// regional tables are, against the catalogue's AK135 table (traced by
    /// [`Tracer`] from AK135's published nodes) at its nodes to 18°.
    #[test]
    fn neics_ak135_traces_to_our_ak135() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/neic/ak135.mod.gz");
        let profile = VelocityProfile::load(&fixture, ProfileFormat::Neic).unwrap();
        // The same model: NEIC's velocities are AK135's published nodes,
        // to the last digit, through the mantle.
        for &(z, vp, vs) in AK135_NODES.iter().filter(|n| n.0 <= 1000.0) {
            assert_eq!(
                profile.at(z + 1e-9),
                Some(ak135(z + 1e-9)),
                "{z} km ({vp}, {vs})"
            );
        }
        let table = Catalog::bundled()
            .get("ak135")
            .unwrap()
            .load_table(&catalogue_dir())
            .unwrap();
        let deltas: Vec<f64> = (1..=36).map(|i| 0.5 * i as f64).collect();
        let xs: Vec<f64> = deltas.iter().map(|d| d.to_radians() * R).collect();
        let depths = [0.0, 10.0, 35.0, 100.0, 300.0, 600.0];
        for (phase, s_wave) in [(Phase::P, false), (Phase::S, true)] {
            let ours = regional_rows(&xs, &depths, |z| {
                trace_profile(&profile, R, z, s_wave, 0.5, false)
            });
            let mut pairs = Vec::new();
            for (row, &z) in ours.iter().zip(&depths) {
                for (&t, &d) in row.iter().zip(&deltas) {
                    pairs.push((t, table.time(phase, d, z).unwrap(), (z, d)));
                }
            }
            // The table is AK135's to 0.1 s: within half of it. Measured
            // 2026-12-19: P mean 0.0251 s, max 0.0500 s; S mean 0.0236 s,
            // max 0.0498 s.
            let (mean, max, at) = stats(&pairs);
            assert!(
                mean <= 0.03 && max <= 0.0501,
                "{phase:?}: mean {mean:.4} s, max {max:.4} s at {at:?}"
            );
        }
    }

    /// JMA2001's structure traced as the regional tables are (spherical,
    /// linear between its nodes, receiver at sea level) against JMA's
    /// official table, at every distance from six source depths.
    #[test]
    fn jma2001s_structure_traces_to_its_official_table() {
        let entry = Catalog::bundled().get("jma2001").unwrap();
        let dir = catalogue_dir();
        let official = entry.load_table(&dir).unwrap();
        let profile = entry.load_profile(&dir).unwrap().unwrap();
        let deltas = official.distances_deg();
        let xs: Vec<f64> = deltas
            .iter()
            .map(|d| (d * qn_core::geo::KM_PER_DEG * 1e6).round() / 1e6)
            .collect();
        let depths = [0.0, 10.0, 40.0, 100.0, 300.0, 600.0];
        for (phase, s_wave) in [(Phase::P, false), (Phase::S, true)] {
            let ours = regional_rows(&xs, &depths, |z| {
                trace_profile(&profile, R, z, s_wave, 0.5, false)
            });
            let mut pairs = Vec::new();
            for (row, &z) in ours.iter().zip(&depths) {
                for ((&t, &d), &x) in row.iter().zip(&deltas).zip(&xs) {
                    pairs.push((t, official.time(phase, d, z).unwrap(), (z, x)));
                }
            }
            // JMA's own rounding to 1 ms and the shells. Measured
            // 2026-12-19: P mean 0.0013 s, max 0.0045 s at (0 km, 140 km);
            // S mean 0.0018 s, max 0.0072 s at (0 km, 110 km). (All 106
            // depths, `iasp91_table jma2001`: P 0.0010 / 0.0045 s, S
            // 0.0015 / 0.0072 s; JMA2020A/B/C alike, max 0.008-0.018 s.)
            let (mean, max, at) = stats(&pairs);
            let (mean_pin, max_pin) = if s_wave {
                (0.0025, 0.009)
            } else {
                (0.002, 0.006)
            };
            assert!(
                mean <= mean_pin && max <= max_pin,
                "{phase:?}: mean {mean:.4} s, max {max:.4} s at {at:?}"
            );
        }
    }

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
