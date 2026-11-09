//! Time-zone choice and time formatting for display.
//!
//! Data are always UTC epochs; the user picks how clocks and tables show them:
//! UTC, the system's local zone, or a fixed offset such as `UTC+08:00`.

use std::fmt;

use chrono::{FixedOffset, Local, TimeZone};
use qn_core::Epoch;
use serde::{Deserialize, Serialize};

/// How times are displayed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum TimeZoneChoice {
    /// Coordinated Universal Time.
    #[default]
    Utc,
    /// The operating system's local zone.
    Local,
    /// A fixed offset east of UTC, in minutes.
    FixedOffset {
        /// Minutes east of UTC (−720 … +840).
        minutes: i32,
    },
}

impl TimeZoneChoice {
    /// Taiwan / China standard time, a common choice.
    pub const UTC8: TimeZoneChoice = TimeZoneChoice::FixedOffset { minutes: 480 };

    /// Parses `UTC`, `local`, or an offset like `+8`, `UTC+08:00`, `-05:30`, `+0930`.
    pub fn parse(s: &str) -> Option<TimeZoneChoice> {
        let t = s.trim();
        let lower = t.to_ascii_lowercase();
        if lower == "utc" || lower == "z" || lower == "gmt" {
            return Some(TimeZoneChoice::Utc);
        }
        if lower == "local" {
            return Some(TimeZoneChoice::Local);
        }
        let rest = lower
            .strip_prefix("utc")
            .or_else(|| lower.strip_prefix("gmt"))
            .unwrap_or(&lower)
            .trim();
        let (sign, digits) = match rest.chars().next()? {
            '+' => (1, &rest[1..]),
            '-' | '−' => (-1, &rest[rest.chars().next()?.len_utf8()..]),
            _ => return None,
        };
        let (h, m) = if let Some((h, m)) = digits.split_once(':') {
            (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?)
        } else if digits.len() == 4 && digits.chars().all(|c| c.is_ascii_digit()) {
            (digits[..2].parse().ok()?, digits[2..].parse().ok()?)
        } else {
            (digits.parse::<i32>().ok()?, 0)
        };
        if !(0..60).contains(&m) || !(0..=14).contains(&h) {
            return None;
        }
        let minutes = sign * (h * 60 + m);
        if !(-720..=840).contains(&minutes) {
            return None;
        }
        Some(TimeZoneChoice::FixedOffset { minutes })
    }

    /// The offset from UTC (minutes east) at instant `t`.
    pub fn offset_minutes(self, t: Epoch) -> i32 {
        match self {
            TimeZoneChoice::Utc => 0,
            TimeZoneChoice::FixedOffset { minutes } => minutes,
            TimeZoneChoice::Local => {
                let dt = qn_core::time::to_datetime(t);
                Local
                    .offset_from_utc_datetime(&dt.naive_utc())
                    .local_minus_utc()
                    / 60
            }
        }
    }

    /// A short label: `UTC`, `UTC+08:00`, or `Local (UTC+09:00)`.
    pub fn label(self, t: Epoch) -> String {
        match self {
            TimeZoneChoice::Utc => "UTC".into(),
            TimeZoneChoice::FixedOffset { minutes } => offset_label(minutes),
            TimeZoneChoice::Local => format!("Local ({})", offset_label(self.offset_minutes(t))),
        }
    }

    /// Formats `t` with a chrono `strftime` pattern in this zone.
    pub fn format(self, t: Epoch, pattern: &str) -> String {
        let dt = qn_core::time::to_datetime(t);
        match self {
            TimeZoneChoice::Utc => dt.format(pattern).to_string(),
            TimeZoneChoice::Local => dt.with_timezone(&Local).format(pattern).to_string(),
            TimeZoneChoice::FixedOffset { minutes } => match FixedOffset::east_opt(minutes * 60) {
                Some(off) => dt.with_timezone(&off).format(pattern).to_string(),
                None => dt.format(pattern).to_string(),
            },
        }
    }
}

/// `UTC±hh:mm`.
pub fn offset_label(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let m = minutes.abs();
    format!("UTC{sign}{:02}:{:02}", m / 60, m % 60)
}

impl fmt::Display for TimeZoneChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimeZoneChoice::Utc => f.write_str("UTC"),
            TimeZoneChoice::Local => f.write_str("local"),
            TimeZoneChoice::FixedOffset { minutes } => f.write_str(&offset_label(*minutes)),
        }
    }
}

impl TryFrom<String> for TimeZoneChoice {
    type Error = String;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        TimeZoneChoice::parse(&s).ok_or_else(|| format!("unknown time zone {s:?}"))
    }
}

impl From<TimeZoneChoice> for String {
    fn from(z: TimeZoneChoice) -> Self {
        z.to_string()
    }
}

/// `HH:MM:SS.mmm` in UTC.
pub fn hms_ms(t: Epoch) -> String {
    qn_core::time::format(t, "%H:%M:%S%.3f")
}

/// `YYYY-MM-DD HH:MM:SS.mmm` in the given zone.
pub fn date_time_ms(t: Epoch, tz: TimeZoneChoice) -> String {
    tz.format(t, "%Y-%m-%d %H:%M:%S%.3f")
}

/// `YYYY-MM-DD HH:MM:SS` in the given zone.
pub fn date_time(t: Epoch, tz: TimeZoneChoice) -> String {
    tz.format(t, "%Y-%m-%d %H:%M:%S")
}

/// Samples this far ahead of the clock are treated as clock skew, not latency.
pub const CLOCK_SKEW_AHEAD_S: f64 = 2.0;

/// Latency text for the status bar and channel badges. A negative value (samples
/// newer than the clock) is shown as zero, never with a minus sign.
pub fn latency_text(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "—".into();
    }
    duration(seconds.max(0.0))
}

/// Whether `seconds` (`now − newest sample`) means the data are more than
/// [`CLOCK_SKEW_AHEAD_S`] ahead of the clock.
pub fn clock_ahead(seconds: f64) -> bool {
    seconds.is_finite() && seconds < -CLOCK_SKEW_AHEAD_S
}

/// What the status-bar network-time dot means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtpHealth {
    /// A recent successful sync.
    Synced,
    /// Last success is older than two sync intervals.
    Stale,
    /// Never synced, or the latest attempt failed.
    Error,
}

/// Green when synced, amber when the last success is older than two intervals,
/// red when there is an error or the clock has never synced.
pub fn ntp_health(
    synced: bool,
    error: bool,
    last_sync: Option<f64>,
    now: f64,
    interval_s: f64,
) -> NtpHealth {
    if error || !synced || last_sync.is_none() {
        return NtpHealth::Error;
    }
    let age = now - last_sync.unwrap_or(now);
    if age > 2.0 * interval_s.max(1.0) {
        NtpHealth::Stale
    } else {
        NtpHealth::Synced
    }
}

/// A compact duration such as `850 ms`, `12.3 s`, `4 min 05 s`, `2 h 10 min`.
pub fn duration(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "—".into();
    }
    let s = seconds.abs();
    let sign = if seconds < 0.0 { "-" } else { "" };
    if s < 1.0 {
        format!("{sign}{:.0} ms", s * 1000.0)
    } else if s < 60.0 {
        format!("{sign}{s:.1} s")
    } else if s < 3600.0 {
        let m = (s / 60.0).floor();
        format!("{sign}{m:.0} min {:02.0} s", (s - 60.0 * m).floor())
    } else {
        let h = (s / 3600.0).floor();
        format!(
            "{sign}{h:.0} h {:02.0} min",
            ((s - 3600.0 * h) / 60.0).floor()
        )
    }
}

/// A "nice" tick step (1, 2, 5 × 10ⁿ seconds, or calendar-friendly minutes/hours) giving
/// roughly `target` ticks across `span` seconds.
pub fn nice_time_step(span: f64, target: f64) -> f64 {
    const STEPS: &[f64] = &[
        0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0,
        60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0, 10800.0, 21600.0, 43200.0,
        86400.0,
    ];
    let raw = (span / target.max(1.0)).max(1e-6);
    STEPS
        .iter()
        .copied()
        .find(|&s| s >= raw)
        .unwrap_or(86400.0 * (raw / 86400.0).ceil())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_offsets() {
        assert_eq!(TimeZoneChoice::parse("UTC"), Some(TimeZoneChoice::Utc));
        assert_eq!(TimeZoneChoice::parse("local"), Some(TimeZoneChoice::Local));
        assert_eq!(TimeZoneChoice::parse("+8"), Some(TimeZoneChoice::UTC8));
        assert_eq!(
            TimeZoneChoice::parse("UTC+08:00"),
            Some(TimeZoneChoice::UTC8)
        );
        assert_eq!(
            TimeZoneChoice::parse("utc-05:30"),
            Some(TimeZoneChoice::FixedOffset { minutes: -330 })
        );
        assert_eq!(
            TimeZoneChoice::parse("+0930"),
            Some(TimeZoneChoice::FixedOffset { minutes: 570 })
        );
        assert_eq!(
            TimeZoneChoice::parse("+14"),
            Some(TimeZoneChoice::FixedOffset { minutes: 840 })
        );
        assert_eq!(TimeZoneChoice::parse("-13"), None);
        assert_eq!(TimeZoneChoice::parse("+8:75"), None);
        assert_eq!(TimeZoneChoice::parse("Mars"), None);
        assert_eq!(TimeZoneChoice::parse(""), None);
    }

    #[test]
    fn display_round_trips() {
        for z in [
            TimeZoneChoice::Utc,
            TimeZoneChoice::Local,
            TimeZoneChoice::UTC8,
            TimeZoneChoice::FixedOffset { minutes: -330 },
        ] {
            assert_eq!(TimeZoneChoice::parse(&z.to_string()), Some(z));
            assert_eq!(TimeZoneChoice::try_from(String::from(z)), Ok(z));
        }
    }

    #[test]
    fn fixed_offset_formatting() {
        let t = qn_core::time::from_ymdhms(2024, 4, 2, 23, 58, 9.5);
        assert_eq!(
            date_time_ms(t, TimeZoneChoice::Utc),
            "2024-04-02 23:58:09.500"
        );
        assert_eq!(
            date_time_ms(t, TimeZoneChoice::UTC8),
            "2024-04-03 07:58:09.500"
        );
        assert_eq!(
            date_time(t, TimeZoneChoice::FixedOffset { minutes: -330 }),
            "2024-04-02 18:28:09"
        );
        assert_eq!(hms_ms(t), "23:58:09.500");
        assert_eq!(TimeZoneChoice::UTC8.label(t), "UTC+08:00");
        assert_eq!(TimeZoneChoice::UTC8.offset_minutes(t), 480);
    }

    #[test]
    fn local_zone_smoke() {
        let t = qn_core::time::from_ymdhms(2024, 1, 1, 0, 0, 0.0);
        let off = TimeZoneChoice::Local.offset_minutes(t);
        assert!((-720..=840).contains(&off));
        assert!(TimeZoneChoice::Local.label(t).starts_with("Local (UTC"));
        assert_eq!(TimeZoneChoice::Local.format(t, "%Y").len(), 4);
    }

    #[test]
    fn durations() {
        assert_eq!(duration(0.85), "850 ms");
        assert_eq!(duration(12.34), "12.3 s");
        assert_eq!(duration(245.0), "4 min 05 s");
        assert_eq!(duration(7800.0), "2 h 10 min");
        assert_eq!(duration(-2.0), "-2.0 s");
        assert_eq!(duration(f64::NAN), "—");
        assert_eq!(latency_text(-0.025), "0 ms");
        assert_eq!(latency_text(0.0), "0 ms");
        assert_eq!(latency_text(1.5), duration(1.5));
        assert_eq!(latency_text(f64::NAN), "—");
        assert!(!clock_ahead(-0.025));
        assert!(!clock_ahead(-CLOCK_SKEW_AHEAD_S));
        assert!(clock_ahead(-2.1));
        assert!(!clock_ahead(3.0));
    }

    #[test]
    fn network_time_dot_is_green_amber_or_red() {
        let interval = 600.0;
        assert_eq!(
            ntp_health(true, false, Some(1_000.0), 1_100.0, interval),
            NtpHealth::Synced
        );
        assert_eq!(
            ntp_health(true, false, Some(0.0), 2.0 * interval + 1.0, interval),
            NtpHealth::Stale
        );
        assert_eq!(
            ntp_health(true, false, Some(0.0), 2.0 * interval, interval),
            NtpHealth::Synced
        );
        assert_eq!(
            ntp_health(false, false, None, 0.0, interval),
            NtpHealth::Error
        );
        assert_eq!(
            ntp_health(true, true, Some(1_000.0), 1_010.0, interval),
            NtpHealth::Error
        );
    }

    #[test]
    fn nice_steps() {
        assert_eq!(nice_time_step(60.0, 6.0), 10.0);
        assert_eq!(nice_time_step(1.0, 10.0), 0.1);
        assert_eq!(nice_time_step(3600.0, 6.0), 600.0);
        assert_eq!(nice_time_step(50.0, 6.0), 10.0);
        assert!(nice_time_step(1e7, 5.0) >= 86400.0);
    }
}
