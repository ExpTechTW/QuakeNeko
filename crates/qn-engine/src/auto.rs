//! Auto-pick steps 2–6 (DESIGN.md "Workspace", Auto-pick), the way SeisComP
//! chains scautopick → scanloc → scamp/scmag. They run on the analysis
//! worker over a copy of the workspace, after step 1 (the picker) and
//! before the session takes the result as one undo step:
//!
//! 2. *Replace*: earlier automatic picks inside `[t0, t1]` on the scope
//!    channels that are unassociated or belong to an unedited event are
//!    deleted, and such events left empty go. Edited events keep all their
//!    picks. A new pick within [`DUPLICATE_PICK_S`] of a pick that stays (same
//!    station and phase) is that arrival again and is not added.
//! 3. *Absorb*: each event with an origin in or near the window takes the
//!    free picks [`rescan_matches`] gives it, one per station and phase:
//!    the one with the most likelihood evidence for it, when positive.
//!    An edited event that gains picks gets `origin_stale`; an unedited one
//!    is relocated in step 5. A catalogue event without an origin predicts
//!    from its reference hypocentre; when it gains picks it is located in
//!    step 5 from the reference (a first location, not stale) and measured.
//! 4. *Associate*: [`associate_and_judge`] over the free picks in the
//!    window, each candidate judged by its likelihood ratio
//!    (`docs/ASSOCIATION.md`; the candidates are logged at debug on
//!    `qn_engine::auto`). Each accepted solution is a new event (not
//!    edited), with its verdict ([`WsEvent::detection`]). When a solution's
//!    grid node lies on the grid's edge (an offshore source beyond the
//!    stations' box), the grid widens on that side and the search runs
//!    again ([`GRID_WIDEN_ROUNDS`], [`GRID_WIDEN_CAP_DEG`]).
//!
//! Steps 3 and 4 share one evidence: the scope's waveforms give each
//! station's coverage and Pd noise and each P pick's Pd, the window's picks
//! the background pick rates, and the window is the Occam factor's span
//! (at most `LikelihoodConfig::occam_span_s`).
//! 5. *Locate* the unedited events steps 2–3 changed and the catalogue
//!    events step 3 gave their first picks, then *magnitudes* for the new
//!    and located events, from the scope's data.
//! 6. Every pick no event took stays unassociated.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use qn_core::traveltime::TravelTimeModel;
use qn_core::{Epoch, Hypocenter, Nslc, Phase, Pick, PickSource, StationId, Trace};
use qn_magnitude::{GfStore, MagnitudeConfig};
use qn_pipeline::assoc::{AssocConfig, AssocStation, assoc_stations};
use qn_pipeline::likelihood::EvidenceSource;
use qn_pipeline::locate::{locate_with_model, theoretical_arrivals};
use qn_pipeline::magnitude::{compute_magnitudes_full, other_hypocenters};
use qn_pipeline::models::ResolvedModel;
use qn_pipeline::stations::StationIndex;
use qn_pipeline::workflow::{AssocOutcome, AutoLocateConfig, associate_and_judge, rescan_matches};

use crate::event::{AutoSummary, file_safe_id, origin_unreliable};
use crate::frame::ArrivalMark;
use crate::workspace::{Workspace, WsEvent};

/// An event whose origin is up to this long before the window can still
/// have arrivals inside it.
const ABSORB_LEAD_S: f64 = 300.0;
/// A new pick this close to a pick that stays (same station and phase) is
/// the same arrival: the auto monitor's pool rule.
const DUPLICATE_PICK_S: f64 = 0.5;
/// The depth a catalogue reference without one is predicted from, km.
const REFERENCE_DEPTH_KM: f64 = 10.0;

/// What was picked: the window and the scope channels.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoWindow {
    pub t0: Epoch,
    pub t1: Epoch,
    pub channels: Vec<Nslc>,
}

/// What the steps need besides the workspace and the picks.
pub struct AutoContext<'a> {
    /// Station coordinates (and responses, for magnitudes).
    pub stations: &'a StationIndex,
    /// The auto monitor's choice: 3-D tables when built, else TW-H14 1-D.
    pub model: &'a ResolvedModel,
    /// The scope's waveforms, for magnitudes.
    pub traces: &'a [Trace],
    /// Association, location, rescan and gate (the grid box is widened by
    /// `grid_config`).
    pub locate: &'a AutoLocateConfig,
    /// `None`: no magnitudes.
    pub magnitude: Option<&'a MagnitudeConfig>,
    /// Optional Green's-function store for CMT (`Mw*` / focal mechanism / waveform fit).
    pub gf_store: Option<&'a GfStore>,
    /// Checked between steps and events.
    pub cancel: Option<&'a AtomicBool>,
}

/// How far outside Taiwan's association box a picked station may lie and
/// still widen the workbench's grid, km (from the station to the box's
/// nearest edge). The grid takes 1° around such stations, not around the
/// far ones: JP stations up to 2400 km away grew the prior volume, a
/// stricter Occam factor by about 2.7 nats per event, for hypocentres
/// where the TW-H14 1-D model does not hold anyway.
pub const GRID_STATION_REACH_KM: f64 = 300.0;

/// The association grid: Taiwan's box (the auto monitor's) widened to 1°
/// around the picked stations within [`GRID_STATION_REACH_KM`] of it, or,
/// when no picked station lies that near (a network elsewhere), the box of
/// all the picked stations plus 1°.
fn grid_config(
    picks: &[Pick],
    stations: &StationIndex,
    base: &AutoLocateConfig,
) -> AutoLocateConfig {
    let (list, _) = assoc_stations(picks, stations);
    let mut cfg = base.clone();
    if list.is_empty() {
        return cfg;
    }
    let b = &base.assoc;
    let near: Vec<AssocStation> = list
        .iter()
        .filter(|s| km_outside_box(b, s.lat, s.lon) <= GRID_STATION_REACH_KM)
        .cloned()
        .collect();
    if near.is_empty() {
        cfg.assoc = base.assoc.around_stations(&list, 1.0);
    } else {
        let around = base.assoc.around_stations(&near, 1.0);
        cfg.assoc.lat_min = b.lat_min.min(around.lat_min);
        cfg.assoc.lat_max = b.lat_max.max(around.lat_max);
        cfg.assoc.lon_min = b.lon_min.min(around.lon_min);
        cfg.assoc.lon_max = b.lon_max.max(around.lon_max);
    }
    cfg
}

/// How many times the association grid may widen toward a source beyond
/// it ([`associate_widening`]).
pub const GRID_WIDEN_ROUNDS: usize = 3;
/// How far beyond [`grid_config`]'s box the grid may widen on any side,
/// degrees: 5° (about 550 km) keeps the far side within the 1-D tables'
/// 900 km reach of the stations that pulled it there.
pub const GRID_WIDEN_CAP_DEG: f64 = 5.0;

/// Sides of the association box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sides {
    south: bool,
    north: bool,
    west: bool,
    east: bool,
}

impl Sides {
    fn any(self) -> bool {
        self.south || self.north || self.west || self.east
    }
}

/// The sides of `assoc`'s grid that a solution's grid node lies on (its
/// first or last row or column): those of the accepted solutions, and of
/// the ones rejected only because the locator took them outside the box.
/// The search found its best node at the edge: the source lies beyond.
/// The out-of-network grid's candidates do not count.
fn edge_sides(out: &AssocOutcome, assoc: &AssocConfig) -> Sides {
    let c = assoc.effective();
    let half = c.step / 2.0;
    let mut sides = Sides::default();
    for j in &out.judged {
        if j.outer.is_some() {
            continue; // the out-of-network grid's: beyond the box already
        }
        let beyond_only = !j.inside && j.gate && j.rescans && j.score.accepted;
        if !(j.accepted || beyond_only) {
            continue;
        }
        let n = &j.node;
        sides.south |= n.lat < c.lat_min + half;
        sides.north |= n.lat + c.step > c.lat_max + 1e-9;
        sides.west |= n.lon < c.lon_min + half;
        sides.east |= n.lon + c.step > c.lon_max + 1e-9;
    }
    sides
}

/// `assoc` widened on `sides` by its own extent (latitude for south and
/// north, longitude for west and east), no further than
/// [`GRID_WIDEN_CAP_DEG`] beyond `first` nor past the poles.
fn widen(assoc: &AssocConfig, sides: Sides, first: &AssocConfig) -> AssocConfig {
    let mut c = assoc.clone();
    let step = assoc.effective().step;
    let d_lat = (assoc.lat_max - assoc.lat_min).max(step);
    let d_lon = (assoc.lon_max - assoc.lon_min).max(step);
    let cap = GRID_WIDEN_CAP_DEG;
    if sides.south {
        c.lat_min = (assoc.lat_min - d_lat).max(first.lat_min - cap).max(-90.0);
    }
    if sides.north {
        c.lat_max = (assoc.lat_max + d_lat).min(first.lat_max + cap).min(90.0);
    }
    if sides.west {
        c.lon_min = (assoc.lon_min - d_lon).max(first.lon_min - cap);
    }
    if sides.east {
        c.lon_max = (assoc.lon_max + d_lon).min(first.lon_max + cap);
    }
    c
}

/// [`associate_and_judge`] on `cfg`'s grid, widened toward a source beyond
/// it: while a solution's grid node lies on the edge ([`edge_sides`]), the
/// grid widens on those sides ([`widen`]) and the search runs again, at
/// most [`GRID_WIDEN_ROUNDS`] times. A wider search is kept when it
/// accepts at least as many events (a wider prior is a stricter Occam
/// factor: a marginal event is not traded for it); one that fails (a grid
/// too large) or is cancelled keeps the last. The first search's error is
/// returned.
fn associate_widening(
    picks: &[Pick],
    ctx: &AutoContext,
    evidence: &EvidenceSource,
    cfg: &AutoLocateConfig,
) -> Result<(AssocOutcome, AutoLocateConfig), String> {
    let run = |cfg: &AutoLocateConfig| {
        associate_and_judge(picks, ctx.stations, ctx.model, cfg, None, Some(evidence))
            .map_err(|err| err.to_string())
    };
    let mut out = run(cfg)?;
    let mut cfg = cfg.clone();
    let first = cfg.assoc.clone();
    for _ in 0..GRID_WIDEN_ROUNDS {
        let sides = edge_sides(&out, &cfg.assoc);
        if !sides.any() || ctx.cancelled() {
            break;
        }
        let mut wider = cfg.clone();
        wider.assoc = widen(&cfg.assoc, sides, &first);
        if wider.assoc == cfg.assoc {
            break;
        }
        let a = &wider.assoc;
        log::debug!(
            target: "qn_engine::auto",
            "association grid widened to {:.2}–{:.2} N, {:.2}–{:.2} E ({sides:?})",
            a.lat_min, a.lat_max, a.lon_min, a.lon_max
        );
        match run(&wider) {
            Ok(next) if next.events.len() >= out.events.len() => {
                out = next;
                cfg = wider;
            }
            _ => break,
        }
    }
    Ok((out, cfg))
}

/// The distance from (`lat`, `lon`) to the nearest point of `box_`'s
/// latitude–longitude box, km (0 inside it).
fn km_outside_box(box_: &qn_pipeline::assoc::AssocConfig, lat: f64, lon: f64) -> f64 {
    let clamp = |v: f64, a: f64, b: f64| v.clamp(a.min(b), a.max(b));
    let edge_lat = clamp(lat, box_.lat_min, box_.lat_max);
    let edge_lon = clamp(lon, box_.lon_min, box_.lon_max);
    qn_core::geo::distance_km(lat, lon, edge_lat, edge_lon)
}

impl AutoWindow {
    /// Whether `pick` lies in `[t0, t1]`.
    fn holds(&self, pick: &Pick) -> bool {
        pick.time >= self.t0 && pick.time <= self.t1
    }
}

impl AutoContext<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|flag| flag.load(Ordering::SeqCst))
    }
}

/// What step 2 changed, for the steps after it.
struct Replaced {
    /// The unedited events that lost automatic picks.
    touched: BTreeSet<String>,
    /// Events step 2 left without picks; they are gone.
    emptied: BTreeSet<String>,
    /// The ids of the picks this run added.
    new_ids: BTreeSet<String>,
    /// The current event was among `emptied` (a placeholder is current).
    current_deleted: bool,
}

/// What step 3 changed.
struct Absorbed {
    /// Events that took free picks.
    extended: BTreeSet<String>,
    /// Of those, the catalogue events without an origin (first location).
    first_located: BTreeSet<String>,
}

/// Steps 2–6 on `ws` for the picker's `picks` over `window`. Progress is
/// `locating` and `magnitudes`, counting events. `Ok(None)` when cancelled
/// (`ws` is then a half-done copy to throw away).
///
/// The current event stays current. When it was deleted in step 2, or is
/// still empty and blank (what `new_event` adds), the earliest new event
/// becomes current and the blank one is dropped. An empty catalogue event
/// that took nothing stays current.
pub(crate) fn integrate(
    ws: &mut Workspace,
    picks: Vec<Pick>,
    window: &AutoWindow,
    ctx: &AutoContext,
    progress: &mut dyn FnMut(&str, u32, u32),
) -> Result<Option<AutoSummary>, String> {
    let mut replaced = replace(ws, picks, window);
    if ctx.cancelled() {
        return Ok(None);
    }
    let evidence = window_evidence(ws, window, ctx);
    let absorbed = absorb(ws, window, ctx, &evidence);
    if ctx.cancelled() {
        return Ok(None);
    }
    let Some(created) = associate(ws, window, ctx, &evidence, &mut replaced.new_ids)? else {
        return Ok(None);
    };
    let Some(measure) = locate_changed(ws, ctx, &replaced, &absorbed, &created, progress) else {
        return Ok(None);
    };
    if !measure_magnitudes(ws, ctx, &measure, progress) {
        return Ok(None);
    }
    let measured = if ctx.magnitude.is_some() {
        measure
    } else {
        Vec::new()
    };
    Ok(Some(finish(ws, &replaced, &absorbed, created, measured)))
}

/// Step 2: deletes the earlier automatic picks in the window on the scope
/// channels that are free or belong to an unedited event, and the events
/// that leaves empty (a placeholder becomes current when the current one
/// went), then adds the new `picks` that are not a kept arrival again.
fn replace(ws: &mut Workspace, picks: Vec<Pick>, window: &AutoWindow) -> Replaced {
    let original = ws.current_id().to_string();
    let unedited: BTreeSet<String> = ws
        .events()
        .iter()
        .filter(|e| !e.edited)
        .map(|e| e.id.clone())
        .collect();
    let channels: BTreeSet<&Nslc> = window.channels.iter().collect();
    let mut touched: BTreeSet<String> = BTreeSet::new();
    ws.picks_mut().retain(|entry| {
        let pick = &entry.pick;
        let replace = pick.source != PickSource::Manual
            && window.holds(pick)
            && channels.contains(&pick.nslc)
            && entry
                .event_id
                .as_ref()
                .is_none_or(|event| unedited.contains(event));
        if replace && let Some(event) = &entry.event_id {
            touched.insert(event.clone());
        }
        !replace
    });
    let emptied: BTreeSet<String> = touched
        .iter()
        .filter(|id| ws.event_picks(id).next().is_none())
        .cloned()
        .collect();
    if !emptied.is_empty() {
        ws.events_mut().retain(|e| !emptied.contains(&e.id));
    }
    let current_deleted = emptied.contains(&original);
    if current_deleted {
        let placeholder = ws.add_event(WsEvent::default());
        ws.set_current_unchecked(placeholder);
    }
    let mut kept: HashMap<(StationId, Phase), Vec<Epoch>> = HashMap::new();
    for entry in ws.picks() {
        let pick = &entry.pick;
        kept.entry((pick.nslc.station_id(), pick.phase))
            .or_default()
            .push(pick.time);
    }
    let mut new_ids: BTreeSet<String> = BTreeSet::new();
    for pick in picks {
        if !pick.time.is_finite() {
            continue;
        }
        let again = kept
            .get(&(pick.nslc.station_id(), pick.phase))
            .is_some_and(|times| {
                times
                    .iter()
                    .any(|t| (t - pick.time).abs() <= DUPLICATE_PICK_S)
            });
        if !again {
            new_ids.insert(ws.add_pick(pick, None));
        }
    }
    Replaced {
        touched,
        emptied,
        new_ids,
        current_deleted,
    }
}

/// The likelihood's evidence (docs/ASSOCIATION.md), once for steps 3 and
/// 4: each station's coverage (all its runs of data) and Pd noise from the
/// scope's waveforms, the pick rates over the window, and the window as
/// the Occam factor's time range (at most `occam_span_s`).
fn window_evidence(ws: &Workspace, window: &AutoWindow, ctx: &AutoContext) -> EvidenceSource {
    let (t0, t1) = (window.t0, window.t1);
    let span = t1 - t0;
    let window_picks: Vec<Pick> = ws
        .picks()
        .iter()
        .map(|e| &e.pick)
        .filter(|p| window.holds(p))
        .cloned()
        .collect();
    EvidenceSource::from_traces(
        ctx.traces,
        ctx.stations,
        0.5 * (t0 + t1),
        &window_picks,
        span,
        span,
        &ctx.locate.likelihood_config(),
    )
}

/// Step 3: each event with an origin in or near the window, earliest
/// first, takes the free picks [`rescan_matches`] gives it at stations and
/// phases it lacks. An edited event that took some goes stale.
fn absorb(
    ws: &mut Workspace,
    window: &AutoWindow,
    ctx: &AutoContext,
    evidence: &EvidenceSource,
) -> Absorbed {
    let (t0, t1) = (window.t0, window.t1);
    let mut near: Vec<(Epoch, String, qn_core::Origin)> = ws
        .events()
        .iter()
        .filter_map(|e| {
            let origin = absorb_origin(e)?;
            let t = origin.hypo.time;
            (t.is_finite() && t >= t0 - ABSORB_LEAD_S && t <= t1).then(|| (t, e.id.clone(), origin))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut extended: BTreeSet<String> = BTreeSet::new();
    let mut first_located: BTreeSet<String> = BTreeSet::new();
    for (_, id, origin) in &near {
        let free: Vec<usize> = free_inside(ws, window);
        if free.is_empty() {
            break;
        }
        let free_picks: Vec<Pick> = free.iter().map(|&i| ws.picks()[i].pick.clone()).collect();
        let own: Vec<Pick> = ws.event_picks(id).map(|e| e.pick.clone()).collect();
        let has: BTreeSet<(StationId, Phase)> =
            own.iter().map(|p| (p.nslc.station_id(), p.phase)).collect();
        let taken: Vec<usize> = rescan_matches(
            origin,
            &own,
            &free_picks,
            ctx.stations,
            ctx.model,
            ctx.locate,
            evidence,
        )
        .into_iter()
        .filter(|&k| !has.contains(&(free_picks[k].nslc.station_id(), free_picks[k].phase)))
        .map(|k| free[k])
        .collect();
        if taken.is_empty() {
            continue;
        }
        for &index in &taken {
            ws.picks_mut()[index].event_id = Some(id.clone());
        }
        extended.insert(id.clone());
        if ws.event(id).is_some_and(|e| e.origin.is_none()) {
            first_located.insert(id.clone());
        }
    }
    for id in &extended {
        if let Some(event) = ws.event_mut(id).filter(|e| e.edited) {
            event.origin_stale = event.origin.is_some();
            event.magnitudes_stale = !event.magnitudes.is_empty();
            event.dirty = true;
        }
    }
    Absorbed {
        extended,
        first_located,
    }
}

/// Step 4: [`associate_and_judge`] over the free picks in the window; each
/// accepted, reliable solution becomes a new event with its picks (those
/// not in the workspace are added and go into `new_ids`). Returns the new
/// events by origin time; `Ok(None)` when cancelled after the judging.
fn associate(
    ws: &mut Workspace,
    window: &AutoWindow,
    ctx: &AutoContext,
    evidence: &EvidenceSource,
    new_ids: &mut BTreeSet<String>,
) -> Result<Option<Vec<String>>, String> {
    let free: Vec<usize> = free_inside(ws, window);
    let free_ids: Vec<String> = free.iter().map(|&i| ws.picks()[i].id.clone()).collect();
    let free_picks: Vec<Pick> = free.iter().map(|&i| ws.picks()[i].pick.clone()).collect();
    let solutions = if free_picks.is_empty() {
        Vec::new()
    } else {
        let cfg = grid_config(&free_picks, ctx.stations, ctx.locate);
        let (out, _) = associate_widening(&free_picks, ctx, evidence, &cfg)?;
        for judgement in &out.judged {
            log::debug!(target: "qn_engine::auto", "auto-pick candidate {}", judgement.summary());
        }
        out.events
    };
    if ctx.cancelled() {
        return Ok(None);
    }
    let mut by_key: HashMap<(String, Phase, u64), Vec<usize>> = HashMap::new();
    for (k, pick) in free_picks.iter().enumerate() {
        by_key.entry(pick_key(pick)).or_default().push(k);
    }
    let mut created: Vec<(Epoch, String)> = Vec::new();
    for solution in solutions {
        let Some(origin) = solution.origin else {
            continue;
        };
        if origin_unreliable(&origin) {
            continue;
        }
        let mut members: Vec<String> = Vec::with_capacity(solution.picks.len());
        let mut extra: Vec<Pick> = Vec::new();
        for pick in solution.picks {
            if let Some(list) = by_key.get_mut(&pick_key(&pick))
                && !list.is_empty()
            {
                members.push(free_ids[list.remove(0)].clone());
            } else {
                extra.push(pick);
            }
        }
        if members.is_empty() && extra.is_empty() {
            continue;
        }
        let time = origin.hypo.time;
        let id = ws.add_event(WsEvent {
            name: file_safe_id(&solution.id),
            start: Some(origin.hypo),
            origin: Some(origin),
            detection: solution.detection,
            dirty: true,
            ..WsEvent::default()
        });
        for pick in extra {
            let pid = ws.add_pick(pick, None);
            new_ids.insert(pid.clone());
            members.push(pid);
        }
        ws.assign_in_order(&members, &id);
        created.push((time, id));
    }
    created.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(Some(created.into_iter().map(|(_, id)| id).collect()))
}

/// Step 5, locate: the unedited events steps 2–3 changed and the catalogue
/// events step 3 gave their first picks, then the predicted arrivals of
/// the `created` events. Progress `locating` counts both. Returns the
/// events to measure; `None` when cancelled.
fn locate_changed(
    ws: &mut Workspace,
    ctx: &AutoContext,
    replaced: &Replaced,
    absorbed: &Absorbed,
    created: &[String],
    progress: &mut dyn FnMut(&str, u32, u32),
) -> Option<Vec<String>> {
    let mut relocate: Vec<String> = absorbed
        .extended
        .iter()
        .chain(replaced.touched.difference(&replaced.emptied))
        .filter(|id| {
            absorbed.first_located.contains(*id) || ws.event(id).is_some_and(|e| !e.edited)
        })
        .cloned()
        .collect();
    relocate.sort();
    relocate.dedup();
    let total = as_u32(relocate.len() + created.len());
    let mut done = 0u32;
    progress("locating", 0, total);
    let mut measure: Vec<String> = Vec::new();
    for id in &relocate {
        if ctx.cancelled() {
            return None;
        }
        let Some(event) = ws.core_event(id) else {
            continue;
        };
        let start = ws.event(id).and_then(|e| {
            e.origin
                .as_ref()
                .map(|o| o.hypo)
                .or_else(|| absorb_origin(e).map(|o| o.hypo))
                .or(e.start)
        });
        let located = if event.picks.is_empty() {
            None
        } else {
            locate_with_model(&event, ctx.stations, ctx.model, &ctx.locate.locate, start).ok()
        };
        let arrivals = located
            .as_ref()
            .map(|origin| arrival_marks(ctx.model, &origin.hypo, ctx.stations));
        if let Some(entry) = ws.event_mut(id) {
            match (located, arrivals) {
                (Some(origin), Some(arrivals)) if !origin_unreliable(&origin) => {
                    entry.start = Some(origin.hypo);
                    entry.origin = Some(origin);
                    entry.arrivals = Arc::new(arrivals);
                    entry.origin_stale = false;
                    entry.fallback_1d = false;
                    measure.push(id.clone());
                }
                _ => {
                    entry.origin_stale = entry.origin.is_some();
                    entry.magnitudes_stale = !entry.magnitudes.is_empty();
                }
            }
            entry.dirty = true;
        }
        done += 1;
        progress("locating", done, total);
    }
    for id in created {
        let hypo = ws.event(id).and_then(|e| e.origin.as_ref().map(|o| o.hypo));
        if let (Some(hypo), Some(entry)) = (hypo, ws.event_mut(id)) {
            entry.arrivals = Arc::new(arrival_marks(ctx.model, &hypo, ctx.stations));
        }
        measure.push(id.clone());
        done += 1;
        progress("locating", done, total);
    }
    Some(measure)
}

/// Step 5, magnitudes for the events `measure`, when the context asks for
/// them, from the scope's data. Progress `magnitudes`. `false` when
/// cancelled.
fn measure_magnitudes(
    ws: &mut Workspace,
    ctx: &AutoContext,
    measure: &[String],
    progress: &mut dyn FnMut(&str, u32, u32),
) -> bool {
    let Some(mc) = ctx.magnitude else {
        return true;
    };
    let located: Vec<qn_core::Event> = ws
        .events()
        .iter()
        .filter(|e| e.origin.is_some())
        .filter_map(|e| ws.core_event(&e.id))
        .collect();
    let total = as_u32(measure.len());
    progress("magnitudes", 0, total);
    for (k, id) in measure.iter().enumerate() {
        if ctx.cancelled() {
            return false;
        }
        let Some(event) = ws.core_event(id) else {
            continue;
        };
        let others = other_hypocenters(&event, &located);
        let model: &dyn TravelTimeModel = ctx.model;
        let outcome = compute_magnitudes_full(
            &event,
            ctx.stations.stations(),
            ctx.traces,
            Some(model),
            &others,
            mc,
            ctx.gf_store,
        );
        if let Some(entry) = ws.event_mut(id) {
            entry.magnitudes = outcome.magnitudes;
            entry.magnitude_diagnostics = outcome.diagnostics;
            entry.magnitude_qualifiers = outcome.qualifiers;
            entry.cmt = outcome.cmt;
            entry.magnitudes_stale = false;
        }
        progress("magnitudes", as_u32(k + 1), total);
    }
    true
}

/// Step 6: what stayed free stays unassociated; counts this run's picks
/// and settles the current event.
fn finish(
    ws: &mut Workspace,
    replaced: &Replaced,
    absorbed: &Absorbed,
    created: Vec<String>,
    measured: Vec<String>,
) -> AutoSummary {
    let new_ids = &replaced.new_ids;
    let associated = ws
        .picks()
        .iter()
        .filter(|e| new_ids.contains(&e.id) && e.event_id.is_some())
        .count();
    let unassociated = ws
        .picks()
        .iter()
        .filter(|e| new_ids.contains(&e.id) && e.event_id.is_none())
        .count();
    let current_blank = ws.event(ws.current_id()).is_some_and(WsEvent::is_blank)
        && ws.event_picks(ws.current_id()).next().is_none();
    if (replaced.current_deleted || current_blank)
        && let Some(first) = created.first()
    {
        let left = ws.current_id().to_string();
        ws.select(first);
        ws.drop_if_blank(&left);
    }
    AutoSummary {
        events: created.len() + absorbed.extended.len(),
        associated,
        unassociated,
        created,
        measured,
    }
}

/// The origin step 3 predicts from: the event's own, else its catalogue
/// reference's hypocentre ([`REFERENCE_DEPTH_KM`] when it has no depth).
fn absorb_origin(event: &WsEvent) -> Option<qn_core::Origin> {
    if let Some(origin) = &event.origin {
        return Some(origin.clone());
    }
    let reference = event.reference.as_ref()?;
    let mut hypo = reference.hypocenter();
    if !hypo.depth_km.is_finite() {
        hypo.depth_km = REFERENCE_DEPTH_KM;
    }
    Some(qn_core::Origin {
        hypo,
        ..qn_core::Origin::default()
    })
}

/// Indices of the unassociated picks inside the window.
fn free_inside(ws: &Workspace, window: &AutoWindow) -> Vec<usize> {
    ws.picks()
        .iter()
        .enumerate()
        .filter(|(_, e)| e.event_id.is_none() && window.holds(&e.pick))
        .map(|(i, _)| i)
        .collect()
}

/// A pick as `associate_and_locate` returns a copy of it.
fn pick_key(pick: &Pick) -> (String, Phase, u64) {
    (pick.nslc.to_string(), pick.phase, pick.time.to_bits())
}

/// The arrivals the model predicts at every station, for the wave rows.
fn arrival_marks(
    model: &ResolvedModel,
    hypo: &Hypocenter,
    stations: &StationIndex,
) -> Vec<(String, ArrivalMark)> {
    theoretical_arrivals(model, hypo, stations)
        .into_iter()
        .map(|arrival| {
            (
                arrival.receiver_id,
                ArrivalMark {
                    phase: arrival.phase.to_string(),
                    time: arrival.time,
                },
            )
        })
        .collect()
}

fn as_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::EditResult;
    use crate::workspace::WsPick;
    use qn_core::traveltime::Source;
    use qn_core::{MagType, Magnitude, Station};
    use qn_velocity::LayeredModel;

    const STATIONS: [(&str, f64, f64); 10] = [
        ("A", 24.0, 121.6),
        ("B", 23.5, 121.4),
        ("C", 23.1, 121.2),
        ("D", 24.4, 121.7),
        ("E", 23.9, 121.0),
        ("F", 23.0, 120.6),
        ("G", 24.2, 120.7),
        ("H", 23.6, 120.9),
        ("I", 22.8, 121.0),
        ("J", 24.6, 121.2),
    ];

    const FIRST: Hypocenter = Hypocenter {
        time: 1_000.0,
        lat: 23.7,
        lon: 121.3,
        depth_km: 10.0,
    };

    const SECOND: Hypocenter = Hypocenter {
        time: 1_300.0,
        lat: 23.3,
        lon: 120.9,
        depth_km: 15.0,
    };

    struct Setup {
        stations: StationIndex,
        model: ResolvedModel,
        locate: AutoLocateConfig,
    }

    impl Setup {
        fn new() -> Self {
            let layered = LayeredModel::from_vel_str(
                "TW-H14",
                &qn_velocity::gz::read_to_string(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../assets/traveltime/regional/taiwan/taiwan_h14_1d.vel.gz"
                ))
                .expect("the bundled H14 model"),
            )
            .expect("H14 model");
            Setup {
                stations: StationIndex::new(
                    STATIONS
                        .iter()
                        .map(|&(sta, lat, lon)| Station::new("TW", sta, lat, lon, 0.0)),
                ),
                model: ResolvedModel::layered_only(layered),
                locate: AutoLocateConfig::default(),
            }
        }

        fn context<'a>(&'a self, cancel: Option<&'a AtomicBool>) -> AutoContext<'a> {
            AutoContext {
                stations: &self.stations,
                model: &self.model,
                traces: &[],
                locate: &self.locate,
                magnitude: None,
                gf_store: None,
                cancel,
            }
        }

        fn arrival(&self, sta: &str, phase: Phase, quake: &Hypocenter) -> Epoch {
            let rcv = self
                .stations
                .receiver(&StationId::new("TW", sta))
                .expect("station");
            let src = Source {
                lat: quake.lat,
                lon: quake.lon,
                depth_km: quake.depth_km,
            };
            let tt = self.model.travel_time(phase, &src, &rcv).expect("tt");
            quake.time + tt.time
        }

        /// The auto picker's P (vertical) and S (north) at `stations` for `quake`.
        fn quake(&self, quake: &Hypocenter, stations: &[&str]) -> Vec<Pick> {
            stations
                .iter()
                .flat_map(|sta| {
                    [
                        automatic(sta, "BHZ", Phase::P, self.arrival(sta, Phase::P, quake)),
                        automatic(sta, "BHN", Phase::S, self.arrival(sta, Phase::S, quake)),
                    ]
                })
                .collect()
        }
    }

    fn automatic(sta: &str, cha: &str, phase: Phase, time: Epoch) -> Pick {
        let mut pick = Pick::manual(Nslc::new("TW", sta, "", cha), phase, time);
        pick.source = PickSource::Ml(qn_picker::PhaseNet::MODEL_NAME.into());
        pick.probability = Some(0.7);
        pick
    }

    fn all() -> Vec<&'static str> {
        STATIONS.iter().map(|s| s.0).collect()
    }

    /// Three P that fit no earthquake (50 s apart over 150 km, then later).
    fn noise() -> Vec<Pick> {
        vec![
            automatic("A", "BHZ", Phase::P, 1_150.0),
            automatic("F", "BHZ", Phase::P, 1_200.0),
            automatic("J", "BHZ", Phase::P, 1_450.0),
        ]
    }

    fn window() -> AutoWindow {
        AutoWindow {
            t0: 900.0,
            t1: 1_600.0,
            channels: STATIONS
                .iter()
                .flat_map(|s| ["BHZ", "BHN", "BHE"].map(|cha| Nslc::new("TW", s.0, "", cha)))
                .collect(),
        }
    }

    fn both_quakes(setup: &Setup) -> Vec<Pick> {
        let mut picks = setup.quake(&FIRST, &all());
        picks.extend(setup.quake(&SECOND, &all()));
        picks.extend(noise());
        picks
    }

    fn run(
        ws: &mut Workspace,
        picks: Vec<Pick>,
        setup: &Setup,
        stages: &mut Vec<(String, u32, u32)>,
    ) -> AutoSummary {
        let mut progress = |stage: &str, done: u32, total: u32| {
            stages.push((stage.to_string(), done, total));
        };
        integrate(ws, picks, &window(), &setup.context(None), &mut progress)
            .expect("integrate")
            .expect("not cancelled")
    }

    fn event_near<'a>(ws: &'a Workspace, quake: &Hypocenter) -> &'a WsEvent {
        ws.events()
            .iter()
            .find(|e| {
                e.origin
                    .as_ref()
                    .is_some_and(|o| (o.hypo.time - quake.time).abs() < 2.0)
            })
            .unwrap_or_else(|| panic!("no event near {}", quake.time))
    }

    fn assert_near(origin: &qn_core::Origin, quake: &Hypocenter) {
        let h = origin.hypo;
        assert!((h.time - quake.time).abs() < 0.3, "{h:?}");
        assert!((h.lat - quake.lat).abs() < 0.05, "{h:?}");
        assert!((h.lon - quake.lon).abs() < 0.05, "{h:?}");
        assert!((h.depth_km - quake.depth_km).abs() < 5.0, "{h:?}");
    }

    #[test]
    fn two_earthquakes_become_two_events_and_noise_stays_unassociated() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let mut stages = Vec::new();
        let summary = run(&mut ws, both_quakes(&setup), &setup, &mut stages);
        assert_eq!(summary.events, 2);
        assert_eq!(summary.created.len(), 2);
        assert_eq!(summary.associated, 40);
        assert_eq!(summary.unassociated, 3);
        assert_eq!(ws.events().len(), 2, "the blank e1 went");
        assert!(ws.event("e1").is_none());
        let first = event_near(&ws, &FIRST);
        let second = event_near(&ws, &SECOND);
        assert_eq!(summary.created, [first.id.clone(), second.id.clone()]);
        assert_eq!(ws.current_id(), first.id, "the earliest new event");
        for (event, quake) in [(first, &FIRST), (second, &SECOND)] {
            assert_near(event.origin.as_ref().unwrap(), quake);
            assert_eq!(ws.event_picks(&event.id).count(), 20);
            assert!(event.dirty && !event.edited && !event.origin_stale);
            assert!(event.name.starts_with("19700101"), "{}", event.name);
            assert_eq!(event.arrivals.len(), 20, "P and S at every station");
            assert!(event.start.is_some());
        }
        // Every station carries two P (one per event) and A three.
        for (sta, _, _) in STATIONS {
            let p = ws
                .picks()
                .iter()
                .filter(|e| e.pick.nslc.sta == sta && e.pick.phase == Phase::P)
                .count();
            assert_eq!(p, if ["A", "F", "J"].contains(&sta) { 3 } else { 2 });
        }
        assert_eq!(ws.unassociated(), 3);
        assert_eq!(
            stages,
            [
                ("locating".to_string(), 0, 2),
                ("locating".to_string(), 1, 2),
                ("locating".to_string(), 2, 2),
            ],
            "no magnitudes without a configuration"
        );
        // Each arrival points at its own pick.
        let core = ws.core_event(&first.id).unwrap();
        for arrival in &core.origin.as_ref().unwrap().arrivals {
            let pick = &core.picks[arrival.pick_index];
            assert_eq!(Some(pick.phase), arrival.phase);
            assert_eq!(pick.nslc.station_id(), arrival.nslc.station_id());
        }
    }

    #[test]
    fn a_rerun_replaces_unedited_events_and_keeps_edited_ones() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        run(&mut ws, both_quakes(&setup), &setup, &mut Vec::new());
        let edited = event_near(&ws, &FIRST).id.clone();
        let replaced = event_near(&ws, &SECOND).id.clone();
        let moved = ws
            .event_picks(&edited)
            .find(|e| e.pick.nslc.sta == "C" && e.pick.phase == Phase::P)
            .unwrap()
            .id
            .clone();
        let time = ws.pick(&moved).unwrap().pick.time + 0.3;
        assert_eq!(ws.move_pick(&moved, time), EditResult::Applied);
        ws.event_mut(&edited).unwrap().edited = true;
        let origin = ws.event(&edited).unwrap().origin.clone();
        let picks_before = ws.picks().len();

        let summary = run(&mut ws, both_quakes(&setup), &setup, &mut Vec::new());
        assert_eq!(summary.events, 1);
        assert_eq!(summary.associated, 20);
        assert_eq!(summary.unassociated, 3);
        assert_eq!(
            ws.picks().len(),
            picks_before,
            "no duplicates of kept picks"
        );
        assert_eq!(ws.current_id(), edited, "the current event stays");
        let kept = ws.event(&edited).unwrap();
        assert_eq!(kept.origin, origin, "an edited event is not relocated");
        assert!(!kept.origin_stale);
        let manual = ws.pick(&moved).unwrap();
        assert_eq!(manual.event_id.as_deref(), Some(edited.as_str()));
        assert_eq!(manual.pick.source, PickSource::Manual);
        assert_eq!(manual.pick.time, time);
        assert_eq!(ws.event_picks(&edited).count(), 20);
        assert!(ws.event(&replaced).is_none(), "the unedited event went");
        let again = event_near(&ws, &SECOND);
        assert_ne!(again.id, replaced, "ids are not reused");
        assert_eq!(summary.created, std::slice::from_ref(&again.id));
        assert_eq!(ws.event_picks(&again.id).count(), 20);
        assert_eq!(ws.events().len(), 2);
    }

    #[test]
    fn an_edited_event_absorbs_a_matching_free_pick_and_goes_stale() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let manual: Vec<Pick> = setup
            .quake(&FIRST, &["A", "B", "C", "D", "E", "F"])
            .into_iter()
            .map(|mut pick| {
                pick.source = PickSource::Manual;
                pick.probability = None;
                pick
            })
            .collect();
        let id = ws.add_with_picks(
            WsEvent {
                origin: Some(qn_core::Origin {
                    hypo: FIRST,
                    ..qn_core::Origin::default()
                }),
                magnitudes: vec![Magnitude {
                    mag_type: MagType::ML,
                    value: 3.1,
                    uncertainty: 0.1,
                    station_magnitudes: Vec::new(),
                }],
                edited: true,
                ..WsEvent::default()
            },
            manual,
        );
        ws.select(&id);
        let mut picks = setup.quake(&FIRST, &["A", "B", "C", "D", "E", "F", "G"]);
        picks.extend(noise());
        let summary = run(&mut ws, picks, &setup, &mut Vec::new());
        assert_eq!(summary.events, 1, "one event extended");
        assert!(summary.created.is_empty());
        assert_eq!(summary.associated, 2, "G's P and S");
        assert_eq!(summary.unassociated, 3);
        let event = ws.event(&id).unwrap();
        assert!(event.origin_stale && event.magnitudes_stale && event.dirty);
        assert_eq!(event.origin.as_ref().unwrap().hypo, FIRST, "not relocated");
        let g: Vec<&WsPick> = ws
            .event_picks(&id)
            .filter(|e| e.pick.nslc.sta == "G")
            .collect();
        assert_eq!(g.len(), 2);
        assert!(g.iter().all(|e| e.pick.source != PickSource::Manual));
        assert_eq!(ws.event_picks(&id).count(), 14);
        assert_eq!(ws.current_id(), id);
    }

    #[test]
    fn an_unedited_event_takes_new_stations_and_is_relocated() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let start = Hypocenter {
            lat: FIRST.lat + 0.1,
            ..FIRST
        };
        let id = ws.add_with_picks(
            WsEvent {
                origin: Some(qn_core::Origin {
                    hypo: start,
                    ..qn_core::Origin::default()
                }),
                ..WsEvent::default()
            },
            setup.quake(&FIRST, &["A", "B", "C", "D", "E", "F"]),
        );
        // Only G is picked again, so the event's automatic picks stay.
        let mut only_g = window();
        only_g.channels.retain(|n| n.sta == "G");
        let picks = setup.quake(&FIRST, &["G"]);
        let summary = integrate(
            &mut ws,
            picks,
            &only_g,
            &setup.context(None),
            &mut |_, _, _| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(summary.events, 1);
        assert_eq!(summary.associated, 2);
        let event = ws.event(&id).unwrap();
        assert_eq!(ws.event_picks(&id).count(), 14);
        assert!(!event.origin_stale && event.dirty);
        assert_near(event.origin.as_ref().unwrap(), &FIRST);
        assert_eq!(event.arrivals.len(), 20);
    }

    fn catalogue(quake: &Hypocenter, depth_km: Option<f64>) -> WsEvent {
        WsEvent {
            reference: Some(crate::event::Reference {
                catalog_id: "us7000abcd".into(),
                time: quake.time + 0.8,
                lat: quake.lat + 0.03,
                lon: quake.lon - 0.03,
                depth_km,
                magnitude: Some(4.2),
                mag_type: Some("mb".into()),
                place: "Taiwan".into(),
            }),
            edited: true,
            ..WsEvent::default()
        }
    }

    /// A catalogue event (reference, no origin) takes its earthquake's picks
    /// by the rescan rule from the reference hypocentre, is located from it
    /// (fresh, not stale), stays current, and leaves the other earthquake
    /// to a new event.
    #[test]
    fn a_catalogue_event_takes_its_own_earthquake() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let id = ws.add_event(catalogue(&FIRST, None));
        ws.select(&id);
        ws.drop_if_blank("e1");
        let summary = run(&mut ws, both_quakes(&setup), &setup, &mut Vec::new());
        assert_eq!(ws.current_id(), id, "the catalogue event stays current");
        assert_eq!(summary.events, 2, "one taken, one created");
        assert_eq!(summary.created.len(), 1);
        assert_eq!(summary.associated, 40);
        assert_eq!(
            ws.event_picks(&id).count(),
            20,
            "one P and one S per station"
        );
        let event = ws.event(&id).unwrap();
        assert_near(event.origin.as_ref().expect("located"), &FIRST);
        assert!(!event.origin_stale && !event.magnitudes_stale);
        assert!(event.edited && event.dirty);
        assert_eq!(event.arrivals.len(), 20);
        let other = ws.event(&summary.created[0]).unwrap();
        assert_near(other.origin.as_ref().unwrap(), &SECOND);
        assert_eq!(ws.events().len(), 2, "no duplicate for the catalogue quake");
    }

    #[test]
    fn a_catalogue_event_that_takes_nothing_stays_empty_and_current() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let far = Hypocenter {
            time: 5_000.0,
            ..FIRST
        };
        let id = ws.add_event(catalogue(&far, Some(12.0)));
        ws.select(&id);
        let summary = run(&mut ws, both_quakes(&setup), &setup, &mut Vec::new());
        assert_eq!(summary.created.len(), 2);
        assert_eq!(ws.current_id(), id);
        let event = ws.event(&id).unwrap();
        assert!(event.origin.is_none() && !event.origin_stale && !event.dirty);
        assert_eq!(ws.event_picks(&id).count(), 0);
    }

    #[test]
    fn the_current_event_stays_when_it_has_picks() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        ws.place(Nslc::new("TW", "A", "", "BHZ"), Phase::P, 5_000.0);
        let summary = run(&mut ws, both_quakes(&setup), &setup, &mut Vec::new());
        assert_eq!(summary.created.len(), 2);
        assert_eq!(ws.current_id(), "e1");
        assert_eq!(ws.events().len(), 3);
    }

    #[test]
    fn noise_alone_makes_no_event() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let mut stages = Vec::new();
        let summary = run(&mut ws, noise(), &setup, &mut stages);
        assert_eq!(summary.events, 0);
        assert_eq!(summary.associated, 0);
        assert_eq!(summary.unassociated, 3);
        assert_eq!(ws.current_id(), "e1");
        assert_eq!(ws.events().len(), 1);
        assert_eq!(ws.unassociated(), 3);
        assert_eq!(stages, [("locating".to_string(), 0, 0)]);
        // A re-run replaces them rather than piling up.
        run(&mut ws, noise(), &setup, &mut Vec::new());
        assert_eq!(ws.picks().len(), 3);
        assert!(ws.pick("p1").is_none(), "replaced with new ids");
    }

    #[test]
    fn a_cancelled_run_returns_nothing() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let cancel = AtomicBool::new(true);
        let out = integrate(
            &mut ws,
            both_quakes(&setup),
            &window(),
            &setup.context(Some(&cancel)),
            &mut |_, _, _| {},
        );
        assert_eq!(out, Ok(None));
    }

    /// A new pick within [`DUPLICATE_PICK_S`] of a pick that stays (same
    /// station and phase, any channel) is that arrival again. Picks this
    /// run adds do not count, nor does a kept pick without a time; a new
    /// pick without a time is dropped.
    #[test]
    fn a_new_pick_near_a_kept_one_is_the_same_arrival() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        ws.place(Nslc::new("TW", "A", "", "BHZ"), Phase::P, 1_000.0);
        ws.place(Nslc::new("TW", "B", "", "BHZ"), Phase::P, 1_100.0);
        ws.picks_mut()[1].pick.time = f64::NAN;
        let picks = vec![
            automatic("A", "BHN", Phase::P, 1_000.5),
            automatic("A", "BHZ", Phase::P, 1_000.51),
            automatic("A", "BHZ", Phase::S, 1_000.0),
            automatic("B", "BHZ", Phase::P, 1_100.0),
            automatic("C", "BHZ", Phase::P, 1_450.0),
            automatic("C", "BHZ", Phase::P, 1_450.2),
            automatic("D", "BHZ", Phase::P, f64::NAN),
        ];
        let summary = run(&mut ws, picks, &setup, &mut Vec::new());
        assert_eq!(summary.events, 0);
        assert_eq!(summary.unassociated, 5);
        let added: Vec<(&str, &str, Phase, Epoch)> = ws.picks()[2..]
            .iter()
            .map(|e| {
                let p = &e.pick;
                (p.nslc.sta.as_str(), p.nslc.cha.as_str(), p.phase, p.time)
            })
            .collect();
        assert_eq!(
            added,
            [
                ("A", "BHZ", Phase::P, 1_000.51),
                ("A", "BHZ", Phase::S, 1_000.0),
                ("B", "BHZ", Phase::P, 1_100.0),
                ("C", "BHZ", Phase::P, 1_450.0),
                ("C", "BHZ", Phase::P, 1_450.2),
            ]
        );
        assert_eq!(ws.picks()[0].pick.time, 1_000.0, "the kept pick stays");
    }

    /// Progress counts the relocated events, then the new ones, then the
    /// magnitudes of both.
    #[test]
    fn progress_counts_relocated_then_new_events_then_magnitudes() {
        let setup = Setup::new();
        let mut ws = Workspace::new();
        let start = Hypocenter {
            lat: FIRST.lat + 0.1,
            ..FIRST
        };
        let id = ws.add_with_picks(
            WsEvent {
                origin: Some(qn_core::Origin {
                    hypo: start,
                    ..qn_core::Origin::default()
                }),
                ..WsEvent::default()
            },
            setup.quake(&FIRST, &["A", "B", "C", "D", "E", "F"]),
        );
        let mut only_g = window();
        only_g.channels.retain(|n| n.sta == "G");
        let mut picks = setup.quake(&FIRST, &["G"]);
        picks.extend(setup.quake(&SECOND, &all()));
        let magnitude = MagnitudeConfig::default();
        let ctx = AutoContext {
            magnitude: Some(&magnitude),
            ..setup.context(None)
        };
        let mut stages = Vec::new();
        let summary = integrate(&mut ws, picks, &only_g, &ctx, &mut |stage, done, total| {
            stages.push((stage.to_string(), done, total));
        })
        .unwrap()
        .unwrap();
        assert_eq!(summary.events, 2);
        assert_eq!(summary.created.len(), 1);
        assert_eq!(ws.event_picks(&id).count(), 14);
        let stage = |s: &str, done: u32, total: u32| (s.to_string(), done, total);
        assert_eq!(
            stages,
            [
                stage("locating", 0, 2),
                stage("locating", 1, 2),
                stage("locating", 2, 2),
                stage("magnitudes", 0, 2),
                stage("magnitudes", 1, 2),
                stage("magnitudes", 2, 2),
            ]
        );
    }

    /// Cancelling while new events are placed takes effect at the
    /// magnitudes; without magnitudes the run finishes.
    #[test]
    fn a_cancel_during_locating_stops_at_the_next_check() {
        let setup = Setup::new();
        let magnitude = MagnitudeConfig::default();
        for with_magnitudes in [false, true] {
            let cancel = AtomicBool::new(false);
            let ctx = AutoContext {
                magnitude: with_magnitudes.then_some(&magnitude),
                ..setup.context(Some(&cancel))
            };
            let mut ws = Workspace::new();
            let out = integrate(
                &mut ws,
                both_quakes(&setup),
                &window(),
                &ctx,
                &mut |stage, _, _| {
                    if stage == "locating" {
                        cancel.store(true, Ordering::SeqCst);
                    }
                },
            )
            .unwrap();
            assert_eq!(out.is_some(), !with_magnitudes, "{with_magnitudes}");
        }
        // With an event to relocate, the locate loop checks first.
        let cancel = AtomicBool::new(false);
        let mut ws = Workspace::new();
        ws.add_with_picks(
            WsEvent {
                origin: Some(qn_core::Origin {
                    hypo: FIRST,
                    ..qn_core::Origin::default()
                }),
                ..WsEvent::default()
            },
            setup.quake(&FIRST, &["A", "B", "C", "D", "E", "F"]),
        );
        let mut only_g = window();
        only_g.channels.retain(|n| n.sta == "G");
        let out = integrate(
            &mut ws,
            setup.quake(&FIRST, &["G"]),
            &only_g,
            &setup.context(Some(&cancel)),
            &mut |_, _, _| cancel.store(true, Ordering::SeqCst),
        );
        assert_eq!(out, Ok(None));
    }

    /// Taiwan's box, widened to 1° around the picked stations within
    /// 300 km of it (Z, 100 km east) but not around farther ones (Y in
    /// central Japan, X 380 km east: the 1-D model does not hold there and
    /// the prior volume would grow); a network away from Taiwan gets its
    /// own box.
    #[test]
    fn the_grid_covers_taiwan_and_the_picked_stations_near_it() {
        assert_eq!(GRID_STATION_REACH_KM, 300.0);
        let base = AutoLocateConfig::default();
        let far = StationIndex::new([
            Station::new("TW", "A", 24.0, 121.6, 0.0),
            Station::new("JP", "Z", 24.5, 125.5, 0.0),
            Station::new("JP", "X", 26.8, 128.3, 0.0),
            Station::new("JP", "Y", 35.0, 139.0, 0.0),
        ]);
        let pick =
            |net: &str, sta: &str| Pick::manual(Nslc::new(net, sta, "", "BHZ"), Phase::P, 1.0);
        let widened = grid_config(&[pick("TW", "A"), pick("JP", "Z")], &far, &base);
        assert_eq!(widened.assoc.lat_min, base.assoc.lat_min);
        assert_eq!(widened.assoc.lat_max, base.assoc.lat_max);
        assert_eq!(widened.assoc.lon_min, base.assoc.lon_min);
        assert!((widened.assoc.lon_max - 126.5).abs() < 1e-9);
        let all = [
            pick("TW", "A"),
            pick("JP", "Z"),
            pick("JP", "X"),
            pick("JP", "Y"),
        ];
        let near = grid_config(&all, &far, &base);
        assert_eq!(near.assoc, widened.assoc, "X and Y do not widen it");
        let taiwan = grid_config(&[pick("TW", "A"), pick("JP", "Y")], &far, &base);
        assert_eq!(taiwan.assoc, base.assoc);
        let away = grid_config(&[pick("JP", "Y")], &far, &base);
        assert!((away.assoc.lat_min - 34.0).abs() < 1e-9);
        assert!((away.assoc.lon_max - 140.0).abs() < 1e-9);
        let none = grid_config(&[pick("XX", "Q")], &far, &base);
        assert_eq!(none.assoc.lat_min, base.assoc.lat_min);
        assert_eq!(none.assoc.lon_max, base.assoc.lon_max);
        // The distance to the box: 0 inside, to the nearest edge outside.
        let b = &base.assoc;
        assert_eq!(km_outside_box(b, 24.0, 121.0), 0.0);
        let east = km_outside_box(b, 24.0, 125.5);
        let want = qn_core::geo::distance_km(24.0, 125.5, 24.0, 124.5);
        assert!((east - want).abs() < 1e-9 && east > 95.0 && east < 110.0);
        assert!(km_outside_box(b, 26.8, 128.3) > GRID_STATION_REACH_KM);
    }

    /// Ten stations in northern Japan, 42.5–44.5° N, 141.5–144° E: a
    /// network away from Taiwan, its grid the stations' box plus 1°.
    const NORTH: [(&str, f64, f64); 10] = [
        ("A", 42.5, 141.5),
        ("B", 43.0, 141.8),
        ("C", 43.6, 141.6),
        ("D", 44.2, 142.0),
        ("E", 44.5, 142.6),
        ("F", 43.2, 142.5),
        ("G", 42.8, 143.2),
        ("H", 43.8, 143.3),
        ("I", 43.3, 144.0),
        ("J", 42.9, 143.9),
    ];

    fn north() -> Setup {
        Setup {
            stations: StationIndex::new(
                NORTH
                    .iter()
                    .map(|&(sta, lat, lon)| Station::new("TW", sta, lat, lon, 0.0)),
            ),
            ..Setup::new()
        }
    }

    /// The north network's picks of `quake` (P and S at every station), in
    /// a workspace, through [`associate_widening`] on [`grid_config`]'s grid.
    fn widened(setup: &Setup, quake: &Hypocenter) -> (AssocOutcome, AutoLocateConfig, AssocConfig) {
        let names: Vec<&str> = NORTH.iter().map(|s| s.0).collect();
        let picks = setup.quake(quake, &names);
        let mut ws = Workspace::new();
        for pick in &picks {
            ws.add_pick(pick.clone(), None);
        }
        let ctx = setup.context(None);
        let window = AutoWindow {
            t0: quake.time - 100.0,
            t1: quake.time + 500.0,
            channels: Vec::new(),
        };
        let evidence = window_evidence(&ws, &window, &ctx);
        let cfg = grid_config(&picks, &setup.stations, &setup.locate);
        let (out, wide) = associate_widening(&picks, &ctx, &evidence, &cfg).expect("associate");
        (out, wide, cfg.assoc)
    }

    /// A source 1.5° east of the stations' grid (an offshore earthquake
    /// seen from one side): the search finds its best node on the east
    /// edge, widens the grid there and locates it within 20 km. The first
    /// box rejected it: the locator took it outside.
    #[test]
    fn an_offshore_source_beyond_the_grid_widens_it_on_that_side() {
        let setup = north();
        let first = grid_config(
            &setup.quake(&FIRST, &["A", "E", "I"]),
            &setup.stations,
            &setup.locate,
        )
        .assoc;
        assert!((first.lon_max - 145.0).abs() < 1e-9, "{first:?}");
        let quake = Hypocenter {
            time: 1_000.0,
            lat: 43.4,
            lon: 146.5,
            depth_km: 30.0,
        };
        let (out, wide, first) = widened(&setup, &quake);
        assert_eq!(wide.assoc.lat_min, first.lat_min);
        assert_eq!(wide.assoc.lat_max, first.lat_max);
        assert_eq!(wide.assoc.lon_min, first.lon_min);
        assert!(wide.assoc.lon_max > quake.lon + 0.5, "{:?}", wide.assoc);
        assert!(wide.assoc.lon_max <= first.lon_max + GRID_WIDEN_CAP_DEG + 1e-9);
        assert_eq!(
            out.events.len(),
            1,
            "{:#?}",
            out.judged.iter().map(|j| j.summary()).collect::<Vec<_>>()
        );
        let h = out.events[0].origin.as_ref().unwrap().hypo;
        let off = qn_core::geo::distance_km(h.lat, h.lon, quake.lat, quake.lon);
        assert!(off < 20.0, "{off:.1} km off: {h:?}");
        assert!((h.time - quake.time).abs() < 2.0, "{h:?}");
        // Through the whole auto-pick step: one event there.
        let names: Vec<&str> = NORTH.iter().map(|s| s.0).collect();
        let mut ws = Workspace::new();
        let window = AutoWindow {
            t0: 900.0,
            t1: 1_600.0,
            channels: Vec::new(),
        };
        let summary = integrate(
            &mut ws,
            setup.quake(&quake, &names),
            &window,
            &setup.context(None),
            &mut |_, _, _| {},
        )
        .unwrap()
        .unwrap();
        assert_eq!(summary.created.len(), 1);
        let h = ws
            .event(&summary.created[0])
            .unwrap()
            .origin
            .as_ref()
            .unwrap()
            .hypo;
        let off = qn_core::geo::distance_km(h.lat, h.lon, quake.lat, quake.lon);
        assert!(off < 20.0, "{off:.1} km off: {h:?}");
    }

    /// A source among the stations, and Taiwan's earthquakes in Taiwan's
    /// box, leave the grid as it is.
    #[test]
    fn an_inland_source_keeps_the_grid() {
        let setup = north();
        let quake = Hypocenter {
            time: 1_000.0,
            lat: 43.4,
            lon: 142.8,
            depth_km: 15.0,
        };
        let (out, wide, first) = widened(&setup, &quake);
        assert_eq!(wide.assoc, first);
        assert_eq!(out.events.len(), 1);
        assert_near(out.events[0].origin.as_ref().unwrap(), &quake);
        let taiwan = Setup::new();
        let picks = taiwan.quake(&FIRST, &all());
        let mut ws = Workspace::new();
        for pick in &picks {
            ws.add_pick(pick.clone(), None);
        }
        let ctx = taiwan.context(None);
        let evidence = window_evidence(&ws, &window(), &ctx);
        let cfg = grid_config(&picks, &taiwan.stations, &taiwan.locate);
        let (out, wide) = associate_widening(&picks, &ctx, &evidence, &cfg).unwrap();
        assert_eq!(wide.assoc, cfg.assoc);
        assert_eq!(wide.assoc, taiwan.locate.assoc, "Taiwan's box");
        assert_eq!(out.events.len(), 1);
        assert_near(out.events[0].origin.as_ref().unwrap(), &FIRST);
    }

    /// Widening adds the box's own extent on the sides asked for, at most
    /// [`GRID_WIDEN_CAP_DEG`] beyond the first box and not past the pole.
    #[test]
    fn widening_adds_the_extent_up_to_the_cap() {
        let first = AssocConfig {
            lat_min: 41.5,
            lat_max: 45.5,
            lon_min: 140.5,
            lon_max: 145.0,
            ..AssocConfig::default()
        };
        let east = Sides {
            east: true,
            ..Sides::default()
        };
        let once = widen(&first, east, &first);
        assert_eq!(
            (once.lat_min, once.lat_max, once.lon_min),
            (41.5, 45.5, 140.5)
        );
        assert!((once.lon_max - 149.5).abs() < 1e-9);
        let twice = widen(&once, east, &first);
        assert!((twice.lon_max - 150.0).abs() < 1e-9, "capped at 5°");
        assert_eq!(widen(&twice, east, &first), twice);
        let all = Sides {
            south: true,
            north: true,
            west: true,
            east: false,
        };
        let polar = AssocConfig {
            lat_min: 80.0,
            lat_max: 88.0,
            ..first.clone()
        };
        let w = widen(&polar, all, &polar);
        assert_eq!(w.lat_max, 90.0);
        assert_eq!(w.lat_min, 75.0);
        assert!((w.lon_min - 136.0).abs() < 1e-9);
        assert!(!Sides::default().any() && all.any());
    }

    #[test]
    fn arrival_marks_predict_p_then_s_at_every_station() {
        let setup = Setup::new();
        let marks = arrival_marks(&setup.model, &FIRST, &setup.stations);
        assert_eq!(marks.len(), 2 * STATIONS.len());
        for (sta, _, _) in STATIONS {
            let id = format!("TW.{sta}");
            let p = marks
                .iter()
                .find(|(r, m)| *r == id && m.phase == "P")
                .unwrap();
            let s = marks
                .iter()
                .find(|(r, m)| *r == id && m.phase == "S")
                .unwrap();
            assert!(FIRST.time < p.1.time && p.1.time < s.1.time);
            assert!((p.1.time - setup.arrival(sta, Phase::P, &FIRST)).abs() < 1e-9);
        }
    }
}
