//! P first-motion polarity and AIC onset re-picking, ported from gdms-eq's
//! `internal/focal/read.go` (`Onset`, `firstLobe`, `Repick`).

use crate::dsp::{butter_highpass, positive_finite};
use qn_core::{Onset, Polarity};
use qn_dsp::{demean, sosfilt};

/// Why a [`FirstMotion`] has, or has no, polarity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FirstMotionStatus {
    /// A clear first motion was read.
    Clear,
    /// Less than 3 s before or 1.5 s after the pick (gdms-eq "trace too short").
    TooShort,
    /// No lobe stands 3 noise σ clear in any band ("no onset above noise").
    NoOnset,
    /// Lobes clear 3 σ but none reaches 4 σ ("emergent").
    Emergent,
    /// Two bands clear of the noise read opposite signs ("bands disagree").
    BandsDisagree,
}

/// A P first-motion reading at a pick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FirstMotion {
    /// Up, down, or unknown when there is no reading.
    pub polarity: Polarity,
    /// Impulsive when the lobe is at least 10 noise σ, emergent when 4–10 σ
    /// or there is no reading, questionable when the bands disagree.
    pub onset: Onset,
    /// gdms-eq's reading weight: 1 impulsive, 0.5 emergent, 0 no reading.
    pub weight: f64,
    /// The chosen lobe's peak over the noise σ (0 when none).
    pub ratio: f64,
    /// Why the reading is what it is.
    pub status: FirstMotionStatus,
}

impl FirstMotion {
    fn none(status: FirstMotionStatus) -> Self {
        let onset = if status == FirstMotionStatus::BandsDisagree {
            Onset::Questionable
        } else {
            Onset::Emergent
        };
        Self {
            polarity: Polarity::Unknown,
            onset,
            weight: 0.0,
            ratio: 0.0,
            status,
        }
    }
}

/// Go's `int(x)` for the small positive products of a rate used here.
fn samples(seconds: f64, rate: f64) -> usize {
    (seconds * rate) as usize
}

/// Reads the P first motion on a vertical trace (counts, up positive) with
/// the pick at sample `pick` — gdms-eq `focal.Onset`.
///
/// The first motion is the sign of the first lobe after the pick to stand
/// clear of the noise before it (3 σ, from 0.1 s before to 0.4 s after the
/// pick), on the trace high-passed by a causal 2-pole Butterworth — which
/// leaves an onset's sign alone — at 1, 2 and 4 Hz: a large event's onset reads
/// best low, a small one's only once the microseism is gone. The band whose
/// lobe stands highest (at least 4 σ) is kept; when another band at least 4 σ
/// clear reads the other sign there is no reading. Needs 3 s before and 1.5 s
/// after the pick; non-finite samples there give no reading.
pub fn first_motion<T: Copy + Into<f64>>(z: &[T], rate: f64, pick: usize) -> FirstMotion {
    if !positive_finite(rate) {
        return FirstMotion::none(FirstMotionStatus::TooShort);
    }
    let pre = samples(3.0, rate);
    let post = samples(1.5, rate);
    if pick < pre || pick + post > z.len() {
        return FirstMotion::none(FirstMotionStatus::TooShort);
    }
    let span = &z[pick - pre..pick + post];
    let mut raw: Vec<f64> = span.iter().map(|&v| v.into()).collect();
    if raw.iter().any(|v| !v.is_finite()) {
        return FirstMotion::none(FirstMotionStatus::NoOnset);
    }
    // Demean on the noise only, so the onset does not shift the baseline.
    let nm = pre - samples(0.3, rate);
    let m = raw[..nm].iter().sum::<f64>() / nm as f64;
    for v in raw.iter_mut() {
        *v -= m;
    }
    let (mut best_r, mut best_sign) = (0.0, 0.0);
    let mut signs = Vec::new();
    let mut status = FirstMotionStatus::NoOnset;
    for fc in [1.0, 2.0, 4.0] {
        let mut x = raw.clone();
        sosfilt(&butter_highpass(2, fc, rate), &mut x);
        let (sign, r) = first_lobe(&x, rate, pre);
        if r < 4.0 {
            if r > 0.0 {
                status = FirstMotionStatus::Emergent;
            }
            continue;
        }
        signs.push(sign);
        if r > best_r {
            best_r = r;
            best_sign = sign;
        }
    }
    if best_r == 0.0 {
        return FirstMotion::none(status);
    }
    if signs.iter().any(|&s| s != best_sign) {
        return FirstMotion::none(FirstMotionStatus::BandsDisagree);
    }
    let impulsive = best_r >= 10.0;
    FirstMotion {
        polarity: if best_sign > 0.0 {
            Polarity::Up
        } else {
            Polarity::Down
        },
        onset: if impulsive {
            Onset::Impulsive
        } else {
            Onset::Emergent
        },
        weight: if impulsive { 1.0 } else { 0.5 },
        ratio: best_r,
        status: FirstMotionStatus::Clear,
    }
}

/// gdms-eq `firstLobe`: the sign of the first excursion past 3 noise σ from a
/// little before sample `k` to 0.4 s after, and how far that lobe's extreme
/// stands above the noise (0: none).
fn first_lobe(x: &[f64], rate: f64, k: usize) -> (f64, f64) {
    let n0 = samples(1.0, rate);
    let n1 = k.saturating_sub(samples(0.25, rate));
    if n1 <= n0 || n1 > x.len() {
        return (0.0, 0.0);
    }
    let sd = (x[n0..n1].iter().map(|v| v * v).sum::<f64>() / (n1 - n0) as f64).sqrt();
    if sd == 0.0 {
        return (0.0, 0.0);
    }
    let from = k.saturating_sub(samples(0.1, rate));
    let to = (k + samples(0.4, rate)).min(x.len());
    for i in from..to {
        if x[i].abs() > 3.0 * sd {
            let sign = 1f64.copysign(x[i]);
            let peak = x[i..]
                .iter()
                .take_while(|&&v| v * sign > 0.0)
                .fold(0.0f64, |p, &v| p.max(v * sign));
            return (sign, peak / sd);
        }
    }
    (0.0, 0.0)
}

/// Finds a P onset near a predicted sample — gdms-eq `focal.Repick`: the
/// minimum of Maeda's AIC on the trace demeaned and high-passed at 4 Hz
/// (causal 2-pole Butterworth, where a small event's onset stands out), within
/// `±win` samples of `predicted`. Uses `1.5 s + win` before and `win + 0.5 s`
/// after the prediction; `None` when that does not fit in `z`, the window
/// holds non-finite samples, or no split qualifies.
pub fn repick_aic(z: &[f64], rate: f64, predicted: usize, win: usize) -> Option<usize> {
    if !positive_finite(rate) {
        return None;
    }
    let from = predicted as i64 - win as i64 - samples(1.5, rate) as i64;
    let to = predicted + win + samples(0.5, rate);
    if from < 0 || to > z.len() {
        return None;
    }
    let from = from as usize;
    let mut x = z[from..to].to_vec();
    if x.iter().any(|v| !v.is_finite()) {
        return None;
    }
    demean(&mut x);
    sosfilt(&butter_highpass(2, 4.0, rate), &mut x);
    let skip = samples(0.5, rate);
    let x = x.get(skip..)?;
    let off = from + skip;
    let n = x.len();
    // Running sums for the variance before and after each split.
    let mut cs = vec![0.0; n + 1];
    let mut cs2 = vec![0.0; n + 1];
    for (i, &v) in x.iter().enumerate() {
        cs[i + 1] = cs[i] + v;
        cs2[i + 1] = cs2[i] + v * v;
    }
    let vr = |a: usize, b: usize| {
        let m = (b - a) as f64;
        let mu = (cs[b] - cs[a]) / m;
        ((cs2[b] - cs2[a]) / m - mu * mu).max(1e-12)
    };
    let lo = predicted as i64 - win as i64 - off as i64;
    let hi = (predicted + win) as i64 - off as i64;
    let (mut best, mut bk) = (f64::INFINITY, None);
    let start = lo.max(10);
    let end = hi.min(n as i64 - 10);
    let mut k = start;
    while k < end {
        let ku = k as usize;
        let aic = ku as f64 * vr(0, ku).ln() + (n - ku - 1) as f64 * vr(ku, n).ln();
        if aic < best {
            best = aic;
            bk = Some(ku);
        }
        k += 1;
    }
    bk.map(|k| k + off)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::tests::{fixture, read_i32};

    fn json(rel: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(fixture(rel)).expect("fixture")).expect("json")
    }

    #[test]
    fn first_motion_matches_gdms_eq() {
        let cases = json("go/onset.json");
        let cases = cases.as_array().expect("array");
        assert!(cases.len() >= 6);
        for c in cases {
            let name = c["case"].as_str().expect("case");
            let z: Vec<f64> = read_i32(&format!("go/{}", c["file"].as_str().expect("file")))
                .into_iter()
                .map(f64::from)
                .collect();
            let fm = first_motion(&z, 100.0, c["pick"].as_u64().expect("pick") as usize);
            let pol = match fm.polarity {
                Polarity::Up => 1,
                Polarity::Down => -1,
                Polarity::Unknown => 0,
            };
            assert_eq!(pol, c["pol"].as_i64().expect("pol"), "{name}");
            assert_eq!(fm.weight, c["weight"].as_f64().expect("weight"), "{name}");
            let status = match c["why"].as_str().expect("why") {
                "" => FirstMotionStatus::Clear,
                "trace too short" => FirstMotionStatus::TooShort,
                "no onset above noise" => FirstMotionStatus::NoOnset,
                "emergent" => FirstMotionStatus::Emergent,
                "bands disagree" => FirstMotionStatus::BandsDisagree,
                other => panic!("unknown reason {other}"),
            };
            assert_eq!(fm.status, status, "{name}");
            let onset = match (status, fm.weight) {
                (FirstMotionStatus::Clear, 1.0) => Onset::Impulsive,
                (FirstMotionStatus::BandsDisagree, _) => Onset::Questionable,
                _ => Onset::Emergent,
            };
            assert_eq!(fm.onset, onset, "{name}");
        }
    }

    #[test]
    fn first_motion_bad_input() {
        let z = vec![0.0; 600];
        assert_eq!(
            first_motion(&z, 0.0, 350).status,
            FirstMotionStatus::TooShort
        );
        assert_eq!(
            first_motion(&z, f64::NAN, 350).status,
            FirstMotionStatus::TooShort
        );
        assert_eq!(
            first_motion(&z, 100.0, 100).status,
            FirstMotionStatus::TooShort
        );
        assert_eq!(
            first_motion(&z, 100.0, 500).status,
            FirstMotionStatus::TooShort
        );
        // all zeros: no noise, no lobe
        assert_eq!(
            first_motion(&z, 100.0, 350).status,
            FirstMotionStatus::NoOnset
        );
        let mut g = vec![1.0; 600];
        g[200] = f64::NAN;
        assert_eq!(first_motion(&g, 100.0, 350).polarity, Polarity::Unknown);
    }

    #[test]
    fn repick_matches_gdms_eq() {
        for c in json("go/repick.json").as_array().expect("array") {
            let z: Vec<f64> = read_i32(&format!("go/{}", c["file"].as_str().expect("file")))
                .into_iter()
                .map(f64::from)
                .collect();
            let got = repick_aic(
                &z,
                100.0,
                c["predicted"].as_u64().expect("predicted") as usize,
                c["win"].as_u64().expect("win") as usize,
            );
            let want = c["got"].as_i64().expect("got");
            assert_eq!(got.map_or(-1, |k| k as i64), want, "{}", c["case"]);
        }
        assert_eq!(repick_aic(&[0.0; 100], 0.0, 50, 10), None);
        let mut z = vec![1.0; 800];
        z[300] = f64::NAN;
        assert_eq!(repick_aic(&z, 100.0, 400, 50), None);
    }
}
