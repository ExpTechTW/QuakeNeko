//! The teleseismic magnitudes end to end: a distant earthquake recorded by
//! a broadband vertical with a flat velocity response (no poles and zeros,
//! only a sensitivity), the measurement windows from the bundled catalogue's
//! regional model and AK135 put together ([`MagnitudeTravelTimes`]), no
//! picks. A P burst of known ground displacement and a 20 s surface-wave
//! burst must give mb, mB_BB, Ms_20 and Ms_BB at their analytic values;
//! too close for the body waves, too deep for the surface waves, and records
//! ending before the surface waves must each say why.

use std::f64::consts::PI;
use std::path::PathBuf;

use qn_core::{
    ChannelInfo, Event, Hypocenter, MagType, Magnitude, Nslc, Origin, ResponseUnits, Station,
    Trace, geo,
};
use qn_magnitude::teleseismic::{SURFACE_SLOW_KM_S, SURFACE_TAIL_S};
use qn_magnitude::{MagnitudeConfig, MagnitudeDiagnostic, TeleConfig, TeleScale, q_pz};
use qn_pipeline::magnitude::{MagnitudeOutcome, MagnitudeTravelTimes, compute_magnitudes_full};
use qn_pipeline::models::{ModelChoice, ModelRegistry, ResolvedModel};
use qn_velocity::{BundledModel, Role, TravelTimeModel};

const T0: f64 = 1_800_000_000.0;
/// Sample rate, Hz.
const FS: f64 = 20.0;
/// Counts per m/s, flat.
const SENSITIVITY: f64 = 1.0e9;
/// The P burst: ground displacement amplitude, nm, at 1 s.
const P_AMP_NM: f64 = 300.0;
const P_PERIOD_S: f64 = 1.0;
/// The surface-wave burst: ground displacement amplitude, nm, at 20 s.
const R_AMP_NM: f64 = 20_000.0;
const R_PERIOD_S: f64 = 20.0;
/// The surface waves' group velocity, km/s (inside the 4.5–2.5 km/s window).
const R_SPEED_KM_S: f64 = 3.5;

fn registry() -> ModelRegistry {
    ModelRegistry::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime"))
}

/// The catalogue's default 1-D model and its desk global table (AK135).
fn models() -> (ResolvedModel, ResolvedModel) {
    let registry = registry();
    let choice = ModelChoice::new(BundledModel::with_role(Role::Default));
    let regional = registry.resolve(&choice).expect("the default model");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("the desk global table");
    assert!(global.global);
    (regional, global)
}

fn event(depth_km: f64) -> Event {
    Event {
        origin: Some(Origin {
            hypo: Hypocenter {
                time: T0,
                lat: 0.0,
                lon: 0.0,
                depth_km,
            },
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A Hann-windowed sine, `cycles` long, centred on `mid`.
fn burst(t: f64, amp: f64, period: f64, cycles: f64, mid: f64) -> f64 {
    let half = 0.5 * cycles * period;
    let x = (t - mid) / half;
    if x.abs() >= 1.0 {
        return 0.0;
    }
    amp * 0.5 * (1.0 + (PI * x).cos()) * (2.0 * PI * (t - mid) / period).sin()
}

/// A station on the equator `delta_deg` east of the epicentre, a BHZ with a
/// flat velocity response recording, from the origin for `secs`, the P
/// burst at AK135's P time and the surface-wave burst at 3.5 km/s, in
/// ±5 nm/s of noise. Velocity amplitude = 2π·displacement / period.
fn station(
    delta_deg: f64,
    depth_km: f64,
    secs: f64,
    global: &dyn TravelTimeModel,
) -> (Station, Trace) {
    let mut st = Station::new("XX", "TELE", 0.0, delta_deg, 0.0);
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
        depth_km,
    };
    let rcv = qn_velocity::Receiver {
        id: "XX.TELE".into(),
        lat: 0.0,
        lon: delta_deg,
        elev_km: 0.0,
    };
    let tp = global
        .travel_time(qn_core::Phase::P, &src, &rcv)
        .expect("AK135 has P here")
        .time;
    let tr = geo::distance_km(0.0, 0.0, 0.0, delta_deg) / R_SPEED_KM_S;
    let vp = 2.0 * PI * P_AMP_NM / P_PERIOD_S;
    let vr = 2.0 * PI * R_AMP_NM / R_PERIOD_S;
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let data: Vec<f32> = (0..(secs * FS) as usize)
        .map(|i| {
            let t = i as f64 / FS;
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = 5.0 * (2.0 * ((seed >> 11) as f64 / (1u64 << 53) as f64) - 1.0);
            let v_nm_s = burst(t, vp, P_PERIOD_S, 8.0, tp + 4.0)
                + burst(t, vr, R_PERIOD_S, 10.0, tr)
                + noise;
            (v_nm_s * 1e-9 * SENSITIVITY) as f32
        })
        .collect();
    let trace = Trace::new(Nslc::new("XX", "TELE", "", "BHZ"), T0, FS, data);
    (st, trace)
}

fn measure(delta_deg: f64, depth_km: f64, secs: f64) -> MagnitudeOutcome {
    let (regional, global) = models();
    let (st, trace) = station(delta_deg, depth_km, secs, &global);
    let tt = MagnitudeTravelTimes::new(Some(&regional), Some(&global), false);
    compute_magnitudes_full(
        &event(depth_km),
        &[st],
        &[trace],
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

/// mb and mB_BB read log10(A/T) = log10(Vmax/2π) = log10(300) at 1 s, Ms_20
/// and Ms_BB log10(1000) at 20 s.
#[test]
fn a_distant_earthquake_gets_all_four_scales() {
    let (delta, depth) = (30.0, 30.0);
    let out = measure(delta, depth, 1600.0);
    let q = q_pz(delta, depth).expect("inside the Q table");
    let body = (P_AMP_NM / P_PERIOD_S).log10() + q - 3.0;
    let surface = (R_AMP_NM / R_PERIOD_S).log10() + 1.66 * delta.log10() + 0.3;
    for (t, want) in [
        (MagType::Mb, body),
        (MagType::MbBb, body),
        (MagType::Ms20, surface),
        (MagType::MsBb, surface),
    ] {
        let m =
            magnitude(&out, t).unwrap_or_else(|| panic!("{t} missing: {:?}", diagnostic(&out, t)));
        assert!((m.value - want).abs() < 0.05, "{t}: {} vs {want}", m.value);
        assert_eq!(m.n_used(), 1, "{t}");
        assert!(diagnostic(&out, t).is_none(), "{t}");
    }
    // No Taiwan scale reaches 30°.
    assert!(magnitude(&out, MagType::ML).is_none());
}

/// The body waves start at 20°; the surface waves at 2° still measure.
#[test]
fn too_close_for_the_body_waves() {
    let out = measure(15.0, 30.0, 900.0);
    for t in [MagType::Mb, MagType::MbBb] {
        assert!(magnitude(&out, t).is_none(), "{t}");
        let d = diagnostic(&out, t).expect("a diagnostic");
        assert_eq!(d.reason, "out_of_range", "{t}");
        assert_eq!(d.detail.as_deref(), Some("20°–100°"), "{t}");
    }
    let ms = magnitude(&out, MagType::MsBb).expect("Ms_BB at 15°");
    let want = (R_AMP_NM / R_PERIOD_S).log10() + 1.66 * 15f64.log10() + 0.3;
    assert!((ms.value - want).abs() < 0.05, "{} vs {want}", ms.value);
}

/// The surface-wave scales stop at 60 km depth; mb does not.
#[test]
fn too_deep_for_the_surface_waves() {
    let out = measure(30.0, 100.0, 1600.0);
    for t in [MagType::Ms20, MagType::MsBb] {
        assert!(magnitude(&out, t).is_none(), "{t}");
        let d = diagnostic(&out, t).expect("a diagnostic");
        assert_eq!(d.reason, "too_deep", "{t}");
        assert_eq!(d.detail.as_deref(), Some("≤60 km"), "{t}");
    }
    let mb = magnitude(&out, MagType::Mb).expect("mb at 100 km");
    let want = (P_AMP_NM / P_PERIOD_S).log10() + q_pz(30.0, 100.0).expect("inside") - 3.0;
    assert!((mb.value - want).abs() < 0.05, "{} vs {want}", mb.value);
}

/// Records ending 10 minutes after the origin hold the P waves but not the
/// surface waves: the diagnostic says how far the records must reach.
#[test]
fn records_ending_before_the_surface_waves() {
    let out = measure(30.0, 30.0, 600.0);
    assert!(magnitude(&out, MagType::Mb).is_some());
    assert!(magnitude(&out, MagType::MbBb).is_some());
    let km = geo::distance_km(0.0, 0.0, 0.0, 30.0);
    for (t, scale) in [
        (MagType::Ms20, TeleScale::Ms20),
        (MagType::MsBb, TeleScale::MsBb),
    ] {
        assert!(magnitude(&out, t).is_none(), "{t}");
        let d = diagnostic(&out, t).expect("a diagnostic");
        assert_eq!(d.reason, "no_data_in_window", "{t}");
        let taper = TeleConfig::standard(scale).taper_s;
        let need = (km / SURFACE_SLOW_KM_S + SURFACE_TAIL_S + taper).ceil();
        assert_eq!(
            d.detail.as_deref(),
            Some(format!("{need:.0}").as_str()),
            "{t}"
        );
    }
}

/// Without the global table the stations beyond the regional reach have no
/// window and no P pick: nothing to measure.
#[test]
fn no_global_table_no_teleseismic_window() {
    let (regional, global) = models();
    let (st, trace) = station(30.0, 30.0, 1600.0, &global);
    let tt = MagnitudeTravelTimes::new(Some(&regional), None, false);
    let out = compute_magnitudes_full(
        &event(30.0),
        &[st],
        &[trace],
        Some(&tt),
        &[],
        &MagnitudeConfig::default(),
        None,
    );
    assert!(magnitude(&out, MagType::Mb).is_none());
    assert!(diagnostic(&out, MagType::Mb).is_some());
}
