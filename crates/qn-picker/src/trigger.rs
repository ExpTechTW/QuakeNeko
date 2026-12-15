//! Characteristic functions and triggers: ObsPy-equivalent STA/LTA, trigger
//! on/off detection and Maeda's direct AIC, plus the peak extraction PhaseNet
//! picks with (gdms-eq `peaks`).

use crate::error::{PickerError, Result};
use std::collections::VecDeque;

/// Trigger on/off detection — `obspy.signal.trigger.trigger_onset(c, on, off)`
/// with no maximum length, as ported by gdms-eq (`triggerOnset`).
///
/// A trigger switches on at the first sample above `on` and off at the last
/// sample of the run above `off` that follows. Each returned pair is
/// `(on_index, off_index)`, both inclusive; for a trigger still on at the end
/// the off index is the last sample (`c.len() − 1`) or `c.len()`. NaN never
/// exceeds a threshold, as in NumPy's comparison. When `off > on` and nothing
/// exceeds `off` there are no triggers.
pub fn trigger_onset(c: &[f64], on: f64, off: f64) -> Vec<(usize, usize)> {
    // Single-pass state machine for the standard case (off <= on), with exact
    // ObsPy parity; a trigger still on at the end closes on the last sample.
    if off <= on {
        return runs_from_with(c, 0, on, off)
            .into_iter()
            .map(|(s, e)| (s, e.unwrap_or(c.len() - 1)))
            .collect();
    }
    let ind1: Vec<i64> = (0..c.len())
        .filter(|&i| c[i] > on)
        .map(|i| i as i64)
        .collect();
    let ind2: Vec<i64> = (0..c.len())
        .filter(|&i| c[i] > off)
        .map(|i| i as i64)
        .collect();
    let (Some(&first), Some(&last2)) = (ind1.first(), ind2.last()) else {
        return Vec::new();
    };
    let mut ons: VecDeque<i64> = VecDeque::from([first]);
    let mut offs: VecDeque<i64> = VecDeque::from([-1]);
    for k in 0..ind2.len() {
        if k + 1 >= ind2.len() || ind2[k + 1] - ind2[k] > 1 {
            offs.push_back(ind2[k]);
        }
    }
    for k in 1..ind1.len() {
        if ind1[k] - ind1[k - 1] > 1 {
            ons.push_back(ind1[k]);
        }
    }
    offs.push_back(last2);
    offs.push_back(c.len() as i64);
    let mut out = Vec::new();
    while let (Some(&on_last), Some(&off_first)) = (ons.back(), offs.front()) {
        if on_last <= off_first {
            break;
        }
        while ons.front().is_some_and(|&o| o <= offs[0]) {
            ons.pop_front();
        }
        while let (Some(&f), Some(&o)) = (offs.front(), ons.front()) {
            if f < o {
                offs.pop_front();
            } else {
                break;
            }
        }
        let (Some(&o), Some(&f)) = (ons.front(), offs.front()) else {
            break;
        };
        out.push((o as usize, f as usize));
    }
    out
}

/// Classic STA/LTA — `obspy.signal.trigger.classic_sta_lta(x, nsta, nlta)`:
/// the mean of `x²` over the last `nsta` samples over its mean over the last
/// `nlta`, both windows ending at the sample. The first `nlta − 1` values are 0
/// and an LTA below the smallest positive normal `f64` is clamped to it.
///
/// Errors when `nsta` or `nlta` is 0 or `x` is shorter than `nlta` (ObsPy
/// raises there too).
pub fn classic_sta_lta(x: &[f64], nsta: usize, nlta: usize) -> Result<Vec<f64>> {
    if nsta == 0 || nlta == 0 {
        return Err(PickerError::InvalidArgument(format!(
            "STA/LTA lengths must be positive (nsta {nsta}, nlta {nlta})"
        )));
    }
    if x.len() < nlta {
        return Err(PickerError::InvalidArgument(format!(
            "STA/LTA needs at least nlta = {nlta} samples, have {}",
            x.len()
        )));
    }
    let mut out = vec![0.0; x.len()];
    let (mut sta, mut lta) = (0.0, 0.0);
    let inv_nsta = 1.0 / nsta as f64;
    let ratio_scale = nlta as f64 * inv_nsta;
    let min_lta = f64::MIN_POSITIVE * nlta as f64;
    for i in 0..x.len() {
        let sq = x[i] * x[i];
        sta += sq;
        lta += sq;
        if i >= nsta {
            let old = x[i - nsta];
            sta -= old * old;
        }
        if i >= nlta {
            let old = x[i - nlta];
            lta -= old * old;
        }
        if i + 1 >= nlta {
            // (sta / nsta) / (lta / nlta) == (sta * (nlta / nsta)) / lta: 1 div instead of 3.
            out[i] = if lta > min_lta {
                (sta * ratio_scale) / lta
            } else {
                (sta * inv_nsta) / f64::MIN_POSITIVE
            };
        }
    }
    Ok(out)
}

/// Recursive STA/LTA — `obspy.signal.trigger.recursive_sta_lta(x, nsta, nlta)`
/// (Withers et al. 1998): exponential averages of `x²` with weights `1/nsta`
/// and `1/nlta`; the first `nlta` values are 0.
///
/// Errors when `nsta` or `nlta` is 0.
pub fn recursive_sta_lta(x: &[f64], nsta: usize, nlta: usize) -> Result<Vec<f64>> {
    if nsta == 0 || nlta == 0 {
        return Err(PickerError::InvalidArgument(format!(
            "STA/LTA lengths must be positive (nsta {nsta}, nlta {nlta})"
        )));
    }
    let csta = 1.0 / nsta as f64;
    let clta = 1.0 / nlta as f64;
    let (icsta, iclta) = (1.0 - csta, 1.0 - clta);
    let (mut sta, mut lta) = (0.0, f64::MIN_POSITIVE);
    let mut out = vec![0.0; x.len()];
    for i in 1..x.len() {
        let sq = x[i] * x[i];
        sta = csta * sq + icsta * sta;
        lta = clta * sq + iclta * lta;
        if i >= nlta {
            out[i] = sta / lta;
        }
    }
    Ok(out)
}

/// Maeda's (1985) direct AIC — `obspy.signal.trigger.aic_simple(x)`:
///
/// `AIC(k) = k·ln Var(x[..k]) + (n − k − 1)·ln Var(x[k..])` for `k = 1 … n−1`,
/// written at index `k − 1`, with the last value repeated so the output has
/// `n` samples. As in ObsPy, the left term is left out at `k = 1` and the right
/// term at `k = n − 1` (a one-sample variance); a zero variance elsewhere gives
/// `−∞`. Fewer than three samples give zeros. The minimum marks the onset: the
/// split where the two sides are best explained as two different stationary
/// processes.
pub fn aic_simple(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    if n <= 2 {
        return vec![0.0; n];
    }
    // Shift by the mean so the running moments do not cancel catastrophically.
    let mu = x.iter().sum::<f64>() / n as f64;
    let (mut s1, mut q1) = (0.0, 0.0);
    let (mut s2, mut q2) = x.iter().fold((0.0, 0.0), |(s, q), &v| {
        let d = v - mu;
        (s + d, q + d * d)
    });
    // q/m - (s/m)^2 == (q - s*s*inv_m) * inv_m: 1 division instead of 2.
    let var = |s: f64, q: f64, m: f64| {
        let inv_m = 1.0 / m;
        ((q - s * s * inv_m) * inv_m).max(0.0)
    };
    let mut out = vec![0.0; n];
    for k in 1..n {
        let d = x[k - 1] - mu;
        s1 += d;
        q1 += d * d;
        s2 -= d;
        q2 -= d * d;
        let left = if k > 1 {
            k as f64 * var(s1, q1, k as f64).ln()
        } else {
            0.0
        };
        let r = n - k - 1;
        let right = if r > 0 {
            r as f64 * var(s2, q2, (n - k) as f64).ln()
        } else {
            0.0
        };
        out[k - 1] = left + right;
    }
    out[n - 1] = out[n - 2];
    out
}

/// One probability peak found by [`peaks`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Peak {
    /// Sub-sample index of the peak.
    pub idx: f64,
    /// The curve's value at the integer peak.
    pub prob: f64,
    /// The integer peak sample.
    pub sample: usize,
}

/// gdms-eq `peaks`: `trigger_onset(curve, thr, thr/2)` and each triggered run's
/// maximum, refined to sub-sample by a parabola through the peak and its
/// neighbours when the curvature there is negative.
pub(crate) fn peaks(curve: &[f64], thr: f64) -> Vec<Peak> {
    trigger_onset(curve, thr, thr / 2.0)
        .into_iter()
        .filter_map(|(on, off)| peak_of(curve, on, off))
        .collect()
}

/// The maximum of `curve[on..=off]` (the first of equal ones), refined to
/// sub-sample by a parabola through it and its neighbours when the curvature
/// there is negative — the peak [`peaks`] takes of each triggered run.
pub(crate) fn peak_of(curve: &[f64], on: usize, off: usize) -> Option<Peak> {
    let mut best = f64::NEG_INFINITY;
    let mut bi = None;
    for (k, &v) in curve
        .iter()
        .enumerate()
        .take(off.saturating_add(1))
        .skip(on)
    {
        if v > best {
            best = v;
            bi = Some(k);
        }
    }
    let bi = bi?;
    let mut idx = bi as f64;
    if bi > 0 && bi + 1 < curve.len() {
        let (y0, y1, y2) = (curve[bi - 1], curve[bi], curve[bi + 1]);
        let d = y0 - 2.0 * y1 + y2;
        if d < 0.0 {
            idx += 0.5 * (y0 - y2) / d;
        }
    }
    Some(Peak {
        idx,
        prob: best,
        sample: bi,
    })
}

/// The runs of `trigger_onset(curve, thr, thr/2)` that start at or after
/// `from`, with the trigger off at `from`: `(on, Some(off))` for a run that
/// has ended (inclusive), `(on, None)` for one still on at the end of the
/// curve. A run switches on at the first sample above `thr` and off at the
/// first sample at or below `thr/2` (or NaN), as in [`trigger_onset`].
pub(crate) fn runs_from(curve: &[f64], from: usize, thr: f64) -> Vec<(usize, Option<usize>)> {
    runs_from_with(curve, from, thr, thr / 2.0)
}

/// The trigger state machine behind [`runs_from`] and [`trigger_onset`]
/// (`off <= on`): on at the first sample above `on`, off at the first sample
/// at or below `off` or NaN.
fn runs_from_with(c: &[f64], from: usize, on: f64, off: f64) -> Vec<(usize, Option<usize>)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, &v) in c.iter().enumerate().skip(from) {
        match start {
            None => {
                if v > on {
                    start = Some(i);
                }
            }
            Some(s) => {
                if v <= off || v.is_nan() {
                    out.push((s, Some(i - 1)));
                    start = None;
                }
            }
        }
    }
    if let Some(s) = start {
        out.push((s, None));
    }
    out
}

/// Half width at half maximum of the peak at `bi`, in samples, from the
/// linearly interpolated crossings of half its height on each side; one side
/// when the other runs into NaN or the end of the curve; `None` when neither
/// side crosses.
pub(crate) fn half_width(curve: &[f64], bi: usize) -> Option<f64> {
    half_width_from(curve, bi, 0)
}

/// [`half_width`] with the curve taken to begin at `lo` (≤ `bi`): the left
/// side never looks before it, so the result does not depend on what comes
/// earlier.
pub(crate) fn half_width_from(curve: &[f64], bi: usize, lo: usize) -> Option<f64> {
    let top = *curve.get(bi)?;
    let half = top / 2.0;
    let mut left = None;
    let mut j = bi;
    while j > lo {
        let (a, b) = (curve[j - 1], curve[j]);
        if a.is_nan() {
            break;
        }
        if a <= half {
            left = Some(bi as f64 - (j as f64 - (b - half) / (b - a)));
            break;
        }
        j -= 1;
    }
    let mut right = None;
    let mut j = bi;
    while j + 1 < curve.len() {
        let (a, b) = (curve[j], curve[j + 1]);
        if b.is_nan() {
            break;
        }
        if b <= half {
            right = Some(j as f64 + (a - half) / (a - b) - bi as f64);
            break;
        }
        j += 1;
    }
    match (left, right) {
        (Some(l), Some(r)) => Some((l + r) / 2.0),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::tests::{fixture, read_f64};

    fn json(rel: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(fixture(rel)).expect("fixture")).expect("json")
    }

    fn rel_diff(a: &[f64], b: &[f64]) -> f64 {
        assert_eq!(a.len(), b.len());
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs() / y.abs().max(1e-12))
            .fold(0.0, f64::max)
    }

    #[test]
    fn trigger_onset_hand_made() {
        let c = [0.0, 0.5, 0.6, 0.2, 0.1, 0.7, 0.4, 0.4, 0.0];
        assert_eq!(trigger_onset(&c, 0.3, 0.15), vec![(1, 3), (5, 7)]);
        // still on at the end
        let c = [0.0, 0.0, 0.5, 0.6];
        assert_eq!(trigger_onset(&c, 0.3, 0.15), vec![(2, 3)]);
        // nothing above
        assert!(trigger_onset(&[0.1, 0.2], 0.3, 0.15).is_empty());
        assert!(trigger_onset(&[], 0.3, 0.15).is_empty());
        // NaN never triggers and ends a run
        let c = [0.0, 0.5, f64::NAN, 0.5, 0.0];
        assert_eq!(trigger_onset(&c, 0.3, 0.15), vec![(1, 1), (3, 3)]);
        // the dip stays above off: one trigger
        let c = [0.0, 0.5, 0.2, 0.5, 0.0];
        assert_eq!(trigger_onset(&c, 0.3, 0.15), vec![(1, 3)]);
        // off above on and nothing above off
        assert!(trigger_onset(&[0.0, 0.5, 0.0], 0.3, 0.9).is_empty());
    }

    #[test]
    fn trigger_and_peaks_match_gdms_eq() {
        let curve = read_f64("go/curve.f64");
        let cases = json("go/trigger_peaks.json");
        for case in cases.as_array().expect("array") {
            let thr = case["thr"].as_f64().expect("thr");
            let want: Vec<(usize, usize)> = case["onsets"]
                .as_array()
                .expect("onsets")
                .iter()
                .map(|p| {
                    (
                        p[0].as_u64().expect("on") as usize,
                        p[1].as_u64().expect("off") as usize,
                    )
                })
                .collect();
            assert_eq!(trigger_onset(&curve, thr, thr / 2.0), want, "thr {thr}");
            let got = peaks(&curve, thr);
            let want = case["peaks"].as_array().expect("peaks");
            assert_eq!(got.len(), want.len(), "thr {thr}");
            for (g, w) in got.iter().zip(want) {
                assert!(
                    (g.idx - w["idx"].as_f64().expect("idx")).abs() < 1e-12,
                    "{g:?} {w}"
                );
                // serde_json's float parsing may be 1 ulp off Go's shortest repr
                assert!((g.prob - w["prob"].as_f64().expect("prob")).abs() < 1e-15);
            }
        }
    }

    #[test]
    fn trigger_matches_obspy() {
        let x = read_f64("obspy/stalta_in.f64");
        let t = json("obspy/trigger.json");
        let pairs = |v: &serde_json::Value| -> Vec<(usize, usize)> {
            v.as_array()
                .expect("array")
                .iter()
                .map(|p| {
                    (
                        p[0].as_u64().expect("on") as usize,
                        p[1].as_u64().expect("off") as usize,
                    )
                })
                .collect()
        };
        let c = classic_sta_lta(&x, 50, 500).expect("sta/lta");
        assert_eq!(trigger_onset(&c, 3.0, 1.5), pairs(&t["classic_50_500"]));
        let r = recursive_sta_lta(&x, 50, 500).expect("sta/lta");
        assert_eq!(trigger_onset(&r, 3.0, 1.5), pairs(&t["recursive_50_500"]));
        let c = classic_sta_lta(&x, 100, 1000).expect("sta/lta");
        assert_eq!(trigger_onset(&c, 2.5, 1.0), pairs(&t["classic_100_1000"]));
    }

    #[test]
    fn sta_lta_matches_obspy() {
        let x = read_f64("obspy/stalta_in.f64");
        let c = classic_sta_lta(&x, 50, 500).expect("sta/lta");
        assert!(rel_diff(&c, &read_f64("obspy/classic_50_500.f64")) < 1e-9);
        let c = classic_sta_lta(&x, 100, 1000).expect("sta/lta");
        assert!(rel_diff(&c, &read_f64("obspy/classic_100_1000.f64")) < 1e-9);
        let r = recursive_sta_lta(&x, 50, 500).expect("sta/lta");
        assert!(rel_diff(&r, &read_f64("obspy/recursive_50_500.f64")) < 1e-9);
        // Real broadband counts (EAH Z, first 6000 samples).
        let raw = crate::dsp::tests::read_i32("station/EAH.i32");
        let z: Vec<f64> = raw[..6000].iter().map(|&v| v as f64).collect();
        let c = classic_sta_lta(&z, 50, 500).expect("sta/lta");
        assert!(rel_diff(&c, &read_f64("obspy/real_classic_50_500.f64")) < 1e-9);
        let r = recursive_sta_lta(&z, 50, 500).expect("sta/lta");
        assert!(rel_diff(&r, &read_f64("obspy/real_recursive_50_500.f64")) < 1e-9);
    }

    #[test]
    fn sta_lta_edges() {
        assert!(classic_sta_lta(&[1.0; 10], 0, 5).is_err());
        assert!(classic_sta_lta(&[1.0; 10], 2, 0).is_err());
        assert!(classic_sta_lta(&[1.0; 4], 2, 5).is_err());
        assert!(recursive_sta_lta(&[1.0; 4], 0, 5).is_err());
        let c = classic_sta_lta(&[2.0; 10], 2, 5).expect("ok");
        assert_eq!(&c[..4], &[0.0; 4]);
        assert!(c[4..].iter().all(|v| (v - 1.0).abs() < 1e-12));
        let z = classic_sta_lta(&[0.0; 10], 2, 5).expect("ok");
        assert!(z.iter().all(|&v| v == 0.0));
        let r = recursive_sta_lta(&[1.0; 10], 2, 5).expect("ok");
        assert_eq!(&r[..5], &[0.0; 5]);
        assert!(recursive_sta_lta(&[], 2, 5).expect("ok").is_empty());
    }

    #[test]
    fn aic_matches_obspy() {
        let x = read_f64("obspy/aic_in.f64");
        let got = aic_simple(&x);
        let want = read_f64("obspy/aic_out.f64");
        assert!(rel_diff(&got, &want) < 1e-9, "{}", rel_diff(&got, &want));
        let meta = json("obspy/meta.json");
        let small_in: Vec<f64> = meta["aic_small"]["in"]
            .as_array()
            .expect("in")
            .iter()
            .map(|v| v.as_f64().expect("f64"))
            .collect();
        let small_out: Vec<f64> = meta["aic_small"]["out"]
            .as_array()
            .expect("out")
            .iter()
            .map(|v| v.as_f64().expect("f64"))
            .collect();
        assert!(rel_diff(&aic_simple(&small_in), &small_out) < 1e-12);
        assert_eq!(aic_simple(&[1.0, 2.0]), vec![0.0, 0.0]);
        assert!(aic_simple(&[]).is_empty());
        let c = aic_simple(&[3.0; 6]);
        assert!(c[1].is_infinite() && c[1] < 0.0);
        // the minimum sits at a variance change
        let mut s: Vec<f64> = (0..200).map(|i| ((i * 7919) % 13) as f64 * 0.1).collect();
        for (i, v) in s.iter_mut().enumerate().skip(120) {
            *v += if i % 2 == 0 { 30.0 } else { -30.0 };
        }
        let a = aic_simple(&s);
        let imin = (0..a.len() - 1)
            .min_by(|&i, &j| a[i].total_cmp(&a[j]))
            .expect("min");
        assert!((119..=121).contains(&imin), "{imin}");
    }

    #[test]
    fn peaks_parabolic_refinement_is_exact_on_a_parabola() {
        let c: Vec<f64> = (0..50)
            .map(|i| 0.9 - 0.001 * (i as f64 - 20.3).powi(2))
            .collect();
        let p = peaks(&c, 0.3);
        assert_eq!(p.len(), 1);
        assert!((p[0].idx - 20.3).abs() < 1e-9);
        assert_eq!(p[0].sample, 20);
        // a peak at index 0 or next to NaN is not refined; a shoulder is
        let p = peaks(
            &[0.6, 0.5, 0.0, f64::NAN, 0.5, 0.4, 0.0, 0.0, 0.5, 0.5, 0.0],
            0.3,
        );
        assert_eq!(
            p.iter().map(|p| p.idx).collect::<Vec<_>>(),
            vec![0.0, 4.0, 8.5]
        );
    }

    #[test]
    fn runs_from_an_offset_and_open_runs() {
        let c = [0.0, 0.5, 0.6, 0.2, 0.1, 0.7, 0.4, 0.4, 0.0, 0.5, 0.5];
        // From 0, the same runs as trigger_onset, the last one still on.
        assert_eq!(
            runs_from(&c, 0, 0.3),
            vec![(1, Some(3)), (5, Some(7)), (9, None)]
        );
        assert_eq!(
            trigger_onset(&c[..9], 0.3, 0.15),
            vec![(1, 3), (5, 7)],
            "the closed runs agree"
        );
        // Starting off at 2 (inside the first run): 0.6 at 2 is above 0.3.
        assert_eq!(runs_from(&c, 2, 0.3)[0], (2, Some(3)));
        // Starting off at 6: 0.4 is above 0.3 too.
        assert_eq!(runs_from(&c, 6, 0.3)[0], (6, Some(7)));
        // A dip to 0.2 stays on (above 0.15); NaN ends a run.
        assert_eq!(
            runs_from(&[0.0, 0.5, 0.2, 0.5, 0.0], 0, 0.3),
            vec![(1, Some(3))]
        );
        assert_eq!(
            runs_from(&[0.5, f64::NAN, 0.5], 0, 0.3),
            vec![(0, Some(0)), (2, None)]
        );
        assert!(runs_from(&c, 20, 0.3).is_empty());
        // peak_of is the peaks() peak of a run.
        let p = peak_of(&c, 5, 7).unwrap();
        assert_eq!((p.sample, p.prob), (5, 0.7));
        assert!(peak_of(&c, 20, 30).is_none());
    }

    #[test]
    fn half_width_from_does_not_look_before_its_start() {
        // Half of 1.0 is crossed between samples 1 and 2 on the left (at
        // 1.167) and between 4 and 5 on the right (at 4.25).
        let c = [0.0, 0.48, 0.6, 1.0, 0.6, 0.2];
        let full = half_width(&c, 3).unwrap();
        assert!((full - (1.8333 + 1.25) / 2.0).abs() < 1e-3, "{full}");
        assert_eq!(half_width_from(&c, 3, 1), Some(full));
        // Begun at 2, the left crossing is out of reach: the right side only.
        let from2 = half_width_from(&c, 3, 2).unwrap();
        assert!((from2 - 1.25).abs() < 1e-9, "{from2}");
    }

    #[test]
    fn half_width_of_a_gaussian() {
        let sigma = 10.0;
        let c: Vec<f64> = (0..200)
            .map(|i| (-0.5 * ((i as f64 - 100.0) / sigma).powi(2)).exp())
            .collect();
        let hw = half_width(&c, 100).expect("width");
        let want = sigma * (2.0 * 2f64.ln()).sqrt();
        assert!((hw - want).abs() < 0.05, "{hw} vs {want}");
        // one side cut by NaN
        let mut d = c.clone();
        for v in d.iter_mut().take(95) {
            *v = f64::NAN;
        }
        assert!((half_width(&d, 100).expect("width") - want).abs() < 0.05);
        assert_eq!(half_width(&[1.0, 1.0, 1.0], 1), None);
        assert_eq!(half_width(&[], 0), None);
    }

    /// Verbatim copy of `trigger_onset`'s `off <= on` fast path and of
    /// `runs_from` before they were merged into one state machine.
    fn old_trigger_onset_fast(c: &[f64], on: f64, off: f64) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut start: Option<usize> = None;
        for (i, &v) in c.iter().enumerate() {
            match start {
                None => {
                    if v > on {
                        start = Some(i);
                    }
                }
                Some(s) => {
                    if v <= off || v.is_nan() {
                        out.push((s, i - 1));
                        start = None;
                    }
                }
            }
        }
        if let Some(s) = start {
            out.push((s, c.len() - 1));
        }
        out
    }

    fn old_runs_from(curve: &[f64], from: usize, thr: f64) -> Vec<(usize, Option<usize>)> {
        let off_thr = thr / 2.0;
        let mut out = Vec::new();
        let mut start: Option<usize> = None;
        for (i, &v) in curve.iter().enumerate().skip(from) {
            match start {
                None => {
                    if v > thr {
                        start = Some(i);
                    }
                }
                Some(s) => {
                    if v <= off_thr || v.is_nan() {
                        out.push((s, Some(i - 1)));
                        start = None;
                    }
                }
            }
        }
        if let Some(s) = start {
            out.push((s, None));
        }
        out
    }

    #[test]
    fn fast_trigger_and_runs_from_match_the_old_state_machines() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let levels = [0.0, 0.1, 0.15, 0.2, 0.3, 0.5, 0.6, 1.0];
        for case in 0..10_000 {
            let n = (next() % 64) as usize;
            let c: Vec<f64> = (0..n)
                .map(|_| match next() % 16 {
                    0 => f64::NAN,
                    1..=4 => levels[(next() % levels.len() as u64) as usize],
                    _ => (next() >> 11) as f64 / (1u64 << 53) as f64,
                })
                .collect();
            let on = levels[1 + (next() % (levels.len() as u64 - 1)) as usize];
            let off = match case % 4 {
                0 => on,
                1 => on / 2.0,
                2 => 0.0,
                _ => on * ((next() >> 11) as f64 / (1u64 << 53) as f64),
            };
            assert_eq!(
                trigger_onset(&c, on, off),
                old_trigger_onset_fast(&c, on, off)
            );
            let from = (next() % (n as u64 + 3)) as usize;
            assert_eq!(runs_from(&c, from, on), old_runs_from(&c, from, on));
        }
    }

    /// `cargo test --release -p qn-picker --lib time_trigger -- --ignored --nocapture`
    #[test]
    #[ignore = "timing only"]
    fn time_trigger_onset_fast_path() {
        let c: Vec<f64> = (0..360_000)
            .map(|i| ((i as f64 * 0.013).sin() * (i as f64 * 0.0007).cos()).abs())
            .collect();
        let time = |f: &dyn Fn() -> usize| {
            (0..7)
                .map(|_| {
                    let t = std::time::Instant::now();
                    std::hint::black_box(f());
                    t.elapsed().as_secs_f64()
                })
                .fold(f64::INFINITY, f64::min)
        };
        let old = time(&|| old_trigger_onset_fast(&c, 0.6, 0.3).len());
        let new = time(&|| trigger_onset(&c, 0.6, 0.3).len());
        println!(
            "trigger_onset 360k: old {:.1} µs, new {:.1} µs",
            old * 1e6,
            new * 1e6
        );
    }
}
