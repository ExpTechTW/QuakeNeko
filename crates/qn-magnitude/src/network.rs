//! Network magnitudes from station magnitudes: the combination rules of
//! gdms-eq (ML: mean of those within 0.5 of the median; Mpd: median of those
//! within 0.5 of the median; Mw: median) and the usual alternatives.

use qn_core::{MagType, Magnitude, StationMagnitude};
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

/// A combination rule and the fewest used stations that give a magnitude.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkRule {
    /// How to combine.
    pub combine: Combine,
    /// Fewer used stations than this (at least 1) give no magnitude.
    pub min_stations: usize,
}

impl NetworkRule {
    /// gdms-eq's ML rule: mean within 0.5 of the median, at least 2 stations.
    pub fn gdms_ml() -> Self {
        Self {
            combine: Combine::MeanWithinMedian { tolerance: 0.5 },
            min_stations: 2,
        }
    }

    /// gdms-eq's Mpd rule: median within 0.5 of the median, at least 1 station.
    pub fn gdms_mpd() -> Self {
        Self {
            combine: Combine::MedianWithinMedian { tolerance: 0.5 },
            min_stations: 1,
        }
    }

    /// gdms-eq's Mw rule: median of all, at least 2 stations.
    pub fn gdms_mw() -> Self {
        Self {
            combine: Combine::Median,
            min_stations: 2,
        }
    }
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

/// Combines the station magnitudes of `mag_type` (others are ignored; `NaN`
/// values are kept but never used) into a network magnitude. Returns `None`
/// when fewer than `rule.min_stations` (at least 1) are used. The returned
/// station magnitudes carry the `used` flags; the uncertainty is [`spread`]
/// of the used values (`NaN` below two).
pub fn network_magnitude(
    mag_type: MagType,
    stations: &[StationMagnitude],
    rule: &NetworkRule,
) -> Option<Magnitude> {
    let mut sms: Vec<StationMagnitude> = stations
        .iter()
        .filter(|s| s.mag_type == mag_type)
        .cloned()
        .collect();
    let finite: Vec<usize> = (0..sms.len())
        .filter(|&i| sms[i].value.is_finite())
        .collect();
    let values: Vec<f64> = finite.iter().map(|&i| sms[i].value).collect();
    let (used, value) = combine_values(&values, rule.combine);
    sms.iter_mut().for_each(|s| s.used = false);
    for (k, &i) in finite.iter().enumerate() {
        sms[i].used = used[k];
    }
    let used_values: Vec<f64> = values
        .iter()
        .zip(&used)
        .filter(|(_, u)| **u)
        .map(|(v, _)| *v)
        .collect();
    if used_values.len() < rule.min_stations.max(1) || !value.is_finite() {
        return None;
    }
    Some(Magnitude {
        mag_type,
        value,
        uncertainty: spread(&used_values),
        station_magnitudes: sms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::StationId;

    fn sm(t: MagType, v: f64) -> StationMagnitude {
        StationMagnitude {
            station: StationId::new("TW", "A"),
            channel: "HH?".into(),
            mag_type: t,
            value: v,
            amplitude: 1.0,
            period: None,
            distance_km: 10.0,
            used: true,
        }
    }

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
    fn network_magnitude_filters_types_and_nan() {
        let st = vec![
            sm(MagType::ML, 3.0),
            sm(MagType::ML, 3.2),
            sm(MagType::Mw, 9.0),
            sm(MagType::ML, f64::NAN),
            sm(MagType::ML, 4.5),
        ];
        let m = network_magnitude(MagType::ML, &st, &NetworkRule::gdms_ml()).unwrap();
        assert_eq!(m.mag_type, MagType::ML);
        assert_eq!(m.station_magnitudes.len(), 4);
        assert!((m.value - 3.1).abs() < 1e-12);
        assert_eq!(m.n_used(), 2);
        assert!(!m.station_magnitudes[2].used && !m.station_magnitudes[3].used);
        assert!((m.uncertainty - spread(&[3.0, 3.2])).abs() < 1e-12);
        // Too few.
        let rule = NetworkRule {
            min_stations: 3,
            ..NetworkRule::gdms_ml()
        };
        assert!(network_magnitude(MagType::ML, &st, &rule).is_none());
        assert!(network_magnitude(MagType::Md, &st, &NetworkRule::gdms_mpd()).is_none());
        let one = network_magnitude(
            MagType::Mw,
            &st,
            &NetworkRule {
                min_stations: 0,
                ..NetworkRule::gdms_mw()
            },
        )
        .unwrap();
        assert_eq!(one.value, 9.0);
        assert!(one.uncertainty.is_nan());
    }

    #[test]
    fn serde_names() {
        let r = NetworkRule::gdms_ml();
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains("mean_within_median"));
        assert_eq!(serde_json::from_str::<NetworkRule>(&s).unwrap(), r);
    }
}
