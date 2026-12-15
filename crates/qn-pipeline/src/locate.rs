//! Locating an event's picks, predicted arrivals for display, and gdms-eq's
//! "rescan every station, then relocate" step.
//!
//! [`locate_with_model`] turns an [`Event`]'s picks into the locator's
//! observations (stations from a [`StationIndex`], a-priori weights from the
//! HYPO71 weight codes) and runs `qn_locate`; [`ModelRegistry::locate_event`]
//! does the same with a model chosen by name.
//!
//! [`locate_with_rescan`] is gdms-eq's pipeline step (`pipeline.go`,
//! `associate`): locate, then look at every station for an arrival near the
//! time the solution predicts — within `tol + frac × travel time` — and
//! relocate with what was found, twice. Where gdms-eq looks only in its pool
//! of picks (every PhaseNet pick of the hour, including those below the
//! associator's probability floor), the sources here are any of: a pool of
//! picks, PhaseNet probability curves (the highest peak in the window,
//! however weak), or Maeda's AIC on the vertical near the predicted P.

use std::collections::BTreeMap;

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{
    Epoch, Event, Hypocenter, Onset, Origin, Phase, Pick, PickSource, Polarity, StationId,
};
use qn_locate::{LocateConfig, Observation, TheoreticalArrival, observations_from_picks};
use qn_picker::{PhaseNet, repick_aic};
use qn_velocity::LayeredModel;
use serde::{Deserialize, Serialize};

use crate::autopick::StationCurves;
use crate::error::Result;
use crate::grouping::Instrument;
use crate::models::{ModelChoice, ModelRegistry};
use crate::stations::{SITE_ELEV_M, SITE_RADIUS_KM, Sites, StationIndex, receiver_of};

/// Picks of one phase at one site ([`crate::stations::Sites`]: the same
/// station, or co-located stations such as G.INU and PS.INU) this close
/// together are one arrival read twice, s: the locator weighs it once
/// ([`observations`]).
pub const DUPLICATE_EQUATION_S: f64 = 0.05;

/// The locator's observations for `picks`: one per pick on a station
/// `stations` knows (others are left out), with `pick_index` into `picks`.
///
/// Exact duplicate equations are dropped: of picks of one phase at one site
/// ([`SITE_RADIUS_KM`], [`SITE_ELEV_M`]) within [`DUPLICATE_EQUATION_S`] of
/// each other, the one with the highest weight (then the first) keeps it
/// and the others get weight 0 (reported with a residual, not used). A
/// vault listed under two network codes then counts once; the picks
/// themselves are untouched.
pub fn observations(picks: &[Pick], stations: &StationIndex) -> Vec<Observation> {
    let mut obs = observations_from_picks(picks, |id| stations.receiver(id));
    let sites = Sites::new(
        picks
            .iter()
            .filter_map(|p| stations.get(&p.nslc.station_id())),
        SITE_RADIUS_KM,
        SITE_ELEV_M,
    );
    let mut order: Vec<usize> = (0..obs.len())
        .filter(|&k| obs[k].weight > 0.0 && obs[k].time.is_finite())
        .collect();
    // Highest weight first; ties keep their order.
    order.sort_by(|&a, &b| obs[b].weight.total_cmp(&obs[a].weight));
    let mut kept: BTreeMap<(StationId, Phase), Vec<Epoch>> = BTreeMap::new();
    for k in order {
        let key = (sites.site(&obs[k].nslc.station_id()), obs[k].phase);
        let times = kept.entry(key).or_default();
        let t = obs[k].time;
        if times.iter().any(|&u| (u - t).abs() <= DUPLICATE_EQUATION_S) {
            obs[k].weight = 0.0;
        } else {
            times.push(t);
        }
    }
    obs
}

/// Locates `event` from its picks in `model`. `start` is the starting
/// hypocentre (its time is ignored); `None` lets the locator start beside
/// the earliest P. The origin's arrivals index `event.picks`.
pub fn locate_with_model(
    event: &Event,
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
) -> Result<Origin> {
    let obs = observations(&event.picks, stations);
    Ok(qn_locate::locate(model, &obs, start, cfg)?)
}

/// The P and S arrivals `model` predicts at `stations` for `hypo` (station
/// order, P before S), for markers on the waveforms.
pub fn theoretical_arrivals(
    model: &dyn TravelTimeModel,
    hypo: &Hypocenter,
    stations: &StationIndex,
) -> Vec<TheoreticalArrival> {
    qn_locate::theoretical_arrivals(model, hypo, &stations.receivers())
}

/// Radius (km) of an arrival's gdms-eq location circle: the epicentral
/// distance its travel time puts the station at (`dist_km + residual / dtdd`),
/// clamped to `>= 0`.
///
/// Exact port of `gdms-eq/internal/pipeline.CircleRadius`: the residual is
/// whatever the active model (1-D or 3-D, corrected) left, while the
/// slowness `dtdd` converting residual seconds to km comes from the 1-D
/// layered model.
pub fn circle_radius(
    model: &LayeredModel,
    phase: Phase,
    dist_km: f64,
    depth_km: f64,
    elev_km: f64,
    residual: f64,
) -> f64 {
    if !(dist_km.is_finite() && dist_km >= 0.0) {
        return f64::NAN;
    }
    if !residual.is_finite() || !depth_km.is_finite() {
        return dist_km;
    }
    let elev = if elev_km.is_finite() { elev_km } else { 0.0 };
    let s = model.travel(phase, dist_km, depth_km.max(0.0), elev).dtdd;
    if s.is_finite() && s > 1e-3 {
        (dist_km + residual / s).max(0.0)
    } else {
        dist_km
    }
}

impl ModelRegistry {
    /// Locates `event` in the model `choice` names (see
    /// [`locate_with_model`]; the 3-D model uses the tables ready now).
    pub fn locate_event(
        &self,
        event: &Event,
        stations: &StationIndex,
        choice: &ModelChoice,
        cfg: &LocateConfig,
    ) -> Result<Origin> {
        let m = self.resolve(choice)?;
        locate_with_model(event, stations, &m, cfg, None)
    }

    /// The arrivals the model `choice` predicts (see [`theoretical_arrivals`]).
    pub fn theoretical_arrivals(
        &self,
        choice: &ModelChoice,
        hypo: &Hypocenter,
        stations: &StationIndex,
    ) -> Result<Vec<TheoreticalArrival>> {
        let m = self.resolve(choice)?;
        Ok(theoretical_arrivals(&m, hypo, stations))
    }
}

/// Rescan settings. [`Default`] is gdms-eq's (`RescanP` 1.5 s, `RescanS`
/// 2.5 s, `RescanFrac` 0.03, two rescans) for an analyst's event: existing
/// picks are kept and only missing station phases are filled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RescanConfig {
    /// P search half-width at zero travel time, s. Default 1.5.
    pub tol_p: f64,
    /// S search half-width at zero travel time, s. Default 2.5.
    pub tol_s: f64,
    /// The half-width grows by this fraction of the travel time (model
    /// error grows with distance). Default 0.03.
    pub frac: f64,
    /// Rescan-and-relocate rounds after the first location. Default 2.
    pub passes: usize,
    /// Give up (keep the first location) when a rescan leaves fewer phases
    /// than this. Default 6.
    pub min_phases: usize,
    /// Choose every station's pick afresh from a pick pool, as gdms-eq does
    /// for automatic events — an existing pick outside the window is dropped.
    /// Default false: existing picks stay; only missing ones are added.
    pub reselect: bool,
    /// Lowest PhaseNet probability a curve peak may have. Default 0.1.
    pub min_probability: f64,
    /// Lowest SNR (RMS of the first difference 1 s after / 1 s before) of an
    /// AIC onset. Default 3.
    pub min_aic_snr: f64,
    /// Probabilities at or above which a curve pick gets weight 0, 1, 2;
    /// below the last, 3 (PhaseNet's default). Default `[0.9, 0.75, 0.5]`.
    pub weight_probabilities: [f64; 3],
}

impl Default for RescanConfig {
    fn default() -> Self {
        Self {
            tol_p: 1.5,
            tol_s: 2.5,
            frac: 0.03,
            passes: 2,
            min_phases: 6,
            reselect: false,
            min_probability: 0.1,
            min_aic_snr: 3.0,
            weight_probabilities: [0.9, 0.75, 0.5],
        }
    }
}

impl RescanConfig {
    /// The search half-width for `phase` at travel time `tt`.
    pub fn tolerance(&self, phase: Phase, tt: f64) -> f64 {
        let base = match phase {
            Phase::P => self.tol_p,
            Phase::S => self.tol_s,
        };
        base + self.frac * tt.max(0.0)
    }

    fn weight_for(&self, prob: f64) -> u8 {
        self.weight_probabilities
            .iter()
            .position(|&w| prob >= w)
            .map_or(3, |i| i as u8)
    }
}

/// Where the rescan looks for arrivals.
#[derive(Clone, Copy, Debug)]
pub enum RescanSource<'a> {
    /// A pool of picks (e.g. every automatic pick of the window). The pick
    /// closest to the prediction within the window is taken.
    Picks(&'a [Pick]),
    /// PhaseNet curves per station: the highest local maximum in the window,
    /// if it reaches [`RescanConfig::min_probability`].
    Curves(&'a [StationCurves]),
    /// Waveforms: Maeda's AIC on the vertical near the predicted P (P only),
    /// if the onset's SNR reaches [`RescanConfig::min_aic_snr`].
    Waveforms(&'a [Instrument]),
}

/// One prediction: where to look.
struct Predicted {
    station: StationId,
    phase: Phase,
    time: Epoch,
    tol: f64,
}

fn predictions(
    origin: &Origin,
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    ids: &[StationId],
    cfg: &RescanConfig,
) -> Vec<Predicted> {
    let h = origin.hypo;
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let mut out = Vec::new();
    for id in ids {
        let Some(st) = stations.get(id) else { continue };
        let rcv = receiver_of(st);
        for phase in [Phase::P, Phase::S] {
            let Some(tt) = model.travel_time(phase, &src, &rcv) else {
                continue;
            };
            if !tt.time.is_finite() {
                continue;
            }
            out.push(Predicted {
                station: id.clone(),
                phase,
                time: h.time + tt.time,
                tol: cfg.tolerance(phase, tt.time),
            });
        }
    }
    out
}

/// The stations the sources cover, sorted.
fn source_stations(sources: &[RescanSource]) -> Vec<StationId> {
    let mut v: Vec<StationId> = Vec::new();
    for s in sources {
        match s {
            RescanSource::Picks(p) => v.extend(p.iter().map(|k| k.nslc.station_id())),
            RescanSource::Curves(c) => v.extend(c.iter().map(|k| k.station.clone())),
            RescanSource::Waveforms(w) => v.extend(w.iter().map(|k| k.station.clone())),
        }
    }
    v.sort();
    v.dedup();
    v
}

/// The pool pick of `phase` at the station closest to `p.time`, within `p.tol`.
fn from_pool(pool: &[Pick], p: &Predicted) -> Option<Pick> {
    let mut best: Option<(&Pick, f64)> = None;
    for k in pool {
        if k.phase != p.phase || k.nslc.station_id() != p.station {
            continue;
        }
        let r = (k.time - p.time).abs();
        if r <= p.tol && best.is_none_or(|(_, b)| r < b) {
            best = Some((k, r));
        }
    }
    best.map(|(k, _)| k.clone())
}

/// The highest curve peak in the window, refined by a parabola.
fn from_curves(curves: &[StationCurves], p: &Predicted, cfg: &RescanConfig) -> Option<Pick> {
    let sc = curves.iter().find(|c| c.station == p.station)?;
    let c = &sc.curves;
    let y = match p.phase {
        Phase::P => &c.p,
        Phase::S => &c.s,
    };
    if y.is_empty() || c.rate.is_nan() || c.rate <= 0.0 {
        return None;
    }
    let lo = ((p.time - p.tol - c.start) * c.rate).ceil().max(0.0) as usize;
    let hi = (((p.time + p.tol - c.start) * c.rate).floor().max(-1.0) + 1.0) as usize;
    let hi = hi.min(y.len());
    // The highest local maximum in the window (a maximum at the window's
    // edge on a slope rising out of it is not a peak).
    let finite_or = |i: usize, d: f32| y.get(i).copied().filter(|v| v.is_finite()).unwrap_or(d);
    let (mut bi, mut bv) = (None, f32::NEG_INFINITY);
    for (i, &v) in y.iter().enumerate().take(hi).skip(lo) {
        let left = if i == 0 {
            f32::NEG_INFINITY
        } else {
            finite_or(i - 1, f32::NEG_INFINITY)
        };
        let right = finite_or(i + 1, f32::NEG_INFINITY);
        if v.is_finite() && v >= left && v >= right && v > bv {
            (bi, bv) = (Some(i), v);
        }
    }
    let i = bi?;
    if f64::from(bv) < cfg.min_probability {
        return None;
    }
    // Sub-sample peak by a parabola through the neighbours.
    let mut x = i as f64;
    if i > 0 && i + 1 < y.len() {
        let (a, b, d) = (f64::from(y[i - 1]), f64::from(bv), f64::from(y[i + 1]));
        let den = a - 2.0 * b + d;
        if a.is_finite() && d.is_finite() && den < 0.0 {
            x += (0.5 * (a - d) / den).clamp(-0.5, 0.5);
        }
    }
    // Half width at half maximum as the uncertainty.
    let half = bv / 2.0;
    let mut l = i;
    while l > 0 && y[l - 1].is_finite() && y[l - 1] > half {
        l -= 1;
    }
    let mut r = i;
    while r + 1 < y.len() && y[r + 1].is_finite() && y[r + 1] > half {
        r += 1;
    }
    let prob = f64::from(bv);
    let nslc = match p.phase {
        Phase::P => sc.p_channel.clone(),
        Phase::S => sc.s_channel.clone(),
    };
    Some(Pick {
        nslc,
        phase: p.phase,
        time: c.start + x / c.rate,
        uncertainty: ((r - l + 1) as f64 / 2.0 / c.rate).max(1.0 / c.rate),
        weight: cfg.weight_for(prob),
        polarity: Polarity::Unknown,
        onset: Onset::Emergent,
        source: PickSource::Ml(PhaseNet::MODEL_NAME.to_owned()),
        probability: Some(bv),
        snr: None,
    })
}

fn rms_diff(x: &[f64]) -> f64 {
    if x.len() < 2 {
        return 0.0;
    }
    let s: f64 = x.windows(2).map(|w| (w[1] - w[0]) * (w[1] - w[0])).sum();
    (s / (x.len() - 1) as f64).sqrt()
}

/// Maeda AIC on the vertical within the window (P only).
fn from_waveforms(insts: &[Instrument], p: &Predicted, cfg: &RescanConfig) -> Option<Pick> {
    if p.phase != Phase::P {
        return None;
    }
    let inst = insts.iter().find(|i| i.station == p.station)?;
    let z = &inst.components.z;
    if !(z.rate > 0.0 && z.rate.is_finite()) {
        return None;
    }
    let x: Vec<f64> = z.to_f64();
    let pred = (p.time - z.start) * z.rate;
    if !(pred >= 0.0 && pred < x.len() as f64) {
        return None;
    }
    let win = (p.tol * z.rate).round() as usize;
    let k = repick_aic(&x, z.rate, pred.round() as usize, win)?;
    let w = z.rate.round().max(2.0) as usize;
    let (a, b) = (k.checked_sub(w)?, k + w);
    if b > x.len() {
        return None;
    }
    let (before, after) = (rms_diff(&x[a..k]), rms_diff(&x[k..b]));
    let snr = if before > 0.0 {
        after / before
    } else {
        f64::INFINITY
    };
    if snr.is_nan() || snr < cfg.min_aic_snr {
        return None;
    }
    let weight = if snr >= 4.0 * cfg.min_aic_snr { 2 } else { 3 };
    Some(Pick {
        nslc: z.nslc.clone(),
        phase: Phase::P,
        time: z.start + k as f64 / z.rate,
        uncertainty: qn_core::pick::DEFAULT_WEIGHT_BOUNDS[weight as usize],
        weight,
        polarity: Polarity::Unknown,
        onset: Onset::Emergent,
        source: PickSource::StaLta,
        probability: None,
        snr: snr.is_finite().then_some(snr as f32),
    })
}

/// The arrivals the sources hold near `origin`'s predictions, one per
/// station and phase (the first source that has one wins). With
/// `cfg.reselect` every station is looked at and the result is the new pick
/// list; otherwise station phases `event` already has are skipped and the
/// result is what to add.
pub fn rescan(
    event: &Event,
    origin: &Origin,
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    sources: &[RescanSource],
    cfg: &RescanConfig,
) -> Vec<Pick> {
    let ids = source_stations(sources);
    let mut out = Vec::new();
    for p in predictions(origin, stations, model, &ids, cfg) {
        if !cfg.reselect
            && event
                .picks
                .iter()
                .any(|k| k.phase == p.phase && k.nslc.station_id() == p.station)
        {
            continue;
        }
        let found = sources.iter().find_map(|s| match s {
            RescanSource::Picks(pool) => from_pool(pool, &p),
            RescanSource::Curves(c) => from_curves(c, &p, cfg),
            RescanSource::Waveforms(w) => from_waveforms(w, &p, cfg),
        });
        out.extend(found);
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
}

/// What [`locate_with_rescan`] produced.
#[derive(Clone, Debug, PartialEq)]
pub struct RescanOutcome {
    /// The event with its final picks and origin.
    pub event: Event,
    /// Picks the rescans added (not in the input event).
    pub added: Vec<Pick>,
    /// Rescan-and-relocate rounds done.
    pub passes: usize,
}

fn same_pick(a: &Pick, b: &Pick) -> bool {
    a.nslc == b.nslc && a.phase == b.phase && (a.time - b.time).abs() < 1e-6
}

/// Locates `event`, then rescans every station the sources cover for
/// arrivals near the predicted times and relocates, `cfg.passes` times
/// (gdms-eq's three locations with two rescans), each pass starting from the
/// last solution. A rescan that leaves fewer than `cfg.min_phases` phases,
/// or a relocation that fails, ends the passes with the last good solution.
/// Errors only when the first location fails.
pub fn locate_with_rescan(
    event: &Event,
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    locate_cfg: &LocateConfig,
    start: Option<Hypocenter>,
    sources: &[RescanSource],
    cfg: &RescanConfig,
) -> Result<RescanOutcome> {
    let mut ev = event.clone();
    let mut origin = locate_with_model(&ev, stations, model, locate_cfg, start)?;
    let mut passes = 0;
    for _ in 0..cfg.passes {
        let found = rescan(&ev, &origin, stations, model, sources, cfg);
        let mut trial = ev.clone();
        if cfg.reselect {
            trial.picks = found;
        } else {
            trial.picks.extend(found);
            trial.picks.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        if trial.picks.len() < cfg.min_phases {
            break;
        }
        let start = Some(origin.hypo);
        let Ok(o) = locate_with_model(&trial, stations, model, locate_cfg, start) else {
            break;
        };
        ev = trial;
        origin = o;
        passes += 1;
    }
    let added = ev
        .picks
        .iter()
        .filter(|p| !event.picks.iter().any(|q| same_pick(p, q)))
        .cloned()
        .collect();
    ev.origin = Some(origin);
    Ok(RescanOutcome {
        event: ev,
        added,
        passes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autopick::StationCurves;
    use qn_core::traveltime::Homogeneous;
    use qn_core::{Nslc, Station};
    use qn_picker::Curves;

    fn net() -> StationIndex {
        StationIndex::new(
            [
                (23.5, 121.0),
                (24.0, 121.3),
                (23.8, 121.7),
                (23.2, 121.4),
                (24.3, 120.9),
            ]
            .iter()
            .enumerate()
            .map(|(i, (la, lo))| Station::new("TW", &format!("S{i}"), *la, *lo, 0.0)),
        )
    }

    fn truth() -> Hypocenter {
        Hypocenter {
            time: 1000.0,
            lat: 23.75,
            lon: 121.3,
            depth_km: 10.0,
        }
    }

    fn picks(m: &Homogeneous, idx: &StationIndex) -> Vec<Pick> {
        theoretical_arrivals(m, &truth(), idx)
            .into_iter()
            .map(|a| {
                let sta = a.receiver_id.split('.').nth(1).unwrap().to_owned();
                let cha = if a.phase == Phase::P { "HHZ" } else { "HHN" };
                Pick::manual(Nslc::new("TW", &sta, "", cha), a.phase, a.time)
            })
            .collect()
    }

    #[test]
    fn tolerance_and_observations() {
        let c = RescanConfig::default();
        assert!((c.tolerance(Phase::P, 10.0) - 1.8).abs() < 1e-12);
        assert!((c.tolerance(Phase::S, -5.0) - 2.5).abs() < 1e-12);
        assert_eq!(c.weight_for(0.95), 0);
        assert_eq!(c.weight_for(0.6), 2);
        assert_eq!(c.weight_for(0.2), 3);
        let idx = net();
        let mut p = picks(&Homogeneous::new(6.0, 3.5), &idx);
        p.push(Pick::manual(
            Nslc::new("XX", "NONE", "", "HHZ"),
            Phase::P,
            1.0,
        ));
        let obs = observations(&p, &idx);
        assert_eq!(obs.len(), 10);
        assert_eq!(obs[0].receiver.id, "TW.S0");
        assert_eq!(obs[9].pick_index, 9);
        assert!(obs.iter().all(|o| o.weight == 1.0));
    }

    /// The same arrival read at two stations of one site (0.2 km apart, as
    /// G.INU and PS.INU) or twice at one station is one equation: the
    /// copies within 0.05 s get weight 0, the better-weighted pick keeps
    /// its weight. 0.1 s apart, other phases, other sites stay.
    #[test]
    fn duplicate_equations_of_one_site_count_once() {
        let mut idx = net();
        let s0 = idx
            .get(&qn_core::StationId::new("TW", "S0"))
            .unwrap()
            .clone();
        idx.insert(Station::new("PS", "S0", s0.lat + 0.0018, s0.lon, s0.elev_m));
        let pick = |net: &str, sta: &str, phase, t: f64, weight: u8| {
            let mut p = Pick::manual(Nslc::new(net, sta, "", "HHZ"), phase, t);
            p.weight = weight;
            p
        };
        let p = vec![
            pick("TW", "S0", Phase::P, 10.00, 1), // 0: the copy below is better
            pick("PS", "S0", Phase::P, 10.03, 0), // 1: keeps its weight
            pick("PS", "S0", Phase::S, 15.00, 0), // 2: the only S
            pick("TW", "S1", Phase::P, 12.00, 0), // 3
            pick("TW", "S1", Phase::P, 12.04, 0), // 4: the same pick twice
            pick("TW", "S2", Phase::P, 13.00, 0), // 5
            pick("TW", "S2", Phase::P, 13.10, 0), // 6: 0.1 s apart: stays
        ];
        let w: Vec<f64> = observations(&p, &idx).iter().map(|o| o.weight).collect();
        assert_eq!(w, vec![0.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn locate_and_rescan_a_pool() {
        let m = Homogeneous::new(6.0, 3.5);
        let idx = net();
        let all = picks(&m, &idx);
        let ev = Event {
            picks: all.clone(),
            ..Default::default()
        };
        let o = locate_with_model(&ev, &idx, &m, &LocateConfig::default(), None).unwrap();
        assert!((o.hypo.lat - 23.75).abs() < 1e-3 && (o.hypo.depth_km - 10.0).abs() < 0.05);
        assert_eq!(o.arrivals.len(), 10);
        // An event with S0–S2 only; the pool holds everything plus a far-off pick.
        let mut sparse = ev.clone();
        sparse
            .picks
            .retain(|p| ["S0", "S1", "S2"].contains(&p.nslc.sta.as_str()));
        let mut pool = all.clone();
        let mut stray = pool[6].clone();
        stray.time += 30.0;
        pool.push(stray);
        let found = rescan(
            &sparse,
            &o,
            &idx,
            &m,
            &[RescanSource::Picks(&pool)],
            &RescanConfig::default(),
        );
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(
            found
                .iter()
                .all(|p| ["S3", "S4"].contains(&p.nslc.sta.as_str()))
        );
        let re = RescanConfig {
            reselect: true,
            ..RescanConfig::default()
        };
        assert_eq!(
            rescan(&sparse, &o, &idx, &m, &[RescanSource::Picks(&pool)], &re).len(),
            10
        );
        let out = locate_with_rescan(
            &sparse,
            &idx,
            &m,
            &LocateConfig::default(),
            None,
            &[RescanSource::Picks(&pool)],
            &RescanConfig::default(),
        )
        .unwrap();
        assert_eq!(out.added.len(), 4);
        assert_eq!(out.event.picks.len(), 10);
        // Too few phases after a reselecting rescan: the first location stands.
        let strict = RescanConfig {
            reselect: true,
            min_phases: 20,
            ..RescanConfig::default()
        };
        let out = locate_with_rescan(
            &sparse,
            &idx,
            &m,
            &LocateConfig::default(),
            None,
            &[RescanSource::Picks(&pool)],
            &strict,
        )
        .unwrap();
        assert_eq!(out.passes, 0);
        assert!(out.added.is_empty());
        // A first location that fails is an error.
        assert!(
            locate_with_rescan(
                &Event::default(),
                &idx,
                &m,
                &LocateConfig::default(),
                None,
                &[],
                &strict
            )
            .is_err()
        );
    }

    #[test]
    fn curves_and_waveforms_sources() {
        let m = Homogeneous::new(6.0, 3.5);
        let idx = net();
        let ev = Event {
            picks: picks(&m, &idx),
            ..Default::default()
        };
        let o = locate_with_model(&ev, &idx, &m, &LocateConfig::default(), None).unwrap();
        let tp = ev
            .picks
            .iter()
            .find(|p| p.nslc.sta == "S3" && p.phase == Phase::P)
            .unwrap()
            .time;
        // A curve with a peak 0.2 s after the predicted P and a higher
        // shoulder rising out of the window's far end.
        let start = 990.0;
        let mut p = vec![0.01f32; 4000];
        let k = ((tp + 0.2 - start) * 100.0).round() as usize;
        for (j, v) in [0.2f32, 0.5, 0.6, 0.5, 0.2].iter().enumerate() {
            p[k - 2 + j] = *v;
        }
        let edge = ((tp + 1.6 - start) * 100.0) as usize;
        for (j, v) in p.iter_mut().enumerate().skip(edge).take(100) {
            *v = 0.7 + j as f32 * 1e-4;
        }
        let sc = StationCurves {
            station: StationId::new("TW", "S3"),
            p_channel: Nslc::new("TW", "S3", "", "HHZ"),
            s_channel: Nslc::new("TW", "S3", "", "HHN"),
            curves: Curves {
                start,
                rate: 100.0,
                p,
                s: vec![f32::NAN; 4000],
            },
        };
        let mut sparse = ev.clone();
        sparse.picks.retain(|p| p.nslc.sta != "S3");
        let cfg = RescanConfig::default();
        let found = rescan(
            &sparse,
            &o,
            &idx,
            &m,
            &[RescanSource::Curves(std::slice::from_ref(&sc))],
            &cfg,
        );
        assert_eq!(found.len(), 1, "{found:?}");
        let f = &found[0];
        assert_eq!(f.phase, Phase::P);
        assert!((f.time - (tp + 0.2)).abs() < 0.006, "{}", f.time - tp);
        assert_eq!(f.probability, Some(0.6));
        assert_eq!(f.weight, 2);
        assert!(f.uncertainty > 0.0 && f.uncertainty < 0.05);
        let weak = RescanConfig {
            min_probability: 0.65,
            ..cfg.clone()
        };
        assert!(
            rescan(
                &sparse,
                &o,
                &idx,
                &m,
                &[RescanSource::Curves(std::slice::from_ref(&sc))],
                &weak
            )
            .is_empty()
        );
        // Waveforms: a noisy vertical with an onset at the true P.
        let mut seed = 1u64;
        let z: Vec<f32> = (0..4000)
            .map(|i| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let n = ((seed >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 20.0;
                let t = start + i as f64 / 100.0;
                let s = if t >= tp {
                    2000.0
                        * (-(t - tp) / 2.0).exp()
                        * (std::f64::consts::TAU * 6.0 * (t - tp)).sin()
                } else {
                    0.0
                };
                (n + s) as f32
            })
            .collect();
        let inst = Instrument {
            station: StationId::new("TW", "S3"),
            location: String::new(),
            band: "HH".into(),
            components: qn_picker::ThreeComponent::vertical_only(qn_core::Trace::new(
                Nslc::new("TW", "S3", "", "HHZ"),
                start,
                100.0,
                z,
            )),
            coverage: 1.0,
        };
        let found = rescan(
            &sparse,
            &o,
            &idx,
            &m,
            &[RescanSource::Waveforms(std::slice::from_ref(&inst))],
            &cfg,
        );
        assert_eq!(found.len(), 1, "P only");
        assert!((found[0].time - tp).abs() < 0.05, "{}", found[0].time - tp);
        assert_eq!(found[0].source, PickSource::StaLta);
        // the first source with an answer wins
        let both = rescan(
            &sparse,
            &o,
            &idx,
            &m,
            &[
                RescanSource::Curves(std::slice::from_ref(&sc)),
                RescanSource::Waveforms(std::slice::from_ref(&inst)),
            ],
            &cfg,
        );
        assert_eq!(both.len(), 1);
        assert!(matches!(both[0].source, PickSource::Ml(_)));
    }

    #[test]
    fn circle_radius_matches_gdms_eq_slowness_formula() {
        let model = LayeredModel::new(
            "test-1d",
            vec![
                qn_velocity::Layer::new(0.0, 5.5, 3.18),
                qn_velocity::Layer::new(15.0, 6.8, 3.93),
                qn_velocity::Layer::new(35.0, 8.0, 4.62),
            ],
        )
        .expect("valid layered model");
        let dist = 45.0;
        let depth = 12.0;
        let elev = 0.2;
        assert!((circle_radius(&model, Phase::P, dist, depth, elev, 0.0) - dist).abs() < 1e-12);
        let dtdd_p = model.travel(Phase::P, dist, depth, elev).dtdd;
        let dtdd_s = model.travel(Phase::S, dist, depth, elev).dtdd;
        assert!(dtdd_s > dtdd_p && dtdd_p > 1e-3);
        let r_p = circle_radius(&model, Phase::P, dist, depth, elev, 0.5);
        assert!((r_p - (dist + 0.5 / dtdd_p)).abs() < 1e-12);
        let r_s = circle_radius(&model, Phase::S, dist, depth, elev, -0.4);
        assert!((r_s - (dist - 0.4 / dtdd_s)).abs() < 1e-12);
        // Large negative residual clamps to 0 km; NaN distance returns NaN.
        assert_eq!(
            circle_radius(&model, Phase::P, 2.0, depth, elev, -100.0),
            0.0
        );
        assert!(circle_radius(&model, Phase::P, f64::NAN, depth, elev, 0.0).is_nan());
    }
}
