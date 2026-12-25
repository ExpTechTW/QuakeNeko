//! Combining station magnitudes into a network magnitude: the rules of
//! gdms-eq (ML: mean of those within 0.5 of the median; Mpd: median of those
//! within 0.5 of the median; Mw: median) and the usual alternatives.

use serde::{Deserialize, Serialize};

/// How station magnitudes are combined.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    /// gdms-eq ML `combine`: stations within `tolerance` of the median of
    /// all are used (median of an even count = mean of the middle two); the
    /// value is their mean.
    MeanWithinMedian {
        /// Largest |station − median| used.
        tolerance: f64,
    },
    /// gdms-eq Mpd `combinePd`: stations within `tolerance` of the median of
    /// all are used; the value is their median.
    MedianWithinMedian {
        /// Largest |station − median| used.
        tolerance: f64,
    },
    /// gdms-eq Mw: the median of all.
    Median,
    /// The mean of all.
    Mean,
    /// The mean after dropping `floor(fraction · n)` values at each end.
    TrimmedMean {
        /// Fraction dropped at each end, clamped to `[0, 0.5)`.
        fraction: f64,
    },
}

/// The median of the finite values (mean of the middle two for an even
/// count); `NaN` when there are none.
pub fn median(x: &[f64]) -> f64 {
    let mut v: Vec<f64> = x.iter().copied().filter(|v| v.is_finite()).collect();
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// gdms-eq's standard deviation of the used values: `sqrt(max(Σx²/n − m², 0) ·
/// n/(n−1))`, `NaN` below two values.
pub fn spread(used: &[f64]) -> f64 {
    let n = used.len();
    if n < 2 {
        return f64::NAN;
    }
    let (s, s2) = used
        .iter()
        .fold((0.0, 0.0), |(s, s2), v| (s + v, s2 + v * v));
    let m = s / n as f64;
    ((s2 / n as f64 - m * m).max(0.0) * n as f64 / (n as f64 - 1.0)).sqrt()
}

/// [`combine_values`] of the readings' `value`s, noting in each whether it is
/// `used`: the combined value and the values used.
pub(crate) fn combine_readings<T>(
    readings: &mut [T],
    combine: Combine,
    value: impl Fn(&T) -> f64,
    used: impl Fn(&mut T) -> &mut bool,
) -> (f64, Vec<f64>) {
    let mut values: Vec<f64> = readings.iter().map(value).collect();
    let (flags, combined) = combine_values(&values, combine);
    for (reading, flag) in readings.iter_mut().zip(&flags) {
        *used(reading) = *flag;
    }
    let mut flags = flags.into_iter();
    values.retain(|_| flags.next() == Some(true));
    (combined, values)
}

/// Applies `combine` to `values` (all finite): which are used, and the value
/// (`NaN` when none is used).
pub fn combine_values(values: &[f64], combine: Combine) -> (Vec<bool>, f64) {
    let n = values.len();
    if n == 0 {
        return (vec![], f64::NAN);
    }
    let mean = |used: &[bool]| -> f64 {
        let (s, k) = values
            .iter()
            .zip(used)
            .filter(|(_, u)| **u)
            .fold((0.0, 0usize), |(s, k), (v, _)| (s + v, k + 1));
        if k == 0 { f64::NAN } else { s / k as f64 }
    };
    match combine {
        Combine::MeanWithinMedian { tolerance } => {
            let med = median(values);
            let used: Vec<bool> = values
                .iter()
                .map(|v| (v - med).abs() <= tolerance)
                .collect();
            let m = mean(&used);
            (used, m)
        }
        Combine::MedianWithinMedian { tolerance } => {
            let med = median(values);
            let used: Vec<bool> = values
                .iter()
                .map(|v| (v - med).abs() <= tolerance)
                .collect();
            let u: Vec<f64> = values
                .iter()
                .zip(&used)
                .filter(|(_, u)| **u)
                .map(|(v, _)| *v)
                .collect();
            (used, median(&u))
        }
        Combine::Median => (vec![true; n], median(values)),
        Combine::Mean => {
            let used = vec![true; n];
            let m = mean(&used);
            (used, m)
        }
        Combine::TrimmedMean { fraction } => {
            let f = if fraction.is_finite() {
                fraction.clamp(0.0, 0.499_999)
            } else {
                0.0
            };
            let k = (f * n as f64).floor() as usize;
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
            let mut used = vec![false; n];
            for &i in &order[k..n - k] {
                used[i] = true;
            }
            let m = mean(&used);
            (used, m)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn medians_and_spread() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
        assert!(median(&[]).is_nan());
        assert_eq!(median(&[f64::NAN, 1.0]), 1.0);
        assert!(spread(&[1.0]).is_nan());
        assert!((spread(&[1.0, 3.0]) - 2f64.sqrt()).abs() < 1e-12);
    }

    #[test]
    fn rules() {
        let v = [3.0, 3.1, 3.2, 3.9];
        let (u, m) = combine_values(&v, Combine::MeanWithinMedian { tolerance: 0.5 });
        assert_eq!(u, vec![true, true, true, false]);
        assert!((m - 3.1).abs() < 1e-12);
        let (u, m) = combine_values(&[1.9, 3.1], Combine::MedianWithinMedian { tolerance: 0.5 });
        assert_eq!(u, vec![false, false]);
        assert!(m.is_nan());
        let (u, m) = combine_values(&v, Combine::Median);
        assert!(u.iter().all(|&b| b));
        assert!((m - 3.15).abs() < 1e-12);
        let (_, m) = combine_values(&v, Combine::Mean);
        assert!((m - 3.3).abs() < 1e-12);
        let (u, m) = combine_values(
            &[5.0, 1.0, 3.0, 2.0, 4.0],
            Combine::TrimmedMean { fraction: 0.2 },
        );
        assert_eq!(u, vec![false, false, true, true, true]);
        assert!((m - 3.0).abs() < 1e-12);
        let (u, _) = combine_values(&[1.0, 2.0], Combine::TrimmedMean { fraction: 0.9 });
        assert_eq!(u, vec![true, true]);
        let (u, m) = combine_values(&[], Combine::Mean);
        assert!(u.is_empty() && m.is_nan());
    }

    #[test]
    fn serde_names() {
        let c = Combine::MeanWithinMedian { tolerance: 0.5 };
        let s = serde_json::to_string(&c).unwrap();
        assert!(s.contains("mean_within_median"));
        assert_eq!(serde_json::from_str::<Combine>(&s).unwrap(), c);
    }
}
