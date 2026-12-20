//! The automatic pipeline end to end, as gdms-eq runs it on an archive hour
//! (`internal/pipeline/pipeline.go`), with the acceptance and the pick
//! ownership of `docs/ASSOCIATION.md`:
//!
//! ```text
//! traces ─▶ 3-C instruments ─▶ picks (parallel) ─▶ association (best first)
//!        ─▶ locate ─▶ choose each station's picks ─▶ relocate (×2)
//!        ─▶ likelihood ratio ─▶ absorb the event's other picks ─▶ magnitudes
//! ```
//!
//! [`associate_and_judge`] is gdms-eq's `associate` with the likelihood:
//! each candidate the grid offers is located from its grid node; then at
//! every station, for P and for S, the free pick with the largest evidence
//! for the candidate ([`choose_pick`]: time fit against the station's
//! background pick rate, and the Pd against the magnitude) is taken when
//! that evidence is positive, and the event relocated from those — twice.
//! The last location is scored ([`score`]): it is an event when its
//! log-likelihood ratio reaches τ with the structural floor (3 sites, 4
//! phases, 2 P; co-located stations are one site) and its RMS is at most
//! [`QualityGate::max_rms`]; otherwise
//! it is a chance alignment of noise picks and is rejected (its seed is not
//! tried again). An accepted event takes its picks and also every free pick
//! between its P and S windows at each station (a P labelled S, triggers in
//! its coda, far arrivals left unused), so they cannot seed a ghost copy of
//! it.
//!
//! With the models for earthquakes beyond the stations
//! ([`ResolvedModel::far`]) the grid also searches outside its box
//! ([`crate::assoc::OuterConfig`]), over the picks the box's events left.
//! Such a candidate is located the way the review desk locates
//! ([`crate::locate::locate_beyond`]: the chosen model where it holds,
//! other regions' models, the global table, the regional model within
//! 1000 km and the global table beyond, each with an unresolvable depth
//! held, from a grid-search start the first time), its picks chosen and
//! scored in the kept model, over the outer grid's prior; and it must pass
//! [`OuterJudge`]'s stricter gates. When the box accepts a candidate, the
//! outer grid's candidate from the same seed is judged too and takes its
//! place when its posterior odds are higher (a far earthquake fitted at
//! the box's edge with a late origin time). `docs/ASSOCIATION.md`,
//! "Out-of-network earthquakes".

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use qn_core::traveltime::{Receiver, Source, TravelTimeModel};
use qn_core::{Detection, Epoch, Event, Hypocenter, Origin, Phase, Pick, SilentStation, StationId};
use qn_locate::LocateConfig;
use serde::{Deserialize, Serialize};

use crate::assoc::{
    AssocConfig, AssocGrid, AssocPick, AssocStation, OuterConfig, assoc_picks, assoc_stations,
};
use crate::error::Result;
#[cfg(doc)]
use crate::likelihood::choose_pick;
use crate::likelihood::{
    Candidate, EvidenceSource, LikelihoodConfig, ModelTravelTimes, PickTerms, Prior, Score,
    TravelTimes, event_magnitude, laplace_information, score,
};
use crate::locate::{
    DeskModels, Kept, RescanConfig, locate_beyond, observations, picked_positions,
};
use crate::magnitude::MagnitudeTravelTimes;
use crate::models::{FarModels, ResolvedModel};
use crate::stations::{StationIndex, receiver_of};

/// The one hard limit left beside the likelihood: a diverged solution.
/// Everything else a count or an error bound used to reject (phases,
/// stations, P, ERH, ERZ) is weighed by [`crate::likelihood::score`] (its
/// structural floor and its Occam factor).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QualityGate {
    /// Largest RMS, s. Default 3.
    pub max_rms: f64,
}

impl Default for QualityGate {
    fn default() -> Self {
        Self { max_rms: 3.0 }
    }
}

impl QualityGate {
    /// Whether `o` has a finite hypocentre and an RMS of at most
    /// [`Self::max_rms`].
    pub fn passes(&self, o: &Origin) -> bool {
        let h = o.hypo;
        [h.time, h.lat, h.lon, h.depth_km]
            .iter()
            .all(|v| v.is_finite())
            && o.rms.is_finite()
            && o.rms <= self.max_rms
    }
}

/// Association and location settings: gdms-eq's service with the
/// likelihood's acceptance (`docs/ASSOCIATION.md`). The grid's vote minima
/// are the likelihood's structural floor (2 P, 4 picks, 3 stations), its
/// sites the likelihood's (co-located stations count once), and every pick
/// the picker emits votes (`min_prob` = [`picker_vote_floor`], the lower of
/// the picker's default P and S thresholds), so any candidate that could
/// pass reaches the likelihood; whether it is an earthquake is the
/// likelihood's to say.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoLocateConfig {
    /// The associator.
    pub assoc: AssocConfig,
    /// The locator.
    pub locate: LocateConfig,
    /// The rescan windows and rounds (`reselect` is implied: every station's
    /// picks are chosen afresh from the pool, by [`choose_pick`]). The
    /// windows grow by [`ASSOC_TOL_FRAC`] of the travel time.
    pub rescan: RescanConfig,
    /// The diverged-solution cap.
    pub gate: QualityGate,
    /// The likelihood: τ, pfail, σ, the structural floor (its tolerances
    /// are the rescan's, [`LikelihoodConfig::with_rescan`]).
    pub likelihood: LikelihoodConfig,
    /// The out-of-network grid (searched when the model has
    /// [`ResolvedModel::far`]).
    pub outer: OuterConfig,
    /// The out-of-network candidates' gates.
    pub outer_judge: OuterJudge,
}

/// What an out-of-network candidate must also show, beyond the likelihood
/// and the box's gates: its stations lie to one side, at distances where
/// the models are poorer and a chance alignment of noise picks is fitted
/// by a far, loosely constrained source, so the evidence asked is stronger
/// (`docs/ASSOCIATION.md`, "Out-of-network earthquakes", for the values).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OuterJudge {
    /// P sites the event holds at its last location, at least. Default 6.
    pub min_p: usize,
    /// The last location's RMS, at most, s. Default 2.
    pub max_rms_s: f64,
    /// A plane wave fitted to the first P must travel at the speed the
    /// kept model predicts for the location within this factor (its
    /// apparent velocity over the model's at the same stations). Default
    /// 1.25.
    pub vapp_factor: f64,
    /// The LLR must reach τ plus this. Default 3.
    pub llr_margin: f64,
}

impl Default for OuterJudge {
    fn default() -> Self {
        Self {
            min_p: 6,
            max_rms_s: 2.0,
            vapp_factor: 1.25,
            llr_margin: 3.0,
        }
    }
}

/// How much the association's pick windows (`tolφ = tol + frac·tt`, the
/// rescan's and the likelihood's) grow per second of travel time: 0.045, not
/// gdms-eq's 0.03 ([`RescanConfig::frac`], an analyst's rescan). On real
/// TW data a sparse network's first location can be 10 km off, which puts
/// a clear P at 180–190 km 2.4–2.6 s from its prediction there: outside
/// 1.5 + 0.03·28 s = 2.34 s it was never offered to the event, and the
/// location never came back to it (docs/ASSOCIATION.md, "Clear picks left
/// out of their event").
pub const ASSOC_TOL_FRAC: f64 = 0.045;

/// The lowest probability the picker emits with its default settings (the
/// lower of [`qn_picker::PhaseNetConfig`]'s P and S thresholds): the
/// associator's vote floor, so that every pick it is given votes and the
/// likelihood, not a second threshold, rejects the noise among them.
pub fn picker_vote_floor() -> f64 {
    let pick = qn_picker::PhaseNetConfig::default();
    pick.p_threshold.min(pick.s_threshold)
}

impl Default for AutoLocateConfig {
    fn default() -> Self {
        let likelihood = LikelihoodConfig::default();
        Self {
            assoc: AssocConfig {
                min_p: likelihood.min_p,
                min_picks: likelihood.min_phases,
                min_sta: likelihood.min_stations,
                min_prob: picker_vote_floor(),
                site_radius_km: likelihood.site_radius_km,
                site_elev_m: likelihood.site_elev_m,
                ..AssocConfig::default()
            },
            locate: LocateConfig::default(),
            rescan: RescanConfig {
                min_phases: likelihood.min_phases,
                reselect: true,
                frac: ASSOC_TOL_FRAC,
                ..RescanConfig::default()
            },
            gate: QualityGate::default(),
            likelihood,
            outer: OuterConfig::default(),
            outer_judge: OuterJudge::default(),
        }
    }
}

impl AutoLocateConfig {
    /// The likelihood settings with the rescan's tolerances.
    pub fn likelihood_config(&self) -> LikelihoodConfig {
        self.likelihood.clone().with_rescan(&self.rescan)
    }
}

/// The association grid for `stations` (the associator's list): `cfg`'s
/// box in `model`, and, when `model` has [`ResolvedModel::far`], the
/// out-of-network grid ([`AssocGrid::add_outer`]; one that cannot be built
/// is logged and left out). The monitor and the review desk build theirs
/// here.
pub fn association_grid(
    stations: &[AssocStation],
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
) -> Result<AssocGrid> {
    let mut grid = AssocGrid::new(&model.layered, stations, &cfg.assoc, model.tables.as_ref())?;
    if let Some(far) = model.far.as_ref().filter(|_| cfg.outer.enabled)
        && let Err(err) = grid.add_outer(stations, &model.layered, far.global.as_ref(), &cfg.outer)
    {
        log::warn!("no out-of-network association: {err}");
    }
    Ok(grid)
}

/// gdms-eq's event id: the origin time as `YYYYMMDDhhmmss.cc` (UTC).
pub fn event_id(t: Epoch) -> String {
    if !t.is_finite() {
        return String::new();
    }
    let cs = (t * 100.0).round() as i64;
    let (s, c) = (cs.div_euclid(100), cs.rem_euclid(100));
    format!("{}.{c:02}", qn_core::time::format(s as f64, "%Y%m%d%H%M%S"))
}

/// One phase's prediction at a station: (travel time, arrival time).
fn predict(
    model: &dyn TravelTimeModel,
    origin: &qn_core::Origin,
    rcv: &qn_core::traveltime::Receiver,
    phase: Phase,
) -> Option<(f64, Epoch)> {
    let h = origin.hypo;
    let src = Source {
        lat: h.lat,
        lon: h.lon,
        depth_km: h.depth_km,
    };
    let tt = model.travel_time(phase, &src, rcv)?.time;
    tt.is_finite().then_some((tt, h.time + tt))
}

/// The station and phase picks [`choose_pick`] gives a located candidate:
/// at every station of `free` (indices into `picks`), for P and for S, the
/// free pick with the largest positive evidence. Indices into `picks`,
/// ascending. `own` (indices into `picks`) are the candidate's current
/// picks, from which its magnitude comes.
#[allow(clippy::too_many_arguments)]
fn choose_picks(
    origin: &Origin,
    own: &[usize],
    free: &[usize],
    picks: &[Pick],
    evidence: &crate::likelihood::Evidence,
    tt: &ModelTravelTimes<'_>,
    cfg: &LikelihoodConfig,
) -> Vec<usize> {
    let h = origin.hypo;
    if ![h.time, h.lat, h.lon, h.depth_km]
        .iter()
        .all(|v| v.is_finite())
    {
        return Vec::new();
    }
    // Per station, its free P and S picks in the order of `free`.
    let mut by_station: BTreeMap<(&str, &str), [Vec<usize>; 2]> = BTreeMap::new();
    for &i in free {
        if let Some(p) = picks.get(i).filter(|p| p.time.is_finite()) {
            let lists = by_station.entry((&p.nslc.net, &p.nslc.sta)).or_default();
            lists[usize::from(p.phase == Phase::S)].push(i);
        }
    }
    if by_station.is_empty() {
        return Vec::new();
    }
    // `choose_pick` per station and phase, with the candidate's `M` and each
    // station's travel computed once.
    let m = event_magnitude(&h, own, picks, evidence, tt, cfg);
    let terms = PickTerms::new(&h, m, evidence, cfg);
    let mut out = Vec::new();
    for lists in by_station.values() {
        let Some(&first) = lists.iter().flatten().next() else {
            continue;
        };
        let sid = picks[first].nslc.station_id();
        let Some(travel) = tt.travel(&h, &sid).filter(|t| t.r_km <= cfg.max_r_km) else {
            continue;
        };
        for (phase, list) in [Phase::P, Phase::S].into_iter().zip(lists) {
            if list.is_empty() {
                continue;
            }
            out.extend(terms.choose(&sid, phase, picks, list, &travel));
        }
    }
    out.sort_unstable();
    out
}

/// The picks `origin` takes from the free `picks` under
/// [`associate_and_judge`]'s rule ([`choose_pick`]): at every station
/// `stations` knows, for P and for S, the free pick of that phase within
/// the rescan tolerance with the largest positive evidence for the origin.
/// `own` are the event's picks already, which give its magnitude; their
/// evidence and the free picks' come from `evidence`. At most one pick per
/// station and phase; indices into `picks`, ascending. Picks on unknown
/// stations, with a non-finite time, or whose station has no prediction
/// are not taken; an origin with a non-finite hypocentre takes nothing.
pub fn rescan_matches(
    origin: &Origin,
    own: &[Pick],
    picks: &[Pick],
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    cfg: &AutoLocateConfig,
    evidence: &EvidenceSource,
) -> Vec<usize> {
    let all: Vec<Pick> = own.iter().chain(picks).cloned().collect();
    let ev = evidence.evidence(&all);
    let tt = ModelTravelTimes { model, stations };
    let n = own.len();
    let free: Vec<usize> = (n..all.len()).collect();
    choose_picks(
        origin,
        &(0..n).collect::<Vec<_>>(),
        &free,
        &all,
        &ev,
        &tt,
        &cfg.likelihood_config(),
    )
    .into_iter()
    .map(|i| i - n)
    .collect()
}

/// A located candidate and the likelihood's verdict on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Judgement {
    /// The grid node the location started from (the associator's
    /// candidate: node position, origin time).
    pub node: Hypocenter,
    /// The last location.
    pub origin: Origin,
    /// The picks it was located from (and scored with).
    pub picks: Vec<Pick>,
    /// The likelihood ratio and its terms.
    pub score: Score,
    /// The RMS was within [`QualityGate::max_rms`] and the hypocentre finite.
    pub gate: bool,
    /// The hypocentre lies where the prior is (see [`inside_prior`]).
    pub inside: bool,
    /// The rescans kept the structural floor's phase count.
    pub rescans: bool,
    /// An event: `score.accepted`, `gate`, `inside` and `rescans` (and, out
    /// of the network, [`OuterCheck::passes`]).
    pub accepted: bool,
    /// An out-of-network candidate's readings ([`OuterJudge`]); `None` in
    /// the box. For one, `gate` is [`OuterJudge::max_rms_s`] and `inside`
    /// means outside the box within [`OuterConfig::reach_km`] of a station.
    pub outer: Option<OuterCheck>,
    /// The box accepted it, but an out-of-network solution of the same
    /// picks scored higher and took its place (`accepted` is then false).
    pub superseded: bool,
}

/// An out-of-network candidate's readings ([`OuterJudge`]).
#[derive(Clone, Debug, PartialEq)]
pub struct OuterCheck {
    /// P sites the event holds.
    pub p_sites: usize,
    /// The first P's apparent velocity over the kept model's at the same
    /// stations (NaN without a fit).
    pub vapp_ratio: f64,
    /// The epicentre's distance to the nearest station of the list, km.
    pub nearest_km: f64,
    /// The model the location was kept in.
    pub model: String,
    /// [`Self::p_sites`] and [`Self::vapp_ratio`] passed.
    pub passes: bool,
}

/// Whether `h` lies in the support of the location prior: the associator's
/// grid box (the area [`Prior::from_assoc`] takes) from the surface down to
/// its deepest node. The prior is uniform there and zero elsewhere, so a
/// solution the locator pulls outside (beyond the box's edge, or below the
/// deepest node, often pinned at the locator's depth cap) is not a
/// hypothesis the likelihood ratio was computed for; such alignments come
/// from chance coincidences fitted with a far, poorly constrained source.
pub fn inside_prior(h: &Hypocenter, assoc: &AssocConfig) -> bool {
    let c = assoc.effective();
    let deepest = c.depths.iter().copied().fold(0.0f64, f64::max);
    let within = |v: f64, a: f64, b: f64| v >= a.min(b) && v <= a.max(b);
    within(h.lat, c.lat_min, c.lat_max)
        && within(h.lon, c.lon_min, c.lon_max)
        && h.depth_km.is_finite()
        && h.depth_km <= deepest
}

impl Judgement {
    /// The verdict as the event records it.
    pub fn detection(&self) -> Detection {
        detection_of(&self.score)
    }

    /// One line for the logs: time, place, LLR, its Occam part, `M`, the
    /// associated stations and phases, and the top silent stations.
    pub fn summary(&self) -> String {
        let h = self.origin.hypo;
        let stations: std::collections::BTreeSet<StationId> =
            self.picks.iter().map(|p| p.nslc.station_id()).collect();
        let silent: Vec<String> = self
            .score
            .silent
            .iter()
            .take(Detection::MAX_SILENT)
            .map(|(s, p)| format!("{s} {p:.2}"))
            .collect();
        let outer_why = self.outer.as_ref().and_then(|o| {
            if o.passes {
                None
            } else if o.vapp_ratio.is_finite() {
                Some(format!(
                    "rejected (outer: {} P sites, apparent velocity {:.2} of the model's)",
                    o.p_sites, o.vapp_ratio
                ))
            } else {
                Some(format!(
                    "rejected (outer: {} P sites, no plane fit)",
                    o.p_sites
                ))
            }
        });
        let why = if self.accepted {
            "accepted"
        } else if self.superseded {
            "superseded (an out-of-network solution of its picks scored higher)"
        } else if !self.rescans {
            "rejected (rescan below the floor)"
        } else if !self.gate {
            "rejected (RMS)"
        } else if !self.inside {
            if self.outer.is_some() {
                "rejected (outer: inside the box or beyond reach)"
            } else {
                "rejected (outside the grid)"
            }
        } else if !self.score.floor {
            "rejected (floor)"
        } else if let Some(why) = &outer_why {
            why.as_str()
        } else {
            "rejected (LLR)"
        };
        let place = match &self.outer {
            Some(o) => format!(
                " [out of network: {:.0} km from a station, {}, {} P sites, vapp {:.2}]",
                o.nearest_km, o.model, o.p_sites, o.vapp_ratio
            ),
            None => String::new(),
        };
        format!(
            "{why}: {} {:.3}N {:.3}E {:.1} km, LLR {:.2} (Occam {:.2}), M {}, \
             {} stations {} phases, RMS {:.2} s; silent: {}{place}",
            qn_core::time::format_iso(h.time),
            h.lat,
            h.lon,
            h.depth_km,
            self.score.llr,
            self.score.occam,
            self.score
                .magnitude
                .map_or_else(|| "-".to_string(), |m| format!("{m:.1}")),
            stations.len(),
            self.picks.len(),
            self.origin.rms,
            if silent.is_empty() {
                "-".to_string()
            } else {
                silent.join(", ")
            },
        )
    }
}

/// `score` as an event's [`Detection`]: the LLR, `M` and the top silent
/// stations.
pub fn detection_of(score: &Score) -> Detection {
    Detection {
        llr: score.llr,
        magnitude: score.magnitude,
        silent: score
            .silent
            .iter()
            .take(Detection::MAX_SILENT)
            .map(|(s, p)| SilentStation {
                station: s.to_string(),
                pdet: *p,
            })
            .collect(),
        plane_wave: None,
    }
}

/// What [`associate_and_judge`] produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssocOutcome {
    /// The accepted events, by origin time, each with its [`Detection`].
    pub events: Vec<Event>,
    /// Every located candidate, accepted or not, in the order offered.
    pub judged: Vec<Judgement>,
}

/// Associates and locates `picks` (any order) into events, by origin time —
/// gdms-eq's `pipeline.associate` with the likelihood (see the module
/// docs). Picks on stations `stations` does not know are ignored. `model`
/// gives the grid's 1-D (and 3-D) times and the locator's model (with terms
/// when chosen). Without waveforms the likelihood has only the picks
/// ([`EvidenceSource::from_picks`] over their time span).
pub fn associate_and_locate(
    picks: &[Pick],
    stations: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
) -> Result<Vec<Event>> {
    associate_and_locate_ext(picks, stations, model, cfg, None, None)
}

/// Like [`associate_and_locate`], optionally reusing a cached [`AssocGrid`]
/// (matching `cached_stations`) and weighing the run's `evidence` (else
/// only the picks').
pub fn associate_and_locate_ext(
    picks: &[Pick],
    stations: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
    cached_grid: Option<(&[AssocStation], &AssocGrid)>,
    evidence: Option<&EvidenceSource>,
) -> Result<Vec<Event>> {
    associate_and_judge(picks, stations, model, cfg, cached_grid, evidence).map(|o| o.events)
}

/// The time span of `picks`, at least a minute: the window a run without
/// waveforms takes for its rates and its Occam factor.
fn picks_span(picks: &[Pick]) -> f64 {
    let (lo, hi) = picks
        .iter()
        .map(|p| p.time)
        .filter(|t| t.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| {
            (a.min(t), b.max(t))
        });
    if hi > lo { (hi - lo).max(60.0) } else { 60.0 }
}

/// [`associate_and_locate_ext`] with every located candidate's verdict.
pub fn associate_and_judge(
    picks: &[Pick],
    stations: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
    cached_grid: Option<(&[AssocStation], &AssocGrid)>,
    evidence: Option<&EvidenceSource>,
) -> Result<AssocOutcome> {
    let (list, sta_of) = station_list(picks, stations, cached_grid.map(|(l, _)| l));
    let reference = picks
        .iter()
        .map(|p| p.time)
        .filter(|t| t.is_finite())
        .fold(f64::INFINITY, f64::min);
    if list.is_empty() || !reference.is_finite() {
        return Ok(AssocOutcome::default());
    }
    let reference = reference.floor();
    let (ap, order) = assoc_picks(picks, &sta_of, reference);
    let owned_grid;
    let grid: &AssocGrid = match cached_grid {
        Some((_, g)) => g,
        None => {
            owned_grid = association_grid(&list, model, cfg)?;
            &owned_grid
        }
    };
    let lcfg = cfg.likelihood_config();
    let fallback;
    let source = match evidence {
        Some(s) => s,
        None => {
            let span = picks_span(picks);
            fallback =
                EvidenceSource::from_picks(picks, span, span, &lcfg).with_sites(stations, &lcfg);
            &fallback
        }
    };
    let mut run = Run::new(
        picks, stations, model, cfg, lcfg, source, &list, reference, ap, order,
    );
    if let (Some(far), Some((outer, area_km2))) = (model.far.as_deref(), grid.outer()) {
        run.far = Some(FarRun::new(far, model, cfg, outer, area_km2, &run));
    }
    let mut taken = vec![false; run.ap.len()];
    let mut events: Vec<Event> = Vec::new();
    let mut judged: Vec<Judgement> = Vec::new();
    // The pick sets of out-of-network candidates judged since the last
    // event: another seed often finds the same picks at a neighbouring
    // node, and judging them again (a locate in several models) would
    // cost the same and, with the pool unchanged, say the same.
    let mut outer_seen: HashSet<Vec<usize>> = HashSet::new();

    grid.run(&run.ap, |cand| {
        if cand.outer && !outer_seen.insert(cand.picks.clone()) {
            return None;
        }
        let mut located = run.judge(cand, &taken)?;
        // A source beyond the box that explains the accepted candidate's
        // picks better (a far earthquake's P fitted at the box's edge with
        // a late origin time) takes its place.
        if !cand.outer
            && located.judgement.accepted
            && let Some(alt) = grid.outer_candidate(&run.ap, &taken, cand.seed)
            && outer_seen.insert(alt.picks.clone())
            && let Some(mut far) = run.judge_outer(&alt, &taken)
        {
            if run
                .far
                .as_ref()
                .is_some_and(|f| supersedes(&far, &located, &f.prior, &run.prior))
            {
                located.judgement.accepted = false;
                located.judgement.superseded = true;
                judged.push(located.judgement);
                located = far;
            } else {
                // Weighed and not taken: on the record, not an event.
                far.judgement.accepted = false;
                judged.push(far.judgement);
            }
        }
        let Located {
            origin: o,
            obs_idx,
            picks: ev_picks,
            judgement,
            absorbed,
        } = located;
        let accepted = judgement.accepted;
        let detection = judgement.detection();
        judged.push(judgement);
        if !accepted {
            return None;
        }
        outer_seen.clear();
        let used: Vec<usize> = o
            .arrivals
            .iter()
            .filter(|a| a.used)
            .filter_map(|a| obs_idx.get(a.pick_index).copied())
            .collect();
        for &k in used.iter().chain(&absorbed) {
            taken[k] = true;
        }
        taken[cand.seed] = true;
        events.push(Event {
            id: event_id(o.hypo.time),
            picks: ev_picks,
            origin: Some(o),
            magnitudes: Vec::new(),
            cmt: None,
            wphase: None,
            comment: String::new(),
            detection: Some(detection),
        });
        Some((used, absorbed))
    })?;
    events.sort_by(|a, b| {
        let t = |e: &Event| e.origin.as_ref().map_or(f64::INFINITY, |o| o.hypo.time);
        t(a).total_cmp(&t(b))
    });
    Ok(AssocOutcome { events, judged })
}

/// Whether the out-of-network solution `far` takes the place of the box's
/// accepted `near`: `far` is accepted, holds at least half of `near`'s
/// picks (the same arrivals), and its posterior odds against `near` are
/// above one. Each LLR carries an Occam factor that divides by its own
/// prior volume (`far_prior`, `near_prior`); with earthquakes as likely
/// per unit volume beyond the box as in it, the prior odds are the ratio
/// of those volumes, which cancels that division: the odds are
/// `LLR_far − LLR_near + ln(V_far / V_near)`.
fn supersedes(far: &Located, near: &Located, far_prior: &Prior, near_prior: &Prior) -> bool {
    if !far.judgement.accepted {
        return false;
    }
    let shared = near
        .obs_idx
        .iter()
        .filter(|k| far.obs_idx.contains(k))
        .count();
    let prior_odds = (far_prior.volume() / near_prior.volume()).ln();
    2 * shared >= near.obs_idx.len()
        && far.judgement.score.llr - near.judgement.score.llr + prior_odds > 0.0
}

/// The associator's station list (`cached`, else that of the picks'
/// stations) and each pick's place in it.
fn station_list<'a>(
    picks: &[Pick],
    stations: &StationIndex,
    cached: Option<&'a [AssocStation]>,
) -> (Cow<'a, [AssocStation]>, Vec<Option<usize>>) {
    match cached {
        Some(cached_list) => {
            let mut pos = std::collections::HashMap::with_capacity(cached_list.len());
            for (i, s) in cached_list.iter().enumerate() {
                pos.insert(s.code.as_str(), i);
            }
            let map = picks
                .iter()
                .map(|p| {
                    let code = crate::stations::receiver_id(&p.nslc.station_id());
                    pos.get(code.as_str()).copied()
                })
                .collect();
            (Cow::Borrowed(cached_list), map)
        }
        None => {
            let (list, map) = assoc_stations(picks, stations);
            (Cow::Owned(list), map)
        }
    }
}

/// A located, scored candidate ([`Run::judge`]).
struct Located {
    /// The last location.
    origin: Origin,
    /// Its picks, indices into the associator's picks.
    obs_idx: Vec<usize>,
    /// Those picks.
    picks: Vec<Pick>,
    /// The verdict.
    judgement: Judgement,
    /// When accepted, the free picks it absorbs ([`Run::absorbed`]).
    absorbed: Vec<usize>,
}

/// The model an out-of-network candidate's location was kept in.
#[derive(Clone, Copy)]
enum FarKept<'a> {
    /// A regional model (the chosen one or another region's), with the
    /// global table beyond 1000 km.
    Regional(&'a dyn TravelTimeModel),
    /// The global table for every station.
    Global,
}

/// What out-of-network candidates share ([`Run::judge_outer`]).
struct FarRun<'a> {
    models: &'a FarModels,
    /// The chosen model, where it holds ([`ResolvedModel::validity`]).
    chosen: &'a dyn TravelTimeModel,
    choice: &'a crate::models::ModelId,
    validity: Option<&'a crate::models::Validity>,
    outer: OuterConfig,
    judge: OuterJudge,
    /// The likelihood with the stations out to
    /// [`OuterConfig::max_station_km`] and τ raised by
    /// [`OuterJudge::llr_margin`].
    lcfg: LikelihoodConfig,
    /// The outer grid's area and depths.
    prior: Prior,
    /// The box, effective.
    inner: AssocConfig,
    /// The positions of the associator's stations.
    positions: Vec<(f64, f64)>,
}

impl<'a> FarRun<'a> {
    fn new(
        models: &'a FarModels,
        model: &'a ResolvedModel,
        cfg: &AutoLocateConfig,
        outer: &OuterConfig,
        area_km2: f64,
        run: &Run<'_>,
    ) -> Self {
        let mut lcfg = run.lcfg.clone();
        lcfg.max_r_km = outer.max_station_km;
        lcfg.threshold += cfg.outer_judge.llr_margin;
        let deepest = outer.depths.iter().copied().fold(0.0f64, f64::max);
        Self {
            models,
            chosen: model.model.as_ref(),
            choice: &model.choice.model,
            validity: model.validity.as_ref(),
            outer: outer.clone(),
            judge: cfg.outer_judge.clone(),
            lcfg,
            prior: Prior {
                area_km2,
                depth_range_km: deepest,
                span_s: run.prior.span_s,
            },
            inner: cfg.assoc.effective(),
            positions: run
                .receivers
                .iter()
                .flatten()
                .map(|r| (r.lat, r.lon))
                .collect(),
        }
    }

    /// `picks` located as the review desk locates an earthquake beyond its
    /// stations ([`locate_beyond`], from `start`): the chosen model where it
    /// holds, the other regions' models that hold the event, the global
    /// table, each with an unresolvable depth held and, with `search`, from
    /// its grid search as well; the kept one's model.
    fn locate(
        &self,
        picks: &[Pick],
        stations: &StationIndex,
        cfg: &LocateConfig,
        start: Hypocenter,
        search: bool,
    ) -> Option<(Origin, FarKept<'a>)> {
        let event = Event {
            picks: picks.to_vec(),
            ..Event::default()
        };
        let positions = picked_positions(&event, stations);
        let others = self
            .models
            .others_for(self.choice, &positions, Some((start.lat, start.lon)));
        let models = DeskModels {
            chosen: self.chosen,
            validity: self.validity,
            others: &others,
            global: self.models.global.as_ref(),
        };
        let desk = locate_beyond(&event, stations, &models, cfg, Some(start), search).ok()?;
        let kept = match desk.kept {
            Kept::Chosen => FarKept::Regional(self.chosen),
            Kept::Other(i) => FarKept::Regional(*others.get(i)?),
            Kept::Global => FarKept::Global,
        };
        Some((desk.origin, kept))
    }

    /// The travel times of `kept`: its regional model within 1000 km and
    /// the global table beyond, or the global table alone.
    fn split(&self, kept: FarKept<'a>) -> MagnitudeTravelTimes<'a> {
        let global = Some(self.models.global.as_ref());
        match kept {
            FarKept::Regional(m) => MagnitudeTravelTimes::new(Some(m), global, false),
            FarKept::Global => MagnitudeTravelTimes::new(None, global, true),
        }
    }

    /// The distance from `h`'s epicentre to the nearest station, km.
    fn nearest_km(&self, h: &Hypocenter) -> f64 {
        self.positions
            .iter()
            .map(|&(la, lo)| qn_core::geo::distance_km(h.lat, h.lon, la, lo))
            .fold(f64::INFINITY, f64::min)
    }

    /// Whether `h` lies where the outer grid is: outside the box, within
    /// [`OuterConfig::reach_km`] of a station, above its deepest node.
    fn holds(&self, h: &Hypocenter, nearest_km: f64) -> bool {
        let c = &self.inner;
        let in_box = h.lat >= c.lat_min.min(c.lat_max)
            && h.lat <= c.lat_max.max(c.lat_min)
            && h.lon >= c.lon_min.min(c.lon_max)
            && h.lon <= c.lon_max.max(c.lon_min);
        let deepest = self.outer.depths.iter().copied().fold(0.0f64, f64::max);
        !in_box
            && nearest_km <= self.outer.reach_km
            && h.depth_km.is_finite()
            && h.depth_km <= deepest
    }
}

/// What every candidate of one [`associate_and_judge`] run shares: the
/// run's picks and their places among the associator's, the stations and
/// their receivers, the model, the settings and the evidence.
struct Run<'a> {
    picks: &'a [Pick],
    stations: &'a StationIndex,
    cfg: &'a AutoLocateConfig,
    lcfg: LikelihoodConfig,
    tm: &'a dyn TravelTimeModel,
    tt: ModelTravelTimes<'a>,
    /// The evidence of the run's picks.
    run_ev: crate::likelihood::Evidence,
    /// The Occam factor's prior.
    prior: Prior,
    /// The associator's time origin.
    reference: Epoch,
    /// The associator's picks.
    ap: Vec<AssocPick>,
    /// Each associator pick's index among the run's picks.
    order: Vec<usize>,
    /// Each run pick's place among the associator's (`usize::MAX`: none).
    ap_of: Vec<usize>,
    /// Per station of the list, its receiver when the stations know it.
    receivers: Vec<Option<Receiver>>,
    /// Per station of the list, its associator picks.
    by_station: Vec<Vec<usize>>,
    /// The out-of-network candidates' models and settings, when searched.
    far: Option<FarRun<'a>>,
}

impl<'a> Run<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        picks: &'a [Pick],
        stations: &'a StationIndex,
        model: &'a ResolvedModel,
        cfg: &'a AutoLocateConfig,
        lcfg: LikelihoodConfig,
        source: &EvidenceSource,
        list: &[AssocStation],
        reference: Epoch,
        ap: Vec<AssocPick>,
        order: Vec<usize>,
    ) -> Self {
        let receivers: Vec<_> = list
            .iter()
            .map(|s| {
                let id = qn_core::StationId::parse(&s.code).unwrap_or_default();
                stations.get(&id).map(receiver_of)
            })
            .collect();
        let mut by_station: Vec<Vec<usize>> = vec![Vec::new(); list.len()];
        for (k, p) in ap.iter().enumerate() {
            by_station[p.sta].push(k);
        }
        let mut ap_of = vec![usize::MAX; picks.len()];
        for (k, &i) in order.iter().enumerate() {
            ap_of[i] = k;
        }
        let tm: &dyn TravelTimeModel = model.model.as_ref();
        let run_ev = source.evidence(picks);
        // The origin-time range: the association window, at most
        // `occam_span_s` (the calibrated false-event rate is per that range,
        // however long the analysed window).
        let prior = Prior::from_assoc(&cfg.assoc, source.window_s.min(lcfg.occam_span_s));
        Self {
            picks,
            stations,
            cfg,
            lcfg,
            tm,
            tt: ModelTravelTimes {
                model: tm,
                stations,
            },
            run_ev,
            prior,
            reference,
            ap,
            order,
            ap_of,
            receivers,
            by_station,
            far: None,
        }
    }

    /// Associator pick `k` as the run's pick.
    fn pick_of(&self, k: usize) -> Pick {
        self.picks[self.order[k]].clone()
    }

    /// Locates `cand` from its grid node and relocates it from the picks
    /// [`choose_picks`] gives it among those not `taken`, `rescan.passes`
    /// times; then scores the last location. `None` when a location fails.
    /// An out-of-network candidate is [`Self::judge_outer`]'s.
    fn judge(&self, cand: &crate::assoc::Candidate, taken: &[bool]) -> Option<Located> {
        if cand.outer {
            return self.judge_outer(cand, taken);
        }
        let (cfg, lcfg, rc) = (self.cfg, &self.lcfg, &self.cfg.rescan);
        let (picks, order) = (self.picks, &self.order);
        let mut obs_idx = cand.picks.clone();
        let mut start = Hypocenter {
            time: self.reference + cand.t0,
            lat: cand.lat,
            lon: cand.lon,
            depth_km: cand.depth,
        };
        let node = start;
        let mut origin = None;
        let mut rescans = true;
        for pass in 0..=rc.passes {
            let ev_picks: Vec<Pick> = obs_idx.iter().map(|&k| self.pick_of(k)).collect();
            let obs = observations(&ev_picks, self.stations);
            let Ok(o) = qn_locate::locate(self.tm, &obs, Some(start), &cfg.locate) else {
                return None;
            };
            start = o.hypo;
            if pass == rc.passes {
                origin = Some(o);
                break;
            }
            // Per station and phase, the free pick with the most evidence.
            let free: Vec<usize> = (0..self.ap.len())
                .filter(|&k| !taken[k] && self.receivers[self.ap[k].sta].is_some())
                .map(|k| order[k])
                .collect();
            let own: Vec<usize> = obs_idx.iter().map(|&k| order[k]).collect();
            let mut next: Vec<usize> =
                choose_picks(&o, &own, &free, picks, &self.run_ev, &self.tt, lcfg)
                    .into_iter()
                    .map(|i| self.ap_of[i])
                    .collect();
            next.sort_unstable();
            let site_phases = self
                .run_ev
                .sites
                .phases(next.iter().map(|&k| &picks[order[k]]));
            if site_phases < lcfg.min_phases {
                // Too few site phases left to be an event: judged as it stands.
                rescans = false;
                origin = Some(o);
                break;
            }
            obs_idx = next;
        }
        let o = origin?;
        let ev_picks: Vec<Pick> = obs_idx.iter().map(|&k| self.pick_of(k)).collect();
        let own: Vec<usize> = obs_idx.iter().map(|&k| order[k]).collect();
        let sc = self.score(&o, own);
        let gate = cfg.gate.passes(&o);
        let inside = inside_prior(&o.hypo, &cfg.assoc);
        let accepted = rescans && gate && inside && sc.accepted;
        let absorbed = if accepted {
            self.absorbed(&o, taken, self.tm)
        } else {
            Vec::new()
        };
        let judgement = Judgement {
            node,
            origin: o.clone(),
            picks: ev_picks.clone(),
            score: sc,
            gate,
            inside,
            rescans,
            accepted,
            outer: None,
            superseded: false,
        };
        Some(Located {
            origin: o,
            obs_idx,
            picks: ev_picks,
            judgement,
            absorbed,
        })
    }

    /// An out-of-network candidate: located from its node as the review
    /// desk locates ([`FarRun::locate`]), its picks chosen afresh in the
    /// kept model `rescan.passes` times, then scored there over the outer
    /// grid's prior, and checked by [`OuterJudge`].
    fn judge_outer(&self, cand: &crate::assoc::Candidate, taken: &[bool]) -> Option<Located> {
        let far = self.far.as_ref()?;
        let (cfg, rc) = (self.cfg, &self.cfg.rescan);
        let (picks, order) = (self.picks, &self.order);
        let mut obs_idx = cand.picks.clone();
        let mut start = Hypocenter {
            time: self.reference + cand.t0,
            lat: cand.lat,
            lon: cand.lon,
            depth_km: cand.depth,
        };
        let node = start;
        let mut last = None;
        let mut rescans = true;
        for pass in 0..=rc.passes {
            let ev_picks: Vec<Pick> = obs_idx.iter().map(|&k| self.pick_of(k)).collect();
            // The grid search once; the rescans refine its solution.
            let (o, kept) = far.locate(&ev_picks, self.stations, &cfg.locate, start, pass == 0)?;
            start = o.hypo;
            // Back in the box (or beyond reach): not an out-of-network
            // source, whatever the rescans would add.
            if pass == rc.passes || !far.holds(&o.hypo, far.nearest_km(&o.hypo)) {
                last = Some((o, kept));
                break;
            }
            let split = far.split(kept);
            let tt = ModelTravelTimes {
                model: &split,
                stations: self.stations,
            };
            let free: Vec<usize> = (0..self.ap.len())
                .filter(|&k| !taken[k] && self.receivers[self.ap[k].sta].is_some())
                .map(|k| order[k])
                .collect();
            let own: Vec<usize> = obs_idx.iter().map(|&k| order[k]).collect();
            let mut next: Vec<usize> =
                choose_picks(&o, &own, &free, picks, &self.run_ev, &tt, &far.lcfg)
                    .into_iter()
                    .map(|i| self.ap_of[i])
                    .collect();
            next.sort_unstable();
            let site_phases = self
                .run_ev
                .sites
                .phases(next.iter().map(|&k| &picks[order[k]]));
            if site_phases < far.lcfg.min_phases {
                rescans = false;
                last = Some((o, kept));
                break;
            }
            obs_idx = next;
        }
        let (o, kept) = last?;
        let split = far.split(kept);
        let tt = ModelTravelTimes {
            model: &split,
            stations: self.stations,
        };
        let ev_picks: Vec<Pick> = obs_idx.iter().map(|&k| self.pick_of(k)).collect();
        let own: Vec<usize> = obs_idx.iter().map(|&k| order[k]).collect();
        let mut candidate = Candidate::from_origin(&o, own);
        candidate.information = Some(laplace_information(
            &o.hypo,
            picks,
            &candidate.picks,
            &tt,
            &far.lcfg,
        ));
        let sc = score(&candidate, picks, &self.run_ev, &tt, &far.prior, &far.lcfg);
        let gate = QualityGate {
            max_rms: far.judge.max_rms_s,
        }
        .passes(&o);
        let nearest_km = far.nearest_km(&o.hypo);
        let inside = far.holds(&o.hypo, nearest_km);
        // The P sites the event holds (each chosen for its positive
        // evidence; the locator's residual weights, relative to a tight RMS,
        // may still zero a P 1 s off at 900 km), and the first P's front
        // against the kept model's at the same stations.
        let mut p_sites = std::collections::BTreeSet::new();
        let mut first: BTreeMap<StationId, Epoch> = BTreeMap::new();
        for p in ev_picks.iter().filter(|p| p.phase == Phase::P) {
            let id = p.nslc.station_id();
            p_sites.insert(self.run_ev.sites.site(&id));
            let t = first.entry(id).or_insert(p.time);
            *t = t.min(p.time);
        }
        let vapp_ratio = apparent_velocity_ratio(&o, &first, self.stations, &split);
        let f = far.judge.vapp_factor.max(1.0);
        let passes = p_sites.len() >= far.judge.min_p
            && vapp_ratio.is_finite()
            && vapp_ratio <= f
            && vapp_ratio >= 1.0 / f;
        let accepted = rescans && gate && inside && sc.accepted && passes;
        let absorbed = if accepted {
            self.absorbed(&o, taken, &split)
        } else {
            Vec::new()
        };
        let model = match kept {
            FarKept::Regional(m) => m.name().to_string(),
            FarKept::Global => far.models.global.name().to_string(),
        };
        let judgement = Judgement {
            node,
            origin: o.clone(),
            picks: ev_picks.clone(),
            score: sc,
            gate,
            inside,
            rescans,
            accepted,
            outer: Some(OuterCheck {
                p_sites: p_sites.len(),
                vapp_ratio,
                nearest_km,
                model,
                passes,
            }),
            superseded: false,
        };
        Some(Located {
            origin: o,
            obs_idx,
            picks: ev_picks,
            judgement,
            absorbed,
        })
    }

    /// The likelihood ratio of the location `o` with the run's picks `own`.
    fn score(&self, o: &Origin, own: Vec<usize>) -> Score {
        let (picks, lcfg) = (self.picks, &self.lcfg);
        // The Occam factor's spreads: the time terms' own curvature at the
        // solution (the locator's errors scale by the residual scatter,
        // undetermined with four phases).
        let mut candidate = Candidate::from_origin(o, own);
        candidate.information = Some(laplace_information(
            &o.hypo,
            picks,
            &candidate.picks,
            &self.tt,
            lcfg,
        ));
        score(&candidate, picks, &self.run_ev, &self.tt, &self.prior, lcfg)
    }

    /// The associator picks not `taken` that the accepted event at `o`
    /// absorbs: every one from a station's P window to its S window, in
    /// `tm`.
    fn absorbed(&self, o: &Origin, taken: &[bool], tm: &dyn TravelTimeModel) -> Vec<usize> {
        let rc = &self.cfg.rescan;
        let mut absorbed = Vec::new();
        for (si, rcv) in self.receivers.iter().enumerate() {
            let Some(rcv) = rcv else { continue };
            if self.by_station[si].iter().all(|&k| taken[k]) {
                continue; // nothing left to absorb here
            }
            let (Some((ttp, tp)), Some((tts, ts))) =
                (predict(tm, o, rcv, Phase::P), predict(tm, o, rcv, Phase::S))
            else {
                continue;
            };
            let lo = tp - rc.tolerance(Phase::P, ttp);
            let hi = ts + rc.tolerance(Phase::S, tts);
            for &k in &self.by_station[si] {
                let t = self.reference + self.ap[k].t;
                if !taken[k] && t >= lo && t <= hi {
                    absorbed.push(k);
                }
            }
        }
        absorbed
    }
}

/// The apparent velocity of a plane wave fitted to the observed first P
/// (`first`, per station) over that of one fitted to the P `tm` predicts
/// from `origin` at the same stations: about 1 for a front that comes from
/// where the location puts the source, well above it for a teleseism's
/// front fitted with a nearer source. NaN without four stations to fit.
fn apparent_velocity_ratio(
    origin: &Origin,
    first: &BTreeMap<StationId, Epoch>,
    stations: &StationIndex,
    tm: &dyn TravelTimeModel,
) -> f64 {
    let mut seen = Vec::new();
    let mut predicted = Vec::new();
    for (id, &t) in first {
        let Some(st) = stations.get(id) else { continue };
        let Some((_, tp)) = predict(tm, origin, &receiver_of(st), Phase::P) else {
            continue;
        };
        seen.push((st.lat, st.lon, t));
        predicted.push((st.lat, st.lon, tp));
    }
    let fit = |pts: &[(f64, f64, f64)]| crate::realtime::teleseism::plane_fit(pts).map(|f| f.0);
    match (fit(&seen), fit(&predicted)) {
        (Some(v), Some(m)) if v.is_finite() && m.is_finite() && m > 0.0 => v / m,
        _ => f64::NAN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Origin, Station};

    #[test]
    fn ids_and_gate() {
        let t = qn_core::time::from_ymdhms(2026, 9, 28, 18, 20, 45.2273);
        assert_eq!(event_id(t), "20260928182045.23");
        assert_eq!(event_id(f64::NAN), "");
        assert_eq!(
            event_id(qn_core::time::from_ymdhms(2026, 9, 28, 18, 20, 59.999)),
            "20260928182100.00"
        );
        let g = QualityGate::default();
        assert_eq!(g.max_rms, 3.0);
        let mut o = Origin {
            n_p: 2,
            n_s: 1,
            n_stations: 2,
            rms: 2.9,
            erh_km: f64::NAN,
            erz_km: 80.0,
            ..Default::default()
        };
        assert!(g.passes(&o), "counts and errors are the likelihood's");
        o.rms = 3.1;
        assert!(!g.passes(&o));
        o.rms = f64::NAN;
        assert!(!g.passes(&o));
        o.rms = 0.2;
        o.hypo.lat = f64::NAN;
        assert!(!g.passes(&o));
        // The grid's vote minima are the likelihood's structural floor, and
        // every pick the picker emits votes.
        let d = AutoLocateConfig::default();
        let l = &d.likelihood;
        assert_eq!(
            (d.assoc.min_p, d.assoc.min_picks, d.assoc.min_sta),
            (l.min_p, l.min_phases, l.min_stations)
        );
        assert_eq!((l.min_p, l.min_phases, l.min_stations), (2, 4, 3));
        let pick = qn_picker::PhaseNetConfig::default();
        assert_eq!(d.assoc.min_prob, pick.p_threshold.min(pick.s_threshold));
        assert_eq!(d.assoc.min_prob, picker_vote_floor());
        // The grid's sites are the likelihood's (co-located stations once).
        assert_eq!(
            (d.assoc.site_radius_km, d.assoc.site_elev_m),
            (l.site_radius_km, l.site_elev_m)
        );
        assert_eq!((l.site_radius_km, l.site_elev_m), (1.0, 100.0));
        assert_eq!(d.rescan.min_phases, 4);
        assert!(d.rescan.reselect);
        let lc = d.likelihood_config();
        assert_eq!(
            (lc.tol_p, lc.tol_s, lc.tol_frac),
            (d.rescan.tol_p, d.rescan.tol_s, d.rescan.frac)
        );
        // The association's windows: a P 2.6 s from its prediction at 28 s
        // of travel (about 190 km) is offered to the event; gdms-eq's
        // analyst rescan keeps 0.03.
        assert_eq!(d.rescan.frac, ASSOC_TOL_FRAC);
        assert!(lc.tolerance(Phase::P, 28.0) > 2.7);
        assert!(RescanConfig::default().tolerance(Phase::P, 28.0) < 2.4);
        // Old settings files (count fields in the gate) still parse.
        let old: AutoLocateConfig =
            serde_json::from_str(r#"{"gate": {"min_p": 4, "min_phases": 6, "max_rms": 1.0}}"#)
                .unwrap();
        assert_eq!(old.gate.max_rms, 1.0);
        assert_eq!(old.likelihood, LikelihoodConfig::default());
    }

    /// The rescan rule, taken alone: per station and phase the free pick
    /// with the most evidence within `tol + frac × tt` (for equal
    /// probabilities and rates, the closest one); nothing from unknown
    /// stations, other phases, non-finite times or a non-finite origin; and
    /// not a nearer pick of lower probability over a well-fitting sure one.
    #[test]
    fn rescan_matches_take_the_best_pick_per_station_and_phase() {
        let m = ResolvedModel::layered_only(
            qn_velocity::LayeredModel::from_vel_str("m", "0 6 3.5\n").unwrap(),
        );
        let tm: &dyn TravelTimeModel = m.model.as_ref();
        let idx = StationIndex::new([
            Station::new("TW", "A", 23.0, 121.0, 0.0),
            Station::new("TW", "B", 23.5, 121.0, 0.0),
            Station::new("TW", "C", 24.0, 121.0, 0.0),
        ]);
        let origin = Origin {
            hypo: Hypocenter {
                time: 1000.0,
                lat: 23.0,
                lon: 121.1,
                depth_km: 10.0,
            },
            ..Default::default()
        };
        let at = |sta: &str, phase: Phase| {
            let rcv = receiver_of(idx.get(&qn_core::StationId::new("TW", sta)).unwrap());
            predict(tm, &origin, &rcv, phase).unwrap()
        };
        let pick = |sta: &str, phase: Phase, time: f64| {
            Pick::manual(qn_core::Nslc::new("TW", sta, "", "BHZ"), phase, time)
        };
        let cfg = AutoLocateConfig::default();
        let rc = &cfg.rescan;
        let (tt_a, pa) = at("A", Phase::P);
        let (_, sa) = at("A", Phase::S);
        let (tt_b, pb) = at("B", Phase::P);
        let (_, pc) = at("C", Phase::P);
        let picks = vec![
            pick("A", Phase::P, pa + 1.0), // 0: farther
            pick("A", Phase::P, pa - 0.2), // 1: closest P at A
            pick("A", Phase::S, sa + 2.0), // 2: S within 2.5 s
            pick("B", Phase::P, pb + rc.tolerance(Phase::P, tt_b) + 0.01), // 3: just outside
            pick("C", Phase::P, f64::NAN), // 4: no time
            pick("C", Phase::P, pc + 0.3), // 5: taken
            pick("Z", Phase::P, pa),       // 6: unknown station
            pick("B", Phase::S, pb),       // 7: an S at the P time
        ];
        assert!(
            rc.tolerance(Phase::P, tt_a) > 1.5,
            "the window grows with tt"
        );
        let lc = cfg.likelihood_config();
        let src = |p: &[Pick]| EvidenceSource::from_picks(p, 600.0, 240.0, &lc);
        let matches = |o: &Origin, p: &[Pick]| rescan_matches(o, &[], p, &idx, tm, &cfg, &src(p));
        assert_eq!(matches(&origin, &picks), vec![1, 2, 5]);
        // Equally good picks: the first one.
        let tie = vec![pick("A", Phase::P, pa + 0.5), pick("A", Phase::P, pa - 0.5)];
        assert_eq!(matches(&origin, &tie), vec![0]);
        // A nearer pick of probability 0.42 does not beat a sure one 0.35 s
        // off; the closest-pick rule took the near one.
        let mut near = pick("A", Phase::P, pa - 0.05);
        near.probability = Some(0.42);
        let mut sure = pick("A", Phase::P, pa + 0.35);
        sure.probability = Some(0.95);
        assert_eq!(matches(&origin, &[near, sure]), vec![1]);
        let mut lost = origin.clone();
        lost.hypo.lat = f64::NAN;
        assert!(matches(&lost, &picks).is_empty());
        assert!(matches(&origin, &[]).is_empty());
    }

    /// The prior's support: the grid box, from the surface to the deepest
    /// node (edges included), with the box's defaults filling a zero box.
    #[test]
    fn inside_prior_is_the_grid_box_down_to_its_deepest_node() {
        let a = AssocConfig::default();
        let h = |lat: f64, lon: f64, depth_km: f64| Hypocenter {
            time: 0.0,
            lat,
            lon,
            depth_km,
        };
        assert!(inside_prior(&h(23.5, 121.0, 10.0), &a));
        assert!(inside_prior(&h(a.lat_min, a.lon_max, 250.0), &a));
        assert!(inside_prior(&h(24.0, 122.0, -1.0), &a), "above sea level");
        for out in [
            h(23.151, 124.633, 100.0), // east of the box
            h(22.761, 118.166, 2.2),   // west of it
            h(20.95, 121.6, 40.0),     // south of it
            h(22.8, 122.2, 250.9),     // below the deepest node
            h(23.5, 121.0, f64::NAN),
        ] {
            assert!(!inside_prior(&out, &a), "{out:?}");
        }
        // Reversed edges and a custom grid.
        let custom = AssocConfig {
            lat_min: 40.0,
            lat_max: 30.0,
            lon_min: -120.0,
            lon_max: -110.0,
            depths: vec![5.0, 20.0],
            ..AssocConfig::default()
        };
        assert!(inside_prior(&h(35.0, -115.0, 20.0), &custom));
        assert!(!inside_prior(&h(35.0, -115.0, 20.5), &custom));
        assert!(!inside_prior(&h(23.5, 121.0, 10.0), &custom));
        let zero = AssocConfig {
            lat_min: 0.0,
            lat_max: 0.0,
            lon_min: 0.0,
            lon_max: 0.0,
            depths: Vec::new(),
            ..AssocConfig::default()
        };
        assert!(inside_prior(&h(23.5, 121.0, 10.0), &zero));
    }

    #[test]
    fn no_picks_no_events() {
        let m = ResolvedModel::layered_only(
            qn_velocity::LayeredModel::from_vel_str("m", "0 6 3.5\n").unwrap(),
        );
        let idx = StationIndex::new([Station::new("TW", "A", 23.0, 121.0, 0.0)]);
        assert!(
            associate_and_locate(&[], &idx, &m, &AutoLocateConfig::default())
                .unwrap()
                .is_empty()
        );
    }
}
