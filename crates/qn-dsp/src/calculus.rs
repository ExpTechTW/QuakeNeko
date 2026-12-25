//! Integration of evenly sampled records.
//!
//! `NaN` samples propagate (a `NaN` makes the running integral `NaN` from
//! there on); split gappy data into finite runs first.

/// Cumulative trapezoidal integral with `y[0] = 0`, the same length as `x`,
/// as `scipy.integrate.cumulative_trapezoid(x, dx=dt, initial=0)`.
pub fn cumulative_trapezoid(x: &[f64], dt: f64) -> Vec<f64> {
    let mut out = vec![0.0; x.len()];
    let mut acc = 0.0;
    for (o, w) in out.iter_mut().skip(1).zip(x.windows(2)) {
        acc += dt * (w[1] + w[0]) / 2.0;
        *o = acc;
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
        assert!(cumulative_trapezoid(&[], 1.0).is_empty());
        assert_eq!(cumulative_trapezoid(&[3.0], 1.0), vec![0.0]);
    }
}
