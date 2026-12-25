//! Amplitude scaling: the value range a channel's panel shows.

/// Smallest half range used when the data are flat, relative to |centre|.
const FLAT_REL: f64 = 1e-6;

/// Centre and half range of a panel that fits `lo..=hi`. Flat data get a tiny
/// range, so they draw as a centred line; without a finite range the panel is
/// a unit about 0.
pub fn fit_range(lo: f32, hi: f32) -> (f64, f64) {
    if !(lo.is_finite() && hi.is_finite()) {
        return (0.0, 1.0);
    }
    let (lo, hi) = (f64::from(lo.min(hi)), f64::from(lo.max(hi)));
    let (center, half) = (0.5 * (lo + hi), 0.5 * (hi - lo));
    let least = center.abs() * FLAT_REL;
    if half >= least.max(f64::MIN_POSITIVE.sqrt()) {
        (center, half)
    } else if center == 0.0 {
        (center, 1.0)
    } else {
        (center, least)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_fitted_and_flat_data_get_a_centred_line() {
        assert_eq!(fit_range(-2.0, 6.0), (2.0, 4.0));
        assert_eq!(fit_range(6.0, -2.0), (2.0, 4.0), "either order");
        // A small signal riding on a large offset keeps its own range.
        assert_eq!(fit_range(1e6 - 100.0, 1e6 + 100.0), (1e6, 100.0));
        assert_eq!(fit_range(5.0, 5.0), (5.0, 5.0 * FLAT_REL));
        assert_eq!(fit_range(-5.0, -5.0), (-5.0, 5.0 * FLAT_REL));
        assert_eq!(fit_range(0.0, 0.0), (0.0, 1.0));
        assert_eq!(fit_range(f32::NAN, 1.0), (0.0, 1.0));
        assert_eq!(fit_range(0.0, f32::INFINITY), (0.0, 1.0));
        assert_eq!(fit_range(f32::MIN, f32::MAX), (0.0, f64::from(f32::MAX)));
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
