//! Duration (coda) magnitude, HYPO71 / Swarm style:
//! `Md = a + b·log10 τ + c·Δ + d·z` with τ the signal duration from P (s), Δ
//! epicentral km and z focal depth km. Swarm's default is `1.86 log10 τ −
//! 0.85` (its `durationA`/`durationB`, applied to the analyst's coda mark);
//! HYPO71's is `−0.87 + 2.00 log10 τ + 0.0035 Δ` (Lee et al. 1972; its
//! `TEST(7..9)`). τ is measured here automatically: the coda ends where the
//! envelope falls back to a multiple of the pre-P noise.

use crate::config::MdConfig;
use crate::input::{Instrument3C, index_of};
use crate::network::{combine_values, spread};
use qn_core::{Epoch, MagType, Magnitude, StationId, StationMagnitude, Trace};
use serde::{Deserialize, Serialize};

/// `Md = a + b·log10 τ + c·Δ + d·z`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MdCoefficients {
    /// Constant.
    pub a: f64,
    /// Per log10 of the duration (s).
    pub b: f64,
    /// Per km of epicentral distance.
    pub c: f64,
    /// Per km of focal depth.
    pub d: f64,
}

impl Default for MdCoefficients {
    fn default() -> Self {
        Self::SWARM
    }
}

impl MdCoefficients {
    /// Swarm's defaults (`durationA = 1.86`, `durationB = −0.85`).
    pub const SWARM: Self = Self {
        a: -0.85,
        b: 1.86,
        c: 0.0,
        d: 0.0,
    };
    /// HYPO71's defaults (`TEST(7..9) = −0.87, 2.00, 0.0035`; Lee et al. 1972).
    pub const HYPO71: Self = Self {
        a: -0.87,
        b: 2.0,
        c: 0.0035,
        d: 0.0,
    };

    /// The magnitude for duration `tau_s` (s) at epicentral distance
    /// `delta_km` and depth `depth_km`; `NaN` unless `tau_s > 0`.
    pub fn md(&self, tau_s: f64, delta_km: f64, depth_km: f64) -> f64 {
        if tau_s.is_nan() || tau_s <= 0.0 {
            return f64::NAN;
        }
        self.a + self.b * tau_s.log10() + self.c * delta_km + self.d * depth_km
    }
}

/// Why [`coda_duration`] measured no duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodaFailure {
    /// The sampling rate, noise window or smoothing window is not positive.
    InvalidSettings,
    /// The record does not cover the noise window before P.
    NoNoiseWindow,
    /// A gap (`NaN`) in the noise window or the coda.
    Gaps,
    /// The envelope never rises above the stop level (`stop_ratio` × noise),
    /// or the noise window is flat.
    NoSignal,
    /// The record ends before the envelope falls back to the stop level: the
    /// coda outlasts the record (a large event on a triggered record).
    CodaNotEnded,
    /// The coda lasts longer than `max_duration_s`.
    TooLong,
}

impl CodaFailure {
    /// The skip reason [`measure_md`] records; `compute`'s diagnostics read
    /// "no noise window" and "short record" as an insufficient waveform,
    /// "no signal" as a low SNR.
    pub fn reason(self) -> &'static str {
        match self {
            Self::InvalidSettings => "invalid coda settings",
            Self::NoNoiseWindow => "no noise window before P",
            Self::Gaps => "gaps",
            Self::NoSignal => "no signal above noise",
            Self::CodaNotEnded => "short record: coda not ended",
            Self::TooLong => "coda longer than max",
        }
    }
}

impl std::fmt::Display for CodaFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

/// The signal duration τ (s) on a vertical record (counts; `NaN` = gap) for
/// P at `tp`: the record's envelope — the mean |x − noise mean| over
/// consecutive `smoothing_s` windows from P — is compared with its value in
/// the `noise_window_s` before `tp − 1 s`; the coda ends at the start of the
/// first window after the envelope's peak that falls below `stop_ratio` ×
/// the noise. A [`CodaFailure`] when the noise window is not covered or has
/// a gap, the signal never rises above that level, the record has a gap or
/// ends before the coda does, or τ exceeds `max_duration_s`.
pub fn coda_duration(z: &Trace, tp: Epoch, cfg: &MdConfig) -> Result<f64, CodaFailure> {
    let fs = z.rate;
    let positive = |v: f64| v > 0.0;
    if !positive(fs) || !positive(cfg.noise_window_s) || !positive(cfg.smoothing_s) {
        return Err(CodaFailure::InvalidSettings);
    }
    let x = &z.data;
    let n0 = index_of(tp - 1.0 - cfg.noise_window_s, z.start, fs);
    let n1 = index_of(tp - 1.0, z.start, fs);
    if n0 < 0 || n1 as usize > x.len() || n1 <= n0 {
        return Err(CodaFailure::NoNoiseWindow);
    }
    let noise = &x[n0 as usize..n1 as usize];
    if noise.iter().any(|v| !v.is_finite()) {
        return Err(CodaFailure::Gaps);
    }
    let base = noise.iter().map(|&v| f64::from(v)).sum::<f64>() / noise.len() as f64;
    let level = noise
        .iter()
        .map(|&v| (f64::from(v) - base).abs())
        .sum::<f64>()
        / noise.len() as f64;
    if level.is_nan() || level <= 0.0 {
        return Err(CodaFailure::NoSignal);
    }
    let w = ((cfg.smoothing_s * fs).round() as usize).max(1);
    let ip = index_of(tp, z.start, fs).max(0) as usize;
    let stop = cfg.stop_ratio * level;
    let max_windows = (cfg.max_duration_s * fs / w as f64).ceil() as usize + 1;
    let mut env = Vec::new();
    // Whether the windows stopped at the end of the record (not at the
    // longest duration measured).
    let mut record_ended = false;
    for k in 0..max_windows {
        let (a, b) = (ip + k * w, ip + (k + 1) * w);
        if b > x.len() {
            record_ended = true;
            break;
        }
        let win = &x[a..b];
        if win.iter().any(|v| !v.is_finite()) {
            return Err(CodaFailure::Gaps);
        }
        env.push(
            win.iter()
                .map(|&v| (f64::from(v) - base).abs())
                .sum::<f64>()
                / w as f64,
        );
    }
    let Some(kp) = (0..env.len()).max_by(|&a, &b| env[a].total_cmp(&env[b])) else {
        return Err(CodaFailure::CodaNotEnded);
    };
    if env[kp] < stop {
        return Err(CodaFailure::NoSignal);
    }
    let Some(k_end) = (kp + 1..env.len()).find(|&k| env[k] < stop) else {
        return Err(if record_ended {
            CodaFailure::CodaNotEnded
        } else {
            CodaFailure::TooLong
        });
    };
    let tau = (ip + k_end * w) as f64 / fs - (tp - z.start);
    if tau > cfg.max_duration_s {
        return Err(CodaFailure::TooLong);
    }
    if tau <= 0.0 {
        return Err(CodaFailure::NoSignal);
    }
    Ok(tau)
}

/// One station's view of the event for Md.
#[derive(Clone, Debug, PartialEq)]
pub struct MdSite<'a> {
    /// The station.
    pub station: StationId,
    /// Instruments in preference order (the first with a vertical is used).
    pub instruments: &'a [Instrument3C],
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// P arrival.
    pub tp: Epoch,
}

/// One station's duration reading.
#[derive(Clone, Debug, PartialEq)]
pub struct MdReading {
    /// The station.
    pub station: StationId,
    /// The instrument id.
    pub instrument: String,
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// Duration from P, s.
    pub tau_s: f64,
    /// The station's Md (with any station correction).
    pub md: f64,
    /// Used in the event Md.
    pub used: bool,
}

/// Above this an event Md is withheld: the duration magnitude (Swarm's or
/// HYPO71's coefficients, fitted to small local events) saturates, and the
/// coda of a larger event outlasts the records it is measured on.
pub const MD_MAX: f64 = 4.5;

/// Why a measured event Md was withheld (not reported as a value).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MdWithheld {
    /// The combined Md (`md`) exceeds [`MD_MAX`].
    AboveLimit {
        /// The Md that was measured.
        md: f64,
    },
    /// At least as many stations' codas outlasted their records
    /// ([`CodaFailure::CodaNotEnded`]) as were measured: the durations that
    /// were measured are the short ones, and the Md is cut short too.
    RecordLimited {
        /// Stations whose coda outlasted the record.
        limited: usize,
        /// Stations measured.
        measured: usize,
    },
}

impl MdWithheld {
    /// The diagnostic detail: `above_limit` or `record_limited`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::AboveLimit { .. } => "above_limit",
            Self::RecordLimited { .. } => "record_limited",
        }
    }
}

/// The event Md.
#[derive(Clone, Debug, PartialEq)]
pub struct MdResult {
    /// `NaN` when too few stations, or when withheld ([`Self::withheld`]).
    pub md: f64,
    /// SD of the used readings.
    pub sd: f64,
    /// Stations used.
    pub n: usize,
    /// The readings.
    pub stations: Vec<MdReading>,
    /// Why each station was not measured.
    pub skipped: Vec<String>,
    /// Stations whose coda outlasted the record ([`CodaFailure::CodaNotEnded`]).
    pub record_limited: usize,
    /// Set when an Md was measured but is not reported: saturated or
    /// record-limited.
    pub withheld: Option<MdWithheld>,
}

impl MdResult {
    /// As a network [`Magnitude`]: amplitude = τ (s), distance = epicentral.
    /// `None` without an Md, or when it was withheld.
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        self.md.is_finite().then(|| Magnitude {
            mag_type: MagType::Md,
            value: self.md,
            uncertainty: self.sd,
            station_magnitudes: self
                .stations
                .iter()
                .map(|r| StationMagnitude {
                    station: r.station.clone(),
                    channel: format!("{}Z", r.instrument.rsplit('.').next().unwrap_or("")),
                    mag_type: MagType::Md,
                    value: r.md,
                    amplitude: r.tau_s,
                    period: None,
                    distance_km: r.delta_km,
                    used: r.used,
                })
                .collect(),
        })
    }
}

/// Md at each site within `max_dist_km` from the first instrument with a
/// vertical whose coda can be measured, combined by `cfg.combine`. A site
/// further away is skipped as `beyond N km`; one without a duration with
/// its first vertical's [`CodaFailure`]. The Md is withheld
/// ([`MdWithheld`]) above [`MD_MAX`], or when at least as many stations'
/// codas outlasted their records as were measured.
pub fn measure_md(sites: &[MdSite<'_>], depth_km: f64, cfg: &MdConfig) -> MdResult {
    let mut stations = Vec::new();
    let mut skipped = Vec::new();
    let mut record_limited = 0usize;
    for s in sites {
        if s.delta_km > cfg.max_dist_km {
            skipped.push(format!("{}: beyond {:.0} km", s.station, cfg.max_dist_km));
            continue;
        }
        let mut first_failure: Option<CodaFailure> = None;
        let found = s.instruments.iter().find_map(|inst| {
            let z = inst.z.as_ref()?;
            match coda_duration(&z.trace, s.tp, cfg) {
                Ok(tau) => Some((inst, tau)),
                Err(why) => {
                    first_failure.get_or_insert(why);
                    None
                }
            }
        });
        match found {
            Some((inst, tau)) => {
                let corr = cfg
                    .station_corrections
                    .get(&s.station.to_string())
                    .copied()
                    .unwrap_or(0.0);
                stations.push(MdReading {
                    station: s.station.clone(),
                    instrument: inst.id.clone(),
                    delta_km: s.delta_km,
                    tau_s: tau,
                    md: cfg.coefficients.md(tau, s.delta_km, depth_km) + corr,
                    used: false,
                });
            }
            None => {
                let why = match first_failure {
                    Some(f) => {
                        if f == CodaFailure::CodaNotEnded {
                            record_limited += 1;
                        }
                        f.reason()
                    }
                    None => "no vertical component",
                };
                skipped.push(format!("{}: {why}", s.station));
            }
        }
    }
    let values: Vec<f64> = stations.iter().map(|r| r.md).collect();
    let (used, md) = combine_values(&values, cfg.combine);
    let mut uv = Vec::new();
    for (r, u) in stations.iter_mut().zip(&used) {
        r.used = *u;
        if *u {
            uv.push(r.md);
        }
    }
    let ok = uv.len() >= cfg.min_stations.max(1) && md.is_finite();
    let withheld = if !ok {
        None
    } else if md > MD_MAX {
        Some(MdWithheld::AboveLimit { md })
    } else if record_limited > 0 && record_limited >= stations.len() {
        Some(MdWithheld::RecordLimited {
            limited: record_limited,
            measured: stations.len(),
        })
    } else {
        None
    };
    MdResult {
        md: if ok && withheld.is_none() {
            md
        } else {
            f64::NAN
        },
        sd: spread(&uv),
        n: uv.len(),
        stations,
        skipped,
        record_limited,
        withheld,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    #[test]
    fn presets() {
        assert!((MdCoefficients::SWARM.md(100.0, 50.0, 10.0) - (1.86 * 2.0 - 0.85)).abs() < 1e-12);
        assert!(
            (MdCoefficients::HYPO71.md(10.0, 100.0, 10.0) - (-0.87 + 2.0 + 0.35)).abs() < 1e-12
        );
        let d = MdCoefficients {
            d: 0.01,
            ..MdCoefficients::HYPO71
        };
        assert!((d.md(10.0, 100.0, 10.0) - (-0.87 + 2.0 + 0.35 + 0.1)).abs() < 1e-12);
        assert!(MdCoefficients::SWARM.md(0.0, 1.0, 1.0).is_nan());
        assert!(MdCoefficients::SWARM.md(f64::NAN, 1.0, 1.0).is_nan());
        assert_eq!(MdCoefficients::default(), MdCoefficients::SWARM);
    }

    /// Noise of mean |x| = 1, then a coda decaying as 100·e^(−t/10): it
    /// reaches 2 (stop_ratio × noise) at t = 10·ln 50 ≈ 39.1 s.
    fn coda_trace(fs: f64) -> Trace {
        let n = (200.0 * fs) as usize;
        let tp = 60.0;
        let data = (0..n)
            .map(|i| {
                let t = i as f64 / fs;
                let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                let amp = if t >= tp {
                    1.0 + 100.0 * (-(t - tp) / 10.0).exp()
                } else {
                    1.0
                };
                (sign * amp) as f32
            })
            .collect();
        Trace::new(Nslc::new("TW", "A", "", "HHZ"), 0.0, fs, data)
    }

    #[test]
    fn coda_of_an_exponential_decay() {
        let cfg = MdConfig {
            smoothing_s: 1.0,
            ..Default::default()
        };
        let tr = coda_trace(50.0);
        let tau = coda_duration(&tr, 60.0, &cfg).unwrap();
        // Envelope 1 + 100 e^(−t/10) < 2 ⇔ t > 10 ln 100 ≈ 46.05 s; windows of 1 s.
        assert!((tau - 47.0).abs() <= 1.0, "{tau}");
        // The noise window [tp − 11, tp − 1] starts before the record.
        assert_eq!(
            coda_duration(&tr, 5.0, &cfg),
            Err(CodaFailure::NoNoiseWindow)
        );
        let mut g = tr.clone();
        g.data[(80.0 * 50.0) as usize] = f32::NAN;
        assert_eq!(coda_duration(&g, 60.0, &cfg), Err(CodaFailure::Gaps));
        let mut gn = tr.clone();
        gn.data[(55.0 * 50.0) as usize] = f32::NAN;
        assert_eq!(coda_duration(&gn, 60.0, &cfg), Err(CodaFailure::Gaps));
        let flat = Trace::new(tr.nslc.clone(), 0.0, 50.0, vec![0.0; 10000]);
        assert_eq!(coda_duration(&flat, 60.0, &cfg), Err(CodaFailure::NoSignal));
        let short = MdConfig {
            max_duration_s: 10.0,
            ..cfg.clone()
        };
        assert_eq!(coda_duration(&tr, 60.0, &short), Err(CodaFailure::TooLong));
        let quiet: Trace = Trace::new(
            tr.nslc.clone(),
            0.0,
            50.0,
            (0..10000)
                .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
                .collect(),
        );
        assert_eq!(
            coda_duration(&quiet, 60.0, &cfg),
            Err(CodaFailure::NoSignal)
        );
        // Cut 30 s after P, while the envelope (≈ 6) is still above 2.
        let cut = Trace::new(tr.nslc.clone(), 0.0, 50.0, tr.data[..90 * 50].to_vec());
        assert_eq!(
            coda_duration(&cut, 60.0, &cfg),
            Err(CodaFailure::CodaNotEnded)
        );
        // Cut at P: nothing after it.
        let at_p = Trace::new(tr.nslc.clone(), 0.0, 50.0, tr.data[..60 * 50].to_vec());
        assert_eq!(
            coda_duration(&at_p, 60.0, &cfg),
            Err(CodaFailure::CodaNotEnded)
        );
        let bad = MdConfig {
            noise_window_s: 0.0,
            ..cfg.clone()
        };
        assert_eq!(
            coda_duration(&tr, 60.0, &bad),
            Err(CodaFailure::InvalidSettings)
        );
    }

    #[test]
    fn coda_failure_reasons_are_what_the_diagnostics_classify() {
        assert_eq!(
            CodaFailure::NoNoiseWindow.reason(),
            "no noise window before P"
        );
        assert_eq!(
            CodaFailure::CodaNotEnded.to_string(),
            "short record: coda not ended"
        );
        assert_eq!(CodaFailure::Gaps.reason(), "gaps");
        assert_eq!(CodaFailure::NoSignal.reason(), "no signal above noise");
        assert_eq!(CodaFailure::TooLong.reason(), "coda longer than max");
        assert_eq!(
            CodaFailure::InvalidSettings.reason(),
            "invalid coda settings"
        );
    }

    fn vertical(tr: Trace) -> Instrument3C {
        Instrument3C {
            id: "A..HH".into(),
            borehole: false,
            z: Some(crate::input::Component {
                trace: tr,
                response: None,
            }),
            n: None,
            e: None,
        }
    }

    fn site<'a>(sta: &str, inst: &'a [Instrument3C]) -> MdSite<'a> {
        MdSite {
            station: StationId::new("TW", sta),
            instruments: inst,
            delta_km: 20.0,
            tp: 60.0,
        }
    }

    /// One measured station and two whose coda outlasts the record: the Md
    /// is withheld as record-limited; with only one cut short it stands.
    #[test]
    fn record_limited_md_is_withheld() {
        let cfg = MdConfig {
            smoothing_s: 1.0,
            ..Default::default()
        };
        let tr = coda_trace(50.0);
        let cut = Trace::new(tr.nslc.clone(), 0.0, 50.0, tr.data[..90 * 50].to_vec());
        let whole = [vertical(tr)];
        let short = [vertical(cut)];
        let r = measure_md(
            &[site("A", &whole), site("B", &short), site("C", &short)],
            10.0,
            &cfg,
        );
        assert!(r.md.is_nan() && r.to_magnitude().is_none());
        assert_eq!(r.n, 1);
        assert_eq!(r.record_limited, 2);
        assert_eq!(
            r.withheld,
            Some(MdWithheld::RecordLimited {
                limited: 2,
                measured: 1
            })
        );
        assert_eq!(r.withheld.unwrap().code(), "record_limited");
        assert_eq!(
            r.skipped,
            vec![
                "TW.B: short record: coda not ended".to_string(),
                "TW.C: short record: coda not ended".to_string()
            ]
        );
        let r = measure_md(
            &[site("A", &whole), site("D", &whole), site("B", &short)],
            10.0,
            &cfg,
        );
        assert!(r.md.is_finite() && r.withheld.is_none());
        assert_eq!(r.record_limited, 1);
        // Nothing measured: no Md, nothing withheld (the skips explain it).
        let r = measure_md(&[site("B", &short)], 10.0, &cfg);
        assert!(r.md.is_nan() && r.withheld.is_none());
    }

    /// An Md above [`MD_MAX`] is withheld with the value it had.
    #[test]
    fn md_above_the_limit_is_withheld() {
        let cfg = MdConfig {
            smoothing_s: 1.0,
            coefficients: MdCoefficients {
                a: 3.0,
                ..MdCoefficients::SWARM
            },
            ..Default::default()
        };
        let whole = [vertical(coda_trace(50.0))];
        let r = measure_md(&[site("A", &whole)], 10.0, &cfg);
        let tau = r.stations[0].tau_s;
        let md = 3.0 + 1.86 * tau.log10();
        assert!(md > MD_MAX);
        assert!(r.md.is_nan() && r.to_magnitude().is_none());
        match r.withheld {
            Some(MdWithheld::AboveLimit { md: m }) => assert!((m - md).abs() < 1e-12),
            other => panic!("{other:?}"),
        }
        assert_eq!(r.withheld.unwrap().code(), "above_limit");
    }

    #[test]
    fn network_md() {
        let tr = coda_trace(50.0);
        let inst = Instrument3C {
            id: "A..HH".into(),
            borehole: false,
            z: Some(crate::input::Component {
                trace: tr,
                response: None,
            }),
            n: None,
            e: None,
        };
        let site = MdSite {
            station: StationId::new("TW", "A"),
            instruments: std::slice::from_ref(&inst),
            delta_km: 20.0,
            tp: 60.0,
        };
        let mut cfg = MdConfig {
            smoothing_s: 1.0,
            ..Default::default()
        };
        cfg.station_corrections.insert("TW.A".into(), 0.1);
        let far = MdSite {
            delta_km: 500.0,
            ..site.clone()
        };
        let nothing = MdSite {
            instruments: &[],
            station: StationId::new("TW", "B"),
            ..site.clone()
        };
        let r = measure_md(&[site, far, nothing], 10.0, &cfg);
        assert_eq!(r.n, 1);
        assert_eq!(
            r.skipped,
            vec![
                "TW.A: beyond 300 km".to_string(),
                "TW.B: no vertical component".to_string()
            ]
        );
        assert_eq!((r.record_limited, r.withheld), (0, None));
        let tau = r.stations[0].tau_s;
        assert!((r.md - (1.86 * tau.log10() - 0.85 + 0.1)).abs() < 1e-12);
        let m = r.to_magnitude().unwrap();
        assert_eq!(m.mag_type, MagType::Md);
        assert_eq!(m.station_magnitudes[0].amplitude, tau);
        let none = measure_md(&[], 10.0, &cfg);
        assert!(none.md.is_nan() && none.to_magnitude().is_none());
    }
}
