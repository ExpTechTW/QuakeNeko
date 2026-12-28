//! Spectra and particle-motion rows.
//!
//! Both are polylines with their own axes. They are computed when the row's
//! samples change, or when the analysis window changes. A live viewport slides
//! on every tick, so a result is kept while its window start has moved by less
//! than a second and the span is unchanged.
//!
//! A spectrum is a Welch estimate (Hann windows of [`nfft_for_rate`] samples,
//! half overlapping, averaged) of the longest gap-free run in the window, in
//! counts²/Hz. When the response store holds an epoch of the channel in force
//! at the window that turns counts into ground motion, each bin is divided by
//! the response's power in acceleration: the spectrum is then in
//! (m/s²)²/Hz and carries Peterson's NLNM and NHNM ([`crate::noise_model`]).
//! Particle motion plots east against north, in counts.
//!
//! Axis labels are message keys that name the unit: `axis.frequency_hz`,
//! `axis.psd_counts`, `axis.psd_acceleration`, `axis.east_counts`,
//! `axis.north_counts`, and `axis.h2_counts` / `axis.h1_counts` for stations
//! whose horizontals are `2` and `1`.

use qn_core::{Epoch, Nslc, TraceBuffer};
use qn_dsp::RespEpoch;
use qn_dsp::butter::Band;
use qn_dsp::detrend::Detrend;
use qn_dsp::response::GroundMotion;
use qn_dsp::spectrum::{PsdAverage, PsdScaling, WelchConfig, welch};
use qn_dsp::window::Window;

use crate::frame::{WelchMeta, XyCurve, XyEvent, XyMeta};
use crate::memory::list_bytes;
use crate::noise_model::NoiseModel;
use crate::pyramid::{StitchedRun, stitched_runs};
use crate::responses::ResponseLookup;
use crate::spectro::nfft_for_rate;
use crate::time_axis::TimeView;
use crate::viewport::{DisplayBand, WaveFilter};

/// Newest span used for particle motion, seconds.
const PARTICLE_LIMIT_S: f64 = 300.0;
/// Most East/North points stored in one frame.
const PARTICLE_CAP: usize = 4_000;
const PSD_FLOOR: f64 = 1e-20;
const DB_PAD: f64 = 3.0;
/// Welch segments overlap by half.
const OVERLAP: f64 = 0.5;

const AXIS_FREQUENCY: &str = "axis.frequency_hz";
const AXIS_EAST: &str = "axis.east_counts";
const AXIS_NORTH: &str = "axis.north_counts";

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

impl XyMeta {
    /// This row with `event`, the current event seen from its station, when
    /// it is a particle-motion row on north and east horizontals; a row on
    /// `1` and `2`, whose orientation is unknown, and a spectrum get none.
    pub(crate) fn with_event(mut self, event: Option<XyEvent>) -> Self {
        let oriented = self.kind == "particle" && self.x_label == AXIS_EAST;
        self.event = event.filter(|_| oriented);
        self
    }
}

/// What a spectrum is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Units {
    /// counts²/Hz.
    Counts,
    /// (m/s²)²/Hz, the response removed.
    Acceleration,
}

impl Units {
    fn name(self) -> &'static str {
        match self {
            Self::Counts => "counts",
            Self::Acceleration => "acceleration",
        }
    }

    fn psd_label(self) -> &'static str {
        match self {
            Self::Counts => "axis.psd_counts",
            Self::Acceleration => "axis.psd_acceleration",
        }
    }
}

/// A spectrum's dB range, kept while new ones stay within [`DB_PAD`] of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hold {
    lo: f64,
    hi: f64,
    units: Units,
}

/// A response's power in acceleration at a spectrum's bins, kept while the
/// epoch, the rate and the transform length stay the same.
#[derive(Clone, Debug)]
struct ResponsePower {
    epoch: RespEpoch,
    rate_bits: u64,
    nfft: usize,
    power: Vec<f64>,
}

/// What the response store says about a spectrum's channel.
#[derive(Debug, PartialEq)]
enum Response {
    /// `|H(f)|²` in counts² per (m/s²)², one per bin.
    Removed(Vec<f64>),
    Missing,
    OutOfRange,
    Unsupported,
}

impl Response {
    fn status(&self) -> &'static str {
        match self {
            Self::Removed(_) => "removed",
            Self::Missing => "missing",
            Self::OutOfRange => "out_of_range",
            Self::Unsupported => "unsupported",
        }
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
    band: Option<DisplayBand>,
    hold: Option<Hold>,
    response: Option<ResponsePower>,
    meta: XyMeta,
    points: Vec<f32>,
}

impl XyCache {
    /// The bytes its points and response take.
    pub(crate) fn bytes(&self) -> usize {
        let response = self.response.as_ref().map_or(0, |r| list_bytes(&r.power));
        list_bytes(&self.points) + response
    }

    pub(crate) fn new() -> Self {
        Self {
            ready: false,
            t0: 0.0,
            t1: 0.0,
            band: None,
            hold: None,
            response: None,
            meta: spectra_meta(None, &[], (0.0, 1.0), Units::Counts),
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
        band: Option<DisplayBand>,
    ) -> XyPrepared {
        if self.reuse(view.t0, view.t1, samples_changed, band) {
            return self.prepared(false);
        }
        let hold = if self.band == band { self.hold } else { None };
        let (meta, points, hold) =
            build_spectra(buf, view.t0, view.t1, hold, band, &mut self.response);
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
        band: Option<DisplayBand>,
    ) -> XyPrepared {
        let window = particle_window(view);
        if self.reuse(window.t0, window.t1, samples_changed, band) {
            return self.prepared(false);
        }
        let (meta, points) = build_particle(names, bufs, window.t0, window.t1, band);
        self.remember(window.t0, window.t1, band, meta, points, self.hold);
        self.prepared(true)
    }

    fn reuse(&self, t0: f64, t1: f64, samples_changed: bool, band: Option<DisplayBand>) -> bool {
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
        band: Option<DisplayBand>,
        meta: XyMeta,
        points: Vec<f32>,
        hold: Option<Hold>,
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

/// The samples a spectrum reads: their rate, values and the times of the
/// first and last.
struct Run {
    rate: f64,
    samples: Vec<f64>,
    first: Epoch,
    last: Epoch,
}

fn build_spectra(
    buf: Option<&TraceBuffer>,
    t0: Epoch,
    t1: Epoch,
    hold: Option<Hold>,
    band: Option<DisplayBand>,
    response: &mut Option<ResponsePower>,
) -> (XyMeta, Vec<f32>, Option<Hold>) {
    let Some(buf) = buf else {
        return blank_spectra(None, hold, band);
    };
    let Some(run) = longest_run(buf, t0, t1, band) else {
        return blank_spectra(buf.rate(), hold, band);
    };
    let rate = run.rate;
    let nfft = nfft_for_rate(rate);
    if run.samples.len() < nfft {
        return blank_spectra(Some(rate), hold, band);
    }
    let noverlap = nfft / 2;
    let psd = welch(
        &run.samples,
        rate,
        &WelchConfig {
            nperseg: nfft,
            noverlap: Some(noverlap),
            nfft: Some(nfft),
            window: Window::Hann,
            detrend: Detrend::Constant,
            scaling: PsdScaling::Density,
            average: PsdAverage::Mean,
        },
    );
    let Ok(psd) = psd else {
        return blank_spectra(Some(rate), hold, band);
    };
    let nyquist = rate / 2.0;
    let bins: Vec<(f64, f64)> = psd
        .values
        .iter()
        .enumerate()
        .skip(1)
        .map(|(k, &power)| (psd.freq(k), power))
        .take_while(|(freq, _)| *freq <= nyquist * (1.0 + 1e-6))
        .map(|(freq, power)| (freq.min(nyquist), power))
        .collect();
    let freqs: Vec<f64> = bins.iter().map(|(freq, _)| *freq).collect();
    let nslc = buf.segments().first().map(|segment| &segment.nslc);
    let lookup = match nslc {
        Some(nslc) => response_power(
            response,
            nslc,
            0.5 * (run.first + run.last),
            rate,
            nfft,
            &freqs,
        ),
        None => Response::Missing,
    };
    let units = match lookup {
        Response::Removed(_) => Units::Acceleration,
        _ => Units::Counts,
    };
    let mut points = Vec::with_capacity(bins.len() * 2);
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut peak: Option<[f64; 2]> = None;
    for (k, &(freq, power)) in bins.iter().enumerate() {
        let mut y = 10.0 * (power.max(0.0) + PSD_FLOOR).log10();
        if let Response::Removed(gain) = &lookup {
            let g = gain.get(k).copied().unwrap_or(f64::NAN);
            if !(g.is_finite() && g > 0.0) {
                continue;
            }
            y -= 10.0 * g.log10();
        }
        if !y.is_finite() {
            continue;
        }
        lo = lo.min(y);
        hi = hi.max(y);
        if peak.is_none_or(|[_, top]| y > top) {
            peak = Some([freq, y]);
        }
        points.push(freq as f32);
        points.push(y as f32);
    }
    if points.is_empty() || !lo.is_finite() || !hi.is_finite() {
        return blank_spectra(Some(rate), hold, band);
    }
    let x_min = f64::from(points[0]);
    let x_max = f64::from(points[points.len() - 2]);
    let references = if units == Units::Acceleration {
        noise_curves(x_min, x_max)
    } else {
        Vec::new()
    };
    for curve in &references {
        for [_, y] in &curve.points {
            lo = lo.min(*y);
            hi = hi.max(*y);
        }
    }
    let held = hold.filter(|held| held.units == units);
    let (y_min, y_max) = hold_db(held, lo - DB_PAD, hi + DB_PAD);
    let segments = (run.samples.len() - noverlap) / (nfft - noverlap);
    let meta = XyMeta {
        t0: Some(run.first),
        t1: Some(run.last),
        channels: nslc.map(ToString::to_string).into_iter().collect(),
        filter: band.and_then(display_filter),
        welch: Some(WelchMeta {
            segment_s: nfft as f64 / rate,
            overlap: OVERLAP,
            segments,
        }),
        response: Some(lookup.status().into()),
        peak,
        references,
        ..spectra_meta(Some(rate), &points, (y_min, y_max), units)
    };
    let hold = Some(Hold {
        lo: y_min,
        hi: y_max,
        units,
    });
    (meta, points, hold)
}

fn blank_spectra(
    rate: Option<f64>,
    hold: Option<Hold>,
    band: Option<DisplayBand>,
) -> (XyMeta, Vec<f32>, Option<Hold>) {
    let units = hold.map_or(Units::Counts, |held| held.units);
    let range = hold.map_or((0.0, 1.0), |held| (held.lo, held.hi));
    let meta = XyMeta {
        filter: band.and_then(display_filter),
        ..spectra_meta(rate, &[], range, units)
    };
    (meta, Vec::new(), hold)
}

/// Peterson's NLNM and NHNM over `[x_min, x_max]` Hz.
fn noise_curves(x_min: f64, x_max: f64) -> Vec<XyCurve> {
    [NoiseModel::Low, NoiseModel::High]
        .into_iter()
        .map(|model| XyCurve {
            name: model.name().into(),
            points: model.curve(x_min, x_max),
        })
        .filter(|curve| curve.points.len() >= 2)
        .collect()
}

/// The response of `nslc` at `at` as power in acceleration at `freqs`, from
/// the response store (temporary epochs first). An evaluation is reused
/// while the epoch, rate and transform length stay the same.
fn response_power(
    cache: &mut Option<ResponsePower>,
    nslc: &Nslc,
    at: Epoch,
    rate: f64,
    nfft: usize,
    freqs: &[f64],
) -> Response {
    let epoch = match crate::responses::lookup_response(nslc, at) {
        ResponseLookup::Matched(epoch) => epoch,
        ResponseLookup::OutOfRange(_) => return Response::OutOfRange,
        ResponseLookup::NotFound => return Response::Missing,
    };
    if let Some(hit) = cache.as_ref().filter(|hit| {
        hit.epoch == epoch
            && hit.rate_bits == rate.to_bits()
            && hit.nfft == nfft
            && hit.power.len() == freqs.len()
    }) {
        return Response::Removed(hit.power.clone());
    }
    match acceleration_power(&epoch, freqs) {
        Some(power) => {
            *cache = Some(ResponsePower {
                epoch,
                rate_bits: rate.to_bits(),
                nfft,
                power: power.clone(),
            });
            Response::Removed(power)
        }
        None => Response::Unsupported,
    }
}

/// `|H(f)|²` of `epoch` at `freqs`, in counts² per (m/s²)². `None` when the
/// epoch does not turn counts into ground motion, or has no finite gain.
fn acceleration_power(epoch: &RespEpoch, freqs: &[f64]) -> Option<Vec<f64>> {
    let gain = qn_dsp::eval_response(epoch, freqs, GroundMotion::Acceleration).ok()?;
    let power: Vec<f64> = gain.iter().map(|h| h.norm_sqr()).collect();
    power
        .iter()
        .any(|p| p.is_finite() && *p > 0.0)
        .then_some(power)
}

/// The display filter as the page names it; `None` for a band stop, which
/// the page has no name for and the display never asks for.
fn display_filter(band: DisplayBand) -> Option<WaveFilter> {
    let DisplayBand {
        band,
        order,
        zero_phase,
    } = band;
    match band {
        Band::Highpass(low_hz) => Some(WaveFilter::Highpass {
            low_hz,
            order,
            zero_phase,
        }),
        Band::Lowpass(high_hz) => Some(WaveFilter::Lowpass {
            high_hz,
            order,
            zero_phase,
        }),
        Band::Bandpass(low_hz, high_hz) => Some(WaveFilter::Bandpass {
            low_hz,
            high_hz,
            order,
            zero_phase,
        }),
        Band::Bandstop(..) => None,
    }
}

/// The longest gap-free run in the window, display-filtered and cut to
/// `[t0, t1)`. Runs are stitched across clock tears (see
/// [`qn_core::STITCH_TOLERANCE_SAMPLES`]).
fn longest_run(buf: &TraceBuffer, t0: Epoch, t1: Epoch, band: Option<DisplayBand>) -> Option<Run> {
    let settle = band.map_or(0.0, |d| crate::viewport::filter_settle_s(d.band));
    let tail = band.map_or(0.0, DisplayBand::tail_settle_s);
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
    if samples.is_empty() {
        return None;
    }
    Some(Run {
        rate: run.rate,
        first: run.time_at(skip),
        last: run.time_at(skip + samples.len() - 1),
        samples,
    })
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

fn hold_db(prev: Option<Hold>, new_min: f64, new_max: f64) -> (f64, f64) {
    let prev = prev.map(|held| (held.lo, held.hi));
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
    band: Option<DisplayBand>,
) -> (XyMeta, Vec<f32>) {
    let mut missing = Vec::new();
    let mut parts: [Option<(f64, Vec<Timed>)>; 3] = [None, None, None];
    for (i, name) in names.iter().enumerate() {
        match bufs[i].and_then(|buf| samples_in(buf, t0, t1, band)) {
            Some(part) => parts[i] = Some(part),
            None => missing.push(name.to_string()),
        }
    }
    let blank = |missing: Vec<String>| {
        let meta = XyMeta {
            filter: band.and_then(display_filter),
            ..particle_meta(names, &[], missing)
        };
        (meta, Vec::new())
    };
    let (Some(mut vertical), Some(mut north), Some(mut east)) =
        (parts[0].take(), parts[1].take(), parts[2].take())
    else {
        return blank(missing);
    };
    if !(vertical.0.is_finite() && vertical.0 > 0.0) {
        missing.push(names[0].to_string());
        return blank(missing);
    }
    demean(&mut vertical.1);
    demean(&mut north.1);
    demean(&mut east.1);
    let half = 0.5 / vertical.0;
    let tol = half + 1e-9;
    let mut raw = Vec::with_capacity(vertical.1.len());
    let mut times: Option<(f64, f64)> = None;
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
            times = Some(times.map_or((sample.t, sample.t), |(first, _)| (first, sample.t)));
        }
    }
    let kept = decimate(raw);
    let meta = XyMeta {
        t0: times.map(|(first, _)| first),
        t1: times.map(|(_, last)| last),
        filter: band.and_then(display_filter),
        ..particle_meta(names, &kept, Vec::new())
    };
    (meta, flatten(&kept))
}

/// Samples in `[t0, t1)` with their own times, display-filtered over each
/// stitched run so a clock tear does not restart the filter.
fn samples_in(
    buf: &TraceBuffer,
    t0: Epoch,
    t1: Epoch,
    band: Option<DisplayBand>,
) -> Option<(f64, Vec<Timed>)> {
    let settle = band.map_or(0.0, |d| crate::viewport::filter_settle_s(d.band));
    let tail = band.map_or(0.0, DisplayBand::tail_settle_s);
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

/// At most [`PARTICLE_CAP`] evenly spaced points, the first and the last
/// always among them, so the chart's start and end marks are the window's.
fn decimate(points: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    let n = points.len();
    if n <= PARTICLE_CAP {
        return points;
    }
    (0..PARTICLE_CAP)
        .map(|i| {
            let idx = (i as u64 * (n as u64 - 1) / (PARTICLE_CAP as u64 - 1)) as usize;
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

fn spectra_meta(rate: Option<f64>, points: &[f32], y: (f64, f64), units: Units) -> XyMeta {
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
        y_min: y.0,
        y_max: y.1,
        x_log: true,
        x_label: AXIS_FREQUENCY.into(),
        y_label: units.psd_label().into(),
        units: units.name().into(),
        ..XyMeta::default()
    }
}

/// Square axes around the origin, the largest East or North deflection plus
/// 5 %. The labels say north and east only when the channels are `N` and
/// `E`; `1` and `2` keep their own names.
fn particle_meta(names: &[Nslc; 3], points: &[(f32, f32)], missing: Vec<String>) -> XyMeta {
    let peak = points
        .iter()
        .fold(0.0f32, |peak, (x, y)| peak.max(x.abs()).max(y.abs()));
    let h = if points.is_empty() || peak <= 0.0 {
        1.0
    } else {
        1.05 * f64::from(peak)
    };
    let oriented = names[1].component() == 'N' && names[2].component() == 'E';
    let (x_label, y_label) = if oriented {
        (AXIS_EAST, AXIS_NORTH)
    } else {
        ("axis.h2_counts", "axis.h1_counts")
    };
    XyMeta {
        kind: "particle".into(),
        x_min: -h,
        x_max: h,
        y_min: -h,
        y_max: h,
        x_log: false,
        x_label: x_label.into(),
        y_label: y_label.into(),
        units: Units::Counts.name().into(),
        missing,
        channels: vec![names[1].to_string(), names[2].to_string()],
        ..XyMeta::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Trace;

    fn sine_at(nslc: Nslc, start: f64, rate: f64, f0: f64, seconds: f64, amp: f64) -> TraceBuffer {
        let n = (rate * seconds).round() as usize;
        let data: Vec<f32> = (0..n)
            .map(|i| (amp * (2.0 * std::f64::consts::PI * f0 * i as f64 / rate).sin()) as f32)
            .collect();
        let mut buf = TraceBuffer::new(None);
        buf.insert(Trace::new(nslc, start, rate, data));
        buf
    }

    fn sine(rate: f64, f0: f64, seconds: f64, amp: f64, cha: &str) -> TraceBuffer {
        sine_at(
            Nslc::new("TW", "NACB", "", cha),
            0.0,
            rate,
            f0,
            seconds,
            amp,
        )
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
            assert_eq!(got.meta.y_label, "axis.psd_counts");
            assert_eq!(got.meta.units, "counts");
            assert_eq!(got.meta.response.as_deref(), Some("missing"));
            assert!(got.meta.references.is_empty(), "no noise models in counts");
            assert!(got.meta.missing.is_empty());
            let [hz, db] = got.meta.peak.unwrap();
            assert!((hz - peak).abs() < 1e-4);
            assert!(db <= got.meta.y_max && db >= got.meta.y_min);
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

    /// The metadata says what the spectrum read: the samples' first and last
    /// times, the channel, and the Welch segments (128 samples at 20 Hz,
    /// half overlapping: `(1200 − 64) / 64` = 17 of them in 60 s).
    #[test]
    fn spectra_name_their_window_channel_and_welch_segments() {
        let buf = sine(20.0, 3.0, 60.0, 1.0, "BHZ");
        let mut cache = XyCache::new();
        let got = cache.spectra(Some(&buf), TimeView::new(0.0, 60.0), true);
        assert_eq!(got.meta.t0, Some(0.0));
        assert!((got.meta.t1.unwrap() - 59.95).abs() < 1e-9);
        assert_eq!(got.meta.channels, vec!["TW.NACB..BHZ".to_string()]);
        assert_eq!(
            got.meta.welch,
            Some(WelchMeta {
                segment_s: 6.4,
                overlap: 0.5,
                segments: 17,
            })
        );
        assert_eq!(got.meta.filter, None);
        let band = DisplayBand {
            band: Band::Bandpass(1.0, 8.0),
            order: 4,
            zero_phase: false,
        };
        let filtered =
            cache.spectra_filtered(Some(&buf), TimeView::new(0.0, 60.0), true, Some(band));
        assert_eq!(
            filtered.meta.filter,
            Some(WaveFilter::Bandpass {
                low_hz: 1.0,
                high_hz: 8.0,
                order: 4,
                zero_phase: false,
            })
        );
    }

    #[test]
    fn a_short_window_draws_no_points() {
        let buf = sine(20.0, 4.0, 0.4, 1.0, "BHZ");
        let mut cache = XyCache::new();
        let got = cache.spectra(Some(&buf), TimeView::new(0.0, 0.4), true);
        assert!(got.points.is_empty());
        assert!((got.meta.x_min - 20.0 / 128.0).abs() < 1e-6);
        assert!((got.meta.x_max - 10.0).abs() < 1e-6);
        assert_eq!(got.meta.peak, None);
        assert_eq!(got.meta.welch, None);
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

    /// One `QZ.TEMP..HNZ` accelerometer epoch from 2020 on: a flat gain of
    /// `counts_per_ms2` counts per m/s².
    fn accelerometer(counts_per_ms2: f64) -> Vec<RespEpoch> {
        let xml = format!(
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="QZ"><Station code="TEMP">
    <Channel code="HNZ" locationCode="" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>{counts_per_ms2}</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S**2</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
        );
        crate::responses::parse_stationxml_responses(&xml, "temp.xml").unwrap()
    }

    /// With the channel's response in the store, the spectrum comes off the
    /// instrument: a flat 1000 counts per m/s² lowers every bin by 60 dB,
    /// the label names (m/s²)²/Hz, and Peterson's curves come along, inside
    /// the dB range. Without it, the same samples stay in counts.
    #[test]
    fn a_stored_response_puts_the_spectrum_in_acceleration_with_noise_models() {
        use crate::responses::{
            INSTALL_TEST_LOCK, ResponseOrigin, ResponseStore, install_responses,
        };
        let _guard = INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let nslc = Nslc::new("QZ", "TEMP", "", "HNZ");
        let start = 1_700_000_000.0;
        let buf = sine_at(nslc, start, 100.0, 5.0, 60.0, 1.0);
        let view = TimeView::new(start, start + 60.0);

        install_responses(ResponseStore::open_in_memory().unwrap());
        let counts = XyCache::new().spectra(Some(&buf), view, true);
        assert_eq!(counts.meta.units, "counts");
        assert_eq!(counts.meta.response.as_deref(), Some("missing"));

        let store = ResponseStore::open_in_memory().unwrap();
        install_responses(store.clone());
        store
            .insert_epochs(accelerometer(1000.0), ResponseOrigin::User)
            .unwrap();
        let mut cache = XyCache::new();
        let got = cache.spectra(Some(&buf), view, true);
        assert_eq!(got.meta.units, "acceleration");
        assert_eq!(got.meta.y_label, "axis.psd_acceleration");
        assert_eq!(got.meta.response.as_deref(), Some("removed"));
        assert_eq!(got.points.len(), counts.points.len());
        for (a, c) in got.points.chunks(2).zip(counts.points.chunks(2)) {
            assert_eq!(a[0], c[0]);
            assert!((f64::from(c[1] - a[1]) - 60.0).abs() < 1e-3, "{a:?} {c:?}");
        }
        let names: Vec<&str> = got
            .meta
            .references
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["NLNM", "NHNM"]);
        for curve in &got.meta.references {
            let first = curve.points.first().unwrap();
            let last = curve.points.last().unwrap();
            assert!((first[0] - got.meta.x_min).abs() < 1e-6);
            assert!((last[0] - 10.0).abs() < 1e-9, "the models stop at 0.1 s");
            for [x, y] in &curve.points {
                assert!(*x >= got.meta.x_min - 1e-9 && *x <= got.meta.x_max);
                assert!(*y >= got.meta.y_min && *y <= got.meta.y_max);
            }
        }
        // The evaluation is kept: a second draw reads the same power.
        let again = cache.spectra(Some(&buf), view, true);
        assert_eq!(again.points, got.points);

        // Before the epoch begins, the response is out of range.
        let early = sine_at(
            Nslc::new("QZ", "TEMP", "", "HNZ"),
            1.0e9,
            100.0,
            5.0,
            60.0,
            1.0,
        );
        let out = XyCache::new().spectra(Some(&early), TimeView::new(1.0e9, 1.0e9 + 60.0), true);
        assert_eq!(out.meta.units, "counts");
        assert_eq!(out.meta.response.as_deref(), Some("out_of_range"));
        install_responses(ResponseStore::open_in_memory().unwrap());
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
        assert_eq!(got.meta.x_label, "axis.east_counts");
        assert_eq!(got.meta.y_label, "axis.north_counts");
        assert_eq!(got.meta.units, "counts");
        assert_eq!(
            got.meta.channels,
            vec!["TW.NACB..BHN".to_string(), "TW.NACB..BHE".to_string()]
        );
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
        // The first and last aligned samples bound the drawn window.
        assert_eq!(got.meta.t0, Some(0.0));
        assert!((got.meta.t1.unwrap() - 1.95).abs() < 1e-9);
    }

    /// The bearing to the event goes on a particle-motion row on `N` and `E`
    /// only: `1` and `2` have no known orientation, a spectrum no direction.
    #[test]
    fn only_north_and_east_particle_rows_take_the_event_bearing() {
        let event = Some(XyEvent {
            back_azimuth_deg: 123.0,
            distance_km: 45.6,
        });
        let z = Nslc::new("IU", "TATO", "00", "BHZ");
        let oriented = components(&z, |_| true);
        let meta = particle_meta(&oriented, &[(1.0, 1.0)], Vec::new());
        assert_eq!(meta.clone().with_event(event).event, event);
        assert_eq!(meta.with_event(None).event, None);

        let one = z.with_component('1');
        let two = z.with_component('2');
        let numbered = components(&z, |nslc| nslc == &z || nslc == &one || nslc == &two);
        let meta = particle_meta(&numbered, &[(1.0, 1.0)], Vec::new());
        assert_eq!(meta.x_label, "axis.h2_counts");
        assert_eq!(meta.y_label, "axis.h1_counts");
        assert_eq!(meta.with_event(event).event, None);

        let spectrum = spectra_meta(Some(20.0), &[], (0.0, 1.0), Units::Counts);
        assert_eq!(spectrum.with_event(event).event, None);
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
        assert_eq!(got.meta.t0, None);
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
        // The newest sample is the last point, so the end mark is the window's end.
        // East is (t − 700) / 300 less its mean over the window, 29999/60000.
        let last = f64::from(*got.points.last().unwrap());
        let newest = 29_999.0 / 30_000.0 - 29_999.0 / 60_000.0;
        assert!((last - newest).abs() < 1e-5, "last point {last}");
        assert!((got.meta.t0.unwrap() - 700.0).abs() < 1e-9);
        assert!((got.meta.t1.unwrap() - 999.99).abs() < 1e-6);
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
        let a = longest_run(&torn, 0.0, 60.0, Some(band)).unwrap();
        let b = longest_run(&whole, 0.0, 60.0, Some(band)).unwrap();
        assert_eq!(a.samples.len(), 1_200, "one run across the tear");
        assert_eq!(a.samples, b.samples);
        assert_eq!(a.first, 0.0);
        assert!((a.last - (59.95 + 0.55 / 20.0)).abs() < 1e-9, "{}", a.last);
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
