//! End-to-end synthetic events: Wood-Anderson amplitudes known analytically
//! must give the ML the scale predicts, through `measure_ml` and through
//! `compute_report` (grouping, travel times, windows, outlier rejection,
//! missing responses, Mpd/Md paths).

use qn_core::traveltime::Homogeneous;
use qn_core::{
    Arrival, ChannelInfo, Event, Hypocenter, MagType, Nslc, Origin, Phase, Pick, ResponseUnits,
    Station, StationId, Trace, geo,
};
use qn_dsp::{GroundMotion, WoodAnderson};
use qn_magnitude::*;
use std::f64::consts::PI;

const T0: f64 = 1.7e9;
const LAT: f64 = 23.5;
const LON: f64 = 121.0;
const DEPTH: f64 = 10.0;
const F: f64 = 2.0; // Hz
const SENS: f64 = 1e9;

/// Flat-top envelope: 3 s cosine ramps around 15 s of full amplitude.
fn env(d: f64) -> f64 {
    match d {
        d if d < 0.0 => 0.0,
        d if d < 3.0 => 0.5 - 0.5 * (PI * d / 3.0).cos(),
        d if d < 18.0 => 1.0,
        d if d < 21.0 => 0.5 + 0.5 * (PI * (d - 18.0) / 3.0).cos(),
        _ => 0.0,
    }
}

/// Ground velocity amplitude (m/s) at `F` whose Wood-Anderson peak on each
/// horizontal makes `ML = target` on Shin (1993) at distances (r, delta).
fn velocity_for_ml(target: f64, r: f64, delta: f64) -> f64 {
    let a_mm = 10f64.powf(target - shin1993(r, delta, DEPTH, LAT)) / 2f64.sqrt();
    let h = WoodAnderson::default()
        .response(F, GroundMotion::Velocity)
        .norm();
    a_mm / 1000.0 / h
}

/// A record of velocity bursts (counts): `(onset, amplitude m/s, frequency)`,
/// plus ±1 count of deterministic noise.
fn record(nslc: Nslc, start: f64, secs: f64, bursts: &[(f64, f64, f64)], seed: u64) -> Trace {
    let fs = 100.0;
    let mut s = seed;
    let data = (0..(secs * fs) as usize)
        .map(|i| {
            let t = start + i as f64 / fs;
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((s >> 11) as f64 / 9007199254740992.0) * 2.0 - 1.0;
            let v: f64 = bursts
                .iter()
                .map(|&(t0, a, f)| a * env(t - t0) * (2.0 * PI * f * (t - t0)).sin())
                .sum();
            (v * SENS + noise) as f32
        })
        .collect();
    Trace::new(nslc, start, fs, data)
}

#[test]
fn known_wood_anderson_amplitude_gives_the_expected_ml() {
    for (delta, target) in [(20.0, 3.0), (60.0, 2.4), (120.0, 4.1)] {
        let r = f64::hypot(delta, DEPTH);
        let (tp, ts) = (T0 + r / 6.0, T0 + r / 3.5);
        let v = velocity_for_ml(target, r, delta);
        let mk = |c: &str, seed| Component {
            trace: record(
                Nslc::new("XX", "S1", "", &format!("HH{c}")),
                T0 - 100.0,
                300.0,
                &[(ts, v, F)],
                seed,
            ),
            response: Some(ChannelResponse {
                sensitivity: SENS,
                units: ResponseUnits::Velocity,
                paz: None,
            }),
        };
        let inst = Instrument3C {
            id: "S1..HH".into(),
            borehole: false,
            z: Some(mk("Z", 1)),
            n: Some(mk("N", 2)),
            e: Some(mk("E", 3)),
        };
        let site = MlSite {
            station: StationId::new("XX", "S1"),
            lat: 0.0,
            lon: 0.0,
            delta_km: delta,
            r_km: r,
            tp,
            ts,
            until: None,
            instruments: std::slice::from_ref(&inst),
        };
        let one = measure_ml_one(&site, &site.instruments[0], 0, &MlConfig::default()).unwrap();
        let mut m = one.clone();
        m.ml = m.on(MlScale::Shin1993, DEPTH, LAT, &MlConfig::default());
        // Sampling a 2 Hz peak at 100 Hz loses at most 1 − cos(π·2/100) ≈ 2e-3 (0.001 in ML).
        assert!(
            (m.ml - target).abs() < 0.005,
            "Δ {delta}: ML {} vs {target}",
            m.ml
        );
        assert!(one.snr > 100.0);
        let single = measure_ml(
            std::slice::from_ref(&site),
            DEPTH,
            LAT,
            &MlConfig {
                min_stations: 1,
                ..Default::default()
            },
        );
        assert!((single.ml - m.ml).abs() < 1e-12);
        // Two stations are needed by default.
        assert!(
            measure_ml(&[site], DEPTH, LAT, &MlConfig::default())
                .ml
                .is_nan()
        );
    }
}

struct Net {
    stations: Vec<Station>,
    traces: Vec<Trace>,
    event: Event,
}

/// Five stations east of the epicentre: four reading ML 3.0, one (S5) a
/// full unit high; S4 has no sensitivity in its metadata.
fn network() -> Net {
    let tt = Homogeneous::new(6.0, 3.5);
    let mut stations = vec![];
    let mut traces = vec![];
    let mut picks = vec![];
    let mut arrivals = vec![];
    for (k, (delta, ml)) in [
        (20.0, 3.0),
        (35.0, 3.0),
        (50.0, 3.0),
        (65.0, 3.0),
        (80.0, 4.0),
    ]
    .into_iter()
    .enumerate()
    {
        let code = format!("S{}", k + 1);
        let (lat, lon) = geo::destination(LAT, LON, 90.0, delta);
        let mut st = Station::new("XX", &code, lat, lon, 0.0);
        let d = geo::distance_km(LAT, LON, lat, lon);
        let r = d.hypot(DEPTH);
        let src = qn_core::traveltime::Source {
            lat: LAT,
            lon: LON,
            depth_km: DEPTH,
        };
        let rcv = qn_core::traveltime::Receiver {
            id: st.id.to_string(),
            lat,
            lon,
            elev_km: 0.0,
        };
        use qn_core::traveltime::TravelTimeModel;
        let tp = T0 + tt.travel_time(Phase::P, &src, &rcv).unwrap().time;
        let ts = T0 + tt.travel_time(Phase::S, &src, &rcv).unwrap().time;
        let v = velocity_for_ml(ml, r, d);
        for (c, seed) in [("Z", 1u64), ("N", 2), ("E", 3)] {
            let cha = format!("HH{c}");
            st.channels.push(ChannelInfo {
                loc: String::new(),
                cha: cha.clone(),
                rate: 100.0,
                sensitivity: (k != 3).then_some(SENS),
                units: ResponseUnits::Velocity,
                ..Default::default()
            });
            let bursts: Vec<(f64, f64, f64)> = if c == "Z" {
                vec![(tp, v * 0.3, 5.0), (ts, v * 0.2, F)]
            } else {
                vec![(ts, v, F)]
            };
            // Two segments per channel, split mid-record, to exercise merging.
            let full = record(
                Nslc::new("XX", &code, "", &cha),
                T0 - 100.0,
                300.0,
                &bursts,
                seed + 10 * k as u64,
            );
            let (a, b) = full.data.split_at(15000);
            traces.push(Trace::new(full.nslc.clone(), full.start, 100.0, a.to_vec()));
            traces.push(Trace::new(
                full.nslc.clone(),
                full.start + 150.0,
                100.0,
                b.to_vec(),
            ));
        }
        picks.push(Pick::manual(
            Nslc::new("XX", &code, "", "HHZ"),
            Phase::P,
            tp + 0.01,
        ));
        arrivals.push(Arrival {
            pick_index: k,
            nslc: Nslc::new("XX", &code, "", "HHZ"),
            phase: Some(Phase::P),
            distance_km: d,
            used: true,
            ..Default::default()
        });
        stations.push(st);
    }
    let origin = Origin {
        hypo: Hypocenter {
            time: T0,
            lat: LAT,
            lon: LON,
            depth_km: DEPTH,
        },
        arrivals,
        ..Default::default()
    };
    Net {
        stations,
        traces,
        event: Event {
            picks,
            origin: Some(origin),
            ..Default::default()
        },
    }
}

#[test]
fn compute_report_on_a_synthetic_network() {
    let net = network();
    let tt = Homogeneous::new(6.0, 3.5);
    let input = MagnitudeInput {
        event: &net.event,
        stations: &net.stations,
        traces: &net.traces,
        travel_times: Some(&tt),
        later_events: &[],
    };
    let cfg = MagnitudeConfig {
        md: Some(MdConfig::default()),
        ..Default::default()
    };
    let report = compute_report(&input, &cfg);
    let ml = report.ml.as_ref().unwrap();
    assert!((ml.ml - 3.0).abs() < 0.005, "ML {}", ml.ml);
    assert_eq!(ml.n, 3, "S5 is an outlier, S4 has no response");
    let s5 = ml.stations.iter().find(|s| s.station.sta == "S5").unwrap();
    assert!(!s5.used && (s5.ml - 4.0).abs() < 0.005);
    assert_eq!(ml.skipped, vec!["S4..HH: no RESP epoch".to_string()]);
    let mpd = report.mpd.as_ref().unwrap();
    assert!(mpd.m.is_finite() && mpd.n >= 1, "Mpd {:?}", mpd);
    assert!(report.mw.is_some());
    let md = report.md.as_ref().unwrap();
    assert!(md.md.is_finite() && md.n >= 1);
    assert!(
        md.stations.iter().all(|r| r.tau_s > 15.0 && r.tau_s < 40.0),
        "{:?}",
        md.stations
    );

    // Mj on the same records: every station with a response, its Taiwan
    // epicentre outside Japan; listed last.
    let mj = report.mj.as_ref().unwrap();
    assert!(mj.mj.is_finite() && mj.n >= 3, "Mj {mj:?}");
    assert!(mj.out_of_region && !mj.deep_source);
    assert!(
        mj.qualifier()
            .is_some_and(|q| q.out_of_region && !q.lower_bound)
    );

    let all = compute_report(&input, &cfg).magnitudes();
    assert_eq!(all[0].mag_type, MagType::ML);
    assert_eq!(all.last().map(|m| m.mag_type), Some(MagType::Mj));
    assert!(all.iter().any(|m| m.mag_type == MagType::Mpd));
    assert!(all.iter().any(|m| m.mag_type == MagType::Md));
    assert!(
        all.iter()
            .map(|m| m.mag_type)
            .collect::<std::collections::HashSet<_>>()
            .len()
            == all.len()
    );

    // Without a model: P from the picks, S by √3 — same windows near enough.
    let no_model = MagnitudeInput {
        travel_times: None,
        ..input
    };
    let r2 = compute_report(&no_model, &cfg);
    assert!((r2.ml.unwrap().ml - 3.0).abs() < 0.01);

    // A later event arriving with S ends the windows: no ML at the stations it reaches first.
    let later = [Hypocenter {
        time: T0 + 3.0,
        lat: LAT,
        lon: LON,
        depth_km: DEPTH,
    }];
    let cut_short = MagnitudeInput {
        later_events: &later,
        ..input
    };
    let r3 = compute_report(&cut_short, &cfg);
    assert!(
        r3.ml
            .unwrap()
            .skipped
            .iter()
            .any(|s| s.ends_with("next event arrives with S"))
    );

    // ML* when configured.
    let star = MagnitudeConfig {
        ml: Some(MlConfig {
            star_scale: Some(MlScale::Guan2020),
            ..Default::default()
        }),
        ..Default::default()
    };
    let r4 = compute_report(&input, &star);
    assert!(r4.ml_star.unwrap().ml.is_finite());
    // Nothing configured, or no origin: nothing.
    let none = MagnitudeConfig {
        ml: None,
        mpd: None,
        mw: None,
        md: None,
        mj: None,
        ..Default::default()
    };
    assert!(compute_report(&input, &none).magnitudes().is_empty());
    let no_origin = Event {
        origin: None,
        ..net.event.clone()
    };
    assert!(
        compute_report(
            &MagnitudeInput {
                event: &no_origin,
                ..input
            },
            &cfg
        )
        .magnitudes()
        .is_empty()
    );
}

#[test]
fn hutton_boore_and_iaspei_on_the_same_readings() {
    let net = network();
    let tt = Homogeneous::new(6.0, 3.5);
    let input = MagnitudeInput {
        event: &net.event,
        stations: &net.stations,
        traces: &net.traces,
        travel_times: Some(&tt),
        later_events: &[],
    };
    let ml = compute_report(&input, &MagnitudeConfig::default())
        .ml
        .unwrap();
    let cfg = MlConfig::default();
    for scale in [MlScale::HuttonBoore1987, MlScale::Iaspei] {
        let r = rescale(&ml.stations, scale, DEPTH, LAT, &cfg);
        // Each station: log A + −log A0 of that scale.
        for s in &r.stations {
            let want = scale.ml(
                s.amplitude_mm(),
                cfg.wa_gain,
                s.r_km,
                s.delta_km,
                DEPTH,
                LAT,
            );
            assert!((s.ml - want).abs() < 1e-12);
        }
        assert!(r.ml.is_finite());
    }
}

/// FNV-1a of the snapshot text; only the Apple Silicon snapshot test below uses it.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in s.bytes() {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Bit snapshot of whole reports on the synthetic network: `{:?}` prints
/// every `f64` exactly, so the FNV-1a hash of each report's text changes
/// with any bit of any reading. The constants were recorded before the
/// sites borrowed the instruments and the Pd integration and hypocentral
/// distance became shared helpers, and re-recorded when the Mw result
/// gained `window_s`, `beta_km_s` and `f_min` (the text without those
/// fields still hashes to the old ones). The libm's last bits make them
/// platform-specific: recorded on Apple Silicon macOS, run only there. The
/// texts go to `$CARGO_TARGET_TMPDIR/report_bits/` for diffing.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn reports_are_bit_identical_to_the_snapshot() {
    let net = network();
    let tt = Homogeneous::new(6.0, 3.5);
    let input = MagnitudeInput {
        event: &net.event,
        stations: &net.stations,
        traces: &net.traces,
        travel_times: Some(&tt),
        later_events: &[],
    };
    let mut high = net.stations.clone();
    for (k, s) in high.iter_mut().enumerate() {
        s.elev_m = 250.0 * k as f64 - 100.0;
    }
    let elevated = MagnitudeInput {
        stations: &high,
        ..input
    };
    let later = [Hypocenter {
        time: T0 + 3.0,
        lat: LAT,
        lon: LON,
        depth_km: DEPTH,
    }];
    // Mj, the teleseismic scales, Mwp and Mwpd came later: off here, and their
    // `None` lines left out of the text, so the snapshot still pins the
    // other magnitudes bit for bit.
    let cfg = MagnitudeConfig {
        md: Some(MdConfig::default()),
        mj: None,
        mb: None,
        mb_bb: None,
        ms_20: None,
        ms_bb: None,
        mwp: None,
        mwpd: None,
        ..Default::default()
    };
    let star = MagnitudeConfig {
        ml: Some(MlConfig {
            star_scale: Some(MlScale::Guan2020),
            pre_filts: vec![[0.3, 0.5, 20.0, 25.0], [1.0, 1.5, 15.0, 20.0]],
            ..Default::default()
        }),
        md: Some(MdConfig::default()),
        mj: None,
        mb: None,
        mb_bb: None,
        ms_20: None,
        ms_bb: None,
        mwp: None,
        mwpd: None,
        ..Default::default()
    };
    let cases: [(&str, MagnitudeInput, &MagnitudeConfig, u64); 6] = [
        ("model", input, &cfg, 0x39e1_194c_87b3_b52a),
        (
            "no_model",
            MagnitudeInput {
                travel_times: None,
                ..input
            },
            &cfg,
            0xc62a_d60f_be8f_beef,
        ),
        (
            "cut_short",
            MagnitudeInput {
                later_events: &later,
                ..input
            },
            &cfg,
            0x766a_4de3_9c58_378d,
        ),
        ("star", input, &star, 0x0f62_116a_6f0a_823e),
        ("elevated", elevated, &cfg, 0x047e_1a85_81fb_e0b9),
        (
            "elevated_no_model",
            MagnitudeInput {
                travel_times: None,
                ..elevated
            },
            &star,
            0x12a0_51d4_13fb_2761,
        ),
    ];
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("report_bits");
    let _ = std::fs::create_dir_all(&dir);
    let mut bad = Vec::new();
    for (name, inp, c, want) in cases {
        let report = compute_report(&inp, c);
        let mut text = format!("{report:#?}\n{:#?}\n", report.magnitudes());
        for later in ["mj", "mb", "mb_bb", "ms_20", "ms_bb", "mwp", "mwpd"] {
            text = text.replace(&format!("    {later}: None,\n"), "");
        }
        let _ = std::fs::write(dir.join(format!("{name}.txt")), &text);
        let got = fnv(&text);
        if got != want {
            bad.push(format!("{name}: got 0x{got:016x}, want 0x{want:016x}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
