//! Local magnitude ML the way CWA's catalogue does it — a port of gdms-eq
//! `internal/magnitude/magnitude.go`: simulate a Wood-Anderson seismogram on
//! both horizontals, take each one's peak, and correct for distance:
//!
//! `ML_sta = log10 A − log A0(R)`, `A = √(A_N² + A_E²)` in mm,
//!
//! with the Shin (1993) attenuation by default. The peak is read from 2 s
//! before P to `max(30 s, 2·(S−P))` after S (or to the next event's
//! arrival), the noise in the 20 s before that, after a 40 s lead-in for the
//! filters; bands are tried in order until one gives the SNR (a large event
//! is always measured in the first); the event ML is the mean of the
//! station MLs within 0.5 of their median.

use crate::config::{HorizontalCombination, MlConfig};
use crate::input::{ENDS_EARLY, Instrument3C, cut, finite_runs, index_of, peak_abs, starts_late};
use crate::network::{Combine, combine_values, spread};
use crate::qualifier::{BoundReason, ML_LOWER_BOUND};
use crate::scale::MlScale;
use qn_core::{Epoch, MagType, Magnitude, StationId, StationMagnitude};
use qn_dsp::{WoodAnderson, wood_anderson_mm};

/// The peak is read from this long before P, s (gdms-eq).
const SIGNAL_LEAD_S: f64 = 2.0;
/// The noise window before that, s (gdms-eq).
const NOISE_S: f64 = 20.0;
/// How long before P a record must start for ML: the signal lead and the
/// noise window, 22 s. A triggered record starting later is skipped as
/// `record starts … (needs 22 s)`.
pub const ML_PRE_P_S: f64 = SIGNAL_LEAD_S + NOISE_S;

/// A station the event may be measured at (gdms-eq `magnitude.Site`).
#[derive(Clone, Debug, PartialEq)]
pub struct MlSite<'a> {
    /// The station.
    pub station: StationId,
    /// Station latitude, degrees.
    pub lat: f64,
    /// Station longitude, degrees.
    pub lon: f64,
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// Predicted P arrival.
    pub tp: Epoch,
    /// Predicted S arrival.
    pub ts: Epoch,
    /// When the next event reaches the station: the signal window ends there.
    pub until: Option<Epoch>,
    /// Instruments in preference order.
    pub instruments: &'a [Instrument3C],
}

/// One station's reading (gdms-eq `StationML`).
#[derive(Clone, Debug, PartialEq)]
pub struct StationMl {
    /// The station.
    pub station: StationId,
    /// The instrument id (`STA.LOC.BAND`).
    pub instrument: String,
    /// Read on a borehole sensor.
    pub borehole: bool,
    /// Index into [`MlConfig::pre_filts`]: 0 the scale's band, then the fallbacks.
    pub band: usize,
    /// Epicentral distance, km.
    pub delta_km: f64,
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// North Wood-Anderson peak, mm.
    pub amp_n_mm: f64,
    /// East Wood-Anderson peak, mm.
    pub amp_e_mm: f64,
    /// `√(A_N² + A_E²) / (√2 · noise peak)` (∞ without noise).
    pub snr: f64,
    /// The station ML.
    pub ml: f64,
    /// Used in the event ML.
    pub used: bool,
}

impl StationMl {
    /// The vector-sum amplitude `√(A_N² + A_E²)`, mm.
    pub fn amplitude_mm(&self) -> f64 {
        self.amp_n_mm.hypot(self.amp_e_mm)
    }

    /// The reading's ML on `scale` (gdms-eq `StationML.on`): from the
    /// horizontals combined as `cfg.horizontal` (vector sum in gdms-eq), plus
    /// `cfg.borehole_corr` on a borehole sensor and any configured station
    /// correction.
    pub fn on(&self, scale: MlScale, depth: f64, lat: f64, cfg: &MlConfig) -> f64 {
        let ml = |a: f64| scale.ml(a, cfg.wa_gain, self.r_km, self.delta_km, depth, lat);
        let mut m = match cfg.horizontal {
            HorizontalCombination::VectorSum => ml(self.amplitude_mm()),
            HorizontalCombination::Mean => (ml(self.amp_n_mm) + ml(self.amp_e_mm)) / 2.0,
            HorizontalCombination::Larger => ml(self.amp_n_mm.max(self.amp_e_mm)),
        };
        if self.borehole {
            m += cfg.borehole_corr;
        }
        if let Some(c) = cfg.station_corrections.get(&self.station.to_string()) {
            m += c;
        }
        m
    }

    /// As a [`StationMagnitude`]: amplitude = vector sum (mm), distance =
    /// hypocentral, channel = band + `?` (e.g. `HH?`).
    pub fn to_station_magnitude(&self) -> StationMagnitude {
        self.to_station_magnitude_as(MagType::ML)
    }

    /// As a [`StationMagnitude`] tagged with `mag_type` (`ML` or `ML*`).
    pub fn to_station_magnitude_as(&self, mag_type: MagType) -> StationMagnitude {
        let band = self.instrument.rsplit('.').next().unwrap_or("");
        StationMagnitude {
            station: self.station.clone(),
            channel: format!("{band}?"),
            mag_type,
            value: self.ml,
            amplitude: self.amplitude_mm(),
            period: None,
            distance_km: self.r_km,
            used: self.used,
        }
    }
}

/// The event ML and its readings (gdms-eq `magnitude.Result`).
#[derive(Clone, Debug, PartialEq)]
pub struct MlResult {
    /// `NaN` when fewer than `min_stations` qualified.
    pub ml: f64,
    /// Standard deviation of the used station MLs (`NaN` below two).
    pub sd: f64,
    /// Stations used.
    pub n: usize,
    /// Every reading taken.
    pub stations: Vec<StationMl>,
    /// Why each instrument tried was not used: `"HWA.00.HH: SNR 1.8"`.
    pub skipped: Vec<String>,
}

impl MlResult {
    /// [`BoundReason::MlSaturation`] when the event ML (on whichever scale
    /// this result is) is at least [`ML_LOWER_BOUND`]: the Wood-Anderson
    /// peak saturates, so it is only a lower bound. `None` below it or
    /// without an ML.
    pub fn bound_reason(&self) -> Option<BoundReason> {
        (self.ml.is_finite() && self.ml >= ML_LOWER_BOUND).then_some(BoundReason::MlSaturation)
    }

    /// As a network [`Magnitude`] (`None` when there is no ML).
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        self.to_magnitude_as(MagType::ML)
    }

    /// As a network [`Magnitude`] tagged with `mag_type` (`ML` or `ML*`).
    pub fn to_magnitude_as(&self, mag_type: MagType) -> Option<Magnitude> {
        self.ml.is_finite().then(|| Magnitude {
            mag_type,
            value: self.ml,
            uncertainty: self.sd,
            station_magnitudes: self
                .stations
                .iter()
                .map(|s| s.to_station_magnitude_as(mag_type))
                .collect(),
        })
    }
}

/// gdms-eq `combine`: the mean of the station MLs within `tolerance` of the
/// median of all (sets `used`), with gdms-eq's standard deviation.
pub fn combine_ml(mut st: Vec<StationMl>, tolerance: f64) -> MlResult {
    let values: Vec<f64> = st.iter().map(|s| s.ml).collect();
    let (used, ml) = combine_values(&values, Combine::MeanWithinMedian { tolerance });
    let mut used_values = Vec::new();
    for (s, u) in st.iter_mut().zip(&used) {
        s.used = *u;
        if *u {
            used_values.push(s.ml);
        }
    }
    MlResult {
        ml,
        sd: spread(&used_values),
        n: used_values.len(),
        stations: st,
        skipped: vec![],
    }
}

fn finish(mut r: MlResult, min_stations: usize) -> MlResult {
    if r.n < min_stations {
        r.ml = f64::NAN;
        r.sd = f64::NAN;
    }
    r
}

/// gdms-eq `measureOne`: one instrument's two horizontal Wood-Anderson
/// peaks in pre-filter band `band`. `Err` carries gdms-eq's reason string.
pub fn measure_ml_one(
    site: &MlSite<'_>,
    instr: &Instrument3C,
    band: usize,
    cfg: &MlConfig,
) -> Result<StationMl, String> {
    ml_one(site, instr, band, &cfg.with_defaults())
}

/// [`measure_ml_one`] with `cfg` already through [`MlConfig::with_defaults`].
fn ml_one(
    site: &MlSite<'_>,
    instr: &Instrument3C,
    band: usize,
    cfg: &MlConfig,
) -> Result<StationMl, String> {
    let pre_filt = *cfg
        .pre_filts
        .get(band)
        .ok_or_else(|| format!("no pre-filter band {band}"))?;
    let sp = site.ts - site.tp;
    let sig_from = site.tp - SIGNAL_LEAD_S;
    let mut sig_to = site.ts + 30f64.max(2.0 * sp);
    if let Some(u) = site.until
        && u < sig_to
    {
        if u < site.ts + 2.0 {
            return Err("next event arrives with S".into());
        }
        sig_to = u;
    }
    let noise_from = sig_from - NOISE_S;
    let read_from = noise_from - 40.0;
    let comps = [("N", &instr.n), ("E", &instr.e)];
    let mut cuts = Vec::with_capacity(2);
    let mut starts = Vec::with_capacity(2);
    for (name, c) in comps {
        let c = c
            .as_ref()
            .ok_or_else(|| format!("wave: {}{name} missing", instr.band()))?;
        cuts.push((cut(&c.trace, read_from, sig_to), c.response.as_ref()));
        starts.push(c.trace.start);
    }
    if cuts.iter().any(|(_, r)| r.is_none()) {
        return Err("no RESP epoch".into());
    }
    // Nothing of a record in the window: it starts after the signal window
    // (a late trigger) or ends before the window.
    for ((t, _), start) in cuts.iter().zip(&starts) {
        if t.is_empty() {
            return Err(if *start >= sig_to {
                starts_late(site.tp, *start, ML_PRE_P_S)
            } else {
                ENDS_EARLY.into()
            });
        }
    }
    let segments = cuts
        .iter()
        .map(|(t, _)| finite_runs(&t.data))
        .max()
        .unwrap_or(0);
    if segments != 1 {
        return Err(format!("{segments} segments (gaps)"));
    }
    // A triggered record starting too close to P (or after it) has no
    // noise window; one ending early cuts the signal window short.
    if let Some((t, _)) = cuts.iter().find(|(t, _)| t.start > noise_from + 1e-6) {
        return Err(starts_late(site.tp, t.start, ML_PRE_P_S));
    }
    if cuts.iter().any(|(t, _)| t.end_exclusive() < sig_to - 1e-6) {
        return Err(ENDS_EARLY.into());
    }
    let wa_cfg = WoodAnderson {
        gain: cfg.wa_gain,
        taper_s: cfg.taper_s,
        pre_filt: Some(pre_filt),
        ..Default::default()
    };
    let mut amps = [0.0; 2];
    let mut noise = 0.0f64;
    for (k, (tr, resp)) in cuts.iter().enumerate() {
        let Some(resp) = resp else {
            return Err("no RESP epoch".into());
        };
        let motion = resp.motion()?;
        let mut x = tr.to_f64();
        let peak_raw = x.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        if peak_raw >= cfg.clip_counts {
            return Err("clipped".into());
        }
        let inv = 1.0 / resp.sensitivity;
        x.iter_mut().for_each(|v| *v *= inv);
        let fs = tr.rate;
        let wa = wood_anderson_mm(&x, fs, motion, &wa_cfg).map_err(|e| e.to_string())?;
        let i0 = index_of(sig_from, tr.start, fs);
        let i1 = index_of(sig_to, tr.start, fs);
        let n0 = index_of(noise_from, tr.start, fs);
        amps[k] = peak_abs(&wa, i0, i1);
        noise = noise.max(peak_abs(&wa, n0, i0));
    }
    let [amp_n_mm, amp_e_mm] = amps;
    let snr = if noise > 0.0 {
        amp_n_mm.hypot(amp_e_mm) / (std::f64::consts::SQRT_2 * noise)
    } else {
        f64::INFINITY
    };
    if snr < cfg.min_snr || amp_n_mm <= 0.0 || amp_e_mm <= 0.0 || snr.is_nan() {
        return Err(format!("SNR {snr:.1}"));
    }
    Ok(StationMl {
        station: site.station.clone(),
        instrument: instr.id.clone(),
        borehole: instr.borehole,
        band,
        delta_km: site.delta_km,
        r_km: site.r_km,
        amp_n_mm,
        amp_e_mm,
        snr,
        ml: f64::NAN,
        used: false,
    })
}

/// gdms-eq `Measure`: at each site within `max_dist_km`, every instrument in
/// the scale's own band before any falls back to the next; the first
/// reading wins. Then [`combine_ml`]; `NaN` below `min_stations`. A site
/// further away is skipped as `beyond N km` (epicentral).
pub fn measure_ml(sites: &[MlSite<'_>], depth_km: f64, lat: f64, cfg: &MlConfig) -> MlResult {
    let cfg = cfg.with_defaults();
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    let last = cfg.pre_filts.len() - 1;
    for s in sites {
        if s.delta_km > cfg.max_dist_km {
            skipped.push(format!("{}: beyond {:.0} km", s.station, cfg.max_dist_km));
            continue;
        }
        let mut why: Vec<String> = Vec::new();
        'site: for band in 0..cfg.pre_filts.len() {
            for inst in s.instruments {
                if cfg.surface_only && inst.borehole {
                    continue;
                }
                match ml_one(s, inst, band, &cfg) {
                    Err(reason) => {
                        // A gap or a missing response is the same in every band;
                        // an SNR is worth reporting only from the last band.
                        let snr = reason.starts_with("SNR");
                        if (snr && band == last) || (!snr && band == 0) {
                            why.push(format!("{}: {reason}", inst.id));
                        }
                    }
                    Ok(mut m) => {
                        m.ml = m.on(cfg.scale, depth_km, lat, &cfg);
                        out.push(m);
                        why.clear();
                        break 'site;
                    }
                }
            }
        }
        skipped.extend(why);
    }
    let mut r = combine_ml(out, cfg.outlier_tolerance);
    r.skipped = skipped;
    finish(r, cfg.min_stations)
}

/// gdms-eq `Rescale`: the event ML on another scale from readings already
/// taken — each station recomputed from its peaks and combined as
/// [`measure_ml`] combines them. The readings given are not changed.
pub fn rescale(
    st: &[StationMl],
    scale: MlScale,
    depth_km: f64,
    lat: f64,
    cfg: &MlConfig,
) -> MlResult {
    let cfg = cfg.with_defaults();
    let out: Vec<StationMl> = st
        .iter()
        .map(|m| StationMl {
            ml: m.on(scale, depth_km, lat, &cfg),
            used: false,
            ..m.clone()
        })
        .collect();
    finish(combine_ml(out, cfg.outlier_tolerance), cfg.min_stations)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(sta: &str, an: f64, ae: f64, delta: f64, r: f64, borehole: bool) -> StationMl {
        StationMl {
            station: StationId::new("TW", sta),
            instrument: format!("{sta}.10.HH"),
            borehole,
            band: 0,
            delta_km: delta,
            r_km: r,
            amp_n_mm: an,
            amp_e_mm: ae,
            snr: 10.0,
            ml: 9.0,
            used: true,
        }
    }

    #[test]
    fn ml_from_six_and_a_half_is_a_lower_bound() {
        let result = |ml: f64| MlResult {
            ml,
            sd: f64::NAN,
            n: 1,
            stations: vec![],
            skipped: vec![],
        };
        assert_eq!(result(6.49).bound_reason(), None);
        assert_eq!(result(6.5).bound_reason(), Some(BoundReason::MlSaturation));
        assert_eq!(result(7.1).bound_reason(), Some(BoundReason::MlSaturation));
        assert_eq!(result(f64::NAN).bound_reason(), None);
    }

    /// A site beyond `max_dist_km` (epicentral) is skipped by distance.
    #[test]
    fn far_sites_are_skipped_by_distance() {
        let site = MlSite {
            station: StationId::new("TW", "FAR"),
            lat: 24.0,
            lon: 121.0,
            delta_km: 301.0,
            r_km: 301.5,
            tp: 60.0,
            ts: 90.0,
            until: None,
            instruments: &[],
        };
        let r = measure_ml(&[site], 10.0, 24.0, &MlConfig::default());
        assert!(r.ml.is_nan());
        assert_eq!(r.skipped, ["TW.FAR: beyond 300 km"]);
    }

    /// A triggered record starting 8 s before P (or after it) says it
    /// lacks the 22 s ML needs before P; one ending before the signal window
    /// says so; whatever the band.
    #[test]
    fn triggered_records_say_why() {
        use crate::input::{ChannelResponse, Component};
        use qn_core::{Nslc, ResponseUnits, Trace};
        let comp = |cha: &str, start: f64, secs: f64| Component {
            trace: Trace::new(
                Nslc::new("JP", "A", "", cha),
                start,
                100.0,
                vec![1.0; (secs * 100.0) as usize],
            ),
            response: Some(ChannelResponse {
                sensitivity: 100.0,
                units: ResponseUnits::Acceleration,
                paz: None,
            }),
        };
        let inst = |start: f64, secs: f64| Instrument3C {
            id: "A..HN".into(),
            borehole: false,
            z: None,
            n: Some(comp("HNN", start, secs)),
            e: Some(comp("HNE", start, secs)),
        };
        let site = |instruments: &[Instrument3C]| -> MlResult {
            let s = MlSite {
                station: StationId::new("JP", "A"),
                lat: 42.8,
                lon: 141.6,
                delta_km: 100.0,
                r_km: 105.0,
                tp: 1000.0,
                ts: 1020.0,
                until: None,
                instruments,
            };
            measure_ml(&[s], 40.0, 44.0, &MlConfig::default())
        };
        for (start, secs, why) in [
            (
                992.0,
                300.0,
                "A..HN: record starts 8.0 s before P (needs 22 s)",
            ),
            (
                1005.0,
                300.0,
                "A..HN: record starts 5.0 s after P (needs 22 s)",
            ),
            (
                1100.0,
                300.0,
                "A..HN: record starts 100.0 s after P (needs 22 s)",
            ),
            (900.0, 140.0, "A..HN: record ends before the signal window"),
            (100.0, 10.0, "A..HN: record ends before the signal window"),
        ] {
            let list = [inst(start, secs)];
            let r = site(&list);
            assert!(r.ml.is_nan());
            assert_eq!(r.skipped, [why], "start {start}");
        }
        assert_eq!(ML_PRE_P_S, 22.0);
    }

    /// gdms-eq magnitude_test.go TestRescale.
    #[test]
    fn rescale_matches_gdms_test() {
        let st = vec![
            reading("A", 3.0, 4.0, 15.0, 20.0, false),
            reading("B", 0.6, 0.8, 98.0, 100.0, false),
            reading("C", 0.3, 0.4, 58.0, 60.0, true),
            reading("D", 30.0, 40.0, 40.0, 42.0, false),
        ];
        let cfg = MlConfig {
            borehole_corr: 0.5,
            ..Default::default()
        };
        let r = rescale(&st, MlScale::Guan2020, 10.0, 24.0, &cfg);
        let lg = f64::log10;
        let a = lg(5.0) + lg(20.0) + 0.00401 * 20.0 + 0.58;
        let b = 0.83 * lg(100.0) + 0.00234 * 100.0 + 1.11;
        let c = lg(0.5) + lg(60.0) + 0.00401 * 60.0 + 0.58 + 0.5;
        assert!((r.ml - (a + b + c) / 3.0).abs() < 1e-9);
        assert_eq!(r.n, 3);
        assert!(!r.stations[3].used && r.stations[0].used);
        assert_eq!(st[0].ml, 9.0);
        assert!(
            rescale(&st[..1], MlScale::Guan2020, 10.0, 24.0, &cfg)
                .ml
                .is_nan()
        );
    }

    #[test]
    fn horizontal_rules_and_corrections() {
        let m = reading("A", 3.0, 4.0, 15.0, 20.0, false);
        let mut cfg = MlConfig::default();
        let vs = m.on(MlScale::Shin1993, 10.0, 24.0, &cfg);
        assert!(
            (vs - (5f64.log10() + crate::scale::shin1993(20.0, 15.0, 10.0, 24.0))).abs() < 1e-12
        );
        cfg.horizontal = HorizontalCombination::Larger;
        assert!(
            (m.on(MlScale::Shin1993, 10.0, 24.0, &cfg) - (vs - 5f64.log10() + 4f64.log10())).abs()
                < 1e-12
        );
        cfg.horizontal = HorizontalCombination::Mean;
        let mean = (3f64.log10() + 4f64.log10()) / 2.0;
        assert!(
            (m.on(MlScale::Shin1993, 10.0, 24.0, &cfg) - (vs - 5f64.log10() + mean)).abs() < 1e-12
        );
        cfg.horizontal = HorizontalCombination::VectorSum;
        cfg.station_corrections.insert("TW.A".into(), -0.2);
        assert!((m.on(MlScale::Shin1993, 10.0, 24.0, &cfg) - (vs - 0.2)).abs() < 1e-12);
        let sm = m.to_station_magnitude();
        assert_eq!(sm.channel, "HH?");
        assert_eq!(sm.amplitude, 5.0);
        assert_eq!(sm.distance_km, 20.0);
        assert_eq!(sm.mag_type, MagType::ML);
    }

    #[test]
    fn combine_and_magnitude() {
        let mut a = reading("A", 1.0, 1.0, 10.0, 10.0, false);
        a.ml = 3.0;
        let mut b = a.clone();
        b.ml = 3.2;
        let mut c = a.clone();
        c.ml = 4.0;
        let r = combine_ml(vec![a, b, c], 0.5);
        assert_eq!(r.n, 2);
        assert!((r.ml - 3.1).abs() < 1e-12);
        let m = r.to_magnitude().unwrap();
        assert_eq!(m.n_used(), 2);
        assert_eq!(m.station_magnitudes.len(), 3);
        let empty = combine_ml(vec![], 0.5);
        assert!(empty.ml.is_nan() && empty.to_magnitude().is_none());
    }
}
