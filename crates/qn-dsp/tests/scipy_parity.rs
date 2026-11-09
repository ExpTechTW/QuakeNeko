//! Parity with scipy / numpy / ObsPy (fixture `scipy_obspy.json`, made by
//! `fixtures/gen_scipy.py`; see `fixtures/README.md`).
//!
//! Tolerances: filter design coefficients 1e-9 relative to the section's
//! largest coefficient; filter outputs, windows, tapers, integrals and Welch
//! 1e-9 relative to the reference's peak; spectrogram 1e-4 dB (stored as
//! f32); response removal 1e-12 relative to the peak. Measured errors are
//! ~1e-15 throughout (the fixture is rounded to 15 digits).

mod common;

use common::{f64s, fixture, max_rel_err, rows, sig};
use num_complex::Complex64;
use qn_core::{Paz, ResponseUnits};
use qn_dsp::*;
use serde_json::Value;

fn band(btype: &str, f: &[f64]) -> Band {
    match btype {
        "lowpass" => Band::Lowpass(f[0]),
        "highpass" => Band::Highpass(f[0]),
        "bandpass" => Band::Bandpass(f[0], f[1]),
        "bandstop" => Band::Bandstop(f[0], f[1]),
        other => panic!("{other}"),
    }
}

fn case_sos(c: &Value) -> Vec<Sos> {
    let order = c["order"].as_u64().unwrap() as usize;
    let fs = c["fs"].as_f64().unwrap();
    butter(
        order,
        band(c["btype"].as_str().unwrap(), &f64s(&c["f"])),
        fs,
    )
    .unwrap()
}

#[test]
fn butter_matches_scipy() {
    let fx = fixture("scipy_obspy.json");
    let mut worst = 0.0f64;
    for c in fx["butter"].as_array().unwrap() {
        let got = case_sos(c);
        let want = rows(&c["sos"]);
        assert_eq!(got.len(), want.len(), "{c}");
        if c["tie"].as_bool() == Some(true) {
            // Ambiguous pairing: the cascades must still be the same filter.
            let want: Vec<Sos> = want.iter().map(|r| Sos::from_row(*r)).collect();
            let fs = c["fs"].as_f64().unwrap();
            for k in 0..=100 {
                let f = 0.999 * fs / 2.0 * k as f64 / 100.0;
                let (a, b) = (sos_response(&got, f, fs), sos_response(&want, f, fs));
                assert!(
                    (a - b).norm() < 1e-9,
                    "tie case {}: H({f}) {a} vs {b}",
                    c["order"]
                );
            }
            continue;
        }
        for (g, w) in got.iter().zip(&want) {
            let g = g.to_row();
            let scale_b = w[..3].iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let scale_a = w[3..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
            for k in 0..6 {
                let scale = if k < 3 { scale_b } else { scale_a };
                let e = (g[k] - w[k]).abs() / scale;
                worst = worst.max(e);
                assert!(
                    e < 1e-9,
                    "order {} {} {:?} fs {}: coef {k} {} vs {}",
                    c["order"],
                    c["btype"],
                    c["f"],
                    c["fs"],
                    g[k],
                    w[k]
                );
            }
        }
    }
    eprintln!("butter: worst relative coefficient error {worst:.2e}");
}

#[test]
fn filtering_matches_scipy() {
    let fx = fixture("scipy_obspy.json");
    let n = fx["filters"]["n"].as_u64().unwrap() as usize;
    let x = sig(n);
    for c in fx["filters"]["cases"].as_array().unwrap() {
        let sos = case_sos(c);
        let zi = sosfilt_zi(&sos);
        let want_zi = f64s(&Value::Array(
            c["zi"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|r| r.as_array().unwrap().clone())
                .collect(),
        ));
        let got_zi: Vec<f64> = zi.iter().flat_map(|z| z.to_vec()).collect();
        assert!(max_rel_err(&got_zi, &want_zi) < 1e-9, "zi {c}");

        let mut y = x.clone();
        sosfilt(&sos, &mut y);
        let e1 = max_rel_err(&y, &f64s(&c["sosfilt"]));
        let mut y = x.clone();
        sosfiltfilt(&sos, &mut y).unwrap();
        let e2 = max_rel_err(&y, &f64s(&c["sosfiltfilt"]));
        eprintln!(
            "{} {}: sosfilt {e1:.1e} sosfiltfilt {e2:.1e}",
            c["order"], c["btype"]
        );
        assert!(
            e1 < 1e-9 && e2 < 1e-9,
            "{} {}: sosfilt {e1:.2e} sosfiltfilt {e2:.2e}",
            c["order"],
            c["btype"]
        );
        if let Some(w) = c.get("sosfilt_zi_x0") {
            let mut y = x.clone();
            let mut z: Vec<[f64; 2]> = zi.iter().map(|z| [z[0] * x[0], z[1] * x[0]]).collect();
            sosfilt_with_state(&sos, &mut y, &mut z);
            assert!(max_rel_err(&y, &f64s(w)) < 1e-9);
            // gdms-eq's steady start is the same thing.
            let mut s = x.clone();
            sosfilt_steady(&sos, &mut s);
            assert!(max_rel_err(&s, &f64s(w)) < 1e-9);
            let mut y = x.clone();
            sosfiltfilt_padlen(&sos, &mut y, 10).unwrap();
            assert!(max_rel_err(&y, &f64s(&c["sosfiltfilt_pad10"])) < 1e-9);
        }
    }
}

#[test]
fn windows_and_tapers_match() {
    let fx = fixture("scipy_obspy.json");
    for w in fx["windows"].as_array().unwrap() {
        let win = match w["name"].as_str().unwrap() {
            "rectangular" => Window::Rectangular,
            "hann" => Window::Hann,
            "hamming" => Window::Hamming,
            "blackman" => Window::Blackman,
            "tukey0.25" => Window::Tukey(0.25),
            "tukey0.5" => Window::Tukey(0.5),
            o => panic!("{o}"),
        };
        assert!(
            max_rel_err(&win.coefficients(16, true), &f64s(&w["periodic16"])) < 1e-9,
            "{win:?}"
        );
        assert!(
            max_rel_err(&win.coefficients(15, false), &f64s(&w["symmetric15"])) < 1e-9,
            "{win:?}"
        );
    }
    for t in fx["taper"].as_array().unwrap() {
        let n = t["n"].as_u64().unwrap() as usize;
        let kind = if t["kind"] == "hann" {
            TaperKind::Hann
        } else {
            TaperKind::Cosine
        };
        let mut x = vec![1.0; n];
        taper(&mut x, t["p"].as_f64().unwrap(), kind);
        assert!(max_rel_err(&x, &f64s(&t["w"])) < 1e-9, "{t}");
    }
    for t in fx["cosine_taper"].as_array().unwrap() {
        let w = cosine_taper(
            t["n"].as_u64().unwrap() as usize,
            t["p"].as_f64().unwrap(),
            t["halfcosine"].as_bool().unwrap(),
            t["sactaper"].as_bool().unwrap(),
        );
        assert!(max_rel_err(&w, &f64s(&t["w"])) < 1e-9, "{t}");
    }
}

#[test]
fn calculus_matches_numpy() {
    let fx = fixture("scipy_obspy.json");
    let c = &fx["calculus"];
    let x = sig(c["n"].as_u64().unwrap() as usize);
    let dt = c["dt"].as_f64().unwrap();
    assert!(
        max_rel_err(
            &cumulative_trapezoid(&x, dt),
            &f64s(&c["cumulative_trapezoid"])
        ) < 1e-12
    );
    assert!(max_rel_err(&differentiate(&x, dt), &f64s(&c["gradient"])) < 1e-12);
}

#[test]
fn welch_and_spectrogram_match_scipy() {
    let fx = fixture("scipy_obspy.json");
    let w = &fx["welch"];
    let x = sig(w["n"].as_u64().unwrap() as usize);
    let fs = w["fs"].as_f64().unwrap();
    for c in w["cases"].as_array().unwrap() {
        let cfg = &c["cfg"];
        let wc = WelchConfig {
            nperseg: cfg["nperseg"].as_u64().unwrap() as usize,
            noverlap: cfg["noverlap"].as_u64().map(|v| v as usize),
            nfft: cfg["nfft"].as_u64().map(|v| v as usize),
            window: match cfg["window"].as_str().unwrap() {
                "hann" => Window::Hann,
                "hamming" => Window::Hamming,
                _ => Window::Tukey(0.25),
            },
            detrend: match &cfg["detrend"] {
                Value::Bool(false) => Detrend::None,
                v if v == "linear" => Detrend::Linear,
                _ => Detrend::Constant,
            },
            scaling: if cfg["scaling"] == "spectrum" {
                PsdScaling::Spectrum
            } else {
                PsdScaling::Density
            },
            average: if cfg["average"] == "median" {
                PsdAverage::Median
            } else {
                PsdAverage::Mean
            },
        };
        let p = welch(&x, fs, &wc).unwrap();
        assert!((p.df - c["df"].as_f64().unwrap()).abs() < 1e-12);
        let e = max_rel_err(&p.values, &f64s(&c["psd"]));
        eprintln!("welch {cfg}: {e:.1e}");
        assert!(e < 1e-9, "{cfg}: {e:.2e}");
    }
    let s = &fx["spectrogram"];
    let x = sig(s["n"].as_u64().unwrap() as usize);
    let cfg = SpectrogramConfig {
        nperseg: s["nperseg"].as_u64().unwrap() as usize,
        noverlap: s["noverlap"].as_u64().unwrap() as usize,
        nfft: None,
        window: Window::Hann,
        detrend: Detrend::Constant,
        floor_db: -400.0,
    };
    let sg = spectrogram(&x, 0.0, s["fs"].as_f64().unwrap(), &cfg).unwrap();
    let t = f64s(&s["t"]);
    let f = f64s(&s["f"]);
    assert_eq!(sg.n_times, t.len());
    assert_eq!(sg.n_freqs, f.len());
    for (i, ti) in t.iter().enumerate() {
        assert!((sg.time(i) - ti).abs() < 1e-9);
    }
    for (j, fj) in f.iter().enumerate() {
        assert!((sg.freq(j) - fj).abs() < 1e-9);
    }
    let want: Vec<f64> = s["db_time_freq"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(f64s)
        .collect();
    let worst = sg
        .power_db
        .iter()
        .zip(&want)
        .fold(0.0f64, |m, (a, b)| m.max((*a as f64 - b).abs()));
    // f32 storage: ~1e-5 dB resolution at these levels.
    assert!(worst < 1e-4, "spectrogram worst {worst:.2e} dB");
}

fn paz_from(c: &Value) -> Paz {
    let cx = |v: &Value| -> Vec<Complex64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|p| Complex64::new(p[0].as_f64().unwrap(), p[1].as_f64().unwrap()))
            .collect()
    };
    Paz {
        zeros: cx(&c["zeros"]),
        poles: cx(&c["poles"]),
        normalization: c["a0"].as_f64().unwrap(),
        normalization_freq: 1.0,
        sensitivity: c["gain"].as_f64().unwrap(),
        sensitivity_freq: 1.0,
        input_units: ResponseUnits::from_seed(c["units"].as_str().unwrap()),
        hertz: c["hertz"].as_bool().unwrap(),
    }
}

#[test]
fn remove_response_matches_obspy() {
    let fx = fixture("scipy_obspy.json");
    for pair in fx["npts2nfft"].as_array().unwrap() {
        assert_eq!(
            npts2nfft(pair[0].as_u64().unwrap() as usize),
            pair[1].as_u64().unwrap() as usize,
            "{pair}"
        );
    }
    let r = &fx["remove_response"];
    let n = r["n"].as_u64().unwrap() as usize;
    let fs = r["fs"].as_f64().unwrap();
    let scale = r["counts_scale"].as_f64().unwrap();
    let off = r["counts_offset"].as_f64().unwrap();
    let counts: Vec<f64> = sig(n).iter().map(|v| scale * (v + off)).collect();
    let pazs: Vec<(String, Paz)> = r["paz"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap().to_string(), paz_from(p)))
        .collect();
    for c in r["cases"].as_array().unwrap() {
        let paz = &pazs.iter().find(|(n, _)| c["paz"] == n.as_str()).unwrap().1;
        let opts = RemoveResponseOptions {
            output: match c["output"].as_str().unwrap() {
                "DISP" => GroundMotion::Displacement,
                "VEL" => GroundMotion::Velocity,
                _ => GroundMotion::Acceleration,
            },
            water_level_db: c["water_level"].as_f64(),
            pre_filt: c["pre_filt"].as_array().map(|p| {
                let p = f64s(&Value::Array(p.clone()));
                [p[0], p[1], p[2], p[3]]
            }),
            ..Default::default()
        };
        let y = remove_response(&counts, fs, paz, &opts).unwrap();
        let e = max_rel_err(&y, &f64s(&c["y"]));
        eprintln!(
            "remove_response {} {} wl {}: {e:.1e}",
            c["paz"], c["output"], c["water_level"]
        );
        assert!(
            e < 1e-12,
            "{} {} wl {}: {e:.2e}",
            c["paz"],
            c["output"],
            c["water_level"]
        );
    }
}
