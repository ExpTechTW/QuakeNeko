//! A guided P onset picker for distant stations: the AIC change point
//! (Maeda 1985) on the band-passed vertical, looked for round the P time a
//! known origin predicts. Not a detector: without a predicted time it does
//! nothing, and it reads one onset per station.
//!
//! PhaseNet (ETHZ, trained on local events) misses most teleseismic P
//! onsets: on the 2026-12-18 M 7.1 east of Hokkaido it picked 5 of 25 GSN
//! stations 26°–89° away. This picker serves stations at least
//! [`MIN_DISTANCE_KM`] from the origin; PhaseNet keeps the nearer ones.
//!
//! [`pick_guided`] on a vertical trace and a predicted P time:
//!
//! 1. the record is demeaned and band-passed (causal Butterworth,
//!    [`GuidedConfig::band_hz`]); its first [`GuidedConfig::settle_s`] are
//!    the filter settling and not read;
//! 2. the noise level is the RMS of the [`GuidedConfig::pre_noise_s`] before
//!    the search window (the predicted time ± [`GuidedConfig::search_s`]);
//! 3. the trigger is the first time in the search window that the trailing
//!    RMS over [`GuidedConfig::envelope_s`] reaches
//!    [`GuidedConfig::trigger_ratio`] times that level;
//! 4. the onset is the minimum of the AIC over
//!    [`GuidedConfig::aic_s`] round the trigger;
//! 5. its SNR is the RMS of the [`GuidedConfig::signal_s`] after it over the
//!    RMS of the window [`GuidedConfig::noise_s`] before it; the pick is
//!    kept when the SNR reaches [`GuidedConfig::min_snr`] and it lies within
//!    [`GuidedConfig::accept_s`] of the predicted time;
//! 6. its HYPO71 weight follows the SNR ([`GuidedConfig::weight_snr`]).
//!
//! A set of stations guided by one origin shares that origin's errors: its
//! origin time, and much of its epicentre's, shift every predicted P alike.
//! [`pick_guided_set`] first reads each record in a wide window
//! ([`GuidedConfig::shift_search_s`]) and takes the median of the onsets'
//! offsets from their predicted times as the set's common shift
//! ([`common_shift`]); each station is then picked as above round its
//! predicted time plus that shift. On the Hokkaido records, guided by an
//! origin 165 km off and 19 s early (a network to its west alone), the
//! onsets lay 5–27 s after their predicted times: 6 of 25 within the
//! search and accept windows, 21 once shifted by their median, 13.5 s.
//! Onsets already in hand give the shift directly ([`median_shift`]): the
//! desk's second pass, round the origin those 21 located, takes it from
//! them, and read 3 of the 4 left.
//!
//! No polarity is read: [`crate::first_motion`] reads the first lobe after
//! a pick placed to a few hundredths of a second, and an AIC onset on a
//! 0.5–2 Hz band is placed to a few tenths. On the Hokkaido records it read
//! IU.SFJD down in one band and up in the other, the onsets 0.35 s apart.

use qn_core::{Epoch, Onset, Polarity, Trace};
use qn_dsp::{Band, butter, sosfilt};
use serde::{Deserialize, Serialize};

/// Stations at least this far from the origin, km, are picked here; nearer
/// ones by PhaseNet.
pub const MIN_DISTANCE_KM: f64 = 1000.0;

/// The guided picker's settings. The defaults were set on the 2026-12-18
/// M 7.1 east of Hokkaido (25 GSN verticals 26°–89° away, see
/// `crates/qn-engine/tests/teleseismic_hokkaido.rs`): on 0.5–2 Hz every one
/// read an onset within 5 s of AK135's P at SNR 5.1 or more, and on noise
/// alone (a predicted time 150 s early) at most 0.9; on 0.7–2 Hz three
/// onsets fell below SNR 4.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuidedConfig {
    /// Band-pass corners, Hz. Default 0.5–2.
    pub band_hz: (f64, f64),
    /// Butterworth order (causal: an onset is not smeared ahead of
    /// itself). Default 4.
    pub order: usize,
    /// The record's first seconds, the filter settling, are not read.
    /// Default 10.
    pub settle_s: f64,
    /// The onset is looked for this far either side of the predicted time,
    /// s. Default 20.
    pub search_s: f64,
    /// The noise level is the RMS of this long before the search window, s.
    /// Default 20.
    pub pre_noise_s: f64,
    /// Trailing RMS window of the trigger, s. Default 1.
    pub envelope_s: f64,
    /// The trigger: the trailing RMS reaching this many times the noise
    /// level. Default 3.
    pub trigger_ratio: f64,
    /// The AIC is read from this long before the trigger to this long
    /// after it, s. Default (10, 5).
    pub aic_s: (f64, f64),
    /// The SNR's signal: the RMS of this long after the pick, s. Default 5.
    pub signal_s: f64,
    /// The SNR's noise: the RMS from the first to the second of these
    /// before the pick, s. Default (30, 20).
    pub noise_s: (f64, f64),
    /// The lowest SNR kept. Default 4.
    pub min_snr: f64,
    /// A pick farther than this from the predicted time is not kept, s.
    /// Default 10.
    pub accept_s: f64,
    /// SNRs at or above which a pick gets HYPO71 weight 0, 1, 2; below the
    /// last it gets 3. Default `[f64::INFINITY, 20, 8]`: a teleseismic onset
    /// read on a 2 Hz band is never a weight-0 reading.
    pub weight_snr: [f64; 3],
    /// [`common_shift`] reads each record this far either side of its
    /// predicted time, s. Default 45.
    pub shift_search_s: f64,
    /// [`common_shift`] needs at least this many onsets. Default 3.
    pub min_shift_picks: usize,
}

impl Default for GuidedConfig {
    fn default() -> Self {
        Self {
            band_hz: (0.5, 2.0),
            order: 4,
            settle_s: 10.0,
            search_s: 20.0,
            pre_noise_s: 20.0,
            envelope_s: 1.0,
            trigger_ratio: 3.0,
            aic_s: (10.0, 5.0),
            signal_s: 5.0,
            noise_s: (30.0, 20.0),
            min_snr: 4.0,
            accept_s: 10.0,
            weight_snr: [f64::INFINITY, 20.0, 8.0],
            shift_search_s: 45.0,
            min_shift_picks: 3,
        }
    }
}

impl GuidedConfig {
    /// The HYPO71 weight code (0 best … 3) for a pick's SNR.
    pub fn weight_for(&self, snr: f64) -> u8 {
        self.weight_snr
            .iter()
            .position(|&w| snr >= w)
            .map_or(3, |i| i as u8)
    }

    /// The record [`pick_guided`] needs round a predicted time `tp`: from
    /// the filter settling before the noise ahead of the search window to
    /// the signal after its end.
    pub fn span(&self, tp: Epoch) -> (Epoch, Epoch) {
        (
            tp - self.search_s - self.pre_noise_s.max(self.noise_s.0) - self.settle_s,
            tp + self.search_s + self.aic_s.1.max(self.signal_s),
        )
    }

    /// The record [`pick_guided_set`] needs round a predicted time `tp`:
    /// [`Self::span`] round any time the common shift may move it to.
    pub fn set_span(&self, tp: Epoch) -> (Epoch, Epoch) {
        let shift = self.shift_search_s.max(0.0);
        let (t0, t1) = self.span(tp);
        (t0 - shift, t1 + shift)
    }

    /// The wide reading [`common_shift`] makes: the search and accept
    /// windows [`Self::shift_search_s`] wide.
    fn wide(&self) -> Self {
        Self {
            search_s: self.shift_search_s,
            accept_s: self.shift_search_s,
            ..self.clone()
        }
    }
}

/// An onset [`pick_guided`] read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuidedPick {
    /// The onset, epoch s.
    pub time: Epoch,
    /// Its SNR (band-passed RMS after over before).
    pub snr: f64,
    /// Its HYPO71 weight code ([`GuidedConfig::weight_for`]).
    pub weight: u8,
}

impl GuidedPick {
    /// The guided picker reads no first motion (module docs).
    pub const POLARITY: Polarity = Polarity::Unknown;
    /// A teleseismic onset on a 2 Hz band is emergent.
    pub const ONSET: Onset = Onset::Emergent;
}

/// Why [`pick_guided`] kept no onset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GuidedMiss {
    /// The record does not cover [`GuidedConfig::span`], holds non-finite
    /// samples there, or its rate cannot carry the band.
    Unusable,
    /// The trailing RMS never reached the trigger in the search window.
    NoTrigger,
    /// The onset's SNR is below [`GuidedConfig::min_snr`].
    LowSnr {
        /// The onset found.
        time: Epoch,
        /// Its SNR.
        snr: f64,
    },
    /// The onset lies farther than [`GuidedConfig::accept_s`] from the
    /// predicted time.
    OffTime {
        /// The onset found.
        time: Epoch,
        /// Its SNR.
        snr: f64,
    },
}

/// The common shift of a set of predicted P times (each record's vertical
/// and its predicted time): the median offset of the onsets
/// [`pick_guided`] reads within [`GuidedConfig::shift_search_s`] of them
/// that clear the SNR gate, s. `None` with fewer than
/// [`GuidedConfig::min_shift_picks`] such onsets.
pub fn common_shift(records: &[(&Trace, Epoch)], cfg: &GuidedConfig) -> Option<f64> {
    let wide = cfg.wide();
    let offsets: Vec<f64> = records
        .iter()
        .filter_map(|&(z, tp)| pick_guided(z, tp, &wide).ok().map(|p| p.time - tp))
        .collect();
    median_shift(&offsets, cfg)
}

/// The common shift of onsets already in hand: the median of `offsets`
/// (each onset less its predicted time), s, the non-finite ones left out.
/// `None` with fewer than [`GuidedConfig::min_shift_picks`].
/// [`common_shift`] is this over the onsets it reads.
pub fn median_shift(offsets: &[f64], cfg: &GuidedConfig) -> Option<f64> {
    let mut offsets: Vec<f64> = offsets.iter().copied().filter(|o| o.is_finite()).collect();
    if offsets.len() < cfg.min_shift_picks.max(1) {
        return None;
    }
    offsets.sort_by(f64::total_cmp);
    let mid = offsets.len() / 2;
    Some(if offsets.len().is_multiple_of(2) {
        (offsets[mid - 1] + offsets[mid]) / 2.0
    } else {
        offsets[mid]
    })
}

/// Each record's P onset (module docs), guided by one origin: picked round
/// its predicted time plus the set's [`common_shift`] (none when it has
/// none). Returns the shift and, in `records` order, each pick or why
/// there is none; the accept window is round the shifted time.
pub fn pick_guided_set(
    records: &[(&Trace, Epoch)],
    cfg: &GuidedConfig,
) -> (Option<f64>, Vec<Result<GuidedPick, GuidedMiss>>) {
    let shift = common_shift(records, cfg);
    let by = shift.unwrap_or(0.0);
    let picks = records
        .iter()
        .map(|&(z, tp)| pick_guided(z, tp + by, cfg))
        .collect();
    (shift, picks)
}

/// The P onset on the vertical `z` round the predicted time `tp`
/// (module docs), or why there is none.
pub fn pick_guided(z: &Trace, tp: Epoch, cfg: &GuidedConfig) -> Result<GuidedPick, GuidedMiss> {
    let rate = z.rate;
    let (lo, hi) = cfg.band_hz;
    if !(rate.is_finite() && tp.is_finite() && lo > 0.0 && hi > lo && hi < 0.45 * rate) {
        return Err(GuidedMiss::Unusable);
    }
    let (t0, t1) = cfg.span(tp);
    let idx = |t: Epoch| ((t - z.start) * rate).round();
    // A record cut on its own sample grid may miss the span's ends by a
    // sample; the filter's settling time absorbs it.
    let n = z.data.len() as f64;
    let (a, b) = (idx(t0), idx(t1));
    if a < -1.0 || b > n + 1.0 || b.min(n) <= a.max(0.0) {
        return Err(GuidedMiss::Unusable);
    }
    let (a, b) = (a.max(0.0) as usize, b.min(n) as usize);
    let mut x: Vec<f64> = z.data.read(a..b).iter().map(|&v| f64::from(v)).collect();
    if x.iter().any(|v| !v.is_finite()) {
        return Err(GuidedMiss::Unusable);
    }
    qn_dsp::demean(&mut x);
    let sos = butter(cfg.order, Band::Bandpass(lo, hi), rate).map_err(|_| GuidedMiss::Unusable)?;
    sosfilt(&sos, &mut x);
    // Sample `i` of `x` is at `t0 + i / rate`.
    let at = |t: Epoch| ((t - t0) * rate).round().clamp(0.0, x.len() as f64) as usize;
    let time = |i: usize| t0 + i as f64 / rate;
    let rms = |from: usize, to: usize| {
        let n = to.saturating_sub(from);
        if n == 0 {
            return f64::NAN;
        }
        (x[from..to].iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt()
    };
    let (s0, s1) = (at(tp - cfg.search_s), at(tp + cfg.search_s));
    let noise = rms(at(tp - cfg.search_s - cfg.pre_noise_s), s0);
    if !(noise.is_finite() && noise > 0.0) {
        return Err(GuidedMiss::Unusable);
    }
    let w = ((cfg.envelope_s * rate).round() as usize).max(1);
    let level = cfg.trigger_ratio * noise;
    let trigger = (s0.max(w)..s1)
        .find(|&i| rms(i + 1 - w, i + 1) >= level)
        .ok_or(GuidedMiss::NoTrigger)?;
    let t_trigger = time(trigger);
    let (from, to) = (at(t_trigger - cfg.aic_s.0), at(t_trigger + cfg.aic_s.1));
    let onset = from + aic_minimum(&x[from..to]).ok_or(GuidedMiss::NoTrigger)?;
    let t_onset = time(onset);
    let signal = rms(onset, at(t_onset + cfg.signal_s));
    let before = rms(at(t_onset - cfg.noise_s.0), at(t_onset - cfg.noise_s.1));
    let snr = if before > 0.0 { signal / before } else { 0.0 };
    if (t_onset - tp).abs() > cfg.accept_s {
        return Err(GuidedMiss::OffTime { time: t_onset, snr });
    }
    if snr.is_nan() || snr < cfg.min_snr {
        return Err(GuidedMiss::LowSnr { time: t_onset, snr });
    }
    Ok(GuidedPick {
        time: t_onset,
        snr,
        weight: cfg.weight_for(snr),
    })
}

/// The split of `x` where Maeda's AIC, `k·ln var(x[..k]) + (n−k−1)·ln
/// var(x[k..])`, is least, at least a tenth of the window (and 10 samples)
/// from either end. `None` for a window too short to split.
fn aic_minimum(x: &[f64]) -> Option<usize> {
    let n = x.len();
    let margin = (n / 10).max(10);
    if n < 2 * margin + 1 {
        return None;
    }
    let mut cs = vec![0.0; n + 1];
    let mut cs2 = vec![0.0; n + 1];
    for (i, &v) in x.iter().enumerate() {
        cs[i + 1] = cs[i] + v;
        cs2[i + 1] = cs2[i] + v * v;
    }
    let var = |a: usize, b: usize| {
        let m = (b - a) as f64;
        let mu = (cs[b] - cs[a]) / m;
        ((cs2[b] - cs2[a]) / m - mu * mu).max(1e-300)
    };
    (margin..n - margin)
        .map(|k| {
            let aic = k as f64 * var(0, k).ln() + (n - k - 1) as f64 * var(k, n).ln();
            (k, aic)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    const RATE: f64 = 20.0;
    /// The onset of the synthetic records, epoch s.
    const ONSET: Epoch = 1_000.0;

    /// Deterministic unit Gaussian noise (xorshift64*, Box–Muller).
    fn noise(n: usize, seed: u64) -> Vec<f64> {
        let mut state = seed.max(1);
        let mut uniform = || {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            ((state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                let (u, v) = (uniform(), uniform());
                (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
            })
            .collect()
    }

    /// 200 s at 20 Hz from `ONSET − 120 s`: unit noise, and from `ONSET` a
    /// 1 Hz wave of `amplitude` growing over its first quarter second.
    fn record(amplitude: f64, seed: u64) -> Trace {
        let start = ONSET - 120.0;
        let data = noise((200.0 * RATE) as usize, seed)
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                let t = start + i as f64 / RATE - ONSET;
                let wave = if t >= 0.0 {
                    amplitude * (4.0 * t).min(1.0) * (std::f64::consts::TAU * t).sin()
                } else {
                    0.0
                };
                (n + wave) as f32
            })
            .collect();
        Trace::new(Nslc::new("IU", "TEST", "00", "BHZ"), start, RATE, data)
    }

    #[test]
    fn an_onset_in_noise_is_found_where_it_starts() {
        let cfg = GuidedConfig::default();
        for (seed, error) in [(1, 3.0), (2, -6.0), (3, 9.0)] {
            // The predicted time misses the onset by `error` s.
            let pick = pick_guided(&record(30.0, seed), ONSET + error, &cfg).expect("a pick");
            // Within a quarter of the wave's period (it rises over that
            // quarter second, emerging from the noise as it does).
            assert!(
                (pick.time - ONSET).abs() <= 0.3,
                "{seed}: {}",
                pick.time - ONSET
            );
            assert!(pick.snr >= cfg.min_snr);
            assert_eq!(pick.weight, cfg.weight_for(pick.snr));
        }
        // Noise-free, the onset is read to a sample or two.
        let mut clean = record(30.0, 4);
        clean.data = clean
            .data
            .iter()
            .enumerate()
            .map(|(i, &v)| v - noise(clean.data.len(), 4)[i] as f32 * 0.999)
            .collect();
        let pick = pick_guided(&clean, ONSET + 2.0, &cfg).expect("a pick");
        assert!((pick.time - ONSET).abs() <= 0.1, "{}", pick.time - ONSET);
    }

    #[test]
    fn noise_alone_gives_no_pick() {
        let cfg = GuidedConfig::default();
        for seed in 1..=20 {
            let got = pick_guided(&record(0.0, seed), ONSET, &cfg);
            assert!(
                matches!(got, Err(GuidedMiss::NoTrigger | GuidedMiss::LowSnr { .. })),
                "{seed}: {got:?}"
            );
        }
    }

    #[test]
    fn the_snr_gate_and_the_time_bound_refuse_a_pick() {
        let strict = GuidedConfig {
            min_snr: 1e6,
            ..GuidedConfig::default()
        };
        assert!(matches!(
            pick_guided(&record(30.0, 5), ONSET, &strict),
            Err(GuidedMiss::LowSnr { time, .. }) if (time - ONSET).abs() < 0.3
        ));
        // Predicted 15 s late: the onset is found, 15 s off.
        assert!(matches!(
            pick_guided(&record(30.0, 5), ONSET + 15.0, &GuidedConfig::default()),
            Err(GuidedMiss::OffTime { time, .. }) if (time - ONSET).abs() < 0.3
        ));
    }

    #[test]
    fn a_record_that_cannot_carry_the_window_or_band_gives_none() {
        let cfg = GuidedConfig::default();
        let full = record(30.0, 6);
        // Starts 30 s before the predicted time: the noise is not there.
        let late = full.slice(ONSET - 30.0, ONSET + 60.0).expect("slice");
        assert_eq!(pick_guided(&late, ONSET, &cfg), Err(GuidedMiss::Unusable));
        // Cut on its own sample grid a record may miss the span by part of
        // a sample at either end; that still reads.
        let (t0, t1) = cfg.span(ONSET);
        let grid = full.slice(t0 + 0.7 / RATE, t1 - 0.7 / RATE).expect("slice");
        assert!(grid.start > t0, "{}", grid.start - t0);
        assert!(pick_guided(&grid, ONSET, &cfg).is_ok());
        let short = full.slice(t0 + 2.5 / RATE, t1).expect("slice");
        assert_eq!(pick_guided(&short, ONSET, &cfg), Err(GuidedMiss::Unusable));
        let mut gap = full.clone();
        gap.data[(110.0 * RATE) as usize] = f32::NAN;
        assert_eq!(pick_guided(&gap, ONSET, &cfg), Err(GuidedMiss::Unusable));
        let slow = Trace::new(full.nslc.clone(), full.start, 4.0, vec![0.0; 800]);
        assert_eq!(pick_guided(&slow, ONSET, &cfg), Err(GuidedMiss::Unusable));
        assert_eq!(
            pick_guided(&full, f64::NAN, &cfg),
            Err(GuidedMiss::Unusable)
        );
    }

    #[test]
    fn weights_follow_the_snr_and_the_span_covers_the_windows() {
        let cfg = GuidedConfig::default();
        assert_eq!(cfg.weight_for(1e9), 1, "never weight 0");
        assert_eq!(cfg.weight_for(20.0), 1);
        assert_eq!(cfg.weight_for(19.9), 2);
        assert_eq!(cfg.weight_for(8.0), 2);
        assert_eq!(cfg.weight_for(5.0), 3);
        assert_eq!(
            cfg.span(100.0),
            (100.0 - 20.0 - 30.0 - 10.0, 100.0 + 20.0 + 5.0)
        );
        assert_eq!(
            cfg.set_span(100.0),
            (100.0 - 45.0 - 20.0 - 30.0 - 10.0, 100.0 + 45.0 + 20.0 + 5.0)
        );
    }

    /// An origin 18 s early predicts every onset 14–22 s too soon (its
    /// epicentre off too): alone, none is within the accept window; as a
    /// set, their median offset shifts every predicted time and each onset
    /// is read where it starts.
    #[test]
    fn a_set_guided_by_a_late_origin_is_read_once_shifted() {
        let cfg = GuidedConfig::default();
        let jitter = [-4.0, -3.0, -1.0, 0.0, 1.0, 2.0, 3.0, 4.0];
        let records: Vec<Trace> = (11..19).map(|seed| record(30.0, seed)).collect();
        let set: Vec<(&Trace, Epoch)> = records
            .iter()
            .zip(jitter)
            .map(|(z, j)| (z, ONSET - 18.0 + j))
            .collect();
        for &(z, tp) in &set {
            // Off time, or (22 s late) beyond the search window.
            let alone = pick_guided(z, tp, &cfg);
            assert!(
                matches!(
                    alone,
                    Err(GuidedMiss::OffTime { .. } | GuidedMiss::NoTrigger)
                ),
                "{alone:?}"
            );
        }
        let (shift, picks) = pick_guided_set(&set, &cfg);
        let shift = shift.expect("a shift");
        assert!((shift - 17.5).abs() < 0.5, "{shift}");
        assert_eq!(common_shift(&set, &cfg), Some(shift));
        for pick in &picks {
            let pick = pick.as_ref().expect("a pick");
            assert!((pick.time - ONSET).abs() <= 0.3, "{}", pick.time - ONSET);
        }
    }

    /// Noise alone has no shift and no pick; too few onsets give no shift
    /// and the stations are picked round their predicted times.
    #[test]
    fn noise_or_too_few_onsets_give_no_shift() {
        let cfg = GuidedConfig::default();
        let quiet: Vec<Trace> = (21..27).map(|seed| record(0.0, seed)).collect();
        let set: Vec<(&Trace, Epoch)> = quiet.iter().map(|z| (z, ONSET)).collect();
        let (shift, picks) = pick_guided_set(&set, &cfg);
        assert_eq!(shift, None);
        assert!(picks.iter().all(Result::is_err), "{picks:?}");
        let two: Vec<Trace> = (31..33).map(|seed| record(30.0, seed)).collect();
        let set: Vec<(&Trace, Epoch)> = two.iter().map(|z| (z, ONSET + 2.0)).collect();
        assert_eq!(common_shift(&set, &cfg), None);
        let (shift, picks) = pick_guided_set(&set, &cfg);
        assert_eq!(shift, None);
        for pick in &picks {
            let pick = pick.as_ref().expect("a pick");
            assert!((pick.time - ONSET).abs() <= 0.3);
        }
    }

    /// Onsets in hand: the median of their offsets (the middle one, or the
    /// mean of the middle two), non-finite offsets left out; fewer than
    /// three give none.
    #[test]
    fn the_shift_of_onsets_in_hand_is_their_median_offset() {
        let cfg = GuidedConfig::default();
        assert_eq!(median_shift(&[4.0, -1.0, 2.5], &cfg), Some(2.5));
        assert_eq!(median_shift(&[4.0, -1.0, 2.0, 30.0], &cfg), Some(3.0));
        assert_eq!(median_shift(&[4.0, f64::NAN, 2.0, 1.0], &cfg), Some(2.0));
        assert_eq!(median_shift(&[4.0, f64::INFINITY, 2.0], &cfg), None);
        assert_eq!(median_shift(&[], &cfg), None);
        let one = GuidedConfig {
            min_shift_picks: 1,
            ..cfg
        };
        assert_eq!(median_shift(&[-7.5], &one), Some(-7.5));
    }
}
