//! Diagnosis scaffolding, not product code: the 2026-07-28 Kumamoto M6.8
//! (USGS us6000tgb9) JMA strong-motion records through the desk, and the
//! near-field Mw path station by station.
//!
//! `kumamoto_flags_and_headline` pins the lower bound, the
//! possibly-inaccurate warnings and the headline the desk gives it.
//!
//! `kumamoto_imported_desk_mww` needs no folder: an imported-files desk of
//! public records with 加入全球測站 measures Mww (the network: EarthScope
//! FDSN and IRIS Syngine).
//!
//! `QN_DIAG_DIR`: the folder of `*_acc.csv`; `QN_DIAG_OUT`: where the
//! dumps go (and `picks_1.tsv` is read from). Run with
//! `cargo test -p qn-engine --test kumamoto_mw_diag -- --ignored --nocapture --test-threads 1`.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use qn_core::traveltime::{Receiver as Rcv, Source, TravelTimeModel};
use qn_core::{Epoch, Event, Hypocenter, Nslc, Origin, Phase, Pick, Station, Trace, geo};
use qn_dsp::{Band, amplitude_spectrum, butter, sosfiltfilt};
use qn_engine::{
    Engine, EngineClock, EngineCommand, EngineConfig, EngineEvent, EventView, ManualClock,
};
use qn_magnitude::{
    DisplacementSpectrum, Instrument3C, MagnitudeConfig, MagnitudeInput, MwConfig, MwSite,
    compute_report, cut, fit_event, group_instruments, large_event_corrected, station_spectrum,
};
use qn_pipeline::magnitude::{
    BoundReason, MagnitudeTravelTimes, add_warnings, compute_magnitudes_full, headline_magnitude,
    magnitude_flags, magnitude_report,
};
use qn_pipeline::models::{ModelChoice, ModelRegistry};
use qn_velocity::{BundledModel, Role};

/// The user's event #1 (JMA2001, 51 P / 9 S, with global stations):
/// 2026-07-28 07:27:15.786 UTC, 32.6379 N 130.6606 E, 8.7 km.
const ORIGIN1: Hypocenter = Hypocenter {
    time: 1_785_223_635.786,
    lat: 32.6379,
    lon: 130.6606,
    depth_km: 8.7,
};

fn dir() -> Option<PathBuf> {
    std::env::var_os("QN_DIAG_DIR").map(PathBuf::from)
}

fn out_dir() -> PathBuf {
    let p = std::env::var_os("QN_DIAG_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&p).expect("out dir");
    p
}

fn csv_paths(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with("_acc.csv"))
        .collect();
    v.sort();
    v
}

fn read_folder(dir: &Path) -> (Vec<Station>, Vec<Trace>) {
    let (mut stations, mut traces) = (Vec::new(), Vec::new());
    for path in csv_paths(dir) {
        let bytes = std::fs::read(&path).expect("readable");
        let l = qn_engine::waveform_io::read_waveform_file(&path, &bytes)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        stations.extend(l.stations);
        traces.extend(l.traces);
    }
    (stations, traces)
}

fn utc(t: Epoch) -> String {
    let s = t.floor();
    let ms = ((t - s) * 1000.0).round() as i64;
    let dt = chrono::DateTime::from_timestamp(s as i64, 0).expect("time");
    format!("{}.{:03}", dt.format("%H:%M:%S"), ms)
}

// ------------------------------------------------------------ desk run

fn wait_view(
    rx: &Receiver<EngineEvent>,
    timeout: Duration,
    mut ready: impl FnMut(&EventView) -> bool,
) -> Option<EventView> {
    let deadline = Instant::now() + timeout;
    let mut last_note = Instant::now();
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(EngineEvent::EventChanged(view)) => {
                if last_note.elapsed() > Duration::from_secs(20) {
                    eprintln!(
                        "  .. pending {:?} measuring {:?} picks {} events {}",
                        view.pending,
                        view.measuring.as_ref().map(|p| p.stage.clone()),
                        view.picks.len(),
                        view.events.len()
                    );
                    last_note = Instant::now();
                }
                if ready(&view) {
                    return Some(*view);
                }
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    None
}

fn print_view(v: &EventView) {
    println!("events:");
    for e in &v.events {
        println!(
            "  #{} {} lat {:?} lon {:?} dep {:?} mag {:?} picks {} sta {} q {:?} located {}",
            e.number,
            e.time.map(utc).unwrap_or_default(),
            e.lat,
            e.lon,
            e.depth_km,
            e.magnitude.as_ref().map(|m| m.value),
            e.n_picks,
            e.n_stations,
            e.quality,
            e.located
        );
    }
    if let Some(o) = &v.origin {
        println!(
            "current {} origin {} {:?} {:?} {:?} rms {:?} gap {:?} q {} nP {} nS {} model {}",
            v.current_id,
            o.time.map(utc).unwrap_or_default(),
            o.lat,
            o.lon,
            o.depth_km,
            o.rms,
            o.gap_deg,
            o.quality,
            o.n_p,
            o.n_s,
            o.velocity_model
        );
    }
    for m in &v.magnitudes {
        println!(
            "  {:<6} {:?} ±{:?} n {} lower_bound {} reason {:?}",
            m.mag_type, m.value, m.uncertainty, m.n_used, m.lower_bound, m.bound_reason
        );
    }
    for d in &v.magnitude_diagnostics {
        println!("  {:<6} not read: {} {:?}", d.mag_type, d.reason, d.detail);
    }
}

/// Import, auto-pick (associate, locate) through the engine's commands, as
/// the review desk does; no global stations. Dumps the event list and the
/// picks.
#[test]
#[ignore = "diagnosis: needs QN_DIAG_DIR"]
fn desk_run() {
    let Some(dir) = dir() else { return };
    let out = out_dir();
    let paths = csv_paths(&dir);
    let data_dir = out.join("engine_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let cfg = EngineConfig {
        tick: Duration::from_millis(20),
        offline: true,
        catalog_url: Some("http://127.0.0.1:1".into()),
        data_dir: Some(data_dir),
        events_dir: None,
        magnitude_settle: Duration::ZERO,
        magnitude_relocate_settle: Duration::ZERO,
        ..EngineConfig::default()
    };
    let clock = Arc::new(ManualClock::new(ORIGIN1.time + 86_400.0));
    let eng = Engine::spawn(cfg, clock as Arc<dyn EngineClock>);
    let rx = eng.events();
    eng.send(EngineCommand::LoadMseed {
        paths,
        append: false,
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut loaded = None;
    while Instant::now() < deadline && loaded.is_none() {
        if let Ok(EngineEvent::MseedLoaded(v)) = rx.recv_timeout(Duration::from_millis(50)) {
            loaded = Some(v);
        }
    }
    let loaded = loaded.expect("MseedLoaded");
    println!(
        "loaded {} files, {} channels, {} .. {}",
        loaded.files.len(),
        loaded.channels.len(),
        utc(loaded.t0),
        utc(loaded.t1)
    );
    let verticals: Vec<Nslc> = loaded
        .channels
        .iter()
        .filter(|n| n.is_vertical())
        .cloned()
        .collect();
    let t_start = Instant::now();
    eng.send(EngineCommand::AutoPick {
        channels: verticals,
        t0: loaded.t0,
        t1: loaded.t1,
    })
    .unwrap();
    let picked = wait_view(&rx, Duration::from_secs(1800), |v| {
        v.pending.is_none() && v.associated.is_some() && v.measuring.is_none()
    })
    .expect("auto-pick view");
    println!("auto-pick took {:.0} s", t_start.elapsed().as_secs_f64());
    print_view(&picked);

    // Every pick, for the per-station tables.
    let mut f = std::fs::File::create(out.join("all_picks.tsv")).unwrap();
    for p in picked.picks.iter().chain(&picked.other_picks) {
        writeln!(
            f,
            "{}\t{}\t{}\t{:.3}\t{}\t{:?}",
            p.event_id.clone().unwrap_or_default(),
            p.nslc,
            p.phase,
            p.time,
            p.method,
            p.probability
        )
        .unwrap();
    }
    let ids: Vec<(usize, String)> = picked
        .events
        .iter()
        .map(|e| (e.number, e.id.clone()))
        .collect();
    let mut f = std::fs::File::create(out.join("events.tsv")).unwrap();
    for e in &picked.events {
        writeln!(
            f,
            "{}\t{}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{}\t{}",
            e.number,
            e.id,
            e.time,
            e.lat,
            e.lon,
            e.depth_km,
            e.magnitude.as_ref().map(|m| m.value),
            e.n_picks,
            e.n_stations
        )
        .unwrap();
    }
    // Each event made current, as the desk lists it, relocated by the
    // desk's Locate job (the chosen Taiwan model; the desk keeps another
    // region's model or AK135), with its magnitudes.
    let mut current = picked.current_id.clone();
    for (number, id) in ids {
        if current != id {
            eng.send(EngineCommand::SelectEvent { id: id.clone() })
                .unwrap();
            if wait_view(&rx, Duration::from_secs(120), |v| {
                v.current_id == id && v.pending.is_none()
            })
            .is_none()
            {
                println!("#{number}: not selected");
                continue;
            }
            current = id.clone();
        }
        eng.send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: true,
        })
        .unwrap();
        let mut saw_locating = false;
        let Some(v) = wait_view(&rx, Duration::from_secs(900), |v| {
            saw_locating |= v.pending.as_deref() == Some("locating");
            saw_locating
                && v.current_id == id
                && v.pending.is_none()
                && v.measuring.is_none()
                && (!v.magnitudes.is_empty() || !v.magnitude_diagnostics.is_empty())
        }) else {
            println!("#{number}: no settled view");
            continue;
        };
        println!("==== event #{number} ({id}) after the desk's Locate");
        print_view(&v);
        let mut f = std::fs::File::create(out.join(format!("picks_{number}.tsv"))).unwrap();
        for p in &v.picks {
            writeln!(f, "{}\t{}\t{:.3}", p.nslc, p.phase, p.time).unwrap();
        }
        std::fs::write(
            out.join(format!("view_{number}.json")),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .unwrap();
    }
    eng.shutdown();
}

// ------------------------------------------------------------ Mw path

fn velocity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
}

fn origin_from_env() -> Hypocenter {
    match std::env::var("QN_DIAG_ORIGIN") {
        Ok(s) => {
            let v: Vec<f64> = s.split(',').map(|x| x.trim().parse().unwrap()).collect();
            Hypocenter {
                time: v[0],
                lat: v[1],
                lon: v[2],
                depth_km: v[3],
            }
        }
        Err(_) => ORIGIN1,
    }
}

/// The picks of event #1 from `desk_run` (`picks_1.tsv`), else a P pick at
/// every station.
fn picks_for(
    stations: &[Station],
    out: &Path,
    tt: &dyn TravelTimeModel,
    h: &Hypocenter,
) -> Vec<Pick> {
    let file = std::env::var_os("QN_DIAG_PICKS")
        .map(PathBuf::from)
        .unwrap_or_else(|| out.join("picks_1.tsv"));
    if let Ok(text) = std::fs::read_to_string(&file) {
        let picks: Vec<Pick> = text
            .lines()
            .filter_map(|l| {
                let c: Vec<&str> = l.split('\t').collect();
                let nslc = Nslc::parse(c.first()?)?;
                let phase = match *c.get(1)? {
                    "P" => Phase::P,
                    "S" => Phase::S,
                    _ => return None,
                };
                Some(Pick::manual(nslc, phase, c.get(2)?.parse().ok()?))
            })
            .collect();
        println!("{} picks from {}", picks.len(), file.display());
        return picks;
    }
    println!("no picks file: a P pick at every station");
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    stations
        .iter()
        .filter_map(|s| {
            let rcv = Rcv {
                id: s.id.to_string(),
                lat: s.lat,
                lon: s.lon,
                elev_km: s.elev_km(),
            };
            let tp = tt.travel_time(Phase::P, &src, &rcv)?.time;
            Some(Pick::manual(
                Nslc::new(&s.id.net, &s.id.sta, "", "HNZ"),
                Phase::P,
                h.time + tp,
            ))
        })
        .collect()
}

/// Spectra with a 5 % Tukey taper instead of the full Hann window
/// (`amplitude_spectrum` on the window embedded in zeros three times as
/// long: the Hann weight over the middle third is 1.5–2, mean 1.827).
static BOXCAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn boxcar_spectrum(x: &[f64], fs: f64) -> (Vec<f64>, f64) {
    let n = x.len();
    let mean = x.iter().sum::<f64>() / n.max(1) as f64;
    let m = ((0.05 * n as f64) as usize).max(1);
    let mut y = vec![0.0; 3 * n];
    for (i, v) in x.iter().enumerate() {
        let w = if i < m {
            0.5 * (1.0 - (PI * i as f64 / m as f64).cos())
        } else if i >= n - m {
            0.5 * (1.0 - (PI * (n - 1 - i) as f64 / m as f64).cos())
        } else {
            1.0
        };
        y[n + i] = (v - mean) * w;
    }
    let (a, df) = amplitude_spectrum(&y, fs);
    (a.into_iter().map(|v| v / 1.827).collect(), df)
}

/// `station_spectrum` with the window length and the lowest frequency free
/// (`win`: `None` = production `min(max(5, 1.5·(S−P)), 20)`), and the
/// window start offset from S (`lead`, production 1 s).
fn spectrum_custom(
    site: &MwSite<'_>,
    instr: &Instrument3C,
    cfg: &MwConfig,
    win: Option<f64>,
    lead: f64,
) -> Result<DisplacementSpectrum, String> {
    let cfg = cfg.with_defaults();
    let sp = site.ts - site.tp;
    let win = win.unwrap_or_else(|| 5f64.max(1.5 * sp).min(20.0));
    let sig_from = site.ts - lead;
    let sig_to = sig_from + win;
    let noise_to = site.tp - 0.5;
    let mut noise_from = noise_to - win;
    let mut cuts = Vec::new();
    for c in [&instr.n, &instr.e] {
        let c = c.as_ref().ok_or("missing")?;
        cuts.push((cut(&c.trace, noise_from, sig_to), c.response.as_ref()));
    }
    if cuts
        .iter()
        .any(|(t, _)| t.data.iter().any(|v| !v.is_finite()) || t.end_exclusive() < sig_to - 0.01)
    {
        return Err("gaps or short record".into());
    }
    let seg_start = cuts
        .iter()
        .map(|(t, _)| t.start)
        .fold(f64::NEG_INFINITY, f64::max);
    if seg_start > noise_from {
        noise_from = seg_start;
    }
    if noise_to - noise_from < 2.0 {
        return Err("no noise window before P".into());
    }
    let mut xs = Vec::new();
    let mut spans = Vec::new();
    let mut fs = 0.0;
    for (tr, resp) in &cuts {
        let resp = resp.as_ref().ok_or("no RESP")?;
        fs = tr.rate;
        let x: Vec<f64> = tr
            .data
            .iter()
            .map(|&v| v as f64 / resp.sensitivity)
            .collect();
        let idx = |t: Epoch| ((t - tr.start) * fs) as isize;
        let window = |t0: Epoch, t1: Epoch| {
            let i0 = idx(t0).max(0) as usize;
            let i1 = (idx(t1).max(0) as usize).min(x.len());
            if i0 < i1 { i0..i1 } else { 0..0 }
        };
        spans.push((window(sig_from, sig_to), window(noise_from, noise_to)));
        xs.push(x);
    }
    let sig: Vec<&[f64]> = xs
        .iter()
        .zip(&spans)
        .map(|(x, s)| &x[s.0.clone()])
        .collect();
    let noi: Vec<&[f64]> = xs
        .iter()
        .zip(&spans)
        .map(|(x, s)| &x[s.1.clone()])
        .collect();
    let spec = |x: &[f64]| {
        if BOXCAR.load(std::sync::atomic::Ordering::Relaxed) {
            boxcar_spectrum(x, fs)
        } else {
            amplitude_spectrum(x, fs)
        }
    };
    let (s_n, df) = spec(sig[0]);
    let (s_e, _) = spec(sig[1]);
    let (n_n, dfn) = spec(noi[0]);
    let (n_e, _) = spec(noi[1]);
    let n_scale = (sig[0].len() as f64 / noi[0].len().max(1) as f64).sqrt();
    let n_len = n_n.len().min(n_e.len());
    let noise_at = |f: f64| -> f64 {
        let k = ((f / dfn).round() as usize).min(n_len - 1);
        n_scale * n_n[k].hypot(n_e[k])
    };
    let s_len = s_n.len().min(s_e.len());
    let mut out = DisplacementSpectrum {
        station: site.station.clone(),
        instrument: instr.id.clone(),
        r_km: site.r_km,
        f: vec![],
        a: vec![],
        window_s: win,
    };
    let end = (0.4 * fs).log10();
    let mut lf = cfg.f_min.log10();
    while lf <= end {
        let (f0, f1) = (10f64.powf(lf - 0.05), 10f64.powf(lf + 0.05));
        let (k0, k1) = ((f0 / df).ceil(), (f1 / df).floor());
        if k1 < k0 || k1 >= s_len as f64 {
            lf += 0.1;
            continue;
        }
        let (k0, k1) = (k0 as usize, k1 as usize);
        let (mut ss, mut nn) = (0.0, 0.0);
        for k in k0..=k1 {
            ss += s_n[k] * s_n[k] + s_e[k] * s_e[k];
            let v = noise_at(k as f64 * df);
            nn += v * v;
        }
        let f = 10f64.powf(lf);
        let cnt = (k1 - k0 + 1) as f64;
        let (mut amp, noise) = ((ss / cnt).sqrt(), (nn / cnt).sqrt());
        if noise > 0.0 && amp / noise < cfg.min_snr {
            if !out.f.is_empty() {
                break;
            }
            lf += 0.1;
            continue;
        }
        let w = 2.0 * PI * f;
        amp /= w * w;
        out.f.push(f);
        out.a.push(amp);
        lf += 0.1;
    }
    if out.f.len() < 4 || out.f[out.f.len() - 1] / out.f[0] < cfg.min_band {
        return Err(format!("band above noise {} bins", out.f.len()));
    }
    Ok(out)
}

/// Brune Ω₀ at a fixed corner for one spectrum (t* free as in fit_event).
fn omega0_at(sp: &DisplacementSpectrum, fc: f64) -> f64 {
    let n = sp.f.len();
    let xs: Vec<f64> =
        sp.f.iter()
            .map(|f| -PI * f * std::f64::consts::LOG10_E)
            .collect();
    let ys: Vec<f64> = (0..n)
        .map(|i| sp.a[i].log10() + (1.0 + (sp.f[i] / fc).powi(2)).log10())
        .collect();
    let nf = n as f64;
    let (sx, sy) = (xs.iter().sum::<f64>(), ys.iter().sum::<f64>());
    let sxx: f64 = xs.iter().map(|x| x * x).sum();
    let sxy: f64 = xs.iter().zip(&ys).map(|(x, y)| x * y).sum();
    let mut b = (nf * sxy - sx * sy) / (nf * sxx - sx * sx);
    if b.is_nan() || b < 0.0 {
        b = 0.0;
    }
    b = b.min(0.2);
    10f64.powf((sy - b * sx) / nf)
}

fn mw_of(omega0: f64, r_km: f64, cfg: &MwConfig, beta: f64) -> f64 {
    let g = qn_magnitude::spreading(r_km);
    let m0 = 4.0 * PI * cfg.rho * (beta * 1000.0).powi(3) * omega0
        / (g * cfg.radiation * cfg.free_surface);
    2.0 / 3.0 * (m0.log10() - 9.1)
}

fn median(v: &[f64]) -> f64 {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return f64::NAN;
    }
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        0.5 * (s[n / 2 - 1] + s[n / 2])
    }
}

/// Horizontal ground velocity (m/s), 0.05 Hz high-passed, of an instrument
/// over its whole record, and the start time.
fn horizontal_series(instr: &Instrument3C) -> Option<(Epoch, f64, Vec<f64>, Vec<f64>)> {
    let n = instr.n.as_ref()?;
    let e = instr.e.as_ref()?;
    let fs = n.trace.rate;
    let sens = n.response.as_ref()?.sensitivity;
    let len = n.trace.data.len().min(e.trace.data.len());
    let acc_n: Vec<f64> = n.trace.data[..len]
        .iter()
        .map(|&v| v as f64 / sens)
        .collect();
    let acc_e: Vec<f64> = e.trace.data[..len]
        .iter()
        .map(|&v| v as f64 / sens)
        .collect();
    Some((n.trace.start, fs, acc_n, acc_e))
}

fn velocity(acc: &[f64], fs: f64) -> Vec<f64> {
    let mut a = acc.to_vec();
    let m = a.iter().take(500).sum::<f64>() / a.len().clamp(1, 500) as f64;
    a.iter_mut().for_each(|v| *v -= m);
    let mut v = qn_dsp::cumulative_trapezoid(&a, 1.0 / fs);
    if let Ok(sos) = butter(2, Band::Highpass(0.05), fs) {
        let _ = sosfiltfilt(&sos, &mut v);
    }
    v
}

#[test]
#[ignore = "diagnosis: needs QN_DIAG_DIR"]
fn mw_diag() {
    let Some(dir) = dir() else { return };
    let out = out_dir();
    let (stations, traces) = read_folder(&dir);
    println!("{} stations, {} traces", stations.len(), traces.len());
    let h = origin_from_env();
    println!(
        "origin {} UTC {:.4} {:.4} {:.1} km",
        utc(h.time),
        h.lat,
        h.lon,
        h.depth_km
    );
    let registry = ModelRegistry::new(velocity_dir());
    let choice = ModelChoice::new(BundledModel::get("jma2001").expect("JMA2001 bundled"));
    let jma = registry.resolve(&choice).expect("JMA2001");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let tt = MagnitudeTravelTimes::new(
        Some(jma.layered.as_ref() as &dyn TravelTimeModel),
        Some(global.model.as_ref()),
        false,
    );
    let picks = picks_for(&stations, &out, &tt, &h);
    let event = Event {
        origin: Some(Origin {
            hypo: h,
            ..Default::default()
        }),
        picks,
        ..Default::default()
    };
    let cfg = MagnitudeConfig::default();

    // The desk's call.
    let outcome = compute_magnitudes_full(&event, &stations, &traces, Some(&tt), &[], &cfg, None);
    println!("desk magnitudes:");
    for m in &outcome.magnitudes {
        println!(
            "  {:<6} {:.2} ±{:.2} n {}",
            m.mag_type.to_string(),
            m.value,
            m.uncertainty,
            m.n_used()
        );
    }
    for q in &outcome.qualifiers {
        println!("  qualifier {q:?}");
    }
    for d in &outcome.diagnostics {
        println!("  {} not read: {} {:?}", d.mag_type, d.reason, d.detail);
    }

    // The report itself (no QC filter), for the per-station numbers.
    let input = MagnitudeInput {
        event: &event,
        stations: &stations,
        traces: &traces,
        travel_times: Some(&tt),
        later_events: &[],
    };
    let report = compute_report(&input, &cfg);
    let mw = report.mw.clone().expect("Mw configured");
    let mut mw_cfg = cfg.mw.clone().expect("mw cfg");
    let beta = {
        let src = Source {
            lat: h.lat,
            lon: h.lon,
            depth_km: h.depth_km,
        };
        let rcv = Rcv {
            id: String::new(),
            lat: h.lat,
            lon: h.lon,
            elev_km: 0.0,
        };
        let d = tt
            .travel_time(Phase::S, &src, &rcv)
            .map(|t| t.dtdz)
            .unwrap_or(f64::NAN);
        if d > 0.0 && d.is_finite() {
            1.0 / d
        } else {
            3.5
        }
    };
    mw_cfg.beta = Some(beta);
    println!(
        "Mw {:.3} (spectral {:.3}) fc {:.3} Hz n {} beta {:.3} km/s bound {:?}",
        mw.mw,
        mw.mw_spectral,
        mw.fc,
        mw.n,
        beta,
        mw.bound_reason()
    );
    for s in mw.skipped.iter().filter(|s| !s.contains("beyond")) {
        println!("  skipped {s}");
    }
    // Mj and Mpd station readings, with the record start.
    let rec_start: BTreeMap<String, Epoch> =
        traces
            .iter()
            .filter(|t| t.nslc.cha == "HNN")
            .fold(BTreeMap::new(), |mut m, t| {
                let e = m.entry(t.nslc.sta.clone()).or_insert(t.start);
                *e = e.min(t.start);
                m
            });
    let src0 = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let ts_of = |sta: &str| -> (f64, f64) {
        let Some(s) = stations.iter().find(|s| s.id.sta == sta) else {
            return (f64::NAN, f64::NAN);
        };
        let rcv = Rcv {
            id: s.id.to_string(),
            lat: s.lat,
            lon: s.lon,
            elev_km: s.elev_km(),
        };
        (
            tt.travel_time(Phase::P, &src0, &rcv)
                .map_or(f64::NAN, |t| h.time + t.time),
            tt.travel_time(Phase::S, &src0, &rcv)
                .map_or(f64::NAN, |t| h.time + t.time),
        )
    };
    if let Some(mj) = &report.mj {
        println!(
            "Mj {:.3} sd {:.3} n {} record_limited {}",
            mj.mj, mj.sd, mj.n, mj.record_limited
        );
        let mut v: Vec<_> = mj.stations.iter().collect();
        v.sort_by(|a, b| a.delta_km.total_cmp(&b.delta_km));
        for r in v {
            let (tp, ts) = ts_of(&r.station.sta);
            let r0 = rec_start.get(&r.station.sta).copied().unwrap_or(f64::NAN);
            println!(
                "  Mj {:<6} Δ {:>6.1} rec0-tp {:>7.1} rec0-ts {:>7.1} A {:>10.1} um mj {:.2} used {}",
                r.station.sta,
                r.delta_km,
                r0 - tp,
                r0 - ts,
                r.amp_n_um.hypot(r.amp_e_um),
                r.mj,
                r.used
            );
        }
        for s in &mj.skipped {
            println!("  Mj skipped {s}");
        }
    }
    if let Some(pd) = &report.mpd {
        println!("Mpd {:.3} n {} bound {:?}", pd.m, pd.n, pd.bound_reason());
        let mut v: Vec<_> = pd.stations.iter().collect();
        v.sort_by(|a, b| a.r_km.total_cmp(&b.r_km));
        for r in v {
            println!(
                "  Mpd {:<6} R {:>6.1} Pd {:.4} cm win {:.1} s snr {:.1} mpd {:.2} used {}",
                r.station.sta,
                r.r_km,
                r.pd_cm,
                r.win_s,
                r.snr,
                qn_magnitude::mpd_of(r.pd_cm, r.r_km),
                r.used
            );
        }
        for s in &pd.skipped {
            println!("  Mpd skipped {s}");
        }
    }

    // Per-station windows and coverage.
    let detected: BTreeSet<String> = event.picks.iter().map(|p| p.nslc.sta.clone()).collect();
    let groups = group_instruments(&stations, &traces, h.time, &cfg.borehole_locations);
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let fitted: BTreeMap<String, &qn_magnitude::MwStation> = mw
        .stations
        .iter()
        .map(|s| (s.station.sta.clone(), s))
        .collect();
    let mut f = std::fs::File::create(out.join("mw_stations.tsv")).unwrap();
    writeln!(
        f,
        "sta\tlat\tlon\tdelta\tr\trec0\trec1\ttp\tts\twin\tsig0\tsig1\tnoise_s\tcover\tpga_t\tpgv_t\tvel_frac_win\tvel_frac_by_end\tvel_d5\tvel_d95\tomega0\ttstar\tf_lo\tf_hi\tmw_sta"
    )
    .unwrap();
    println!(
        "{:<6} {:>6} {:>6} {:>9} {:>9} {:>9} {:>9} {:>5} {:>6} {:>6} {:>6} {:>6} {:>9} {:>5} {:>5} {:>5} {:>6}",
        "sta",
        "Δkm",
        "Rkm",
        "rec0",
        "tp",
        "ts",
        "pgv_t",
        "win",
        "vfrac",
        "d5",
        "d95",
        "noise",
        "Ω0",
        "flo",
        "fhi",
        "t*",
        "Mw"
    );
    let mut rows: Vec<(f64, String)> = Vec::new();
    for s in stations.iter().filter(|s| detected.contains(&s.id.sta)) {
        let delta = geo::distance_km(h.lat, h.lon, s.lat, s.lon);
        let r = geo::hypocentral_km(h.lat, h.lon, h.depth_km, s.lat, s.lon, s.elev_km());
        if r > 150.0 {
            continue;
        }
        let rcv = Rcv {
            id: s.id.to_string(),
            lat: s.lat,
            lon: s.lon,
            elev_km: s.elev_km(),
        };
        let (Some(p), Some(q)) = (
            tt.travel_time(Phase::P, &src, &rcv),
            tt.travel_time(Phase::S, &src, &rcv),
        ) else {
            continue;
        };
        let (tp, ts) = (h.time + p.time, h.time + q.time);
        let win = 5f64.max(1.5 * (ts - tp)).min(20.0);
        let (sig0, sig1) = (ts - 1.0, ts - 1.0 + win);
        let Some(instr) = groups.get(&s.id).and_then(|g| g.first()) else {
            continue;
        };
        let Some((rec0, fs, an, ae)) = horizontal_series(instr) else {
            continue;
        };
        let rec1 = rec0 + an.len() as f64 / fs;
        let noise_s = (tp - 0.5) - (tp - 0.5 - win).max(rec0);
        let cover = rec0 <= sig0 && rec1 >= sig1;
        let pga_i = an
            .iter()
            .zip(&ae)
            .map(|(a, b)| a.hypot(*b))
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|x| x.0)
            .unwrap_or(0);
        let vn = velocity(&an, fs);
        let ve = velocity(&ae, fs);
        let v2: Vec<f64> = vn.iter().zip(&ve).map(|(a, b)| a * a + b * b).collect();
        let pgv_i = v2
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|x| x.0)
            .unwrap_or(0);
        // Velocity energy from P onward: in the window, and its 5–95 % span.
        let ip = (((tp - rec0) * fs).max(0.0)) as usize;
        let i0 = (((sig0 - rec0) * fs).max(0.0)) as usize;
        let i1 = ((((sig1 - rec0) * fs).max(0.0)) as usize).min(v2.len());
        let total: f64 = v2[ip.min(v2.len())..].iter().sum();
        let in_win: f64 = v2[i0.min(v2.len())..i1].iter().sum();
        let by_end: f64 = v2[ip.min(v2.len())..i1.max(ip.min(v2.len()))].iter().sum();
        let mut acc = 0.0;
        let (mut d5, mut d95) = (f64::NAN, f64::NAN);
        for (i, v) in v2.iter().enumerate().skip(ip) {
            acc += v;
            if d5.is_nan() && acc >= 0.05 * total {
                d5 = rec0 + i as f64 / fs;
            }
            if d95.is_nan() && acc >= 0.95 * total {
                d95 = rec0 + i as f64 / fs;
                break;
            }
        }
        let fit = fitted.get(&s.id.sta);
        let line = format!(
            "{:<6} {:>6.1} {:>6.1} {:>9} {:>9} {:>9} {:>9} {:>5.1} {:>6.2} {:>6.1} {:>6.1} {:>6.1} {:>9.3e} {:>5.2} {:>5.2} {:>5.3} {:>6.2}",
            s.id.sta,
            delta,
            r,
            utc(rec0),
            utc(tp),
            utc(ts),
            utc(rec0 + pgv_i as f64 / fs),
            win,
            if total > 0.0 {
                in_win / total
            } else {
                f64::NAN
            },
            d5 - ts,
            d95 - ts,
            noise_s,
            fit.map_or(f64::NAN, |x| x.omega0),
            fit.map_or(f64::NAN, |x| x.f_lo),
            fit.map_or(f64::NAN, |x| x.f_hi),
            fit.map_or(f64::NAN, |x| x.t_star),
            fit.map_or(f64::NAN, |x| x.mw),
        );
        writeln!(
            f,
            "{}\t{:.4}\t{:.4}\t{:.2}\t{:.2}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.2}\t{:.3}\t{:.3}\t{:.2}\t{}\t{:.3}\t{:.3}\t{:.4}\t{:.4}\t{:.3}\t{:.3}\t{:.5e}\t{:.4}\t{:.3}\t{:.3}\t{:.3}",
            s.id.sta,
            s.lat,
            s.lon,
            delta,
            r,
            rec0,
            rec1,
            tp,
            ts,
            win,
            sig0,
            sig1,
            noise_s,
            cover,
            rec0 + pga_i as f64 / fs,
            rec0 + pgv_i as f64 / fs,
            if total > 0.0 { in_win / total } else { f64::NAN },
            if total > 0.0 { by_end / total } else { f64::NAN },
            d5,
            d95,
            fit.map_or(f64::NAN, |x| x.omega0),
            fit.map_or(f64::NAN, |x| x.t_star),
            fit.map_or(f64::NAN, |x| x.f_lo),
            fit.map_or(f64::NAN, |x| x.f_hi),
            fit.map_or(f64::NAN, |x| x.mw),
        )
        .unwrap();
        rows.push((delta, line));
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, l) in &rows {
        println!("{l}");
    }

    // Experiments: rebuild the sites the way compute_report does.
    let mut seen_sta = BTreeSet::new();
    let sites: Vec<(MwSite<'_>, f64)> = stations
        .iter()
        .filter(|s| detected.contains(&s.id.sta))
        .filter(|s| seen_sta.insert(s.id.sta.clone()))
        .filter_map(|s| {
            let r = geo::hypocentral_km(h.lat, h.lon, h.depth_km, s.lat, s.lon, s.elev_km());
            let rcv = Rcv {
                id: s.id.to_string(),
                lat: s.lat,
                lon: s.lon,
                elev_km: s.elev_km(),
            };
            let tp = h.time + tt.travel_time(Phase::P, &src, &rcv)?.time;
            let ts = h.time + tt.travel_time(Phase::S, &src, &rcv)?.time;
            Some((
                MwSite {
                    station: s.id.clone(),
                    instruments: groups.get(&s.id).map(|v| v.as_slice()).unwrap_or(&[]),
                    r_km: r,
                    tp,
                    ts,
                    until: None,
                },
                r,
            ))
        })
        .filter(|(_, r)| *r <= mw_cfg.max_r)
        .collect();

    // Check: the custom spectrum reproduces station_spectrum.
    let mut same = 0usize;
    let mut diff = 0usize;
    for (site, _) in &sites {
        let Some(inst) = site.instruments.first() else {
            continue;
        };
        match (
            station_spectrum(site, inst, &mw_cfg),
            spectrum_custom(site, inst, &mw_cfg, None, 1.0),
        ) {
            (Ok(a), Ok(b)) if a == b => same += 1,
            (Err(_), Err(_)) => same += 1,
            _ => diff += 1,
        }
    }
    println!("custom spectrum vs production: {same} same, {diff} differ");

    let mut exp = std::fs::File::create(out.join("mw_experiments.tsv")).unwrap();
    let run = |label: &str, win: Option<f64>, lead: f64, f_min: f64, exp: &mut std::fs::File| {
        let mut c = mw_cfg.clone();
        c.f_min = f_min;
        let specs: Vec<DisplacementSpectrum> = sites
            .iter()
            .filter_map(|(site, _)| {
                site.instruments
                    .iter()
                    .find_map(|inst| spectrum_custom(site, inst, &c, win, lead).ok())
            })
            .collect();
        let res = fit_event(&specs, &c, beta);
        let corr = large_event_corrected(res.mw, &c);
        let flo = res
            .stations
            .iter()
            .map(|s| s.f_lo)
            .fold(f64::INFINITY, f64::min);
        // Ω0 at a fixed corner of 0.07 Hz (Brune, M6.8, 3 MPa) for comparison.
        let fixed: Vec<f64> = specs
            .iter()
            .map(|sp| mw_of(omega0_at(sp, 0.07), sp.r_km, &c, beta))
            .collect();
        println!(
            "{label:<38} n {:>2} fc {:>6.3} f_lo {:>5.3} Mw_spec {:.2} corrected {:.2} | at fc=0.07: median {:.2}",
            res.n,
            res.fc,
            flo,
            res.mw,
            corr,
            median(&fixed)
        );
        writeln!(
            exp,
            "{label}\t{}\t{:.4}\t{:.4}\t{:.3}\t{:.3}\t{:.3}",
            res.n,
            res.fc,
            flo,
            res.mw,
            corr,
            median(&fixed)
        )
        .unwrap();
        res
    };
    let base = run(
        "production (win≤20, lead 1, fmin 0.2)",
        None,
        1.0,
        0.2,
        &mut exp,
    );
    // Per-station dump of the production fit with spectra.
    let mut f = std::fs::File::create(out.join("mw_spectra.tsv")).unwrap();
    for (site, _) in &sites {
        if let Some(sp) = site
            .instruments
            .iter()
            .find_map(|inst| spectrum_custom(site, inst, &mw_cfg, None, 1.0).ok())
        {
            let fs: Vec<String> = sp.f.iter().map(|x| format!("{x:.3}")).collect();
            let a: Vec<String> = sp.a.iter().map(|x| format!("{x:.4e}")).collect();
            writeln!(
                f,
                "{}\t{:.2}\t{}\t{}",
                site.station.sta,
                sp.r_km,
                fs.join(","),
                a.join(",")
            )
            .unwrap();
        }
    }
    for w in [20.0, 30.0, 40.0, 60.0, 90.0] {
        run(
            &format!("fixed win {w} s, fmin 0.2"),
            Some(w),
            1.0,
            0.2,
            &mut exp,
        );
        run(
            &format!("fixed win {w} s, fmin 0.05"),
            Some(w),
            1.0,
            0.05,
            &mut exp,
        );
    }
    run("production win, lead 3 s", None, 3.0, 0.2, &mut exp);
    BOXCAR.store(true, std::sync::atomic::Ordering::Relaxed);
    println!("--- 5 % Tukey taper instead of Hann");
    run("tukey: production win, lead 1", None, 1.0, 0.2, &mut exp);
    for w in [20.0, 30.0, 40.0, 60.0, 90.0] {
        run(
            &format!("tukey: fixed win {w} s, fmin 0.2"),
            Some(w),
            1.0,
            0.2,
            &mut exp,
        );
        run(
            &format!("tukey: fixed win {w} s, fmin 0.05"),
            Some(w),
            1.0,
            0.05,
            &mut exp,
        );
    }
    BOXCAR.store(false, std::sync::atomic::Ordering::Relaxed);
    // Window from P onward, 60 s.
    let _ = base;
    let mut f = std::fs::File::create(out.join("mw_win60.tsv")).unwrap();
    let mut c = mw_cfg.clone();
    c.f_min = 0.05;
    let specs: Vec<DisplacementSpectrum> = sites
        .iter()
        .filter_map(|(site, _)| {
            site.instruments
                .iter()
                .find_map(|inst| spectrum_custom(site, inst, &c, Some(60.0), 1.0).ok())
        })
        .collect();
    let res = fit_event(&specs, &c, beta);
    for s in &res.stations {
        writeln!(
            f,
            "{}\t{:.2}\t{:.5e}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
            s.station.sta, s.r_km, s.omega0, s.t_star, s.f_lo, s.f_hi, s.mw
        )
        .unwrap();
    }
}

/// The teleseismic magnitudes the user's desk read from the global
/// stations for event #1 (not in the strong-motion folder): Mwp 6.65 (16
/// stations), Mwpd 6.71 (10), mB_BB 6.70 (22), mb 6.27 (20, a lower bound
/// by value).
fn teleseismic_readings() -> Vec<qn_core::Magnitude> {
    use qn_core::{MagType, Magnitude, StationId, StationMagnitude};
    [
        (MagType::Mb, 6.27, 20),
        (MagType::MbBb, 6.70, 22),
        (MagType::Mwp, 6.65, 16),
        (MagType::Mwpd, 6.71, 10),
    ]
    .into_iter()
    .map(|(mag_type, value, n)| Magnitude {
        mag_type,
        value,
        uncertainty: 0.15,
        station_magnitudes: (0..n)
            .map(|i| StationMagnitude {
                station: StationId::new("IU", &format!("T{i}")),
                channel: "BHZ".into(),
                mag_type,
                value,
                amplitude: f64::NAN,
                period: None,
                distance_km: 5000.0,
                used: true,
            })
            .collect(),
    })
    .collect()
}

/// The desk's magnitudes of event #1 with their lower bounds and warnings:
/// Mw ≥6.30 (the 0.869 Hz corner implies about 160 MPa), flagged for its
/// short windows and for lying off the other moment magnitudes and below
/// the Mpd lower bound; Mj flagged for its stations near the rupture and
/// its scatter; Mwp, Mwpd and mB_BB clean; the headline Mwp 6.65. Offline
/// (no teleseismic scales) the flagged Mj heads.
#[test]
#[ignore = "diagnosis: needs QN_DIAG_DIR"]
fn kumamoto_flags_and_headline() {
    let Some(dir) = dir() else { return };
    let out = out_dir();
    let (stations, traces) = read_folder(&dir);
    let h = origin_from_env();
    let registry = ModelRegistry::new(velocity_dir());
    let choice = ModelChoice::new(BundledModel::get("jma2001").expect("JMA2001 bundled"));
    let jma = registry.resolve(&choice).expect("JMA2001");
    let global = registry
        .resolve_global(&choice, BundledModel::with_role(Role::DeskGlobal))
        .expect("AK135");
    let tt = MagnitudeTravelTimes::new(
        Some(jma.layered.as_ref() as &dyn TravelTimeModel),
        Some(global.model.as_ref()),
        false,
    );
    let picks = picks_for(&stations, &out, &tt, &h);
    let event = Event {
        origin: Some(Origin {
            hypo: h,
            ..Default::default()
        }),
        picks,
        ..Default::default()
    };
    let cfg = MagnitudeConfig::default();
    let show =
        |title: &str, mags: &[qn_core::Magnitude], q: &[qn_magnitude::MagnitudeQualifier]| {
            println!("{title}:");
            for m in mags {
                let f = magnitude_flags(m, Some(&h), q);
                let codes: Vec<&str> = f.warnings.iter().map(|w| w.code()).collect();
                println!(
                    "  {:<6} {}{:.2} ±{:.2} n {:<3} bound {:?} warnings {:?}",
                    m.mag_type.to_string(),
                    if f.lower_bound { "≥" } else { " " },
                    m.value,
                    m.uncertainty,
                    m.n_used(),
                    f.bound_reason,
                    codes
                );
                for w in &f.warnings {
                    println!("         {w:?}");
                }
            }
            let head = headline_magnitude(mags, Some(&h), q);
            println!(
                "  headline {:?}",
                head.map(|m| (m.mag_type.to_string(), m.value))
            );
        };
    let codes = |mags: &[qn_core::Magnitude], q: &[qn_magnitude::MagnitudeQualifier], t: &str| {
        let m = mags.iter().find(|m| m.mag_type.to_string() == t).expect(t);
        magnitude_flags(m, Some(&h), q)
            .warnings
            .iter()
            .map(|w| w.code())
            .collect::<Vec<_>>()
    };

    // Offline: the strong-motion records alone.
    let outcome = compute_magnitudes_full(&event, &stations, &traces, Some(&tt), &[], &cfg, None);
    show("offline", &outcome.magnitudes, &outcome.qualifiers);
    let mw = outcome
        .magnitudes
        .iter()
        .find(|m| m.mag_type == qn_core::MagType::Mw)
        .expect("Mw");
    assert!((mw.value - 6.30).abs() < 0.01, "{}", mw.value);
    let mw_flags = magnitude_flags(mw, Some(&h), &outcome.qualifiers);
    assert!(mw_flags.lower_bound);
    assert_eq!(
        mw_flags.bound_reason,
        Some(BoundReason::StressDropImplausible)
    );
    let head = headline_magnitude(&outcome.magnitudes, Some(&h), &outcome.qualifiers)
        .map(|m| m.mag_type.to_string());
    assert_eq!(head.as_deref(), Some("Mj"));
    assert!(codes(&outcome.magnitudes, &outcome.qualifiers, "Mj").contains(&"scatter"));

    // With the global stations' readings, as the desk had them.
    let report = magnitude_report(&event, &stations, &traces, Some(&tt), &[], &cfg);
    let mut mags = outcome.magnitudes.clone();
    mags.extend(teleseismic_readings());
    let mut q = report.qualifiers(&cfg, false);
    add_warnings(&mags, Some(&h), &report.warning_facts(), &mut q);
    show("with the teleseismic readings", &mags, &q);
    let mw_codes = codes(&mags, &q, "Mw");
    for c in ["short_window", "moment_mismatch", "below_lower_bound"] {
        assert!(mw_codes.contains(&c), "Mw {mw_codes:?} lacks {c}");
    }
    let mj_codes = codes(&mags, &q, "Mj");
    for c in ["near_rupture", "scatter"] {
        assert!(mj_codes.contains(&c), "Mj {mj_codes:?} lacks {c}");
    }
    for t in ["Mwp", "Mwpd", "mB_BB"] {
        assert!(
            codes(&mags, &q, t).is_empty(),
            "{t}: {:?}",
            codes(&mags, &q, t)
        );
    }
    let head = headline_magnitude(&mags, Some(&h), &q).map(|m| (m.mag_type.to_string(), m.value));
    assert_eq!(head, Some(("Mwp".to_string(), 6.65)));
}

// ------------------------------------------------------------ Mww, imported files

/// USGS us6000tgb9: 2026-07-28 07:27:14.658 UTC, 32.6177 N 130.6601 E,
/// 8.0 km.
const USGS_2026: Hypocenter = Hypocenter {
    time: 1_785_223_634.658,
    lat: 32.6177,
    lon: 130.6601,
    depth_km: 8.0,
};

/// The view once the event is idle: nothing pending or measuring, and no
/// other view within 3 s.
fn idle_view(rx: &Receiver<EngineEvent>, first: EventView) -> EventView {
    let mut view = first;
    loop {
        match wait_view(rx, Duration::from_secs(3), |_| true) {
            Some(next) => view = next,
            None if view.pending.is_none() && view.measuring.is_none() => return view,
            None => {}
        }
    }
}

/// One imported-files desk: `paths` imported (their headers alone, no
/// responses), a P placed on each vertical of `stations` (AK135's from the
/// USGS hypocentre), Locate, then 加入全球測站 from the FDSN source of
/// `shared`'s settings, the Green's functions cached under `data_dir`.
/// Returns the event's view once idle.
fn imported_desk_run(
    shared: &Arc<qn_engine::SharedState>,
    data_dir: &Path,
    paths: &[PathBuf],
    stations: &[Station],
    what: &str,
) -> EventView {
    println!("== imported desk: {what}");
    let engine = Engine::spawn(
        EngineConfig {
            tick: Duration::from_millis(20),
            offline: true,
            catalog_url: Some("http://127.0.0.1:1".into()),
            data_dir: Some(data_dir.to_path_buf()),
            events_dir: None,
            shared: Some(Arc::clone(shared)),
            magnitude_settle: Duration::ZERO,
            magnitude_relocate_settle: Duration::ZERO,
            ..EngineConfig::default()
        },
        Arc::new(ManualClock::new(USGS_2026.time + 86_400.0)) as Arc<dyn EngineClock>,
    );
    let rx = engine.events();
    engine
        .send(EngineCommand::LoadMseed {
            paths: paths.to_vec(),
            append: false,
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    let loaded = loop {
        assert!(Instant::now() < deadline, "MseedLoaded");
        if let Ok(EngineEvent::MseedLoaded(v)) = rx.recv_timeout(Duration::from_millis(50)) {
            break v;
        }
    };
    println!(
        "  imported {} files, {} channels",
        loaded.files.len(),
        loaded.channels.len()
    );
    let registry = ModelRegistry::new(velocity_dir());
    let global = registry
        .resolve_global(
            &ModelChoice::new(BundledModel::with_role(Role::Default)),
            BundledModel::with_role(Role::DeskGlobal),
        )
        .expect("AK135");
    let src = Source {
        lat: USGS_2026.lat,
        lon: USGS_2026.lon,
        depth_km: USGS_2026.depth_km,
    };
    let mut placed = 0;
    for nslc in loaded.channels.iter().filter(|n| n.is_vertical()) {
        let Some(st) = stations.iter().find(|s| s.id == nslc.station_id()) else {
            continue;
        };
        let rcv = Rcv {
            id: st.id.to_string(),
            lat: st.lat,
            lon: st.lon,
            elev_km: st.elev_km(),
        };
        let Some(tp) = global.travel_time(Phase::P, &src, &rcv) else {
            continue;
        };
        engine
            .send(EngineCommand::PlacePick {
                nslc: nslc.clone(),
                phase: Phase::P,
                time: USGS_2026.time + tp.time,
            })
            .unwrap();
        placed += 1;
    }
    println!("  {placed} P placed");
    engine
        .send(EngineCommand::Locate {
            model: "taiwan_h14_1d".into(),
            station_terms: false,
        })
        .unwrap();
    let mut last = None;
    if wait_view(&rx, Duration::from_secs(120), |v| {
        last = Some((v.pending.clone(), v.message.clone(), v.picks.len()));
        v.pending.as_deref() == Some("locating")
    })
    .is_none()
    {
        panic!("Locate did not start: {last:?}");
    }
    let located =
        wait_view(&rx, Duration::from_secs(900), |v| v.pending.is_none()).expect("located");
    let located = idle_view(&rx, located);
    if let Some(m) = &located.message {
        println!("  message: {} {:?}", m.key, m.args);
    }
    let Some(o) = &located.origin else {
        panic!("no origin: {:?}", located.message);
    };
    println!(
        "  located: {:?} N {:?} E {:?} km, {} model",
        o.lat, o.lon, o.depth_km, o.velocity_model
    );
    engine.send(EngineCommand::AddGlobalStations).unwrap();
    let mut adding = false;
    let added = wait_view(&rx, Duration::from_secs(900), |v| {
        adding |= v.pending.as_deref() == Some("global_stations");
        adding
            && v.pending.is_none()
            && v.measuring.is_none()
            && v.magnitudes.iter().any(|m| m.mag_type == "mb")
    })
    .expect("global stations");
    let view = idle_view(&rx, added);
    if let Some(m) = &view.message {
        println!("  message: {} {:?}", m.key, m.args);
    }
    print_view(&view);
    if let Some(w) = &view.wphase {
        let s = &w.solution;
        println!(
            "  W phase: Mww {:?}, {} st, misfit {:?}, DC {:.0}%, depth {:.0} km, NP1 {:.0}/{:.0}/{:.0}, NP2 {:.0}/{:.0}/{:.0}",
            s.mw,
            s.n_sta,
            w.misfit,
            s.dc * 100.0,
            s.depth_km,
            s.plane1.strike,
            s.plane1.dip,
            s.plane1.rake,
            s.plane2.strike,
            s.plane2.dip,
            s.plane2.rake
        );
    }
    engine.shutdown();
    view
}

/// 加入全球測站 on an imported-files desk, the 2026 Kumamoto M6.8 from
/// public data: the broadband records within 1500 km (II, IU, JP, G, PS;
/// one location per station) from EarthScope written to miniSEED files and
/// imported (their coordinates from the station registry, as an earlier
/// station query leaves them), P placed, Locate, then 加入全球測站 from the
/// FDSN source in the
/// settings (EarthScope), twice with one response store
/// ([`imported_desk_run`]): the second desk finds the global stations'
/// responses stored. Both measure the same Mww (USGS Mww 6.76, GCMT Mw
/// 6.77).
///
/// On 2026-12-20: 26 stations, 72 channel files; 26 global stations added
/// (23°–68°, 4 without data), 15 read a P; relocated 1 km from USGS,
/// 4.5 km deep. Mww 6.75 from 18 stations, misfit 0.35, DC 87%,
/// NP1 118/78/−8, NP2 210/82/−168, centroid 12 km (the shallowest depth
/// searched; USGS 11.5 km), the headline, both times, and every other
/// scale alike. The first desk fetched 114 Green's functions (the
/// centroid-depth search among them), the second none.
#[test]
#[ignore = "needs the network: EarthScope FDSN station and dataselect, IRIS Syngine"]
fn kumamoto_imported_desk_mww() {
    use qn_net::{Area, DataRequest, EARTHSCOPE_FDSN, FdsnClient, StationQuery};

    let shared =
        qn_engine::SharedState::in_memory(qn_engine::ClockSpec::System).expect("shared state");
    shared
        .config
        .apply(qn_engine::ConfigCommand::SourceUpsert {
            source: serde_json::json!({
                "id": "earthscope-fdsn-test", "name": "EarthScope", "protocol": "fdsn",
                "enabled": true, "auto_connect": false, "endpoint": EARTHSCOPE_FDSN,
            }),
        })
        .expect("source");
    shared.install_responses();
    let dir = std::env::temp_dir().join(format!("qn-kumamoto-desk-{}", std::process::id()));
    let files = dir.join("files");
    std::fs::create_dir_all(&files).expect("dir");

    let client = FdsnClient::new(EARTHSCOPE_FDSN);
    let stations: Vec<Station> = client
        .stations(&StationQuery {
            network: Some("II,IU,JP,G,PS".into()),
            channel: Some("BH?".into()),
            start: Some(USGS_2026.time),
            end: Some(USGS_2026.time),
            area: Some(Area::Circle {
                lat: USGS_2026.lat,
                lon: USGS_2026.lon,
                min_radius: 0.0,
                max_radius: 1500.0 / geo::KM_PER_DEG,
            }),
            ..StationQuery::default()
        })
        .expect("station service");
    let requests: Vec<DataRequest> = stations
        .iter()
        .flat_map(|s| {
            let first = s
                .channels
                .first()
                .map(|c| c.loc.clone())
                .unwrap_or_default();
            s.channels
                .iter()
                .filter(move |c| c.loc == first)
                .map(move |c| {
                    DataRequest::from_nslc(
                        &Nslc::new(&s.id.net, &s.id.sta, &c.loc, &c.cha),
                        USGS_2026.time - 60.0,
                        USGS_2026.time + 600.0,
                    )
                })
        })
        .collect();
    let traces = client.dataselect(&requests).expect("dataselect");
    let mut paths = Vec::new();
    let mut by_channel: BTreeMap<Nslc, Vec<Trace>> = BTreeMap::new();
    for t in traces {
        by_channel.entry(t.nslc.clone()).or_default().push(t);
    }
    for (nslc, list) in &by_channel {
        let path = files.join(format!("{nslc}.mseed"));
        let bytes = qn_mseed::write_traces(list, qn_mseed::Encoding::Float32, 4096).unwrap();
        std::fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    println!("{} stations, {} channel files", stations.len(), paths.len());
    // miniSEED carries no coordinates (the user's strong-motion files do):
    // the stations as an earlier station query left them in the registry.
    shared.stations.record(&stations);

    // The Green's functions the desks kept: one file per key fetched.
    let kept =
        || std::fs::read_dir(dir.join("wphase-gf").join("prem_a_10s")).map_or(0, |d| d.count());
    let first = imported_desk_run(&shared, &dir, &paths, &stations, "an empty response store");
    let after_first = kept();
    let second = imported_desk_run(
        &shared,
        &dir,
        &paths,
        &stations,
        "the responses stored by the first desk",
    );
    println!(
        "  Green's functions fetched: {after_first} by the first desk, {} more by the second",
        kept() - after_first
    );
    let runs = [first, second];
    let _ = std::fs::remove_dir_all(&dir);
    let mut values = Vec::new();
    for view in &runs {
        let mww = view
            .magnitudes
            .iter()
            .find(|m| m.mag_type == "Mww")
            .unwrap_or_else(|| {
                panic!(
                    "no Mww: {:?}",
                    view.magnitude_diagnostics
                        .iter()
                        .find(|d| d.mag_type == "Mww")
                )
            });
        let value = mww.value.expect("Mww value");
        assert!((6.6..=6.95).contains(&value), "Mww {value}");
        assert!(mww.n_used >= 10, "Mww from {} stations", mww.n_used);
        let w = view.wphase.as_ref().expect("the W-phase solution");
        // A crustal event: the centroid stays in the crust (USGS 11.5 km).
        assert!(
            w.solution.depth_km <= 30.0,
            "centroid {} km",
            w.solution.depth_km
        );
        values.push((value, mww.n_used));
    }
    assert!(
        (values[0].0 - values[1].0).abs() < 0.01 && values[0].1 == values[1].1,
        "{values:?}"
    );
    same_scales(&runs[0], &runs[1]);
}

/// Every scale of the first desk beside the second's (value, stations);
/// panics unless each agrees (to 0.005) with the same stations, and the
/// W-phase solutions with them (Mww, centroid depth).
fn same_scales(first: &qn_engine::EventView, second: &qn_engine::EventView) {
    let row = |v: &qn_engine::EventView, t: &str| {
        v.magnitudes
            .iter()
            .find(|m| m.mag_type == t)
            .map(|m| (m.value, m.n_used))
    };
    let types: BTreeSet<&str> = first
        .magnitudes
        .iter()
        .chain(&second.magnitudes)
        .map(|m| m.mag_type.as_str())
        .collect();
    let shown = |r: Option<(Option<f64>, usize)>| match r {
        Some((Some(v), n)) => format!("{v:.3} ({n})"),
        Some((None, n)) => format!("— ({n})"),
        None => "—".into(),
    };
    println!("  scale  first desk      second desk");
    let mut differ = Vec::new();
    for t in types {
        let (a, b) = (row(first, t), row(second, t));
        println!("  {t:<6} {:<15} {}", shown(a), shown(b));
        let agree = match (a, b) {
            (Some((Some(x), n)), Some((Some(y), m))) => (x - y).abs() < 0.005 && n == m,
            (Some((None, n)), Some((None, m))) => n == m,
            _ => false,
        };
        if !agree {
            differ.push(t.to_string());
        }
    }
    let w = |v: &qn_engine::EventView| {
        v.wphase
            .as_ref()
            .map(|w| (w.solution.mw, w.solution.depth_km, w.solution.n_sta))
    };
    println!(
        "  W phase (Mww, centroid km, stations): {:?} {:?}",
        w(first),
        w(second)
    );
    let wa = w(first).zip(w(second)).is_some_and(|(a, b)| {
        a.0.zip(b.0).is_some_and(|(x, y)| (x - y).abs() < 0.005) && a.1 == b.1 && a.2 == b.2
    });
    if !wa {
        differ.push("W phase".into());
    }
    assert!(differ.is_empty(), "the desks differ in {differ:?}");
}
