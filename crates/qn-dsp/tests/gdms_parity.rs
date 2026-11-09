//! Parity with gdms-eq `internal/dsp` (fixture `gdms_dsp.json`, made by
//! `fixtures/gen_gdms/main.go` from gdms-eq's sources; see
//! `fixtures/README.md`).
//!
//! Tolerances (relative to the reference's peak): filters, baselines,
//! resampling and decimation 1e-12; the FFT-based routines (Wood-Anderson,
//! RemoveResponse, AmplitudeSpectrum) also 1e-12 although gdms-eq's radix-2 FFT
//! accumulates its twiddles by repeated multiplication (measured ~1e-14).

mod common;

use common::{f64s, fixture, max_rel_err, rows, sig};
use num_complex::Complex64;
use qn_dsp::*;

#[test]
fn steady_filters_and_go_designs() {
    let fx = fixture("gdms_dsp.json");
    let f = &fx["filters"];
    let x = sig(f["n"].as_u64().unwrap() as usize);
    for c in f["cases"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let sos: Vec<Sos> = rows(&c["sos"]).into_iter().map(Sos::from_row).collect();
        let mut a = x.clone();
        sosfilt(&sos, &mut a);
        let mut b = x.clone();
        sosfilt_steady(&sos, &mut b);
        let mut d = x.clone();
        sosfiltfilt_steady(&sos, &mut d);
        let (ea, eb, ed) = (
            max_rel_err(&a, &f64s(&c["plain"])),
            max_rel_err(&b, &f64s(&c["steady"])),
            max_rel_err(&d, &f64s(&c["filtfilt"])),
        );
        eprintln!("{name}: plain {ea:.1e} steady {eb:.1e} filtfilt {ed:.1e}");
        assert!(ea < 1e-12 && eb < 1e-12 && ed < 1e-12, "{name}");
        // Go's Butterworth designs against ours.
        let ours = match name {
            "highpass2_0.5_50" => Some(butter(2, Band::Highpass(0.5), 50.0).unwrap()),
            "highpass4_1_100" => Some(butter(4, Band::Highpass(1.0), 100.0).unwrap()),
            "lowpass4_5_100" => Some(butter(4, Band::Lowpass(5.0), 100.0).unwrap()),
            _ => None,
        };
        if let Some(ours) = ours {
            if ours.len() == 1 {
                // A single section is the same section.
                let (g, o) = (sos[0].to_row(), ours[0].to_row());
                for k in 0..6 {
                    assert!(
                        (g[k] - o[k]).abs() < 1e-12 * g[k].abs().max(1.0),
                        "{name} coef {k}"
                    );
                }
            }
            // Same filter (sections differ in order and gain placement).
            let mut y = x.clone();
            sosfilt_steady(&ours, &mut y);
            assert!(
                max_rel_err(&y, &f64s(&c["steady"])) < 1e-9,
                "{name} cascade"
            );
        } else {
            assert_eq!(sos, ML_BAND_50HZ.to_vec());
        }
    }
}

#[test]
fn baselines_match_go() {
    let fx = fixture("gdms_dsp.json");
    let b = &fx["baseline"];
    let x = sig(b["n"].as_u64().unwrap() as usize);
    let mut d = x.clone();
    let m = demean(&mut d);
    assert!((m - b["mean"].as_f64().unwrap()).abs() < 1e-14);
    assert!(max_rel_err(&d, &f64s(&b["demean"])) < 1e-12);
    let mut l = x.clone();
    detrend_linear(&mut l);
    assert!(max_rel_err(&l, &f64s(&b["detrend"])) < 1e-12);
}

#[test]
fn resample_and_decimate2_match_go() {
    let fx = fixture("gdms_dsp.json");
    for c in fx["resample"].as_array().unwrap() {
        let x = sig(c["n"].as_u64().unwrap() as usize);
        let y = resample(
            &x,
            c["fs_in"].as_f64().unwrap(),
            c["fs_out"].as_f64().unwrap(),
        );
        let e = max_rel_err(&y, &f64s(&c["y"]));
        eprintln!("resample {} → {}: {e:.1e}", c["fs_in"], c["fs_out"]);
        assert!(e < 1e-12, "{c}");
    }
    let d = &fx["decimate2"];
    let (y, off) = decimate2(&sig(d["n"].as_u64().unwrap() as usize));
    assert_eq!(off as u64, d["offset"].as_u64().unwrap());
    assert!(max_rel_err(&y, &f64s(&d["y"])) < 1e-12);
}

#[test]
fn wood_anderson_matches_go() {
    let fx = fixture("gdms_dsp.json");
    let w = &fx["wood_anderson"];
    let n = w["n"].as_u64().unwrap() as usize;
    let fs = w["fs"].as_f64().unwrap();
    let (scale, off) = (w["scale"].as_f64().unwrap(), w["offset"].as_f64().unwrap());
    let ground: Vec<f64> = sig(n).iter().map(|v| (v + off) * scale).collect();
    for c in w["cases"].as_array().unwrap() {
        let p = f64s(&c["pre_filt"]);
        let wa = WoodAnderson {
            taper_s: c["taper"].as_f64().unwrap(),
            pre_filt: Some([p[0], p[1], p[2], p[3]]),
            ..Default::default()
        };
        let input = if c["from_velocity"].as_bool().unwrap() {
            GroundMotion::Velocity
        } else {
            GroundMotion::Acceleration
        };
        let y = wood_anderson_mm(&ground, fs, input, &wa).unwrap();
        let metres: Vec<f64> = y.iter().map(|v| v / 1000.0).collect();
        let e = max_rel_err(&metres, &f64s(&c["y"]));
        eprintln!("wood-anderson {input:?}: {e:.1e}");
        assert!(e < 1e-12, "{input:?}: {e:.2e}");
    }
}

#[test]
fn remove_response_band_and_spectrum_match_go() {
    let fx = fixture("gdms_dsp.json");
    let r = &fx["remove_response"];
    let n = r["n"].as_u64().unwrap() as usize;
    let fs = r["fs"].as_f64().unwrap();
    let (scale, off) = (r["scale"].as_f64().unwrap(), r["offset"].as_f64().unwrap());
    let counts: Vec<f64> = sig(n).iter().map(|v| (v + off) * scale).collect();
    let cx = |v: &serde_json::Value| -> Vec<Complex64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|p| Complex64::new(p[0].as_f64().unwrap(), p[1].as_f64().unwrap()))
            .collect()
    };
    let (zeros, poles) = (cx(&r["zeros"]), cx(&r["poles"]));
    let (a0, sens) = (
        r["a0"].as_f64().unwrap(),
        r["sensitivity"].as_f64().unwrap(),
    );
    let h = |f: f64| {
        let s = Complex64::new(0.0, 2.0 * std::f64::consts::PI * f);
        let mut v = Complex64::new(a0, 0.0);
        for z in &zeros {
            v *= s - z;
        }
        for p in &poles {
            v /= s - p;
        }
        v * sens
    };
    for c in r["cases"].as_array().unwrap() {
        let input = if c["from_acceleration"].as_bool().unwrap() {
            GroundMotion::Acceleration
        } else {
            GroundMotion::Velocity
        };
        let output = if c["to_velocity"].as_bool().unwrap() {
            GroundMotion::Velocity
        } else {
            GroundMotion::Displacement
        };
        let p = f64s(&c["pre_filt"]);
        let y = remove_response_band(
            &counts,
            fs,
            h,
            input,
            output,
            [p[0], p[1], p[2], p[3]],
            c["taper"].as_f64().unwrap(),
        )
        .unwrap();
        let e = max_rel_err(&y, &f64s(&c["y"]));
        eprintln!("RemoveResponse {input:?} → {output:?}: {e:.1e}");
        assert!(e < 1e-12, "{input:?} → {output:?}: {e:.2e}");
    }
    let a = &fx["amplitude_spectrum"];
    let (amp, df) = amplitude_spectrum(
        &sig(a["n"].as_u64().unwrap() as usize),
        a["fs"].as_f64().unwrap(),
    );
    assert!((df - a["df"].as_f64().unwrap()).abs() < 1e-15);
    let e = max_rel_err(&amp, &f64s(&a["a"]));
    eprintln!("AmplitudeSpectrum: {e:.1e}");
    assert!(e < 1e-12);
}
