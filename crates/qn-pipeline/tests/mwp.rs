//! Mwp and Mwpd end to end through the pipeline: a distant point source of known
//! moment recorded by broadband verticals with a flat velocity response (no
//! poles and zeros, only a sensitivity), the windows from the bundled
//! catalogue's regional model and AK135 put together
//! ([`MagnitudeTravelTimes`]), no picks. Each station's far-field P
//! displacement comes from the same constants as the measurement
//! (`displacement_of_moment_rate`), so the station Mwp is the event's Mw
//! less the 0.005 Hz high-pass loss and Bernardi et al.'s f(Δ), and the
//! network value is their median. Mwpd, the larger displacement area up
//! to the station's source duration, reads the same moment (no depth or
//! long-rupture correction applies at 30 km and a 6 s rupture). Too close
//! a station and too few stations must each say why; the values reach the
//! event and its QuakeML export, and the headline as its rule says.

use std::f64::consts::{PI, SQRT_2};
use std::path::PathBuf;

use qn_core::{
    ChannelInfo, Event, Hypocenter, MagType, Magnitude, Nslc, Origin, ResponseUnits, Station,
    Trace, geo,
};
use qn_magnitude::mwp::{MWP_HIGH_PASS_HZ, displacement_of_moment_rate};
use qn_magnitude::{MagnitudeConfig, MagnitudeDiagnostic, moment_of_mw, mwp_distance_correction};
use qn_pipeline::magnitude::{MagnitudeOutcome, MagnitudeTravelTimes, compute_magnitudes_full};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_pipeline::quakeml::quakeml;
use qn_velocity::{BundledModel, Role, TravelTimeModel};

const T0: f64 = 1_800_000_000.0;
/// Sample rate, Hz.
const FS: f64 = 20.0;
/// Counts per m/s, flat.
const SENSITIVITY: f64 = 1.0e9;
/// The source: Mw, rupture duration (constant moment rate), depth.
const MW: f64 = 6.5;
const T_RUP_S: f64 = 6.0;
const DEPTH_KM: f64 = 30.0;
/// Record length from the origin, s: past S + the taper at 70° (Mwpd's
/// window may run to S).
const SECS: f64 = 1300.0;

/// The catalogue's default 1-D model and its desk global table (AK135).
fn models() -> (ResolvedModel, ResolvedModel) {
    let registry = ModelRegistry::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"),
    );
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("the desk global table");
    (regional, global)
}

fn event() -> Event {
    Event {
        origin: Some(Origin {
            hypo: Hypocenter {
                time: T0,
                lat: 0.0,
                lon: 0.0,
                depth_km: DEPTH_KM,
            },
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A station on the equator `delta_deg` east of the epicentre, a BHZ with
/// a flat velocity response recording, from the origin, the far-field P
/// displacement of the source (a step of `T_RUP_S` from AK135's P time)
/// as velocity, in ±5 nm/s of noise.
fn station(code: &str, delta_deg: f64, global: &dyn TravelTimeModel) -> (Station, Trace) {
    let mut st = Station::new("XX", code, 0.0, delta_deg, 0.0);
    st.channels.push(ChannelInfo {
        cha: "BHZ".into(),
        rate: FS,
        dip: -90.0,
        sensitivity: Some(SENSITIVITY),
        units: ResponseUnits::Velocity,
        ..Default::default()
    });
    let src = qn_velocity::Source {
        lat: 0.0,
        lon: 0.0,
        depth_km: DEPTH_KM,
    };
    let rcv = qn_velocity::Receiver {
        id: format!("XX.{code}"),
        lat: 0.0,
        lon: delta_deg,
        elev_km: 0.0,
    };
    let tp = global
        .travel_time(qn_core::Phase::P, &src, &rcv)
        .map_or(60.0, |t| t.time);
    let r_m = geo::distance_km(0.0, 0.0, 0.0, delta_deg) * 1e3;
    let u0 = displacement_of_moment_rate(moment_of_mw(MW) / T_RUP_S, r_m);
    let u = |t: f64| if t >= tp && t < tp + T_RUP_S { u0 } else { 0.0 };
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let data: Vec<f32> = (0..(SECS * FS) as usize)
        .map(|i| {
            let t = i as f64 / FS;
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = 5e-9 * (2.0 * ((seed >> 11) as f64 / (1u64 << 53) as f64) - 1.0);
            let v = (u(t) - u(t - 1.0 / FS)) * FS + noise;
            (v * SENSITIVITY) as f32
        })
        .collect();
    let trace = Trace::new(Nslc::new("XX", code, "", "BHZ"), T0, FS, data);
    (st, trace)
}

fn measure(deltas: &[f64]) -> MagnitudeOutcome {
    let (regional, global) = models();
    let (stations, traces): (Vec<Station>, Vec<Trace>) = deltas
        .iter()
        .enumerate()
        .map(|(i, d)| station(&format!("S{i}"), *d, &global))
        .unzip();
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global), false);
    compute_magnitudes_full(
        &event(),
        &stations,
        &traces,
        Some(&tt),
        &[],
        &MagnitudeConfig::default(),
        None,
    )
}

fn magnitude(out: &MagnitudeOutcome, t: MagType) -> Option<&Magnitude> {
    out.magnitudes.iter().find(|m| m.mag_type == t)
}

fn diagnostic(out: &MagnitudeOutcome, t: MagType) -> Option<&MagnitudeDiagnostic> {
    out.diagnostics.iter().find(|d| d.mag_type == t.to_string())
}

/// What a station at `delta` reads: Mw, less the analogue 2-pole high-pass's
/// loss on a constant-rate rupture, `e^(−aT) sin(aT)/(aT)` with
/// a = 2π·0.005 Hz/√2, less f(Δ).
fn expected(delta: f64) -> f64 {
    let a = 2.0 * PI * MWP_HIGH_PASS_HZ / SQRT_2;
    let loss = (-a * T_RUP_S).exp() * (a * T_RUP_S).sin() / (a * T_RUP_S);
    MW + loss.log10() / 1.5 - mwp_distance_correction(delta, DEPTH_KM)
}

/// Five stations 30°–70° away: each reads its analytic Mwp and Mwpd, the
/// network the median of the five; the event lists both, its QuakeML
/// carries them, and the headline follows `qn_core::headline_magnitude`.
#[test]
fn five_distant_stations_give_the_analytic_mwp() {
    let deltas = [30.0, 40.0, 50.0, 60.0, 70.0];
    let out = measure(&deltas);
    let m = magnitude(&out, MagType::Mwp)
        .unwrap_or_else(|| panic!("Mwp missing: {:?}", diagnostic(&out, MagType::Mwp)));
    assert_eq!(m.n_used(), 5);
    assert!(diagnostic(&out, MagType::Mwp).is_none());
    for sm in &m.station_magnitudes {
        let i: usize = sm
            .station
            .sta
            .trim_start_matches('S')
            .parse()
            .expect("a code");
        let want = expected(deltas[i]);
        assert!(
            (sm.value - want).abs() < 0.01,
            "{:?}: {} vs {want}",
            sm.station,
            sm.value
        );
        assert_eq!(sm.period, None);
    }
    let mut want: Vec<f64> = deltas.iter().map(|d| expected(*d)).collect();
    want.sort_by(f64::total_cmp);
    assert!(
        (m.value - want[2]).abs() < 0.01,
        "{} vs {}",
        m.value,
        want[2]
    );
    // Not a lower bound. The synthetic pulse's mb reads a saturated 7.32,
    // so Mwp lies 0.88 below a lower bound: only a warning.
    let mwp = out.qualifiers.iter().find(|q| q.mag_type == "Mwp");
    assert!(mwp.is_none_or(|q| !q.lower_bound), "{mwp:?}");
    assert!(mwp.is_some_and(|q| q.warnings.iter().all(|w| w.code() == "below_lower_bound")));

    let d = magnitude(&out, MagType::Mwpd)
        .unwrap_or_else(|| panic!("Mwpd missing: {:?}", diagnostic(&out, MagType::Mwpd)));
    assert_eq!(d.n_used(), 5, "{d:?}");
    for sm in &d.station_magnitudes {
        let i: usize = sm
            .station
            .sta
            .trim_start_matches('S')
            .parse()
            .expect("a code");
        let want = expected(deltas[i]);
        assert!(
            (sm.value - want).abs() < 0.02,
            "{:?}: {} vs {want}",
            sm.station,
            sm.value
        );
    }
    assert!(
        (d.value - want[2]).abs() < 0.02,
        "{} vs {}",
        d.value,
        want[2]
    );

    let mut ev = event();
    ev.magnitudes = out.magnitudes.clone();
    let xml = quakeml(&[ev.clone()]);
    assert!(xml.contains("<type>Mwp</type>"), "{xml}");
    assert!(xml.contains("<type>Mwpd</type>"), "{xml}");
    // The headline rule: without ML, ML*, Mw or Mw*, the Mwp from 6.5
    // (five stations here; Mwpd when both reach 7.2); below 6.5 another
    // magnitude whenever there is one.
    let headline = ev.preferred_magnitude().map(|h| h.mag_type);
    let local = ev.magnitudes.iter().any(|x| {
        matches!(
            x.mag_type,
            MagType::ML | MagType::MlStar | MagType::Mw | MagType::MwStar
        )
    });
    if !local && m.value >= qn_core::MWP_HEADLINE_FROM {
        let both = m.value.min(d.value) >= qn_core::MWPD_HEADLINE_FROM;
        let want = if both { MagType::Mwpd } else { MagType::Mwp };
        assert_eq!(headline, Some(want), "Mwp {} Mwpd {}", m.value, d.value);
    } else if ev.magnitudes.len() > 2 {
        assert_ne!(headline, Some(MagType::Mwp));
        assert_ne!(headline, Some(MagType::Mwpd));
    }
}

/// A single station is too few (four needed); one 4° away is out of range.
#[test]
fn too_few_and_too_close() {
    let one = measure(&[50.0]);
    assert!(magnitude(&one, MagType::Mwp).is_none());
    let d = diagnostic(&one, MagType::Mwp).expect("a diagnostic");
    assert_eq!(
        (d.reason.as_str(), d.n_valid, d.min_stations),
        ("too_few_stations", 1, 4)
    );

    let near = measure(&[4.0]);
    assert!(magnitude(&near, MagType::Mwp).is_none());
    let d = diagnostic(&near, MagType::Mwp).expect("a diagnostic");
    assert_eq!(d.reason, "out_of_range");
    assert_eq!(d.detail.as_deref(), Some("5°–105°"));
}
