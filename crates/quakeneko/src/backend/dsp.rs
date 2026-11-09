//! Display DSP for the real backend, on `qn-dsp`: Butterworth display filters (causal or
//! zero-phase over a window, gap aware) that keep running on live packets, and
//! spectrograms of a window.

use std::collections::{HashMap, VecDeque};

use qn_core::{Epoch, Nslc, Trace, TraceBuffer};
use qn_dsp::{Band, SosFilter, SpectrogramConfig, Window, butter, sosfiltfilt_gappy};

use super::{FilterKind, FilterSettings, SpectrogramGrid, SpectrogramParams, TimeWindow};

/// Seconds of recent live packets kept per channel, to start a live filter without a hole
/// between the window it was primed on and the packets after it.
pub const RECENT_S: f64 = 60.0;

/// The pass band for `f` at sample rate `rate` (corners kept below Nyquist).
pub fn band(f: &FilterSettings, rate: f64) -> Result<Band, String> {
    let nyq = 0.5 * rate;
    let hi = f.high_hz.min(0.95 * nyq);
    let b = match f.kind {
        FilterKind::None => return Err("no filter".into()),
        FilterKind::Lowpass => Band::Lowpass(hi),
        FilterKind::Highpass => Band::Highpass(f.low_hz),
        FilterKind::Bandpass => Band::Bandpass(f.low_hz, hi),
    };
    let ok = match b {
        Band::Lowpass(h) => h > 0.0,
        Band::Highpass(l) => l > 0.0 && l < 0.95 * nyq,
        Band::Bandpass(l, h) | Band::Bandstop(l, h) => l > 0.0 && l < h,
    };
    if ok {
        Ok(b)
    } else {
        Err(format!("{} is not usable at {rate} Hz", f.short_label()))
    }
}

/// Splits a trace at its non-finite samples (gaps) into finite runs.
pub fn finite_runs(t: &Trace) -> Vec<Trace> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for i in 0..=t.len() {
        let finite = i < t.len() && t.data[i].is_finite();
        match (finite, start) {
            (true, None) => start = Some(i),
            (false, Some(a)) => {
                out.push(Trace::new(
                    t.nslc.clone(),
                    t.time_at(a),
                    t.rate,
                    t.data[a..i].to_vec(),
                ));
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// One channel's data over a window on one sample grid, gaps as `NaN`.
fn contiguous(traces: &[Trace], window: &TimeWindow) -> Option<Trace> {
    let mut b = TraceBuffer::new(None);
    for t in traces {
        b.insert(t.clone());
    }
    b.contiguous(window.start, window.end)
}

/// A display filter running on one channel's live packets.
#[derive(Clone, Debug)]
pub struct LiveFilter {
    /// The settings it implements.
    pub settings: FilterSettings,
    rate: f64,
    sos: SosFilter,
    /// Time of the next sample expected.
    next: Epoch,
    /// Removed from every sample (the primed window's mean, when demeaning).
    offset: f64,
}

impl LiveFilter {
    /// Filters a live packet, continuing from the previous one: overlap with data already
    /// filtered is skipped, a gap restarts the filter. `None` when nothing is new or the
    /// packet's rate differs.
    pub fn process(&mut self, t: &Trace) -> Option<Trace> {
        if t.is_empty() || (t.rate - self.rate).abs() > 1e-6 * self.rate {
            return None;
        }
        let half = 0.5 / self.rate;
        let mut skip = 0usize;
        if t.start < self.next - half {
            // Overlaps data already filtered: keep only the new tail.
            skip = ((self.next - t.start) * self.rate).round().max(0.0) as usize;
            if skip >= t.len() {
                return None;
            }
        } else if t.start > self.next + half {
            self.sos.reset(); // a gap
        }
        let start = t.time_at(skip);
        let mut x: Vec<f64> = t.data[skip..]
            .iter()
            .map(|&v| v as f64 - self.offset)
            .collect();
        self.sos.process(&mut x);
        self.next = t.end_exclusive();
        Some(Trace::new(
            t.nslc.clone(),
            start,
            t.rate,
            x.into_iter().map(|v| v as f32).collect(),
        ))
    }
}

/// Filters one channel's `traces` over `window`. Zero-phase (when asked for and not
/// `live`) runs forwards and backwards per gap-free run; otherwise causal, from the steady
/// state, returning the running filter to continue on live packets. The result is split
/// into gap-free segments.
pub fn filter_window(
    traces: &[Trace],
    window: &TimeWindow,
    f: &FilterSettings,
    live: bool,
) -> Result<(Vec<Trace>, Option<LiveFilter>), String> {
    let Some(c) = contiguous(traces, window) else {
        return Ok((Vec::new(), None));
    };
    let sos = butter(f.order.clamp(1, 10) as usize, band(f, c.rate)?, c.rate)
        .map_err(|e| e.to_string())?;
    let mut x = c.to_f64();
    let offset = if f.demean {
        let (s, n) = x
            .iter()
            .filter(|v| v.is_finite())
            .fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
        if n > 0 { s / n as f64 } else { 0.0 }
    } else {
        0.0
    };
    for v in x.iter_mut() {
        *v -= offset;
    }
    if f.zero_phase && !live {
        sosfiltfilt_gappy(&sos, &mut x);
        let t = Trace::new(
            c.nslc.clone(),
            c.start,
            c.rate,
            x.iter().map(|&v| v as f32).collect(),
        );
        return Ok((finite_runs(&t), None));
    }
    let mut run = SosFilter::new(sos).with_steady_start(true);
    run.process(&mut x);
    // The last finite sample: live packets continue after it.
    let last = x.iter().rposition(|v| v.is_finite());
    let t = Trace::new(
        c.nslc.clone(),
        c.start,
        c.rate,
        x.iter().map(|&v| v as f32).collect(),
    );
    let live_filter = (live).then(|| LiveFilter {
        settings: *f,
        rate: c.rate,
        next: last.map_or(c.start, |i| c.time_at(i) + 1.0 / c.rate),
        sos: run,
        offset,
    });
    Ok((finite_runs(&t), live_filter))
}

/// Live display filters and the recent packets they start from.
#[derive(Debug, Default)]
pub struct LiveDsp {
    filters: HashMap<Nslc, LiveFilter>,
    recent: HashMap<Nslc, VecDeque<Trace>>,
}

impl LiveDsp {
    /// Records a live packet and filters it when a live filter runs on its channel.
    pub fn on_packet(&mut self, t: &Trace) -> Option<(FilterSettings, Trace)> {
        let q = self.recent.entry(t.nslc.clone()).or_default();
        q.push_back(t.clone());
        let end = t.end_exclusive();
        while q
            .front()
            .is_some_and(|p| p.end_exclusive() < end - RECENT_S)
        {
            q.pop_front();
        }
        let f = self.filters.get_mut(&t.nslc)?;
        f.process(t).map(|out| (f.settings, out))
    }

    /// Starts (or replaces) a channel's live filter and returns the recent packets after
    /// the window it was primed on, filtered.
    pub fn start(&mut self, nslc: &Nslc, mut f: LiveFilter) -> Vec<Trace> {
        let out: Vec<Trace> = self
            .recent
            .get(nslc)
            .map(|q| q.iter().filter_map(|p| f.process(p)).collect())
            .unwrap_or_default();
        self.filters.insert(nslc.clone(), f);
        out
    }

    /// Stops a channel's live filter.
    pub fn stop(&mut self, nslc: &Nslc) {
        self.filters.remove(nslc);
    }

    /// Whether a live filter runs on the channel.
    pub fn is_filtering(&self, nslc: &Nslc) -> bool {
        self.filters.contains_key(nslc)
    }
}

/// The interval an STFT should be computed on so the first and last column
/// centres reach the edges of `visible`.
///
/// A column is centred half a window after the first sample, so requesting
/// `[start - window/2, end + window/2]` puts those centres on the visible
/// edges when samples exist there. A non-positive or non-finite `window_s`
/// leaves `visible` unchanged. `contiguous` still stops at the buffered
/// samples; columns that are mostly a gap stay empty.
pub fn spectrogram_compute_window(visible: TimeWindow, window_s: f64) -> TimeWindow {
    let pad = window_s * 0.5;
    if !(pad.is_finite() && pad > 0.0) {
        return visible;
    }
    TimeWindow::new(visible.start - pad, visible.end + pad)
}

const SPECTRO_NO_DATA: &str = "no data in the window";
const SPECTRO_MOSTLY_MISSING: &str = "more than half of the window is missing";

/// Whether a [`spectrogram_grid`] failure only means the samples have not arrived yet.
/// That is routine for a row just opened (it shows its "computing" hint and is asked
/// again), so it is not reported as an error.
pub fn spectrogram_awaits_data(error: &str) -> bool {
    error == SPECTRO_NO_DATA || error == SPECTRO_MOSTLY_MISSING
}

/// The spectrogram of one channel over `window` (gaps filled with the mean, rejected when
/// more than half of the window is missing), cropped to `[fmin, fmax]`.
pub fn spectrogram_grid(
    nslc: &Nslc,
    traces: &[Trace],
    window: &TimeWindow,
    p: &SpectrogramParams,
) -> Result<SpectrogramGrid, String> {
    let c = contiguous(traces, window).ok_or(SPECTRO_NO_DATA)?;
    let mut x = c.to_f64();
    let missing: Vec<bool> = x.iter().map(|v| !v.is_finite()).collect();
    let finite = x.iter().filter(|v| v.is_finite()).count();
    if finite * 2 < x.len() {
        return Err(SPECTRO_MOSTLY_MISSING.into());
    }
    let mean = x.iter().filter(|v| v.is_finite()).sum::<f64>() / finite.max(1) as f64;
    for v in x.iter_mut() {
        *v = if v.is_finite() { *v - mean } else { 0.0 };
    }
    let nperseg = ((p.window_s * c.rate).round() as usize).clamp(16, x.len().max(16));
    let noverlap = ((p.overlap.clamp(0.0, 0.95) * nperseg as f64) as usize).min(nperseg - 1);
    let cfg = SpectrogramConfig {
        nperseg,
        noverlap,
        nfft: Some(qn_dsp::next_pow2(nperseg)),
        window: Window::Hann,
        ..SpectrogramConfig::default()
    };
    let s = qn_dsp::spectrogram(&x, c.start, c.rate, &cfg).map_err(|e| e.to_string())?;
    let j0 = (0..s.n_freqs).find(|&j| s.freq(j) >= p.fmin).unwrap_or(0);
    let j1 = (0..s.n_freqs)
        .rev()
        .find(|&j| s.freq(j) <= p.fmax)
        .map_or(s.n_freqs, |j| j + 1)
        .max(j0 + 1);
    let n_freq = j1 - j0;
    let step = nperseg - noverlap;
    let mut db = Vec::with_capacity(s.n_times * n_freq);
    for it in 0..s.n_times {
        let i0 = it * step;
        let i1 = (i0 + nperseg).min(missing.len());
        let nwin = i1.saturating_sub(i0);
        let miss = missing
            .get(i0..i1)
            .map(|w| w.iter().filter(|m| **m).count())
            .unwrap_or(nwin);
        // A window that is mostly a gap stays empty so the row background
        // shows through, instead of a dark stripe of zero-filled samples.
        if nwin == 0 || miss * 2 > nwin {
            db.extend(std::iter::repeat_n(f32::NAN, n_freq));
        } else {
            db.extend_from_slice(&s.power_db[it * s.n_freqs + j0..it * s.n_freqs + j1]);
        }
    }
    Ok(SpectrogramGrid {
        nslc: nslc.clone(),
        t0: s.t0,
        dt: s.dt,
        f0: s.freq(j0),
        df: s.df,
        n_time: s.n_times,
        n_freq,
        db,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z() -> Nslc {
        Nslc::new("IU", "ANMO", "00", "BHZ")
    }

    fn sine(start: f64, n: usize) -> Trace {
        Trace::new(
            z(),
            start,
            40.0,
            (0..n)
                .map(|i| {
                    let t = start + i as f64 / 40.0;
                    (100.0 + 50.0 * (t * 2.0 * std::f64::consts::PI * 2.0).sin()) as f32
                })
                .collect(),
        )
    }

    fn bp() -> FilterSettings {
        FilterSettings {
            kind: FilterKind::Bandpass,
            low_hz: 1.0,
            high_hz: 5.0,
            ..Default::default()
        }
    }

    #[test]
    fn bands_and_runs() {
        assert!(band(&bp(), 40.0).is_ok());
        let mut hp = bp();
        hp.kind = FilterKind::Highpass;
        hp.low_hz = 30.0;
        assert!(band(&hp, 40.0).is_err(), "above Nyquist");
        assert!(band(&FilterSettings::default(), 40.0).is_err());
        let mut lp = bp();
        lp.kind = FilterKind::Lowpass;
        lp.high_hz = 100.0;
        assert_eq!(band(&lp, 40.0).unwrap(), Band::Lowpass(19.0));
        let t = Trace::new(z(), 0.0, 1.0, vec![1.0, f32::NAN, 2.0, 3.0, f32::NAN]);
        let r = finite_runs(&t);
        assert_eq!(r.len(), 2);
        assert_eq!((r[1].start, r[1].len()), (2.0, 2));
    }

    #[test]
    fn live_filtering_continues_the_window_exactly() {
        // The whole record filtered at once == window + live packets one by one.
        let whole = sine(0.0, 4000);
        let w = TimeWindow::new(0.0, 4000.0 / 40.0);
        let (ref_out, _) = filter_window(std::slice::from_ref(&whole), &w, &bp(), true).unwrap();
        let reference: Vec<f32> = ref_out.iter().flat_map(|t| t.data.clone()).collect();

        let head = Trace::new(z(), 0.0, 40.0, whole.data[..2000].to_vec());
        let hw = TimeWindow::new(0.0, 1999.0 / 40.0);
        let (out, lf) = filter_window(&[head], &hw, &bp(), true).unwrap();
        let mut dsp = LiveDsp::default();
        let mut got: Vec<f32> = out.iter().flat_map(|t| t.data.clone()).collect();
        // A packet that arrived while the window was being filtered is replayed on start.
        let p1 = Trace::new(z(), 2000.0 / 40.0, 40.0, whole.data[2000..2400].to_vec());
        assert!(dsp.on_packet(&p1).is_none(), "no filter yet");
        for t in dsp.start(&z(), lf.unwrap()) {
            got.extend(t.data);
        }
        assert!(dsp.is_filtering(&z()));
        // Then live packets, one overlapping what was already filtered.
        let p2 = Trace::new(z(), 2300.0 / 40.0, 40.0, whole.data[2300..3000].to_vec());
        let (_, t) = dsp.on_packet(&p2).unwrap();
        assert_eq!(t.start, 2400.0 / 40.0, "overlap skipped");
        got.extend(t.data);
        let p3 = Trace::new(z(), 3000.0 / 40.0, 40.0, whole.data[3000..].to_vec());
        got.extend(dsp.on_packet(&p3).unwrap().1.data);
        assert_eq!(got.len(), reference.len());
        let worst = got
            .iter()
            .zip(&reference)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-3, "{worst}");
        dsp.stop(&z());
        assert!(dsp.on_packet(&p3).is_none());
    }

    #[test]
    fn gaps_restart_and_zero_phase_static_windows() {
        let a = sine(0.0, 800);
        let b = sine(40.0, 800); // a 20 s gap after the first
        let w = TimeWindow::new(0.0, 60.0);
        let (out, lf) = filter_window(&[a.clone(), b.clone()], &w, &bp(), false).unwrap();
        assert!(lf.is_none());
        assert_eq!(out.len(), 2, "gap-free segments");
        let mut zp = bp();
        zp.zero_phase = true;
        let (out, _) = filter_window(&[a, b], &w, &zp, false).unwrap();
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|t| t.data.iter().all(|v| v.is_finite())));
        // The demeaned 2 Hz sine passes a 1–5 Hz band at about its amplitude.
        let peak = out[0].data[200..600]
            .iter()
            .fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - 50.0).abs() < 8.0, "{peak}");
        let (none, _) = filter_window(&[], &w, &bp(), true).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn spectrogram_of_a_window() {
        let t = sine(0.0, 4000);
        let p = SpectrogramParams {
            window_s: 3.2,
            overlap: 0.5,
            fmin: 0.5,
            fmax: 10.0,
            log_freq: false,
        };
        let g = spectrogram_grid(
            &z(),
            std::slice::from_ref(&t),
            &TimeWindow::new(0.0, 100.0),
            &p,
        )
        .unwrap();
        assert!(g.n_time > 10 && g.n_freq > 5);
        assert_eq!(g.db.len(), g.n_time * g.n_freq);
        assert!(g.f0 >= 0.5 && g.f0 + g.df * (g.n_freq - 1) as f64 <= 10.0 + 1e-9);
        // The 2 Hz line is the loudest row.
        let col: Vec<f32> = (0..g.n_freq)
            .map(|j| g.get(g.n_time / 2, j).unwrap())
            .collect();
        let jmax = (0..g.n_freq)
            .max_by(|a, b| col[*a].total_cmp(&col[*b]))
            .unwrap();
        assert!((g.f0 + jmax as f64 * g.df - 2.0).abs() <= g.df, "{jmax}");
        let none = spectrogram_grid(&z(), &[], &TimeWindow::new(0.0, 1.0), &p).unwrap_err();
        assert!(spectrogram_awaits_data(&none), "{none}");
        assert!(!spectrogram_awaits_data("some other failure"));
        let sparse = Trace::new(z(), 0.0, 40.0, vec![1.0; 100]);
        assert!(
            spectrogram_grid(&z(), &[sparse], &TimeWindow::new(0.0, 100.0), &p).is_err(),
            "mostly gaps"
        );
    }

    #[test]
    fn gap_columns_are_transparent() {
        let mut gappy = vec![10.0f32; 40 * 20];
        for v in &mut gappy[8 * 40..12 * 40] {
            *v = f32::NAN;
        }
        let gap = Trace::new(z(), 0.0, 40.0, gappy);
        let gp = SpectrogramParams {
            window_s: 1.0,
            overlap: 0.0,
            fmin: 0.0,
            fmax: 10.0,
            log_freq: false,
        };
        let gg = spectrogram_grid(&z(), &[gap], &TimeWindow::new(0.0, 20.0), &gp).unwrap();
        let mut saw_gap = false;
        let mut saw_data = false;
        for it in 0..gg.n_time {
            let empty = (0..gg.n_freq).all(|j| !gg.get(it, j).unwrap().is_finite());
            let t = gg.t0 + it as f64 * gg.dt;
            if (9.2..10.8).contains(&t) {
                assert!(empty, "gap column at {t}");
                saw_gap = true;
            }
            if (2.0..6.0).contains(&t) {
                assert!(!empty, "data column at {t}");
                saw_data = true;
            }
        }
        assert!(saw_gap && saw_data);
    }

    #[test]
    fn compute_window_pads_half_an_stft_window() {
        let visible = TimeWindow::new(10.0, 40.0);
        let padded = spectrogram_compute_window(visible, 2.56);
        assert!((padded.start - (10.0 - 1.28)).abs() < 1e-12);
        assert!((padded.end - (40.0 + 1.28)).abs() < 1e-12);
        assert_eq!(spectrogram_compute_window(visible, 0.0), visible);
        assert_eq!(spectrogram_compute_window(visible, f64::NAN), visible);
    }

    #[test]
    fn spectrogram_image_covers_the_full_row_when_data_flanks_the_window() {
        let rate = 40.0;
        let visible = TimeWindow::new(100.0, 160.0);
        let params = SpectrogramParams {
            window_s: 2.56,
            overlap: 0.859375,
            fmin: 0.0,
            fmax: 10.0,
            log_freq: false,
        };
        let compute = spectrogram_compute_window(visible, params.window_s);
        // Real samples on both sides of the visible window, so both pads are data.
        let start = 80.0;
        let end = 180.0;
        let n = ((end - start) * rate) as usize;
        let trace = Trace::new(
            z(),
            start,
            rate,
            (0..n)
                .map(|i| {
                    let t = start + i as f64 / rate;
                    (80.0 * (t * std::f64::consts::TAU * 2.0).sin()) as f32
                })
                .collect(),
        );
        let g = spectrogram_grid(&z(), &[trace], &compute, &params).unwrap();
        // Same shift the widget uses: each column is the rectangle around its centre.
        let shown_t0 = g.t0 - g.dt / 2.0;
        let shown_end = shown_t0 + g.n_time as f64 * g.dt;
        assert!(
            shown_t0 <= visible.start,
            "image starts at {shown_t0}, view at {}",
            visible.start
        );
        assert!(
            shown_end >= visible.end,
            "image ends at {shown_end}, view at {}",
            visible.end
        );
        let shown = qn_waveview::spectrogram::SpectrogramGrid {
            t0: shown_t0,
            dt: g.dt,
            f0: g.f0,
            df: g.df,
            n_time: g.n_time,
            n_freq: g.n_freq,
            data: &g.db,
            version: 1,
        };
        let view = qn_waveview::TimeView::new(visible.start, visible.end);
        let f_last = g.f0 + (g.n_freq - 1) as f64 * g.df;
        let w = 240;
        let h = 16;
        let img = qn_waveview::spectrogram::render_cpu(
            &shown,
            &view,
            w,
            h,
            (g.f0, f_last),
            qn_waveview::spectrogram::FreqScale::Linear,
            (-320.0, 80.0),
            qn_waveview::ColorMap::Viridis,
        );
        let y = h / 2;
        for x in 0..w {
            assert_eq!(
                img.pixels[y * w + x].a(),
                255,
                "column {x}/{w} is transparent (grid centre {} dt {} n {})",
                g.t0,
                g.dt,
                g.n_time
            );
        }
    }
}
