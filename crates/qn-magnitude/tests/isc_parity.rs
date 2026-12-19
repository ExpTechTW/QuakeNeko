//! Parity with the ISC Bulletin's station magnitudes: `mb_of` and `ms_20_of`
//! recompute the mb and Ms_20 the ISC printed for the amplitude readings of
//! two events (fixture `fixtures/isc_parity/`, see its README for the
//! source, the rows left out and the tolerance).

use qn_magnitude::{mb_of, ms_20_of};

/// The ISC prints station magnitudes to 0.1 (0.05) and its inputs rounded
/// (≤ 0.004 here), and works from its own unrounded hypocentre (≤ 0.005).
const ROW_TOLERANCE: f64 = 0.06;
/// Over many rows the printing rounds out.
const MEAN_TOLERANCE: f64 = 0.01;

struct Row {
    event: String,
    scale: String,
    station: String,
    delta: f64,
    depth: f64,
    amplitude: f64,
    period: f64,
    isc: f64,
}

fn rows() -> Vec<Row> {
    let text = include_str!("fixtures/isc_parity/isc_station_magnitudes.csv");
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("event_id,scale,station,delta_deg,depth_km,amplitude_nm,period_s,isc_mag")
    );
    lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            assert_eq!(f.len(), 8, "{l}");
            let num = |i: usize| f[i].parse::<f64>().unwrap_or_else(|e| panic!("{l}: {e}"));
            Row {
                event: f[0].to_string(),
                scale: f[1].to_string(),
                station: f[2].to_string(),
                delta: num(3),
                depth: num(4),
                amplitude: num(5),
                period: num(6),
                isc: num(7),
            }
        })
        .collect()
}

fn check(event: &str, scale: &str, expected_rows: usize, ours: impl Fn(&Row) -> f64) {
    let rows: Vec<Row> = rows()
        .into_iter()
        .filter(|r| r.event == event && r.scale == scale)
        .collect();
    assert_eq!(rows.len(), expected_rows, "{event} {scale}");
    let mut sum = 0.0;
    for r in &rows {
        let m = ours(r);
        let d = m - r.isc;
        assert!(
            d.abs() <= ROW_TOLERANCE,
            "{event} {scale} {}: ours {m:.4}, ISC {}",
            r.station,
            r.isc
        );
        sum += d;
    }
    let mean = sum / rows.len() as f64;
    assert!(
        mean.abs() <= MEAN_TOLERANCE,
        "{event} {scale}: mean {mean:+.4}"
    );
}

#[test]
fn mb_matches_the_isc_at_a_shallow_source() {
    check("624496986", "mb", 100, |r| {
        mb_of(r.amplitude, r.period, r.delta, r.depth).expect("inside the Q table")
    });
}

#[test]
fn mb_matches_the_isc_at_a_deep_source() {
    check("624436273", "mb", 68, |r| {
        mb_of(r.amplitude, r.period, r.delta, r.depth).expect("inside the Q table")
    });
}

#[test]
fn ms_20_matches_the_isc() {
    check("624496986", "Ms_20", 46, |r| {
        ms_20_of(r.amplitude, r.period, r.delta)
    });
    // The deep event has no surface-wave readings.
    assert!(
        rows()
            .iter()
            .all(|r| !(r.event == "624436273" && r.scale == "Ms_20"))
    );
}

#[test]
fn a_known_row_by_hand() {
    // THE, Afghanistan: Δ 37.69°, 352.1 nm, 1.82 s, h 16 km. The table has
    // Q 6.5 at 0 km and 6.6 at 25 km for both 37° and 38°, so
    // Q = 6.5 + 0.1·16/25 = 6.564 and mb = log10(352.1/1.82) + 6.564 − 3.
    let want = (352.1f64 / 1.82).log10() + 6.564 - 3.0;
    let got = mb_of(352.1, 1.82, 37.69, 16.0).expect("inside the Q table");
    assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    assert!((got - 5.8506).abs() < 1e-4, "{got}");
}
