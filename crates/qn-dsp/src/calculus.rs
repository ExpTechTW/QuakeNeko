//! Integration and differentiation of evenly sampled records.
//!
//! `NaN` samples propagate (a `NaN` makes the running integral `NaN` from
//! there on); split gappy data into finite runs first
//! ([`crate::filter::for_each_finite_run`]).

/// Cumulative trapezoidal integral with `y[0] = 0`, the same length as `x`,
/// as `scipy.integrate.cumulative_trapezoid(x, dx=dt, initial=0)`.
pub fn cumulative_trapezoid(x: &[f64], dt: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(x.len());
    let mut acc = 0.0;
    for (i, &v) in x.iter().enumerate() {
        if i > 0 {
            acc += dt * (v + x[i - 1]) / 2.0;
        }
        out.push(acc);
    }
    out
}

/// Running sum times `dt`: `y[i] = Σ_{k≤i} x[k]·dt`, accumulated as gdms-eq's
/// Pd integration does (`sum += v / fs`, here `v · dt`).
pub fn cumulative_sum(x: &[f64], dt: f64) -> Vec<f64> {
    let mut acc = 0.0;
    x.iter()
        .map(|&v| {
            acc += v * dt;
            acc
        })
        .collect()
}

/// Derivative by central differences inside and one-sided differences at the
/// ends, as `numpy.gradient(x, dt)`. Fewer than two samples give zeros.
pub fn differentiate(x: &[f64], dt: f64) -> Vec<f64> {
    let n = x.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let mut out = vec![0.0; n];
    out[0] = (x[1] - x[0]) / dt;
    out[n - 1] = (x[n - 1] - x[n - 2]) / dt;
    for i in 1..n - 1 {
        out[i] = (x[i + 1] - x[i - 1]) / (2.0 * dt);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrals_of_a_ramp() {
        let x: Vec<f64> = (0..5).map(|i| i as f64).collect();
        assert_eq!(
            cumulative_trapezoid(&x, 0.5),
            vec![0.0, 0.25, 1.0, 2.25, 4.0]
        );
        assert_eq!(cumulative_sum(&x, 0.5), vec![0.0, 0.5, 1.5, 3.0, 5.0]);
        assert!(cumulative_trapezoid(&[], 1.0).is_empty());
        assert_eq!(cumulative_trapezoid(&[3.0], 1.0), vec![0.0]);
    }

    #[test]
    fn derivative_of_a_parabola() {
        let dt = 0.1;
        let x: Vec<f64> = (0..20).map(|i| (i as f64 * dt).powi(2)).collect();
        let d = differentiate(&x, dt);
        for (i, v) in d.iter().enumerate().take(19).skip(1) {
            assert!((v - 2.0 * i as f64 * dt).abs() < 1e-12);
        }
        assert!((d[0] - 0.1).abs() < 1e-12);
        assert!(differentiate(&[1.0], dt) == vec![0.0]);
        assert!(differentiate(&[], dt).is_empty());
    }

    #[test]
    fn differentiate_undoes_integrate() {
        let dt = 0.01;
        let x: Vec<f64> = (0..1000).map(|i| (i as f64 * dt * 3.0).sin()).collect();
        let d = differentiate(&cumulative_trapezoid(&x, dt), dt);
        for i in 1..999 {
            assert!((d[i] - x[i]).abs() < 1e-3);
        }
    }
}
