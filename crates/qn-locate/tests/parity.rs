//! Parity with HypoGo's `geiger` method run the way gdms-eq runs it: golden
//! outputs from `tests/fixtures/hypogo_geiger_parity.json` (see the README
//! next to it for provenance and the tolerances).

use qn_core::geo;
use qn_core::traveltime::{Homogeneous, Receiver, Source, TravelTime, TravelTimeModel};
use qn_core::{Hypocenter, Nslc, Phase};
use qn_locate::{LocateConfig, Location, Observation, locate_detailed};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize)]
struct Fixture {
    model: ModelSpec,
    stations: Vec<Sta>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct ModelSpec {
    vp: f64,
    vs: f64,
}

#[derive(Deserialize)]
struct Sta {
    id: String,
    lat: f64,
    lon: f64,
    elev_km: f64,
}

#[derive(Deserialize)]
struct Obs {
    sta: String,
    phase: String,
    t: f64,
    weight: f64,
}

#[derive(Deserialize)]
struct Hypo {
    lat: f64,
    lon: f64,
    depth: f64,
}

#[derive(Deserialize)]
struct Arr {
    resid: Option<f64>,
    tt: Option<f64>,
    w: f64,
    dist: f64,
    az: f64,
    used: bool,
}

#[derive(Deserialize)]
struct Expect {
    lat: f64,
    lon: f64,
    depth: f64,
    t0: f64,
    rms: f64,
    erh: Option<f64>,
    erz: Option<f64>,
    gap: f64,
    dmin: f64,
    nsta: usize,
    nph: usize,
    np: usize,
    ns: usize,
    qs: String,
    qd: String,
    q: String,
    iterations: usize,
    converged: bool,
    misfit: f64,
    starts: usize,
    arrivals: Vec<Arr>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    field: bool,
    config: LocateConfig,
    start: Option<Hypo>,
    obs: Vec<Obs>,
    expect: Expect,
}

/// The homogeneous model as HypoGo's `locate` evaluates a 3-D `ttt.Field`:
/// travel times only, partials by ±0.5 km central differences around the
/// source (east/north along great circles, depth up and down).
struct FieldFd(Homogeneous);

impl TravelTimeModel for FieldFd {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn travel_time(&self, phase: Phase, src: &Source, rcv: &Receiver) -> Option<TravelTime> {
        const H: f64 = 0.5;
        let t = |lat: f64, lon: f64, z: f64| {
            self.0
                .travel_time(
                    phase,
                    &Source {
                        lat,
                        lon,
                        depth_km: z,
                    },
                    rcv,
                )
                .map(|t| t.time)
        };
        let moved = |az: f64| geo::destination(src.lat, src.lon, az, H);
        let at = |az: f64| {
            let (la, lo) = moved(az);
            t(la, lo, src.depth_km)
        };
        let time = t(src.lat, src.lon, src.depth_km)?;
        let (e, w, n, s) = (at(90.0)?, at(270.0)?, at(0.0)?, at(180.0)?);
        let (down, up) = (
            t(src.lat, src.lon, src.depth_km + H)?,
            t(src.lat, src.lon, src.depth_km - H)?,
        );
        Some(TravelTime {
            time,
            dtdx: (e - w) / (2.0 * H),
            dtdy: (n - s) / (2.0 * H),
            dtdz: (down - up) / (2.0 * H),
            takeoff_deg: f64::NAN,
        })
    }
}

fn load() -> Fixture {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/hypogo_geiger_parity.json"
    );
    let text = std::fs::read_to_string(path).expect("fixture");
    serde_json::from_str(&text).expect("fixture JSON")
}

fn observations(fx: &Fixture, c: &Case) -> Vec<Observation> {
    let by_id: HashMap<&str, &Sta> = fx.stations.iter().map(|s| (s.id.as_str(), s)).collect();
    c.obs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let s = by_id[o.sta.as_str()];
            let (net, sta) = s.id.split_once('.').unwrap();
            Observation {
                pick_index: i,
                nslc: Nslc::new(net, sta, "", "HHZ"),
                receiver: Receiver {
                    id: s.id.clone(),
                    lat: s.lat,
                    lon: s.lon,
                    elev_km: s.elev_km,
                },
                phase: Phase::from_char(o.phase.chars().next().unwrap()).unwrap(),
                time: o.t,
                weight: o.weight,
            }
        })
        .collect()
}

fn run(fx: &Fixture, c: &Case) -> Location {
    let hom = Homogeneous::new(fx.model.vp, fx.model.vs);
    let field = FieldFd(hom.clone());
    let model: &dyn TravelTimeModel = if c.field { &field } else { &hom };
    let obs = observations(fx, c);
    let start = c.start.as_ref().map(|h| Hypocenter {
        time: 0.0,
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth,
    });
    locate_detailed(model, &obs, start, &c.config).unwrap_or_else(|e| panic!("{}: {e}", c.name))
}

/// Largest deviations seen over all cases, by quantity.
#[derive(Default, Debug)]
struct Dev {
    epi_km: f64,
    depth_km: f64,
    t0_s: f64,
    rms_s: f64,
    erh_km: f64,
    erz_km: f64,
    gap_deg: f64,
    dmin_km: f64,
    misfit: f64,
    resid_s: f64,
    tt_s: f64,
    weight: f64,
    dist_km: f64,
    az_deg: f64,
}

fn opt_dev(name: &str, what: &str, got: f64, want: Option<f64>) -> f64 {
    match want {
        Some(w) => (got - w).abs(),
        None => {
            assert!(got.is_nan(), "{name}: {what} {got}, HypoGo has none");
            0.0
        }
    }
}

/// Tolerances (the fixture keeps 12 significant digits; see the README).
const TOL_EPI_KM: f64 = 1e-6;
const TOL_DEPTH_KM: f64 = 1e-6;
const TOL_T0_S: f64 = 1e-7;
const TOL_RMS_S: f64 = 1e-8;
const TOL_ERR_KM: f64 = 1e-6;
const TOL_GAP_DEG: f64 = 1e-6;
const TOL_MISFIT: f64 = 1e-8;
const TOL_RESID_S: f64 = 1e-7;
const TOL_WEIGHT: f64 = 1e-6;
const TOL_DIST_KM: f64 = 1e-6;
const TOL_AZ_DEG: f64 = 1e-6;

#[test]
fn matches_hypogo_geiger() {
    let fx = load();
    assert!(fx.cases.len() >= 12);
    let mut dev = Dev::default();
    let mx = |a: &mut f64, v: f64| *a = a.max(v);
    for c in &fx.cases {
        let l = run(&fx, c);
        let (o, x) = (&l.origin, &c.expect);
        let n = &c.name;
        mx(
            &mut dev.epi_km,
            geo::distance_km(o.hypo.lat, o.hypo.lon, x.lat, x.lon),
        );
        mx(&mut dev.depth_km, (o.hypo.depth_km - x.depth).abs());
        mx(&mut dev.t0_s, (o.hypo.time - x.t0).abs());
        mx(&mut dev.rms_s, (o.rms - x.rms).abs());
        mx(&mut dev.erh_km, opt_dev(n, "ERH", o.erh_km, x.erh));
        mx(&mut dev.erz_km, opt_dev(n, "ERZ", o.erz_km, x.erz));
        mx(&mut dev.gap_deg, (o.gap_deg - x.gap).abs());
        mx(&mut dev.dmin_km, (o.dmin_km - x.dmin).abs());
        mx(&mut dev.misfit, (l.misfit - x.misfit).abs());
        assert_eq!(
            (o.n_stations, o.n_phases(), o.n_p, o.n_s),
            (x.nsta, x.nph, x.np, x.ns),
            "{n}: counts"
        );
        assert_eq!(
            (o.quality_fit, o.quality_geometry, o.quality),
            (
                x.qs.chars().next().unwrap(),
                x.qd.chars().next().unwrap(),
                x.q.chars().next().unwrap()
            ),
            "{n}: quality"
        );
        assert_eq!(
            (o.iterations, o.converged, l.starts),
            (x.iterations, x.converged, x.starts),
            "{n}: iterations"
        );
        assert_eq!(o.arrivals.len(), x.arrivals.len());
        for (k, (a, b)) in o.arrivals.iter().zip(&x.arrivals).enumerate() {
            assert_eq!(a.pick_index, k);
            assert_eq!(a.used, b.used, "{n}: arrival {k} used");
            mx(
                &mut dev.resid_s,
                opt_dev(n, "residual", a.residual, b.resid),
            );
            mx(
                &mut dev.tt_s,
                opt_dev(n, "travel time", a.travel_time, b.tt),
            );
            mx(&mut dev.weight, (a.weight - b.w).abs());
            mx(&mut dev.dist_km, (a.distance_km - b.dist).abs());
            let daz = (a.azimuth - b.az + 540.0).rem_euclid(360.0) - 180.0;
            mx(&mut dev.az_deg, daz.abs());
        }
        assert_eq!(o.depth_fixed, c.config.fixed_depth.is_some());
        if let Some(z) = c.config.fixed_depth {
            assert_eq!(o.hypo.depth_km, z, "{n}: fixed depth moved");
        }
    }
    eprintln!("max deviations from HypoGo: {dev:#?}");
    assert!(dev.epi_km < TOL_EPI_KM, "{dev:?}");
    assert!(dev.depth_km < TOL_DEPTH_KM, "{dev:?}");
    assert!(dev.t0_s < TOL_T0_S, "{dev:?}");
    assert!(dev.rms_s < TOL_RMS_S, "{dev:?}");
    assert!(
        dev.erh_km < TOL_ERR_KM && dev.erz_km < TOL_ERR_KM,
        "{dev:?}"
    );
    assert!(
        dev.gap_deg < TOL_GAP_DEG && dev.dmin_km < TOL_DIST_KM,
        "{dev:?}"
    );
    assert!(dev.misfit < TOL_MISFIT, "{dev:?}");
    assert!(
        dev.resid_s < TOL_RESID_S && dev.tt_s < TOL_RESID_S,
        "{dev:?}"
    );
    assert!(dev.weight < TOL_WEIGHT, "{dev:?}");
    assert!(
        dev.dist_km < TOL_DIST_KM && dev.az_deg < TOL_AZ_DEG,
        "{dev:?}"
    );
}

#[test]
fn parallel_trials_give_the_same_answer() {
    let fx = load();
    for c in &fx.cases {
        let a = run(&fx, c);
        let cfg = LocateConfig {
            parallel: true,
            ..c.config.clone()
        };
        let hom = Homogeneous::new(fx.model.vp, fx.model.vs);
        let field = FieldFd(hom.clone());
        let model: &dyn TravelTimeModel = if c.field { &field } else { &hom };
        let start = c.start.as_ref().map(|h| Hypocenter {
            time: 0.0,
            lat: h.lat,
            lon: h.lon,
            depth_km: h.depth,
        });
        let b = locate_detailed(model, &observations(&fx, c), start, &cfg).unwrap();
        // Bit-identical apart from NaN fields, which never compare equal.
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "{}", c.name);
    }
}
