//! Locating an event's picks, predicted arrivals for display, and gdms-eq's
//! "rescan every station, then relocate" step.
//!
//! [`locate_with_model`] turns an [`Event`]'s picks into the locator's
//! observations (stations from a [`StationIndex`], a-priori weights from the
//! HYPO71 weight codes) and runs `qn_locate`; [`ModelRegistry::locate_event`]
//! does the same with a model chosen by name. [`locate_desk`] is the review
//! desk's: the chosen model where its validity holds the event, up to two
//! models of other regions whose validity does, and a global table
//! ([`locate_regional`]), the solution the picks fit clearly better kept
//! ([`pick_misfit`], [`desk_keep`]).
//!
//! [`rescan`] is gdms-eq's pipeline step (`pipeline.go`, `associate`): after
//! a location, look at every station for an arrival near the time the
//! solution predicts — within `tol + frac × travel time` — so the caller can
//! relocate with what was found. Where gdms-eq looks only in its pool
//! of picks (every PhaseNet pick of the hour, including those below the
//! associator's probability floor), the sources here are either or both of:
//! a pool of picks, and PhaseNet probability curves (the highest peak in the
//! window, however weak).

use std::collections::BTreeMap;

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{
    DepthSource, Epoch, Event, Hypocenter, Onset, Origin, Phase, Pick, PickSource, Polarity,
    StationId,
};
use qn_locate::{LocateConfig, Observation, TheoreticalArrival, observations_from_picks};
use qn_picker::PhaseNet;
use qn_velocity::LayeredModel;
use serde::{Deserialize, Serialize};

use crate::autopick::StationCurves;
use crate::default_depth::DefaultDepthGrid;
use crate::error::{PipelineError, Result};
use crate::magnitude::{MagnitudeTravelTimes, REGIONAL_TT_MAX_KM};
use crate::models::{ModelChoice, ModelRegistry, Validity};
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

/// How far beyond its stations [`regional_start`] looks for a source, km:
/// as far as the associator pairs picks with one
/// ([`crate::assoc::TABLE_MAX_KM`]).
pub const REGIONAL_SEARCH_KM: f64 = crate::assoc::TABLE_MAX_KM;
/// [`regional_start`]'s coarse grid step, degrees.
const REGIONAL_COARSE_DEG: f64 = 0.5;
/// [`regional_start`]'s fine grid step, degrees, within one coarse step of
/// the coarse best.
const REGIONAL_FINE_DEG: f64 = 0.1;
/// [`regional_start`]'s trial depths, km: crust, the global models' Moho
/// (IASP91's and AK135's, 35 km), mantle.
const REGIONAL_DEPTHS_KM: &[f64] = &[10.0, 35.0, 100.0];
/// [`regional_start`]'s residuals count up to this much each, s.
const REGIONAL_CAP_S: f64 = 3.0;

/// Where a regional location should start: the best node of a grid search
/// over the box of `obs`' stations widened by [`REGIONAL_SEARCH_KM`]
/// (0.5°, then 0.1° around the best), at 10, 35 and 100 km, by the
/// weighted L1 misfit of the residuals about their median (each capped at
/// 3 s, an arrival out of `model`'s range counting the cap). The time is
/// that median. `None` without four usable observations.
///
/// A network all on one side of a source 150 km or more away leaves the
/// locator's own starts — the stations' centroid and beside the earliest P
/// — in a minimum among the stations: from there the 2026-12-18 M 7.1 east
/// of Hokkaido (JMA's stations) located 86 km from USGS on 11 of 50 picks.
pub fn regional_start(model: &dyn TravelTimeModel, obs: &[Observation]) -> Option<Hypocenter> {
    let usable: Vec<&Observation> = obs
        .iter()
        .filter(|o| {
            o.weight > 0.0
                && o.time.is_finite()
                && o.receiver.lat.is_finite()
                && o.receiver.lon.is_finite()
        })
        .collect();
    if usable.len() < 4 {
        return None;
    }
    let reach = REGIONAL_SEARCH_KM / qn_core::geo::KM_PER_DEG;
    let (mut la0, mut la1) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut lo0, mut lo1) = (f64::INFINITY, f64::NEG_INFINITY);
    for o in &usable {
        la0 = la0.min(o.receiver.lat);
        la1 = la1.max(o.receiver.lat);
        lo0 = lo0.min(o.receiver.lon);
        lo1 = lo1.max(o.receiver.lon);
    }
    let lat_min = (la0 - reach).max(-89.0);
    let lat_max = (la1 + reach).min(89.0);
    let widest = lat_min.abs().max(lat_max.abs()).to_radians().cos().max(0.1);
    let (mut lon_min, mut lon_max) = (lo0 - reach / widest, lo1 + reach / widest);
    if lon_max - lon_min >= 360.0 {
        (lon_min, lon_max) = (-180.0, 180.0 - REGIONAL_COARSE_DEG);
    }
    let mut residuals = Vec::with_capacity(usable.len());
    let mut misfit = |lat: f64, lon: f64, depth_km: f64| -> (f64, f64) {
        let src = Source {
            lat,
            lon: qn_core::geo::normalize_lon(lon),
            depth_km,
        };
        residuals.clear();
        let mut missing = 0.0;
        for o in &usable {
            match model.travel_time(o.phase, &src, &o.receiver) {
                Some(tt) if tt.time.is_finite() => residuals.push((o.time - tt.time, o.weight)),
                _ => missing += o.weight,
            }
        }
        if residuals.is_empty() {
            return (f64::INFINITY, f64::NAN);
        }
        let mut sorted: Vec<f64> = residuals.iter().map(|r| r.0).collect();
        sorted.sort_by(f64::total_cmp);
        let t0 = sorted[sorted.len() / 2];
        let sum = residuals
            .iter()
            .map(|(r, w)| w * (r - t0).abs().min(REGIONAL_CAP_S))
            .sum::<f64>()
            + missing * REGIONAL_CAP_S;
        (sum, t0)
    };
    let mut search = |lat_a: f64, lat_b: f64, lon_a: f64, lon_b: f64, step: f64| {
        let rows = ((lat_b - lat_a) / step).round().max(0.0) as i64;
        let cols = ((lon_b - lon_a) / step).round().max(0.0) as i64;
        let mut found = (f64::INFINITY, Hypocenter::default());
        for i in 0..=rows {
            let lat = lat_a + i as f64 * step;
            for j in 0..=cols {
                let lon = lon_a + j as f64 * step;
                for &depth_km in REGIONAL_DEPTHS_KM {
                    let (m, t0) = misfit(lat, lon, depth_km);
                    if m < found.0 {
                        found = (
                            m,
                            Hypocenter {
                                time: t0,
                                lat,
                                lon: qn_core::geo::normalize_lon(lon),
                                depth_km,
                            },
                        );
                    }
                }
            }
        }
        found
    };
    let (coarse, c) = search(lat_min, lat_max, lon_min, lon_max, REGIONAL_COARSE_DEG);
    if !coarse.is_finite() {
        return None;
    }
    let d = REGIONAL_COARSE_DEG;
    let (fine, f) = search(
        c.lat - d,
        c.lat + d,
        c.lon - d,
        c.lon + d,
        REGIONAL_FINE_DEG,
    );
    Some(if fine <= coarse { f } else { c })
}

/// A regional location whose nearest used station is farther than this
/// from its epicentre, km, cannot resolve its depth: [`locate_regional`]
/// then holds the depth at the median depth of past earthquakes there
/// ([`crate::default_depth`], [`DepthSource::SeismicityPrior`]), or at
/// [`REGIONAL_FIXED_DEPTH_KM`] where past seismicity gives none
/// ([`DepthSource::Conventional`]).
///
/// A focal depth is constrained by stations at epicentral distances
/// comparable to it, where the travel time still changes with depth faster
/// than with distance; from 100 km out, a shallower focus is traded almost
/// one for one against an earlier origin time and a shifted epicentre, and
/// the free depth wanders wherever the reading errors take it. With JMA's
/// stations for the 2026-12-18 M 7.1 east of Hokkaido (all to one side,
/// the nearest about 170 km away; USGS 80 km, JMA about 40 km deep) the
/// free depth came out at 0.1 or 12.6 km depending on the start, with an
/// ERZ of 31–36 km.
pub const REGIONAL_DEPTH_CONTROL_KM: f64 = 100.0;

/// The conventional default depth, km: 33 km, what catalogues (USGS, ISC)
/// give unconstrained events, near the base of an average continental
/// crust. A regional location whose stations cannot resolve its depth
/// ([`REGIONAL_DEPTH_CONTROL_KM`]) is first held here to find its
/// epicentre, then at the default-depth grid's depth for that epicentre
/// ([`crate::default_depth`]); it stays here only where the grid has
/// nothing ([`DepthSource::Conventional`]). Either way the origin is marked
/// `depth_fixed`: the depth is not reported as solved, and a surface focus
/// the data do not support is not reported either. Holding the depth does
/// not by itself correct the epicentre, which with one-sided stations has
/// its own trade-off against the origin time.
pub const REGIONAL_FIXED_DEPTH_KM: f64 = 33.0;

/// How many times [`locate_regional`] relocates at the default-depth grid's
/// depth: once at the depth of the cell the conventional-depth epicentre
/// is in, and once more if the new epicentre is in a cell with another
/// depth.
pub const DEFAULT_DEPTH_PASSES: usize = 2;

/// Locates `event` in a model for regional and distant earthquakes (a
/// global table, or another region's model, [`locate_desk`]):
/// [`locate_with_model`] with
/// the regional distance window
/// ([`LocateConfig::regional_window`]) from `start` and from
/// [`regional_start`], keeping the solution with the lower truncated
/// misfit ([`qn_locate::Location::misfit`]).
///
/// When that solution's nearest used station (non-zero final weight) is
/// more than [`REGIONAL_DEPTH_CONTROL_KM`] from its epicentre, the depth is
/// not resolvable, and is held (`Origin::depth_fixed` set): the event is
/// located again from the same starts at [`REGIONAL_FIXED_DEPTH_KM`]; the
/// bundled default-depth grid ([`DefaultDepthGrid::load_default`]) is
/// looked up at that epicentre, and where it has a depth the event is
/// located at that depth instead ([`DepthSource::SeismicityPrior`]), again
/// if the new epicentre's cell has another depth, up to
/// [`DEFAULT_DEPTH_PASSES`] times (a pass that fails, or an epicentre the
/// grid has nothing for, keeps the solution before it); where the grid has
/// nothing, the 33 km solution stands ([`DepthSource::Conventional`]). If
/// the 33 km location fails, the free solution is returned. A depth `cfg`
/// already fixes is kept as it is ([`DepthSource::User`]).
pub fn locate_regional(
    event: &Event,
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
) -> Result<Origin> {
    let obs = observations(&event.picks, stations);
    locate_regional_obs(&obs, &obs, model, cfg, start)
}

/// [`locate_regional`] of `obs`, the grid-search start from `grid_obs`.
fn locate_regional_obs(
    obs: &[Observation],
    grid_obs: &[Observation],
    model: &dyn TravelTimeModel,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
) -> Result<Origin> {
    let cfg = LocateConfig {
        regional_window: cfg.distance_taper,
        ..cfg.clone()
    };
    let grid = regional_start(model, grid_obs);
    let free = locate_from_starts(model, obs, &cfg, start, grid)?;
    if cfg.fixed_depth.is_some() || free.dmin_km <= REGIONAL_DEPTH_CONTROL_KM {
        return Ok(free);
    }
    let defaults = DefaultDepthGrid::load_default()
        .inspect_err(|e| log::warn!("no default-depth grid: {e}"))
        .ok();
    Ok(locate_held(model, obs, &cfg, start, grid, defaults).unwrap_or(free))
}

/// [`locate_regional`]'s location with an unresolvable depth: held at
/// [`REGIONAL_FIXED_DEPTH_KM`], then at `defaults`' depth for the epicentre
/// (up to [`DEFAULT_DEPTH_PASSES`] times); errors when the first fails.
fn locate_held(
    model: &dyn TravelTimeModel,
    obs: &[Observation],
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
    grid: Option<Hypocenter>,
    defaults: Option<&DefaultDepthGrid>,
) -> Result<Origin> {
    let held_at = |depth_km: f64, source: DepthSource| {
        let held = LocateConfig {
            fixed_depth: Some(depth_km),
            ..cfg.clone()
        };
        locate_from_starts(model, obs, &held, start, grid).map(|o| Origin {
            depth_source: source,
            ..o
        })
    };
    let origin = held_at(REGIONAL_FIXED_DEPTH_KM, DepthSource::Conventional)?;
    Ok(match defaults {
        Some(defaults) => follow_default_depth(origin, defaults, |depth_km| {
            held_at(depth_km, DepthSource::SeismicityPrior)
        }),
        None => origin,
    })
}

/// `origin` (held at the conventional depth) relocated by `relocate` at
/// `defaults`' depth for its epicentre, then for the new epicentre if that
/// depth differs, up to [`DEFAULT_DEPTH_PASSES`] times; a failed pass or an
/// epicentre the grid has nothing for keeps the origin before it.
fn follow_default_depth(
    mut origin: Origin,
    defaults: &DefaultDepthGrid,
    mut relocate: impl FnMut(f64) -> Result<Origin>,
) -> Origin {
    let mut held = None;
    for _ in 0..DEFAULT_DEPTH_PASSES {
        let Some(d) = defaults.lookup(origin.hypo.lat, origin.hypo.lon) else {
            break;
        };
        if held == Some(d.depth_km) {
            break;
        }
        match relocate(d.depth_km) {
            Ok(o) => origin = o,
            Err(_) => break,
        }
        held = Some(d.depth_km);
    }
    origin
}

/// Arrivals at least this far from the epicentre, km, make a review-desk
/// location global-style ([`locate_desk`]): as far as a regional model
/// times the magnitude windows ([`REGIONAL_TT_MAX_KM`]), and where the
/// guided teleseismic picker takes over from PhaseNet
/// (`qn_picker::guided::MIN_DISTANCE_KM`).
pub const FAR_PICK_KM: f64 = REGIONAL_TT_MAX_KM;

/// Whether `o` is a usable arrival: weighted, timed, its station placed.
fn usable(o: &Observation) -> bool {
    o.weight > 0.0 && o.time.is_finite() && o.receiver.lat.is_finite() && o.receiver.lon.is_finite()
}

/// Where [`far_picks`] measures from: the epicentre of `start`, or,
/// without one, the station of the earliest usable P (where the locator
/// starts).
fn far_centre(obs: &[Observation], start: Option<&Hypocenter>) -> Option<(f64, f64)> {
    start
        .filter(|h| h.lat.is_finite() && h.lon.is_finite())
        .map(|h| (h.lat, h.lon))
        .or_else(|| {
            obs.iter()
                .filter(|o| usable(o) && o.phase == Phase::P)
                .min_by(|a, b| a.time.total_cmp(&b.time))
                .map(|o| (o.receiver.lat, o.receiver.lon))
        })
}

/// Whether (`lat`, `lon`) lies at least [`FAR_PICK_KM`] from `centre`.
fn is_far(centre: (f64, f64), lat: f64, lon: f64) -> bool {
    qn_core::geo::distance_km(centre.0, centre.1, lat, lon) >= FAR_PICK_KM
}

/// How many usable arrivals of `obs` lie at least [`FAR_PICK_KM`] from the
/// epicentre of `start`, or, without one, from the station of the earliest
/// usable P (where the locator starts).
pub fn far_picks(obs: &[Observation], start: Option<&Hypocenter>) -> usize {
    let Some(centre) = far_centre(obs, start) else {
        return 0;
    };
    obs.iter()
        .filter(|o| usable(o) && is_far(centre, o.receiver.lat, o.receiver.lon))
        .count()
}

/// [`picked_positions`] less the stations at least [`FAR_PICK_KM`] from
/// where [`far_picks`] measures: the network a regional model's
/// [`Validity`] is judged on. Teleseismic stations say nothing about which
/// region the event lies in.
pub fn regional_positions(
    event: &Event,
    stations: &StationIndex,
    start: Option<&Hypocenter>,
) -> Vec<(f64, f64)> {
    let obs = observations(&event.picks, stations);
    let positions = picked_positions(event, stations);
    match far_centre(&obs, start) {
        Some(centre) => positions
            .into_iter()
            .filter(|&(lat, lon)| !is_far(centre, lat, lon))
            .collect(),
        None => positions,
    }
}

/// [`qn_locate::locate_detailed`] from `start` and, when there is one, from
/// `grid`, keeping the solution with the lower truncated misfit.
fn locate_from_starts(
    model: &dyn TravelTimeModel,
    obs: &[Observation],
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
    grid: Option<Hypocenter>,
) -> Result<Origin> {
    let given = qn_locate::locate_detailed(model, obs, start, cfg);
    let Some(grid) = grid else {
        return Ok(given?.origin);
    };
    let searched = qn_locate::locate_detailed(model, obs, Some(grid), cfg);
    match (given, searched) {
        (Ok(a), Ok(b)) => Ok(if b.misfit < a.misfit { b } else { a }.origin),
        (Ok(a), Err(_)) => Ok(a.origin),
        (Err(_), Ok(b)) => Ok(b.origin),
        (Err(e), Err(_)) => Err(e.into()),
    }
}

/// Each residual counts up to this much in [`pick_misfit`], s: an arrival
/// read wrong, or one a model cannot fit, weighs as much as a poor one and
/// no more.
pub const MISFIT_CAP_S: f64 = 3.0;

/// [`locate_desk`] keeps the global solution only when its misfit is below
/// this fraction of the regional result's (the chosen model's, or the other
/// region's that replaced it): where a regional model applies it is the
/// better one, and a near tie must not flip the model from one locate to
/// the next.
pub const GLOBAL_MISFIT_RATIO: f64 = 0.9;

/// [`locate_desk`] keeps another region's solution in place of the chosen
/// model's only when its misfit is below this fraction of the chosen one's:
/// the user's choice stands unless another region's model fits clearly
/// better, and a near tie must not flip the model from one locate to the
/// next.
pub const OTHER_REGION_MISFIT_RATIO: f64 = 0.9;

/// How well `hypo` in `model` fits `obs`, s: `sqrt(mean(min(r², c²)))` over
/// every observation with a non-zero a-priori weight and a finite time,
/// where `r` is its residual (observed − origin time − `model`'s travel
/// time) and `c` is [`MISFIT_CAP_S`]; an arrival `model` cannot time
/// counts `c`. Unweighted, so two models' solutions of the same picks are
/// compared over the same arrivals — unlike the locators' own RMS, which
/// each takes over the arrivals its distance window and residual cuts
/// keep. `None` without such observations or for a non-finite `hypo`.
pub fn pick_misfit(
    model: &dyn TravelTimeModel,
    obs: &[Observation],
    hypo: &Hypocenter,
) -> Option<f64> {
    if ![hypo.time, hypo.lat, hypo.lon, hypo.depth_km]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }
    let src = Source {
        lat: hypo.lat,
        lon: hypo.lon,
        depth_km: hypo.depth_km,
    };
    let cap2 = MISFIT_CAP_S * MISFIT_CAP_S;
    let (mut sum, mut n) = (0.0, 0usize);
    for o in obs.iter().filter(|o| o.weight > 0.0 && o.time.is_finite()) {
        let r2 = match model.travel_time(o.phase, &src, &o.receiver) {
            Some(tt) if tt.time.is_finite() => {
                let r = o.time - hypo.time - tt.time;
                (r * r).min(cap2)
            }
            _ => cap2,
        };
        sum += r2;
        n += 1;
    }
    (n > 0).then(|| (sum / n as f64).sqrt())
}

/// Whose solution the review desk kept ([`locate_desk`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// The chosen model's.
    Chosen,
    /// The model of another region at this index of [`DeskModels::others`].
    Other(usize),
    /// The global table's.
    Global,
}

/// The regional result the review desk weighs the global table against
/// ([`desk_keep`]), from each candidate's misfit ([`pick_misfit`]; `None`:
/// not tried, or its locate failed): the chosen model's solution, unless
/// the best of `others` (the lowest misfit, the first of equals) is below
/// [`OTHER_REGION_MISFIT_RATIO`] times its misfit or the chosen model has
/// none — then that best other. With its misfit; `None` when no regional
/// candidate has a solution.
pub fn regional_keep(chosen: Option<f64>, others: &[Option<f64>]) -> Option<(Kept, f64)> {
    let best = others
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.map(|m| (i, m)))
        .fold(None, |best: Option<(usize, f64)>, (i, m)| match best {
            Some((_, b)) if b <= m => best,
            _ => Some((i, m)),
        });
    match (chosen, best) {
        (Some(c), Some((i, o))) if o < OTHER_REGION_MISFIT_RATIO * c => Some((Kept::Other(i), o)),
        (Some(c), _) => Some((Kept::Chosen, c)),
        (None, Some((i, o))) => Some((Kept::Other(i), o)),
        (None, None) => None,
    }
}

/// Which solution the review desk keeps, from each candidate's misfit
/// ([`pick_misfit`]; `None`: not tried, or its locate failed): the regional
/// result ([`regional_keep`]), unless the global table's misfit is below
/// [`GLOBAL_MISFIT_RATIO`] times its own, or there is none. `None` when no
/// candidate has a solution.
pub fn desk_keep(chosen: Option<f64>, others: &[Option<f64>], global: Option<f64>) -> Option<Kept> {
    match (regional_keep(chosen, others), global) {
        (Some((_, r)), Some(g)) if g < GLOBAL_MISFIT_RATIO * r => Some(Kept::Global),
        (Some((kept, _)), _) => Some(kept),
        (None, Some(_)) => Some(Kept::Global),
        (None, None) => None,
    }
}

/// The models the review desk locates in ([`locate_desk`]).
#[derive(Clone, Copy)]
pub struct DeskModels<'a> {
    /// The chosen model.
    pub chosen: &'a dyn TravelTimeModel,
    /// Where it holds; `None`: everywhere.
    pub validity: Option<&'a Validity>,
    /// Models of other regions whose validity holds the event
    /// ([`crate::models::other_region_models`]); the caller checks it.
    pub others: &'a [&'a dyn TravelTimeModel],
    /// The global table.
    pub global: &'a dyn TravelTimeModel,
}

/// The review desk's location ([`locate_desk`]): the solution kept, whose
/// it is, and how well each candidate's fit the picks.
#[derive(Clone, Debug, PartialEq)]
pub struct DeskLocation {
    /// The solution kept.
    pub origin: Origin,
    /// Whose solution `origin` is.
    pub kept: Kept,
    /// The chosen model was no candidate: the event lies outside its
    /// [`Validity`] ([`Validity::leaves`]).
    pub outside: bool,
    /// The chosen model's solution's [`pick_misfit`], s; `None` when that
    /// locate failed or was not tried ([`Self::outside`]).
    pub chosen_misfit: Option<f64>,
    /// Each other region's model's solution's [`pick_misfit`], s, in the
    /// order of [`DeskModels::others`]; `None` for a failed locate.
    pub other_misfits: Vec<Option<f64>>,
    /// The global table's solution's [`pick_misfit`], s; `None` when that
    /// locate failed or was not tried.
    pub global_misfit: Option<f64>,
    /// The weighted arrivals at least [`FAR_PICK_KM`] away ([`far_picks`]):
    /// when some, the location was global-style ([`locate_desk`]) and a
    /// regional solution's model was that model within [`FAR_PICK_KM`] and
    /// the global table beyond.
    pub far_picks: usize,
}

impl DeskLocation {
    /// `origin`, the chosen model's, with nothing else tried.
    pub fn chosen_only(origin: Origin) -> Self {
        Self {
            origin,
            kept: Kept::Chosen,
            outside: false,
            chosen_misfit: None,
            other_misfits: Vec::new(),
            global_misfit: None,
            far_picks: 0,
        }
    }

    /// Whether the global table's solution was kept.
    pub fn global(&self) -> bool {
        self.kept == Kept::Global
    }

    /// The kept solution's [`pick_misfit`], s.
    pub fn kept_misfit(&self) -> Option<f64> {
        match self.kept {
            Kept::Chosen => self.chosen_misfit,
            Kept::Other(i) => self.other_misfits.get(i).copied().flatten(),
            Kept::Global => self.global_misfit,
        }
    }

    /// The regional result the global table's solution was weighed
    /// against ([`regional_keep`]), with its misfit, s.
    pub fn regional(&self) -> Option<(Kept, f64)> {
        regional_keep(self.chosen_misfit, &self.other_misfits)
    }
}

/// The positions (latitude, longitude) of the stations `event`'s picks are
/// on, once each, as far as `stations` knows them.
pub fn picked_positions(event: &Event, stations: &StationIndex) -> Vec<(f64, f64)> {
    let mut seen = std::collections::BTreeSet::new();
    event
        .picks
        .iter()
        .map(|p| p.nslc.station_id())
        .filter(|id| seen.insert(id.clone()))
        .filter_map(|id| stations.get(&id).map(|s| (s.lat, s.lon)))
        .collect()
}

/// A scoped thread's result; its panic goes on.
fn joined<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    handle
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The review desk's locate of `event` in `models`, every candidate at
/// once on a thread of its own:
///
/// - the chosen model, with [`locate_with_model`] from `start` (as the
///   desk always has) — unless the event lies outside its validity
///   ([`Validity::leaves`] over [`regional_positions`] and `start`; `None`:
///   the model holds everywhere): a regional model is not applied where it
///   does not describe the Earth, however well it fits;
/// - each model of another region ([`DeskModels::others`]), with
///   [`locate_regional`]: the event may lie anywhere relative to `start`
///   (a solution in the chosen model, or a monitor's), so a grid-search
///   start, the regional distance window, an unresolvable depth held;
/// - the global table, with [`locate_regional`] too.
///
/// Every solution is scored on the same footing, [`pick_misfit`] over every
/// pick of the event with a non-zero a-priori weight in that solution's
/// own model, and [`desk_keep`] decides: another region's model replaces
/// the chosen one only when its misfit is below
/// [`OTHER_REGION_MISFIT_RATIO`] times the chosen one's (or the chosen
/// model has no solution), the global table's replaces the regional result
/// only when below [`GLOBAL_MISFIT_RATIO`] times its misfit (or there is
/// none). When every locate fails, errors with the chosen model's error,
/// or else the first other region's, or else the global table's.
///
/// With arrivals at least [`FAR_PICK_KM`] away ([`far_picks`]: teleseismic
/// P, where the far stations constrain the epicentre) the location is
/// global-style for every candidate: no HYPO71 distance taper
/// ([`LocateConfig::distance_taper`] off, so no regional window either),
/// each arrival weighted by its pick alone; each regional model times the
/// stations within [`FAR_PICK_KM`] and the global table those beyond
/// ([`MagnitudeTravelTimes`]), in its locate and in its misfit, so every
/// candidate scores the same arrivals; the grid-search start reads the
/// arrivals within [`FAR_PICK_KM`]. A regional solution keeps its regional
/// model's name. Without such arrivals nothing changes.
pub fn locate_desk(
    event: &Event,
    stations: &StationIndex,
    models: &DeskModels<'_>,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
) -> Result<DeskLocation> {
    locate_desk_as(event, stations, models, cfg, start, None)
}

/// [`locate_desk`] for an earthquake beyond its stations (the automatic
/// association's out-of-network candidates): the chosen model too is
/// located with [`locate_regional`] (the regional window, an unresolvable
/// depth held at the default-depth grid's depth or
/// [`REGIONAL_FIXED_DEPTH_KM`]), as the other regions'
/// models and the global table are, so that no solution's free depth
/// trades off against a one-sided network's origin time. With `search`
/// each model also starts from its grid search ([`regional_start`]);
/// without, from `start` alone (a refinement of an earlier solution). The
/// rest is [`locate_desk`]'s.
pub fn locate_beyond(
    event: &Event,
    stations: &StationIndex,
    models: &DeskModels<'_>,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
    search: bool,
) -> Result<DeskLocation> {
    locate_desk_as(event, stations, models, cfg, start, Some(search))
}

/// [`locate_desk`], or with `beyond` [`locate_beyond`] (the chosen model
/// located as the others are; with `Some(false)`, no grid-search starts).
fn locate_desk_as(
    event: &Event,
    stations: &StationIndex,
    models: &DeskModels<'_>,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
    beyond: Option<bool>,
) -> Result<DeskLocation> {
    let chosen_regional = beyond.is_some();
    let grid = beyond != Some(false);
    let obs = observations(&event.picks, stations);
    let far = far_picks(&obs, start.as_ref());
    if far == 0 {
        let grid_obs: &[Observation] = if grid { &obs } else { &[] };
        return locate_desk_with(
            event,
            stations,
            models,
            cfg,
            start,
            (&obs, grid_obs),
            0,
            chosen_regional,
        );
    }
    let centre = far_centre(&obs, start.as_ref());
    let near: Vec<Observation> = obs
        .iter()
        .filter(|o| centre.is_some_and(|c| !is_far(c, o.receiver.lat, o.receiver.lon)))
        .cloned()
        .collect();
    let cfg = LocateConfig {
        distance_taper: false,
        regional_window: false,
        ..cfg.clone()
    };
    let chosen = MagnitudeTravelTimes::new(Some(models.chosen), Some(models.global), false);
    let others: Vec<MagnitudeTravelTimes> = models
        .others
        .iter()
        .map(|&m| MagnitudeTravelTimes::new(Some(m), Some(models.global), false))
        .collect();
    let other_refs: Vec<&dyn TravelTimeModel> =
        others.iter().map(|m| m as &dyn TravelTimeModel).collect();
    let mixed = DeskModels {
        chosen: &chosen,
        validity: models.validity,
        others: &other_refs,
        global: models.global,
    };
    let mut desk = locate_desk_with(
        event,
        stations,
        &mixed,
        &cfg,
        start,
        (&obs, if grid { &near } else { &[] }),
        far,
        chosen_regional,
    )?;
    desk.origin.velocity_model = match desk.kept {
        Kept::Chosen => models.chosen.name().to_string(),
        Kept::Other(i) => models
            .others
            .get(i)
            .map_or_else(String::new, |m| m.name().to_string()),
        Kept::Global => models.global.name().to_string(),
    };
    Ok(desk)
}

/// [`locate_desk`] in `models` with `cfg`, `obs` the event's arrivals and
/// `grid_obs` those the grid-search starts read; `far_picks` is recorded.
/// With `chosen_regional` the chosen model is located with
/// [`locate_regional`] ([`locate_beyond`]).
#[allow(clippy::too_many_arguments)]
fn locate_desk_with(
    event: &Event,
    stations: &StationIndex,
    models: &DeskModels<'_>,
    cfg: &LocateConfig,
    start: Option<Hypocenter>,
    (obs, grid_obs): (&[Observation], &[Observation]),
    far_picks: usize,
    chosen_regional: bool,
) -> Result<DeskLocation> {
    // A solution without a misfit (it cannot happen: a locate needs
    // weighted picks) loses to any scored one.
    let score = |model: &dyn TravelTimeModel, origin: &Result<Origin>| {
        origin
            .as_ref()
            .ok()
            .map(|o| pick_misfit(model, obs, &o.hypo).unwrap_or(f64::INFINITY))
    };
    let outside = models.validity.is_some_and(|v| {
        v.leaves(
            &regional_positions(event, stations, start.as_ref()),
            start.map(|h| (h.lat, h.lon)),
        )
    });
    let (chosen, others, global) = std::thread::scope(|scope| {
        let global = scope.spawn(|| locate_regional_obs(obs, grid_obs, models.global, cfg, start));
        let others: Vec<_> = models
            .others
            .iter()
            .map(|&model| {
                scope.spawn(move || locate_regional_obs(obs, grid_obs, model, cfg, start))
            })
            .collect();
        let chosen = (!outside).then(|| {
            if chosen_regional {
                locate_regional_obs(obs, grid_obs, models.chosen, cfg, start)
            } else {
                qn_locate::locate(models.chosen, obs, start, cfg).map_err(PipelineError::from)
            }
        });
        let others: Vec<Result<Origin>> = others.into_iter().map(joined).collect();
        (chosen, others, joined(global))
    });
    let chosen_misfit = chosen.as_ref().and_then(|o| score(models.chosen, o));
    let other_misfits: Vec<Option<f64>> = models
        .others
        .iter()
        .zip(&others)
        .map(|(&model, origin)| score(model, origin))
        .collect();
    let global_misfit = score(models.global, &global);
    let kept = desk_keep(chosen_misfit, &other_misfits, global_misfit);
    let origin = match kept {
        Some(Kept::Chosen) => chosen.and_then(Result::ok),
        Some(Kept::Other(i)) => others.into_iter().nth(i).and_then(Result::ok),
        Some(Kept::Global) => global.ok(),
        None => {
            return Err(match chosen {
                Some(Err(e)) => e,
                _ => match others.into_iter().find_map(Result::err) {
                    Some(e) => e,
                    None => match global {
                        Err(e) => e,
                        Ok(_) => PipelineError::InvalidInput("no model located the event".into()),
                    },
                },
            });
        }
    };
    let (Some(origin), Some(kept)) = (origin, kept) else {
        return Err(PipelineError::InvalidInput(
            "the kept solution is missing".into(),
        ));
    };
    Ok(DeskLocation {
        origin,
        kept,
        outside,
        chosen_misfit,
        other_misfits,
        global_misfit,
        far_picks,
    })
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
        });
        out.extend(found);
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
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
    }

    #[test]
    fn curves_and_pool_sources() {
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
        // The first source with an answer wins.
        let pool = vec![Pick::manual(Nslc::new("TW", "S3", "", "HHZ"), Phase::P, tp)];
        let both = rescan(
            &sparse,
            &o,
            &idx,
            &m,
            &[
                RescanSource::Curves(std::slice::from_ref(&sc)),
                RescanSource::Picks(&pool),
            ],
            &cfg,
        );
        assert_eq!(both.len(), 1);
        assert!(matches!(both[0].source, PickSource::Ml(_)));
        let both = rescan(
            &sparse,
            &o,
            &idx,
            &m,
            &[
                RescanSource::Picks(&pool),
                RescanSource::Curves(std::slice::from_ref(&sc)),
            ],
            &cfg,
        );
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].source, PickSource::Manual);
        assert_eq!(both[0].time, tp);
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

    /// The bundled IASP91 table (`assets/traveltime/global`).
    fn iasp91() -> qn_velocity::GlobalTravelTimes {
        global_table("iasp91")
    }

    /// The bundled global table `id` (`assets/traveltime/global`).
    fn global_table(id: &str) -> qn_velocity::GlobalTravelTimes {
        bundled(id).load_table(&velocity_dir()).unwrap()
    }

    fn bundled(id: &str) -> qn_velocity::BundledModel {
        qn_velocity::BundledModel::get(id).expect("in the travel-time catalogue")
    }

    fn velocity_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
    }

    /// East of Hokkaido, the centre of a default-depth grid cell (43.5–44° N,
    /// 147.5–148° E; 48.6 km): a one-sided network's epicentre stays in it.
    const EAST_OF_HOKKAIDO: (f64, f64) = (43.75, 147.75);

    /// The open central Pacific, where the default-depth grid has nothing.
    const OPEN_PACIFIC: (f64, f64) = (10.0, -150.0);

    /// A source east of Hokkaido ([`EAST_OF_HOKKAIDO`]) at `depth_km` and 24
    /// stations `near_km`–`far_km` west and south-west of it, on land only
    /// (as JMA's network sees the 2026-12-18 M 7.1), with their IASP91 P
    /// (and, on every fourth, S) times plus `noise(i)` s.
    fn regional_net(
        model: &dyn TravelTimeModel,
        depth_km: f64,
        range_km: (f64, f64),
        noise: impl Fn(usize) -> f64,
    ) -> (Hypocenter, StationIndex, Event) {
        regional_net_at(model, EAST_OF_HOKKAIDO, depth_km, range_km, noise)
    }

    /// [`regional_net`] with the source at `(lat, lon)`.
    fn regional_net_at(
        model: &dyn TravelTimeModel,
        (lat, lon): (f64, f64),
        depth_km: f64,
        (near_km, far_km): (f64, f64),
        noise: impl Fn(usize) -> f64,
    ) -> (Hypocenter, StationIndex, Event) {
        let truth = Hypocenter {
            time: 1000.0,
            lat,
            lon,
            depth_km,
        };
        let mut stations = Vec::new();
        for i in 0..24 {
            let az = 200.0 + 80.0 * ((i * 7) % 24) as f64 / 23.0;
            let d = near_km + (far_km - near_km) * i as f64 / 23.0;
            let (lat, lon) = qn_core::geo::destination(truth.lat, truth.lon, az, d);
            stations.push(Station::new("JP", &format!("R{i:02}"), lat, lon, 0.0));
        }
        let idx = StationIndex::new(stations);
        let picks: Vec<Pick> = theoretical_arrivals(model, &truth, &idx)
            .into_iter()
            .filter_map(|a| {
                let sta = a.receiver_id.split('.').nth(1).unwrap().to_owned();
                let i: usize = sta[1..].parse().unwrap();
                if a.phase == Phase::S && !i.is_multiple_of(4) {
                    return None;
                }
                let cha = if a.phase == Phase::P { "HNZ" } else { "HNN" };
                Some(Pick::manual(
                    Nslc::new("JP", &sta, "", cha),
                    a.phase,
                    a.time + noise(i),
                ))
            })
            .collect();
        let event = Event {
            picks,
            ..Default::default()
        };
        (truth, idx, event)
    }

    /// [`regional_net`] at 40 km with stations 170–800 km away.
    fn regional(
        model: &dyn TravelTimeModel,
        noise: impl Fn(usize) -> f64,
    ) -> (Hypocenter, StationIndex, Event) {
        regional_net(model, 40.0, (170.0, 800.0), noise)
    }

    fn off_km(h: &Hypocenter, truth: &Hypocenter) -> f64 {
        qn_core::geo::distance_km(h.lat, h.lon, truth.lat, truth.lon)
    }

    #[test]
    fn regional_start_finds_the_source_side() {
        let table = iasp91();
        let (truth, idx, event) = regional(&table, |_| 0.0);
        let obs = observations(&event.picks, &idx);
        let start = regional_start(&table, &obs).unwrap();
        // Within a fine step and the depth grid's spacing; the time is the
        // median residual there.
        assert!(off_km(&start, &truth) < 15.0, "{start:?}");
        assert!(REGIONAL_DEPTHS_KM.contains(&start.depth_km), "{start:?}");
        assert!((start.time - truth.time).abs() < 5.0, "{start:?}");
        // Too few usable observations: none.
        let mut few = obs.clone();
        for o in few.iter_mut().skip(3) {
            o.weight = 0.0;
        }
        assert_eq!(regional_start(&table, &few), None);
        assert_eq!(regional_start(&table, &[]), None);
    }

    /// The bundled default depth at `(lat, lon)`.
    fn default_depth_at((lat, lon): (f64, f64)) -> Option<f64> {
        let grid = DefaultDepthGrid::load_default().unwrap();
        grid.lookup(lat, lon).map(|d| d.depth_km)
    }

    #[test]
    fn locate_regional_finds_a_one_sided_source_from_any_start() {
        let table = iasp91();
        let cfg = LocateConfig::default();
        // Exact times from a source at the depth a network this far away is
        // held at (the default depth there): the source itself, whatever the
        // start.
        let held = default_depth_at(EAST_OF_HOKKAIDO).unwrap();
        let (truth, idx, event) = regional_net(&table, held, (170.0, 800.0), |_| 0.0);
        let among = Hypocenter {
            lat: 42.0,
            lon: 141.0,
            depth_km: 10.0,
            time: 0.0,
        };
        // The locator's own starts (the stations' centroid, beside the
        // earliest P) stay in a minimum among the stations on a few
        // arrivals.
        let plain = locate_with_model(&event, &idx, &table, &cfg, None).unwrap();
        assert!(off_km(&plain.hypo, &truth) > 100.0, "{:?}", plain.hypo);
        assert!(plain.arrivals.iter().filter(|a| a.used).count() < 15);
        for start in [None, Some(among), Some(truth)] {
            let o = locate_regional(&event, &idx, &table, &cfg, start).unwrap();
            assert!(off_km(&o.hypo, &truth) < 1.0, "{start:?}: {:?}", o.hypo);
            assert!(o.depth_fixed, "{:?}", o.hypo);
            assert_eq!(o.depth_source, DepthSource::SeismicityPrior);
            assert_eq!(o.hypo.depth_km, truth.depth_km);
            assert!((o.hypo.time - truth.time).abs() < 0.3, "{:?}", o.hypo);
            assert_eq!(o.velocity_model, "IASP91");
            // Every arrival in the distance window (none beyond 3 × XNEAR).
            assert_eq!(o.arrivals.iter().filter(|a| a.used).count(), 30);
        }
        // ±0.5 s of reading error: still near the source, on every arrival.
        let jitter = |i: usize| 0.5 * ((i * 37 % 11) as f64 / 5.0 - 1.0);
        let (truth, idx, event) = regional_net(&table, held, (170.0, 800.0), jitter);
        let o = locate_regional(&event, &idx, &table, &cfg, Some(among)).unwrap();
        assert!(off_km(&o.hypo, &truth) < 15.0, "{:?}", o.hypo);
        assert!(o.arrivals.iter().filter(|a| a.used).count() >= 28, "{o:?}");
        // Too few picks is the locator's error.
        let mut sparse = event.clone();
        sparse.picks.truncate(3);
        assert!(locate_regional(&sparse, &idx, &table, &cfg, None).is_err());
    }

    #[test]
    fn locate_regional_holds_an_unresolvable_depth_at_the_default_depth() {
        let table = iasp91();
        let cfg = LocateConfig::default();
        // Every station 150–700 km away on one side of a 40 km source under
        // a gridded cell: the depth is held at the cell's median depth
        // (48.6 km), and the epicentre stays near the source.
        let (truth, idx, event) = regional_net(&table, 40.0, (150.0, 700.0), |_| 0.0);
        let prior = default_depth_at(EAST_OF_HOKKAIDO).unwrap();
        assert_eq!(prior, 48.6);
        let free_cfg = LocateConfig {
            regional_window: true,
            ..cfg.clone()
        };
        let free = locate_with_model(&event, &idx, &table, &free_cfg, Some(truth)).unwrap();
        assert!(free.dmin_km > REGIONAL_DEPTH_CONTROL_KM, "{free:?}");
        assert_eq!(free.depth_source, DepthSource::Free);
        for start in [None, Some(truth)] {
            let o = locate_regional(&event, &idx, &table, &cfg, start).unwrap();
            assert!(o.depth_fixed, "{:?}", o.hypo);
            assert_eq!(o.depth_source, DepthSource::SeismicityPrior);
            assert_eq!(o.hypo.depth_km, prior);
            assert!(off_km(&o.hypo, &truth) < 3.0, "{start:?}: {:?}", o.hypo);
            assert!(o.dmin_km > REGIONAL_DEPTH_CONTROL_KM, "{o:?}");
            assert_eq!(o.velocity_model, "IASP91");
        }
        // A depth the caller fixes is kept.
        let mine = LocateConfig {
            fixed_depth: Some(60.0),
            ..cfg.clone()
        };
        let o = locate_regional(&event, &idx, &table, &mine, None).unwrap();
        assert!(o.depth_fixed);
        assert_eq!(o.depth_source, DepthSource::User);
        assert_eq!(o.hypo.depth_km, 60.0);
    }

    #[test]
    fn locate_regional_holds_33_km_where_the_grid_has_nothing() {
        let table = iasp91();
        let cfg = LocateConfig::default();
        assert_eq!(default_depth_at(OPEN_PACIFIC), None);
        // Exact times from a source at 33 km: found where it is.
        let (truth, idx, event) = regional_net_at(
            &table,
            OPEN_PACIFIC,
            REGIONAL_FIXED_DEPTH_KM,
            (150.0, 700.0),
            |_| 0.0,
        );
        for start in [None, Some(truth)] {
            let o = locate_regional(&event, &idx, &table, &cfg, start).unwrap();
            assert!(o.depth_fixed, "{:?}", o.hypo);
            assert_eq!(o.depth_source, DepthSource::Conventional);
            assert_eq!(o.hypo.depth_km, REGIONAL_FIXED_DEPTH_KM);
            assert!(off_km(&o.hypo, &truth) < 1.0, "{start:?}: {:?}", o.hypo);
        }
    }

    /// The default-depth passes: the conventional epicentre's cell gives
    /// the depth; a second pass follows the epicentre into a cell with
    /// another depth, and no third; an epicentre that stays, leaves the
    /// grid or fails to relocate ends the passes.
    #[test]
    fn default_depth_passes_follow_the_epicentre() {
        use crate::default_depth::GridRow;
        let row = |lat_center, depth_km| GridRow {
            lat_center,
            lon_center: 20.25,
            depth_km,
            n: 20,
            iqr_km: 10.0,
        };
        // Cells one above the other: 50, 70 and 90 km deep.
        let grid =
            DefaultDepthGrid::from_rows([row(10.25, 50.0), row(10.75, 70.0), row(11.25, 90.0)])
                .unwrap();
        let at = |lat, depth_km, source| Origin {
            hypo: Hypocenter {
                lat,
                lon: 20.25,
                depth_km,
                time: 0.0,
            },
            depth_fixed: true,
            depth_source: source,
            ..Default::default()
        };
        let first = at(10.25, REGIONAL_FIXED_DEPTH_KM, DepthSource::Conventional);
        let run = |moves: &dyn Fn(f64) -> Option<f64>| {
            let mut calls = Vec::new();
            let o = follow_default_depth(first.clone(), &grid, |d| {
                calls.push(d);
                moves(d)
                    .map(|lat| at(lat, d, DepthSource::SeismicityPrior))
                    .ok_or_else(|| PipelineError::InvalidInput("no solution".into()))
            });
            (o, calls)
        };
        // Each depth moves the epicentre one cell north: two passes.
        let (o, calls) = run(&|d| Some(if d == 50.0 { 10.75 } else { 11.25 }));
        assert_eq!(calls, [50.0, 70.0]);
        assert_eq!((o.hypo.lat, o.hypo.depth_km), (11.25, 70.0));
        assert_eq!(o.depth_source, DepthSource::SeismicityPrior);
        // The epicentre stays in its cell: one pass.
        let (o, calls) = run(&|_| Some(10.3));
        assert_eq!((calls, o.hypo.depth_km), (vec![50.0], 50.0));
        // It leaves the grid: the first pass's solution stands.
        let (o, calls) = run(&|_| Some(30.0));
        assert_eq!((calls, o.hypo.depth_km), (vec![50.0], 50.0));
        // The first pass fails: the conventional solution stands.
        let (o, calls) = run(&|_| None);
        assert_eq!((calls, o), (vec![50.0], first.clone()));
        // An epicentre the grid has nothing for: no pass.
        let outside = at(-30.0, REGIONAL_FIXED_DEPTH_KM, DepthSource::Conventional);
        let o = follow_default_depth(outside.clone(), &grid, |_| unreachable!());
        assert_eq!(o, outside);
    }

    /// [`locate_held`] on a synthetic grid: the source's cell gives the depth
    /// and the source is found; no grid, or nothing near, keeps 33 km.
    #[test]
    fn locate_held_takes_the_depth_of_the_epicentres_cell() {
        use crate::default_depth::GridRow;
        let table = iasp91();
        let cfg = LocateConfig {
            regional_window: true,
            ..LocateConfig::default()
        };
        let (truth, idx, event) = regional_net(&table, 60.0, (150.0, 700.0), |_| 0.0);
        let obs = observations(&event.picks, &idx);
        let held = |grid: Option<&DefaultDepthGrid>| {
            locate_held(&table, &obs, &cfg, Some(truth), None, grid).unwrap()
        };
        let row = |depth_km| GridRow {
            lat_center: EAST_OF_HOKKAIDO.0,
            lon_center: EAST_OF_HOKKAIDO.1,
            depth_km,
            n: 20,
            iqr_km: 10.0,
        };
        let conventional = held(None);
        assert_eq!(conventional.hypo.depth_km, REGIONAL_FIXED_DEPTH_KM);
        assert_eq!(conventional.depth_source, DepthSource::Conventional);
        let grid = DefaultDepthGrid::from_rows([row(60.0)]).unwrap();
        let o = held(Some(&grid));
        assert_eq!(
            (o.hypo.depth_km, o.depth_source),
            (60.0, DepthSource::SeismicityPrior)
        );
        assert!(off_km(&o.hypo, &truth) < 0.5, "{:?}", o.hypo);
        assert!(o.depth_fixed);
        // Nothing in the grid near the source: 33 km.
        let far = DefaultDepthGrid::from_rows([GridRow {
            lat_center: 10.25,
            ..row(60.0)
        }])
        .unwrap();
        assert_eq!(held(Some(&far)), conventional);
    }

    #[test]
    fn locate_regional_keeps_a_resolvable_depth_free() {
        let table = iasp91();
        let cfg = LocateConfig::default();
        // The nearest station 50 km from the source: the depth is free and
        // found.
        let (truth, idx, event) = regional_net(&table, 40.0, (50.0, 700.0), |_| 0.0);
        for start in [None, Some(truth)] {
            let o = locate_regional(&event, &idx, &table, &cfg, start).unwrap();
            assert!(!o.depth_fixed, "{:?}", o.hypo);
            assert_eq!(o.depth_source, DepthSource::Free);
            assert!(o.dmin_km <= REGIONAL_DEPTH_CONTROL_KM, "{o:?}");
            assert!(off_km(&o.hypo, &truth) < 1.0, "{:?}", o.hypo);
            assert!(
                (o.hypo.depth_km - truth.depth_km).abs() < 2.0,
                "{:?}",
                o.hypo
            );
        }
    }

    /// `inner` without times to the receiver `far`.
    struct Blind<'a> {
        inner: &'a dyn TravelTimeModel,
        far: &'a str,
    }

    impl TravelTimeModel for Blind<'_> {
        fn name(&self) -> &str {
            "blind"
        }
        fn travel_time(
            &self,
            phase: Phase,
            src: &Source,
            rcv: &qn_core::traveltime::Receiver,
        ) -> Option<qn_core::traveltime::TravelTime> {
            (rcv.id != self.far)
                .then(|| self.inner.travel_time(phase, src, rcv))
                .flatten()
        }
    }

    /// A model with no times at all: it cannot locate.
    struct Nothing;

    impl TravelTimeModel for Nothing {
        fn name(&self) -> &str {
            "nothing"
        }
        fn travel_time(
            &self,
            _: Phase,
            _: &Source,
            _: &qn_core::traveltime::Receiver,
        ) -> Option<qn_core::traveltime::TravelTime> {
            None
        }
    }

    #[test]
    fn pick_misfit_is_the_capped_rms_over_weighted_picks() {
        let model = Homogeneous { vp: 6.0, vs: 3.5 };
        let hypo = Hypocenter {
            time: 100.0,
            lat: 24.0,
            lon: 121.0,
            depth_km: 10.0,
        };
        let mut stations = Vec::new();
        for (i, (lat, lon)) in [
            (24.2, 121.0),
            (23.8, 121.2),
            (24.0, 120.7),
            (24.3, 121.3),
            (23.7, 120.8),
        ]
        .into_iter()
        .enumerate()
        {
            stations.push(Station::new("XX", &format!("S{i}"), lat, lon, 0.0));
        }
        let idx = StationIndex::new(stations);
        let tt = |sta: &str, phase: Phase| {
            let rcv = idx.receiver(&qn_core::StationId::new("XX", sta)).unwrap();
            let src = Source {
                lat: hypo.lat,
                lon: hypo.lon,
                depth_km: hypo.depth_km,
            };
            model.travel_time(phase, &src, &rcv).unwrap().time
        };
        // Residuals 0, +1, −5 (capped at 3) and, on S3, one the blind model
        // cannot time (the cap); S4's weight-4 pick is left out.
        let mut picks = Vec::new();
        for (sta, phase, r) in [
            ("S0", Phase::P, 0.0),
            ("S1", Phase::P, 1.0),
            ("S2", Phase::S, -5.0),
            ("S3", Phase::P, 0.0),
            ("S4", Phase::P, 9.0),
        ] {
            let mut p = Pick::manual(
                Nslc::new("XX", sta, "", "HHZ"),
                phase,
                hypo.time + tt(sta, phase) + r,
            );
            if sta == "S4" {
                p.weight = 4;
            }
            picks.push(p);
        }
        let obs = observations(&picks, &idx);
        let blind = Blind {
            inner: &model,
            far: "XX.S3",
        };
        let want = ((0.0 + 1.0 + 9.0 + 9.0) / 4.0f64).sqrt();
        let got = pick_misfit(&blind, &obs, &hypo).unwrap();
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        // In the full model S3 fits: (0 + 1 + 9 + 0) / 4.
        let got = pick_misfit(&model, &obs, &hypo).unwrap();
        assert!((got - (10.0f64 / 4.0).sqrt()).abs() < 1e-9, "{got}");
        // Nothing weighted, or no hypocentre: no misfit.
        assert_eq!(pick_misfit(&model, &obs[4..], &hypo), None);
        assert_eq!(pick_misfit(&model, &[], &hypo), None);
        let lost = Hypocenter {
            lat: f64::NAN,
            ..hypo
        };
        assert_eq!(pick_misfit(&model, &obs, &lost), None);
    }

    /// TW-PS-H14's 1-D average, the desk's default model.
    fn taiwan_h14() -> LayeredModel {
        bundled("taiwan_h14_1d")
            .load_layered(&velocity_dir())
            .unwrap()
    }

    /// Where the Taiwan models hold (TW-PS-H14's grid).
    fn taiwan_validity() -> Validity {
        ModelRegistry::new(velocity_dir())
            .validity(&bundled("taiwan_h14_1d").into())
            .expect("the Taiwan models have a box")
    }

    /// 16 stations across Taiwan, and `far` more outside it, with the
    /// P (S on every other Taiwan station) of a source at 23.8 N 121.5 E,
    /// 15 km deep: Taiwan's in `near_model`, the far stations' in
    /// `far_model`, plus up to ±0.1 s of reading error.
    fn taiwan_net(
        near_model: &dyn TravelTimeModel,
        far_model: &dyn TravelTimeModel,
        far: &[(f64, f64)],
    ) -> (Hypocenter, StationIndex, Event) {
        let truth = Hypocenter {
            time: 1000.0,
            lat: 23.8,
            lon: 121.5,
            depth_km: 15.0,
        };
        let taiwan = [
            (25.10, 121.50),
            (24.80, 121.00),
            (24.45, 121.75),
            (24.15, 120.65),
            (24.00, 121.60),
            (23.70, 120.40),
            (23.50, 121.35),
            (23.45, 120.95),
            (23.10, 120.20),
            (22.95, 121.15),
            (22.65, 120.55),
            (22.35, 120.90),
            (22.00, 120.75),
            (24.60, 120.80),
            (23.95, 121.00),
            (23.30, 121.45),
        ];
        let mut stations = Vec::new();
        for (i, &(lat, lon)) in taiwan.iter().enumerate() {
            stations.push(Station::new("TW", &format!("T{i:02}"), lat, lon, 0.0));
        }
        for (i, &(lat, lon)) in far.iter().enumerate() {
            stations.push(Station::new("XF", &format!("F{i:02}"), lat, lon, 0.0));
        }
        let idx = StationIndex::new(stations);
        let src = Source {
            lat: truth.lat,
            lon: truth.lon,
            depth_km: truth.depth_km,
        };
        let mut picks = Vec::new();
        for (k, st) in idx.stations().iter().enumerate() {
            let near = st.id.net == "TW";
            let model = if near { near_model } else { far_model };
            let rcv = idx.receiver(&st.id).unwrap();
            let noise = 0.1 * ((k * 37 % 11) as f64 / 5.0 - 1.0);
            let i: usize = st.id.sta[1..].parse().unwrap();
            for phase in [Phase::P, Phase::S] {
                if phase == Phase::S && !(near && i.is_multiple_of(2)) {
                    continue;
                }
                let t = model.travel_time(phase, &src, &rcv).unwrap().time;
                let cha = if phase == Phase::P { "HHZ" } else { "HHN" };
                picks.push(Pick::manual(
                    Nslc::new(&st.id.net, &st.id.sta, "", cha),
                    phase,
                    truth.time + t + noise,
                ));
            }
        }
        let event = Event {
            picks,
            ..Default::default()
        };
        (truth, idx, event)
    }

    /// A Taiwan event read on Taiwan's stations keeps the chosen model.
    #[test]
    fn a_taiwan_network_keeps_the_chosen_model() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let (truth, idx, event) = taiwan_net(&chosen, &chosen, &[]);
        let cfg = LocateConfig::default();
        let tw = taiwan_validity();
        let d = locate_desk(&event, &idx, &desk(&chosen, Some(&tw), &ak135), &cfg, None).unwrap();
        let (c, g) = (d.chosen_misfit.unwrap(), d.global_misfit.unwrap());
        eprintln!(
            "taiwan: chosen {c:.3} s, global {g:.3} s, {:?}",
            d.origin.hypo
        );
        assert!(!d.global() && !d.outside);
        assert_eq!(d.origin.velocity_model, chosen.name());
        assert!(off_km(&d.origin.hypo, &truth) < 2.0, "{:?}", d.origin.hypo);
        // The kept solution is the chosen model's own.
        let own = locate_with_model(&event, &idx, &chosen, &cfg, None).unwrap();
        assert_eq!(d.origin, own);
    }

    /// A network all to one side of a distant source, read in AK135, and a
    /// chosen model without a validity box (one that holds everywhere): the
    /// misfit decides, and the chosen 1-D model's solution fits those picks
    /// far worse, so AK135's is kept, with both misfits.
    #[test]
    fn without_a_validity_box_the_misfit_decides_far_away_too() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let (truth, idx, event) = regional_net(&ak135, 40.0, (150.0, 700.0), |_| 0.0);
        let cfg = LocateConfig::default();
        let d = locate_desk(&event, &idx, &desk(&chosen, None, &ak135), &cfg, None).unwrap();
        let (c, g) = (d.chosen_misfit.unwrap(), d.global_misfit.unwrap());
        eprintln!(
            "outside: chosen {c:.3} s, global {g:.3} s, {:?}",
            d.origin.hypo
        );
        assert!(d.global() && !d.outside);
        assert!(g < GLOBAL_MISFIT_RATIO * c, "{g} vs {c}");
        assert_eq!(d.origin.velocity_model, "AK135");
        assert!(off_km(&d.origin.hypo, &truth) < 3.0, "{:?}", d.origin.hypo);
        assert!(d.origin.depth_fixed);
        // The kept solution is the global path's own.
        let own = locate_regional(&event, &idx, &ak135, &cfg, None).unwrap();
        assert_eq!(d.origin, own);
    }

    /// Outside the chosen model's validity — most picked stations beyond
    /// its box, or the start beyond its reach — the chosen model is no
    /// candidate: the global model alone is tried, and its failure is the
    /// error.
    #[test]
    fn outside_the_chosen_models_validity_only_the_global_model_is_tried() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let tw = taiwan_validity();
        let cfg = LocateConfig::default();
        // Hokkaido's stations: every one outside the box.
        let (truth, idx, event) = regional_net(&ak135, 40.0, (150.0, 700.0), |_| 0.0);
        assert!(tw.leaves(&picked_positions(&event, &idx), None));
        let d = locate_desk(&event, &idx, &desk(&chosen, Some(&tw), &ak135), &cfg, None).unwrap();
        assert!(d.global() && d.outside, "{d:?}");
        assert_eq!(d.chosen_misfit, None);
        let own = locate_regional(&event, &idx, &ak135, &cfg, None).unwrap();
        assert_eq!(d.origin, own);
        assert_eq!(
            d.global_misfit,
            pick_misfit(&ak135, &observations(&event.picks, &idx), &own.hypo)
        );
        assert!(off_km(&d.origin.hypo, &truth) < 3.0, "{:?}", d.origin.hypo);
        // Taiwan's stations, but a start 2000 km away: outside too.
        let (_, idx, event) = taiwan_net(&chosen, &chosen, &[]);
        let far_start = Hypocenter {
            time: 1000.0,
            lat: 40.0,
            lon: 140.0,
            depth_km: 10.0,
        };
        let d = locate_desk(
            &event,
            &idx,
            &desk(&chosen, Some(&tw), &ak135),
            &cfg,
            Some(far_start),
        )
        .unwrap();
        assert!(d.global() && d.outside);
        // The same start without a box: both are candidates again.
        let d = locate_desk(
            &event,
            &idx,
            &desk(&chosen, None, &ak135),
            &cfg,
            Some(far_start),
        )
        .unwrap();
        assert!(!d.outside && d.chosen_misfit.is_some());
        // Outside, a global model that cannot locate is the error.
        let (_, idx, event) = regional_net(&ak135, 40.0, (150.0, 700.0), |_| 0.0);
        assert!(
            locate_desk(
                &event,
                &idx,
                &desk(&chosen, Some(&tw), &Nothing),
                &cfg,
                None
            )
            .is_err()
        );
    }

    /// A Taiwan event whose picks include distant stations — in Fujian,
    /// Guangdong, the Ryukyus and Luzon, 250–760 km away, their P through
    /// the mantle (AK135; three of the six beyond the Taiwan models' box and
    /// margin, so never more than half the network: both models stay
    /// candidates). The chosen 1-D model times
    /// those P about 2 s late (its layers are flat: no Earth curvature) and
    /// AK135 times Taiwan's S up to 1.5 s off, so the misfit turns with
    /// the share of distant picks: on 22 Taiwan picks (measured) one or two
    /// distant P keep the chosen model (0.372 s against AK135's 0.515 s;
    /// 0.537 against 0.535), three to six keep AK135 (0.685 against 0.548
    /// … 0.953 against 0.552). Either way the epicentre is within 1.5 km of the
    /// source and the depth within 3 km.
    #[test]
    fn a_taiwan_event_with_distant_stations() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let far = [
            (26.08, 119.30),
            (24.48, 118.10),
            (22.30, 114.17),
            (24.34, 124.16),
            (26.21, 127.68),
            (18.40, 121.00),
        ];
        let cfg = LocateConfig::default();
        let tw = taiwan_validity();
        let beyond = far.iter().filter(|(la, lo)| !tw.holds_station(*la, *lo));
        assert_eq!(beyond.count(), 3);
        for k in 1..=far.len() {
            let (truth, idx, event) = taiwan_net(&chosen, &ak135, &far[..k]);
            let d =
                locate_desk(&event, &idx, &desk(&chosen, Some(&tw), &ak135), &cfg, None).unwrap();
            assert!(!d.outside);
            let (c, g) = (d.chosen_misfit.unwrap(), d.global_misfit.unwrap());
            let what = format!(
                "{k} distant: chosen {c:.3} s, AK135 {g:.3} s, {:?}",
                d.origin.hypo
            );
            assert_eq!(d.global(), k >= 3, "{what}");
            assert!(
                (c - [0.372, 0.537, 0.685, 0.742, 0.861, 0.953][k - 1]).abs() < 0.01,
                "{what}"
            );
            assert!(
                (g - [0.515, 0.535, 0.548, 0.545, 0.547, 0.552][k - 1]).abs() < 0.01,
                "{what}"
            );
            assert!(off_km(&d.origin.hypo, &truth) < 1.5, "{what}");
            assert!(
                (d.origin.hypo.depth_km - truth.depth_km).abs() < 3.0,
                "{what}"
            );
        }
    }

    /// GSN-like stations 25°–90° from Taiwan.
    const TELESEISMIC: [(f64, f64); 8] = [
        (-35.3, 149.1),
        (64.9, -147.8),
        (21.4, -158.0),
        (51.7, 94.5),
        (28.2, -177.4),
        (-9.4, 147.2),
        (13.6, 144.9),
        (-7.9, 110.5),
    ];

    /// A Taiwan event with teleseismic P (AK135) beside Taiwan's picks
    /// (TW-PS-H14's 1-D): the location is global-style. Every candidate
    /// scores every pick — the chosen model within 1000 km and AK135
    /// beyond, AK135 alone — the far P keep their weight (no distance
    /// taper), Taiwan's box is judged on Taiwan's stations, and the chosen
    /// model's solution is kept under its own name.
    #[test]
    fn teleseismic_picks_locate_global_style_on_the_same_picks() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let (truth, idx, event) = taiwan_net(&chosen, &ak135, &TELESEISMIC);
        let obs = observations(&event.picks, &idx);
        assert_eq!(far_picks(&obs, None), TELESEISMIC.len());
        assert_eq!(regional_positions(&event, &idx, None).len(), 16);
        let cfg = LocateConfig::default();
        let tw = taiwan_validity();
        let d = locate_desk(&event, &idx, &desk(&chosen, Some(&tw), &ak135), &cfg, None).unwrap();
        let (c, g) = (d.chosen_misfit.unwrap(), d.global_misfit.unwrap());
        eprintln!(
            "teleseismic: chosen {c:.3} s, AK135 {g:.3} s, {:?}",
            d.origin.hypo
        );
        assert_eq!(d.far_picks, TELESEISMIC.len());
        assert!(!d.outside && d.kept == Kept::Chosen, "{d:?}");
        assert_eq!(d.origin.velocity_model, chosen.name());
        assert!(off_km(&d.origin.hypo, &truth) < 2.0, "{:?}", d.origin.hypo);
        // Both misfits over the same picks: the chosen one in the chosen
        // model within 1000 km and AK135 beyond.
        let mixed = MagnitudeTravelTimes::new(Some(&chosen), Some(&ak135), false);
        assert_eq!(Some(c), pick_misfit(&mixed, &obs, &d.origin.hypo));
        assert!(c < 0.2 && g > c, "{c} {g}");
        // Every teleseismic P is used, with its pick's weight.
        let far: Vec<&qn_core::Arrival> = d
            .origin
            .arrivals
            .iter()
            .filter(|a| a.nslc.net == "XF")
            .collect();
        assert_eq!(far.len(), TELESEISMIC.len());
        assert!(far.iter().all(|a| a.used && a.weight > 0.0), "{far:?}");
    }

    /// Without teleseismic picks the location is what it was: the distant
    /// stations at 250–760 km are not far, and the chosen model's own
    /// locate is kept as before.
    #[test]
    fn without_teleseismic_picks_nothing_changes() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let far = [(26.08, 119.30), (24.34, 124.16), (18.40, 121.00)];
        let (_, idx, event) = taiwan_net(&chosen, &ak135, &far);
        let obs = observations(&event.picks, &idx);
        assert_eq!(far_picks(&obs, None), 0);
        assert_eq!(
            regional_positions(&event, &idx, None),
            picked_positions(&event, &idx)
        );
        let cfg = LocateConfig::default();
        let d = locate_desk(&event, &idx, &desk(&chosen, None, &ak135), &cfg, None).unwrap();
        assert_eq!(d.far_picks, 0);
        if d.kept == Kept::Chosen {
            let own = locate_with_model(&event, &idx, &chosen, &cfg, None).unwrap();
            assert_eq!(d.origin, own);
        } else {
            let own = locate_regional(&event, &idx, &ak135, &cfg, None).unwrap();
            assert_eq!(d.origin, own);
        }
        // A start 1000 km or more from a picked station makes it far.
        let start = Hypocenter {
            time: 1000.0,
            lat: 33.0,
            lon: 121.5,
            depth_km: 10.0,
        };
        assert!(far_picks(&obs, Some(&start)) > 0);
    }

    /// Either locate failing leaves the other; both failing is the chosen
    /// model's error.
    #[test]
    fn a_failed_locate_leaves_the_other() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let (_, idx, event) = taiwan_net(&chosen, &chosen, &[]);
        let cfg = LocateConfig::default();
        let tw = Some(taiwan_validity());
        let tw = tw.as_ref();
        let d = locate_desk(&event, &idx, &desk(&Nothing, tw, &ak135), &cfg, None).unwrap();
        assert!(d.global() && !d.outside);
        assert!(d.chosen_misfit.is_none() && d.global_misfit.is_some());
        assert_eq!(d.origin.velocity_model, "AK135");
        let d = locate_desk(&event, &idx, &desk(&chosen, tw, &Nothing), &cfg, None).unwrap();
        assert!(!d.global() && d.chosen_misfit.is_some() && d.global_misfit.is_none());
        assert!(locate_desk(&event, &idx, &desk(&Nothing, tw, &Nothing), &cfg, None).is_err());
    }

    /// The desk's models without other regions.
    fn desk<'a>(
        chosen: &'a dyn TravelTimeModel,
        validity: Option<&'a Validity>,
        global: &'a dyn TravelTimeModel,
    ) -> DeskModels<'a> {
        DeskModels {
            chosen,
            validity,
            others: &[],
            global,
        }
    }

    /// Which solution the desk keeps, from the misfits alone: another
    /// region's replaces the chosen one only below 90 % of its misfit (or
    /// when the chosen one has none: outside its validity, or failed), the
    /// best other first; the global table's replaces the regional result
    /// only below 90 % of that.
    #[test]
    fn desk_keep_weighs_other_regions_then_the_global_table() {
        use Kept::{Chosen, Global, Other};
        // Another region's model better by more than 10 %: it wins.
        assert_eq!(desk_keep(Some(1.0), &[Some(0.85)], None), Some(Other(0)));
        assert_eq!(
            regional_keep(Some(1.0), &[Some(0.85)]),
            Some((Other(0), 0.85))
        );
        // Within 10 % (or exactly 90 %): the chosen model stays.
        assert_eq!(desk_keep(Some(1.0), &[Some(0.95)], None), Some(Chosen));
        assert_eq!(desk_keep(Some(1.0), &[Some(0.9)], None), Some(Chosen));
        assert_eq!(desk_keep(Some(1.0), &[Some(1.4)], Some(1.2)), Some(Chosen));
        // The best of the others is the one weighed; equals: the first.
        assert_eq!(
            desk_keep(Some(1.0), &[Some(0.88), Some(0.5), None], None),
            Some(Other(1))
        );
        assert_eq!(
            desk_keep(Some(1.0), &[Some(0.5), Some(0.5)], None),
            Some(Other(0))
        );
        // The chosen model outside its validity (or failed): the best valid
        // other region's model, however close the two are.
        assert_eq!(
            desk_keep(None, &[Some(2.0), Some(1.5)], None),
            Some(Other(1))
        );
        assert_eq!(
            desk_keep(None, &[None, Some(3.0)], Some(2.8)),
            Some(Other(1))
        );
        assert_eq!(
            regional_keep(None, &[Some(2.0), Some(1.5)]),
            Some((Other(1), 1.5))
        );
        // The global table better than the best regional result by more
        // than 10 %: global; within: the regional result.
        assert_eq!(desk_keep(Some(1.0), &[Some(0.8)], Some(0.71)), Some(Global));
        assert_eq!(
            desk_keep(Some(1.0), &[Some(0.8)], Some(0.73)),
            Some(Other(0))
        );
        assert_eq!(desk_keep(Some(1.0), &[], Some(0.89)), Some(Global));
        assert_eq!(desk_keep(Some(1.0), &[], Some(0.9)), Some(Chosen));
        assert_eq!(desk_keep(None, &[Some(1.0)], Some(0.89)), Some(Global));
        // No regional result: the global table; nothing at all: none.
        assert_eq!(desk_keep(None, &[None], Some(5.0)), Some(Global));
        assert_eq!(desk_keep(None, &[], None), None);
        assert_eq!(desk_keep(None, &[None, None], None), None);
        assert_eq!(regional_keep(None, &[]), None);
        // An unscored solution loses to any scored one.
        let lost = f64::INFINITY;
        assert_eq!(desk_keep(Some(lost), &[Some(9.0)], None), Some(Other(0)));
        assert_eq!(desk_keep(Some(lost), &[], Some(9.0)), Some(Global));
        assert_eq!(desk_keep(Some(lost), &[Some(lost)], None), Some(Chosen));
    }

    /// [`regional_net`]'s event read in JMA2001 (the stations east of
    /// Hokkaido, all inside JMA2001's box): with the chosen Taiwan model
    /// outside its validity, JMA2001 — another region's model — is the
    /// regional result, and AK135 does not fit those picks 10 % better.
    /// Without a box the chosen Taiwan 1-D model is a candidate, and
    /// JMA2001's solution fits far better: it replaces it.
    #[test]
    fn another_regions_model_replaces_the_chosen_one() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let jma = bundled("jma2001").load_table(&velocity_dir()).unwrap();
        let (truth, idx, event) = regional_net(&jma, 40.0, (150.0, 700.0), |_| 0.0);
        let positions = picked_positions(&event, &idx);
        let jma_box = Validity::of_box(bundled("jma2001").validity().unwrap());
        assert!(!jma_box.leaves(&positions, None));
        let tw = taiwan_validity();
        let cfg = LocateConfig::default();
        let others: [&dyn TravelTimeModel; 1] = [&jma];
        let models = DeskModels {
            chosen: &chosen,
            validity: Some(&tw),
            others: &others,
            global: &ak135,
        };
        let d = locate_desk(&event, &idx, &models, &cfg, None).unwrap();
        let (o, g) = (d.other_misfits[0].unwrap(), d.global_misfit.unwrap());
        eprintln!(
            "JMA2001 picks: JMA2001 {o:.3} s, AK135 {g:.3} s, {:?}",
            d.origin.hypo
        );
        assert!(d.outside && d.chosen_misfit.is_none());
        assert_eq!(d.kept, Kept::Other(0));
        assert_eq!(d.kept_misfit(), Some(o));
        assert_eq!(d.regional(), Some((Kept::Other(0), o)));
        assert!(g >= GLOBAL_MISFIT_RATIO * o, "{g} vs {o}");
        assert_eq!(d.origin.velocity_model, "JMA2001");
        assert!(off_km(&d.origin.hypo, &truth) < 3.0, "{:?}", d.origin.hypo);
        // The other region's solution is its regional locate's own.
        let own = locate_regional(&event, &idx, &jma, &cfg, None).unwrap();
        assert_eq!(d.origin, own);
        assert!(d.origin.depth_fixed, "150 km from the nearest station");

        // The chosen model without a box: a candidate, beaten by > 10 %.
        let d = locate_desk(
            &event,
            &idx,
            &DeskModels {
                validity: None,
                ..models
            },
            &cfg,
            None,
        )
        .unwrap();
        let (c, o) = (d.chosen_misfit.unwrap(), d.other_misfits[0].unwrap());
        assert!(!d.outside);
        assert_eq!(d.kept, Kept::Other(0), "chosen {c} s, JMA2001 {o} s");
        assert!(o < OTHER_REGION_MISFIT_RATIO * c, "{o} vs {c}");
        assert_eq!(d.origin, own);
    }

    /// A Taiwan event with a poorer model of another region beside the
    /// chosen one keeps the chosen model's solution and reports both
    /// misfits; an other region's failed locate is recorded as such, and
    /// takes over when the chosen one fails.
    #[test]
    fn the_chosen_model_stays_unless_another_region_fits_clearly_better() {
        let chosen = taiwan_h14();
        let ak135 = global_table("ak135");
        let swarm = bundled("swarm_default")
            .load_layered(&velocity_dir())
            .unwrap();
        let (truth, idx, event) = taiwan_net(&chosen, &chosen, &[]);
        let tw = taiwan_validity();
        let cfg = LocateConfig::default();
        let others: [&dyn TravelTimeModel; 2] = [&swarm, &Nothing];
        let models = DeskModels {
            chosen: &chosen,
            validity: Some(&tw),
            others: &others,
            global: &ak135,
        };
        let d = locate_desk(&event, &idx, &models, &cfg, None).unwrap();
        let (c, o) = (d.chosen_misfit.unwrap(), d.other_misfits[0].unwrap());
        eprintln!("taiwan: chosen {c:.3} s, Swarm default {o:.3} s");
        assert_eq!(d.kept, Kept::Chosen);
        assert_eq!(d.other_misfits.len(), 2);
        assert_eq!(d.other_misfits[1], None);
        assert!(o >= OTHER_REGION_MISFIT_RATIO * c, "{o} vs {c}");
        assert_eq!(
            d.origin,
            locate_with_model(&event, &idx, &chosen, &cfg, None).unwrap()
        );
        assert!(off_km(&d.origin.hypo, &truth) < 2.0);
        // The chosen model fails: the best other region's model it is.
        let d = locate_desk(
            &event,
            &idx,
            &DeskModels {
                chosen: &Nothing,
                ..models
            },
            &cfg,
            None,
        )
        .unwrap();
        assert!(!d.outside && d.chosen_misfit.is_none());
        assert!(
            matches!(d.kept, Kept::Other(0) | Kept::Global),
            "{:?}",
            d.kept
        );
        // Every model fails: an error.
        let nothing: [&dyn TravelTimeModel; 1] = [&Nothing];
        let none = DeskModels {
            chosen: &Nothing,
            validity: Some(&tw),
            others: &nothing,
            global: &Nothing,
        };
        assert!(locate_desk(&event, &idx, &none, &cfg, None).is_err());
    }
}
