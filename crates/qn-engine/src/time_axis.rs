//! The shared time axis: visible time window, time ↔ pixel transform, display
//! time zone, calendar helpers, and "nice" tick generation from milliseconds
//! to decades.
//!
//! All times are [`Epoch`] (`f64` UTC seconds). The display zone is a fixed
//! offset from UTC (no DST rules): ticks and labels are aligned in *local*
//! time, i.e. `t + offset`.

use qn_core::Epoch;
use serde::{Deserialize, Serialize};

const DAY: f64 = 86_400.0;
const WEEK: f64 = 7.0 * DAY;
/// Epoch day 4 (1970-01-05) was a Monday.
const MONDAY_PHASE: f64 = 4.0 * DAY;

// ---------------------------------------------------------------------------
// TimeView / limits / transform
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

    /// A view of `span` seconds ending at `end`.
    pub fn ending_at(end: Epoch, span: f64) -> Self {
        Self::new(end - span.abs(), end)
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

/// Maps a [`TimeView`] onto the horizontal pixel range `[x0, x1]` (points or
/// physical pixels — whatever unit the caller uses). Arithmetic is `f64`, so
/// sub-millisecond positions stay exact at present-day epochs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeTransform {
    pub view: TimeView,
    pub x0: f64,
    pub x1: f64,
}

impl TimeTransform {
    /// A transform from `view` to `[x0, x1]`; a zero-width range is widened to 1.
    pub fn new(view: TimeView, x0: f32, x1: f32) -> Self {
        let (x0, mut x1) = (x0 as f64, x1 as f64);
        if !x1.is_finite() || x1 - x0 <= 0.0 || (x1 - x0).is_nan() {
            x1 = x0 + 1.0;
        }
        Self { view, x0, x1 }
    }

    /// Width of the pixel range.
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    /// Pixels per second.
    pub fn px_per_sec(&self) -> f64 {
        self.width() / self.view.span()
    }

    /// Seconds per pixel.
    pub fn sec_per_px(&self) -> f64 {
        self.view.span() / self.width()
    }

    /// The x position of `t` in full precision.
    pub fn time_to_x_f64(&self, t: Epoch) -> f64 {
        self.x0 + (t - self.view.t0) * self.px_per_sec()
    }

    /// The x position of `t`.
    pub fn time_to_x(&self, t: Epoch) -> f32 {
        self.time_to_x_f64(t) as f32
    }

    /// The time at x position `x`.
    pub fn x_to_time(&self, x: f32) -> Epoch {
        self.view.t0 + (x as f64 - self.x0) * self.sec_per_px()
    }
}

// ---------------------------------------------------------------------------
// Display time zone and calendar
// ---------------------------------------------------------------------------

/// A fixed display offset from UTC (no daylight-saving rules).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DisplayTz {
    /// Seconds east of UTC (e.g. `28_800` for UTC+8).
    pub offset_seconds: i32,
    /// Optional short name shown instead of `UTC±hh:mm` (e.g. `"CST"`).
    pub name: Option<String>,
}

impl DisplayTz {
    /// UTC.
    pub const UTC: DisplayTz = DisplayTz {
        offset_seconds: 0,
        name: None,
    };

    /// A fixed offset in seconds east of UTC.
    pub fn fixed(offset_seconds: i32) -> Self {
        Self {
            offset_seconds,
            name: None,
        }
    }

    /// A fixed offset in (possibly fractional) hours, rounded to the minute.
    pub fn from_hours(hours: f64) -> Self {
        let mins = if hours.is_finite() {
            (hours * 60.0).round().clamp(-1440.0, 1440.0)
        } else {
            0.0
        };
        Self::fixed(mins as i32 * 60)
    }

    /// A fixed offset with a display name.
    pub fn named(offset_seconds: i32, name: impl Into<String>) -> Self {
        Self {
            offset_seconds,
            name: Some(name.into()),
        }
    }

    /// The offset in seconds as `f64`.
    pub fn offset(&self) -> f64 {
        self.offset_seconds as f64
    }

    /// UTC → local (display) seconds.
    pub fn to_local(&self, t: Epoch) -> f64 {
        t + self.offset()
    }

    /// Local (display) seconds → UTC.
    #[allow(clippy::wrong_self_convention)] // name matches `to_local`; `self` holds the offset
    pub fn from_local(&self, local: f64) -> Epoch {
        local - self.offset()
    }

    /// `"UTC"`, `"UTC+08:00"`, `"UTC-03:30"`, or the custom name.
    pub fn label(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if self.offset_seconds == 0 {
            return "UTC".into();
        }
        let sign = if self.offset_seconds < 0 { '-' } else { '+' };
        let a = self.offset_seconds.unsigned_abs();
        format!("UTC{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
    }
}

/// Days since 1970-01-01 of a proleptic-Gregorian civil date (H. Hinnant).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let m = month.clamp(1, 12) as i64;
    let d = day.clamp(1, 31) as i64;
    let y = if m <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `(year, month, day)` of a day count since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Whether `year` is a Gregorian leap year.
pub fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// A broken-down calendar time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CivilTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    /// Day of year, 1-based.
    pub doy: u32,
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
        let doy = (days - days_from_civil(year, 1, 1) + 1) as u32;
        Some(Self {
            year,
            month,
            day,
            doy,
            hour: sod / 3600,
            minute: (sod % 3600) / 60,
            second: sod % 60,
            frac,
            decimals,
        })
    }

    /// `YYYY-MM-DD`.
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `YYYY.DDD` (day of year).
    pub fn date_doy(&self) -> String {
        format!("{:04}.{:03}", self.year, self.doy)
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

/// Formats `t` in `tz` as `YYYY-MM-DD HH:MM:SS[.fff]` with `decimals`
/// fractional digits (0–9). Non-finite input gives `"—"`.
pub fn format_time(t: Epoch, tz: &DisplayTz, decimals: u32) -> String {
    match CivilTime::from_local(tz.to_local(t), decimals) {
        Some(c) => format!("{} {}", c.date(), c.time()),
        None => "—".into(),
    }
}

/// Formats only the time of day of `t` in `tz` (`HH:MM:SS[.fff]`).
pub fn format_time_of_day(t: Epoch, tz: &DisplayTz, decimals: u32) -> String {
    match CivilTime::from_local(tz.to_local(t), decimals) {
        Some(c) => c.time(),
        None => "—".into(),
    }
}

/// Formats a duration compactly: `850 ms`, `12.5 s`, `4 min 05 s`, `2 h 03 min`, `3 d 4 h`.
pub fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "—".into();
    }
    let sign = if seconds < 0.0 { "-" } else { "" };
    let s = seconds.abs();
    if s < 1.0 {
        format!("{sign}{:.0} ms", s * 1000.0)
    } else if s < 60.0 {
        let txt = format!("{s:.1}");
        format!("{sign}{} s", txt.trim_end_matches(".0"))
    } else if s < 3600.0 {
        let total = s.round() as u64;
        format!("{sign}{} min {:02} s", total / 60, total % 60)
    } else if s < DAY {
        let total = (s / 60.0).round() as u64;
        format!("{sign}{} h {:02} min", total / 60, total % 60)
    } else {
        let total = (s / 3600.0).round() as u64;
        format!("{sign}{} d {} h", total / 24, total % 24)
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

/// How tick labels are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum TimeLabelStyle {
    /// Calendar labels: `HH:MM:SS`, dates as `MM-DD`.
    #[default]
    Calendar,
    /// Calendar labels with dates as day-of-year (`DDD`, context `YYYY.DDD`).
    DayOfYear,
    /// Seconds relative to `origin` (e.g. an event origin time).
    Relative { origin: Epoch },
}

/// Tick generation settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TickConfig {
    /// Display time zone.
    pub tz: DisplayTz,
    /// Label style.
    pub style: TimeLabelStyle,
    /// Minimum distance between major ticks, in the transform's pixel unit.
    pub min_major_px: f32,
    /// Minimum distance between minor ticks; denser minor series are dropped.
    pub min_minor_px: f32,
    /// Estimated width of one label character (monospace), same unit.
    pub char_px: f32,
    /// Empty space required between labels, same unit.
    pub label_gap_px: f32,
    /// Label ticks at local midnight with the date instead of `00:00`.
    pub date_at_midnight: bool,
    /// Label minute and hour steps `HH:MM:SS` (docs/CHARTS.md 2.3) instead of
    /// `HH:MM`; steps of a day and longer keep their dates.
    #[serde(default)]
    pub clock_seconds: bool,
}

impl Default for TickConfig {
    fn default() -> Self {
        Self {
            tz: DisplayTz::UTC,
            style: TimeLabelStyle::Calendar,
            min_major_px: 70.0,
            min_minor_px: 7.0,
            char_px: 7.0,
            label_gap_px: 18.0,
            date_at_midnight: true,
            clock_seconds: false,
        }
    }
}

/// One tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub t: Epoch,
    pub major: bool,
    /// Label (major ticks only).
    pub label: Option<String>,
}

/// The ticks for one view.
#[derive(Clone, Debug, PartialEq)]
pub struct TickSet {
    pub major: TickStep,
    pub minor: Option<TickStep>,
    /// Sorted by time; a time that is both major and minor appears once, as major.
    pub ticks: Vec<Tick>,
    /// Context shown once beside the axis: the date of the view start and the
    /// zone (e.g. `2026-11-07 UTC+08:00`), or the relative origin.
    pub context: String,
}

impl TickSet {
    fn empty() -> Self {
        Self {
            major: TickStep::Seconds(1.0),
            minor: None,
            ticks: Vec::new(),
            context: String::new(),
        }
    }

    /// Iterator over the major ticks.
    pub fn majors(&self) -> impl Iterator<Item = &Tick> {
        self.ticks.iter().filter(|t| t.major)
    }

    /// Iterator over the minor ticks.
    pub fn minors(&self) -> impl Iterator<Item = &Tick> {
        self.ticks.iter().filter(|t| !t.major)
    }
}

/// (major, minor) step ladder, ascending.
fn ladder() -> &'static [(TickStep, TickStep)] {
    use TickStep::{Months as M, Seconds as S, Years as Y};
    const L: &[(TickStep, TickStep)] = &[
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
    ];
    L
}

/// Hard cap on ticks generated for one series (guards absurd inputs).
const MAX_TICKS: usize = 20_000;

/// Generates ticks for `view` spread over `width_px` pixels.
///
/// The major step is the smallest in the ladder whose spacing is at least
/// `min_major_px` and leaves room for its label; the matching minor series is
/// added when its spacing is at least `min_minor_px`. Returns an empty set
/// for a non-finite view or non-positive width.
pub fn time_ticks(view: &TimeView, width_px: f32, cfg: &TickConfig) -> TickSet {
    let span = view.span();
    if !span.is_finite()
        || span <= 0.0
        || !view.t0.is_finite()
        || !width_px.is_finite()
        || width_px <= 0.0
    {
        return TickSet::empty();
    }
    let px_per_sec = width_px as f64 / span;
    let relative = matches!(cfg.style, TimeLabelStyle::Relative { .. });
    let steps: Vec<(TickStep, TickStep)> = ladder()
        .iter()
        .copied()
        .filter(|(m, _)| !relative || matches!(m, TickStep::Seconds(_)))
        .collect();
    let mut chosen = *steps
        .last()
        .unwrap_or(&(TickStep::Seconds(1.0), TickStep::Seconds(0.2)));
    for &(major, minor) in &steps {
        let spacing = major.approx_seconds() * px_per_sec;
        let label_w = label_for(view.t0, major, cfg).chars().count() as f64 * cfg.char_px as f64
            + cfg.label_gap_px as f64;
        if spacing >= cfg.min_major_px as f64 && spacing >= label_w {
            chosen = (major, minor);
            break;
        }
    }
    let (major, minor) = chosen;
    let majors = tick_times(view, major, cfg);
    let mut ticks: Vec<Tick> = majors
        .iter()
        .map(|&t| Tick {
            t,
            major: true,
            label: Some(label_for(t, major, cfg)),
        })
        .collect();
    let minor_on = minor.approx_seconds() * px_per_sec >= cfg.min_minor_px as f64;
    if minor_on {
        let tol = minor.approx_seconds() * 1e-3;
        for t in tick_times(view, minor, cfg) {
            let dup = majors.binary_search_by(|m| m.total_cmp(&t)).is_ok()
                || nearest_dist(&majors, t) < tol;
            if !dup {
                ticks.push(Tick {
                    t,
                    major: false,
                    label: None,
                });
            }
        }
        ticks.sort_by(|a, b| a.t.total_cmp(&b.t));
    }
    TickSet {
        major,
        minor: minor_on.then_some(minor),
        ticks,
        context: context_label(view.t0, cfg),
    }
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
fn tick_times(view: &TimeView, step: TickStep, cfg: &TickConfig) -> Vec<Epoch> {
    let mut out = Vec::new();
    match step {
        TickStep::Seconds(s) => {
            let (origin, phase) = match cfg.style {
                TimeLabelStyle::Relative { origin } => (origin, 0.0),
                _ => {
                    let phase = if s == WEEK { MONDAY_PHASE } else { 0.0 };
                    (-cfg.tz.offset(), phase)
                }
            };
            // t = origin + phase + k * s
            let base = origin + phase;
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
            let off = cfg.tz.offset();
            let Some(c0) = CivilTime::from_local(view.t0 + off, 0) else {
                return out;
            };
            let mut m = (c0.year * 12 + c0.month as i64 - 1).div_euclid(months_per) * months_per;
            loop {
                let (y, mo) = (m.div_euclid(12), m.rem_euclid(12) as u32 + 1);
                let t = days_from_civil(y, mo, 1) as f64 * DAY - off;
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
pub fn label_for(t: Epoch, step: TickStep, cfg: &TickConfig) -> String {
    if let TimeLabelStyle::Relative { origin } = cfg.style {
        return relative_label(t - origin, step);
    }
    let doy = matches!(cfg.style, TimeLabelStyle::DayOfYear);
    let dec = step.decimals();
    let Some(c) = CivilTime::from_local(cfg.tz.to_local(t), dec) else {
        return "—".into();
    };
    let date = || {
        if doy {
            format!("{:03}", c.doy)
        } else {
            format!("{:02}-{:02}", c.month, c.day)
        }
    };
    let midnight = c.hour == 0 && c.minute == 0 && c.second == 0 && c.frac == 0;
    match step {
        TickStep::Years(_) => format!("{:04}", c.year),
        TickStep::Months(_) => format!("{:04}-{:02}", c.year, c.month),
        TickStep::Seconds(s) if s >= DAY => date(),
        TickStep::Seconds(s) if cfg.date_at_midnight && midnight && s >= 1.0 => date(),
        TickStep::Seconds(s) if s >= 60.0 && !cfg.clock_seconds => {
            format!("{:02}:{:02}", c.hour, c.minute)
        }
        TickStep::Seconds(_) => c.time(),
    }
}

fn relative_label(rel: f64, step: TickStep) -> String {
    let s = step.approx_seconds();
    if s >= 60.0 {
        let total = rel.round() as i64;
        let sign = if total < 0 { "-" } else { "" };
        let a = total.unsigned_abs();
        if a >= 3600 {
            format!("{sign}{}:{:02}:{:02}", a / 3600, (a % 3600) / 60, a % 60)
        } else {
            format!("{sign}{}:{:02}", a / 60, a % 60)
        }
    } else {
        let d = step.decimals() as usize;
        let v = if rel.abs() < 0.5 * 10f64.powi(-(d as i32)) {
            0.0
        } else {
            rel
        };
        format!("{v:.d$}")
    }
}

fn context_label(t0: Epoch, cfg: &TickConfig) -> String {
    match cfg.style {
        TimeLabelStyle::Relative { origin } => {
            format!(
                "s from {} {}",
                format_time(origin, &cfg.tz, 3),
                cfg.tz.label()
            )
        }
        TimeLabelStyle::DayOfYear => match CivilTime::from_local(cfg.tz.to_local(t0), 0) {
            Some(c) => format!("{} {}", c.date_doy(), cfg.tz.label()),
            None => cfg.tz.label(),
        },
        TimeLabelStyle::Calendar => match CivilTime::from_local(cfg.tz.to_local(t0), 0) {
            Some(c) => format!("{} {}", c.date(), cfg.tz.label()),
            None => cfg.tz.label(),
        },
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
        assert_eq!(TimeView::ending_at(100.0, 30.0), view(70.0, 100.0));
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
    fn transform_round_trip() {
        let t0 = from_ymdhms(2026, 11, 7, 0, 0, 0.0);
        let tr = TimeTransform::new(view(t0, t0 + 10.0), 100.0, 1100.0);
        assert_abs_diff_eq!(tr.px_per_sec(), 100.0);
        assert_abs_diff_eq!(tr.sec_per_px(), 0.01);
        assert_abs_diff_eq!(tr.time_to_x(t0 + 2.5), 350.0);
        assert_abs_diff_eq!(tr.x_to_time(350.0), t0 + 2.5, epsilon = 1e-6);
        // Sub-millisecond precision at present-day epochs.
        assert_abs_diff_eq!(tr.time_to_x_f64(t0 + 0.0001), 100.01, epsilon = 1e-4);
        let z = TimeTransform::new(view(0.0, 1.0), 5.0, 5.0);
        assert_eq!(z.width(), 1.0);
    }

    #[test]
    fn civil_round_trips() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(19_815), (2024, 4, 2));
        for z in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert!(
            is_leap_year(2024) && is_leap_year(2000) && !is_leap_year(1900) && !is_leap_year(2026)
        );
    }

    #[test]
    fn civil_time_breakdown_and_rounding() {
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.0) + 0.9996;
        let c = CivilTime::from_local(t, 3).unwrap();
        assert_eq!(
            (c.date(), c.time()),
            ("2024-04-02".into(), "23:58:10.000".into())
        );
        assert_eq!(c.doy, 93);
        let c = CivilTime::from_local(from_ymdhms(2023, 12, 31, 23, 59, 59.9999), 3).unwrap();
        assert_eq!(c.date(), "2024-01-01");
        assert_eq!(c.time(), "00:00:00.000");
        assert_eq!(CivilTime::from_local(f64::NAN, 3), None);
        assert_eq!(CivilTime::from_local(1e300, 0), None);
        let neg = CivilTime::from_local(-0.25, 2).unwrap();
        assert_eq!(
            (neg.date(), neg.time()),
            ("1969-12-31".into(), "23:59:59.75".into())
        );
        assert_eq!(neg.date_doy(), "1969.365");
    }

    #[test]
    fn display_tz_labels_and_offsets() {
        assert_eq!(DisplayTz::UTC.label(), "UTC");
        assert_eq!(DisplayTz::fixed(8 * 3600).label(), "UTC+08:00");
        assert_eq!(DisplayTz::fixed(-(3 * 3600 + 1800)).label(), "UTC-03:30");
        assert_eq!(DisplayTz::from_hours(5.75).offset_seconds, 20_700);
        assert_eq!(DisplayTz::from_hours(f64::NAN).offset_seconds, 0);
        assert_eq!(DisplayTz::named(28_800, "CST").label(), "CST");
        let tz = DisplayTz::fixed(3600);
        assert_eq!(tz.from_local(tz.to_local(5.0)), 5.0);
    }

    #[test]
    fn format_time_with_offset() {
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.123);
        assert_eq!(
            format_time(t, &DisplayTz::UTC, 3),
            "2024-04-02 23:58:09.123"
        );
        assert_eq!(
            format_time(t, &DisplayTz::fixed(8 * 3600), 0),
            "2024-04-03 07:58:09"
        );
        assert_eq!(
            format_time(t, &DisplayTz::fixed(-5 * 3600), 1),
            "2024-04-02 18:58:09.1"
        );
        assert_eq!(format_time_of_day(t, &DisplayTz::UTC, 2), "23:58:09.12");
        assert_eq!(format_time(f64::INFINITY, &DisplayTz::UTC, 0), "—");
    }

    #[test]
    fn format_duration_ranges() {
        assert_eq!(format_duration(0.25), "250 ms");
        assert_eq!(format_duration(12.5), "12.5 s");
        assert_eq!(format_duration(3.0), "3 s");
        assert_eq!(format_duration(245.0), "4 min 05 s");
        assert_eq!(format_duration(7380.0), "2 h 03 min");
        assert_eq!(format_duration(3.0 * DAY + 4.0 * 3600.0), "3 d 4 h");
        assert_eq!(format_duration(-2.0), "-2 s");
        assert_eq!(format_duration(f64::NAN), "—");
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

    fn majors(ts: &TickSet) -> Vec<(f64, String)> {
        ts.majors()
            .map(|t| (t.t, t.label.clone().unwrap()))
            .collect()
    }

    /// Checks the invariants every tick set must satisfy.
    fn check_invariants(v: &TimeView, width: f32, cfg: &TickConfig) -> TickSet {
        let ts = time_ticks(v, width, cfg);
        assert!(!ts.ticks.is_empty(), "no ticks for span {}", v.span());
        assert!(
            ts.ticks.windows(2).all(|w| w[0].t < w[1].t),
            "sorted & unique"
        );
        assert!(ts.ticks.iter().all(|t| v.contains(t.t)));
        assert!(ts.ticks.iter().all(|t| t.major == t.label.is_some()));
        let px = width as f64 / v.span();
        let maj: Vec<f64> = ts.majors().map(|t| t.t).collect();
        for w in maj.windows(2) {
            assert!(
                (w[1] - w[0]) * px >= cfg.min_major_px as f64 * 0.9,
                "majors too dense"
            );
            // Labels must not overlap.
            let lw = ts.majors().next().unwrap().label.as_ref().unwrap().len() as f64
                * cfg.char_px as f64;
            assert!(
                (w[1] - w[0]) * px >= lw,
                "labels overlap at span {}",
                v.span()
            );
        }
        ts
    }

    #[test]
    fn ticks_across_all_scales() {
        let base = from_ymdhms(2026, 11, 7, 3, 17, 42.0);
        let cfg = TickConfig::default();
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
                let ts = check_invariants(&v, width, &cfg);
                // The step grows monotonically with span/width.
                assert!(
                    ts.major.approx_seconds() * width as f64 / span
                        >= cfg.min_major_px as f64 * 0.9
                );
            }
        }
    }

    #[test]
    fn second_ticks_are_aligned_and_labelled() {
        let t0 = from_ymdhms(2026, 11, 7, 12, 0, 0.0);
        let ts = time_ticks(&view(t0 + 0.3, t0 + 60.3), 1000.0, &TickConfig::default());
        assert_eq!(ts.major, TickStep::Seconds(5.0));
        assert_eq!(ts.minor, Some(TickStep::Seconds(1.0)));
        let m = majors(&ts);
        assert_abs_diff_eq!(m[0].0, t0 + 5.0);
        assert_eq!(m[0].1, "12:00:05");
        assert_eq!(m.len(), 12);
        assert_eq!(ts.minors().count(), 60 - 12);
        assert_eq!(ts.context, "2026-11-07 UTC");
    }

    #[test]
    fn millisecond_ticks_have_decimals() {
        let t0 = from_ymdhms(2026, 11, 7, 12, 0, 0.0);
        let ts = time_ticks(&view(t0, t0 + 0.1), 1500.0, &TickConfig::default());
        assert_eq!(ts.major, TickStep::Seconds(0.01));
        let m = majors(&ts);
        assert_eq!(m[1].1, "12:00:00.01");
        let ts = time_ticks(&view(t0, t0 + 0.01), 1500.0, &TickConfig::default());
        assert_eq!(ts.major, TickStep::Seconds(0.001));
        assert_eq!(majors(&ts)[3].1, "12:00:00.003");
    }

    #[test]
    fn utc_offset_aligns_hours_and_dates() {
        // 2026-11-07 15:30 UTC == 23:30 at UTC+8: midnight local is 16:00 UTC.
        let t0 = from_ymdhms(2026, 11, 7, 15, 30, 0.0);
        let cfg = TickConfig {
            tz: DisplayTz::fixed(8 * 3600),
            ..Default::default()
        };
        let ts = time_ticks(&view(t0, t0 + 6.0 * 3600.0), 800.0, &cfg);
        assert_eq!(ts.major, TickStep::Seconds(3600.0));
        let m = majors(&ts);
        assert_abs_diff_eq!(m[0].0, from_ymdhms(2026, 11, 7, 16, 0, 0.0));
        assert_eq!(m[0].1, "11-08", "local midnight shows the date");
        assert_eq!(m[1].1, "01:00");
        assert_eq!(ts.context, "2026-11-07 UTC+08:00");
        // A half-hour zone shifts hour ticks by 30 min relative to UTC.
        let cfg = TickConfig {
            tz: DisplayTz::fixed(5 * 3600 + 1800),
            ..Default::default()
        };
        let ts = time_ticks(&view(t0, t0 + 6.0 * 3600.0), 800.0, &cfg);
        assert!(
            ts.majors()
                .all(|t| ((t.t + 1800.0) / 3600.0).fract().abs() < 1e-9)
        );
        // Without date_at_midnight midnight is 00:00.
        let cfg = TickConfig {
            tz: DisplayTz::fixed(8 * 3600),
            date_at_midnight: false,
            ..Default::default()
        };
        let ts = time_ticks(&view(t0, t0 + 6.0 * 3600.0), 800.0, &cfg);
        assert_eq!(majors(&ts)[0].1, "00:00");
    }

    #[test]
    fn clock_seconds_labels_every_step_below_a_day_hh_mm_ss() {
        // 2026-11-07 15:30 UTC == 23:30 at UTC+8.
        let t0 = from_ymdhms(2026, 11, 7, 15, 30, 0.0);
        let cfg = TickConfig {
            tz: DisplayTz::fixed(8 * 3600),
            date_at_midnight: false,
            clock_seconds: true,
            ..Default::default()
        };
        let ts = time_ticks(&view(t0, t0 + 6.0 * 3600.0), 800.0, &cfg);
        assert_eq!(ts.major, TickStep::Seconds(3600.0));
        let m = majors(&ts);
        // Midnight is a clock like any other: the page writes the date apart.
        assert_eq!(m[0].1, "00:00:00");
        assert_eq!(m[1].1, "01:00:00");
        // The wider label still fits its step: 8 characters and the gap.
        assert!(m.len() >= 2);
        let ts = time_ticks(&view(t0, t0 + 1800.0), 800.0, &cfg);
        assert!(matches!(ts.major, TickStep::Seconds(s) if s >= 60.0));
        assert!(
            majors(&ts)
                .iter()
                .all(|(_, l)| l.len() == 8 && l.ends_with(":00"))
        );
        // Sub-second steps keep their decimals; day steps keep their dates.
        let ts = time_ticks(&view(t0, t0 + 1.0), 1500.0, &cfg);
        assert!(majors(&ts).iter().all(|(_, l)| l.contains('.')));
        let ts = time_ticks(&view(t0, t0 + 10.0 * DAY), 900.0, &cfg);
        assert_eq!(ts.major, TickStep::Seconds(DAY));
        assert_eq!(majors(&ts)[0].1, "11-08");
    }

    #[test]
    fn day_and_week_ticks() {
        let t0 = from_ymdhms(2026, 11, 1, 0, 0, 0.0);
        let ts = time_ticks(&view(t0, t0 + 10.0 * DAY), 900.0, &TickConfig::default());
        assert_eq!(ts.major, TickStep::Seconds(DAY));
        assert_eq!(majors(&ts)[0].1, "11-01");
        // Weekly ticks fall on Mondays (2026-11-02 is a Monday).
        let ts = time_ticks(&view(t0, t0 + 60.0 * DAY), 700.0, &TickConfig::default());
        assert_eq!(ts.major, TickStep::Seconds(WEEK));
        let m = majors(&ts);
        assert_abs_diff_eq!(m[0].0, from_ymdhms(2026, 11, 2, 0, 0, 0.0));
        assert_eq!(m[0].1, "11-02");
        // Day-of-year style.
        let cfg = TickConfig {
            style: TimeLabelStyle::DayOfYear,
            ..Default::default()
        };
        let ts = time_ticks(&view(t0, t0 + 10.0 * DAY), 900.0, &cfg);
        assert_eq!(majors(&ts)[0].1, "305");
        assert_eq!(ts.context, "2026.305 UTC");
    }

    #[test]
    fn month_and_year_ticks() {
        let t0 = from_ymdhms(2026, 1, 15, 0, 0, 0.0);
        let ts = time_ticks(&view(t0, t0 + 365.0 * DAY), 1000.0, &TickConfig::default());
        assert_eq!(ts.major, TickStep::Months(1));
        let m = majors(&ts);
        assert_eq!(m[0].1, "2026-02");
        assert_abs_diff_eq!(m[0].0, from_ymdhms(2026, 2, 1, 0, 0, 0.0));
        assert_eq!(m.len(), 12);
        let ts = time_ticks(
            &view(t0, t0 + 30.0 * 365.0 * DAY),
            800.0,
            &TickConfig::default(),
        );
        assert!(matches!(ts.major, TickStep::Years(_)));
        assert!(majors(&ts).iter().all(|(_, l)| l.len() == 4));
        // Months in a +8 h zone start at local midnight on the 1st.
        let cfg = TickConfig {
            tz: DisplayTz::fixed(8 * 3600),
            ..Default::default()
        };
        let ts = time_ticks(&view(t0, t0 + 365.0 * DAY), 1000.0, &cfg);
        assert_abs_diff_eq!(majors(&ts)[0].0, from_ymdhms(2026, 1, 31, 16, 0, 0.0));
    }

    #[test]
    fn relative_labels() {
        let origin = from_ymdhms(2024, 4, 2, 23, 58, 9.0);
        let cfg = TickConfig {
            style: TimeLabelStyle::Relative { origin },
            ..Default::default()
        };
        let ts = time_ticks(&view(origin - 10.0, origin + 50.0), 1000.0, &cfg);
        let m = majors(&ts);
        assert!(
            m.iter()
                .any(|(t, l)| (*t - origin).abs() < 1e-9 && l == "0")
        );
        assert!(m.iter().any(|(_, l)| l == "-5"));
        assert!(ts.context.starts_with("s from 2024-04-02 23:58:09.000"));
        let ts = time_ticks(&view(origin, origin + 2.0 * 3600.0), 1000.0, &cfg);
        assert!(majors(&ts).iter().any(|(_, l)| l == "1:00:00"));
        let ts = time_ticks(&view(origin, origin + 600.0), 1000.0, &cfg);
        assert!(majors(&ts).iter().any(|(_, l)| l == "1:00"));
        let ts = time_ticks(&view(origin - 1.0, origin + 1.0), 1000.0, &cfg);
        assert!(majors(&ts).iter().any(|(_, l)| l == "0.0" || l == "0.00"));
        // Relative ticks never use calendar steps.
        let ts = time_ticks(&view(origin, origin + 1000.0 * DAY), 500.0, &cfg);
        assert!(matches!(ts.major, TickStep::Seconds(_)));
    }

    #[test]
    fn degenerate_inputs_give_no_ticks() {
        let cfg = TickConfig::default();
        assert!(time_ticks(&view(0.0, 10.0), 0.0, &cfg).ticks.is_empty());
        assert!(
            time_ticks(&view(0.0, 10.0), f32::NAN, &cfg)
                .ticks
                .is_empty()
        );
        let bad = TimeView {
            t0: f64::NAN,
            t1: 1.0,
        };
        assert!(time_ticks(&bad, 100.0, &cfg).ticks.is_empty());
        let bad = TimeView { t0: 5.0, t1: 5.0 };
        assert!(time_ticks(&bad, 100.0, &cfg).ticks.is_empty());
        // A huge pixel width with a tiny span is capped, not exploded.
        let ts = time_ticks(&view(0.0, 0.001), 1e9, &cfg);
        assert!(ts.ticks.len() <= 2 * MAX_TICKS + 2);
    }

    #[test]
    fn no_tick_is_after_the_window() {
        let now = from_ymdhms(2026, 11, 8, 12, 7, 30.0);
        let cfg = TickConfig::default();
        for span in [30.0, 120.0, 3600.0, 86_400.0] {
            let ts = time_ticks(&view(now - span, now), 900.0, &cfg);
            let max = ts.ticks.iter().map(|t| t.t).fold(now, f64::max);
            assert!(max <= now + 1e-3, "span {span}: tick {max} is after {now}");
        }
    }
}
