//! The workspace (DESIGN.md "Workspace: many picks, many events"): picks are
//! independent objects, events reference them, and one event is current.
//!
//! - A pick belongs to at most one event (`event_id`; `None` = unassociated).
//! - Within one event a station has at most one P and one S.
//! - A channel can carry any number of picks: one per event, plus any number
//!   of unassociated ones.
//! - There is always a current event, possibly empty.
//!
//! Pick ids are `p<n>` and event ids `e<n>`, from counters that only grow,
//! so an id is never reused, not even after an undo restored an older state.
//! The rules here change the data only; [`crate::EventSession`] records the
//! undo steps and marks the events an edit touched.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use qn_core::{
    CmtSolution, Detection, Epoch, Event, Hypocenter, Magnitude, Nslc, Origin, Phase, Pick,
    PickSource, Polarity, StationId,
};
use qn_pipeline::magnitude::{
    MagnitudeDiagnostic, MagnitudeQualifier, headline_magnitude, magnitude_flags,
};

use crate::event::{EditResult, EventSource, Reference};
use crate::frame::ArrivalMark;

/// An opened pick this close in time (same channel and phase) to an
/// unassociated pick is that pick, not a new one.
const SAME_PICK_S: f64 = 1e-3;

/// One pick of the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct WsPick {
    /// `p<n>`, never reused.
    pub id: String,
    /// The event it belongs to; `None` = unassociated.
    pub event_id: Option<String>,
    pub pick: Pick,
}

/// Whether two events are equal, a NaN counted as equal to itself: the
/// locator writes one for an error it could not determine, a magnitude for
/// one not measured. Those are found equal by their `Debug` text, read only
/// where `==` says no.
pub(crate) fn same_event(a: &WsEvent, b: &WsEvent) -> bool {
    let text = |event: &WsEvent| {
        let arrivals = Arc::default();
        format!(
            "{:?}",
            WsEvent {
                arrivals,
                ..event.clone()
            }
        )
    };
    let same_arrivals = Arc::ptr_eq(&a.arrivals, &b.arrivals) || a.arrivals == b.arrivals;
    same_arrivals && (a == b || text(a) == text(b))
}

/// One event of the workspace. Its picks are the workspace picks whose
/// `event_id` is this `id`, in workspace order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WsEvent {
    /// `e<n>`, never reused.
    pub id: String,
    /// The event's own id ([`Event::id`]), part of its file name.
    pub name: String,
    pub comment: String,
    pub origin: Option<Origin>,
    pub magnitudes: Vec<Magnitude>,
    pub magnitude_diagnostics: Vec<MagnitudeDiagnostic>,
    /// The saturation and region flags measured with `magnitudes` (flagged
    /// ones only); [`Self::magnitude_flags`] adds what the values tell.
    pub magnitude_qualifiers: Vec<MagnitudeQualifier>,
    pub cmt: Option<CmtSolution>,
    /// The W-phase moment tensor (Mww; [`Event::wphase`]).
    pub wphase: Option<CmtSolution>,
    /// The automatic association's verdict, when auto-pick made it.
    pub detection: Option<Detection>,
    /// Predicted arrivals of the origin at every known station, for the wave
    /// rows. Shared: replaced as a whole by the next location.
    pub arrivals: Arc<Vec<(String, ArrivalMark)>>,
    /// The 3-D model was solved on its 1-D fallback.
    pub fallback_1d: bool,
    /// Picks changed after the last location.
    pub origin_stale: bool,
    /// Picks or the origin changed after the magnitudes were computed.
    pub magnitudes_stale: bool,
    /// The catalogue earthquake it was loaded from.
    pub reference: Option<Reference>,
    /// The automatic event it was opened from.
    pub auto_id: Option<String>,
    /// The event it was reviewed from: set with `auto_id`, read back from
    /// its file, written by each save.
    pub source: Option<EventSource>,
    /// File name in the event folder after a save or open.
    pub path: Option<String>,
    /// Changes since the last save or open.
    pub dirty: bool,
    /// Changed by the user, saved, or opened from a file, the catalogue or
    /// the monitor. Auto-pick never replaces an edited event.
    pub edited: bool,
    /// Where the next location starts.
    pub start: Option<Hypocenter>,
    /// The teleseismic depth-phase step's outcome for `origin`
    /// ([`crate::event::DepthPhasesView`]); `None` when it did not run for
    /// it. Not saved: it is found again from the origin, the picks and the
    /// records.
    pub depth_phases: Option<crate::event::DepthPhasesView>,
    /// Creation order (the number in the id).
    pub seq: u64,
}

impl WsEvent {
    /// An event that holds nothing: what `new_event` adds.
    pub fn is_blank(&self) -> bool {
        self.origin.is_none()
            && self.magnitudes.is_empty()
            && self.reference.is_none()
            && self.auto_id.is_none()
            && self.source.is_none()
            && self.path.is_none()
            && !self.edited
    }

    /// Whether `mag` is a lower bound, out of its calibration region or
    /// deeper than its formula: the flags measured with it
    /// ([`Self::magnitude_qualifiers`]) plus those its value and the
    /// hypocentre tell ([`qn_pipeline::magnitude::magnitude_flags`]), so
    /// magnitudes read from a file or the monitor are flagged too.
    pub fn magnitude_flags(&self, mag: &Magnitude) -> MagnitudeQualifier {
        magnitude_flags(
            mag,
            self.origin.as_ref().map(|o| &o.hypo),
            &self.magnitude_qualifiers,
        )
    }

    /// The headline magnitude: the one rule of
    /// [`qn_core::headline_magnitude`] (ML, ML*, Mw, Mw*, the teleseismic
    /// moment magnitude, Md, Mpd, Mj, the teleseismic scales, any; a lower
    /// bound gives way) with [`Self::magnitude_flags`]; finite values only.
    pub fn summary_magnitude(&self) -> Option<&Magnitude> {
        headline_magnitude(
            &self.magnitudes,
            self.origin.as_ref().map(|o| &o.hypo),
            &self.magnitude_qualifiers,
        )
    }
}

/// Picks and events, and which event is current. Clones (the undo steps, a
/// job's copy) share a list until one of them changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    picks: Arc<Vec<WsPick>>,
    events: Arc<Vec<WsEvent>>,
    current: String,
    next_pick: u64,
    next_event: u64,
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspace {
    /// One empty event, `e1`, current.
    pub fn new() -> Self {
        let mut ws = Self {
            picks: Arc::default(),
            events: Arc::default(),
            current: String::new(),
            next_pick: 1,
            next_event: 1,
        };
        ws.current = ws.add_event(WsEvent::default());
        ws
    }

    pub fn picks(&self) -> &[WsPick] {
        &self.picks
    }

    /// Events in creation order.
    pub fn events(&self) -> &[WsEvent] {
        &self.events
    }

    pub fn pick(&self, id: &str) -> Option<&WsPick> {
        self.picks.iter().find(|p| p.id == id)
    }

    pub fn event(&self, id: &str) -> Option<&WsEvent> {
        self.events.iter().find(|e| e.id == id)
    }

    pub fn event_mut(&mut self, id: &str) -> Option<&mut WsEvent> {
        let index = self.events.iter().position(|e| e.id == id)?;
        Some(&mut self.events_mut()[index])
    }

    pub fn current_id(&self) -> &str {
        &self.current
    }

    /// The current event. There always is one.
    pub fn current(&self) -> &WsEvent {
        let index = self.current_index();
        &self.events[index]
    }

    pub fn current_mut(&mut self) -> &mut WsEvent {
        let index = self.current_index();
        &mut self.events_mut()[index]
    }

    fn current_index(&self) -> usize {
        // `current` always names an event, and there is always at least one.
        self.events
            .iter()
            .position(|e| e.id == self.current)
            .unwrap_or(0)
    }

    /// The picks of event `id`, in workspace order.
    pub fn event_picks<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a WsPick> + 'a {
        self.picks
            .iter()
            .filter(move |p| p.event_id.as_deref() == Some(id))
    }

    /// How many picks belong to no event.
    pub fn unassociated(&self) -> usize {
        self.picks.iter().filter(|p| p.event_id.is_none()).count()
    }

    /// Event `id` as a [`qn_core::Event`]: its name, picks (workspace order),
    /// origin, magnitudes and comment. Arrivals whose `pick_index` no
    /// longer points at a pick of their station and phase are pointed at
    /// the one that is there.
    pub fn core_event(&self, id: &str) -> Option<Event> {
        let event = self.event(id)?;
        let picks: Vec<Pick> = self.event_picks(id).map(|p| p.pick.clone()).collect();
        let mut origin = event.origin.clone();
        if let Some(origin) = origin.as_mut() {
            for arrival in &mut origin.arrivals {
                let sta = arrival.nslc.station_id();
                let fits = |p: &Pick| {
                    p.nslc.station_id() == sta && arrival.phase.is_none_or(|ph| ph == p.phase)
                };
                if picks.get(arrival.pick_index).is_some_and(fits) {
                    continue;
                }
                if let Some(k) = picks.iter().position(fits) {
                    arrival.pick_index = k;
                }
            }
        }
        Some(Event {
            id: event.name.clone(),
            picks,
            origin,
            magnitudes: event.magnitudes.clone(),
            cmt: event.cmt.clone(),
            wphase: event.wphase.clone(),
            comment: event.comment.clone(),
            detection: event.detection.clone(),
        })
    }

    /// Origin time, else the first pick time.
    pub fn event_time(&self, event: &WsEvent) -> Option<Epoch> {
        Self::time_of(event, self.event_picks(&event.id))
    }

    /// Origin time of `event`, else the earliest finite time of `picks`
    /// (its picks, in workspace order).
    pub(crate) fn time_of<'a>(
        event: &WsEvent,
        picks: impl IntoIterator<Item = &'a WsPick>,
    ) -> Option<Epoch> {
        event
            .origin
            .as_ref()
            .map(|o| o.hypo.time)
            .filter(|t| t.is_finite())
            .or_else(|| {
                picks
                    .into_iter()
                    .map(|p| p.pick.time)
                    .filter(|t| t.is_finite())
                    .reduce(f64::min)
            })
    }

    /// Events in display order: by origin time, else first pick time, else
    /// creation order (timeless events last). `number` is the position + 1.
    pub fn ordered(&self) -> Vec<&WsEvent> {
        self.ordered_by(&self.picks_by_event())
    }

    /// [`Self::ordered`], with the picks already grouped by
    /// [`Self::picks_by_event`].
    pub(crate) fn ordered_by(&self, by_event: &BTreeMap<&str, Vec<&WsPick>>) -> Vec<&WsEvent> {
        let mut list: Vec<(Option<Epoch>, &WsEvent)> = self
            .events
            .iter()
            .map(|e| {
                let picks = by_event.get(e.id.as_str()).into_iter().flatten().copied();
                (Self::time_of(e, picks), e)
            })
            .collect();
        list.sort_by(|(ta, a), (tb, b)| {
            let key = |t: &Option<Epoch>| t.unwrap_or(f64::INFINITY);
            key(ta).total_cmp(&key(tb)).then(a.seq.cmp(&b.seq))
        });
        list.into_iter().map(|(_, e)| e).collect()
    }

    /// Whether the picks, events ([`same_event`]) and current event are the
    /// same (the id counters are not compared).
    pub fn same_content(&self, other: &Workspace) -> bool {
        let same_events = |a: &[WsEvent], b: &[WsEvent]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_event(a, b))
        };
        self.current == other.current
            && (Arc::ptr_eq(&self.picks, &other.picks) || self.picks == other.picks)
            && (Arc::ptr_eq(&self.events, &other.events)
                || same_events(&self.events, &other.events))
    }

    /// Adds `template` as a new event with the next id; returns the id.
    /// Does not make it current.
    pub fn add_event(&mut self, template: WsEvent) -> String {
        let seq = self.next_event;
        self.next_event += 1;
        let id = format!("e{seq}");
        self.events_mut().push(WsEvent {
            id: id.clone(),
            seq,
            ..template
        });
        id
    }

    /// Adds `pick` with the next id at the end; returns the id.
    pub fn add_pick(&mut self, pick: Pick, event_id: Option<String>) -> String {
        let id = format!("p{}", self.next_pick);
        self.next_pick += 1;
        self.picks_mut().push(WsPick {
            id: id.clone(),
            event_id,
            pick,
        });
        id
    }

    /// Makes `id` current. `false` when there is no such event.
    pub fn select(&mut self, id: &str) -> bool {
        if self.event(id).is_none() {
            return false;
        }
        self.current = id.to_string();
        true
    }

    /// The first event `matches` accepts.
    pub fn find_event(&self, matches: impl Fn(&WsEvent) -> bool) -> Option<String> {
        self.events
            .iter()
            .find(|e| matches(e))
            .map(|e| e.id.clone())
    }

    /// A manual pick for the current event: moves the current event's pick
    /// of that phase at that station (keeping its polarity) when it has one,
    /// otherwise creates a new pick associated with it.
    pub fn place(&mut self, nslc: Nslc, phase: Phase, time: Epoch) -> EditResult {
        if !time.is_finite() {
            return EditResult::Missing;
        }
        let current = self.current.clone();
        let sta = nslc.station_id();
        let mut pick = Pick::manual(nslc, phase, time);
        pick.uncertainty = 0.05;
        pick.set_weight_from_uncertainty(&qn_core::pick::DEFAULT_WEIGHT_BOUNDS);
        let own = self.picks_mut().iter_mut().find(|p| {
            p.event_id.as_deref() == Some(current.as_str())
                && p.pick.phase == phase
                && p.pick.nslc.station_id() == sta
        });
        match own {
            Some(existing) => {
                pick.polarity = existing.pick.polarity;
                existing.pick = pick;
            }
            None => {
                self.add_pick(pick, Some(current));
            }
        }
        EditResult::Applied
    }

    /// Changes pick `id` with `edit`. A change turns an automatic pick manual.
    fn edit_pick(&mut self, id: &str, edit: impl FnOnce(&mut Pick)) -> EditResult {
        let Some(index) = self.picks.iter().position(|p| p.id == id) else {
            return EditResult::Missing;
        };
        let mut next = self.picks[index].pick.clone();
        edit(&mut next);
        if next != self.picks[index].pick {
            next.source = PickSource::Manual;
            self.picks_mut()[index].pick = next;
        }
        EditResult::Applied
    }

    pub fn move_pick(&mut self, id: &str, time: Epoch) -> EditResult {
        if !time.is_finite() {
            return EditResult::Missing;
        }
        self.edit_pick(id, |pick| pick.time = time)
    }

    pub fn set_uncertainty(&mut self, id: &str, uncertainty: f64) -> EditResult {
        self.edit_pick(id, |pick| {
            if uncertainty.is_finite() {
                pick.uncertainty = uncertainty.max(0.0);
                pick.set_weight_from_uncertainty(&qn_core::pick::DEFAULT_WEIGHT_BOUNDS);
            }
        })
    }

    pub fn set_polarity(&mut self, id: &str, polarity: Polarity) -> EditResult {
        self.edit_pick(id, |pick| pick.polarity = polarity)
    }

    pub fn set_weight(&mut self, id: &str, weight: u8) -> EditResult {
        self.edit_pick(id, |pick| pick.weight = weight.min(4))
    }

    /// Relabels pick `id`. In its event, the station's other pick of the
    /// new phase becomes unassociated.
    pub fn set_phase(&mut self, id: &str, phase: Phase) -> EditResult {
        let Some(entry) = self.pick(id) else {
            return EditResult::Missing;
        };
        if entry.pick.phase == phase {
            return EditResult::Applied;
        }
        if let Some(event_id) = entry.event_id.clone() {
            let sta = entry.pick.nslc.station_id();
            self.release(&event_id, &sta, phase, id);
        }
        self.edit_pick(id, |pick| pick.phase = phase)
    }

    /// Makes event `event_id`'s pick of `phase` at `sta` (other than
    /// `keep`) unassociated.
    fn release(&mut self, event_id: &str, sta: &StationId, phase: Phase, keep: &str) {
        for other in self.picks_mut() {
            if other.id != keep
                && other.event_id.as_deref() == Some(event_id)
                && other.pick.phase == phase
                && other.pick.nslc.station_id() == *sta
            {
                other.event_id = None;
            }
        }
    }

    pub fn delete_pick(&mut self, id: &str) -> EditResult {
        let before = self.picks.len();
        self.picks_mut().retain(|p| p.id != id);
        if self.picks.len() == before {
            EditResult::Missing
        } else {
            EditResult::Applied
        }
    }

    /// Moves pick `id` into the current event (and to the end of the list,
    /// after the event's other picks). The current event's other pick of
    /// that phase at that station becomes unassociated.
    pub fn associate(&mut self, id: &str) -> EditResult {
        let Some(index) = self.picks.iter().position(|p| p.id == id) else {
            return EditResult::Missing;
        };
        let current = self.current.clone();
        if self.picks[index].event_id.as_deref() == Some(current.as_str()) {
            return EditResult::Applied;
        }
        let sta = self.picks[index].pick.nslc.station_id();
        let phase = self.picks[index].pick.phase;
        self.release(&current, &sta, phase, id);
        let mut entry = self.picks_mut().remove(index);
        entry.event_id = Some(current);
        self.picks_mut().push(entry);
        EditResult::Applied
    }

    /// Makes pick `id` unassociated.
    pub fn unassociate(&mut self, id: &str) -> EditResult {
        let Some(entry) = self.picks_mut().iter_mut().find(|p| p.id == id) else {
            return EditResult::Missing;
        };
        entry.event_id = None;
        EditResult::Applied
    }

    /// Removes event `id`. With `keep_picks` its picks become unassociated,
    /// otherwise they are deleted. When it was current, the next event in
    /// display order (else the previous one, else a new empty event) becomes
    /// current. `false` when there is no such event.
    pub fn remove_event(&mut self, id: &str, keep_picks: bool) -> bool {
        let Some(position) = self.events.iter().position(|e| e.id == id) else {
            return false;
        };
        let next_current = (self.current == id).then(|| {
            let order: Vec<String> = self.ordered().iter().map(|e| e.id.clone()).collect();
            let at = order.iter().position(|e| e == id).unwrap_or(0);
            order
                .get(at + 1)
                .or_else(|| at.checked_sub(1).and_then(|k| order.get(k)))
                .cloned()
        });
        let was_last = self.events.len() == 1;
        if keep_picks {
            for pick in self.picks_mut() {
                if pick.event_id.as_deref() == Some(id) {
                    pick.event_id = None;
                }
            }
        } else if was_last {
            // Removing the only event together with its picks also clears any
            // leftover unassociated picks (e.g. extra auto-picks from the same window).
            self.picks = Arc::default();
        } else {
            self.picks_mut()
                .retain(|p| p.event_id.as_deref() != Some(id));
        }
        self.events_mut().remove(position);
        if let Some(next) = next_current {
            self.current = match next {
                Some(next) => next,
                None => self.add_event(WsEvent::default()),
            };
        }
        true
    }

    /// Removes every pick and event; a new empty event is current.
    pub fn clear(&mut self) {
        self.picks = Arc::default();
        self.events = Arc::default();
        self.current = self.add_event(WsEvent::default());
    }

    /// Adds `template` as a new event with `picks`, in their order, at the
    /// end of the list. A pick identical to an unassociated one (same
    /// channel and phase, within `SAME_PICK_S`) reuses that pick and its
    /// id. A second pick of a phase at a station is added unassociated.
    /// Returns the new event's id; it is not made current.
    pub fn add_with_picks(&mut self, template: WsEvent, picks: Vec<Pick>) -> String {
        let id = self.add_event(template);
        let mut taken: BTreeSet<(StationId, Phase)> = BTreeSet::new();
        for pick in picks {
            let slot = (pick.nslc.station_id(), pick.phase);
            let event_id = taken.insert(slot).then(|| id.clone());
            let same = self.picks.iter().position(|p| {
                p.event_id.is_none()
                    && p.pick.nslc == pick.nslc
                    && p.pick.phase == pick.phase
                    && (p.pick.time - pick.time).abs() <= SAME_PICK_S
            });
            match same {
                Some(index) => {
                    let mut entry = self.picks_mut().remove(index);
                    entry.pick = pick;
                    entry.event_id = event_id;
                    self.picks_mut().push(entry);
                }
                None => {
                    self.add_pick(pick, event_id);
                }
            }
        }
        id
    }

    /// Each event's picks, by event id, for telling which events a change touched.
    pub(crate) fn picks_by_event(&self) -> BTreeMap<&str, Vec<&WsPick>> {
        let mut map: BTreeMap<&str, Vec<&WsPick>> = BTreeMap::new();
        for pick in self.picks() {
            if let Some(event) = pick.event_id.as_deref() {
                map.entry(event).or_default().push(pick);
            }
        }
        map
    }

    /// Removes event `id` when it is not current, blank and has no picks
    /// (the empty event a new workspace or `new_event` starts with, left
    /// behind when another event was added). Returns whether it went.
    pub(crate) fn drop_if_blank(&mut self, id: &str) -> bool {
        let blank = id != self.current
            && self.event(id).is_some_and(WsEvent::is_blank)
            && self.event_picks(id).next().is_none();
        if blank {
            self.events_mut().retain(|e| e.id != id);
        }
        blank
    }

    /// Takes `live`'s id counters, for a snapshot that replaces `live`: the
    /// snapshot keeps its picks, events and current event, and ids are never
    /// handed out twice.
    pub(crate) fn adopt_counters(&mut self, live: &Workspace) {
        self.next_pick = live.next_pick;
        self.next_event = live.next_event;
    }

    /// Puts picks `ids` into event `event`, moved to the end of the list in
    /// this order (so the event's picks keep the order its origin's
    /// arrivals index). Unknown ids are skipped.
    pub(crate) fn assign_in_order(&mut self, ids: &[String], event: &str) {
        // One pass: the n-th pick with an id (workspace order) answers the
        // n-th mention of that id in `ids`, which is what taking the first
        // remaining match for each id in turn would pick.
        let mut wanted: HashMap<&str, VecDeque<usize>> = HashMap::new();
        for (k, id) in ids.iter().enumerate() {
            wanted.entry(id.as_str()).or_default().push_back(k);
        }
        let mut moved: Vec<(usize, WsPick)> = Vec::with_capacity(ids.len());
        let mut kept = Vec::with_capacity(self.picks.len());
        for mut entry in std::mem::take(self.picks_mut()) {
            match wanted
                .get_mut(entry.id.as_str())
                .and_then(VecDeque::pop_front)
            {
                Some(k) => {
                    entry.event_id = Some(event.to_string());
                    moved.push((k, entry));
                }
                None => kept.push(entry),
            }
        }
        moved.sort_by_key(|(k, _)| *k);
        kept.extend(moved.into_iter().map(|(_, entry)| entry));
        self.picks = Arc::new(kept);
    }

    pub(crate) fn picks_mut(&mut self) -> &mut Vec<WsPick> {
        Arc::make_mut(&mut self.picks)
    }

    pub(crate) fn events_mut(&mut self) -> &mut Vec<WsEvent> {
        Arc::make_mut(&mut self.events)
    }

    /// Sets the current event without checking it exists: callers keep the
    /// invariant.
    pub(crate) fn set_current_unchecked(&mut self, id: String) {
        self.current = id;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::MagType;

    fn nslc(sta: &str) -> Nslc {
        Nslc::new("TW", sta, "", "BHZ")
    }

    fn origin_at(time: f64) -> Origin {
        Origin {
            hypo: Hypocenter {
                time,
                lat: 23.5,
                lon: 121.5,
                depth_km: 10.0,
            },
            ..Origin::default()
        }
    }

    #[test]
    fn a_new_workspace_has_one_empty_current_event() {
        let ws = Workspace::new();
        assert_eq!(ws.events().len(), 1);
        assert_eq!(ws.current_id(), "e1");
        assert!(ws.current().is_blank());
        assert!(ws.picks().is_empty());
        assert_eq!(ws.unassociated(), 0);
        assert_eq!(Workspace::default(), ws);
    }

    #[test]
    fn display_order_is_origin_then_first_pick_then_creation() {
        let mut ws = Workspace::new();
        let late = ws.add_event(WsEvent {
            origin: Some(origin_at(500.0)),
            ..WsEvent::default()
        });
        let picked = ws.add_with_picks(
            WsEvent::default(),
            vec![Pick::manual(nslc("A"), Phase::P, 300.0)],
        );
        let early = ws.add_event(WsEvent {
            origin: Some(origin_at(100.0)),
            ..WsEvent::default()
        });
        let blank = ws.add_event(WsEvent::default());
        let order: Vec<&str> = ws.ordered().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(order, [early.as_str(), &picked, &late, "e1", &blank]);
        assert_eq!(ws.event_time(ws.event(&picked).unwrap()), Some(300.0));
        assert_eq!(ws.event_time(ws.current()), None);
    }

    /// The headline rule: ML before Mw; an undetermined one does not count.
    #[test]
    fn the_summary_magnitude_prefers_a_measured_ml() {
        let mag = |mag_type: MagType, value: f64| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        };
        let mut event = WsEvent {
            magnitudes: vec![mag(MagType::Mw, 4.1), mag(MagType::ML, 3.9)],
            ..WsEvent::default()
        };
        assert_eq!(event.summary_magnitude().map(|m| m.value), Some(3.9));
        event.magnitudes[1].value = f64::NAN;
        assert_eq!(event.summary_magnitude().map(|m| m.value), Some(4.1));
        event.magnitudes.clear();
        assert!(event.summary_magnitude().is_none());
    }

    /// Without ML or a local Mw, the Mwp of the 2026-12-18 M7.1 off
    /// Hokkaido (7.15 from 30 stations, Mwpd 7.11) heads its Mj 7.51; a
    /// saturated Mw gives way to it too.
    #[test]
    fn the_summary_magnitude_takes_the_teleseismic_moment_magnitude() {
        let mag = |mag_type: MagType, value: f64, n: usize| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: (0..n)
                .map(|i| qn_core::StationMagnitude {
                    station: StationId::new("IU", &format!("S{i}")),
                    channel: "BHZ".into(),
                    mag_type,
                    value,
                    amplitude: f64::NAN,
                    period: None,
                    distance_km: 5_000.0,
                    used: true,
                })
                .collect(),
        };
        let mut hokkaido = origin_at(0.0);
        hokkaido.hypo.lat = 44.03;
        hokkaido.hypo.lon = 147.61;
        hokkaido.hypo.depth_km = 40.0;
        let mut event = WsEvent {
            origin: Some(hokkaido),
            magnitudes: vec![
                mag(MagType::Mj, 7.51, 20),
                mag(MagType::Mwp, 7.15, 30),
                mag(MagType::Mwpd, 7.11, 30),
            ],
            ..WsEvent::default()
        };
        let summary = |e: &WsEvent| e.summary_magnitude().map(|m| (m.mag_type, m.value));
        assert_eq!(summary(&event), Some((MagType::Mwp, 7.15)));
        event.magnitudes.push(mag(MagType::Mw, 6.58, 5));
        assert_eq!(summary(&event), Some((MagType::Mwp, 7.15)));
        assert!(event.magnitude_flags(&event.magnitudes[3]).lower_bound);
        // A saturated Mwp stays, flagged.
        event.magnitudes.truncate(1);
        event.magnitudes.push(mag(MagType::Mwp, 7.6, 30));
        assert_eq!(summary(&event), Some((MagType::Mwp, 7.6)));
        assert!(event.magnitude_flags(&event.magnitudes[1]).lower_bound);
    }

    /// Mj comes last in the order, and takes over from a lower bound when it
    /// was read in its own region (the 2026-12-18 M7.1 off Hokkaido: Mw
    /// ≥6.91, Mpd ≥6.88, Mj 7.2); outside Japan, or saturated itself, not.
    #[test]
    fn the_summary_magnitude_takes_mj_over_a_lower_bound() {
        use qn_pipeline::magnitude::BoundReason;
        let mag = |mag_type: MagType, value: f64| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        };
        let mut hokkaido = origin_at(0.0);
        hokkaido.hypo.lat = 44.03;
        hokkaido.hypo.lon = 147.61;
        hokkaido.hypo.depth_km = 40.0;
        let mut event = WsEvent {
            origin: Some(hokkaido),
            magnitudes: vec![
                mag(MagType::Mw, 6.91),
                mag(MagType::Mpd, 6.88),
                mag(MagType::Mj, 7.21),
            ],
            magnitude_qualifiers: vec![MagnitudeQualifier::new(
                MagType::Mw,
                Some(BoundReason::SpectralSaturation),
                false,
            )],
            ..WsEvent::default()
        };
        let summary = |e: &WsEvent| e.summary_magnitude().map(|m| (m.mag_type, m.value));
        assert_eq!(summary(&event), Some((MagType::Mj, 7.21)));
        // A determined Mw stays.
        event.magnitude_qualifiers.clear();
        event.magnitudes[0].value = 5.5;
        assert_eq!(summary(&event), Some((MagType::Mw, 5.5)));
        // Mj alone is listed.
        let alone = WsEvent {
            magnitudes: vec![mag(MagType::Mj, 4.2)],
            ..WsEvent::default()
        };
        assert_eq!(summary(&alone), Some((MagType::Mj, 4.2)));
        // Saturated Mj, or Mj outside Japan: the lower bound stays.
        event.magnitudes[0].value = 6.91;
        event.magnitudes[2].value = 8.1;
        assert_eq!(summary(&event).map(|s| s.0), Some(MagType::Mw));
        event.magnitudes[2].value = 7.21;
        if let Some(o) = event.origin.as_mut() {
            o.hypo.lat = 23.5;
            o.hypo.lon = 121.0;
        }
        assert_eq!(summary(&event).map(|s| s.0), Some(MagType::Mw));
    }

    /// The teleseismic scales come after the regional ones, mb first below
    /// 6 and Ms_BB (shallow) or mB_BB (deep) from 6; a lower bound gives way
    /// to a determined one (an mb ≥ 6, an ML far away that saturates).
    #[test]
    fn the_summary_magnitude_falls_back_to_the_teleseismic_scales() {
        let mag = |mag_type: MagType, value: f64| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        };
        let mut far = origin_at(0.0);
        far.hypo.lat = -20.0;
        far.hypo.lon = -70.0;
        far.hypo.depth_km = 30.0;
        let mut event = WsEvent {
            origin: Some(far),
            magnitudes: vec![
                mag(MagType::Mb, 5.4),
                mag(MagType::MsBb, 5.3),
                mag(MagType::MbBb, 5.6),
            ],
            ..WsEvent::default()
        };
        let summary = |e: &WsEvent| e.summary_magnitude().map(|m| m.mag_type);
        assert_eq!(summary(&event), Some(MagType::Mb));
        event.magnitudes = vec![
            mag(MagType::Mb, 6.2),
            mag(MagType::Ms20, 7.0),
            mag(MagType::MbBb, 6.9),
            mag(MagType::MsBb, 7.1),
        ];
        assert_eq!(summary(&event), Some(MagType::MsBb));
        if let Some(o) = event.origin.as_mut() {
            o.hypo.depth_km = 100.0;
        }
        assert_eq!(summary(&event), Some(MagType::MbBb));
        // Without the broadband scales, mb ≥ 6 is a bound: Ms_20 takes over.
        event.magnitudes = vec![mag(MagType::Mb, 6.3), mag(MagType::Ms20, 6.8)];
        assert_eq!(summary(&event), Some(MagType::Ms20));
        // ML stays ahead of them unless it is a bound.
        event.magnitudes = vec![mag(MagType::ML, 5.8), mag(MagType::MbBb, 6.4)];
        assert_eq!(summary(&event), Some(MagType::ML));
        event.magnitudes[0].value = 7.6;
        assert_eq!(summary(&event), Some(MagType::MbBb));
    }

    /// Measured flags are kept (a corner below the band cannot be told from
    /// the value); value rules and the region add theirs.
    #[test]
    fn magnitude_flags_merge_measured_and_value_rules() {
        use qn_pipeline::magnitude::BoundReason;
        let mag = |mag_type: MagType, value: f64| Magnitude {
            mag_type,
            value,
            uncertainty: 0.1,
            station_magnitudes: Vec::new(),
        };
        let mut event = WsEvent {
            origin: Some(origin_at(0.0)),
            magnitudes: vec![
                mag(MagType::Mw, 5.9),
                mag(MagType::Mpd, 6.3),
                mag(MagType::ML, 4.0),
            ],
            magnitude_qualifiers: vec![MagnitudeQualifier::new(
                MagType::Mw,
                Some(BoundReason::CornerBelowBand),
                false,
            )],
            ..WsEvent::default()
        };
        let flags = |e: &WsEvent, k: usize| e.magnitude_flags(&e.magnitudes[k]);
        assert_eq!(
            flags(&event, 0).bound_reason,
            Some(BoundReason::CornerBelowBand)
        );
        assert_eq!(
            flags(&event, 1).bound_reason,
            Some(BoundReason::PdSaturation)
        );
        assert!(!flags(&event, 2).is_flagged(), "Taiwan ML 4.0");
        if let Some(o) = event.origin.as_mut() {
            o.hypo.lat = 43.56;
            o.hypo.lon = 146.49;
        }
        let ml = flags(&event, 2);
        assert!(ml.out_of_region && !ml.lower_bound);
        event.origin = None;
        assert!(
            !flags(&event, 2).is_flagged(),
            "no epicentre, no region note"
        );
    }

    #[test]
    fn core_events_point_arrivals_at_their_own_picks() {
        let mut ws = Workspace::new();
        let mut origin = origin_at(10.0);
        origin.arrivals = vec![
            qn_core::Arrival {
                pick_index: 1,
                nslc: nslc("B"),
                phase: Some(Phase::P),
                ..Default::default()
            },
            qn_core::Arrival {
                pick_index: 0,
                nslc: nslc("C"),
                phase: Some(Phase::P),
                ..Default::default()
            },
        ];
        let id = ws.add_with_picks(
            WsEvent {
                name: "x".into(),
                origin: Some(origin),
                ..WsEvent::default()
            },
            vec![
                Pick::manual(nslc("A"), Phase::P, 11.0),
                Pick::manual(nslc("B"), Phase::P, 12.0),
                Pick::manual(nslc("C"), Phase::P, 13.0),
            ],
        );
        let event = ws.core_event(&id).unwrap();
        assert_eq!(event.id, "x");
        assert_eq!(event.picks.len(), 3);
        let arrivals = &event.origin.unwrap().arrivals;
        assert_eq!(arrivals[0].pick_index, 1, "already right");
        assert_eq!(arrivals[1].pick_index, 2, "repointed at C");
        assert!(ws.core_event("e99").is_none());
    }

    #[test]
    fn assign_in_order_moves_the_picks_to_the_end_in_the_given_order() {
        let mut ws = Workspace::new();
        for (sta, t) in [("A", 1.0), ("B", 2.0), ("C", 3.0), ("D", 4.0), ("E", 5.0)] {
            ws.add_pick(Pick::manual(nslc(sta), Phase::P, t), Some("e1".into()));
        }
        let id = ws.add_event(WsEvent::default());
        let ids: Vec<String> = ["p4", "p9", "p2", "p4", "p1"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        ws.assign_in_order(&ids, &id);
        let order: Vec<(&str, Option<&str>)> = ws
            .picks()
            .iter()
            .map(|p| (p.id.as_str(), p.event_id.as_deref()))
            .collect();
        assert_eq!(
            order,
            [
                ("p3", Some("e1")),
                ("p5", Some("e1")),
                ("p4", Some(id.as_str())),
                ("p2", Some(id.as_str())),
                ("p1", Some(id.as_str())),
            ],
            "unknown ids are skipped, a repeated one counts once"
        );
        ws.assign_in_order(&[], "e1");
        assert_eq!(ws.picks().len(), 5);
        assert_eq!(ws.event_picks(&id).count(), 3);
    }

    /// Every undo step is a clone: it must not see a later edit, nor cost a
    /// copy of what the edit left alone.
    #[test]
    fn a_clone_shares_each_list_until_one_side_changes_it() {
        let mut ws = Workspace::new();
        ws.add_pick(Pick::manual(nslc("A"), Phase::P, 1.0), Some("e1".into()));
        let before = ws.clone();
        ws.move_pick("p1", 1.0);
        assert!(Arc::ptr_eq(&ws.picks, &before.picks), "nothing changed");
        ws.move_pick("p1", 2.0);
        assert!(Arc::ptr_eq(&ws.events, &before.events));
        ws.current_mut().dirty = true;
        assert_eq!(before.picks()[0].pick.time, 1.0);
        assert!(!before.current().dirty);
        assert_eq!(ws.picks()[0].pick.time, 2.0);
    }

    #[test]
    fn event_times_and_order_follow_each_events_own_picks() {
        let mut ws = Workspace::new();
        let other = ws.add_event(WsEvent::default());
        // Interleaved: e1, other, e1, other, unassociated, other (no time).
        ws.add_pick(Pick::manual(nslc("A"), Phase::P, 40.0), Some("e1".into()));
        ws.add_pick(Pick::manual(nslc("A"), Phase::P, 30.0), Some(other.clone()));
        ws.add_pick(Pick::manual(nslc("B"), Phase::P, 20.0), Some("e1".into()));
        ws.add_pick(Pick::manual(nslc("B"), Phase::P, 35.0), Some(other.clone()));
        ws.add_pick(Pick::manual(nslc("C"), Phase::P, 10.0), None);
        ws.add_pick(
            Pick::manual(nslc("C"), Phase::P, f64::NAN),
            Some(other.clone()),
        );
        assert_eq!(ws.event_time(ws.event("e1").unwrap()), Some(20.0));
        assert_eq!(ws.event_time(ws.event(&other).unwrap()), Some(30.0));
        let order: Vec<&str> = ws.ordered().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(order, ["e1", other.as_str()]);
        ws.event_mut(&other).unwrap().origin = Some(origin_at(5.0));
        let order: Vec<&str> = ws.ordered().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(order, [other.as_str(), "e1"]);
    }
}
