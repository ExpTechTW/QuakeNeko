//! Peterson's new low- and high-noise models (NLNM, NHNM): the reference
//! curves a spectra row in acceleration draws.
//!
//! Source: Peterson, J. (1993), *Observations and modeling of seismic
//! background noise*, U.S. Geological Survey Open-File Report 93-322. Its
//! NLNM and NHNM tables give, for each period band starting at `P` seconds,
//! `A` and `B` such that the acceleration power is `A + B·log10(T)` dB re
//! 1 (m/s²)²/Hz for periods `T` in that band. Each band runs to the next
//! row's `P`; the last one to 100 000 s. The curves are continuous: at every
//! breakpoint the two bands agree to 0.02 dB, which the tests check.

/// Shortest period the models cover, s.
pub(crate) const MODEL_T_MIN: f64 = 0.1;
/// Longest period the models cover, s.
pub(crate) const MODEL_T_MAX: f64 = 100_000.0;

/// NLNM `(P, A, B)` rows, Peterson (1993).
const NLNM: [(f64, f64, f64); 21] = [
    (0.10, -162.36, 5.64),
    (0.17, -166.70, 0.00),
    (0.40, -170.00, -8.30),
    (0.80, -166.40, 28.90),
    (1.24, -168.60, 52.48),
    (2.40, -159.98, 29.81),
    (4.30, -141.10, 0.00),
    (5.00, -71.36, -99.77),
    (6.00, -97.26, -66.49),
    (10.00, -132.18, -31.57),
    (12.00, -205.27, 36.16),
    (15.60, -37.65, -104.33),
    (21.90, -114.37, -47.10),
    (31.60, -160.58, -16.28),
    (45.00, -187.50, 0.00),
    (70.00, -216.47, 15.70),
    (101.00, -185.00, 0.00),
    (154.00, -168.34, -7.61),
    (328.00, -217.43, 11.90),
    (600.00, -258.28, 26.60),
    (10_000.00, -346.88, 48.75),
];

/// NHNM `(P, A, B)` rows, Peterson (1993).
const NHNM: [(f64, f64, f64); 11] = [
    (0.10, -108.73, -17.23),
    (0.22, -150.34, -80.50),
    (0.32, -122.31, -23.87),
    (0.80, -116.85, 32.51),
    (3.80, -108.48, 18.08),
    (4.60, -74.66, -32.95),
    (6.30, 0.66, -127.18),
    (7.90, -93.37, -22.42),
    (15.40, 73.54, -162.98),
    (20.00, -151.52, 10.01),
    (354.80, -206.66, 31.63),
];

/// One of Peterson's two noise models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoiseModel {
    Low,
    High,
}

impl NoiseModel {
    /// `NLNM` or `NHNM`: the label the chart prints at the curve's end.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Low => "NLNM",
            Self::High => "NHNM",
        }
    }

    fn table(self) -> &'static [(f64, f64, f64)] {
        match self {
            Self::Low => &NLNM,
            Self::High => &NHNM,
        }
    }

    /// Acceleration power at period `t` seconds, dB re 1 (m/s²)²/Hz;
    /// `None` outside 0.1–100 000 s.
    pub(crate) fn db_at_period(self, t: f64) -> Option<f64> {
        if !(MODEL_T_MIN..=MODEL_T_MAX).contains(&t) {
            return None;
        }
        let table = self.table();
        let row = table
            .iter()
            .rev()
            .find(|(p, _, _)| *p <= t)
            .or(table.first())?;
        Some(row.1 + row.2 * t.log10())
    }

    /// The model between `f_lo` and `f_hi` Hz as `[Hz, dB]` points, lowest
    /// frequency first: the two ends of the part the models cover, and every
    /// breakpoint between them. Between two points the model is a straight
    /// line in log frequency, so a chart that joins them on a log axis draws
    /// it exactly. Empty when the range misses 0.1–100 000 s.
    pub(crate) fn curve(self, f_lo: f64, f_hi: f64) -> Vec<[f64; 2]> {
        let lo = f_lo.max(1.0 / MODEL_T_MAX);
        let hi = f_hi.min(1.0 / MODEL_T_MIN);
        if !(lo.is_finite() && hi.is_finite() && lo > 0.0 && hi > lo) {
            return Vec::new();
        }
        let mut freqs = vec![lo];
        freqs.extend(
            self.table()
                .iter()
                .rev()
                .map(|(p, _, _)| 1.0 / p)
                .filter(|f| *f > lo && *f < hi),
        );
        freqs.push(hi);
        freqs
            .into_iter()
            .filter_map(|f| {
                // A period rounded just past an end of the models is the end.
                let t = (1.0 / f).clamp(MODEL_T_MIN, MODEL_T_MAX);
                self.db_at_period(t).map(|db| [f, db])
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: Option<f64>, want: f64) {
        let got = got.expect("inside the models");
        assert!((got - want).abs() < 0.01, "got {got} want {want}");
    }

    /// Values read off the tables: a flat band is its `A`; elsewhere
    /// `A + B·log10(T)` at round periods.
    #[test]
    fn values_at_round_periods_follow_the_published_tables() {
        let low = NoiseModel::Low;
        close(low.db_at_period(0.1), -168.0);
        close(low.db_at_period(0.2), -166.7);
        close(low.db_at_period(1.0), -166.4);
        close(low.db_at_period(10.0), -163.75);
        close(low.db_at_period(50.0), -187.5);
        close(low.db_at_period(100.0), -185.07);
        close(low.db_at_period(120.0), -185.0);
        close(low.db_at_period(1_000.0), -178.48);
        let high = NoiseModel::High;
        close(high.db_at_period(0.1), -91.5);
        close(high.db_at_period(1.0), -116.85);
        close(high.db_at_period(10.0), -115.79);
        close(high.db_at_period(100.0), -131.5);
        close(high.db_at_period(1_000.0), -111.77);
    }

    /// The two bands that meet at each breakpoint give the same power there,
    /// so a typo in any `A` or `B` shows up as a step.
    #[test]
    fn both_models_are_continuous_at_every_breakpoint() {
        for model in [NoiseModel::Low, NoiseModel::High] {
            let table = model.table();
            for pair in table.windows(2) {
                let (p, a0, b0) = pair[0];
                let (q, a1, b1) = pair[1];
                assert!(q > p, "{} periods ascend", model.name());
                let left = a0 + b0 * q.log10();
                let right = a1 + b1 * q.log10();
                assert!(
                    (left - right).abs() < 0.02,
                    "{} at {q} s: {left} vs {right}",
                    model.name()
                );
            }
        }
    }

    #[test]
    fn the_models_cover_a_tenth_of_a_second_to_a_hundred_thousand() {
        for model in [NoiseModel::Low, NoiseModel::High] {
            assert_eq!(model.db_at_period(0.099), None);
            assert_eq!(model.db_at_period(100_001.0), None);
            assert!(model.db_at_period(MODEL_T_MAX).is_some());
            assert!(model.db_at_period(f64::NAN).is_none());
        }
        // The high-noise model lies above the low-noise one everywhere.
        let mut t = MODEL_T_MIN;
        while t <= MODEL_T_MAX {
            let low = NoiseModel::Low.db_at_period(t).unwrap();
            let high = NoiseModel::High.db_at_period(t).unwrap();
            assert!(high > low + 10.0, "{t} s: {high} vs {low}");
            t *= 1.1;
        }
    }

    /// The curve keeps the range ends and every breakpoint inside, and its
    /// points are the model's own values.
    #[test]
    fn a_curve_runs_end_to_end_through_the_breakpoints() {
        let curve = NoiseModel::Low.curve(0.15625, 50.0);
        let first = curve.first().unwrap();
        let last = curve.last().unwrap();
        assert!((first[0] - 0.15625).abs() < 1e-12);
        assert!((last[0] - 10.0).abs() < 1e-12, "stops at 0.1 s");
        // Breakpoints of 0.1–6.4 s: 0.17, 0.4, 0.8, 1.24, 2.4, 4.3, 5, 6.
        assert_eq!(curve.len(), 2 + 8);
        for pair in curve.windows(2) {
            assert!(pair[1][0] > pair[0][0]);
        }
        for point in &curve {
            let want = NoiseModel::Low.db_at_period(1.0 / point[0]).unwrap();
            assert!((point[1] - want).abs() < 1e-9);
        }
        // Halfway between two breakpoints in log frequency, the straight
        // line through them is the model (to the 0.02 dB the bands meet to).
        for pair in curve.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let mid = (a[0] * b[0]).sqrt();
            let line = 0.5 * (a[1] + b[1]);
            let model = NoiseModel::Low.db_at_period(1.0 / mid).unwrap();
            assert!((line - model).abs() < 0.02, "{a:?} {b:?}");
        }
        assert!(NoiseModel::High.curve(20.0, 50.0).is_empty());
        assert!(NoiseModel::High.curve(1.0, 0.5).is_empty());
    }
}
