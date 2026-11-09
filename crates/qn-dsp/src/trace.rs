//! [`Trace`]-level wrappers: each converts the `f32` samples to `f64`, runs
//! the slice routine and returns a new trace with the same id and timing
//! (`start` moves only where the routine changes it). Gaps (`NaN` samples)
//! are honoured where the routine allows: filtering and baseline removal work
//! per finite run; routines that need a gap-free record return an error.

use crate::butter::Sos;
use crate::calculus::{cumulative_trapezoid, differentiate};
use crate::detrend::{Detrend, detrend};
use crate::error::Result;
use crate::filter::{for_each_finite_run, sosfilt_gappy, sosfiltfilt_gappy};
use crate::resample::resample;
use crate::response::{GroundMotion, RemoveResponseOptions, remove_response, remove_sensitivity};
use crate::spectrum::{Spectrogram, SpectrogramConfig, spectrogram};
use crate::window::{TaperKind, taper};
use crate::wood_anderson::{WoodAnderson, wood_anderson_mm};
use qn_core::{Paz, Trace};

fn with_data(tr: &Trace, data: Vec<f64>) -> Trace {
    Trace::new(
        tr.nslc.clone(),
        tr.start,
        tr.rate,
        data.into_iter().map(|v| v as f32).collect(),
    )
}

/// Signal processing on a [`Trace`], returning new traces.
pub trait TraceDsp {
    /// Baseline removed over all finite samples (gaps stay `NaN`).
    fn detrended(&self, kind: Detrend) -> Trace;
    /// Both ends tapered as [`taper`] (ObsPy `Trace.taper`).
    fn tapered(&self, max_fraction: f64, kind: TaperKind) -> Trace;
    /// Filtered through `sos`, causally or zero-phase, each finite run on its
    /// own ([`sosfilt_gappy`], [`sosfiltfilt_gappy`]).
    fn filtered(&self, sos: &[Sos], zero_phase: bool) -> Trace;
    /// Cumulative trapezoidal integral of each finite run (starting at 0).
    fn integrated(&self) -> Trace;
    /// Central-difference derivative of each finite run.
    fn differentiated(&self) -> Trace;
    /// Resampled to `fs_out` with gdms-eq's resampler ([`resample`]); the
    /// start time is kept. A gap poisons the samples whose kernels reach it.
    fn resampled(&self, fs_out: f64) -> Trace;
    /// Response removed ([`remove_response`]); errors on gaps.
    fn response_removed(&self, paz: &Paz, opts: &RemoveResponseOptions) -> Result<Trace>;
    /// Counts divided by a scalar sensitivity ([`remove_sensitivity`]).
    fn sensitivity_removed(&self, sensitivity: f64) -> Result<Trace>;
    /// Wood-Anderson seismogram in mm from a trace in ground units
    /// ([`wood_anderson_mm`]); errors on gaps.
    fn wood_anderson_mm(&self, input: GroundMotion, wa: &WoodAnderson) -> Result<Trace>;
    /// Spectrogram with times in epoch seconds ([`spectrogram`]); errors on gaps.
    fn spectrogram(&self, cfg: &SpectrogramConfig) -> Result<Spectrogram>;
}

impl TraceDsp for Trace {
    fn detrended(&self, kind: Detrend) -> Trace {
        let mut x = self.to_f64();
        detrend(&mut x, kind);
        with_data(self, x)
    }

    fn tapered(&self, max_fraction: f64, kind: TaperKind) -> Trace {
        let mut x = self.to_f64();
        taper(&mut x, max_fraction, kind);
        with_data(self, x)
    }

    fn filtered(&self, sos: &[Sos], zero_phase: bool) -> Trace {
        let mut x = self.to_f64();
        if zero_phase {
            sosfiltfilt_gappy(sos, &mut x);
        } else {
            sosfilt_gappy(sos, &mut x);
        }
        with_data(self, x)
    }

    fn integrated(&self) -> Trace {
        let mut x = self.to_f64();
        let dt = self.delta();
        for_each_finite_run(&mut x, |r| {
            let y = cumulative_trapezoid(r, dt);
            r.copy_from_slice(&y);
        });
        with_data(self, x)
    }

    fn differentiated(&self) -> Trace {
        let mut x = self.to_f64();
        let dt = self.delta();
        for_each_finite_run(&mut x, |r| {
            let y = differentiate(r, dt);
            r.copy_from_slice(&y);
        });
        with_data(self, x)
    }

    fn resampled(&self, fs_out: f64) -> Trace {
        let y = resample(&self.to_f64(), self.rate, fs_out);
        Trace::new(
            self.nslc.clone(),
            self.start,
            fs_out,
            y.into_iter().map(|v| v as f32).collect(),
        )
    }

    fn response_removed(&self, paz: &Paz, opts: &RemoveResponseOptions) -> Result<Trace> {
        Ok(with_data(
            self,
            remove_response(&self.to_f64(), self.rate, paz, opts)?,
        ))
    }

    fn sensitivity_removed(&self, sensitivity: f64) -> Result<Trace> {
        let mut x = self.to_f64();
        remove_sensitivity(&mut x, sensitivity)?;
        Ok(with_data(self, x))
    }

    fn wood_anderson_mm(&self, input: GroundMotion, wa: &WoodAnderson) -> Result<Trace> {
        Ok(with_data(
            self,
            wood_anderson_mm(&self.to_f64(), self.rate, input, wa)?,
        ))
    }

    fn spectrogram(&self, cfg: &SpectrogramConfig) -> Result<Spectrogram> {
        spectrogram(&self.to_f64(), self.start, self.rate, cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::butter::{Band, butter};
    use qn_core::Nslc;

    fn tr(data: Vec<f32>) -> Trace {
        Trace::new(Nslc::new("TW", "NACB", "", "HHZ"), 100.0, 50.0, data)
    }

    #[test]
    fn wrappers_keep_identity_and_gaps() {
        let mut d: Vec<f32> = (0..500).map(|i| (i as f32 * 0.1).sin() + 1.0).collect();
        d[200] = f32::NAN;
        let t = tr(d);
        let sos = butter(2, Band::Highpass(1.0), 50.0).unwrap();
        for out in [
            t.detrended(Detrend::Linear),
            t.tapered(0.05, TaperKind::Hann),
            t.filtered(&sos, false),
            t.filtered(&sos, true),
            t.integrated(),
            t.differentiated(),
        ] {
            assert_eq!(out.nslc, t.nslc);
            assert_eq!(out.start, t.start);
            assert_eq!(out.rate, t.rate);
            assert_eq!(out.len(), t.len());
            assert!(out.data[200].is_nan());
            assert!(out.data[100].is_finite() && out.data[300].is_finite());
        }
        assert_eq!(t.integrated().data[201], 0.0);
        assert!(
            t.response_removed(&wa_paz(), &RemoveResponseOptions::default())
                .is_err()
        );
        assert!(
            t.wood_anderson_mm(GroundMotion::Velocity, &WoodAnderson::default())
                .is_err()
        );
        assert!(t.spectrogram(&SpectrogramConfig::default()).is_err());
        let r = t.resampled(100.0);
        assert_eq!(r.rate, 100.0);
        assert_eq!(r.len(), 999);
    }

    fn wa_paz() -> Paz {
        crate::wood_anderson::wood_anderson_paz(&WoodAnderson::default())
    }

    #[test]
    fn gap_free_wrappers() {
        let t = tr((0..1000).map(|i| (i as f32 * 0.3).sin() * 1000.0).collect());
        let s = t.sensitivity_removed(1000.0).unwrap();
        assert!((s.data[10] - t.data[10] / 1000.0).abs() < 1e-6);
        assert!(t.sensitivity_removed(0.0).is_err());
        let sg = t
            .spectrogram(&SpectrogramConfig {
                nperseg: 100,
                noverlap: 50,
                ..Default::default()
            })
            .unwrap();
        assert!((sg.t0 - 101.0).abs() < 1e-12);
        let wa = t
            .wood_anderson_mm(GroundMotion::Velocity, &WoodAnderson::default())
            .unwrap();
        assert_eq!(wa.len(), 1000);
        let mut p = wa_paz();
        p.input_units = qn_core::ResponseUnits::Velocity;
        let r = t
            .response_removed(&p, &RemoveResponseOptions::default())
            .unwrap();
        assert_eq!(r.len(), 1000);
    }
}
