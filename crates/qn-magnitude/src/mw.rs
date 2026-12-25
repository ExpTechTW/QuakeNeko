//! Moment magnitude Mw from S-wave displacement spectra — a port of gdms-eq
//! `internal/moment/moment.go`.
//!
//! At each station the horizontal S window is transformed to a displacement
//! amplitude spectrum and fitted, over the band where it stands above the
//! pre-P noise, with the Brune ω² source
//! `U(f) = Ω₀ · exp(−π f t*) / (1 + (f/fc)²)`, the corner `fc` shared by all
//! stations (a grid search) and `t*` free at each. The plateau gives
//! `M₀ = 4π ρ β³ Ω₀ / (G(R) · R_θφ · F)` with `R_θφ = 0.55`, `F = 2` and
//! `G(R)` 1/R to 50 km, flat to 170 km, then `R^−½`;
//! `Mw = ⅔ (log10 M₀ − 9.1)`; the event Mw is the stations' median, raised
//! by 0.278 per unit above 4.9 (gdms-eq's large-event correction).

use crate::config::MwConfig;
use crate::input::{Instrument3C, beyond, cut, finite_runs, first_reading, ground_units, index_of};
use crate::mwp::moment_of_mw;
use crate::network::median;
use crate::qualifier::{
    BoundReason, MW_BRUNE_STRESS_DROP_MPA, MW_CORNER_BAND_FACTOR, MW_MAX_STRESS_DROP_MPA,
    MW_SPECTRAL_LOWER_BOUND,
};
use qn_core::{Epoch, MagType, Magnitude, StationId, StationMagnitude};
use qn_dsp::{GroundMotion, amplitude_spectrum};
use std::f64::consts::{LOG10_E, PI};

/// One station's view of the event (gdms-eq `moment.Site`).
#[derive(Clone, Debug, PartialEq)]
pub struct MwSite<'a> {
    /// The station.
    pub station: StationId,
    /// Instruments in preference order.
    pub instruments: &'a [Instrument3C],
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// P arrival.
    pub tp: Epoch,
    /// S arrival.
    pub ts: Epoch,
    /// The next event's arrival: the S window ends there.
    pub until: Option<Epoch>,
}

/// One station's usable displacement spectrum: log-spaced frequencies (Hz)
/// and amplitudes (m·s) of the horizontal vector sum.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplacementSpectrum {
    /// The station.
    pub station: StationId,
    /// The instrument id.
    pub instrument: String,
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// Length of the S window the spectrum was taken from, s.
    pub window_s: f64,
    /// Frequencies, Hz.
    pub f: Vec<f64>,
    /// Displacement amplitudes, m·s.
    pub a: Vec<f64>,
}

/// One station's fit (gdms-eq `moment.Station`).
#[derive(Clone, Debug, PartialEq)]
pub struct MwStation {
    /// The station.
    pub station: StationId,
    /// The instrument id.
    pub instrument: String,
    /// Hypocentral distance, km.
    pub r_km: f64,
    /// Plateau of the displacement spectrum, m·s.
    pub omega0: f64,
    /// Attenuation t*, s.
    pub t_star: f64,
    /// The station's Mw.
    pub mw: f64,
    /// Lowest frequency fitted, Hz.
    pub f_lo: f64,
    /// Highest frequency fitted, Hz.
    pub f_hi: f64,
    /// Length of the S window measured, s.
    pub window_s: f64,
}

impl MwStation {
    /// As a [`StationMagnitude`]: amplitude = Ω₀ (m·s), distance = hypocentral.
    pub fn to_station_magnitude(&self) -> StationMagnitude {
        let band = self.instrument.rsplit('.').next().unwrap_or("");
        StationMagnitude {
            station: self.station.clone(),
            channel: format!("{band}?"),
            mag_type: MagType::Mw,
            value: self.mw,
            amplitude: self.omega0,
            period: None,
            distance_km: self.r_km,
            used: true,
        }
    }
}

/// The event's moment magnitude (gdms-eq `moment.Result`).
#[derive(Clone, Debug, PartialEq)]
pub struct MwResult {
    /// `NaN` when fewer than `min_stations` were fitted.
    pub mw: f64,
    /// Before the large-event correction.
    pub mw_spectral: f64,
    /// Seismic moment, N·m.
    pub m0: f64,
    /// The shared corner frequency, Hz.
    pub fc: f64,
    /// The S velocity at the source the moments were computed with, km/s.
    pub beta_km_s: f64,
    /// The lowest frequency any spectrum could start at (the configured
    /// floor), Hz.
    pub f_min: f64,
    /// Stations fitted.
    pub n: usize,
    /// Each station's fit.
    pub stations: Vec<MwStation>,
    /// Why each instrument tried was not used.
    pub skipped: Vec<String>,
}

impl MwResult {
    /// No result: every value `NaN`, no stations.
    pub(crate) fn empty() -> Self {
        Self {
            mw: f64::NAN,
            mw_spectral: f64::NAN,
            m0: f64::NAN,
            fc: f64::NAN,
            beta_km_s: f64::NAN,
            f_min: f64::NAN,
            n: 0,
            stations: vec![],
            skipped: vec![],
        }
    }

    /// Why this Mw is only a lower bound, if it is, the first of:
    ///
    /// 1. its spectral value (before the large-event correction; the value
    ///    itself when there is none) is at least [`MW_SPECTRAL_LOWER_BOUND`]
    ///    ([`BoundReason::SpectralSaturation`]);
    /// 2. the shared corner frequency is at most [`MW_CORNER_BAND_FACTOR`] ×
    ///    the lowest frequency any station was fitted from — the plateau lies
    ///    below the band ([`BoundReason::CornerBelowBand`]);
    /// 3. the stress drop that corner implies for the spectral moment
    ///    ([`Self::implied_stress_drop_mpa`]) exceeds
    ///    [`MW_MAX_STRESS_DROP_MPA`]: no source has such a corner, so it is
    ///    the window's or the attenuation's and the plateau lies below the
    ///    band ([`BoundReason::StressDropImplausible`]);
    /// 4. more than half the stations start their band at the floor
    ///    ([`Self::f_min`]) and the Brune corner of an event of this Mw at
    ///    [`MW_BRUNE_STRESS_DROP_MPA`] lies at or below twice the floor: the
    ///    plateau of an event this size cannot be in the band
    ///    ([`BoundReason::PlateauBelowBand`]).
    ///
    /// `None` without an Mw; 3 and 4 need [`Self::beta_km_s`] (and 4
    /// [`Self::f_min`]).
    pub fn bound_reason(&self) -> Option<BoundReason> {
        if !self.mw.is_finite() {
            return None;
        }
        if self.spectral() >= MW_SPECTRAL_LOWER_BOUND {
            return Some(BoundReason::SpectralSaturation);
        }
        let f_lo = self
            .stations
            .iter()
            .map(|s| s.f_lo)
            .filter(|f| f.is_finite() && *f > 0.0)
            .fold(f64::INFINITY, f64::min);
        if f_lo.is_finite() && self.fc.is_finite() && self.fc <= MW_CORNER_BAND_FACTOR * f_lo {
            return Some(BoundReason::CornerBelowBand);
        }
        if self.implied_stress_drop_mpa() > MW_MAX_STRESS_DROP_MPA {
            return Some(BoundReason::StressDropImplausible);
        }
        let brune = brune_corner(
            moment_of_mw(self.mw),
            MW_BRUNE_STRESS_DROP_MPA * 1e6,
            self.beta_km_s,
        );
        (self.floor_share() > 0.5 && brune <= MW_CORNER_BAND_FACTOR * self.f_min)
            .then_some(BoundReason::PlateauBelowBand)
    }

    /// The spectral value (before the large-event correction), else the
    /// value.
    fn spectral(&self) -> f64 {
        if self.mw_spectral.is_finite() {
            self.mw_spectral
        } else {
            self.mw
        }
    }

    /// The stress drop, MPa, the shared corner implies for the spectral
    /// moment ([`implied_stress_drop`]); `NaN` without a corner or `β`.
    pub fn implied_stress_drop_mpa(&self) -> f64 {
        implied_stress_drop(moment_of_mw(self.spectral()), self.fc, self.beta_km_s) / 1e6
    }

    /// The share of the fitted stations whose band starts at the floor
    /// ([`Self::f_min`], to rounding); 0 without stations or a floor.
    pub fn floor_share(&self) -> f64 {
        if self.stations.is_empty() || !(self.f_min.is_finite() && self.f_min > 0.0) {
            return 0.0;
        }
        let at_floor = self
            .stations
            .iter()
            .filter(|s| s.f_lo.is_finite() && s.f_lo <= self.f_min * (1.0 + 1e-6))
            .count();
        at_floor as f64 / self.stations.len() as f64
    }

    /// As a network [`Magnitude`] (uncertainty: SD of the station Mw).
    pub fn to_magnitude(&self) -> Option<Magnitude> {
        self.mw.is_finite().then(|| {
            let v: Vec<f64> = self.stations.iter().map(|s| s.mw).collect();
            Magnitude {
                mag_type: MagType::Mw,
                value: self.mw,
                uncertainty: crate::network::spread(&v),
                station_magnitudes: self
                    .stations
                    .iter()
                    .map(MwStation::to_station_magnitude)
                    .collect(),
            }
        })
    }
}

/// Brune's (1970) constant: `fc = 0.4906 β (Δσ / M₀)^⅓` (SI units).
pub const BRUNE_K: f64 = 0.4906;

/// The Brune (1970) corner frequency, Hz, of a source of moment `m0` (N·m)
/// and stress drop `stress_drop_pa` (Pa) in rock of S velocity
/// `beta_km_s`: `fc = 0.4906 β (Δσ / M₀)^⅓`.
pub fn brune_corner(m0: f64, stress_drop_pa: f64, beta_km_s: f64) -> f64 {
    BRUNE_K * beta_km_s * 1000.0 * (stress_drop_pa / m0).cbrt()
}

/// The stress drop, Pa, a corner `fc` (Hz) implies for a source of moment
/// `m0` (N·m) in rock of S velocity `beta_km_s` (the inverse of
/// [`brune_corner`]): `Δσ = M₀ (fc / (0.4906 β))³` (Allmann & Shearer 2009,
/// eq. 3, with Brune's k).
pub fn implied_stress_drop(m0: f64, fc: f64, beta_km_s: f64) -> f64 {
    m0 * (fc / (BRUNE_K * beta_km_s * 1000.0)).powi(3)
}

/// gdms-eq `spreading`: `G(R)` per metre of source distance — `1/R` to 50
/// km, flat to 170 km, then `R^−½` (R clamped to ≥ 1 km in the first branch).
pub fn spreading(r_km: f64) -> f64 {
    let r = r_km.max(1.0) * 1000.0;
    if r_km <= 50.0 {
        1.0 / r
    } else if r_km <= 170.0 {
        1.0 / 50e3
    } else {
        1.0 / 50e3 * (170.0 / r_km).sqrt()
    }
}

/// The tail of gdms-eq `measure`: a shared corner on the grid
/// `log10 fc = log10 0.05, +0.02, … ≤ log10 30`, minimising the sum of each
/// station's cost per frequency; each station's Mw from its Ω₀; the median.
/// No minimum-station check and no large-event correction (see
/// [`measure_mw`]); `beta` is the S velocity at the source, km/s.
pub fn fit_event(specs: &[DisplacementSpectrum], cfg: &MwConfig, beta_km_s: f64) -> MwResult {
    let mut res = MwResult::empty();
    let specs: Vec<&DisplacementSpectrum> = specs.iter().filter(|s| !s.f.is_empty()).collect();
    if specs.is_empty() {
        return res;
    }
    // Precompute frequency-invariant terms once per station (instead of 140×).
    struct Prep<'a> {
        f: &'a [f64],
        log_a: Vec<f64>,
        xs: Vec<f64>,
        sx: f64,
        denom: f64,
    }
    let preps: Vec<Prep<'_>> = specs
        .iter()
        .map(|sp| {
            let n = sp.f.len().min(sp.a.len());
            let mut log_a = Vec::with_capacity(n);
            let mut xs = Vec::with_capacity(n);
            let (mut sx, mut sxx) = (0.0, 0.0);
            for i in 0..n {
                log_a.push(sp.a[i].log10());
                let x = -PI * sp.f[i] * LOG10_E;
                xs.push(x);
                sx += x;
                sxx += x * x;
            }
            let nf = n as f64;
            Prep {
                f: &sp.f[..n],
                log_a,
                xs,
                sx,
                denom: nf * sxx - sx * sx,
            }
        })
        .collect();
    let max_n = preps.iter().map(|p| p.f.len()).max().unwrap_or(0);
    let mut ys = Vec::with_capacity(max_n);
    let (mut best_fc, mut best_cost) = (f64::NAN, f64::INFINITY);
    // Each station's log10 of the plateau (m·s) and t* (s, 0 to 0.2) at the
    // best corner so far and at this one.
    let mut best: Vec<(f64, f64)> = Vec::new();
    let mut fits: Vec<(f64, f64)> = Vec::with_capacity(preps.len());
    let end = 30f64.log10() + 1e-9;
    let mut lf = 0.05f64.log10();
    while lf <= end {
        let fc = 10f64.powf(lf);
        let inv_fc = 1.0 / fc;
        let mut cost = 0.0;
        fits.clear();
        for pr in &preps {
            let n = pr.f.len();
            let nf = n as f64;
            ys.clear();
            let (mut sy, mut sxy) = (0.0, 0.0);
            for i in 0..n {
                let r = pr.f[i] * inv_fc;
                let y = pr.log_a[i] + (1.0 + r * r).log10();
                sy += y;
                sxy += pr.xs[i] * y;
                ys.push(y);
            }
            let mut b = (nf * sxy - pr.sx * sy) / pr.denom;
            if b.is_nan() || b < 0.0 {
                b = 0.0;
            }
            b = b.min(0.2);
            let a0 = (sy - b * pr.sx) / nf;
            let st_cost: f64 = pr
                .xs
                .iter()
                .zip(&ys)
                .map(|(x, y)| (y - a0 - b * x).powi(2))
                .sum();
            cost += st_cost / nf;
            fits.push((a0, b));
        }
        if cost < best_cost {
            best_cost = cost;
            best_fc = fc;
            std::mem::swap(&mut best, &mut fits);
        }
        lf += 0.02;
    }
    if best.is_empty() {
        return res;
    }
    res.fc = best_fc;
    res.beta_km_s = beta_km_s;
    res.f_min = cfg.with_defaults().f_min;
    let beta_m = beta_km_s * 1000.0;
    for (sp, &(log_omega0, t_star)) in specs.iter().zip(&best) {
        let omega0 = 10f64.powf(log_omega0);
        let g = spreading(sp.r_km);
        let m0 =
            4.0 * PI * cfg.rho * beta_m.powi(3) * omega0 / (g * cfg.radiation * cfg.free_surface);
        let mw = 2.0 / 3.0 * (m0.log10() - 9.1);
        res.stations.push(MwStation {
            station: sp.station.clone(),
            instrument: sp.instrument.clone(),
            r_km: sp.r_km,
            omega0,
            t_star,
            mw,
            f_lo: sp.f[0],
            f_hi: sp.f[sp.f.len() - 1],
            window_s: sp.window_s,
        });
    }
    let mws: Vec<f64> = res.stations.iter().map(|s| s.mw).collect();
    res.n = mws.len();
    res.mw = median(&mws);
    res.m0 = 10f64.powf(1.5 * res.mw + 9.1);
    res
}

/// gdms-eq's large-event correction of a spectral Mw: above `large_knee`,
/// `large_slope` more per unit; unchanged at or below it.
pub fn large_event_corrected(mw: f64, cfg: &MwConfig) -> f64 {
    if mw > cfg.large_knee {
        mw + cfg.large_slope * (mw - cfg.large_knee)
    } else {
        mw
    }
}

/// gdms-eq `Measure`'s large-event correction: keeps the spectral Mw in
/// `mw_spectral` and, above `large_knee`, raises Mw by `large_slope` per unit
/// (a 20 s window and a 0.2 Hz floor cut into large events' plateaus).
pub fn apply_large_event_correction(res: &mut MwResult, cfg: &MwConfig) {
    if res.mw.is_nan() {
        return;
    }
    res.mw_spectral = res.mw;
    if res.mw > cfg.large_knee {
        res.mw = large_event_corrected(res.mw, cfg);
        res.m0 = 10f64.powf(1.5 * res.mw + 9.1);
    }
}

/// N and E spectra are combined bin by bin, so their sampling rates must
/// agree this closely (relative): within it no bin of a 20 s window at
/// 100 Hz is off by more than a tenth of a bin.
const RATE_TOLERANCE: f64 = 1e-4;

/// gdms-eq `station`: one instrument's horizontal S displacement spectrum,
/// trimmed to the band above noise. The S window starts 1 s before S and
/// lasts `min(max(5, 1.5·(S−P)), 20)` s (or to the next event's arrival);
/// the noise window, as long, ends 0.5 s before P. `Err` carries gdms-eq's
/// reason string, or that the N and E sampling rates differ (gdms-eq reads
/// the components on one grid).
pub fn station_spectrum(
    site: &MwSite<'_>,
    instr: &Instrument3C,
    cfg: &MwConfig,
) -> Result<DisplacementSpectrum, String> {
    let cfg = cfg.with_defaults();
    let sp = site.ts - site.tp;
    let mut win = 5f64.max(1.5 * sp).min(20.0);
    let sig_from = site.ts - 1.0;
    let mut sig_to = sig_from + win;
    if let Some(u) = site.until
        && u < sig_to
    {
        if u - sig_from < 4.0 {
            return Err("next event arrives with S".into());
        }
        sig_to = u;
        win = sig_to - sig_from;
    }
    let noise_to = site.tp - 0.5;
    let mut noise_from = noise_to - win;
    let mut cuts = Vec::with_capacity(2);
    for (name, c) in [("N", &instr.n), ("E", &instr.e)] {
        let c = c
            .as_ref()
            .ok_or_else(|| format!("wave: {}{name} missing", instr.band()))?;
        cuts.push((cut(&c.trace, noise_from, sig_to), c.response.as_ref()));
    }
    if cuts
        .iter()
        .any(|(t, _)| finite_runs(&t.data) != 1 || t.end_exclusive() < sig_to - 0.01)
    {
        return Err("gaps or short record".into());
    }
    let [rate_n, fs] = [0, 1].map(|c| cuts[c].0.rate);
    if (rate_n - fs).abs() > RATE_TOLERANCE * fs {
        return Err("N and E sampling rates differ".into());
    }
    let seg_start = cuts
        .iter()
        .map(|(t, _)| t.start)
        .fold(f64::NEG_INFINITY, f64::max);
    if seg_start > noise_from {
        noise_from = seg_start;
    }
    if noise_to - noise_from < 2.0 {
        return Err("no noise window before P".into());
    }
    // Each component's spectra of the signal and noise windows, their
    // frequency steps and the windows' lengths.
    let (mut sig, mut noi) = (Vec::with_capacity(2), Vec::with_capacity(2));
    let mut vel = false;
    for (tr, resp) in &cuts {
        let resp = resp.as_ref().ok_or("no RESP epoch")?;
        vel = resp.motion()? == GroundMotion::Velocity;
        let x = ground_units(&tr.data, resp.sensitivity, cfg.clip_counts)?;
        let spectrum = |t0: Epoch, t1: Epoch| {
            let i0 = index_of(t0, tr.start, fs).max(0) as usize;
            let i1 = (index_of(t1, tr.start, fs).max(0) as usize).min(x.len());
            let window = x.get(i0..i1).unwrap_or_default();
            let (amplitudes, df) = amplitude_spectrum(window, fs);
            (amplitudes, df, window.len())
        };
        sig.push(spectrum(sig_from, sig_to));
        noi.push(spectrum(noise_from, noise_to));
    }
    let ((s_n, df, sig_len), (s_e, ..)) = (&sig[0], &sig[1]);
    let ((n_n, dfn, noise_len), (n_e, ..)) = (&noi[0], &noi[1]);
    // Stationary noise's amplitude spectrum grows as √T.
    let n_scale = (*sig_len as f64 / (*noise_len).max(1) as f64).sqrt();
    let n_len = n_n.len().min(n_e.len());
    let noise_at = |f: f64| -> f64 {
        let k = ((f / dfn).round() as usize).min(n_len - 1);
        n_scale * n_n[k].hypot(n_e[k])
    };
    let s_len = s_n.len().min(s_e.len());
    let mut out = DisplacementSpectrum {
        station: site.station.clone(),
        instrument: instr.id.clone(),
        r_km: site.r_km,
        window_s: win,
        f: vec![],
        a: vec![],
    };
    let end = (0.4 * fs).log10();
    let mut lf = cfg.f_min.log10();
    while lf <= end {
        let (f0, f1) = (10f64.powf(lf - 0.05), 10f64.powf(lf + 0.05));
        let (k0, k1) = ((f0 / df).ceil(), (f1 / df).floor());
        if k1 < k0 || k1 >= s_len as f64 {
            lf += 0.1;
            continue;
        }
        let (k0, k1) = (k0 as usize, k1 as usize);
        let (mut ss, mut nn) = (0.0, 0.0);
        for k in k0..=k1 {
            ss += s_n[k] * s_n[k] + s_e[k] * s_e[k];
            let v = noise_at(k as f64 * df);
            nn += v * v;
        }
        let f = 10f64.powf(lf);
        let cnt = (k1 - k0 + 1) as f64;
        let (mut amp, noise) = ((ss / cnt).sqrt(), (nn / cnt).sqrt());
        if noise > 0.0 && amp / noise < cfg.min_snr {
            if !out.f.is_empty() {
                break; // the band ends at the first frequency lost in noise
            }
            lf += 0.1;
            continue;
        }
        let w = 2.0 * PI * f;
        if vel {
            amp /= w;
        } else {
            amp /= w * w;
        }
        out.f.push(f);
        out.a.push(amp);
        lf += 0.1;
    }
    if out.f.len() < 4 || out.f[out.f.len() - 1] / out.f[0] < cfg.min_band {
        return Err(format!("band above noise {} bins", out.f.len()));
    }
    Ok(out)
}

/// gdms-eq `moment.Measure`: the first usable spectrum at each site within
/// `max_r` (a site further away is skipped as `beyond N km`, hypocentral);
/// fewer than `min_stations` give no Mw; then [`fit_event`] with
/// `cfg.beta_km_s()` and [`apply_large_event_correction`].
pub fn measure_mw(sites: &[MwSite<'_>], cfg: &MwConfig) -> MwResult {
    let cfg = cfg.with_defaults();
    let mut specs = Vec::new();
    let mut skipped = Vec::new();
    for s in sites {
        if beyond(&s.station, s.r_km, cfg.max_r, &mut skipped) {
            continue;
        }
        specs.extend(first_reading(s.instruments, &mut skipped, |inst| {
            station_spectrum(s, inst, &cfg)
        }));
    }
    let mut res = if specs.len() < cfg.min_stations {
        MwResult::empty()
    } else {
        fit_event(&specs, &cfg, cfg.beta_km_s())
    };
    res.skipped = skipped;
    apply_large_event_correction(&mut res, &cfg);
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{ChannelResponse, Component};
    use qn_core::{Nslc, ResponseUnits, Trace};

    fn brune(om: f64, fc: f64, ts: f64) -> (Vec<f64>, Vec<f64>) {
        let mut f = vec![];
        let mut a = vec![];
        let mut lf = 0.2f64.log10();
        while lf <= 20f64.log10() {
            let x = 10f64.powf(lf);
            f.push(x);
            a.push(om * (-PI * x * ts).exp() / (1.0 + (x / fc).powi(2)));
            lf += 0.1;
        }
        (f, a)
    }

    fn result(mw: f64, mw_spectral: f64, fc: f64, f_lo: &[f64]) -> MwResult {
        MwResult {
            mw,
            mw_spectral,
            m0: f64::NAN,
            fc,
            beta_km_s: 3.5,
            f_min: 0.2,
            n: f_lo.len(),
            stations: f_lo
                .iter()
                .map(|&f_lo| MwStation {
                    station: StationId::new("TW", "A"),
                    instrument: "A.10.HH".into(),
                    r_km: 50.0,
                    omega0: 1e-6,
                    t_star: 0.05,
                    mw,
                    f_lo,
                    f_hi: 10.0,
                    window_s: 20.0,
                })
                .collect(),
            skipped: vec![],
        }
    }

    /// The spectral value (before the large-event correction) at 6 or
    /// above, or a corner within twice the lowest fitted frequency, makes Mw
    /// a lower bound. The 2026-12-18 M7.1 Hokkaido event read Mw 6.58 from
    /// a spectral 6.22 with its corner at 0.397 Hz, 0.32 Hz the lowest band.
    #[test]
    fn saturated_or_band_limited_mw_is_a_lower_bound() {
        let r = result(6.58, 6.22, 0.397, &[0.4, 0.32]);
        assert_eq!(r.bound_reason(), Some(BoundReason::SpectralSaturation));
        let r = result(5.9, 5.8, 0.6, &[0.4, 0.32]);
        assert_eq!(r.bound_reason(), Some(BoundReason::CornerBelowBand));
        let r = result(5.9, 5.8, 0.65, &[0.4, 0.32]);
        assert_eq!(r.bound_reason(), None);
        // Without the spectral value, the value itself.
        let r = result(6.0, f64::NAN, 3.0, &[0.4]);
        assert_eq!(r.bound_reason(), Some(BoundReason::SpectralSaturation));
        let r = result(3.2, 3.2, 4.35, &[0.32, 0.63]);
        assert_eq!(r.bound_reason(), None);
        assert_eq!(result(f64::NAN, 6.5, 0.1, &[0.4]).bound_reason(), None);
        // Stations without a usable band do not count.
        let r = result(4.0, 4.0, 0.5, &[f64::NAN, 0.0]);
        assert_eq!(r.bound_reason(), None);
    }

    /// Brune's corner and the stress drop it implies invert each other; an
    /// M₀ 1e18 N·m source at 10 MPa in 3.5 km/s rock has its corner at
    /// 0.4906 · 3500 · (1e7 / 1e18)^⅓ = 0.370 Hz.
    #[test]
    fn brune_corner_and_stress_drop_invert_each_other() {
        let fc = brune_corner(1e18, 10e6, 3.5);
        assert!((fc - 0.4906 * 3500.0 * 1e-11f64.cbrt()).abs() < 1e-12);
        assert!((fc - 0.370).abs() < 1e-3, "{fc}");
        assert!((implied_stress_drop(1e18, fc, 3.5) / 10e6 - 1.0).abs() < 1e-12);
        assert!(implied_stress_drop(1e18, f64::NAN, 3.5).is_nan());
    }

    /// The stress drop the shared corner implies for the spectral moment
    /// above 100 MPa (Allmann & Shearer 2009) makes Mw a lower bound. The
    /// 2026-07-28 Kumamoto Mww 6.8 read Mw 6.30 from a spectral 5.993 with
    /// its corner at 0.869 Hz: about 160 MPa.
    #[test]
    fn implausible_stress_drop_makes_a_lower_bound() {
        let kumamoto = result(6.30, 5.993, 0.869, &[0.2; 37]);
        let mpa = kumamoto.implied_stress_drop_mpa();
        assert!((150.0..170.0).contains(&mpa), "{mpa}");
        assert_eq!(
            kumamoto.bound_reason(),
            Some(BoundReason::StressDropImplausible)
        );
        // Either side of 100 MPa, the band well above the floor.
        let at_100 = brune_corner(moment_of_mw(5.0), 100e6, 3.5);
        let r = result(5.28, 5.0, at_100 * 1.01, &[0.4, 0.5]);
        assert!(r.implied_stress_drop_mpa() > 100.0);
        assert_eq!(r.bound_reason(), Some(BoundReason::StressDropImplausible));
        let r = result(5.28, 5.0, at_100 * 0.99, &[0.4, 0.5]);
        assert!(r.implied_stress_drop_mpa() < 100.0);
        assert_eq!(r.bound_reason(), None);
        // Without β there is no stress drop.
        let mut r = result(5.28, 5.0, at_100 * 2.0, &[0.4, 0.5]);
        r.beta_km_s = f64::NAN;
        assert!(r.implied_stress_drop_mpa().is_nan());
        assert_eq!(r.bound_reason(), None);
    }

    /// Most bands starting at the floor, for an Mw whose Brune corner at 10
    /// MPa lies within twice the floor, make Mw a lower bound: the plateau
    /// of an event that size cannot be in the band. With β 3.5 km/s and the
    /// 0.2 Hz floor that is Mw 5.87 and above.
    #[test]
    fn plateau_below_the_floor_makes_a_lower_bound() {
        let m0 = 10e6 * (BRUNE_K * 3500.0 / 0.4f64).powi(3);
        let threshold = crate::mwp::mw_of_moment(m0);
        assert!((threshold - 5.865).abs() < 0.01, "{threshold}");
        // fc 0.6 Hz: above twice the floor, about 27 MPa for the spectral 5.8.
        let above = threshold + 0.01;
        let below = threshold - 0.01;
        let r = result(above, 5.8, 0.6, &[0.2, 0.2, 0.32]);
        assert!(r.implied_stress_drop_mpa() < 100.0);
        assert!((r.floor_share() - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(r.bound_reason(), Some(BoundReason::PlateauBelowBand));
        let r = result(below, 5.8, 0.6, &[0.2, 0.2, 0.32]);
        assert_eq!(r.bound_reason(), None);
        // Half the stations at the floor is not more than half.
        let r = result(above, 5.8, 0.6, &[0.2, 0.32]);
        assert_eq!(r.floor_share(), 0.5);
        assert_eq!(r.bound_reason(), None);
        // Without the floor or β, no verdict.
        let mut r = result(above, 5.8, 0.6, &[0.2, 0.2, 0.32]);
        r.f_min = f64::NAN;
        assert_eq!(r.floor_share(), 0.0);
        assert_eq!(r.bound_reason(), None);
        let mut r = result(above, 5.8, 0.6, &[0.2, 0.2, 0.32]);
        r.beta_km_s = f64::NAN;
        assert_eq!(r.bound_reason(), None);
        assert_eq!(MwResult::empty().floor_share(), 0.0);
    }

    /// The large-event correction above 4.9 (gdms-eq: +0.278 per unit).
    #[test]
    fn large_event_correction_lifts_from_four_point_nine() {
        let cfg = MwConfig::default().with_defaults();
        assert_eq!(large_event_corrected(4.0, &cfg), 4.0);
        assert!((large_event_corrected(6.0, &cfg) - (6.0 + 0.278 * 1.1)).abs() < 1e-12);
    }

    /// A site beyond `max_r` (hypocentral) is skipped by distance.
    #[test]
    fn far_sites_are_skipped_by_distance() {
        let site = MwSite {
            station: StationId::new("TW", "FAR"),
            instruments: &[],
            r_km: 150.5,
            tp: 60.0,
            ts: 90.0,
            until: None,
        };
        let r = measure_mw(&[site], &MwConfig::default());
        assert!(r.mw.is_nan());
        assert_eq!(r.skipped, ["TW.FAR: beyond 150 km"]);
    }

    /// An `HH` instrument, N and E at the given sampling rates: weak noise,
    /// and from S (30 s in) a burst of 0.3 to 8 Hz.
    fn horizontals(rates: [f64; 2]) -> Instrument3C {
        let [n, e] = [("HHN", rates[0]), ("HHE", rates[1])].map(|(cha, rate)| {
            let data = (0..(60.0 * rate) as usize).map(|i| {
                let t = i as f64 / rate;
                let mut v = (i * 7919 % 101) as f64 - 50.0;
                if t > 30.0 {
                    let burst = |f: f64| (2.0 * PI * f * t).sin();
                    v += 1e5
                        * [0.3, 0.6, 1.1, 2.0, 4.0, 8.0]
                            .map(burst)
                            .iter()
                            .sum::<f64>();
                }
                v as f32
            });
            Some(Component {
                trace: Trace::new(Nslc::new("TW", "A", "", cha), 0.0, rate, data.collect()),
                response: Some(ChannelResponse {
                    sensitivity: 1e9,
                    units: ResponseUnits::Velocity,
                    paz: None,
                }),
            })
        });
        Instrument3C {
            id: "A..HH".into(),
            z: None,
            n,
            e,
            borehole: false,
        }
    }

    /// Bins of different width cannot be combined: such a station gives no
    /// spectrum. Rates that differ in a header's last digits are the same.
    #[test]
    fn differing_horizontal_rates_give_no_spectrum() {
        let cfg = MwConfig::default();
        let instruments = |rates| [horizontals(rates)];
        let measure = |rates| {
            let site = MwSite {
                station: StationId::new("TW", "A"),
                instruments: &instruments(rates),
                r_km: 100.0,
                tp: 18.0,
                ts: 30.0,
                until: None,
            };
            measure_mw(&[site], &cfg).skipped
        };
        for rates in [[50.0, 100.0], [100.0, 50.0]] {
            assert_eq!(measure(rates), ["A..HH: N and E sampling rates differ"]);
        }
        for rates in [[100.0, 100.0], [50.0, 50.0], [100.0, 100.000_01]] {
            assert!(measure(rates).is_empty(), "{rates:?}: {:?}", measure(rates));
        }
    }

    #[test]
    fn spreading_branches() {
        assert_eq!(spreading(0.5), 1.0 / 1000.0);
        assert_eq!(spreading(10.0), 1.0 / 10e3);
        assert_eq!(spreading(100.0), 1.0 / 50e3);
        assert!((spreading(680.0) - 1.0 / 50e3 * 0.5).abs() < 1e-18);
    }

    #[test]
    fn event_fit_recovers_moment_and_corner() {
        let cfg = MwConfig::default();
        let mut specs = vec![];
        let target_mw = 3.0f64;
        let m0 = 10f64.powf(1.5 * target_mw + 9.1);
        for (k, r) in [20.0, 60.0, 120.0].into_iter().enumerate() {
            let om = m0 * spreading(r) * 0.55 * 2.0 / (4.0 * PI * 2700.0 * 3500f64.powi(3));
            let (f, a) = brune(om, 2.0, 0.01 * (k + 1) as f64);
            specs.push(DisplacementSpectrum {
                station: StationId::new("TW", "A"),
                instrument: "A.10.HH".into(),
                r_km: r,
                f,
                a,
                window_s: 12.0,
            });
        }
        let mut res = fit_event(&specs, &cfg, 3.5);
        // fc = 2 Hz falls between grid points (0.02 in log10): Ω₀ is biased slightly.
        assert!((res.mw - target_mw).abs() < 0.01, "{}", res.mw);
        assert!((res.fc / 2.0 - 1.0).abs() < 0.05, "{}", res.fc);
        assert_eq!(res.n, 3);
        assert_eq!(res.beta_km_s, 3.5);
        assert_eq!(res.f_min, cfg.with_defaults().f_min);
        assert!(res.stations.iter().all(|s| s.window_s == 12.0));
        apply_large_event_correction(&mut res, &cfg);
        assert_eq!(res.mw, res.mw_spectral);
        // Above the knee.
        let mut big = MwResult {
            mw: 5.9,
            ..MwResult::empty()
        };
        apply_large_event_correction(&mut big, &cfg);
        assert!((big.mw - (5.9 + 0.278)).abs() < 1e-12);
        assert_eq!(big.mw_spectral, 5.9);
        assert!((big.m0 - 10f64.powf(1.5 * big.mw + 9.1)).abs() / big.m0 < 1e-12);
        let mut none = MwResult::empty();
        apply_large_event_correction(&mut none, &cfg);
        assert!(none.mw_spectral.is_nan());
        assert!(fit_event(&[], &cfg, 3.5).mw.is_nan());
        assert!(res.to_magnitude().is_some());
    }
}
