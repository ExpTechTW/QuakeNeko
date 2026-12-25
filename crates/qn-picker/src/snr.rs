//! The arrival signal-to-noise ratio PhaseNet picks are gated on
//! (docs/ASSOCIATION.md, "Picks feeding the associator").
//!
//! It is the pick study's definition, which set the threshold of 2: no
//! catalogue arrival had less, while two thirds of the 0.3-threshold P picks
//! on continuous data did. The raw counts from 25 s before the pick to 3.5 s
//! after it are demeaned and band-passed 1–8 Hz by a causal 4-pole
//! Butterworth started in steady state (the first 15 s are burn-in); the SNR
//! is the RMS over `[t, t + 3 s)` over the RMS over `[t − 10 s, t − 0.5 s)`.
//! Over several channels (S: north and east) the mean squares are summed
//! first, which is the RMS of the vector sum.

use qn_core::Epoch;
use qn_dsp::{Band, butter};

/// Band-pass corners, Hz. The high corner is capped at 0.45 × the rate.
pub const SNR_BAND_HZ: (f64, f64) = (1.0, 8.0);
/// The signal window, from the pick, s.
pub const SNR_SIGNAL_S: f64 = 3.0;
/// The noise window, from this long before the pick …
pub const SNR_NOISE_FROM_S: f64 = 10.0;
/// … to this long before it, s.
pub const SNR_NOISE_TO_S: f64 = 0.5;
/// Where the filter starts, s before the pick (15 s of burn-in before the
/// noise window).
pub const SNR_LEAD_S: f64 = 25.0;
/// Data read after the pick, s.
pub const SNR_TAIL_S: f64 = 3.5;
/// The shortest signal or noise window measured, s; a shorter one (at the
/// ends of the data) gives no SNR.
pub const SNR_MIN_WINDOW_S: f64 = 1.0;

/// The SNR of an arrival at `t` on `channels`, each sampled at `rate` from
/// `start` (the same grid, gap-free, raw counts). Data before `start` or past
/// the end shorten the burn-in or the windows. `None` when a window has less
/// than [`SNR_MIN_WINDOW_S`] of data, a sample there is not finite, the rate
/// cannot carry the band, or the noise is zero.
pub fn arrival_snr<T: Copy + Into<f64>>(
    channels: &[&[T]],
    start: Epoch,
    rate: f64,
    t: Epoch,
) -> Option<f64> {
    let len = channels.iter().map(|c| c.len()).min()?;
    if !(rate.is_finite() && rate > 0.0 && t.is_finite() && start.is_finite()) || len == 0 {
        return None;
    }
    let eps = 1e-6;
    let a = (((t - SNR_LEAD_S - start) * rate) - eps).ceil().max(0.0);
    let b = (((t + SNR_TAIL_S - start) * rate) + eps).floor();
    if !(a.is_finite() && b.is_finite()) || b < a || a >= len as f64 {
        return None;
    }
    let (a, b) = (a as usize, (b as usize).min(len - 1));
    if b < a {
        return None;
    }
    let s0 = start + a as f64 / rate;
    let n = b - a + 1;
    let window = |from: f64, to: f64| -> Option<(usize, usize)> {
        let i0 = ((from - s0) * rate).round().max(0.0) as usize;
        let i1 = (((to - s0) * rate).round().max(0.0) as usize).min(n);
        (i1 > i0 && (i1 - i0) as f64 >= SNR_MIN_WINDOW_S * rate - 0.5).then_some((i0, i1))
    };
    let sig_w = window(t, t + SNR_SIGNAL_S)?;
    let noise_w = window(t - SNR_NOISE_FROM_S, t - SNR_NOISE_TO_S)?;
    let hi = SNR_BAND_HZ.1.min(0.45 * rate);
    let sos = butter(4, Band::Bandpass(SNR_BAND_HZ.0, hi), rate).ok()?;
    let mean_square = |x: &[f64], (i0, i1): (usize, usize)| -> f64 {
        x[i0..i1].iter().map(|v| v * v).sum::<f64>() / (i1 - i0) as f64
    };
    let (mut sig, mut noise) = (0.0, 0.0);
    for c in channels {
        let mut x: Vec<f64> = c[a..=b].iter().map(|&v| v.into()).collect();
        if x.iter().any(|v| !v.is_finite()) {
            return None;
        }
        qn_dsp::demean(&mut x);
        qn_dsp::sosfilt_steady(&sos, &mut x);
        sig += mean_square(&x, sig_w);
        noise += mean_square(&x, noise_w);
    }
    let r = (sig / noise).sqrt();
    (noise > 0.0 && r.is_finite()).then_some(r)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use qn_dsp::sos_response;
    use std::f64::consts::PI;

    /// Seeded Gaussian noise (SplitMix64 + Box–Muller).
    pub(crate) fn noise(n: usize, sigma: f64, seed: u64) -> Vec<f64> {
        let mut s = seed;
        let mut next = move || {
            s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                let (u1, u2) = (next().max(1e-300), next());
                sigma * (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos()
            })
            .collect()
    }

    /// The band-pass's gain at `f` Hz, 100 Hz sampling.
    fn gain(f: f64) -> f64 {
        let sos = butter(4, Band::Bandpass(SNR_BAND_HZ.0, SNR_BAND_HZ.1), 100.0).unwrap();
        sos_response(&sos, f, 100.0).norm()
    }

    /// 60 s at 100 Hz: steady "noise" of 2 and 4 Hz sines (unit amplitude
    /// each), plus a 6 Hz arrival from 30 s whose amplitude makes the SNR
    /// exactly `snr`. Every window holds whole cycles of every sine and of
    /// their differences, so the mean squares are exact; the arrival starts
    /// 0.45 s early so the filter's switch-on transient falls between the
    /// windows.
    pub(crate) fn arrival(snr: f64) -> Vec<f64> {
        let noise_power = (gain(2.0).powi(2) + gain(4.0).powi(2)) / 2.0;
        let amp = ((snr * snr - 1.0) * noise_power * 2.0).sqrt() / gain(6.0);
        (0..6000)
            .map(|i| {
                let t = i as f64 / 100.0;
                let mut v = (2.0 * PI * 2.0 * t).sin() + (2.0 * PI * 4.0 * t + 1.0).sin();
                if t >= 29.55 {
                    v += amp * (2.0 * PI * 6.0 * (t - 29.55)).sin();
                }
                v
            })
            .collect()
    }

    #[test]
    fn a_synthetic_arrival_reads_its_snr() {
        for want in [1.5, 3.0] {
            let x = arrival(want);
            let got = arrival_snr(&[&x], 0.0, 100.0, 30.0).expect("snr");
            assert!(
                (got - want).abs() < 0.02 * want,
                "SNR {got:.4}, want {want}"
            );
        }
        // Over seeded white noise (σ 0.5) as well, within the noise's spread.
        for want in [1.5, 3.0] {
            let x: Vec<f64> = arrival(want)
                .iter()
                .zip(noise(6000, 0.5, 11))
                .map(|(a, b)| a + b)
                .collect();
            let got = arrival_snr(&[&x], 0.0, 100.0, 30.0).expect("snr");
            assert!(
                (got - want).abs() < 0.15 * want,
                "SNR {got:.3}, want {want}"
            );
        }
        // White noise alone reads about 1.
        let x = noise(6000, 1.0, 9);
        let s = arrival_snr(&[&x], 0.0, 100.0, 30.0).unwrap();
        assert!((0.7..1.4).contains(&s), "{s}");
    }

    #[test]
    fn channels_sum_their_mean_squares() {
        // The arrival on one channel only, its noise alone on the other: the
        // vector sum's SNR lies between the two channels' own.
        let sig = arrival(3.0);
        let quiet = arrival(1.0);
        let one = arrival_snr(&[&sig], 0.0, 100.0, 30.0).unwrap();
        let both = arrival_snr(&[&sig, &quiet], 0.0, 100.0, 30.0).unwrap();
        let other = arrival_snr(&[&quiet], 0.0, 100.0, 30.0).unwrap();
        assert!(both < one && both > other, "{other} < {both} < {one}");
        // sqrt((9 + 1) / 2): the two noises add, the one arrival stays.
        assert!((both - 5f64.sqrt()).abs() < 0.05, "{both}");
        // A channel and its copy give the channel's SNR.
        let twice = arrival_snr(&[&sig, &sig], 0.0, 100.0, 30.0).unwrap();
        assert!((twice - one).abs() < 1e-9);
    }

    #[test]
    fn scale_offset_and_start_do_not_matter() {
        let x = arrival(2.0);
        let y: Vec<f64> = x.iter().map(|v| 250.0 * v + 1.0e4).collect();
        let a = arrival_snr(&[&x], 0.0, 100.0, 30.0).unwrap();
        let b = arrival_snr(&[&y], 1000.0, 100.0, 1030.0).unwrap();
        assert!((a - b).abs() < 1e-6 * a, "{a} {b}");
    }

    #[test]
    fn edges_and_bad_input_give_none() {
        let x = arrival(3.0);
        // Less than 1 s of noise before the pick, or of signal after it.
        assert!(arrival_snr(&[&x], 0.0, 100.0, 1.2).is_none());
        assert!(arrival_snr(&[&x], 0.0, 100.0, 59.5).is_none());
        // A short burn-in or a short window is still measured.
        assert!(arrival_snr(&[&x], 0.0, 100.0, 5.0).is_some());
        assert!(arrival_snr(&[&x], 0.0, 100.0, 58.0).is_some());
        // Outside the data, NaN inside the span, bad rates, no channel.
        assert!(arrival_snr(&[&x], 0.0, 100.0, 200.0).is_none());
        let mut g = x.clone();
        g[2500] = f64::NAN;
        assert!(arrival_snr(&[&g], 0.0, 100.0, 30.0).is_none());
        assert!(
            arrival_snr(&[&g], 0.0, 100.0, 51.0).is_some(),
            "NaN before the span"
        );
        assert!(arrival_snr(&[&x], 0.0, f64::NAN, 30.0).is_none());
        assert!(arrival_snr(&[&x], 0.0, 1.0, 30.0).is_none());
        assert!(arrival_snr::<f64>(&[], 0.0, 100.0, 30.0).is_none());
        assert!(arrival_snr(&[&vec![0.0; 6000]], 0.0, 100.0, 30.0).is_none());
        // 20 Hz data: the band's top is capped below Nyquist.
        let slow: Vec<f64> = x.iter().step_by(5).copied().collect();
        assert!(arrival_snr(&[&slow], 0.0, 20.0, 30.0).is_some());
    }
}
