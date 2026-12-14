//! Spectra and particle-motion rows.
//!
//! Both are polylines with their own axes. They are computed when the row's
//! samples change, or when the analysis window changes. A live viewport slides
//! on every tick, so a result is kept while its window start has moved by less
//! than a second and the span is unchanged.
//!
//! Axis labels are message keys: `axis.frequency_hz` (Frequency, Hz),
//! `axis.power_db` (Power, dB), `axis.east` (East), `axis.north` (North).

use qn_core::{Epoch, Nslc, TraceBuffer};
use qn_dsp::detrend::Detrend;
use qn_dsp::spectrum::{PsdAverage, PsdScaling, WelchConfig, welch};
use qn_dsp::window::Window;

use crate::frame::{AxisTick, XyMeta};
use crate::pyramid::{StitchedRun, stitched_runs};
use crate::spectro::nfft_for_rate;
use crate::time_axis::TimeView;

/// Newest span used for particle motion, seconds.
const PARTICLE_LIMIT_S: f64 = 300.0;
/// Most East/North points stored in one frame.
const PARTICLE_CAP: usize = 4_000;
const PSD_FLOOR: f64 = 1e-20;
const DB_PAD: f64 = 3.0;

/// Every channel a particle-motion row may read. Some stations, such as
/// `IU.TATO`, name their horizontals `1` and `2` instead of `N` and `E`.
pub(crate) fn candidates(nslc: &Nslc) -> [Nslc; 5] {
    ['Z', 'N', 'E', '1', '2'].map(|component| nslc.with_component(component))
}

/// `Z`, north and east for the station and band of `nslc`. `1` and `2` stand
/// in for `N` and `E` when `has` finds no `N` or `E` channel.
pub(crate) fn components(nslc: &Nslc, has: impl Fn(&Nslc) -> bool) -> [Nslc; 3] {
    let pick = |main: char, alternate: char| {
        let first = nslc.with_component(main);
        let other = nslc.with_component(alternate);
        if !has(&first) && has(&other) {
            other
        } else {
            first
        }
    };
    [nslc.with_component('Z'), pick('N', '1'), pick('E', '2')]
}

/// The view, or its newest [`PARTICLE_LIMIT_S`] when the view is longer.
pub(crate) fn particle_window(view: TimeView) -> TimeView {
    let span = view.t1 - view.t0;
    if span.is_finite() && span > PARTICLE_LIMIT_S {
        TimeView {
            t0: view.t1 - PARTICLE_LIMIT_S,
            t1: view.t1,
        }
    } else {
        view
    }
}

/// One computed polyline, ready to put on a row.
#[derive(Clone, Debug)]
pub(crate) struct XyPrepared {
    pub meta: XyMeta,
    pub points: Vec<f32>,
    pub recomputed: bool,
}

#[derive(Debug)]
pub(crate) struct XyCache {
    ready: bool,
    t0: f64,
    t1: f64,
    band: Option<crate::viewport::DisplayBand>,
    hold: Option<(f64, f64)>,
    meta: XyMeta,
    points: Vec<f32>,
}

impl XyCache {
    pub(crate) fn new() -> Self {
        Self {
            ready: false,
            t0: 0.0,
            t1: 0.0,
            band: None,
            hold: None,
            meta: spectra_meta(None, &[], 0.0, 1.0),
            points: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn spectra(
        &mut self,
        buf: Option<&TraceBuffer>,
        view: TimeView,
        samples_changed: bool,
    ) -> XyPrepared {
        self.spectra_filtered(buf, view, samples_changed, None)
    }

    pub(crate) fn spectra_filtered(
        &mut self,
        buf: Option<&TraceBuffer>,
        view: TimeView,
        samples_changed: bool,
        band: Option<crate::viewport::DisplayBand>,
    ) -> XyPrepared {
        if self.reuse(view.t0, view.t1, samples_changed, band) {
            return self.prepared(false);
        }
        let hold = if self.band == band { self.hold } else { None };
        let (meta, points, hold) = build_spectra(buf, view.t0, view.t1, hold, band);
        self.remember(view.t0, view.t1, band, meta, points, hold);
        self.prepared(true)
    }

    #[cfg(test)]
    pub(crate) fn particle(
        &mut self,
        names: &[Nslc; 3],
        bufs: &[Option<&TraceBuffer>; 3],
        view: TimeView,
        samples_changed: bool,
    ) -> XyPrepared {
        self.particle_filtered(names, bufs, view, samples_changed, None)
    }

    pub(crate) fn particle_filtered(
        &mut self,
        names: &[Nslc; 3],
        bufs: &[Option<&TraceBuffer>; 3],
        view: TimeView,
        samples_changed: bool,
        band: Option<crate::viewport::DisplayBand>,
    ) -> XyPrepared {
        let window = particle_window(view);
        if self.reuse(window.t0, window.t1, samples_changed, band) {
            return self.prepared(false);
        }
        let (meta, points) = build_particle(names, bufs, window.t0, window.t1, band);
        self.remember(window.t0, window.t1, band, meta, points, self.hold);
        self.prepared(true)
    }

    fn reuse(
        &self,
        t0: f64,
        t1: f64,
        samples_changed: bool,
        band: Option<crate::viewport::DisplayBand>,
    ) -> bool {
        if samples_changed || !self.ready || self.band != band {
            return false;
        }
        let same_span = ((t1 - t0) - (self.t1 - self.t0)).abs() <= 1e-4;
        let start_close = (t0 - self.t0).abs() < 1.0;
        same_span && start_close
    }

    fn remember(
        &mut self,
        t0: f64,
        t1: f64,
        band: Option<crate::viewport::DisplayBand>,
        meta: XyMeta,
        points: Vec<f32>,
        hold: Option<(f64, f64)>,
    ) {
        self.ready = true;
        self.t0 = t0;
        self.t1 = t1;
        self.band = band;
        self.hold = hold;
        self.meta = meta;
        self.points = points;
    }

    fn prepared(&self, recomputed: bool) -> XyPrepared {
        XyPrepared {
            meta: self.meta.clone(),
            points: self.points.clone(),
            recomputed,
        }
    }
}

fn build_spectra(
    buf: Option<&TraceBuffer>,
    t0: Epoch,
    t1: Epoch,
    hold: Option<(f64, f64)>,
    band: Option<crate::viewport::DisplayBand>,
) -> (XyMeta, Vec<f32>, Option<(f64, f64)>) {
    let Some(buf) = buf else {
        return blank_spectra(None, hold);
    };
    let Some((rate, samples)) = longest_run(buf, t0, t1, band) else {
        return blank_spectra(buf.rate(), hold);
    };
    let nfft = nfft_for_rate(rate);
    if samples.len() < nfft {
        return blank_spectra(Some(rate), hold);
    }
    let psd = welch(
        &samples,
        rate,
        &WelchConfig {
            nperseg: nfft,
            noverlap: Some(nfft / 2),
            nfft: Some(nfft),
            window: Window::Hann,
            detrend: Detrend::Constant,
            scaling: PsdScaling::Density,
            average: PsdAverage::Mean,
        },
    );
    let Ok(psd) = psd else {
        return blank_spectra(Some(rate), hold);
    };
    let nyquist = rate / 2.0;
    let mut points = Vec::new();
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for (k, &power) in psd.values.iter().enumerate().skip(1) {
        let freq = psd.freq(k);
        if freq > nyquist * (1.0 + 1e-6) {
            break;
        }
        let y = 10.0 * (power.max(0.0) + PSD_FLOOR).log10();
        if !y.is_finite() {
            continue;
        }
        lo = lo.min(y);
        hi = hi.max(y);
        points.push(freq.min(nyquist) as f32);
        points.push(y as f32);
    }
    if points.is_empty() || !lo.is_finite() || !hi.is_finite() {
        return blank_spectra(Some(rate), hold);
    }
    let (y_min, y_max) = hold_db(hold, lo - DB_PAD, hi + DB_PAD);
    let meta = spectra_meta(Some(rate), &points, y_min, y_max);
    (meta, points, Some((y_min, y_max)))
}

fn blank_spectra(
    rate: Option<f64>,
    hold: Option<(f64, f64)>,
) -> (XyMeta, Vec<f32>, Option<(f64, f64)>) {
    let (y_min, y_max) = hold.unwrap_or((0.0, 1.0));
    (spectra_meta(rate, &[], y_min, y_max), Vec::new(), hold)
}

/// The longest gap-free run in the window, display-filtered and cut to
/// `[t0, t1)`. Runs are stitched across clock tears (see
/// [`crate::pyramid::STITCH_TOLERANCE_SAMPLES`]).
fn longest_run(
    buf: &TraceBuffer,
    t0: Epoch,
    t1: Epoch,
    band: Option<crate::viewport::DisplayBand>,
) -> Option<(f64, Vec<f64>)> {
    let settle = band.map_or(0.0, |d| crate::viewport::filter_settle_s(d.band));
    let tail = band.map_or(0.0, crate::viewport::DisplayBand::tail_settle_s);
    let runs = stitched_runs(buf, t0 - settle, t1 + tail);
    let mut best: Option<(&StitchedRun<'_>, usize, usize)> = None;
    for run in &runs {
        if !(run.rate.is_finite() && run.rate > 0.0) {
            continue;
        }
        if run.values().any(|sample| !sample.is_finite()) {
            continue;
        }
        let (skip, end) = (first_index_at(run, t0), first_index_at(run, t1));
        if end.saturating_sub(skip) > best.map_or(0, |(_, a, b)| b - a) {
            best = Some((run, skip, end));
        }
    }
    let (run, skip, end) = best?;
    let mut samples: Vec<f64> = run.values().map(f64::from).collect();
    if let Some(display) = band {
        display.apply(&mut samples, run.rate);
    }
    if tail > 0.0 {
        samples.truncate(end);
    }
    samples.drain(0..skip.min(samples.len()));
    Some((run.rate, samples))
}

/// The first sample of `run` at or after `t`.
fn first_index_at(run: &StitchedRun<'_>, t: Epoch) -> usize {
    let (mut lo, mut hi) = (0, run.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if run.time_at(mid) < t {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

fn hold_db(prev: Option<(f64, f64)>, new_min: f64, new_max: f64) -> (f64, f64) {
    if !new_min.is_finite() || !new_max.is_finite() || new_max < new_min {
        return prev.unwrap_or((0.0, 1.0));
    }
    if let Some((lo, hi)) = prev
        && (new_min - lo).abs() <= DB_PAD
        && (new_max - hi).abs() <= DB_PAD
    {
        return (lo, hi);
    }
    (new_min, new_max)
}

struct Timed {
    t: f64,
    v: f64,
}

fn build_particle(
    names: &[Nslc; 3],
    bufs: &[Option<&TraceBuffer>; 3],
    t0: Epoch,
    t1: Epoch,
    band: Option<crate::viewport::DisplayBand>,
) -> (XyMeta, Vec<f32>) {
    let mut missing = Vec::new();
    let mut parts: [Option<(f64, Vec<Timed>)>; 3] = [None, None, None];
    for (i, name) in names.iter().enumerate() {
        match bufs[i].and_then(|buf| samples_in(buf, t0, t1, band)) {
            Some(part) => parts[i] = Some(part),
            None => missing.push(name.to_string()),
        }
    }
    let (Some(mut vertical), Some(mut north), Some(mut east)) =
        (parts[0].take(), parts[1].take(), parts[2].take())
    else {
        return (particle_meta(&[], missing), Vec::new());
    };
    if !(vertical.0.is_finite() && vertical.0 > 0.0) {
        missing.push(names[0].to_string());
        return (particle_meta(&[], missing), Vec::new());
    }
    demean(&mut vertical.1);
    demean(&mut north.1);
    demean(&mut east.1);
    let half = 0.5 / vertical.0;
    let tol = half + 1e-9;
    let mut raw = Vec::with_capacity(vertical.1.len());
    // Linear two-pointer alignment over sorted timestamps (O(N) vs O(N log N)).
    let mut ni = 0usize;
    let mut ei = 0usize;
    fn advance<'a>(arr: &'a [Timed], idx: &mut usize, t: f64) -> Option<&'a Timed> {
        if arr.is_empty() {
            return None;
        }
        while *idx + 1 < arr.len() && (arr[*idx + 1].t - t).abs() <= (arr[*idx].t - t).abs() {
            *idx += 1;
        }
        Some(&arr[*idx])
    }
    for sample in &vertical.1 {
        let Some(n) = advance(&north.1, &mut ni, sample.t) else {
            continue;
        };
        let Some(e) = advance(&east.1, &mut ei, sample.t) else {
            continue;
        };
        if (n.t - sample.t).abs() <= tol && (e.t - sample.t).abs() <= tol {
            raw.push((e.v as f32, n.v as f32));
        }
    }
    let kept = decimate(raw);
    let meta = particle_meta(&kept, Vec::new());
    (meta, flatten(&kept))
}

/// Samples in `[t0, t1)` with their own times, display-filtered over each
/// stitched run so a clock tear does not restart the filter.
fn samples_in(
    buf: &TraceBuffer,
    t0: Epoch,
    t1: Epoch,
    band: Option<crate::viewport::DisplayBand>,
) -> Option<(f64, Vec<Timed>)> {
    let settle = band.map_or(0.0, |d| crate::viewport::filter_settle_s(d.band));
    let tail = band.map_or(0.0, crate::viewport::DisplayBand::tail_settle_s);
    let runs = stitched_runs(buf, t0 - settle, t1 + tail);
    let rate = runs
        .iter()
        .map(|run| run.rate)
        .find(|rate| rate.is_finite() && *rate > 0.0)?;
    let mut out = Vec::new();
    for run in &runs {
        if !(run.rate.is_finite() && run.rate > 0.0) {
            continue;
        }
        let mut vals: Vec<f64> = run.values().map(f64::from).collect();
        if let Some(display) = band
            && let Ok(sos) = qn_dsp::butter::butter(display.order, display.band, run.rate)
        {
            display.apply_sos_finite(&sos, &mut vals);
        }
        let (a, b) = (first_index_at(run, t0), first_index_at(run, t1));
        out.reserve(b.saturating_sub(a));
        for (i, &v) in vals.iter().enumerate().take(b).skip(a) {
            if v.is_finite() {
                out.push(Timed {
                    t: run.time_at(i),
                    v,
                });
            }
        }
    }
    (!out.is_empty()).then_some((rate, out))
}

fn demean(samples: &mut [Timed]) {
    if samples.is_empty() {
        return;
    }
    let mean = samples.iter().map(|sample| sample.v).sum::<f64>() / samples.len() as f64;
    for sample in samples {
        sample.v -= mean;
    }
}

fn decimate(points: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let n = points.len();
    if n <= PARTICLE_CAP {
        return points;
    }
    (0..PARTICLE_CAP)
        .map(|i| {
            let idx = (i as u64 * n as u64 / PARTICLE_CAP as u64) as usize;
            points[idx]
        })
        .collect()
}

fn flatten(points: &[(f32, f32)]) -> Vec<f32> {
    let mut out = Vec::with_capacity(points.len() * 2);
    for (x, y) in points {
        out.push(*x);
        out.push(*y);
    }
    out
}

fn spectra_meta(rate: Option<f64>, points: &[f32], y_min: f64, y_max: f64) -> XyMeta {
    let (x_min, x_max) = if points.len() >= 2 {
        (f64::from(points[0]), f64::from(points[points.len() - 2]))
    } else if let Some(rate) = rate.filter(|rate| rate.is_finite() && *rate > 0.0) {
        let nfft = nfft_for_rate(rate) as f64;
        (rate / nfft, rate / 2.0)
    } else {
        (1.0, 10.0)
    };
    XyMeta {
        kind: "spectra".into(),
        x_min,
        x_max,
        y_min,
        y_max,
        x_log: true,
        x_ticks: log_ticks(x_min, x_max),
        y_ticks: db_ticks(y_min, y_max),
        x_label: "axis.frequency_hz".into(),
        y_label: "axis.power_db".into(),
        missing: Vec::new(),
    }
}

fn particle_meta(points: &[(f32, f32)], missing: Vec<String>) -> XyMeta {
    let peak = points
        .iter()
        .fold(0.0f32, |peak, (x, y)| peak.max(x.abs()).max(y.abs()));
    let h = if points.is_empty() {
        1.0
    } else {
        1.05 * f64::from(peak)
    };
    let ticks = side_ticks(h);
    XyMeta {
        kind: "particle".into(),
        x_min: -h,
        x_max: h,
        y_min: -h,
        y_max: h,
        x_log: false,
        x_ticks: ticks.clone(),
        y_ticks: ticks,
        x_label: "axis.east".into(),
        y_label: "axis.north".into(),
        missing,
    }
}

fn log_ticks(x_min: f64, x_max: f64) -> Vec<AxisTick> {
    if !(x_min.is_finite() && x_max.is_finite()) || x_min <= 0.0 || x_max < x_min {
        return Vec::new();
    }
    let exp0 = x_min.log10().floor() as i32 - 1;
    let exp1 = x_max.log10().ceil() as i32 + 1;
    let mut out = Vec::new();
    for exp in exp0..=exp1 {
        for &mant in &[1.0_f64, 2.0, 5.0] {
            let mut v = mant * 10.0_f64.powi(exp);
            if !v.is_finite() || v <= 0.0 {
                continue;
            }
            let scale = x_max.abs().max(x_min.abs()).max(1.0);
            if v < x_min || v > x_max {
                if (v - x_min).abs() <= 1e-6 * scale {
                    v = x_min;
                } else if (v - x_max).abs() <= 1e-6 * scale {
                    v = x_max;
                } else {
                    continue;
                }
            }
            if out
                .last()
                .is_none_or(|tick: &AxisTick| (tick.v - v).abs() > 1e-9)
            {
                out.push(AxisTick {
                    v,
                    label: tick_label(v),
                });
            }
        }
    }
    out
}

fn db_ticks(y_min: f64, y_max: f64) -> Vec<AxisTick> {
    if !(y_min.is_finite() && y_max.is_finite()) || y_max < y_min {
        return Vec::new();
    }
    let tens = step_ticks(y_min, y_max, 10.0);
    let twenties = step_ticks(y_min, y_max, 20.0);
    if (3..=6).contains(&tens.len()) {
        return tens;
    }
    if (3..=6).contains(&twenties.len()) {
        return twenties;
    }
    if twenties.len() > 6 {
        return thin(twenties, 6);
    }
    if tens.len() > 6 {
        return thin(tens, 6);
    }
    if tens.len() >= twenties.len() {
        tens
    } else {
        twenties
    }
}

fn step_ticks(lo: f64, hi: f64, step: f64) -> Vec<AxisTick> {
    if !(step.is_finite() && step > 0.0 && lo.is_finite() && hi.is_finite()) {
        return Vec::new();
    }
    let mut k = (lo / step).ceil();
    if !k.is_finite() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for _ in 0..64 {
        let v = k * step;
        if v > hi + 1e-6 {
            break;
        }
        if v >= lo - 1e-6 {
            let v = v.clamp(lo, hi);
            if out
                .last()
                .is_none_or(|tick: &AxisTick| (tick.v - v).abs() > 1e-6)
            {
                out.push(AxisTick {
                    v,
                    label: tick_label(v),
                });
            }
        }
        k += 1.0;
    }
    out
}

fn thin(ticks: Vec<AxisTick>, max: usize) -> Vec<AxisTick> {
    if ticks.len() <= max || max == 0 {
        return ticks;
    }
    if max == 1 {
        return vec![ticks[ticks.len() / 2].clone()];
    }
    (0..max)
        .map(|i| ticks[i * (ticks.len() - 1) / (max - 1)].clone())
        .collect()
}

fn side_ticks(h: f64) -> Vec<AxisTick> {
    (0..5)
        .map(|i| {
            let v = -h + i as f64 * (2.0 * h) / 4.0;
            AxisTick {
                v,
                label: tick_label(v),
            }
        })
        .collect()
}

fn tick_label(v: f64) -> String {
    let v = if v.abs() < 1e-9 { 0.0 } else { v };
    if (v - v.round()).abs() < 1e-6 && v.abs() < 1.0e12 {
        return format!("{}", v.round() as i64);
    }
    // Three significant digits keep the labels short at any amplitude.
    let decimals = (2 - v.abs().log10().floor() as i32).max(0) as usize;
    let mut text = format!("{v:.decimals$}");
    while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
        text.pop();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Trace;

    fn sine(rate: f64, f0: f64, seconds: f64, amp: f64, cha: &str) -> TraceBuffer {
        let n = (rate * seconds).round() as usize;
        let data: Vec<f32> = (0..n)
            .map(|i| (amp * (2.0 * std::f64::consts::PI * f0 * i as f64 / rate).sin()) as f32)
            .collect();
        let mut buf = TraceBuffer::new(None);
        buf.insert(Trace::new(
            Nslc::new("TW", "NACB", "", cha),
            0.0,
            rate,
            data,
        ));
        buf
    }

    fn peak_hz(points: &[f32]) -> f64 {
        let mut best_f = 0.0;
        let mut best_y = f64::NEG_INFINITY;
        for pair in points.chunks(2) {
            let y = f64::from(pair[1]);
            if y > best_y {
                best_y = y;
                best_f = f64::from(pair[0]);
            }
        }
        best_f
    }

    #[test]
    fn sine_peaks_within_one_bin_at_20_and_100_hz() {
        for (rate, f0) in [(20.0, 4.5), (100.0, 12.5)] {
            let buf = sine(rate, f0, 8.0, 1.0, "BHZ");
            let mut cache = XyCache::new();
            let got = cache.spectra(Some(&buf), TimeView::new(0.0, 8.0), true);
            let df = rate / nfft_for_rate(rate) as f64;
            let peak = peak_hz(&got.points);
            assert!(
                (peak - f0).abs() <= df + 1e-4,
                "rate {rate}: peak {peak} f0 {f0} df {df}"
            );
            assert_eq!(got.meta.kind, "spectra");
            assert_eq!(got.meta.x_label, "axis.frequency_hz");
            assert_eq!(got.meta.y_label, "axis.power_db");
            assert!(got.meta.missing.is_empty());
        }
    }

    #[test]
    fn frequency_axis_runs_from_the_first_bin_to_nyquist() {
        let rate = 20.0;
        let buf = sine(rate, 4.5, 8.0, 1.0, "BHZ");
        let mut cache = XyCache::new();
        let got = cache.spectra(Some(&buf), TimeView::new(0.0, 8.0), true);
        let df = rate / nfft_for_rate(rate) as f64;
        assert!((got.meta.x_min - df).abs() < 1e-5);
        assert!((got.meta.x_max - rate / 2.0).abs() < 1e-5);
        assert!((f64::from(got.points[0]) - got.meta.x_min).abs() < 1e-5);
        let last = got.points[got.points.len() - 2];
        assert!((f64::from(last) - got.meta.x_max).abs() < 1e-5);
        assert_eq!(got.points.len() / 2, nfft_for_rate(rate) / 2);
    }

    #[test]
    fn a_short_window_draws_no_points() {
        let buf = sine(20.0, 4.0, 0.4, 1.0, "BHZ");
        let mut cache = XyCache::new();
        let got = cache.spectra(Some(&buf), TimeView::new(0.0, 0.4), true);
        assert!(got.points.is_empty());
        assert!((got.meta.x_min - 20.0 / 128.0).abs() < 1e-6);
        assert!((got.meta.x_max - 10.0).abs() < 1e-6);
    }

    #[test]
    fn db_range_holds_within_three_db() {
        let view = TimeView::new(0.0, 8.0);
        let mut cache = XyCache::new();
        let first = cache.spectra(Some(&sine(20.0, 4.0, 8.0, 1.0, "BHZ")), view, true);
        let second = cache.spectra(Some(&sine(20.0, 4.0, 8.0, 1.2, "BHZ")), view, true);
        assert_eq!(second.meta.y_min, first.meta.y_min);
        assert_eq!(second.meta.y_max, first.meta.y_max);
        let third = cache.spectra(Some(&sine(20.0, 4.0, 8.0, 10.0, "BHZ")), view, true);
        assert!((third.meta.y_max - first.meta.y_max).abs() > 3.0);
    }

    #[test]
    fn spectra_ticks_stay_inside_the_range() {
        let buf = sine(20.0, 4.5, 8.0, 1.0, "BHZ");
        let mut cache = XyCache::new();
        let got = cache.spectra(Some(&buf), TimeView::new(0.0, 8.0), true);
        assert!(got.meta.x_log);
        assert!(!got.meta.x_ticks.is_empty());
        for tick in &got.meta.x_ticks {
            assert!(tick.v + 1e-6 >= got.meta.x_min && tick.v <= got.meta.x_max + 1e-6);
            let exp = tick.v.log10().floor();
            let mant = tick.v / 10.0_f64.powf(exp);
            assert!(
                [1.0, 2.0, 5.0, 10.0]
                    .iter()
                    .any(|step| (mant - step).abs() < 1e-4),
                "tick {} mantissa {mant}",
                tick.v
            );
        }
        assert!(
            (3..=6).contains(&got.meta.y_ticks.len()),
            "{:?}",
            got.meta.y_ticks
        );
        for tick in &got.meta.y_ticks {
            assert!(tick.v + 1e-4 >= got.meta.y_min && tick.v <= got.meta.y_max + 1e-4);
        }
    }

    #[test]
    fn particle_points_lie_on_the_component_line() {
        let rate = 20.0;
        let seconds = 2.0;
        let a = 2.0;
        let b = -3.0;
        let z = sine(rate, 1.0, seconds, 1.0, "BHZ");
        let east = sine(rate, 1.0, seconds, a, "BHE");
        let north = sine(rate, 1.0, seconds, b, "BHN");
        let names = components(&Nslc::new("TW", "NACB", "", "BHZ"), |_| true);
        let mut cache = XyCache::new();
        let got = cache.particle(
            &names,
            &[Some(&z), Some(&north), Some(&east)],
            TimeView::new(0.0, seconds),
            true,
        );
        assert!(got.points.len() > 20);
        assert_eq!(got.meta.kind, "particle");
        assert!(!got.meta.x_log);
        assert_eq!(got.meta.x_label, "axis.east");
        assert_eq!(got.meta.y_label, "axis.north");
        assert!(got.meta.missing.is_empty());
        let mut peak = 0.0f32;
        for pair in got.points.chunks(2) {
            let (x, y) = (f64::from(pair[0]), f64::from(pair[1]));
            peak = peak.max(pair[0].abs()).max(pair[1].abs());
            let scale = 1.0 + x.abs() + y.abs();
            assert!((y - (b / a) * x).abs() < 1e-3 * scale, "x={x} y={y}");
        }
        let h = 1.05 * f64::from(peak);
        assert!((got.meta.x_max - h).abs() < 1e-4);
        assert!((got.meta.x_min + got.meta.x_max).abs() < 1e-9);
        assert!((got.meta.y_min - got.meta.x_min).abs() < 1e-12);
        assert!((got.meta.y_max - got.meta.x_max).abs() < 1e-12);
        assert_eq!(got.meta.x_ticks.len(), 5);
        assert_eq!(got.meta.y_ticks.len(), 5);
        assert!((got.meta.x_ticks[0].v - got.meta.x_min).abs() < 1e-9);
        assert!((got.meta.x_ticks[4].v - got.meta.x_max).abs() < 1e-9);
    }

    #[test]
    fn component_channels_follow_the_band_and_location() {
        let vertical = components(&Nslc::new("TW", "NACB", "", "BHZ"), |_| true);
        assert_eq!(
            vertical,
            [
                Nslc::new("TW", "NACB", "", "BHZ"),
                Nslc::new("TW", "NACB", "", "BHN"),
                Nslc::new("TW", "NACB", "", "BHE"),
            ]
        );
        let north = components(&Nslc::new("IU", "TATO", "00", "BHN"), |_| true);
        assert_eq!(
            north,
            [
                Nslc::new("IU", "TATO", "00", "BHZ"),
                Nslc::new("IU", "TATO", "00", "BHN"),
                Nslc::new("IU", "TATO", "00", "BHE"),
            ]
        );
    }

    #[test]
    fn stations_without_n_and_e_use_one_and_two() {
        let z = Nslc::new("IU", "TATO", "00", "BHZ");
        let one = Nslc::new("IU", "TATO", "00", "BH1");
        let two = Nslc::new("IU", "TATO", "00", "BH2");
        let names = components(&z, |nslc| nslc == &z || nslc == &one || nslc == &two);
        assert_eq!(names, [z.clone(), one.clone(), two.clone()]);
        let with_both = components(&z, |_| true);
        assert_eq!(with_both[1], z.with_component('N'));
        assert_eq!(with_both[2], z.with_component('E'));
        let names = candidates(&z);
        assert!(names.contains(&one) && names.contains(&two));
    }

    #[test]
    fn a_missing_component_is_listed_and_draws_nothing() {
        let names = components(&Nslc::new("TW", "NACB", "", "BHZ"), |_| true);
        let z = sine(20.0, 1.0, 2.0, 1.0, "BHZ");
        let north = sine(20.0, 1.0, 2.0, 1.0, "BHN");
        let mut cache = XyCache::new();
        let got = cache.particle(
            &names,
            &[Some(&z), Some(&north), None],
            TimeView::new(0.0, 2.0),
            true,
        );
        assert!(got.points.is_empty());
        assert_eq!(got.meta.missing, vec![names[2].to_string()]);
    }

    #[test]
    fn particle_uses_the_newest_300_seconds_and_caps_at_4000() {
        let rate = 100.0;
        let n = 100_000;
        let mut east = Vec::with_capacity(n);
        let mut north = Vec::with_capacity(n);
        let vertical = vec![1.0f32; n];
        for i in 0..n {
            let t = i as f64 / rate;
            let v = if (t - 10.0).abs() < 0.005 {
                1.0e6
            } else if t >= 700.0 {
                ((t - 700.0) / 300.0) as f32
            } else {
                0.0
            };
            east.push(v);
            north.push(v);
        }
        let mut z = TraceBuffer::new(None);
        let mut nbuf = TraceBuffer::new(None);
        let mut ebuf = TraceBuffer::new(None);
        z.insert(Trace::new(
            Nslc::new("TW", "NACB", "", "BHZ"),
            0.0,
            rate,
            vertical,
        ));
        nbuf.insert(Trace::new(
            Nslc::new("TW", "NACB", "", "BHN"),
            0.0,
            rate,
            north,
        ));
        ebuf.insert(Trace::new(
            Nslc::new("TW", "NACB", "", "BHE"),
            0.0,
            rate,
            east,
        ));
        let names = components(&Nslc::new("TW", "NACB", "", "BHZ"), |_| true);
        let mut cache = XyCache::new();
        let got = cache.particle(
            &names,
            &[Some(&z), Some(&nbuf), Some(&ebuf)],
            TimeView::new(0.0, 1_000.0),
            true,
        );
        assert_eq!(got.points.len() / 2, PARTICLE_CAP);
        assert!(got.meta.x_max < 2.0, "axis {}", got.meta.x_max);
        let last = f64::from(*got.points.last().unwrap());
        assert!(last > 0.4, "last point {last}");
    }

    /// `seconds` of a 20 Hz sine, split at `split` s into two segments the
    /// second of which starts `tear` samples late.
    fn torn_sine(seconds: f64, split: f64, tear: f64) -> TraceBuffer {
        let rate = 20.0;
        let n = (rate * seconds) as usize;
        let cut = (rate * split) as usize;
        let data: Vec<f32> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * 1.5 * i as f64 / rate).sin() as f32)
            .collect();
        let nslc = Nslc::new("TW", "NACB", "", "BHZ");
        let mut buf = TraceBuffer::new(None);
        buf.insert(Trace::new(nslc.clone(), 0.0, rate, data[..cut].to_vec()));
        let late = (cut as f64 + tear) / rate;
        buf.insert(Trace::new(nslc, late, rate, data[cut..].to_vec()));
        buf
    }

    #[test]
    fn spectra_and_particle_samples_run_through_a_clock_tear() {
        let torn = torn_sine(60.0, 30.0, 0.55);
        let whole = torn_sine(60.0, 30.0, 0.0);
        assert_eq!(torn.segments().len(), 2);
        let band = crate::viewport::DisplayBand {
            band: qn_dsp::butter::Band::Highpass(0.5),
            order: 4,
            zero_phase: false,
        };
        let (_, a) = longest_run(&torn, 0.0, 60.0, Some(band)).unwrap();
        let (_, b) = longest_run(&whole, 0.0, 60.0, Some(band)).unwrap();
        assert_eq!(a.len(), 1_200, "one run across the tear");
        assert_eq!(a, b);
        let (_, a) = samples_in(&torn, 0.0, 60.0, Some(band)).unwrap();
        let (_, b) = samples_in(&whole, 0.0, 60.0, Some(band)).unwrap();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.v, y.v, "the filter does not restart at the tear");
        }
        // Each sample keeps its own segment's time.
        assert!((a[600].t - (30.0 + 0.55 / 20.0)).abs() < 1e-9);
        assert!((b[600].t - 30.0).abs() < 1e-9);
    }

    #[test]
    fn alignment_drops_samples_without_a_neighbour() {
        let rate = 20.0;
        let z = sine(rate, 1.0, 2.0, 1.0, "BHZ");
        let north = sine(rate, 1.0, 2.0, 1.0, "BHN");
        let mut east = TraceBuffer::new(None);
        let nslc = Nslc::new("TW", "NACB", "", "BHE");
        east.insert(Trace::new(nslc.clone(), 0.0, rate, vec![1.0; 10]));
        east.insert(Trace::new(nslc, 12.0 / rate, rate, vec![1.0; 28]));
        let names = components(&Nslc::new("TW", "NACB", "", "BHZ"), |_| true);
        let mut cache = XyCache::new();
        let got = cache.particle(
            &names,
            &[Some(&z), Some(&north), Some(&east)],
            TimeView::new(0.0, 2.0),
            true,
        );
        assert_eq!(got.points.len() / 2, 38);
        assert!(got.meta.missing.is_empty());
    }
}
