//! Automatic picking over many stations in parallel.
//!
//! Each instrument (see [`crate::grouping`]) is picked on its own rayon task;
//! a station whose picker fails does not stop the others, it is reported in
//! its [`StationPicks::error`]. With an origin hint the STA/LTA picker
//! centres its S window on the S − P expected at the station's epicentral
//! distance. PhaseNet can also return its probability curves, which the
//! rescan step ([`crate::locate::RescanSource::Curves`]) reads.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use qn_core::{Epoch, Hypocenter, Nslc, Phase, Pick, StationId, geo};
use qn_picker::{Curves, Picker};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::grouping::Instrument;
use crate::stations::StationIndex;

/// Auto-picking options.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoPickConfig {
    /// Keep PhaseNet's probability curves (for the rescan step and display).
    /// Default false.
    pub keep_curves: bool,
    /// Drop a station's picks when it has more P picks than this in the
    /// window — a station flooding the associator with noise (gdms-eq's
    /// `qc.PickFlood`, per window). 0 = no limit (default).
    pub max_p_per_station: usize,
}

/// A station's PhaseNet curves and the channels picks on them are read on.
#[derive(Clone, Debug, PartialEq)]
pub struct StationCurves {
    /// The station.
    pub station: StationId,
    /// The vertical (P picks).
    pub p_channel: Nslc,
    /// The channel S picks are reported on (N, else E, else Z).
    pub s_channel: Nslc,
    /// The curves.
    pub curves: Curves,
}

/// One station's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct StationPicks {
    /// The station.
    pub station: StationId,
    /// The instrument picked, `STA.LOC.BAND`.
    pub instrument: String,
    /// Its picks, by time (empty on error or when dropped).
    pub picks: Vec<Pick>,
    /// Why it has no picks: the picker's error, or a flood.
    pub error: Option<String>,
    /// Epicentral distance from the hint's epicentre, km.
    pub distance_km: Option<f64>,
    /// Wall-clock seconds the picker took.
    pub seconds: f64,
    /// The PhaseNet curves, with [`AutoPickConfig::keep_curves`].
    pub curves: Option<StationCurves>,
}

impl StationPicks {
    /// Number of P picks.
    pub fn n_p(&self) -> usize {
        self.picks.iter().filter(|p| p.phase == Phase::P).count()
    }

    /// Number of S picks.
    pub fn n_s(&self) -> usize {
        self.picks.iter().filter(|p| p.phase == Phase::S).count()
    }
}

/// Every station's outcome and all picks together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutoPickResult {
    /// Every pick of every station, by time.
    pub picks: Vec<Pick>,
    /// One entry per instrument given, in the same order.
    pub stations: Vec<StationPicks>,
    /// Set when [`PickControl::cancel`] was raised. Instruments that had not
    /// started were left unpicked.
    pub cancelled: bool,
}

/// A [`PickControl`] callback given an instrument's station.
pub type StationCallback<'a> = dyn Fn(&StationId) + Sync + 'a;
/// A [`PickControl`] callback given an instrument's station and how far
/// PhaseNet has read it (epoch s).
pub type PositionCallback<'a> = dyn Fn(&StationId, Epoch) + Sync + 'a;
/// A [`PickControl`] callback given an instrument's station and its error.
pub type FailureCallback<'a> = dyn Fn(&StationId, &str) + Sync + 'a;

/// Progress and cancellation for [`auto_pick_with`].
///
/// Every callback may run on several threads at once: instruments are picked
/// in parallel, and the done count is an atomic counter. The per-instrument
/// callbacks are keyed by the instrument's station and run on the thread
/// picking it, in this order: `on_start`, any number of `on_position`, then
/// `on_finish` or `on_failure`, then `on_station`. A set `cancel` flag skips
/// instruments that have not started (none of their callbacks run); an
/// instrument already inside the picker finishes.
#[derive(Default)]
pub struct PickControl<'a> {
    /// Called once per finished instrument with `(done, total)`.
    pub on_station: Option<&'a (dyn Fn(usize, usize) + Sync)>,
    /// When this flag is set, instruments that have not started are skipped.
    pub cancel: Option<&'a AtomicBool>,
    /// Called when an instrument enters the picker.
    pub on_start: Option<&'a StationCallback<'a>>,
    /// Called while PhaseNet reads an instrument, after each model batch,
    /// with the end (epoch s) of the furthest window finished so far (see
    /// [`qn_picker::PhaseNet::run_with_progress`]): increasing, and never
    /// past the data. STA/LTA has no such position and never calls it.
    pub on_position: Option<&'a PositionCallback<'a>>,
    /// Called when an instrument has been picked without error.
    pub on_finish: Option<&'a StationCallback<'a>>,
    /// Called with [`StationPicks::error`] when an instrument has one: its
    /// picker failed, or its picks were dropped as a flood.
    pub on_failure: Option<&'a FailureCallback<'a>>,
}

impl AutoPickResult {
    /// The stations whose picker failed.
    pub fn failures(&self) -> impl Iterator<Item = &StationPicks> {
        self.stations.iter().filter(|s| s.error.is_some())
    }

    /// The curves kept, one per station that has them.
    pub fn curves(&self) -> Vec<StationCurves> {
        self.stations
            .iter()
            .filter_map(|s| s.curves.clone())
            .collect()
    }
}

fn s_channel(i: &Instrument) -> Nslc {
    let c = &i.components;
    c.n.as_ref()
        .or(c.e.as_ref())
        .map_or_else(|| c.z.nslc.clone(), |t| t.nslc.clone())
}

fn pick_one(
    picker: &Picker,
    inst: &Instrument,
    distance_km: Option<f64>,
    cfg: &AutoPickConfig,
    on_position: &dyn Fn(Epoch),
) -> StationPicks {
    let t0 = Instant::now();
    let mut curves = None;
    let res = match picker {
        Picker::PhaseNet(pn) => {
            if cfg.keep_curves {
                pn.run_with_progress(&inst.components, on_position)
                    .map(|o| {
                        curves = Some(StationCurves {
                            station: inst.station.clone(),
                            p_channel: inst.components.z.nslc.clone(),
                            s_channel: s_channel(inst),
                            curves: o.curves,
                        });
                        o.picks
                    })
            } else {
                pn.pick_with_progress(&inst.components, on_position)
            }
        }
        Picker::StaLta(sl) => sl.pick_with_distance(&inst.components, distance_km),
    };
    let (mut picks, mut error) = match res {
        Ok(p) => (p, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    let n_p = picks.iter().filter(|p| p.phase == Phase::P).count();
    if cfg.max_p_per_station > 0 && n_p > cfg.max_p_per_station {
        error = Some(format!(
            "{n_p} P picks (more than {}): dropped as a flood",
            cfg.max_p_per_station
        ));
        picks.clear();
    }
    StationPicks {
        station: inst.station.clone(),
        instrument: inst.id(),
        picks,
        error,
        distance_km,
        seconds: t0.elapsed().as_secs_f64(),
        curves,
    }
}

/// Picks every instrument in parallel (rayon's global pool).
///
/// Same as [`auto_pick_with`] with no progress callback and no cancel flag.
pub fn auto_pick(
    picker: &Picker,
    instruments: &[Instrument],
    stations: Option<&StationIndex>,
    hint: Option<&Hypocenter>,
    cfg: &AutoPickConfig,
) -> AutoPickResult {
    auto_pick_with(
        picker,
        instruments,
        stations,
        hint,
        cfg,
        &PickControl::default(),
    )
}

/// Picks every instrument in parallel, reporting each one as it finishes.
///
/// With `hint` (a known or preliminary hypocentre) and the station's
/// coordinates in `stations`, the STA/LTA picker's S window is centred on
/// the expected S − P at the station's epicentral distance; PhaseNet ignores
/// the hint. Never fails as a whole: per-station errors are in
/// [`StationPicks::error`]. A set cancel flag skips instruments that have not
/// started and sets [`AutoPickResult::cancelled`].
pub fn auto_pick_with(
    picker: &Picker,
    instruments: &[Instrument],
    stations: Option<&StationIndex>,
    hint: Option<&Hypocenter>,
    cfg: &AutoPickConfig,
    control: &PickControl<'_>,
) -> AutoPickResult {
    let total = instruments.len();
    let finished = AtomicUsize::new(0);
    let skipped = AtomicBool::new(false);
    let distance = |inst: &Instrument| -> Option<f64> {
        let h = hint?;
        let s = stations?.get(&inst.station)?;
        let d = geo::distance_km(h.lat, h.lon, s.lat, s.lon);
        d.is_finite().then_some(d)
    };
    let picked: Vec<StationPicks> = instruments
        .par_iter()
        .map(|inst| {
            if control
                .cancel
                .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                skipped.store(true, Ordering::Release);
                return skipped_station(inst);
            }
            let station = &inst.station;
            if let Some(callback) = control.on_start {
                callback(station);
            }
            let on_position = |t: Epoch| {
                if let Some(callback) = control.on_position {
                    callback(station, t);
                }
            };
            let rate_supported =
                !matches!(picker, Picker::PhaseNet(_)) || inst.components.z.rate >= 20.0;
            let one = if rate_supported && let Some(issue) = crate::qc::check_instrument_qc(inst) {
                StationPicks {
                    station: inst.station.clone(),
                    instrument: inst.id(),
                    picks: Vec::new(),
                    error: Some(format!("QC excluded: {}", issue.label())),
                    distance_km: distance(inst),
                    seconds: 0.0,
                    curves: None,
                }
            } else {
                pick_one(picker, inst, distance(inst), cfg, &on_position)
            };
            match (&one.error, control.on_finish, control.on_failure) {
                (Some(error), _, Some(callback)) => callback(station, error),
                (None, Some(callback), _) => callback(station),
                _ => {}
            }
            let done = finished.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(callback) = control.on_station {
                callback(done, total);
            }
            one
        })
        .collect();
    let mut picks: Vec<Pick> = picked.iter().flat_map(|s| s.picks.clone()).collect();
    picks.sort_by(|a, b| {
        a.time
            .total_cmp(&b.time)
            .then_with(|| a.nslc.cmp(&b.nslc))
            .then(a.phase.cmp(&b.phase))
    });
    let cancelled = skipped.load(Ordering::Acquire)
        || control
            .cancel
            .is_some_and(|flag| flag.load(Ordering::Acquire));
    AutoPickResult {
        picks,
        stations: picked,
        cancelled,
    }
}

fn skipped_station(inst: &Instrument) -> StationPicks {
    StationPicks {
        station: inst.station.clone(),
        instrument: inst.id(),
        picks: Vec::new(),
        error: None,
        distance_km: None,
        seconds: 0.0,
        curves: None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use qn_core::{Station, Trace};
    use qn_picker::{StaLtaConfig, StaLtaPicker, ThreeComponent};

    /// A vertical with a burst at `at` s after the start.
    fn burst(sta: &str, cha: &str, at: f64, amp: f32, seed: u64) -> Trace {
        let rate = 100.0;
        let n = 6000;
        let mut s = seed;
        let mut rnd = move || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) as f32
        };
        let data = (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let mut v = rnd() * 10.0;
                if t >= at {
                    let dt = t - at;
                    v += amp
                        * (-(dt / 2.0)).exp() as f32
                        * (2.0 * std::f64::consts::PI * 5.0 * dt).sin() as f32;
                }
                v
            })
            .collect();
        Trace::new(Nslc::new("TW", sta, "", cha), 1000.0, rate, data)
    }

    fn inst(sta: &str, seed: u64) -> Instrument {
        Instrument {
            station: StationId::new("TW", sta),
            location: String::new(),
            band: "HH".into(),
            components: ThreeComponent::new(
                burst(sta, "HHZ", 30.0, 2000.0, seed),
                Some(burst(sta, "HHN", 33.0, 4000.0, seed + 1)),
                Some(burst(sta, "HHE", 33.0, 4000.0, seed + 2)),
            ),
            coverage: 1.0,
        }
    }

    #[test]
    fn stalta_over_stations_with_failures_and_floods() {
        let picker = Picker::from(StaLtaPicker::new(StaLtaConfig::default()).unwrap());
        let mut bad = inst("BAD", 9);
        bad.components.z.rate = 1.0; // below any picker's minimum
        let insts = vec![inst("AAA", 1), bad, inst("CCC", 5)];
        let r = auto_pick(&picker, &insts, None, None, &AutoPickConfig::default());
        assert_eq!(r.stations.len(), 3);
        assert_eq!(r.stations[1].instrument, "BAD..HH");
        assert!(r.stations[1].error.is_some());
        assert_eq!(r.failures().count(), 1);
        for s in [&r.stations[0], &r.stations[2]] {
            assert!(s.error.is_none(), "{:?}", s.error);
            assert_eq!(s.n_p(), 1, "{:?}", s.picks);
            let p = s.picks.iter().find(|p| p.phase == Phase::P).unwrap();
            assert!((p.time - 1030.0).abs() < 0.1, "{}", p.time);
            assert!(s.n_s() <= 1);
            assert!(s.seconds >= 0.0);
            assert!(s.curves.is_none());
        }
        assert!(r.picks.windows(2).all(|w| w[0].time <= w[1].time));
        assert_eq!(
            r.picks.len(),
            r.stations.iter().map(|s| s.picks.len()).sum::<usize>()
        );
        assert!(r.curves().is_empty());
        // flood limit
        let cfg = AutoPickConfig {
            max_p_per_station: 1,
            ..Default::default()
        };
        let mut two = inst("TWO", 3);
        let z = &mut two.components.z;
        for i in 0..z.data.len() {
            let t = i as f64 / 100.0;
            if t >= 45.0 {
                let dt = t - 45.0;
                z.data[i] += 3000.0
                    * (-(dt / 2.0)).exp() as f32
                    * (2.0 * std::f64::consts::PI * 5.0 * dt).sin() as f32;
            }
        }
        let r = auto_pick(&picker, &[two], None, None, &cfg);
        assert!(r.stations[0].picks.is_empty());
        assert!(r.stations[0].error.as_ref().unwrap().contains("flood"));
    }

    #[test]
    fn hint_gives_distance() {
        let picker = Picker::from(StaLtaPicker::new(StaLtaConfig::default()).unwrap());
        let idx = StationIndex::new([Station::new("TW", "AAA", 24.0, 121.0, 0.0)]);
        let h = Hypocenter {
            time: 1000.0,
            lat: 24.0,
            lon: 121.2,
            depth_km: 10.0,
        };
        let r = auto_pick(
            &picker,
            &[inst("AAA", 1), inst("ZZZ", 2)],
            Some(&idx),
            Some(&h),
            &AutoPickConfig::default(),
        );
        let d = r.stations[0].distance_km.unwrap();
        assert!((d - geo::distance_km(24.0, 121.0, 24.0, 121.2)).abs() < 1e-9);
        assert!(r.stations[1].distance_km.is_none());
        let empty = auto_pick(&picker, &[], None, None, &AutoPickConfig::default());
        assert!(empty.picks.is_empty());
        assert!(!empty.cancelled);
    }

    #[test]
    fn progress_reaches_every_station_and_cancel_skips_the_rest() {
        let picker = Picker::from(StaLtaPicker::new(StaLtaConfig::default()).unwrap());
        let insts = vec![inst("AAA", 1), inst("BBB", 2), inst("CCC", 5)];
        let seen = Mutex::new(Vec::new());
        let ran = auto_pick_with(
            &picker,
            &insts,
            None,
            None,
            &AutoPickConfig::default(),
            &PickControl {
                on_station: Some(&|done, total| {
                    seen.lock().expect("progress lock").push((done, total));
                }),
                cancel: None,
                ..PickControl::default()
            },
        );
        let calls = seen.lock().expect("progress lock").clone();
        assert_eq!(calls.len(), insts.len());
        assert!(calls.contains(&(insts.len(), insts.len())), "{calls:?}");
        assert!(!ran.cancelled);
        assert_eq!(ran.stations.len(), insts.len());
        let plain = auto_pick(&picker, &insts, None, None, &AutoPickConfig::default());
        assert!(!plain.cancelled);
        assert_eq!(plain.picks, ran.picks);
        assert_eq!(
            plain
                .stations
                .iter()
                .map(|station| &station.picks)
                .collect::<Vec<_>>(),
            ran.stations
                .iter()
                .map(|station| &station.picks)
                .collect::<Vec<_>>()
        );

        let cancel = AtomicBool::new(true);
        let stopped = auto_pick_with(
            &picker,
            &insts,
            None,
            None,
            &AutoPickConfig::default(),
            &PickControl {
                on_station: Some(&|_done, _total| {
                    seen.lock().expect("progress lock").push((0, 0));
                }),
                cancel: Some(&cancel),
                on_start: Some(&|_station| {
                    seen.lock().expect("progress lock").push((0, 1));
                }),
                ..PickControl::default()
            },
        );
        assert!(stopped.cancelled);
        assert!(stopped.picks.is_empty(), "a set cancel skips the picker");
        assert_eq!(stopped.stations.len(), insts.len());
        assert!(
            stopped
                .stations
                .iter()
                .all(|station| station.picks.is_empty() && station.error.is_none())
        );
        assert_eq!(
            seen.lock().expect("progress lock").len(),
            insts.len(),
            "skipped instruments are not reported as finished"
        );
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Seen {
        Start,
        At(f64),
        Finish,
        Fail(String),
    }

    /// Every per-instrument callback, in the order each thread made them.
    fn watch(picker: &Picker, insts: &[Instrument]) -> (Vec<(String, Seen)>, usize) {
        let seen: Mutex<Vec<(String, Seen)>> = Mutex::new(Vec::new());
        let counts = AtomicUsize::new(0);
        let push = |station: &StationId, what: Seen| {
            seen.lock()
                .expect("seen lock")
                .push((station.to_string(), what));
        };
        auto_pick_with(
            picker,
            insts,
            None,
            None,
            &AutoPickConfig::default(),
            &PickControl {
                on_station: Some(&|_done, _total| {
                    counts.fetch_add(1, Ordering::SeqCst);
                }),
                cancel: None,
                on_start: Some(&|station| push(station, Seen::Start)),
                on_position: Some(&|station, t| push(station, Seen::At(t))),
                on_finish: Some(&|station| push(station, Seen::Finish)),
                on_failure: Some(&|station, error| push(station, Seen::Fail(error.into()))),
            },
        );
        (
            seen.into_inner().expect("seen lock"),
            counts.load(Ordering::SeqCst),
        )
    }

    fn of(seen: &[(String, Seen)], station: &str) -> Vec<Seen> {
        seen.iter()
            .filter(|(s, _)| s == station)
            .map(|(_, what)| what.clone())
            .collect()
    }

    #[test]
    fn each_instrument_reports_start_position_and_end_by_station() {
        let model = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/models/phasenet_ethz_100hz.onnx"
        );
        let phasenet = Picker::from(
            qn_picker::PhaseNet::from_path(model, qn_picker::PhaseNetConfig::default())
                .expect("model"),
        );
        let mut bad = inst("BAD", 9);
        bad.components.z.rate = 1.0;
        let insts = vec![inst("AAA", 1), bad, inst("CCC", 5)];
        let (seen, counts) = watch(&phasenet, &insts);
        assert_eq!(counts, insts.len());
        // 60 s at 100 Hz from t = 1000: windows end on samples 3000, 4501, 5999.
        let ends = [1030.0, 1045.01, 1059.99];
        for station in ["TW.AAA", "TW.CCC"] {
            let got = of(&seen, station);
            assert_eq!(got.len(), 2 + ends.len(), "{station}: {got:?}");
            assert_eq!(got[0], Seen::Start);
            for (what, end) in got[1..=ends.len()].iter().zip(ends) {
                match what {
                    Seen::At(t) => assert!((t - end).abs() < 1e-9, "{station}: {t} vs {end}"),
                    other => panic!("{station}: {other:?}"),
                }
            }
            assert_eq!(got.last(), Some(&Seen::Finish));
        }
        let failed = of(&seen, "TW.BAD");
        assert_eq!(failed.len(), 2, "{failed:?}");
        assert_eq!(failed[0], Seen::Start);
        assert!(
            matches!(&failed[1], Seen::Fail(error) if error.contains("rate")),
            "{failed:?}"
        );

        // STA/LTA has no read position: start and end only.
        let stalta = Picker::from(StaLtaPicker::new(StaLtaConfig::default()).unwrap());
        let (seen, counts) = watch(&stalta, &insts);
        assert_eq!(counts, insts.len());
        for station in ["TW.AAA", "TW.CCC"] {
            assert_eq!(of(&seen, station), [Seen::Start, Seen::Finish]);
        }
        assert!(matches!(
            of(&seen, "TW.BAD").as_slice(),
            [Seen::Start, Seen::Fail(_)]
        ));
    }
}
