//! Steps in time that every grid can bear.

use super::nest::MOST_COURANT;
use crate::Error;
use crate::solver::Options;

/// The current that non-linear grids leave room for, m/s. The scheme needs the wave
/// speed and the current together below the Courant number. In deep water this is
/// little; in a harbour, where the wave speed is 10 m/s itself, it halves the step.
pub const CURRENT_MS: f64 = 10.0;

/// What a grid costs and bears.
pub struct Load {
    pub parent: Option<usize>,
    /// Highest Courant number of a step of one second, and the same for waves that
    /// a current carries along.
    pub rate: f64,
    pub in_current: f64,
    /// Time a step takes, relative to the other grids.
    pub cost: f64,
}

/// The step of the outer grid, and how many steps every grid takes in one of the
/// grid around it.
///
/// Without a given step this is the largest that keeps the Courant number, or a
/// somewhat shorter one when that saves a step of a finer grid and so time.
pub fn steps(loads: &[Load], options: &Options) -> Result<(f64, Vec<usize>), Error> {
    let courant = options.courant;
    let nested = loads.len() > 1;
    let most = if nested { MOST_COURANT } else { 1.0 };
    if !(courant > 0.0 && courant <= most) {
        return Err(Error::Input(
            "courant",
            format!("{courant}: the leap-frog scheme needs a number above 0 and up to {most}"),
        ));
    }
    let limit = |k: usize| courant / loads[k].in_current.max(1e-9);
    if let Some(step) = options.step_s {
        let number = step * loads[0].rate;
        if !(step > 0.0 && step.is_finite()) || number > most {
            return Err(Error::Input(
                "step_s",
                format!(
                    "{step} s gives a Courant number of {number:.2}; the longest step here is {:.3} s",
                    most / loads[0].rate.max(1e-9)
                ),
            ));
        }
        return Ok((step, divide(loads, step, limit)));
    }
    // Still water everywhere: any step will do.
    let longest = limit(0).min(60.0);
    let (_, step) = (0..=30)
        .map(|percent| {
            let step = longest * (1.0 - f64::from(percent) / 100.0);
            let parts = divide(loads, step, limit);
            let mut each = vec![1; loads.len()];
            let mut cost = 0.0;
            for (k, load) in loads.iter().enumerate() {
                each[k] = parts[k] * load.parent.map_or(1, |p| each[p]);
                cost += load.cost * each[k] as f64;
            }
            (cost / step, step)
        })
        .fold((f64::INFINITY, longest), |best, next| {
            if next.0 < best.0 * (1.0 - 1e-9) {
                next
            } else {
                best
            }
        });
    Ok((step, divide(loads, step, limit)))
}

fn divide(loads: &[Load], step: f64, limit: impl Fn(usize) -> f64) -> Vec<usize> {
    let mut own = vec![step; loads.len()];
    let mut parts = vec![1; loads.len()];
    for (k, load) in loads.iter().enumerate() {
        if let Some(p) = load.parent {
            parts[k] = ((own[p] / limit(k) - 1e-6).ceil() as usize).max(1);
            own[k] = own[p] / parts[k] as f64;
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loads(rates: [f64; 2]) -> [Load; 2] {
        [
            Load {
                parent: None,
                rate: rates[0],
                in_current: rates[0],
                cost: 1.0,
            },
            Load {
                parent: Some(0),
                rate: rates[1],
                in_current: rates[1],
                cost: 4.0,
            },
        ]
    }

    #[test]
    fn the_step_is_shortened_a_little_to_save_one_of_the_finer_grid() {
        let options = Options::default();
        let (step, parts) = steps(&loads([0.1, 0.41]), &options).unwrap();
        assert_eq!(parts, [1, 4]);
        assert!(step < 7.0 && step > 6.7, "{step}");
        assert!(step / 4.0 * 0.41 <= 0.7 + 1e-9);
        let (step, parts) = steps(&loads([0.1, 0.4]), &options).unwrap();
        assert_eq!(parts, [1, 4]);
        assert!((step - 7.0).abs() < 1e-9, "{step}");
    }

    #[test]
    fn a_step_that_would_blow_up_is_refused() {
        let try_step = |step_s| {
            let options = Options {
                step_s: Some(step_s),
                ..Options::default()
            };
            steps(&loads([0.1, 0.4])[..1], &options)
        };
        assert!(matches!(try_step(10.1), Err(Error::Input("step_s", _))));
        assert!(matches!(try_step(f64::NAN), Err(Error::Input("step_s", _))));
        assert_eq!(try_step(9.9).unwrap().0, 9.9);
    }
}
