//! Whether a located candidate is an earthquake, and which picks are its own,
//! decided by a log-likelihood ratio (`docs/ASSOCIATION.md`, after Horiuchi
//! et al. 2005, Liu & Yamada 2014, Tamaribuchi et al. 2014 and GaMMA).
//!
//! The ratio compares "an earthquake at `h = (lat, lon, z, t0)` of magnitude
//! `M`" with "the picks are background triggers". Over the stations whose
//! data covered the predicted P (`data_start ≤ τP − 5 s`, `data_end ≥ τP +
//! 3 s`; the others are "not yet arrived" and contribute nothing) it sums:
//!
//! 1. per associated pick, the time term
//!    `ℓt = ln(q·f(t − τφ)/rate + 1 − q)`, `f = (1 − ε)·N(0, σφ) + ε/(2·tolφ)`;
//! 2. per associated P pick with Pd, the amplitude term
//!    `ℓa = ln N(log10 pd; log10 Pd_pred(M, R), σa) − ln N(log10 pd; log10 noise + 0.3, σn)`;
//! 3. per counting station without a P pick, the silence term
//!    `ℓm = ln(1 − Pdet)`, `Pdet = (1 − pfail)·Φ((log10 Pd_pred − log10(k·noise))/σd)`;
//!
//! and, once, the Occam factor `ℓo = ln((2π)²·σx·σy·σz·σt / V)` (Laplace
//! approximation of the marginal likelihood over the hypocentre, so the LLR
//! approximates a log Bayes factor; V from the [`Prior`]). `M` is the median
//! Mpd of the event's P picks that have Pd; without one the amplitude and
//! silence terms are skipped. Stations without a sensitivity have no noise
//! and no Pd, so they only give time terms; so do stations beyond the Mpd
//! relation's range (150 km), and stations beyond the travel-time model's
//! (900 km) give nothing. A station counts where one of its runs of data
//! covers the predicted P, whatever gaps it has elsewhere.
//!
//! Co-located stations (within 1 km and 100 m: the same vault under two
//! network codes, [`Sites`]) are one site: per phase the site's best pick
//! (by probability, then SNR) gives its time and amplitude terms, the site
//! is silent once (its most sensitive station's `Pdet`), `M` takes one
//! station magnitude per site, the Occam information one row per site and
//! phase, and the structural floor counts sites.
//!
//! Everything here is a pure function over `qn-core` types: [`Evidence`] is
//! built once per association run ([`measure_noise`], [`measure_pd`],
//! [`rates`]), [`score`] scores a candidate and [`choose_pick`] picks a
//! station's arrival for it. Travel times come through [`TravelTimes`] so
//! the caller passes the model the locator used ([`ModelTravelTimes`]).

use std::collections::{BTreeMap, BTreeSet};

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{Epoch, Hypocenter, Origin, Phase, Pick, StationId, Trace, geo};
use qn_dsp::{Band, GroundMotion, Sos, butter, sosfilt};
use qn_magnitude::{
    ChannelResponse, Component, Instrument3C, MPD_A, MPD_B, MPD_C, PdConfig, PdSite, cut, median,
    mpd_of, pd_one,
};
use serde::{Deserialize, Serialize};

use crate::assoc::{AssocConfig, pick_probability};
use crate::locate::RescanConfig;
use crate::stations::{SITE_ELEV_M, SITE_RADIUS_KM, Sites, StationIndex, receiver_of};

/// The likelihood's constants (`docs/ASSOCIATION.md`, "Model"). Standard
/// deviations of amplitudes are in log10 units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LikelihoodConfig {
    /// Outlier fraction ε of the time-residual density. Default 0.05.
    pub epsilon: f64,
    /// P residual σ at zero travel time, s: `σP = sigma_p + sigma_p_per_s·TP`. Default 0.3.
    pub sigma_p: f64,
    /// Growth of σP per second of P travel time. Default 0.015.
    pub sigma_p_per_s: f64,
    /// S residual σ at zero travel time, s: `σS = sigma_s + sigma_s_per_s·TS`. Default 0.5.
    pub sigma_s: f64,
    /// Growth of σS per second of S travel time. Default 0.025.
    pub sigma_s_per_s: f64,
    /// P tolerance at zero travel time, s: `tolP = tol_p + tol_frac·TP` (the
    /// rescan's, [`RescanConfig::tol_p`]). Default 1.5.
    pub tol_p: f64,
    /// S tolerance at zero travel time, s ([`RescanConfig::tol_s`]). Default 2.5.
    pub tol_s: f64,
    /// Growth of the tolerances per second of travel time ([`RescanConfig::frac`]). Default 0.03.
    pub tol_frac: f64,
    /// σa of an earthquake's log10 Pd about the prediction. Default 0.35.
    pub sigma_amp: f64,
    /// σn of a background trigger's log10 Pd. Default 0.3.
    pub sigma_noise: f64,
    /// A background trigger's log10 Pd is centred on log10 noise + this. Default 0.3.
    pub noise_offset: f64,
    /// k: the Pd over noise at which the picker reliably triggers. Default 3.
    pub detect_snr: f64,
    /// σd of the detection probability, log10 units. Default 0.35.
    pub sigma_detect: f64,
    /// pfail: a station misses a clear P this often (a broken channel that
    /// still sends data). Default 0.02.
    pub p_fail: f64,
    /// Occam factor: floor of σx and σy, km. Default 0.5.
    pub min_sigma_h_km: f64,
    /// Occam factor: floor of σz, km. Default 1.
    pub min_sigma_z_km: f64,
    /// Occam factor: floor of σt, s. Default 0.05.
    pub min_sigma_t_s: f64,
    /// Lowest background pick rate, per second. Default 1/1800.
    pub rate_floor: f64,
    /// τ: a candidate is an earthquake at an LLR (log Bayes factor) at or
    /// above this. Default 7 (odds of about 1100 : 1). Under noise alone a
    /// Bayes factor has mean 1, so it reaches `e^τ` with probability at most
    /// `e^−τ` per window: τ = 7 bounds the monitor's 300 s windows at about
    /// one false event in four days (τ = 5: two a day). Calibrated over
    /// 3–10 in `docs/ASSOCIATION.md`.
    pub threshold: f64,
    /// A station counts if its data start this long before the predicted P, s. Default 5.
    pub before_p_s: f64,
    /// ... and end this long after it, s. Default 3.
    pub after_p_s: f64,
    /// Structural floor: stations with an associated pick. Default 3.
    pub min_stations: usize,
    /// Structural floor: station phases. Default 4.
    pub min_phases: usize,
    /// Structural floor: P phases. Default 2.
    pub min_p: usize,
    /// Noise windows, s. Default 3 (the Pd window).
    pub noise_window_s: f64,
    /// Noise windows from this long before a pick are excluded, s. Default 1.
    pub noise_exclude_before_s: f64,
    /// ... to this long after it, s. Default 10.
    pub noise_exclude_after_s: f64,
    /// The first seconds of each run of data are skipped for the noise while
    /// the high-passes settle (Pd's own `pre`), s. Default 4.
    pub noise_settle_s: f64,
    /// The amplitude and silence terms, and `M`, use stations up to this
    /// hypocentral distance only, km: the range of the Mpd relation (Pd's
    /// own `max_r`). A farther station gives its time terms only. Default
    /// 150.
    pub amp_max_r_km: f64,
    /// Stations farther than this hypocentral distance are outside the
    /// travel-time model's range (the association grid's 1-D table,
    /// [`crate::assoc::TABLE_MAX_KM`]): they do not count and take no pick.
    /// Default 900.
    pub max_r_km: f64,
    /// The Occam factor's origin-time range: the association window, but at
    /// most this long, s. The false-event bound of τ is per range (e^−τ per
    /// 300 s), so a workbench window of hours, or a long monitor window,
    /// keeps the monitor's calibrated rate instead of becoming stricter by
    /// `ln(window / 300 s)`. Default 300.
    pub occam_span_s: f64,
    /// Stations closer than this horizontally, km, are one site
    /// ([`Sites`]): the same vault listed under two network codes, whose
    /// picks are the same arrivals. Each site contributes once (per phase
    /// its best pick, one silence term, one amplitude term) and counts once
    /// in the structural floor. 0: every station is its own site. Default
    /// 1 ([`SITE_RADIUS_KM`]).
    pub site_radius_km: f64,
    /// ... and whose elevations differ by at most this, m. Default 100
    /// ([`SITE_ELEV_M`]).
    pub site_elev_m: f64,
}

impl Default for LikelihoodConfig {
    fn default() -> Self {
        let rescan = RescanConfig::default();
        Self {
            epsilon: 0.05,
            sigma_p: 0.3,
            sigma_p_per_s: 0.015,
            sigma_s: 0.5,
            sigma_s_per_s: 0.025,
            tol_p: rescan.tol_p,
            tol_s: rescan.tol_s,
            tol_frac: rescan.frac,
            sigma_amp: 0.35,
            sigma_noise: 0.3,
            noise_offset: 0.3,
            detect_snr: 3.0,
            sigma_detect: 0.35,
            p_fail: 0.02,
            min_sigma_h_km: 0.5,
            min_sigma_z_km: 1.0,
            min_sigma_t_s: 0.05,
            rate_floor: 1.0 / 1800.0,
            threshold: 7.0,
            before_p_s: 5.0,
            after_p_s: 3.0,
            min_stations: 3,
            min_phases: 4,
            min_p: 2,
            noise_window_s: 3.0,
            noise_exclude_before_s: 1.0,
            noise_exclude_after_s: 10.0,
            noise_settle_s: PdConfig::default().pre,
            amp_max_r_km: PdConfig::default().max_r,
            max_r_km: crate::assoc::TABLE_MAX_KM,
            occam_span_s: 300.0,
            site_radius_km: SITE_RADIUS_KM,
            site_elev_m: SITE_ELEV_M,
        }
    }
}

impl LikelihoodConfig {
    /// The sites of `stations` under [`Self::site_radius_km`] and
    /// [`Self::site_elev_m`].
    pub fn sites<'a>(&self, stations: impl IntoIterator<Item = &'a qn_core::Station>) -> Sites {
        Sites::new(stations, self.site_radius_km, self.site_elev_m)
    }

    /// The tolerances of `rescan` (the window [`choose_pick`] searches).
    pub fn with_rescan(mut self, rescan: &RescanConfig) -> Self {
        self.tol_p = rescan.tol_p;
        self.tol_s = rescan.tol_s;
        self.tol_frac = rescan.frac;
        self
    }

    /// σφ at travel time `tt`, s.
    pub fn sigma(&self, phase: Phase, tt: f64) -> f64 {
        match phase {
            Phase::P => self.sigma_p + self.sigma_p_per_s * tt.max(0.0),
            Phase::S => self.sigma_s + self.sigma_s_per_s * tt.max(0.0),
        }
    }

    /// tolφ at travel time `tt`, s (the rescan tolerance).
    pub fn tolerance(&self, phase: Phase, tt: f64) -> f64 {
        let base = match phase {
            Phase::P => self.tol_p,
            Phase::S => self.tol_s,
        };
        base + self.tol_frac * tt.max(0.0)
    }
}

// ---------------------------------------------------------------- evidence

/// What the likelihood knows about one station.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StationData {
    /// First sample of the vertical channel's data.
    pub data_start: Epoch,
    /// Its last sample.
    pub data_end: Epoch,
    /// The holes between its runs of data, (last sample before, first
    /// sample after), ascending. The station covers a moment when a run
    /// does: every hole is a time it could not have picked.
    #[serde(default)]
    pub gaps: Vec<(Epoch, Epoch)>,
    /// Noise level of Pd, metres ([`measure_noise`]); `None` without a sensitivity.
    pub noise: Option<f64>,
}

impl StationData {
    /// Whether one run of data holds all of `[t0, t1]`.
    pub fn covers(&self, t0: Epoch, t1: Epoch) -> bool {
        self.data_start <= t0
            && self.data_end >= t1
            && !self.gaps.iter().any(|&(a, b)| a < t1 && b > t0)
    }
}

/// Background pick rates: `(count + 1) / span` per station and phase, at
/// least the floor ([`rates`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickRates {
    /// The run's time span, s.
    pub span_s: f64,
    /// The lowest rate, per second.
    pub floor: f64,
    /// Picks per station and phase.
    pub counts: BTreeMap<(StationId, Phase), usize>,
}

impl PickRates {
    /// The background rate of `phase` picks at `station`, per second. A
    /// span that is not positive gives the floor.
    pub fn rate(&self, station: &StationId, phase: Phase) -> f64 {
        let n = self
            .counts
            .get(&(station.clone(), phase))
            .copied()
            .unwrap_or(0);
        let r = if self.span_s > 0.0 && self.span_s.is_finite() {
            (n as f64 + 1.0) / self.span_s
        } else {
            0.0
        };
        r.max(self.floor)
    }
}

/// The background pick rates of `picks` over a run of `span_s` seconds
/// (monitor: the pool's `pool_keep_s`; workbench: the auto-pick window).
pub fn rates(picks: &[Pick], span_s: f64, cfg: &LikelihoodConfig) -> PickRates {
    let mut counts = BTreeMap::new();
    for p in picks {
        *counts.entry((p.nslc.station_id(), p.phase)).or_insert(0) += 1;
    }
    PickRates {
        span_s,
        floor: cfg.rate_floor,
        counts,
    }
}

/// Everything the likelihood reads, built once per association run. Per
/// station by `NET.STA` ([`StationId`]); per pick parallel to the run's
/// picks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evidence {
    /// Data coverage and noise. A station missing here has no data.
    pub stations: BTreeMap<StationId, StationData>,
    /// Background pick rates.
    pub rates: PickRates,
    /// Pd of each P pick, metres ([`measure_pd`]); `None` for S picks and
    /// where it could not be measured.
    pub pd: Vec<Option<f64>>,
    /// Each pick's probability `q` ([`pick_probability`]).
    pub q: Vec<f64>,
    /// Co-located stations, each site counted once ([`Sites`]; empty:
    /// every station is its own site).
    pub sites: Sites,
}

impl Evidence {
    /// The rates and probabilities of `picks` over a run of `span_s`
    /// seconds; no station data, no Pd and no shared sites yet.
    pub fn from_picks(picks: &[Pick], span_s: f64, cfg: &LikelihoodConfig) -> Self {
        Self {
            stations: BTreeMap::new(),
            rates: rates(picks, span_s, cfg),
            pd: vec![None; picks.len()],
            q: picks.iter().map(pick_probability).collect(),
            sites: Sites::default(),
        }
    }

    /// Records a station's data coverage (one run) and noise.
    pub fn set_station(
        &mut self,
        station: StationId,
        data_start: Epoch,
        data_end: Epoch,
        noise: Option<f64>,
    ) {
        self.stations.insert(
            station,
            StationData {
                data_start,
                data_end,
                gaps: Vec::new(),
                noise,
            },
        );
    }

    fn q_of(&self, i: usize, pick: &Pick) -> f64 {
        self.q
            .get(i)
            .copied()
            .unwrap_or_else(|| pick_probability(pick))
    }

    fn pd_of(&self, i: usize) -> Option<f64> {
        self.pd
            .get(i)
            .copied()
            .flatten()
            .filter(|v| v.is_finite() && *v > 0.0)
    }

    fn noise_of(&self, station: &StationId) -> Option<f64> {
        self.stations
            .get(station)
            .and_then(|d| d.noise)
            .filter(|v| v.is_finite() && *v > 0.0)
    }

    /// Whether pick `a` speaks for its site before pick `b`: a higher
    /// probability `q`, else a higher SNR (a pick without one has the
    /// lowest). Equal picks: neither.
    fn better(&self, a: (usize, &Pick), b: (usize, &Pick)) -> bool {
        better_pick(self.q_of(a.0, a.1), a.1, self.q_of(b.0, b.1), b.1)
    }
}

/// [`Evidence::better`] for probabilities `qa`, `qb` of picks `a`, `b`.
fn better_pick(qa: f64, a: &Pick, qb: f64, b: &Pick) -> bool {
    let snr = |p: &Pick| {
        p.snr
            .map(f64::from)
            .filter(|v| v.is_finite())
            .unwrap_or(f64::NEG_INFINITY)
    };
    match qa.total_cmp(&qb) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => snr(a) > snr(b),
    }
}

/// gdms-eq's `integrate` as `pd.rs` has it: running sum `v / fs`, then the
/// causal high-pass.
fn integrate(y: &mut [f64], fs: f64, hp: &[Sos]) {
    let mut sum = 0.0;
    for v in y.iter_mut() {
        sum += *v / fs;
        *v = sum;
    }
    sosfilt(hp, y);
}

/// The noise level of Pd at a station, metres: the median over 3 s windows of
/// `z` (raw counts, `NaN` for gaps) of the peak |displacement|, with Pd's
/// processing (scalar sensitivity, mean removed, the 0.5 Hz causal 2-pole
/// high-pass after each integration). Windows within `[pick − 1 s, pick +
/// 10 s]` of any of `picks_on_station` are left out, and so are the first
/// [`LikelihoodConfig::noise_settle_s`] of each run of data. `None` when the
/// response is not velocity or acceleration, no window remains, or the
/// channel is dead: its counts do not change within most windows (a railed
/// or zero-filled channel would otherwise measure a noise of ~0 and make
/// its silence look like a near-certain miss at any distance).
pub fn measure_noise(
    z: &Trace,
    response: &ChannelResponse,
    picks_on_station: &[Pick],
    cfg: &LikelihoodConfig,
) -> Option<f64> {
    let times: Vec<Epoch> = picks_on_station.iter().map(|p| p.time).collect();
    noise_level(z, response, &times, cfg)
}

/// [`measure_noise`] around the picks at `pick_times`.
fn noise_level(
    z: &Trace,
    response: &ChannelResponse,
    pick_times: &[Epoch],
    cfg: &LikelihoodConfig,
) -> Option<f64> {
    let motion = response.motion().ok()?;
    let sens = response.sensitivity;
    let fs = z.rate;
    if !(sens.is_finite() && sens != 0.0 && fs.is_finite() && fs > 0.0) {
        return None;
    }
    let hp = butter(2, Band::Highpass(PdConfig::default().high_pass), fs).ok()?;
    let n_win = (cfg.noise_window_s * fs).round() as usize;
    let n_settle = (cfg.noise_settle_s.max(0.0) * fs).round() as usize;
    if n_win == 0 {
        return None;
    }
    let excluded = |t0: Epoch, t1: Epoch| {
        pick_times
            .iter()
            .any(|&t| t0 < t + cfg.noise_exclude_after_s && t1 > t - cfg.noise_exclude_before_s)
    };
    let mut peaks = Vec::new();
    // Per window, the spread of the raw counts (max − min).
    let mut spreads = Vec::new();
    let mut i = 0;
    let data = &z.data;
    while i < data.len() {
        if !data[i].is_finite() {
            i += 1;
            continue;
        }
        let a = i;
        while i < data.len() && data[i].is_finite() {
            i += 1;
        }
        let b = i;
        if b - a < n_settle + n_win {
            continue;
        }
        let mut x: Vec<f64> = data[a..b].iter().map(|&v| v as f64 / sens).collect();
        let mean = x.iter().sum::<f64>() / x.len() as f64;
        x.iter_mut().for_each(|v| *v -= mean);
        match motion {
            GroundMotion::Velocity => sosfilt(&hp, &mut x),
            _ => integrate(&mut x, fs, &hp),
        }
        integrate(&mut x, fs, &hp);
        let mut w = n_settle;
        while w + n_win <= x.len() {
            let t0 = z.start + (a + w) as f64 / fs;
            if !excluded(t0, t0 + cfg.noise_window_s) {
                peaks.push(x[w..w + n_win].iter().fold(0.0f64, |m, v| m.max(v.abs())));
                let raw = &data[a + w..a + w + n_win];
                let (lo, hi) = raw
                    .iter()
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), &v| {
                        (l.min(v), h.max(v))
                    });
                spreads.push(f64::from(hi - lo));
            }
            w += n_win;
        }
    }
    if median(&spreads) < 1.0 {
        return None;
    }
    let m = median(&peaks);
    (m.is_finite() && m > 0.0).then_some(m)
}

/// Pd of a P pick at `p_time` on the vertical `z` (raw counts), metres:
/// [`pd_one`] with Pd's defaults (3 s window from 4 s of pre-P record),
/// never past `s_time` (the station's S pick) nor past the end of the
/// contiguous data. `None` when `response` is not usable or less than 1 s of
/// data follows the pick.
pub fn measure_pd(
    z: &Trace,
    response: &ChannelResponse,
    p_time: Epoch,
    s_time: Option<Epoch>,
) -> Option<f64> {
    let cfg = PdConfig::default();
    if !(z.rate.is_finite() && z.rate > 0.0 && p_time.is_finite()) {
        return None;
    }
    let seg = cut(z, p_time - cfg.pre - 1.0, p_time + cfg.window + 1.0);
    // End of the contiguous data after the pick.
    let i_p = ((p_time - seg.start) * seg.rate).ceil().max(0.0) as usize;
    let data_end = seg
        .data
        .iter()
        .enumerate()
        .skip(i_p)
        .find(|(_, v)| !v.is_finite())
        .map_or(seg.end_exclusive(), |(i, _)| seg.time_at(i));
    let nslc = &seg.nslc;
    let site = PdSite {
        station: nslc.station_id(),
        instruments: vec![],
        r_km: f64::NAN,
        tp: p_time,
        ts: s_time,
        until: Some(data_end),
        picked: true,
    };
    let instr = Instrument3C {
        id: format!("{}.{}.{}", nslc.sta, nslc.loc, nslc.band_instrument()),
        borehole: false,
        z: Some(Component {
            trace: seg,
            response: Some(response.clone()),
        }),
        n: None,
        e: None,
    };
    pd_one(&site, &instr, &cfg)
        .ok()
        .map(|r| r.pd_cm / 100.0)
        .filter(|v| v.is_finite() && *v > 0.0)
}

// ---------------------------------------------------------- evidence source

/// The finite runs of `t` as (first, last) sample times.
fn runs_of(t: &Trace) -> Vec<(Epoch, Epoch)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.data.len() {
        if !t.data[i].is_finite() {
            i += 1;
            continue;
        }
        let a = i;
        while i < t.data.len() && t.data[i].is_finite() {
            i += 1;
        }
        out.push((t.time_at(a), t.time_at(i - 1)));
    }
    out
}

/// One station's vertical record (raw counts, `NaN` gaps) and response,
/// kept for the Pd of later pick lists.
#[derive(Clone, Debug)]
struct Record {
    z: Trace,
    response: ChannelResponse,
}

/// What the evidence needs per station and per run, measured once from the
/// run's waveforms: each station's coverage and noise, the background pick
/// rates, and the vertical records the Pd of any pick list is measured on
/// ([`EvidenceSource::evidence`]). Also carries the association window the
/// Occam factor's time range is (`window_s`).
#[derive(Clone, Debug, Default)]
pub struct EvidenceSource {
    /// Coverage and noise per station.
    pub stations: BTreeMap<StationId, StationData>,
    /// Background pick rates.
    pub rates: PickRates,
    /// The association window, s: the Occam factor's origin-time range
    /// ([`Prior::span_s`]).
    pub window_s: f64,
    /// Co-located stations ([`LikelihoodConfig::sites`]).
    pub sites: Sites,
    records: BTreeMap<StationId, Record>,
    /// S pick times per station, ascending (Pd stops at the station's S).
    s_times: BTreeMap<StationId, Vec<Epoch>>,
}

impl EvidenceSource {
    /// From the run's waveforms: per station of `stations` with data in
    /// `traces`, its first surface instrument's vertical (the grouping of
    /// [`qn_magnitude::group_instruments`], responses at `at`), whose runs
    /// of data are the station's coverage (first and last sample, and the
    /// holes between runs: a gap elsewhere in the window does not take the
    /// station out where it had data) and whose noise [`measure_noise`]
    /// measures (around `rate_picks`; none without a sensitivity). Rates are
    /// of `rate_picks` over `rate_span_s` ([`rates`]). A station with picks
    /// but no data in `traces` gets an unbounded interval and no noise: its
    /// picks count, its silence cannot. The sites are those of `stations`.
    pub fn from_traces(
        traces: &[Trace],
        stations: &StationIndex,
        at: Epoch,
        rate_picks: &[Pick],
        rate_span_s: f64,
        window_s: f64,
        cfg: &LikelihoodConfig,
    ) -> Self {
        let mut src =
            Self::from_picks(rate_picks, rate_span_s, window_s, cfg).with_sites(stations, cfg);
        let mut by_station: BTreeMap<StationId, Vec<Epoch>> = BTreeMap::new();
        for p in rate_picks {
            by_station
                .entry(p.nslc.station_id())
                .or_default()
                .push(p.time);
        }
        let groups = qn_magnitude::group_instruments(stations.stations(), traces, at, &[]);
        for (sid, insts) in groups {
            let Some(z) = insts.into_iter().find_map(|i| i.z) else {
                continue;
            };
            let runs = runs_of(&z.trace);
            let (Some(first), Some(last)) = (runs.first(), runs.last()) else {
                continue;
            };
            let (data_start, data_end) = (first.0, last.1);
            let gaps: Vec<(Epoch, Epoch)> = runs.windows(2).map(|w| (w[0].1, w[1].0)).collect();
            let on_station = by_station.get(&sid).map(Vec::as_slice).unwrap_or(&[]);
            let noise = z
                .response
                .as_ref()
                .and_then(|r| noise_level(&z.trace, r, on_station, cfg));
            src.stations.insert(
                sid.clone(),
                StationData {
                    data_start,
                    data_end,
                    gaps,
                    noise,
                },
            );
            if let Some(response) = z.response {
                src.records.insert(
                    sid,
                    Record {
                        z: z.trace,
                        response,
                    },
                );
            }
        }
        src
    }

    /// Without waveforms: every station with one of `rate_picks` counts
    /// whenever (an unbounded interval) and has no noise, so only the time
    /// terms and the Occam factor decide. Rates of `rate_picks` over
    /// `rate_span_s`. No station positions, so every station is its own
    /// site until [`Self::with_sites`].
    pub fn from_picks(
        rate_picks: &[Pick],
        rate_span_s: f64,
        window_s: f64,
        cfg: &LikelihoodConfig,
    ) -> Self {
        let mut stations = BTreeMap::new();
        let mut s_times: BTreeMap<StationId, Vec<Epoch>> = BTreeMap::new();
        for p in rate_picks {
            let sid = p.nslc.station_id();
            if p.phase == Phase::S && p.time.is_finite() {
                s_times.entry(sid.clone()).or_default().push(p.time);
            }
            stations.entry(sid).or_insert(StationData {
                data_start: f64::NEG_INFINITY,
                data_end: f64::INFINITY,
                gaps: Vec::new(),
                noise: None,
            });
        }
        s_times.values_mut().for_each(|v| v.sort_by(f64::total_cmp));
        Self {
            stations,
            rates: rates(rate_picks, rate_span_s, cfg),
            window_s,
            sites: Sites::default(),
            records: BTreeMap::new(),
            s_times,
        }
    }

    /// The sites of `stations` ([`LikelihoodConfig::sites`]) in place of
    /// the current ones.
    pub fn with_sites(mut self, stations: &StationIndex, cfg: &LikelihoodConfig) -> Self {
        self.sites = cfg.sites(stations.stations());
        self
    }

    /// Whether `station` has a response (its Pd and noise can be measured).
    pub fn has_response(&self, station: &StationId) -> bool {
        self.records.contains_key(station)
    }

    /// The evidence of `picks`: the stations and rates, each pick's
    /// probability, and the Pd of each P pick on a station with a record and
    /// a response ([`measure_pd`], stopped at the station's first S pick
    /// after it among `picks` and the rate picks).
    pub fn evidence(&self, picks: &[Pick]) -> Evidence {
        // The finite S times of `picks` per station, ascending: the first
        // after a P is the smallest later one.
        let mut listed_s: BTreeMap<(&str, &str), Vec<Epoch>> = BTreeMap::new();
        for q in picks {
            if q.phase == Phase::S && q.time.is_finite() {
                listed_s
                    .entry((&q.nslc.net, &q.nslc.sta))
                    .or_default()
                    .push(q.time);
            }
        }
        listed_s
            .values_mut()
            .for_each(|v| v.sort_by(f64::total_cmp));
        let first_after = |v: &[Epoch], t: Epoch| v.get(v.partition_point(|&s| s <= t)).copied();
        let mut pd = vec![None; picks.len()];
        for (i, p) in picks.iter().enumerate() {
            if p.phase != Phase::P || !p.time.is_finite() {
                continue;
            }
            let sid = p.nslc.station_id();
            let Some(rec) = self.records.get(&sid) else {
                continue;
            };
            let known = self.s_times.get(&sid).and_then(|v| first_after(v, p.time));
            let listed = listed_s
                .get(&(p.nslc.net.as_str(), p.nslc.sta.as_str()))
                .and_then(|v| first_after(v, p.time));
            let s_time = known.into_iter().chain(listed).reduce(f64::min);
            pd[i] = measure_pd(&rec.z, &rec.response, p.time, s_time);
        }
        Evidence {
            stations: self.stations.clone(),
            rates: self.rates.clone(),
            pd,
            q: picks.iter().map(pick_probability).collect(),
            sites: self.sites.clone(),
        }
    }
}

// ------------------------------------------------------------------- terms

const LN_SQRT_2PI: f64 = 0.918_938_533_204_672_8;

/// `ln N(x; mu, sigma)`.
fn ln_normal(x: f64, mu: f64, sigma: f64) -> f64 {
    ln_normal_with(x, mu, sigma, sigma.ln())
}

/// [`ln_normal`] given `ln_sigma` = `sigma.ln()`.
fn ln_normal_with(x: f64, mu: f64, sigma: f64, ln_sigma: f64) -> f64 {
    let z = (x - mu) / sigma;
    -0.5 * z * z - ln_sigma - LN_SQRT_2PI
}

/// The complementary error function (Numerical Recipes `erfcc`, fractional
/// error below 1.2e-7).
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let poly = -z * z - 1.265_512_23
        + t * (1.000_023_68
            + t * (0.374_091_96
                + t * (0.096_784_18
                    + t * (-0.186_288_06
                        + t * (0.278_868_07
                            + t * (-1.135_203_98
                                + t * (1.488_515_87 + t * (-0.822_152_23 + t * 0.170_872_77))))))));
    let r = t * poly.exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

/// The standard normal CDF Φ.
pub fn normal_cdf(z: f64) -> f64 {
    0.5 * erfc(-z / std::f64::consts::SQRT_2)
}

/// `f(r)`, the density of an earthquake pick's residual `r` (s) for `phase`
/// at travel time `tt`: `(1 − ε)·N(r; 0, σφ) + ε/(2·tolφ)`, the uniform
/// outlier part over the tolerance window only.
pub fn time_density(residual: f64, phase: Phase, tt: f64, cfg: &LikelihoodConfig) -> f64 {
    let sigma = cfg.sigma(phase, tt);
    let tol = cfg.tolerance(phase, tt);
    let gauss = ln_normal(residual, 0.0, sigma).exp();
    let uniform = if residual.abs() <= tol {
        cfg.epsilon / (2.0 * tol)
    } else {
        0.0
    };
    (1.0 - cfg.epsilon) * gauss + uniform
}

/// Term 1, `ℓt = ln(q·f(r)/rate + 1 − q)`: a pick of probability `q` with
/// residual `r` (s) for `phase` at travel time `tt`, on a station-phase whose
/// background picks come at `rate` per second.
pub fn time_term(
    residual: f64,
    phase: Phase,
    tt: f64,
    q: f64,
    rate: f64,
    cfg: &LikelihoodConfig,
) -> f64 {
    let q = if q.is_finite() {
        q.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let rate = rate.max(cfg.rate_floor).max(f64::MIN_POSITIVE);
    (q * time_density(residual, phase, tt, cfg) / rate + (1.0 - q)).ln()
}

/// A station's Mpd from Pd in metres at hypocentral distance `r_km`
/// (`1.088·log10 Pd + 1.673·log10 R + 5.003`, Pd in cm as fitted).
pub fn station_magnitude(pd_m: f64, r_km: f64) -> f64 {
    mpd_of(pd_m * 100.0, r_km)
}

/// The Pd an `M` predicts at hypocentral distance `r_km`, metres (the Mpd
/// relation inverted).
pub fn predicted_pd(m: f64, r_km: f64) -> f64 {
    10f64.powf((m - MPD_B * r_km.log10() - MPD_C) / MPD_A) / 100.0
}

/// Term 2, `ℓa = ln N(log10 pd; log10 pd_pred, σa) − ln N(log10 pd; log10
/// noise + 0.3, σn)`. All in metres.
pub fn amplitude_term(pd: f64, pd_pred: f64, noise: f64, cfg: &LikelihoodConfig) -> f64 {
    amplitude_term_with(
        pd,
        pd_pred,
        noise,
        cfg,
        cfg.sigma_amp.ln(),
        cfg.sigma_noise.ln(),
    )
}

/// [`amplitude_term`] given `ln σa` and `ln σn`.
fn amplitude_term_with(
    pd: f64,
    pd_pred: f64,
    noise: f64,
    cfg: &LikelihoodConfig,
    ln_sigma_amp: f64,
    ln_sigma_noise: f64,
) -> f64 {
    let x = pd.log10();
    ln_normal_with(x, pd_pred.log10(), cfg.sigma_amp, ln_sigma_amp)
        - ln_normal_with(
            x,
            noise.log10() + cfg.noise_offset,
            cfg.sigma_noise,
            ln_sigma_noise,
        )
}

/// `Pdet = (1 − pfail)·Φ((log10 pd_pred − log10(k·noise))/σd)`: how likely a
/// station at `noise` (m) picks a P of `pd_pred` (m).
pub fn detection_probability(pd_pred: f64, noise: f64, cfg: &LikelihoodConfig) -> f64 {
    let z = (pd_pred.log10() - (cfg.detect_snr * noise).log10()) / cfg.sigma_detect;
    (1.0 - cfg.p_fail) * normal_cdf(z)
}

/// Term 3, `ℓm = ln(1 − Pdet)`: a counting station that did not pick the P.
pub fn silent_term(pdet: f64) -> f64 {
    (1.0 - pdet).ln()
}

/// The prior ranges of the hypocentre: the volume `V` the Occam factor
/// divides by.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prior {
    /// Area of the search grid, km².
    pub area_km2: f64,
    /// Depth range, km.
    pub depth_range_km: f64,
    /// Origin-time range: the association window (the monitor's `window_s`,
    /// the workbench's auto-pick window), s.
    pub span_s: f64,
}

impl Prior {
    /// The associator's grid (its box on the sphere, depths from the surface
    /// to the deepest node) over a window of `span_s` seconds.
    pub fn from_assoc(cfg: &AssocConfig, span_s: f64) -> Self {
        let c = cfg.effective();
        let mid = 0.5 * (c.lat_min + c.lat_max);
        let ns = (c.lat_max - c.lat_min).abs() * geo::KM_PER_DEG;
        let ew = (c.lon_max - c.lon_min).abs() * geo::KM_PER_DEG * mid.to_radians().cos();
        let deepest = c.depths.iter().copied().fold(0.0f64, f64::max);
        Self {
            area_km2: ns * ew,
            depth_range_km: deepest,
            span_s,
        }
    }

    /// `V` = area × depth range × time span, km²·km·s.
    pub fn volume(&self) -> f64 {
        self.area_km2 * self.depth_range_km * self.span_s
    }
}

/// Term 4, the Occam factor `ℓo = ln((2π)²·σx·σy·σz·σt / V)`, with `σx = σy
/// = ERH/√2`, `σz = ERZ`, `σt` the origin time's standard error. Each σ is
/// floored ([`LikelihoodConfig::min_sigma_h_km`] …) and capped at its prior
/// range over √(2π) (ranges: √area for x and y, the depth range, the span);
/// a non-finite σ (the data did not constrain it) takes the cap. Per
/// dimension the factor is `√(2π)·σ / range ≤ 1`, so `ℓo ≤ 0`, and an
/// unconstrained parameter contributes exactly 0. A prior that is not
/// positive gives a non-finite value, which is never accepted.
pub fn occam_term(
    erh_km: f64,
    erz_km: f64,
    sigma_t_s: f64,
    prior: &Prior,
    cfg: &LikelihoodConfig,
) -> f64 {
    let sqrt_2pi = (2.0 * std::f64::consts::PI).sqrt();
    let bound = |sigma: f64, floor: f64, range: f64| {
        let cap = range / sqrt_2pi;
        if sigma.is_finite() {
            sigma.max(floor).min(cap)
        } else {
            cap
        }
    };
    let side = prior.area_km2.sqrt();
    let sh = bound(erh_km / std::f64::consts::SQRT_2, cfg.min_sigma_h_km, side);
    let sz = bound(erz_km, cfg.min_sigma_z_km, prior.depth_range_km);
    let st = bound(sigma_t_s, cfg.min_sigma_t_s, prior.span_s);
    let two_pi = 2.0 * std::f64::consts::PI;
    (two_pi * two_pi * sh * sh * sz * st / prior.volume()).ln()
}

/// A symmetric 4×4 matrix over (east km, north km, depth km, origin time
/// s): an information matrix or a covariance.
pub type Mat4 = [[f64; 4]; 4];

/// The Occam factor of a hypocentre whose time terms have the Fisher
/// information `info` ([`laplace_information`]): the Laplace approximation
/// of the marginal likelihood with the prior of [`occam_term`] taken as a
/// Gaussian of the same widths (σ = range / √(2π) per dimension, the
/// width of a uniform range in this formula). The posterior covariance is
/// `Σ = (info + diag(1/σprior²))⁻¹`, widened by the floors as independent
/// model-error variances (`+ diag(floor²)`), and the factor is
/// `½·ln det(Σ ⊘ σprior σpriorᵀ)` = `ln((2π)²·√det Σ / V)`, at most 0.
///
/// Unlike [`occam_term`]'s three marginal σ this keeps the correlations: an
/// offshore or deep solution fitted by trading distance against origin
/// time is the thin sheet of hypocentres it is, not the box of its
/// marginals; and a direction the picks do not constrain falls back to its
/// prior width and contributes 0. A prior that is not positive or an
/// information that is not finite gives a non-finite value (never
/// accepted).
pub fn occam_term_info(info: &Mat4, prior: &Prior, cfg: &LikelihoodConfig) -> f64 {
    let sqrt_2pi = (2.0 * std::f64::consts::PI).sqrt();
    let side = prior.area_km2.sqrt();
    let width = [side, side, prior.depth_range_km, prior.span_s].map(|r| r / sqrt_2pi);
    let floors = [
        cfg.min_sigma_h_km,
        cfg.min_sigma_h_km,
        cfg.min_sigma_z_km,
        cfg.min_sigma_t_s,
    ];
    if !width.iter().all(|w| w.is_finite() && *w > 0.0)
        || !info.iter().flatten().all(|v| v.is_finite())
    {
        return f64::NAN;
    }
    let mut a = *info;
    for i in 0..4 {
        a[i][i] += width[i].powi(-2);
    }
    let Some(mut cov) = invert4(a) else {
        return f64::NAN;
    };
    for i in 0..4 {
        cov[i][i] += floors[i] * floors[i];
    }
    // ln det of the covariance over the prior widths, by Cholesky.
    let mut l = [[0.0f64; 4]; 4];
    let mut ln_det = 0.0;
    for r in 0..4 {
        for c in 0..=r {
            let mut sum = cov[r][c] / (width[r] * width[c]);
            for (a, b) in l[r][..c].iter().zip(&l[c][..c]) {
                sum -= a * b;
            }
            if r == c {
                if sum.is_nan() || sum <= 0.0 {
                    return f64::NAN;
                }
                l[r][r] = sum.sqrt();
                ln_det += 2.0 * l[r][r].ln();
            } else {
                l[r][c] = sum / l[c][c];
            }
        }
    }
    (0.5 * ln_det).min(0.0)
}

/// The Fisher information of a hypocentre's time terms, `Jᵀ Σ⁻¹ J`: `J`
/// the derivatives of the predicted times of `picks` (one row per station
/// and phase, indices into `all`) with respect to (east, north, depth,
/// origin time), `Σ = diag(σφ²)` at each travel time — the curvature the
/// Laplace approximation of the time terms needs ([`occam_term_info`]). The
/// locator's ERH/ERZ instead scale by the residual scatter (with a 0.1 s
/// floor) and are undetermined with four phases. Rows without a travel
/// time, with non-finite derivatives or beyond the model's range
/// ([`LikelihoodConfig::max_r_km`]) are left out; with none the matrix is
/// zero. Co-located stations ([`LikelihoodConfig::sites`] of the picks'
/// stations) give one row per site and phase, their best pick's (the
/// higher probability, then SNR): a vault under two network codes measures
/// one arrival.
pub fn laplace_information(
    hypo: &Hypocenter,
    all: &[Pick],
    picks: &[usize],
    tt: &ModelTravelTimes<'_>,
    cfg: &LikelihoodConfig,
) -> Mat4 {
    let src = Source {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: hypo.depth_km,
    };
    let sites = cfg.sites(
        picks
            .iter()
            .filter_map(|&i| all.get(i))
            .filter_map(|p| tt.stations.get(&p.nslc.station_id())),
    );
    // Per site and phase, the pick that speaks for it.
    let mut best: BTreeMap<(StationId, Phase), usize> = BTreeMap::new();
    for &i in picks {
        let Some(p) = all.get(i) else { continue };
        let key = (sites.site(&p.nslc.station_id()), p.phase);
        let q = |k: usize| pick_probability(&all[k]);
        if best
            .get(&key)
            .is_none_or(|&j| better_pick(q(i), p, q(j), &all[j]))
        {
            best.insert(key, i);
        }
    }
    let mut seen = BTreeSet::new();
    let mut a = [[0.0f64; 4]; 4];
    for &i in picks {
        let Some(p) = all.get(i) else { continue };
        let sid = p.nslc.station_id();
        if best.get(&(sites.site(&sid), p.phase)) != Some(&i) || !seen.insert(i) {
            continue;
        }
        let Some(st) = tt.stations.get(&sid) else {
            continue;
        };
        let r_km = geo::distance_km(hypo.lat, hypo.lon, st.lat, st.lon)
            .hypot(hypo.depth_km + st.elev_km());
        // A NaN distance does not count either.
        if r_km.partial_cmp(&cfg.max_r_km).is_none_or(|o| o.is_gt()) {
            continue;
        }
        let Some(t) = tt.model.travel_time(p.phase, &src, &receiver_of(st)) else {
            continue;
        };
        let g = [t.dtdx, t.dtdy, t.dtdz, 1.0];
        if !(t.time.is_finite() && g.iter().all(|v| v.is_finite())) {
            continue;
        }
        let w = cfg.sigma(p.phase, t.time).powi(-2);
        for r in 0..4 {
            for c in 0..4 {
                a[r][c] += w * g[r] * g[c];
            }
        }
    }
    a
}

/// The inverse of a 4×4 matrix by Gauss–Jordan elimination with partial
/// pivoting; `None` when (numerically) singular.
fn invert4(mut a: Mat4) -> Option<Mat4> {
    let mut inv = [[0.0f64; 4]; 4];
    for (i, row) in inv.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    let scale = a
        .iter()
        .flatten()
        .fold(0.0f64, |m, v| m.max(v.abs()))
        .max(f64::MIN_POSITIVE);
    for c in 0..4 {
        let p = (c..4).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs()))?;
        let pivot = a[p][c].abs();
        if pivot.is_nan() || pivot <= 1e-12 * scale {
            return None;
        }
        a.swap(c, p);
        inv.swap(c, p);
        let d = a[c][c];
        for k in 0..4 {
            a[c][k] /= d;
            inv[c][k] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                if f != 0.0 {
                    for k in 0..4 {
                        a[r][k] -= f * a[c][k];
                        inv[r][k] -= f * inv[c][k];
                    }
                }
            }
        }
    }
    Some(inv)
}

// -------------------------------------------------------------- candidates

/// The predicted arrivals at one station.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StationTravel {
    /// P travel time, s.
    pub tp: f64,
    /// S travel time, s, when the model gives one.
    pub ts: Option<f64>,
    /// Hypocentral distance, km.
    pub r_km: f64,
}

impl StationTravel {
    fn time(&self, phase: Phase) -> Option<f64> {
        match phase {
            Phase::P => Some(self.tp),
            Phase::S => self.ts,
        }
    }
}

/// Travel times and hypocentral distances from a hypocentre to a station:
/// the model the locator used. Closures
/// `Fn(&Hypocenter, &StationId) -> Option<StationTravel>` implement it.
pub trait TravelTimes {
    /// The predictions at `station`, or `None` when unknown (station or
    /// model coverage).
    fn travel(&self, hypo: &Hypocenter, station: &StationId) -> Option<StationTravel>;

    /// [`Self::travel`] where only the P time and the distance are read:
    /// an implementation may leave `ts` out (`None`) to save the S time.
    /// By default the whole [`Self::travel`].
    fn travel_p(&self, hypo: &Hypocenter, station: &StationId) -> Option<StationTravel> {
        self.travel(hypo, station)
    }
}

impl<F> TravelTimes for F
where
    F: Fn(&Hypocenter, &StationId) -> Option<StationTravel>,
{
    fn travel(&self, hypo: &Hypocenter, station: &StationId) -> Option<StationTravel> {
        self(hypo, station)
    }
}

/// [`TravelTimes`] from a travel-time model and station metadata, the
/// distance as the magnitudes take it (epicentral distance and depth plus
/// station elevation).
#[derive(Clone, Copy)]
pub struct ModelTravelTimes<'a> {
    /// The locator's model.
    pub model: &'a dyn TravelTimeModel,
    /// The stations.
    pub stations: &'a StationIndex,
}

impl ModelTravelTimes<'_> {
    /// The P time and distance, and the S time when `with_s`.
    fn predict(
        &self,
        hypo: &Hypocenter,
        station: &StationId,
        with_s: bool,
    ) -> Option<StationTravel> {
        let st = self.stations.get(station)?;
        let rcv = receiver_of(st);
        let src = Source {
            lat: hypo.lat,
            lon: hypo.lon,
            depth_km: hypo.depth_km,
        };
        let time = |phase| {
            self.model
                .travel_time(phase, &src, &rcv)
                .map(|t| t.time)
                .filter(|t| t.is_finite())
        };
        let tp = time(Phase::P)?;
        let ts = if with_s { time(Phase::S) } else { None };
        let delta = geo::distance_km(hypo.lat, hypo.lon, st.lat, st.lon);
        let r_km = delta.hypot(hypo.depth_km + st.elev_km());
        Some(StationTravel { tp, ts, r_km })
    }
}

impl TravelTimes for ModelTravelTimes<'_> {
    fn travel(&self, hypo: &Hypocenter, station: &StationId) -> Option<StationTravel> {
        self.predict(hypo, station, true)
    }

    fn travel_p(&self, hypo: &Hypocenter, station: &StationId) -> Option<StationTravel> {
        self.predict(hypo, station, false)
    }
}

/// A located candidate: the locator's hypocentre and spreads, and the
/// indices of its picks in the run's picks.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// `(lat, lon, z, t0)`.
    pub hypo: Hypocenter,
    /// RMS residual, s.
    pub rms_s: f64,
    /// Horizontal error, km.
    pub erh_km: f64,
    /// Vertical error, km.
    pub erz_km: f64,
    /// Standard error of the origin time from the locator's covariance, s;
    /// `None`: `RMS/√nP` is used.
    pub sigma_t_s: Option<f64>,
    /// The Fisher information of the hypocentre's time terms
    /// ([`laplace_information`]); when given, the Occam factor is
    /// [`occam_term_info`] of it and the three spreads above are not used.
    pub information: Option<Mat4>,
    /// Associated picks (indices into the run's picks).
    pub picks: Vec<usize>,
}

impl Candidate {
    /// From a location and the picks it used (an [`Origin`] carries no
    /// origin-time error: `sigma_t_s` is `None`).
    pub fn from_origin(origin: &Origin, picks: Vec<usize>) -> Self {
        Self {
            hypo: origin.hypo,
            rms_s: origin.rms,
            erh_km: origin.erh_km,
            erz_km: origin.erz_km,
            sigma_t_s: None,
            information: None,
            picks,
        }
    }
}

/// Why a station does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotCounted {
    /// The model gives no P travel time to it.
    NoTravelTime,
    /// No data at all.
    NoData,
    /// Its data start less than 5 s before the predicted P.
    LateStart,
    /// Its data end less than 3 s after the predicted P: the P has not
    /// arrived yet, or the data stopped.
    NotArrived,
    /// A gap in its data from 5 s before to 3 s after the predicted P.
    Gap,
    /// Farther than the travel-time model's range
    /// ([`LikelihoodConfig::max_r_km`]).
    OutOfRange,
    /// It counts, but another station of its site (within 1 km,
    /// [`Sites`]) carries the site's terms.
    SameSite,
}

/// What a station contributes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum TermKind {
    /// At least one associated pick: the time terms, the P amplitude term,
    /// and the silence term's `Pdet` when only the S was picked.
    Triggered {
        /// Sum of `ℓt` over its phases.
        time: f64,
        /// `ℓa` of its P pick.
        amp: Option<f64>,
        /// `Pdet` of the missing P (S-only stations).
        pdet: Option<f64>,
    },
    /// Counting, no associated pick; `pdet` is `None` without `M` or noise.
    Silent {
        /// `Pdet`.
        pdet: Option<f64>,
    },
    /// Outside the station set (Horiuchi's not-yet-arrived rule): adds 0.
    NotCounted(NotCounted),
}

/// One station's share of the LLR (a site's share, under the station that
/// carries it; the site's other counting stations are
/// [`NotCounted::SameSite`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StationTerm {
    /// The station.
    pub station: StationId,
    /// Its terms.
    pub kind: TermKind,
    /// Their sum.
    pub contribution: f64,
}

/// A scored candidate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// The log-likelihood ratio (natural log).
    pub llr: f64,
    /// `M`: median station Mpd of the P picks with Pd.
    pub magnitude: Option<f64>,
    /// The Occam factor (included in `llr`).
    pub occam: f64,
    /// Every station looked at (the evidence's and the picks'), by id.
    pub per_station: Vec<StationTerm>,
    /// Counting sites without an associated P pick and their `Pdet` (under
    /// the site's most sensitive station), largest first.
    pub silent: Vec<(StationId, f64)>,
    /// The structural floor (sites, site phases and site P of the
    /// associated picks).
    pub floor: bool,
    /// `llr ≥ τ` and the floor.
    pub accepted: bool,
}

/// `M` of a candidate: the median station Mpd of its P picks with Pd within
/// the Mpd relation's range ([`LikelihoodConfig::amp_max_r_km`]), one per
/// site (its best such pick, [`Evidence::better`]).
pub(crate) fn event_magnitude<T: TravelTimes + ?Sized>(
    hypo: &Hypocenter,
    idx: &[usize],
    picks: &[Pick],
    ev: &Evidence,
    tt: &T,
    cfg: &LikelihoodConfig,
) -> Option<f64> {
    let mut cache: BTreeMap<StationId, Option<StationTravel>> = BTreeMap::new();
    magnitude_of(idx, picks, ev, cfg, |sid| {
        *cache
            .entry(sid.clone())
            .or_insert_with(|| tt.travel(hypo, sid))
    })
}

/// [`event_magnitude`] with each station's travel from `travel_of`.
fn magnitude_of(
    idx: &[usize],
    picks: &[Pick],
    ev: &Evidence,
    cfg: &LikelihoodConfig,
    mut travel_of: impl FnMut(&StationId) -> Option<StationTravel>,
) -> Option<f64> {
    let mut by_site: BTreeMap<StationId, (usize, f64)> = BTreeMap::new();
    for &i in idx {
        let Some(p) = picks.get(i).filter(|p| p.phase == Phase::P) else {
            continue;
        };
        let Some(pd) = ev.pd_of(i) else { continue };
        let sid = p.nslc.station_id();
        let Some(t) = travel_of(&sid).filter(|t| t.r_km <= cfg.amp_max_r_km) else {
            continue;
        };
        let m = station_magnitude(pd, t.r_km);
        if !m.is_finite() {
            continue;
        }
        let site = ev.sites.site(&sid);
        if by_site
            .get(&site)
            .is_none_or(|&(j, _)| ev.better((i, p), (j, &picks[j])))
        {
            by_site.insert(site, (i, m));
        }
    }
    let ms: Vec<f64> = by_site.values().map(|&(_, m)| m).collect();
    let m = median(&ms);
    m.is_finite().then_some(m)
}

/// What the terms of one candidate's picks share: its hypocentre and `M`,
/// the evidence, the settings, and `ln σa`, `ln σn` (once per candidate,
/// not per pick).
pub(crate) struct PickTerms<'a> {
    hypo: &'a Hypocenter,
    m: Option<f64>,
    ev: &'a Evidence,
    cfg: &'a LikelihoodConfig,
    ln_sigma_amp: f64,
    ln_sigma_noise: f64,
}

impl<'a> PickTerms<'a> {
    /// For a candidate at `hypo` of magnitude `m` ([`event_magnitude`]).
    pub(crate) fn new(
        hypo: &'a Hypocenter,
        m: Option<f64>,
        ev: &'a Evidence,
        cfg: &'a LikelihoodConfig,
    ) -> Self {
        Self {
            hypo,
            m,
            ev,
            cfg,
            ln_sigma_amp: cfg.sigma_amp.ln(),
            ln_sigma_noise: cfg.sigma_noise.ln(),
        }
    }

    /// `ℓt` and, for a P with Pd when `M` and the noise are known and the
    /// station lies within the Mpd relation's range, `ℓa` of pick `i` (on
    /// `station`) against the predictions.
    fn of(
        &self,
        i: usize,
        pick: &Pick,
        station: &StationId,
        travel: &StationTravel,
    ) -> Option<(f64, Option<f64>)> {
        let (ev, cfg) = (self.ev, self.cfg);
        let tt = travel.time(pick.phase)?;
        let r = pick.time - (self.hypo.time + tt);
        let lt = time_term(
            r,
            pick.phase,
            tt,
            ev.q_of(i, pick),
            ev.rates.rate(station, pick.phase),
            cfg,
        );
        let near = travel.r_km <= cfg.amp_max_r_km;
        let la = match (pick.phase, self.m, ev.pd_of(i), ev.noise_of(station)) {
            (Phase::P, Some(m), Some(pd), Some(noise)) if near => {
                let v = amplitude_term_with(
                    pd,
                    predicted_pd(m, travel.r_km),
                    noise,
                    cfg,
                    self.ln_sigma_amp,
                    self.ln_sigma_noise,
                );
                v.is_finite().then_some(v)
            }
            _ => None,
        };
        lt.is_finite().then_some((lt, la))
    }

    /// [`choose_pick`] given the station's `travel` (within the model's
    /// range): what a caller choosing at many stations for one candidate
    /// computes once per station.
    pub(crate) fn choose(
        &self,
        station: &StationId,
        phase: Phase,
        picks: &[Pick],
        free: &[usize],
        travel: &StationTravel,
    ) -> Option<usize> {
        let tt = travel.time(phase)?;
        let tau = self.hypo.time + tt;
        let tol = self.cfg.tolerance(phase, tt);
        let mut best: Option<(usize, f64)> = None;
        for &i in free {
            let Some(p) = picks.get(i) else { continue };
            if p.phase != phase
                || p.nslc.net != station.net
                || p.nslc.sta != station.sta
                || (p.time - tau).abs() > tol
            {
                continue;
            }
            let Some((lt, la)) = self.of(i, p, station, travel) else {
                continue;
            };
            let c = lt + la.unwrap_or(0.0);
            if best.is_none_or(|(_, b)| c > b) {
                best = Some((i, c));
            }
        }
        best.filter(|(_, c)| *c > 0.0).map(|(i, _)| i)
    }
}

/// The station-set rule: `None` when the station counts.
fn not_counted(
    data: Option<&StationData>,
    tau_p: Epoch,
    cfg: &LikelihoodConfig,
) -> Option<NotCounted> {
    let Some(d) = data else {
        return Some(NotCounted::NoData);
    };
    let (t0, t1) = (tau_p - cfg.before_p_s, tau_p + cfg.after_p_s);
    if d.data_start > t0 {
        Some(NotCounted::LateStart)
    } else if d.data_end < t1 {
        Some(NotCounted::NotArrived)
    } else if !d.covers(t0, t1) {
        Some(NotCounted::Gap)
    } else {
        None
    }
}

/// Whether `station`, whose `travel` from a source at `hypo` it is,
/// counts: its travel, or why not (no travel time, beyond the model's range
/// or a NaN distance, or the station-set rule).
fn station_status(
    station: &StationId,
    hypo: &Hypocenter,
    evidence: &Evidence,
    travel: Option<StationTravel>,
    cfg: &LikelihoodConfig,
) -> Result<StationTravel, NotCounted> {
    let travel = travel.ok_or(NotCounted::NoTravelTime)?;
    if travel
        .r_km
        .partial_cmp(&cfg.max_r_km)
        .is_none_or(|o| o.is_gt())
    {
        return Err(NotCounted::OutOfRange);
    }
    match not_counted(evidence.stations.get(station), hypo.time + travel.tp, cfg) {
        Some(why) => Err(why),
        None => Ok(travel),
    }
}

/// One site's share of the LLR ([`site_terms`]).
struct SiteTerm<'s> {
    /// The station listed with it.
    carrier: &'s StationId,
    /// Its terms.
    kind: TermKind,
    /// Their sum.
    contribution: f64,
    /// The station and `Pdet` of its silence term, when it has one.
    missing_p: Option<(&'s StationId, f64)>,
}

/// The share of the site of `members` whose stations `counting` count
/// (with their travels), `own` its associated picks per station ([`score`]):
/// per phase the time term (and for P the amplitude term) of its best
/// associated pick, and when no station of the site picked the P, the
/// silence term of its most sensitive counting station. Listed under the
/// station of its P pick, else its S pick, else (silent) the most
/// sensitive one or the first counting.
fn site_terms<'s>(
    members: &BTreeSet<&'s StationId>,
    counting: &[(&'s StationId, StationTravel)],
    own: &BTreeMap<StationId, Vec<usize>>,
    picks: &[Pick],
    terms: &PickTerms<'_>,
) -> SiteTerm<'s> {
    let (evidence, cfg, m) = (terms.ev, terms.cfg, terms.m);
    // Per phase, the site's best associated pick and its terms.
    let mut best: BTreeMap<Phase, (usize, &StationId, f64, Option<f64>)> = BTreeMap::new();
    for &(sid, travel) in counting {
        for &i in own.get(sid).map(Vec::as_slice).unwrap_or(&[]) {
            let p = &picks[i];
            let Some((lt, la)) = terms.of(i, p, sid, &travel) else {
                continue;
            };
            if best
                .get(&p.phase)
                .is_none_or(|&(j, ..)| evidence.better((i, p), (j, &picks[j])))
            {
                best.insert(p.phase, (i, sid, lt, la));
            }
        }
    }
    // The site's Pdet: its most sensitive counting station's (silence
    // weighs only within the Mpd relation's range).
    let mut pdet: Option<(&StationId, f64)> = None;
    for &(sid, travel) in counting {
        let noise = evidence
            .noise_of(sid)
            .filter(|_| travel.r_km <= cfg.amp_max_r_km);
        let v = match (m, noise) {
            (Some(m), Some(noise)) => {
                detection_probability(predicted_pd(m, travel.r_km), noise, cfg)
            }
            _ => continue,
        };
        if v.is_finite() && pdet.is_none_or(|(_, best)| v > best) {
            pdet = Some((sid, v));
        }
    }
    let picked_p = members.iter().any(|&sid| {
        own.get(sid)
            .is_some_and(|v| v.iter().any(|&i| picks[i].phase == Phase::P))
    });
    let missing_p = if picked_p { None } else { pdet };
    let lm = missing_p.map_or(0.0, |(_, pd)| silent_term(pd));
    let triggered = counting.iter().find(|(sid, _)| own.contains_key(*sid));
    let (carrier, kind, contribution) = match triggered {
        Some(&(first, _)) => {
            let time: f64 = best.values().map(|b| b.2).sum();
            let amp = best.get(&Phase::P).and_then(|b| b.3);
            let carrier = best
                .get(&Phase::P)
                .or_else(|| best.get(&Phase::S))
                .map_or(first, |b| b.1);
            (
                carrier,
                TermKind::Triggered {
                    time,
                    amp,
                    pdet: missing_p.map(|(_, pd)| pd),
                },
                time + amp.unwrap_or(0.0) + lm,
            )
        }
        None => (
            missing_p.map_or(counting[0].0, |(sid, _)| sid),
            TermKind::Silent {
                pdet: missing_p.map(|(_, pd)| pd),
            },
            lm,
        ),
    };
    SiteTerm {
        carrier,
        kind,
        contribution,
        missing_p,
    }
}

/// Scores `candidate` (`picks` are the run's picks, indexed by
/// `candidate.picks`; `evidence` is parallel to them and gives the sites;
/// `prior` gives the Occam factor's volume).
///
/// Each site ([`Evidence::sites`]; a station alone is its own) contributes
/// once, over its counting stations: per phase the time term (and for P
/// the amplitude term) of its best associated pick ([`Evidence::better`]:
/// the higher probability, then SNR), and when no station of the site
/// picked the P, one silence term with the largest `Pdet` of its counting
/// stations. The site's term is listed under the station of its P pick
/// (else its S pick, else its most sensitive station); its other counting
/// stations are [`NotCounted::SameSite`]. The structural floor counts
/// sites.
pub fn score<T: TravelTimes + ?Sized>(
    candidate: &Candidate,
    picks: &[Pick],
    evidence: &Evidence,
    travel_times: &T,
    prior: &Prior,
    cfg: &LikelihoodConfig,
) -> Score {
    let hypo = &candidate.hypo;
    let sites = &evidence.sites;
    let mut own: BTreeMap<StationId, Vec<usize>> = BTreeMap::new();
    for &i in &candidate.picks {
        if let Some(p) = picks.get(i) {
            own.entry(p.nslc.station_id()).or_default().push(i);
        }
    }
    own.values_mut().for_each(|v| {
        v.sort_unstable();
        v.dedup();
    });

    // Every station looked at (the evidence's and the picks'), by site.
    let mut by_site: BTreeMap<StationId, BTreeSet<&StationId>> = BTreeMap::new();
    for sid in evidence.stations.keys().chain(own.keys()) {
        by_site.entry(sites.site(sid)).or_default().insert(sid);
    }
    // Each station's travel, once: whole where it has picks (their phases'
    // times), the P time and distance alone elsewhere (all that is read).
    let travel: BTreeMap<&StationId, Option<StationTravel>> = by_site
        .values()
        .flatten()
        .map(|&sid| {
            let t = if own.contains_key(sid) {
                travel_times.travel(hypo, sid)
            } else {
                travel_times.travel_p(hypo, sid)
            };
            (sid, t)
        })
        .collect();
    let m = magnitude_of(&candidate.picks, picks, evidence, cfg, |sid| {
        travel
            .get(sid)
            .copied()
            .unwrap_or_else(|| travel_times.travel(hypo, sid))
    });
    let terms = PickTerms::new(hypo, m, evidence, cfg);
    let mut per_station = Vec::new();
    let mut silent = Vec::new();
    let mut llr = 0.0;
    for members in by_site.values() {
        let mut counting: Vec<(&StationId, StationTravel)> = Vec::new();
        for &sid in members {
            match station_status(sid, hypo, evidence, travel[sid], cfg) {
                Ok(travel) => counting.push((sid, travel)),
                Err(why) => per_station.push(StationTerm {
                    station: sid.clone(),
                    kind: TermKind::NotCounted(why),
                    contribution: 0.0,
                }),
            }
        }
        if counting.is_empty() {
            continue;
        }
        let SiteTerm {
            carrier,
            kind,
            contribution,
            missing_p,
        } = site_terms(members, &counting, &own, picks, &terms);
        if let Some((sid, pd)) = missing_p {
            silent.push((sid.clone(), pd));
        }
        llr += contribution;
        for &(sid, _) in &counting {
            per_station.push(if sid == carrier {
                StationTerm {
                    station: sid.clone(),
                    kind,
                    contribution,
                }
            } else {
                StationTerm {
                    station: sid.clone(),
                    kind: TermKind::NotCounted(NotCounted::SameSite),
                    contribution: 0.0,
                }
            });
        }
    }
    per_station.sort_by(|a, b| a.station.cmp(&b.station));
    silent.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    // The structural floor, by site.
    let picked_sites: BTreeSet<StationId> = own.keys().map(|s| sites.site(s)).collect();
    let phases: BTreeSet<(StationId, Phase)> = own
        .iter()
        .flat_map(|(s, v)| {
            let site = sites.site(s);
            v.iter().map(move |&i| (site.clone(), picks[i].phase))
        })
        .collect();
    let n_p = phases.iter().filter(|(_, ph)| *ph == Phase::P).count();
    let sigma_t = candidate
        .sigma_t_s
        .filter(|v| v.is_finite())
        .unwrap_or_else(|| candidate.rms_s / (n_p.max(1) as f64).sqrt());
    let occam = match &candidate.information {
        Some(info) => occam_term_info(info, prior, cfg),
        None => occam_term(candidate.erh_km, candidate.erz_km, sigma_t, prior, cfg),
    };
    llr += occam;
    let floor = picked_sites.len() >= cfg.min_stations
        && phases.len() >= cfg.min_phases
        && n_p >= cfg.min_p;
    Score {
        llr,
        magnitude: m,
        occam,
        per_station,
        silent,
        floor,
        accepted: floor && llr.is_finite() && llr >= cfg.threshold,
    }
}

/// The pick the candidate should take at `station` for `phase`: among the
/// `free` picks (indices into `picks`) of that station and phase within
/// tolφ of the predicted time, the one with the largest `ℓt (+ ℓa)`
/// (`M` from the candidate's own P picks), and only if that is > 0. This
/// replaces "the closest free pick". The station-set rule is not applied:
/// a pick's evidence does not depend on it. A station beyond the model's
/// range ([`LikelihoodConfig::max_r_km`]) takes nothing.
#[allow(clippy::too_many_arguments)]
pub fn choose_pick<T: TravelTimes + ?Sized>(
    station: &StationId,
    phase: Phase,
    picks: &[Pick],
    free: &[usize],
    candidate: &Candidate,
    evidence: &Evidence,
    travel_times: &T,
    cfg: &LikelihoodConfig,
) -> Option<usize> {
    let hypo = &candidate.hypo;
    let travel = travel_times
        .travel(hypo, station)
        .filter(|t| t.r_km <= cfg.max_r_km)?;
    travel.time(phase)?;
    let m = event_magnitude(hypo, &candidate.picks, picks, evidence, travel_times, cfg);
    PickTerms::new(hypo, m, evidence, cfg).choose(station, phase, picks, free, &travel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;
    use qn_core::Nslc;

    fn cfg() -> LikelihoodConfig {
        LikelihoodConfig::default()
    }

    fn pick(sta: &str, phase: Phase, t: f64, q: f32) -> Pick {
        let cha = if phase == Phase::P { "HHZ" } else { "HHN" };
        let mut p = Pick::manual(Nslc::new("TW", sta, "", cha), phase, t);
        p.probability = Some(q);
        p
    }

    #[test]
    fn defaults_follow_the_spec() {
        let c = cfg();
        assert_eq!(c.epsilon, 0.05);
        assert_relative_eq!(c.sigma(Phase::P, 20.0), 0.3 + 0.015 * 20.0);
        assert_relative_eq!(c.sigma(Phase::S, 20.0), 0.5 + 0.025 * 20.0);
        assert_relative_eq!(c.tolerance(Phase::P, 10.0), 1.5 + 0.3);
        assert_relative_eq!(c.tolerance(Phase::S, 10.0), 2.5 + 0.3);
        assert_eq!(
            (c.sigma_amp, c.sigma_noise, c.noise_offset),
            (0.35, 0.3, 0.3)
        );
        assert_eq!((c.detect_snr, c.sigma_detect, c.p_fail), (3.0, 0.35, 0.02));
        assert_eq!(
            (c.min_sigma_h_km, c.min_sigma_z_km, c.min_sigma_t_s),
            (0.5, 1.0, 0.05)
        );
        assert_relative_eq!(c.rate_floor, 1.0 / 1800.0);
        assert_eq!(c.threshold, 7.0);
        assert_eq!((c.before_p_s, c.after_p_s), (5.0, 3.0));
        assert_eq!((c.min_stations, c.min_phases, c.min_p), (3, 4, 2));
        assert_eq!(c.amp_max_r_km, PdConfig::default().max_r);
        assert_eq!(c.amp_max_r_km, 150.0);
        assert_eq!(c.max_r_km, crate::assoc::TABLE_MAX_KM);
        assert_eq!(c.occam_span_s, 300.0);
        let r = RescanConfig {
            tol_p: 1.0,
            tol_s: 2.0,
            frac: 0.0,
            ..RescanConfig::default()
        };
        let c = cfg().with_rescan(&r);
        assert_eq!(c.tolerance(Phase::P, 30.0), 1.0);
        assert_eq!(c.tolerance(Phase::S, 30.0), 2.0);
        // serde(default): a partial config keeps the other defaults.
        let c: LikelihoodConfig = serde_json::from_str(r#"{"threshold": 20}"#).unwrap();
        assert_eq!(c.threshold, 20.0);
        assert_eq!(c.p_fail, 0.02);
    }

    #[test]
    fn normal_cdf_values() {
        assert_relative_eq!(normal_cdf(0.0), 0.5, epsilon = 1e-7);
        assert_relative_eq!(normal_cdf(1.0), 0.841_344_746_068_543, epsilon = 1e-7);
        assert_relative_eq!(normal_cdf(-1.96), 0.024_997_895_148_220, epsilon = 1e-7);
        assert_relative_eq!(normal_cdf(3.0), 0.998_650_101_968_370, epsilon = 1e-7);
        assert!(normal_cdf(-40.0) >= 0.0 && normal_cdf(40.0) <= 1.0);
    }

    #[test]
    fn time_density_by_hand() {
        let c = cfg();
        // TP = 10 s: σ = 0.45, tol = 1.8.
        let (s, tol) = (0.45, 1.8);
        let n =
            |r: f64| (-0.5 * (r / s) * (r / s)).exp() / (s * (2.0 * std::f64::consts::PI).sqrt());
        assert_relative_eq!(
            time_density(0.2, Phase::P, 10.0, &c),
            0.95 * n(0.2) + 0.05 / (2.0 * tol),
            max_relative = 1e-12
        );
        // Outside the tolerance only the Gaussian remains.
        assert_relative_eq!(
            time_density(2.0, Phase::P, 10.0, &c),
            0.95 * n(2.0),
            max_relative = 1e-12
        );
    }

    #[test]
    fn rates_count_per_station_and_phase() {
        let picks = vec![
            pick("A", Phase::P, 1.0, 0.9),
            pick("A", Phase::P, 50.0, 0.9),
            pick("A", Phase::S, 52.0, 0.9),
            pick("B", Phase::P, 3.0, 0.9),
        ];
        let r = rates(&picks, 600.0, &cfg());
        let a = StationId::new("TW", "A");
        assert_relative_eq!(r.rate(&a, Phase::P), 3.0 / 600.0);
        assert_relative_eq!(r.rate(&a, Phase::S), 2.0 / 600.0);
        // No pick: (0 + 1) / span; a long span reaches the floor.
        assert_relative_eq!(r.rate(&StationId::new("TW", "Z"), Phase::P), 1.0 / 600.0);
        let long = rates(&picks, 36_000.0, &cfg());
        assert_relative_eq!(
            long.rate(&StationId::new("TW", "B"), Phase::P),
            1.0 / 1800.0
        );
        assert_relative_eq!(long.rate(&a, Phase::P), 1.0 / 1800.0);
        let zero = rates(&picks, 0.0, &cfg());
        assert_relative_eq!(zero.rate(&a, Phase::P), 1.0 / 1800.0);
    }

    #[test]
    fn prior_of_the_taiwan_grid() {
        let p = Prior::from_assoc(&AssocConfig::default(), 240.0);
        let km = geo::KM_PER_DEG;
        let area = 5.5 * km * 6.0 * km * 23.75f64.to_radians().cos();
        assert_relative_eq!(p.area_km2, area, max_relative = 1e-12);
        assert_eq!((p.depth_range_km, p.span_s), (250.0, 240.0));
        assert_relative_eq!(p.volume(), area * 250.0 * 240.0, max_relative = 1e-12);
    }

    fn taiwan_prior() -> Prior {
        Prior {
            area_km2: 600.0 * 600.0,
            depth_range_km: 250.0,
            span_s: 300.0,
        }
    }

    fn diag(v: [f64; 4]) -> Mat4 {
        let mut m = [[0.0; 4]; 4];
        for i in 0..4 {
            m[i][i] = v[i];
        }
        m
    }

    /// The Laplace Occam factor: 0 when the picks constrain nothing, the
    /// floors' volume when they constrain everything, the marginal-σ factor
    /// for independent spreads, and less than that for correlated ones by
    /// `½ ln(1 − ρ²)`; never accepted on bad input.
    #[test]
    fn occam_term_info_limits_and_correlations() {
        let (c, prior) = (cfg(), taiwan_prior());
        assert_eq!(occam_term_info(&[[0.0; 4]; 4], &prior, &c), 0.0);
        // Everything pinned: the floors over the prior ranges.
        let sqrt_2pi = (2.0 * std::f64::consts::PI).sqrt();
        let floors = (sqrt_2pi * c.min_sigma_h_km / 600.0).ln() * 2.0
            + (sqrt_2pi * c.min_sigma_z_km / 250.0).ln()
            + (sqrt_2pi * c.min_sigma_t_s / 300.0).ln();
        let pinned = occam_term_info(&diag([1e12; 4]), &prior, &c);
        assert_relative_eq!(pinned, floors, epsilon = 1e-6);
        // Independent spreads well above the floors: the marginal-σ form
        // (floors aside, which add their variances here).
        let (sx, sz, st): (f64, f64, f64) = (3.0, 6.0, 0.4);
        let info = diag([sx.powi(-2), sx.powi(-2), sz.powi(-2), st.powi(-2)]);
        let laplace = occam_term_info(&info, &prior, &c);
        let marginal = occam_term(sx * 2f64.sqrt(), sz, st, &prior, &c);
        assert!((laplace - marginal).abs() < 0.1, "{laplace} vs {marginal}");
        assert!(laplace < 0.0);
        let c = LikelihoodConfig {
            min_sigma_h_km: 1e-6,
            min_sigma_z_km: 1e-6,
            min_sigma_t_s: 1e-6,
            ..cfg()
        };
        let laplace = occam_term_info(&info, &prior, &c);
        let marginal = occam_term(sx * 2f64.sqrt(), sz, st, &prior, &c);
        assert!((laplace - marginal).abs() < 0.01, "{laplace} vs {marginal}");
        // East and origin time traded off (ρ = 0.99), same marginals.
        let rho: f64 = 0.99;
        let mut corr = info;
        let k = 1.0 / (1.0 - rho * rho);
        corr[0][0] = k / (sx * sx);
        corr[3][3] = k / (st * st);
        corr[0][3] = -k * rho / (sx * st);
        corr[3][0] = corr[0][3];
        let sheet = occam_term_info(&corr, &prior, &c);
        assert!(
            (sheet - laplace - 0.5 * (1.0 - rho * rho).ln()).abs() < 0.01,
            "{sheet} vs {laplace}"
        );
        // Bad input.
        let mut bad = info;
        bad[1][2] = f64::NAN;
        assert!(occam_term_info(&bad, &prior, &c).is_nan());
        let flat = Prior {
            area_km2: 0.0,
            ..prior
        };
        assert!(occam_term_info(&info, &flat, &c).is_nan());
        let mut negative = diag([0.0; 4]);
        negative[0][0] = -1.0 / (prior.area_km2.sqrt() / sqrt_2pi).powi(2);
        assert!(occam_term_info(&negative, &prior, &c).is_nan(), "singular");
    }

    /// `invert4` inverts, refuses singular matrices.
    #[test]
    fn invert4_round_trip() {
        let a = [
            [4.0, 1.0, 0.5, 0.0],
            [1.0, 3.0, 0.2, 0.1],
            [0.5, 0.2, 2.0, 0.3],
            [0.0, 0.1, 0.3, 1.0],
        ];
        let inv = invert4(a).unwrap();
        for (i, row) in a.iter().enumerate() {
            for j in 0..4 {
                let v: f64 = row.iter().zip(&inv).map(|(x, r)| x * r[j]).sum();
                assert_relative_eq!(v, if i == j { 1.0 } else { 0.0 }, epsilon = 1e-12);
            }
        }
        let mut sing = a;
        sing[3] = sing[2];
        assert!(invert4(sing).is_none());
        assert!(invert4([[f64::NAN; 4]; 4]).is_none());
    }

    /// The information sums `g gᵀ / σφ²` over each station and phase once
    /// (`g` the travel time's derivatives and 1 for the origin time),
    /// skipping unknown stations.
    #[test]
    fn laplace_information_sums_the_time_curvature() {
        use qn_core::{Station, traveltime::Homogeneous};
        let model = Homogeneous::new(6.0, 3.5);
        let idx = StationIndex::new([
            Station::new("TW", "A", 23.6, 121.2, 100.0),
            Station::new("TW", "B", 23.9, 121.5, 0.0),
        ]);
        let tt = ModelTravelTimes {
            model: &model,
            stations: &idx,
        };
        let h = Hypocenter {
            time: 1000.0,
            lat: 23.7,
            lon: 121.3,
            depth_km: 12.0,
        };
        let all = vec![
            pick("A", Phase::P, 1003.0, 0.9),
            pick("A", Phase::S, 1005.0, 0.9),
            pick("B", Phase::P, 1006.0, 0.9),
            pick("B", Phase::P, 1006.4, 0.5), // B's P again: once
            pick("Z", Phase::P, 1004.0, 0.9), // unknown station
        ];
        let c = cfg();
        let info = laplace_information(&h, &all, &[0, 1, 2, 3, 4, 99], &tt, &c);
        let src = Source {
            lat: h.lat,
            lon: h.lon,
            depth_km: h.depth_km,
        };
        let mut want = [[0.0; 4]; 4];
        for (sta, phase) in [("A", Phase::P), ("A", Phase::S), ("B", Phase::P)] {
            let st = idx.get(&StationId::new("TW", sta)).unwrap();
            let t = model.travel_time(phase, &src, &receiver_of(st)).unwrap();
            let g = [t.dtdx, t.dtdy, t.dtdz, 1.0];
            let w = c.sigma(phase, t.time).powi(-2);
            for r in 0..4 {
                for k in 0..4 {
                    want[r][k] += w * g[r] * g[k];
                }
            }
        }
        for r in 0..4 {
            for k in 0..4 {
                assert_relative_eq!(info[r][k], want[r][k], epsilon = 1e-12);
                assert_relative_eq!(info[r][k], info[k][r], epsilon = 1e-12);
            }
        }
        assert!(info[3][3] > 0.0);
        let none = laplace_information(&h, &all, &[4], &tt, &c);
        assert_eq!(none, [[0.0; 4]; 4]);
    }

    fn velocity_station(sta: &str, sensitivity: Option<f64>) -> qn_core::Station {
        let mut st = qn_core::Station::new("TW", sta, 23.5, 121.0, 0.0);
        if let Some(s) = sensitivity {
            st.channels.push(qn_core::ChannelInfo {
                loc: String::new(),
                cha: "HHZ".into(),
                rate: 100.0,
                azimuth: 0.0,
                dip: -90.0,
                depth_m: 0.0,
                start: None,
                end: None,
                sensitivity: Some(s),
                sensitivity_freq: Some(1.0),
                units: qn_core::ResponseUnits::Velocity,
                paz: None,
            });
        }
        st
    }

    /// A vertical record from 1000 s, 100 Hz, `len` s: a small 5 Hz
    /// background, NaN over `gap`, a P burst at 1100 s and a ten times
    /// larger one at 1101.5 s.
    fn record(sta: &str, len: f64, gap: Option<(f64, f64)>) -> Trace {
        let rate = 100.0;
        let data = (0..(len * rate) as usize)
            .map(|i| {
                let t = 1000.0 + i as f64 / rate;
                if gap.is_some_and(|(a, b)| t >= a && t < b) {
                    return f32::NAN;
                }
                let burst = |t0: f64, a: f64| {
                    if t < t0 {
                        0.0
                    } else {
                        a * (-(t - t0) / 0.5).exp()
                            * (2.0 * std::f64::consts::PI * 4.0 * (t - t0)).sin()
                    }
                };
                (10.0 * (2.0 * std::f64::consts::PI * 5.0 * t).sin()
                    + burst(1100.0, 2000.0)
                    + burst(1101.5, 20000.0)) as f32
            })
            .collect();
        Trace::new(Nslc::new("TW", sta, "", "HHZ"), 1000.0, rate, data)
    }

    /// From waveforms: each station's coverage (first and last sample, and
    /// the holes between its runs), noise only with a response, records only
    /// with a response, an unbounded interval for a picked station without
    /// data, the rates and window; Pd for P picks with a record, stopped at
    /// the station's next S. From picks alone: unbounded intervals, no
    /// noise, no Pd.
    #[test]
    fn evidence_source_from_traces_and_from_picks() {
        let c = cfg();
        let idx = StationIndex::new([
            velocity_station("A", Some(1.0e9)),
            velocity_station("B", None),
            velocity_station("C", Some(1.0e9)),
        ]);
        let traces = vec![
            record("A", 200.0, Some((1150.0, 1160.0))),
            record("B", 100.0, None),
        ];
        let rate_picks = vec![
            pick("A", Phase::P, 1100.0, 0.9),
            pick("C", Phase::P, 1101.0, 0.8),
        ];
        let id = |s: &str| StationId::new("TW", s);
        let longest =
            EvidenceSource::from_traces(&traces, &idx, 1200.0, &rate_picks, 600.0, 300.0, &c);
        let a = &longest.stations[&id("A")];
        assert_relative_eq!(a.data_start, 1000.0, epsilon = 1e-9);
        assert_relative_eq!(a.data_end, 1199.99, epsilon = 1e-9);
        assert_eq!(a.gaps.len(), 1);
        assert_relative_eq!(a.gaps[0].0, 1149.99, epsilon = 1e-9);
        assert_relative_eq!(a.gaps[0].1, 1160.0, epsilon = 1e-9);
        // Either run covers its own moments; nothing across the hole.
        assert!(a.covers(1095.0, 1103.0) && a.covers(1170.0, 1178.0));
        assert!(!a.covers(1145.0, 1153.0) && !a.covers(1155.0, 1163.0));
        assert!(!a.covers(995.0, 1003.0) && !a.covers(1197.0, 1205.0));
        assert!(a.noise.is_some_and(|n| n > 0.0));
        let b = &longest.stations[&id("B")];
        assert_eq!(b.noise, None, "no response, no noise");
        assert_relative_eq!(b.data_end, 1099.99, epsilon = 1e-9);
        assert!(b.gaps.is_empty());
        let cc = &longest.stations[&id("C")];
        assert_eq!(
            (cc.data_start, cc.data_end, cc.noise),
            (f64::NEG_INFINITY, f64::INFINITY, None),
            "picked without data: its picks count, its silence cannot"
        );
        assert!(longest.has_response(&id("A")));
        assert!(!longest.has_response(&id("B")) && !longest.has_response(&id("C")));
        assert_eq!((longest.rates.span_s, longest.window_s), (600.0, 300.0));
        assert_eq!(longest.rates.counts[&(id("A"), Phase::P)], 1);

        let p_a = pick("A", Phase::P, 1100.0, 0.9);
        let s_a = pick("A", Phase::S, 1101.5, 0.7);
        let p_c = pick("C", Phase::P, 1101.0, 0.8);
        let ev = longest.evidence(&[p_a.clone(), s_a.clone(), p_c.clone()]);
        assert_eq!(ev.q, vec![0.9f32 as f64, 0.7f32 as f64, 0.8f32 as f64]);
        let stopped = ev.pd[0].expect("a Pd at A");
        assert_eq!((ev.pd[1], ev.pd[2]), (None, None), "S, and no record");
        // Without the S the larger burst counts too.
        let whole = longest.evidence(std::slice::from_ref(&p_a)).pd[0].unwrap();
        assert!(whole > 3.0 * stopped, "{whole} vs {stopped}");
        assert_eq!(ev.stations, longest.stations);

        let bare = EvidenceSource::from_picks(&[p_a.clone(), s_a], 600.0, 240.0, &c);
        let d = &bare.stations[&id("A")];
        assert_eq!(
            (d.data_start, d.data_end, d.noise),
            (f64::NEG_INFINITY, f64::INFINITY, None)
        );
        assert!(!bare.has_response(&id("A")));
        assert_eq!(bare.window_s, 240.0);
        assert_eq!(bare.evidence(&[p_a]).pd, vec![None]);
    }
}
