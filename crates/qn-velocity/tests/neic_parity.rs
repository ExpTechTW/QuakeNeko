//! The NEIC regional tables (`assets/traveltime/regional/{usa,italy}/
//! neic_*.tt.gz`, computed by `examples/iasp91_table.rs` from NEIC's
//! velocity profiles) against ObsPy TauP through the same profiles: first
//! P and S at 160 table nodes per model, 0-600 km deep and 10-2000 km away
//! (`tests/fixtures/neic/`, see its README).

use std::path::Path;

use qn_core::Phase;
use qn_core::geo::KM_PER_DEG;
use qn_velocity::{BundledModel, GlobalTravelTimes, VelocityProfile};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");
const CSV: &str = include_str!("fixtures/neic/neic_taup_first_arrivals.csv");

/// One fixture row: model name, depth km, distance km, TauP's P and S
/// (`None` where TauP has no ray: an S shadow).
struct Row {
    model: String,
    depth: f64,
    x: f64,
    p: Option<f64>,
    s: Option<f64>,
}

fn rows() -> Vec<Row> {
    CSV.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("model,") && !l.is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split(',').collect();
            assert_eq!(f.len(), 7, "{line}");
            let num = |s: &str| s.parse::<f64>().unwrap_or_else(|_| panic!("{line}"));
            let opt = |s: &str| (!s.is_empty()).then(|| num(s));
            Row {
                model: f[0].to_string(),
                depth: num(f[1]),
                x: num(f[2]),
                p: opt(f[3]),
                s: opt(f[5]),
            }
        })
        .collect()
}

/// The Earth radius of the NEIC models and of the tables, km.
const R: f64 = 6371.0;

/// The head wave along the Moho, `zm` km deep (Pn, Sn: horizontal at the
/// mantle's top, slowness `p = (R − zm)/v` s/rad), from a source `zs` km
/// deep to a surface receiver `x` km away, s: `p·(x/R − Δ) + τ`, with
/// `τ = ∫ η dr/r` and `Δ = ∫ p dr/(r·η)` (η = √((r/v)² − p²)) over its
/// legs through `profile`, by the midpoint rule in 10 m steps. `None`
/// where no ray runs horizontally under the Moho (a source below it where
/// the mantle is faster, r/v < p, than its top) or the legs alone go
/// further than `x`.
fn head_wave(profile: &VelocityProfile, zm: f64, s_wave: bool, zs: f64, x: f64) -> Option<f64> {
    let v = |z: f64| {
        let (vp, vs) = profile.at(z).expect("depth ≥ 0");
        if s_wave { vs } else { vp }
    };
    let p = (R - zm) / v(zm);
    // (τ, Δ) of a leg from `a` to `b` km deep.
    let leg = |a: f64, b: f64| -> Option<(f64, f64)> {
        let n = ((b - a) / 0.01).ceil().max(1.0) as usize;
        let dz = (b - a) / n as f64;
        let (mut tau, mut delta) = (0.0, 0.0);
        for i in 0..n {
            let z = a + (i as f64 + 0.5) * dz;
            let (r, q) = (R - z, (R - z) / v(z));
            if q < p {
                return None;
            }
            let eta = (q * q - p * p).sqrt();
            tau += eta / r * dz;
            delta += p / (r * eta) * dz;
        }
        Some((tau, delta))
    };
    let (t0, d0) = leg(0.0, zm)?;
    let (t1, d1) = if zs <= zm { leg(zs, zm)? } else { leg(zm, zs)? };
    let (tau, delta) = (t0 + t1, d0 + d1);
    (x / R >= delta).then(|| p * x / R + tau)
}

/// The Moho of `profile`: its deepest discontinuity above 70 km.
fn moho(profile: &VelocityProfile) -> f64 {
    profile
        .discontinuities()
        .into_iter()
        .filter(|&z| z < 70.0)
        .fold(f64::NAN, f64::max)
}

/// |table − reference| statistics of one model and phase; the reference
/// is the earlier of TauP and the Moho head wave ([`head_wave`]).
#[derive(Debug, Default)]
struct Stats {
    n: usize,
    sum: f64,
    max: f64,
    at: (f64, f64),
    /// Rows where the head wave is first: TauP leaves Sn out under a mantle
    /// whose S slowness r/v grows with depth.
    head: usize,
    /// Rows where the table is more than 0.05 s earlier than both: a
    /// shadow TauP's rays leave and the table fills with the wave that
    /// runs on along its edge (not in the mean and max).
    earlier: Vec<(f64, f64)>,
}

fn compare(
    table: &GlobalTravelTimes,
    profile: &VelocityProfile,
    rows: &[Row],
    phase: Phase,
) -> Stats {
    let zm = moho(profile);
    let mut st = Stats::default();
    for r in rows.iter().filter(|r| r.model == table.name()) {
        let (taup, s_wave) = match phase {
            Phase::P => (r.p, false),
            Phase::S => (r.s, true),
        };
        let head = head_wave(profile, zm, s_wave, r.depth, r.x);
        let want = match (taup, head) {
            (Some(t), Some(h)) if h < t - 0.01 => {
                st.head += 1;
                h
            }
            (Some(t), _) => t,
            (None, Some(h)) => {
                st.head += 1;
                h
            }
            (None, None) => panic!(
                "{} {phase} {} km {} km: no reference",
                r.model, r.depth, r.x
            ),
        };
        let got = table
            .time(phase, r.x / KM_PER_DEG, r.depth)
            .unwrap_or_else(|| panic!("{} {phase} {} km {} km", r.model, r.depth, r.x));
        if got < want - 0.05 {
            st.earlier.push((r.depth, r.x));
            continue;
        }
        let e = (got - want).abs();
        st.n += 1;
        st.sum += e;
        if e > st.max {
            st.max = e;
            st.at = (r.depth, r.x);
        }
    }
    st
}

#[test]
fn the_neic_tables_against_taup() {
    let rows = rows();
    assert_eq!(rows.len(), 4 * 160);
    // TauP has no S where a mantle S slowness growing with depth below the
    // Moho (CUS, OGS) turns no ray back up and TauP leaves Sn out.
    let shadows = rows.iter().filter(|r| r.s.is_none()).count();
    assert_eq!(shadows, 27);
    assert!(rows.iter().all(|r| r.p.is_some()));
    // Pinned: (id, phase, mean, max (s), rows where the head wave is
    // first, rows where the table is earlier). Measured 2026-12-19, mean /
    // max at (depth km, distance km):
    //   WUS P 0.0003 / 0.0010 at (0, 700), S 0.0006 / 0.0050 at (10, 2000)
    //   CUS P 0.0002 / 0.0020 at (400, 2000), S 0.0020 / 0.0129 at
    //       (10, 2000), Sn first at 58 nodes
    //   OGS P 0.0003 / 0.0030 at (10, 1600), S 0.0005 / 0.0091 at
    //       (50, 2000), Sn first at 49 nodes
    //   CIA P 0.0003 / 0.0020 at (0, 1600), S 0.0003 / 0.0020 at
    //       (200, 1600)
    // CIA's source at 6 km sits in a 6.0 km/s layer over a 5.55 km/s one:
    // past the last ray that rises from it (about 144 km) TauP's first P
    // and S turn deeper, 1.06 s and 2.14 s later at 150 km, and the table
    // carries the edge ray on (a diffracted lid wave).
    const CIA_LID: &[(f64, f64)] = &[(6.0, 150.0)];
    type Pin = (&'static str, Phase, f64, f64, usize, &'static [(f64, f64)]);
    let pins: [Pin; 8] = [
        ("neic_wus", Phase::P, 0.0005, 0.002, 0, &[]),
        ("neic_wus", Phase::S, 0.001, 0.007, 0, &[]),
        ("neic_cus", Phase::P, 0.0005, 0.003, 0, &[]),
        ("neic_cus", Phase::S, 0.003, 0.016, 58, &[]),
        ("neic_ogs", Phase::P, 0.0005, 0.004, 0, &[]),
        ("neic_ogs", Phase::S, 0.001, 0.012, 49, &[]),
        ("neic_cia", Phase::P, 0.0005, 0.003, 0, CIA_LID),
        ("neic_cia", Phase::S, 0.0005, 0.003, 0, CIA_LID),
    ];
    let dir = Path::new(DIR);
    for (id, phase, mean, max, head, earlier) in pins {
        let m = BundledModel::get(id).expect("in the travel-time catalogue");
        let table = m.load_table(dir).unwrap();
        let profile = m.entry().load_profile(dir).unwrap().expect("a profile");
        let st = compare(&table, &profile, &rows, phase);
        let what = format!(
            "{id} {phase:?}: mean {:.4} s, max {:.4} s at {:?}, {} head-wave rows, earlier at {:?} ({} rows)",
            st.sum / st.n as f64,
            st.max,
            st.at,
            st.head,
            st.earlier,
            st.n
        );
        assert!(st.sum / st.n as f64 <= mean && st.max <= max, "{what}");
        assert_eq!(st.head, head, "{what}");
        assert_eq!(st.earlier, earlier, "{what}");
    }
}
