//! Teleseismic focal depth by depth-phase stacking
//! ([`qn_pipeline::depth_phase`]) on synthetic records: twelve 20 Hz
//! verticals 30°–90° from the source at spread azimuths, each a 1 Hz
//! Ricker P, pP (polarity −0.6) and sP (0.5) at AK135's times for the true
//! depth, plus band-limited Gaussian noise for a P signal-to-noise ratio of
//! 8 in the 0.7–3 Hz band (fixed seeds).

use std::f64::consts::PI;
use std::path::Path;
use std::sync::Arc;

use qn_core::geo::{self, KM_PER_DEG};
use qn_core::{Nslc, Trace};
use qn_dsp::{Band, butter, sosfiltfilt};
use qn_pipeline::depth_phase::{
    DepthPhaseConfig, DepthPhaseError, DepthPhaseInput, DepthPhaseOutcome, MAX_DELAY_S, Unresolved,
    check_station, max_delay_s, measure_depth, record_span,
};
use qn_velocity::{DepthPhase, DepthPhaseTable};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/traveltime");
const RATE: f64 = 20.0;
/// The origin time.
const T0: f64 = 1.7e9;
const EPICENTRE: (f64, f64) = (12.0, 125.0);
/// P's amplitude (counts).
const AMP: f64 = 1000.0;
/// P's signal-to-noise ratio in the band.
const SNR: f64 = 8.0;
/// Each record starts this long before P and lasts this long.
const LEAD_S: f64 = 60.0;
const LENGTH_S: f64 = 330.0;

fn table() -> Arc<DepthPhaseTable> {
    DepthPhaseTable::bundled(Path::new(DIR)).expect("the bundled depth-phase table")
}

/// SplitMix64 with Box–Muller normals.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let (u, v) = (self.uniform(), self.uniform());
        (-2.0 * u.ln()).sqrt() * (2.0 * PI * v).cos()
    }
}

/// A Ricker wavelet of peak frequency `f` Hz, peak 1 at `t = 0`.
fn ricker(t: f64, f: f64) -> f64 {
    let a = (PI * f * t).powi(2);
    (1.0 - 2.0 * a) * (-a).exp()
}

fn band_passed(x: &[f64]) -> Vec<f64> {
    let sos = butter(4, Band::Bandpass(0.7, 3.0), RATE).unwrap();
    let mut y = x.to_vec();
    sosfiltfilt(&sos, &mut y).unwrap();
    y
}

/// The noise scale giving P (peak `AMP`) a band-passed SNR of [`SNR`]:
/// the band-passed Ricker's peak over the band-passed unit noise's RMS.
fn noise_sigma() -> f64 {
    static SIGMA: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *SIGMA.get_or_init(|| {
        let n = (LENGTH_S * RATE) as usize;
        let p: Vec<f64> = (0..n)
            .map(|i| AMP * ricker(i as f64 / RATE - LEAD_S, 1.0))
            .collect();
        let peak = band_passed(&p).iter().fold(0.0f64, |m, v| m.max(v.abs()));
        let mut rng = Rng(99);
        let w: Vec<f64> = (0..n).map(|_| rng.normal()).collect();
        let w = band_passed(&w);
        let rms = (w.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
        peak / (SNR * rms)
    })
}

/// What a synthetic record holds after P (P itself is always there).
#[derive(Clone, Copy)]
enum Coda {
    /// pP (−0.6) and sP (0.5) at the table's times for this depth, km.
    DepthPhases(f64),
    /// A second subevent of amplitude 0.8 this long after P, s.
    Subevent(f64),
    /// Noise alone.
    Nothing,
}

/// A station `delta` degrees away at azimuth `az`, its P from a source
/// `p_depth` km deep, its record holding `coda`.
fn station(
    table: &DepthPhaseTable,
    code: &str,
    delta: f64,
    az: f64,
    p_depth: f64,
    coda: Coda,
    seed: u64,
) -> DepthPhaseInput {
    let sigma = noise_sigma();
    let (lat, lon) = geo::destination(EPICENTRE.0, EPICENTRE.1, az, delta * KM_PER_DEG);
    let delta = geo::distance_deg(EPICENTRE.0, EPICENTRE.1, lat, lon);
    let tp = T0 + table.time(DepthPhase::P, delta, p_depth).unwrap();
    let mut arrivals = vec![(tp, 1.0)];
    match coda {
        Coda::DepthPhases(h) => {
            let p = table.time(DepthPhase::P, delta, h).unwrap();
            if let Some(pp) = table.time(DepthPhase::pP, delta, h) {
                arrivals.push((tp + pp - p, -0.6));
            }
            let sp = table.time(DepthPhase::sP, delta, h).unwrap();
            arrivals.push((tp + sp - p, 0.5));
        }
        Coda::Subevent(dt) => arrivals.push((tp + dt, 0.8)),
        Coda::Nothing => {}
    }
    let start = tp - LEAD_S;
    let n = (LENGTH_S * RATE) as usize;
    let mut rng = Rng(seed);
    let data = (0..n)
        .map(|i| {
            let t = start + i as f64 / RATE;
            let s: f64 = arrivals
                .iter()
                .map(|&(ta, a)| a * AMP * ricker(t - ta, 1.0))
                .sum();
            (s + sigma * rng.normal()) as f32
        })
        .collect();
    DepthPhaseInput {
        code: code.to_string(),
        lat,
        lon,
        trace: Trace::new(Nslc::new("XX", code, "00", "BHZ"), start, RATE, data),
        p_time: tp,
    }
}

/// The stations of a synthetic network: the default
/// [`DepthPhaseConfig::min_stations`] (15) and some to spare.
const N_STATIONS: usize = 20;

/// [`N_STATIONS`] stations 30°–90° away at golden-angle azimuths.
fn network(table: &DepthPhaseTable, p_depth: f64, coda: Coda, seed: u64) -> Vec<DepthPhaseInput> {
    (0..N_STATIONS)
        .map(|i| {
            let delta = 30.0 + 60.0 * i as f64 / (N_STATIONS - 1) as f64;
            let az = (i as f64 * 137.508) % 360.0;
            station(
                table,
                &format!("S{i:02}"),
                delta,
                az,
                p_depth,
                coda,
                seed * 1000 + i as u64,
            )
        })
        .collect()
}

#[test]
fn recovers_the_depth_of_synthetic_sources() {
    let table = table();
    let cfg = DepthPhaseConfig::default();
    for (j, h0) in [15.0, 45.0, 120.0, 350.0, 600.0].into_iter().enumerate() {
        let net = network(&table, h0, Coda::DepthPhases(h0), 1 + j as u64);
        let out = measure_depth(EPICENTRE, &net, &table, &cfg);
        let r = out
            .resolved()
            .unwrap_or_else(|| panic!("{h0} km not resolved: {out:?}"));
        println!(
            "h0 {h0:5.1} km → {:6.1} ± {:4.1} km, peak {:.2}, contrast {:.2}, {} stations",
            r.depth_km, r.uncertainty_km, r.peak, r.contrast, r.n_stations
        );
        assert_eq!(r.n_stations, N_STATIONS);
        assert!((r.depth_km - h0).abs() <= 3.0, "{h0} km: {r:?}");
        assert!(
            (r.depth_km - h0).abs() <= r.uncertainty_km,
            "{h0} km: the uncertainty does not cover it: {r:?}"
        );
        // The observed delays are the true ones (P aligned on its own
        // peak, the Ricker's centre), to a sample or two.
        let mut errors = Vec::new();
        let mut signed: Vec<f64> = Vec::new();
        let mut both = 0;
        for (s, inp) in r.stations.iter().zip(&net) {
            let delta = geo::distance_deg(EPICENTRE.0, EPICENTRE.1, inp.lat, inp.lon);
            assert!((s.delta_deg - delta).abs() < 1e-9);
            let p = table.time(DepthPhase::P, delta, h0).unwrap();
            let sp = table.time(DepthPhase::sP, delta, h0).unwrap() - p;
            let pp = table.time(DepthPhase::pP, delta, h0).map(|t| t - p);
            if let (Some(pp), Some(obs)) = (pp, s.pp_delay_obs) {
                errors.push((obs - pp).abs());
                signed.push(obs - pp);
            }
            if let Some(obs) = s.sp_delay_obs {
                errors.push((obs - sp).abs());
                signed.push(obs - sp);
            }
            both += usize::from(s.pp_delay_obs.is_some() && s.sp_delay_obs.is_some());
        }
        errors.sort_by(f64::total_cmp);
        let median = errors[errors.len() / 2];
        println!(
            "  observed delays: {} of {}, median error {median:.3} s, worst {:.3} s; {both} stations with both",
            errors.len(),
            2 * N_STATIONS,
            errors[errors.len() - 1]
        );
        assert!(median <= 0.25, "{h0} km: median delay error {median} s");
        assert!(
            both >= N_STATIONS / 2,
            "{h0} km: {both} stations show both phases"
        );
    }
}

#[test]
fn source_complexity_is_not_a_depth() {
    // A second subevent 6 s after P at every station: one arrival at a
    // constant delay, where sP is at about 15 km and pP at about 20 km.
    let table = table();
    let net = network(&table, 33.0, Coda::Subevent(6.0), 7);
    let out = measure_depth(EPICENTRE, &net, &table, &DepthPhaseConfig::default());
    println!("subevent at +6 s: {out:?}");
    assert!(
        matches!(out, DepthPhaseOutcome::Unresolved { .. }),
        "a subevent made a depth: {out:?}"
    );
}

#[test]
fn noise_after_p_is_unresolved() {
    // 43 networks with nothing after P but noise.
    let table = table();
    for seed in (11..=13).chain(100..140) {
        let net = network(&table, 100.0, Coda::Nothing, seed);
        let out = measure_depth(EPICENTRE, &net, &table, &DepthPhaseConfig::default());
        println!("noise after P (seed {seed}): {out:?}");
        assert!(
            matches!(out, DepthPhaseOutcome::Unresolved { .. }),
            "noise made a depth (seed {seed}): {out:?}"
        );
    }
}

#[test]
fn a_subevent_at_any_delay_is_not_a_depth() {
    // One later arrival at the same delay everywhere, from inside the
    // shallow pP–sP range (3–5 s, where only peaks, not flanks, keep it
    // from reading as a pair) to well after it; five noise draws each.
    let table = table();
    for (j, dt) in [3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 15.0, 25.0]
        .into_iter()
        .enumerate()
    {
        for k in 0..5u64 {
            let seed = 200 + 10 * j as u64 + k;
            let net = network(&table, 33.0, Coda::Subevent(dt), seed);
            let out = measure_depth(EPICENTRE, &net, &table, &DepthPhaseConfig::default());
            assert!(
                matches!(out, DepthPhaseOutcome::Unresolved { .. }),
                "a subevent at +{dt} s made a depth (seed {seed}): {out:?}"
            );
        }
    }
}

#[test]
fn fourteen_stations_are_too_few() {
    let table = table();
    let net = network(&table, 120.0, Coda::DepthPhases(120.0), 3);
    let out = measure_depth(EPICENTRE, &net[..14], &table, &DepthPhaseConfig::default());
    assert_eq!(
        out,
        DepthPhaseOutcome::Unresolved {
            reason: Unresolved::TooFewStations { n: 14 }
        }
    );
    // The same 14 make a depth when 14 are enough.
    let cfg = DepthPhaseConfig {
        min_stations: 14,
        ..DepthPhaseConfig::default()
    };
    let r = measure_depth(EPICENTRE, &net[..14], &table, &cfg);
    assert!(
        r.resolved()
            .is_some_and(|r| (r.depth_km - 120.0).abs() <= 3.0),
        "{r:?}"
    );
}

#[test]
fn stations_too_near_or_too_far_are_skipped() {
    let table = table();
    let cfg = DepthPhaseConfig::default();
    let mut net = network(&table, 120.0, Coda::DepthPhases(120.0), 3);
    // 10° and 100° are outside the table's reliable 25–95°; at 10° the
    // table has no P at all, so give those stations the 30° P.
    for (code, delta) in [("NEAR", 10.0), ("FAR", 100.0)] {
        let mut s = station(&table, code, 30.0, 45.0, 120.0, Coda::DepthPhases(120.0), 5);
        let (lat, lon) = geo::destination(EPICENTRE.0, EPICENTRE.1, 45.0, delta * KM_PER_DEG);
        s.lat = lat;
        s.lon = lon;
        match check_station(EPICENTRE, &s, &table, &cfg) {
            Err(DepthPhaseError::OutOfRange { delta_deg }) => {
                assert!((delta_deg - delta).abs() < 1e-6)
            }
            other => panic!("{code}: {other:?}"),
        }
        net.push(s);
    }
    let r = measure_depth(EPICENTRE, &net, &table, &cfg);
    let r = r.resolved().expect("resolved");
    assert_eq!(r.n_stations, N_STATIONS);
    assert!(r.stations.iter().all(|s| s.code.starts_with('S')));
    assert!((r.depth_km - 120.0).abs() <= 3.0, "{r:?}");
}

#[test]
fn a_record_not_covering_the_window_is_skipped() {
    let table = table();
    let cfg = DepthPhaseConfig::default();
    let mut net = network(&table, 120.0, Coda::DepthPhases(120.0), 3);
    // S03's record ends 60 s after P: short of sP at 700 km.
    let s = &mut net[3];
    let keep = ((LEAD_S + 60.0) * RATE) as usize;
    s.trace.data.truncate(keep);
    assert!(matches!(
        check_station(EPICENTRE, s, &table, &cfg),
        Err(DepthPhaseError::NotCovered { .. })
    ));
    // S04's starts 10 s before P: no noise window.
    let s = &mut net[4];
    let cut = ((LEAD_S - 10.0) * RATE) as usize;
    s.trace.data.drop_front(cut);
    s.trace.start += cut as f64 / RATE;
    assert!(matches!(
        check_station(EPICENTRE, s, &table, &cfg),
        Err(DepthPhaseError::NotCovered { .. })
    ));
    // S05 has a gap in the window.
    let s = &mut net[5];
    let i = ((LEAD_S + 20.0) * RATE) as usize;
    s.trace.data[i] = f32::NAN;
    assert_eq!(
        check_station(EPICENTRE, s, &table, &cfg),
        Err(DepthPhaseError::Gap)
    );
    let r = measure_depth(EPICENTRE, &net, &table, &cfg);
    let r = r.resolved().expect("resolved");
    assert_eq!(r.n_stations, N_STATIONS - 3);
    assert!(
        r.stations
            .iter()
            .all(|s| !["S03", "S04", "S05"].contains(&s.code.as_str()))
    );
    assert!((r.depth_km - 120.0).abs() <= 3.0, "{r:?}");
}

#[test]
fn low_rates_and_weak_p_are_skipped() {
    let table = table();
    let cfg = DepthPhaseConfig::default();
    let sigma = noise_sigma();
    let mut s = station(
        &table,
        "LOW",
        50.0,
        10.0,
        120.0,
        Coda::DepthPhases(120.0),
        9,
    );
    let ok = check_station(EPICENTRE, &s, &table, &cfg).expect("a good station");
    assert!((ok.delta_deg - 50.0).abs() < 1e-6);
    assert!(ok.snr > cfg.min_snr, "{ok:?}");
    // Every fourth sample: 5 Hz.
    s.trace.data = s.trace.data.iter().step_by(4).copied().collect();
    s.trace.rate = RATE / 4.0;
    assert_eq!(
        check_station(EPICENTRE, &s, &table, &cfg),
        Err(DepthPhaseError::LowRate { rate_hz: 5.0 })
    );
    // Noise alone, no P.
    let mut weak = station(&table, "WEAK", 50.0, 10.0, 120.0, Coda::Nothing, 9);
    let mut rng = Rng(77);
    weak.trace
        .data
        .iter_mut()
        .for_each(|v| *v = (sigma * rng.normal()) as f32);
    match check_station(EPICENTRE, &weak, &table, &cfg) {
        Err(DepthPhaseError::LowSnr { snr }) => assert!(snr < cfg.min_snr),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_same_input_gives_the_same_answer() {
    let table = table();
    let cfg = DepthPhaseConfig::default();
    let net = network(&table, 45.0, Coda::DepthPhases(45.0), 21);
    let a = measure_depth(EPICENTRE, &net, &table, &cfg);
    let b = measure_depth(EPICENTRE, &net, &table, &cfg);
    assert!(a.resolved().is_some(), "{a:?}");
    assert_eq!(a, b);
    // Rebuilt from the same seeds, too.
    let again = network(&table, 45.0, Coda::DepthPhases(45.0), 21);
    assert_eq!(measure_depth(EPICENTRE, &again, &table, &cfg), a);
}

#[test]
fn an_invalid_configuration_is_reported() {
    let table = table();
    let net = network(&table, 45.0, Coda::DepthPhases(45.0), 21);
    let cfg = DepthPhaseConfig {
        depth_step_km: 0.0,
        ..DepthPhaseConfig::default()
    };
    assert!(matches!(
        measure_depth(EPICENTRE, &net, &table, &cfg),
        DepthPhaseOutcome::Unresolved {
            reason: Unresolved::InvalidConfig(DepthPhaseError::InvalidConfig {
                name: "depths",
                ..
            })
        }
    ));
    assert!(DepthPhaseConfig::default().validate().is_ok());
    let depths = DepthPhaseConfig::default().depths_km();
    assert_eq!(depths.len(), 701);
    assert_eq!((depths[0], depths[700]), (0.0, 700.0));
}

#[test]
fn the_longest_delay_is_sp_from_700_km_at_95_degrees() {
    let table = table();
    let cfg = DepthPhaseConfig::default();
    let longest = max_delay_s(&table, &cfg).expect("a delay");
    // sP − P from 700 km at 95°, read off the table's nodes.
    let at = table.time(DepthPhase::sP, 95.0, 700.0).unwrap()
        - table.time(DepthPhase::P, 95.0, 700.0).unwrap();
    assert!((longest - at).abs() < 1e-9, "{longest} {at}");
    assert!((longest - 214.83).abs() < 0.01, "{longest}");
    // The constant covers it, by less than a tenth of a second.
    assert!(MAX_DELAY_S >= longest && MAX_DELAY_S - longest < 0.1);
    // A narrower range asks for less.
    let near = DepthPhaseConfig {
        delta_deg: (25.0, 60.0),
        max_depth_km: 300.0,
        ..DepthPhaseConfig::default()
    };
    assert!(max_delay_s(&table, &near).expect("a delay") < longest);
    // The span: 30 s before P to the longest delay and 10 s after it.
    assert_eq!(
        record_span(T0, MAX_DELAY_S, &cfg),
        (T0 - 30.0, T0 + MAX_DELAY_S + 10.0)
    );
}

#[test]
fn a_record_over_the_planned_span_is_enough_at_every_distance() {
    // A station whose record is exactly the planned span is used at both
    // ends of the distances and from every depth: nothing is short.
    let table = table();
    let cfg = DepthPhaseConfig::default();
    for (delta, h0) in [(25.5, 600.0), (94.5, 650.0), (60.0, 120.0)] {
        let mut s = station(&table, "EDGE", delta, 30.0, h0, Coda::DepthPhases(h0), 4);
        let (from, to) = record_span(s.p_time, MAX_DELAY_S, &cfg);
        let a = ((from - s.trace.start) * RATE).floor() as usize;
        let b = ((to - s.trace.start) * RATE).ceil() as usize;
        s.trace.data = s.trace.data.slice(a..b + 1);
        s.trace.start += a as f64 / RATE;
        assert!(
            check_station(EPICENTRE, &s, &table, &cfg).is_ok(),
            "{delta}° {h0} km"
        );
    }
}
