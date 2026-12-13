//! The automatic pipeline end to end, as gdms-eq runs it on an archive hour
//! (`internal/pipeline/pipeline.go`):
//!
//! ```text
//! traces ─▶ 3-C instruments ─▶ picks (parallel) ─▶ association (best first)
//!        ─▶ locate ─▶ rescan every station ─▶ relocate (×2) ─▶ quality gate
//!        ─▶ absorb the event's other picks ─▶ magnitudes
//! ```
//!
//! [`associate_and_locate`] is gdms-eq's `associate`: each candidate the
//! grid offers is located from its grid node; then every station is
//! searched for the free pick of each phase closest to the predicted time
//! (within `tol + frac × travel time`, so weaker picks the associator would
//! not vote with come in), and the event relocated from those — twice. A
//! solution with too few phases or stations, a large RMS or large errors is
//! not an event but a chance alignment of noise picks, and is rejected
//! (its seed is not tried again). An accepted event takes its used picks
//! and also every free pick between its P and S windows at each station (a
//! P labelled S, triggers in its coda, far arrivals left unused), so they
//! cannot seed a ghost copy of it.

use qn_core::traveltime::{Source, TravelTimeModel};
use qn_core::{Epoch, Event, Hypocenter, Phase, Pick, Trace};
use qn_locate::LocateConfig;
use qn_magnitude::MagnitudeConfig;
use qn_picker::Picker;
use serde::{Deserialize, Serialize};

use crate::assoc::{AssocConfig, AssocGrid, AssocStation, assoc_picks, assoc_stations};
use crate::autopick::{AutoPickConfig, AutoPickResult, StationCurves, auto_pick};
use crate::error::Result;
use crate::grouping::{GroupConfig, group_traces};
use crate::locate::{RescanConfig, RescanSource, observations, rescan};
use crate::magnitude::{compute_magnitudes, other_hypocenters};
use crate::models::ResolvedModel;
use crate::stations::{StationIndex, receiver_of};

/// What a located candidate must reach to be an event (gdms-eq's
/// `MinP`, `MinPhases`, `MinSt`, `MaxRMS`, `MaxERH`, `MaxERZ`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QualityGate {
    /// Used P phases. Default 4.
    pub min_p: usize,
    /// Used phases. Default 6.
    pub min_phases: usize,
    /// Stations with used phases. Default 4.
    pub min_stations: usize,
    /// Largest RMS, s. Default 1.0.
    pub max_rms: f64,
    /// Largest ERH, km (an undetermined ERH fails). Default 10.
    pub max_erh_km: f64,
    /// Largest ERZ, km. Default 20.
    pub max_erz_km: f64,
}

impl Default for QualityGate {
    fn default() -> Self {
        Self {
            min_p: 4,
            min_phases: 6,
            min_stations: 4,
            max_rms: 1.0,
            max_erh_km: 10.0,
            max_erz_km: 20.0,
        }
    }
}

impl QualityGate {
    /// Whether `o` passes.
    pub fn passes(&self, o: &qn_core::Origin) -> bool {
        o.n_p >= self.min_p
            && o.n_phases() >= self.min_phases
            && o.n_stations >= self.min_stations
            && o.rms <= self.max_rms
            && o.erh_km <= self.max_erh_km
            && o.erz_km <= self.max_erz_km
    }
}

/// Association and location settings. [`Default`] is gdms-eq's service:
/// the associator wants 3 P (`AssocMinP`; the rescan adds the weaker ones),
/// the event 4.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoLocateConfig {
    /// The associator.
    pub assoc: AssocConfig,
    /// The locator.
    pub locate: LocateConfig,
    /// The rescan windows and rounds (`reselect` is implied: every station's
    /// picks are chosen afresh from the pool; `min_phases` rejects).
    pub rescan: RescanConfig,
    /// The acceptance thresholds.
    pub gate: QualityGate,
}

impl Default for AutoLocateConfig {
    fn default() -> Self {
        Self {
            assoc: AssocConfig {
                min_p: 3,
                min_picks: 6,
                ..AssocConfig::default()
            },
            locate: LocateConfig::default(),
            rescan: RescanConfig {
                reselect: true,
                ..RescanConfig::default()
            },
            gate: QualityGate::default(),
        }
    }
}

impl AutoLocateConfig {
    /// Network-aware defaults: dense networks (> 12 stations, e.g. CWA/GDMS)
    /// use [`Self::default`]; sparse networks (≤ 12 stations, e.g. EarthScope
    /// Taiwan BATS's 8 stations) allow 3-station / 2-P associations with a
    /// tighter RMS gate so real local earthquakes are not dropped.
    pub fn for_network(n_stations: usize) -> Self {
        if n_stations > 12 {
            return Self::default();
        }
        Self {
            assoc: AssocConfig {
                min_p: 2,
                min_picks: 4,
                min_sta: 3,
                min_prob: 0.3,
                ..AssocConfig::default()
            },
            locate: LocateConfig::default(),
            rescan: RescanConfig {
                min_phases: 4,
                reselect: true,
                ..RescanConfig::default()
            },
            gate: QualityGate {
                min_p: 2,
                min_phases: 5,
                min_stations: 3,
                max_rms: 0.8,
                max_erh_km: 15.0,
                max_erz_km: 25.0,
            },
        }
    }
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

/// The rescan rule: of `candidates` (index, time), the one closest to
/// `pred` within `tol`; the first of equally close ones.
fn closest(
    pred: Epoch,
    tol: f64,
    candidates: impl IntoIterator<Item = (usize, Epoch)>,
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (k, t) in candidates {
        let r = (t - pred).abs();
        if r <= tol && best.is_none_or(|(_, b)| r < b) {
            best = Some((k, r));
        }
    }
    best.map(|(k, _)| k)
}

/// The picks `origin` takes from `picks` under [`associate_and_locate`]'s
/// rescan rule: at every station `stations` knows, for P and for S, the pick
/// of that phase closest to the time `model` predicts, when it lies within
/// `rescan.tolerance(phase, travel time)`. At most one pick per station and
/// phase; indices into `picks`, ascending. Picks on unknown stations, with
/// a non-finite time, or whose station has no prediction are not taken.
/// An origin with a non-finite hypocentre takes nothing.
pub fn rescan_matches(
    origin: &qn_core::Origin,
    picks: &[Pick],
    stations: &StationIndex,
    model: &dyn TravelTimeModel,
    rescan: &RescanConfig,
) -> Vec<usize> {
    let h = origin.hypo;
    if ![h.time, h.lat, h.lon, h.depth_km]
        .iter()
        .all(|v| v.is_finite())
    {
        return Vec::new();
    }
    let mut by_station: std::collections::BTreeMap<qn_core::StationId, Vec<usize>> =
        std::collections::BTreeMap::new();
    for (k, p) in picks.iter().enumerate() {
        if p.time.is_finite() {
            by_station.entry(p.nslc.station_id()).or_default().push(k);
        }
    }
    let mut out = Vec::new();
    for (id, ks) in &by_station {
        let Some(rcv) = stations.get(id).map(receiver_of) else {
            continue;
        };
        for phase in [Phase::P, Phase::S] {
            let Some((tt, pred)) = predict(model, origin, &rcv, phase) else {
                continue;
            };
            let candidates = ks
                .iter()
                .filter(|&&k| picks[k].phase == phase)
                .map(|&k| (k, picks[k].time));
            out.extend(closest(pred, rescan.tolerance(phase, tt), candidates));
        }
    }
    out.sort_unstable();
    out
}

/// Associates and locates `picks` (any order) into events, by origin time —
/// gdms-eq's `pipeline.associate` (see the module docs). Picks on stations
/// `stations` does not know are ignored. `model` gives the grid's 1-D (and
/// 3-D) times and the locator's model (with terms when chosen).
pub fn associate_and_locate(
    picks: &[Pick],
    stations: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
) -> Result<Vec<Event>> {
    associate_and_locate_ext(picks, stations, model, cfg, None, None)
}

/// Like [`associate_and_locate`], optionally reusing a cached [`AssocGrid`]
/// (matching `cached_stations`) and/or rescanning PhaseNet probability
/// `curves` to recover weaker arrivals on stations without a pool pick.
pub fn associate_and_locate_ext(
    picks: &[Pick],
    stations: &StationIndex,
    model: &ResolvedModel,
    cfg: &AutoLocateConfig,
    curves: Option<&[StationCurves]>,
    cached_grid: Option<(&[AssocStation], &AssocGrid)>,
) -> Result<Vec<Event>> {
    let (list, sta_of) = match cached_grid {
        Some((cached_list, _)) => {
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
            (cached_list.to_vec(), map)
        }
        None => assoc_stations(picks, stations),
    };
    let reference = picks
        .iter()
        .map(|p| p.time)
        .filter(|t| t.is_finite())
        .fold(f64::INFINITY, f64::min);
    if list.is_empty() || !reference.is_finite() {
        return Ok(Vec::new());
    }
    let reference = reference.floor();
    let (ap, order) = assoc_picks(picks, &sta_of, reference);
    let owned_grid;
    let grid: &AssocGrid = match cached_grid {
        Some((_, g)) => g,
        None => {
            owned_grid = AssocGrid::new(&model.layered, &list, &cfg.assoc, model.tables.as_ref())?;
            &owned_grid
        }
    };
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
    let mut taken = vec![false; ap.len()];
    let pick_of = |k: usize| picks[order[k]].clone();
    let rc = &cfg.rescan;
    let tm: &dyn TravelTimeModel = model.model.as_ref();
    let mut events: Vec<Event> = Vec::new();

    grid.run(&ap, |cand| {
        let mut obs_idx = cand.picks.clone();
        let mut extra_picks: Vec<Pick> = Vec::new();
        let mut start = Hypocenter {
            time: reference + cand.t0,
            lat: cand.lat,
            lon: cand.lon,
            depth_km: cand.depth,
        };
        let mut origin = None;
        for pass in 0..=rc.passes {
            let mut ev_picks: Vec<Pick> = obs_idx.iter().map(|&k| pick_of(k)).collect();
            ev_picks.extend(extra_picks.iter().cloned());
            let obs = observations(&ev_picks, stations);
            let Ok(o) = qn_locate::locate(tm, &obs, Some(start), &cfg.locate) else {
                return None;
            };
            start = o.hypo;
            if pass == rc.passes {
                origin = Some(o);
                break;
            }
            // Rescan: per station and phase, the free pick closest to the prediction.
            let mut next = Vec::new();
            for (si, rcv) in receivers.iter().enumerate() {
                let Some(rcv) = rcv else { continue };
                for phase in [Phase::P, Phase::S] {
                    let Some((tt, pred)) = predict(tm, &o, rcv, phase) else {
                        continue;
                    };
                    let free = by_station[si]
                        .iter()
                        .filter(|&&k| !taken[k] && ap[k].phase == phase)
                        .map(|&k| (k, reference + ap[k].t));
                    next.extend(closest(pred, rc.tolerance(phase, tt), free));
                }
            }
            next.sort_unstable();
            // When PhaseNet curves are kept, also fill missing station/phase
            // arrivals from sub-threshold curve peaks (`rc.min_probability`).
            let mut next_extra = Vec::new();
            if let Some(sc) = curves {
                let seed_ev = Event {
                    picks: next.iter().map(|&k| pick_of(k)).collect(),
                    ..Event::default()
                };
                next_extra = rescan(&seed_ev, &o, stations, tm, &[RescanSource::Curves(sc)], rc);
            }
            if next.len() + next_extra.len() < rc.min_phases {
                return None;
            }
            obs_idx = next;
            extra_picks = next_extra;
        }
        let o = origin?;
        if !cfg.gate.passes(&o) {
            return None;
        }
        let used: Vec<usize> = o
            .arrivals
            .iter()
            .filter(|a| a.used)
            .filter_map(|a| obs_idx.get(a.pick_index).copied())
            .collect();
        // Absorb every free pick from each station's P window to its S window.
        let mut absorbed = Vec::new();
        for (si, rcv) in receivers.iter().enumerate() {
            let Some(rcv) = rcv else { continue };
            let (Some((ttp, tp)), Some((tts, ts))) = (
                predict(tm, &o, rcv, Phase::P),
                predict(tm, &o, rcv, Phase::S),
            ) else {
                continue;
            };
            let lo = tp - rc.tolerance(Phase::P, ttp);
            let hi = ts + rc.tolerance(Phase::S, tts);
            for &k in &by_station[si] {
                let t = reference + ap[k].t;
                if !taken[k] && t >= lo && t <= hi {
                    absorbed.push(k);
                }
            }
        }
        for &k in used.iter().chain(&absorbed) {
            taken[k] = true;
        }
        taken[cand.seed] = true;
        let mut ev_picks: Vec<Pick> = obs_idx.iter().map(|&k| pick_of(k)).collect();
        ev_picks.extend(extra_picks);
        events.push(Event {
            id: event_id(o.hypo.time),
            picks: ev_picks,
            origin: Some(o),
            magnitudes: Vec::new(),
            cmt: None,
            comment: String::new(),
        });
        Some((used, absorbed))
    })?;
    events.sort_by(|a, b| {
        let t = |e: &Event| e.origin.as_ref().map_or(f64::INFINITY, |o| o.hypo.time);
        t(a).total_cmp(&t(b))
    });
    Ok(events)
}

/// Settings of [`process_window`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Channel grouping.
    pub group: GroupConfig,
    /// Picking.
    pub pick: AutoPickConfig,
    /// Association, location and acceptance.
    pub locate: AutoLocateConfig,
    /// Magnitudes (`None`: not measured).
    pub magnitude: Option<MagnitudeConfig>,
}

/// What [`process_window`] produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowOutput {
    /// Every station's picks and diagnostics.
    pub picks: AutoPickResult,
    /// The located events, by origin time, with magnitudes when configured.
    pub events: Vec<Event>,
}

/// The whole automatic pipeline over a window of raw waveforms: one
/// instrument per station cut to `window`, picked in parallel, associated,
/// located with rescans, gated, and — with `cfg.magnitude` — measured
/// (`stations` must then carry responses).
pub fn process_window(
    traces: &[Trace],
    window: (Epoch, Epoch),
    stations: &StationIndex,
    picker: &Picker,
    model: &ResolvedModel,
    cfg: &WindowConfig,
) -> Result<WindowOutput> {
    let instruments = group_traces(traces, Some(window), &cfg.group)?;
    let picks = auto_pick(picker, &instruments, Some(stations), None, &cfg.pick);
    let mut events = associate_and_locate(&picks.picks, stations, model, &cfg.locate)?;
    if let Some(mc) = &cfg.magnitude {
        let snapshot = events.clone();
        for e in &mut events {
            let others = other_hypocenters(e, &snapshot);
            e.magnitudes =
                compute_magnitudes(e, stations.stations(), traces, Some(model), &others, mc);
        }
    }
    Ok(WindowOutput { picks, events })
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
        let mut o = Origin {
            n_p: 4,
            n_s: 2,
            n_stations: 4,
            rms: 0.3,
            erh_km: 2.0,
            erz_km: 3.0,
            ..Default::default()
        };
        assert!(g.passes(&o));
        o.erh_km = f64::NAN;
        assert!(!g.passes(&o));
        o.erh_km = 2.0;
        o.n_p = 3;
        assert!(!g.passes(&o));
        let d = AutoLocateConfig::default();
        assert_eq!(d.assoc.min_p, 3);
        assert!(d.rescan.reselect);
    }

    /// The rescan rule, taken alone: per station and phase the closest pick
    /// within `tol + frac × tt`; nothing from unknown stations, other
    /// phases, non-finite times or a non-finite origin.
    #[test]
    fn rescan_matches_take_the_closest_pick_per_station_and_phase() {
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
        let rc = RescanConfig::default();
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
        assert_eq!(
            rescan_matches(&origin, &picks, &idx, tm, &rc),
            vec![1, 2, 5]
        );
        // Equally close picks: the first one.
        let tie = vec![pick("A", Phase::P, pa + 0.5), pick("A", Phase::P, pa - 0.5)];
        assert_eq!(rescan_matches(&origin, &tie, &idx, tm, &rc), vec![0]);
        let mut lost = origin.clone();
        lost.hypo.lat = f64::NAN;
        assert!(rescan_matches(&lost, &picks, &idx, tm, &rc).is_empty());
        assert!(rescan_matches(&origin, &[], &idx, tm, &rc).is_empty());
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
