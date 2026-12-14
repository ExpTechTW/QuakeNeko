//! Amplitude scaling: how sample values map to vertical pixels within a
//! channel band, plus "nice" amplitude ticks and compact number formatting.

use serde::{Deserialize, Serialize};

/// How a channel's amplitude range is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum AmplitudeScale {
    /// Fit the band to the min…max of the data in view.
    #[default]
    AutoView,
    /// Fit the band to the min…max of all data held.
    AutoAll,
    /// A fixed symmetric range `centre ± half_range` (centre = mean when
    /// demeaning, else 0).
    Fixed { half_range: f32 },
    /// Symmetric about the centre (mean or 0), scaled so the largest
    /// excursion in view touches the band edge.
    Normalized,
}

/// Statistics a scale is computed from (any may be missing for empty data).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScaleInputs {
    /// Min/max of the samples in view.
    pub view_range: Option<(f32, f32)>,
    /// Min/max of all samples held.
    pub all_range: Option<(f32, f32)>,
    /// Mean of the samples in view (used when demeaning).
    pub view_mean: Option<f64>,
}

/// The value → band mapping for one channel: `value` maps to the band centre
/// at `center`, and `center ± half_range` to the band edges (before gain).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmplitudeTransform {
    /// Value drawn at the band centre.
    pub center: f64,
    /// Value distance from the centre to a band edge (after gain), > 0.
    pub half_range: f64,
    /// Flip the sign (positive down).
    pub invert: bool,
}

impl Default for AmplitudeTransform {
    fn default() -> Self {
        Self {
            center: 0.0,
            half_range: 1.0,
            invert: false,
        }
    }
}

/// Smallest half range used when the data are flat, relative to |centre|.
const FLAT_REL: f64 = 1e-6;

impl AmplitudeTransform {
    /// Computes the transform for `scale` from `inputs`. `demean` centres
    /// fixed/normalised scales on the view mean; `gain` (> 0) divides the
    /// half range (2 = twice as tall). Missing data yield a unit range about 0.
    pub fn compute(
        scale: AmplitudeScale,
        inputs: &ScaleInputs,
        demean: bool,
        gain: f32,
        invert: bool,
    ) -> Self {
        let mean = if demean {
            inputs.view_mean.filter(|m| m.is_finite()).unwrap_or(0.0)
        } else {
            0.0
        };
        let fit = |r: Option<(f32, f32)>| -> Option<(f64, f64)> {
            let (lo, hi) = r?;
            if !(lo.is_finite() && hi.is_finite()) {
                return None;
            }
            let (lo, hi) = (lo.min(hi) as f64, lo.max(hi) as f64);
            Some((0.5 * (lo + hi), 0.5 * (hi - lo)))
        };
        let (center, half) = match scale {
            AmplitudeScale::AutoView => fit(inputs.view_range).unwrap_or((mean, 1.0)),
            AmplitudeScale::AutoAll => {
                fit(inputs.all_range.or(inputs.view_range)).unwrap_or((mean, 1.0))
            }
            AmplitudeScale::Fixed { half_range } => (mean, (half_range as f64).abs()),
            AmplitudeScale::Normalized => {
                let half = match inputs.view_range {
                    Some((lo, hi)) if lo.is_finite() && hi.is_finite() => {
                        (lo as f64 - mean).abs().max((hi as f64 - mean).abs())
                    }
                    _ => 1.0,
                };
                (mean, half)
            }
        };
        let mut half = if half.is_finite() { half } else { 1.0 };
        let floor = (center.abs() * FLAT_REL).max(f64::MIN_POSITIVE.sqrt());
        if half < floor {
            // Flat data: give it a tiny range so it draws as a centred line.
            half = if center.abs() > 0.0 {
                center.abs() * FLAT_REL
            } else {
                1.0
            };
        }
        let gain = if gain.is_finite() && gain > 0.0 {
            gain as f64
        } else {
            1.0
        };
        Self {
            center: if center.is_finite() { center } else { 0.0 },
            half_range: half / gain,
            invert,
        }
    }

    /// Pixels per value unit for a band of half-height `half_px` (signed:
    /// negative when inverted, since screen y grows downward).
    pub fn px_per_unit(&self, half_px: f32) -> f64 {
        let s = half_px as f64 / self.half_range;
        if self.invert { -s } else { s }
    }

    /// Screen y of `v` for a band centred at `y_center` with half-height `half_px`.
    pub fn value_to_y(&self, v: f64, y_center: f32, half_px: f32) -> f32 {
        (y_center as f64 - (v - self.center) * self.px_per_unit(half_px)) as f32
    }

    /// Inverse of [`AmplitudeTransform::value_to_y`].
    pub fn y_to_value(&self, y: f32, y_center: f32, half_px: f32) -> f64 {
        self.center + (y_center as f64 - y as f64) / self.px_per_unit(half_px)
    }
}

/// How long a smaller auto-scale must hold before it starts to be adopted.
pub const SHRINK_HOLD_S: f64 = 5.0;
/// Time constant of the ease toward a smaller scale, once the hold has elapsed.
const EASE_TAU_S: f64 = 1.0;
/// A target below `half * SHRINK_RATIO` starts the shrink hold. Anything closer
/// is float noise or stationary jitter and leaves the scale where it is.
const SHRINK_RATIO: f64 = 0.98;

/// An auto-scale remembered across frames.
///
/// The half range grows on the frame the data exceeds it. A smaller range is
/// adopted only after it has stayed smaller for [`SHRINK_HOLD_S`], and then
/// eased in rather than snapped. `now` is any forward-moving clock in seconds.
#[derive(Clone, Copy, Debug)]
pub struct HeldRange {
    center: f64,
    half: f64,
    shrink_since: Option<f64>,
    last_now: Option<f64>,
    seen: bool,
}

impl Default for HeldRange {
    fn default() -> Self {
        Self {
            center: 0.0,
            half: 1.0,
            shrink_since: None,
            last_now: None,
            seen: false,
        }
    }
}

impl HeldRange {
    /// Forgets the held scale so the next [`HeldRange::update`] takes the target.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The scale to draw this frame. Non-finite inputs leave a held scale as it is.
    pub fn update(&mut self, center: f64, half: f64, now: f64) -> (f64, f64) {
        if !(center.is_finite() && half.is_finite() && half > 0.0 && now.is_finite()) {
            return if self.seen {
                (self.center, self.half)
            } else {
                (0.0, 1.0)
            };
        }
        if !self.seen {
            self.seen = true;
            self.center = center;
            self.half = half;
            self.last_now = Some(now);
            return (center, half);
        }
        let prev = self.last_now.unwrap_or(now);
        let dt = (now - prev).clamp(0.0, 1.0);
        self.last_now = Some(now.max(prev));
        if half > self.half {
            self.half = half;
            self.center = center;
            self.shrink_since = None;
            return (self.center, self.half);
        }
        // Keep the held span but pan just enough that the target range stays on
        // the panel: a baseline step or a polarity flip at the same amplitude would
        // otherwise leave the trace off screen (indefinitely inside the 2 % band,
        // or until the shrink hold expires).
        if center - half < self.center - self.half || center + half > self.center + self.half {
            let slack = self.half - half;
            self.center = self.center.clamp(center - slack, center + slack);
        }
        if half < self.half * SHRINK_RATIO {
            match self.shrink_since {
                None => self.shrink_since = Some(now),
                Some(t) if now - t >= SHRINK_HOLD_S => {
                    let k = 1.0 - (-dt / EASE_TAU_S).exp();
                    self.half += (half - self.half) * k;
                    self.center += (center - self.center) * k;
                    if self.half <= half / SHRINK_RATIO {
                        self.half = half;
                        self.center = center;
                        self.shrink_since = None;
                    }
                }
                Some(_) => {}
            }
        } else {
            self.shrink_since = None;
        }
        (self.center, self.half)
    }

    /// Whether a smaller range has held for [`SHRINK_HOLD_S`] and the ease
    /// toward it is still in progress. The clock is the same one passed to
    /// [`HeldRange::update`].
    pub fn wants_ease(&self, now: f64) -> bool {
        self.shrink_since
            .is_some_and(|started| now.is_finite() && now - started >= SHRINK_HOLD_S)
    }
}

/// A 1-2-5 "nice" step for about `max_ticks` intervals over `range`.
pub fn nice_step(range: f64, max_ticks: usize) -> f64 {
    let range = range.abs();
    if !(range > 0.0 && range.is_finite()) || max_ticks == 0 {
        return 1.0;
    }
    let raw = range / max_ticks as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

/// Multiples of a nice step within `[lo, hi]` (at most `max_ticks + 1`).
pub fn nice_ticks(lo: f64, hi: f64, max_ticks: usize) -> Vec<f64> {
    if !(lo.is_finite() && hi.is_finite()) || hi <= lo || max_ticks == 0 {
        return Vec::new();
    }
    let step = nice_step(hi - lo, max_ticks);
    let k0 = (lo / step - 1e-9).ceil() as i64;
    let k1 = (hi / step + 1e-9).floor() as i64;
    (k0..=k1)
        .take(max_ticks * 2 + 2)
        .map(|k| k as f64 * step)
        .collect()
}

/// Compact amplitude text with SI suffixes: `0`, `12.3`, `4.56k`, `1.2M`, `3.4e-6`.
pub fn format_amplitude(v: f64) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    let a = v.abs();
    if a == 0.0 {
        return "0".into();
    }
    let (scaled, suffix) = if a >= 1e9 {
        (v / 1e9, "G")
    } else if a >= 1e6 {
        (v / 1e6, "M")
    } else if a >= 1e3 {
        (v / 1e3, "k")
    } else if a >= 0.01 {
        (v, "")
    } else {
        return format!("{v:.1e}");
    };
    let s = if scaled.abs() >= 100.0 {
        format!("{scaled:.0}")
    } else if scaled.abs() >= 10.0 {
        format!("{scaled:.1}")
    } else {
        format!("{scaled:.2}")
    };
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    };
    format!("{s}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    fn inputs(view: (f32, f32), all: (f32, f32), mean: f64) -> ScaleInputs {
        ScaleInputs {
            view_range: Some(view),
            all_range: Some(all),
            view_mean: Some(mean),
        }
    }

    #[test]
    fn auto_view_fits_range() {
        let t = AmplitudeTransform::compute(
            AmplitudeScale::AutoView,
            &inputs((-2.0, 6.0), (-10.0, 10.0), 1.0),
            false,
            1.0,
            false,
        );
        assert_eq!((t.center, t.half_range), (2.0, 4.0));
        // Band edges map exactly to the data extremes.
        assert_abs_diff_eq!(t.value_to_y(6.0, 50.0, 20.0), 30.0);
        assert_abs_diff_eq!(t.value_to_y(-2.0, 50.0, 20.0), 70.0);
        assert_abs_diff_eq!(t.y_to_value(30.0, 50.0, 20.0), 6.0);
    }

    #[test]
    fn auto_all_uses_full_range_and_falls_back() {
        let t = AmplitudeTransform::compute(
            AmplitudeScale::AutoAll,
            &inputs((-2.0, 6.0), (-10.0, 10.0), 1.0),
            true,
            1.0,
            false,
        );
        assert_eq!((t.center, t.half_range), (0.0, 10.0));
        let only_view = ScaleInputs {
            view_range: Some((0.0, 4.0)),
            ..Default::default()
        };
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoAll, &only_view, false, 1.0, false);
        assert_eq!((t.center, t.half_range), (2.0, 2.0));
    }

    #[test]
    fn fixed_and_normalized_centre_on_mean_when_demeaning() {
        let i = inputs((-2.0, 6.0), (-10.0, 10.0), 1.0);
        let t = AmplitudeTransform::compute(
            AmplitudeScale::Fixed { half_range: 50.0 },
            &i,
            true,
            1.0,
            false,
        );
        assert_eq!((t.center, t.half_range), (1.0, 50.0));
        let t = AmplitudeTransform::compute(
            AmplitudeScale::Fixed { half_range: -50.0 },
            &i,
            false,
            1.0,
            false,
        );
        assert_eq!((t.center, t.half_range), (0.0, 50.0));
        let t = AmplitudeTransform::compute(AmplitudeScale::Normalized, &i, true, 1.0, false);
        assert_eq!((t.center, t.half_range), (1.0, 5.0));
        let t = AmplitudeTransform::compute(AmplitudeScale::Normalized, &i, false, 1.0, false);
        assert_eq!((t.center, t.half_range), (0.0, 6.0));
    }

    #[test]
    fn gain_and_invert() {
        let i = inputs((-4.0, 4.0), (-4.0, 4.0), 0.0);
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoView, &i, false, 2.0, true);
        assert_eq!(t.half_range, 2.0);
        assert!(t.px_per_unit(10.0) < 0.0);
        // Inverted: positive values go down.
        assert_abs_diff_eq!(t.value_to_y(2.0, 0.0, 10.0), 10.0);
        assert_abs_diff_eq!(t.y_to_value(10.0, 0.0, 10.0), 2.0);
        // Bad gains are ignored.
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoView, &i, false, f32::NAN, false);
        assert_eq!(t.half_range, 4.0);
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoView, &i, false, -3.0, false);
        assert_eq!(t.half_range, 4.0);
    }

    #[test]
    fn empty_flat_and_nan_inputs_are_safe() {
        let t = AmplitudeTransform::compute(
            AmplitudeScale::AutoView,
            &ScaleInputs::default(),
            true,
            1.0,
            false,
        );
        assert_eq!((t.center, t.half_range), (0.0, 1.0));
        let flat = ScaleInputs {
            view_range: Some((5.0, 5.0)),
            ..Default::default()
        };
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoView, &flat, false, 1.0, false);
        assert_eq!(t.center, 5.0);
        assert!(t.half_range > 0.0 && t.half_range <= 0.01);
        // A small signal riding on a large offset keeps its own range.
        let offset = ScaleInputs {
            view_range: Some((1e6 - 100.0, 1e6 + 100.0)),
            ..Default::default()
        };
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoView, &offset, false, 1.0, false);
        assert_eq!(t.half_range, 100.0);
        let zero = ScaleInputs {
            view_range: Some((0.0, 0.0)),
            ..Default::default()
        };
        let t = AmplitudeTransform::compute(AmplitudeScale::Normalized, &zero, false, 1.0, false);
        assert_eq!(t.half_range, 1.0);
        let nan = ScaleInputs {
            view_range: Some((f32::NAN, 1.0)),
            view_mean: Some(f64::NAN),
            all_range: None,
        };
        let t = AmplitudeTransform::compute(AmplitudeScale::AutoView, &nan, true, 1.0, false);
        assert_eq!((t.center, t.half_range), (0.0, 1.0));
        assert!(t.value_to_y(1e30, 0.0, 10.0).is_finite());
        assert_eq!(AmplitudeTransform::default().half_range, 1.0);
    }

    #[test]
    fn nice_steps() {
        assert_eq!(nice_step(10.0, 5), 2.0);
        assert_eq!(nice_step(100.0, 4), 50.0);
        assert_eq!(nice_step(0.3, 3), 0.1);
        assert_abs_diff_eq!(nice_step(7.0, 1), 10.0);
        assert_eq!(nice_step(0.0, 5), 1.0);
        assert_eq!(nice_step(f64::NAN, 5), 1.0);
        assert_eq!(nice_step(5.0, 0), 1.0);
    }

    #[test]
    fn nice_tick_values() {
        assert_eq!(nice_ticks(-1.0, 1.0, 4), vec![-1.0, -0.5, 0.0, 0.5, 1.0]);
        assert_eq!(nice_ticks(3.0, 17.0, 3), vec![5.0, 10.0, 15.0]);
        assert!(nice_ticks(1.0, 1.0, 4).is_empty());
        assert!(nice_ticks(f64::NAN, 1.0, 4).is_empty());
        assert!(nice_ticks(0.0, 1.0, 0).is_empty());
    }

    #[test]
    fn amplitude_formatting() {
        assert_eq!(format_amplitude(0.0), "0");
        assert_eq!(format_amplitude(12.34), "12.3");
        assert_eq!(format_amplitude(1.5), "1.5");
        assert_eq!(format_amplitude(-4560.0), "-4.56k");
        assert_eq!(format_amplitude(1_200_000.0), "1.2M");
        assert_eq!(format_amplitude(250.0), "250");
        assert_eq!(format_amplitude(3.4e9), "3.4G");
        assert_eq!(format_amplitude(3.4e-6), "3.4e-6");
        assert_eq!(format_amplitude(f64::NAN), "—");
    }

    #[test]
    fn held_range_grows_immediately_and_shrinks_after_five_seconds() {
        let mut h = HeldRange::default();
        let (c, half) = h.update(0.0, 10.0, 0.0);
        assert_eq!((c, half), (0.0, 10.0));
        // A spike is taken on the same frame.
        assert_eq!(h.update(1.0, 40.0, 0.1).1, 40.0);
        // The quiet range is ignored until it has held for 5 s (from t = 1).
        assert_eq!(h.update(0.0, 10.0, 1.0).1, 40.0);
        assert_eq!(h.update(0.0, 10.0, 5.9).1, 40.0);
        let eased = h.update(0.0, 10.0, 6.0).1;
        assert!(eased < 40.0 && eased > 10.0, "{eased}");
        // Another second of easing moves further, without snapping to the target.
        let mid = h.update(0.0, 10.0, 7.0).1;
        assert!(mid < eased && mid > 10.0, "{mid}");
        // Stationary jitter inside 2% does not move the scale.
        let mut steady = HeldRange::default();
        steady.update(0.0, 100.0, 0.0);
        for i in 1..120 {
            let target = 100.0 - (i % 3) as f64;
            let got = steady.update(0.0, target, i as f64 * 0.05).1;
            assert_eq!(got, 100.0, "frame {i}");
        }
        steady.reset();
        assert_eq!(steady.update(2.0, 4.0, 50.0), (2.0, 4.0));
    }

    #[test]
    fn held_range_pans_to_keep_a_shifted_target_on_screen() {
        // Same amplitude, baseline stepped up: the span holds, the centre pans.
        let mut h = HeldRange::default();
        h.update(0.0, 100.0, 0.0);
        let (c, half) = h.update(150.0, 99.0, 0.1);
        assert_eq!(half, 100.0);
        assert!(c - half <= 150.0 - 99.0 && c + half >= 150.0 + 99.0, "{c}");
        assert_eq!(c, 149.0, "pans by the minimum");
        // A much smaller target that moved out of view during the shrink hold
        // is brought back on screen at once, before the hold expires.
        let mut q = HeldRange::default();
        q.update(0.0, 100.0, 0.0);
        let (c, half) = q.update(500.0, 10.0, 1.0);
        assert_eq!(half, 100.0, "still held");
        assert!(c - half <= 490.0 && c + half >= 510.0, "{c}");
        // A target already inside the held range does not move it.
        let mut s = HeldRange::default();
        s.update(0.0, 100.0, 0.0);
        assert_eq!(s.update(20.0, 50.0, 0.1), (0.0, 100.0));
    }
}
