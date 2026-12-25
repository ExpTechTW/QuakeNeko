//! The shared time axis: the visible time window, calendar times, and "nice"
//! ticks from milliseconds to decades.
//!
//! All times are [`Epoch`] (`f64` UTC seconds). The display zone is a fixed
//! offset from UTC (no DST rules): ticks and labels are aligned in *local*
//! time, i.e. `t + offset`.

use qn_core::Epoch;
use qn_core::time::{civil_from_days, days_from_civil};
use serde::{Deserialize, Serialize};

const DAY: f64 = 86_400.0;
const WEEK: f64 = 7.0 * DAY;
/// Epoch day 4 (1970-01-05) was a Monday.
const MONDAY_PHASE: f64 = 4.0 * DAY;

// ---------------------------------------------------------------------------
// TimeView / limits
// ---------------------------------------------------------------------------

/// The visible time window `[t0, t1]` (always `t1 > t0`, both finite).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimeView {
    pub t0: Epoch,
    pub t1: Epoch,
}

impl Default for TimeView {
    fn default() -> Self {
        Self { t0: 0.0, t1: 60.0 }
    }
}

/// Bounds a [`TimeView`] may be zoomed and panned within.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewLimits {
    /// Smallest allowed span, seconds.
    pub min_span: f64,
    /// Largest allowed span, seconds.
    pub max_span: f64,
    /// Optional hard bounds the view must stay inside.
    pub bounds: Option<(Epoch, Epoch)>,
}

impl Default for ViewLimits {
    fn default() -> Self {
        Self {
            min_span: 0.01,
            max_span: 400.0 * DAY,
            bounds: None,
        }
    }
}

impl TimeView {
    /// A view over `[a, b]` (in either order). Degenerate or non-finite input
    /// is repaired: a zero span becomes 1 s around the point, non-finite
    /// values fall back to the default `[0, 60]`.
    pub fn new(a: Epoch, b: Epoch) -> Self {
        if !a.is_finite() || !b.is_finite() {
            return Self::default();
        }
        let (t0, t1) = if a <= b { (a, b) } else { (b, a) };
        if t1 - t0 <= 0.0 {
            return Self {
                t0: t0 - 0.5,
                t1: t0 + 0.5,
            };
        }
        Self { t0, t1 }
    }

    /// `t1 - t0`.
    pub fn span(&self) -> f64 {
        self.t1 - self.t0
    }

    /// Midpoint of the window.
    pub fn center(&self) -> Epoch {
        0.5 * (self.t0 + self.t1)
    }

    /// Whether `t` lies within `[t0, t1]`.
    pub fn contains(&self, t: Epoch) -> bool {
        t >= self.t0 && t <= self.t1
    }

    /// Whether `[a, b]` overlaps the window.
    pub fn overlaps(&self, a: Epoch, b: Epoch) -> bool {
        a <= self.t1 && b >= self.t0
    }

    /// Fraction `0..=1` of `t` across the window (unclamped).
    pub fn fraction(&self, t: Epoch) -> f64 {
        (t - self.t0) / self.span()
    }

    /// Zooms by `factor` (> 1 zooms in) keeping `anchor` at the same relative
    /// position, then applies `limits`. Non-finite or non-positive factors
    /// leave the view unchanged.
    pub fn zoom_about(&self, anchor: Epoch, factor: f64, limits: &ViewLimits) -> Self {
        if !factor.is_finite() || factor <= 0.0 || !anchor.is_finite() {
            return *self;
        }
        let span = self.span();
        let new_span = clamp_span(span / factor, limits);
        let s = new_span / span;
        let t0 = anchor - (anchor - self.t0) * s;
        Self {
            t0,
            t1: t0 + new_span,
        }
        .clamped(limits)
    }

    /// Shifts by `dt` seconds (positive = later), then applies bounds.
    pub fn pan(&self, dt: f64, limits: &ViewLimits) -> Self {
        if !dt.is_finite() {
            return *self;
        }
        Self {
            t0: self.t0 + dt,
            t1: self.t1 + dt,
        }
        .clamped(limits)
    }

    /// The view with its span clamped (about the centre) and shifted inside
    /// `limits.bounds` when given.
    pub fn clamped(&self, limits: &ViewLimits) -> Self {
        let v = Self::new(self.t0, self.t1);
        let mut span = v.span();
        let clamped = clamp_span(span, limits);
        let (mut t0, mut t1) = (v.t0, v.t1);
        if clamped != span {
            let c = v.center();
            span = clamped;
            t0 = c - 0.5 * span;
            t1 = c + 0.5 * span;
        }
        if let Some((lo, hi)) = limits.bounds
            && lo.is_finite()
            && hi.is_finite()
            && hi > lo
        {
            if span >= hi - lo {
                return Self { t0: lo, t1: hi };
            }
            if t0 < lo {
                t1 += lo - t0;
                t0 = lo;
            }
            if t1 > hi {
                t0 -= t1 - hi;
                t1 = hi;
            }
        }
        Self { t0, t1 }
    }
}

fn clamp_span(span: f64, limits: &ViewLimits) -> f64 {
    let lo = limits.min_span.max(1e-9);
    let hi = limits.max_span.max(lo);
    if span.is_finite() {
        span.clamp(lo, hi)
    } else {
        hi
    }
}

// ---------------------------------------------------------------------------
// Calendar
// ---------------------------------------------------------------------------

/// A broken-down calendar time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Fraction of the second in units of `10^-decimals`.
    pub frac: u64,
    /// Number of decimal digits in `frac`.
    pub decimals: u32,
}

impl CivilTime {
    /// Breaks down *local* seconds (already offset) rounded to `decimals`
    /// (0–9) fractional digits. Returns `None` for non-finite or absurdly
    /// large input.
    pub fn from_local(local: f64, decimals: u32) -> Option<Self> {
        let decimals = decimals.min(9);
        let scale = 10u64.pow(decimals);
        let units = (local * scale as f64).round();
        if !units.is_finite() || units.abs() > 9.0e18 {
            return None;
        }
        let units = units as i64;
        let secs = units.div_euclid(scale as i64);
        let frac = units.rem_euclid(scale as i64) as u64;
        let days = secs.div_euclid(86_400);
        let sod = secs.rem_euclid(86_400) as u32;
        let (year, month, day) = civil_from_days(days);
        Some(Self {
            year,
            month,
            day,
            hour: sod / 3600,
            minute: (sod % 3600) / 60,
            second: sod % 60,
            frac,
            decimals,
        })
    }

    /// `HH:MM:SS` plus `.fff…` when `decimals > 0`.
    pub fn time(&self) -> String {
        let mut s = format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second);
        if self.decimals > 0 {
            s.push_str(&format!(".{:0w$}", self.frac, w = self.decimals as usize));
        }
        s
    }
}

// ---------------------------------------------------------------------------
// Ticks
// ---------------------------------------------------------------------------

/// The spacing of a tick series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TickStep {
    /// A fixed number of seconds (milliseconds through weeks).
    Seconds(f64),
    /// Calendar months (aligned to the 1st, month index divisible by n).
    Months(u32),
    /// Calendar years (aligned to Jan 1, year divisible by n).
    Years(u32),
}

impl TickStep {
    /// Approximate length in seconds (months = 30.44 d, years = 365.25 d).
    pub fn approx_seconds(self) -> f64 {
        match self {
            TickStep::Seconds(s) => s,
            TickStep::Months(n) => n as f64 * 30.436_875 * DAY,
            TickStep::Years(n) => n as f64 * 365.2425 * DAY,
        }
    }

    /// Fractional digits needed to label ticks at this step (0 for ≥ 1 s).
    pub fn decimals(self) -> u32 {
        match self {
            TickStep::Seconds(s) if s < 1.0 && s > 0.0 => {
                let d = (-s.log10() - 1e-9).ceil();
                d.clamp(0.0, 9.0) as u32
            }
            _ => 0,
        }
    }
}

/// Smallest distance between major ticks, px.
const MIN_MAJOR_PX: f64 = 70.0;
/// Smallest distance between minor ticks, px; a denser minor series is dropped.
const MIN_MINOR_PX: f64 = 7.0;
/// Estimated width of one label character (monospace), px.
const LABEL_CHAR_PX: f64 = 7.0;
/// Empty space between two labels, px.
const LABEL_GAP_PX: f64 = 18.0;

/// One tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub t: Epoch,
    pub major: bool,
    /// Label (major ticks only).
    pub label: Option<String>,
}

/// (major, minor) step ladder, ascending.
const LADDER: &[(TickStep, TickStep)] = {
    use TickStep::{Months as M, Seconds as S, Years as Y};
    &[
        (S(0.001), S(0.0002)),
        (S(0.002), S(0.0005)),
        (S(0.005), S(0.001)),
        (S(0.01), S(0.002)),
        (S(0.02), S(0.005)),
        (S(0.05), S(0.01)),
        (S(0.1), S(0.02)),
        (S(0.2), S(0.05)),
        (S(0.5), S(0.1)),
        (S(1.0), S(0.2)),
        (S(2.0), S(0.5)),
        (S(5.0), S(1.0)),
        (S(10.0), S(2.0)),
        (S(15.0), S(5.0)),
        (S(30.0), S(5.0)),
        (S(60.0), S(10.0)),
        (S(120.0), S(30.0)),
        (S(300.0), S(60.0)),
        (S(600.0), S(120.0)),
        (S(900.0), S(300.0)),
        (S(1800.0), S(300.0)),
        (S(3600.0), S(600.0)),
        (S(7200.0), S(1800.0)),
        (S(10_800.0), S(3600.0)),
        (S(21_600.0), S(3600.0)),
        (S(43_200.0), S(10_800.0)),
        (S(DAY), S(21_600.0)),
        (S(2.0 * DAY), S(43_200.0)),
        (S(WEEK), S(DAY)),
        (M(1), S(DAY)),
        (M(3), M(1)),
        (M(6), M(1)),
        (Y(1), M(1)),
        (Y(2), M(6)),
        (Y(5), Y(1)),
        (Y(10), Y(2)),
        (Y(20), Y(5)),
        (Y(50), Y(10)),
        (Y(100), Y(20)),
    ]
};

/// Hard cap on ticks generated for one series (guards absurd inputs).
const MAX_TICKS: usize = 20_000;

/// The ticks of `view` spread over `width_px` pixels, aligned `utc_offset_s`
/// east of UTC and sorted by time; a time both major and minor is one major
/// tick. Empty for a non-finite view or non-positive width.
///
/// Labels are `HH:MM:SS`, with decimals below a second, and dates from a day
/// up. Midnight is a clock time like any other: the page writes the date on a
/// row of its own (docs/CHARTS.md 2.3).
pub fn time_ticks(view: &TimeView, width_px: f32, utc_offset_s: i32) -> Vec<Tick> {
    let span = view.span();
    if !span.is_finite()
        || span <= 0.0
        || !view.t0.is_finite()
        || !width_px.is_finite()
        || width_px <= 0.0
    {
        return Vec::new();
    }
    let offset = f64::from(utc_offset_s);
    let (major, minor) = tick_steps(view, width_px, offset);
    let majors = tick_times(view, major, offset);
    let mut ticks: Vec<Tick> = majors
        .iter()
        .map(|&t| Tick {
            t,
            major: true,
            label: Some(label_for(t, major, offset)),
        })
        .collect();
    if let Some(minor) = minor {
        let tol = minor.approx_seconds() * 1e-3;
        for t in tick_times(view, minor, offset) {
            if nearest_dist(&majors, t) >= tol {
                ticks.push(Tick {
                    t,
                    major: false,
                    label: None,
                });
            }
        }
        ticks.sort_by(|a, b| a.t.total_cmp(&b.t));
    }
    ticks
}

/// The major and minor step of a view: the smallest major step at least
/// [`MIN_MAJOR_PX`] wide with room for its label, and its minor step when that
/// is at least [`MIN_MINOR_PX`] wide.
fn tick_steps(view: &TimeView, width_px: f32, offset: f64) -> (TickStep, Option<TickStep>) {
    let px_per_sec = f64::from(width_px) / view.span();
    let px = |step: TickStep| step.approx_seconds() * px_per_sec;
    let label_px = |step| {
        label_for(view.t0, step, offset).chars().count() as f64 * LABEL_CHAR_PX + LABEL_GAP_PX
    };
    let (major, minor) = LADDER
        .iter()
        .copied()
        .find(|&(major, _)| px(major) >= MIN_MAJOR_PX && px(major) >= label_px(major))
        .unwrap_or(LADDER[LADDER.len() - 1]);
    (major, (px(minor) >= MIN_MINOR_PX).then_some(minor))
}

fn nearest_dist(sorted: &[f64], t: f64) -> f64 {
    let i = sorted.partition_point(|&m| m < t);
    let mut d = f64::INFINITY;
    if i < sorted.len() {
        d = d.min((sorted[i] - t).abs());
    }
    if i > 0 {
        d = d.min((sorted[i - 1] - t).abs());
    }
    d
}

/// Tick instants of one series within `view` (inclusive), ascending.
fn tick_times(view: &TimeView, step: TickStep, offset: f64) -> Vec<Epoch> {
    let mut out = Vec::new();
    match step {
        TickStep::Seconds(s) => {
            // t = base + k * s, weeks counted from a Monday.
            let phase = if s == WEEK { MONDAY_PHASE } else { 0.0 };
            let base = phase - offset;
            let k0 = ((view.t0 - base) / s - 1e-9).ceil();
            let k1 = ((view.t1 - base) / s + 1e-9).floor();
            if !(k0.is_finite() && k1.is_finite()) || k1 - k0 > MAX_TICKS as f64 {
                return out;
            }
            let mut k = k0;
            while k <= k1 {
                out.push(base + k * s);
                k += 1.0;
            }
        }
        TickStep::Months(n) | TickStep::Years(n) => {
            let n = n.max(1) as i64;
            let months_per = if matches!(step, TickStep::Years(_)) {
                12 * n
            } else {
                n
            };
            let Some(c0) = CivilTime::from_local(view.t0 + offset, 0) else {
                return out;
            };
            let mut m = (c0.year * 12 + c0.month as i64 - 1).div_euclid(months_per) * months_per;
            loop {
                let (y, mo) = (m.div_euclid(12), m.rem_euclid(12) as u32 + 1);
                let t = days_from_civil(y, mo, 1) as f64 * DAY - offset;
                if t > view.t1 || out.len() > MAX_TICKS {
                    break;
                }
                if t >= view.t0 {
                    out.push(t);
                }
                m += months_per;
            }
        }
    }
    out.retain(|t| *t <= view.t1 + 1e-6);
    out
}

/// The label of a major tick at `t` for a series with `step`.
fn label_for(t: Epoch, step: TickStep, offset: f64) -> String {
    let Some(c) = CivilTime::from_local(t + offset, step.decimals()) else {
        return "—".into();
    };
    match step {
        TickStep::Years(_) => format!("{:04}", c.year),
        TickStep::Months(_) => format!("{:04}-{:02}", c.year, c.month),
        TickStep::Seconds(s) if s >= DAY => format!("{:02}-{:02}", c.month, c.day),
        TickStep::Seconds(_) => c.time(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;
    use qn_core::time::from_ymdhms;

    fn view(a: f64, b: f64) -> TimeView {
        TimeView::new(a, b)
    }

    #[test]
    fn view_new_repairs_input() {
        assert_eq!(view(10.0, 5.0), TimeView { t0: 5.0, t1: 10.0 });
        assert_eq!(view(3.0, 3.0), TimeView { t0: 2.5, t1: 3.5 });
        assert_eq!(view(f64::NAN, 3.0), TimeView::default());
        let v = view(0.0, 10.0);
        assert_eq!(v.span(), 10.0);
        assert_eq!(v.center(), 5.0);
        assert!(v.contains(10.0) && !v.contains(10.1));
        assert!(v.overlaps(-5.0, 0.0) && !v.overlaps(10.5, 11.0));
        assert_eq!(v.fraction(2.5), 0.25);
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let lim = ViewLimits::default();
        let v = view(0.0, 100.0);
        let z = v.zoom_about(25.0, 2.0, &lim);
        assert_abs_diff_eq!(z.span(), 50.0);
        assert_abs_diff_eq!(z.fraction(25.0), v.fraction(25.0), epsilon = 1e-12);
        let out = z.zoom_about(25.0, 0.5, &lim);
        assert_abs_diff_eq!(out.t0, 0.0, epsilon = 1e-9);
        assert_abs_diff_eq!(out.t1, 100.0, epsilon = 1e-9);
        // Bad factors are ignored.
        assert_eq!(v.zoom_about(25.0, f64::NAN, &lim), v);
        assert_eq!(v.zoom_about(25.0, 0.0, &lim), v);
        assert_eq!(v.zoom_about(f64::INFINITY, 2.0, &lim), v);
    }

    #[test]
    fn zoom_respects_span_limits() {
        let lim = ViewLimits {
            min_span: 1.0,
            max_span: 1000.0,
            bounds: None,
        };
        let v = view(0.0, 10.0);
        let z = v.zoom_about(0.0, 1e6, &lim);
        assert_abs_diff_eq!(z.span(), 1.0);
        assert_abs_diff_eq!(z.t0, 0.0); // anchor at the left edge stays put
        let z = v.zoom_about(10.0, 1e-6, &lim);
        assert_abs_diff_eq!(z.span(), 1000.0);
        assert_abs_diff_eq!(z.t1, 10.0);
    }

    #[test]
    fn pan_and_bounds() {
        let lim = ViewLimits {
            min_span: 0.1,
            max_span: 1e9,
            bounds: Some((0.0, 100.0)),
        };
        let v = view(10.0, 20.0);
        assert_eq!(v.pan(5.0, &lim), view(15.0, 25.0));
        assert_eq!(v.pan(-50.0, &lim), view(0.0, 10.0));
        assert_eq!(v.pan(500.0, &lim), view(90.0, 100.0));
        assert_eq!(v.pan(f64::NAN, &lim), v);
        assert_eq!(view(-50.0, 500.0).clamped(&lim), view(0.0, 100.0));
        let unbounded = ViewLimits::default();
        assert_eq!(v.pan(-50.0, &unbounded), view(-40.0, -30.0));
    }

    #[test]
    fn clamp_preserves_center_when_span_limited() {
        let lim = ViewLimits {
            min_span: 10.0,
            max_span: 20.0,
            bounds: None,
        };
        assert_eq!(view(0.0, 2.0).clamped(&lim), view(-4.0, 6.0));
        assert_eq!(view(0.0, 100.0).clamped(&lim), view(40.0, 60.0));
    }

    #[test]
    fn civil_time_breakdown_and_rounding() {
        let at = |local: f64, decimals: u32| {
            let c = CivilTime::from_local(local, decimals).unwrap();
            ((c.year, c.month, c.day), c.time())
        };
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.0) + 0.9996;
        assert_eq!(at(t, 3), ((2024, 4, 2), "23:58:10.000".into()));
        let t = from_ymdhms(2023, 12, 31, 23, 59, 59.9999);
        assert_eq!(at(t, 3), ((2024, 1, 1), "00:00:00.000".into()));
        assert_eq!(at(-0.25, 2), ((1969, 12, 31), "23:59:59.75".into()));
        assert_eq!(CivilTime::from_local(f64::NAN, 3), None);
        assert_eq!(CivilTime::from_local(1e300, 0), None);
    }

    #[test]
    fn step_decimals() {
        assert_eq!(TickStep::Seconds(0.5).decimals(), 1);
        assert_eq!(TickStep::Seconds(0.1).decimals(), 1);
        assert_eq!(TickStep::Seconds(0.05).decimals(), 2);
        assert_eq!(TickStep::Seconds(0.001).decimals(), 3);
        assert_eq!(TickStep::Seconds(0.0002).decimals(), 4);
        assert_eq!(TickStep::Seconds(1.0).decimals(), 0);
        assert_eq!(TickStep::Months(1).decimals(), 0);
    }

    fn majors(ticks: &[Tick]) -> Vec<(f64, String)> {
        ticks
            .iter()
            .filter(|t| t.major)
            .map(|t| (t.t, t.label.clone().unwrap()))
            .collect()
    }

    /// The ticks of `[t0, t0 + span]` and their major step.
    fn ticks_from(t0: f64, span: f64, width: f32, offset: i32) -> (Vec<Tick>, TickStep) {
        let v = view(t0, t0 + span);
        let (major, _) = tick_steps(&v, width, f64::from(offset));
        (time_ticks(&v, width, offset), major)
    }

    #[test]
    fn ticks_across_all_scales() {
        let base = from_ymdhms(2026, 11, 7, 3, 17, 42.0);
        for span in [
            0.005,
            0.05,
            0.4,
            3.0,
            25.0,
            90.0,
            700.0,
            4000.0,
            30_000.0,
            DAY,
            3.0 * DAY,
            20.0 * DAY,
            90.0 * DAY,
            800.0 * DAY,
            20_000.0 * DAY,
        ] {
            for width in [300.0f32, 1200.0, 3000.0] {
                let v = view(base, base + span);
                let (ticks, major) = ticks_from(base, span, width, 0);
                assert!(!ticks.is_empty(), "no ticks for span {span}");
                assert!(ticks.windows(2).all(|w| w[0].t < w[1].t), "sorted & unique");
                assert!(ticks.iter().all(|t| v.contains(t.t)));
                assert!(ticks.iter().all(|t| t.major == t.label.is_some()));
                let px = f64::from(width) / v.span();
                let m = majors(&ticks);
                for w in m.windows(2) {
                    let apart = (w[1].0 - w[0].0) * px;
                    assert!(apart >= MIN_MAJOR_PX * 0.9, "majors too dense");
                    let label = w[0].1.len() as f64 * LABEL_CHAR_PX;
                    assert!(apart >= label, "labels overlap at span {span}");
                }
                assert!(major.approx_seconds() * px >= MIN_MAJOR_PX * 0.9);
            }
        }
    }

    #[test]
    fn second_ticks_are_aligned_and_labelled() {
        let t0 = from_ymdhms(2026, 11, 7, 12, 0, 0.0);
        let v = view(t0 + 0.3, t0 + 60.3);
        assert_eq!(
            tick_steps(&v, 1000.0, 0.0),
            (TickStep::Seconds(5.0), Some(TickStep::Seconds(1.0)))
        );
        let ticks = time_ticks(&v, 1000.0, 0);
        let m = majors(&ticks);
        assert_abs_diff_eq!(m[0].0, t0 + 5.0);
        assert_eq!(m[0].1, "12:00:05");
        assert_eq!(m.len(), 12);
        assert_eq!(ticks.len(), 60, "one a second, none twice");
    }

    #[test]
    fn millisecond_ticks_have_decimals() {
        let t0 = from_ymdhms(2026, 11, 7, 12, 0, 0.0);
        let (ticks, major) = ticks_from(t0, 0.1, 1500.0, 0);
        assert_eq!(major, TickStep::Seconds(0.01));
        assert_eq!(majors(&ticks)[1].1, "12:00:00.01");
        let (ticks, major) = ticks_from(t0, 0.01, 1500.0, 0);
        assert_eq!(major, TickStep::Seconds(0.001));
        assert_eq!(majors(&ticks)[3].1, "12:00:00.003");
    }

    #[test]
    fn the_offset_aligns_hours_and_dates() {
        // 2026-11-07 15:30 UTC == 23:30 at UTC+8: midnight local is 16:00 UTC.
        let t0 = from_ymdhms(2026, 11, 7, 15, 30, 0.0);
        let (ticks, major) = ticks_from(t0, 6.0 * 3600.0, 800.0, 8 * 3600);
        assert_eq!(major, TickStep::Seconds(3600.0));
        let m = majors(&ticks);
        assert_abs_diff_eq!(m[0].0, from_ymdhms(2026, 11, 7, 16, 0, 0.0));
        assert_eq!(m[0].1, "00:00:00", "the page writes the date apart");
        assert_eq!(m[1].1, "01:00:00");
        // A half-hour zone shifts hour ticks by 30 min relative to UTC.
        let (ticks, _) = ticks_from(t0, 6.0 * 3600.0, 800.0, 5 * 3600 + 1800);
        assert!(
            majors(&ticks)
                .iter()
                .all(|(t, _)| ((t + 1800.0) / 3600.0).fract().abs() < 1e-9)
        );
    }

    #[test]
    fn labels_are_clock_times_below_a_day_and_dates_above() {
        // 2026-11-07 15:30 UTC == 23:30 at UTC+8.
        let t0 = from_ymdhms(2026, 11, 7, 15, 30, 0.0);
        let (ticks, major) = ticks_from(t0, 1800.0, 800.0, 8 * 3600);
        assert!(matches!(major, TickStep::Seconds(s) if s >= 60.0));
        assert!(
            majors(&ticks)
                .iter()
                .all(|(_, l)| l.len() == 8 && l.ends_with(":00"))
        );
        // Sub-second steps keep their decimals; day steps show their dates.
        let (ticks, _) = ticks_from(t0, 1.0, 1500.0, 8 * 3600);
        assert!(majors(&ticks).iter().all(|(_, l)| l.contains('.')));
        let (ticks, major) = ticks_from(t0, 10.0 * DAY, 900.0, 8 * 3600);
        assert_eq!(major, TickStep::Seconds(DAY));
        assert_eq!(majors(&ticks)[0].1, "11-08");
    }

    #[test]
    fn week_ticks_fall_on_mondays() {
        // 2026-11-02 is a Monday.
        let t0 = from_ymdhms(2026, 11, 1, 0, 0, 0.0);
        let (ticks, major) = ticks_from(t0, 60.0 * DAY, 700.0, 0);
        assert_eq!(major, TickStep::Seconds(WEEK));
        let m = majors(&ticks);
        assert_abs_diff_eq!(m[0].0, from_ymdhms(2026, 11, 2, 0, 0, 0.0));
        assert_eq!(m[0].1, "11-02");
    }

    #[test]
    fn month_and_year_ticks() {
        let t0 = from_ymdhms(2026, 1, 15, 0, 0, 0.0);
        let (ticks, major) = ticks_from(t0, 365.0 * DAY, 1000.0, 0);
        assert_eq!(major, TickStep::Months(1));
        let m = majors(&ticks);
        assert_eq!(m[0].1, "2026-02");
        assert_abs_diff_eq!(m[0].0, from_ymdhms(2026, 2, 1, 0, 0, 0.0));
        assert_eq!(m.len(), 12);
        let (ticks, major) = ticks_from(t0, 30.0 * 365.0 * DAY, 800.0, 0);
        assert!(matches!(major, TickStep::Years(_)));
        assert!(majors(&ticks).iter().all(|(_, l)| l.len() == 4));
        // Months in a +8 h zone start at local midnight on the 1st.
        let (ticks, _) = ticks_from(t0, 365.0 * DAY, 1000.0, 8 * 3600);
        assert_abs_diff_eq!(majors(&ticks)[0].0, from_ymdhms(2026, 1, 31, 16, 0, 0.0));
    }

    #[test]
    fn degenerate_inputs_give_no_ticks() {
        assert!(time_ticks(&view(0.0, 10.0), 0.0, 0).is_empty());
        assert!(time_ticks(&view(0.0, 10.0), f32::NAN, 0).is_empty());
        for (t0, t1) in [(f64::NAN, 1.0), (5.0, 5.0)] {
            assert!(time_ticks(&TimeView { t0, t1 }, 100.0, 0).is_empty());
        }
        // A huge pixel width with a tiny span is capped, not exploded.
        assert!(time_ticks(&view(0.0, 0.001), 1e9, 0).len() <= 2 * MAX_TICKS + 2);
    }

    #[test]
    fn no_tick_is_after_the_window() {
        let now = from_ymdhms(2026, 11, 8, 12, 7, 30.0);
        for span in [30.0, 120.0, 3600.0, 86_400.0] {
            let ticks = time_ticks(&view(now - span, now), 900.0, 0);
            let max = ticks.iter().map(|t| t.t).fold(now, f64::max);
            assert!(max <= now + 1e-3, "span {span}: tick {max} is after {now}");
        }
    }
}
