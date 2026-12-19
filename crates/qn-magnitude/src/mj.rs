//! Mj, the Japan Meteorological Agency's displacement magnitude, by
//! Tsuboi's (1954) formula as JMA uses it for shallow events:
//!
//! `Mj = log10 A + 1.73 log10 Δ − 0.83`, A in μm, Δ epicentral km,
//!
//! with `A = √(A_N² + A_E²)` from the peaks of the two horizontals of a
//! displacement seismograph of natural period 5 s and damping 0.55
//! ([`qn_dsp::Seismograph::JMA_DISPLACEMENT`]) driven by the ground motion
//! (acceleration from strong-motion records, velocity from seismometers;
//! counts over the overall sensitivity, as Mpd and Mw read them).
//!
//! Unlike ML, the record only has to hold the peak (S and surface waves),
//! not a noise window before P, so triggered strong-motion records that
//! start near or after P still count. A component whose peak lies in the
//! first or last `edge_s` of its record may have missed the true peak: the
//! station is left out as record-limited. Short-period seismometers (`EH`,
//! `SH`) are not flat at 5 s and are not used. The event Mj is the median of
//! the stations within `max_dist_km` (2000 km).
//!
//! The result says how far it can be taken ([`MjResult::qualifier`]): at or
//! above [`crate::qualifier::MJ_LOWER_BOUND`] it is a lower bound; deeper
//! than [`MJ_MAX_DEPTH_KM`] the shallow formula does not strictly apply;
//! outside Japan ([`in_mj_region`]) it is outside its calibration region.

use crate::config::MjConfig;
use crate::input::{ENDS_EARLY, Instrument3C, cut, finite_runs};
use crate::network::{Combine, combine_values, spread};
use crate::qualifier::{BoundReason, MJ_LOWER_BOUND, MagnitudeQualifier, SourcePlace};
use qn_core::{Epoch, Hypocenter, MagType, Magnitude, StationId, StationMagnitude};
use qn_dsp::{Seismograph, demean, seismograph, taper_seconds};

/// Tsuboi's distance coefficient.
pub const MJ_B: f64 = 1.73;
/// Tsuboi's constant (JMA, A in μm).
pub const MJ_C: f64 = -0.83;
/// Deeper than this, km, Tsuboi's shallow-event formula does not strictly
/// apply (JMA uses it for depths to 60 km).
pub const MJ_MAX_DEPTH_KM: f64 = 60.0;
/// Latitude span, degrees N, of the region the formula is calibrated for.
pub const MJ_REGION_LAT: (f64, f64) = (24.0, 50.0);
/// Longitude span, degrees E, of that region.
pub const MJ_REGION_LON: (f64, f64) = (123.0, 155.0);

/// μm per metre.
const UM_PER_M: f64 = 1e6;

/// A station's Mj from the vector-sum amplitude `a_um` (μm) at epicentral
/// distance `delta_km`.
pub fn mj_of(a_um: f64, delta_km: f64) -> f64 {
    a_um.log10() + MJ_B * delta_km.log10() + MJ_C
}

/// Whether an epicentre lies in and around Japan, where Tsuboi's formula
/// was fitted: 24–50° N, 123–155° E, edges included.
pub fn in_mj_region(lat: f64, lon: f64) -> bool {
    (MJ_REGION_LAT.0..=MJ_REGION_LAT.1).contains(&lat)
        && (MJ_REGION_LON.0..=MJ_REGION_LON.1).contains(&lon)
}

/// One station's view of the event for Mj.
#[derive(Clone, Debug, PartialEq)]
pub struct MjSite<'a> {
    /// The station.
    pub station: StationId,
    /// Instruments in preference order (the first giving a reading wins).
    pub instruments: &'a [Instrument3C],
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// P arrival (predicted, or the pick).
    pub tp: Epoch,
    /// Predicted S arrival.
    pub ts: Epoch,
    /// When the next event reaches the station: the window ends there.
    pub until: Option<Epoch>,
}

/// One station's reading.
#[derive(Clone, Debug, PartialEq)]
pub struct MjReading {
    /// The station.
    pub station: StationId,
    /// The instrument id (`STA.LOC.BAND`).
    pub instrument: String,
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// North displacement-seismograph peak, μm.
    pub amp_n_um: f64,
    /// East peak, μm.
    pub amp_e_um: f64,
    /// The station Mj.
    pub mj: f64,
    /// Used in the event Mj.
    pub used: bool,
}

impl MjReading {
    /// The vector-sum amplitude `√(A_N² + A_E²)`, μm.
    pub fn amplitude_um(&self) -> f64 {
        self.amp_n_um.hypot(self.amp_e_um)
    }

    /// As a [`StationMagnitude`]: amplitude = vector sum (μm), period = the
    /// seismograph's 5 s, distance = epicentral, channel = band + `?`.
    pub fn to_station_magnitude(&self, period: f64) -> StationMagnitude {
        let band = self.instrument.rsplit('.').next().unwrap_or("");
        StationMagnitude {
            station: self.station.clone(),
            channel: format!("{band}?"),
            mag_type: MagType::Mj,
            value: self.mj,
            amplitude: self.amplitude_um(),
            period: Some(period),
            distance_km: self.delta_km,
            used: self.used,
        }
    }
}

/// The event Mj.
#[derive(Clone, Debug, PartialEq)]
pub struct MjResult {
    /// The median of the station Mjs; `NaN` below `min_stations`.
    pub mj: f64,
    /// Standard deviation of the station Mjs (`NaN` below two).
    pub sd: f64,
    /// Stations used.
    pub n: usize,
    /// Every reading taken.
    pub stations: Vec<MjReading>,
    /// Why each station or instrument tried was not used.
    pub skipped: Vec<String>,
    /// Stations left out because the record may have missed the peak.
    pub record_limited: usize,
    /// The seismograph period the amplitudes were read with, s.
    pub period: f64,
    /// The epicentre lies outside Japan ([`in_mj_region`]).
    pub out_of_region: bool,
    /// The focus is deeper than [`MJ_MAX_DEPTH_KM`].
    pub deep_source: bool,
}

impl MjResult {
    /// [`BoundReason::MjSaturation`] when the event Mj is at least
    /// [`MJ_LOWER_BOUND`]; `None` below it or without an Mj.
    pub fn bound_reason(&self) -> Option<BoundReason> {
        (self.mj.is_finite() && self.mj >= MJ_LOWER_BOUND).then_some(BoundReason::MjSaturation)
    }

    /// The flags of the event Mj (lower bound, outside Japan, too deep);
    /// `None` without an Mj.
    pub fn qualifier(&self) -> Option<MagnitudeQualifier> {
        self.mj.is_finite().then(|| MagnitudeQualifier {
            deep_source: self.deep_source,
            ..MagnitudeQualifier::new(MagType::Mj, self.bound_reason(), self.out_of_region)
        })
    }

    /// As a network [`Magnitude`] (uncertainty: SD of the used readings);
    /// `None` without an Mj.
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        self.mj.is_finite().then(|| Magnitude {
            mag_type: MagType::Mj,
            value: self.mj,
            uncertainty: self.sd,
            station_magnitudes: self
                .stations
                .iter()
                .map(|r| r.to_station_magnitude(self.period))
                .collect(),
        })
    }
}

/// The station readings combined: all are used, the event Mj is their
/// median (`NaN` below `max(min_stations, 1)`), the spread their SD.
pub fn combine_mj(res: &mut MjResult, min_stations: usize) {
    let values: Vec<f64> = res.stations.iter().map(|r| r.mj).collect();
    let (used, mj) = combine_values(&values, Combine::Median);
    let mut u = Vec::new();
    for (r, f) in res.stations.iter_mut().zip(&used) {
        r.used = *f;
        if *f {
            u.push(r.mj);
        }
    }
    res.n = u.len();
    res.sd = spread(&u);
    res.mj = if res.n >= min_stations.max(1) {
        mj
    } else {
        f64::NAN
    };
}

/// Why a reading is not taken: a record that may have missed the peak
/// counts towards [`MjResult::record_limited`].
#[derive(Clone, Debug, PartialEq)]
enum Skip {
    /// The reason string.
    Other(String),
    /// The peak lies at an end of the record (the reason string).
    RecordLimited(String),
}

/// The skip reason of a component whose peak lies at the start of a record
/// that began after P: the record may have missed the peak.
const STARTS_AFTER_PEAK: &str = "record starts after the peak";
/// … at the end of the record: the amplitude may still be growing.
const ENDS_BEFORE_PEAK: &str = "record ends before the peak";
/// A record that starts after the whole signal window.
const STARTS_AFTER_WINDOW: &str = "record starts after the signal window";

/// One instrument's two horizontal displacement-seismograph peaks, μm.
fn mj_one(site: &MjSite<'_>, instr: &Instrument3C, cfg: &MjConfig) -> Result<MjReading, Skip> {
    let other = |s: String| Skip::Other(s);
    let band = instr.band();
    if matches!(band, "EH" | "SH") {
        return Err(other("short-period sensor".into()));
    }
    let from = site.tp - cfg.pre_s;
    let mut to = site.ts + cfg.post_s.max(3.0 * (site.ts - site.tp));
    if let Some(u) = site.until
        && u < to
    {
        if u < site.ts + cfg.edge_s {
            return Err(other("next event arrives with S".into()));
        }
        to = u;
    }
    let pendulum = Seismograph {
        period: cfg.period,
        damping: cfg.damping,
    };
    let mut amps = [0.0; 2];
    for (k, (name, c)) in [("N", &instr.n), ("E", &instr.e)].into_iter().enumerate() {
        let c = c
            .as_ref()
            .ok_or_else(|| other(format!("wave: {band}{name} missing")))?;
        let resp = c
            .response
            .as_ref()
            .ok_or_else(|| other("no RESP epoch".into()))?;
        let motion = resp.motion().map_err(other)?;
        let full = &c.trace;
        // The record must reach past S: the peak comes with S or later.
        if full.end_exclusive() < site.ts + cfg.edge_s {
            return Err(other("record ends before S".into()));
        }
        let seg = cut(full, from, to);
        if seg.is_empty() {
            // It ends before `from` (caught above) or starts after `to`.
            return Err(other(STARTS_AFTER_WINDOW.into()));
        }
        let segments = finite_runs(&seg.data);
        if segments != 1 {
            return Err(other(format!("{segments} segments (gaps)")));
        }
        let fs = seg.rate;
        let mut x = Vec::with_capacity(seg.len());
        for &v in &seg.data {
            let v = f64::from(v);
            if v.abs() >= cfg.clip_counts {
                return Err(other("clipped".into()));
            }
            x.push(v / resp.sensitivity);
        }
        demean(&mut x);
        taper_seconds(&mut x, fs, cfg.taper_s);
        let y = seismograph(&x, fs, motion, &pendulum).map_err(|e| other(e.to_string()))?;
        let Some((i, peak)) = y
            .iter()
            .map(|v| v.abs())
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            return Err(other(ENDS_EARLY.into()));
        };
        if !(peak.is_finite() && peak > 0.0) {
            return Err(other("no signal".into()));
        }
        let edge = (cfg.edge_s * fs).round() as usize;
        let late_start = seg.start > from + 1.0 / fs;
        let lead = edge + (cfg.taper_s * fs).round() as usize;
        if i + edge >= y.len() {
            return Err(Skip::RecordLimited(ENDS_BEFORE_PEAK.into()));
        }
        if late_start && i < lead {
            return Err(Skip::RecordLimited(STARTS_AFTER_PEAK.into()));
        }
        amps[k] = peak * UM_PER_M;
    }
    Ok(MjReading {
        station: site.station.clone(),
        instrument: instr.id.clone(),
        delta_km: site.delta_km,
        amp_n_um: amps[0],
        amp_e_um: amps[1],
        mj: mj_of(amps[0].hypot(amps[1]), site.delta_km),
        used: false,
    })
}

/// Mj at each site within `max_dist_km` (a site further away is skipped as
/// `beyond N km`) from the first instrument giving a reading, combined by
/// [`combine_mj`]. `hypo` gives the region and depth flags. A site without a
/// reading where an instrument's record may have missed the peak counts as
/// record-limited.
pub fn measure_mj(sites: &[MjSite<'_>], hypo: &Hypocenter, cfg: &MjConfig) -> MjResult {
    let cfg = cfg.with_defaults();
    let (out_of_region, deep_source) = SourcePlace {
        in_taiwan: true,
        hypocentre: Some(*hypo),
    }
    .mj_notes();
    let mut res = MjResult {
        mj: f64::NAN,
        sd: f64::NAN,
        n: 0,
        stations: vec![],
        skipped: vec![],
        record_limited: 0,
        period: cfg.period,
        out_of_region,
        deep_source,
    };
    for s in sites {
        if s.delta_km > cfg.max_dist_km {
            res.skipped
                .push(format!("{}: beyond {:.0} km", s.station, cfg.max_dist_km));
            continue;
        }
        let mut why: Vec<String> = Vec::new();
        let mut limited = false;
        let mut found = None;
        for inst in s.instruments {
            match mj_one(s, inst, &cfg) {
                Ok(r) => {
                    found = Some(r);
                    break;
                }
                Err(Skip::Other(reason)) => why.push(format!("{}: {reason}", inst.id)),
                Err(Skip::RecordLimited(reason)) => {
                    limited = true;
                    why.push(format!("{}: {reason}", inst.id));
                }
            }
        }
        match found {
            Some(r) => res.stations.push(r),
            None => {
                if limited {
                    res.record_limited += 1;
                }
                if s.instruments.is_empty() {
                    why.push(format!("{}: no instrument", s.station));
                }
                res.skipped.extend(why);
            }
        }
    }
    combine_mj(&mut res, cfg.min_stations);
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{ChannelResponse, Component};
    use qn_core::{Nslc, ResponseUnits, Trace};
    use std::f64::consts::PI;

    const FS: f64 = 100.0;
    const T0: f64 = 1_000_000.0;

    /// A horizontal component from samples in SI units (m/s², m/s, …),
    /// stored at 100 counts per unit (for acceleration 1 count = 1 gal, as
    /// the JMA CSV reader gives).
    fn component_of(cha: &str, start: f64, samples: &[f64], units: ResponseUnits) -> Component {
        let data = samples.iter().map(|v| (v * 100.0) as f32).collect();
        Component {
            trace: Trace::new(Nslc::new("JP", "A", "", cha), start, FS, data),
            response: Some(ChannelResponse {
                sensitivity: 100.0,
                units,
                paz: None,
            }),
        }
    }

    /// `f(t)` sampled at 100 Hz from `start` for `secs`.
    fn sampled(start: f64, secs: f64, f: &dyn Fn(f64) -> f64) -> Vec<f64> {
        (0..(secs * FS) as usize)
            .map(|i| f(start + i as f64 / FS))
            .collect()
    }

    /// A component starting at `start`, `secs` long, holding `f(t)`.
    fn component(
        cha: &str,
        start: f64,
        secs: f64,
        f: &dyn Fn(f64) -> f64,
        units: ResponseUnits,
    ) -> Component {
        component_of(cha, start, &sampled(start, secs, f), units)
    }

    fn instrument(band: &str, n: Component, e: Component) -> Instrument3C {
        Instrument3C {
            id: format!("A..{band}"),
            borehole: false,
            z: None,
            n: Some(n),
            e: Some(e),
        }
    }

    /// A 2 s sine burst of ground displacement amplitude `d` m (as
    /// acceleration), tapered in and out over 20 s centred on `t_peak`.
    fn burst(d: f64, t_peak: f64) -> impl Fn(f64) -> f64 {
        let w = 2.0 * PI / 2.0;
        move |t: f64| {
            let u = (t - t_peak) / 10.0;
            if u.abs() >= 1.0 {
                return 0.0;
            }
            let env = 0.5 * (1.0 + (PI * u).cos());
            -d * w * w * env * (w * t).sin()
        }
    }

    fn site(instruments: &[Instrument3C], delta_km: f64) -> MjSite<'_> {
        MjSite {
            station: StationId::new("JP", "A"),
            instruments,
            delta_km,
            tp: T0 + 60.0,
            ts: T0 + 100.0,
            until: None,
        }
    }

    fn hypo(lat: f64, lon: f64, depth_km: f64) -> Hypocenter {
        Hypocenter {
            time: T0,
            lat,
            lon,
            depth_km,
        }
    }

    #[test]
    fn formula_and_region() {
        assert!((mj_of(1.0, 1.0) - MJ_C).abs() < 1e-15);
        // 100 μm at 100 km: 2 + 3.46 − 0.83.
        assert!((mj_of(100.0, 100.0) - (2.0 + 2.0 * 1.73 - 0.83)).abs() < 1e-12);
        // JMA's Mj 7.2 at 500 km is about 2.3 mm of 5 s displacement.
        let a = 10f64.powf(7.2 - 1.73 * 500f64.log10() + 0.83);
        assert!((mj_of(a, 500.0) - 7.2).abs() < 1e-12);
        assert!((a - 2295.0).abs() < 1.0, "{a}");
        assert!(in_mj_region(44.03, 147.61));
        assert!(in_mj_region(24.0, 123.0) && in_mj_region(50.0, 155.0));
        assert!(!in_mj_region(23.5, 121.0));
        assert!(!in_mj_region(44.0, 155.1));
        assert!(!in_mj_region(f64::NAN, 140.0));
    }

    /// The median of all stations, with their SD; below the station
    /// minimum, none.
    #[test]
    fn median_and_spread() {
        let reading = |mj: f64| MjReading {
            station: StationId::new("JP", "A"),
            instrument: "A..HN".into(),
            delta_km: 300.0,
            amp_n_um: 1.0,
            amp_e_um: 1.0,
            mj,
            used: false,
        };
        let mut r = MjResult {
            mj: 0.0,
            sd: 0.0,
            n: 0,
            stations: [7.0, 7.4, 6.9, 8.1].map(reading).to_vec(),
            skipped: vec![],
            record_limited: 0,
            period: 5.0,
            out_of_region: false,
            deep_source: false,
        };
        combine_mj(&mut r, 1);
        assert!((r.mj - 7.2).abs() < 1e-12, "{}", r.mj);
        assert_eq!(r.n, 4);
        assert!(r.stations.iter().all(|s| s.used));
        let m = r.to_magnitude().unwrap();
        assert_eq!(m.mag_type, MagType::Mj);
        assert!((m.uncertainty - spread(&[7.0, 7.4, 6.9, 8.1])).abs() < 1e-12);
        assert_eq!(m.station_magnitudes[0].channel, "HN?");
        assert_eq!(m.station_magnitudes[0].period, Some(5.0));
        assert_eq!(m.station_magnitudes[0].amplitude, 2f64.sqrt());
        combine_mj(&mut r, 5);
        assert!(r.mj.is_nan() && r.to_magnitude().is_none());
        r.stations.clear();
        combine_mj(&mut r, 1);
        assert!(r.mj.is_nan() && r.n == 0);
    }

    /// A 2 s ground motion of 1 mm on N and 0.5 mm on E, recorded as
    /// acceleration: the 5 s seismograph reads the displacement (2 s < 5 s,
    /// gain 1.05 by the transfer function), and Mj follows the formula.
    #[test]
    fn reads_the_displacement_of_an_acceleration_record() {
        let n = component(
            "HNN",
            T0 + 50.0,
            150.0,
            &burst(1e-3, T0 + 110.0),
            ResponseUnits::Acceleration,
        );
        let e = component(
            "HNE",
            T0 + 50.0,
            150.0,
            &burst(0.5e-3, T0 + 110.0),
            ResponseUnits::Acceleration,
        );
        let inst = [instrument("HN", n, e)];
        let r = measure_mj(
            &[site(&inst, 400.0)],
            &hypo(44.0, 147.6, 40.0),
            &MjConfig::default(),
        );
        assert_eq!(r.n, 1, "{:?}", r.skipped);
        let s = &r.stations[0];
        let gain = Seismograph::JMA_DISPLACEMENT
            .response(0.5, qn_dsp::GroundMotion::Displacement)
            .norm();
        // The burst's envelope widens its spectrum a little: within 3 %.
        assert!(
            (s.amp_n_um / (1000.0 * gain) - 1.0).abs() < 0.03,
            "{}",
            s.amp_n_um
        );
        assert!((s.amp_e_um / s.amp_n_um - 0.5).abs() < 1e-3);
        assert!((s.mj - mj_of(s.amplitude_um(), 400.0)).abs() < 1e-12);
        assert!((r.mj - s.mj).abs() < 1e-12);
        assert!(r.qualifier().is_some_and(|q| !q.is_flagged()));
    }

    /// A velocity record of the same motion (the acceleration integrated)
    /// reads the same amplitude as the acceleration record.
    #[test]
    fn velocity_records_read_the_same() {
        let acc = sampled(T0 + 50.0, 150.0, &burst(1e-3, T0 + 110.0));
        let vel = qn_dsp::cumulative_trapezoid(&acc, 1.0 / FS);
        let h = hypo(44.0, 147.6, 40.0);
        let cfg = MjConfig::default();
        let read = |band: &str, x: &[f64], units: ResponseUnits| {
            let inst = [instrument(
                band,
                component_of(&format!("{band}N"), T0 + 50.0, x, units.clone()),
                component_of(&format!("{band}E"), T0 + 50.0, x, units),
            )];
            let r = measure_mj(&[site(&inst, 400.0)], &h, &cfg);
            assert_eq!(r.n, 1, "{:?}", r.skipped);
            r.stations[0].amp_n_um
        };
        let a = read("HN", &acc, ResponseUnits::Acceleration);
        let v = read("HH", &vel, ResponseUnits::Velocity);
        assert!((v / a - 1.0).abs() < 0.01, "{v} vs {a}");
    }

    /// A record that starts after P still counts when it holds the peak; one
    /// whose peak is at its end or at the start of a late record is
    /// record-limited; one ending before S, too short; short-period
    /// sensors and far sites are skipped with their reasons.
    #[test]
    fn records_must_hold_the_peak() {
        let cfg = MjConfig::default();
        let h = hypo(44.0, 147.6, 40.0);
        let acc = ResponseUnits::Acceleration;
        let mk = |band: &str, start: f64, secs: f64, t_peak: f64| {
            let f = burst(1e-3, t_peak);
            instrument(
                band,
                component(&format!("{band}N"), start, secs, &f, acc.clone()),
                component(&format!("{band}E"), start, secs, &f, acc.clone()),
            )
        };
        // Starts 10 s after P, peak 50 s later: measured.
        let late = [mk("HN", T0 + 70.0, 120.0, T0 + 120.0)];
        assert_eq!(measure_mj(&[site(&late, 300.0)], &h, &cfg).n, 1);
        // Ends while the motion still grows: record-limited.
        let cut_short = [mk("HN", T0 + 50.0, 63.0, T0 + 115.0)];
        let r = measure_mj(&[site(&cut_short, 300.0)], &h, &cfg);
        assert_eq!((r.n, r.record_limited), (0, 1));
        assert_eq!(r.skipped, ["A..HN: record ends before the peak"]);
        // Starts after P in the strongest shaking: record-limited.
        let starts_on_peak = [mk("HN", T0 + 108.0, 100.0, T0 + 106.0)];
        let r = measure_mj(&[site(&starts_on_peak, 300.0)], &h, &cfg);
        assert_eq!((r.n, r.record_limited), (0, 1));
        assert_eq!(r.skipped, ["A..HN: record starts after the peak"]);
        // Ends before S: no reading, not counted as record-limited.
        let before_s = [mk("HN", T0 + 50.0, 40.0, T0 + 80.0)];
        let r = measure_mj(&[site(&before_s, 300.0)], &h, &cfg);
        assert_eq!((r.n, r.record_limited), (0, 0));
        assert_eq!(r.skipped, ["A..HN: record ends before S"]);
        // A short-period seismometer, then an accelerometer: the latter.
        let both = [
            mk("EH", T0 + 50.0, 150.0, T0 + 110.0),
            mk("HN", T0 + 50.0, 150.0, T0 + 110.0),
        ];
        let r = measure_mj(&[site(&both, 300.0)], &h, &cfg);
        assert_eq!(r.n, 1);
        assert_eq!(r.stations[0].instrument, "A..HN");
        assert!(r.skipped.is_empty());
        let sp = [mk("SH", T0 + 50.0, 150.0, T0 + 110.0)];
        let r = measure_mj(&[site(&sp, 300.0)], &h, &cfg);
        assert_eq!(r.skipped, ["A..SH: short-period sensor"]);
        let r = measure_mj(&[site(&both, 2001.0)], &h, &cfg);
        assert_eq!(r.skipped, ["JP.A: beyond 2000 km"]);
        assert!(r.mj.is_nan());
    }

    /// Missing horizontals, responses and units are skipped with the
    /// reasons the diagnostics read; a clipped record too.
    #[test]
    fn unusable_channels_are_skipped() {
        let cfg = MjConfig::default();
        let h = hypo(44.0, 147.6, 40.0);
        let f = burst(1e-3, T0 + 110.0);
        let good = |cha: &str| component(cha, T0 + 50.0, 150.0, &f, ResponseUnits::Acceleration);
        let mut no_e = instrument("HN", good("HNN"), good("HNE"));
        no_e.e = None;
        let mut no_resp = instrument("HN", good("HNN"), good("HNE"));
        if let Some(c) = no_resp.n.as_mut() {
            c.response = None;
        }
        let disp = instrument(
            "HN",
            component("HNN", T0 + 50.0, 150.0, &f, ResponseUnits::Displacement),
            good("HNE"),
        );
        let clipped = instrument(
            "HN",
            component(
                "HNN",
                T0 + 50.0,
                150.0,
                &|_| 1e6,
                ResponseUnits::Acceleration,
            ),
            good("HNE"),
        );
        let dead = instrument(
            "HN",
            component(
                "HNN",
                T0 + 50.0,
                150.0,
                &|_| 0.0,
                ResponseUnits::Acceleration,
            ),
            good("HNE"),
        );
        for (inst, why) in [
            (dead, "A..HN: no signal"),
            (no_e, "A..HN: wave: HNE missing"),
            (no_resp, "A..HN: no RESP epoch"),
            (disp, "A..HN: RESP input unit M"),
            (clipped, "A..HN: clipped"),
        ] {
            let list = [inst];
            let r = measure_mj(&[site(&list, 300.0)], &h, &cfg);
            assert_eq!(r.skipped, [why]);
        }
    }

    /// The event's flags: outside Japan, deeper than 60 km, from 8.0 a
    /// lower bound.
    #[test]
    fn flags_follow_the_hypocentre_and_the_value() {
        let cfg = MjConfig::default();
        let r = measure_mj(&[], &hypo(44.03, 147.61, 79.7), &cfg);
        assert!(r.deep_source && !r.out_of_region);
        assert!(r.qualifier().is_none(), "no Mj, no flags");
        let r = measure_mj(&[], &hypo(23.5, 121.0, 10.0), &cfg);
        assert!(!r.deep_source && r.out_of_region);
        let mut r = measure_mj(&[], &hypo(44.03, 147.61, 79.7), &cfg);
        r.mj = 8.1;
        let q = r.qualifier().unwrap();
        assert!(q.lower_bound && q.deep_source && !q.out_of_region);
        assert_eq!(q.bound_reason, Some(BoundReason::MjSaturation));
        assert_eq!(q.mag_type, "Mj");
        r.mj = 7.99;
        assert!(r.bound_reason().is_none());
    }
}
