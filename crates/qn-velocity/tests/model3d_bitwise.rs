//! Bit-level pins on the 3-D lookups: `Model3D::table_time` against the
//! original evaluation rebuilt from public calls (a `LocalProjection` step and
//! a full `StationTables::time` per neighbour), `StationTables::at_depth_both`
//! against two `at_depth` calls, and an FNV-1a checksum of a small station
//! build captured before the build's per-level depth bracket was hoisted.

use std::sync::{Arc, OnceLock};

use qn_core::Phase;
use qn_core::geo::LocalProjection;
use qn_velocity::tt3d::{
    BuildParams, Domain, Station3D, StationTables, TableSet, VelocityGrid, build_station,
    save_station_tables, station_tables_from_bytes,
};
use qn_velocity::{LayeredModel, Model3D, Receiver, Source, TravelTime, TravelTimeModel};

const H14: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/tw_ps_h14.bin.gz"
);
const H14_1D: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/traveltime/regional/taiwan/taiwan_h14_1d.vel.gz"
);

fn params(march_h: f64) -> BuildParams {
    BuildParams {
        domain: Domain {
            lat_min: 23.5,
            lat_max: 24.0,
            lon_min: 120.8,
            lon_max: 121.2,
            max_depth: 40.0,
            margin: 10.0,
        },
        march_h,
    }
}

fn h14() -> &'static VelocityGrid {
    static M: OnceLock<VelocityGrid> = OnceLock::new();
    M.get_or_init(|| VelocityGrid::load(H14).unwrap())
}

fn sslb() -> Station3D {
    Station3D::new("SSLB", 23.7876, 120.9540, 0.45)
}

fn sslb_tables() -> Arc<StationTables> {
    static T: OnceLock<Arc<StationTables>> = OnceLock::new();
    T.get_or_init(|| Arc::new(build_station(h14(), &sslb(), &params(2.0)).unwrap()))
        .clone()
}

fn rcv(id: &str) -> Receiver {
    let s = sslb();
    Receiver {
        id: id.into(),
        lat: s.lat,
        lon: s.lon,
        elev_km: s.elev_km,
    }
}

/// `Model3D::table_time` as first written: every neighbour through
/// `LocalProjection::to_latlon` and a full table lookup.
fn reference_table_time(
    tables: &TableSet,
    h: f64,
    phase: Phase,
    src: &Source,
    rcv: &Receiver,
) -> Option<TravelTime> {
    if !(src.lat.is_finite() && src.lon.is_finite() && src.depth_km.is_finite()) {
        return None;
    }
    let tab = tables.lookup(&rcv.id)?;
    let t = tab.time(phase, src.lat, src.lon, src.depth_km)?;
    let p = LocalProjection::new(src.lat, src.lon);
    let at_xy = |east: f64, north: f64| {
        let (la, lo) = p.to_latlon(east, north);
        tab.time(phase, la, lo, src.depth_km)
    };
    let (e1, e0) = (at_xy(h, 0.0)?, at_xy(-h, 0.0)?);
    let (n1, n0) = (at_xy(0.0, h)?, at_xy(0.0, -h)?);
    let z1 = tab.time(phase, src.lat, src.lon, src.depth_km + h)?;
    let z0 = tab.time(phase, src.lat, src.lon, src.depth_km - h)?;
    let (gx, gy, gz) = (
        (e1 - e0) / (2.0 * h),
        (n1 - n0) / (2.0 * h),
        (z1 - z0) / (2.0 * h),
    );
    let g = (gx * gx + gy * gy + gz * gz).sqrt();
    let takeoff_deg = if g > 0.0 {
        (-gz / g).clamp(-1.0, 1.0).acos().to_degrees()
    } else {
        f64::NAN
    };
    Some(TravelTime {
        time: t,
        dtdx: gx,
        dtdy: gy,
        dtdz: gz,
        takeoff_deg,
    })
}

fn tt_bits(t: &Option<TravelTime>) -> Option<[u64; 5]> {
    t.map(|t| {
        [
            t.time.to_bits(),
            t.dtdx.to_bits(),
            t.dtdy.to_bits(),
            t.dtdz.to_bits(),
            t.takeoff_deg.to_bits(),
        ]
    })
}

struct Rng(u64);

impl Rng {
    fn uni(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Sources over and beyond the small domain (lat 23.5–24, lon 120.8–121.2,
/// tables reaching ~10 km further), shallow to below the deepest level, plus
/// the station itself and non-finite inputs.
fn sources(n: usize) -> Vec<Source> {
    let mut r = Rng(0x0123_4567_89ab_cdef);
    let mut v: Vec<Source> = (0..n)
        .map(|_| Source {
            lat: 23.30 + 0.90 * r.uni(),
            lon: 120.62 + 0.76 * r.uni(),
            depth_km: -5.0 + 52.0 * r.uni(),
        })
        .collect();
    let s = sslb();
    v.push(Source {
        lat: s.lat,
        lon: s.lon,
        depth_km: 5.0,
    });
    v.push(Source {
        lat: s.lat,
        lon: s.lon,
        depth_km: -s.elev_km,
    });
    for bad in [f64::NAN, f64::INFINITY] {
        v.push(Source {
            lat: bad,
            lon: 121.0,
            depth_km: 5.0,
        });
        v.push(Source {
            lat: 23.7,
            lon: 121.0,
            depth_km: bad,
        });
    }
    v
}

#[test]
fn table_time_matches_the_reference_bit_for_bit() {
    let mut set = TableSet::new("TW-PS-H14");
    set.insert("SSLB", sslb_tables());
    let fallback = LayeredModel::load_vel(H14_1D).unwrap();
    let srcs = sources(1500);
    let (mut inside, mut outside) = (0usize, 0usize);
    for h in [0.5, 0.25, 3.0, 0.0, -0.5] {
        let m = Model3D::new("3-D", set.clone(), fallback.clone()).with_fd_step(h);
        for id in ["SSLB", "TW.SSLB", "NOPE"] {
            let r = rcv(id);
            for src in &srcs {
                for ph in [Phase::P, Phase::S] {
                    let want = reference_table_time(&set, h, ph, src, &r);
                    let got = m.table_time(ph, src, &r);
                    assert_eq!(
                        tt_bits(&got),
                        tt_bits(&want),
                        "h {h} {id} {ph:?} {src:?}: {got:?} vs {want:?}"
                    );
                    let full_want = want.or_else(|| fallback.travel_time(ph, src, &r));
                    assert_eq!(tt_bits(&m.travel_time(ph, src, &r)), tt_bits(&full_want));
                    if want.is_some() {
                        inside += 1;
                    } else {
                        outside += 1;
                    }
                }
            }
        }
    }
    assert!(inside > 5_000 && outside > 5_000, "{inside} / {outside}");
}

fn depth_points(n: usize, t: &StationTables) -> Vec<(f64, f64, f64)> {
    let (x0, y0) = t.p.origin();
    let (nx, ny, _) = t.p.dims();
    let h = t.p.spacing();
    let (w, e) = (x0 - 3.0, x0 + (nx - 1) as f64 * h + 3.0);
    let (s, nn) = (y0 - 3.0, y0 + (ny - 1) as f64 * h + 3.0);
    let mut r = Rng(0xfeed_beef_dead_cafe);
    let mut v: Vec<(f64, f64, f64)> = (0..n)
        .map(|_| {
            (
                w + (e - w) * r.uni(),
                s + (nn - s) * r.uni(),
                -6.0 + 54.0 * r.uni(),
            )
        })
        .collect();
    for z in t.p.depths() {
        v.push((0.3, -0.7, z));
    }
    v.push((x0, y0, 0.0));
    v.push((f64::NAN, 0.0, 5.0));
    v.push((0.0, 0.0, f64::NAN));
    v
}

fn assert_both_matches(t: &StationTables, pts: &[(f64, f64, f64)]) -> usize {
    let mut some = 0;
    for &(x, y, z) in pts {
        let (p, s) = t.at_depth_both(x, y, z);
        let (wp, ws) = (t.at_depth(Phase::P, x, y, z), t.at_depth(Phase::S, x, y, z));
        assert_eq!(
            p.map(f64::to_bits),
            wp.map(f64::to_bits),
            "P ({x}, {y}, {z})"
        );
        assert_eq!(
            s.map(f64::to_bits),
            ws.map(f64::to_bits),
            "S ({x}, {y}, {z})"
        );
        some += usize::from(p.is_some());
    }
    some
}

#[test]
fn at_depth_both_matches_two_lookups() {
    let t = sslb_tables();
    let pts = depth_points(10_000, &t);
    assert!(assert_both_matches(&t, &pts) > 5_000);
    // The same tables after a trip through the file format.
    let file = std::env::temp_dir().join(format!("qn-velocity-both-{}.tt3d", std::process::id()));
    save_station_tables(&file, "TW-PS-H14", &params(2.0), &t).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    let _ = std::fs::remove_file(&file);
    let (_, loaded) = station_tables_from_bytes(&file, &bytes).unwrap();
    assert!(assert_both_matches(&loaded, &pts) > 5_000);
    // P and S on different grids (another spacing; another station) take
    // the two-lookup path and still agree.
    let coarse = build_station(h14(), &sslb(), &params(3.0)).unwrap();
    let mixed = StationTables {
        station: sslb(),
        p: t.p.clone(),
        s: coarse.s.clone(),
    };
    assert!(assert_both_matches(&mixed, &pts) > 1_000);
    let other = build_station(
        h14(),
        &Station3D::new("XX", 23.70, 121.05, 0.10),
        &params(2.0),
    )
    .unwrap();
    let mixed = StationTables {
        station: sslb(),
        p: other.p.clone(),
        s: t.s.clone(),
    };
    assert!(assert_both_matches(&mixed, &pts) > 1_000);
}

fn fnv1a(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0100_0000_01b3);
    }
}

fn tables_checksum(t: &StationTables) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for tab in [&t.p, &t.s] {
        let (nx, ny, nz) = tab.dims();
        for v in [nx, ny, nz] {
            fnv1a(&mut h, &(v as u64).to_le_bytes());
        }
        let (x0, y0) = tab.origin();
        for v in [x0, y0, tab.spacing()].into_iter().chain(tab.depths()) {
            fnv1a(&mut h, &v.to_bits().to_le_bytes());
        }
        for d in tab.deviations() {
            fnv1a(&mut h, &d.to_le_bytes());
        }
    }
    h
}

/// Captured from the build before the per-level depth bracket was hoisted
/// out of the slowness fill (commit 6aa399c).
/// The build projects through the platform libm (`sin`, `cos`, `asin`, …),
/// whose last bits differ between macOS and glibc, so the constants pin the
/// platform they were captured on (Apple Silicon macOS) and are skipped
/// elsewhere, e.g. CI.
#[test]
fn small_build_checksum() {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        eprintln!("checksum skipped: captured on aarch64 macOS");
        return;
    }
    let t = sslb_tables();
    assert_eq!(tables_checksum(&t), SSLB_SMALL_BUILD_FNV);
    // The slowness fill itself, over levels above and below sea level.
    let other = build_station(
        h14(),
        &Station3D::new("XX", 23.70, 121.05, 0.10),
        &params(2.0),
    )
    .unwrap();
    assert_eq!(tables_checksum(&other), XX_SMALL_BUILD_FNV);
}

const SSLB_SMALL_BUILD_FNV: u64 = 0xeb43_3658_6396_7b56;
const XX_SMALL_BUILD_FNV: u64 = 0xe0b5_95de_fecb_e379;

/// `cargo test --release -p qn-velocity --test model3d_bitwise -- --ignored --nocapture`
#[test]
#[ignore = "timing, not a check"]
fn time_table_time_against_the_reference() {
    use std::hint::black_box;
    use std::time::Instant;
    let mut set = TableSet::new("TW-PS-H14");
    set.insert("SSLB", sslb_tables());
    let m = Model3D::new("3-D", set.clone(), LayeredModel::load_vel(H14_1D).unwrap());
    let r = rcv("SSLB");
    let srcs: Vec<Source> = sources(20_000)
        .into_iter()
        .filter(|s| reference_table_time(&set, 0.5, Phase::P, s, &r).is_some())
        .collect();
    let (mut t_old, mut t_new) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..15 {
        let t = Instant::now();
        for s in &srcs {
            black_box(reference_table_time(&set, 0.5, Phase::P, black_box(s), &r));
        }
        t_old = t_old.min(t.elapsed().as_secs_f64());
        let t = Instant::now();
        for s in &srcs {
            black_box(m.table_time(Phase::P, black_box(s), &r));
        }
        t_new = t_new.min(t.elapsed().as_secs_f64());
    }
    let per = |s: f64| s * 1e9 / srcs.len() as f64;
    eprintln!(
        "table_time ({} sources inside): reference {:.0} ns, library {:.0} ns",
        srcs.len(),
        per(t_old),
        per(t_new)
    );
    let t = sslb_tables();
    let pts: Vec<(f64, f64, f64)> = depth_points(20_000, &t)
        .into_iter()
        .filter(|&(x, y, z)| t.at_depth(Phase::P, x, y, z).is_some())
        .collect();
    let (mut t_two, mut t_both) = (f64::INFINITY, f64::INFINITY);
    for _ in 0..15 {
        let c = Instant::now();
        for &(x, y, z) in &pts {
            black_box((
                t.at_depth(Phase::P, black_box(x), y, z),
                t.at_depth(Phase::S, x, y, z),
            ));
        }
        t_two = t_two.min(c.elapsed().as_secs_f64());
        let c = Instant::now();
        for &(x, y, z) in &pts {
            black_box(t.at_depth_both(black_box(x), y, z));
        }
        t_both = t_both.min(c.elapsed().as_secs_f64());
    }
    let per = |s: f64| s * 1e9 / pts.len() as f64;
    eprintln!(
        "P+S at one point: 2 × at_depth {:.1} ns, at_depth_both {:.1} ns",
        per(t_two),
        per(t_both)
    );
    let mut best = f64::INFINITY;
    for _ in 0..5 {
        let c = Instant::now();
        black_box(build_station(h14(), &sslb(), &params(2.0)).unwrap());
        best = best.min(c.elapsed().as_secs_f64());
    }
    eprintln!("small-domain build_station: {:.1} ms", best * 1e3);
}
