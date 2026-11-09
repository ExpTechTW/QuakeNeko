//! Absolute time as `f64` epoch seconds (UTC), and conversions.

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};

/// Seconds since 1970-01-01T00:00:00 UTC.
pub type Epoch = f64;

/// The current wall-clock time.
pub fn now() -> Epoch {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    d.as_secs_f64()
}

/// Builds an epoch from calendar fields (UTC). Seconds may be fractional.
///
/// # Panics
/// On an invalid date or time (e.g. month 13); use [`try_from_ymdhms`] for
/// fields that come from outside the program.
pub fn from_ymdhms(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: f64) -> Epoch {
    try_from_ymdhms(year, month, day, hour, min, sec).expect("valid calendar date")
}

/// Builds an epoch from calendar fields (UTC), or `None` if they do not form
/// a valid date and time (seconds must be finite and in `[0, 60)`).
pub fn try_from_ymdhms(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: f64,
) -> Option<Epoch> {
    if !(0.0..60.0).contains(&sec) {
        return None;
    }
    let whole = sec.floor();
    let base = Utc
        .with_ymd_and_hms(year, month, day, hour, min, whole as u32)
        .single()?;
    Some(base.timestamp() as f64 + (sec - whole))
}

/// Builds an epoch from year, day-of-year (1-based) and time of day — the
/// fields a miniSEED 2 BTIME carries.
pub fn from_year_doy(year: i32, doy: u32, hour: u32, min: u32, sec: f64) -> Epoch {
    let jan1 = from_ymdhms(year, 1, 1, 0, 0, 0.0);
    jan1 + (doy as f64 - 1.0) * 86_400.0 + hour as f64 * 3600.0 + min as f64 * 60.0 + sec
}

/// Converts to a chrono UTC datetime (nanosecond-rounded).
pub fn to_datetime(t: Epoch) -> DateTime<Utc> {
    let secs = t.floor();
    let mut nanos = ((t - secs) * 1e9).round() as i64;
    let mut secs = secs as i64;
    if nanos >= 1_000_000_000 {
        secs += 1;
        nanos -= 1_000_000_000;
    }
    Utc.timestamp_opt(secs, nanos as u32)
        .single()
        .unwrap_or_default()
}

/// Converts from a chrono UTC datetime.
pub fn from_datetime(dt: DateTime<Utc>) -> Epoch {
    dt.timestamp() as f64 + dt.timestamp_subsec_nanos() as f64 * 1e-9
}

/// Formats as ISO-8601 with millisecond precision: `2024-04-02T23:58:09.123Z`.
pub fn format_iso(t: Epoch) -> String {
    to_datetime(t).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Formats with a chrono `strftime` pattern in UTC.
pub fn format(t: Epoch, pattern: &str) -> String {
    to_datetime(t).format(pattern).to_string()
}

/// Formats for FDSN web-service query parameters: `2024-04-02T23:58:09.123456`.
pub fn format_fdsn(t: Epoch) -> String {
    to_datetime(t).format("%Y-%m-%dT%H:%M:%S%.6f").to_string()
}

/// Parses the common ISO-8601 / FDSN spellings, always as UTC:
/// `2024-04-02T23:58:09.5Z`, `2024-04-02T23:58:09`, `2024-04-02 23:58:09`,
/// `2024-04-02T23:58`, `2024-04-02`, and RFC 3339 with an offset.
pub fn parse(s: &str) -> Option<Epoch> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(from_datetime(dt.with_timezone(&Utc)));
    }
    let s = s.trim_end_matches('Z');
    const PATTERNS: [&str; 4] = [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ];
    for p in PATTERNS {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, p) {
            return Some(from_datetime(n.and_utc()));
        }
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(from_datetime(d.and_hms_opt(0, 0, 0)?.and_utc()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    #[test]
    fn ymdhms_matches_known_epoch() {
        // 2024-04-02T23:58:09Z — Hualien M7.2 origin (CWA), whole seconds.
        assert_eq!(from_ymdhms(2024, 4, 2, 23, 58, 9.0), 1_712_102_289.0);
        assert_abs_diff_eq!(from_ymdhms(1970, 1, 1, 0, 0, 0.25), 0.25);
    }

    #[test]
    fn try_from_ymdhms_rejects_invalid_fields() {
        assert_eq!(try_from_ymdhms(2024, 13, 1, 0, 0, 0.0), None);
        assert_eq!(try_from_ymdhms(2023, 2, 29, 0, 0, 0.0), None);
        assert_eq!(try_from_ymdhms(2024, 1, 1, 24, 0, 0.0), None);
        assert_eq!(try_from_ymdhms(2024, 1, 1, 0, 60, 0.0), None);
        assert_eq!(try_from_ymdhms(2024, 1, 1, 0, 0, 60.0), None);
        assert_eq!(try_from_ymdhms(2024, 1, 1, 0, 0, -0.5), None);
        assert_eq!(try_from_ymdhms(2024, 1, 1, 0, 0, f64::NAN), None);
        assert_eq!(
            try_from_ymdhms(2024, 2, 29, 12, 0, 1.5),
            Some(from_ymdhms(2024, 2, 29, 12, 0, 1.5))
        );
    }

    #[test]
    #[should_panic(expected = "valid calendar date")]
    fn from_ymdhms_panics_on_invalid_date() {
        from_ymdhms(2024, 2, 30, 0, 0, 0.0);
    }

    #[test]
    fn year_doy_matches_calendar() {
        // 2024 is a leap year: DOY 93 is April 2.
        assert_eq!(
            from_year_doy(2024, 93, 23, 58, 9.0),
            from_ymdhms(2024, 4, 2, 23, 58, 9.0)
        );
        assert_eq!(
            from_year_doy(2023, 365, 0, 0, 0.0),
            from_ymdhms(2023, 12, 31, 0, 0, 0.0)
        );
    }

    #[test]
    fn iso_round_trip_keeps_milliseconds() {
        let t = from_ymdhms(2026, 11, 7, 12, 34, 56.789);
        let s = format_iso(t);
        assert_eq!(s, "2026-11-07T12:34:56.789Z");
        assert_abs_diff_eq!(parse(&s).unwrap(), t, epsilon = 1e-6);
    }

    #[test]
    fn parse_accepts_common_spellings() {
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.0);
        for s in [
            "2024-04-02T23:58:09Z",
            "2024-04-02T23:58:09",
            "2024-04-02 23:58:09",
            "2024-04-02T23:58:09.000000",
            "2024-04-03T07:58:09+08:00",
        ] {
            assert_abs_diff_eq!(parse(s).unwrap(), t, epsilon = 1e-6);
        }
        assert_eq!(parse("2024-04-02T23:58"), Some(t - 9.0));
        assert_eq!(
            parse("2024-04-02"),
            Some(from_ymdhms(2024, 4, 2, 0, 0, 0.0))
        );
        assert_eq!(parse("not a time"), None);
    }

    #[test]
    fn fdsn_format_has_microseconds() {
        let t = from_ymdhms(2024, 4, 2, 23, 58, 9.5);
        assert_eq!(format_fdsn(t), "2024-04-02T23:58:09.500000");
    }

    #[test]
    fn datetime_round_trip_handles_negative_and_rounding() {
        for t in [-1.5, 0.0, 0.999_999_999_9, 1_712_102_289.123_456] {
            assert_abs_diff_eq!(from_datetime(to_datetime(t)), t, epsilon = 1e-6);
        }
    }

    #[test]
    fn now_is_recent() {
        assert!(now() > from_ymdhms(2025, 1, 1, 0, 0, 0.0));
    }
}
