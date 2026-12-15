//! The classic picker: STA/LTA trigger on a band-passed vertical, Maeda AIC
//! onset, S by AIC on the horizontals in a window after P bounded by a
//! Vp/Vs-based expectation, first-motion polarity, and an uncertainty from
//! the AIC minimum's width and the onset's signal-to-noise ratio.
//!
//! No model, no training data: a lightweight fallback for when PhaseNet is
//! unavailable or too slow, and a second opinion on its picks.
//!
//! For each gap-free segment:
//!
//! 1. every component is detrended and band-passed by causal 4-pole
//!    Butterworth high- and low-passes started in steady state (onsets do not
//!    move earlier, there is no start-up transient);
//! 2. the vertical's characteristic function is the classic or recursive
//!    STA/LTA (ObsPy's formulas) and `trigger_onset(on, off)` finds triggers;
//! 3. **P**: the minimum of Maeda's AIC ([`aic_simple`]) over the band-passed
//!    vertical from `aic_pre_s` before to `aic_post_s` after the trigger,
//!    then — the causal low-pass smears an onset a few samples late — a
//!    second AIC on the vertical only high-passed, from `refine_pre_s` before
//!    to `refine_post_s` after the first estimate; kept when the band-passed
//!    RMS after the onset over the RMS before (over `snr_window_s`) is at
//!    least `min_snr`;
//! 4. **S**: when horizontals exist, the minimum of the summed AIC of the
//!    band-passed N and E between `s_min_after_p_s` after P and the expected
//!    latest S — `max_distance_km / vp · (vp/vs − 1)`, or around
//!    `d / vp · (vp/vs − 1)` when the epicentral distance is given — cut at the
//!    horizontal energy maximum (the S phase carries it), refined the same way
//!    on the high-passed horizontals; kept when the horizontal amplitude after
//!    over before is at least `s_min_snr`;
//! 5. uncertainty = max(`snr_uncertainty_s` / SNR, half width of the AIC
//!    minimum within `aic_delta` of it, one sample) → HYPO71 weight by
//!    `weight_bounds`; P polarity and onset sharpness from gdms-eq's
//!    first-motion reading ([`first_motion`]).
//!
//! Triggers that start before the end of the previous pick's S (or within
//! `min_separation_s` of its P) are taken for that event's later phases.

use crate::dsp::{butter_highpass, butter_lowpass, detrend, sosfilt};
use crate::error::{PickerError, Result};
use crate::input::{Horizontals, Segment3, ThreeComponent, align};
use crate::polarity::first_motion;
use crate::trigger::{aic_simple, classic_sta_lta, recursive_sta_lta, trigger_onset};
use qn_core::pick::{DEFAULT_WEIGHT_BOUNDS, weight_code};
use qn_core::{Onset, Phase, Pick, PickSource, Polarity};
use serde::{Deserialize, Serialize};

/// Which STA/LTA the characteristic function uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StaLtaKind {
    /// Moving-window averages ([`classic_sta_lta`]).
    #[default]
    Classic,
    /// Exponential averages ([`recursive_sta_lta`]).
    Recursive,
}

/// Classic-picker settings, tuned for local and regional events at 20–200 Hz.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StaLtaConfig {
    /// Band-pass corners, Hz. The low-pass is skipped when its corner is at or
    /// above 0.45 × the sample rate. Default `[2, 10]`.
    pub band_hz: [f64; 2],
    /// STA/LTA flavour. Default classic.
    pub kind: StaLtaKind,
    /// Short-term window, s. Default 0.5.
    pub sta_s: f64,
    /// Long-term window, s. Default 10.
    pub lta_s: f64,
    /// Trigger-on STA/LTA ratio. Default 3.5.
    pub trigger_on: f64,
    /// Trigger-off ratio. Default 1.5.
    pub trigger_off: f64,
    /// AIC window before the trigger-on sample, s. Default 2.
    pub aic_pre_s: f64,
    /// AIC window after the trigger-on sample, s. Default 0.5.
    pub aic_post_s: f64,
    /// Refine each onset by a second AIC on the trace only high-passed (no
    /// low-pass delay). Default true.
    pub refine: bool,
    /// Refinement window before the first estimate, s. Default 0.5.
    pub refine_pre_s: f64,
    /// Refinement window after the first estimate, s. Default 0.25.
    pub refine_post_s: f64,
    /// Windows either side of an onset for its SNR, s. Default 1.
    pub snr_window_s: f64,
    /// Lowest P SNR (RMS after / before) kept. Default 2.5.
    pub min_snr: f64,
    /// Lowest S SNR kept. Default 2.
    pub s_min_snr: f64,
    /// Uncertainty at SNR 1, s; it falls as 1/SNR. Default 0.5 (SNR 10 → 0.05 s,
    /// HYPO71 weight 0).
    pub snr_uncertainty_s: f64,
    /// AIC rise above its minimum that bounds the onset's plausible range.
    /// Default 2.
    pub aic_delta: f64,
    /// P velocity for the S window, km/s. Default 6.
    pub vp_km_s: f64,
    /// Vp/Vs. Default 1.73.
    pub vp_vs: f64,
    /// Farthest epicentral distance expected, km: bounds the S window when no
    /// distance is given. Default 150 (S − P ≤ 18 s).
    pub max_distance_km: f64,
    /// Earliest S after P, s. Default 0.5.
    pub s_min_after_p_s: f64,
    /// Relative half width of the S window around the expected S − P when the
    /// distance is given. Default 0.3.
    pub s_window_tolerance: f64,
    /// Pick S on the horizontals. Default true.
    pub pick_s: bool,
    /// Read the P first motion. Default true.
    pub polarity: bool,
    /// Shortest time between two P picks, s. Default 2.
    pub min_separation_s: f64,
    /// Uncertainty bounds (s) of HYPO71 weights 0–3. Default
    /// [`DEFAULT_WEIGHT_BOUNDS`].
    pub weight_bounds: [f64; 4],
}

impl Default for StaLtaConfig {
    fn default() -> Self {
        Self {
            band_hz: [2.0, 10.0],
            kind: StaLtaKind::Classic,
            sta_s: 0.5,
            lta_s: 10.0,
            trigger_on: 3.5,
            trigger_off: 1.5,
            aic_pre_s: 2.0,
            aic_post_s: 0.5,
            refine: true,
            refine_pre_s: 0.5,
            refine_post_s: 0.25,
            snr_window_s: 1.0,
            min_snr: 2.5,
            s_min_snr: 2.0,
            snr_uncertainty_s: 0.5,
            aic_delta: 2.0,
            vp_km_s: 6.0,
            vp_vs: 1.73,
            max_distance_km: 150.0,
            s_min_after_p_s: 0.5,
            s_window_tolerance: 0.3,
            pick_s: true,
            polarity: true,
            min_separation_s: 2.0,
            weight_bounds: DEFAULT_WEIGHT_BOUNDS,
        }
    }
}

impl StaLtaConfig {
    /// Checks every value.
    pub fn validate(&self) -> Result<()> {
        let bad = |m: String| Err(PickerError::InvalidConfig(m));
        let [f1, f2] = self.band_hz;
        if !(f1 > 0.0 && f2 > f1 && f2.is_finite()) {
            return bad(format!("band_hz {:?} must be 0 < low < high", self.band_hz));
        }
        let positive = [
            ("sta_s", self.sta_s),
            ("lta_s", self.lta_s),
            ("aic_pre_s", self.aic_pre_s),
            ("aic_post_s", self.aic_post_s),
            ("refine_pre_s", self.refine_pre_s),
            ("refine_post_s", self.refine_post_s),
            ("snr_window_s", self.snr_window_s),
            ("snr_uncertainty_s", self.snr_uncertainty_s),
            ("vp_km_s", self.vp_km_s),
            ("max_distance_km", self.max_distance_km),
        ];
        for (name, v) in positive {
            if !(v > 0.0 && v.is_finite()) {
                return bad(format!("{name} {v} must be finite and > 0"));
            }
        }
        let non_negative = [
            ("min_snr", self.min_snr),
            ("s_min_snr", self.s_min_snr),
            ("aic_delta", self.aic_delta),
            ("s_min_after_p_s", self.s_min_after_p_s),
            ("s_window_tolerance", self.s_window_tolerance),
            ("min_separation_s", self.min_separation_s),
        ];
        for (name, v) in non_negative {
            if !(v >= 0.0 && v.is_finite()) {
                return bad(format!("{name} {v} must be finite and ≥ 0"));
            }
        }
        if self.lta_s <= self.sta_s {
            return bad(format!(
                "lta_s {} must exceed sta_s {}",
                self.lta_s, self.sta_s
            ));
        }
        if !(self.trigger_on > 0.0 && self.trigger_off > 0.0 && self.trigger_off <= self.trigger_on)
        {
            return bad(format!(
                "trigger thresholds on {} / off {} must be 0 < off ≤ on",
                self.trigger_on, self.trigger_off
            ));
        }
        if !(self.vp_vs > 1.0 && self.vp_vs.is_finite()) {
            return bad(format!("vp_vs {} must exceed 1", self.vp_vs));
        }
        let b = self.weight_bounds;
        if !(b[0] > 0.0 && b.windows(2).all(|w| w[0] < w[1]) && b[3].is_finite()) {
            return bad(format!(
                "weight_bounds {b:?} must be positive and increasing"
            ));
        }
        Ok(())
    }

    /// The longest S − P expected, s.
    pub fn max_s_minus_p(&self) -> f64 {
        self.max_distance_km / self.vp_km_s * (self.vp_vs - 1.0)
    }
}

/// The classic STA/LTA + AIC picker.
#[derive(Clone, Debug, PartialEq)]
pub struct StaLtaPicker {
    config: StaLtaConfig,
}

/// One component band-passed (for triggers, SNR and the first AIC) and only
/// high-passed (for the refinement).
struct Filtered {
    band: Vec<f64>,
    high: Vec<f64>,
}

impl StaLtaPicker {
    /// The picker's name.
    pub const NAME: &'static str = "STA/LTA+AIC";

    /// A picker with validated settings.
    pub fn new(config: StaLtaConfig) -> Result<Self> {
        config.validate()?;
        Ok(Self { config })
    }

    /// The settings.
    pub fn config(&self) -> &StaLtaConfig {
        &self.config
    }

    /// Twice the high-pass corner: sample rates must exceed it.
    pub fn min_rate(&self) -> f64 {
        2.0 * self.config.band_hz[0]
    }

    /// Band-passes a gap-free trace (detrended first) as the picker does.
    pub fn bandpass(&self, x: &[f64], rate: f64) -> Result<Vec<f64>> {
        Ok(self.filter(x, rate)?.band)
    }

    fn filter(&self, x: &[f64], rate: f64) -> Result<Filtered> {
        if !(rate.is_finite() && rate > self.min_rate()) {
            return Err(PickerError::UnsupportedRate {
                rate,
                min: self.min_rate(),
            });
        }
        let mut high = x.to_vec();
        detrend(&mut high);
        let [f1, f2] = self.config.band_hz;
        sosfilt(&butter_highpass(4, f1, rate), &mut high, true);
        let mut band = high.clone();
        if f2 < 0.45 * rate {
            sosfilt(&butter_lowpass(4, f2, rate), &mut band, true);
        }
        Ok(Filtered { band, high })
    }

    /// Re-picks an onset estimate `k` by the summed AIC of `traces` from
    /// `refine_pre_s` before to `refine_post_s` after it; `(k, 0)` when
    /// refinement is off or the window is too short.
    fn refine(&self, traces: &[&[f64]], k: usize, rate: f64) -> (usize, f64) {
        let c = &self.config;
        let Some(n) = traces.first().map(|t| t.len()) else {
            return (k, 0.0);
        };
        if !c.refine {
            return (k, 0.0);
        }
        let a = k.saturating_sub((c.refine_pre_s * rate).round() as usize);
        let b = (k + (c.refine_post_s * rate).round() as usize).min(n);
        if b <= a {
            return (k, 0.0);
        }
        let mut sum = vec![0.0; b - a];
        for t in traces {
            for (s, v) in sum.iter_mut().zip(aic_simple(&t[a..b])) {
                *s += v;
            }
        }
        aic_min(&sum, c.aic_delta).map_or((k, 0.0), |(i, w)| (a + i, w))
    }

    /// The characteristic function of a gap-free vertical: STA/LTA of the
    /// band-passed trace. Errors on a bad rate or a trace shorter than the LTA.
    pub fn characteristic_function(&self, z: &[f64], rate: f64) -> Result<Vec<f64>> {
        let zf = self.bandpass(z, rate)?;
        self.stalta(&zf, rate)
    }

    fn stalta(&self, x: &[f64], rate: f64) -> Result<Vec<f64>> {
        let (nsta, nlta) = self.windows(rate);
        match self.config.kind {
            StaLtaKind::Classic => classic_sta_lta(x, nsta, nlta),
            StaLtaKind::Recursive => recursive_sta_lta(x, nsta, nlta),
        }
    }

    fn windows(&self, rate: f64) -> (usize, usize) {
        let nsta = ((self.config.sta_s * rate).round() as usize).max(1);
        let nlta = ((self.config.lta_s * rate).round() as usize).max(nsta + 1);
        (nsta, nlta)
    }

    /// P and S picks for one station.
    pub fn pick(&self, tc: &ThreeComponent) -> Result<Vec<Pick>> {
        self.pick_with_distance(tc, None)
    }

    /// P and S picks, with the S window centred on the S − P expected at
    /// `distance_km` (epicentral) when given.
    pub fn pick_with_distance(
        &self,
        tc: &ThreeComponent,
        distance_km: Option<f64>,
    ) -> Result<Vec<Pick>> {
        // `align` accepts its minimum itself; the band needs strictly more.
        let aligned = align(tc, self.min_rate())?;
        let rate = aligned.rate;
        if rate <= self.min_rate() {
            return Err(PickerError::UnsupportedRate {
                rate,
                min: self.min_rate(),
            });
        }
        let mut picks = Vec::new();
        let has_h = tc.horizontals() != Horizontals::None;
        for seg in &aligned.segments {
            self.pick_segment(tc, seg, rate, has_h, distance_km, &mut picks)?;
        }
        picks.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.phase.cmp(&b.phase)));
        Ok(picks)
    }

    fn pick_segment(
        &self,
        tc: &ThreeComponent,
        seg: &Segment3,
        rate: f64,
        has_h: bool,
        distance_km: Option<f64>,
        out: &mut Vec<Pick>,
    ) -> Result<()> {
        let c = &self.config;
        let n = seg.len();
        let (_, nlta) = self.windows(rate);
        if n <= nlta {
            return Ok(());
        }
        let fz = self.filter(&seg.z, rate)?;
        let fh = if has_h && c.pick_s {
            Some((self.filter(&seg.n, rate)?, self.filter(&seg.e, rate)?))
        } else {
            None
        };
        let cf = self.stalta(&fz.band, rate)?;
        let secs = |s: f64| (s * rate).round() as usize;
        let w = secs(c.snr_window_s).max(2);
        let mut blocked_until = 0usize;
        for (on, off) in trigger_onset(&cf, c.trigger_on, c.trigger_off) {
            if on < blocked_until {
                continue;
            }
            let a = on.saturating_sub(secs(c.aic_pre_s));
            let b = (on + secs(c.aic_post_s)).min(n);
            let Some((coarse, coarse_width)) =
                aic_onset(&fz.band[a..b], c.aic_delta).map(|(k, wd)| (a + k, wd))
            else {
                continue;
            };
            let (onset, fine_width) = self.refine(&[&fz.high], coarse, rate);
            let aic_width = if c.refine { fine_width } else { coarse_width };
            let Some(snr) = snr(&fz.band, onset, w) else {
                continue;
            };
            if snr < c.min_snr {
                continue;
            }
            let (polarity, onset_kind) = if c.polarity {
                let fm = first_motion(&seg.z, rate, onset);
                (fm.polarity, fm.onset)
            } else {
                (Polarity::Unknown, sharpness(snr))
            };
            out.push(self.make_pick(
                tc,
                Phase::P,
                seg.start + onset as f64 / rate,
                snr,
                aic_width / rate,
                rate,
                polarity,
                onset_kind,
            ));
            blocked_until = off.max(onset + secs(c.min_separation_s));
            if let Some((hn, he)) = &fh
                && let Some((ks, s_snr, s_width)) =
                    self.s_onset(hn, he, onset, rate, w, distance_km)
            {
                out.push(self.make_pick(
                    tc,
                    Phase::S,
                    seg.start + ks as f64 / rate,
                    s_snr,
                    s_width / rate,
                    rate,
                    Polarity::Unknown,
                    sharpness(s_snr),
                ));
                blocked_until = blocked_until.max(ks + w);
            }
        }
        Ok(())
    }

    /// The S onset after a P at sample `p`: (sample, SNR, AIC half width).
    fn s_onset(
        &self,
        fn_: &Filtered,
        fe: &Filtered,
        p: usize,
        rate: f64,
        w: usize,
        distance_km: Option<f64>,
    ) -> Option<(usize, f64, f64)> {
        let c = &self.config;
        let (hn, he) = (&fn_.band, &fe.band);
        let n = hn.len();
        let (lo_s, hi_s) = match distance_km {
            Some(d) if d.is_finite() && d >= 0.0 => {
                let sp = d / c.vp_km_s * (c.vp_vs - 1.0);
                let tol = sp * c.s_window_tolerance + 0.5;
                ((sp - tol).max(c.s_min_after_p_s), sp + tol)
            }
            _ => (c.s_min_after_p_s, c.max_s_minus_p()),
        };
        let lo = p + (lo_s * rate).round() as usize;
        let mut hi = (p + (hi_s * rate).round() as usize).min(n.saturating_sub(w));
        if hi <= lo + w {
            return None;
        }
        // The S phase carries the horizontal energy maximum: end the AIC window
        // just after it so the P coda and the S onset are the two processes.
        let energy = |i: usize| hn[i] * hn[i] + he[i] * he[i];
        let peak = (lo..hi).max_by(|&i, &j| energy(i).total_cmp(&energy(j)))?;
        hi = hi.min(peak + w / 2).max(lo + w);
        let an = aic_simple(&hn[lo..hi]);
        let ae = aic_simple(&he[lo..hi]);
        let sum: Vec<f64> = an.iter().zip(&ae).map(|(x, y)| x + y).collect();
        let (k, coarse_width) = aic_min(&sum, c.aic_delta)?;
        let (ks, fine_width) = self.refine(&[&fn_.high, &fe.high], lo + k, rate);
        let width = if c.refine { fine_width } else { coarse_width };
        // Compute S SNR directly over [ks - w, ks + w) from horizontal energy
        // (avoids allocating an O(N) sqrt vector just to square it back in snr()).
        if ks < w || ks + w > n || w == 0 {
            return None;
        }
        let before: f64 = (ks - w..ks).map(&energy).sum::<f64>() / w as f64;
        let after: f64 = (ks..ks + w).map(&energy).sum::<f64>() / w as f64;
        let s_snr = if before > 0.0 && after.is_finite() {
            (after / before).sqrt()
        } else {
            return None;
        };
        (s_snr >= c.s_min_snr).then_some((ks, s_snr, width))
    }

    #[allow(clippy::too_many_arguments)]
    fn make_pick(
        &self,
        tc: &ThreeComponent,
        phase: Phase,
        time: f64,
        snr: f64,
        aic_width_s: f64,
        rate: f64,
        polarity: Polarity,
        onset: Onset,
    ) -> Pick {
        let uncertainty = (self.config.snr_uncertainty_s / snr)
            .max(aic_width_s)
            .max(1.0 / rate);
        let nslc = match phase {
            Phase::P => tc.z.nslc.clone(),
            Phase::S => tc.s_nslc().clone(),
        };
        Pick {
            nslc,
            phase,
            time,
            uncertainty,
            weight: weight_code(uncertainty, &self.config.weight_bounds),
            polarity,
            onset,
            source: PickSource::StaLta,
            probability: None,
            snr: Some(snr as f32),
        }
    }
}

/// Impulsive at SNR ≥ 10, else emergent (used when no first motion is read).
fn sharpness(snr: f64) -> Onset {
    if snr >= 10.0 {
        Onset::Impulsive
    } else {
        Onset::Emergent
    }
}

/// The onset sample within `x` by Maeda's AIC: the first sample after the
/// best split, and the half width (samples) of the minimum within `delta`.
fn aic_onset(x: &[f64], delta: f64) -> Option<(usize, f64)> {
    aic_min(&aic_simple(x), delta)
}

/// The arg-minimum of an AIC curve as an onset sample (`aic[i]` splits after
/// `i + 1` samples) and the half width of the region within `delta` of the
/// minimum. The first and last 2 % (at least 3 samples) are ignored: a split
/// leaving a handful of samples on one side is not an onset.
fn aic_min(aic: &[f64], delta: f64) -> Option<(usize, f64)> {
    let n = aic.len();
    let margin = (n / 50).max(3);
    if n < 2 * margin + 3 {
        return None;
    }
    let (i, &best) = aic
        .iter()
        .enumerate()
        .take(n - margin)
        .skip(margin)
        .filter(|(_, v)| v.is_finite())
        .min_by(|a, b| a.1.total_cmp(b.1))?;
    let lim = best + delta;
    let left = (0..i).rev().take_while(|&j| aic[j] <= lim).count();
    let right = (i + 1..n).take_while(|&j| aic[j] <= lim).count();
    Some((i + 1, (left + right) as f64 / 2.0))
}

/// RMS over `w` samples from `k` over RMS over `w` samples before `k`
/// (windows clipped to the trace); `None` when either is empty.
fn snr(x: &[f64], k: usize, w: usize) -> Option<f64> {
    let rms = |s: &[f64]| (s.iter().map(|v| v * v).sum::<f64>() / s.len() as f64).sqrt();
    let before = x.get(k.saturating_sub(w)..k)?;
    let after = x.get(k..(k + w).min(x.len()))?;
    if before.is_empty() || after.is_empty() {
        return None;
    }
    let nb = rms(before);
    let na = rms(after);
    if nb > 0.0 {
        Some(na / nb)
    } else if na > 0.0 {
        Some(f64::INFINITY)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate_and_serde() {
        let c = StaLtaConfig::default();
        assert!(c.validate().is_ok());
        assert!((c.max_s_minus_p() - 150.0 / 6.0 * 0.73).abs() < 1e-12);
        let s = serde_json::to_string(&StaLtaConfig {
            kind: StaLtaKind::Recursive,
            ..c.clone()
        })
        .expect("ser");
        assert!(s.contains("\"recursive\""));
        let d: StaLtaConfig = serde_json::from_str("{}").expect("de");
        assert_eq!(d, c);
    }

    type Mutator = Box<dyn Fn(&mut StaLtaConfig)>;

    #[test]
    fn invalid_configs() {
        let cases: Vec<Mutator> = vec![
            Box::new(|c| c.band_hz = [0.0, 10.0]),
            Box::new(|c| c.band_hz = [10.0, 2.0]),
            Box::new(|c| c.sta_s = 0.0),
            Box::new(|c| c.lta_s = 0.4),
            Box::new(|c| c.trigger_off = 5.0),
            Box::new(|c| c.trigger_on = f64::NAN),
            Box::new(|c| c.vp_vs = 1.0),
            Box::new(|c| c.min_snr = -1.0),
            Box::new(|c| c.snr_window_s = f64::INFINITY),
            Box::new(|c| c.weight_bounds = [0.1, 0.05, 0.2, 0.4]),
        ];
        for (i, f) in cases.iter().enumerate() {
            let mut c = StaLtaConfig::default();
            f(&mut c);
            assert!(StaLtaPicker::new(c).is_err(), "case {i}");
        }
    }

    #[test]
    fn aic_min_and_snr_helpers() {
        let mut x: Vec<f64> = (0..300).map(|i| ((i * 7919) % 17) as f64 - 8.0).collect();
        for (i, v) in x.iter_mut().enumerate().skip(180) {
            *v *= 20.0 * if i % 3 == 0 { 1.0 } else { -1.0 };
        }
        let (k, width) = aic_onset(&x, 2.0).expect("onset");
        assert!((179..=181).contains(&k), "{k}");
        assert!(width < 3.0);
        assert!(aic_onset(&x[..5], 2.0).is_none());
        let s = snr(&x, 180, 50).expect("snr");
        assert!(s > 10.0);
        assert!(snr(&x, 0, 50).is_none());
        assert!(snr(&[0.0; 10], 5, 3).is_none());
        assert_eq!(snr(&[0.0, 0.0, 1.0, 1.0], 2, 2), Some(f64::INFINITY));
        assert_eq!(sharpness(12.0), Onset::Impulsive);
        assert_eq!(sharpness(3.0), Onset::Emergent);
    }

    #[test]
    fn bandpass_and_cf_errors() {
        let p = StaLtaPicker::new(StaLtaConfig::default()).expect("picker");
        assert!(matches!(
            p.bandpass(&[0.0; 10], 3.0),
            Err(PickerError::UnsupportedRate { .. })
        ));
        assert!(p.bandpass(&[0.0; 10], f64::NAN).is_err());
        assert!(p.characteristic_function(&[0.0; 100], 100.0).is_err()); // shorter than the LTA
        let cf = p
            .characteristic_function(&vec![1.0; 2000], 100.0)
            .expect("cf");
        assert_eq!(cf.len(), 2000);
        // a 10 Hz corner at 20 Hz is above 0.45 × rate: low-pass skipped, no error
        assert!(p.bandpass(&[1.0; 100], 20.0).is_ok());
    }
}
