//! Whether a network magnitude may be inaccurate, apart from being a lower
//! bound ([`crate::qualifier`]): the reasons a reviewer should look twice at
//! a value even though its method did not saturate.
//!
//! 1. **Short window** (near-field Mw): the S window is shorter than the
//!    source duration at more than [`SHORT_WINDOW_SHARE`] of the stations.
//!    The duration is the GCMT one, twice the half duration
//!    `1.05 × 10⁻⁸ M₀^⅓` (M₀ in dyne·cm; Ekström, Nettles & Dziewoński
//!    2012), of the event's reported magnitude (its headline before these
//!    warnings), else of the Mw itself: the window cannot hold the whole
//!    source pulse.
//! 2. **Moment magnitudes disagree** (Mw, Mw*, Mwp, Mwpd): one lies at least
//!    [`MOMENT_MISMATCH`] from the median of at least
//!    [`MOMENT_MIN_OTHERS`] other moment magnitudes of the event that are
//!    not lower bounds, or at least [`BELOW_LOWER_BOUND`] below another
//!    scale's lower bound.
//! 3. **Near the rupture** (ML, ML*, Mj, Md): from a reported magnitude of
//!    [`NEAR_RUPTURE_FROM`], more than [`NEAR_RUPTURE_SHARE`] of the
//!    stations lie within one rupture length of the epicentre — Wells &
//!    Coppersmith's (1994, BSSA 84, Table 2A, all slip types) subsurface
//!    rupture length `log10 RLD = −2.44 + 0.59 M` — where a point-source
//!    distance term does not hold.
//! 4. **Scatter**: the station values' standard deviation exceeds
//!    [`SCATTER_MAX`] with at least [`SCATTER_MIN_STATIONS`] stations.
//! 5. **Few stations**: fewer than [`MIN_STATIONS`].
//!
//! Thresholds are inclusive where the rule says "at least" (to 1e-9).

use qn_core::{MagType, Magnitude};
use serde::{Deserialize, Serialize};

use crate::compute::MagnitudeReport;
use crate::mwp::moment_of_mw;
use crate::network::median;

/// Rule 1: more than this share of the Mw stations with a window shorter
/// than the source duration.
pub const SHORT_WINDOW_SHARE: f64 = 0.25;
/// Rule 2: a moment magnitude this far (or farther) from the others'
/// median.
pub const MOMENT_MISMATCH: f64 = 0.3;
/// Rule 2: the median needs at least this many other moment magnitudes.
pub const MOMENT_MIN_OTHERS: usize = 2;
/// Rule 2: a moment magnitude this far (or farther) below another scale's
/// lower bound.
pub const BELOW_LOWER_BOUND: f64 = 0.2;
/// Rule 3: more than this share of the stations within one rupture length.
pub const NEAR_RUPTURE_SHARE: f64 = 0.10;
/// Rule 3 applies from this reported magnitude up.
pub const NEAR_RUPTURE_FROM: f64 = 6.0;
/// Rule 4: a station scatter (SD) above this.
pub const SCATTER_MAX: f64 = 0.35;
/// Rule 4 needs at least this many stations.
pub const SCATTER_MIN_STATIONS: usize = 3;
/// Rule 5: fewer stations than this.
pub const MIN_STATIONS: usize = 3;
/// GCMT's half duration per cube root of the moment, s per (dyne·cm)^⅓.
pub const HALF_DURATION_PER_MOMENT_CBRT: f64 = 1.05e-8;
/// Wells & Coppersmith (1994) subsurface rupture length, all slip types:
/// `log10 RLD = a + b M`.
pub const RLD_A: f64 = -2.44;
/// See [`RLD_A`].
pub const RLD_B: f64 = 0.59;

/// The moment magnitudes rule 2 compares.
pub const MOMENT_TYPES: [MagType; 5] = [
    MagType::Mw,
    MagType::MwStar,
    MagType::Mwp,
    MagType::Mwpd,
    MagType::Mww,
];
/// The scales rule 3 checks (their distance terms assume a point source).
pub const NEAR_RUPTURE_TYPES: [MagType; 4] =
    [MagType::ML, MagType::MlStar, MagType::Mj, MagType::Md];

const EPS: f64 = 1e-9;

/// Why a magnitude may be inaccurate, with the numbers that say so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum WarningReason {
    /// Rule 1: `short` of `n` Mw windows are shorter than the source
    /// duration `duration_s`.
    ShortWindow {
        short: usize,
        n: usize,
        duration_s: f64,
    },
    /// Rule 2: `diff` from the median `median` of `count` other moment
    /// magnitudes.
    MomentMismatch {
        median: f64,
        diff: f64,
        count: usize,
    },
    /// Rule 2: `diff` below `scale`'s lower bound `bound`.
    BelowLowerBound {
        scale: String,
        bound: f64,
        diff: f64,
    },
    /// Rule 3: `near` of `n` stations within the rupture length `length_km`
    /// of a magnitude `magnitude` event.
    NearRupture {
        near: usize,
        n: usize,
        length_km: f64,
        magnitude: f64,
    },
    /// Rule 4: station scatter `sigma` from `n` stations.
    Scatter { sigma: f64, n: usize },
    /// Rule 5: only `n` stations.
    FewStations { n: usize },
}

impl WarningReason {
    /// The `snake_case` name the views and files carry.
    pub fn code(&self) -> &'static str {
        match self {
            Self::ShortWindow { .. } => "short_window",
            Self::MomentMismatch { .. } => "moment_mismatch",
            Self::BelowLowerBound { .. } => "below_lower_bound",
            Self::NearRupture { .. } => "near_rupture",
            Self::Scatter { .. } => "scatter",
            Self::FewStations { .. } => "few_stations",
        }
    }
}

/// The source duration, s, of a magnitude `m` event: twice GCMT's half
/// duration `1.05 × 10⁻⁸ M₀^⅓`, M₀ in dyne·cm (5.9 s half duration for the
/// 2026-07-28 Kumamoto M₀ 1.82 × 10²⁶ dyne·cm, as GCMT reported).
pub fn source_duration_s(m: f64) -> f64 {
    2.0 * HALF_DURATION_PER_MOMENT_CBRT * (moment_of_mw(m) * 1e7).cbrt()
}

/// Wells & Coppersmith's (1994) subsurface rupture length, km, of a
/// magnitude `m` event, all slip types.
pub fn rupture_length_km(m: f64) -> f64 {
    10f64.powf(RLD_A + RLD_B * m)
}

/// What the station-level rules read of a measurement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WarningFacts {
    /// Mw: the S window length of each station fitted, s.
    pub mw_windows_s: Vec<f64>,
    /// ML, ML*, Mj, Md: the epicentral distances of the stations used, km.
    pub epicentral_km: Vec<(MagType, Vec<f64>)>,
}

impl WarningFacts {
    /// The epicentral distances of `t`'s stations (empty when unknown).
    fn distances(&self, t: MagType) -> &[f64] {
        self.epicentral_km
            .iter()
            .find(|(k, _)| *k == t)
            .map_or(&[], |(_, d)| d.as_slice())
    }
}

impl MagnitudeReport {
    /// The facts [`magnitude_warnings`] reads from these measurements: the
    /// Mw windows, and the epicentral distances of the stations ML, ML*, Mj
    /// and Md used.
    pub fn warning_facts(&self) -> WarningFacts {
        let used = |v: Vec<(bool, f64)>| -> Vec<f64> {
            v.into_iter().filter(|(u, _)| *u).map(|(_, d)| d).collect()
        };
        let ml = |r: &Option<crate::MlResult>| {
            r.as_ref()
                .map(|r| used(r.stations.iter().map(|s| (s.used, s.delta_km)).collect()))
        };
        let mut epicentral_km = Vec::new();
        for (t, d) in [
            (MagType::ML, ml(&self.ml)),
            (MagType::MlStar, ml(&self.ml_star)),
            (
                MagType::Mj,
                self.mj
                    .as_ref()
                    .map(|r| used(r.stations.iter().map(|s| (s.used, s.delta_km)).collect())),
            ),
            (
                MagType::Md,
                self.md
                    .as_ref()
                    .map(|r| used(r.stations.iter().map(|s| (s.used, s.delta_km)).collect())),
            ),
        ] {
            if let Some(d) = d {
                epicentral_km.push((t, d));
            }
        }
        WarningFacts {
            mw_windows_s: self.mw.as_ref().map_or_else(Vec::new, |r| {
                r.stations.iter().map(|s| s.window_s).collect()
            }),
            epicentral_km,
        }
    }
}

/// The warnings of each of `magnitudes` (finite values only) that has any,
/// by the module's rules: `lower_bound` tells which are lower bounds,
/// `facts` the station-level facts, `reported` the event's reported
/// magnitude (its headline before these warnings; `None` when unknown).
pub fn magnitude_warnings(
    magnitudes: &[Magnitude],
    lower_bound: impl Fn(&Magnitude) -> bool,
    facts: &WarningFacts,
    reported: Option<f64>,
) -> Vec<(MagType, Vec<WarningReason>)> {
    let reported = reported.filter(|m| m.is_finite());
    let finite: Vec<&Magnitude> = magnitudes.iter().filter(|m| m.value.is_finite()).collect();
    let mut out = Vec::new();
    for m in &finite {
        let mut reasons = Vec::new();
        if m.mag_type == MagType::Mw
            && let Some(r) = short_window(&facts.mw_windows_s, reported.unwrap_or(m.value))
        {
            reasons.push(r);
        }
        if MOMENT_TYPES.contains(&m.mag_type) {
            let others: Vec<f64> = finite
                .iter()
                .filter(|o| o.mag_type != m.mag_type && MOMENT_TYPES.contains(&o.mag_type))
                .filter(|o| !lower_bound(o))
                .map(|o| o.value)
                .collect();
            if others.len() >= MOMENT_MIN_OTHERS {
                let med = median(&others);
                let diff = (m.value - med).abs();
                if diff >= MOMENT_MISMATCH - EPS {
                    reasons.push(WarningReason::MomentMismatch {
                        median: med,
                        diff,
                        count: others.len(),
                    });
                }
            }
            let below = finite
                .iter()
                .filter(|o| o.mag_type != m.mag_type && lower_bound(o))
                .map(|o| (o, o.value - m.value))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((o, diff)) = below
                && diff >= BELOW_LOWER_BOUND - EPS
            {
                reasons.push(WarningReason::BelowLowerBound {
                    scale: o.mag_type.to_string(),
                    bound: o.value,
                    diff,
                });
            }
        }
        if NEAR_RUPTURE_TYPES.contains(&m.mag_type)
            && let Some(mag) = reported.filter(|r| *r >= NEAR_RUPTURE_FROM - EPS)
            && let Some(r) = near_rupture(facts.distances(m.mag_type), mag)
        {
            reasons.push(r);
        }
        let n = m.n_used();
        if n >= SCATTER_MIN_STATIONS && m.uncertainty.is_finite() && m.uncertainty > SCATTER_MAX {
            reasons.push(WarningReason::Scatter {
                sigma: m.uncertainty,
                n,
            });
        }
        if n < MIN_STATIONS {
            reasons.push(WarningReason::FewStations { n });
        }
        if !reasons.is_empty() {
            out.push((m.mag_type, reasons));
        }
    }
    out
}

/// Rule 1 for windows `windows_s` and an event of magnitude `m`.
fn short_window(windows_s: &[f64], m: f64) -> Option<WarningReason> {
    let windows: Vec<f64> = windows_s
        .iter()
        .copied()
        .filter(|w| w.is_finite())
        .collect();
    if windows.is_empty() || !m.is_finite() {
        return None;
    }
    let duration_s = source_duration_s(m);
    let short = windows.iter().filter(|w| **w < duration_s).count();
    (short as f64 > SHORT_WINDOW_SHARE * windows.len() as f64).then_some(
        WarningReason::ShortWindow {
            short,
            n: windows.len(),
            duration_s,
        },
    )
}

/// Rule 3 for epicentral distances `distances_km` and an event of
/// magnitude `m`.
fn near_rupture(distances_km: &[f64], m: f64) -> Option<WarningReason> {
    let d: Vec<f64> = distances_km
        .iter()
        .copied()
        .filter(|d| d.is_finite())
        .collect();
    if d.is_empty() {
        return None;
    }
    let length_km = rupture_length_km(m);
    let near = d.iter().filter(|x| **x <= length_km).count();
    (near as f64 > NEAR_RUPTURE_SHARE * d.len() as f64).then_some(WarningReason::NearRupture {
        near,
        n: d.len(),
        length_km,
        magnitude: m,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{StationId, StationMagnitude};

    fn mag(t: MagType, value: f64, sd: f64, n: usize) -> Magnitude {
        Magnitude {
            mag_type: t,
            value,
            uncertainty: sd,
            station_magnitudes: (0..n)
                .map(|i| StationMagnitude {
                    station: StationId::new("JP", &format!("S{i}")),
                    channel: "HN?".into(),
                    mag_type: t,
                    value,
                    amplitude: 1.0,
                    period: None,
                    distance_km: 10.0,
                    used: true,
                })
                .collect(),
        }
    }

    fn codes(w: &[(MagType, Vec<WarningReason>)], t: MagType) -> Vec<&'static str> {
        w.iter()
            .find(|(k, _)| *k == t)
            .map_or_else(Vec::new, |(_, r)| {
                r.iter().map(WarningReason::code).collect()
            })
    }

    fn none(_: &Magnitude) -> bool {
        false
    }

    /// GCMT's scaling gives Kumamoto's half duration (M₀ 1.82e26 dyne·cm,
    /// Mw 6.77 by ⅔(log M₀ − 16.1)): 5.9 s; W&C's RLD of M 6.65 is 30 km.
    #[test]
    fn duration_and_rupture_length() {
        let mw = 2.0 / 3.0 * (1.82e26f64.log10() - 16.1);
        assert!((source_duration_s(mw) / 2.0 - 5.9).abs() < 0.1);
        assert!((source_duration_s(6.30) - 6.9).abs() < 0.05);
        assert!((rupture_length_km(6.65) - 30.4).abs() < 0.1);
        assert!((rupture_length_km(6.0) - 10f64.powf(1.1)).abs() < 1e-9);
    }

    /// Rule 1: more than 25 % of the windows shorter than the duration of
    /// the reported magnitude (else the Mw's own).
    #[test]
    fn short_windows() {
        let td = source_duration_s(6.65);
        let mw = [mag(MagType::Mw, 6.3, 0.2, 8)];
        let facts = |short: usize| WarningFacts {
            mw_windows_s: (0..8)
                .map(|i| if i < short { td - 0.01 } else { td + 0.01 })
                .collect(),
            ..WarningFacts::default()
        };
        // 2 of 8 is 25 %: not more.
        assert!(
            codes(
                &magnitude_warnings(&mw, none, &facts(2), Some(6.65)),
                MagType::Mw
            )
            .is_empty()
        );
        let w = magnitude_warnings(&mw, none, &facts(3), Some(6.65));
        assert_eq!(codes(&w, MagType::Mw), ["short_window"]);
        match &w[0].1[0] {
            WarningReason::ShortWindow {
                short,
                n,
                duration_s,
            } => {
                assert_eq!((*short, *n), (3, 8));
                assert!((duration_s - td).abs() < 1e-12);
            }
            other => panic!("{other:?}"),
        }
        // Without a reported magnitude, the Mw's own (6.3: shorter duration).
        assert!(codes(&magnitude_warnings(&mw, none, &facts(3), None), MagType::Mw).is_empty());
        // Only Mw reads the windows.
        let ml = [mag(MagType::ML, 6.3, 0.2, 8)];
        assert!(magnitude_warnings(&ml, none, &facts(8), Some(6.65)).is_empty());
    }

    /// Rule 2: 0.3 from the median of two or more other moment magnitudes
    /// that are not lower bounds; 0.2 below another scale's lower bound.
    #[test]
    fn moment_magnitudes_disagree() {
        let set = |mw: f64| {
            vec![
                mag(MagType::Mw, mw, 0.2, 10),
                mag(MagType::Mwp, 6.65, 0.2, 10),
                mag(MagType::Mwpd, 6.71, 0.2, 10),
                mag(MagType::MbBb, 5.0, 0.2, 10),
            ]
        };
        let w = magnitude_warnings(&set(6.30), none, &WarningFacts::default(), None);
        assert_eq!(codes(&w, MagType::Mw), ["moment_mismatch"]);
        match &w[0].1[0] {
            WarningReason::MomentMismatch {
                median,
                diff,
                count,
            } => {
                assert!((median - 6.68).abs() < 1e-9 && (diff - 0.38).abs() < 1e-9);
                assert_eq!(*count, 2);
            }
            other => panic!("{other:?}"),
        }
        // Mwp (median of Mw and Mwpd 6.505) and Mwpd (6.475) agree well enough.
        assert!(codes(&w, MagType::Mwp).is_empty() && codes(&w, MagType::Mwpd).is_empty());
        // Exactly 0.3 counts, just under does not (mB_BB is no moment magnitude).
        let w = magnitude_warnings(&set(6.38), none, &WarningFacts::default(), None);
        assert_eq!(codes(&w, MagType::Mw), ["moment_mismatch"]);
        let w = magnitude_warnings(&set(6.39), none, &WarningFacts::default(), None);
        assert!(codes(&w, MagType::Mw).is_empty());
        // A lower bound among the others does not count towards the median
        // (one other is left), though Mw lies 0.41 below it.
        let lb = |m: &Magnitude| m.mag_type == MagType::Mwpd;
        let w = magnitude_warnings(&set(6.30), lb, &WarningFacts::default(), None);
        assert_eq!(codes(&w, MagType::Mw), ["below_lower_bound"]);
        let w = magnitude_warnings(&set(6.60), lb, &WarningFacts::default(), None);
        assert!(codes(&w, MagType::Mw).is_empty());

        // Below another scale's lower bound: 0.2 or more.
        let mags = |mw: f64| {
            vec![
                mag(MagType::Mw, mw, 0.2, 10),
                mag(MagType::Mpd, 6.55, 0.2, 10),
            ]
        };
        let mpd_lb = |m: &Magnitude| m.mag_type == MagType::Mpd;
        let w = magnitude_warnings(&mags(6.35), mpd_lb, &WarningFacts::default(), None);
        assert_eq!(codes(&w, MagType::Mw), ["below_lower_bound"]);
        match &w[0].1[0] {
            WarningReason::BelowLowerBound { scale, bound, diff } => {
                assert_eq!(scale, "Mpd");
                assert!((bound - 6.55).abs() < 1e-12 && (diff - 0.2).abs() < 1e-9);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            codes(
                &magnitude_warnings(&mags(6.36), mpd_lb, &WarningFacts::default(), None),
                MagType::Mw
            )
            .is_empty()
        );
        // Not a lower bound: no rule. Its own lower bound does not count.
        assert!(
            codes(
                &magnitude_warnings(&mags(6.0), none, &WarningFacts::default(), None),
                MagType::Mw
            )
            .is_empty()
        );
        let mw_lb = |m: &Magnitude| m.mag_type == MagType::Mw;
        assert!(magnitude_warnings(&mags(6.0), mw_lb, &WarningFacts::default(), None).is_empty());
        // The rule is for moment magnitudes only.
        let mj = vec![
            mag(MagType::Mj, 6.0, 0.2, 10),
            mag(MagType::Mpd, 6.55, 0.2, 10),
        ];
        assert!(magnitude_warnings(&mj, mpd_lb, &WarningFacts::default(), None).is_empty());
    }

    /// Rule 3: from a reported 6.0, more than 10 % of the ML, ML*, Mj, Md
    /// stations within one rupture length of the epicentre.
    #[test]
    fn stations_near_the_rupture() {
        let l = rupture_length_km(6.65);
        let facts = |near: usize| WarningFacts {
            epicentral_km: vec![(
                MagType::Mj,
                (0..20)
                    .map(|i| if i < near { l } else { l + 0.1 })
                    .collect(),
            )],
            ..WarningFacts::default()
        };
        let mj = [mag(MagType::Mj, 6.8, 0.2, 20)];
        // 2 of 20 is 10 %: not more.
        assert!(magnitude_warnings(&mj, none, &facts(2), Some(6.65)).is_empty());
        let w = magnitude_warnings(&mj, none, &facts(3), Some(6.65));
        assert_eq!(codes(&w, MagType::Mj), ["near_rupture"]);
        match &w[0].1[0] {
            WarningReason::NearRupture {
                near,
                n,
                length_km,
                magnitude,
            } => {
                assert_eq!((*near, *n), (3, 20));
                assert!((length_km - l).abs() < 1e-9 && (magnitude - 6.65).abs() < 1e-12);
            }
            other => panic!("{other:?}"),
        }
        // Below a reported 6.0, or without one: no rule.
        let small = WarningFacts {
            epicentral_km: vec![(MagType::Mj, vec![1.0; 20])],
            ..WarningFacts::default()
        };
        assert!(magnitude_warnings(&mj, none, &small, Some(5.99)).is_empty());
        assert_eq!(
            codes(
                &magnitude_warnings(&mj, none, &small, Some(6.0)),
                MagType::Mj
            ),
            ["near_rupture"]
        );
        assert!(magnitude_warnings(&mj, none, &small, None).is_empty());
        // Not for Mpd (its distances are not read).
        let mpd = [mag(MagType::Mpd, 6.8, 0.2, 20)];
        assert!(magnitude_warnings(&mpd, none, &small, Some(6.65)).is_empty());
    }

    /// Rule 4: σ above 0.35 from 3 stations or more; rule 5: under 3
    /// stations.
    #[test]
    fn scatter_and_few_stations() {
        let f = WarningFacts::default();
        let one = |sd: f64, n: usize| {
            codes(
                &magnitude_warnings(&[mag(MagType::Mpd, 5.0, sd, n)], none, &f, None),
                MagType::Mpd,
            )
        };
        assert!(one(0.35, 3).is_empty());
        assert_eq!(one(0.351, 3), ["scatter"]);
        assert_eq!(one(0.5, 2), ["few_stations"]);
        assert_eq!(one(f64::NAN, 1), ["few_stations"]);
        assert!(one(f64::NAN, 3).is_empty());
        // Non-finite values are not judged.
        assert!(
            magnitude_warnings(&[mag(MagType::Mpd, f64::NAN, 0.5, 1)], none, &f, None).is_empty()
        );
    }

    #[test]
    fn codes_and_serde() {
        let all = [
            WarningReason::ShortWindow {
                short: 1,
                n: 2,
                duration_s: 3.0,
            },
            WarningReason::MomentMismatch {
                median: 6.68,
                diff: 0.38,
                count: 2,
            },
            WarningReason::BelowLowerBound {
                scale: "Mpd".into(),
                bound: 6.55,
                diff: 0.25,
            },
            WarningReason::NearRupture {
                near: 5,
                n: 40,
                length_km: 30.4,
                magnitude: 6.65,
            },
            WarningReason::Scatter { sigma: 0.4, n: 40 },
            WarningReason::FewStations { n: 2 },
        ];
        for r in all {
            let json = serde_json::to_value(&r).unwrap();
            assert_eq!(json["code"], r.code());
            let back: WarningReason = serde_json::from_value(json).unwrap();
            assert_eq!(back, r);
        }
    }

    /// The facts come from the used stations of each measurement.
    #[test]
    fn facts_of_a_report() {
        use crate::mw::{MwResult, MwStation};
        let mut report = MagnitudeReport::default();
        assert_eq!(report.warning_facts(), WarningFacts::default());
        report.mw = Some(MwResult {
            stations: vec![MwStation {
                station: StationId::new("JP", "A"),
                instrument: "A..HN".into(),
                r_km: 10.0,
                omega0: 1.0,
                t_star: 0.0,
                mw: 6.0,
                f_lo: 0.2,
                f_hi: 20.0,
                window_s: 5.0,
            }],
            ..MwResult::empty()
        });
        let f = report.warning_facts();
        assert_eq!(f.mw_windows_s, [5.0]);
        assert!(f.distances(MagType::Mj).is_empty());
    }
}
