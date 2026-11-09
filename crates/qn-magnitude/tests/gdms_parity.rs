//! Parity with gdms-eq's magnitude code (fixture `gdms_magnitude.json`, made
//! by `fixtures/gen_gdms` from gdms-eq's `internal/{magnitude,moment,dsp,resp}`
//! sources unchanged; see `fixtures/README.md`).
//!
//! Tolerances: pure formulas and combinations 1e-12 (relative, or absolute
//! below 1); waveform measurements 1e-9 relative on amplitudes, SNRs,
//! spectra and magnitudes (Rust's FFT and libm against Go's radix-2 FFT and
//! math package); reasons, skip lists, bands, used flags and counts exactly.

mod common;

use common::{close, fixture, num, nums, sites, strs};
use qn_core::StationId;
use qn_magnitude::*;

fn ml_cfg(fx: &serde_json::Value) -> MlConfig {
    MlConfig {
        borehole_corr: num(&fx["ml_config"]["borehole_corr"]),
        ..Default::default()
    }
}

fn pd_cfg(fx: &serde_json::Value) -> PdConfig {
    PdConfig {
        borehole_corr: num(&fx["pd_config"]["borehole_corr"]),
        ..Default::default()
    }
}

#[test]
fn ml_per_instrument_and_band() {
    let fx = fixture("gdms_magnitude.json");
    let s = sites(&fx);
    let cfg = ml_cfg(&fx);
    for o in fx["ml_one"].as_array().unwrap() {
        let site =
            s.ml.iter()
                .find(|x| x.station.sta == o["station"].as_str().unwrap())
                .unwrap();
        let inst = site
            .instruments
            .iter()
            .find(|i| i.id == o["instrument"].as_str().unwrap())
            .unwrap();
        let band = o["band"].as_u64().unwrap() as usize;
        let reason = o["reason"].as_str().unwrap();
        match measure_ml_one(site, inst, band, &cfg) {
            Ok(m) => {
                assert_eq!(
                    reason, "",
                    "{} band {band}: Go failed with {reason:?}",
                    inst.id
                );
                assert!(
                    close(m.amp_n_mm, num(&o["amp_n"]), 1e-9),
                    "{} AN {} vs {}",
                    inst.id,
                    m.amp_n_mm,
                    num(&o["amp_n"])
                );
                assert!(close(m.amp_e_mm, num(&o["amp_e"]), 1e-9), "{} AE", inst.id);
                assert!(
                    close(m.snr, num(&o["snr"]), 1e-9),
                    "{} SNR {} vs {}",
                    inst.id,
                    m.snr,
                    num(&o["snr"])
                );
            }
            Err(why) => assert_eq!(why, reason, "{} band {band}", inst.id),
        }
    }
}

fn check_ml(r: &MlResult, want: &serde_json::Value, what: &str) {
    assert!(
        close(r.ml, num(&want["ml"]), 1e-9),
        "{what}: ML {} vs {}",
        r.ml,
        num(&want["ml"])
    );
    assert!(close(r.sd, num(&want["sd"]), 1e-9), "{what}: SD");
    assert_eq!(r.n as u64, want["n"].as_u64().unwrap(), "{what}: N");
    let ws = want["stations"].as_array().unwrap();
    assert_eq!(r.stations.len(), ws.len(), "{what}: stations");
    for (g, w) in r.stations.iter().zip(ws) {
        assert_eq!(g.station.sta, w["station"].as_str().unwrap());
        assert_eq!(g.instrument, w["instrument"].as_str().unwrap());
        assert_eq!(
            g.band as u64,
            w["band"].as_u64().unwrap(),
            "{what} {}",
            g.instrument
        );
        assert_eq!(g.borehole, w["borehole"].as_bool().unwrap());
        assert_eq!(
            g.used,
            w["used"].as_bool().unwrap(),
            "{what} {} used",
            g.instrument
        );
        assert!(
            close(g.ml, num(&w["ml"]), 1e-9),
            "{what} {}: {} vs {}",
            g.instrument,
            g.ml,
            num(&w["ml"])
        );
        assert!(
            close(g.amp_n_mm, num(&w["amp_n"]), 1e-9) && close(g.amp_e_mm, num(&w["amp_e"]), 1e-9)
        );
        assert!(close(g.delta_km, num(&w["delta"]), 1e-12) && close(g.r_km, num(&w["r"]), 1e-12));
    }
}

#[test]
fn ml_event_and_ml_star() {
    let fx = fixture("gdms_magnitude.json");
    let s = sites(&fx);
    let cfg = ml_cfg(&fx);
    let (depth, lat) = (num(&fx["origin"]["depth"]), 23.5);
    let r = measure_ml(&s.ml, depth, lat, &cfg);
    check_ml(&r, &fx["ml"], "ML");
    assert_eq!(r.skipped, strs(&fx["ml"]["skipped"]));
    let star = rescale(&r.stations, MlScale::Guan2020, depth, lat, &cfg);
    check_ml(&star, &fx["ml_star"], "ML*");
    eprintln!(
        "ML {:.4} (Go {:.4}), ML* {:.4}",
        r.ml,
        num(&fx["ml"]["ml"]),
        star.ml
    );
    // As a qn-core Magnitude.
    let m = r.to_magnitude().unwrap();
    assert_eq!(m.n_used(), r.n);
    let again = network_magnitude(
        qn_core::MagType::ML,
        &m.station_magnitudes,
        &NetworkRule::gdms_ml(),
    )
    .unwrap();
    assert!((again.value - r.ml).abs() < 1e-12);
}

#[test]
fn pd_per_instrument_and_event() {
    let fx = fixture("gdms_magnitude.json");
    let s = sites(&fx);
    let cfg = pd_cfg(&fx);
    for o in fx["pd_one"].as_array().unwrap() {
        let site =
            s.pd.iter()
                .find(|x| x.station.sta == o["station"].as_str().unwrap())
                .unwrap();
        let inst = site
            .instruments
            .iter()
            .find(|i| i.id == o["instrument"].as_str().unwrap())
            .unwrap();
        let reason = o["reason"].as_str().unwrap();
        match pd_one(site, inst, &cfg) {
            Ok(r) => {
                assert_eq!(reason, "", "{}: Go failed with {reason:?}", inst.id);
                assert!(
                    close(r.pd_cm, num(&o["pd"]), 1e-9),
                    "{} Pd {} vs {}",
                    inst.id,
                    r.pd_cm,
                    num(&o["pd"])
                );
                assert!(close(r.win_s, num(&o["win"]), 1e-12));
                assert!(close(r.snr, num(&o["snr"]), 1e-9), "{} SNR", inst.id);
                assert!(close(r.snr_d, num(&o["snr_d"]), 1e-9), "{} SNRd", inst.id);
            }
            Err(why) => assert_eq!(why, reason, "{}", inst.id),
        }
    }
    let r = measure_pd(&s.pd, &cfg);
    let w = &fx["pd"];
    assert!(
        close(r.m, num(&w["m"]), 1e-9),
        "Mpd {} vs {}",
        r.m,
        num(&w["m"])
    );
    assert_eq!(r.n as u64, w["n"].as_u64().unwrap());
    assert_eq!(r.skipped, strs(&w["skipped"]));
    let ws = w["stations"].as_array().unwrap();
    assert_eq!(r.stations.len(), ws.len());
    for (g, w) in r.stations.iter().zip(ws) {
        assert_eq!(g.instrument, w["instrument"].as_str().unwrap());
        assert_eq!(g.used, w["used"].as_bool().unwrap());
        assert!(
            close(g.m, num(&w["m"]), 1e-9),
            "{}: {} vs {}",
            g.instrument,
            g.m,
            num(&w["m"])
        );
    }
    eprintln!("Mpd {:.4} (Go {:.4})", r.m, num(&w["m"]));
}

#[test]
fn mw_spectra_fit_and_event() {
    let fx = fixture("gdms_magnitude.json");
    let s = sites(&fx);
    let cfg = MwConfig::default();
    let mut go_specs = Vec::new();
    for o in fx["mw_spectra"].as_array().unwrap() {
        let site =
            s.mw.iter()
                .find(|x| x.station.sta == o["station"].as_str().unwrap())
                .unwrap();
        let inst = site
            .instruments
            .iter()
            .find(|i| i.id == o["instrument"].as_str().unwrap())
            .unwrap();
        let reason = o["reason"].as_str().unwrap();
        match station_spectrum(site, inst, &cfg) {
            Ok(sp) => {
                assert_eq!(reason, "", "{}: Go failed with {reason:?}", inst.id);
                let (f, a) = (nums(&o["f"]), nums(&o["a"]));
                assert_eq!(sp.f.len(), f.len(), "{} bins", inst.id);
                for k in 0..f.len() {
                    assert!(close(sp.f[k], f[k], 1e-12), "{} f[{k}]", inst.id);
                    assert!(
                        (sp.a[k] - a[k]).abs() <= 1e-9 * a[k].abs(),
                        "{} a[{k}] {} vs {}",
                        inst.id,
                        sp.a[k],
                        a[k]
                    );
                }
                go_specs.push(DisplacementSpectrum {
                    station: site.station.clone(),
                    instrument: inst.id.clone(),
                    r_km: site.r_km,
                    f,
                    a,
                });
            }
            Err(why) => assert_eq!(why, reason, "{}", inst.id),
        }
    }
    let w = &fx["mw"];
    let r = measure_mw(&s.mw, &cfg);
    // The tail alone on Go's own spectra (first usable per station, as Measure takes them).
    let mut seen = std::collections::BTreeSet::new();
    let firsts: Vec<DisplacementSpectrum> = go_specs
        .into_iter()
        .filter(|sp| sp.r_km <= cfg.max_r && seen.insert(sp.station.clone()))
        .collect();
    let mut tail = fit_event(&firsts, &cfg, 3.5);
    apply_large_event_correction(&mut tail, &cfg);
    for (what, g) in [("measure_mw", &r), ("fit_event", &tail)] {
        assert!(
            close(g.mw, num(&w["mw"]), 1e-9),
            "{what}: Mw {} vs {}",
            g.mw,
            num(&w["mw"])
        );
        assert!(close(g.mw_spectral, num(&w["mw_spectral"]), 1e-9), "{what}");
        assert!(
            close(g.fc, num(&w["fc"]), 1e-12),
            "{what}: fc {} vs {}",
            g.fc,
            num(&w["fc"])
        );
        assert!(close(g.m0, num(&w["m0"]), 1e-8), "{what}: M0");
        assert_eq!(g.n as u64, w["n"].as_u64().unwrap());
        let ws = w["stations"].as_array().unwrap();
        assert_eq!(g.stations.len(), ws.len());
        for (a, b) in g.stations.iter().zip(ws) {
            assert_eq!(a.instrument, b["instrument"].as_str().unwrap());
            assert!(close(a.mw, num(&b["mw"]), 1e-9), "{what} {}", a.instrument);
            assert!((a.omega0 - num(&b["omega0"])).abs() <= 1e-9 * num(&b["omega0"]));
            assert!(close(a.t_star, num(&b["tstar"]), 1e-9));
            assert!(close(a.f_lo, num(&b["f_lo"]), 1e-12) && close(a.f_hi, num(&b["f_hi"]), 1e-12));
        }
    }
    assert_eq!(r.skipped, strs(&w["skipped"]));
    eprintln!("Mw {:.4} (Go {:.4}), fc {:.3}", r.mw, num(&w["mw"]), r.fc);
}

#[test]
fn formulas_match_go() {
    let fx = fixture("gdms_magnitude.json");
    let f = &fx["formulas"];
    for row in f["scales"].as_array().unwrap() {
        let v = nums(row);
        assert!(
            close(shin1993(v[0], v[1], v[2], v[3]), v[4], 1e-12),
            "shin {v:?}"
        );
        assert!(
            close(guan2020(v[0], v[1], v[2], v[3]), v[5], 1e-12),
            "guan {v:?}"
        );
    }
    let reading = |m: f64| StationMl {
        station: StationId::new("TW", "A"),
        instrument: "A.10.HH".into(),
        borehole: false,
        band: 0,
        delta_km: 10.0,
        r_km: 10.0,
        amp_n_mm: 1.0,
        amp_e_mm: 1.0,
        snr: 10.0,
        ml: m,
        used: false,
    };
    for c in f["combine_ml"].as_array().unwrap() {
        let r = combine_ml(nums(&c["ml"]).into_iter().map(reading).collect(), 0.5);
        assert!(close(r.ml, num(&c["value"]), 1e-12), "{c}");
        assert!(close(r.sd, num(&c["sd"]), 1e-12), "{c}");
        assert_eq!(r.n as u64, c["n"].as_u64().unwrap());
        let used: Vec<bool> = c["used"]
            .as_array()
            .map(|a| a.iter().map(|b| b.as_bool().unwrap()).collect())
            .unwrap_or_default();
        assert_eq!(r.stations.iter().map(|s| s.used).collect::<Vec<_>>(), used);
    }
    let cfg = MlConfig {
        borehole_corr: 0.5,
        ..Default::default()
    };
    for row in f["on"].as_array().unwrap() {
        let v = nums(row);
        let m = StationMl {
            amp_n_mm: v[0],
            amp_e_mm: v[1],
            delta_km: v[2],
            r_km: v[3],
            borehole: v[5] == 1.0,
            ..reading(0.0)
        };
        assert!(
            close(m.on(MlScale::Shin1993, v[4], 24.0, &cfg), v[6], 1e-12),
            "on {v:?}"
        );
        assert!(
            close(m.on(MlScale::Guan2020, v[4], 24.0, &cfg), v[7], 1e-12),
            "on {v:?}"
        );
    }
    for c in f["combine_pd"].as_array().unwrap() {
        let mut r = PdResult {
            m: 0.0,
            n: 0,
            stations: nums(&c["m"])
                .into_iter()
                .map(|m| PdReading {
                    station: StationId::new("TW", "A"),
                    instrument: String::new(),
                    borehole: false,
                    r_km: 1.0,
                    pd_cm: 1.0,
                    win_s: 3.0,
                    snr: 1.0,
                    snr_d: 1.0,
                    m,
                    used: false,
                })
                .collect(),
            skipped: vec![],
        };
        combine_pd(&mut r, c["min"].as_u64().unwrap() as usize, 0.5);
        assert!(close(r.m, num(&c["value"]), 1e-12), "{c}");
        assert_eq!(r.n as u64, c["n"].as_u64().unwrap(), "{c}");
    }
    for row in f["mpd"].as_array().unwrap() {
        let v = nums(row);
        assert!(close(mpd_of(v[0], v[1]), v[2], 1e-12));
    }
    let sets: [&[f64]; 4] = [&[1.0], &[3.0, 1.0, 2.0], &[4.0, 1.0, 3.0, 2.0], &[]];
    for (x, row) in sets.iter().zip(f["median"].as_array().unwrap()) {
        let v = nums(row);
        assert!(close(median(x), v[1], 1e-15));
        if !v[0].is_nan() {
            assert!(close(median(x), v[0], 1e-15));
        }
    }
    for row in f["spreading"].as_array().unwrap() {
        let v = nums(row);
        assert!(
            (spreading(v[0]) - v[1]).abs() <= 1e-15 * v[1],
            "spreading {v:?}"
        );
    }
    for c in f["fit_station"].as_array().unwrap() {
        let ft = fit_station(&nums(&c["f"]), &nums(&c["a"]), num(&c["fc"]));
        assert!((ft.omega0 - num(&c["omega0"])).abs() <= 1e-12 * num(&c["omega0"]));
        assert!(close(ft.t_star, num(&c["tstar"]), 1e-12));
        assert!(close(ft.cost, num(&c["cost"]), 1e-9));
    }
}
