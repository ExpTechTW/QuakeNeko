//! PhaseNet "ethz" (SeisBench, 100 Hz) through `tract-onnx` — a port of
//! gdms-eq's `internal/picker`.
//!
//! The model is SeisBench's `PhaseNet.from_pretrained("ethz")` v2 exported by
//! gdms-eq's `tools/export_ethz100.py` with its demean + peak normalisation
//! baked into the graph: input `(batch, 3, 3001)` raw counts Z, N, E at 100 Hz,
//! output `(batch, 3, 3001)` probabilities P, S, noise.
//!
//! The pipeline follows gdms-eq exactly:
//!
//! 1. the three components are aligned and split at gaps (never filled);
//! 2. each gap-free segment is detrended (mean + line), resampled to 100 Hz
//!    when recorded at another rate (Kaiser sinc), and — by default —
//!    high-passed at 1 Hz by a causal 4-pole Butterworth started in steady
//!    state (SeisBench runs the model unfiltered; Taiwan's microseism sets
//!    every window's peak normalisation otherwise and flattens small events);
//! 3. windows of 3001 samples overlapping by 1500 plus a final end-aligned one,
//!    blinded 250 samples at each edge, averaged per sample (SeisBench
//!    `annotate`, stacking "avg");
//! 4. picks: `trigger_onset(thr, thr/2)` on each curve (P 0.5, S 0.4), the
//!    peak of each triggered run refined to sub-sample by a parabola.
//!
//! QuakeNeko then gates the peaks (docs/ASSOCIATION.md, "Picks feeding the
//! associator"): a pick needs a 1–8 Hz SNR of at least `min_snr` (2; see
//! [`crate::snr`]), and of an S and a P of the same station within
//! `s_near_p_s` (1 s) only the more probable is kept. It adds a timing
//! uncertainty (half width at half maximum of the probability peak), the SNR
//! and the HYPO71 weight code from the probability, as gdms-eq's pipeline
//! assigns it; P picks get gdms-eq's first-motion reading.
//!
//! [`PhaseNet::pick_stream`] (in [`crate::stream`]) is the live counterpart:
//! the same model, preprocessing and gates on an absolute window grid, so that
//! its picks do not depend on how often it is called.

use crate::dsp::{butter_highpass, detrend, resample, sosfilt};
use crate::error::{PickerError, Result};
pub(crate) use crate::input::Horizontals;
use crate::input::{Segment3, ThreeComponent, align, same_rate};
use crate::polarity::first_motion;
use crate::snr::arrival_snr;
use crate::trigger::{half_width, peaks};
use qn_core::{Epoch, Onset, Phase, Pick, PickSource, Polarity};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use tract_onnx::prelude::*;
use tract_onnx::tract_hir::infer::Factoid;

/// How overlapping windows are combined per sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stacking {
    /// The mean of the windows covering a sample (SeisBench's default "avg").
    #[default]
    Avg,
    /// Their maximum (SeisBench "max", gdms-eq `MaxStack`).
    Max,
}

/// PhaseNet settings. The defaults are gdms-eq's service settings (`ETHZ100`
/// behind a 1 Hz high-pass) with QuakeNeko's thresholds and gates: P 0.5,
/// S 0.4, SNR ≥ 2, one pick per transient (docs/ASSOCIATION.md). gdms-eq's
/// own thresholds were 0.3 / 0.3 with no gate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhaseNetConfig {
    /// Causal 4-pole Butterworth high-pass corner, Hz, applied after
    /// detrending; 0 disables it (how SeisBench runs the model). Default 1.
    pub high_pass_hz: f64,
    /// P trigger threshold on the probability curve (off at half). Default 0.5.
    pub p_threshold: f64,
    /// S trigger threshold (off at half). Default 0.4.
    pub s_threshold: f64,
    /// The lowest pick SNR kept ([`crate::snr::arrival_snr`]: 1–8 Hz RMS of
    /// the 3 s after the pick over the 9.5 s before it, P on Z, S on the
    /// horizontals). A pick whose SNR cannot be measured is dropped too.
    /// 0 keeps every pick. Default 2.
    pub min_snr: f64,
    /// An S and a P of the same station this close (s) are one transient
    /// read twice: the less probable is dropped (on a tie the P stays). 0
    /// keeps both. Default 1.
    pub s_near_p_s: f64,
    /// Samples blinded at each window edge. Default 250 (the model's own).
    pub blinding: usize,
    /// Samples successive windows share; the stride is `window − overlap`.
    /// Default 1500 (SeisBench's).
    pub overlap: usize,
    /// How overlapping windows combine. Default [`Stacking::Avg`].
    pub stacking: Stacking,
    /// Windows per model run. Default 1: on tract's CPU kernels batching buys
    /// nothing (the `bench_phasenet` example: 1.3 ms/window at 1, 1.5 at 4–32
    /// on an Apple M-series). Any value gives the same curves.
    pub batch_size: usize,
    /// Read the P first motion (gdms-eq `focal.Onset`). Default true.
    pub polarity: bool,
    /// Keep S picks on vertical-only stations (Z copied into N and E).
    /// Default false: the model has no horizontal motion to see S on.
    pub vertical_only_s: bool,
    /// Probabilities at or above which a pick gets HYPO71 weight 0, 1, 2;
    /// below the last it gets 3 (gdms-eq `pipeline.weightCode`).
    /// Default `[0.9, 0.75, 0.5]`.
    pub weight_probabilities: [f64; 3],
}

impl Default for PhaseNetConfig {
    fn default() -> Self {
        Self {
            high_pass_hz: 1.0,
            p_threshold: 0.5,
            s_threshold: 0.4,
            min_snr: 2.0,
            s_near_p_s: 1.0,
            blinding: 250,
            overlap: 1500,
            stacking: Stacking::Avg,
            batch_size: 1,
            polarity: true,
            vertical_only_s: false,
            weight_probabilities: [0.9, 0.75, 0.5],
        }
    }
}

impl PhaseNetConfig {
    /// The HYPO71 weight code (0 best … 3) for a pick probability.
    pub fn weight_for(&self, probability: f64) -> u8 {
        self.weight_probabilities
            .iter()
            .position(|&w| probability >= w)
            .map_or(3, |i| i as u8)
    }

    /// Checks every value against a model window of `window` samples.
    pub fn validate(&self, window: usize) -> Result<()> {
        let bad = |m: String| Err(PickerError::InvalidConfig(m));
        for (name, t) in [
            ("p_threshold", self.p_threshold),
            ("s_threshold", self.s_threshold),
        ] {
            if !(t > 0.0 && t <= 1.0) {
                return bad(format!("{name} {t} is not in (0, 1]"));
            }
        }
        for (name, v) in [("min_snr", self.min_snr), ("s_near_p_s", self.s_near_p_s)] {
            if !(v >= 0.0 && v.is_finite()) {
                return bad(format!("{name} {v} must be finite and ≥ 0"));
            }
        }
        if !(self.high_pass_hz >= 0.0 && self.high_pass_hz < PhaseNet::RATE / 2.0) {
            return bad(format!(
                "high_pass_hz {} must be ≥ 0 and below the model's Nyquist ({} Hz)",
                self.high_pass_hz,
                PhaseNet::RATE / 2.0
            ));
        }
        if self.batch_size == 0 || self.batch_size > 1024 {
            return bad(format!("batch_size {} is not in 1..=1024", self.batch_size));
        }
        if 2 * self.blinding >= window {
            return bad(format!(
                "blinding {} leaves nothing of a {window}-sample window",
                self.blinding
            ));
        }
        if self.overlap >= window {
            return bad(format!(
                "overlap {} must be below the window ({window})",
                self.overlap
            ));
        }
        if window - self.overlap > window - 2 * self.blinding {
            return bad(format!(
                "stride {} exceeds the unblinded {} samples of a window: samples would go unseen",
                window - self.overlap,
                window - 2 * self.blinding
            ));
        }
        let w = self.weight_probabilities;
        if !(w.iter().all(|&v| v > 0.0 && v <= 1.0) && w[0] >= w[1] && w[1] >= w[2]) {
            return bad(format!(
                "weight_probabilities {w:?} must be descending in (0, 1]"
            ));
        }
        Ok(())
    }
}

/// Stitched probability curves on the model's 100 Hz grid. `NaN` where no
/// window's interior reached: in gaps, segments shorter than one window, and
/// the blinded first and last samples of each segment.
#[derive(Clone, Debug, PartialEq)]
pub struct Curves {
    /// Time of sample 0.
    pub start: Epoch,
    /// Samples per second (100, or the input's rate when within 1e-6 of it).
    pub rate: f64,
    /// P probability.
    pub p: Vec<f32>,
    /// S probability.
    pub s: Vec<f32>,
}

impl Curves {
    /// Number of samples.
    pub fn len(&self) -> usize {
        self.p.len()
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.p.is_empty()
    }

    /// Time of sample `i`.
    pub fn time_at(&self, i: usize) -> Epoch {
        self.start + i as f64 / self.rate
    }
}

/// What one [`PhaseNet::run`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RunStats {
    /// Gap-free segments long enough to run.
    pub segments: usize,
    /// Segments shorter than one window, skipped.
    pub short: usize,
    /// Windows run through the model.
    pub windows: usize,
    /// Seconds of record the model saw.
    pub seconds: f64,
}

/// Everything one pass produces.
#[derive(Clone, Debug, PartialEq)]
pub struct PhaseNetOutput {
    /// The stitched curves.
    pub curves: Curves,
    /// P and S picks, by time.
    pub picks: Vec<Pick>,
    /// Counters.
    pub stats: RunStats,
}

type Plan = Arc<TypedRunnableModel>;

/// A loaded PhaseNet model with its optimised execution plans.
///
/// Loading optimises the graph for a fixed input shape once; every call then
/// reuses the plans. `PhaseNet` is `Send + Sync`: share one across threads and
/// run stations in parallel — each call is single-threaded.
#[derive(Clone)]
pub struct PhaseNet {
    config: PhaseNetConfig,
    window: usize,
    /// Plan for `config.batch_size` windows.
    batch: Plan,
    /// Plan for one window (leftover windows), when `batch_size > 1`.
    single: Option<Plan>,
}

impl std::fmt::Debug for PhaseNet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhaseNet")
            .field("config", &self.config)
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

fn model_err(e: impl std::fmt::Display) -> PickerError {
    PickerError::Model(format!("{e:#}"))
}

/// gdms-eq `windowStarts`: stride windows plus one end-aligned when the
/// stride leaves a tail; none when the record is shorter than a window.
pub(crate) fn window_starts(n: usize, w: usize, overlap: usize) -> Vec<usize> {
    if n < w || w == 0 || overlap >= w {
        return Vec::new();
    }
    let mut s: Vec<usize> = (0..=n - w).step_by(w - overlap).collect();
    if let Some(&last) = s.last()
        && last + w < n
    {
        s.push(n - w);
    }
    s
}

/// One prepared segment's curves.
struct SegmentCurves {
    p: Vec<f64>,
    s: Vec<f64>,
    windows: usize,
}

impl PhaseNet {
    /// The model's name in [`PickSource::Ml`].
    pub const MODEL_NAME: &'static str = "PhaseNet ETHZ";
    /// The model's sampling rate, Hz.
    pub const RATE: f64 = 100.0;
    /// The lowest input rate accepted (gdms-eq `Pickable`): 20 and 40 Hz
    /// broadbands are resampled to 100 Hz.
    pub const MIN_RATE: f64 = 20.0;

    /// Loads an ONNX export (e.g. `include_bytes!` of
    /// `assets/models/phasenet_ethz_100hz.onnx`) and optimises it.
    pub fn from_onnx_bytes(bytes: &[u8], config: PhaseNetConfig) -> Result<Self> {
        let model = tract_onnx::onnx()
            .model_for_read(&mut std::io::Cursor::new(bytes))
            .map_err(model_err)?;
        if model.inputs.len() != 1 || model.outputs.len() != 1 {
            return Err(PickerError::Model(format!(
                "want 1 input and 1 output, have {} and {}",
                model.inputs.len(),
                model.outputs.len()
            )));
        }
        let fact = model.input_fact(0).map_err(model_err)?;
        let dims: Vec<Option<i64>> = fact
            .shape
            .dims()
            .map(|d| d.concretize().and_then(|t| t.to_i64().ok()))
            .collect();
        let window = match dims.as_slice() {
            [_, Some(3), Some(w)] if *w > 0 => *w as usize,
            _ => {
                return Err(PickerError::Model(format!(
                    "input shape {dims:?}, want (batch, 3, samples)"
                )));
            }
        };
        config.validate(window)?;
        let plan = |b: usize| -> Result<Plan> {
            let typed = model
                .clone()
                .with_input_fact(0, f32::fact([b, 3, window]).into())
                .and_then(|m| m.into_optimized())
                .map_err(model_err)?;
            let out = typed.output_fact(0).map_err(model_err)?;
            if out.shape.as_concrete() != Some(&[b, 3, window][..]) {
                return Err(PickerError::Model(format!(
                    "output shape {:?}, want [{b}, 3, {window}]",
                    out.shape
                )));
            }
            typed.into_runnable().map_err(model_err)
        };
        let batch = plan(config.batch_size)?;
        let single = if config.batch_size > 1 {
            Some(plan(1)?)
        } else {
            None
        };
        Ok(Self {
            config,
            window,
            batch,
            single,
        })
    }

    /// Loads an ONNX export from a file.
    pub fn from_path(path: impl AsRef<Path>, config: PhaseNetConfig) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_onnx_bytes(&bytes, config)
    }

    /// The settings.
    pub fn config(&self) -> &PhaseNetConfig {
        &self.config
    }

    /// The model's window length in samples (3001).
    pub fn window_len(&self) -> usize {
        self.window
    }

    /// Returns a cheap clone of this loaded model with different picking /
    /// preprocessing settings (reusing the compiled ONNX plans; `batch_size`
    /// must match the loaded plan's batch size).
    pub fn with_config(&self, config: PhaseNetConfig) -> Result<Self> {
        config.validate(self.window)?;
        if config.batch_size != self.config.batch_size {
            return Err(PickerError::InvalidConfig(format!(
                "with_config cannot change batch_size ({} -> {})",
                self.config.batch_size, config.batch_size
            )));
        }
        Ok(Self {
            config,
            window: self.window,
            batch: Arc::clone(&self.batch),
            single: self.single.as_ref().map(Arc::clone),
        })
    }

    /// Model level: `batch` raw windows `(batch, 3, W)` flattened (Z, N, E,
    /// counts) → probabilities `(batch, 3, W)` flattened (P, S, noise).
    pub fn predict_windows(&self, windows: &[f32], batch: usize) -> Result<Vec<f32>> {
        let per = 3 * self.window;
        if windows.len() != batch * per {
            return Err(PickerError::InvalidArgument(format!(
                "{} values for {batch} windows of 3 × {}",
                windows.len(),
                self.window
            )));
        }
        let mut out = Vec::with_capacity(windows.len());
        for chunk in windows.chunks(self.config.batch_size * per) {
            out.extend(self.infer(chunk, chunk.len() / per)?);
        }
        Ok(out)
    }

    /// Runs `nb ≤ batch_size` windows, passing each inferred slice directly
    /// to `visit(window_offset, slice)` without copying the output tensor.
    fn infer_with(
        &self,
        input: &[f32],
        nb: usize,
        mut visit: impl FnMut(usize, &[f32]),
    ) -> Result<()> {
        let per = 3 * self.window;
        if nb == self.config.batch_size {
            return run_plan_with(&self.batch, input, nb, self.window, |v| visit(0, v));
        }
        let single = self.single.as_ref().unwrap_or(&self.batch);
        for (wi, w) in input.chunks(per).enumerate() {
            run_plan_with(single, w, 1, self.window, |v| visit(wi, v))?;
        }
        Ok(())
    }

    /// Runs `nb ≤ batch_size` windows.
    pub(crate) fn infer(&self, input: &[f32], nb: usize) -> Result<Vec<f32>> {
        let mut out = Vec::with_capacity(input.len());
        self.infer_with(input, nb, |_, v| out.extend_from_slice(v))?;
        Ok(out)
    }

    /// Curves, picks and counters for one station.
    ///
    /// Errors only on unusable input (a rate below 20 Hz, components at
    /// different rates); records too short or too gappy give empty picks and
    /// NaN curves.
    pub fn run(&self, tc: &ThreeComponent) -> Result<PhaseNetOutput> {
        self.run_with_progress(tc, &|_| {})
    }

    /// [`run`](Self::run), reporting how far the model has read.
    ///
    /// After each model batch, `on_progress` gets the time (epoch s) of the
    /// last sample of the furthest window finished so far: with the default
    /// `batch_size` 1, once per window, in steps of the stride (15 s at
    /// 100 Hz). The times only grow and never pass a sample the model has
    /// seen. Nothing is reported while a segment is prepared, for segments
    /// shorter than a window, or for gaps. The output is the same as `run`'s.
    pub fn run_with_progress(
        &self,
        tc: &ThreeComponent,
        on_progress: &dyn Fn(Epoch),
    ) -> Result<PhaseNetOutput> {
        self.run_impl(tc, true, on_progress)
    }

    fn run_impl(
        &self,
        tc: &ThreeComponent,
        keep_curves: bool,
        on_progress: &dyn Fn(Epoch),
    ) -> Result<PhaseNetOutput> {
        let aligned = align(tc, Self::MIN_RATE)?;
        let resampled = !same_rate(aligned.rate, Self::RATE);
        let mrate = if resampled { Self::RATE } else { aligned.rate };
        let total = if !keep_curves {
            0
        } else {
            match aligned.len {
                0 => 0,
                n if resampled => ((n - 1) as f64 * Self::RATE / aligned.rate).floor() as usize + 1,
                n => n,
            }
        };
        let mut curves = Curves {
            start: aligned.start,
            rate: mrate,
            p: vec![f32::NAN; total],
            s: vec![f32::NAN; total],
        };
        let mut stats = RunStats::default();
        let mut picks = Vec::new();
        let horiz = tc.horizontals();
        let mut furthest = f64::NEG_INFINITY;
        for seg in &aligned.segments {
            let Some(prep) = self.prepare(seg, aligned.rate, resampled, horiz) else {
                stats.short += 1;
                continue;
            };
            let sc = self.segment_curves(&prep, &mut |end| {
                // `end` samples of this segment have been through the model.
                let t = seg.start + (end - 1) as f64 / mrate;
                if t > furthest {
                    furthest = t;
                    on_progress(t);
                }
            })?;
            stats.segments += 1;
            stats.windows += sc.windows;
            stats.seconds += seg.len() as f64 / aligned.rate;
            if keep_curves {
                let off = ((seg.start - curves.start) * mrate).round().max(0.0) as usize;
                for (i, (&p, &s)) in sc.p.iter().zip(&sc.s).enumerate() {
                    if let (Some(cp), Some(cs)) =
                        (curves.p.get_mut(off + i), curves.s.get_mut(off + i))
                    {
                        *cp = p as f32;
                        *cs = s as f32;
                    }
                }
            }
            self.segment_picks(tc, seg, aligned.rate, mrate, &sc, horiz, &mut picks);
        }
        picks.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.phase.cmp(&b.phase)));
        Ok(PhaseNetOutput {
            curves,
            picks,
            stats,
        })
    }

    /// The stitched probability curves (see [`run`](Self::run)).
    pub fn curves(&self, tc: &ThreeComponent) -> Result<Curves> {
        self.run(tc).map(|o| o.curves)
    }

    /// The picks (see [`run`](Self::run)).
    pub fn pick(&self, tc: &ThreeComponent) -> Result<Vec<Pick>> {
        self.run_impl(tc, false, &|_| {}).map(|o| o.picks)
    }

    /// The picks, reporting how far the model has read (see
    /// [`run_with_progress`](Self::run_with_progress)).
    pub fn pick_with_progress(
        &self,
        tc: &ThreeComponent,
        on_progress: &dyn Fn(Epoch),
    ) -> Result<Vec<Pick>> {
        self.run_impl(tc, false, on_progress).map(|o| o.picks)
    }

    /// gdms-eq `Prepare`: detrend, resample to 100 Hz, high-pass, f32.
    /// `None` when the segment is shorter than one window at 100 Hz.
    fn prepare(
        &self,
        seg: &Segment3,
        rate: f64,
        resampled: bool,
        horiz: Horizontals,
    ) -> Option<[Vec<f32>; 3]> {
        self.prepare_span(
            [&seg.z, &seg.n, &seg.e],
            rate,
            resampled,
            horiz,
            self.window,
        )
    }

    /// [`prepare`](Self::prepare) on raw slices `[z, n, e]` (one gap-free
    /// span): `None` when the span is shorter than `min_len` model samples.
    pub(crate) fn prepare_span(
        &self,
        raw: [&[f64]; 3],
        rate: f64,
        resampled: bool,
        horiz: Horizontals,
        min_len: usize,
    ) -> Option<[Vec<f32>; 3]> {
        let hp = (self.config.high_pass_hz > 0.0)
            .then(|| butter_highpass(4, self.config.high_pass_hz, Self::RATE));
        let one = |src: &[f64]| -> Option<Vec<f32>> {
            let mut x = src.to_vec();
            detrend(&mut x);
            if resampled {
                x = resample(&x, rate, Self::RATE);
            }
            if x.len() < min_len {
                return None;
            }
            if let Some(sos) = &hp {
                sosfilt(sos, &mut x, true);
            }
            Some(x.into_iter().map(|v| v as f32).collect())
        };
        let z = one(raw[0])?;
        // Deduplicate preprocessing when missing components were aliased in `align`.
        match horiz {
            Horizontals::None => Some([z.clone(), z.clone(), z]),
            Horizontals::One => {
                let h = one(raw[1])?;
                Some([z, h.clone(), h])
            }
            Horizontals::Both => Some([z, one(raw[1])?, one(raw[2])?]),
        }
    }

    /// gdms-eq `curves`: windows, batched inference, blinded stacking.
    /// After each batch, `on_batch` gets the end (exclusive sample index) of
    /// the furthest window run so far.
    fn segment_curves(
        &self,
        prep: &[Vec<f32>; 3],
        on_batch: &mut dyn FnMut(usize),
    ) -> Result<SegmentCurves> {
        let w = self.window;
        let n = prep[0].len();
        let starts = window_starts(n, w, self.config.overlap);
        let blind = self.config.blinding;
        let mut sum_p = vec![0.0f64; n];
        let mut sum_s = vec![0.0f64; n];
        let mut cnt = vec![0u32; n];
        let mut batch = Vec::with_capacity(self.config.batch_size * 3 * w);
        let stacking = self.config.stacking;
        for chunk in starts.chunks(self.config.batch_size) {
            batch.clear();
            for &st in chunk {
                for comp in prep {
                    batch.extend_from_slice(&comp[st..st + w]);
                }
            }
            self.infer_with(&batch, chunk.len(), |base_wi, out| {
                let count = out.len() / (3 * w);
                for local_wi in 0..count {
                    let st = chunk[base_wi + local_wi];
                    let bp = &out[local_wi * 3 * w..(local_wi * 3 + 1) * w];
                    let bs = &out[(local_wi * 3 + 1) * w..(local_wi * 3 + 2) * w];
                    let dst_p = &mut sum_p[st + blind..st + w - blind];
                    let dst_s = &mut sum_s[st + blind..st + w - blind];
                    let dst_c = &mut cnt[st + blind..st + w - blind];
                    let src_p = &bp[blind..w - blind];
                    let src_s = &bs[blind..w - blind];
                    match stacking {
                        Stacking::Avg => {
                            for i in 0..dst_p.len() {
                                dst_p[i] += f64::from(src_p[i]);
                                dst_s[i] += f64::from(src_s[i]);
                                dst_c[i] += 1;
                            }
                        }
                        Stacking::Max => {
                            for i in 0..dst_p.len() {
                                dst_p[i] = dst_p[i].max(f64::from(src_p[i]));
                                dst_s[i] = dst_s[i].max(f64::from(src_s[i]));
                                dst_c[i] = 1;
                            }
                        }
                    }
                }
            })?;
            if let Some(end) = chunk.iter().map(|&st| st + w).max() {
                on_batch(end);
            }
        }
        for ((p, s), &c) in sum_p.iter_mut().zip(sum_s.iter_mut()).zip(&cnt) {
            if c == 0 {
                *p = f64::NAN;
                *s = f64::NAN;
            } else {
                *p /= f64::from(c);
                *s /= f64::from(c);
            }
        }
        Ok(SegmentCurves {
            p: sum_p,
            s: sum_s,
            windows: starts.len(),
        })
    }

    /// gdms-eq `PickInstrument` for one segment, plus the gates, uncertainty,
    /// weight and first motion.
    #[allow(clippy::too_many_arguments)]
    fn segment_picks(
        &self,
        tc: &ThreeComponent,
        seg: &Segment3,
        rate: f64,
        mrate: f64,
        sc: &SegmentCurves,
        horiz: Horizontals,
        out: &mut Vec<Pick>,
    ) {
        let mut found = Vec::new();
        for (phase, curve, thr) in self.phase_curves(&sc.p, &sc.s, horiz) {
            for pk in peaks(curve, thr) {
                let width = half_width(curve, pk.sample).unwrap_or(1.0);
                found.push(Candidate {
                    phase,
                    time: seg.start + pk.idx / mrate,
                    prob: pk.prob,
                    uncertainty: (width / mrate).max(0.01),
                });
            }
        }
        self.finish_picks(tc, seg, rate, horiz, found, out);
    }

    /// The curves picks are read on, with their thresholds: P, and S unless
    /// the station has no horizontal (and `vertical_only_s` is off).
    pub(crate) fn phase_curves<'a>(
        &self,
        p: &'a [f64],
        s: &'a [f64],
        horiz: Horizontals,
    ) -> Vec<(Phase, &'a [f64], f64)> {
        let mut v = vec![(Phase::P, p, self.config.p_threshold)];
        if horiz != Horizontals::None || self.config.vertical_only_s {
            v.push((Phase::S, s, self.config.s_threshold));
        }
        v
    }

    /// The gates every PhaseNet pick passes, then the picks themselves:
    /// candidates below `min_snr` (or whose SNR cannot be measured on the raw
    /// segment `seg`) are dropped, then of an S and a P within `s_near_p_s`
    /// the less probable. P picks get their first motion.
    pub(crate) fn finish_picks(
        &self,
        tc: &ThreeComponent,
        seg: &Segment3,
        rate: f64,
        horiz: Horizontals,
        found: Vec<Candidate>,
        out: &mut Vec<Pick>,
    ) {
        let kept = gate(
            found,
            seg,
            rate,
            horiz,
            self.config.min_snr,
            self.config.s_near_p_s,
        );
        for (c, snr) in kept {
            let (polarity, onset) = if c.phase == Phase::P && self.config.polarity {
                let k = ((c.time - seg.start) * rate).round().max(0.0) as usize;
                let fm = first_motion(&seg.z, rate, k);
                (fm.polarity, fm.onset)
            } else {
                (Polarity::Unknown, Onset::Emergent)
            };
            let nslc = match c.phase {
                Phase::P => tc.z.nslc.clone(),
                Phase::S => tc.s_nslc().clone(),
            };
            out.push(Pick {
                nslc,
                phase: c.phase,
                time: c.time,
                uncertainty: c.uncertainty,
                weight: self.config.weight_for(c.prob),
                polarity,
                onset,
                source: PickSource::Ml(Self::MODEL_NAME.into()),
                probability: Some(c.prob as f32),
                snr: snr.map(|v| v as f32),
            });
        }
    }
}

/// A probability peak before the gates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub phase: Phase,
    pub time: Epoch,
    pub prob: f64,
    /// Half width at half maximum, s.
    pub uncertainty: f64,
}

/// The SNR gate (`min_snr` ≤ 0: none) and then the S-near-P rule over
/// `found`, each kept candidate with its SNR.
pub(crate) fn gate(
    found: Vec<Candidate>,
    seg: &Segment3,
    rate: f64,
    horiz: Horizontals,
    min_snr: f64,
    s_near_p_s: f64,
) -> Vec<(Candidate, Option<f64>)> {
    let mut kept: Vec<(Candidate, Option<f64>)> = found
        .into_iter()
        .map(|c| (c, snr_on(seg, rate, horiz, c.phase, c.time)))
        .filter(|(_, snr)| min_snr <= 0.0 || snr.is_some_and(|v| v >= min_snr))
        .collect();
    one_pick_per_transient(&mut kept, s_near_p_s);
    kept
}

/// The SNR of a `phase` arrival at `time` on a raw segment: P on Z; S on
/// both horizontals (the one there is, or Z on a vertical-only station).
fn snr_on(seg: &Segment3, rate: f64, horiz: Horizontals, phase: Phase, time: Epoch) -> Option<f64> {
    let chans: Vec<&[f64]> = match (phase, horiz) {
        (Phase::P, _) | (Phase::S, Horizontals::None) => vec![&seg.z],
        (Phase::S, Horizontals::One) => vec![&seg.n],
        (Phase::S, Horizontals::Both) => vec![&seg.n, &seg.e],
    };
    arrival_snr(&chans, seg.start, rate, time)
}

/// Of each S and P within `within_s` of each other, drops the less probable
/// (the S on a tie). Every pair is judged on the probabilities alone, so the
/// result does not depend on the order. `within_s` ≤ 0 keeps everything.
pub(crate) fn one_pick_per_transient<T>(picks: &mut Vec<(Candidate, T)>, within_s: f64) {
    if within_s <= 0.0 {
        return;
    }
    let mut drop = vec![false; picks.len()];
    for (i, (p, _)) in picks.iter().enumerate() {
        if p.phase != Phase::P {
            continue;
        }
        for (j, (s, _)) in picks.iter().enumerate() {
            if s.phase == Phase::S && (s.time - p.time).abs() <= within_s {
                if s.prob > p.prob {
                    drop[i] = true;
                } else {
                    drop[j] = true;
                }
            }
        }
    }
    let mut k = 0;
    picks.retain(|_| {
        k += 1;
        !drop[k - 1]
    });
}

fn run_plan_with(
    plan: &Plan,
    input: &[f32],
    nb: usize,
    w: usize,
    mut visit: impl FnMut(&[f32]),
) -> Result<()> {
    let t = Tensor::from_shape(&[nb, 3, w], input).map_err(model_err)?;
    let out = plan.run(tvec!(t.into_tvalue())).map_err(model_err)?;
    let o = out
        .first()
        .ok_or_else(|| PickerError::Model("the model returned no output".into()))?;
    let view = o.try_as_plain_ram().map_err(model_err)?;
    let v = view.as_slice::<f32>().map_err(model_err)?;
    if v.len() != nb * 3 * w {
        return Err(PickerError::Model(format!(
            "output has {} values, want {}",
            v.len(),
            nb * 3 * w
        )));
    }
    visit(v);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_starts_match_gdms_eq() {
        let path = crate::dsp::tests::fixture("go/window_starts.json");
        let cases: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("json");
        for c in cases.as_array().expect("array") {
            let n = c["N"].as_u64().expect("N") as usize;
            let w = c["W"].as_u64().expect("W") as usize;
            let o = c["Overlap"].as_u64().expect("Overlap") as usize;
            let want: Vec<usize> = c["Starts"]
                .as_array()
                .expect("Starts")
                .iter()
                .map(|v| v.as_u64().expect("start") as usize)
                .collect();
            assert_eq!(window_starts(n, w, o), want, "n {n} w {w} overlap {o}");
        }
        assert!(window_starts(10, 0, 0).is_empty());
        assert!(window_starts(10, 5, 5).is_empty());
    }

    #[test]
    fn weight_from_probability() {
        let c = PhaseNetConfig::default();
        assert_eq!(c.weight_for(0.95), 0);
        assert_eq!(c.weight_for(0.9), 0);
        assert_eq!(c.weight_for(0.89), 1);
        assert_eq!(c.weight_for(0.75), 1);
        assert_eq!(c.weight_for(0.6), 2);
        assert_eq!(c.weight_for(0.5), 2);
        assert_eq!(c.weight_for(0.49), 3);
        assert_eq!(c.weight_for(f64::NAN), 3);
    }

    type Mutator = Box<dyn Fn(&mut PhaseNetConfig)>;

    #[test]
    fn config_validation() {
        let ok = PhaseNetConfig::default();
        assert!(ok.validate(3001).is_ok());
        let cases: Vec<Mutator> = vec![
            Box::new(|c| c.p_threshold = 0.0),
            Box::new(|c| c.s_threshold = 1.5),
            Box::new(|c| c.p_threshold = f64::NAN),
            Box::new(|c| c.min_snr = -1.0),
            Box::new(|c| c.min_snr = f64::INFINITY),
            Box::new(|c| c.s_near_p_s = f64::NAN),
            Box::new(|c| c.high_pass_hz = -1.0),
            Box::new(|c| c.high_pass_hz = 50.0),
            Box::new(|c| c.batch_size = 0),
            Box::new(|c| c.blinding = 1500),
            Box::new(|c| c.overlap = 3001),
            Box::new(|c| c.overlap = 100),
            Box::new(|c| c.weight_probabilities = [0.5, 0.75, 0.9]),
            Box::new(|c| c.weight_probabilities = [1.2, 0.75, 0.5]),
        ];
        for (i, f) in cases.iter().enumerate() {
            let mut c = PhaseNetConfig::default();
            f(&mut c);
            assert!(
                matches!(c.validate(3001), Err(PickerError::InvalidConfig(_))),
                "case {i}"
            );
        }
        let c = PhaseNetConfig {
            high_pass_hz: 0.0,
            overlap: 2501,
            ..Default::default()
        };
        assert!(c.validate(3001).is_ok());
    }

    #[test]
    fn config_serde() {
        let c = PhaseNetConfig {
            stacking: Stacking::Max,
            high_pass_hz: 0.0,
            ..Default::default()
        };
        let s = serde_json::to_string(&c).expect("ser");
        assert!(s.contains("\"max\""));
        let back: PhaseNetConfig = serde_json::from_str(&s).expect("de");
        assert_eq!(back, c);
        let d: PhaseNetConfig = serde_json::from_str("{}").expect("de");
        assert_eq!(d, PhaseNetConfig::default());
        let p: PhaseNetConfig = serde_json::from_str(r#"{"p_threshold":0.6}"#).expect("de");
        assert_eq!(p.p_threshold, 0.6);
        assert_eq!(p.s_threshold, 0.4);
        // A config saved with the removed `edge_s` still reads.
        let old: PhaseNetConfig = serde_json::from_str(r#"{"edge_s":2.0}"#).expect("de");
        assert_eq!(old, PhaseNetConfig::default());
    }

    #[test]
    fn defaults_are_the_association_thresholds_and_gates() {
        let c = PhaseNetConfig::default();
        assert_eq!((c.p_threshold, c.s_threshold), (0.5, 0.4));
        assert_eq!((c.min_snr, c.s_near_p_s), (2.0, 1.0));
    }

    fn cand(phase: Phase, time: f64, prob: f64) -> (Candidate, ()) {
        (
            Candidate {
                phase,
                time,
                prob,
                uncertainty: 0.1,
            },
            (),
        )
    }

    #[test]
    fn the_snr_gate_drops_an_arrival_at_1_5_and_keeps_one_at_3() {
        // Two P arrivals of the SNR test record, one per segment, read at
        // SNR 1.5 and 3: only the second passes the default gate of 2, and it
        // carries its SNR. With the gate off both stay.
        let seg = |snr: f64| {
            let z = crate::snr::tests::arrival(snr);
            Segment3 {
                offset: 0,
                start: 0.0,
                n: z.clone(),
                e: z.clone(),
                z,
            }
        };
        let p = |time| Candidate {
            phase: Phase::P,
            time,
            prob: 0.9,
            uncertainty: 0.05,
        };
        let c = PhaseNetConfig::default();
        let weak = gate(
            vec![p(30.0)],
            &seg(1.5),
            100.0,
            Horizontals::Both,
            c.min_snr,
            1.0,
        );
        assert!(weak.is_empty(), "{weak:?}");
        let strong = gate(
            vec![p(30.0)],
            &seg(3.0),
            100.0,
            Horizontals::Both,
            c.min_snr,
            1.0,
        );
        assert_eq!(strong.len(), 1);
        let snr = strong[0].1.expect("snr");
        assert!((snr - 3.0).abs() < 0.06, "{snr}");
        let off = gate(vec![p(30.0)], &seg(1.5), 100.0, Horizontals::Both, 0.0, 1.0);
        assert_eq!(off.len(), 1);
        assert!((off[0].1.expect("snr") - 1.5).abs() < 0.03);
        // An SNR that cannot be measured (1 s from the start) fails the gate.
        let edge = gate(vec![p(1.0)], &seg(3.0), 100.0, Horizontals::Both, 2.0, 1.0);
        assert!(edge.is_empty());
    }

    #[test]
    fn an_s_within_a_second_of_a_p_keeps_the_more_probable() {
        let mut v = vec![
            cand(Phase::P, 10.0, 0.6),
            cand(Phase::S, 10.8, 0.9), // beats the P at 10.0
            cand(Phase::P, 20.0, 0.8),
            cand(Phase::S, 19.5, 0.5), // loses to the P at 20.0
            cand(Phase::P, 30.0, 0.7),
            cand(Phase::S, 31.2, 0.95), // 1.2 s away: both stay
            cand(Phase::P, 40.0, 0.7),
            cand(Phase::S, 41.0, 0.7), // exactly 1 s, a tie: the P stays
        ];
        one_pick_per_transient(&mut v, 1.0);
        let got: Vec<(Phase, f64)> = v.iter().map(|(c, _)| (c.phase, c.time)).collect();
        assert_eq!(
            got,
            vec![
                (Phase::S, 10.8),
                (Phase::P, 20.0),
                (Phase::P, 30.0),
                (Phase::S, 31.2),
                (Phase::P, 40.0),
            ]
        );
        // Order does not matter.
        let mut r = vec![
            cand(Phase::S, 10.8, 0.9),
            cand(Phase::P, 10.0, 0.6),
            cand(Phase::S, 9.5, 0.3),
        ];
        one_pick_per_transient(&mut r, 1.0);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0.time, 10.8);
        // 0 turns the rule off.
        let mut off = vec![cand(Phase::P, 10.0, 0.6), cand(Phase::S, 10.1, 0.9)];
        one_pick_per_transient(&mut off, 0.0);
        assert_eq!(off.len(), 2);
    }

    #[test]
    fn curves_accessors() {
        let c = Curves {
            start: 10.0,
            rate: 100.0,
            p: vec![0.0; 3],
            s: vec![0.0; 3],
        };
        assert_eq!(c.len(), 3);
        assert!(!c.is_empty());
        assert!((c.time_at(2) - 10.02).abs() < 1e-12);
    }
}
