//! Basic waveform quality control (QC) to detect and exclude obviously broken
//! or malfunctioning sensors before picking, location, and magnitude estimation.
//!
//! Checks are intentionally conservative so genuine earthquakes (including large
//! near-field and teleseismic events) are never rejected, while clearly abnormal
//! channels are flagged:
//! - [`QcIssue::DeadChannel`]: flat/constant line, stuck digitizer, or integer
//!   ADC quantized within a few counts over an extended window.
//! - [`QcIssue::Clipped`]: sensor pinned at the maximum/minimum rail for more
//!   than 25% of the recording.
//! - [`QcIssue::BaselineDrift`]: severe long-term baseline drift, mass
//!   recentering ramps, or huge DC steps where the 2-second baseline wanders far
//!   more than the local seismic/noise amplitude.

use std::collections::BTreeMap;

use qn_core::{Nslc, StationId, Trace};
use serde::{Deserialize, Serialize};

use crate::grouping::Instrument;

/// Basic instrument / waveform quality-control anomaly classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QcIssue {
    /// Flat line, stuck samples, or dead ADC quantized to only a few counts.
    DeadChannel,
    /// Waveform saturated / pinned at a rail for an extended fraction of time.
    Clipped,
    /// Persistent long-period baseline drift, mass-recentering ramp, or huge DC step.
    BaselineDrift,
}

impl QcIssue {
    /// Stable machine-readable code sent to the UI for localization.
    pub fn code(self) -> &'static str {
        match self {
            Self::DeadChannel => "dead_channel",
            Self::Clipped => "clipped",
            Self::BaselineDrift => "baseline_drift",
        }
    }

    /// Short English diagnostic summary for logs and picker skip reasons.
    pub fn label(self) -> &'static str {
        match self {
            Self::DeadChannel => "dead/flat channel",
            Self::Clipped => "rail clipped",
            Self::BaselineDrift => "baseline drift",
        }
    }
}

/// Detailed quantitative waveform QC diagnostics for a single trace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QcMetrics {
    /// Detected QC issue, or `None` when the channel passes all checks.
    pub issue: Option<QcIssue>,
    /// Total samples in the inspected trace.
    pub sample_count: usize,
    /// Number of finite (non-NaN/Inf) samples.
    pub finite_count: usize,
    /// Sample rate in Hz.
    pub sample_rate: f64,
    /// Duration of finite samples in seconds.
    pub duration_s: f64,
    /// Minimum sample value (counts or pre-calibrated units).
    pub min: Option<f64>,
    /// Maximum sample value.
    pub max: Option<f64>,
    /// Arithmetic mean (DC offset).
    pub mean: Option<f64>,
    /// Demeaned RMS amplitude.
    pub rms: Option<f64>,
    /// Peak-to-peak range (`max - min`).
    pub peak_to_peak: Option<f64>,
    /// Whether all samples are integer-valued (typical raw ADC counts).
    pub all_integer: bool,
    /// Percentage of consecutive samples that are identical (stuck-digitizer metric).
    pub same_consecutive_pct: f64,
    /// Percentage of samples pinned at the extreme max or min rail.
    pub clipped_pct: f64,
    /// Median 2-second block p90–p10 swing (background local AC amplitude).
    pub local_ac_2s: Option<f64>,
    /// Interquartile range (p75–p25) of 2-second block medians.
    pub baseline_iqr_2s: Option<f64>,
    /// 90% span (p95–p05) of 2-second block medians.
    pub baseline_p95_2s: Option<f64>,
    /// 90% span (p95–p05) of 10-second block medians.
    pub baseline_p95_10s: Option<f64>,
    /// Ratio `baseline_iqr_2s / local_ac_2s`.
    pub drift_iqr_ratio: Option<f64>,
    /// Ratio `baseline_p95_2s / local_ac_2s`.
    pub drift_p95_ratio: Option<f64>,
    /// Ratio `baseline_p95_10s / local_ac_2s`.
    pub drift_10s_ratio: Option<f64>,
}

/// Computes full quantitative QC diagnostics and verdict for a single trace.
pub fn inspect_trace_qc(trace: &Trace) -> QcMetrics {
    let mut out = QcMetrics {
        sample_count: trace.data.len(),
        sample_rate: if trace.rate.is_finite() && trace.rate > 0.0 {
            trace.rate
        } else {
            0.0
        },
        ..QcMetrics::default()
    };
    if out.sample_rate <= 0.0 {
        return out;
    }
    let fs = out.sample_rate;
    let finite: Vec<f64> = trace
        .data
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .map(f64::from)
        .collect();
    let n = finite.len();
    out.finite_count = n;
    out.duration_s = n as f64 / fs;
    if n == 0 {
        return out;
    }

    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    let mut sum = 0.0f64;
    let mut same_diff = 0usize;
    let mut all_integer = true;
    let mut prev = finite[0];
    for (idx, &v) in finite.iter().enumerate() {
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
        sum += v;
        if idx > 0 && (v - prev).abs() <= 1e-12 {
            same_diff += 1;
        }
        prev = v;
        if all_integer && (v - v.round()).abs() > 1e-5 {
            all_integer = false;
        }
    }
    let mean = sum / n as f64;
    let var = finite.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / n as f64;
    let range = max_v - min_v;

    out.min = min_v.is_finite().then_some(min_v);
    out.max = max_v.is_finite().then_some(max_v);
    out.mean = mean.is_finite().then_some(mean);
    out.rms = var.sqrt().is_finite().then_some(var.sqrt());
    out.peak_to_peak = range.is_finite().then_some(range);
    out.all_integer = all_integer;
    out.same_consecutive_pct = if n > 1 {
        100.0 * same_diff as f64 / (n - 1) as f64
    } else {
        0.0
    };

    if range.is_finite() && range > 0.0 {
        let eps = (range * 1e-5).max(1e-6);
        let at_max = finite.iter().filter(|&&v| (max_v - v) <= eps).count();
        let at_min = finite.iter().filter(|&&v| (v - min_v) <= eps).count();
        out.clipped_pct = 100.0 * at_max.max(at_min) as f64 / n as f64;
    }

    // Block-level baseline wander & background AC statistics (computed whenever
    // >= 15 two-second blocks exist, even if an earlier dead/clipped check fired).
    let block_len = (fs * 2.0).round().max(10.0) as usize;
    let n_blocks = n / block_len;
    if n_blocks >= 15 {
        let mut block_meds = Vec::with_capacity(n_blocks);
        let mut block_spans = Vec::with_capacity(n_blocks);
        let mut scratch = Vec::with_capacity(block_len);
        for b in 0..n_blocks {
            scratch.clear();
            scratch.extend_from_slice(&finite[b * block_len..(b + 1) * block_len]);
            let (p10, m, p90) = quantiles_10_50_90(&mut scratch);
            block_meds.push(m);
            block_spans.push(p90 - p10);
        }
        block_meds.sort_by(f64::total_cmp);
        block_spans.sort_by(f64::total_cmp);
        let med_iqr = quantile_sorted(&block_meds, 0.75) - quantile_sorted(&block_meds, 0.25);
        let med_p95_p05 = quantile_sorted(&block_meds, 0.95) - quantile_sorted(&block_meds, 0.05);
        let local_ac = quantile_sorted(&block_spans, 0.5);
        out.local_ac_2s = Some(local_ac);
        out.baseline_iqr_2s = Some(med_iqr);
        out.baseline_p95_2s = Some(med_p95_p05);
        if local_ac > 1e-9 {
            out.drift_iqr_ratio = Some(med_iqr / local_ac);
            out.drift_p95_ratio = Some(med_p95_p05 / local_ac);
        }

        let block10_len = (fs * 10.0).round().max(20.0) as usize;
        let n_blocks10 = n / block10_len;
        if n_blocks10 >= 6 {
            let mut meds10 = Vec::with_capacity(n_blocks10);
            let mut scratch10 = Vec::with_capacity(block10_len);
            for b in 0..n_blocks10 {
                scratch10.clear();
                scratch10.extend_from_slice(&finite[b * block10_len..(b + 1) * block10_len]);
                let mid = quantile_index(scratch10.len(), 0.5);
                meds10.push(*scratch10.select_nth_unstable_by(mid, f64::total_cmp).1);
            }
            meds10.sort_by(f64::total_cmp);
            let med10_p95_p05 = quantile_sorted(&meds10, 0.95) - quantile_sorted(&meds10, 0.05);
            out.baseline_p95_10s = Some(med10_p95_p05);
            if local_ac > 1e-9 {
                out.drift_10s_ratio = Some(med10_p95_p05 / local_ac);
            }
        }
    }

    let min_samples = (fs * 5.0).round().max(20.0) as usize;
    if n < min_samples {
        return out;
    }

    if !range.is_finite() || range <= 1e-9 {
        out.issue = Some(QcIssue::DeadChannel);
        return out;
    }
    // Stuck / frozen digitizer: >= 98% of consecutive samples identical.
    if n >= 100 && same_diff * 100 >= (n - 1) * 98 {
        out.issue = Some(QcIssue::DeadChannel);
        return out;
    }

    let is_low_gain = matches!(
        trace.nslc.cha.as_bytes().get(1).map(u8::to_ascii_uppercase),
        Some(b'N' | b'L' | b'G')
    );

    let duration_s = out.duration_s;
    // Integer-quantized dead high-gain ADC (e.g. ±7 counts noise over >= 30 s) —
    // never triggers on floating-point pre-calibrated traces (e.g. JMA gal CSV)
    // or quiet low-gain/strong-motion accelerometers (HN*/HL*/EN*/EL* routinely
    // sit within ±2–5 counts during quiet ambient background).
    if all_integer && !is_low_gain && duration_s >= 30.0 && range <= 20.0 {
        out.issue = Some(QcIssue::DeadChannel);
        return out;
    }

    // Rail clipping: > 25% of samples pinned at the extreme max or min rail
    // over a >= 10 s trace (excluding tiny integer quantization already checked).
    if duration_s >= 10.0 && range > 100.0 && out.clipped_pct > 25.0 {
        out.issue = Some(QcIssue::Clipped);
        return out;
    }

    if let (Some(local_ac), Some(med_iqr), Some(med_p95_p05)) =
        (out.local_ac_2s, out.baseline_iqr_2s, out.baseline_p95_2s)
    {
        // Dead integer-quantized high-gain ADC whose background 2-s swing is
        // <= 12 counts and overall RMS stays tiny (catches dead broadband /
        // short-period sensors with occasional spikes or small DC steps like
        // WSL/NDXH/EHYH, while keeping quiet healthy sites, float CSVs, and
        // low-gain/strong-motion accelerometers like HL*/HN* safe).
        if all_integer
            && !is_low_gain
            && local_ac <= 12.0
            && out.rms.is_some_and(|r| r <= 15.0)
            && range <= 250.0
        {
            out.issue = Some(QcIssue::DeadChannel);
            return out;
        }

        let local_ac_safe = local_ac.max(1e-9);
        // Severe drift over >= 30 s (mass recentering, huge steps).
        if med_p95_p05 > 500.0
            && med_iqr > 8.0 * local_ac_safe
            && med_p95_p05 > 15.0 * local_ac_safe
        {
            out.issue = Some(QcIssue::BaselineDrift);
            return out;
        }

        // Persistent multi-10-second baseline wander (e.g. WHY: meandering baseline
        // with small local seismic swing). Requiring 10-second persistence
        // (`med10 >= 0.70 * med2`) and substantial share of peak-to-peak
        // (`med10 >= 0.25 * range`) rejects oscillating near-field / surface-wave
        // earthquake records (e.g. M5.0 on SHUL/ECB) while catching true drift.
        if let Some(med10_p95_p05) = out.baseline_p95_10s
            && med10_p95_p05 > 500.0
            && med_iqr > 2.2 * local_ac_safe
            && med_p95_p05 > 5.5 * local_ac_safe
            && med10_p95_p05 > 5.0 * local_ac_safe
            && med10_p95_p05 >= 0.70 * med_p95_p05
            && med10_p95_p05 >= 0.25 * range
        {
            out.issue = Some(QcIssue::BaselineDrift);
            return out;
        }
    }

    out
}

/// Evaluates basic waveform QC on a single trace.
///
/// Returns `Some(QcIssue)` only when the trace clearly exhibits an instrument
/// malfunction; returns `None` for normal seismic waveforms or traces too short
/// to judge reliably.
pub fn check_trace_qc(trace: &Trace) -> Option<QcIssue> {
    inspect_trace_qc(trace).issue
}

/// Evaluates basic QC on a grouped 3-component instrument.
///
/// The vertical component is authoritative for P-wave picking; if it fails QC
/// the instrument is excluded.
pub fn check_instrument_qc(inst: &Instrument) -> Option<QcIssue> {
    check_trace_qc(&inst.components.z)
}

/// The longest valid (non-empty, positive finite rate) trace of each
/// unique channel.
fn longest_per_channel(traces: &[Trace]) -> BTreeMap<&Nslc, &Trace> {
    let mut best: BTreeMap<&Nslc, &Trace> = BTreeMap::new();
    for tr in traces {
        if tr.data.is_empty() || !tr.rate.is_finite() || tr.rate <= 0.0 {
            continue;
        }
        best.entry(&tr.nslc)
            .and_modify(|cur| {
                if tr.data.len() > cur.data.len() {
                    *cur = tr;
                }
            })
            .or_insert(tr);
    }
    best
}

/// Evaluates QC per unique channel (`Nslc`), checking the longest valid trace
/// for each channel.
pub fn scan_channel_qc(traces: &[Trace]) -> BTreeMap<Nslc, QcIssue> {
    longest_per_channel(traces)
        .into_iter()
        .filter_map(|(nslc, tr)| check_trace_qc(tr).map(|issue| (nslc.clone(), issue)))
        .collect()
}

/// Evaluates QC across raw traces, returning per-station (`NET.STA`) issues.
///
/// Evaluates the longest valid trace per unique channel on each station, then
/// considers all vertical channels (or all channels if no vertical exists).
/// A station is flagged ONLY when **every** considered channel fails QC, so a
/// multi-instrument site (e.g. `HK.HKPS` with healthy `00.BHZ` alongside a
/// malfunctioning `..HNZ`) is not poisoned by a single broken sensor.
pub fn scan_station_qc(traces: &[Trace]) -> BTreeMap<StationId, QcIssue> {
    station_issues(&longest_per_channel(traces), |_, tr| check_trace_qc(tr))
}

/// What [`scan_channel_qc`] and [`scan_station_qc`] flag, from one QC pass
/// over each channel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QcScan {
    /// [`scan_channel_qc`]'s channels.
    pub channels: BTreeMap<Nslc, QcIssue>,
    /// [`scan_station_qc`]'s stations.
    pub stations: BTreeMap<StationId, QcIssue>,
}

/// [`scan_channel_qc`] and [`scan_station_qc`] together, checking each
/// channel's longest valid trace once.
pub fn scan_qc(traces: &[Trace]) -> QcScan {
    let best = longest_per_channel(traces);
    let issues: BTreeMap<&Nslc, Option<QcIssue>> = best
        .iter()
        .map(|(&nslc, &tr)| (nslc, check_trace_qc(tr)))
        .collect();
    let stations = station_issues(&best, |nslc, _| issues.get(nslc).copied().flatten());
    let channels = issues
        .into_iter()
        .filter_map(|(nslc, issue)| issue.map(|i| (nslc.clone(), i)))
        .collect();
    QcScan { channels, stations }
}

/// [`scan_station_qc`]'s rule over the channels' longest traces `best`,
/// each considered channel's issue from `issue_of`.
fn station_issues<'t>(
    best: &BTreeMap<&'t Nslc, &'t Trace>,
    mut issue_of: impl FnMut(&Nslc, &Trace) -> Option<QcIssue>,
) -> BTreeMap<StationId, QcIssue> {
    let mut by_station: BTreeMap<StationId, Vec<(&Nslc, &Trace)>> = BTreeMap::new();
    for (&nslc, &tr) in best {
        by_station
            .entry(tr.nslc.station_id())
            .or_default()
            .push((nslc, tr));
    }
    let mut out = BTreeMap::new();
    for (sid, chs) in by_station {
        let has_vertical = chs.iter().any(|(_, tr)| tr.nslc.is_vertical());
        let mut considered = 0usize;
        let mut first_issue: Option<QcIssue> = None;
        let mut any_healthy = false;
        for (nslc, tr) in chs {
            if has_vertical && !tr.nslc.is_vertical() {
                continue;
            }
            considered += 1;
            match issue_of(nslc, tr) {
                Some(issue) => {
                    if first_issue.is_none() {
                        first_issue = Some(issue);
                    }
                }
                None => {
                    any_healthy = true;
                }
            }
        }
        if considered > 0
            && !any_healthy
            && let Some(issue) = first_issue
        {
            out.insert(sid, issue);
        }
    }
    out
}

/// The index of quantile `p` in a sorted slice of `n > 0` values.
fn quantile_index(n: usize, p: f64) -> usize {
    (((n - 1) as f64 * p.clamp(0.0, 1.0)).round() as usize).min(n - 1)
}

fn quantile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[quantile_index(sorted.len(), p)]
}

/// [`quantile_sorted`] at 0.1, 0.5 and 0.9 of `v` (non-empty, finite),
/// reordering it instead of sorting: by selection, the median first, then
/// the lower quantile among the values below it and the upper one among
/// those above. Values that compare equal under `total_cmp` are the same
/// bits, so these are exactly the sorted slice's elements.
fn quantiles_10_50_90(v: &mut [f64]) -> (f64, f64, f64) {
    let n = v.len();
    let (i10, i50, i90) = (
        quantile_index(n, 0.1),
        quantile_index(n, 0.5),
        quantile_index(n, 0.9),
    );
    let (below, &mut mid, above) = v.select_nth_unstable_by(i50, f64::total_cmp);
    let p10 = if i10 < i50 {
        *below.select_nth_unstable_by(i10, f64::total_cmp).1
    } else {
        mid
    };
    let p90 = if i90 > i50 {
        *above
            .select_nth_unstable_by(i90 - i50 - 1, f64::total_cmp)
            .1
    } else {
        mid
    };
    (p10, mid, p90)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    fn make_trace(sta: &str, rate: f64, data: Vec<f32>) -> Trace {
        Trace::new(Nslc::new("TW", sta, "", "HHZ"), 1_700_000_000.0, rate, data)
    }

    #[test]
    fn normal_seismic_noise_and_quake_pass_qc() {
        let rate = 100.0;
        let n = 6000; // 60 s
        let mut s = 42u64;
        let mut rnd = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) as f32
        };
        let data: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let mut v = rnd() * 400.0;
                if (20.0..35.0).contains(&t) {
                    let dt = t - 20.0;
                    v += 50_000.0
                        * (-(dt / 3.0)).exp() as f32
                        * (2.0 * std::f64::consts::PI * 3.0 * dt).sin() as f32;
                }
                v
            })
            .collect();
        assert_eq!(check_trace_qc(&make_trace("NACB", rate, data)), None);
    }

    #[test]
    fn long_period_surface_wave_does_not_false_positive() {
        // 20-second period teleseismic surface wave across 120 s
        let rate = 20.0;
        let n = 2400;
        let data: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                (50_000.0 * (2.0 * std::f64::consts::PI * t / 20.0).sin()) as f32
            })
            .collect();
        assert_eq!(check_trace_qc(&make_trace("TPUB", rate, data)), None);
    }

    #[test]
    fn small_float_precalibrated_jma_trace_passes_qc() {
        let rate = 100.0;
        let n = 6000;
        let data: Vec<f32> = (0..n)
            .map(|i| ((i as f64 * 0.13).sin() * 0.05) as f32)
            .collect();
        assert_eq!(check_trace_qc(&make_trace("95028", rate, data)), None);
    }

    #[test]
    fn detects_dead_flat_and_low_integer_quantized_channel() {
        let flat = make_trace("FLAT", 100.0, vec![123.0; 6000]);
        assert_eq!(check_trace_qc(&flat), Some(QcIssue::DeadChannel));

        // Like EHYH (±7 integer counts over 60 s)
        let quant: Vec<f32> = (0..6000).map(|i| ((i % 15) - 7) as f32).collect();
        assert_eq!(
            check_trace_qc(&make_trace("EHYH", 100.0, quant)),
            Some(QcIssue::DeadChannel)
        );
    }

    #[test]
    fn detects_rail_clipping() {
        let mut data: Vec<f32> = (0..3000)
            .map(|i| ((i as f64 * 0.2).sin() * 5000.0) as f32)
            .collect();
        // Pin 40% of samples at ADC rail
        for v in &mut data[0..1200] {
            *v = 8_388_607.0;
        }
        assert_eq!(
            check_trace_qc(&make_trace("CLIP", 100.0, data)),
            Some(QcIssue::Clipped)
        );
    }

    #[test]
    fn detects_long_term_baseline_drift_and_dc_step() {
        // Like ETLH: huge multi-minute baseline ramp/recentering (±8.6M counts)
        // with comparatively small local 2-s noise (~500 counts).
        let rate = 100.0;
        let n = 12_000; // 120 s
        let data: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let ramp = if t < 40.0 {
                    -5_000_000.0 + 250_000.0 * t
                } else if t < 80.0 {
                    5_000_000.0 - 200_000.0 * (t - 40.0)
                } else {
                    -4_000_000.0
                };
                let noise = (i as f64 * 0.37).sin() * 500.0;
                (ramp + noise) as f32
            })
            .collect();
        assert_eq!(
            check_trace_qc(&make_trace("ETLH", rate, data)),
            Some(QcIssue::BaselineDrift)
        );
    }

    #[test]
    fn detects_dead_adc_with_spikes_and_moderate_long_term_wander() {
        // Like WSL: flat ±2 integer ADC noise with occasional spikes & small DC step.
        let rate = 100.0;
        let n = 12_000;
        let mut wsl: Vec<f32> = (0..n)
            .map(|i| {
                let step = if i > 7_000 { 15 } else { 0 };
                (step + (i % 5) - 2) as f32
            })
            .collect();
        wsl[8_000] = 120.0;
        wsl[9_500] = -20.0;
        assert_eq!(
            check_trace_qc(&make_trace("WSL", rate, wsl)),
            Some(QcIssue::DeadChannel)
        );

        // Like WHY: slow multi-minute meandering drift (~2200 counts) over small (~200 count) noise.
        let why: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let drift = 1200.0 * (2.0 * std::f64::consts::PI * t / 110.0).sin()
                    + 400.0 * (2.0 * std::f64::consts::PI * t / 47.0).cos();
                let noise = 100.0 * (i as f64 * 0.41).sin();
                (drift + noise) as f32
            })
            .collect();
        assert_eq!(
            check_trace_qc(&make_trace("WHY", rate, why)),
            Some(QcIssue::BaselineDrift)
        );
    }

    fn fnv(h: &mut u64, s: &str) {
        for byte in s.bytes() {
            *h ^= u64::from(byte);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// Every field of `m`, each `f64` by its bits.
    fn metrics_bits(m: &QcMetrics) -> String {
        let b = |v: f64| format!("{:016x}", v.to_bits());
        let ob = |v: Option<f64>| v.map_or_else(|| "-".to_string(), b);
        format!(
            "{:?} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            m.issue,
            m.sample_count,
            m.finite_count,
            b(m.sample_rate),
            b(m.duration_s),
            ob(m.min),
            ob(m.max),
            ob(m.mean),
            ob(m.rms),
            ob(m.peak_to_peak),
            m.all_integer,
            b(m.same_consecutive_pct),
            b(m.clipped_pct),
            ob(m.local_ac_2s),
            ob(m.baseline_iqr_2s),
            ob(m.baseline_p95_2s),
            ob(m.baseline_p95_10s),
            ob(m.drift_iqr_ratio),
            ob(m.drift_p95_ratio),
            ob(m.drift_10s_ratio),
        )
    }

    /// Traces with ties, signed zeros, gaps, steps and rails, at rates whose
    /// blocks are odd and even in length.
    fn edge_traces() -> Vec<Trace> {
        let mut s = 7u64;
        let mut rnd = move || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        let mut out = Vec::new();
        for (k, rate) in [100.0, 40.0, 50.0, 1.0, 13.0].into_iter().enumerate() {
            let n = (rate * 300.0) as usize;
            let data: Vec<f32> = (0..n)
                .map(|i| {
                    let t = i as f64 / rate;
                    let v = match k {
                        // Few distinct values: many ties in every block.
                        0 => (rnd() * 6.0).round(),
                        // Signed zeros and gaps.
                        1 if i % 17 == 0 => f64::NAN,
                        1 if i % 5 == 0 => -0.0,
                        1 => (rnd() * 3.0).round() * 0.0 + rnd() * 1e3,
                        // A baseline that wanders and steps.
                        2 => rnd() * 50.0 + if t > 150.0 { 4000.0 } else { t * 10.0 },
                        // Pinned at the rails a third of the time.
                        3 => (rnd() * 4e4).clamp(-8e3, 8e3),
                        _ => rnd() * 1e-3 + (t * 0.7).sin(),
                    };
                    v as f32
                })
                .collect();
            out.push(Trace::new(
                Nslc::new("XX", &format!("E{k}"), "", "HHZ"),
                1_700_000_000.0,
                rate,
                data,
            ));
        }
        out
    }

    /// `inspect_trace_qc` to the bit on the gdms M5 fixture and the edge
    /// traces (the hash of every field of every trace's metrics, from the
    /// sort-based quantiles of 2026-12-15).
    #[test]
    fn qc_metrics_are_pinned_to_the_bit() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gdms_m5.mseed");
        let mut traces = qn_mseed::read_traces(&std::fs::read(&path).unwrap()).unwrap();
        traces.extend(edge_traces());
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for tr in &traces {
            fnv(&mut h, &tr.nslc.to_string());
            fnv(&mut h, &metrics_bits(&inspect_trace_qc(tr)));
        }
        assert_eq!(traces.len(), 92);
        assert_eq!(h, 0xb31b_dc18_1b07_9e55, "QC metrics hash {h:#018x}");
    }

    /// The selected 10/50/90 % quantiles are the sorted slice's, bit for
    /// bit, for every block length from 1 to 64 and blocks with ties and
    /// signed zeros.
    #[test]
    fn selected_quantiles_are_the_sorted_ones() {
        let mut s = 99u64;
        let mut rnd = move || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        for n in 1..=64 {
            for kind in 0..4 {
                let v: Vec<f64> = (0..n)
                    .map(|_| match kind {
                        0 => rnd() * 1e3,
                        1 => (rnd() * 4.0).round(),
                        2 => [0.0, -0.0, 1.0, -1.0][((rnd() + 0.5) * 3.99) as usize],
                        _ => 7.0,
                    })
                    .collect();
                let mut sorted = v.clone();
                sorted.sort_by(f64::total_cmp);
                let want = [0.1, 0.5, 0.9].map(|p| quantile_sorted(&sorted, p).to_bits());
                let mut work = v.clone();
                let (a, b, c) = quantiles_10_50_90(&mut work);
                assert_eq!(
                    [a, b, c].map(f64::to_bits),
                    want,
                    "n {n} kind {kind}: {v:?}"
                );
                let mut work = v;
                let mid = quantile_index(n, 0.5);
                let m = *work.select_nth_unstable_by(mid, f64::total_cmp).1;
                assert_eq!(m.to_bits(), want[1]);
            }
        }
    }

    /// Channels and stations flagged on a mix: a station whose only vertical
    /// is dead, one whose dead vertical has a healthy vertical beside it,
    /// one without verticals whose horizontals are all dead, a channel
    /// listed twice (the longer record is judged), and records too empty
    /// or rateless to judge.
    fn mixed_traces() -> Vec<Trace> {
        let tr = |net: &str, sta: &str, loc: &str, cha: &str, rate: f64, data: Vec<f32>| {
            Trace::new(Nslc::new(net, sta, loc, cha), 0.0, rate, data)
        };
        let wave = |n: usize, a: f64| -> Vec<f32> {
            (0..n)
                .map(|i| ((i as f64 * 0.31).sin() * a + (i as f64 * 0.017).cos() * a * 0.3) as f32)
                .collect()
        };
        vec![
            tr("TW", "DEAD", "", "HHZ", 100.0, vec![5.0; 6000]),
            tr("TW", "DEAD", "", "HHN", 100.0, wave(6000, 900.0)),
            tr("TW", "MULTI", "10", "HNZ", 100.0, vec![12.0; 6000]),
            tr("TW", "MULTI", "00", "BHZ", 20.0, wave(1200, 1500.0)),
            tr("TW", "MULTI", "00", "BHN", 20.0, vec![1.0; 1200]),
            tr("TW", "HORIZ", "", "HHN", 100.0, vec![3.0; 6000]),
            tr("TW", "HORIZ", "", "HHE", 100.0, vec![4.0; 6000]),
            // Short and dead, then long and healthy: the long one counts.
            tr("TW", "TWICE", "", "HHZ", 100.0, vec![2.0; 3000]),
            tr("TW", "TWICE", "", "HHZ", 100.0, wave(6000, 700.0)),
            tr("TW", "EMPTY", "", "HHZ", 100.0, Vec::new()),
            tr("TW", "NORATE", "", "HHZ", f64::NAN, vec![1.0; 6000]),
            tr("TW", "OK", "", "HHZ", 100.0, wave(6000, 2000.0)),
        ]
    }

    #[test]
    fn channel_and_station_scans_of_a_mix() {
        let traces = mixed_traces();
        let n = |sta: &str, loc: &str, cha: &str| Nslc::new("TW", sta, loc, cha);
        let ch = scan_channel_qc(&traces);
        let want_ch: BTreeMap<Nslc, QcIssue> = [
            (n("DEAD", "", "HHZ"), QcIssue::DeadChannel),
            (n("MULTI", "10", "HNZ"), QcIssue::DeadChannel),
            (n("MULTI", "00", "BHN"), QcIssue::DeadChannel),
            (n("HORIZ", "", "HHN"), QcIssue::DeadChannel),
            (n("HORIZ", "", "HHE"), QcIssue::DeadChannel),
        ]
        .into_iter()
        .collect();
        assert_eq!(ch, want_ch);
        let st = scan_station_qc(&traces);
        let want_st: BTreeMap<StationId, QcIssue> = [
            (StationId::new("TW", "DEAD"), QcIssue::DeadChannel),
            (StationId::new("TW", "HORIZ"), QcIssue::DeadChannel),
        ]
        .into_iter()
        .collect();
        assert_eq!(st, want_st);
        // One pass for both.
        assert_eq!(
            scan_qc(&traces),
            QcScan {
                channels: want_ch,
                stations: want_st,
            }
        );
        assert_eq!(scan_qc(&[]), QcScan::default());
    }

    #[test]
    fn gdms_m5_fixture_healthy_channels_pass_qc() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gdms_m5.mseed");
        let traces = qn_mseed::read_traces(&std::fs::read(&path).unwrap()).unwrap();
        let flagged: Vec<String> = traces
            .iter()
            .filter_map(|tr| {
                let m = inspect_trace_qc(tr);
                m.issue.map(|issue| format!("{} ({issue:?})", tr.nslc))
            })
            .collect();
        assert!(flagged.is_empty(), "unexpected QC flags: {flagged:?}");
    }

    #[test]
    fn quiet_low_gain_accelerometer_passes_and_multi_instrument_station_stays_healthy() {
        // Quiet strong-motion HNZ (±2 counts integer) must pass QC.
        let quiet_hnz = Trace {
            nslc: Nslc::new("HK", "HKPS", "", "HNZ"),
            start: 0.0,
            rate: 100.0,
            data: (0..6000).map(|i| ((i % 5) as f32) - 2.0).collect(),
        };
        assert_eq!(check_trace_qc(&quiet_hnz), None);

        // Truly flat HNZ still fails per-channel QC, but healthy 00.BHZ on the
        // same station prevents station-level poisoning.
        let dead_hnz = Trace {
            nslc: Nslc::new("HK", "HKPS", "", "HNZ"),
            start: 0.0,
            rate: 100.0,
            data: vec![12.0; 6000],
        };
        let healthy_bhz = Trace {
            nslc: Nslc::new("HK", "HKPS", "00", "BHZ"),
            start: 0.0,
            rate: 20.0,
            data: (0..1200)
                .map(|i| ((i as f64 * 0.31).sin() * 1500.0) as f32)
                .collect(),
        };
        let traces = vec![dead_hnz, healthy_bhz];
        let ch_qc = scan_channel_qc(&traces);
        assert_eq!(
            ch_qc.get(&Nslc::new("HK", "HKPS", "", "HNZ")),
            Some(&QcIssue::DeadChannel)
        );
        assert!(!ch_qc.contains_key(&Nslc::new("HK", "HKPS", "00", "BHZ")));
        let sta_qc = scan_station_qc(&traces);
        assert!(sta_qc.is_empty());
    }
}
