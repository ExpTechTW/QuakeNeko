//! Mpd, the magnitude from Pd — the peak vertical displacement of the first
//! seconds of P (Wu & Kanamori 2005; CWA's early-warning magnitude) — a port
//! of gdms-eq `internal/magnitude/pd.go`:
//!
//! `Mpd = 1.088 log10 Pd + 1.673 log10 R + 5.003` (Pd cm, R hypocentral km),
//!
//! fitted by gdms-eq to CWA's ML. The vertical record from `pre` s before P
//! has its pre-P mean removed and is integrated to displacement with a
//! causal 2-pole 0.5 Hz Butterworth high-pass after each integration; Pd is
//! its largest |value| from P to `P + window` (or the predicted S, or the
//! next event's arrival). The event Mpd is the median of the stations within
//! 0.5 of the median of all.

use crate::config::PdConfig;
use crate::input::{ENDS_EARLY, Instrument3C, cut, finite_runs, starts_late};
use crate::network::{Combine, combine_values, median};
use crate::qualifier::{BoundReason, MPD_LOWER_BOUND};
use qn_core::{Epoch, MagType, Magnitude, StationId, StationMagnitude};
use qn_dsp::{Band, GroundMotion, butter, sosfilt};

/// gdms-eq `mpdA`.
pub const MPD_A: f64 = 1.088;
/// gdms-eq `mpdB`.
pub const MPD_B: f64 = 1.673;
/// gdms-eq `mpdC`.
pub const MPD_C: f64 = 5.003;
/// How long before P a record must start for Pd (the pre-P mean), s.
pub const PD_MIN_LEAD_S: f64 = 2.0;

/// A station's Mpd from Pd in cm at hypocentral distance `r_km` (gdms-eq `MpdOf`).
pub fn mpd_of(pd_cm: f64, r_km: f64) -> f64 {
    MPD_A * pd_cm.log10() + MPD_B * r_km.log10() + MPD_C
}

/// One station's view of the event for Pd (gdms-eq `PdSite`).
#[derive(Clone, Debug, PartialEq)]
pub struct PdSite<'a> {
    /// The station.
    pub station: StationId,
    /// Instruments in preference order.
    pub instruments: &'a [Instrument3C],
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// P arrival: the pick where there is one.
    pub tp: Epoch,
    /// Predicted S (the window ends there at the latest).
    pub ts: Option<Epoch>,
    /// The next event's arrival, when one follows.
    pub until: Option<Epoch>,
    /// `tp` is a pick, not a prediction.
    pub picked: bool,
}

/// One instrument's measurement (gdms-eq `PdReading`).
#[derive(Clone, Debug, PartialEq)]
pub struct PdReading {
    /// The station.
    pub station: StationId,
    /// The instrument id.
    pub instrument: String,
    /// Read on a borehole sensor.
    pub borehole: bool,
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// Peak displacement, cm.
    pub pd_cm: f64,
    /// Seconds of P measured.
    pub win_s: f64,
    /// Peak high-passed velocity in the P window over its pre-P peak.
    pub snr: f64,
    /// Pd over the pre-P displacement peak.
    pub snr_d: f64,
    /// The station's Mpd.
    pub m: f64,
    /// Used in the event Mpd.
    pub used: bool,
}

impl PdReading {
    /// As a [`StationMagnitude`]: amplitude = Pd (cm), period = window (s),
    /// distance = hypocentral, channel = band + `Z`.
    pub fn to_station_magnitude(&self) -> StationMagnitude {
        let band = self.instrument.rsplit('.').next().unwrap_or("");
        StationMagnitude {
            station: self.station.clone(),
            channel: format!("{band}Z"),
            mag_type: MagType::Mpd,
            value: self.m,
            amplitude: self.pd_cm,
            period: Some(self.win_s),
            distance_km: self.r_km,
            used: self.used,
        }
    }
}

/// The event Mpd (gdms-eq `PdResult`).
#[derive(Clone, Debug, PartialEq)]
pub struct PdResult {
    /// `NaN` when fewer than `min_stations` were used.
    pub m: f64,
    /// Stations used.
    pub n: usize,
    /// Every reading taken.
    pub stations: Vec<PdReading>,
    /// Why each instrument tried was not used.
    pub skipped: Vec<String>,
}

impl PdResult {
    /// [`BoundReason::PdSaturation`] when the event Mpd is at least
    /// [`MPD_LOWER_BOUND`] (the 3 s P window saturates): it is only a lower
    /// bound. `None` below it or without an Mpd.
    pub fn bound_reason(&self) -> Option<BoundReason> {
        (self.m.is_finite() && self.m >= MPD_LOWER_BOUND).then_some(BoundReason::PdSaturation)
    }

    /// As a network [`Magnitude`] (uncertainty: SD of the used readings).
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        self.m.is_finite().then(|| {
            let used: Vec<f64> = self
                .stations
                .iter()
                .filter(|s| s.used)
                .map(|s| s.m)
                .collect();
            Magnitude {
                mag_type: MagType::Mpd,
                value: self.m,
                uncertainty: crate::network::spread(&used),
                station_magnitudes: self
                    .stations
                    .iter()
                    .map(PdReading::to_station_magnitude)
                    .collect(),
            }
        })
    }
}

/// gdms-eq `combinePd`: the stations within `tolerance` of the median of all
/// are used and the event's Mpd is their median; two groups more than a unit
/// apart leave none near the median between them, and the event gets none.
/// `NaN` when fewer than `max(min_stations, 1)` are used.
pub fn combine_pd(res: &mut PdResult, min_stations: usize, tolerance: f64) {
    res.m = f64::NAN;
    res.n = 0;
    if res.stations.is_empty() {
        return;
    }
    let values: Vec<f64> = res.stations.iter().map(|r| r.m).collect();
    let (used, _) = combine_values(&values, Combine::MedianWithinMedian { tolerance });
    let mut u = Vec::new();
    for (r, f) in res.stations.iter_mut().zip(&used) {
        r.used = *f;
        if *f {
            u.push(r.m);
        }
    }
    res.n = u.len();
    if res.n >= min_stations.max(1) {
        res.m = median(&u);
    }
}

/// gdms-eq's `integrate`: running sum `v / fs`, then the causal high-pass
/// `hp` (Pd's 2-pole high-pass after each integration). Also the
/// likelihood's Pd noise level (`qn-pipeline`) integrates with it.
pub fn integrate(y: &mut [f64], fs: f64, hp: &[qn_dsp::Sos]) {
    let mut sum = 0.0;
    for v in y.iter_mut() {
        sum += *v / fs;
        *v = sum;
    }
    sosfilt(hp, y);
}

fn peak(y: &[f64]) -> f64 {
    y.iter().fold(0.0f64, |m, v| m.max(v.abs()))
}

/// gdms-eq `PdOne`: Pd on one instrument's vertical. `Err` carries gdms-eq's
/// reason string.
pub fn pd_one(
    site: &PdSite<'_>,
    instr: &Instrument3C,
    cfg: &PdConfig,
) -> Result<PdReading, String> {
    let cfg = cfg.with_defaults();
    let from = site.tp - cfg.pre;
    let mut to = site.tp + cfg.window;
    if let Some(ts) = site.ts
        && ts < to
    {
        to = ts;
    }
    if let Some(u) = site.until
        && u < to
    {
        to = u;
    }
    let win = to - site.tp;
    if win < cfg.min_win {
        return Err(format!("P window {win:.1} s"));
    }
    let z = instr
        .z
        .as_ref()
        .ok_or_else(|| format!("wave: {}Z missing", instr.band()))?;
    let seg = cut(&z.trace, from, to);
    // Nothing of the record falls in the window: it starts after the P
    // window (a triggered record) or ends before it.
    if seg.is_empty() {
        return Err(if z.trace.start >= to {
            starts_late(site.tp, z.trace.start, PD_MIN_LEAD_S)
        } else {
            ENDS_EARLY.into()
        });
    }
    let segments = finite_runs(&seg.data);
    if segments != 1 {
        return Err(format!("{segments} segments (gaps)"));
    }
    let fs = seg.rate;
    // The record may start a little late; 2 s before P is enough for the mean.
    let i0 = ((site.tp - seg.start) * fs).round() as isize;
    if i0 < (PD_MIN_LEAD_S * fs) as isize {
        return Err(starts_late(site.tp, seg.start, PD_MIN_LEAD_S));
    }
    if seg.end_exclusive() < to - 0.02 {
        return Err(ENDS_EARLY.into());
    }
    let i0 = i0 as usize;
    let resp = z.response.as_ref().ok_or("no RESP epoch")?;
    let motion = resp.motion()?;
    let mut x = Vec::with_capacity(seg.len());
    for &v in &seg.data {
        let v = v as f64;
        if v.abs() >= cfg.clip_counts {
            return Err("clipped".into());
        }
        x.push(v / resp.sensitivity);
    }
    if i0 > x.len() {
        return Err(ENDS_EARLY.into());
    }
    let m = x[..i0].iter().sum::<f64>() / i0 as f64;
    x.iter_mut().for_each(|v| *v -= m);
    let hp = butter(2, Band::Highpass(cfg.high_pass), fs).map_err(|e| e.to_string())?;
    match motion {
        GroundMotion::Velocity => sosfilt(&hp, &mut x),
        _ => integrate(&mut x, fs, &hp),
    }
    // x is velocity now.
    let i1 = (i0 + (win * fs).round() as usize).min(x.len());
    let n_lo = (0.5 * fs) as usize;
    let n_hi = i0.saturating_sub((0.2 * fs) as usize).max(n_lo);
    let vn = peak(&x[n_lo.min(x.len())..n_hi.min(x.len())]);
    let vs = peak(&x[i0..i1]);
    integrate(&mut x, fs, &hp);
    let dn = peak(&x[n_lo.min(x.len())..n_hi.min(x.len())]);
    let pd_cm = peak(&x[i0..i1]) * 100.0;
    let mut r = PdReading {
        station: site.station.clone(),
        instrument: instr.id.clone(),
        borehole: instr.borehole,
        r_km: site.r_km,
        pd_cm,
        win_s: (i1 - i0) as f64 / fs,
        snr: f64::INFINITY,
        snr_d: f64::INFINITY,
        m: f64::NAN,
        used: false,
    };
    if vn > 0.0 {
        r.snr = vs / vn;
    }
    if dn > 0.0 {
        r.snr_d = r.pd_cm / 100.0 / dn;
    }
    if r.pd_cm.is_nan() || r.pd_cm <= 0.0 {
        return Err("no signal".into());
    }
    Ok(r)
}

/// gdms-eq `MeasurePd`: at each site within `max_r` (a site further away is
/// skipped as `beyond N km`, hypocentral), the first instrument whose P
/// stands out (`snr >= min_snr`), then [`combine_pd`].
pub fn measure_pd(sites: &[PdSite<'_>], cfg: &PdConfig) -> PdResult {
    let cfg = cfg.with_defaults();
    let mut res = PdResult {
        m: f64::NAN,
        n: 0,
        stations: vec![],
        skipped: vec![],
    };
    for s in sites {
        if s.r_km > cfg.max_r {
            res.skipped
                .push(format!("{}: beyond {:.0} km", s.station, cfg.max_r));
            continue;
        }
        let mut why = Vec::new();
        for inst in s.instruments {
            let reading = pd_one(s, inst, &cfg).and_then(|r| {
                if r.snr < cfg.min_snr {
                    Err(format!("P SNR {:.1}", r.snr))
                } else {
                    Ok(r)
                }
            });
            match reading {
                Err(reason) => why.push(format!("{}: {reason}", inst.id)),
                Ok(mut r) => {
                    r.m = mpd_of(r.pd_cm, r.r_km);
                    if r.borehole {
                        r.m += cfg.borehole_corr;
                    }
                    res.stations.push(r);
                    why.clear();
                    break;
                }
            }
        }
        res.skipped.extend(why);
    }
    combine_pd(&mut res, cfg.min_stations, cfg.outlier_tolerance);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(m: f64) -> PdReading {
        PdReading {
            station: StationId::new("TW", "A"),
            instrument: "A.10.HN".into(),
            borehole: false,
            r_km: 10.0,
            pd_cm: 0.1,
            win_s: 3.0,
            snr: 5.0,
            snr_d: 5.0,
            m,
            used: false,
        }
    }

    /// gdms-eq pd_test.go TestCombinePd.
    #[test]
    fn combine_pd_matches_gdms_table() {
        let nan = f64::NAN;
        for (name, ms, min, want, n) in [
            ("one station", vec![2.1], 1, 2.1, 1),
            ("two that agree", vec![2.1, 2.5], 1, 2.3, 2),
            ("two a unit and more apart", vec![1.9, 3.1], 1, nan, 0),
            ("an outlier dropped", vec![2.0, 2.2, 2.3, 3.4], 1, 2.2, 3),
            (
                "four split two and two",
                vec![1.8, 1.9, 3.0, 3.1],
                1,
                nan,
                0,
            ),
            ("fewer than asked", vec![2.0, 3.4, 3.5], 3, nan, 2),
            ("none", vec![], 1, nan, 0),
        ] {
            let mut r = PdResult {
                m: 0.0,
                n: 9,
                stations: ms.into_iter().map(reading).collect(),
                skipped: vec![],
            };
            combine_pd(&mut r, min, 0.5);
            let same = (r.m.is_nan() && f64::is_nan(want)) || (r.m - want).abs() < 1e-9;
            assert!(same && r.n == n, "{name}: {} from {}", r.m, r.n);
        }
    }

    fn vertical(start: f64) -> Instrument3C {
        Instrument3C {
            id: "A.10.HN".into(),
            borehole: false,
            z: Some(crate::input::Component {
                trace: qn_core::Trace::new(
                    qn_core::Nslc::new("TW", "A", "10", "HNZ"),
                    start,
                    100.0,
                    vec![1.0; 6000],
                ),
                response: None,
            }),
            n: None,
            e: None,
        }
    }

    /// A triggered record that starts after the P window says so (it read
    /// "0 segments (gaps)"), and so does one that starts inside it, each
    /// with how far from P it starts; a site beyond `max_r` is skipped by
    /// distance.
    #[test]
    fn late_records_and_far_sites_say_why() {
        fn site<'a>(sta: &str, instruments: &'a [Instrument3C], r_km: f64) -> PdSite<'a> {
            PdSite {
                station: StationId::new("TW", sta),
                instruments,
                r_km,
                tp: 60.0,
                ts: None,
                until: None,
                picked: true,
            }
        }
        let cfg = PdConfig::default();
        let late = [vertical(100.0)];
        let inside = [vertical(59.0)];
        assert_eq!(
            pd_one(&site("A", &late, 50.0), &late[0], &cfg),
            Err("record starts 40.0 s after P (needs 2 s)".to_string())
        );
        assert_eq!(
            pd_one(&site("A", &inside, 50.0), &inside[0], &cfg),
            Err("record starts 1.0 s before P (needs 2 s)".to_string())
        );
        let early = [vertical(0.0)];
        assert_eq!(
            pd_one(&site("A", &early, 50.0), &early[0], &cfg),
            Err("record ends before the signal window".to_string())
        );
        let r = measure_pd(&[site("A", &late, 50.0), site("B", &late, 151.0)], &cfg);
        assert!(r.m.is_nan());
        assert_eq!(
            r.skipped,
            [
                "A.10.HN: record starts 40.0 s after P (needs 2 s)",
                "TW.B: beyond 150 km"
            ]
        );
    }

    #[test]
    fn mpd_from_six_is_a_lower_bound() {
        let result = |m: f64| PdResult {
            m,
            n: 1,
            stations: vec![reading(m)],
            skipped: vec![],
        };
        assert_eq!(result(5.99).bound_reason(), None);
        assert_eq!(result(6.0).bound_reason(), Some(BoundReason::PdSaturation));
        assert_eq!(result(6.3).bound_reason(), Some(BoundReason::PdSaturation));
        assert_eq!(result(f64::NAN).bound_reason(), None);
    }

    #[test]
    fn formula_and_conversion() {
        assert!((mpd_of(1.0, 1.0) - MPD_C).abs() < 1e-15);
        assert!((mpd_of(0.01, 100.0) - (1.088 * -2.0 + 1.673 * 2.0 + 5.003)).abs() < 1e-12);
        let mut r = PdResult {
            m: 0.0,
            n: 0,
            stations: vec![reading(2.0), reading(2.2)],
            skipped: vec![],
        };
        combine_pd(&mut r, 1, 0.5);
        let m = r.to_magnitude().unwrap();
        assert_eq!(m.mag_type, MagType::Mpd);
        assert_eq!(m.station_magnitudes[0].channel, "HNZ");
        assert_eq!(m.station_magnitudes[0].period, Some(3.0));
        assert!((m.value - 2.1).abs() < 1e-12);
    }
}
