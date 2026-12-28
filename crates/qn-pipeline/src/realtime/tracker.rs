//! Event tracking: each cycle's solutions matched to the events already
//! known, independent of how the picks were made.

use std::cmp::Ordering;
use std::collections::HashMap;

use qn_core::{Epoch, Event, Pick, geo};

use super::{
    AutoEvent, ChangeKind, EventChange, EventStatus, MonitorConfig, ReportKind, RevisionRecord,
};
use crate::workflow::event_id;

/// The automatic events and the bookkeeping that tracks them across cycles
/// (see [`super::Monitor`] for the rules).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracker {
    events: Vec<AutoEvent>,
    /// Each open event's recent cycles, by id.
    runs: HashMap<String, Run>,
    /// User-deleted events kept as tombstones while inside the rolling window
    /// so subsequent cycles do not immediately resurrect a deleted event.
    suppressed: Vec<AutoEvent>,
}

/// An open event's recent cycles.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Run {
    /// Consecutive cycles it was matched in; the cycle that created or
    /// reopened it counts as the first.
    streak: u32,
    /// Consecutive cycles it was missing from.
    misses: u32,
}

/// An event's origin time (NaN without an origin).
fn origin_time(e: &Event) -> Epoch {
    e.origin.as_ref().map_or(f64::NAN, |o| o.hypo.time)
}

/// Whether `t` is before `horizon` (a NaN time counts as before).
fn before(t: Epoch, horizon: Epoch) -> bool {
    t.partial_cmp(&horizon).is_none_or(Ordering::is_lt)
}

/// Whether `e` can never change again: final, or withdrawn with its origin
/// time before `horizon` (out of the window).
fn terminal(e: &AutoEvent, horizon: Epoch) -> bool {
    match e.status {
        EventStatus::Final => true,
        EventStatus::Withdrawn => before(origin_time(&e.event), horizon),
        EventStatus::Open => false,
    }
}

fn same_pick(a: &Pick, b: &Pick, tol: f64) -> bool {
    a.phase == b.phase
        && a.nslc.net == b.nslc.net
        && a.nslc.sta == b.nslc.sta
        && (a.time - b.time).abs() <= tol
}

/// How many picks of `a` have a counterpart in `b` (same station and
/// phase, within `tol` s); each pick of `b` counts once.
fn shared_picks(a: &[Pick], b: &[Pick], tol: f64) -> usize {
    let mut used = vec![false; b.len()];
    let mut n = 0;
    for p in a {
        if let Some(k) = (0..b.len()).find(|&k| !used[k] && same_pick(p, &b[k], tol)) {
            used[k] = true;
            n += 1;
        }
    }
    n
}

/// How well a solution matches a tracked event; larger is better.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Score {
    /// Matched by shared picks (else by time and place).
    by_picks: bool,
    /// Shared fraction of the smaller pick set.
    share: f64,
    /// |Δ origin time|, s.
    dt: f64,
}

impl Score {
    fn cmp(&self, other: &Self) -> Ordering {
        self.by_picks
            .cmp(&other.by_picks)
            .then(self.share.total_cmp(&other.share))
            .then(other.dt.total_cmp(&self.dt))
    }
}

/// Whether `a` and `b` are the same earthquake: at least `match_share` of
/// the smaller pick set shared (picks within `dedupe_s`), or origin times
/// within `match_dt_s` and epicentres within `match_km`.
fn match_score(a: &Event, b: &Event, cfg: &MonitorConfig) -> Option<Score> {
    let smaller = a.picks.len().min(b.picks.len());
    let share = if smaller == 0 {
        0.0
    } else {
        shared_picks(&a.picks, &b.picks, cfg.dedupe_s) as f64 / smaller as f64
    };
    let by_picks = smaller > 0 && share >= cfg.match_share;
    let (dt, near) = match (&a.origin, &b.origin) {
        (Some(x), Some(y)) => {
            let dt = (x.hypo.time - y.hypo.time).abs();
            let km = geo::distance_km(x.hypo.lat, x.hypo.lon, y.hypo.lat, y.hypo.lon);
            (dt, dt <= cfg.match_dt_s && km <= cfg.match_km)
        }
        _ => (f64::INFINITY, false),
    };
    (by_picks || near).then_some(Score {
        by_picks,
        share,
        dt: if dt.is_nan() { f64::INFINITY } else { dt },
    })
}

/// Bounds over a cycle's solutions that rule out, without pairing them,
/// the events no solution can match (final events pile up; most are long
/// out of the window).
#[derive(Clone, Copy, Debug)]
struct Reach {
    /// The earliest non-NaN pick time of any solution (∞ for none).
    first_pick: Epoch,
    /// The earliest non-NaN origin time of any solution (∞ for none).
    first_origin: Epoch,
}

impl Reach {
    fn of(solutions: &[Event]) -> Self {
        Self {
            first_pick: solutions
                .iter()
                .flat_map(|s| &s.picks)
                .map(|p| p.time)
                .fold(f64::INFINITY, f64::min),
            first_origin: solutions
                .iter()
                .map(origin_time)
                .fold(f64::INFINITY, f64::min),
        }
    }

    /// Whether [`match_score`] is `None` for `e` against every solution.
    /// Conservative: `false` says nothing.
    ///
    /// - No shared pick: [`same_pick`] needs `|p − q| ≤ dedupe_s`. A NaN
    ///   time never passes. For the others, `p ≥ first_pick` and
    ///   `q ≤ last_pick` (the latest non-NaN pick of `e`), and rounding is
    ///   monotone, so `p − q ≥ first_pick − last_pick > dedupe_s` (when the
    ///   bound is not NaN, `p − q` is not either: that takes `p` and `q` the
    ///   same infinity, which leaves the bound −∞ or NaN). With no shared
    ///   pick the share is 0, below a positive `match_share`.
    /// - Not near: that needs both origins and `|ts − te| ≤ match_dt_s`. A
    ///   missing or NaN `te` never passes, nor does a NaN `ts`; for the
    ///   others `ts − te ≥ first_origin − te > match_dt_s` the same way.
    fn excludes(&self, e: &Event, cfg: &MonitorConfig) -> bool {
        let last_pick = e
            .picks
            .iter()
            .map(|p| p.time)
            .fold(f64::NEG_INFINITY, f64::max);
        let te = origin_time(e);
        cfg.match_share > 0.0
            && self.first_pick - last_pick > cfg.dedupe_s
            && (te.is_nan() || self.first_origin - te > cfg.match_dt_s)
    }
}

/// Whether two solutions are identical: the same picks (channel, phase,
/// time) and the same origin (hypocentre, RMS, phase counts), bit for bit.
fn same_solution(a: &Event, b: &Event) -> bool {
    let picks = a.picks.len() == b.picks.len()
        && a.picks.iter().zip(&b.picks).all(|(p, q)| {
            p.nslc == q.nslc && p.phase == q.phase && p.time.to_bits() == q.time.to_bits()
        });
    let origin = match (&a.origin, &b.origin) {
        (Some(x), Some(y)) => {
            let (h, k) = (&x.hypo, &y.hypo);
            [
                (h.time, k.time),
                (h.lat, k.lat),
                (h.lon, k.lon),
                (h.depth_km, k.depth_km),
                (x.rms, y.rms),
            ]
            .iter()
            .all(|(u, v)| u.to_bits() == v.to_bits())
                && (x.n_p, x.n_s, x.n_stations) == (y.n_p, y.n_s, y.n_stations)
        }
        (None, None) => true,
        _ => false,
    };
    picks && origin
}

/// Epicentral displacement (km) at which a new solution is treated as
/// locating a different place than the tracked one. Half of
/// [`MonitorConfig::match_km`]'s default (50 km): a match by time and
/// place already requires the two epicentres within `match_km`, so a
/// displacement past half of that is a materially worse location, not a
/// refinement.
const REJECT_DISPLACEMENT_KM: f64 = 25.0;

/// Depth change (km) treated as a materially worse location when no
/// evidence increased. A sub-kilometre depth refinement is still allowed
/// through (see the depth-only test); a 2 km depth shift without new
/// evidence is not.
const REJECT_DEPTH_KM: f64 = 1.0;

/// Number of distinct pick sources in `e`: distinct `(network, station,
/// location, channel)` tuples. Duplicate picks from the same source,
/// and time-only retiming of a pick, do not increase this count.
fn distinct_pick_sources(e: &Event) -> usize {
    let mut seen = std::collections::HashSet::new();
    for p in &e.picks {
        seen.insert((
            p.nslc.net.clone(),
            p.nslc.sta.clone(),
            p.nslc.loc.clone(),
            p.nslc.cha.clone(),
        ));
    }
    seen.len()
}

/// Whether `new` carries materially more evidence than `old`: more
/// distinct pick sources, or a larger origin `n_stations`. Either one
/// suffices. Repeating a pick, retiming it, or shifting the origin
/// without new stations does not count.
fn evidence_increased(new: &Event, old: &Event) -> bool {
    distinct_pick_sources(new) > distinct_pick_sources(old)
        || matches!((&new.origin, &old.origin), (Some(n), Some(o)) if n.n_stations > o.n_stations)
}

/// Whether `new` is a materially worse location than `old`: RMS worse
/// than `old.rms * 1.05 + 1e-6` (uncomparable RMS — NaN, or a non-positive
/// old RMS — never counts), epicentral displacement past
/// [`REJECT_DISPLACEMENT_KM`], or depth change past [`REJECT_DEPTH_KM`].
fn quality_degraded(new: &Event, old: &Event) -> bool {
    match (&new.origin, &old.origin) {
        (Some(n), Some(o)) => {
            let rms_bad = o.rms.is_finite()
                && o.rms > 0.0
                && n.rms.is_finite()
                && n.rms > o.rms * 1.05 + 1e-6;
            let displaced = geo::distance_km(n.hypo.lat, n.hypo.lon, o.hypo.lat, o.hypo.lon)
                > REJECT_DISPLACEMENT_KM;
            let depth_bad = (n.hypo.depth_km - o.hypo.depth_km).abs() > REJECT_DEPTH_KM;
            rms_bad || displaced || depth_bad
        }
        _ => false,
    }
}

/// Whether an update from `old` to `new` must be refused: no material
/// evidence increase and a materially worse quality. Such a solution is
/// discarded and the tracked event keeps its old solution.
fn reject_update(new: &Event, old: &Event) -> bool {
    !evidence_increased(new, old) && quality_degraded(new, old)
}

/// `base`, or `base-2`, `base-3`, … — the first that `taken` refuses.
fn unique_id(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2u32..)
        .map(|k| format!("{base}-{k}"))
        .find(|id| !taken(id))
        .unwrap_or_else(|| base.to_string())
}

/// Where one solution went.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fate {
    /// Unmatched: a new event (unless its origin is already final).
    New,
    /// Matched to the tracked event at this index.
    Event(usize),
    /// Matched to a final event, or to a withdrawn one out of the window:
    /// ignored.
    Swallowed,
}

impl Tracker {
    /// No events.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every event, in the order they were created (restored ones first).
    pub fn events(&self) -> &[AutoEvent] {
        &self.events
    }

    /// Closes every open event whose origin time is before `now − window_s`
    /// (or that has none), and returns those changes. An event matched in
    /// each of its last `withdraw_after` cycles becomes final
    /// ([`ChangeKind::Finalized`]); any other — one that was missing from a
    /// recent cycle, or created or reopened too recently, as a ghost
    /// flickering at the window's edge is — is withdrawn
    /// ([`ChangeKind::Withdrawn`]). Either way it never changes again.
    pub fn finalize(&mut self, now: Epoch, cfg: &MonitorConfig) -> Vec<EventChange> {
        let horizon = now - cfg.window_s;
        let mut changes = Vec::new();
        for e in &mut self.events {
            if e.status != EventStatus::Open || !before(origin_time(&e.event), horizon) {
                continue;
            }
            let steady = self
                .runs
                .remove(&e.id)
                .is_some_and(|r| r.streak >= cfg.withdraw_after);
            let (status, kind, report_kind) = if steady {
                (EventStatus::Final, ChangeKind::Finalized, ReportKind::Final)
            } else {
                (
                    EventStatus::Withdrawn,
                    ChangeKind::Withdrawn,
                    ReportKind::Withdrawn,
                )
            };
            e.status = status;
            e.revisions.push(RevisionRecord::from_event(
                e.revision,
                status,
                report_kind,
                now,
                &e.event,
            ));
            changes.push(EventChange {
                kind,
                event: e.clone(),
            });
        }
        changes
    }

    /// Finalizes any steady open event (`streak >= withdraw_after`) for which
    /// `ready(event)` returns `true` (e.g. theoretical P and S waves have
    /// passed all reachable online stations).
    pub fn finalize_where(
        &mut self,
        now: Epoch,
        cfg: &MonitorConfig,
        mut ready: impl FnMut(&AutoEvent) -> bool,
    ) -> Vec<EventChange> {
        let mut changes = Vec::new();
        for e in &mut self.events {
            if e.status != EventStatus::Open {
                continue;
            }
            let steady = self
                .runs
                .get(&e.id)
                .is_some_and(|r| r.streak >= cfg.withdraw_after);
            if !steady || !ready(e) {
                continue;
            }
            self.runs.remove(&e.id);
            e.status = EventStatus::Final;
            e.revisions.push(RevisionRecord::from_event(
                e.revision,
                EventStatus::Final,
                ReportKind::Final,
                now,
                &e.event,
            ));
            changes.push(EventChange {
                kind: ChangeKind::Finalized,
                event: e.clone(),
            });
        }
        changes
    }

    /// Deletes an automatic event by `id`, returning it when present.
    /// The deleted event is remembered as a tombstone so subsequent cycles
    /// inside the rolling window swallow matches instead of recreating it.
    pub fn delete_event(&mut self, id: &str) -> Option<AutoEvent> {
        let pos = self.events.iter().position(|e| e.id == id)?;
        let removed = self.events.remove(pos);
        self.runs.remove(id);
        self.suppressed.push(removed.clone());
        Some(removed)
    }

    /// Tracks one cycle's `solutions` (made at `now`): each is matched to at
    /// most one open (or recently withdrawn) event, best match first —
    /// matches by shared picks before matches by time and place, then by
    /// shared fraction, then by origin-time difference.
    ///
    /// - A match whose picks or origin changed updates the event (its id is
    ///   kept; `revision` + 1, `updated_at` = `now`). A withdrawn event
    ///   within the window that is matched again is reopened the same way;
    ///   its streak of matched cycles starts again (see [`Self::finalize`]).
    /// - A solution that matches a final event, or a withdrawn one whose
    ///   origin time has left the window, is ignored.
    /// - An unmatched solution is a new event (revision 1), with the id
    ///   [`event_id`] gives its origin time (`-2`, `-3`, … appended when
    ///   taken) — unless its origin time is already before `now − window_s`,
    ///   where events are final: it is ignored.
    /// - An open event matched by no solution is withdrawn once it has been
    ///   missing `withdraw_after` consecutive cycles.
    ///
    /// `measure` is called on each created or updated event before it is
    /// stored (e.g. to compute its magnitudes).
    pub fn track(
        &mut self,
        now: Epoch,
        solutions: Vec<Event>,
        cfg: &MonitorConfig,
        measure: &mut dyn FnMut(&mut Event),
    ) -> Vec<EventChange> {
        let horizon = now - cfg.window_s;
        // Prune expired tombstones once their origin has left the window.
        self.suppressed
            .retain(|e| !before(origin_time(&e.event), horizon));
        let n_events = self.events.len();
        // Only the events some solution may match ([`Reach::excludes`]).
        let candidates: Vec<usize> = if solutions.is_empty() {
            Vec::new()
        } else {
            let reach = Reach::of(&solutions);
            (0..n_events)
                .filter(|&j| !reach.excludes(&self.events[j].event, cfg))
                .collect()
        };
        let mut pairs: Vec<(Score, usize, usize)> = Vec::new();
        for (i, s) in solutions.iter().enumerate() {
            for &j in &candidates {
                if let Some(score) = match_score(s, &self.events[j].event, cfg) {
                    pairs.push((score, i, j));
                }
            }
        }
        pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut fate = vec![None; solutions.len()];
        let mut matched = vec![false; n_events];
        for (_, i, j) in pairs {
            if fate[i].is_some() {
                continue;
            }
            if terminal(&self.events[j], horizon) {
                fate[i] = Some(Fate::Swallowed);
            } else if !matched[j] {
                matched[j] = true;
                fate[i] = Some(Fate::Event(j));
            }
        }
        // Swallow unmatched solutions that belong to a user-deleted event.
        for (i, sol) in solutions.iter().enumerate() {
            if fate[i].is_none()
                && self
                    .suppressed
                    .iter()
                    .any(|del| match_score(sol, &del.event, cfg).is_some())
            {
                fate[i] = Some(Fate::Swallowed);
            }
        }

        let mut changes = Vec::new();
        let mut created = Vec::new();
        for (sol, fate) in solutions.into_iter().zip(fate) {
            match fate.unwrap_or(Fate::New) {
                Fate::Swallowed => {}
                Fate::Event(j) => {
                    let e = &mut self.events[j];
                    let reopened = e.status == EventStatus::Withdrawn;
                    let run = self.runs.entry(e.id.clone()).or_default();
                    run.misses = 0;
                    run.streak = if reopened { 1 } else { run.streak + 1 };
                    if reopened || !same_solution(&sol, &e.event) {
                        // Quality gate: a matched solution that adds no
                        // material evidence and locates materially worse
                        // than the tracked solution is discarded. The
                        // event keeps its old solution, status, revision
                        // and updated_at; no measurement is performed and
                        // no revision record is written. The solution was
                        // still matched, so it counts as a sighting for
                        // the open event (misses/streak above stand);
                        // a refused reopen, however, leaves the event
                        // withdrawn with no run bookkeeping.
                        if reject_update(&sol, &e.event) {
                            if reopened {
                                self.runs.remove(&e.id);
                            }
                            continue;
                        }
                        let mut ev = sol;
                        ev.id = e.id.clone();
                        measure(&mut ev);
                        e.event = ev;
                        e.status = EventStatus::Open;
                        e.revision += 1;
                        e.updated_at = now;
                        e.revisions.push(RevisionRecord::from_event(
                            e.revision,
                            EventStatus::Open,
                            ReportKind::Update,
                            now,
                            &e.event,
                        ));
                        changes.push(EventChange {
                            kind: ChangeKind::Updated,
                            event: e.clone(),
                        });
                    }
                }
                Fate::New => {
                    let t0 = origin_time(&sol);
                    if before(t0, horizon) {
                        continue;
                    }
                    let id = unique_id(&event_id(t0), |id| {
                        self.events
                            .iter()
                            .chain(&created)
                            .chain(&self.suppressed)
                            .any(|e| e.id == id)
                    });
                    let mut ev = sol;
                    ev.id = id.clone();
                    measure(&mut ev);
                    self.runs.insert(
                        id.clone(),
                        Run {
                            streak: 1,
                            misses: 0,
                        },
                    );
                    let initial = RevisionRecord::from_event(
                        1,
                        EventStatus::Open,
                        ReportKind::Initial,
                        now,
                        &ev,
                    );
                    let auto = AutoEvent {
                        id,
                        status: EventStatus::Open,
                        revision: 1,
                        created_at: now,
                        updated_at: now,
                        event: ev,
                        revisions: vec![initial],
                    };
                    changes.push(EventChange {
                        kind: ChangeKind::Created,
                        event: auto.clone(),
                    });
                    created.push(auto);
                }
            }
        }
        for (j, e) in self.events.iter_mut().enumerate() {
            if e.status != EventStatus::Open || matched[j] {
                continue;
            }
            let run = self.runs.entry(e.id.clone()).or_default();
            run.streak = 0;
            run.misses += 1;
            if run.misses >= cfg.withdraw_after {
                self.runs.remove(&e.id);
                e.status = EventStatus::Withdrawn;
                e.revisions.push(RevisionRecord::from_event(
                    e.revision,
                    EventStatus::Withdrawn,
                    ReportKind::Withdrawn,
                    now,
                    &e.event,
                ));
                changes.push(EventChange {
                    kind: ChangeKind::Withdrawn,
                    event: e.clone(),
                });
            }
        }
        self.events.extend(created);
        changes
    }

    /// Adds persisted events (e.g. read back at startup). An event whose id
    /// is already tracked replaces it when its revision is at least as high.
    /// A restored open event counts as steadily matched (its file says it
    /// was open; its cycles are not stored). Then, as every cycle does, the
    /// open events whose origin time is before `now − window_s` are closed
    /// (so these become final); those changes are returned (the caller
    /// rewrites their files).
    pub fn restore(
        &mut self,
        events: Vec<AutoEvent>,
        now: Epoch,
        cfg: &MonitorConfig,
    ) -> Vec<EventChange> {
        for e in events {
            let slot = self.events.iter().position(|k| k.id == e.id);
            if slot.is_some_and(|i| e.revision < self.events[i].revision) {
                continue;
            }
            if e.status == EventStatus::Open {
                let steady = Run {
                    streak: cfg.withdraw_after,
                    misses: 0,
                };
                self.runs.insert(e.id.clone(), steady);
            } else {
                self.runs.remove(&e.id);
            }
            match slot {
                Some(i) => self.events[i] = e,
                None => self.events.push(e),
            }
        }
        self.finalize(now, cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Hypocenter, Nslc, Origin, Phase};

    const T: f64 = 1_790_000_000.0;

    fn cfg() -> MonitorConfig {
        MonitorConfig::default()
    }

    fn pick(sta: &str, phase: Phase, t: f64) -> Pick {
        let cha = if phase == Phase::P { "HHZ" } else { "HHN" };
        Pick::manual(Nslc::new("TW", sta, "", cha), phase, t)
    }

    /// An event at (lat, lon) and origin time `t0` with P picks at `stations`
    /// (`t0 + 5 + k` s) and S picks at the first half of them.
    fn solution(t0: f64, lat: f64, lon: f64, stations: &[&str]) -> Event {
        let mut picks: Vec<Pick> = stations
            .iter()
            .enumerate()
            .map(|(k, s)| pick(s, Phase::P, t0 + 5.0 + k as f64))
            .collect();
        picks.extend(
            stations
                .iter()
                .take(stations.len() / 2)
                .enumerate()
                .map(|(k, s)| pick(s, Phase::S, t0 + 9.0 + 1.7 * k as f64)),
        );
        Event {
            id: event_id(t0),
            picks,
            origin: Some(Origin {
                hypo: Hypocenter {
                    time: t0,
                    lat,
                    lon,
                    depth_km: 10.0,
                },
                rms: 0.2,
                n_p: stations.len(),
                n_s: stations.len() / 2,
                n_stations: stations.len(),
                ..Default::default()
            }),
            magnitudes: Vec::new(),
            cmt: None,
            wphase: None,
            comment: String::new(),
            detection: None,
        }
    }

    const STA: [&str; 8] = ["A", "B", "C", "D", "E", "F", "G", "H"];

    fn no_measure() -> impl FnMut(&mut Event) {
        |_e: &mut Event| {}
    }

    fn kinds(c: &[EventChange]) -> Vec<(ChangeKind, String, u32)> {
        c.iter()
            .map(|c| (c.kind, c.event.id.clone(), c.event.revision))
            .collect()
    }

    #[test]
    fn new_event_then_unchanged_then_updated() {
        let mut tr = Tracker::new();
        let c = cfg();
        let s = solution(T, 23.8, 121.6, &STA);
        let id = event_id(T);
        let mut measured = 0;
        let ch = tr.track(T + 30.0, vec![s.clone()], &c, &mut |e: &mut Event| {
            measured += 1;
            e.comment = "measured".into();
        });
        assert_eq!(kinds(&ch), [(ChangeKind::Created, id.clone(), 1)]);
        assert_eq!(measured, 1);
        let e = &tr.events()[0];
        assert_eq!(
            (e.status, e.created_at, e.updated_at),
            (EventStatus::Open, T + 30.0, T + 30.0)
        );
        assert_eq!(e.event.comment, "measured");
        assert_eq!(e.event.id, id);
        // The same solution again: matched, unchanged, nothing reported.
        let ch = tr.track(T + 45.0, vec![s.clone()], &c, &mut no_measure());
        assert!(ch.is_empty(), "{ch:?}");
        // More picks and a moved origin: an update under the same id.
        let mut moved = solution(T + 0.4, 23.81, 121.61, &STA);
        moved.picks.push(pick("I", Phase::P, T + 14.0));
        let ch = tr.track(T + 60.0, vec![moved], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Updated, id.clone(), 2)]);
        let e = &tr.events()[0];
        assert_eq!(
            (e.revision, e.created_at, e.updated_at),
            (2, T + 30.0, T + 60.0)
        );
        assert_eq!(e.event.id, id, "the id stays when the origin time moves");
        assert_eq!(e.event.picks.len(), 13);
        assert_eq!(tr.events().len(), 1);
    }

    #[test]
    fn match_by_shared_picks_but_tracker_rejects_worse_location() {
        let c = cfg();
        let a = solution(T, 23.8, 121.6, &STA);
        // Located 80 km and 9 s away (a bad solution) but sharing 6 of its 8
        // picks within 0.5 s: the same event.
        let mut b = solution(T + 9.0, 24.5, 121.6, &STA[..6]);
        b.picks.truncate(6);
        for (p, q) in b.picks.iter_mut().zip(&a.picks) {
            p.time = q.time + 0.3;
        }
        b.picks.push(pick("X", Phase::P, T + 30.0));
        b.picks.push(pick("Y", Phase::P, T + 31.0));
        let s = match_score(&b, &a, &c).expect("matched");
        assert!(s.by_picks);
        assert_eq!(s.share, 0.75);
        // Picks 0.6 s apart are other picks: no match at all.
        for (p, q) in b.picks.iter_mut().zip(&a.picks) {
            p.time = q.time + 0.6;
        }
        assert_eq!(match_score(&b, &a, &c), None);
        // Under half shared: no match.
        let mut d = solution(T + 9.0, 24.5, 121.6, &["A", "B", "Q", "R", "S"]);
        d.picks.truncate(5);
        d.picks[0].time = a.picks[0].time;
        d.picks[1].time = a.picks[1].time + 0.2;
        assert_eq!(shared_picks(&d.picks, &a.picks, 0.5), 2);
        assert_eq!(match_score(&d, &a, &c), None);
        // Through the tracker: the bad solution matches by shared picks,
        // but it adds no new evidence (its distinct sources and
        // n_stations do not exceed the tracked event's) and locates
        // ~80 km / 9 s away, so the update is refused: the tracked event
        // keeps its original solution and revision.
        let mut tr = Tracker::new();
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        let mut e = a.clone();
        e.origin.as_mut().unwrap().hypo.lat = 24.5;
        e.origin.as_mut().unwrap().hypo.time = T + 9.0;
        let ch = tr.track(T + 45.0, vec![e], &c, &mut no_measure());
        assert!(ch.is_empty(), "{ch:?}");
        let e = &tr.events()[0];
        assert_eq!(
            (e.revision, e.event.origin.as_ref().unwrap().hypo.lat),
            (1, 23.8)
        );
        assert_eq!(tr.events().len(), 1);
    }

    #[test]
    fn match_by_time_and_place_but_tracker_rejects_displaced_solution() {
        let c = cfg();
        let a = solution(T, 23.8, 121.6, &STA);
        // No common station, 4 s and ~33 km apart: the same event.
        let b = solution(T + 4.0, 24.1, 121.6, &["P", "Q", "R", "S", "U", "V"]);
        let s = match_score(&b, &a, &c).expect("matched");
        assert!(!s.by_picks);
        assert_eq!(s.share, 0.0);
        assert_eq!(s.dt, 4.0);
        // 6 s apart, or 60 km apart: another event.
        let far_t = solution(T + 6.0, 24.1, 121.6, &["P", "Q", "R", "S"]);
        assert_eq!(match_score(&far_t, &a, &c), None);
        let far_x = solution(T + 1.0, 24.35, 121.6, &["P", "Q", "R", "S"]);
        assert_eq!(match_score(&far_x, &a, &c), None);
        // Through the tracker: `b` matches by time and place, but it is
        // ~33 km displaced with no evidence increase over the tracked
        // event, so the update is refused and the event is retained.
        // `far_t` does not match anything and is a new event.
        let mut tr = Tracker::new();
        tr.track(T + 30.0, vec![a], &c, &mut no_measure());
        let ch = tr.track(T + 45.0, vec![b, far_t], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Created, event_id(T + 6.0), 1)]);
        assert_eq!(tr.events()[0].revision, 1);
        assert_eq!(tr.events()[0].event.origin.as_ref().unwrap().hypo.lat, 23.8);
    }

    #[test]
    fn best_match_wins_but_depth_only_degradation_is_rejected() {
        let c = cfg();
        let mut tr = Tracker::new();
        let a = solution(T, 23.8, 121.6, &STA);
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        // Two solutions both near the event: the one sharing picks takes
        // it, the other (time/place only) becomes a new event. The
        // pick-sharing solution changes only depth by 2 km with no new
        // evidence, so the quality gate refuses it and the tracked event
        // keeps its original depth.
        let near = solution(T + 2.0, 23.85, 121.6, &["P", "Q", "R", "S", "U", "V"]);
        let mut same = a.clone();
        same.origin.as_mut().unwrap().hypo.depth_km = 12.0;
        let ch = tr.track(T + 45.0, vec![near, same], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Created, event_id(T + 2.0), 1)]);
        assert_eq!(
            tr.events()[0].event.origin.as_ref().unwrap().hypo.depth_km,
            10.0
        );
    }

    #[test]
    fn quality_gate_refuses_rms_degradation_without_new_evidence() {
        let c = cfg();
        let mut tr = Tracker::new();
        let a = solution(T, 23.8, 121.6, &STA);
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        // Same picks, same location, only RMS worsened: no evidence
        // increase, so the update is refused.
        let mut worse = a.clone();
        worse.origin.as_mut().unwrap().rms = 0.3;
        let ch = tr.track(T + 45.0, vec![worse], &c, &mut no_measure());
        assert!(ch.is_empty(), "{ch:?}");
        assert_eq!(tr.events()[0].revision, 1);
        assert_eq!(tr.events()[0].event.origin.as_ref().unwrap().rms, 0.2);
    }

    #[test]
    fn quality_gate_allows_rms_degradation_with_new_evidence() {
        let c = cfg();
        let mut tr = Tracker::new();
        let a = solution(T, 23.8, 121.6, &STA);
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        // Extra distinct station (evidence increase) but RMS worsened:
        // the evidence exception lets the update through.
        let mut better_evidence = solution(T + 0.4, 23.81, 121.61, &STA);
        better_evidence.picks.push(pick("I", Phase::P, T + 14.0));
        better_evidence.origin.as_mut().unwrap().rms = 0.3;
        let ch = tr.track(T + 45.0, vec![better_evidence], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Updated, event_id(T), 2)]);
    }

    #[test]
    fn quality_gate_allows_depth_micro_adjustment() {
        let c = cfg();
        let mut tr = Tracker::new();
        let a = solution(T, 23.8, 121.6, &STA);
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        // Depth shifted by 0.5 km only, RMS unchanged, no new evidence:
        // below the depth threshold, so the existing accept behaviour
        // stands.
        let mut tweak = a.clone();
        tweak.origin.as_mut().unwrap().hypo.depth_km = 10.5;
        let ch = tr.track(T + 45.0, vec![tweak], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Updated, event_id(T), 2)]);
        assert_eq!(
            tr.events()[0].event.origin.as_ref().unwrap().hypo.depth_km,
            10.5
        );
    }

    #[test]
    fn evidence_and_quality_helpers() {
        let a = solution(T, 23.8, 121.6, &STA);
        assert!(!evidence_increased(&a.clone(), &a));
        // Duplicate pick from a known source is not new evidence.
        let mut dup = a.clone();
        dup.picks.push(pick("A", Phase::P, T + 20.0));
        assert!(!evidence_increased(&dup, &a));
        // A new distinct source is.
        let mut extra = a.clone();
        extra.picks.push(pick("Z", Phase::P, T + 20.0));
        assert!(evidence_increased(&extra, &a));
        // n_stations increase alone counts as evidence.
        let mut more_stations = a.clone();
        more_stations.origin.as_mut().unwrap().n_stations += 1;
        assert!(evidence_increased(&more_stations, &a));
        // RMS degradation only when finite and above the old RMS.
        let mut worse = a.clone();
        worse.origin.as_mut().unwrap().rms = 0.3;
        assert!(quality_degraded(&worse, &a));
        assert!(!evidence_increased(&worse, &a));
        let mut nan_rms = a.clone();
        nan_rms.origin.as_mut().unwrap().rms = f64::NAN;
        assert!(!quality_degraded(&nan_rms, &a));
        // Displaced or depth-shifted solutions degrade; small depth
        // shifts and small epicentral moves do not.
        let mut moved = a.clone();
        moved.origin.as_mut().unwrap().hypo.lat += 1.0;
        assert!(quality_degraded(&moved, &a));
        let mut deep = a.clone();
        deep.origin.as_mut().unwrap().hypo.depth_km += 2.0;
        assert!(quality_degraded(&deep, &a));
        let mut shallow = a.clone();
        shallow.origin.as_mut().unwrap().hypo.depth_km += 0.5;
        assert!(!quality_degraded(&shallow, &a));
    }

    #[test]
    fn withdrawn_after_two_misses_not_one() {
        let c = cfg();
        assert_eq!(c.withdraw_after, 2);
        let mut tr = Tracker::new();
        let a = solution(T, 23.8, 121.6, &STA);
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        // One miss: still open.
        assert!(tr.track(T + 45.0, vec![], &c, &mut no_measure()).is_empty());
        assert_eq!(tr.events()[0].status, EventStatus::Open);
        // Seen again: the count restarts.
        assert!(
            tr.track(T + 60.0, vec![a.clone()], &c, &mut no_measure())
                .is_empty()
        );
        assert!(tr.track(T + 75.0, vec![], &c, &mut no_measure()).is_empty());
        assert_eq!(tr.events()[0].status, EventStatus::Open);
        // Two consecutive misses: withdrawn, reported once.
        let ch = tr.track(T + 90.0, vec![], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Withdrawn, event_id(T), 1)]);
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
        assert!(
            tr.track(T + 105.0, vec![], &c, &mut no_measure())
                .is_empty()
        );
        assert!(
            tr.track(T + 120.0, vec![], &c, &mut no_measure())
                .is_empty()
        );
        // Found again within the window: reopened under its id.
        let ch = tr.track(T + 135.0, vec![a.clone()], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Updated, event_id(T), 2)]);
        assert_eq!(tr.events()[0].status, EventStatus::Open);
        assert_eq!(tr.events().len(), 1);
        // Withdrawn and past the window: a matching solution is ignored, not
        // a new event (even one whose origin moved back into the window).
        tr.track(T + 150.0, vec![], &c, &mut no_measure());
        tr.track(T + 165.0, vec![], &c, &mut no_measure());
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
        let late = T + c.window_s + 30.0;
        assert!(
            tr.finalize(late, &c).is_empty(),
            "withdrawn events stay withdrawn"
        );
        assert!(
            tr.track(late, vec![a.clone()], &c, &mut no_measure())
                .is_empty()
        );
        let mut moved = a;
        moved.origin.as_mut().unwrap().hypo.time = T + 40.0;
        assert!(
            tr.track(late, vec![moved], &c, &mut no_measure())
                .is_empty()
        );
        assert_eq!(tr.events().len(), 1);
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
    }

    #[test]
    fn final_never_changes_and_swallows_late_matches() {
        let c = cfg();
        let mut tr = Tracker::new();
        let a = solution(T, 23.8, 121.6, &STA);
        tr.track(T + 30.0, vec![a.clone()], &c, &mut no_measure());
        tr.track(T + 45.0, vec![a.clone()], &c, &mut no_measure());
        // Not yet: the origin is inside the window.
        assert!(tr.finalize(T + c.window_s, &c).is_empty());
        let now = T + c.window_s + 15.0;
        let ch = tr.finalize(now, &c);
        assert_eq!(kinds(&ch), [(ChangeKind::Finalized, event_id(T), 1)]);
        assert_eq!(tr.events()[0].status, EventStatus::Final);
        assert!(tr.finalize(now + 15.0, &c).is_empty(), "reported once");
        let before = tr.events()[0].clone();
        // A changed solution of the same event, then a partial one sharing its
        // picks: both ignored; the event never changes and is never withdrawn.
        let mut moved = a.clone();
        moved.origin.as_mut().unwrap().hypo.lat = 23.9;
        let mut partial = a.clone();
        partial.picks.drain(..4);
        partial.origin.as_mut().unwrap().hypo.time = T + 2.0;
        for k in 0..4 {
            let ch = tr.track(
                now + 15.0 * k as f64,
                vec![moved.clone(), partial.clone()],
                &c,
                &mut no_measure(),
            );
            assert!(ch.is_empty(), "{ch:?}");
            assert!(
                tr.track(now + 15.0 * k as f64, vec![], &c, &mut no_measure())
                    .is_empty()
            );
        }
        assert_eq!(tr.events(), std::slice::from_ref(&before));
        // A new solution inside the window, unrelated: a new event.
        let other = solution(now - 60.0, 22.5, 120.5, &["P", "Q", "R", "S"]);
        let ch = tr.track(now, vec![other], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Created, event_id(now - 60.0), 1)]);
    }

    /// Tracks `a` at `T + 30 + 15 k` for every `k` with `seen(k)`, misses
    /// the other cycles, up to and including `T + window_s`; then closes it
    /// at the next cycle, where its origin `T` has left the window.
    fn life(seen: impl Fn(u32) -> bool) -> (Tracker, Vec<EventChange>) {
        let c = cfg();
        let a = solution(T, 23.8, 121.6, &STA);
        let mut tr = Tracker::new();
        let mut all = Vec::new();
        let mut k = 0;
        loop {
            let now = T + 30.0 + 15.0 * k as f64;
            if now > T + c.window_s {
                all.extend(tr.finalize(now, &c));
                return (tr, all);
            }
            all.extend(tr.finalize(now, &c));
            let sols = if seen(k) { vec![a.clone()] } else { vec![] };
            all.extend(tr.track(now, sols, &c, &mut no_measure()));
            k += 1;
        }
    }

    #[test]
    fn steady_event_ends_final() {
        // Matched every cycle from T + 30 to T + 240: final at T + 255.
        let (tr, ch) = life(|_| true);
        assert_eq!(
            kinds(&ch),
            [
                (ChangeKind::Created, event_id(T), 1),
                (ChangeKind::Finalized, event_id(T), 1)
            ]
        );
        assert_eq!(tr.events()[0].status, EventStatus::Final);
        // One miss in the middle does not matter once it is steady again.
        let (tr, _) = life(|k| k != 5);
        assert_eq!(tr.events()[0].status, EventStatus::Final);
    }

    #[test]
    fn reopened_just_before_the_edge_ends_withdrawn() {
        // Created at T + 30 (k 0), withdrawn at T + 60 (missed k 1, 2),
        // reopened at T + 240 (k 14, the last cycle before the edge): it was
        // matched in only one of its last two cycles, so it is withdrawn,
        // not final.
        let (tr, ch) = life(|k| k == 0 || k == 14);
        let id = event_id(T);
        assert_eq!(
            kinds(&ch),
            [
                (ChangeKind::Created, id.clone(), 1),
                (ChangeKind::Withdrawn, id.clone(), 1),
                (ChangeKind::Updated, id.clone(), 2),
                (ChangeKind::Withdrawn, id.clone(), 2)
            ]
        );
        let mut tr = tr;
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
        // Terminal: never reopened, matching solutions are ignored.
        let c = cfg();
        let a = solution(T, 23.8, 121.6, &STA);
        let now = T + c.window_s + 30.0;
        assert!(tr.finalize(now, &c).is_empty());
        assert!(tr.track(now, vec![a], &c, &mut no_measure()).is_empty());
        assert_eq!(tr.events().len(), 1);
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
        // Missing in the last cycle, or created only in it: withdrawn too.
        let (tr, ch) = life(|k| k != 14);
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
        assert_eq!(ch.last().unwrap().kind, ChangeKind::Withdrawn);
        let (tr, _) = life(|k| k == 14);
        assert_eq!(tr.events()[0].status, EventStatus::Withdrawn);
    }

    #[test]
    fn withdrawn_mid_life_then_steady_ends_final() {
        // Withdrawn at T + 60, reopened at T + 75, matched from then on.
        let (tr, ch) = life(|k| k == 0 || k >= 3);
        let id = event_id(T);
        assert_eq!(
            kinds(&ch),
            [
                (ChangeKind::Created, id.clone(), 1),
                (ChangeKind::Withdrawn, id.clone(), 1),
                (ChangeKind::Updated, id.clone(), 2),
                (ChangeKind::Finalized, id.clone(), 2)
            ]
        );
        assert_eq!(tr.events()[0].status, EventStatus::Final);
        // Reopened at T + 225 and matched again at T + 240: two cycles, final.
        let (tr, _) = life(|k| k == 0 || k >= 13);
        assert_eq!(tr.events()[0].status, EventStatus::Final);
    }

    #[test]
    fn ids_are_unique() {
        assert_eq!(unique_id("x", |_| false), "x");
        assert_eq!(unique_id("x", |id| id == "x"), "x-2");
        assert_eq!(unique_id("x", |id| id == "x" || id == "x-2"), "x-3");
        let c = cfg();
        let mut tr = Tracker::new();
        // Two events with the same origin time (to the centisecond), far apart.
        let a = solution(T, 23.8, 121.6, &STA);
        let b = solution(T + 0.001, 22.0, 120.2, &["P", "Q", "R", "S"]);
        let ch = tr.track(T + 30.0, vec![a, b], &c, &mut no_measure());
        let id = event_id(T);
        assert_eq!(
            kinds(&ch),
            [
                (ChangeKind::Created, id.clone(), 1),
                (ChangeKind::Created, format!("{id}-2"), 1)
            ]
        );
        // A third later, while the first two are tracked.
        let d = solution(T, 25.0, 122.5, &["J", "K", "L", "M"]);
        let ch = tr.track(T + 45.0, vec![d], &c, &mut no_measure());
        assert_eq!(ch[0].event.id, format!("{id}-3"));
        assert_eq!(ch[0].event.event.id, format!("{id}-3"));
    }

    /// [`Reach::excludes`] rules an event out only when [`match_score`] is
    /// `None` against every solution: random solutions and events with
    /// times on, one ulp inside and one ulp outside the bounds, NaN and
    /// infinite times, missing origins and odd configurations.
    #[test]
    fn reach_excludes_only_events_no_solution_matches() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |n: usize| -> usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        const OFFSETS: [f64; 12] = [
            0.0, 0.5, -0.5, 0.25, 5.0, -5.0, 4.75, 5.5, -5.5, 10.0, 100.0, -100.0,
        ];
        fn time(next: &mut dyn FnMut(usize) -> usize) -> f64 {
            match next(16) {
                0 => f64::NAN,
                1 => f64::INFINITY,
                2 => f64::NEG_INFINITY,
                _ => {
                    let t = T + OFFSETS[next(OFFSETS.len())];
                    match next(3) {
                        0 => t,
                        1 => t.next_up(),
                        _ => t.next_down(),
                    }
                }
            }
        }
        fn event(next: &mut dyn FnMut(usize) -> usize) -> Event {
            let mut e = solution(T, 23.5, 121.0, &[]);
            e.picks = (0..next(4))
                .map(|_| {
                    let phase = if next(2) == 0 { Phase::P } else { Phase::S };
                    pick(["A", "B"][next(2)], phase, time(next))
                })
                .collect();
            if next(4) == 0 {
                e.origin = None;
            } else if let Some(o) = &mut e.origin {
                o.hypo.time = time(next);
                o.hypo.lat = [23.5, 23.6, 30.0, f64::NAN][next(4)];
            }
            e
        }
        let (mut excluded, mut matched) = (0, 0);
        for _ in 0..20_000 {
            let cfg = MonitorConfig {
                dedupe_s: [0.5, 0.0, 5.0, f64::NAN, f64::INFINITY][next(5)],
                match_dt_s: [5.0, 0.5, 0.0, f64::NAN, f64::INFINITY][next(5)],
                match_share: [0.5, 1.0, 1e-300, 0.0, f64::NAN][next(5)],
                match_km: [50.0, 0.0, f64::NAN, f64::INFINITY][next(4)],
                ..cfg()
            };
            let solutions: Vec<Event> = (0..next(4)).map(|_| event(&mut next)).collect();
            let reach = Reach::of(&solutions);
            for _ in 0..3 {
                let e = event(&mut next);
                let any = solutions.iter().any(|s| match_score(s, &e, &cfg).is_some());
                if reach.excludes(&e, &cfg) {
                    excluded += 1;
                    assert!(!any, "excluded a match: {e:?} {solutions:?} {cfg:?}");
                }
                matched += usize::from(any);
            }
        }
        assert!(excluded > 5_000 && matched > 5_000, "{excluded} {matched}");
    }

    #[test]
    fn reach_excludes_old_events_and_keeps_current_ones() {
        let cfg = cfg();
        let solutions = [
            solution(T, 23.5, 121.0, &STA[..4]),
            solution(T + 20.0, 23.6, 121.1, &STA[4..]),
        ];
        let reach = Reach::of(&solutions);
        assert!(reach.excludes(&solution(T - 3600.0, 23.5, 121.0, &STA[..4]), &cfg));
        // Its last pick (T + 4.7) is 0.3 s before the solutions' first
        // (T + 5), within dedupe_s: kept, though its origin is 6 s early.
        assert!(!reach.excludes(&solution(T - 6.0, 30.0, 130.0, &STA[..4]), &cfg));
        assert!(!reach.excludes(&solution(T - 4.0, 30.0, 130.0, &[]), &cfg));
        assert!(reach.excludes(&solution(T - 6.0, 30.0, 130.0, &[]), &cfg));
        let mut no_origin = solution(T - 3600.0, 23.5, 121.0, &STA[..4]);
        no_origin.origin = None;
        assert!(reach.excludes(&no_origin, &cfg));
        let share_zero = MonitorConfig {
            match_share: 0.0,
            ..cfg
        };
        assert!(!reach.excludes(&no_origin, &share_zero));
    }

    #[test]
    fn identical_solutions_compare_bitwise() {
        let a = solution(T, 23.8, 121.6, &STA);
        assert!(same_solution(&a, &a.clone()));
        let mut b = a.clone();
        b.picks[3].time += 1e-6;
        assert!(!same_solution(&a, &b));
        let mut b = a.clone();
        b.origin.as_mut().unwrap().rms = 0.21;
        assert!(!same_solution(&a, &b));
        // NaN fields elsewhere do not make a solution differ from itself.
        let mut n = a.clone();
        n.origin.as_mut().unwrap().erh_km = f64::NAN;
        assert!(same_solution(&n, &n.clone()));
    }

    #[test]
    fn restore_finalizes_old_open_events() {
        let c = cfg();
        let now = T + 1000.0;
        let auto = |id: &str, t0: f64, status: EventStatus, revision: u32| AutoEvent {
            id: id.into(),
            status,
            revision,
            created_at: t0 + 30.0,
            updated_at: t0 + 60.0,
            event: Event {
                id: id.into(),
                ..solution(t0, 23.8, 121.6, &STA)
            },
            revisions: Vec::new(),
        };
        let mut tr = Tracker::new();
        let ch = tr.restore(
            vec![
                auto("old", now - 500.0, EventStatus::Open, 3),
                auto("recent", now - 100.0, EventStatus::Open, 2),
                auto("final", now - 900.0, EventStatus::Final, 4),
                auto("gone", now - 50.0, EventStatus::Withdrawn, 1),
            ],
            now,
            &c,
        );
        assert_eq!(kinds(&ch), [(ChangeKind::Finalized, "old".into(), 3)]);
        let st: Vec<_> = tr
            .events()
            .iter()
            .map(|e| (e.id.as_str(), e.status))
            .collect();
        assert_eq!(
            st,
            [
                ("old", EventStatus::Final),
                ("recent", EventStatus::Open),
                ("final", EventStatus::Final),
                ("gone", EventStatus::Withdrawn)
            ]
        );
        // Restoring again: a lower revision does not replace, a higher one does.
        tr.restore(
            vec![auto("recent", now - 100.0, EventStatus::Open, 1)],
            now,
            &c,
        );
        assert_eq!(tr.events()[1].revision, 2);
        tr.restore(
            vec![auto("recent", now - 100.0, EventStatus::Open, 5)],
            now,
            &c,
        );
        assert_eq!(tr.events()[1].revision, 5);
        assert_eq!(tr.events().len(), 4);
        // The restored open event keeps being tracked: a matching solution
        // updates it.
        let s = solution(now - 100.0 + 0.2, 23.8, 121.6, &STA);
        let ch = tr.track(now, vec![s], &c, &mut no_measure());
        assert_eq!(kinds(&ch), [(ChangeKind::Updated, "recent".into(), 6)]);
    }

    #[test]
    fn delete_event_removes_and_suppresses_resurrection_inside_window() {
        let c = cfg();
        let mut tr = Tracker::new();
        let s1 = solution(T, 23.8, 121.6, &STA[..3]);
        let ch = tr.track(T + 30.0, vec![s1], &c, &mut no_measure());
        assert_eq!(ch.len(), 1);
        let id = ch[0].event.id.clone();
        assert_eq!(ch[0].event.revisions.len(), 1);
        assert_eq!(ch[0].event.revisions[0].kind, ReportKind::Initial);

        // One more update produces a 更正報 revision record.
        let s2 = solution(T + 0.1, 23.81, 121.61, &STA);
        let ch = tr.track(T + 60.0, vec![s2.clone()], &c, &mut no_measure());
        assert_eq!(ch[0].kind, ChangeKind::Updated);
        assert_eq!(ch[0].event.revisions.len(), 2);
        assert_eq!(ch[0].event.revisions[1].kind, ReportKind::Update);

        // User deletes the event.
        assert!(tr.delete_event(&id).is_some());
        assert!(tr.events().is_empty());
        assert!(tr.delete_event(&id).is_none());

        // Subsequent cycle inside the rolling window must NOT resurrect it.
        let ch = tr.track(T + 90.0, vec![s2], &c, &mut no_measure());
        assert!(ch.is_empty());
        assert!(tr.events().is_empty());

        // A genuinely distinct earthquake still gets tracked normally.
        let other = solution(T + 200.0, 24.5, 121.0, &STA);
        let ch = tr.track(T + 230.0, vec![other], &c, &mut no_measure());
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].kind, ChangeKind::Created);
    }
}
